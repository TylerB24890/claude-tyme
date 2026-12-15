use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use ropey::Rope;
use tree_sitter_highlight::{HighlightEvent, Highlighter};

use super::document::Applied;
use super::grammar::{Grammar, STYLES};
use crate::background::in_background;
use crate::changes::{Diff, LineKind};

/// A run of bytes drawn in one style, where the style is an index into `grammar::STYLES`.
#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub range: Range<usize>,
    pub style: u8,
}

struct Job {
    revision: u64,
    spans: Receiver<Vec<Span>>,
    /// Edits made while the job ran, replayed onto its result so the spans land on the text as it is now.
    edits: Vec<Applied>,
}

/// Highlighting runs on a background thread over a snapshot of the text. Until a result arrives, the previous spans are kept and moved along with each edit.
pub struct Syntax {
    grammar: Option<&'static Grammar>,
    spans: Vec<Span>,
    job: Option<Job>,
    shown: Option<u64>,
    /// A diff view's rows are cut out of two files, so they are colored from those whole files: a hunk on its own can start inside a comment, or after PHP's `<?php`.
    diff: Option<Arc<Diff>>,
}

impl Syntax {
    pub fn for_file(file: &Path) -> Syntax {
        Syntax {
            grammar: Grammar::for_file(file),
            spans: Vec::new(),
            job: None,
            shown: None,
            diff: None,
        }
    }

    pub fn for_diff(file: &Path, diff: &Diff) -> Syntax {
        Syntax {
            diff: Some(Arc::new(diff.clone())),
            ..Syntax::for_file(file)
        }
    }

    pub fn edited(&mut self, applied: &Applied) {
        shift(&mut self.spans, applied);
        if let Some(job) = &mut self.job {
            job.edits.push(*applied);
        }
    }

    /// Takes a finished result and starts a new run when the text has moved on. Only one run is ever in flight.
    pub fn refresh(&mut self, rope: &Rope, revision: u64, wake: impl Fn() + Send + 'static) {
        let Some(grammar) = self.grammar else {
            return;
        };
        if let Some(job) = &mut self.job {
            match job.spans.try_recv() {
                Ok(mut spans) => {
                    for applied in &job.edits {
                        shift(&mut spans, applied);
                    }
                    self.spans = spans;
                    self.shown = Some(job.revision);
                    self.job = None;
                }
                Err(TryRecvError::Disconnected) => self.job = None,
                Err(TryRecvError::Empty) => return,
            }
        }
        if self.shown == Some(revision) {
            return;
        }
        let snapshot = rope.clone();
        let diff = self.diff.clone();
        self.job = Some(Job {
            revision,
            edits: Vec::new(),
            spans: in_background(move || {
                let spans = match diff {
                    Some(diff) => diff_spans(grammar, &diff),
                    None => highlight(grammar, &snapshot.to_string()),
                };
                wake();
                spans
            }),
        });
    }

    /// The spans that overlap a byte range, in order.
    pub fn spans(&self, bytes: Range<usize>) -> &[Span] {
        let start = self
            .spans
            .partition_point(|span| span.range.end <= bytes.start);
        let end = self
            .spans
            .partition_point(|span| span.range.start < bytes.end);
        &self.spans[start..end.max(start)]
    }

    /// False inside a comment or a string, where a bracket is text and not structure.
    pub fn is_code(&self, byte: usize) -> bool {
        self.spans(byte..byte + 1)
            .first()
            .is_none_or(|span| !matches!(STYLES[span.style as usize], "comment" | "string"))
    }
}

pub fn highlight(grammar: &'static Grammar, source: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let Some(config) = grammar.config() else {
        return spans;
    };
    let mut highlighter = Highlighter::new();
    let embedded = |name: &str| Grammar::named(name)?.config();
    let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, None, embedded) else {
        return spans;
    };
    let mut styles = Vec::new();
    for event in events {
        match event {
            Ok(HighlightEvent::HighlightStart(style)) => styles.push(style.0 as u8),
            Ok(HighlightEvent::HighlightEnd) => {
                styles.pop();
            }
            Ok(HighlightEvent::Source { start, end }) => {
                let Some(&style) = styles.last() else {
                    continue;
                };
                match spans.last_mut() {
                    Some(last) if last.style == style && last.range.end == start => {
                        last.range.end = end;
                    }
                    _ => spans.push(Span {
                        range: start..end,
                        style,
                    }),
                }
            }
            Err(_) => break,
        }
    }
    spans
}

