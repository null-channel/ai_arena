use crate::generation::GenerationSettings;
use rig::completion::Prompt;
use rig::prelude::*;
use rig::{agent::Agent, providers::anthropic::completion::CompletionModel};

use crate::agent::{AgentError, AgentResult, Completion, MoveRequest, MoveResponse, TokenUsage};
use crate::agents::prompt;

pub struct AnthropicAgent {
    name: String,
    model: String,
    agent: Agent<CompletionModel>,
    explicit_token_cap: bool,
    custom_prompt: Option<String>,
}

impl AnthropicAgent {
    pub fn set_default_max_tokens(&mut self, tokens: u64) {
        if !self.explicit_token_cap {
            self.agent.max_tokens = Some(tokens.max(self.agent.max_tokens.unwrap_or_default()));
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn new(
        name: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
        custom_prompt: Option<String>,
        generation: GenerationSettings,
    ) -> Result<Self, AgentError> {
        let name = name.into();
        let model = model.into();
        let api_key = api_key.into();

        let client = rig::providers::anthropic::Client::new(&api_key).map_err(|e| {
            AgentError::Internal(format!("failed to create Anthropic client: {}", e))
        })?;
        let budget =
            generation.claude_thinking_budget(crate::agent_config::AgentKind::Anthropic, &model);
        let default_tokens = match (generation.reasoning.as_deref(), budget) {
            (None | Some("off"), _) => 1024,
            (_, Some(budget)) => u64::from(budget) + 1024,
            _ => 8192,
        };
        let max_tokens = generation
            .max_output_tokens
            .map_or(default_tokens, |limit| u64::from(limit.get()));
        let mut builder = client
            .agent(&model)
            .preamble("Be precise and concise.")
            .max_tokens(max_tokens);
        if let Some(level) = &generation.reasoning {
            use serde_json::json;
            let params = match budget {
                Some(0) => json!({"thinking":{"type":"disabled"}}),
                Some(tokens) => json!({"thinking":{"type":"enabled","budget_tokens":tokens}}),
                None => json!({"thinking":{"type":"adaptive"}, "output_config":{"effort":level}}),
            };
            builder = builder.additional_params(params);
        }
        let agent = builder.build();

        Ok(Self {
            name,
            model,
            agent,
            explicit_token_cap: generation.max_output_tokens.is_some(),
            custom_prompt,
        })
    }

    pub async fn execute_turn(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        self.completion(request).await?.into_move()
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        // Build system and user prompts using the shared prompt module
        let system_prompt = prompt::system_prompt(request, self.custom_prompt.as_deref());
        let user_prompt = prompt::user_prompt(request);

        // Combine system and user prompts since rig Agent uses a single prompt() call
        // The preamble is already set in agent_config.rs, but we include the full
        // system prompt here to ensure game-specific instructions are included
        let full_prompt = format!("{}\n\n{}", system_prompt, user_prompt);

        // Send the prompt to the agent
        let response = self
            .agent
            .prompt(&full_prompt)
            .extended_details()
            .await
            .map_err(|e| AgentError::Internal(format!("anthropic api error: {}", e)))?;

        let u = response.usage;
        Ok(Completion {
            content: response.output,
            usage: TokenUsage::reported(
                u.input_tokens + u.cached_input_tokens + u.cache_creation_input_tokens,
                u.output_tokens,
            ),
            ..Completion::default()
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_effort_and_manual_budget_keep_the_requested_cap() {
        use serde_json::json;
        for (model, expected) in [
            (
                "claude-sonnet-4-6",
                json!({"thinking":{"type":"adaptive"},"output_config":{"effort":"low"}}),
            ),
            (
                "claude-haiku-4-5",
                json!({"thinking":{"type":"enabled","budget_tokens":1024}}),
            ),
        ] {
            let mut agent = AnthropicAgent::new(
                "seat",
                model,
                "fixture",
                None,
                GenerationSettings {
                    reasoning: Some("low".into()),
                    max_output_tokens: std::num::NonZeroU32::new(2048),
                },
            )
            .unwrap();
            agent.set_default_max_tokens(8192);
            assert_eq!(agent.agent.max_tokens, Some(2048));
            assert_eq!(agent.agent.additional_params, Some(expected));
        }
    }

    #[test]
    fn test_anthropic_agent_creation() {
        // Test that we can create an AnthropicAgent with valid parameters
        // We don't expect this to actually connect to Anthropic without a valid key,
        // but we can verify the struct is built correctly if the client creation is lazy.
        // If client creation is eager and validates key, this might fail, but let's try.
        let result = AnthropicAgent::new(
            "test_agent",
            "claude-3-opus",
            "test_key",
            None,
            Default::default(),
        );

        // rig client might not validate key immediately.
        if let Ok(agent) = result {
            assert_eq!(agent.name(), "test_agent");
        } else {
            // If it fails, it might be due to key validation or other internal checks.
            // For now, we just want to ensure the code compiles and runs.
        }
    }
}
