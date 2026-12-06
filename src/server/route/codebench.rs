use super::{batch::roster_agents, private_response};
use crate::{
    agent_config::build_agent,
    server::{codebench::Report, error::AppError, htmx, state::AppState},
};
use askama::Template;
use axum::{
    Form, Router,
    extract::{Path, State},
    middleware,
    response::{Html, Redirect},
    routing::{get, post},
};
use serde::Deserialize;
use std::{collections::HashMap, io};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/codebench", get(index).post(start))
        .route("/codebench/{id}", get(detail))
        .route("/codebench/{id}/review", post(review))
        .route_layer(middleware::from_fn(private_response))
}

#[derive(Template)]
#[template(path = "codebench.html")]
struct Setup {
    agent: String,
    runs: Vec<Report>,
    task: String,
}

#[derive(Template)]
#[template(path = "codebench_run.html")]
struct Detail {
    run: Report,
}

fn error(e: io::Error) -> AppError {
    match e.kind() {
        io::ErrorKind::NotFound => AppError::NotFound("CodeBench run not found.".into()),
        io::ErrorKind::InvalidInput => AppError::BadRequest(e.to_string()),
        _ => AppError::Internal(e.to_string()),
    }
}

fn page(state: &AppState, template: impl Template) -> Result<Html<String>, AppError> {
    let body = template
        .render()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(Html(htmx::layout(
        state.mode(),
        "CodeBench",
        "/codebench",
        &body,
    )))
}

async fn index(State(state): State<AppState>) -> Result<Html<String>, AppError> {
    let defaults = state.form_defaults.lock().await.agent_one.clone();
    let choices = state.agent_choices().await;
    page(
        &state,
        Setup {
            agent: htmx::render_agent("slot1", 1, &defaults, &choices, false),
            runs: state.codebench.history().await.map_err(error)?,
            task: state.codebench.task().await.map_err(error)?,
        },
    )
}

async fn start(
    State(state): State<AppState>,
    Form(fields): Form<HashMap<String, String>>,
) -> Result<Redirect, AppError> {
    let mode = state.mode();
    let [config] = roster_agents(&fields)
        .map_err(AppError::BadRequest)?
        .try_into()
        .map_err(|_: Vec<_>| AppError::BadRequest("Choose one agent.".into()))?;
    let model = format!(
        "{:?} / {}{}",
        config.agent,
        config.model,
        config.generation.label()
    );
    let agent = {
        let secrets = state.secrets.lock().await;
        build_agent(0, config, &secrets).map_err(AppError::BadRequest)?
    };
    let id = state
        .codebench
        .start(agent, model, mode)
        .await
        .map_err(error)?;
    Ok(Redirect::to(&format!("/codebench/{id}")))
}

async fn detail(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Html<String>, AppError> {
    page(
        &state,
        Detail {
            run: state.codebench.get(id).await.map_err(error)?,
        },
    )
}

#[derive(Deserialize)]
struct ReviewInput {
    rating: Option<String>,
    notes: String,
}

async fn review(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Form(form): Form<ReviewInput>,
) -> Result<Redirect, AppError> {
    let rating = form
        .rating
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.parse())
        .transpose()
        .map_err(|_| AppError::BadRequest("Enter a whole-number rating from 1 to 5.".into()))?;
    state
        .codebench
        .review(id, rating, form.notes)
        .await
        .map_err(error)?;
    Ok(Redirect::to(&format!("/codebench/{id}#review")))
}
