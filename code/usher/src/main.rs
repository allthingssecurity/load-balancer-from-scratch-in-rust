//! usher: a load balancer in small steps.
mod desk;
mod dice;
mod doctor;
mod four;
mod line;
mod pass;
mod poll;
mod queue;
mod slots;
mod try_out;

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
