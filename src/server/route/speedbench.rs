use super::{
    batch::{roster_agent, roster_slots},
    private_response,
};
use crate::{
    agent_config::build_agent,
    server::{
        error::AppError,
        htmx,
        speedbench::{AgentScore, Catalog, MAX_AGENTS, MAX_ROUNDS, Rates, Report},
        state::AppState,
    },
};
use askama::Template;
use axum::{
    Form, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use std::{collections::HashMap, io};
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/speedbench", get(index).post(start))
        .route("/speedbench/{id}", get(detail))
        .route_layer(middleware::from_fn(private_response))
}

// Standard text pricing snapshot. Sources and date are listed in the setup form and README.
const PRICES: &[(&str, &str, f64, f64)] = &[
    ("OpenAI", "gpt-6.2-astra", 8.0, 40.0),
    ("OpenAI", "gpt-6.2-sol", 2.0, 10.0),
    ("OpenAI", "gpt-6.1-terra", 1.0, 5.0),
    ("OpenAI", "gpt-6-luna", 0.10, 0.50),
    ("OpenAI", "gpt-5.5", 5.0, 30.0),
    ("OpenAI", "gpt-5.4-mini", 0.75, 4.50),
    ("OpenAI", "gpt-5.4-nano", 0.20, 1.25),
    ("OpenAI", "gpt-5.4", 2.5, 15.0),
    ("Anthropic", "claude-fable-5-2", 8.0, 40.0),
    ("Anthropic", "claude-opus-5-5", 4.0, 20.0),
    ("Anthropic", "claude-sonnet-5-5", 2.0, 10.0),
    ("Anthropic", "claude-haiku-5-5", 0.10, 0.50),
    ("Anthropic", "claude-haiku-4-5", 1.0, 5.0),
    ("Anthropic", "claude-sonnet-4-6", 3.0, 15.0),
    ("Anthropic", "claude-opus-4-7", 5.0, 25.0),
    ("Gemini", "gemini-3.6-flash", 0.75, 3.75),
    ("Gemini", "gemini-2.5-flash", 0.30, 2.50),
];

#[derive(Template)]
#[template(path = "speedbench.html")]
struct Setup {
    prices: &'static [(&'static str, &'static str, f64, f64)],
    first: String,
    second: String,
    blank: String,
    catalog: Catalog,
    catalog_error: Option<String>,
    runs: Vec<Report>,
    max_agents: usize,
    max_rounds: usize,
    max_calls: usize,
}

#[derive(Template)]
#[template(path = "speedbench_run.html")]
struct Detail {
    run: Report,
}

fn page(state: &AppState, template: impl Template) -> Result<Html<String>, AppError> {
    let content = template
        .render()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(Html(htmx::layout(
        state.mode(),
        "SpeedBench",
        "/speedbench",
        &content,
    )))
}

async fn index(State(state): State<AppState>) -> Result<Html<String>, AppError> {
    let defaults = state.form_defaults.lock().await.clone();
    let choices = state.agent_choices().await;
    let (catalog, catalog_error) = match state.speedbench.catalog().await {
        Ok(catalog) => (catalog, None),
        Err(message) => (Catalog::default(), Some(message)),
    };
    let max_calls = MAX_AGENTS * MAX_ROUNDS * catalog.tasks.len();
    let runs = state
        .speedbench
        .history()
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    page(
        &state,
        Setup {
            prices: PRICES,
            first: htmx::render_agent("slot1", 1, &defaults.agent_one, &choices, true),
            second: htmx::render_agent("slot2", 2, &defaults.agent_two, &choices, true),
            blank: htmx::render_agent("newslot", 3, &defaults.agent_one, &choices, true),
            catalog,
            catalog_error,
            runs,
            max_agents: MAX_AGENTS,
            max_rounds: MAX_ROUNDS,
            max_calls,
        },
    )
}

fn rates(fields: &HashMap<String, String>, slot: usize) -> Result<Option<Rates>, String> {
    let rate = |name| -> Result<Option<f64>, String> {
        fields
            .get(&format!("slot{slot}_{name}_rate"))
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(|v| {
                v.parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 1_000_000.0)
                    .ok_or_else(|| {
                        "Enter a token rate between 0 and 1,000,000 USD per million.".into()
                    })
            })
            .transpose()
    };
    match (rate("input")?, rate("output")?) {
        (Some(input), Some(output)) => Ok(Some(Rates { input, output })),
        (None, None) => Ok(None),
        _ => Err("Enter both input and output rates, or leave both blank.".into()),
    }
}

async fn start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(fields): Form<HashMap<String, String>>,
) -> Result<Response, AppError> {
    let mode = state.mode();
    let selection = async {
        let rounds = fields
            .get("rounds")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=MAX_ROUNDS).contains(n))
            .ok_or_else(|| format!("Choose between 1 and {MAX_ROUNDS} rounds."))?;
        let slots = roster_slots(&fields);
        if !(1..=MAX_AGENTS).contains(&slots.len()) {
            return Err(format!("Choose between 1 and {MAX_AGENTS} agents."));
        }
        let tasks = state.speedbench.catalog().await?.select(&fields)?;
        let secrets = state.secrets.lock().await;
        let mut roster = Vec::new();
        for (index, slot) in slots.into_iter().enumerate() {
            let config = roster_agent(&fields, slot)?;
            let provider = format!("{:?}", config.agent);
            let rates = rates(&fields, slot)
                .map_err(|e| format!("Agent {}: {e}", index + 1))?
                .or_else(|| {
                    PRICES
                        .iter()
                        .find(|(p, m, _, _)| *p == provider && *m == config.model)
                        .map(|&(_, _, input, output)| Rates { input, output })
                });
            let model = format!("{provider} / {}{}", config.model, config.generation.label());
            let pinned_host = config.inference_host.clone();
            let agent = build_agent(index, config, &secrets)
                .map_err(|e| format!("Agent {}: {e}", index + 1))?;
            roster.push((
                AgentScore {
                    pinned_host,
                    model,
                    rates,
                    attempts: Vec::new(),
                },
                agent,
            ));
        }
        Ok((roster, tasks, rounds))
    }
    .await;
    let (roster, tasks, rounds) = match selection {
        Ok(args) => args,
        Err(msg) => {
            return Ok(
                (StatusCode::BAD_REQUEST, [("HX-Reswap", "textContent")], msg).into_response(),
            );
        }
    };
    let id = state
        .speedbench
        .start(roster, tasks, rounds, mode)
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let target = format!("/speedbench/{id}");
    if headers.contains_key("HX-Request") {
        Ok(([("HX-Redirect", target)], "").into_response())
    } else {
        Ok(Redirect::to(&target).into_response())
    }
}

async fn detail(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Html<String>, AppError> {
    let run = state.speedbench.get(id).await.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => AppError::NotFound("SpeedBench run not found.".into()),
        _ => AppError::Internal(e.to_string()),
    })?;
    page(&state, Detail { run })
}
