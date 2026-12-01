use std::ops::Range;

use ropey::Rope;

use crate::language_servers::protocol::Completion;

/// An open completion list. The server sends every candidate once, and typing narrows the list here without asking again.
pub struct Suggestions {
    /// Where the word being completed starts, as a character offset.
    anchor: usize,
    /// Each candidate with its label lowercased, since the list is narrowed on every frame.
    items: Vec<(String, Completion)>,
    pub selected: usize,
}

impl Suggestions {
    /// Opens a list for an answer about `at`, unless it has nothing to offer.
    pub fn new(rope: &Rope, at: usize, items: Vec<Completion>) -> Option<Suggestions> {
        let suggestions = Suggestions {
            anchor: word_start(rope, at.min(rope.len_chars())),
            items: items
                .into_iter()
                .map(|item| (item.label.to_lowercase(), item))
                .collect(),
            selected: 0,
        };
        (!suggestions.items.is_empty()).then_some(suggestions)
    }

    /// The candidates that still fit what has been typed, or None once the cursor has left the word.
    pub fn matching(&self, rope: &Rope, head: usize) -> Option<Vec<&Completion>> {
        if head < self.anchor || head > rope.len_chars() {
            return None;
        }
        let typed = rope.slice(self.anchor..head).to_string().to_lowercase();
        if !typed.chars().all(is_word) {
            return None;
        }
        let matching: Vec<&Completion> = self
            .items
            .iter()
            .filter(|(lowered, _)| lowered.starts_with(&typed))
            .map(|(_, item)| item)
            .collect();
        (!matching.is_empty()).then_some(matching)
    }

    pub fn step(&mut self, rope: &Rope, head: usize, by: isize) {
        let count = self
            .matching(rope, head)
            .map_or(1, |matching| matching.len());
        self.selected = (self.selected as isize + by).rem_euclid(count as isize) as usize;
    }

    /// The text to put in place of what has been typed of the word, for the chosen candidate.
    pub fn accept(&self, rope: &Rope, head: usize, index: usize) -> Option<(Range<usize>, String)> {
        let matching = self.matching(rope, head)?;
        let chosen = matching.get(index.min(matching.len() - 1))?;
        Some((self.anchor..head, chosen.insert.clone()))
    }
}

/// True when what was just typed should bring up completions: part of a name, or a character the server asked to be told about. Servers that list the space bar are not obeyed, since a list after every space gets in the way.
pub fn asks_for_completions(typed: &str, triggers: &[char]) -> bool {
    let mut chars = typed.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => is_word(only) || (triggers.contains(&only) && !only.is_whitespace()),
        _ => false,
    }
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn word_start(rope: &Rope, at: usize) -> usize {
    let mut before = rope.chars_at(at);
    let mut start = at;
    while before.prev().is_some_and(is_word) {
        start -= 1;
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> Completion {
        Completion {
            label: label.to_owned(),
            detail: String::new(),
            insert: format!("{label}!"),
        }
    }

    fn open(text: &str, at: usize) -> (Rope, Suggestions) {
        let rope = Rope::from_str(text);
        let items = ["getPost", "getPosts", "addAction"].map(item).into();
        let suggestions = Suggestions::new(&rope, at, items).unwrap();
        (rope, suggestions)
    }

    fn labels(found: Option<Vec<&Completion>>) -> Vec<&str> {
        found
            .into_iter()
            .flatten()
            .map(|item| item.label.as_str())
            .collect()
    }

    #[test]
    fn typing_narrows_the_list_without_regard_to_case() {
        let (_, suggestions) = open("wp.", 3);
        let narrowed = Rope::from_str("wp.getp");
        assert_eq!(labels(suggestions.matching(&narrowed, 3)).len(), 3);
        assert_eq!(
            labels(suggestions.matching(&narrowed, 7)),
            ["getPost", "getPosts"]
        );
        assert!(suggestions.matching(&Rope::from_str("wp.x"), 4).is_none());
    }

    #[test]
    fn the_list_closes_when_the_cursor_leaves_the_word() {
        let (rope, suggestions) = open("a = get", 7);
        assert_eq!(suggestions.anchor, 4);
        assert!(suggestions.matching(&rope, 3).is_none());
        assert!(
            suggestions
                .matching(&Rope::from_str("a = get("), 8)
                .is_none()
        );
        assert!(Suggestions::new(&rope, 7, Vec::new()).is_none());
    }

    #[test]
    fn accepting_replaces_what_was_typed_of_the_word() {
        let (rope, mut suggestions) = open("a = get", 7);
        suggestions.step(&rope, 7, 1);
        assert_eq!(suggestions.selected, 1);
        assert_eq!(
            suggestions.accept(&rope, 7, 1),
            Some((4..7, "getPosts!".into()))
        );
        suggestions.step(&rope, 7, 1);
        assert_eq!(suggestions.selected, 0);
        suggestions.step(&rope, 7, -1);
        assert_eq!(suggestions.selected, 1);
        assert_eq!(
            suggestions.accept(&rope, 7, 9),
            Some((4..7, "getPosts!".into()))
        );
    }

    #[test]
    fn names_and_trigger_characters_ask_for_completions() {
        assert!(asks_for_completions("a", &[]));
        assert!(asks_for_completions("$", &[]));
        assert!(asks_for_completions(">", &['>', ':']));
        assert!(!asks_for_completions(">", &[]));
        assert!(!asks_for_completions(" ", &['.', ' ']));
        assert!(!asks_for_completions("ab", &[]));
        assert!(!asks_for_completions("", &[]));
    }
}
