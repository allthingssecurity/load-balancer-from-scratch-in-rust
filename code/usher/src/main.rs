//! usher: a load balancer in small steps.
mod dice;
mod queue;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    match words[..] {
        ["queue"] => queue::show(),
        _ => println!("usher {}", env!("CARGO_PKG_VERSION")),
    }
}
