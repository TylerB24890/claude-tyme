use std::path::PathBuf;

use alacritty_terminal::vte::{Parser, Perform};

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// The shell is at its prompt, with its folder written to the session folder just before.
    Prompt,
    Exec(String),
    Submitted,
    /// A Claude Code hook event, with the detail its hook added: the tool waiting for approval, or why a turn failed.
    Claude(ClaudeSignal, String),
    /// Claude asked to show a file in the editor, at a line counted from 1.
    Open(PathBuf, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClaudeSignal {
    SessionStart,
    PromptSubmit,
    Permission,
    Ask,
    ToolDone,
    Stop,
    /// Claude stopped with background work still running, which wakes it again when done.
    Paused,
    StopFailure,
    Idle,
    /// A new, resumed or cleared session, so the session panel starts over. A compaction sends none.
    Reset,
    AgentStart,
    AgentStop,
    ToolStart,
    /// A tool call that asked the user for permission.
    Asked,
    Denied,
    /// Claude refreshed its status line, saved to the session folder.
    Status,
    /// Claude's suggested next prompt, sent by the mod.
    Suggest,
}

impl ClaudeSignal {
    fn from_name(name: &str) -> Option<ClaudeSignal> {
        match name {
            "session-start" => Some(ClaudeSignal::SessionStart),
            "prompt-submit" => Some(ClaudeSignal::PromptSubmit),
            "permission" => Some(ClaudeSignal::Permission),
            "ask" => Some(ClaudeSignal::Ask),
            "tool-done" => Some(ClaudeSignal::ToolDone),
            "stop" => Some(ClaudeSignal::Stop),
            "paused" => Some(ClaudeSignal::Paused),
            "stop-failure" => Some(ClaudeSignal::StopFailure),
            "idle" => Some(ClaudeSignal::Idle),
            "reset" => Some(ClaudeSignal::Reset),
            "agent-start" => Some(ClaudeSignal::AgentStart),
            "agent-stop" => Some(ClaudeSignal::AgentStop),
            "tool-start" => Some(ClaudeSignal::ToolStart),
            "asked" => Some(ClaudeSignal::Asked),
            "denied" => Some(ClaudeSignal::Denied),
            "status" => Some(ClaudeSignal::Status),
            "suggest" => Some(ClaudeSignal::Suggest),
            _ => None,
        }
    }
}

/// A line the plugin's hook wrote to the tab's events FIFO: the event's name, then its detail after a `;`.
pub fn parse_claude_event(line: &str) -> Option<Signal> {
    let (name, detail) = line.split_once(';').unwrap_or((line, ""));
    match name {
        "open" => parse_open(detail),
        _ => ClaudeSignal::from_name(name).map(|kind| Signal::Claude(kind, detail.to_owned())),
    }
}

/// The line comes last, so a path holding a `;` still parses.
fn parse_open(detail: &str) -> Option<Signal> {
    let (path, line) = detail.rsplit_once(';')?;
    Some(Signal::Open(PathBuf::from(path), line.parse().ok()?))
}

/// Finds the shell's marks in the terminal output. A mark must carry the tab's token, so output printed by a program (a file, a web page, a remote shell) can't pass for one.
pub struct SignalScanner {
    parser: Parser,
    collector: Collector,
}

struct Collector {
    token: Vec<u8>,
    signals: Vec<Signal>,
}

impl Perform for Collector {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if let [b"777", b"claude-tyme", token, mark @ ..] = params
            && *token == self.token.as_slice()
            && let Some(signal) = parse_mark(mark)
        {
            self.signals.push(signal);
        }
    }
}

impl SignalScanner {
    pub fn new(token: &str) -> SignalScanner {
        SignalScanner {
            parser: Parser::new(),
            collector: Collector {
                token: token.as_bytes().to_vec(),
                signals: Vec::new(),
            },
        }
    }

    pub fn scan(&mut self, bytes: &[u8]) -> Vec<Signal> {
        self.parser.advance(&mut self.collector, bytes);
        std::mem::take(&mut self.collector.signals)
    }
}

fn parse_mark(mark: &[&[u8]]) -> Option<Signal> {
    match mark {
        [b"prompt"] => Some(Signal::Prompt),
        [b"exec", rest @ ..] => Some(Signal::Exec(join(rest))),
        [b"submitted"] => Some(Signal::Submitted),
        _ => None,
    }
}

fn join(parts: &[&[u8]]) -> String {
    String::from_utf8_lossy(&parts.join(&b';')).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(bytes: &[u8]) -> Vec<Signal> {
        SignalScanner::new("t0k").scan(bytes)
    }

    #[test]
    fn marks_with_the_token() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;t0k;prompt\x07\x1b]777;claude-tyme;t0k;submitted\x07"),
            vec![Signal::Prompt, Signal::Submitted]
        );
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;t0k;exec;a;b\x1b\\"),
            vec![Signal::Exec("a;b".into())]
        );
    }

    #[test]
    fn ignores_marks_without_the_token_and_foreign_osc() {
        assert_eq!(
            scan(
                b"\x1b]777;claude-tyme;prompt\x07\x1b]777;claude-tyme;other;prompt\x07\x1b]777;claude-tyme;claude;stop\x07\x1b]777;notify;title;body\x07\x1b]0;title\x07\x1b]133;A\x07"
            ),
            vec![]
        );
    }

    #[test]
    fn sequence_split_across_reads() {
        let mut scanner = SignalScanner::new("t0k");
        assert_eq!(scanner.scan(b"out\x1b]777;claude-tyme;t0"), vec![]);
        assert_eq!(
            scanner.scan(b"k;exec;ls\x07more"),
            vec![Signal::Exec("ls".into())]
        );
    }

    #[test]
    fn claude_events_carry_their_detail() {
        assert_eq!(
            parse_claude_event("permission;Bash: echo a;b"),
            Some(Signal::Claude(
                ClaudeSignal::Permission,
                "Bash: echo a;b".into()
            ))
        );
        assert_eq!(
            parse_claude_event("paused"),
            Some(Signal::Claude(ClaudeSignal::Paused, String::new()))
        );
        assert_eq!(
            parse_claude_event("tool-start;tu1;;Bash;echo a;b"),
            Some(Signal::Claude(
                ClaudeSignal::ToolStart,
                "tu1;;Bash;echo a;b".into()
            ))
        );
        assert_eq!(
            parse_claude_event("open;/a/b;c.rs;12"),
            Some(Signal::Open("/a/b;c.rs".into(), 12))
        );
        assert_eq!(parse_claude_event("open;/a/b.rs"), None);
        assert_eq!(
            parse_claude_event("suggest;run the tests; then commit"),
            Some(Signal::Claude(
                ClaudeSignal::Suggest,
                "run the tests; then commit".into()
            ))
        );
        assert_eq!(parse_claude_event("nonsense;x"), None);
    }
}
