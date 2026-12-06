use crate::generation::GenerationSettings;
use async_openai::{Client, config::OpenAIConfig, types::CreateChatCompletionResponse};

use crate::agent::{AgentError, AgentResult, Completion, MoveRequest, MoveResponse, TokenUsage};
use crate::agents::prompt;

pub struct OpenAIAgent {
    name: String,
    model: String,
    client: Client<OpenAIConfig>,
    temperature: Option<f32>,
    custom_prompt: Option<String>,
    generation: GenerationSettings,
}

impl OpenAIAgent {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn new(
        name: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
        temperature: Option<f32>,
        custom_prompt: Option<String>,
        generation: GenerationSettings,
    ) -> Result<Self, AgentError> {
        let api_key = api_key.into();
        // Create config with the API key directly - no environment variable manipulation needed
        let config = OpenAIConfig::new().with_api_key(&api_key);
        let client = Client::with_config(config);

        Ok(Self {
            name: name.into(),
            model: model.into(),
            client,
            temperature,
            custom_prompt,
            generation,
        })
    }

    pub async fn execute_turn(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        self.completion(request).await?.into_move()
    }

    fn request_body(&self, request: &MoveRequest) -> serde_json::Value {
        use serde_json::json;
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role":"system","content":prompt::system_prompt(request, self.custom_prompt.as_deref())},
                {"role":"user","content":prompt::user_prompt(request)}
            ],
            "response_format":{"type":"json_object"}
        });
        if let Some(temperature) = self.temperature
            && self
                .generation
                .reasoning
                .as_deref()
                .is_none_or(|level| level == "off")
        {
            body["temperature"] = json!(temperature);
        }
        if let Some(level) = self.generation.reasoning.as_deref() {
            body["reasoning_effort"] = json!(if level == "off" { "none" } else { level });
        }
        if let Some(limit) = self.generation.max_output_tokens {
            body["max_completion_tokens"] = json!(limit);
        }
        body
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        let resp: CreateChatCompletionResponse = self
            .client
            .chat()
            .create_byot(self.request_body(request))
            .await
            .map_err(|e| AgentError::Internal(format!("openai: {}", e)))?;

        let content = resp
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .unwrap_or_default();
        Ok(Completion {
            content,
            usage: resp.usage.map(|u| TokenUsage {
                input: u.prompt_tokens.into(),
                output: u.completion_tokens.into(),
            }),
            ..Completion::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn builds_reasoning_requests_without_conflicting_sampling_parameters() {
        let request = MoveRequest {
            turn_index: 0,
            game_id: "TicTacToe".into(),
            state: json!({}),
            expected_move_schema: json!({}),
            instructions: None,
        };
        let mut agent = OpenAIAgent::new(
            "seat",
            "gpt-5.4",
            "fixture",
            Some(0.5),
            None,
            Default::default(),
        )
        .unwrap();
        let default = agent.request_body(&request);
        assert_eq!(default["temperature"], 0.5);
        assert!(default.get("reasoning_effort").is_none());
        assert!(default.get("max_completion_tokens").is_none());

        agent.generation = GenerationSettings {
            reasoning: Some("xhigh".into()),
            max_output_tokens: std::num::NonZeroU32::new(2048),
        };
        let active = agent.request_body(&request);
        assert_eq!(active["reasoning_effort"], "xhigh");
        assert_eq!(active["max_completion_tokens"], 2048);
        assert!(active.get("temperature").is_none());
        agent.generation.reasoning = Some("off".into());
        let off = agent.request_body(&request);
        assert_eq!(off["reasoning_effort"], "none");
        assert_eq!(off["temperature"], 0.5);
    }
}
