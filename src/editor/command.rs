use std::ops::Range;
use std::path::Path;

use ropey::Rope;

use super::assist::{indent_unit, newline, trim_indent};
use super::document::{After, Applied, Document, Edit, Kind, Selection};
use super::project_tool;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    /// The ends of the caret's screen row. Only the editor knows where lines wrap, so it carries these out; elsewhere they act as the line's ends.
    RowStart,
    RowEnd,
    DocumentStart,
    DocumentEnd,
    /// Up or down by this many lines.
    Lines(isize),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Command {
    /// Moves every cursor. When the flag is set the selection is extended instead of dropped.
    Move(Motion, bool),
    Insert(String),
    Paste(String),
    Newline,
    /// Deletes each selection, or what the motion covers from a cursor with nothing selected.
    Delete(Motion),
    Indent,
    Outdent,
    ToggleComment,
    SelectAll,
    AddNextOccurrence,
    CollapseCursors,
    Undo,
    Redo,
}

/// The text Copy and Cut put on the clipboard: each selection on its own line.
pub fn selected_text(document: &Document) -> String {
    let rope = document.rope();
    let parts: Vec<String> = document
        .selections()
        .iter()
        .filter(|selection| !selection.is_empty())
        .map(|selection| rope.slice(selection.range()).to_string())
        .collect();
    parts.join("\n")
}

pub fn run(document: &mut Document, command: Command, file: &Path) -> Vec<Applied> {
    match command {
        Command::Move(motion, extend) => {
            let rope = document.rope();
            let moved = document
                .selections()
                .iter()
                .map(|selection| moved(rope, selection, motion, extend))
                .collect();
            document.set_selections(moved);
            Vec::new()
        }
        Command::Insert(text) => replace_selections(document, Kind::Typing, |_, _| text.clone()),
        Command::Paste(text) => {
            let lines: Vec<&str> = text.lines().collect();
            let spread =
                document.selections().len() > 1 && lines.len() == document.selections().len();
            replace_selections(document, Kind::Other, |index, _| {
                if spread {
                    lines[index].to_owned()
                } else {
                    text.clone()
                }
            })
        }
        Command::Newline => {
            let unit = indent_unit(document.rope());
            replace_selections(document, Kind::Other, |_, before| newline(before, &unit))
        }
        Command::Delete(motion) => {
            let rope = document.rope();
            let edits = document
                .selections()
                .iter()
                .map(|selection| {
                    let range = if selection.is_empty() {
                        let to = moved(rope, selection, motion, true).head;
                        selection.head.min(to)..selection.head.max(to)
                    } else {
                        selection.range()
                    };
                    Edit {
                        range,
                        text: String::new(),
                    }
                })
                .collect();
            document.edit(Kind::Deleting, merged(edits), After::Mapped)
        }
        Command::Indent => {
            if document.selections().iter().all(Selection::is_empty) {
                let unit = indent_unit(document.rope());
                return replace_selections(document, Kind::Typing, |_, _| unit.clone());
            }
            let unit = indent_unit(document.rope());
            let rope = document.rope();
            let edits = selected_lines(document)
                .into_iter()
                .filter(|line| line_len(rope, *line) > 0)
                .map(|line| insert(rope.line_to_char(line), &unit))
                .collect();
            document.edit(Kind::Other, edits, After::Mapped)
        }
        Command::Outdent => {
            let unit = indent_unit(document.rope());
            let rope = document.rope();
            let edits = selected_lines(document)
                .into_iter()
                .filter_map(|line| {
                    let text = rope.line(line).to_string();
                    let indent = text.len() - trim_indent(&text).len();
                    let remove = if text.starts_with('\t') {
                        1
                    } else {
                        indent.min(unit.len())
                    };
                    let start = rope.line_to_char(line);
                    (remove > 0).then(|| remove_range(start..start + remove))
                })
                .collect();
            document.edit(Kind::Other, edits, After::Mapped)
        }
        Command::ToggleComment => match comment_token(file) {
            Some(token) => toggle_comment(document, token),
            None => Vec::new(),
        },
        Command::SelectAll => {
            let end = document.rope().len_chars();
            document.set_selections(vec![Selection::new(0, end)]);
            Vec::new()
        }
        Command::AddNextOccurrence => {
            add_next_occurrence(document);
            Vec::new()
        }
        Command::CollapseCursors => {
            let primary = document.primary();
            document.set_selections(vec![Selection::caret(primary.head)]);
            Vec::new()
        }
        Command::Undo => document.undo(),
        Command::Redo => document.redo(),
    }
}

