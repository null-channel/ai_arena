use crate::generation::GenerationSettings;
use crate::{
    agent::{AgentError, AgentResult, Completion, MoveRequest, TokenUsage},
    agents::prompt,
};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;

const CHAT_URL: &str = "https://openrouter.ai/api/v1/chat/completions";

pub struct OpenRouterAgent {
    pub name: String,
    model: String,
    key: String,
    host: Option<String>,
    temperature: f32,
    custom_prompt: Option<String>,
    generation: GenerationSettings,
    client: Client,
}

impl OpenRouterAgent {
    pub fn new(
        name: String,
        model: String,
        key: String,
        host: Option<String>,
        temperature: f32,
        custom_prompt: Option<String>,
        generation: GenerationSettings,
    ) -> Self {
        Self {
            name,
            model,
            key,
            host: host.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
            temperature,
            custom_prompt,
            generation,
            client: Client::new(),
        }
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        self.send(request, CHAT_URL).await
    }

    async fn send(&self, request: &MoveRequest, url: &str) -> AgentResult<Completion> {
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role":"system","content":prompt::system_prompt(request, self.custom_prompt.as_deref())},
                {"role":"user","content":prompt::user_prompt(request)}
            ],
            "temperature":self.temperature,
            "response_format":{"type":"json_object"}
        });
        if let Some(host) = &self.host {
            body["provider"] = json!({"only":[host], "allow_fallbacks":false});
        }
        if let Some(level) = self.generation.reasoning.as_deref() {
            body["reasoning"] = match level {
                "on" => json!({"enabled":true}),
                "off" => json!({"effort":"none"}),
                effort => json!({"effort":effort}),
            };
            body["provider"]["require_parameters"] = json!(true);
        }
        if let Some(limit) = self.generation.max_output_tokens {
            body["max_tokens"] = json!(limit);
        }
        let response = self
            .client
            .post(url)
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| AgentError::Internal(format!("OpenRouter: {e}")))?;
        let chat: ChatResponse = response
            .json()
            .await
            .map_err(|e| AgentError::InvalidResponse(format!("OpenRouter: {e}")))?;
        let choice = chat.choices.into_iter().next().ok_or_else(|| {
            AgentError::InvalidResponse("OpenRouter returned no completion".into())
        })?;
        if choice.finish_reason.as_deref() == Some("error") || choice.error.is_some() {
            return Err(AgentError::Internal("OpenRouter inference failed".into()));
        }
        let usage = chat.usage.unwrap_or_default();
        Ok(Completion {
            content: choice.message.and_then(|m| m.content).unwrap_or_default(),
            usage: usage
                .prompt_tokens
                .zip(usage.completion_tokens)
                .map(|(input, output)| TokenUsage { input, output }),
            reported_cost_usd: usage.cost.filter(|cost| cost.is_finite() && *cost >= 0.0),
            inference_host: chat.provider,
        })
    }
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
    provider: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: Option<Message>,
    finish_reason: Option<String>,
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
}

#[derive(Default, Deserialize)]
struct Usage {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    cost: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::HeaderMap, routing::post};
    use serde_json::Value;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn sends_pinned_and_automatic_requests_and_keeps_reported_usage() {
        let app = Router::new().route("/api/v1/chat/completions", post(async |headers: HeaderMap, Json(body): Json<Value>| {
            assert_eq!(headers["authorization"], "Bearer fixture-key");
            assert_eq!(body["model"], "openai/gpt-oss-120b");
            assert_eq!(body["response_format"]["type"], "json_object");
            assert!(body["messages"][0]["content"].as_str().unwrap().contains("fixture instructions"));
            let user: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
            if user["turn_index"] == 1 {
                assert_eq!(body["provider"], json!({"only":["groq"], "allow_fallbacks":false, "require_parameters":true}));
                assert_eq!(body["reasoning"],json!({"effort":"high"}));
                assert_eq!(body["max_tokens"],128);
            } else {
                assert!(body.get("provider").is_none());
                assert!(body.get("reasoning").is_none());
                assert!(body.get("max_tokens").is_none());
            }
            Json(json!({"provider":"Groq", "choices":[{"message":{"content":"{\"answer\":4}"}}], "usage":{"prompt_tokens":20,"completion_tokens":3,"cost":0.000013}}))
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (turn_index, host) in [(1, Some("groq".to_string())), (2, None)] {
            let agent = OpenRouterAgent::new(
                "Router".into(),
                "openai/gpt-oss-120b".into(),
                "fixture-key".into(),
                host,
                0.7,
                Some("fixture instructions".into()),
                if turn_index == 1 {
                    GenerationSettings {
                        reasoning: Some("high".into()),
                        max_output_tokens: std::num::NonZeroU32::new(128),
                    }
                } else {
                    Default::default()
                },
            );
            let request = MoveRequest {
                turn_index,
                game_id: prompt::SPEEDBENCH_TASK_ID.into(),
                state: json!({"task":"2+2"}),
                expected_move_schema: json!({"type":"object"}),
                instructions: None,
            };
            let reply = agent.send(&request, &url).await.unwrap();
            let usage = reply.usage.unwrap();
            assert_eq!((usage.input, usage.output), (20, 3));
            assert_eq!(reply.inference_host.as_deref(), Some("Groq"));
            assert_eq!(reply.reported_cost_usd, Some(0.000013));
            assert_eq!(reply.into_move().unwrap().chosen_move, json!({"answer":4}));
        }
        server.abort();
    }
}
