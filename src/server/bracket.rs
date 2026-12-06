use futures_util::{StreamExt, stream};
use serde::Deserialize;

use super::{
    error::AppError,
    jobs::MAX_JOB_RUNS,
    sessions::{GameSession, run_session},
    state::{AppState, ArenaMode},
};
use crate::{
    agent_config::AIAgentConfig,
    bracket::{Bracket, Series, pairing_side},
    games::game::{DrawRule, Game},
    storage::{RunMetadata, winner_agent_index},
};

#[derive(Deserialize)]
pub(super) struct CreateBracketRequest {
    pub game_type: String,
    pub agents: Vec<AIAgentConfig>,
    pub best_of: u32,
    pub concurrency_limit: Option<usize>,
}

fn validate_size(players: usize, best_of: u32) -> Result<(), AppError> {
    if best_of.is_multiple_of(2) {
        return Err(AppError::BadRequest(
            "Best of must be a positive odd number.".into(),
        ));
    }
    if players < 2 {
        return Err(AppError::BadRequest("Choose at least two agents.".into()));
    }
    if players - 1 > MAX_JOB_RUNS / best_of as usize {
        return Err(AppError::BadRequest(format!(
            "A bracket can contain up to {MAX_JOB_RUNS} games."
        )));
    }
    Ok(())
}

pub(super) async fn create_bracket(
    state: &AppState,
    request: CreateBracketRequest,
) -> Result<String, AppError> {
    validate_size(request.agents.len(), request.best_of)?;
    for agent in &request.agents {
        agent
            .generation
            .validate(agent.agent, &agent.model)
            .map_err(AppError::BadRequest)?;
    }
    let game = Game::new(&request.game_type)
        .ok_or_else(|| AppError::BadRequest("Unknown game type.".into()))?;
    let concurrency = request.concurrency_limit.unwrap_or(4);
    if !(1..=32).contains(&concurrency) {
        return Err(AppError::BadRequest(
            "Choose 1–32 concurrent matches.".into(),
        ));
    }
    let mode = state.mode();
    let models: Vec<_> = request.agents.iter().map(|a| a.model.clone()).collect();
    let id = state
        .result_store(mode)
        .create_bracket(&game, request.best_of, &models)
        .await
        .map_err(AppError::Internal)?;
    state.active_brackets.lock().await.insert(id.clone());
    let tournament = Tournament {
        state: state.clone(),
        mode,
        id: id.clone(),
        game,
        agents: request.agents,
    };
    tokio::spawn(async move {
        let error = tournament.run(concurrency).await.err();
        if let Err(e) = tournament
            .state
            .result_store(mode)
            .finish_bracket(&tournament.id, error)
            .await
        {
            eprintln!("Could not finish bracket {}: {e}", tournament.id);
        }
        tournament
            .state
            .active_brackets
            .lock()
            .await
            .remove(&tournament.id);
    });
    Ok(id)
}

struct Tournament {
    state: AppState,
    mode: ArenaMode,
    id: String,
    game: Game,
    agents: Vec<AIAgentConfig>,
}

impl Tournament {
    async fn run(&self, concurrency: usize) -> Result<(), String> {
        // Read the same persisted scores the spectator sees before advancing a round.
        let store = self.state.result_store(self.mode);
        let round_count = self.agents.len().next_power_of_two().ilog2() as usize;
        for round_number in 0..round_count {
            let bracket = store
                .get_bracket(&self.id)
                .await?
                .ok_or("Missing tournament")?;
            let games: Vec<_> = bracket.rounds[round_number]
                .iter()
                .filter(|s| !s.bye)
                .map(|s| self.play_series(s, bracket.best_of))
                .collect();
            let mut series = stream::iter(games).buffer_unordered(concurrency);
            let mut failure = None;
            while let Some(result) = series.next().await {
                if let Err(error) = result {
                    failure.get_or_insert(error);
                }
            }
            if let Some(error) = failure {
                return Err(error);
            }
        }
        Ok(())
    }

