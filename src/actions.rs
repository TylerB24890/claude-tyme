use std::ops::Range;

use crate::input::completion::{Entry, rank};
use crate::input::routing::Shortcut;

pub struct Action {
    pub shortcut: Shortcut,
    pub label: &'static str,
    pub keys: &'static str,
    /// Only offered while a file is shown in the editor.
    pub needs_file: bool,
}

const fn action(shortcut: Shortcut, label: &'static str, keys: &'static str) -> Action {
    Action {
        shortcut,
        label,
        keys,
        needs_file: false,
    }
}

const fn file_action(shortcut: Shortcut, label: &'static str, keys: &'static str) -> Action {
    Action {
        shortcut,
        label,
        keys,
        needs_file: true,
    }
}

pub const ACTIONS: &[Action] = &[
    action(Shortcut::NewTab, "New Tab", "⌘T"),
    action(Shortcut::CloseTab, "Close Tab", "⌘W"),
    action(Shortcut::OpenPicker, "Search Files", "⌘P"),
    action(Shortcut::ToggleTree, "Toggle File Explorer", "⌘E"),
    action(Shortcut::ToggleChanges, "Toggle Changed Files", "⇧⌘E"),
    action(Shortcut::ToggleServers, "Language Servers", ""),
    file_action(Shortcut::Save, "Save", "⌘S"),
    file_action(Shortcut::Find, "Find", "⌘F"),
    file_action(Shortcut::GoToDefinition, "Go to Definition", "F12"),
    file_action(Shortcut::RenameSymbol, "Rename Symbol", "F2"),
    file_action(Shortcut::QuickFix, "Quick Fix", "⌘."),
    file_action(Shortcut::FormatDocument, "Format Document", ""),
    action(Shortcut::Quit, "Quit", "⌘Q"),
];

/// The actions offered for a query, in table order, with the matched part of each label.
pub fn matching(query: &str, has_file: bool) -> Vec<(&'static Action, Range<usize>)> {
    let offered: Vec<&Action> = ACTIONS
        .iter()
        .filter(|action| has_file || !action.needs_file)
        .collect();
    let entries: Vec<Entry> = offered
        .iter()
        .map(|action| Entry {
            path: action.label.to_owned(),
            under_cwd: true,
        })
        .collect();
    let mut found = rank(&entries, query);
    found.sort_by_key(|found| found.entry);
    found
        .into_iter()
        .map(|found| (offered[found.entry], found.hit))
        .collect()
}

pub fn label(shortcut: Shortcut) -> &'static str {
    ACTIONS
        .iter()
        .find(|action| action.shortcut == shortcut)
        .map_or("", |action| action.label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(query: &str, has_file: bool) -> Vec<&'static str> {
        matching(query, has_file)
            .into_iter()
            .map(|(action, _)| action.label)
            .collect()
    }

    #[test]
    fn file_actions_are_hidden_without_a_file() {
        assert!(labels("", true).contains(&"Format Document"));
        assert!(!labels("", false).contains(&"Format Document"));
        assert!(labels("", false).contains(&"New Tab"));
    }

    #[test]
    fn a_query_matches_any_part_of_a_label_ignoring_case() {
        assert_eq!(labels("changed", false), ["Toggle Changed Files"]);
        let (_, hit) = matching("EXPLORER", false).remove(0);
        assert_eq!(&"Toggle File Explorer"[hit], "Explorer");
    }

    #[test]
    fn every_menu_shortcut_has_a_label() {
        for shortcut in [
            Shortcut::ToggleTree,
            Shortcut::ToggleChanges,
            Shortcut::ToggleServers,
        ] {
            assert!(!label(shortcut).is_empty());
        }
    }
}
