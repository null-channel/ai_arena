use super::batch::{batch_routes, roster_agents, roster_response};
use crate::server::{
    bracket::{CreateBracketRequest, create_bracket, load_bracket},
    config::RunMode,
    error::AppError,
    htmx,
    state::AppState,
};
use axum::{
    Form, Json, Router,
    extract::{Path, State},
    http::HeaderMap,
    response::{Html, Response},
    routing::{get, post},
};
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .nest(
            "/bracket",
            batch_routes(RunMode::Bracket, post(start_bracket), get(bracket_page)),
        )
        .route("/bracket/{id}/nodes/{node}", get(bracket_node))
        .route("/api/bracket", post(start_bracket_api))
        .route("/api/bracket/{id}", get(bracket_status))
}

async fn bracket_page(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Html<String>, AppError> {
    let (bracket, recording) = load_bracket(&state, &id).await?;
    Ok(Html(htmx::render_bracket(
        state.mode(),
        recording,
        &bracket,
        None,
    )))
}

async fn start_bracket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let request = || -> Result<CreateBracketRequest, String> {
        Ok(CreateBracketRequest {
            game_type: fields.get("game_type").ok_or("Select a game.")?.clone(),
            best_of: fields
                .get("best_of")
                .and_then(|v| v.parse().ok())
                .ok_or("Enter a positive odd number for best of.")?,
            concurrency_limit: Some(
                fields
                    .get("concurrency_limit")
                    .and_then(|v| v.parse().ok())
                    .ok_or("Choose 1–32 concurrent matches.")?,
            ),
            agents: roster_agents(&fields)?,
        })
    };
    let result = match request() {
        Ok(request) => create_bracket(&state, request).await,
        Err(error) => Err(AppError::BadRequest(error)),
    };
    roster_response(&headers, RunMode::Bracket, result)
}

async fn start_bracket_api(
    State(state): State<AppState>,
    Json(request): Json<CreateBracketRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = create_bracket(&state, request).await?;
    Ok(Json(serde_json::json!({ "bracket_id": id })))
}

async fn bracket_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::bracket::Bracket>, AppError> {
    Ok(Json(load_bracket(&state, &id).await?.0))
}

async fn bracket_node(
    State(state): State<AppState>,
    Path((id, node)): Path<(String, usize)>,
) -> Result<Html<String>, AppError> {
    let (bracket, recording) = load_bracket(&state, &id).await?;
    let series = bracket
        .rounds
        .iter()
        .flatten()
        .find(|s| s.id == node)
        .ok_or_else(|| AppError::NotFound("Pairing not found.".into()))?;
    Ok(Html(htmx::render_bracket(
        state.mode(),
        recording,
        &bracket,
        Some(series),
    )))
}