    async fn play_series(&self, series: &Series, best_of: u32) -> Result<(), String> {
        let [Some(first), Some(second)] = series.players else {
            return Err("Missing series qualifier.".into());
        };
        let players = [first, second];
        let mut score = [0; 2];
        let store = self.state.result_store(self.mode);
        for number in 1..=best_of {
            let agents: Vec<_> = (0..2)
                .map(|seat| self.agents[players[pairing_side(number, seat)]].clone())
                .collect();
            let metadata = RunMetadata {
                bracket_node: Some(series.id),
                repetition: Some(number),
                matrix_job_id: Some(self.id.clone()),
                ..RunMetadata::source("bracket")
            };
            let id = store
                .create_run(&self.game, &agents, Some(metadata))
                .await?;
            let mut session = GameSession::pending(self.game.clone(), agents, self.mode);
            let higher_seed_side = usize::from(second < first);
            session.draw_rule = DrawRule::Bracket {
                higher_seed_seat: pairing_side(number, higher_seed_side),
            };
            self.state.games.lock().await.insert(id.clone(), session);
            run_session(self.state.clone(), id.clone()).await;
            let run = store.get_run(&id).await?.ok_or("Missing game result.")?;
            let seat = run
                .result
                .as_ref()
                .filter(|r| run.status == "completed" && !r.stats().draw)
                .and_then(|r| r.stats().winner.as_deref())
                .and_then(winner_agent_index)
                .filter(|&s| s < 2)
                .ok_or_else(|| {
                    format!(
                        "Pairing {} stopped because game {number} has no winner.",
                        series.id
                    )
                })?;
            let side = pairing_side(number, seat);
            score[side] += 1;
            if score[side] > best_of / 2 {
                return Ok(());
            }
        }
        Err("Series ended without a winner.".into())
    }
}

