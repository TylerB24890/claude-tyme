use std::path::PathBuf;

use alacritty_terminal::vte::{Parser, Perform};

#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    Prompt,
    Cwd(PathBuf),
    Exec(String),
    Submitted,
    /// A Claude Code hook event, with the detail its hook added: the tool waiting for approval, or why a turn failed.
    Claude(ClaudeSignal, String),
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
}

impl ClaudeSignal {
    fn from_name(name: &[u8]) -> Option<ClaudeSignal> {
        match name {
            b"session-start" => Some(ClaudeSignal::SessionStart),
            b"prompt-submit" => Some(ClaudeSignal::PromptSubmit),
            b"permission" => Some(ClaudeSignal::Permission),
            b"ask" => Some(ClaudeSignal::Ask),
            b"tool-done" => Some(ClaudeSignal::ToolDone),
            b"stop" => Some(ClaudeSignal::Stop),
            b"paused" => Some(ClaudeSignal::Paused),
            b"stop-failure" => Some(ClaudeSignal::StopFailure),
            b"idle" => Some(ClaudeSignal::Idle),
            _ => None,
        }
    }
}

pub struct SignalScanner {
    parser: Parser,
    collector: Collector,
}

#[derive(Default)]
struct Collector {
    signals: Vec<Signal>,
}

impl Perform for Collector {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if let Some(signal) = parse_osc(params) {
            self.signals.push(signal);
        }
    }
}

impl SignalScanner {
    pub fn new() -> SignalScanner {
        SignalScanner {
            parser: Parser::new(),
            collector: Collector::default(),
        }
    }

    pub fn scan(&mut self, bytes: &[u8]) -> Vec<Signal> {
        self.parser.advance(&mut self.collector, bytes);
        std::mem::take(&mut self.collector.signals)
    }
}

impl Default for SignalScanner {
    fn default() -> SignalScanner {
        SignalScanner::new()
    }
}

fn parse_osc(params: &[&[u8]]) -> Option<Signal> {
    match params {
        [b"777", b"claude-tyme", b"prompt"] => Some(Signal::Prompt),
        [b"777", b"claude-tyme", b"cwd", rest @ ..] => Some(Signal::Cwd(PathBuf::from(join(rest)))),
        [b"777", b"claude-tyme", b"exec", rest @ ..] => Some(Signal::Exec(join(rest))),
        [b"777", b"claude-tyme", b"submitted"] => Some(Signal::Submitted),
        [b"777", b"claude-tyme", b"claude", name, rest @ ..] => {
            ClaudeSignal::from_name(name).map(|kind| Signal::Claude(kind, join(rest)))
        }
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
        SignalScanner::new().scan(bytes)
    }

    #[test]
    fn prompt_mark() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;prompt\x07"),
            vec![Signal::Prompt]
        );
    }

    #[test]
    fn cwd_with_semicolon() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;cwd;/tmp/a;b\x07"),
            vec![Signal::Cwd("/tmp/a;b".into())]
        );
    }

    #[test]
    fn exec_word() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;exec;claude\x1b\\"),
            vec![Signal::Exec("claude".into())]
        );
    }

    #[test]
    fn submitted_ack() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;submitted\x07"),
            vec![Signal::Submitted]
        );
    }

    #[test]
    fn claude_events() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;claude;permission\x07"),
            vec![Signal::Claude(ClaudeSignal::Permission, String::new())]
        );
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;claude;stop-failure\x07"),
            vec![Signal::Claude(ClaudeSignal::StopFailure, String::new())]
        );
    }

    #[test]
    fn claude_events_carry_their_detail() {
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;claude;permission;Bash: echo a;b\x07"),
            vec![Signal::Claude(
                ClaudeSignal::Permission,
                "Bash: echo a;b".into()
            )]
        );
        assert_eq!(
            scan(b"\x1b]777;claude-tyme;claude;paused\x07"),
            vec![Signal::Claude(ClaudeSignal::Paused, String::new())]
        );
    }

    #[test]
    fn ignores_foreign_osc() {
        assert_eq!(
            scan(b"\x1b]777;notify;title;body\x07\x1b]0;title\x07\x1b]133;A\x07\x1b]133;D;0\x07"),
            vec![]
        );
    }

    #[test]
    fn sequence_split_across_reads() {
        let mut scanner = SignalScanner::new();
        assert_eq!(scanner.scan(b"out\x1b]777;claude-ty"), vec![]);
        assert_eq!(
            scanner.scan(b"me;exec;ls\x07more"),
            vec![Signal::Exec("ls".into())]
        );
    }
}