/// Each row takes the spans of its line in the old file when it was removed, else in the new file. A row that doesn't match its line gets none.
fn diff_spans(grammar: &'static Grammar, diff: &Diff) -> Vec<Span> {
    let files = [&diff.old, &diff.new].map(|text| {
        let lines: Vec<Range<usize>> = text
            .split('\n')
            .scan(0, |start, line| {
                let range = *start..*start + line.len();
                *start = range.end + 1;
                Some(range)
            })
            .collect();
        (text.as_str(), lines, highlight(grammar, text))
    });

    let mut spans = Vec::new();
    let mut row_start = 0;
    for (row, text) in diff.rows.iter().zip(diff.text.split('\n')) {
        let (source, lines, file_spans) = &files[usize::from(row.kind != LineKind::Removed)];
        let line = row
            .line
            .and_then(|line| lines.get(line.checked_sub(1)?))
            .filter(|line| &source[(*line).clone()] == text);

        if let Some(line) = line {
            let first = file_spans.partition_point(|span| span.range.end <= line.start);
            let on_line = file_spans[first..]
                .iter()
                .take_while(|span| span.range.start < line.end);
            spans.extend(on_line.map(|span| Span {
                range: span.range.start.max(line.start) - line.start + row_start
                    ..span.range.end.min(line.end) - line.start + row_start,
                style: span.style,
            }));
        }

        row_start += text.len() + 1;
    }
    spans
}

