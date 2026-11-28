use super::{
    batch::{batch_page, batch_routes, open_batch},
    games::StartGameForm,
};
use crate::server::{
    config::RunMode,
    error::AppError,
    htmx,
    jobs::{CreateMatrixRequest, create_matrix_job},
    state::AppState,
};
use axum::{
    Form, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .nest(
            "/multi",
            batch_routes(RunMode::Multi, post(start_multi), get(batch_page)),
        )
        // Despite the path, this starts a multi series; round robins use /round-robin/start.
        .route("/matrix/start", post(start_multi))
}

async fn start_multi(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<StartGameForm>,
) -> Response {
    let defaults = form.to_form_defaults();
    let repetitions = form.repetitions.unwrap_or(10);
    let concurrency = form.concurrency_limit.unwrap_or(4);
    let request = form.into_request().and_then(|game| {
        if !(1..=32).contains(&concurrency) || !(1..=1000).contains(&repetitions) {
            return Err("Choose 1–1000 matches and 1–32 concurrent matches.".into());
        }
        Ok(CreateMatrixRequest {
            game_type: game.game_type,
            agents: game.agents,
            repetitions,
            concurrency_limit: Some(concurrency),
        })
    });
    let message = match request {
        Ok(request) => match create_matrix_job(&state, request, RunMode::Multi).await {
            Ok(job) => {
                *state.form_defaults.lock().await = defaults;
                return open_batch(&headers, RunMode::Multi, &job.matrix_id);
            }
            Err(AppError::BadRequest(error)) => error,
            Err(error) => return error.into_response(),
        },
        Err(error) => error,
    };
    let profiles = state.secrets.lock().await.list_profiles();
    (
        StatusCode::BAD_REQUEST,
        Html(htmx::render_form(
            &profiles,
            &defaults,
            RunMode::Multi,
            Some((repetitions, concurrency)),
            Some(&message),
        )),
    )
        .into_response()
}
