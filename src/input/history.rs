const META: u8 = 0x83;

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

    #[test]
    fn zsh_history_unmetafies_utf8() {
        let mut raw = b": 1:0;echo ".to_vec();
        for byte in "é".as_bytes() {
            if *byte >= 0x83 {
                raw.extend([0x83, byte ^ 0x20]);
            } else {
                raw.push(*byte);
            }
        }
        raw.push(b'\n');
        assert_eq!(parse_zsh_history(&raw), vec!["echo é"]);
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
}
