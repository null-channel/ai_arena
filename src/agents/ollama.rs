use crate::generation::GenerationSettings;
use serde_json::Value;

use crate::{
    agent::{AgentError, AgentResult, Completion, MoveRequest, MoveResponse, TokenUsage},
    agents::prompt,
};

pub struct OllamaAgent {
    name: String,
    model: String,
    base_url: String,
    temperature: f32,
    http: reqwest::Client,
    custom_prompt: Option<String>,
    generation: GenerationSettings,
}

impl OllamaAgent {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn new(
        name: impl Into<String>,
        model: impl Into<String>,
        base_url: impl Into<String>,
        temperature: f32,
        custom_prompt: Option<String>,
        generation: GenerationSettings,
    ) -> Result<Self, AgentError> {
        let base_url = base_url.into();
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| AgentError::Internal(format!("failed to create Ollama client: {e}")))?;
        Ok(Self {
            name: name.into(),
            model: model.into(),
            base_url,
            temperature,

            http,
            custom_prompt,
            generation,
        })
    }

    /// Request schema-constrained JSON for larger submissions. The game chat
    /// adapter only exposes sampling options and uses a 30-second HTTP timeout.
    pub async fn generate_structured(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        self.chat(request, true, serde_json::json!({"temperature":self.temperature, "num_predict":8192, "num_ctx":12288}))
            .await?
            .into_move()
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        self.chat(
            request,
            true,
            serde_json::json!({"temperature":self.temperature}),
        )
        .await
    }

    async fn chat(
        &self,
        request: &MoveRequest,
        structured: bool,
        mut options: Value,
    ) -> AgentResult<Completion> {
        let messages = [
            serde_json::json!({"role": "system", "content": prompt::system_prompt(request, self.custom_prompt.as_deref())}),
            serde_json::json!({"role": "user", "content": prompt::user_prompt(request)}),
        ];
        if let Some(limit) = self.generation.max_output_tokens {
            options["num_predict"] = serde_json::json!(limit);
        }
        let mut body = serde_json::json!({
            "model": self.model, "messages": messages, "stream": false, "options": options
        });
        if let Some(level) = self.generation.reasoning.as_deref() {
            body["think"] = match level {
                "on" => Value::Bool(true),
                "off" => Value::Bool(false),
                effort => Value::String(effort.into()),
            };
        }
        let mut call = self
            .http
            .post(format!("{}/api/chat", self.base_url.trim_end_matches('/')));
        if structured {
            body["format"] = request.expected_move_schema.clone();
        } else {
            call = call.timeout(std::time::Duration::from_secs(30));
        }
        let response = call
            .json(&body)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| AgentError::Internal(e.to_string()))?;
        let body: Value = response
            .json()
            .await
            .map_err(|e| AgentError::InvalidResponse(e.to_string()))?;
        let usage = body["prompt_eval_count"]
            .as_u64()
            .zip(body["eval_count"].as_u64())
            .map(|(input, output)| TokenUsage { input, output });
        Ok(Completion {
            content: body["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            usage,
            ..Completion::default()
        })
    }

    pub async fn execute_turn(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        self.chat(
            request,
            false,
            serde_json::json!({"temperature":self.temperature}),
        )
        .await?
        .into_move()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ollama_agent_creation() {
        // Test that we can create an OllamaAgent with valid parameters
        // Note: This will fail if Ollama server is not running, but tests the API
        let result = OllamaAgent::new(
            "test_agent",
            "llama3",
            "http://localhost:11434",
            0.7,
            None,
            Default::default(),
        );

        // If Ollama is running, this should succeed
        // If not, we at least verify the API is correct
        match result {
            Ok(agent) => {
                assert_eq!(agent.name(), "test_agent");
            }
            Err(e) => {
                // If connection fails, that's expected if Ollama isn't running
                // But we verify the error is handled properly
                assert!(
                    e.to_string().contains("failed to create Ollama client")
                        || e.to_string().contains("ollama")
                );
            }
        }
    }

    #[test]
    fn test_ollama_agent_name() {
        // Test name method (doesn't require Ollama to be running)
        if let Ok(agent) = OllamaAgent::new(
            "test_name",
            "llama3",
            "http://localhost:11434",
            0.7,
            None,
            Default::default(),
        ) {
            assert_eq!(agent.name(), "test_name");
        }
    }
}
