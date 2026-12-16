use std::ops::Range;

use crate::input::completion::{Entry, rank};
use crate::input::routing::Shortcut;

/// What has to be true for an action to be offered.
#[derive(Clone, Copy, PartialEq)]
pub enum Needs {
    Nothing,
    /// A file shown in the editor.
    File,
    /// The active tab inside a git repository.
    Repo,
}

pub struct Action {
    pub shortcut: Shortcut,
    pub label: &'static str,
    pub keys: &'static str,
    pub needs: Needs,
}

const fn action(shortcut: Shortcut, label: &'static str, keys: &'static str) -> Action {
    Action {
        shortcut,
        label,
        keys,
        needs: Needs::Nothing,
    }
}

const fn file_action(shortcut: Shortcut, label: &'static str, keys: &'static str) -> Action {
    Action {
        shortcut,
        label,
        keys,
        needs: Needs::File,
    }
}

pub const ACTIONS: &[Action] = &[
    action(Shortcut::NewTab, "New Tab", "⌘T"),
    action(Shortcut::CloseTab, "Close Tab", "⌘W"),
    Action {
        shortcut: Shortcut::NewWorktreeTab,
        label: "New Claude Tab in Worktree",
        keys: "",
        needs: Needs::Repo,
    },
    action(Shortcut::ToggleTree, "Toggle File Explorer", "⌘E"),
    action(Shortcut::ToggleChanges, "Toggle Changed Files", "⇧⌘E"),
    action(Shortcut::ToggleSession, "Toggle Session Panel", "⇧⌘A"),
    action(Shortcut::ToggleServers, "Language Servers", ""),
    file_action(Shortcut::TogglePopOut, "Toggle Popout Editor", ""),
    file_action(Shortcut::FocusPopOut, "Bring Popout Editor to Front", ""),
    file_action(Shortcut::Save, "Save", "⌘S"),
    file_action(Shortcut::Find, "Find", "⌘F"),
    file_action(Shortcut::GoToDefinition, "Go to Definition", "F12"),
    file_action(Shortcut::RenameSymbol, "Rename Symbol", "F2"),
    file_action(Shortcut::QuickFix, "Quick Fix", "⌘."),
    file_action(Shortcut::FormatDocument, "Format Document", ""),
    action(Shortcut::Quit, "Quit", "⌘Q"),
];

/// The actions offered for a query, in table order, with the matched part of each label.
pub fn matching(
    query: &str,
    has_file: bool,
    in_repo: bool,
) -> Vec<(&'static Action, Range<usize>)> {
    let offered: Vec<&Action> = ACTIONS
        .iter()
        .filter(|action| match action.needs {
            Needs::Nothing => true,
            Needs::File => has_file,
            Needs::Repo => in_repo,
        })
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

fn find(shortcut: Shortcut) -> Option<&'static Action> {
    ACTIONS.iter().find(|action| action.shortcut == shortcut)
}

pub fn label(shortcut: Shortcut) -> &'static str {
    find(shortcut).map_or("", |action| action.label)
}

/// The action's label with its key, for a button that does the same.
pub fn tooltip(shortcut: Shortcut) -> String {
    match find(shortcut) {
        Some(action) if !action.keys.is_empty() => format!("{} ({})", action.label, action.keys),
        Some(action) => action.label.to_owned(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(query: &str, has_file: bool) -> Vec<&'static str> {
        matching(query, has_file, true)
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
    fn worktree_tabs_are_offered_only_in_a_repository() {
        let in_repo = |in_repo| {
            matching("worktree", false, in_repo)
                .into_iter()
                .map(|(action, _)| action.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(in_repo(true), ["New Claude Tab in Worktree"]);
        assert!(in_repo(false).is_empty());
    }

    #[test]
    fn a_query_matches_any_part_of_a_label_ignoring_case() {
        assert_eq!(labels("changed", false), ["Toggle Changed Files"]);
        let (_, hit) = matching("EXPLORER", false, true).remove(0);
        assert_eq!(&"Toggle File Explorer"[hit], "Explorer");
    }

    #[test]
    fn every_menu_shortcut_has_a_label() {
        for shortcut in [
            Shortcut::NewTab,
            Shortcut::NewWorktreeTab,
            Shortcut::ToggleTree,
            Shortcut::ToggleChanges,
            Shortcut::ToggleSession,
            Shortcut::ToggleServers,
            Shortcut::TogglePopOut,
            Shortcut::FocusPopOut,
        ] {
            assert!(!label(shortcut).is_empty());
        }
    }
}
