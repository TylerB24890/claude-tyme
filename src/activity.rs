use crate::terminal::signals::{ClaudeSignal, Signal};

/// Declared in order of urgency, so a collapsed group shows the highest of its tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    Idle,
    Paused,
    Working,
    Done,
    Failed,
    NeedsYou,
}

impl Activity {
    /// NeedsYou comes from the input mode, not from here, so it also covers Claude's startup prompts.
    pub fn next(self, signal: &Signal) -> Activity {
        match signal {
            Signal::Claude(ClaudeSignal::PromptSubmit | ClaudeSignal::ToolDone, _) => {
                Activity::Working
            }
            Signal::Claude(ClaudeSignal::Stop, _) => Activity::Done,
            Signal::Claude(ClaudeSignal::Paused, _) => Activity::Paused,
            Signal::Claude(ClaudeSignal::StopFailure, _) => Activity::Failed,
            Signal::Claude(ClaudeSignal::SessionStart, _) | Signal::Prompt => Activity::Idle,
            Signal::Claude(ClaudeSignal::Idle, _) if self == Activity::Working => Activity::Idle,
            _ => self,
        }
    }

    pub fn seen(self) -> Activity {
        match self {
            Activity::Done | Activity::Failed => Activity::Idle,
            _ => self,
        }
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, Activity::NeedsYou | Activity::Done | Activity::Failed)
    }
}

/// The line a tab row shows in place of its branch: what Claude is waiting for, or why it failed. None leaves the current line; Some(None) clears it.
pub fn note(signal: &Signal) -> Option<Option<String>> {
    let Signal::Claude(kind, detail) = signal else {
        return matches!(signal, Signal::Prompt).then_some(None);
    };
    Some(match kind {
        ClaudeSignal::Permission if detail.is_empty() => Some("Needs approval".to_owned()),
        ClaudeSignal::Permission => Some(format!("Approve {detail}")),
        ClaudeSignal::Ask => Some("Question".to_owned()),
        ClaudeSignal::StopFailure if detail.is_empty() => Some("Failed".to_owned()),
        ClaudeSignal::StopFailure => {
            let reason = detail.replace('_', " ");
            let mut chars = reason.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
        }
        ClaudeSignal::Idle
        | ClaudeSignal::Reset
        | ClaudeSignal::AgentStart
        | ClaudeSignal::AgentStop
        | ClaudeSignal::ToolStart
        | ClaudeSignal::Asked
        | ClaudeSignal::Denied
        | ClaudeSignal::Status
        | ClaudeSignal::Suggest => return None,
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(signal: ClaudeSignal) -> Signal {
        Signal::Claude(signal, String::new())
    }

    #[test]
    fn stopping_with_background_work_pauses_until_claude_resumes() {
        let paused = Activity::Working.next(&claude(ClaudeSignal::Paused));
        assert_eq!(paused, Activity::Paused);
        assert_eq!(paused.next(&claude(ClaudeSignal::Idle)), Activity::Paused);
        assert_eq!(
            paused.next(&claude(ClaudeSignal::ToolDone)),
            Activity::Working
        );
        assert_eq!(paused.seen(), Activity::Paused);
    }

    #[test]
    fn notes_say_what_claude_is_waiting_for() {
        let with = |signal, detail: &str| note(&Signal::Claude(signal, detail.into()));
        assert_eq!(
            with(ClaudeSignal::Permission, "Bash: npm test"),
            Some(Some("Approve Bash: npm test".into()))
        );
        assert_eq!(with(ClaudeSignal::Ask, ""), Some(Some("Question".into())));
        assert_eq!(
            with(ClaudeSignal::StopFailure, "rate_limit"),
            Some(Some("Rate limit".into()))
        );
        assert_eq!(with(ClaudeSignal::ToolDone, ""), Some(None));
        assert_eq!(with(ClaudeSignal::Asked, ";;Bash;ls"), None);
        assert_eq!(with(ClaudeSignal::Status, ""), None);
        assert_eq!(note(&Signal::Submitted), None);
    }

    #[test]
    fn a_turn_works_then_finishes() {
        let working = Activity::Idle.next(&claude(ClaudeSignal::PromptSubmit));
        assert_eq!(working, Activity::Working);
        assert_eq!(
            working.next(&claude(ClaudeSignal::ToolDone)),
            Activity::Working
        );
        assert_eq!(working.next(&claude(ClaudeSignal::Stop)), Activity::Done);
        assert_eq!(
            working.next(&claude(ClaudeSignal::StopFailure)),
            Activity::Failed
        );
    }

    #[test]
    fn idle_notice_clears_only_a_stale_working() {
        let idle = claude(ClaudeSignal::Idle);
        assert_eq!(Activity::Working.next(&idle), Activity::Idle);
        assert_eq!(Activity::Done.next(&idle), Activity::Done);
        assert_eq!(Activity::Failed.next(&idle), Activity::Failed);
    }

    #[test]
    fn session_start_and_shell_prompt_reset() {
        for activity in [Activity::Working, Activity::Done, Activity::Failed] {
            assert_eq!(
                activity.next(&claude(ClaudeSignal::SessionStart)),
                Activity::Idle
            );
            assert_eq!(activity.next(&Signal::Prompt), Activity::Idle);
        }
    }

    #[test]
    fn permission_and_ask_leave_activity_alone() {
        for signal in [ClaudeSignal::Permission, ClaudeSignal::Ask] {
            assert_eq!(Activity::Working.next(&claude(signal)), Activity::Working);
        }
    }

    #[test]
    fn seen_clears_only_finished_turns() {
        assert_eq!(Activity::Done.seen(), Activity::Idle);
        assert_eq!(Activity::Failed.seen(), Activity::Idle);
        assert_eq!(Activity::Working.seen(), Activity::Working);
        assert_eq!(Activity::NeedsYou.seen(), Activity::NeedsYou);
    }

    #[test]
    fn urgency_order_puts_needs_you_first() {
        let most = [
            Activity::Working,
            Activity::NeedsYou,
            Activity::Done,
            Activity::Failed,
        ]
        .into_iter()
        .max();
        assert_eq!(most, Some(Activity::NeedsYou));
        assert!(Activity::Failed > Activity::Done);
        assert!(Activity::Done > Activity::Working);
    }
}
