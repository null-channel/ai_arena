mod grader;

use super::state::ArenaMode;
use crate::agent::{AIAgent, MoveRequest};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, io, path::PathBuf, sync::Arc, time::Duration};
use tokio::{fs, sync::Mutex, time::timeout};
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Submission {
    pub program: String,
    pub tests: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Review {
    pub rating: Option<u8>,
    pub notes: String,
    pub updated: DateTime<Utc>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Report {
    pub id: Uuid,
    pub started: DateTime<Utc>,
    pub model: String,
    pub mode: ArenaMode,
    pub task: String,
    pub running: bool,
    pub status: String,
    pub submission: Option<Submission>,
    pub score: Option<grader::Score>,
    pub review: Option<Review>,
}

#[derive(Clone)]
pub(super) struct Codebench {
    inputs: PathBuf,
    results: PathBuf,
    live: Arc<Mutex<HashMap<Uuid, Report>>>,
}

impl Default for Codebench {
    fn default() -> Self {
        Self {
            inputs: crate::inputs::configured("ARENA_CODEBENCH_TASKS", "codebench"),
            results: std::env::var_os("ARENA_CODEBENCH_RESULTS")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    dirs::data_local_dir()
                        .unwrap_or_else(std::env::temp_dir)
                        .join("ai-arena/codebench")
                }),
            live: Default::default(),
        }
    }
}

impl Codebench {
    async fn input(&self, name: &str) -> io::Result<String> {
        let path = self.inputs.join(name);
        fs::read_to_string(&path)
            .await
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))
    }

    pub async fn task(&self) -> io::Result<String> {
        let prompt = self.input("task.txt").await?;
        if prompt.trim().is_empty() {
            return Err(io::Error::other(format!(
                "{}: empty prompt",
                self.inputs.join("task.txt").display()
            )));
        }
        Ok(prompt)
    }

    async fn checks(&self) -> io::Result<Vec<grader::Case>> {
        let json = self.input("checks.json").await?;
        let path = self.inputs.join("checks.json");
        let cases: Vec<grader::Case> = serde_json::from_str(&json)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        if cases.is_empty() {
            return Err(io::Error::other(format!(
                "{}: empty check list",
                path.display()
            )));
        }
        Ok(cases)
    }

    async fn save(&self, report: &Report) -> io::Result<()> {
        if report.mode == ArenaMode::Real {
            fs::create_dir_all(&self.results).await?;
            let path = self.results.join(format!("{}.json", report.id));
            let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
            fs::write(&tmp, serde_json::to_vec_pretty(report)?).await?;
            fs::rename(tmp, path).await?;
        }
        Ok(())
    }

    async fn read(&self, id: Uuid) -> io::Result<Report> {
        let bytes = fs::read(self.results.join(format!("{id}.json"))).await?;
        let mut report: Report = serde_json::from_slice(&bytes)?;
        if report.running {
            report.running = false;
            report.status = "Interrupted before scoring finished".into();
        }
        Ok(report)
    }

    pub async fn get(&self, id: Uuid) -> io::Result<Report> {
        if let Some(report) = self.live.lock().await.get(&id).cloned() {
            return Ok(report);
        }
        self.read(id).await
    }

    pub async fn history(&self) -> io::Result<Vec<Report>> {
        let mut reports = self.live.lock().await.clone();
        match fs::read_dir(&self.results).await {
            Ok(mut entries) => {
                while let Some(entry) = entries.next_entry().await? {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json")
                        && let Some(id) = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(|s| s.parse().ok())
                        && let std::collections::hash_map::Entry::Vacant(slot) = reports.entry(id)
                    {
                        slot.insert(self.read(id).await?);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut reports: Vec<_> = reports.into_values().collect();
        reports.sort_by_key(|report| std::cmp::Reverse(report.started));
        Ok(reports)
    }

    pub async fn review(&self, id: Uuid, rating: Option<u8>, notes: String) -> io::Result<()> {
        if rating.is_some_and(|r| !(1..=5).contains(&r))
            || notes.trim().is_empty()
            || notes.chars().count() > 8000
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter 1 to 8,000 characters of notes. An optional rating must be from 1 to 5.",
            ));
        }
        let mut live = self.live.lock().await;
        let mut report = match live.get(&id) {
            Some(r) => r.clone(),
            None => self.read(id).await?,
        };
        if report.running || report.submission.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "A finished submission is required for review.",
            ));
        }
        report.review = Some(Review {
            rating,
            notes: notes.trim().into(),
            updated: Utc::now(),
        });
        self.save(&report).await?;
        live.insert(id, report);
        Ok(())
    }

    async fn publish(&self, report: &Report) -> io::Result<()> {
        self.save(report).await?;
        self.live.lock().await.insert(report.id, report.clone());
        Ok(())
    }

    pub async fn start(
        &self,
        mut agent: AIAgent,
        model: String,
        mode: ArenaMode,
    ) -> io::Result<Uuid> {
        let (task, cases) = tokio::try_join!(self.task(), self.checks())?;
        let id = Uuid::new_v4();
        let mut report = Report {
            id,
            started: Utc::now(),
            model,
            mode,
            task,
            running: true,
            status: "Generating program and tests".into(),
            submission: None,
            score: None,
            review: None,
        };
        self.publish(&report).await?;
        let bench = self.clone();
        tokio::spawn(async move {
            if let AIAgent::Anthropic(agent) = &mut agent {
                agent.set_default_max_tokens(8192);
            }
            let result = async {
                let submission = generate(&agent, &report.task).await?;
                report.submission = Some(submission);
                report.status = "Analyzing code and running tests".into();
                bench
                    .publish(&report)
                    .await
                    .map_err(|e| format!("Could not save generated code: {e}"))?;
                let score = grader::grade(report.submission.as_ref().unwrap(), cases).await;
                let status = if score.errors.is_empty() {
                    "Scored"
                } else {
                    "Finished with grading errors"
                };
                report.score = Some(score);
                Ok::<_, String>(status.to_string())
            }
            .await;
            report.status = result.unwrap_or_else(|error| error);
            report.running = false;
            if let Err(e) = bench.publish(&report).await {
                report.status = format!("{} · Could not save report: {e}", report.status);
                bench.live.lock().await.insert(id, report);
            }
        });
        Ok(id)
    }
}