/// Moves spans along with an edit. Text typed inside or at the end of a span takes that span's style, which is right far more often than not for the moment before the next result.
fn shift(spans: &mut Vec<Span>, applied: &Applied) {
    let at = applied.byte;
    let old_end = at + applied.bytes_removed;
    let new_end = at + applied.bytes_inserted;
    let moved = |byte: usize| byte - old_end + new_end;
    spans.retain_mut(|span| {
        let Range { start, end } = span.range;
        span.range = if end < at || (end == at && applied.bytes_removed > 0) {
            return true;
        } else if start >= old_end && (start > at || applied.bytes_removed == 0) {
            moved(start)..moved(end)
        } else if start <= at && end >= old_end {
            start..moved(end)
        } else if start < at {
            start..at
        } else {
            new_end..moved(end.max(old_end))
        };
        !span.range.is_empty()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn styled(file: &str, source: &str) -> Vec<(String, &'static str)> {
        let grammar = Grammar::for_file(Path::new(file)).unwrap();
        highlight(grammar, source)
            .into_iter()
            .map(|span| (source[span.range].to_owned(), STYLES[span.style as usize]))
            .collect()
    }

    fn style_of(spans: &[(String, &'static str)], text: &str) -> Option<&'static str> {
        spans
            .iter()
            .find(|(found, _)| found == text)
            .map(|(_, style)| *style)
    }

    #[test]
    fn code_is_split_into_styled_spans() {
        let spans = styled("a.ts", "const a: number = 'x'; // note\n");
        assert_eq!(style_of(&spans, "const"), Some("keyword"));
        assert_eq!(style_of(&spans, "number"), Some("type"));
        assert_eq!(style_of(&spans, "'x'"), Some("string"));
        assert_eq!(style_of(&spans, "// note"), Some("comment"));
    }

    #[test]
    fn embedded_languages_are_highlighted_too() {
        let php = styled("a.php", "<div class=\"a\"><?php echo 'x'; ?></div>\n");
        assert_eq!(style_of(&php, "div"), Some("tag"));
        assert_eq!(style_of(&php, "echo"), Some("keyword"));

        let vue = "<template><p>{{ count }}</p></template>\n<script setup lang=\"ts\">\nconst count: number = 1\n</script>\n<style scoped>\np { color: red; }\n</style>\n";
        let vue = styled("a.vue", vue);
        assert_eq!(style_of(&vue, "template"), Some("tag"));
        assert_eq!(style_of(&vue, "const"), Some("keyword"));
        assert_eq!(style_of(&vue, "number"), Some("type"));
        assert_eq!(style_of(&vue, "color"), Some("property"));

        let markdown = styled("a.md", "# Title\n\n```js\nconst a = 1;\n```\n");
        assert_eq!(style_of(&markdown, "const"), Some("keyword"));
    }

    #[test]
    fn a_diff_row_is_colored_from_its_whole_file() {
        let mut diff =
            crate::changes::parse_diff("@@ -3,2 +3,2 @@\n-echo 'old';\n+return 1;\n $a = 1;\n");
        assert_eq!(style_of(&styled("a.php", &diff.text), "return"), None);

        diff.old = "<?php\n\necho 'old';\n$a = 1;".into();
        diff.new = "<?php\n\nreturn 1;\n$a = 1;".into();
        let grammar = Grammar::for_file(Path::new("a.php")).unwrap();
        let spans: Vec<_> = diff_spans(grammar, &diff)
            .into_iter()
            .map(|span| {
                (
                    diff.text[span.range].to_owned(),
                    STYLES[span.style as usize],
                )
            })
            .collect();
        assert_eq!(style_of(&spans, "echo"), Some("keyword"));
        assert_eq!(style_of(&spans, "'old'"), Some("string"));
        assert_eq!(style_of(&spans, "return"), Some("keyword"));
        assert_eq!(style_of(&spans, "1"), Some("number"));
    }

    #[test]
    fn spans_follow_edits() {
        let span = |range: Range<usize>| Span { range, style: 0 };
        let edit = |byte, bytes_removed, bytes_inserted| Applied {
            byte,
            bytes_removed,
            bytes_inserted,
            line: 0,
            lines_removed: 1,
            lines_added: 1,
        };
        let ranges = |spans: &[Span]| spans.iter().map(|s| s.range.clone()).collect::<Vec<_>>();
        let mut spans = vec![span(0..3), span(4..8), span(10..12)];
        shift(&mut spans, &edit(5, 0, 2));
        assert_eq!(ranges(&spans), [0..3, 4..10, 12..14]);
        shift(&mut spans, &edit(3, 0, 1));
        assert_eq!(ranges(&spans), [0..4, 5..11, 13..15]);
        shift(&mut spans, &edit(2, 5, 0));
        assert_eq!(ranges(&spans), [0..2, 2..6, 8..10]);
        shift(&mut spans, &edit(0, 10, 1));
        assert!(spans.is_empty());
    }

    #[test]
    fn a_refresh_delivers_spans_for_the_latest_text() {
        let mut syntax = Syntax::for_file(Path::new("a.js"));
        let mut document = crate::editor::document::Document::new("const a = 1;\n");
        let started = Instant::now();
        while syntax.shown != Some(document.revision()) {
            syntax.refresh(document.rope(), document.revision(), || {});
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            syntax.spans(0..5),
            [Span {
                range: 0..5,
                style: 7
            }]
        );
        assert!(syntax.is_code(6));

        for applied in document.set_text("// x\nconst a = 1;\n") {
            syntax.edited(&applied);
        }
        assert_eq!(syntax.spans(5..10)[0].range, 5..10);
        while syntax.shown != Some(document.revision()) {
            syntax.refresh(document.rope(), document.revision(), || {});
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!syntax.is_code(2));
        assert!(syntax.spans(100..200).is_empty());
    }

    #[test]
    fn files_without_a_grammar_have_no_spans() {
        let mut syntax = Syntax::for_file(Path::new("notes.txt"));
        syntax.refresh(&Rope::from_str("plain"), 0, || {});
        assert!(syntax.job.is_none());
        assert!(syntax.is_code(0));
    }
}
