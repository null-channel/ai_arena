use super::private_response;
use crate::inputs::Origin;
use crate::server::{
    error::AppError,
    htmx::{layout, secret_select},
    state::AppState,
    toolbench::{Progress, Report, Run, Settings, Status, catalog, legacy_profiles},
};
use askama::Template;
use axum::{
    Form, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use std::collections::HashMap;
use uuid::Uuid;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/toolbench", get(index).post(start))
        .route("/toolbench/models", post(save_model))
        .route("/toolbench/history", get(history))
        .route("/toolbench/{id}", get(detail))
        .route_layer(middleware::from_fn(private_response))
}

#[derive(Template)]
#[template(path = "toolbench.html")]
struct Setup<'a> {
    runs: &'a [Run],
    settings: &'a Settings,
    error: &'a str,
    presets: &'a [String],
    providers: &'a [&'a str],
    catalog_error: String,
    key_error: bool,
    run_key: String,
    provider_keys: Vec<(&'a str, String)>,
    origins: [Origin; 2],
}

#[derive(Template)]
#[template(path = "toolbench_history.html")]
struct History<'a> {
    runs: &'a [Run],
}

#[derive(Template)]
#[template(path = "toolbench_run.html")]
struct Detail<'a> {
    run: &'a Run,
    report: Option<Report>,
    running: bool,
    progress: Progress,
    badge: &'a str,
    error: &'a str,
}

async fn setup(
    state: &AppState,
    settings: &Settings,
    error: &str,
) -> Result<Html<String>, AppError> {
    let runs = state.toolbench.history().await.map_err(internal)?;
    let (presets, catalog_error) = match catalog::list(&catalog::path()).await {
        Ok(models) => (models, String::new()),
        Err(error) => (
            Vec::new(),
            format!("Could not read the model list: {error}"),
        ),
    };
    let keys = state.toolbench.named_keys().await;
    let key_error = keys.is_err();
    let mut keys = keys.unwrap_or_default();
    let run_key = settings
        .profiles
        .iter()
        .find(|s| !s.contains('='))
        .map(String::as_str);
    let provider_keys = catalog::PROVIDERS
        .iter()
        .map(|&provider| {
            let current = settings
                .profiles
                .iter()
                .filter_map(|s| s.split_once('='))
                .find(|&(p, _)| p == provider)
                .map(|(_, key)| key);
            (
                provider,
                secret_select(
                    &format!("key_{provider}"),
                    &keys,
                    current,
                    "Use run default",
                    false,
                ),
            )
        })
        .collect();
    // Toolbench interprets '=' in a run-wide argument as a provider override.
    keys.retain(|key| !key.contains('='));
    let content = Setup {
        runs: &runs,
        settings,
        error,
        presets: &presets,
        providers: catalog::PROVIDERS,
        catalog_error,
        key_error,
        run_key: secret_select("run_key", &keys, run_key, "Toolbench defaults", false),
        provider_keys,
        origins: Origin::ALL,
    }
    .render()
    .map_err(internal)?;
    Ok(Html(layout(
        state.mode(),
        "Tool Calling",
        "/toolbench",
        &content,
    )))
}

#[derive(serde::Deserialize)]
struct SaveModel {
    provider: String,
    model: String,
}

async fn save_model(Form(form): Form<SaveModel>) -> Result<Json<Vec<String>>, AppError> {
    let model = catalog::model_id(&form.provider, &form.model).map_err(AppError::BadRequest)?;
    let models = catalog::add(catalog::path(), model)
        .await
        .map_err(|e| AppError::Internal(format!("Could not save the model list: {e}")))?;
    Ok(Json(models))
}

async fn index(State(state): State<AppState>) -> Result<Html<String>, AppError> {
    setup(&state, &Settings::default(), "").await
}

