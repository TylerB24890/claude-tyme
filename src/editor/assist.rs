const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// What Enter inserts at a cursor given as a character offset: a newline, the current line's indentation, and one more level after an opening bracket.
pub fn newline(text: &str, cursor: usize) -> String {
    let before = &text[..byte_offset(text, cursor)];
    let line = &before[before.rfind('\n').map_or(0, |end| end + 1)..];
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    let opens = line
        .trim_end()
        .ends_with(|last| PAIRS.iter().any(|(open, _)| *open == last));
    let deeper = if opens { indent_unit(text) } else { "" };
    format!("\n{indent}{deeper}")
}

/// The character offsets of the bracket beside the cursor and its partner. Brackets inside strings and comments are counted like any other.
pub fn matching_bracket(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let at = byte_offset(text, cursor);
    let before = text[..at].chars().next_back().filter(|c| is_bracket(*c));
    let (bracket, index, start) = match before {
        Some(bracket) => (bracket, cursor - 1, at - bracket.len_utf8()),
        None => (
            text[at..].chars().next().filter(|c| is_bracket(*c))?,
            cursor,
            at,
        ),
    };
    let mut depth = 0;
    let mut partner = |found: char, open: char, close: char| {
        if found == open {
            depth += 1;
        } else if found == close {
            depth -= 1;
        }
        depth < 0
    };
    for (open, close) in PAIRS {
        if bracket == open {
            let after = text[start + 1..].chars();
            let distance = after.take_while(|c| !partner(*c, open, close)).count();
            let closed = text[start + 1..].chars().nth(distance).is_some();
            return closed.then_some((index, index + 1 + distance));
        }
        if bracket == close {
            let above = text[..start].chars().rev();
            let distance = above.take_while(|c| !partner(*c, close, open)).count();
            return (distance < index).then(|| (index - 1 - distance, index));
        }
    }
    None
}

fn is_bracket(c: char) -> bool {
    PAIRS.iter().any(|(open, close)| c == *open || c == *close)
}

fn byte_offset(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(offset, _)| offset)
}

/// One level of indentation as the file already writes it: the first indented line's leading whitespace, or a tab when nothing is indented yet.
fn indent_unit(text: &str) -> &str {
    text.lines()
        .map(|line| &line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
        .find(|indent| !indent.is_empty())
        .map_or("\t", |indent| {
            if indent.starts_with('\t') {
                "\t"
            } else {
                indent
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_keeps_the_current_indentation() {
        let text = "fn a() {\n    let é = 1;\n}\n";
        assert_eq!(newline(text, 22), "\n    ");
        assert_eq!(newline(text, 24), "\n");
        assert_eq!(newline("plain", 5), "\n");
        assert_eq!(newline("", 0), "\n");
    }

    #[test]
    fn newline_goes_one_level_deeper_after_an_opening_bracket() {
        assert_eq!(newline("if (x) {\n  a();\n}", 8), "\n  ");
        assert_eq!(newline("\tif (x) {  \n\t\ta();\n\t}", 11), "\n\t\t");
        assert_eq!(newline("call(", 5), "\n\t");
        assert_eq!(newline("a = [1]", 7), "\n");
    }

    #[test]
    fn newline_only_looks_at_the_text_before_the_cursor() {
        assert_eq!(newline("    ab {", 6), "\n    ");
        assert_eq!(newline("    ab", 2), "\n  ");
    }

    #[test]
    fn matching_bracket_finds_the_partner_in_either_direction() {
        let text = "a(b[c]{é})d";
        assert_eq!(matching_bracket(text, 1), Some((1, 9)));
        assert_eq!(matching_bracket(text, 10), Some((1, 9)));
        assert_eq!(matching_bracket(text, 3), Some((3, 5)));
        assert_eq!(matching_bracket(text, 6), Some((3, 5)));
        assert_eq!(matching_bracket(text, 9), Some((6, 8)));
        assert_eq!(matching_bracket(text, 0), None);
        assert_eq!(matching_bracket(text, 11), None);
    }

    #[test]
    fn unmatched_brackets_have_no_partner() {
        assert_eq!(matching_bracket("((a)", 0), None);
        assert_eq!(matching_bracket("((a)", 2), Some((1, 3)));
        assert_eq!(matching_bracket("a)", 2), None);
        assert_eq!(matching_bracket("(]", 0), None);
        assert_eq!(matching_bracket("", 0), None);
    }
}
