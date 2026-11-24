use std::path::Path;

use serde_json::Value;

const META: u8 = 0x83;
const PASTE_MARKER: &str = "[Pasted text #";

pub fn parse_zsh_history(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(&unmetafy(bytes)).into_owned();
    let mut entries: Vec<String> = Vec::new();
    let mut pending = String::new();
    for line in text.split('\n') {
        if let Some(continued) = line.strip_suffix('\\') {
            pending.push_str(continued);
            pending.push('\n');
            continue;
        }
        pending.push_str(line);
        let entry = std::mem::take(&mut pending);
        let command = strip_timestamp(&entry);
        if command.is_empty() || entries.last().is_some_and(|last| last == command) {
            continue;
        }
        entries.push(command.to_owned());
    }
    entries
}

/// zsh stores bytes 0x83 and above as 0x83 followed by the byte XOR 0x20.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        match byte {
            META => {
                if let Some(&next) = iter.next() {
                    out.push(next ^ 0x20);
                }
            }
            _ => out.push(byte),
        }
    }
    out
}

fn strip_timestamp(entry: &str) -> &str {
    match entry.split_once(';') {
        Some((_, command)) if entry.starts_with(": ") => command,
        _ => entry,
    }
}

pub fn parse_claude_history(text: &str, project: &Path) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    for line in text.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["project"].as_str().map(Path::new) != Some(project) {
            continue;
        }
        let Some(display) = entry["display"].as_str() else {
            continue;
        };
        let prompt = expand_pastes(display, &entry["pastedContents"]);
        if entries.last() != Some(&prompt) {
            entries.push(prompt);
        }
    }
    entries
}

/// Claude Code stores long pastes as "[Pasted text #N +M lines]" with the text in pastedContents.
fn expand_pastes(display: &str, pasted: &Value) -> String {
    let mut out = String::new();
    let mut rest = display;
    while let Some(start) = rest.find(PASTE_MARKER) {
        let after = &rest[start + PASTE_MARKER.len()..];
        let Some(end) = after.find(']') else {
            break;
        };
        let id: String = after.chars().take_while(char::is_ascii_digit).collect();
        out.push_str(&rest[..start]);
        match pasted[id.as_str()]["content"].as_str() {
            Some(content) => out.push_str(content),
            None => out.push_str(&rest[start..start + PASTE_MARKER.len() + end + 1]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

pub struct History {
    entries: Vec<String>,
    cursor: Option<usize>,
    draft: String,
}

impl History {
    pub fn new(entries: Vec<String>) -> History {
        History {
            entries,
            cursor: None,
            draft: String::new(),
        }
    }

    pub fn push(&mut self, entry: String) {
        if !entry.is_empty() && self.entries.last() != Some(&entry) {
            self.entries.push(entry);
        }
        self.reset();
    }

    pub fn older(&mut self, current: &str) -> Option<&str> {
        let index = match self.cursor {
            None if self.entries.is_empty() => return None,
            None => {
                self.draft = current.to_owned();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(index) => index - 1,
        };
        self.cursor = Some(index);
        Some(&self.entries[index])
    }

    pub fn newer(&mut self) -> Option<&str> {
        let index = self.cursor?;
        if index + 1 < self.entries.len() {
            self.cursor = Some(index + 1);
            Some(&self.entries[index + 1])
        } else {
            self.cursor = None;
            Some(&self.draft)
        }
    }

    pub fn reset(&mut self) {
        self.cursor = None;
    }

    pub fn suggest(&self, typed: &str) -> Option<&str> {
        if typed.is_empty() {
            return None;
        }
        self.entries
            .iter()
            .rev()
            .find_map(|entry| entry.strip_prefix(typed).filter(|rest| !rest.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_history_plain_and_extended() {
        assert_eq!(
            parse_zsh_history(b"ls\n: 1700000000:0;git status\n"),
            vec!["ls", "git status"]
        );
    }

    #[test]
    fn zsh_history_joins_continuation_lines() {
        assert_eq!(
            parse_zsh_history(b": 1:0;echo a\\\necho b\n"),
            vec!["echo a\necho b"]
        );
    }

    /// zsh writes "é" (c3 a9) raw but metafies the 9f and 9a bytes of "🚀" (f0 9f 9a 80).
    #[test]
    fn zsh_history_unmetafies_utf8() {
        let raw = b": 1:0;echo \xc3\xa9 \xf0\x83\xbf\x83\xba\x80\n";
        assert_eq!(parse_zsh_history(raw), vec!["echo é 🚀"]);
    }

    #[test]
    fn zsh_history_collapses_consecutive_duplicates() {
        assert_eq!(
            parse_zsh_history(b"ls\nls\npwd\nls\n"),
            vec!["ls", "pwd", "ls"]
        );
    }

    #[test]
    fn navigation_round_trip() {
        let mut history = History::new(vec!["one".into(), "two".into()]);
        assert_eq!(history.older("draft"), Some("two"));
        assert_eq!(history.older("two"), Some("one"));
        assert_eq!(history.older("one"), None);
        assert_eq!(history.newer(), Some("two"));
        assert_eq!(history.newer(), Some("draft"));
        assert_eq!(history.newer(), None);
    }

    #[test]
    fn push_resets_and_dedupes() {
        let mut history = History::new(vec!["a".into()]);
        history.older("");
        history.push("a".into());
        assert_eq!(history.older(""), Some("a"));
        assert_eq!(history.older("a"), None);
    }

    const PROJECT: &str = "/Users/me/proj";

    fn line(project: &str, display: &str, pasted: &str) -> String {
        let pasted: serde_json::Value = serde_json::from_str(pasted).unwrap();
        serde_json::json!({
            "display": display,
            "pastedContents": pasted,
            "project": project,
            "sessionId": "s",
            "timestamp": 1,
        })
        .to_string()
    }

    #[test]
    fn claude_history_filters_by_project() {
        let text = format!(
            "{}\n{}\n",
            line(PROJECT, "fix the bug", "{}"),
            line("/other", "elsewhere", "{}")
        );
        assert_eq!(
            parse_claude_history(&text, Path::new(PROJECT)),
            vec!["fix the bug"]
        );
    }

    #[test]
    fn claude_history_expands_pasted_text() {
        let text = line(
            PROJECT,
            "see:\n[Pasted text #1 +3 lines]",
            r#"{"1":{"id":1,"type":"text","content":"a\nb\nc\nd"}}"#,
        );
        assert_eq!(
            parse_claude_history(&text, Path::new(PROJECT)),
            vec!["see:\na\nb\nc\nd"]
        );
    }

    #[test]
    fn claude_history_keeps_placeholder_without_content() {
        let text = line(
            PROJECT,
            "[Pasted text #1 +3 lines]",
            r#"{"1":{"id":1,"type":"text","contentHash":"x"}}"#,
        );
        assert_eq!(
            parse_claude_history(&text, Path::new(PROJECT)),
            vec!["[Pasted text #1 +3 lines]"]
        );
    }

    #[test]
    fn claude_history_skips_malformed_lines() {
        let text = format!(
            "not json\n{}\n{{\"display\":1}}\n",
            line(PROJECT, "ok", "{}")
        );
        assert_eq!(parse_claude_history(&text, Path::new(PROJECT)), vec!["ok"]);
    }
}
