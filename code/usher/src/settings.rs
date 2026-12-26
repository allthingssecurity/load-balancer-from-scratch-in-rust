//! Reads the settings: one line, one thing.
use crate::team::{Card, Team, Way};
use std::sync::Arc;

pub struct Settings {
    pub host: [u8; 4],
    pub door: u16,
    pub desks: usize,
    pub teams: Vec<Arc<Team>>,
    /// Only for trying out what happens without any care.
    pub careless: bool,
}

impl Settings {
    pub fn new(teams: Vec<Arc<Team>>) -> Settings {
        let careless = false;
        Settings {
            host: [127, 0, 0, 1],
            door: 0,
            desks: 2,
            teams,
            careless,
        }
    }

    pub fn team(&self) -> &Arc<Team> {
        &self.teams[0]
    }

    pub fn read(text: &str) -> Result<Settings, String> {
        let mut s = Settings::new(vec![]);
        let mut teams: Vec<(String, Way, Vec<Arc<Card>>)> = vec![];
        let mut gentle = 0.0;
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
                        "same" => Way::Same,
                        _ => return Err(wrong()),
                    };
                    teams.push((name.to_string(), way, vec![]));
                }
                ["doctor", addr, ref more @ ..] => {
                    let addr = addr.parse().map_err(|_| wrong())?;
                    let mut card = Card::new(addr, 1);
                    let mut more = more.iter();
                    while let Some(word) = more.next() {
                        let mut number = || more.next()?.parse::<usize>().ok();
                        match *word {
                            "weight" => {
                                card.weight = number().ok_or_else(wrong)?;
                            }
                            "resting" => card.resting = true,
                            _ => return Err(wrong()),
                        }
                    }
                    let team = teams.last_mut().ok_or_else(wrong)?;
                    team.2.push(Arc::new(card));
                }
                ["gentle", secs] => {
                    gentle = secs.parse().map_err(|_| wrong())?
                }
                _ => return Err(wrong()),
            }
        }
        let team = |(name, way, cards): (String, Way, _)| {
            let mut team = Team::new(&name, way, cards);
            team.gentle = gentle;
            Arc::new(team)
        };
        s.teams = teams.into_iter().map(team).collect();
        if s.teams.is_empty() || s.teams.iter().any(|t| t.cards.is_empty()) {
            return Err("there must be a team with a doctor in it".into());
        }
        Ok(s)
    }
}
