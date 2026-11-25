use std::ops::Range;

use ropey::Rope;

/// Folding by indentation: a line can fold away the more-indented lines below it. This needs no knowledge of the language, so it works in every file.
#[derive(Default)]
pub struct Folds {
    /// The folded header lines, in order.
    folded: Vec<usize>,
}

impl Folds {
    pub fn is_folded(&self, line: usize) -> bool {
        self.folded.binary_search(&line).is_ok()
    }

    pub fn toggle(&mut self, rope: &Rope, line: usize) {
        match self.folded.binary_search(&line) {
            Ok(index) => {
                self.folded.remove(index);
            }
            Err(index) if region(rope, line).is_some() => self.folded.insert(index, line),
            Err(_) => {}
        }
    }

    /// Opens every fold hiding the line, so a cursor is never left somewhere it can't be seen.
    pub fn reveal(&mut self, rope: &Rope, line: usize) {
        self.folded
            .retain(|header| !region(rope, *header).is_some_and(|hidden| hidden.contains(&line)));
    }

    /// Keeps folds on their lines after an edit, and drops a fold whose header was edited.
    pub fn shift(&mut self, at: usize, removed: usize, added: usize) {
        self.folded.retain_mut(|line| {
            if *line < at {
                return true;
            }
            if *line < at + removed {
                return false;
            }
            *line = *line - removed + added;
            true
        });
    }

    /// The hidden line ranges, in order and without the ones nested inside another.
    pub fn hidden(&self, rope: &Rope) -> Vec<Range<usize>> {
        let mut hidden: Vec<Range<usize>> = Vec::with_capacity(self.folded.len());
        for header in &self.folded {
            let Some(lines) = region(rope, *header) else {
                continue;
            };
            if hidden.last().is_none_or(|last| lines.start >= last.end) {
                hidden.push(lines);
            }
        }
        hidden
    }
}

/// Maps between lines of the text and rows on screen, which differ once lines are hidden.
pub struct Rows {
    hidden: Vec<Range<usize>>,
    lines: usize,
}

impl Rows {
    pub fn new(hidden: Vec<Range<usize>>, lines: usize) -> Rows {
        Rows { hidden, lines }
    }

    pub fn count(&self) -> usize {
        self.lines - self.hidden.iter().map(Range::len).sum::<usize>()
    }

    /// The row a line is drawn on. A hidden line maps to the row of its fold's header.
    pub fn row_of(&self, line: usize) -> usize {
        let mut row = line;
        for hidden in &self.hidden {
            if line < hidden.start {
                break;
            }
            row -= hidden.len().min(line + 1 - hidden.start);
        }
        row
    }

    pub fn line_at(&self, row: usize) -> usize {
        let mut line = row;
        for hidden in &self.hidden {
            if line < hidden.start {
                break;
            }
            line += hidden.len();
        }
        line.min(self.lines.saturating_sub(1))
    }
}

/// True when the lines below are indented deeper, which is cheap enough to ask for every line on screen.
pub fn can_fold(rope: &Rope, line: usize) -> bool {
    let Some(own) = indent(rope, line) else {
        return false;
    };
    (line + 1..rope.len_lines())
        .find_map(|below| indent(rope, below))
        .is_some_and(|below| below > own)
}

/// The lines a fold at `line` hides: everything below that is indented deeper, without trailing blank lines.
fn region(rope: &Rope, line: usize) -> Option<Range<usize>> {
    let own = indent(rope, line)?;
    let mut end = line + 1;
    for below in line + 1..rope.len_lines() {
        match indent(rope, below) {
            Some(deeper) if deeper > own => end = below + 1,
            Some(_) => break,
            None => {}
        }
    }
    (end > line + 1).then_some(line + 1..end)
}

/// The width of a line's leading whitespace, or None for a blank line.
fn indent(rope: &Rope, line: usize) -> Option<usize> {
    let mut width = 0;
    for c in rope.line(line).chars() {
        match c {
            ' ' | '\t' => width += 1,
            '\n' | '\r' => return None,
            _ => return Some(width),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(range: Range<usize>) -> Vec<Range<usize>> {
        vec![range]
    }

    const TEXT: &str = "fn a() {\n    if x {\n        y();\n\n    }\n}\n\nfn b() {}\n";

    #[test]
    fn a_fold_hides_the_deeper_lines_below_its_header() {
        let rope = Rope::from_str(TEXT);
        assert!(can_fold(&rope, 0));
        assert!(can_fold(&rope, 1));
        assert!(!can_fold(&rope, 2));
        assert!(!can_fold(&rope, 5));
        assert!(!can_fold(&rope, 6));
        assert_eq!(region(&rope, 0), Some(1..5));
        assert_eq!(region(&rope, 1), Some(2..3));
        assert_eq!(region(&rope, 7), None);
    }

    #[test]
    fn toggling_folds_and_unfolds_and_ignores_lines_that_cannot_fold() {
        let rope = Rope::from_str(TEXT);
        let mut folds = Folds::default();
        folds.toggle(&rope, 2);
        assert!(!folds.is_folded(2));
        folds.toggle(&rope, 1);
        folds.toggle(&rope, 0);
        assert!(folds.is_folded(0) && folds.is_folded(1));
        assert_eq!(folds.hidden(&rope), only(1..5));
        folds.toggle(&rope, 0);
        assert_eq!(folds.hidden(&rope), only(2..3));
    }

    #[test]
    fn revealing_a_line_opens_the_folds_around_it() {
        let rope = Rope::from_str(TEXT);
        let mut folds = Folds::default();
        folds.toggle(&rope, 0);
        folds.toggle(&rope, 1);
        folds.reveal(&rope, 4);
        assert!(!folds.is_folded(0) && folds.is_folded(1));
        folds.reveal(&rope, 2);
        assert!(!folds.is_folded(1));
    }

    #[test]
    fn folds_follow_edits() {
        let mut folds = Folds {
            folded: vec![1, 5, 9],
        };
        folds.shift(3, 0, 2);
        assert_eq!(folds.folded, [1, 7, 11]);
        folds.shift(7, 1, 1);
        assert_eq!(folds.folded, [1, 11]);
    }

    #[test]
    fn rows_skip_hidden_lines() {
        let rows = Rows::new(vec![1..5, 8..10], 12);
        assert_eq!(rows.count(), 6);
        let lines: Vec<usize> = (0..6).map(|row| rows.line_at(row)).collect();
        assert_eq!(lines, [0, 5, 6, 7, 10, 11]);
        let seen: Vec<usize> = [0, 1, 4, 5, 7, 9, 10, 11]
            .map(|line| rows.row_of(line))
            .into();
        assert_eq!(seen, [0, 0, 0, 1, 3, 3, 4, 5]);
        assert_eq!(rows.line_at(99), 11);
        assert_eq!(Rows::new(Vec::new(), 3).line_at(2), 2);
    }
}
