use super::batch::{batch_page, batch_routes, roster_agents, roster_response};
use crate::server::{
    config::RunMode,
    error::AppError,
    jobs::{CreateMatrixRequest, MatrixJobResponse, create_matrix_job},
    state::AppState,
};
use axum::{
    Form, Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    response::Response,
    routing::{get, post},
};
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .nest(
            "/matrix",
            batch_routes(RunMode::Matrix, post(start_round_robin), get(batch_page)),
        )
        .route("/round-robin/start", post(start_round_robin))
        .route("/api/matrix", post(create_matrix))
        .route("/api/matrix/{id}", get(get_matrix_status))
}

fn roster_request(fields: &HashMap<String, String>) -> Result<CreateMatrixRequest, String> {
    let get = |key: &str| fields.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
    let repetitions = get("repetitions")
        .and_then(|v| v.parse().ok())
        .ok_or("Enter the number of matches per pair.")?;
    let concurrency = get("concurrency_limit")
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| (1..=32).contains(v))
        .ok_or("Choose 1–32 concurrent matches.")?;
    let agents = roster_agents(fields)?;
    Ok(CreateMatrixRequest {
        game_type: get("game_type").ok_or("Select a game.")?.to_owned(),
        repetitions,
        concurrency_limit: Some(concurrency),
        agents,
    })
}

async fn start_round_robin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let result = match roster_request(&fields) {
        Ok(request) => create_matrix_job(&state, request, RunMode::Matrix).await,
        Err(error) => Err(AppError::BadRequest(error)),
    };
    roster_response(&headers, RunMode::Matrix, result.map(|job| job.matrix_id))
}

async fn create_matrix(
    State(state): State<AppState>,
    Json(request): Json<CreateMatrixRequest>,
) -> Result<Json<MatrixJobResponse>, AppError> {
    Ok(Json(
        create_matrix_job(&state, request, RunMode::Matrix).await?,
    ))
}

async fn get_matrix_status(
    State(state): State<AppState>,
    Path(matrix_id): Path<String>,
) -> Result<Json<MatrixJobResponse>, AppError> {
    let jobs = state.matrix_jobs.lock().await;
    let job = jobs
        .get(&matrix_id)
        .ok_or_else(|| AppError::NotFound("Matrix job not found".to_string()))?;
    Ok(Json(job.response()))
}
