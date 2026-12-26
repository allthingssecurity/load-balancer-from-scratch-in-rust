//! Reads the settings: one line, one thing.
use crate::team::{Card, Team, Way};
use std::sync::Arc;

pub struct Settings {
    pub host: [u8; 4],
    pub door: u16,
    pub desks: usize,
    pub teams: Vec<Arc<Team>>,
}

impl Settings {
    pub fn new(teams: Vec<Arc<Team>>) -> Settings {
        Settings {
            host: [127, 0, 0, 1],
            door: 0,
            desks: 2,
            teams,
        }
    }

    pub fn team(&self) -> &Arc<Team> {
        &self.teams[0]
    }

    pub fn read(text: &str) -> Result<Settings, String> {
        let mut s = Settings::new(vec![]);
        let mut teams: Vec<(String, Way, Vec<Arc<Card>>)> = vec![];
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap();
            let words: Vec<&str> = line.split_whitespace().collect();
            let wrong =
                || format!("line {}: I don't understand: {line}", n + 1);
            match words[..] {
                [] => {}
                ["door", port] => s.door = port.parse().map_err(|_| wrong())?,
                ["open", "to", "all"] => s.host = [0, 0, 0, 0],
                ["desks", n] => {
                    s.desks = n.parse().map_err(|_| wrong())?;
                }
                ["team", name, way] => {
                    let way = match way {
                        "turns" => Way::Turns,
                        "least" => Way::Least,
                        "two" => Way::Two,
                        "chance" => Way::Chance,
                        _ => return Err(wrong()),
                    };
                    teams.push((name.to_string(), way, vec![]));
                }
                ["doctor", addr, ref more @ ..] => {
                    let addr = addr.parse().map_err(|_| wrong())?;
                    let mut weight = 1;
                    if let ["weight", w] = more {
                        weight = w.parse().map_err(|_| wrong())?;
                    } else if !more.is_empty() {
                        return Err(wrong());
                    }
                    let card = Card::new(addr, weight);
                    let team = teams.last_mut().ok_or_else(wrong)?;
                    team.2.push(Arc::new(card));
                }
                _ => return Err(wrong()),
            }
        }
        let team = |(name, way, cards): (String, Way, _)| {
            Arc::new(Team::new(&name, way, cards))
        };
        s.teams = teams.into_iter().map(team).collect();
        if s.teams.is_empty() || s.teams.iter().any(|t| t.cards.is_empty()) {
            return Err("there must be a team with a doctor in it".into());
        }
        Ok(s)
    }
}
