//! Plumbing shared by the batch run modes (multi, matrix and bracket).

use crate::server::{
    config::{AgentFormDefaults, RunMode},
    error::AppError,
    htmx,
    state::AppState,
};
use axum::{
    Extension, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{MethodRouter, get},
};
use std::collections::HashMap;

/// The routes every batch mode serves under its own prefix. Each mode supplies
/// the handler that starts a batch and the page that shows one.
pub(super) fn batch_routes(
    mode: RunMode,
    start: MethodRouter<AppState>,
    page: MethodRouter<AppState>,
) -> Router<AppState> {
    Router::new()
        .route("/", get(batch_setup).merge(start))
        .route("/activity", get(batch_activity))
        .route("/results", get(super::runs::recent_results))
        .route("/{id}", page)
        .layer(Extension(mode))
}

async fn batch_setup(
    State(state): State<AppState>,
    Extension(mode): Extension<RunMode>,
) -> Html<String> {
    super::router::console_page(state, mode).await
}

pub(super) async fn batch_activity(
    State(state): State<AppState>,
    Extension(mode): Extension<RunMode>,
) -> Result<Html<String>, AppError> {
    let batches = state
        .store
        .list_batches(mode.path().trim_start_matches('/'))
        .await
        .map_err(AppError::Internal)?;
    let rehearsal = state
        .test_store
        .list_batches(mode.path().trim_start_matches('/'))
        .await
        .map_err(AppError::Internal)?;
    Ok(Html(htmx::render_batch_activity(
        mode, &rehearsal, &batches,
    )))
}

/// The page for one multi or matrix batch, listing its sessions.
pub(super) async fn batch_page(
    State(state): State<AppState>,
    Extension(mode): Extension<RunMode>,
    Path(id): Path<String>,
) -> Result<Html<String>, AppError> {
    let job_mode = state.matrix_jobs.lock().await.get(&id).map(|job| job.mode);
    let sessions = state
        .result_store(job_mode.unwrap_or(crate::server::state::ArenaMode::Real))
        .batch_sessions(mode.path().trim_start_matches('/'), &id)
        .await
        .map_err(AppError::Internal)?;
    let first = sessions
        .first()
        .ok_or_else(|| AppError::NotFound("Batch not found".into()))?;
    Ok(Html(htmx::render_batch_page(
        state.mode(),
        mode,
        &id,
        &first.game_type,
        &sessions,
        job_mode,
    )))
}

pub(super) fn open_batch(headers: &HeaderMap, mode: RunMode, id: &str) -> Response {
    let path = format!("{}/{id}", mode.path());
    if headers.contains_key("HX-Request") {
        ([("HX-Redirect", path)], "").into_response()
    } else {
        Redirect::to(&path).into_response()
    }
}

// A roster can contain any number of cards. Each card submits its own numbered
// fields, so omitting an unsupported setting cannot shift another agent's values.
pub(super) fn roster_agents(
    fields: &HashMap<String, String>,
) -> Result<Vec<crate::agent_config::AIAgentConfig>, String> {
    roster_slots(fields)
        .into_iter()
        .map(|slot| roster_agent(fields, slot))
        .collect()
}

pub(super) fn roster_slots(fields: &HashMap<String, String>) -> Vec<usize> {
    let mut slots: Vec<usize> = fields
        .keys()
        .filter_map(|key| {
            key.strip_prefix("slot")?
                .strip_suffix("_kind")?
                .parse()
                .ok()
        })
        .collect();
    slots.sort_unstable();
    slots.dedup();
    slots
}

pub(super) fn roster_agent(
    fields: &HashMap<String, String>,
    slot: usize,
) -> Result<crate::agent_config::AIAgentConfig, String> {
    roster_agent_defaults(fields, slot)?.into_config()
}

pub(super) fn roster_agent_defaults(
    fields: &HashMap<String, String>,
    slot: usize,
) -> Result<AgentFormDefaults, String> {
    let get = |key: &str| fields.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
    let field = |name: &str| get(&format!("slot{slot}_{name}"));
    Ok(AgentFormDefaults {
        kind: field("kind")
            .ok_or("Choose a provider for every agent.")?
            .parse()?,
        model: field("model").unwrap_or_default().to_owned(),
        temp: field("temp")
            .map(str::parse)
            .transpose()
            .map_err(|_| "Enter a numeric temperature.")?
            .unwrap_or(0.7),
        generation: crate::generation::GenerationSettings {
            reasoning: field("reasoning").map(str::to_owned),
            max_output_tokens: field("max_output_tokens")
                .map(str::parse)
                .transpose()
                .map_err(|_| "Enter a positive output token limit.")?,
        },
        inference_host: field("inference_host").map(str::to_owned),
        api_endpoint: field("api_endpoint").map(str::to_owned),
        secret_profile: field("secret_profile").map(str::to_owned),
        prompt_file: field("prompt_file").map(str::to_owned),
        seed: None,
    })
}

