use std::collections::HashMap;

use serde::Serialize;

#[derive(Serialize)]
pub struct Bracket {
    pub id: String,
    pub game_type: String,
    pub best_of: u32,
    pub models: Vec<String>,
    pub status: String,
    pub error: Option<String>,
    pub rounds: Vec<Vec<Series>>,
}

#[derive(Serialize)]
pub struct Series {
    pub id: usize,
    pub players: [Option<usize>; 2],
    pub score: [u32; 2],
    pub winner: Option<usize>,
    pub bye: bool,
    pub games: Vec<SeriesGame>,
}

#[derive(Serialize)]
pub struct SeriesGame {
    pub id: String,
    pub number: u32,
    pub status: String,
    /// Index within the pairing, independent of the alternating game seats.
    pub winner: Option<usize>,
}

pub fn pairing_side(game_number: u32, seat: usize) -> usize {
    seat ^ usize::from(game_number.is_multiple_of(2))
}

impl Bracket {
    /// Seeds follow roster order. Folding the seeds puts the two highest seeds
    /// in opposite halves and awards first-round byes to the highest seeds.
    pub fn build_rounds(&mut self, mut games: HashMap<usize, Vec<SeriesGame>>) {
        let count = self.models.len();
        let size = count.next_power_of_two();
        let mut seeds = vec![0];
        while seeds.len() < size {
            let last = 2 * seeds.len() - 1;
            seeds = seeds.into_iter().flat_map(|s| [s, last - s]).collect();
        }
        let mut players: Vec<_> = seeds
            .into_iter()
            .map(|s| (s < count).then_some(s))
            .collect();
        self.rounds.clear();
        while players.len() >= 2 {
            let first_id = players.len() / 2;
            let mut round = Vec::with_capacity(first_id);
            for (offset, pair) in players.chunks_exact(2).enumerate() {
                let id = first_id + offset;
                let games = games.remove(&id).unwrap_or_default();
                let mut score = [0; 2];
                for game in &games {
                    if let Some(side) = game.winner {
                        score[side] += 1;
                    }
                }
                let bye = self.rounds.is_empty() && pair.contains(&None);
                let winner = if bye {
                    pair[0].or(pair[1])
                } else {
                    score
                        .iter()
                        .position(|&wins| wins > self.best_of / 2)
                        .and_then(|side| pair[side])
                };
                round.push(Series {
                    id,
                    players: [pair[0], pair[1]],
                    score,
                    winner,
                    bye,
                    games,
                });
            }
            players = round.iter().map(|s| s.winner).collect();
            self.rounds.push(round);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_byes_and_alternating_seats_feed_only_series_winners_forward() {
        let mut bracket = Bracket {
            id: "b".into(),
            game_type: "fixture".into(),
            best_of: 3,
            models: vec!["same".into(); 5],
            status: "running".into(),
            error: None,
            rounds: vec![],
        };
        let wins = |seats: &[usize]| {
            seats
                .iter()
                .enumerate()
                .map(|(i, &seat)| {
                    let number = i as u32 + 1;
                    SeriesGame {
                        id: format!("game-{i}"),
                        number,
                        status: "completed".into(),
                        winner: Some(pairing_side(number, seat)),
                    }
                })
                .collect()
        };
        bracket.build_rounds(HashMap::from([(5, wins(&[1, 0])), (2, wins(&[0, 0, 1]))]));
        assert_eq!(
            bracket.rounds.iter().map(Vec::len).collect::<Vec<_>>(),
            [4, 2, 1]
        );
        assert_eq!(bracket.rounds[0].iter().filter(|s| s.bye).count(), 3);
        assert_eq!(bracket.rounds[0][1].players, [Some(3), Some(4)]);
        assert_eq!(bracket.rounds[1][0].players, [Some(0), Some(4)]);
        assert_eq!(bracket.rounds[1][0].score, [1, 2]);
        assert_eq!(bracket.rounds[2][0].players, [Some(4), None]);
        assert_eq!(bracket.rounds[2][0].winner, None);
    }
}