async fn history(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Html<String>, AppError> {
    let runs = state.toolbench.history().await.map_err(internal)?;
    let list = History { runs: &runs }.render().map_err(internal)?;
    if headers.contains_key("HX-Request") {
        return Ok(Html(list));
    }
    let content = format!(
        r#"<main class="panel" hx-history="false"><h1>Run history</h1><div class="activity" hx-get="/toolbench/history" hx-trigger="every 5s">{list}</div></main>"#
    );
    Ok(Html(layout(
        state.mode(),
        "Tool Calling · Run history",
        "/toolbench/history",
        &content,
    )))
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct LaunchForm {
    models: String,
    subset: String,
    server: String,
    profiles: String,
    run_key: String,
    lite: bool,
    dry_run: bool,
    /// `generated`, `human`, or empty for both.
    origin: String,
    #[serde(flatten)]
    provider_fields: HashMap<String, String>,
}

impl LaunchForm {
    fn into_settings(self) -> Settings {
        let mut profiles = legacy_profiles(&self.profiles);
        if !self.run_key.is_empty() {
            profiles.push(self.run_key);
        }
        for provider in catalog::PROVIDERS {
            if let Some(key) = self
                .provider_fields
                .get(&format!("key_{provider}"))
                .filter(|s| !s.is_empty())
            {
                profiles.push(format!("{provider}={key}"));
            }
        }
        Settings {
            profiles,
            models: self.models,
            subset: self.subset,
            server: self.server,
            lite: self.lite,
            dry_run: self.dry_run,
            origin: Origin::parse(&self.origin),
        }
    }
}

async fn start(
    State(state): State<AppState>,
    Form(form): Form<LaunchForm>,
) -> Result<Response, AppError> {
    if !form.origin.is_empty() && Origin::parse(&form.origin).is_none() {
        return Err(AppError::BadRequest("Unknown test origin.".into()));
    }
    let settings = form.into_settings();
    match state.toolbench.start(settings.clone(), state.mode()).await {
        Ok(id) => Ok(Redirect::to(&format!("/toolbench/{id}")).into_response()),
        Err(error) => Ok((
            StatusCode::BAD_REQUEST,
            setup(&state, &settings, &error).await?,
        )
            .into_response()),
    }
}

async fn detail(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Html<String>, AppError> {
    let (run, progress) = state.toolbench.get(id).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound("Benchmark run not found".into())
        } else {
            internal(e)
        }
    })?;
    let (badge, error, report) = match &run.status {
        Status::Running => ("running", "", None),
        Status::Completed => (
            "completed",
            "",
            Some(state.toolbench.report(id).await.map_err(internal)?),
        ),
        Status::Failed(message) => ("error", message.as_str(), None),
        Status::Interrupted => (
            "error",
            "The Arena process that started this run is no longer tracking it.",
            None,
        ),
    };
    let content = Detail {
        run: &run,
        progress,
        report,
        running: matches!(run.status, Status::Running),
        badge,
        error,
    }
    .render()
    .map_err(internal)?;
    Ok(Html(layout(
        state.mode(),
        "Tool Calling",
        "/toolbench/history",
        &content,
    )))
}

fn internal(error: impl std::fmt::Display) -> AppError {
    AppError::Internal(error.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use crate::server::{
        route::build_router,
        test::{response_text, test_state},
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use std::{fs, os::unix::fs::PermissionsExt};
    use tower::ServiceExt;

    #[tokio::test]
    async fn key_dropdowns_list_named_keys_and_restore_provider_choices() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = test_state();
        state.toolbench.results = dir.path().join("results");
        state.toolbench.binary = dir.path().join("toolbench");
        fs::write(
            &state.toolbench.binary,
            r#"#!/bin/sh
[ "$*" = "secrets list" ] || exit 1
echo 'stored keys (select one at run time with --secret <name>):'
echo '  shared'
echo '  team&work'
echo '  spare'
echo "legacy per-provider keys (used as that provider's default):"
echo '  legacy.api_key'
"#,
        )
        .unwrap();
        fs::set_permissions(&state.toolbench.binary, fs::Permissions::from_mode(0o700)).unwrap();
        let app = build_router(state, None);
        let response = app
            .oneshot(
                Request::post("/toolbench")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from(
                        "models=invalid&run_key=shared&key_openai=team%26work&origin=human",
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response_text(response).await;
        for (field, key) in [("run_key", "shared"), ("key_openai", "team&amp;work")] {
            let select = body
                .split_once(&format!(r#"<select name="{field}">"#))
                .unwrap()
                .1
                .split_once("</select>")
                .unwrap()
                .0;
            assert!(select.contains(r#"<option value="spare">spare</option>"#));
            assert!(select.contains(&format!(r#"<option value="{key}" selected>{key}</option>"#)));
        }
        assert!(!body.contains("legacy.api_key"));
        assert!(body.contains(r#"<option value="human" selected>Human</option>"#));
    }
}
