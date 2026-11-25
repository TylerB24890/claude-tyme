use std::ops::Range;

use regex::RegexBuilder;

use super::document::Document;

/// Find in file. Matching ignores case until the query has an uppercase letter.
#[derive(Default)]
pub struct Find {
    pub query: String,
    /// Character ranges of every match, in order.
    matches: Vec<Range<usize>>,
    searched: Option<(u64, String)>,
}

impl Find {
    /// Searches again only when the query or the text has changed.
    pub fn refresh(&mut self, document: &mut Document) {
        let key = (document.revision(), self.query.clone());
        if self.searched.as_ref() == Some(&key) {
            return;
        }
        self.searched = Some(key);
        self.matches.clear();
        if self.query.is_empty() {
            return;
        }
        let exact = self.query.chars().any(char::is_uppercase);
        let Ok(pattern) = RegexBuilder::new(&regex::escape(&self.query))
            .case_insensitive(!exact)
            .build()
        else {
            return;
        };
        let bytes: Vec<Range<usize>> = pattern
            .find_iter(document.text())
            .map(|found| found.range())
            .collect();
        let rope = document.rope();
        self.matches.extend(
            bytes
                .into_iter()
                .map(|found| rope.byte_to_char(found.start)..rope.byte_to_char(found.end)),
        );
    }

    pub fn matches(&self) -> &[Range<usize>] {
        &self.matches
    }

    /// The matches that overlap a character range, for drawing only what is on screen.
    pub fn within(&self, chars: Range<usize>) -> &[Range<usize>] {
        let start = self
            .matches
            .partition_point(|found| found.end <= chars.start);
        let end = self
            .matches
            .partition_point(|found| found.start < chars.end);
        &self.matches[start..end.max(start)]
    }

    /// The first match starting at or after a position, wrapping to the top.
    pub fn next(&self, from: usize) -> Option<Range<usize>> {
        let index = self.matches.partition_point(|found| found.start < from);
        self.matches.get(index).or(self.matches.first()).cloned()
    }

    /// The last match ending at or before a position, wrapping to the bottom.
    pub fn previous(&self, from: usize) -> Option<Range<usize>> {
        let index = self.matches.partition_point(|found| found.end <= from);
        let before = index
            .checked_sub(1)
            .and_then(|index| self.matches.get(index));
        before.or(self.matches.last()).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(range: Range<usize>) -> Vec<Range<usize>> {
        vec![range]
    }

    fn find(text: &str, query: &str) -> Find {
        let mut find = Find {
            query: query.to_owned(),
            ..Find::default()
        };
        find.refresh(&mut Document::new(text));
        find
    }

    #[test]
    fn matches_are_character_ranges_and_ignore_case_for_lowercase_queries() {
        let found = find("é Foo foo FOO", "foo");
        assert_eq!(found.matches(), [2..5, 6..9, 10..13]);
        assert_eq!(find("é Foo foo FOO", "Foo").matches(), only(2..5));
        assert!(find("abc", "").matches().is_empty());
        assert_eq!(find("a.b a*b", "a.b").matches(), only(0..3));
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let found = find("foo bar foo", "foo");
        assert_eq!(found.next(0), Some(0..3));
        assert_eq!(found.next(1), Some(8..11));
        assert_eq!(found.next(9), Some(0..3));
        assert_eq!(found.previous(8), Some(0..3));
        assert_eq!(found.previous(2), Some(8..11));
        assert_eq!(find("abc", "x").next(0), None);
        assert_eq!(found.within(4..9), only(8..11));
        assert!(found.within(3..8).is_empty());
    }

    #[test]
    fn the_search_reruns_when_the_text_or_query_changes() {
        let mut document = Document::new("aa");
        let mut find = Find {
            query: "a".into(),
            ..Find::default()
        };
        find.refresh(&mut document);
        assert_eq!(find.matches().len(), 2);
        document.set_text("aaa");
        find.refresh(&mut document);
        assert_eq!(find.matches().len(), 3);
        find.query = "aa".into();
        find.refresh(&mut document);
        assert_eq!(find.matches(), only(0..2));
    }
}
