use super::Submission;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

#[derive(Clone, Default, Deserialize, Serialize)]
pub(in crate::server) struct Size {
    pub physical: usize,
    pub lint_count: Option<usize>,
    #[serde(default)]
    pub lint: Vec<String>,
    pub code: usize,
    pub functions: Option<usize>,
    pub classes: Option<usize>,
    pub error: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::server) struct Sizes {
    pub program: Size,
    pub tests: Size,
}

impl Sizes {
    pub fn rows(&self) -> [(&'static str, &Size); 2] {
        [
            ("ledger.py", &self.program),
            ("test_ledger.py", &self.tests),
        ]
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::server) struct TestStats {
    pub run: usize,
    pub skipped: usize,
    pub failures: usize,
    pub errors: usize,
    pub covered: Option<usize>,
    pub executable: Option<usize>,
    pub coverage_error: Option<String>,
    pub missing: Vec<usize>,
    pub diagnostics: Vec<String>,
}

impl TestStats {
    pub fn percent(&self) -> String {
        match (self.covered, self.executable) {
            (Some(n), Some(total)) if total > 0 => {
                format!(" ({:.1}%)", 100.0 * n as f64 / total as f64)
            }
            _ => String::new(),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Case {
    title: String,
    commands: Value,
    expected: Value,
}

#[derive(Clone, Deserialize, Serialize)]
pub(in crate::server) struct Check {
    /// Saved reports written before the rename use `name`.
    #[serde(alias = "name")]
    pub title: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(in crate::server) struct Score {
    pub sizes: Option<Sizes>,
    pub suite: Option<TestStats>,
    pub checks: Vec<Check>,
    pub errors: Vec<String>,
}

impl Score {
    pub fn passed(&self) -> usize {
        self.checks.iter().filter(|case| case.passed).count()
    }
}

pub(super) async fn grade(submission: &Submission, cases: Vec<Case>) -> Score {
    let mut score = Score::default();
    let input = json!(submission);
    match stage("static", &input).await {
        Ok(sizes) => score.sizes = Some(sizes),
        Err(error) => score.errors.push(format!("Static analysis: {error}")),
    }
    match stage("tests", &input).await {
        Ok(suite) => score.suite = Some(suite),
        Err(error) => score.errors.push(format!("Generated tests: {error}")),
    }
    let commands: Vec<_> = cases.iter().map(|case| &case.commands).collect();
    let input = json!({"program": submission.program, "cases": commands});
    match stage::<Vec<Value>>("checks", &input).await {
        Ok(answers) if answers.len() == cases.len() => {
            for (case, answer) in cases.into_iter().zip(answers) {
                let passed = answer.get("output") == Some(&case.expected);
                let detail = if passed {
                    String::new()
                } else {
                    format!("Expected {}. Received {answer}.", case.expected)
                        .chars()
                        .take(2000)
                        .collect()
                };
                score.checks.push(Check {
                    title: case.title,
                    passed,
                    detail,
                });
            }
        }
        Ok(_) => score
            .errors
            .push("Acceptance checks returned an incomplete result.".into()),
        Err(error) => score.errors.push(format!("Acceptance checks: {error}")),
    }
    score
}

async fn read_bounded(stream: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(262_145).read_to_end(&mut bytes).await?;
    if bytes.len() > 262_144 {
        return Err(std::io::Error::other("Grader output limit exceeded."));
    }
    Ok(bytes)
}

async fn stage<T: DeserializeOwned>(name: &str, input: &Value) -> Result<T, String> {
    let container = format!("codebench-{}", uuid::Uuid::new_v4().simple());
    let mut child = Command::new("docker")
        .args([
            "run",
            "--pull=never",
            "--rm",
            "-i",
            "--name",
            &container,
            "--network=none",
            "--read-only",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--user=65534:65534",
            "--memory=192m",
            "--memory-swap=192m",
            "--cpus=1",
            "--pids-limit=32",
            "--log-driver=none",
            "--tmpfs=/tmp:rw,noexec,nosuid,size=16m,mode=1777",
            "ai-arena-codebench:v1",
            name,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Cannot start Docker: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let bytes = serde_json::to_vec(input).map_err(|e| e.to_string())?;
    let result = timeout(Duration::from_secs(35), async {
        tokio::try_join!(
            async move {
                // Docker can exit before reading the submission (e.g. missing image).
                match stdin.write_all(&bytes).await {
                    Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                    result => result,
                }
            },
            read_bounded(stdout),
            read_bounded(stderr),
            child.wait()
        )
    })
    .await;
    let (_, stdout, stderr, status) = match result {
        Ok(Ok(output)) => output,
        other => {
            let _ = child.kill().await;
            let _ = timeout(
                Duration::from_secs(5),
                Command::new("docker")
                    .args(["rm", "-f", &container])
                    .kill_on_drop(true)
                    .output(),
            )
            .await;
            return Err(match other {
                Ok(Err(error)) => error.to_string(),
                _ => "Grader timed out.".into(),
            });
        }
    };
    if !status.success() {
        let error = String::from_utf8_lossy(&stderr);
        return Err(format!(
            "Grader exited with {status}. {}",
            error.chars().take(1500).collect::<String>()
        ));
    }
    serde_json::from_slice(&stdout).map_err(|e| format!("Invalid grader report: {e}"))
}
