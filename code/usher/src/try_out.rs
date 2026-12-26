//! Everything that we try out: scenes with doctors, desks and visitors in
//! one program, so that nobody needs five windows.
use crate::desk;
use crate::desk::{Work, serve};
use crate::doctor::Doctor;
use crate::line::Line;
use crate::pass;
use crate::poll::{Event, Poller};
use crate::slots::Slots;
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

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

/// A doctor with one thread for everybody: whatever comes goes back.
struct Echo<'a> {
    p: &'a Poller,
    lines: Slots<Line>,
}

impl Work for Echo<'_> {
    fn come(&mut self, visitor: TcpStream, _: SocketAddr) -> Result<()> {
        let n = self.lines.put(Line::new(visitor));
        self.p.watch(&self.lines.get(n).unwrap().sock, n)
    }

    fn hear(&mut self, e: Event) -> bool {
        let Some(line) = self.lines.get(e.token) else {
            return false;
        };
        line.can_read |= e.read;
        line.can_write |= e.write;
        let mut turn = || -> Result<bool> {
            let come = line.fill()?;
            let bytes = line.input.rest().to_vec();
            line.input.take(bytes.len());
            line.output.put(&bytes);
            Ok(come | line.flush()?)
        };
        while let Ok(true) = turn() {}
        if line.ended && line.output.is_empty() {
            self.lines.take(e.token);
        }
        false
    }
}

pub fn echo() -> Result<SocketAddr> {
    let door = TcpListener::bind("127.0.0.1:0")?;
    door.set_nonblocking(true)?;
    let addr = door.local_addr()?;
    thread::spawn(move || {
        let p = Poller::new().unwrap();
        let _ = serve(
            &door,
            &p,
            Echo {
                p: &p,
                lines: Slots::new(),
            },
        );
    });
    Ok(addr)
}

/// Asks the system for as many open lines as it allows.
pub fn many_lines() {
    let mut l = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // Safety: `l` is ours and lives until both calls are over.
    unsafe {
        libc::getrlimit(libc::RLIMIT_NOFILE, &mut l);
        l.rlim_cur = l.rlim_max.min(100_000);
        libc::setrlimit(libc::RLIMIT_NOFILE, &l);
    }
}

/// How many threads does this program have?
fn threads() -> usize {
    let me = std::process::id().to_string();
    let args: &[&str] = if cfg!(target_os = "macos") {
        &["-M", "-p", &me]
    } else {
        &["-L", "-p", &me]
    };
    let out = std::process::Command::new("ps").args(args).output();
    let out = out.expect("ps should tell us");
    String::from_utf8_lossy(&out.stdout).lines().count() - 1
}

/// Chapter 3: `n` visitors who all stay, and then all say something.
pub fn crowd(n: usize, first: bool) -> Result<()> {
    let doctor = echo()?;
    let before = threads();
    let desk = match first {
        true => first_desk(doctor)?,
        false => desk::open(0, doctor, 2)?,
    };
    let mut lines = vec![];
    for _ in 0..n {
        lines.push(TcpStream::connect(desk)?);
    }
    let start = Instant::now();
    for line in &mut lines {
        line.write_all(b"hello\n")?;
    }
    let mut answers = 0;
    for line in &mut lines {
        line.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut answer = [0; 6];
        answers += line.read_exact(&mut answer).is_ok() as usize;
    }
    let time = start.elapsed().as_millis();
    println!("{n} visitors are here, and all of them say hello");
    println!("answers: {answers}, after {time} thousandths of a second");
    println!("threads at the desk: {}", threads() - before);
    Ok(())
}

/// Chapter 3: a visitor asks for a lot and then doesn't read.
pub fn slow() -> Result<()> {
    let door = TcpListener::bind("127.0.0.1:0")?;
    let doctor = door.local_addr()?;
    let gone = Arc::new(AtomicUsize::new(0));
    let count = gone.clone();
    thread::spawn(move || -> Result<()> {
        let (mut line, _) = door.accept()?;
        for _ in 0..2_000 {
            count.fetch_add(line.write(&[b'x'; 100_000])?, Relaxed);
        }
        Ok(())
    });
    let desk = desk::open(0, doctor, 1)?;
    let mut line = TcpStream::connect(desk)?;
    let mut last = usize::MAX;
    while last != gone.load(Relaxed) {
        last = gone.load(Relaxed);
        thread::sleep(Duration::from_millis(500));
    }
    println!("the doctor wants to send 200000000 bytes");
    println!(
        "nobody reads: {:.1} million of them have gone",
        last as f64 / 1e6
    );
    let mut part = vec![0; 100_000];
    let mut got = 0;
    while got < 200_000_000 {
        got += line.read(&mut part)?;
    }
    println!("now the visitor reads: {got} bytes have come");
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

    #[test]
    fn the_loop_passes_everything_on() {
        let doctor = Doctor::start(0, "a", 0).unwrap();
        let desk = desk::open(0, doctor.addr, 2).unwrap();
        assert_eq!(visit(desk, &["one", "two"]).unwrap(), ["a: one", "a: two"]);
        assert_eq!(large(desk, 30_000_000).unwrap(), 30_000_000);
    }
}
