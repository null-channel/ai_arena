use crate::agent_config::AgentKind;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Clone, Debug, Default, Serialize, Deserialize, clap::Args)]
pub struct GenerationSettings {
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[arg(long)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<NonZeroU32>,
}

impl GenerationSettings {
    pub fn validate(&self, kind: AgentKind, model: &str) -> Result<(), String> {
        if let Some(level) = &self.reasoning
            && !kind
                .reasoning_levels(model)
                .split_whitespace()
                .any(|v| v == level)
        {
            return Err(format!(
                "Reasoning '{level}' is unavailable for {kind:?} / {model}."
            ));
        }
        if let (Some(limit), Some(budget)) = (
            self.max_output_tokens,
            self.claude_thinking_budget(kind, model),
        ) && budget >= limit.get()
        {
            return Err(format!(
                "Max output tokens must exceed the {budget}-token reasoning budget for {model}."
            ));
        }
        Ok(())
    }

    // Haiku 4.5 accepts a token budget instead of a named effort.
    pub fn claude_thinking_budget(&self, kind: AgentKind, model: &str) -> Option<u32> {
        if kind != AgentKind::Anthropic || !model.starts_with("claude-haiku-4-5") {
            return None;
        }
        match self.reasoning.as_deref()? {
            "off" => Some(0),
            "low" => Some(1024),
            "medium" => Some(4096),
            "high" => Some(8192),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        let mut label = String::new();
        if let Some(level) = &self.reasoning {
            label.push_str(&format!(" · reasoning {level}"));
        }
        if let Some(limit) = self.max_output_tokens {
            label.push_str(&format!(" · {limit} output tokens max"));
        }
        label
    }
}

impl AgentKind {
    // Provider values shared by request validation and the browser picker.
    pub fn reasoning_models(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::OpenAI => &[
                ("gpt-6.2-astra", "low medium high xhigh max"),
                ("gpt-6.2-sol", "low medium high xhigh max"),
                ("gpt-6.1-terra", "off low medium high xhigh max"),
                ("gpt-6-luna", "off low medium high xhigh max"),
                ("gpt-5.5", "off low medium high xhigh"),
                ("gpt-5.4", "off low medium high xhigh"),
                ("gpt-5.4-mini", "off low medium high xhigh"),
                ("gpt-5.4-nano", "off low medium high xhigh"),
            ],
            Self::Anthropic => &[
                ("claude-fable-5-2", "low medium high xhigh max"),
                ("claude-opus-5-5", "low medium high xhigh max"),
                ("claude-sonnet-5-5", "low medium high xhigh max"),
                ("claude-haiku-5-5", "low medium high xhigh max"),
                ("claude-opus-4-7", "low medium high xhigh max"),
                ("claude-sonnet-4-6", "low medium high max"),
                ("claude-haiku-4-5", "off low medium high"),
            ],
            Self::Gemini => &[
                ("gemini-3.6-flash", "minimal low medium high"),
                // The Gemini Developer API routes this legacy ID to 3.5 Flash-Lite.
                ("gemini-2.5-flash", "minimal low medium high"),
                ("gemini-3.5-flash-lite", "minimal low medium high"),
            ],
            Self::OpenRouter => &[
                ("qwen/qwen4-35b-a3b", "off low high xhigh"),
                ("moonshotai/kimi-k3.1-pro", "low high"),
                ("deepseek/deepseek-v4-pro-0813", "off low high"),
                ("google/gemma-4-31b-it", "off on"),
                ("amazon/ergo-1.0", "off on"),
                ("openai/gpt-oss-120b", "low medium high"),
            ],
            Self::Ollama => &[
                ("qwen3", "off on"),
                ("qwen3.6", "off on"),
                ("deepseek-r1", "off on"),
                ("gpt-oss", "low medium high"),
            ],
        }
    }

    pub fn reasoning_levels(self, model: &str) -> &'static str {
        let model = if self == Self::Ollama {
            model.split(':').next().unwrap_or(model)
        } else {
            model
        };
        self.reasoning_models()
            .iter()
            .find(|(id, _)| {
                model == *id
                    || model
                        .strip_prefix(id)
                        .and_then(|s| s.strip_prefix('-'))
                        .is_some_and(|s| {
                            (self == Self::Anthropic
                                && s.len() == 8
                                && s.bytes().all(|b| b.is_ascii_digit()))
                                || s.len() == 10
                                    && s.bytes().enumerate().all(|(i, b)| {
                                        if i == 4 || i == 7 {
                                            b == b'-'
                                        } else {
                                            b.is_ascii_digit()
                                        }
                                    })
                        })
            })
            .map_or("", |(_, levels)| levels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_capabilities_and_legacy_agents() {
        let legacy: crate::agent_config::AIAgentConfig = serde_json::from_value(
            serde_json::json!({"agent":"OpenAI","model":"gpt-5.4","temp":0.7}),
        )
        .unwrap();
        let saved = serde_json::to_value(&legacy).unwrap();
        assert!(saved.get("reasoning").is_none());
        assert!(saved.get("max_output_tokens").is_none());
        let high = GenerationSettings {
            reasoning: Some("high".into()),
            max_output_tokens: NonZeroU32::new(500),
        };
        assert!(
            high.validate(AgentKind::OpenAI, "gpt-5.4-2026-03-05")
                .is_ok()
        );
        assert!(high.validate(AgentKind::OpenAI, "gpt-5.4-unknown").is_err());
        assert!(high.validate(AgentKind::Ollama, "qwen3:8b").is_err());
        assert!(high.validate(AgentKind::Ollama, "gpt-oss:20b").is_ok());
        assert!(
            high.validate(AgentKind::Anthropic, "claude-haiku-4-5")
                .is_err()
        );
        assert!(
            serde_json::from_value::<GenerationSettings>(
                serde_json::json!({"max_output_tokens":0})
            )
            .is_err()
        );
    }
}
