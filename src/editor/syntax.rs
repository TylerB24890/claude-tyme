use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};
use syntect::highlighting::{Color, HighlightIterator, HighlightState, Highlighter, Theme};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use two_face::theme::EmbeddedThemeName;

use crate::render::palette::foreground;

const BUDGET: Duration = Duration::from_millis(8);
const CHECKPOINT_EVERY: usize = 8;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEME: LazyLock<Theme> = LazyLock::new(|| {
    two_face::theme::extra()
        .get(EmbeddedThemeName::TwoDark)
        .clone()
});

type State = (ParseState, HighlightState);

struct Line {
    hash: u64,
    spans: Vec<(usize, Color32)>,
    /// The state at the end of the line. Kept on some lines only, since one costs about 1.5 KB.
    checkpoint: Option<Box<State>>,
}

/// Which lines an edit replaced, so marks tied to line numbers can follow the text.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LineEdit {
    pub at: usize,
    pub removed: usize,
    pub added: usize,
}

/// Tokenizing a whole file is too slow to repeat on every edit, so an edit restarts from the last checkpoint above it and stops at the first one below it that still holds.
pub struct Highlight {
    syntax: Option<&'static SyntaxReference>,
    lines: Vec<Line>,
    seen: u64,
    dirty_from: usize,
    /// The first line where tokenizing may stop once it reaches a checkpoint that still holds. None when it must run to the end.
    settle_at: Option<usize>,
    edit: Option<LineEdit>,
}

impl Highlight {
    pub fn for_file(path: &Path, text: &str) -> Highlight {
        Highlight {
            syntax: find_syntax(path, text),
            lines: Vec::new(),
            seen: hash(""),
            dirty_from: 0,
            settle_at: None,
            edit: None,
        }
    }

    /// The change the last `layout` found in the text, if any. The first layout of a file is not a change.
    pub fn take_edit(&mut self) -> Option<LineEdit> {
        self.edit.take()
    }

    pub fn pending(&self) -> bool {
        self.dirty_from < self.lines.len()
    }

    pub fn layout(&mut self, text: &str, font: FontId, wrap_width: f32) -> LayoutJob {
        if let Some(syntax) = self.syntax {
            self.sync(text);
            self.tokenize(text, syntax, BUDGET);
        }
        let plain = THEME.settings.foreground.map_or_else(foreground, color);
        let plain = TextFormat::simple(font.clone(), plain);
        let mut job = LayoutJob::default();
        let mut lines = self.lines.iter();
        for line in text.split_inclusive('\n') {
            let mut start = 0;
            for &(len, color) in lines.next().map_or(&[][..], |line| &line.spans) {
                let format = TextFormat::simple(font.clone(), color);
                job.append(&line[start..start + len], 0.0, format);
                start += len;
            }
            job.append(&line[start..], 0.0, plain.clone());
        }
        job.wrap.max_width = wrap_width;
        job
    }

    fn sync(&mut self, text: &str) {
        let seen = hash(text);
        if seen == self.seen {
            return;
        }
        self.seen = seen;
        let hashes: Vec<u64> = text.split_inclusive('\n').map(hash).collect();
        let prefix = self
            .lines
            .iter()
            .zip(&hashes)
            .take_while(|(line, hash)| line.hash == **hash)
            .count();
        let suffix = self.lines[prefix..]
            .iter()
            .rev()
            .zip(hashes[prefix..].iter().rev())
            .take_while(|(line, hash)| line.hash == **hash)
            .count();
        let changed = prefix..hashes.len() - suffix;
        if !self.lines.is_empty() {
            self.edit = Some(LineEdit {
                at: prefix,
                removed: self.lines.len() - suffix - prefix,
                added: changed.len(),
            });
        }
        self.settle_at = (!self.pending()).then_some(changed.end);
        let restart = self.lines[..prefix]
            .iter()
            .rposition(|line| line.checkpoint.is_some())
            .map_or(0, |line| line + 1);
        self.dirty_from = self.dirty_from.min(restart);
        self.lines.splice(
            prefix..self.lines.len() - suffix,
            hashes[changed].iter().map(|&hash| Line {
                hash,
                spans: Vec::new(),
                checkpoint: None,
            }),
        );
    }

