#[derive(Clone, Debug, PartialEq)]
pub struct AtQuery {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn find_query(text: &str, cursor: usize) -> Option<AtQuery> {
    let chars: Vec<char> = text.chars().collect();
    if cursor > chars.len() {
        return None;
    }
    let start = chars[..cursor]
        .iter()
        .rposition(|c| c.is_whitespace() || *c == '@')?;
    if chars[start] != '@' || (start > 0 && !chars[start - 1].is_whitespace()) {
        return None;
    }
    let end = chars[cursor..]
        .iter()
        .position(|c| c.is_whitespace())
        .map_or(chars.len(), |offset| cursor + offset);
    Some(AtQuery {
        start,
        end,
        query: chars[start + 1..cursor].iter().collect(),
    })
}

pub fn insert_text(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("@\"{path}\" ")
    } else {
        format!("@{path} ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, cursor: usize) -> Option<(usize, usize, String)> {
        find_query(text, cursor).map(|q| (q.start, q.end, q.query))
    }

    #[test]
    fn query_at_start_or_after_whitespace() {
        assert_eq!(found("@side", 5), Some((0, 5, "side".into())));
        assert_eq!(found("fix @side", 9), Some((4, 9, "side".into())));
        assert_eq!(found("a\n@x", 4), Some((2, 4, "x".into())));
        assert_eq!(found("@", 1), Some((0, 1, "".into())));
    }

    #[test]
    fn no_query_inside_a_word_or_after_a_space() {
        assert_eq!(found("me@x", 4), None);
        assert_eq!(found("@side now", 9), None);
        assert_eq!(found("@x", 0), None);
        assert_eq!(found("plain", 5), None);
    }

    #[test]
    fn query_stops_at_the_cursor_but_the_token_runs_on() {
        assert_eq!(found("@src/foo bar", 4), Some((0, 8, "src".into())));
    }

    #[test]
    fn query_counts_chars_not_bytes() {
        assert_eq!(found("é @ü", 4), Some((2, 4, "ü".into())));
    }

    #[test]
    fn insert_text_quotes_paths_with_spaces() {
        assert_eq!(insert_text("src/a.rs"), "@src/a.rs ");
        assert_eq!(insert_text("src/"), "@src/ ");
        assert_eq!(insert_text("my docs/a.md"), "@\"my docs/a.md\" ");
    }
}
