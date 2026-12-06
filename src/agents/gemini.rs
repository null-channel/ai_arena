use crate::generation::GenerationSettings;
use rig::completion::Prompt;
use rig::prelude::*;
use rig::{agent::Agent, providers::gemini::completion::CompletionModel};

use crate::agent::{AgentError, AgentResult, Completion, MoveRequest, MoveResponse, TokenUsage};
use crate::agents::prompt;

pub struct GeminiAgent {
    name: String,
    model: String,
    agent: Agent<CompletionModel>,
    custom_prompt: Option<String>,
}

impl GeminiAgent {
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
        let name = name.into();
        let model = model.into();
        let api_key = api_key.into();

        let client = rig::providers::gemini::Client::new(&api_key)
            .map_err(|e| AgentError::Internal(format!("failed to create Gemini client: {}", e)))?;
        let mut builder = client.agent(&model).preamble("Be precise and concise.");
        let mut config = serde_json::Map::new();
        if let Some(temperature) = temperature {
            config.insert("temperature".into(), serde_json::json!(temperature));
        }
        if let Some(limit) = generation.max_output_tokens {
            config.insert("maxOutputTokens".into(), serde_json::json!(limit));
        }
        if let Some(level) = generation.reasoning.as_deref() {
            config.insert(
                "thinkingConfig".into(),
                serde_json::json!({"thinkingLevel":level}),
            );
        }
        if !config.is_empty() {
            builder = builder.additional_params(serde_json::json!({"generationConfig":config}));
        }
        let agent = builder.build();

        Ok(Self {
            name,
            model,
            agent,
            custom_prompt,
        })
    }

    pub async fn execute_turn(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        self.completion(request).await?.into_move()
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        let system_prompt = prompt::system_prompt(request, self.custom_prompt.as_deref());
        let user_prompt = prompt::user_prompt(request);

        let full_prompt = format!("{}\n\n{}", system_prompt, user_prompt);

        let response = self
            .agent
            .prompt(&full_prompt)
            .extended_details()
            .await
            .map_err(|e| AgentError::Internal(format!("gemini api error: {}", e)))?;

        let u = response.usage;
        Ok(Completion {
            content: response.output,
            usage: TokenUsage::reported(u.input_tokens, u.output_tokens + u.reasoning_tokens),
            ..Completion::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_thinking_level_and_token_limit_for_current_and_redirected_models() {
        use serde_json::json;
        for (model, expected) in [
            ("gemini-2.5-flash", json!({"thinkingLevel":"low"})),
            ("gemini-3.6-flash", json!({"thinkingLevel":"low"})),
        ] {
            let agent = GeminiAgent::new(
                "seat",
                model,
                "fixture",
                None,
                None,
                GenerationSettings {
                    reasoning: Some("low".into()),
                    max_output_tokens: std::num::NonZeroU32::new(2048),
                },
            )
            .unwrap();
            assert_eq!(
                agent.agent.additional_params,
                Some(
                    json!({"generationConfig":{"thinkingConfig":expected,"maxOutputTokens":2048}})
                )
            );
        }
    }

    #[test]
    fn test_gemini_agent_creation() {
        let result = GeminiAgent::new(
            "test_agent",
            "gemini-1.5-pro",
            "test_key",
            Some(0.7),
            None,
            Default::default(),
        );
        if let Ok(agent) = result {
            assert_eq!(agent.name(), "test_agent");
        }
    }
}
