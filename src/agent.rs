use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agents::{
    anthropic::AnthropicAgent, gemini::GeminiAgent, ollama::OllamaAgent, openai::OpenAIAgent,
};

#[derive(Debug, Serialize, Deserialize)]
pub struct MoveRequest {
    pub turn_index: u32,
    pub game_id: String,
    pub state: Value,
    pub expected_move_schema: Value,
    pub instructions: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MoveResponse {
    pub chosen_move: Value,
    pub diagnostics: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
}

impl TokenUsage {
    pub fn reported(input: u64, output: u64) -> Option<Self> {
        (input > 0 || output > 0).then_some(Self { input, output })
    }
}

#[derive(Default)]
pub struct Completion {
    pub reported_cost_usd: Option<f64>,
    pub inference_host: Option<String>,
    pub content: String,
    pub usage: Option<TokenUsage>,
}

impl Completion {
    pub fn into_move(self) -> AgentResult<MoveResponse> {
        let chosen_move = serde_json::from_str(&self.content).map_err(|e| {
            AgentError::InvalidResponse(format!("failed to parse JSON response: {e}"))
        })?;
        Ok(MoveResponse {
            chosen_move,
            diagnostics: None,
        })
    }
}

#[derive(Debug)]
pub enum AgentError {
    InvalidRequest(String),
    InvalidResponse(String),
    Internal(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::InvalidRequest(msg) => write!(f, "invalid request: {}", msg),
            AgentError::InvalidResponse(msg) => write!(f, "invalid response: {}", msg),
            AgentError::Internal(msg) => write!(f, "internal error: {}", msg),
        }
    }
}

impl std::error::Error for AgentError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_agent_error_display() {
        let err1 = AgentError::InvalidRequest("test request".to_string());
        assert_eq!(err1.to_string(), "invalid request: test request");

        let err2 = AgentError::InvalidResponse("test response".to_string());
        assert_eq!(err2.to_string(), "invalid response: test response");

        let err3 = AgentError::Internal("test internal".to_string());
        assert_eq!(err3.to_string(), "internal error: test internal");
    }

    #[test]
    fn test_agent_error_error_trait() {
        let err = AgentError::Internal("test".to_string());
        // Just verify it implements Error trait
        let _: &dyn std::error::Error = &err;
    }
}

pub type AgentResult<T> = Result<T, AgentError>;

pub enum AIAgent {
    OpenAI(OpenAIAgent),
    OpenRouter(crate::agents::openrouter::OpenRouterAgent),
    Anthropic(AnthropicAgent),
    Gemini(GeminiAgent),
    Ollama(OllamaAgent),
}

impl AIAgent {
    pub fn name(&self) -> &str {
        match self {
            AIAgent::OpenRouter(agent) => &agent.name,
            AIAgent::OpenAI(agent) => agent.name(),
            AIAgent::Anthropic(agent) => agent.name(),
            AIAgent::Gemini(agent) => agent.name(),
            AIAgent::Ollama(agent) => agent.name(),
        }
    }

    pub async fn completion(&self, request: &MoveRequest) -> AgentResult<Completion> {
        match self {
            Self::OpenRouter(agent) => agent.completion(request).await,
            Self::OpenAI(agent) => agent.completion(request).await,
            Self::Anthropic(agent) => agent.completion(request).await,
            Self::Gemini(agent) => agent.completion(request).await,
            Self::Ollama(agent) => agent.completion(request).await,
        }
    }

    pub async fn execute_turn(&self, request: &MoveRequest) -> AgentResult<MoveResponse> {
        match self {
            AIAgent::OpenRouter(agent) => agent.completion(request).await?.into_move(),
            AIAgent::OpenAI(agent) => agent.execute_turn(request).await,
            AIAgent::Anthropic(agent) => agent.execute_turn(request).await,
            AIAgent::Gemini(agent) => agent.execute_turn(request).await,
            AIAgent::Ollama(agent) => agent.execute_turn(request).await,
        }
    }
}
