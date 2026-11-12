use crate::terminal::signals::{ClaudeSignal, Signal};

/// Declared in order of urgency, so a collapsed group shows the highest of its tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    Idle,
    Working,
    Done,
    Failed,
    NeedsYou,
}

impl Activity {
    /// NeedsYou comes from the input mode, not from here, so it also covers Claude's startup prompts.
    pub fn next(self, signal: &Signal) -> Activity {
        match signal {
            Signal::Claude(ClaudeSignal::PromptSubmit | ClaudeSignal::ToolDone) => {
                Activity::Working
            }
            Signal::Claude(ClaudeSignal::Stop) => Activity::Done,
            Signal::Claude(ClaudeSignal::StopFailure) => Activity::Failed,
            Signal::Claude(ClaudeSignal::SessionStart) | Signal::Prompt => Activity::Idle,
            Signal::Claude(ClaudeSignal::Idle) if self == Activity::Working => Activity::Idle,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn claude(signal: ClaudeSignal) -> Signal {
        Signal::Claude(signal)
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
