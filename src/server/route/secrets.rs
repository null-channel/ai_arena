use crate::{
    secrets::{SecretEdit, SecretsError},
    server::{config::FormDefaults, error::AppError, htmx, state::AppState},
};
use askama::Template;
use axum::{
    Form, Json, Router,
    extract::{ConnectInfo, Query, Request, State},
    http::{StatusCode, header::HOST, uri::Authority},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};

pub(super) fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/admin", get(async || Redirect::to("/admin/secrets")))
        .route("/admin/secrets", get(admin).post(edit))
        .route(
            "/admin/agents",
            get(super::agents::index).post(super::agents::create),
        )
        .route_layer(middleware::from_fn_with_state(state.clone(), require_admin))
        .route_layer(middleware::from_fn(super::private_response))
        .route("/api/secrets", get(get_secrets))
}

// With no configured bearer token, administration is local to the Arena host.
async fn require_admin(state: State<AppState>, request: Request, next: Next) -> Response {
    if state.auth_token.is_none() {
        let local_peer = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .is_some_and(|peer| peer.0.ip().is_loopback());
        let local_host = request
            .headers()
            .get(HOST)
            .and_then(|host| host.to_str().ok())
            .and_then(|host| host.parse::<Authority>().ok())
            .is_some_and(|host| {
                let host = host.host().trim_matches(['[', ']']);
                host.eq_ignore_ascii_case("localhost")
                    || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
            });
        if !local_peer || !local_host {
            return (
                StatusCode::FORBIDDEN,
                "Open Admin on localhost or configure Arena bearer authentication.",
            )
                .into_response();
        }
    }
    next.run(request).await
}

#[derive(Template)]
#[template(path = "admin_secrets.html")]
struct SecretPage<'a> {
    names: Vec<String>,
    notice: &'a str,
    error: &'a str,
}

async fn page(state: &AppState, notice: &str, error: &str) -> Result<Html<String>, AppError> {
    let names = state.secrets.lock().await.key_names();
    let content = SecretPage {
        names,
        notice,
        error,
    }
    .render()
    .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(Html(htmx::layout(
        state.mode(),
        "Secret management",
        "/admin/secrets",
        &content,
    )))
}

#[derive(Deserialize)]
struct Feedback {
    saved: Option<String>,
}

async fn admin(
    State(state): State<AppState>,
    Query(query): Query<Feedback>,
) -> Result<Html<String>, AppError> {
    let notice = match query.saved.as_deref() {
        Some("created") => "Secret added.",
        Some("renamed") => "Secret renamed.",
        Some("deleted") => "Secret deleted.",
        _ => "",
    };
    page(&state, notice, "").await
}