pub(super) async fn load_bracket(
    state: &AppState,
    id: &str,
) -> Result<(Bracket, ArenaMode), AppError> {
    let active = state.active_brackets.lock().await.contains(id);
    for mode in [ArenaMode::Test, ArenaMode::Real] {
        if let Some(mut bracket) = state
            .result_store(mode)
            .get_bracket(id)
            .await
            .map_err(AppError::Internal)?
        {
            if bracket.status == "running" && !active {
                bracket.status = "interrupted".into();
            }
            return Ok((bracket, mode));
        }
    }
    Err(AppError::NotFound("Bracket not found.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_odd_series_and_worst_case_game_budget() {
        assert!(validate_size(2, 0).is_err());
        assert!(validate_size(4, 2).is_err());
        assert!(validate_size(1, 1).is_err());
        assert!(validate_size(1001, 1).is_ok());
        assert!(validate_size(5, 251).is_err());
        assert!(validate_size(4, 333).is_ok());
    }
    #[tokio::test]
    async fn seeded_tournament_clinches_and_reopens_each_nodes_games() {
        use crate::server::{
            route::build_router,
            test::{response_text, test_state},
        };
        use axum::{
            Json, Router,
            body::Body,
            http::{Request, StatusCode},
            routing::post,
        };
        use serde_json::{Value, json};
        use tower::ServiceExt;

        use std::time::Duration;

        async fn choose(Json(body): Json<Value>) -> Json<Value> {
            let model = body["model"].as_str().unwrap();
            let choice = if model == "slow-scissors" {
                tokio::time::sleep(Duration::from_millis(60)).await;
                "scissors"
            } else {
                model
            };
            Json(json!({
                "model": model, "done": true,
                "message": {"role": "assistant", "content": json!({"choice": choice}).to_string()}
            }))
        }

        let mock = Router::new().route("/api/chat", post(choose));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let provider = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let state = test_state();
        state.set_mode(ArenaMode::Real);
        let app = build_router(state.clone(), None);
        let agents: Vec<_> = ["rock", "slow-scissors", "scissors"]
            .iter()
            .map(|model| {
                json!({
                    "model": model, "agent": "Ollama", "temp": 0.0, "api_endpoint": url
                })
            })
            .collect();
        let body = json!({"game_type":"RockPaperScissors", "best_of":3, "agents":agents});
        let response = app
            .clone()
            .oneshot(
                Request::post("/api/bracket")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let job: Value = serde_json::from_str(&response_text(response).await).unwrap();
        let id = job["bracket_id"].as_str().unwrap().to_owned();

        tokio::time::timeout(Duration::from_secs(15), async {
            while state.active_brackets.lock().await.contains(&id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let bracket = state.store.get_bracket(&id).await.unwrap().unwrap();
        assert_eq!(bracket.status, "completed", "{:?}", bracket.error);
        // The same drawn matchup still records a draw through the normal session path.
        let pair = serde_json::from_value(json!(&agents[1..])).unwrap();
        let normal_id =
            crate::server::sessions::create_game_session(&state, "RockPaperScissors".into(), pair)
                .await
                .unwrap();
        run_session(state.clone(), normal_id.clone()).await;
        let normal = state
            .store
            .get_run(&normal_id)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();
        assert!(normal.stats().draw);
        assert!(normal.stats().winner.is_none());
        provider.abort();

        let final_series = &bracket.rounds[1][0];
        assert_eq!(final_series.players, [Some(0), Some(2)]);
        assert_eq!(final_series.score, [2, 0]);
        assert_eq!(final_series.winner, Some(0));
        assert_eq!(final_series.games.len(), 2);
        assert_eq!(bracket.rounds[0][1].games.len(), 2);
        assert!(bracket.rounds[0][0].games.is_empty());
        state.games.lock().await.clear();
        let page = |path: String| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(Request::get(path).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                response_text(response).await
            }
        };
        let overview = page(format!("/bracket/{id}")).await;
        assert!(overview.contains("Champion · #1 rock"));
        for series in bracket.rounds.iter().flatten() {
            let path = format!("/bracket/{id}/nodes/{}", series.id);
            assert!(overview.contains(&format!("href=\"{path}\"")));
            let node = page(path).await;
            for game in &series.games {
                assert!(node.contains(&format!("href=\"/games/{}\"", game.id)));
                assert!(node.contains(&format!("href=\"/games/{}/replay\"", game.id)));
            }
        }
        for game in &bracket.rounds[0][1].games {
            assert_eq!(game.winner, Some(1));
            let match_page = page(format!("/games/{}", game.id)).await;
            assert!(match_page.contains("Winner: scissors (time tiebreak"));
        }
        let match_page = page(format!("/games/{}", final_series.games[0].id)).await;
        assert!(match_page.contains(&format!("href=\"/bracket/{id}\"")));
        assert!(page("/bracket/activity".into()).await.contains(&id));
        assert!(
            page("/bracket/results?game=RockPaperScissors".into())
                .await
                .contains(&id)
        );
    }

    #[tokio::test]
    async fn setup_enables_all_six_games() {
        use crate::server::{
            route::build_router,
            test::{response_text, test_state},
        };
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let app = build_router(test_state(), None);
        let setup = app
            .clone()
            .oneshot(Request::get("/bracket").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(setup.status(), StatusCode::OK);
        let html = response_text(setup).await;
        assert!(html.contains("name=\"best_of\" type=\"number\" min=\"1\" step=\"2\""));
        for game in [
            "TicTacToe",
            "ConnectFour",
            "RockPaperScissors",
            "Chess",
            "Checkers",
            "Battleship",
        ] {
            assert!(html.contains(&format!("name=\"game_type\" value=\"{game}\"")));
            assert!(!html.contains(&format!("value=\"{game}\" disabled")));
        }
        assert!(html.contains("class=\"launch\" type=\"submit\">"));
    }
}