async fn generate(agent: &AIAgent, task: &str) -> Result<Submission, String> {
    let request = MoveRequest {
        turn_index: 0, game_id: crate::agents::prompt::CODEBENCH_TASK_ID.into(), state: json!({"task": task, "deliverable": "Implement the entire task now. Put the implementation, starting with Python code, in program. Put the complete runnable unittest module in tests. Both fields must contain source code, including newlines. The grader writes these strings directly to disk."}),
        instructions: Some("Write the complete program and its tests. Return JSON with the source of each file as a string, without Markdown fences.".into()),
        expected_move_schema: json!({"type":"object","required":["program","tests"],"properties":{
            "program":{"type":"string","description":"Complete Python implementation defining run(commands) in ledger.py"},
            "tests":{"type":"string","description":"Complete Python unittest suite importing ledger in test_ledger.py"}
        }}),
    };
    let answer = timeout(Duration::from_secs(300), async {
        match agent {
            AIAgent::Ollama(local) => local.generate_structured(&request).await,
            _ => agent.execute_turn(&request).await,
        }
    })
    .await
    .map_err(|_| "Generation timed out.")?
    .map_err(|error| match error {
        crate::agent::AgentError::InvalidResponse(_) => "The model returned invalid JSON.",
        _ => "Model request failed. Check the configured model, endpoint and credentials.",
    })?;
    let submission: Submission = serde_json::from_value(answer.chosen_move)
        .map_err(|_| "Expected program and tests as JSON strings.")?;
    if submission.program.trim().is_empty()
        || submission.program.len() + submission.tests.len() > 131_072
    {
        return Err("Expected a nonempty program and at most 128 KiB of generated files.".into());
    }
    Ok(submission)
}

#[cfg(test)]
mod tests;