/// Answer a roster form: open the new batch, or show the error beside the form.
pub(super) fn roster_response(
    headers: &HeaderMap,
    mode: RunMode,
    result: Result<String, AppError>,
) -> Response {
    match result {
        Ok(id) => open_batch(headers, mode, &id),
        Err(AppError::BadRequest(error)) => (
            StatusCode::BAD_REQUEST,
            [("HX-Retarget", "#matrix-feedback")],
            // Plain text is escaped by the HTMX textContent swap.
            [("HX-Reswap", "textContent")],
            error,
        )
            .into_response(),
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        games::game::Game,
        server::{
            route::build_router,
            test::{response_text, test_state},
        },
        storage::RunMetadata,
    };
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        response::Response,
    };
    use tower::ServiceExt;

    async fn get(app: &Router, path: &str) -> Response {
        app.clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn every_mode_routes_its_start_form_to_a_handler() {
        let app = build_router(test_state(), None);
        for path in [
            "/multi",
            "/matrix",
            "/bracket",
            "/matrix/start",
            "/round-robin/start",
        ] {
            let request = Request::post(path)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap();
            let status = app.clone().oneshot(request).await.unwrap().status();
            // An empty form reaches the handler and is rejected there.
            assert!(
                matches!(
                    status,
                    StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
                ),
                "{path}: {status}"
            );
        }
    }

    #[tokio::test]
    async fn recent_results_follow_the_mode_and_selected_game() {
        let state = test_state();
        let game = Game::from("TicTacToe");
        let single = state.store.create_run(&game, &[], None).await.unwrap();
        state.store.mark_error(&single, "offline").await.unwrap();

        for (game, mode, batch, finished) in [
            ("TicTacToe", "multi", "series-a", 2),
            ("TicTacToe", "matrix", "grid-b", 2),
            ("TicTacToe", "matrix", "in-progress", 1),
            ("Chess", "matrix", "chess-grid", 2),
        ] {
            let mut meta = RunMetadata::source(mode);
            meta.matrix_job_id = Some(batch.into());
            let ids = state
                .store
                .create_runs(&Game::from(game), vec![(vec![], Some(meta)); 2])
                .await
                .unwrap();
            for id in ids.iter().take(finished) {
                state.store.mark_error(id, "offline").await.unwrap();
            }
        }

        let app = build_router(state, None);
        let single_link = format!("/games/{single}");
        let links = [
            &single_link[..],
            "/multi/series-a",
            "/matrix/grid-b",
            "/matrix/chess-grid",
        ];
        for (index, path) in [
            "/history/summary",
            "/multi/results",
            "/matrix/results",
            "/matrix/results?game_type=Chess",
        ]
        .iter()
        .enumerate()
        {
            let response = get(&app, path).await;
            assert_eq!(response.status(), StatusCode::OK);
            let html = response_text(response).await;
            assert!(!html.contains("in-progress"));
            for (i, link) in links.iter().enumerate() {
                assert_eq!(
                    html.matches(link).count(),
                    usize::from(i == index),
                    "{path} / {link}"
                );
            }
        }
    }

    #[tokio::test]
    async fn saved_batches_link_to_their_own_sessions_and_back() {
        let state = test_state();
        let game = Game::new("TicTacToe").unwrap();
        let mut sessions = Vec::new();
        for (mode, id, count) in [("multi", "a", 2), ("multi", "b", 1), ("matrix", "c", 3)] {
            let runs = (1..=count)
                .map(|round| {
                    let mut meta = RunMetadata::source(mode);
                    meta.matrix_job_id = Some(id.into());
                    meta.repetition = Some(round);
                    (Vec::new(), Some(meta))
                })
                .collect();
            sessions.push(state.store.create_runs(&game, runs).await.unwrap());
        }

        // No jobs are in memory, as when reopening the console after a restart.
        let app = build_router(state, None);
        for (index, (mode, id)) in [("multi", "a"), ("multi", "b"), ("matrix", "c")]
            .iter()
            .enumerate()
        {
            let path = format!("/{mode}/{id}");
            let overview = response_text(get(&app, &format!("/{mode}")).await).await;
            assert!(overview.contains(&format!("href=\"{path}\"")));
            let page = get(&app, &path).await;
            assert_eq!(page.status(), StatusCode::OK);
            let page = response_text(page).await;
            for (batch_index, ids) in sessions.iter().enumerate() {
                for run in ids {
                    assert_eq!(
                        page.contains(&format!("href=\"/games/{run}\"")),
                        index == batch_index
                    );
                }
            }
            let game =
                response_text(get(&app, &format!("/games/{}", sessions[index][0])).await).await;
            assert!(game.contains(&format!("href=\"{path}\"")));
        }
        assert_eq!(get(&app, "/matrix/a").await.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            get(&app, "/multi/missing").await.status(),
            StatusCode::NOT_FOUND
        );
    }
}
