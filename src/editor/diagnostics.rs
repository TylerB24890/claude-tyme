use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Severity {
    Warning,
    Error,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Diagnostic {
    pub source: &'static str,
    pub severity: Severity,
    /// Counted from zero.
    pub line: usize,
    /// Counted from zero in UTF-16 units, as ESLint and language servers report them. None marks the whole line.
    pub columns: Option<Range<usize>>,
    pub message: String,
}

impl Diagnostic {
    pub fn failure(source: &'static str, reason: &str) -> Diagnostic {
        Diagnostic {
            source,
            severity: Severity::Error,
            line: 0,
            columns: None,
            message: format!("{source} couldn't run: {reason}"),
        }
    }
}

/// Replaces what one source reported and leaves the other sources' entries alone.
pub fn replace(all: &mut Vec<Diagnostic>, source: &str, found: Vec<Diagnostic>) {
    all.retain(|diagnostic| diagnostic.source != source);
    all.extend(found);
    all.sort_by_key(|diagnostic| {
        (
            diagnostic.line,
            diagnostic.columns.as_ref().map(|c| c.start),
        )
    });
}

pub fn on_line(all: &[Diagnostic], line: usize) -> &[Diagnostic] {
    let start = all.partition_point(|diagnostic| diagnostic.line < line);
    let end = all.partition_point(|diagnostic| diagnostic.line <= line);
    &all[start..end]
}

pub fn next_after(all: &[Diagnostic], line: Option<usize>) -> Option<&Diagnostic> {
    let below = all
        .iter()
        .find(|diagnostic| line.is_some_and(|line| diagnostic.line > line));
    below.or(all.first())
}

/// The character offset of a line and UTF-16 column, which is how the editor addresses its cursor.
pub fn char_index(text: &str, line: usize, column: usize) -> usize {
    let mut index = 0;
    for (number, content) in text.split('\n').enumerate() {
        if number == line {
            let mut units = 0;
            let before = content.chars().take_while(|c| {
                units += c.len_utf16();
                units <= column
            });
            return index + before.count();
        }
        index += content.chars().count() + 1;
    }
    index - 1
}

pub fn fix_prompt(file: &std::path::Path, all: &[Diagnostic]) -> String {
    let mut prompt = format!("Fix these problems in {}:\n", file.display());
    for diagnostic in all {
        let (line, source, message) = (diagnostic.line + 1, diagnostic.source, &diagnostic.message);
        prompt.push_str(&format!("- line {line}: {message} [{source}]\n"));
    }
    prompt
}

pub fn worst(found: &[Diagnostic]) -> Option<Severity> {
    found.iter().map(|diagnostic| diagnostic.severity).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(source: &'static str, line: usize, severity: Severity) -> Diagnostic {
        Diagnostic {
            source,
            severity,
            line,
            columns: None,
            message: String::new(),
        }
    }

    #[test]
    fn replace_swaps_one_source_and_keeps_line_order() {
        let mut all = vec![diagnostic("eslint", 4, Severity::Error)];
        replace(
            &mut all,
            "ts",
            vec![
                diagnostic("ts", 9, Severity::Error),
                diagnostic("ts", 1, Severity::Warning),
            ],
        );
        replace(
            &mut all,
            "eslint",
            vec![diagnostic("eslint", 5, Severity::Warning)],
        );
        let lines: Vec<(usize, &str)> = all.iter().map(|d| (d.line, d.source)).collect();
        assert_eq!(lines, [(1, "ts"), (5, "eslint"), (9, "ts")]);
    }

    #[test]
    fn next_after_wraps_to_the_first() {
        let all = vec![
            diagnostic("a", 1, Severity::Warning),
            diagnostic("a", 7, Severity::Warning),
        ];
        assert_eq!(next_after(&all, None).unwrap().line, 1);
        assert_eq!(next_after(&all, Some(1)).unwrap().line, 7);
        assert_eq!(next_after(&all, Some(7)).unwrap().line, 1);
        assert!(next_after(&[], Some(0)).is_none());
    }

    #[test]
    fn char_index_counts_characters_not_bytes_or_utf16_units() {
        let text = "é🚀x\nab\n";
        assert_eq!(char_index(text, 0, 0), 0);
        assert_eq!(char_index(text, 0, 1), 1);
        assert_eq!(char_index(text, 0, 3), 2);
        assert_eq!(char_index(text, 0, 99), 3);
        assert_eq!(char_index(text, 1, 1), 5);
        assert_eq!(char_index(text, 9, 0), text.chars().count());
    }

    #[test]
    fn fix_prompt_lists_each_problem_with_its_line() {
        let mut all = vec![diagnostic("eslint", 4, Severity::Error)];
        all[0].message = "Unexpected var.".into();
        assert_eq!(
            fix_prompt(std::path::Path::new("/p/a.js"), &all),
            "Fix these problems in /p/a.js:\n- line 5: Unexpected var. [eslint]\n"
        );
    }

    #[test]
    fn on_line_finds_every_entry_of_that_line() {
        let all = vec![
            diagnostic("a", 1, Severity::Warning),
            diagnostic("a", 3, Severity::Warning),
            diagnostic("b", 3, Severity::Error),
            diagnostic("a", 7, Severity::Warning),
        ];
        assert_eq!(on_line(&all, 3).len(), 2);
        assert_eq!(worst(on_line(&all, 3)), Some(Severity::Error));
        assert!(on_line(&all, 2).is_empty());
        assert_eq!(worst(on_line(&all, 2)), None);
    }
}