    fn tokenize(&mut self, text: &str, syntax: &SyntaxReference, budget: Duration) {
        if !self.pending() {
            return;
        }
        let highlighter = Highlighter::new(&THEME);
        let mut state = match self.dirty_from.checked_sub(1) {
            Some(previous) => *self.lines[previous].checkpoint.clone().unwrap(),
            None => (
                ParseState::new(syntax),
                HighlightState::new(&highlighter, ScopeStack::new()),
            ),
        };
        let started = Instant::now();
        for text in text.split_inclusive('\n').skip(self.dirty_from) {
            let ops = state.0.parse_line(text, &SYNTAXES).unwrap_or_default();
            let line = &mut self.lines[self.dirty_from];
            line.spans = HighlightIterator::new(&mut state.1, &ops, text, &highlighter)
                .map(|(style, piece)| (piece.len(), color(style.foreground)))
                .collect();
            let settled = self.settle_at.is_some_and(|at| self.dirty_from >= at)
                && line.checkpoint.as_deref() == Some(&state);
            if settled {
                self.dirty_from = self.lines.len();
                return;
            }
            self.dirty_from += 1;
            let out_of_time = started.elapsed() >= budget;
            if line.checkpoint.is_some()
                || self.dirty_from.is_multiple_of(CHECKPOINT_EVERY)
                || out_of_time
            {
                line.checkpoint = Some(Box::new(state.clone()));
            }
            if out_of_time {
                return;
            }
        }
    }
}

fn find_syntax(path: &Path, text: &str) -> Option<&'static SyntaxReference> {
    let name = path.file_name()?.to_str()?;
    let extension = path.extension().and_then(|ext| ext.to_str());
    SYNTAXES
        .find_syntax_by_extension(name)
        .or_else(|| SYNTAXES.find_syntax_by_extension(extension?))
        .or_else(|| SYNTAXES.find_syntax_by_first_line(text))
}

fn color(color: Color) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

