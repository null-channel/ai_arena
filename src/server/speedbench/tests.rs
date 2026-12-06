use super::report::Outcome;
use super::*;
use crate::inputs::Origin;
use crate::{
    agent::{Completion, TokenUsage},
    server::{
        route::build_router,
        test::{response_text, test_state},
    },
};
use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    response::IntoResponse,
    routing::post,
};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};
use tokio::sync::Barrier;
use tower::ServiceExt;

fn bench(directory: &Path) -> Speedbench {
    Speedbench {
        task_dir: directory.join("tasks"),
        directory: directory.join("results"),
        ..Speedbench::default()
    }
}

/// The generated task file of a test catalog.
fn task_file(bench: &Speedbench) -> std::path::PathBuf {
    bench.task_dir.join("generated/tasks.json")
}

async fn write_tasks(path: &Path, tasks: impl ToString) {
    fs::create_dir_all(path.parent().unwrap()).await.unwrap();
    fs::write(path, tasks.to_string()).await.unwrap();
}

fn fixture_tasks() -> Value {
    json!([
        {"id":"arithmetic", "title":"Add", "prompt":"What is 1600 + 10?", "expected":1610, "groups":["lite","mixed"]},
        {"id":"classify", "title":"Classify", "prompt":"Classify an invoice dispute.", "expected":"billing", "groups":["mixed"]},
        {"id":"legacy", "title":"Legacy task", "prompt":"Return true.", "expected":true}
    ])
}

#[tokio::test]
async fn suite_is_gradable_and_missing_usage_stays_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let bench = bench(dir.path());
    write_tasks(&task_file(&bench), fixture_tasks()).await;
    let catalog = bench.catalog().await.unwrap();
    let mut ids = HashSet::new();
    for task in &catalog.tasks {
        assert!(ids.insert(&task.id));
        let request = task.request();
        assert_eq!(request.state, json!({"task": task.prompt}));
        let reply = Completion {
            content: json!({"answer":task.expected}).to_string(),
            usage: None,
            ..Completion::default()
        };
        let attempt = Attempt::from_reply(task, Duration::from_millis(30), Ok(Ok(reply)));
        assert!(attempt.outcome == Outcome::Correct);
        assert_eq!(
            attempt.cost_label(&Some(Rates {
                input: 1.0,
                output: 2.0
            })),
            "Unavailable"
        );
    }
}

