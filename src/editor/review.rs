use std::ops::Range;

use ropey::Rope;

use crate::changes::{DiffRow, LineKind};

/// Where a comment sits: a line of the new file, or of the old one for a removed line, so it stays on its code when the diff is read again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineRef {
    pub line: usize,
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub from: LineRef,
    pub to: LineRef,
    pub text: String,
}

pub fn line_ref(row: &DiffRow) -> Option<LineRef> {
    Some(LineRef {
        line: row.line?,
        removed: row.kind == LineKind::Removed,
    })
}

/// The diff rows a comment covers, or None once its lines are gone from the diff.
pub fn rows_of(comment: &Comment, rows: &[DiffRow]) -> Option<Range<usize>> {
    let find = |wanted: LineRef| rows.iter().position(|row| line_ref(row) == Some(wanted));
    let (from, to) = (find(comment.from)?, find(comment.to)?);
    Some(from.min(to)..from.max(to) + 1)
}

/// The lines a comment is on, such as "Lines 4-6" or "Removed line 5".
pub fn place(comment: &Comment) -> String {
    let (from, to) = (comment.from.line, comment.to.line);
    let (first, last) = (from.min(to), from.max(to));
    match (comment.from.removed && comment.to.removed, first == last) {
        (true, true) => format!("Removed line {first}"),
        (true, false) => format!("Removed lines {first}-{last}"),
        (false, true) => format!("Line {first}"),
        (false, false) => format!("Lines {first}-{last}"),
    }
}

/// The start of the first line a comment covers, trimmed.
pub fn code(comment: &Comment, rows: &[DiffRow], text: &Rope) -> Option<String> {
    rows_of(comment, rows)
        .and_then(|covered| text.get_line(covered.start))
        .map(|line| line.to_string().trim().chars().take(80).collect::<String>())
        .filter(|code| !code.is_empty())
}

/// One message for Claude: each comment with the line it is on and the code there.
pub fn prompt(label: &str, comments: &[Comment], rows: &[DiffRow], text: &Rope) -> String {
    let mut message = format!("Review comments on {label}:");
    for comment in comments {
        let quoted = code(comment, rows, text)
            .map(|code| format!(" (`{code}`)"))
            .unwrap_or_default();
        message.push_str(&format!("\n\n{}{quoted}: {}", place(comment), comment.text));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kind: LineKind, line: Option<usize>) -> DiffRow {
        DiffRow { kind, line }
    }

    fn at(line: usize, removed: bool) -> LineRef {
        LineRef { line, removed }
    }

    #[test]
    fn a_comment_follows_its_lines_when_the_diff_is_read_again() {
        let comment = Comment {
            from: at(11, true),
            to: at(11, false),
            text: "why?".into(),
        };
        let before = [
            row(LineKind::Hunk, None),
            row(LineKind::Context, Some(10)),
            row(LineKind::Removed, Some(11)),
            row(LineKind::Added, Some(11)),
        ];
        assert_eq!(rows_of(&comment, &before), Some(2..4));
        let after = [
            row(LineKind::Hunk, None),
            row(LineKind::Added, Some(3)),
            row(LineKind::Hunk, None),
            row(LineKind::Context, Some(10)),
            row(LineKind::Removed, Some(11)),
            row(LineKind::Added, Some(11)),
        ];
        assert_eq!(rows_of(&comment, &after), Some(4..6));
        assert_eq!(rows_of(&comment, &after[..3]), None);
    }

    #[test]
    fn the_prompt_names_each_line_and_quotes_its_code() {
        let rows = [
            row(LineKind::Hunk, None),
            row(LineKind::Context, Some(4)),
            row(LineKind::Removed, Some(5)),
            row(LineKind::Removed, Some(6)),
        ];
        let text = Rope::from_str("@@ -4,3 +4 @@\n    let total = 1;\nold();\nolder();");
        let comments = [
            Comment {
                from: at(4, false),
                to: at(4, false),
                text: "rename this".into(),
            },
            Comment {
                from: at(5, true),
                to: at(6, true),
                text: "why remove these?".into(),
            },
        ];
        assert_eq!(
            prompt("src/a.rs", &comments, &rows, &text),
            "Review comments on src/a.rs:\n\n\
             Line 4 (`let total = 1;`): rename this\n\n\
             Removed lines 5-6 (`old();`): why remove these?"
        );
    }
}
