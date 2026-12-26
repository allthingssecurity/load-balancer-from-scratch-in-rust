//! Reads the settings: one line, one thing.
use crate::limit::Buckets;
use crate::out::Calls;
use crate::team::{Card, Team, Way};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

pub struct Settings {
    pub host: [u8; 4],
    pub door: u16,
    pub desks: usize,
    pub teams: Vec<Arc<Team>>,
    /// Only for trying out what happens without any care.
    pub careless: bool,
    pub layer: Layer,
    pub rules: Vec<Rule>,
    /// Layer 4: tell the doctor in a line of its own who is calling.
    pub announce: bool,
    /// Layer 7: the name of the cookie that leads back to the same doctor.
    pub cookie: Option<String>,
    /// Layer 7: the certificates and keys, if the lines are to be sealed.
    pub seal: Option<Arc<rustls::ServerConfig>>,
    pub allow: Vec<Allow>,
    /// At most so many lines to the outside for one caller. 0: no limit.
    pub each: usize,
    pub calls: Arc<Calls>,
    /// How long we wait: for an answer to our call, for the head of a
    /// letter, for anything at all, and for a doctor who is free.
    pub dial: Duration,
    pub head: Duration,
    pub idle: Duration,
    pub queue: Duration,
    /// Letters a second for one caller, and how many may come at once.
    pub rate: Option<(f64, f64)>,
    pub log: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Layer {
    Four,
    Seven,
    Out,
}

/// `send HOST/PATH to TEAM`: which letters go to which team.
pub struct Rule {
    pub host: String,
    pub path: String,
    pub team: usize,
}

/// `allow WHO NAME`: who may call whom outside.
pub struct Allow {
    pub who: String,
    pub name: String,
}

impl Settings {
    pub fn new(teams: Vec<Arc<Team>>) -> Settings {
        Settings {
            host: [127, 0, 0, 1],
            door: 0,
            desks: 2,
            teams,
            careless: false,
            layer: Layer::Four,
            rules: vec![],
            announce: false,
            cookie: None,
            seal: None,
            allow: vec![],
            each: 0,
            calls: Arc::default(),
            dial: Duration::from_secs(2),
            head: Duration::from_secs(10),
            idle: Duration::from_secs(60),
            queue: Duration::from_secs(2),
            rate: None,
            log: None,
        }
    }

    pub fn team(&self) -> &Arc<Team> {
        &self.teams[0]
    }

    /// `old`: whoever is in there already keeps the same card.
    pub fn read(text: &str, old: &[Arc<Team>]) -> Result<Settings, String> {
        let known: Vec<&Arc<Card>> =
            old.iter().flat_map(|t| &t.cards).collect();
        let mut s = Settings::new(vec![]);
        let mut teams: Vec<(String, Way, Vec<Arc<Card>>)> = vec![];
        let mut sends = vec![];
        let mut seals = vec![];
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
                            "most" => card.most = number().ok_or_else(wrong)?,
                            "resting" => card.resting = true,
                            _ => return Err(wrong()),
                        }
                    }
                    if let Some(old) = known.iter().find(|c| c.addr == addr) {
                        card = card.go_on(old);
                    }
                    let team = teams.last_mut().ok_or_else(wrong)?;
                    team.2.push(Arc::new(card));
                }
                ["gentle", secs] => {
                    gentle = secs.parse().map_err(|_| wrong())?
                }
                ["layer", "four"] => s.layer = Layer::Four,
                ["layer", "seven"] => s.layer = Layer::Seven,
                ["announce"] => s.announce = true,
                ["cookie", name] => s.cookie = Some(name.to_string()),
                ["send", what, "to", team] => {
                    let slash = what.find('/').ok_or_else(wrong)?;
                    let (host, path) = what.split_at(slash);
                    sends.push((host.to_string(), path.to_string(), team, n));
                }
                ["seal", name, folder] => seals.push((name, folder)),
                ["layer", "out"] => s.layer = Layer::Out,
                ["allow", who, name] => {
                    let (who, name) = (who.to_string(), name.to_lowercase());
                    s.allow.push(Allow { who, name });
                }
                ["each", most] => s.each = most.parse().map_err(|_| wrong())?,
                ["wait", what, time] => {
                    let secs = time.parse().map_err(|_| wrong())?;
                    let time = Duration::try_from_secs_f64(secs)
                        .map_err(|_| wrong())?;
                    match what {
                        "dial" => s.dial = time,
                        "head" => s.head = time,
                        "idle" => s.idle = time,
                        "queue" => s.queue = time,
                        _ => return Err(wrong()),
                    }
                }
                ["rate", a_second, "burst", burst] => {
                    let a_second = a_second.parse().map_err(|_| wrong())?;
                    let burst = burst.parse().map_err(|_| wrong())?;
                    s.rate = Some((a_second, burst));
                }
                ["log", file] => s.log = Some(file.to_string()),
                _ => return Err(wrong()),
            }
        }
        let team = |(name, way, cards): (String, Way, _)| {
            let mut team = Team::new(&name, way, cards);
            team.gentle = gentle;
            Arc::new(team)
        };
        s.teams = teams.into_iter().map(team).collect();
        let empty = s.teams.is_empty() && s.layer != Layer::Out;
        if empty || s.teams.iter().any(|t| t.cards.is_empty()) {
            return Err("there must be a team with a doctor in it".into());
        }
        for (host, path, team, n) in sends {
            let team = s.teams.iter().position(|t| t.name == team);
            let none = || format!("line {}: there is no such team", n + 1);
            s.rules.push(Rule {
                host,
                path,
                team: team.ok_or_else(none)?,
            });
        }
        if !seals.is_empty() {
            s.seal = Some(crate::seal::open(&seals)?);
        }
        Ok(s)
    }
}

/// Where the settings hang. They can be changed while we work: whoever
/// comes looks at the new ones, and whoever is here stays with the old.
pub struct Board {
    now: Mutex<Arc<Settings>>,
    pub buckets: Buckets,
}

impl Board {
    pub fn new(s: Settings) -> Board {
        Board {
            now: Mutex::new(Arc::new(s)),
            buckets: Buckets::default(),
        }
    }

    pub fn now(&self) -> Arc<Settings> {
        self.now.lock().unwrap().clone()
    }

    pub fn change(&self, text: &str) -> Result<(), String> {
        let old = self.now();
        let mut new = Settings::read(text, &old.teams)?;
        new.calls = old.calls.clone();
        *self.now.lock().unwrap() = Arc::new(new);
        Ok(())
    }
}

/// Set when somebody sends us the signal HUP: "look at the settings again".
static LOOK: AtomicBool = AtomicBool::new(false);

extern "C" fn heard(_: libc::c_int) {
    LOOK.store(true, Relaxed);
}

/// Waits for the signal, for ever, and then reads the file again.
pub fn look_again(file: &str, board: &Board) {
    let heard = heard as extern "C" fn(libc::c_int);
    // Safety: all that `heard` does is to set one flag.
    unsafe { libc::signal(libc::SIGHUP, heard as libc::sighandler_t) };
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if LOOK.swap(false, Relaxed) {
            let text = std::fs::read_to_string(file);
            let text = text.map_err(|e| e.to_string());
            match text.and_then(|t| board.change(&t)) {
                Ok(()) => println!("new settings"),
                Err(e) => println!("the old settings stay: {e}"),
            }
        }
    }
}
