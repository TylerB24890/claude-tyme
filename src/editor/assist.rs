use ropey::Rope;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
const UNIT_SEARCH_LINES: usize = 500;

/// What Enter inserts after the given start of a line: a newline, that line's indentation, and one more level after an opening bracket.
pub fn newline(before_cursor: &str, unit: &str) -> String {
    let indent = &before_cursor[..before_cursor.len() - trim_indent(before_cursor).len()];
    let opens = before_cursor
        .trim_end()
        .ends_with(|last| PAIRS.iter().any(|(open, _)| *open == last));
    let deeper = if opens { unit } else { "" };
    format!("\n{indent}{deeper}")
}

/// One level of indentation as the file already writes it: the narrowest indentation near the top, or a tab when the file uses tabs or nothing is indented.
pub fn indent_unit(rope: &Rope) -> String {
    let mut narrowest: Option<usize> = None;
    for line in rope.lines().take(UNIT_SEARCH_LINES) {
        let indent = line.chars().take_while(|c| *c == ' ').count();
        match line.get_char(indent) {
            Some('\t') => return "\t".to_owned(),
            Some('\n' | '\r') | None => {}
            Some(_) if indent > 0 => narrowest = Some(narrowest.map_or(indent, |n| n.min(indent))),
            Some(_) => {}
        }
    }
    narrowest.map_or_else(|| "\t".to_owned(), |width| " ".repeat(width))
}

pub fn trim_indent(line: &str) -> &str {
    line.trim_start_matches([' ', '\t'])
}

/// The character offsets of the bracket beside the cursor and its partner. `is_code` says whether a position is outside comments and strings, where brackets don't pair up.
pub fn matching_bracket(
    rope: &Rope,
    cursor: usize,
    is_code: impl Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let bracket_at = |at: usize| rope.get_char(at).filter(|c| is_bracket(*c) && is_code(at));
    let (index, bracket) = cursor
        .checked_sub(1)
        .and_then(|before| Some((before, bracket_at(before)?)))
        .or_else(|| Some((cursor, bracket_at(cursor)?)))?;
    let mut depth = 0usize;
    for (open, close) in PAIRS {
        if bracket == open {
            for (offset, found) in rope.chars_at(index + 1).enumerate() {
                let at = index + 1 + offset;
                if found == open && is_code(at) {
                    depth += 1;
                } else if found == close && is_code(at) {
                    if depth == 0 {
                        return Some((index, at));
                    }
                    depth -= 1;
                }
            }
        } else if bracket == close {
            let mut before = rope.chars_at(index);
            let mut at = index;
            while let Some(found) = before.prev() {
                at -= 1;
                if found == close && is_code(at) {
                    depth += 1;
                } else if found == open && is_code(at) {
                    if depth == 0 {
                        return Some((at, index));
                    }
                    depth -= 1;
                }
            }
        }
    }
    None
}

fn is_bracket(c: char) -> bool {
    PAIRS.iter().any(|(open, close)| c == *open || c == *close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(text: &str, cursor: usize) -> Option<(usize, usize)> {
        matching_bracket(&Rope::from_str(text), cursor, |_| true)
    }

    #[test]
    fn newline_keeps_the_indentation_before_the_cursor() {
        assert_eq!(newline("    let é = 1;", "    "), "\n    ");
        assert_eq!(newline("  ab", "\t"), "\n  ");
        assert_eq!(newline("", "\t"), "\n");
    }

    #[test]
    fn newline_goes_one_level_deeper_after_an_opening_bracket() {
        assert_eq!(newline("if (x) {", "  "), "\n  ");
        assert_eq!(newline("\tif (x) {  ", "\t"), "\n\t\t");
        assert_eq!(newline("a = [1]", "\t"), "\n");
    }

    #[test]
    fn the_indent_unit_follows_the_file() {
        assert_eq!(indent_unit(&Rope::from_str("a {\n    c\n  b\n}")), "  ");
        assert_eq!(indent_unit(&Rope::from_str("a {\n\tb\n}")), "\t");
        assert_eq!(indent_unit(&Rope::from_str("a\nb\n")), "\t");
        assert_eq!(indent_unit(&Rope::from_str("a\n   \nb\n")), "\t");
    }

    #[test]
    fn matching_bracket_finds_the_partner_in_either_direction() {
        let text = "a(b[c]{é})d";
        assert_eq!(pair(text, 1), Some((1, 9)));
        assert_eq!(pair(text, 10), Some((1, 9)));
        assert_eq!(pair(text, 3), Some((3, 5)));
        assert_eq!(pair(text, 6), Some((3, 5)));
        assert_eq!(pair(text, 9), Some((6, 8)));
        assert_eq!(pair(text, 0), None);
        assert_eq!(pair(text, 11), None);
    }

    #[test]
    fn unmatched_brackets_have_no_partner() {
        assert_eq!(pair("((a)", 1), None);
        assert_eq!(pair("((a)", 2), Some((1, 3)));
        assert_eq!(pair("a)", 2), None);
        assert_eq!(pair("(]", 1), None);
        assert_eq!(pair("", 0), None);
    }

    #[test]
    fn brackets_in_comments_and_strings_are_skipped() {
        let text = "f(\")\", x)";
        let rope = Rope::from_str(text);
        let outside_string = |at: usize| !(2..5).contains(&at);
        assert_eq!(matching_bracket(&rope, 2, outside_string), Some((1, 8)));
        assert_eq!(matching_bracket(&rope, 4, outside_string), None);
    }
}
