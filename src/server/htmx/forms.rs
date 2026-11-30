use super::layout::html_escape;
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

const PROVIDERS: &[(AgentKind, &str, &[&str])] = &[
    (
        AgentKind::OpenAI,
        "OpenAI",
        &["gpt-5.4", "gpt-4.1", "gpt-4o-mini", "gpt-5-mini"],
    ),
    (
        AgentKind::Anthropic,
        "Anthropic",
        &["claude-sonnet-4-6", "claude-opus-4-7"],
    ),
    (
        AgentKind::Gemini,
        "Gemini",
        &["gemini-3.6-flash", "gemini-2.5-flash"],
    ),
    (AgentKind::Ollama, "Ollama", &["llama3", "qwen3.6:latest"]),
];

pub(in crate::server) fn render_start_form(
    profiles: &[String],
    defaults: &FormDefaults,
    error: Option<&str>,
) -> String {
    render_form(profiles, defaults, RunMode::Single, None, error)
}

pub(in crate::server) fn render_form(
    profiles: &[String],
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
        html.push_str(&render_agent(prefix, player, agent, profiles, roster));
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
            render_agent("newslot", 3, &blank, profiles, true), crate::server::jobs::MAX_JOB_RUNS));
    }
    html.push_str(&format!(r#"</fieldset><button class="launch" type="submit"><span aria-hidden="true">▶</span> {launch}</button></form>"#));
    html
}

pub(in crate::server) fn render_agent(
    prefix: &str,
    player: u8,
    agent: &AgentFormDefaults,
    profiles: &[String],
    roster: bool,
) -> String {
    let mut options = String::new();
    let mut model_list = String::new();
    for &(kind, label, models) in PROVIDERS {
        let selected = if kind == agent.kind {
            for model in models {
                model_list.push_str(&format!(r#"<option value="{model}"></option>"#));
            }
            " selected"
        } else {
            ""
        };
        let models = models.join(" ");
        let temperatures = kind.temperature_models().join(" ");
        options.push_str(&format!(r#"<option value="{label}" data-models="{models}" data-temperature="{temperatures}"{selected}>{label}</option>"#));
    }
    let model = html_escape(&agent.model);
    let prompt = html_escape(agent.prompt_file.as_deref().unwrap_or(""));
    let endpoint = html_escape(
        agent
            .api_endpoint
            .as_deref()
            .unwrap_or("http://localhost:11434"),
    );
    let remove = if roster {
        r#"<button type="button" class="roster-action" data-remove-agent disabled>Remove</button>"#
    } else {
        ""
    };
    let temperature = agent.temp;
    let (temp_hidden, temp_disabled) = field_state(agent.kind.supports_temperature(&agent.model));
    let (endpoint_hidden, endpoint_disabled) = field_state(agent.kind == AgentKind::Ollama);
    let (profile_hidden, _) = field_state(agent.kind != AgentKind::Ollama);
    let profile_select = secret_select(
        &format!("{prefix}_secret_profile"),
        profiles,
        agent.secret_profile.as_deref(),
        "Environment default",
        agent.kind == AgentKind::Ollama,
    );
    format!(
        r#"<section class="agent-card" data-agent>
        <div class="session-top"><h3><span class="player-token p{player}" data-seat aria-hidden="true">{player}</span> Agent <span data-seat>{player}</span></h3>{remove}</div>
        <label>Provider<select name="{prefix}_kind" data-provider>{options}</select></label>
        <label>Model<input name="{prefix}_model" data-model-input list="{prefix}-models" value="{model}" required autocomplete="off" spellcheck="false"></label>
        <datalist id="{prefix}-models" data-model-list>{model_list}</datalist>
        <label data-field="temperature"{temp_hidden}>Temperature<input name="{prefix}_temp" type="number" min="0" max="2" step="any" value="{temperature}" required{temp_disabled}></label>
        <label data-field="endpoint"{endpoint_hidden}>Ollama endpoint<input type="url" name="{prefix}_api_endpoint" value="{endpoint}" required{endpoint_disabled}></label>
        <details><summary>Advanced settings</summary>
            <label data-field="profile"{profile_hidden}>Secret profile{profile_select}</label>
            <label>Prompt file<input name="{prefix}_prompt_file" value="{prompt}" placeholder="/path/to/instructions.txt"></label>
        </details>
    </section>"#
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
