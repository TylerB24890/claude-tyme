use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use super::completion::{AtQuery, Entry, Match, find_query, insert_text, rank};

#[derive(Default)]
pub struct CompletionList {
    entries: Vec<Entry>,
    root: Option<PathBuf>,
    loading: Option<Receiver<Vec<Entry>>>,
    query: Option<AtQuery>,
    matches: Vec<Match>,
    selected: usize,
    dismissed: Option<usize>,
}

impl CompletionList {
    /// Returns true on the frame a query opens, so the caller can start a load.
    pub fn refresh(&mut self, text: &str, cursor: Option<usize>) -> bool {
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Ok(entries) => {
                    self.entries = entries;
                    self.loading = None;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        let found = cursor.and_then(|c| find_query(text, c));
        if let Some(dismissed) = self.dismissed {
            let still_at = text.chars().nth(dismissed) == Some('@');
            let same_token = found.as_ref().is_some_and(|q| q.start == dismissed);
            if !still_at || (found.is_some() && !same_token) {
                self.dismissed = None;
            }
        }
        let found = found.filter(|q| Some(q.start) != self.dismissed);

        let opened = found
            .as_ref()
            .is_some_and(|q| self.query.as_ref().map(|p| p.start) != Some(q.start));
        let text_changed =
            self.query.as_ref().map(|q| &q.query) != found.as_ref().map(|q| &q.query);
        self.query = found;

        self.matches = match &self.query {
            Some(q) => rank(&self.entries, &q.query),
            None => Vec::new(),
        };
        if text_changed {
            self.selected = 0;
        }
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        opened
    }

    pub fn load(&mut self, root: PathBuf, entries: Receiver<Vec<Entry>>) {
        if self.root.as_ref() != Some(&root) {
            self.entries.clear();
        }
        self.root = Some(root);
        self.loading = Some(entries);
    }

    pub fn is_open(&self) -> bool {
        self.query.is_some() && (!self.matches.is_empty() || self.loading.is_some())
    }

    pub fn move_selection(&mut self, down: bool) {
        self.selected = if down {
            (self.selected + 1).min(self.matches.len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
    }

    pub fn accept(&mut self, index: Option<usize>) -> Option<(Range<usize>, String)> {
        let query = self.query.as_ref()?;
        let found = self.matches.get(index.unwrap_or(self.selected))?;
        let text = insert_text(&self.entries[found.entry].path);
        let range = query.start..query.end;
        self.dismissed = Some(query.start);
        Some((range, text))
    }

    pub fn dismiss(&mut self) {
        self.dismissed = self.query.as_ref().map(|q| q.start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn loaded(paths: &[&str]) -> CompletionList {
        let mut list = CompletionList::default();
        let (send, receive) = mpsc::channel();
        send.send(
            paths
                .iter()
                .map(|p| Entry {
                    path: (*p).into(),
                    under_cwd: true,
                })
                .collect(),
        )
        .unwrap();
        list.load(PathBuf::from("/r"), receive);
        list
    }

    #[test]
    fn opens_on_a_query_and_reports_it_once() {
        let mut list = loaded(&["side.rs"]);
        assert!(list.refresh("@s", Some(2)));
        assert!(list.is_open());
        assert!(!list.refresh("@si", Some(3)));
    }

    #[test]
    fn closes_without_a_cursor_or_matches() {
        let mut list = loaded(&["side.rs"]);
        list.refresh("@s", Some(2));
        list.refresh("@s", None);
        assert!(!list.is_open());
        list.refresh("@zz", Some(3));
        assert!(!list.is_open());
    }

    #[test]
    fn stays_open_while_loading() {
        let mut list = CompletionList::default();
        let (_send, receive) = mpsc::channel::<Vec<Entry>>();
        list.load(PathBuf::from("/r"), receive);
        list.refresh("@s", Some(2));
        assert!(list.is_open());
    }

    #[test]
    fn accept_replaces_the_whole_token_and_dismisses() {
        let mut list = loaded(&["src/foo.rs"]);
        list.refresh("x @src/fo bar", Some(6));
        assert_eq!(list.accept(None), Some((2..9, "@src/foo.rs ".into())));
        list.refresh("x @src/foo.rs bar", Some(13));
        assert!(!list.is_open());
    }

    #[test]
    fn escape_dismisses_until_a_new_at() {
        let mut list = loaded(&["side.rs"]);
        list.refresh("@s", Some(2));
        list.dismiss();
        list.refresh("@si", Some(3));
        assert!(!list.is_open());
        list.refresh("@si @s", Some(6));
        assert!(list.is_open());
    }

    #[test]
    fn selection_clamps_and_resets_when_the_query_changes() {
        let mut list = loaded(&["a1", "a2"]);
        list.refresh("@a", Some(2));
        list.move_selection(true);
        list.move_selection(true);
        assert_eq!(list.accept(None).unwrap().1, "@a2 ");
        let mut list = loaded(&["a1", "a2"]);
        list.refresh("@a", Some(2));
        list.move_selection(true);
        list.refresh("@a1", Some(3));
        assert_eq!(list.accept(None).unwrap().1, "@a1 ");
    }
}
