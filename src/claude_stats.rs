use std::time::Instant;

use serde_json::Value;

use crate::terminal::signals::ClaudeSignal;

#[derive(Default)]
pub struct ClaudeStats {
    pub usage: Option<Usage>,
    pub agents: Vec<Agent>,
    pub checks: Vec<Check>,
}

/// Claude's own figures from its status line. A field Claude left out stays `None` so it is hidden, never shown as zero.
#[derive(Debug, PartialEq)]
pub struct Usage {
    pub model: String,
    pub effort: Option<String>,
    pub context_percent: Option<f32>,
    pub context_tokens: Option<u64>,
    pub context_size: Option<u64>,
    pub cost_usd: Option<f64>,
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
}

#[derive(Debug, PartialEq)]
pub struct Limit {
    pub percent: f32,
    pub resets_at: Option<u64>,
}

pub struct Agent {
    pub id: String,
    pub kind: String,
    pub started: Instant,
    pub stopped: Option<Instant>,
    pub tool: Option<String>,
    pub preview: String,
    pub tools_run: usize,
}

pub struct Check {
    pub id: String,
    pub agent: String,
    pub tool: String,
    pub preview: String,
    pub outcome: Outcome,
    pub added: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Allowed,
    Asked,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    File,
    Shell,
    Other,
}

#[derive(Default)]
pub struct GateCounts {
    pub allowed: usize,
    pub asked: usize,
    pub denied: usize,
    pub file: usize,
    pub shell: usize,
    pub other: usize,
}

impl ClaudeStats {
    pub fn apply(&mut self, kind: ClaudeSignal, detail: &str, now: Instant) {
        match kind {
            ClaudeSignal::Reset => *self = ClaudeStats::default(),
            ClaudeSignal::PromptSubmit => self.agents.retain(|agent| agent.stopped.is_none()),
            ClaudeSignal::AgentStart => {
                let (id, kind) = detail.split_once(';').unwrap_or((detail, ""));
                if !id.is_empty() {
                    self.agents.push(Agent {
                        id: id.to_owned(),
                        kind: kind.to_owned(),
                        started: now,
                        stopped: None,
                        tool: None,
                        preview: String::new(),
                        tools_run: 0,
                    });
                }
            }
            ClaudeSignal::Stop => {
                for agent in self
                    .agents
                    .iter_mut()
                    .filter(|agent| agent.stopped.is_none())
                {
                    agent.stopped = Some(now);
                }
            }
            ClaudeSignal::AgentStop => {
                if let Some(agent) = self.running(detail) {
                    agent.stopped = Some(now);
                }
            }
            ClaudeSignal::ToolStart => {
                let mut fields = detail.splitn(4, ';');
                let mut next = || fields.next().unwrap_or("").to_owned();
                let (id, agent, tool, preview) = (next(), next(), next(), next());
                if let Some(card) = self.running(&agent) {
                    card.tool = Some(tool.clone());
                    card.preview = preview.clone();
                    card.tools_run += 1;
                }
                self.checks.push(Check {
                    id,
                    agent,
                    tool,
                    preview,
                    outcome: Outcome::Allowed,
                    added: now,
                });
            }
            ClaudeSignal::Asked => self.settle(detail, Outcome::Asked),
            ClaudeSignal::Denied => self.settle(detail, Outcome::Denied),
            _ => {}
        }
    }

    pub fn counts(&self) -> GateCounts {
        let mut counts = GateCounts::default();
        for check in &self.checks {
            *match check.outcome {
                Outcome::Allowed => &mut counts.allowed,
                Outcome::Asked => &mut counts.asked,
                Outcome::Denied => &mut counts.denied,
            } += 1;
            *match check.kind() {
                Kind::File => &mut counts.file,
                Kind::Shell => &mut counts.shell,
                Kind::Other => &mut counts.other,
            } += 1;
        }
        counts
    }

    fn running(&mut self, id: &str) -> Option<&mut Agent> {
        if id.is_empty() {
            return None;
        }
        self.agents
            .iter_mut()
            .find(|agent| agent.id == id && agent.stopped.is_none())
    }

    /// Some hooks carry no tool-use id; those match the newest check still allowed for the same agent, tool and preview.
    fn settle(&mut self, detail: &str, outcome: Outcome) {
        let mut fields = detail.splitn(4, ';');
        let mut next = || fields.next().unwrap_or("");
        let (id, agent, tool, preview) = (next(), next(), next(), next());
        let check = if id.is_empty() {
            self.checks.iter_mut().rev().find(|check| {
                check.outcome == Outcome::Allowed
                    && check.agent == agent
                    && check.tool == tool
                    && check.preview == preview
            })
        } else {
            self.checks.iter_mut().rev().find(|check| check.id == id)
        };
        if let Some(check) = check {
            check.outcome = outcome;
        }
    }
}

impl Check {
    pub fn kind(&self) -> Kind {
        match self.tool.as_str() {
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "Read" => Kind::File,
            "Bash" => Kind::Shell,
            _ => Kind::Other,
        }
    }
}