#[tokio::test]
async fn scores_count_failures_and_timeouts_and_keep_cost_for_invalid_replies() {
    let task: Task = serde_json::from_value(fixture_tasks()[0].clone()).unwrap();
    let task = &task;
    let priced = Some(Rates {
        input: 1.0,
        output: 4.0,
    });
    let mut score = AgentScore {
        pinned_host: None,
        model: "fixture".into(),
        rates: priced,
        attempts: Vec::new(),
    };
    for (ms, text, outcome) in [
        (10, r#"{"answer":1610}"#, Outcome::Correct),
        (20, r#"{"answer":"1610"}"#, Outcome::Incorrect),
        (15, "plain text", Outcome::Invalid),
        (45, r#"{"answer":1610,"extra":true}"#, Outcome::Invalid),
    ] {
        let reply = Completion {
            content: text.into(),
            usage: Some(TokenUsage {
                input: 100,
                output: 10,
            }),
            ..Completion::default()
        };
        let attempt = Attempt::from_reply(task, Duration::from_millis(ms), Ok(Ok(reply)));
        assert!(attempt.outcome == outcome);
        score.attempts.push(attempt);
    }
    assert_eq!(score.total_cost(), "$0.000560");
    let timed_out = timeout(Duration::ZERO, std::future::pending()).await;
    score.attempts.push(Attempt::from_reply(
        task,
        Duration::from_secs(90),
        timed_out,
    ));
    assert_eq!(score.accuracy(), "1/5 (20%)");
    assert_eq!(score.median(), "17.5 ms");
    assert_eq!(score.total_cost(), "Unavailable");
}

#[tokio::test]
async fn parallel_run_through_the_router_survives_failures_and_restart() {
    // Neither agent can answer the first prompt until the other request arrives.
    let both = Arc::new(Barrier::new(2));
    let provider = Router::new().route("/api/chat", post(move |Json(body): Json<Value>| {
        let both = both.clone();
        async move {
            let prompt: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            let arithmetic = prompt["game_state"]["task"] == "What is 1600 + 10?";
            let good = body["model"] == "steady";
            if arithmetic { both.wait().await; }
            if !good && !arithmetic { return StatusCode::SERVICE_UNAVAILABLE.into_response(); }
            let answer = match (good, arithmetic) {
                (true, true) => json!(1610),
                (true, false) => json!("billing"),
                _ => json!(1600),
            };
            Json(json!({"message":{"content":json!({"answer":answer}).to_string()}, "prompt_eval_count":100, "eval_count":10})).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state();
    state.speedbench = bench(dir.path());
    let file = &task_file(&state.speedbench);
    write_tasks(file, "[]").await;
    state.set_mode(ArenaMode::Real);
    let app = build_router(state.clone(), None);
    let get = |path: &str| Request::get(path).body(Body::empty()).unwrap();
    let empty = response_text(app.clone().oneshot(get("/speedbench")).await.unwrap()).await;
    assert!(empty.contains("generated/ and/or human/"));
    fs::write(file, fixture_tasks().to_string()).await.unwrap();
    let setup = response_text(app.clone().oneshot(get("/speedbench")).await.unwrap()).await;
    assert!(setup.contains("slot1_input_rate") && setup.contains("slot2_output_rate"));
    assert!(setup.contains("name=\"group:lite\"") && setup.contains("mixed (2)"));
    assert!(setup.contains("name=\"group:generated\"") && setup.contains("generated (3)"));
    assert!(!setup.contains("group:human"));
    let fields = format!(
        "slot2_kind=Ollama&slot2_model=steady&slot2_api_endpoint=http://{address}&slot2_input_rate=1&slot2_output_rate=4&slot5_kind=Ollama&slot5_model=flaky&slot5_api_endpoint=http://{address}&slot5_input_rate=2&slot5_output_rate=8&group:lite=on&group:mixed=on&task:arithmetic=on&rounds=2"
    );
    let response = app
        .clone()
        .oneshot(
            Request::post("/speedbench")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(fields))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()["location"].to_str().unwrap();
    let id = location.rsplit('/').next().unwrap().parse().unwrap();
    let report = timeout(Duration::from_secs(10), async {
        loop {
            let run = state.speedbench.get(id).await.unwrap();
            if !run.running() {
                break run;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("both agents must make concurrent progress");
    http.abort();
    assert!(report.status == Status::Finished);
    assert_eq!(
        report
            .tasks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        ["arithmetic", "classify"]
    );
    fs::write(file, "[]").await.unwrap();
    let steady = &report.agents[0];
    assert_eq!(steady.accuracy(), "4/4 (100%)");
    assert_eq!(steady.total_cost(), "$0.000560");
    let flaky = &report.agents[1];
    assert_eq!(flaky.accuracy(), "0/4 (0%)");
    assert!(flaky.attempts[1].outcome == Outcome::Error);
    assert_eq!(flaky.attempts[0].cost_label(&flaky.rates), "$0.000280");
    assert_eq!(flaky.total_cost(), "Unavailable");
    let detail = response_text(app.oneshot(get(location)).await.unwrap()).await;
    assert!(detail.contains("4/4 (100%)") && detail.contains("$0.000560"));
    assert!(!detail.contains("hx-trigger=\"every 2s\""));
    let restarted = bench(dir.path());
    assert_eq!(restarted.history().await.unwrap().len(), 1);
    assert_eq!(
        restarted.get(id).await.unwrap().agents[0].total_cost(),
        "$0.000560"
    );

    let mut checkpoint = report;
    checkpoint.status = Status::Running;
    restarted.save(&checkpoint).await.unwrap();
    assert!(restarted.get(id).await.unwrap().status == Status::Interrupted);
    checkpoint.mode = ArenaMode::Test;
    checkpoint.id = Uuid::new_v4();
    restarted.save(&checkpoint).await.unwrap();
    assert!(
        matches!(restarted.get(checkpoint.id).await, Err(e) if e.kind() == io::ErrorKind::NotFound)
    );
}

#[tokio::test]
async fn invalid_requests_are_rejected_before_model_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state();
    state.speedbench = bench(dir.path());
    write_tasks(&task_file(&state.speedbench), fixture_tasks()).await;
    let app = build_router(state.clone(), None);
    let agent = "slot3_kind=Ollama&slot3_model=local";
    for fields in [
        format!("{agent}&rounds=0&task:arithmetic=on"),
        format!("{agent}&rounds=1"),
        format!("{agent}&rounds=1&task:unknown=on"),
        format!("{agent}&rounds=1&group:missing=on&task:arithmetic=on"),
        format!("{agent}&rounds=1&task:arithmetic=on&slot3_input_rate=1"),
        format!("{agent}&rounds=1&task:arithmetic=on&slot3_input_rate=NaN&slot3_output_rate=0"),
    ] {
        let request = Request::post("/speedbench")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(fields))
            .unwrap();
        assert_eq!(
            app.clone().oneshot(request).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert!(state.speedbench.history().await.unwrap().is_empty());
}

#[tokio::test]
async fn catalog_errors_are_recoverable_and_ungrouped_tasks_are_selectable() {
    let dir = tempfile::tempdir().unwrap();
    let bench = bench(dir.path());
    let missing = bench.catalog().await.err().unwrap();
    assert!(missing.contains("tasks") && missing.contains("generated/ and/or human/"));
    let file = task_file(&bench);
    for invalid in [
        "{".into(),
        json!([fixture_tasks()[0], fixture_tasks()[0]]).to_string(),
    ] {
        write_tasks(&file, invalid).await;
        let error = bench
            .catalog()
            .await
            .err()
            .expect("catalog should be invalid");
        assert!(error.contains("tasks.json"));
    }
    write_tasks(&file, fixture_tasks()).await;
    for (key, expected) in [
        ("all_tasks", vec!["arithmetic", "classify", "legacy"]),
        ("group:lite", vec!["arithmetic"]),
        ("group:generated", vec!["arithmetic", "classify", "legacy"]),
        ("task:legacy", vec!["legacy"]),
    ] {
        let fields = HashMap::from([(key.to_owned(), "on".into())]);
        let selected = bench.catalog().await.unwrap().select(&fields).unwrap();
        assert_eq!(
            selected
                .iter()
                .map(|task| task.id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn reported_cost_precedes_estimates_and_old_reports_keep_their_estimates() {
    let mut score: AgentScore = serde_json::from_value(json!({
        "model":"OpenRouter / fixture", "rates":{"input":1,"output":4},
        "attempts":[{"outcome":"Correct","elapsed_ms":21,"usage":{"input":100,"output":10},"reply":"4"}]
    })).unwrap();
    assert_eq!(score.total_cost(), "$0.000140");
    let task: Task = serde_json::from_value(fixture_tasks()[0].clone()).unwrap();
    for cost in [0.003, 0.0] {
        let reply = Completion {
            content: "invalid".into(),
            reported_cost_usd: Some(cost),
            inference_host: Some("Groq".into()),
            usage: None,
        };
        let attempt = Attempt::from_reply(&task, Duration::ZERO, Ok(Ok(reply)));
        assert!(attempt.outcome == Outcome::Invalid);
        assert_eq!(attempt.inference_host.as_deref(), Some("Groq"));
        assert_eq!(attempt.cost_label(&None), format!("${cost:.6}"));
        score.attempts.push(attempt);
    }
    assert_eq!(score.total_cost(), "$0.003140");
}

#[test]
fn saved_reports_with_the_old_group_key_keep_their_groups() {
    let task: Task = serde_json::from_value(json!({
        "id":"old", "title":"Old", "prompt":"p", "expected":1, "group":["lite"]
    }))
    .unwrap();
    assert_eq!(task.groups, ["lite"]);
    assert!(task.origin == Origin::Generated);
    assert!(serde_json::to_value(&task).unwrap()["groups"] == json!(["lite"]));
}

#[tokio::test]
async fn folders_set_the_origin_and_files_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let bench = bench(dir.path());
    let human = bench.task_dir.join("human/b.json");
    write_tasks(&human, json!([{"id":"spell", "title":"Spell", "prompt":"Spell cat.", "expected":"cat", "groups":["lite"]}])).await;
    fs::write(bench.task_dir.join("human/README.md"), "notes")
        .await
        .unwrap();
    let catalog = bench.catalog().await.unwrap();
    assert!(catalog.tasks[0].origin == Origin::Human);
    assert_eq!(catalog.default_count(), 1);
    write_tasks(&task_file(&bench), fixture_tasks()).await;
    write_tasks(
        &bench.task_dir.join("generated/a.json"),
        json!([{"id":"first", "title":"First", "prompt":"Say 1.", "expected":1}]),
    )
    .await;
    let catalog = bench.catalog().await.unwrap();
    assert_eq!(
        catalog
            .tasks
            .iter()
            .map(|t| (t.id.as_str(), t.origin))
            .collect::<Vec<_>>(),
        [
            ("first", Origin::Generated),
            ("arithmetic", Origin::Generated),
            ("classify", Origin::Generated),
            ("legacy", Origin::Generated),
            ("spell", Origin::Human),
        ]
    );
    assert_eq!(catalog.groups["human"], [4]);
    assert_eq!(catalog.groups["lite"], [1, 4]);
    let fields = HashMap::from([("group:human".to_owned(), "on".to_owned())]);
    let selected = catalog.select(&fields).unwrap();
    assert_eq!(selected.len(), 1);
    assert!(selected[0].origin == Origin::Human);

    write_tasks(&human, json!([fixture_tasks()[1]])).await;
    let error = bench.catalog().await.err().unwrap();
    assert!(
        error.contains("'classify'") && error.contains("tasks.json") && error.contains("b.json")
    );
    for labelled in [
        json!([{"id":"x", "title":"X", "prompt":"p", "expected":1, "groups":["human"]}]),
        json!([{"id":"x", "title":"X", "prompt":"p", "expected":1, "origin":"generated"}]),
    ] {
        write_tasks(&human, labelled).await;
        let error = bench.catalog().await.err().unwrap();
        assert!(
            error.contains("b.json") && error.contains("folder"),
            "{error}"
        );
    }
}
