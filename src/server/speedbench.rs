mod catalog;
mod report;

pub(super) use catalog::Catalog;

use super::state::ArenaMode;
use crate::agent::AIAgent;
use chrono::Utc;
use futures_util::future::join_all;
pub(super) use report::{AgentScore, Rates, Report, Task};
use report::{Attempt, Status};
use std::{collections::HashMap, io, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    fs,
    sync::{RwLock, Semaphore, mpsc},
    time::{Instant, timeout},
};
use uuid::Uuid;

pub(super) const MAX_AGENTS: usize = 8;
pub(super) const MAX_ROUNDS: usize = 10;
#[derive(Clone)]
pub(super) struct Speedbench {
    /// Holds `generated/` and `human/` task files.
    task_dir: PathBuf,
    directory: PathBuf,
    live: Arc<RwLock<HashMap<Uuid, Report>>>,
    permits: Arc<Semaphore>,
}

impl Default for Speedbench {
    fn default() -> Self {
        Self {
            task_dir: crate::inputs::configured("ARENA_SPEEDBENCH_TASKS", "speedbench"),
            directory: std::env::var_os("ARENA_SPEEDBENCH_RESULTS")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    dirs::data_local_dir()
                        .unwrap_or_else(std::env::temp_dir)
                        .join("ai-arena/speedbench")
                }),
            live: Default::default(),
            permits: Arc::new(Semaphore::new(MAX_AGENTS)),
        }
    }
}

impl Speedbench {
    pub async fn catalog(&self) -> Result<Catalog, String> {
        Catalog::load(&self.task_dir).await
    }

    pub async fn start(
        &self,
        roster: Vec<(AgentScore, AIAgent)>,
        tasks: Vec<Task>,
        rounds: usize,
        mode: ArenaMode,
    ) -> io::Result<Uuid> {
        let (agents, clients) = roster.into_iter().unzip();
        let report = Report {
            id: Uuid::new_v4(),
            started: Utc::now(),
            mode,
            status: Status::Running,
            suite: crate::agents::prompt::SPEEDBENCH_TASK_ID.to_owned(),
            tasks,
            rounds,
            agents,
            save_error: None,
        };
        let id = report.id;
        self.save(&report).await?;
        self.live.write().await.insert(id, report.clone());
        let bench = self.clone();
        tokio::spawn(async move { bench.run(report, clients).await });
        Ok(id)
    }

    async fn run(&self, mut report: Report, clients: Vec<AIAgent>) {
        let tasks = report.tasks.clone();
        let rounds = report.rounds;
        let (sender, mut receiver) = mpsc::channel(MAX_AGENTS);
        let workers = clients.into_iter().enumerate().map(|(slot, agent)| {
            let sender = sender.clone();
            let tasks = &tasks;
            async move {
                for _ in 0..rounds {
                    for task in tasks {
                        let permit = self
                            .permits
                            .acquire()
                            .await
                            .expect("benchmark semaphore stays open");
                        let request = task.request();
                        let start = Instant::now();
                        let reply =
                            timeout(Duration::from_secs(90), agent.completion(&request)).await;
                        let elapsed = start.elapsed();
                        drop(permit);
                        let attempt = Attempt::from_reply(task, elapsed, reply);
                        if sender.send((slot, attempt)).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let workers = join_all(workers);
        drop(sender);
        let collect = async {
            while let Some((slot, attempt)) = receiver.recv().await {
                report.agents[slot].attempts.push(attempt);
                self.publish(&mut report).await;
            }
            report.status = Status::Finished;
            self.publish(&mut report).await;
        };
        tokio::join!(workers, collect);
    }

    async fn publish(&self, report: &mut Report) {
        report.save_error = None;
        if let Err(e) = self.save(report).await {
            report.save_error = Some(format!("Could not save this update: {e}"));
        }
        self.live.write().await.insert(report.id, report.clone());
    }

    async fn save(&self, report: &Report) -> io::Result<()> {
        if report.mode == ArenaMode::Real {
            fs::create_dir_all(&self.directory).await?;
            let path = self.directory.join(format!("{}.json", report.id));
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, serde_json::to_vec(report)?).await?;
            fs::rename(tmp, path).await?;
        }
        Ok(())
    }

    async fn read(&self, id: Uuid) -> io::Result<Report> {
        let data = fs::read(self.directory.join(format!("{id}.json"))).await?;
        let mut report: Report = serde_json::from_slice(&data)?;
        if report.status == Status::Running {
            report.status = Status::Interrupted;
        }
        Ok(report)
    }

    pub async fn get(&self, id: Uuid) -> io::Result<Report> {
        if let Some(report) = self.live.read().await.get(&id).cloned() {
            return Ok(report);
        }
        self.read(id).await
    }

    pub async fn history(&self) -> io::Result<Vec<Report>> {
        let mut runs = self.live.read().await.clone();
        match fs::read_dir(&self.directory).await {
            Ok(mut entries) => {
                while let Some(entry) = entries.next_entry().await? {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json")
                        && let Some(id) = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(|s| s.parse::<Uuid>().ok())
                        && let std::collections::hash_map::Entry::Vacant(slot) = runs.entry(id)
                    {
                        slot.insert(self.read(id).await?);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut reports: Vec<_> = runs.into_values().collect();
        reports.sort_by_key(|r| std::cmp::Reverse(r.started));
        Ok(reports)
    }
}

#[cfg(test)]
mod tests;
