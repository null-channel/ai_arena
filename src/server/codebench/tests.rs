use super::*;
use crate::inputs::Origin;
use crate::server::{
    route::build_router,
    test::{response_text, test_state},
};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use tower::ServiceExt;

fn bench(path: &std::path::Path) -> Codebench {
    Codebench {
        inputs: crate::inputs::path("codebench"),
        results: path.into(),
        live: Default::default(),
    }
}

fn submission() -> Submission {
    Submission {
        program: "# <fixture>\ndef run(commands):\n    if commands:\n        return {}\n    return {'stock': [], 'snapshots': [], 'errors': []}\n".into(),
        tests: "import unittest\nfrom ledger import run\nclass Tests(unittest.TestCase):\n    def test_empty(self):\n        self.assertEqual(run([])['stock'], [])\n".into(),
    }
}

#[tokio::test]
async fn review_is_stored_with_the_score_and_rendered_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state();
    state.codebench = bench(dir.path());
    let mut report = Report {
        id: Uuid::new_v4(),
        started: Utc::now(),
        model: "fixture".into(),
        mode: ArenaMode::Real,
        task: "Review fixture".into(),
        task_id: "review-fixture".into(),
        title: "Review fixture".into(),
        origin: Origin::Human,
        running: false,
        status: "Scored".into(),
        submission: Some(submission()),
        score: Some(grader::Score {
            checks: vec![grader::Check {
                title: "Empty ledger".into(),
                passed: true,
                detail: String::new(),
            }],
            ..Default::default()
        }),
        review: None,
    };
    state.codebench.publish(&report).await.unwrap();
    let app = build_router(state.clone(), None);
    let url = format!("/codebench/{}/review", report.id);
    for (form, status) in [
        ("rating=6&notes=test", StatusCode::BAD_REQUEST),
        ("rating=&notes=First+review", StatusCode::SEE_OTHER),
        (
            "rating=4&notes=Improved+%3Clayout%3E",
            StatusCode::SEE_OTHER,
        ),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::post(&url)
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    state.codebench = bench(dir.path());
    let fresh = state.codebench.get(report.id).await.unwrap();
    assert_eq!(fresh.score.unwrap().passed(), 1);
    assert_eq!(fresh.review.unwrap().rating, Some(4));
    let page = build_router(state.clone(), None)
        .oneshot(
            Request::get(format!("/codebench/{}", report.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let html = response_text(page).await;
    assert!(html.contains("Improved &#") || html.contains("Improved &lt;"));
    assert!(!html.contains("<fixture>"));
    assert!(html.contains("1 / 1 acceptance checks passed"));
    assert!(html.contains("Review fixture · Human"));
    report.id = Uuid::new_v4();
    report.mode = ArenaMode::Test;
    state.codebench.publish(&report).await.unwrap();
    state
        .codebench
        .review(report.id, None, "Practice".into())
        .await
        .unwrap();
    assert_eq!(state.codebench.history().await.unwrap().len(), 2);
    assert_eq!(bench(dir.path()).history().await.unwrap().len(), 1);
}

#[tokio::test]
#[ignore = "requires Docker, the local CodeBench image, and a loopback listener"]
async fn generated_submission_is_scored_through_the_web_form() {
    use axum::{Json, Router, routing::post};
    let model = Router::new().route(
        "/api/chat",
        post(|Json(request): Json<serde_json::Value>| async move {
            assert!(
                request["messages"]
                    .to_string()
                    .contains("Inventory ledger example")
            );
            Json(
                json!({"model":"fixture","done":true,"created_at":"2025-01-01T00:00:00Z",
            "message":{"role":"assistant", "content": json!(submission()).to_string()}}),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, model).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state();
    state.codebench = bench(dir.path());
    state.set_mode(ArenaMode::Real);
    let response = build_router(state.clone(), None)
        .oneshot(
            Request::post("/codebench")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "slot1_kind=Ollama&slot1_model=fixture&slot1_api_endpoint=http://{address}"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response.headers()["location"].to_str().unwrap();
    let id = location.rsplit('/').next().unwrap().parse().unwrap();
    let report = timeout(Duration::from_secs(120), async {
        loop {
            let report = state.codebench.get(id).await.unwrap();
            if !report.running {
                break report;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    server.abort();
    let score = report.score.expect(&report.status);
    assert!(score.errors.is_empty(), "{:?}", score.errors);
    let sizes = score.sizes.as_ref().unwrap();
    assert_eq!(
        (
            sizes.program.physical,
            sizes.program.code,
            sizes.program.functions
        ),
        (5, 4, Some(1))
    );
    assert_eq!(score.checks.len(), 4);
    assert_eq!(score.passed(), 1);
    let suite = score.suite.unwrap();
    assert_eq!(
        (suite.run, suite.skipped, suite.errors, suite.failures),
        (1, 0, 0, 0)
    );
    assert_eq!(
        (suite.covered, suite.executable, suite.missing),
        (Some(3), Some(4), vec![4])
    );
    assert_eq!(sizes.program.lint_count, Some(0));

    let broken = Submission {
        program: "def run(:\n".into(),
        tests: submission().tests,
    };
    assert_eq!(report.title, "Inventory ledger example");
    assert!(report.origin == Origin::Generated);
    let task = state.codebench.task(None).await.unwrap();
    let score = grader::grade(&broken, state.codebench.checks(&task).await.unwrap()).await;
    assert!(score.errors.is_empty(), "{:?}", score.errors);
    assert_eq!(score.passed(), 0);
    assert_eq!(score.checks.len(), 4);
    let size = score.sizes.unwrap().program;
    assert!(size.error.is_some());
    assert!(size.lint_count.unwrap() > 0);
    let suite = score.suite.unwrap();
    assert_eq!(suite.errors, 1);
    assert!(suite.covered.is_none() && suite.coverage_error.is_some());
}

#[tokio::test]
async fn reads_edited_codebench_inputs_and_rejects_invalid_checks_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state();
    state.codebench = bench(dir.path());
    let inputs = dir.path().join("inputs");
    state.codebench.inputs = inputs.clone();
    let app = build_router(state.clone(), None);
    let get = || Request::get("/codebench").body(Body::empty()).unwrap();
    let missing = response_text(app.clone().oneshot(get()).await.unwrap()).await;
    assert!(missing.contains("generated/ and/or human/"));
    let first = inputs.join("generated/counter");
    let second = inputs.join("human/stack");
    for task in [&first, &second] {
        tokio::fs::create_dir_all(task).await.unwrap();
        tokio::fs::write(
            task.join("checks.json"),
            r#"[{"title":"fixture","commands":[],"expected":[]}]"#,
        )
        .await
        .unwrap();
    }
    tokio::fs::write(inputs.join("human/README.md"), "notes")
        .await
        .unwrap();
    tokio::fs::write(second.join("task.txt"), "Stack fixture\nKeep a stack.")
        .await
        .unwrap();
    for expected in ["First counter prompt", "Revised counter prompt"] {
        tokio::fs::write(first.join("task.txt"), expected)
            .await
            .unwrap();
        let response = app.clone().oneshot(get()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let html = response_text(response).await;
        assert!(html.contains(expected));
        assert!(html.contains(r#"<optgroup label="Human">"#));
        assert!(html.contains(r#"<option value="counter" selected>"#));
        assert!(html.contains(r#"<option value="stack">Stack fixture</option>"#));
    }
    let catalog = state.codebench.catalog().await.unwrap();
    assert_eq!(
        catalog
            .iter()
            .map(|t| (t.id.as_str(), t.title.as_str(), t.origin))
            .collect::<Vec<_>>(),
        [
            ("counter", "Revised counter prompt", Origin::Generated),
            ("stack", "Stack fixture", Origin::Human),
        ]
    );
    tokio::fs::write(second.join("checks.json"), "{")
        .await
        .unwrap();
    let launch = |task: &str| {
        Request::post("/codebench")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "slot1_kind=Ollama&slot1_model=fixture&task={task}"
            )))
            .unwrap()
    };
    let response = app.clone().oneshot(launch("stack")).await.unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = response_text(response).await;
    assert!(body.contains("stack") && body.contains("checks.json"));
    let response = app.clone().oneshot(launch("unknown")).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(state.codebench.history().await.unwrap().is_empty());
    assert_eq!(state.codebench.checks(&catalog[0]).await.unwrap().len(), 1);

    tokio::fs::create_dir_all(inputs.join("human/counter"))
        .await
        .unwrap();
    let error = state.codebench.catalog().await.err().unwrap().to_string();
    assert!(error.contains("generated/counter") && error.contains("human/counter"));
}

#[test]
fn saved_reports_from_before_the_task_catalog_still_load() {
    let report: Report = serde_json::from_value(json!({
        "id": Uuid::new_v4(), "started": Utc::now(), "model": "fixture", "mode": "real",
        "task": "Old prompt", "running": false, "status": "Scored",
        "submission": null, "score": null, "review": null
    }))
    .unwrap();
    assert!(report.origin == Origin::Generated);
    assert_eq!(
        (report.task_id.as_str(), report.title_label()),
        ("", "CodeBench task")
    );
}

#[test]
fn saved_scores_with_the_old_check_name_key_keep_their_titles() {
    let score: grader::Score = serde_json::from_str(
        r#"{"sizes":null,"suite":null,"checks":[{"name":"Old check","passed":true,"detail":""}],"errors":[]}"#,
    )
    .unwrap();
    assert_eq!(score.checks[0].title, "Old check");
    assert!(
        serde_json::to_string(&score.checks[0])
            .unwrap()
            .contains(r#""title":"Old check""#)
    );
}
