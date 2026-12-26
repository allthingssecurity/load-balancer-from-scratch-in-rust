//! Everything that we try out: scenes with doctors, desks and visitors in
//! one program, so that nobody needs five windows.
use crate::doctor::Doctor;
use crate::pass;
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::thread;

/// Says each word in a line of its own and collects the answers.
pub fn visit(to: SocketAddr, words: &[&str]) -> Result<Vec<String>> {
    let mut line = TcpStream::connect(to)?;
    line.set_nodelay(true)?;
    let mut from = BufReader::new(line.try_clone()?);
    let mut answers = vec![];
    for word in words {
        writeln!(line, "{word}")?;
        let mut answer = String::new();
        if from.read_line(&mut answer)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        answers.push(answer.trim_end().to_string());
    }
    Ok(answers)
}

/// Starts the first desk, the one with threads.
fn first_desk(doctor: SocketAddr) -> Result<SocketAddr> {
    let door = TcpListener::bind("127.0.0.1:0")?;
    let addr = door.local_addr()?;
    thread::spawn(move || pass::run(door, doctor));
    Ok(addr)
}

/// Asks for something large, says at once "that was all from me", and
/// counts what comes.
fn large(to: SocketAddr, size: usize) -> Result<usize> {
    let mut line = TcpStream::connect(to)?;
    writeln!(line, "send {size}")?;
    line.shutdown(Shutdown::Write)?;
    let mut all = vec![];
    line.read_to_end(&mut all)
}

/// Chapter 2: does the first desk pass on everything?
pub fn try_pass() -> Result<()> {
    let doctor = Doctor::start(0, "a", 0)?;
    let desk = first_desk(doctor.addr)?;
    for answer in visit(desk, &["good morning", "it hurts here"])? {
        println!("{answer}");
    }
    println!("asked for 5000000 bytes, got {}", large(desk, 5_000_000)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_desk_passes_everything_on() {
        let doctor = Doctor::start(0, "a", 0).unwrap();
        let desk = first_desk(doctor.addr).unwrap();
        assert_eq!(visit(desk, &["one", "two"]).unwrap(), ["a: one", "a: two"]);
        assert_eq!(large(desk, 3_000_000).unwrap(), 3_000_000);
    }
}
