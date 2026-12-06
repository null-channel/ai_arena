use super::batch::roster_agent_defaults;
use crate::server::{
    agent_library, config::AgentFormDefaults, error::AppError, htmx, state::AppState,
};
use askama::Template;
use axum::{
    extract::{Form, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use std::{collections::HashMap, io};

#[derive(Template)]
#[template(path = "admin_agents.html")]
struct AgentsPage<'a> {
    agents: &'a agent_library::Agents,
    fields: String,
    name: &'a str,
    error: &'a str,
}

async fn page(
    state: &AppState,
    name: &str,
    form: &AgentFormDefaults,
    error: &str,
) -> Result<Html<String>, AppError> {
    let choices = state.agent_choices().await;
    let content = AgentsPage {
        agents: &choices.agents,
        fields: htmx::render_agent_fields("slot1", form, &choices),
        name,
        error,
    }
    .render()
    .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(Html(htmx::layout(
        state.mode(),
        "Agents",
        "/admin/agents",
        &content,
    )))
}

pub(super) async fn index(State(state): State<AppState>) -> Result<Html<String>, AppError> {
    let defaults = state.form_defaults.lock().await.agent_one.clone();
    page(&state, "", &defaults, "").await
}

pub(super) async fn create(
    State(state): State<AppState>,
    Form(fields): Form<HashMap<String, String>>,
) -> Result<Response, AppError> {
    let name = fields.get("name").map_or("", |v| v.trim());
    let (form, mut error) = match roster_agent_defaults(&fields, 1) {
        Ok(form) => (form, String::new()),
        Err(error) => (state.form_defaults.lock().await.agent_one.clone(), error),
    };
    let mut status = StatusCode::BAD_REQUEST;
    if name.is_empty() || name.chars().count() > 160 || name.chars().any(char::is_control) {
        error = "Enter an agent name of up to 160 characters.".into();
    }
    if error.is_empty() {
        match form.clone().into_config() {
            Err(reason) => error = reason,
            Ok(config) => {
                match agent_library::create(state.agents_path.clone(), name.to_owned(), config)
                    .await
                {
                    Ok(()) => return Ok(Redirect::to("/admin/agents").into_response()),
                    Err(e) => {
                        status = if e.kind() == io::ErrorKind::AlreadyExists {
                            StatusCode::CONFLICT
                        } else {
                            StatusCode::INTERNAL_SERVER_ERROR
                        };
                        error = format!("Could not save agent: {e}");
                    }
                }
            }
        }
    }
    Ok((status, page(&state, name, &form, &error).await?).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{
        route::build_router,
        test::{response_text, test_state},
    };
    use axum::{body::Body, extract::ConnectInfo, http::Request};
    use std::net::SocketAddr;
    use tower::ServiceExt;

    fn create_request(name: &str) -> Request<Body> {
        Request::post("/admin/agents")
            .header("host", "localhost")
            .header("content-type", "application/x-www-form-urlencoded")
            .extension(ConnectInfo("127.0.0.1:4040".parse::<SocketAddr>().unwrap()))
            .body(Body::from(format!("name={name}&slot1_kind=Ollama&slot1_model=qwen3%3A8b&slot1_reasoning=on&slot1_max_output_tokens=512&slot1_api_endpoint=http%3A%2F%2Flocalhost%3A11434&slot1_temp=0.4&slot1_prompt_file=sample.txt")))
            .unwrap()
    }

    #[tokio::test]
    async fn saved_agents_survive_restart_and_appear_in_all_agent_builders() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = test_state();
        state.agents_path = dir.path().join("config/agents.toml");
        let app = build_router(state.clone(), None);
        let mut cross_origin = create_request("Foreign");
        cross_origin
            .headers_mut()
            .insert("origin", "https://elsewhere.test".parse().unwrap());
        assert_eq!(
            app.clone().oneshot(cross_origin).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let mut remote = create_request("Remote");
        remote.extensions_mut().remove::<ConnectInfo<SocketAddr>>();
        assert_eq!(
            app.clone().oneshot(remote).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let (a, b) = tokio::join!(
            app.clone().oneshot(create_request("Local+small")),
            app.clone().oneshot(create_request("Other"))
        );
        assert_eq!(a.unwrap().status(), StatusCode::SEE_OTHER);
        assert_eq!(b.unwrap().status(), StatusCode::SEE_OTHER);
        assert_eq!(
            app.oneshot(create_request("local+small"))
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );

        let mut fresh = test_state();
        fresh.agents_path = state.agents_path.clone();
        let options = fresh.agent_choices().await;
        assert_eq!(options.agents.len(), 2);
        let saved = &options.agents["Local small"];
        assert_eq!(saved.model, "qwen3:8b");
        assert_eq!(saved.generation.reasoning.as_deref(), Some("on"));
        assert_eq!(saved.generation.max_output_tokens.unwrap().get(), 512);
        assert_eq!(saved.prompt_file.as_deref(), Some("sample.txt"));
        assert_eq!(saved.temp, 0.4);
        let app = build_router(fresh, None);
        for path in [
            "/",
            "/multi",
            "/matrix",
            "/bracket",
            "/speedbench",
            "/kubebench",
            "/codebench",
        ] {
            let response = app
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let html = response_text(response).await;
            assert!(
                html.contains("data-agent-model")
                    && html.contains("Local small")
                    && html.contains("data-saved-agent"),
                "{path}"
            );
        }

        std::fs::write(&state.agents_path, "invalid toml").unwrap();
        assert_eq!(
            app.oneshot(create_request("Retry")).await.unwrap().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            std::fs::read_to_string(state.agents_path).unwrap(),
            "invalid toml"
        );
    }
}