fn hash(text: &str) -> u64 {
    eframe::egui::util::hash(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOREVER: Duration = Duration::from_secs(60);

    fn highlight(name: &str) -> Highlight {
        Highlight::for_file(Path::new(name), "")
    }

    fn colors(highlight: &mut Highlight, text: &str) -> Vec<(String, Color32)> {
        highlight.sync(text);
        highlight.tokenize(text, highlight.syntax.unwrap(), FOREVER);
        assert!(!highlight.pending());
        let job = highlight.layout(text, FontId::monospace(13.0), 100.0);
        assert_eq!(job.text, text);
        job.sections
            .iter()
            .map(|section| {
                let range = section.byte_range.start.0..section.byte_range.end.0;
                (text[range].to_owned(), section.format.color)
            })
            .collect()
    }

    fn fresh(name: &str, text: &str) -> Vec<(String, Color32)> {
        colors(&mut highlight(name), text)
    }

    fn syntax_name(name: &str, text: &str) -> Option<&'static str> {
        find_syntax(Path::new(name), text).map(|syntax| syntax.name.as_str())
    }

    #[test]
    fn finds_the_syntax_by_name_extension_or_first_line() {
        assert_eq!(syntax_name("src/main.rs", ""), Some("Rust"));
        assert_eq!(syntax_name("Cargo.toml", ""), Some("TOML"));
        assert_eq!(syntax_name("a.ts", ""), Some("TypeScript"));
        assert_eq!(syntax_name("a.tsx", ""), Some("TypeScriptReact"));
        assert_eq!(syntax_name("a.scss", ""), Some("SCSS"));
        assert_eq!(syntax_name("a.PHP", ""), Some("PHP"));
        assert_eq!(syntax_name("Dockerfile", ""), Some("Dockerfile"));
        assert_eq!(
            syntax_name("run", "#!/bin/sh\n"),
            Some("Bourne Again Shell (bash)")
        );
        assert_eq!(syntax_name("notes.unknown", "plain words"), None);
    }

    #[test]
    fn a_file_without_a_syntax_is_one_color() {
        let mut highlight = highlight("notes.unknown");
        let job = highlight.layout("fn main() {}\n", FontId::monospace(13.0), 100.0);
        assert_eq!(job.sections.len(), 1);
        assert!(!highlight.pending());
    }

    #[test]
    fn code_gets_more_than_one_color() {
        let spans = fresh("a.rs", "fn main() { let x = \"hi\"; }\n");
        let keyword = spans.iter().find(|(text, _)| text == "fn").unwrap().1;
        let string = spans
            .iter()
            .find(|(text, _)| text.contains("hi"))
            .unwrap()
            .1;
        assert_ne!(keyword, string);
    }

    #[test]
    fn edits_match_a_fresh_highlight() {
        let mut highlight = highlight("a.rs");
        let steps = [
            "fn a() {}\nfn b() {}\nfn c() {}\n",
            "fn a() {}\n/* open\nfn b() {}\nfn c() {}\n",
            "fn a() {}\n/* open */\nfn b() {}\nfn c() {}\n",
            "fn a() {}\nfn c() {}\n",
            "fn a() {}\nfn c() {}",
            "",
            "let s = \"é🚀\";\r\nlet t = 1;\r\n",
        ];
        for text in steps {
            assert_eq!(colors(&mut highlight, text), fresh("a.rs", text));
        }
    }

    #[test]
    fn an_edit_reports_the_lines_it_replaced() {
        let mut highlight = highlight("a.rs");
        highlight.sync("a\nb\nc\n");
        assert_eq!(highlight.take_edit(), None);
        highlight.sync("a\nx\ny\nb\nc\n");
        let inserted = LineEdit {
            at: 1,
            removed: 0,
            added: 2,
        };
        assert_eq!(highlight.take_edit(), Some(inserted));
        highlight.sync("a\nx\ny\nB\nc\n");
        let retyped = LineEdit {
            at: 3,
            removed: 1,
            added: 1,
        };
        assert_eq!(highlight.take_edit(), Some(retyped));
        assert_eq!(highlight.take_edit(), None);
    }

    #[test]
    fn a_small_edit_stops_at_the_next_checkpoint() {
        let mut highlight = highlight("a.rs");
        let text = "fn a() {}\n".repeat(50);
        colors(&mut highlight, &text);
        let checkpoints = highlight
            .lines
            .iter()
            .filter(|line| line.checkpoint.is_some())
            .count();
        assert_eq!(checkpoints, 50 / CHECKPOINT_EVERY);
        highlight.lines[40].spans.clear();
        let edited = text.replacen("fn a", "fn b", 1);
        highlight.sync(&edited);
        highlight.tokenize(&edited, highlight.syntax.unwrap(), FOREVER);
        assert!(!highlight.pending());
        assert!(highlight.lines[40].spans.is_empty());
    }

    #[test]
    fn an_edit_restarts_from_the_checkpoint_above_it() {
        let mut highlight = highlight("a.rs");
        let text = "fn a() {}\n".repeat(50);
        colors(&mut highlight, &text);
        let edited = format!(
            "{}x\n{}",
            "fn a() {}\n".repeat(20),
            "fn a() {}\n".repeat(30)
        );
        highlight.sync(&edited);
        assert_eq!(highlight.dirty_from, 16);
        assert_eq!(colors(&mut highlight, &edited), fresh("a.rs", &edited));
    }

    #[test]
    fn an_edit_during_a_pending_pass_still_reaches_the_end() {
        let mut highlight = highlight("a.rs");
        let text = "fn a() {}\n".repeat(20);
        colors(&mut highlight, &text);
        let opened = format!("/*\n{text}");
        highlight.sync(&opened);
        highlight.tokenize(&opened, highlight.syntax.unwrap(), Duration::ZERO);
        assert!(highlight.pending());
        let edited = format!("/* x\n{text}");
        assert_eq!(colors(&mut highlight, &edited), fresh("a.rs", &edited));
    }
}