async fn edit(
    State(state): State<AppState>,
    Form(edit): Form<SecretEdit>,
) -> Result<Response, AppError> {
    let writer = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        let mut store = writer.secrets.blocking_lock();
        store.apply_edit(&edit)?;
        let (result, old, new) = match &edit {
            SecretEdit::Create { .. } => return Ok("created"),
            SecretEdit::Rename { name, new_name } => ("renamed", name, Some(new_name.clone())),
            SecretEdit::Delete { name } => ("deleted", name, None),
        };
        let mut defaults = writer.form_defaults.blocking_lock();
        let FormDefaults {
            agent_one,
            agent_two,
            ..
        } = &mut *defaults;
        for agent in [agent_one, agent_two] {
            if agent.secret_profile.as_ref() == Some(old) {
                agent.secret_profile.clone_from(&new);
            }
        }
        Ok(result)
    })
    .await
    .map_err(|_| AppError::Internal("Could not save the secrets file.".into()))?;
    match result {
        Ok(saved) => Ok(Redirect::to(&format!("/admin/secrets?saved={saved}")).into_response()),
        Err(error) => {
            let (status, message) = match error {
                SecretsError::Conflict(msg) => (StatusCode::CONFLICT, msg),
                SecretsError::SetSecretError(msg) => (StatusCode::BAD_REQUEST, msg),
                SecretsError::SecretNotFound(_) => (
                    StatusCode::NOT_FOUND,
                    "That secret no longer exists.".into(),
                ),
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save the Arena secrets file.".into(),
                ),
            };
            Ok((status, page(&state, "", &message).await?).into_response())
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SecretsResponse {
    pub profiles: Vec<String>,
}

async fn get_secrets(State(state): State<AppState>) -> Json<SecretsResponse> {
    let secrets = state.secrets.lock().await;
    let profiles = secrets.list_profiles();
    println!("API: Returning secret profiles: {:?}", profiles);
    Json(SecretsResponse { profiles })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        secrets::SecretsManager,
        server::{
            route::build_router,
            test::{response_text, test_state},
        },
    };
    use axum::body::Body;
    use tower::ServiceExt;

    fn request(form: Option<&str>) -> Request {
        let path = "/admin/secrets";
        let builder = if form.is_some() {
            Request::post(path).header("content-type", "application/x-www-form-urlencoded")
        } else {
            Request::get(path)
        };
        builder
            .header(HOST, "localhost:3000")
            .extension(ConnectInfo(
                "127.0.0.1:40123".parse::<SocketAddr>().unwrap(),
            ))
            .body(Body::from(form.unwrap_or_default().to_owned()))
            .unwrap()
    }

    #[tokio::test]
    async fn manages_secrets_without_returning_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config/secrets.toml");
        let state = test_state();
        *state.secrets.lock().await = SecretsManager::load_from_path(&path).unwrap();
        let app = build_router(state.clone(), None);

        let add = "action=create&name=openai.general&value=private-fixture";
        let response = app.clone().oneshot(request(Some(add))).await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let html = response_text(app.clone().oneshot(request(None)).await.unwrap()).await;
        assert!(html.contains("openai.general"));
        assert!(!html.contains("private-fixture"));

        for (form, status) in [
            (add, StatusCode::CONFLICT),
            (
                "action=create&name=openai.general.child&value=test",
                StatusCode::CONFLICT,
            ),
            ("action=delete&name=openai", StatusCode::NOT_FOUND),
            (
                "action=rename&name=openai.general&new_name=bad..name",
                StatusCode::BAD_REQUEST,
            ),
            (
                "action=rename&name=openai.general&new_name=anthropic.work",
                StatusCode::SEE_OTHER,
            ),
        ] {
            let response = app.clone().oneshot(request(Some(form))).await.unwrap();
            assert_eq!(response.status(), status);
            assert!(!response_text(response).await.contains("private-fixture"));
        }
        let saved = SecretsManager::load_from_path(&path).unwrap();
        assert_eq!(saved.key_names(), ["anthropic.work"]);
        assert_eq!(
            saved.get("anthropic.work").as_deref(),
            Some("private-fixture")
        );
        assert_eq!(
            state
                .form_defaults
                .lock()
                .await
                .agent_one
                .secret_profile
                .as_deref(),
            Some("anthropic.work")
        );
        let response = app
            .clone()
            .oneshot(request(Some("action=delete&name=anthropic.work")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert!(
            SecretsManager::load_from_path(&path)
                .unwrap()
                .key_names()
                .is_empty()
        );
        assert!(
            state
                .form_defaults
                .lock()
                .await
                .agent_one
                .secret_profile
                .is_none()
        );
    }

    #[tokio::test]
    async fn local_admin_requires_a_local_peer_host_and_same_origin() {
        let app = build_router(test_state(), None);
        let mut remote = request(None);
        remote
            .extensions_mut()
            .insert(ConnectInfo("192.0.2.1:8000".parse::<SocketAddr>().unwrap()));
        let mut other_host = request(None);
        other_host
            .headers_mut()
            .insert(HOST, "example.com".parse().unwrap());
        let mut other_origin = request(Some("action=delete&name=some-key"));
        other_origin
            .headers_mut()
            .insert("origin", "https://example.com".parse().unwrap());
        for req in [remote, other_host, other_origin] {
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
    }
}
