use super::ArenaMode;
use crate::agent::{AgentResult, Completion, MoveRequest, TokenUsage};
use crate::inputs::Origin;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::server) struct Task {
    pub id: String,
    /// Saved reports written before the key became `groups` use `group`.
    #[serde(default, alias = "group")]
    pub groups: Vec<String>,
    pub title: String,
    pub prompt: String,
    pub expected: Value,
    /// Set from the task's folder when the catalog loads. Saved reports from
    /// before origins existed only held generated tasks.
    #[serde(default)]
    pub origin: Origin,
}

impl Task {
    pub(super) fn request(&self) -> MoveRequest {
        MoveRequest {
            turn_index: 0,
            game_id: crate::agents::prompt::SPEEDBENCH_TASK_ID.into(),
            state: json!({"task": self.prompt}),
            expected_move_schema: json!({"type":"object", "properties":{"answer":{}}, "required":["answer"], "additionalProperties":false}),
            instructions: Some("Put the requested value in the answer field.".into()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::server) enum Status {
    Running,
    Finished,
    Interrupted,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Finished => "Finished",
            Self::Interrupted => "Interrupted",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::server) struct Report {
    pub id: Uuid,
    pub started: DateTime<Utc>,
    pub status: Status,
    pub suite: String,
    pub mode: ArenaMode,
    pub tasks: Vec<Task>,
    pub rounds: usize,
    pub agents: Vec<AgentScore>,
    pub save_error: Option<String>,
}

impl Report {
    pub fn running(&self) -> bool {
        self.status == Status::Running
    }
    pub fn planned(&self) -> usize {
        self.rounds * self.tasks.len()
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(in crate::server) struct Rates {
    pub input: f64,
    pub output: f64,
}

impl Rates {
    pub fn cost(self, usage: TokenUsage) -> f64 {
        (usage.input as f64 * self.input + usage.output as f64 * self.output) / 1_000_000.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::server) enum Outcome {
    Correct,
    Incorrect,
    Invalid,
    Error,
    Timeout,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Correct => "Correct",
            Self::Incorrect => "Incorrect",
            Self::Invalid => "Invalid answer format",
            Self::Error => "Request failed",
            Self::Timeout => "Timed out",
        }
    }
    fn has_reply(self) -> bool {
        !matches!(self, Self::Error | Self::Timeout)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::server) struct Attempt {
    pub outcome: Outcome,
    pub elapsed_ms: u64,
    pub usage: Option<TokenUsage>,
    pub reply: String,
    pub inference_host: Option<String>,
    pub reported_cost_usd: Option<f64>,
}

impl Attempt {
    pub(super) fn from_reply(
        task: &Task,
        elapsed: Duration,
        result: Result<AgentResult<Completion>, tokio::time::error::Elapsed>,
    ) -> Self {
        let mut inference_host = None;
        let mut reported_cost_usd = None;
        let (outcome, usage, reply) = match result {
            Ok(Ok(reply)) => {
                inference_host = reply.inference_host;
                reported_cost_usd = reply.reported_cost_usd;
                let outcome = match serde_json::from_str::<Value>(&reply.content) {
                    Ok(Value::Object(obj)) if obj.len() == 1 && obj.contains_key("answer") => {
                        if obj["answer"] == task.expected {
                            Outcome::Correct
                        } else {
                            Outcome::Incorrect
                        }
                    }
                    _ => Outcome::Invalid,
                };
                let mut chars = reply.content.chars();
                let mut preview: String = chars.by_ref().take(1024).collect();
                if chars.next().is_some() {
                    preview.push('…');
                }
                (outcome, reply.usage, preview)
            }
            Ok(Err(_)) => (
                Outcome::Error,
                None,
                "Check the model, credentials and provider availability.".into(),
            ),
            Err(_) => (
                Outcome::Timeout,
                None,
                "The request exceeded 90 seconds.".into(),
            ),
        };
        Self {
            outcome,
            usage,
            reply,
            inference_host,
            reported_cost_usd,
            elapsed_ms: elapsed.as_millis() as u64,
        }
    }

    pub fn cost_label(&self, rates: &Option<Rates>) -> String {
        money(self.cost(*rates))
    }

    fn cost(&self, rates: Option<Rates>) -> Option<f64> {
        self.reported_cost_usd.or_else(|| {
            self.usage
                .zip(rates)
                .map(|(usage, rates)| rates.cost(usage))
        })
    }
}

fn money(amount: Option<f64>) -> String {
    amount
        .map(|n| format!("${n:.6}"))
        .unwrap_or_else(|| "Unavailable".into())
}

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::server) struct AgentScore {
    pub model: String,
    pub pinned_host: Option<String>,
    pub rates: Option<Rates>,
    pub attempts: Vec<Attempt>,
}

impl AgentScore {
    pub fn accuracy(&self) -> String {
        let n = self.attempts.len();
        if n == 0 {
            return "—".into();
        }
        let passed = self
            .attempts
            .iter()
            .filter(|a| a.outcome == Outcome::Correct)
            .count();
        format!("{passed}/{n} ({:.0}%)", 100.0 * passed as f64 / n as f64)
    }

    pub fn median(&self) -> String {
        let mut times: Vec<_> = self
            .attempts
            .iter()
            .filter(|a| a.outcome.has_reply())
            .map(|a| a.elapsed_ms)
            .collect();
        if times.is_empty() {
            return "—".into();
        }
        times.sort_unstable();
        let middle = times.len() / 2;
        let ms = (times[middle] as f64 + times[(times.len() - 1) / 2] as f64) / 2.0;
        format!("{ms:.1} ms")
    }

    pub fn total_cost(&self) -> String {
        if self.attempts.is_empty() {
            return "—".into();
        }
        let cost = self
            .attempts
            .iter()
            .map(|attempt| attempt.cost(self.rates))
            .sum::<Option<f64>>();
        money(cost)
    }
}