/// The line of a character offset and its column in characters.
pub fn line_column(rope: &Rope, at: usize) -> (usize, usize) {
    let line = rope.char_to_line(at);
    (line, at - rope.line_to_char(line))
}

/// The character offset of a column on a line, stopping at the line's end.
pub fn at_column(rope: &Rope, line: usize, column: usize) -> usize {
    rope.line_to_char(line) + column.min(line_len(rope, line))
}

pub fn line_len(rope: &Rope, line: usize) -> usize {
    let text = rope.line(line);
    let mut len = text.len_chars();
    while len > 0 && matches!(text.char(len - 1), '\n' | '\r') {
        len -= 1;
    }
    len
}

/// The word around a position, for double-click and for selecting the next occurrence.
pub fn word_at(rope: &Rope, at: usize) -> Range<usize> {
    let class = |index: usize| rope.get_char(index).map(class);
    let before = at.checked_sub(1).and_then(class);
    let wanted = match (class(at), before) {
        (Some(Class::Word), _) | (_, Some(Class::Word)) => Some(Class::Word),
        (here, before) => here.or(before),
    };
    let (mut start, mut end) = (at, at);
    while start > 0 && class(start - 1) == wanted {
        start -= 1;
    }
    while class(end).is_some() && class(end) == wanted {
        end += 1;
    }
    start..end
}

/// Each selection is replaced by the text `with` returns for it, given the selection's index and the start of its line up to the selection.
fn replace_selections(
    document: &mut Document,
    kind: Kind,
    with: impl Fn(usize, &str) -> String,
) -> Vec<Applied> {
    let rope = document.rope();
    let edits = document
        .selections()
        .iter()
        .enumerate()
        .map(|(index, selection)| {
            let range = selection.range();
            let line_start = rope.line_to_char(rope.char_to_line(range.start));
            let before = rope.slice(line_start..range.start).to_string();
            Edit {
                text: with(index, &before),
                range,
            }
        })
        .collect();
    document.edit(kind, edits, After::Carets)
}

pub(crate) fn moved(rope: &Rope, selection: &Selection, motion: Motion, extend: bool) -> Selection {
    let head = selection.head;
    let (line, column) = line_column(rope, head);
    let collapse = !extend && !selection.is_empty();
    let mut goal = None;
    let to = match motion {
        Motion::Left if collapse => selection.range().start,
        Motion::Right if collapse => selection.range().end,
        Motion::Left => {
            let crlf = head >= 2 && rope.char(head - 1) == '\n' && rope.char(head - 2) == '\r';
            head.saturating_sub(if crlf { 2 } else { 1 })
        }
        Motion::Right => {
            let crlf = rope.get_char(head) == Some('\r') && rope.get_char(head + 1) == Some('\n');
            (head + if crlf { 2 } else { 1 }).min(rope.len_chars())
        }
        Motion::Up => vertical(rope, selection, -1, &mut goal),
        Motion::Down => vertical(rope, selection, 1, &mut goal),
        Motion::Lines(lines) => vertical(rope, selection, lines, &mut goal),
        Motion::WordLeft => {
            let mut at = head;
            while at > 0 && class(rope.char(at - 1)) == Class::Space {
                at -= 1;
            }
            word_at(rope, at.saturating_sub(1)).start.min(at)
        }
        Motion::WordRight => {
            let mut at = head;
            while rope.get_char(at).is_some_and(|c| class(c) == Class::Space) {
                at += 1;
            }
            word_at(rope, at).end
        }
        Motion::LineStart | Motion::RowStart => {
            let text = rope.line(line);
            let indent = text.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
            let first = if column == indent { 0 } else { indent };
            rope.line_to_char(line) + first
        }
        Motion::LineEnd | Motion::RowEnd => rope.line_to_char(line) + line_len(rope, line),
        Motion::DocumentStart => 0,
        Motion::DocumentEnd => rope.len_chars(),
    };
    Selection {
        anchor: if extend { selection.anchor } else { to },
        head: to,
        goal,
        after_wrap: false,
    }
}