impl Usage {
    pub fn parse(json: &str) -> Option<Usage> {
        let value: Value = serde_json::from_str(json).ok()?;
        let number = |path: &str| value.pointer(path).and_then(Value::as_f64);
        let limit = |window: &str| {
            Some(Limit {
                percent: number(&format!("/rate_limits/{window}/used_percentage"))? as f32,
                resets_at: value
                    .pointer(&format!("/rate_limits/{window}/resets_at"))
                    .and_then(Value::as_u64),
            })
        };
        Some(Usage {
            model: value
                .pointer("/model/display_name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            effort: value
                .pointer("/effort/level")
                .and_then(Value::as_str)
                .map(str::to_owned),
            context_percent: number("/context_window/used_percentage").map(|n| n as f32),
            context_tokens: value
                .pointer("/context_window/total_input_tokens")
                .and_then(Value::as_u64),
            context_size: value
                .pointer("/context_window/context_window_size")
                .and_then(Value::as_u64),
            cost_usd: number("/cost/total_cost_usd"),
            five_hour: limit("five_hour"),
            seven_day: limit("seven_day"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(events: &[(ClaudeSignal, &str)]) -> ClaudeStats {
        let mut stats = ClaudeStats::default();
        for (kind, detail) in events {
            stats.apply(*kind, detail, Instant::now());
        }
        stats
    }

    #[test]
    fn asked_and_denied_recolour_their_check_by_id() {
        let stats = run(&[
            (ClaudeSignal::ToolStart, "a;;Bash;ls"),
            (ClaudeSignal::ToolStart, "b;;Edit;x"),
            (ClaudeSignal::Asked, "a;;Bash"),
            (ClaudeSignal::Denied, "b;;Edit"),
        ]);
        let counts = stats.counts();
        assert_eq!((counts.allowed, counts.asked, counts.denied), (0, 1, 1));
        assert_eq!((counts.file, counts.shell, counts.other), (1, 1, 0));
    }

    #[test]
    fn asked_without_id_matches_newest_allowed_check_with_its_preview() {
        let stats = run(&[
            (ClaudeSignal::ToolStart, "a;;Bash;ls"),
            (ClaudeSignal::ToolStart, "b;;Bash;pwd"),
            (ClaudeSignal::ToolStart, "c;;Bash;ls"),
            (ClaudeSignal::ToolStart, "d;;Bash;pwd"),
            (ClaudeSignal::Asked, ";;Bash;ls"),
        ]);
        let outcomes: Vec<Outcome> = stats.checks.iter().map(|check| check.outcome).collect();
        assert_eq!(
            outcomes,
            [
                Outcome::Allowed,
                Outcome::Allowed,
                Outcome::Asked,
                Outcome::Allowed
            ]
        );
    }

    #[test]
    fn agent_tools_update_its_card() {
        let stats = run(&[
            (ClaudeSignal::AgentStart, ";Plan"),
            (ClaudeSignal::AgentStart, "ag1;Explore"),
            (ClaudeSignal::ToolStart, "t;ag1;Grep;foo"),
            (ClaudeSignal::ToolStart, "u;ag1;Read;a.rs"),
        ]);
        let agent = &stats.agents[0];
        assert_eq!(agent.kind, "Explore");
        assert_eq!(agent.tool.as_deref(), Some("Read"));
        assert_eq!(agent.preview, "a.rs");
        assert_eq!(agent.tools_run, 2);
    }

    #[test]
    fn new_prompt_drops_finished_agents_and_reset_clears_all() {
        let mut stats = run(&[
            (ClaudeSignal::AgentStart, "ag1;Explore"),
            (ClaudeSignal::AgentStart, "ag2;Plan"),
            (ClaudeSignal::AgentStop, "ag1"),
            (ClaudeSignal::ToolStart, "t;;Bash;ls"),
            (ClaudeSignal::PromptSubmit, ""),
        ]);
        let ids: Vec<&str> = stats.agents.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, ["ag2"]);
        stats.usage = Usage::parse(r#"{"model":{"display_name":"Opus"}}"#);
        stats.apply(ClaudeSignal::Reset, "", Instant::now());
        assert!(stats.agents.is_empty() && stats.checks.is_empty() && stats.usage.is_none());
    }

    #[test]
    fn stopping_ends_agents_that_never_reported_their_end() {
        let stats = run(&[
            (ClaudeSignal::AgentStart, "ag1;Explore"),
            (ClaudeSignal::Stop, ""),
        ]);
        assert!(stats.agents[0].stopped.is_some());
    }

    #[test]
    fn usage_hides_absent_fields() {
        let usage =
            Usage::parse(r#"{"model":{"display_name":"Opus 5.5"},"cost":{"total_cost_usd":3.71}}"#)
                .unwrap();
        assert_eq!(usage.model, "Opus 5.5");
        assert_eq!(usage.cost_usd, Some(3.71));
        assert_eq!(usage.effort, None);
        assert_eq!(usage.context_percent, None);
        assert!(usage.five_hour.is_none() && usage.seven_day.is_none());
        assert!(Usage::parse("{").is_none());
    }
}
