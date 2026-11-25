use std::ops::Range;

use ropey::Rope;

const MEASURED: u16 = 1 << 15;
const TAB_COLUMNS: usize = 4;

/// How many screen rows each line takes when wrapped to the editor's width. The exact count comes from laying a line out, which happens for the lines on screen and a few more each frame. Until then a line's count is estimated from its length, so the scroll bar is about right from the start.
#[derive(Default)]
pub struct Wrap {
    /// How many characters fit across the editor.
    columns: usize,
    /// One entry per line: its row count, with `MEASURED` set once that is exact.
    rows: Vec<u16>,
    /// Lines before this one are all measured.
    scan: usize,
}

impl Wrap {
    /// Starts over when the editor's width has changed, since every count depends on it.
    pub fn sync(&mut self, rope: &Rope, columns: usize) {
        if self.columns == columns && self.rows.len() == rope.len_lines() {
            return;
        }
        self.columns = columns;
        self.scan = 0;
        self.rows.clear();
        self.rows
            .extend(rope.lines().map(|line| estimate(line.chars(), columns)));
    }

    /// Keeps the counts on their lines after an edit: the replaced lines get fresh estimates.
    pub fn edited(&mut self, rope: &Rope, at: usize, removed: usize, added: usize) {
        if at + removed > self.rows.len() {
            self.rows.clear();
            return;
        }
        let columns = self.columns;
        let fresh = (at..at + added).map(|line| match rope.get_line(line) {
            Some(text) => estimate(text.chars(), columns),
            None => 1,
        });
        self.rows.splice(at..at + removed, fresh);
        self.scan = self.scan.min(at);
    }

    pub fn measured(&mut self, line: usize, rows: usize) {
        if let Some(entry) = self.rows.get_mut(line) {
            *entry = (rows.clamp(1, (MEASURED - 1) as usize) as u16) | MEASURED;
        }
    }

    /// The next line whose count is still an estimate.
    pub fn next_unmeasured(&mut self) -> Option<usize> {
        let ahead = self.rows[self.scan.min(self.rows.len())..].iter();
        self.scan += ahead.take_while(|rows| **rows & MEASURED != 0).count();
        (self.scan < self.rows.len()).then_some(self.scan)
    }

    /// The screen row each line starts on, with one more entry for where the text ends. A hidden line takes no rows.
    pub fn tops(&self, hidden: &[Range<usize>]) -> Vec<u32> {
        let mut tops = Vec::with_capacity(self.rows.len() + 1);
        let mut hidden = hidden.iter().peekable();
        let mut top = 0;
        for (line, rows) in self.rows.iter().enumerate() {
            tops.push(top);
            while hidden.next_if(|range| range.end <= line).is_some() {}
            if !hidden.peek().is_some_and(|range| range.contains(&line)) {
                top += u32::from(rows & !MEASURED);
            }
        }
        tops.push(top);
        tops
    }
}

fn estimate(chars: impl Iterator<Item = char>, columns: usize) -> u16 {
    let width: usize = chars
        .map(|c| match c {
            '\t' => TAB_COLUMNS,
            '\n' | '\r' => 0,
            _ => 1,
        })
        .sum();
    width
        .div_ceil(columns.max(1))
        .clamp(1, (MEASURED - 1) as usize) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(text: &str, columns: usize) -> (Rope, Wrap) {
        let rope = Rope::from_str(text);
        let mut wrap = Wrap::default();
        wrap.sync(&rope, columns);
        (rope, wrap)
    }

    #[test]
    fn long_lines_are_estimated_to_take_more_rows() {
        let (_, wrap) = wrap("short\n0123456789012345678901234\n\n\tindented\n", 10);
        assert_eq!(wrap.tops(&[]), [0, 1, 4, 5, 7, 8]);
    }

    #[test]
    fn measured_counts_replace_estimates() {
        let (_, mut wrap) = wrap("a\nb\nc\n", 10);
        assert_eq!(wrap.next_unmeasured(), Some(0));
        wrap.measured(0, 3);
        wrap.measured(1, 1);
        assert_eq!(wrap.next_unmeasured(), Some(2));
        assert_eq!(wrap.tops(&[]), [0, 3, 4, 5, 6]);
        wrap.measured(2, 1);
        wrap.measured(3, 1);
        assert_eq!(wrap.next_unmeasured(), None);
    }

    #[test]
    fn hidden_lines_take_no_rows() {
        let (_, wrap) = wrap("a\nb\nc\nd\ne\n", 10);
        assert_eq!(
            wrap.tops(std::slice::from_ref(&(1..3))),
            [0, 1, 1, 1, 2, 3, 4]
        );
        assert_eq!(wrap.tops(&[0..1, 4..6]), [0, 0, 1, 2, 3, 3, 3]);
    }

    #[test]
    fn an_edit_re_estimates_only_the_lines_it_replaced() {
        let (_, mut wrap) = wrap("a\nb\nc\n", 10);
        for line in 0..4 {
            wrap.measured(line, 2);
        }
        let rope = Rope::from_str("a\n0123456789012345678901234\nnew\nc\n");
        wrap.edited(&rope, 1, 1, 2);
        assert_eq!(wrap.tops(&[]), [0, 2, 5, 6, 8, 10]);
        assert_eq!(wrap.next_unmeasured(), Some(1));
    }

    #[test]
    fn a_new_width_starts_over() {
        let (rope, mut wrap) = wrap("0123456789012345678901234\n", 10);
        wrap.measured(0, 9);
        wrap.sync(&rope, 10);
        assert_eq!(wrap.tops(&[])[1], 9);
        wrap.sync(&rope, 5);
        assert_eq!(wrap.tops(&[])[1], 5);
        assert_eq!(wrap.next_unmeasured(), Some(0));
    }
}
