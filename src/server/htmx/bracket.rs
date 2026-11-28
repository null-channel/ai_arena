use std::fmt::Write;

use super::layout::{html_escape, layout};
use crate::{
    bracket::{Bracket, Series},
    server::state::ArenaMode,
};

fn round_name(count: usize) -> String {
    match count {
        1 => "Final".into(),
        2 => "Semifinals".into(),
        4 => "Quarterfinals".into(),
        n => format!("Round of {}", n * 2),
    }
}

fn player(bracket: &Bracket, series: &Series, side: usize) -> String {
    match series.players[side] {
        Some(seed) => format!("#{} {}", seed + 1, html_escape(&bracket.models[seed])),
        None if series.bye => "Bye".into(),
        None => format!("Winner of pairing {}", series.id * 2 + side),
    }
}

fn series_label(series: &Series, status: &str) -> &'static str {
    if series.bye {
        "Bye"
    } else if series.winner.is_some() {
        "Decided"
    } else if series
        .games
        .iter()
        .any(|g| g.status == "error" || (g.status == "completed" && g.winner.is_none()))
    {
        "Failed"
    } else if status != "running" {
        "Stopped"
    } else if series.players.contains(&None) {
        "Awaiting qualifiers"
    } else if series.games.is_empty() {
        "Queued"
    } else {
        "In progress"
    }
}

pub(in crate::server) fn render_bracket(
    arena: ArenaMode,
    recording: ArenaMode,
    b: &Bracket,
    selected: Option<&Series>,
) -> String {
    let path = format!("/bracket/{}", html_escape(&b.id));
    let url = selected.map_or_else(|| path.clone(), |s| format!("{path}/nodes/{}", s.id));
    let poll = if b.status == "running" {
        format!(
            r##" hx-get="{url}" hx-trigger="every 2s" hx-select="#bracket-view" hx-swap="outerHTML""##
        )
    } else {
        String::new()
    };
    let mut html = String::from(r#"<main class="stack">"#);
    if selected.is_some() {
        write!(
            html,
            r#"<a class="back-link" href="{path}">← Tournament bracket</a>"#
        )
        .unwrap();
    } else {
        html.push_str(r#"<a class="back-link" href="/bracket">← Bracket setup</a>"#);
    }
    write!(html, r#"<header class="page-heading"><h1>{} · {}</h1><p>{} · Best of {} · {} entrants</p></header><section class="panel"><div class="bracket-scroll"><div id="bracket-view"{poll}>"#,
        selected.map_or_else(|| "Bracket".into(), |s| format!("Pairing {}", s.id)), html_escape(&b.game_type),
        recording.run_label(), b.best_of, b.models.len()).unwrap();
    if let Some(error) = &b.error {
        write!(
            html,
            r#"<p class="notice failure">{}</p>"#,
            html_escape(error)
        )
        .unwrap();
    } else if b.status == "interrupted" {
        html.push_str(r#"<p class="notice">Interrupted · The server stopped before this tournament finished.</p>"#);
    }
    if let Some(s) = selected {
        write!(
            html,
            "<h2>{} vs {}</h2><p>{} · {}–{}</p>",
            player(b, s, 0),
            player(b, s, 1),
            series_label(s, &b.status),
            s.score[0],
            s.score[1]
        )
        .unwrap();
        if s.games.is_empty() {
            let message = if s.bye {
                "Advanced on a first-round bye."
            } else {
                "No games played yet."
            };
            write!(html, r#"<p class="empty">{message}</p>"#).unwrap();
        }
        for game in &s.games {
            let id = html_escape(&game.id);
            let outcome = game.winner.map_or_else(
                || html_escape(&game.status),
                |side| format!("{} won", player(b, s, side)),
            );
            write!(
                html,
                r#"<div class="bracket-game"><a href="/games/{id}">Game {} · {outcome}</a>"#,
                game.number
            )
            .unwrap();
            if game.status == "completed" {
                write!(html, r#"<a href="/games/{id}/replay">Replay</a>"#).unwrap();
            }
            html.push_str("</div>");
        }
    } else {
        if let Some(seed) = b.rounds.last().and_then(|r| r[0].winner) {
            write!(
                html,
                "<h2>Champion · #{sz} {name}</h2>",
                sz = seed + 1,
                name = html_escape(&b.models[seed])
            )
            .unwrap();
        }
        html.push_str(r#"<div class="bracket-tree">"#);
        for round in &b.rounds {
            write!(
                html,
                r#"<section class="bracket-round"><h3>{}</h3><div class="bracket-slots">"#,
                round_name(round.len())
            )
            .unwrap();
            for s in round {
                write!(html, r#"<div class="bracket-slot"><a class="bracket-node" href="{path}/nodes/{}"><small>Pairing {} · {}</small>"#, s.id, s.id, series_label(s, &b.status)).unwrap();
                for side in 0..2 {
                    let class = if s.winner.is_some() && s.winner == s.players[side] {
                        " winner"
                    } else {
                        ""
                    };
                    write!(
                        html,
                        r#"<span class="bracket-player{class}"><span>{}</span><b>{}</b></span>"#,
                        player(b, s, side),
                        s.score[side]
                    )
                    .unwrap();
                }
                html.push_str("</a></div>");
            }
            html.push_str("</div></section>");
        }
        html.push_str("</div>");
    }
    html.push_str("</div></div></section></main>");
    layout(arena, "Bracket", "/", &html)
}
