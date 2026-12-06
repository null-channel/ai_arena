use super::layout::html_escape;
use crate::server::agent_library::AgentChoices;
use crate::{
    agent_config::AgentKind,
    server::config::{AgentFormDefaults, FormDefaults, RunMode},
};

const GAMES: &[(&str, &str, &str)] = &[
    ("TicTacToe", "Tic-tac-toe", "×○"),
    ("ConnectFour", "Connect Four", "⠿"),
    ("RockPaperScissors", "Rock paper scissors", "✂"),
    ("Chess", "Chess", "♞"),
    ("Checkers", "Checkers", "⛀"),
    (
        "Battleship",
        "Battleship",
        r#"<svg viewBox="0 0 24 24" width="1em" height="1em" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="5" r="2"/><path d="M12 7v14M8 10h8M3 14c0 4 5 7 9 7s9-3 9-7M3 17v-3h3m12 0h3v3"/></svg>"#,
    ),
];

pub(super) fn game_label(game: &str) -> &str {
    GAMES
        .iter()
        .find(|(value, _, _)| *value == game)
        .map_or(game, |(_, label, _)| label)
}

pub(super) fn game_filters(path: &str, game: &str) -> String {
    let mut filters = String::from(r#"<nav class="filters" aria-label="Filter by game">"#);
    for &(value, label, _) in GAMES {
        let active = if value == game {
            " aria-current=\"page\""
        } else {
            ""
        };
        filters.push_str(&format!(
            r#"<a href="{path}?game={value}"{active}>{label}</a>"#
        ));
    }
    filters.push_str("</nav>");
    filters
}

pub(in crate::server) fn render_start_form(
    choices: &AgentChoices,
    defaults: &FormDefaults,
    error: Option<&str>,
) -> String {
    render_form(choices, defaults, RunMode::Single, None, error)
}

pub(in crate::server) fn render_form(
    choices: &AgentChoices,
    defaults: &FormDefaults,
    mode: RunMode,
    counts: Option<(u32, usize)>,
    error: Option<&str>,
) -> String {
    let (action, target, launch) = match mode {
        RunMode::Single => ("/games/start", "start-form", "Start match"),
        RunMode::Multi => ("/multi", "matrix-form", "Start multi"),
        RunMode::Bracket => ("/bracket", "matrix-form", "Start bracket"),
        RunMode::Matrix => ("/matrix", "matrix-form", "Start matrix"),
    };
    let mut html = format!(
        r##"<form method="post" action="{action}" hx-post="{action}" hx-target="#{target}" hx-swap="innerHTML" hx-disabled-elt="find button[type=submit]">"##
    );
    if let Some(error) = error {
        html.push_str(&format!(r#"<p class="notice failure" role="alert"><strong>Could not start match.</strong> {}</p>"#, html_escape(error)));
    }
    let results_path = match mode {
        RunMode::Single => "/history/summary",
        RunMode::Multi => "/multi/results",
        RunMode::Matrix => "/matrix/results",
        RunMode::Bracket => "/bracket/results",
    };
    let bracket = mode == RunMode::Bracket;
    html.push_str(&format!(r##"<fieldset><legend>Game type</legend><div class="game-options" hx-get="{results_path}" hx-trigger="change, every 10s" hx-target="#recent-results" hx-include="find input:checked" hx-sync="this:replace">"##));
    for &(value, label, icon) in GAMES {
        let checked = if defaults.game_type == value {
            "checked"
        } else {
            ""
        };
        html.push_str(&format!(r#"<label class="radio-card"><input type="radio" name="game_type" value="{value}" {checked}><span><i aria-hidden="true">{icon}</i>{label}</span></label>"#));
    }
    html.push_str("</div></fieldset>");
    let roster = bracket || mode == RunMode::Matrix;
    if mode != RunMode::Single {
        let (repetitions, concurrency) = counts.unwrap_or(if roster { (3, 4) } else { (10, 4) });
        let repeat_field = if bracket { "best_of" } else { "repetitions" };
        let step = if bracket { 2 } else { 1 };
        let repeat_label = if bracket {
            "Best of (odd number of games)"
        } else if roster {
            "Matches per pair"
        } else {
            "Matches"
        };
        html.push_str(&format!(r#"<fieldset><legend>{} settings</legend><div class="form-grid">
            <label>{repeat_label}<input name="{repeat_field}" type="number" min="1" step="{step}" max="1000" value="{repetitions}" required></label>
            <label>Concurrent matches<input name="concurrency_limit" type="number" min="1" max="32" value="{concurrency}" required></label>
        </div></fieldset>"#, mode.label()));
    }
    html.push_str(r#"<fieldset><legend>Agents</legend><div class="form-grid" id="agent-list">"#);
    for (prefix, player, agent) in [
        (
            if roster { "slot1" } else { "agent_one" },
            1,
            &defaults.agent_one,
        ),
        (
            if roster { "slot2" } else { "agent_two" },
            2,
            &defaults.agent_two,
        ),
    ] {
        html.push_str(&render_agent(prefix, player, agent, choices, roster));
    }
    html.push_str("</div>");
    if roster {
        let mut blank = defaults.agent_one.clone();
        blank.model.clear();
        let schedule = if bracket {
            "1 pairing · up to 3 games"
        } else {
            "1 pair · 3 matches total"
        };
        html.push_str(&format!(r#"<template id="agent-template">{}</template>
            <button type="button" class="roster-action" data-add-agent>+ Add agent</button>
            <output class="schedule-count" data-match-count data-limit="{}" aria-live="polite">{schedule}</output>
            <div id="matrix-feedback" role="alert"></div>"#,
            render_agent("newslot", 3, &blank, choices, true), crate::server::jobs::MAX_JOB_RUNS));
    }
    html.push_str(&format!(r#"</fieldset><button class="launch" type="submit"><span aria-hidden="true">▶</span> {launch}</button></form>"#));
    html
}

pub(in crate::server) fn render_agent(
    prefix: &str,
    player: u8,
    agent: &AgentFormDefaults,
    choices: &AgentChoices,
    roster: bool,
) -> String {
    let remove = if roster {
        r#"<button type="button" class="roster-action" data-remove-agent disabled>Remove</button>"#
    } else {
        ""
    };
    let mut saved = String::new();
    if !choices.agents.is_empty() {
        saved.push_str(
            r#"<label>Saved agent<select data-saved-agent><option value="">Custom setup</option>"#,
        );
        for (name, config) in &choices.agents {
            let name = html_escape(name);
            let json = html_escape(&serde_json::to_string(config).expect("serializable agent"));
            saved.push_str(&format!(
                r#"<option value="{name}" data-config="{json}">{name}</option>"#
            ));
        }
        saved.push_str("</select></label>");
    }
    let fields = render_agent_fields(prefix, agent, choices);
    format!(
        r#"<section class="agent-card" data-agent>
        <div class="session-top"><h3><span class="player-token p{player}" data-seat aria-hidden="true">{player}</span> Agent <span data-seat>{player}</span></h3>{remove}</div>
        {saved}{fields}</section>"#
    )
}

pub(in crate::server) fn render_agent_fields(
    prefix: &str,
    agent: &AgentFormDefaults,
    choices: &AgentChoices,
) -> String {
    let mut options = String::new();
    let mut model_options = String::new();
    let mut custom = false;
    let mut initial_model = agent.model.as_str();
    for kind in [
        AgentKind::OpenAI,
        AgentKind::OpenRouter,
        AgentKind::Anthropic,
        AgentKind::Gemini,
        AgentKind::Ollama,
    ] {
        let label = format!("{kind:?}");
        let models: Vec<_> = choices
            .models
            .iter()
            .filter_map(|entry| {
                let (provider, model) = entry.split_once(':')?;
                provider.eq_ignore_ascii_case(&label).then_some(model)
            })
            .collect();
        let selected = if kind == agent.kind {
            if initial_model.is_empty() {
                initial_model = models.first().copied().unwrap_or("");
            }
            custom = initial_model.is_empty();
            if !agent.model.is_empty() && !models.contains(&agent.model.as_str()) {
                let current = html_escape(&agent.model);
                model_options.push_str(&format!(
                    r#"<option value="{current}" selected>{current}</option>"#
                ));
            }
            for model in &models {
                let selected = if *model == agent.model {
                    " selected"
                } else {
                    ""
                };
                let model = html_escape(model);
                model_options.push_str(&format!(
                    r#"<option value="{model}"{selected}>{model}</option>"#
                ));
            }
            " selected"
        } else {
            ""
        };
        let models = html_escape(&models.join(" "));
        let reasoning_models = html_escape(
            &serde_json::to_string(kind.reasoning_models()).expect("serializable reasoning levels"),
        );
        let temperatures = kind.temperature_models().join(" ");
        options.push_str(&format!(r#"<option value="{label}" data-models="{models}" data-temperature="{temperatures}" data-reasoning-models="{reasoning_models}"{selected}>{label}</option>"#));
    }
    let custom_selected = if custom { " selected" } else { "" };
    let (custom_hidden, custom_disabled) = field_state(custom);
    let select_name = if custom {
        String::new()
    } else {
        format!(r#" name="{prefix}_model""#)
    };
    let model = if custom {
        html_escape(&agent.model)
    } else {
        String::new()
    };
    let errors = choices
        .errors
        .iter()
        .map(|msg| {
            format!(
                r#"<p role="alert" class="notice failure">{}</p>"#,
                html_escape(msg)
            )
        })
        .collect::<String>();
    let prompt = html_escape(agent.prompt_file.as_deref().unwrap_or(""));
    let endpoint = html_escape(
        agent
            .api_endpoint
            .as_deref()
            .unwrap_or("http://localhost:11434"),
    );
    let temperature = agent.temp;
    let levels = agent.kind.reasoning_levels(initial_model);
    let (reasoning_hidden, reasoning_disabled) = field_state(!levels.is_empty());
    let mut reasoning_options = String::from(r#"<option value="">Provider default</option>"#);
    for level in levels.split_whitespace() {
        let selected = if agent.generation.reasoning.as_deref() == Some(level) {
            " selected"
        } else {
            ""
        };
        let label = if level == "xhigh" {
            "Extra high".into()
        } else {
            format!("{}{}", level[..1].to_ascii_uppercase(), &level[1..])
        };
        reasoning_options.push_str(&format!(
            r#"<option value="{level}"{selected}>{label}</option>"#
        ));
    }
    let token_limit = agent
        .generation
        .max_output_tokens
        .map(|v| v.to_string())
        .unwrap_or_default();
    let (temp_hidden, temp_disabled) = field_state(
        agent.kind.supports_temperature(initial_model)
            && (agent.kind != AgentKind::OpenAI
                || agent
                    .generation
                    .reasoning
                    .as_deref()
                    .is_none_or(|v| v == "off")),
    );
    let host = html_escape(agent.inference_host.as_deref().unwrap_or(""));
    let (host_hidden, host_disabled) = field_state(agent.kind == AgentKind::OpenRouter);
    let (endpoint_hidden, endpoint_disabled) = field_state(agent.kind == AgentKind::Ollama);
    let (profile_hidden, _) = field_state(agent.kind != AgentKind::Ollama);
    let profile_select = secret_select(
        &format!("{prefix}_secret_profile"),
        &choices.keys,
        agent.secret_profile.as_deref(),
        "Environment default",
        agent.kind == AgentKind::Ollama,
    );
    format!(
        r#"{errors}<label>Provider<select name="{prefix}_kind" data-provider>{options}</select></label>
        <label>Model<select{select_name} data-agent-model>{model_options}<option value=""{custom_selected}>Custom model…</option></select></label>
        <label data-custom-model{custom_hidden}>Model ID<input name="{prefix}_model" data-model-input value="{model}" required autocomplete="off" spellcheck="false"{custom_disabled}></label>
        <label data-field="reasoning"{reasoning_hidden}>Reasoning<select name="{prefix}_reasoning"{reasoning_disabled}>{reasoning_options}</select></label>
        <label data-field="temperature"{temp_hidden}>Temperature<input name="{prefix}_temp" type="number" min="0" max="2" step="any" value="{temperature}" required{temp_disabled}></label>
        <label data-field="endpoint"{endpoint_hidden}>Ollama endpoint<input type="url" name="{prefix}_api_endpoint" value="{endpoint}" required{endpoint_disabled}></label>
        <details><summary>Advanced settings</summary>
            <label>Max output tokens<input name="{prefix}_max_output_tokens" type="number" min="1" max="4294967295" step="1" value="{token_limit}" placeholder="Default"></label>
        <label data-field="host"{host_hidden}>Inference host<input name="{prefix}_inference_host" value="{host}" placeholder="Automatic" spellcheck="false"{host_disabled}></label>
            <label data-field="profile"{profile_hidden}>Secret profile{profile_select}</label>
            <label>Prompt file<input name="{prefix}_prompt_file" value="{prompt}" placeholder="/path/to/instructions.txt"></label>
        </details>"#
    )
}

pub(in crate::server) fn secret_select(
    name: &str,
    keys: &[String],
    current: Option<&str>,
    default_label: &str,
    disabled: bool,
) -> String {
    let name = html_escape(name);
    let default_label = html_escape(default_label);
    let disabled = if disabled { " disabled" } else { "" };
    let mut html =
        format!(r#"<select name="{name}"{disabled}><option value="">{default_label}</option>"#);
    // A configured profile can also be a short alias or an environment key.
    let extra = current.filter(|key| !key.is_empty() && !keys.iter().any(|name| name == key));
    for key in keys.iter().map(String::as_str).chain(extra) {
        let configured_only = if Some(key) == extra {
            " data-configured-only"
        } else {
            ""
        };
        let selected = if Some(key) == current {
            " selected"
        } else {
            ""
        };
        let key = html_escape(key);
        html.push_str(&format!(
            r#"<option value="{key}"{selected}{configured_only}>{key}</option>"#
        ));
    }
    html.push_str("</select>");
    html
}

fn field_state(available: bool) -> (&'static str, &'static str) {
    if available {
        ("", "")
    } else {
        (" hidden", " disabled")
    }
}