fn vertical(rope: &Rope, selection: &Selection, lines: isize, goal: &mut Option<usize>) -> usize {
    let (line, column) = line_column(rope, selection.head);
    let column = selection.goal.unwrap_or(column);
    let last = rope.len_lines() - 1;
    let Some(target) = line
        .checked_add_signed(lines)
        .filter(|target| *target <= last)
    else {
        return if lines < 0 { 0 } else { rope.len_chars() };
    };
    *goal = Some(column);
    at_column(rope, target, column)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Class {
    Space,
    Word,
    Other,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Other
    }
}

/// The lines any selection touches, without a line a selection merely ends at the start of.
fn selected_lines(document: &Document) -> Vec<usize> {
    let rope = document.rope();
    let mut lines = Vec::new();
    for selection in document.selections() {
        let range = selection.range();
        let first = rope.char_to_line(range.start);
        let mut last = rope.char_to_line(range.end);
        if last > first && range.end == rope.line_to_char(last) {
            last -= 1;
        }
        let from = lines
            .last()
            .map_or(first, |seen: &usize| first.max(seen + 1));
        lines.extend(from..=last);
    }
    lines
}

fn toggle_comment(document: &mut Document, token: &str) -> Vec<Applied> {
    let rope = document.rope();
    let lines: Vec<(usize, String)> = selected_lines(document)
        .into_iter()
        .map(|line| (line, rope.line(line).to_string()))
        .filter(|(_, text)| !text.trim().is_empty())
        .collect();
    let indent = |text: &str| text.chars().count() - trim_indent(text).chars().count();
    let commented = lines
        .iter()
        .all(|(_, text)| trim_indent(text).starts_with(token));
    let column = lines
        .iter()
        .map(|(_, text)| indent(text))
        .min()
        .unwrap_or(0);
    let edits = lines
        .iter()
        .map(|(line, text)| {
            let start = rope.line_to_char(*line);
            if !commented {
                return insert(start + column, &format!("{token} "));
            }
            let at = start + indent(text);
            let spaced = trim_indent(text)[token.len()..].starts_with(' ');
            remove_range(at..at + token.chars().count() + usize::from(spaced))
        })
        .collect();
    document.edit(Kind::Other, edits, After::Mapped)
}

/// The marker that comments out one line, for the languages that have one.
fn comment_token(file: &Path) -> Option<&'static str> {
    Some(match project_tool::extension(file)?.as_str() {
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "php" | "rs" | "scss" => "//",
        "sh" | "bash" | "zsh" | "yaml" | "yml" | "toml" | "py" | "rb" => "#",
        _ => return None,
    })
}

/// With nothing selected, selects the word at the cursor. Otherwise adds a cursor on the next place the selected text appears, wrapping to the top.
fn add_next_occurrence(document: &mut Document) {
    let primary = document.primary();
    if primary.is_empty() {
        let word = word_at(document.rope(), primary.head);
        let mut selections = document.selections().to_vec();
        selections.remove(document.primary_index());
        selections.push(Selection::new(word.start, word.end));
        document.set_selections(selections);
        return;
    }
    let range = primary.range();
    let wanted = document.rope().slice(range.clone()).to_string();
    let from = document.rope().char_to_byte(range.end);
    let text = document.text();
    let found = text[from..]
        .find(&wanted)
        .map(|at| from + at)
        .or_else(|| text.find(&wanted));
    let Some(byte) = found else {
        return;
    };
    let start = document.rope().byte_to_char(byte);
    let mut selections = document.selections().to_vec();
    selections.push(Selection::new(start, start + range.len()));
    document.set_selections(selections);
}

/// Deletions from neighbouring cursors can overlap, and edits must not.
fn merged(mut edits: Vec<Edit>) -> Vec<Edit> {
    edits.sort_by_key(|edit| edit.range.start);
    let mut merged: Vec<Edit> = Vec::with_capacity(edits.len());
    for edit in edits {
        match merged.last_mut() {
            Some(last) if edit.range.start < last.range.end => {
                last.range.end = last.range.end.max(edit.range.end);
            }
            _ => merged.push(edit),
        }
    }
    merged
}

fn insert(at: usize, text: &str) -> Edit {
    Edit {
        range: at..at,
        text: text.to_owned(),
    }
}

