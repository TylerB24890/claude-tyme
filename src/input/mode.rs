use std::path::Path;

use crate::terminal::signals::{ClaudeSignal, Signal};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Starting,
    Shell { box_on: bool },
    Running,
    Claude(ClaudeBox),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClaudeBox {
    Visible,
    Hidden(HideReason),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HideReason {
    Claude,
    Manual,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModeEvent {
    Signal(Signal),
    Toggle,
    Handoff,
    EscWhileHidden,
}

const CLAUDE_VISIBLE: Mode = Mode::Claude(ClaudeBox::Visible);

/// Claude's startup prompts, like folder trust, fire no hooks, so keys go to Claude until it reports a session start.
const CLAUDE_STARTING: Mode = Mode::Claude(ClaudeBox::Hidden(HideReason::Claude));

impl Mode {
    pub fn next(self, event: &ModeEvent) -> Mode {
        use ClaudeSignal::*;

        match (self, event) {
            (_, ModeEvent::Signal(Signal::Prompt)) => Mode::Shell { box_on: true },
            (Mode::Claude(_), ModeEvent::Signal(Signal::Exec(_))) => self,
            (_, ModeEvent::Signal(Signal::Exec(word))) if is_claude(word) => CLAUDE_STARTING,
            (_, ModeEvent::Signal(Signal::Exec(_))) => Mode::Running,
            (Mode::Shell { .. }, ModeEvent::Signal(Signal::Submitted)) => Mode::Running,
            (Mode::Running, ModeEvent::Signal(Signal::Claude(SessionStart, _))) => CLAUDE_VISIBLE,
            (
                Mode::Claude(ClaudeBox::Visible),
                ModeEvent::Signal(Signal::Claude(Permission | Ask, _)) | ModeEvent::Handoff,
            ) => Mode::Claude(ClaudeBox::Hidden(HideReason::Claude)),
            (
                Mode::Claude(ClaudeBox::Hidden(HideReason::Claude)),
                ModeEvent::Signal(Signal::Claude(
                    SessionStart | PromptSubmit | ToolDone | Stop | Paused | StopFailure | Idle,
                    _,
                ))
                | ModeEvent::EscWhileHidden,
            ) => CLAUDE_VISIBLE,
            (Mode::Shell { box_on }, ModeEvent::Toggle) => Mode::Shell { box_on: !box_on },
            (Mode::Claude(ClaudeBox::Visible), ModeEvent::Toggle) => {
                Mode::Claude(ClaudeBox::Hidden(HideReason::Manual))
            }
            (Mode::Claude(ClaudeBox::Hidden(_)), ModeEvent::Toggle) => CLAUDE_VISIBLE,
            _ => self,
        }
    }

    pub fn waiting_on_user(&self) -> bool {
        *self == Mode::Claude(ClaudeBox::Hidden(HideReason::Claude))
    }

    pub fn is_claude(&self) -> bool {
        matches!(self, Mode::Claude(_))
    }

    pub fn idle(&self) -> bool {
        matches!(self, Mode::Shell { .. } | Mode::Starting)
    }

    pub fn box_active(&self) -> bool {
        matches!(
            self,
            Mode::Shell { box_on: true } | Mode::Claude(ClaudeBox::Visible)
        )
    }
}

/// A tool call other than the one whose prompt is open finished, so the prompt still needs the keys. The shell plugin's lines carry no call id, so there only the agent tells them apart.
pub fn tool_done_elsewhere(signal: &Signal, asker: &str, asked_call: &str) -> bool {
    let Signal::Claude(ClaudeSignal::ToolDone, detail) = signal else {
        return false;
    };

    let (agent, call) = detail.split_once(';').unwrap_or((detail, ""));
    if call.is_empty() || asked_call.is_empty() {
        agent != asker
    } else {
        call != asked_call
    }
}

fn is_claude(word: &str) -> bool {
    Path::new(word)
        .file_name()
        .is_some_and(|name| name == "claude")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::signals::{ClaudeSignal, Signal};

    const SHELL_ON: Mode = Mode::Shell { box_on: true };
    const VISIBLE: Mode = Mode::Claude(ClaudeBox::Visible);
    const HIDDEN_CLAUDE: Mode = Mode::Claude(ClaudeBox::Hidden(HideReason::Claude));

    fn sig(signal: Signal) -> ModeEvent {
        ModeEvent::Signal(signal)
    }

    fn claude(signal: ClaudeSignal) -> ModeEvent {
        ModeEvent::Signal(Signal::Claude(signal, String::new()))
    }

    #[test]
    fn starts_shell_on_prompt() {
        assert_eq!(Mode::Starting.next(&sig(Signal::Prompt)), SHELL_ON);
    }

    #[test]
    fn exec_claude_enters_claude_mode_hidden_until_session_start() {
        let started = SHELL_ON.next(&sig(Signal::Exec("/opt/bin/claude".into())));
        assert_eq!(started, HIDDEN_CLAUDE);
        assert_eq!(started.next(&claude(ClaudeSignal::SessionStart)), VISIBLE);
    }

    #[test]
    fn exec_other_runs() {
        assert_eq!(
            SHELL_ON.next(&sig(Signal::Exec("vim".into()))),
            Mode::Running
        );
        assert_eq!(SHELL_ON.next(&sig(Signal::Submitted)), Mode::Running);
    }

    #[test]
    fn session_start_upgrades_running() {
        assert_eq!(
            Mode::Running.next(&claude(ClaudeSignal::SessionStart)),
            VISIBLE
        );
    }

    #[test]
    fn permission_hides_then_tool_done_shows() {
        let hidden = VISIBLE.next(&claude(ClaudeSignal::Permission));
        assert_eq!(hidden, HIDDEN_CLAUDE);
        assert_eq!(hidden.next(&claude(ClaudeSignal::ToolDone)), VISIBLE);
        let done_by = |agent: &str| Signal::Claude(ClaudeSignal::ToolDone, agent.into());
        assert!(tool_done_elsewhere(&done_by("ag1"), "", ""));
        assert!(!tool_done_elsewhere(&done_by("ag1"), "ag1", ""));
        assert!(!tool_done_elsewhere(&done_by(""), "", ""));
        assert!(!tool_done_elsewhere(
            &Signal::Claude(ClaudeSignal::Stop, "ag1".into()),
            "",
            ""
        ));
        assert!(tool_done_elsewhere(&done_by(";tu2"), "", "tu1"));
        assert!(!tool_done_elsewhere(&done_by(";tu1"), "", "tu1"));
    }

    #[test]
    fn esc_while_hidden_shows() {
        assert_eq!(HIDDEN_CLAUDE.next(&ModeEvent::EscWhileHidden), VISIBLE);
    }

    #[test]
    fn manual_hide_ignores_claude_show_signals() {
        let manual = VISIBLE.next(&ModeEvent::Toggle);
        assert_eq!(manual, Mode::Claude(ClaudeBox::Hidden(HideReason::Manual)));
        assert_eq!(manual.next(&claude(ClaudeSignal::Stop)), manual);
        assert_eq!(manual.next(&ModeEvent::EscWhileHidden), manual);
        assert_eq!(manual.next(&ModeEvent::Toggle), VISIBLE);
    }

    #[test]
    fn exec_inside_claude_is_ignored() {
        assert_eq!(VISIBLE.next(&sig(Signal::Exec("git".into()))), VISIBLE);
    }

    #[test]
    fn prompt_always_returns_to_shell_mode() {
        let modes = [
            VISIBLE,
            HIDDEN_CLAUDE,
            Mode::Claude(ClaudeBox::Hidden(HideReason::Manual)),
            Mode::Running,
            Mode::Shell { box_on: false },
        ];
        for mode in modes {
            assert_eq!(mode.next(&sig(Signal::Prompt)), SHELL_ON);
        }
    }

    #[test]
    fn toggle_flips_shell_box() {
        assert_eq!(
            SHELL_ON.next(&ModeEvent::Toggle),
            Mode::Shell { box_on: false }
        );
    }
}
