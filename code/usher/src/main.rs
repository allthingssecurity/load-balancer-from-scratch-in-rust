//! usher: a load balancer in small steps.
mod desk;
mod dice;
mod doctor;
mod four;
mod health;
mod hpack;
mod http;
mod line;
mod out;
mod pass;
mod poll;
mod queue;
mod seal;
mod settings;
mod seven;
mod slots;
mod tables;
mod team;
mod try_out;
mod two;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    try_out::many_lines();
    if let Err(e) = run(&words) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(words: &[&str]) -> std::io::Result<()> {
    let bad = |e: String| std::io::Error::other(e);
    let port = |p: &str| p.parse::<u16>().map_err(|_| bad(format!("{p}?")));
    let addr = |a: &str| {
        let a = if a.contains(':') {
            a.into()
        } else {
            format!("127.0.0.1:{a}")
        };
        a.parse().map_err(|_| bad(format!("{a} is not an address")))
    };
    match words {
        ["queue"] => queue::show(),
        ["doctor", p, name] => stay(doctor::Doctor::start(port(p)?, name, 0)?),
        ["pass", p, to] => {
            let door = std::net::TcpListener::bind(("127.0.0.1", port(p)?))?;
            pass::run(door, addr(to)?);
        }
        ["visit", to, words @ ..] => {
            for answer in try_out::visit(addr(to)?, words)? {
                println!("{answer}");
            }
        }
        ["try-pass"] => try_out::try_pass()?,
        ["crowd", n] => try_out::crowd(port(n)? as usize, false)?,
        ["crowd", n, "threads"] => try_out::crowd(port(n)? as usize, true)?,
        ["slow"] => try_out::slow()?,
        ["run", file] => {
            let text = std::fs::read_to_string(file)?;
            let settings = settings::Settings::read(&text).map_err(bad)?;
            let (addr, settings) = desk::open(settings)?;
            println!("the desk is open at {addr}");
            for team in &settings.teams {
                println!("team {}: {} doctors", team.name, team.cards.len());
            }
            stay(settings);
        }
        ["turns", weights @ ..] => {
            let all: Result<Vec<usize>, _> =
                weights.iter().map(|w| w.parse()).collect();
            try_out::turns(&all.map_err(|e| bad(e.to_string()))?);
        }
        ["choices"] => try_out::choices(),
        ["share", way] => try_out::share(way)?,
        ["ill"] => try_out::ill(false)?,
        ["ill", "careless"] => try_out::ill(true)?,
        ["moved"] => try_out::moved(),
        ["letters"] => try_out::letters()?,
        ["smuggle"] => try_out::smuggle()?,
        ["drawer"] => try_out::drawer()?,
        ["streams"] => try_out::streams()?,
        ["calls"] => try_out::calls()?,
        ["ports"] => try_out::ports()?,
        _ => println!("usher {}", env!("CARGO_PKG_VERSION")),
    }
    Ok(())
}

/// Does nothing until somebody presses Ctrl and C.
fn stay<T>(_: T) {
    loop {
        std::thread::park();
    }
}
