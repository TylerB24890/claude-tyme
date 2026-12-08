use ropey::{Rope, RopeSlice};

use super::document::Edit;

/// A block git left where both sides changed the same lines. Each field is the line of a marker.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub start: usize,
    /// The `|||||||` line that opens the common ancestor's text, written with `merge.conflictStyle=diff3`.
    pub base: Option<usize>,
    pub middle: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    CurrentMarker,
    Current,
    BaseMarker,
    Base,
    Middle,
    Incoming,
    IncomingMarker,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Accept {
    Current,
    Incoming,
    Both,
}

impl Conflict {
    pub fn part(&self, line: usize) -> Option<Part> {
        if !(self.start..=self.end).contains(&line) {
            return None;
        }
        Some(match line {
            _ if line == self.start => Part::CurrentMarker,
            _ if line < self.base.unwrap_or(self.middle) => Part::Current,
            _ if Some(line) == self.base => Part::BaseMarker,
            _ if line < self.middle => Part::Base,
            _ if line == self.middle => Part::Middle,
            _ if line < self.end => Part::Incoming,
            _ => Part::IncomingMarker,
        })
    }

    /// Replaces the whole block, markers included, with the chosen side's lines.
    pub fn resolve(&self, rope: &Rope, accept: Accept) -> Edit {
        let text = |lines: std::ops::Range<usize>| {
            rope.slice(rope.line_to_char(lines.start)..rope.line_to_char(lines.end))
                .to_string()
        };
        let current = text(self.start + 1..self.base.unwrap_or(self.middle));
        let incoming = text(self.middle + 1..self.end);
        Edit {
            range: rope.line_to_char(self.start)..rope.line_to_char(self.end + 1),
            text: match accept {
                Accept::Current => current,
                Accept::Incoming => incoming,
                Accept::Both => current + &incoming,
            },
        }
    }
}

pub fn find(rope: &Rope) -> Vec<Conflict> {
    let mut found = Vec::new();
    let (mut start, mut base, mut middle) = (None, None, None);
    for (index, line) in rope.lines().enumerate() {
        match marker(line) {
            Some('<') => (start, base, middle) = (Some(index), None, None),
            Some('|') if start.is_some() && middle.is_none() => base = Some(index),
            Some('=') if start.is_some() && middle.is_none() => middle = Some(index),
            Some('>') => {
                if let (Some(start), Some(middle)) = (start.take(), middle.take()) {
                    found.push(Conflict {
                        start,
                        base: base.take(),
                        middle,
                        end: index,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

/// The marker character when the line is seven of it, followed by a space or the line's end. `=======` stands alone.
fn marker(line: RopeSlice) -> Option<char> {
    let first = line.chars().next().filter(|c| "<|=>".contains(*c))?;
    let mut chars = line.chars();
    if !chars.by_ref().take(7).eq(std::iter::repeat_n(first, 7)) {
        return None;
    }
    let mut rest = chars.peekable();
    let ends = match first {
        '=' => rest.all(char::is_whitespace),
        _ => rest.peek().is_none_or(|c| c.is_whitespace()),
    };
    ends.then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "a\n<<<<<<< HEAD\nmine\n||||||| base\nold\n=======\ntheirs\n>>>>>>> topic\nz\n";

    fn resolved(accept: Accept) -> String {
        let mut rope = Rope::from_str(TEXT);
        let edit = find(&rope)[0].resolve(&rope, accept);
        rope.remove(edit.range.clone());
        rope.insert(edit.range.start, &edit.text);
        rope.to_string()
    }

    #[test]
    fn find_reads_each_marker_and_skips_lookalikes() {
        let rope = Rope::from_str(&format!("======= x\n<<<<<<<< no\n{TEXT}"));
        assert_eq!(
            find(&rope),
            vec![Conflict {
                start: 3,
                base: Some(5),
                middle: 7,
                end: 9,
            }]
        );
    }

    #[test]
    fn resolve_keeps_the_chosen_side() {
        assert_eq!(resolved(Accept::Current), "a\nmine\nz\n");
        assert_eq!(resolved(Accept::Incoming), "a\ntheirs\nz\n");
        assert_eq!(resolved(Accept::Both), "a\nmine\ntheirs\nz\n");
    }
}