fn remove_range(range: Range<usize>) -> Edit {
    Edit {
        range,
        text: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str, selections: &[(usize, usize)]) -> Document {
        let mut document = Document::new(text);
        let selections = selections.iter().map(|(a, h)| Selection::new(*a, *h));
        document.set_selections(selections.collect());
        document
    }

    fn after(
        text: &str,
        selections: &[(usize, usize)],
        commands: &[Command],
    ) -> (String, Vec<(usize, usize)>) {
        let mut document = document(text, selections);
        for command in commands {
            run(&mut document, command.clone(), Path::new("a.js"));
        }
        let selections = document.selections().iter().map(|s| (s.anchor, s.head));
        let selections = selections.collect();
        (document.text().to_owned(), selections)
    }

    fn head(text: &str, at: usize, motion: Motion) -> usize {
        after(text, &[(at, at)], &[Command::Move(motion, false)]).1[0].1
    }

    #[test]
    fn horizontal_motions_cross_lines_and_respect_windows_line_endings() {
        assert_eq!(head("ab\ncd", 2, Motion::Right), 3);
        assert_eq!(head("ab\ncd", 3, Motion::Left), 2);
        assert_eq!(head("ab\r\ncd", 2, Motion::Right), 4);
        assert_eq!(head("ab\r\ncd", 4, Motion::Left), 2);
        assert_eq!(head("ab", 0, Motion::Left), 0);
        assert_eq!(head("ab", 2, Motion::Right), 2);
    }

    #[test]
    fn moving_without_shift_collapses_a_selection_to_its_edge() {
        let left = after("hello", &[(1, 4)], &[Command::Move(Motion::Left, false)]);
        assert_eq!(left.1, [(1, 1)]);
        let right = after("hello", &[(4, 1)], &[Command::Move(Motion::Right, false)]);
        assert_eq!(right.1, [(4, 4)]);
        let extended = after("hello", &[(1, 4)], &[Command::Move(Motion::Right, true)]);
        assert_eq!(extended.1, [(1, 5)]);
    }

    #[test]
    fn vertical_motion_remembers_its_column_through_short_lines() {
        let down = Command::Move(Motion::Down, false);
        let moved = after(
            "abcdef\nx\nabcdef",
            &[(5, 5)],
            &[down.clone(), down.clone()],
        );
        assert_eq!(moved.1, [(14, 14)]);
        assert_eq!(head("ab\ncd", 4, Motion::Down), 5);
        assert_eq!(head("ab\ncd", 1, Motion::Up), 0);
        assert_eq!(head("a\nb\nc\nd", 0, Motion::Lines(2)), 4);
    }

    #[test]
    fn word_motions_stop_at_word_edges() {
        let text = "let foo_bar = baz();";
        assert_eq!(head(text, 0, Motion::WordRight), 3);
        assert_eq!(head(text, 3, Motion::WordRight), 11);
        assert_eq!(head(text, 11, Motion::WordLeft), 4);
        assert_eq!(head(text, 20, Motion::WordLeft), 17);
        assert_eq!(head(text, 0, Motion::WordLeft), 0);
        assert_eq!(head(text, 20, Motion::WordRight), 20);
        assert_eq!(word_at(&Rope::from_str(text), 6), 4..11);
        assert_eq!(word_at(&Rope::from_str(text), 11), 4..11);
    }

    #[test]
    fn line_start_goes_to_the_indentation_then_the_margin() {
        assert_eq!(head("    ab", 6, Motion::LineStart), 4);
        assert_eq!(head("    ab", 4, Motion::LineStart), 0);
        assert_eq!(head("    ab", 0, Motion::LineStart), 4);
        assert_eq!(head("ab\r\ncd", 0, Motion::LineEnd), 2);
        assert_eq!(head("ab\ncd", 3, Motion::DocumentEnd), 5);
    }

    #[test]
    fn deleting_removes_the_selection_or_what_the_motion_covers() {
        let delete = |motion| [Command::Delete(motion)];
        assert_eq!(after("abc", &[(2, 2)], &delete(Motion::Left)).0, "ac");
        assert_eq!(after("abc", &[(1, 1)], &delete(Motion::Right)).0, "ac");
        assert_eq!(after("abc", &[(0, 2)], &delete(Motion::Left)).0, "c");
        assert_eq!(
            after("foo bar", &[(7, 7)], &delete(Motion::WordLeft)).0,
            "foo "
        );
        assert_eq!(
            after("  foo bar", &[(6, 6)], &delete(Motion::LineStart)).0,
            "  bar"
        );
        assert_eq!(after("a\r\nb", &[(3, 3)], &delete(Motion::Left)).0, "ab");
        let both = after("abc", &[(1, 1), (2, 2)], &delete(Motion::Left));
        assert_eq!(both, ("c".to_owned(), vec![(0, 0)]));
    }

    #[test]
    fn enter_indents_like_the_line_above() {
        let enter = [Command::Newline];
        assert_eq!(
            after("  if (x) {", &[(10, 10)], &enter).0,
            "  if (x) {\n    "
        );
        assert_eq!(after("\ta();", &[(5, 5)], &enter).0, "\ta();\n\t");
        assert_eq!(after("ab", &[(1, 1)], &enter).0, "a\nb");
    }

    #[test]
    fn tab_indents_selected_lines_and_shift_tab_undoes_it() {
        let text = "a {\n  b\n\n  c\n  d();\n}";
        let indented = after(text, &[(4, 12)], &[Command::Indent]);
        assert_eq!(indented.0, "a {\n    b\n\n    c\n  d();\n}");
        assert_eq!(indented.1, [(6, 16)]);
        let back = after(text, &[(4, 12)], &[Command::Indent, Command::Outdent]);
        assert_eq!(back.0, text);
        assert_eq!(after("\tx", &[(0, 2)], &[Command::Outdent]).0, "x");
        let typed = after("a {\n  b\n}", &[(1, 1)], &[Command::Indent]);
        assert_eq!(typed.0, "a   {\n  b\n}");
    }

    #[test]
    fn comments_toggle_on_the_selected_lines() {
        let text = "  a();\n\n    b();\n";
        let commented = after(text, &[(0, 16)], &[Command::ToggleComment]);
        assert_eq!(commented.0, "  // a();\n\n  //   b();\n");
        let restored = after(&commented.0, &[(0, 22)], &[Command::ToggleComment]);
        assert_eq!(restored.0, text);
        let mut plain = document("a", &[(0, 0)]);
        assert!(run(&mut plain, Command::ToggleComment, Path::new("a.txt")).is_empty());
    }

    #[test]
    fn next_occurrence_selects_the_word_then_adds_cursors() {
        let next = Command::AddNextOccurrence;
        let text = "foo bar foo baz foo";
        assert_eq!(
            after(text, &[(1, 1)], std::slice::from_ref(&next)).1,
            [(0, 3)]
        );
        let two = after(text, &[(1, 1)], &[next.clone(), next.clone()]);
        assert_eq!(two.1, [(0, 3), (8, 11)]);
        let all = [next.clone(), next.clone(), next.clone(), next.clone()];
        assert_eq!(after(text, &[(9, 9)], &all).1, [(0, 3), (8, 11), (16, 19)]);
        let typed = after(
            text,
            &[(1, 1)],
            &[next.clone(), next, Command::Insert("x".into())],
        );
        assert_eq!(typed.0, "x bar x baz foo");
    }

    #[test]
    fn paste_spreads_matching_lines_over_the_cursors() {
        let spread = after("a\nb", &[(1, 1), (3, 3)], &[Command::Paste("1\n2".into())]);
        assert_eq!(spread.0, "a1\nb2");
        let same = after("a\nb", &[(1, 1), (3, 3)], &[Command::Paste("x".into())]);
        assert_eq!(same.0, "ax\nbx");
    }

    #[test]
    fn copy_joins_the_selections() {
        let document = document("one two three", &[(0, 3), (5, 5), (8, 13)]);
        assert_eq!(selected_text(&document), "one\nthree");
    }

    #[test]
    fn select_all_collapse_undo_and_redo() {
        let commands = [
            Command::SelectAll,
            Command::Insert("x".into()),
            Command::Undo,
        ];
        assert_eq!(
            after("abc", &[(1, 1)], &commands),
            ("abc".to_owned(), vec![(0, 3)])
        );
        let redone = after(
            "abc",
            &[(1, 1)],
            &[commands.as_slice(), &[Command::Redo]].concat(),
        );
        assert_eq!(redone.0, "x");
        let collapsed = after("abc", &[(0, 0), (2, 2)], &[Command::CollapseCursors]);
        assert_eq!(collapsed.1, [(2, 2)]);
    }
}
