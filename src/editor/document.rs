use std::ops::Range;
use std::time::{Duration, Instant};

use ropey::Rope;

const TYPING_PAUSE: Duration = Duration::from_millis(800);
const CHANGE_LOG_LIMIT: usize = 512;

/// One replacement as a language server takes it: the replaced range as lines and UTF-16 columns in the text before the change, and the new text.
#[derive(Clone, PartialEq, Debug)]
pub struct TextChange {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub text: String,
}

/// A cursor, or a selected range when the anchor and head differ. Positions are character offsets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// The column vertical movement aims for, kept while moving through shorter lines.
    pub goal: Option<usize>,
    /// A wrap boundary is both the end of one screen row and the start of the next; set when the caret is at the start of the next.
    pub after_wrap: bool,
}

impl Selection {
    pub fn caret(at: usize) -> Selection {
        Selection::new(at, at)
    }

    pub fn new(anchor: usize, head: usize) -> Selection {
        Selection {
            anchor,
            head,
            goal: None,
            after_wrap: false,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

/// What an edit did to the text, in the units the syntax highlighter (bytes) and line-based marks (lines) work in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Applied {
    pub byte: usize,
    pub bytes_removed: usize,
    pub bytes_inserted: usize,
    pub line: usize,
    pub lines_removed: usize,
    pub lines_added: usize,
}

/// Where the cursors go after an edit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum After {
    /// Each cursor lands after the text its own edit inserted. Needs one edit per cursor.
    Carets,
    /// Cursors stay on the text they were on.
    Mapped,
}

/// Consecutive edits of the same kind made without pausing undo as one step.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone, Debug)]
struct Change {
    at: usize,
    removed: String,
    inserted: String,
}

struct Step {
    changes: Vec<Change>,
    before: (Vec<Selection>, usize),
    after: (Vec<Selection>, usize),
    kind: Kind,
    at: Instant,
}

pub struct Document {
    rope: Rope,
    /// Kept in text order, merged where they overlap, and never empty.
    selections: Vec<Selection>,
    primary: usize,
    revision: u64,
    undo: Vec<Step>,
    redo: Vec<Step>,
    text: Option<String>,
    /// Every change since the log was last taken, or None once there were too many to be worth replaying.
    changes: Option<Vec<TextChange>>,
}

impl Document {
    pub fn new(text: &str) -> Document {
        Document {
            rope: Rope::from_str(text),
            selections: vec![Selection::caret(0)],
            primary: 0,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            text: None,
            changes: Some(Vec::new()),
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Counts changes to the text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The whole text as one string, built once per revision for the tools that need it that way.
    pub fn text(&mut self) -> &str {
        let rope = &self.rope;
        self.text.get_or_insert_with(|| rope.to_string())
    }

    /// The changes since this was last called, for telling a language server only what changed. None means the whole text has to be sent instead.
    pub fn take_changes(&mut self) -> Option<Vec<TextChange>> {
        self.changes.replace(Vec::new())
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// The cursor the view follows: the one placed or added last.
    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    /// Replaces the cursors. The last one given becomes the primary.
    pub fn set_selections(&mut self, selections: Vec<Selection>) {
        let primary = selections.len().saturating_sub(1);
        self.place(selections, primary);
    }

    fn place(&mut self, selections: Vec<Selection>, primary: usize) {
        let len = self.rope.len_chars();
        let head = selections
            .get(primary)
            .map(|selection| selection.head.min(len));
        self.selections = normalized(selections, len);
        let holds = |selection: &Selection| {
            head.is_some_and(|head| selection.head == head || selection.range().contains(&head))
        };
        let last = self.selections.len() - 1;
        self.primary = self.selections.iter().position(holds).unwrap_or(last);
    }

    pub fn edit(&mut self, kind: Kind, mut edits: Vec<Edit>, after: After) -> Vec<Applied> {
        let no_op = |edit: &Edit| edit.range.is_empty() && edit.text.is_empty();
        if edits.iter().all(no_op) {
            return Vec::new();
        }
        edits.sort_by_key(|edit| edit.range.start);
        let before = (self.selections.clone(), self.primary);
        let mapped: Vec<Selection> = self
            .selections
            .iter()
            .map(|selection| {
                Selection::new(map(&edits, selection.anchor), map(&edits, selection.head))
            })
            .collect();
        let mut changes = Vec::with_capacity(edits.len());
        let mut applied = Vec::with_capacity(edits.len());
        let mut carets = Vec::with_capacity(edits.len());
        let mut shift = 0isize;
        for edit in edits {
            let start = edit.range.start.wrapping_add_signed(shift);
            if no_op(&edit) {
                carets.push(Selection::caret(start));
                continue;
            }
            let end = edit.range.end.wrapping_add_signed(shift);
            let inserted = edit.text.chars().count();
            let removed = self.rope.slice(start..end).to_string();
            applied.push(self.replace(start..end, &edit.text));
            carets.push(Selection::caret(start + inserted));
            shift += inserted as isize - (end - start) as isize;
            changes.push(Change {
                at: start,
                removed,
                inserted: edit.text,
            });
        }
        let selections = match after {
            After::Carets => carets,
            After::Mapped => mapped,
        };
        let primary = self.primary.min(selections.len() - 1);
        self.place(selections, primary);
        self.record(Step {
            changes,
            before,
            after: (self.selections.clone(), self.primary),
            kind,
            at: Instant::now(),
        });
        applied
    }

    /// Replaces the whole text as one edit of only the part that differs, so undo, cursors and highlighting survive a reload or a formatter.
    pub fn set_text(&mut self, text: &str) -> Vec<Applied> {
        let old = self.rope.len_chars();
        let new = text.chars().count();
        let prefix = self
            .rope
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let limit = old.min(new) - prefix;
        let mut tail = self.rope.chars_at(old);
        let suffix = text
            .chars()
            .rev()
            .take(limit)
            .take_while(|c| tail.prev() == Some(*c))
            .count();
        let middle: String = text
            .chars()
            .skip(prefix)
            .take(new - prefix - suffix)
            .collect();
        let edit = Edit {
            range: prefix..old - suffix,
            text: middle,
        };
        self.edit(Kind::Other, vec![edit], After::Mapped)
    }

    pub fn undo(&mut self) -> Vec<Applied> {
        let Some(step) = self.undo.pop() else {
            return Vec::new();
        };
        let mut applied = Vec::with_capacity(step.changes.len());
        for change in step.changes.iter().rev() {
            let end = change.at + change.inserted.chars().count();
            applied.push(self.replace(change.at..end, &change.removed));
        }
        (self.selections, self.primary) = step.before.clone();
        self.redo.push(step);
        applied
    }

    pub fn redo(&mut self) -> Vec<Applied> {
        let Some(step) = self.redo.pop() else {
            return Vec::new();
        };
        let mut applied = Vec::with_capacity(step.changes.len());
        for change in &step.changes {
            let end = change.at + change.removed.chars().count();
            applied.push(self.replace(change.at..end, &change.inserted));
        }
        (self.selections, self.primary) = step.after.clone();
        self.undo.push(step);
        applied
    }

    fn record(&mut self, step: Step) {
        self.redo.clear();
        let merges = step.kind != Kind::Other
            && self.undo.last().is_some_and(|last| {
                last.kind == step.kind
                    && last.after == step.before
                    && step.at.duration_since(last.at) < TYPING_PAUSE
            });
        match self.undo.last_mut() {
            Some(last) if merges => {
                last.changes.extend(step.changes);
                last.after = step.after;
                last.at = step.at;
            }
            _ => self.undo.push(step),
        }
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> Applied {
        let rope = &mut self.rope;
        let byte = rope.char_to_byte(range.start);
        let bytes_removed = rope.char_to_byte(range.end) - byte;
        let first = rope.char_to_line(range.start);
        let last = rope.char_to_line(range.end);
        let whole_lines = range.start == rope.line_to_char(first)
            && (range.is_empty() || range.end == rope.line_to_char(last))
            && (text.is_empty() || text.ends_with('\n'));
        let appended = range.is_empty() && text.starts_with('\n') && at_line_end(rope, range.start);
        match &mut self.changes {
            Some(log) if log.len() < CHANGE_LOG_LIMIT => log.push(TextChange {
                start: position(rope, range.start),
                end: position(rope, range.end),
                text: text.to_owned(),
            }),
            _ => self.changes = None,
        }
        rope.remove(range.clone());
        rope.insert(range.start, text);
        let end_line = rope.char_to_line(range.start + text.chars().count());
        self.revision += 1;
        self.text = None;
        let (line, lines_removed, lines_added) = if whole_lines {
            (first, last - first, end_line - first)
        } else if appended {
            (first + 1, 0, end_line - first)
        } else {
            (first, last - first + 1, end_line - first + 1)
        };
        Applied {
            byte,
            bytes_removed,
            bytes_inserted: text.len(),
            line,
            lines_removed,
            lines_added,
        }
    }
}

fn at_line_end(rope: &Rope, at: usize) -> bool {
    matches!(rope.get_char(at), None | Some('\n' | '\r'))
}

/// Where a position in the text before the edits ends up after them.
/// Where a line moves when `removed` lines at `at` are replaced by `added`, or None when the line itself was replaced.
pub fn shifted_line(line: usize, at: usize, removed: usize, added: usize) -> Option<usize> {
    if line < at {
        Some(line)
    } else if line < at + removed {
        None
    } else {
        Some(line - removed + added)
    }
}

/// The character offset of a line and UTF-16 column, which is how the editor addresses its cursor. A line past the end means the last one.
pub fn char_index(rope: &Rope, line: usize, column: usize) -> usize {
    let line = line.min(rope.len_lines() - 1);
    let mut units = 0;
    let before = rope.line(line).chars().take_while(|c| {
        units += c.len_utf16();
        units <= column && !matches!(c, '\n' | '\r')
    });
    rope.line_to_char(line) + before.count()
}

/// The line and UTF-16 column of a character offset, which is how language servers address text.
pub fn position(rope: &Rope, at: usize) -> (usize, usize) {
    let line = rope.char_to_line(at);
    let before = rope.slice(rope.line_to_char(line)..at);
    (line, before.chars().map(char::len_utf16).sum())
}

fn map(edits: &[Edit], position: usize) -> usize {
    let mut shift = 0isize;
    for edit in edits {
        let inserted = edit.text.chars().count();
        if position < edit.range.start {
            break;
        }
        if position < edit.range.end || (edit.range.is_empty() && position == edit.range.start) {
            return (edit.range.start + inserted).wrapping_add_signed(shift);
        }
        shift += inserted as isize - edit.range.len() as isize;
    }
    position.wrapping_add_signed(shift)
}

/// Sorted, clamped to the text, and merged where they touch or overlap.
fn normalized(mut selections: Vec<Selection>, len: usize) -> Vec<Selection> {
    for selection in &mut selections {
        selection.anchor = selection.anchor.min(len);
        selection.head = selection.head.min(len);
    }
    selections.sort_by_key(|selection| selection.range().start);
    let mut merged: Vec<Selection> = Vec::with_capacity(selections.len());
    for selection in selections {
        match merged.last_mut() {
            Some(last)
                if selection.range().start < last.range().end
                    || selection.range() == last.range() =>
            {
                let range = last.range().start..last.range().end.max(selection.range().end);
                let forward = last.head >= last.anchor;
                *last = if forward {
                    Selection::new(range.start, range.end)
                } else {
                    Selection::new(range.end, range.start)
                };
            }
            _ => merged.push(selection),
        }
    }
    if merged.is_empty() {
        merged.push(Selection::caret(0));
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_index_counts_characters_not_bytes_or_utf16_units() {
        let rope = Rope::from_str("é🚀x\nab\n");
        assert_eq!(char_index(&rope, 0, 0), 0);
        assert_eq!(char_index(&rope, 0, 1), 1);
        assert_eq!(char_index(&rope, 0, 3), 2);
        assert_eq!(char_index(&rope, 0, 99), 3);
        assert_eq!(char_index(&rope, 1, 1), 5);
        assert_eq!(position(&rope, 2), (0, 3));
        assert_eq!(position(&rope, 5), (1, 1));
        assert_eq!(position(&rope, 7), (2, 0));
    }

    fn insert(document: &mut Document, kind: Kind, text: &str) -> Vec<Applied> {
        let edits = document
            .selections()
            .iter()
            .map(|selection| Edit {
                range: selection.range(),
                text: text.to_owned(),
            })
            .collect();
        document.edit(kind, edits, After::Carets)
    }

    fn heads(document: &Document) -> Vec<usize> {
        document.selections().iter().map(|s| s.head).collect()
    }

    #[test]
    fn typing_at_several_cursors_inserts_at_each() {
        let mut document = Document::new("ab\ncd\n");
        document.set_selections(vec![Selection::caret(0), Selection::caret(3)]);
        insert(&mut document, Kind::Typing, "é!");
        assert_eq!(document.text(), "é!ab\né!cd\n");
        assert_eq!(heads(&document), [2, 7]);
        assert_eq!(document.revision(), 2);
    }

    #[test]
    fn typing_replaces_a_selection() {
        let mut document = Document::new("hello world");
        document.set_selections(vec![Selection::new(11, 6)]);
        insert(&mut document, Kind::Typing, "you");
        assert_eq!(document.text(), "hello you");
        assert_eq!(heads(&document), [9]);
    }

    #[test]
    fn undo_and_redo_restore_text_and_cursors() {
        let mut document = Document::new("ab");
        document.set_selections(vec![Selection::caret(2)]);
        insert(&mut document, Kind::Other, "c");
        insert(&mut document, Kind::Other, "d");
        document.undo();
        assert_eq!(document.text(), "abc");
        assert_eq!(heads(&document), [3]);
        document.undo();
        assert_eq!(document.text(), "ab");
        assert_eq!(heads(&document), [2]);
        assert!(document.undo().is_empty());
        document.redo();
        document.redo();
        assert_eq!(document.text(), "abcd");
        assert_eq!(heads(&document), [4]);
    }

    #[test]
    fn typing_without_a_pause_undoes_as_one_step() {
        let mut document = Document::new("");
        for letter in ["a", "b", "c"] {
            insert(&mut document, Kind::Typing, letter);
        }
        insert(&mut document, Kind::Other, "\n");
        insert(&mut document, Kind::Typing, "d");
        document.undo();
        document.undo();
        assert_eq!(document.text(), "abc");
        document.undo();
        assert_eq!(document.text(), "");
    }

    #[test]
    fn a_new_edit_clears_what_could_be_redone() {
        let mut document = Document::new("");
        insert(&mut document, Kind::Other, "a");
        document.undo();
        insert(&mut document, Kind::Other, "b");
        assert!(document.redo().is_empty());
        assert_eq!(document.text(), "b");
    }

    #[test]
    fn mapped_cursors_stay_on_their_text() {
        let mut document = Document::new("one\ntwo\n");
        document.set_selections(vec![Selection::new(4, 7)]);
        let indent = |at| Edit {
            range: at..at,
            text: "\t".to_owned(),
        };
        document.edit(Kind::Other, vec![indent(4), indent(0)], After::Mapped);
        assert_eq!(document.text(), "\tone\n\ttwo\n");
        let selection = document.primary();
        assert_eq!((selection.anchor, selection.head), (6, 9));
    }

    #[test]
    fn set_text_edits_only_the_part_that_differs() {
        let mut document = Document::new("fn a() {\nold();\n}\n");
        document.set_selections(vec![Selection::caret(16)]);
        let applied = document.set_text("fn a() {\n    new();\n}\n");
        assert_eq!(document.text(), "fn a() {\n    new();\n}\n");
        assert_eq!(applied.len(), 1);
        assert_eq!((applied[0].byte, applied[0].bytes_removed), (9, 3));
        assert_eq!(heads(&document), [20]);
        document.undo();
        assert_eq!(document.text(), "fn a() {\nold();\n}\n");
        assert!(document.set_text("fn a() {\nold();\n}\n").is_empty());
    }

    #[test]
    fn set_text_handles_growing_shrinking_and_repeats() {
        for (from, to) in [
            ("", "abc"),
            ("abc", ""),
            ("aa", "aaa"),
            ("aaa", "aa"),
            ("é🚀", "é!🚀"),
        ] {
            let mut document = Document::new(from);
            document.set_text(to);
            assert_eq!(document.text(), to, "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn applied_reports_bytes_and_replaced_lines() {
        let mut document = Document::new("aé\nb\nc\n");
        document.set_selections(vec![Selection::caret(1)]);
        let typed = insert(&mut document, Kind::Other, "x")[0];
        assert_eq!(
            (typed.byte, typed.bytes_removed, typed.bytes_inserted),
            (1, 0, 1)
        );
        assert_eq!(
            (typed.line, typed.lines_removed, typed.lines_added),
            (0, 1, 1)
        );

        document.set_selections(vec![Selection::caret(3)]);
        let enter = insert(&mut document, Kind::Other, "\n")[0];
        assert_eq!(
            (enter.line, enter.lines_removed, enter.lines_added),
            (1, 0, 1)
        );

        document.set_selections(vec![Selection::caret(4)]);
        let above = insert(&mut document, Kind::Other, "new\n")[0];
        assert_eq!(
            (above.line, above.lines_removed, above.lines_added),
            (1, 0, 1)
        );

        document.set_selections(vec![Selection::new(4, 8)]);
        let cut = insert(&mut document, Kind::Other, "")[0];
        assert_eq!((cut.line, cut.lines_removed, cut.lines_added), (1, 1, 0));

        document.set_selections(vec![Selection::new(1, 5)]);
        let joined = insert(&mut document, Kind::Other, "")[0];
        assert_eq!(
            (joined.line, joined.lines_removed, joined.lines_added),
            (0, 3, 1)
        );
    }

    #[test]
    fn overlapping_selections_merge_and_clamp() {
        let mut document = Document::new("abcdef");
        document.set_selections(vec![
            Selection::new(4, 99),
            Selection::new(0, 2),
            Selection::new(1, 3),
            Selection::caret(5),
        ]);
        let ranges: Vec<_> = document.selections().iter().map(Selection::range).collect();
        assert_eq!(ranges, [0..3, 4..6]);
        document.set_selections(Vec::new());
        assert_eq!(heads(&document), [0]);
    }

    #[test]
    fn changes_are_logged_for_a_language_server() {
        let mut document = Document::new("aé🚀b\ncd\n");
        document.set_selections(vec![Selection::caret(3)]);
        insert(&mut document, Kind::Other, "x");
        document.set_selections(vec![Selection::new(5, 7)]);
        insert(&mut document, Kind::Other, "");
        let logged = document.take_changes().unwrap();
        let typed = TextChange {
            start: (0, 4),
            end: (0, 4),
            text: "x".into(),
        };
        let joined = TextChange {
            start: (0, 6),
            end: (1, 1),
            text: String::new(),
        };
        assert_eq!(logged, [typed, joined]);
        assert_eq!(document.take_changes(), Some(Vec::new()));
        document.undo();
        assert_eq!(document.take_changes().unwrap().len(), 1);
    }

    #[test]
    fn a_long_run_of_changes_falls_back_to_the_whole_text() {
        let mut document = Document::new("");
        for _ in 0..=CHANGE_LOG_LIMIT {
            insert(&mut document, Kind::Other, "a");
        }
        assert_eq!(document.take_changes(), None);
        insert(&mut document, Kind::Other, "b");
        assert_eq!(document.take_changes().unwrap().len(), 1);
    }
}
