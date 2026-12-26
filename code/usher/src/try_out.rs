//! Everything that we try out: scenes with doctors, desks and visitors in
//! one program, so that nobody needs five windows.
use crate::desk;
use crate::desk::{Work, serve};
use crate::dice::Dice;
use crate::doctor::Doctor;
use crate::line::Line;
use crate::pass;
use crate::poll::{Event, Poller};
use crate::settings::Settings;
use crate::slots::Slots;
use crate::team::{Card, Team, Way};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Says each word in a line of its own and collects the answers.
pub fn visit(to: SocketAddr, words: &[&str]) -> Result<Vec<String>> {
    let mut line = TcpStream::connect(to)?;
    line.set_nodelay(true)?;
    line.set_read_timeout(Some(Duration::from_secs(5)))?;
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
        let line = self.lines.get(n).unwrap();
        self.p.watch(line.sock.as_ref().unwrap(), n)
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

    fn tick(&mut self) {}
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
        false => desk::open(alone(doctor))?.0,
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
    let (desk, _) = desk::open(alone(doctor))?;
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

/// Settings for one doctor.
/// Nobody knocks, as that would disturb the scene.
fn alone(doctor: SocketAddr) -> Settings {
    let mut s = team_of(&[doctor], Way::Turns);
    s.careless = true;
    s
}

/// Settings with one team of these doctors.
pub fn team_of(doctors: &[SocketAddr], way: Way) -> Settings {
    let cards = doctors.iter().map(|a| Arc::new(Card::new(*a, 1))).collect();
    Settings::new(vec![Arc::new(Team::new("main", way, cards))])
}

/// Chapter 4: in which order do doctors with these weights get visitors?
pub fn turns(weights: &[usize]) {
    let nowhere = SocketAddr::from(([127, 0, 0, 1], 1));
    let cards = weights.iter().map(|w| Arc::new(Card::new(nowhere, *w)));
    let team = Arc::new(Team::new("paper", Way::Turns, cards.collect()));
    let mut dice = Dice::new(1);
    let mut order = String::new();
    for _ in 0..2 * weights.iter().sum::<usize>() {
        let seat = team.choose(&mut dice, None, 0).unwrap();
        order += &format!("{} ", (b'a' + seat.who as u8) as char);
    }
    println!("{}", order.trim_end());
}

/// Chapter 4: as many visitors as doctors, and nobody ever leaves.
pub fn choices() {
    println!("doctors   one throw   the better of two   the best of all");
    for n in [10, 100, 1_000, 10_000, 100_000] {
        let mut dice = Dice::new(1);
        let mut longest = |throws: usize| {
            let mut queue = vec![0; n];
            for _ in 0..n {
                let all = (0..throws).map(|_| dice.below(n));
                let who = all.min_by_key(|i| queue[*i]).unwrap();
                queue[who] += 1;
            }
            *queue.iter().max().unwrap()
        };
        println!(
            "{n:>7}   {:>9}   {:>17}   {:>15}",
            longest(1),
            longest(2),
            1
        );
    }
}

/// Chapter 4: two quick doctors and a slow one. How do 600 visits spread?
pub fn share(way: &str) -> Result<()> {
    let doctors = [
        Doctor::start(0, "a", 5)?,
        Doctor::start(0, "b", 5)?,
        Doctor::start(0, "c", 50)?,
    ];
    let mut text = format!("team main {way}\n");
    for d in &doctors {
        text += &format!("doctor {}\n", d.addr);
    }
    let settings = Settings::read(&text, &[]).map_err(std::io::Error::other)?;
    let (desk, _) = desk::open(settings)?;
    let start = Instant::now();
    let times = Mutex::new(vec![]);
    thread::scope(|s| {
        for _ in 0..12 {
            s.spawn(|| {
                for _ in 0..50 {
                    let start = Instant::now();
                    visit(desk, &["hello"]).unwrap();
                    times.lock().unwrap().push(start.elapsed().as_millis());
                }
            });
        }
    });
    let mut times = times.into_inner().unwrap();
    times.sort();
    let seen = doctors.each_ref().map(|d| d.seen.load(Relaxed));
    println!("{way}: a {}, b {}, c {}", seen[0], seen[1], seen[2]);
    println!("all 600 done after {} ms", start.elapsed().as_millis());
    let half = times[times.len() / 2];
    let slowest = times[times.len() * 99 / 100];
    println!("half took at most {half} ms, 99 of 100 at most {slowest} ms");
    Ok(())
}

/// Chapter 5: b falls ill in the middle and comes back later.
pub fn ill(careless: bool) -> Result<()> {
    let a = Doctor::start(0, "a", 2)?;
    let b = Doctor::start(0, "b", 2)?;
    let c = Doctor::start(0, "c", 2)?;
    let mut settings = team_of(&[a.addr, b.addr, c.addr], Way::Turns);
    settings.careless = careless;
    let (desk, _) = desk::open(settings)?;
    let count = Mutex::new([const { BTreeMap::<String, u32>::new() }; 3]);
    let start = Instant::now();
    let part = || (start.elapsed().as_secs_f64() / 1.5) as usize;
    thread::scope(|s| {
        for _ in 0..10 {
            s.spawn(|| {
                while part() < 3 {
                    let now = part().min(2);
                    let what = match visit(desk, &["hello"]) {
                        Ok(answers) => answers[0][..1].to_string(),
                        Err(_) => "no answer".to_string(),
                    };
                    *count.lock().unwrap()[now].entry(what).or_default() += 1;
                    thread::sleep(Duration::from_millis(5));
                }
            });
        }
        s.spawn(|| {
            thread::sleep(Duration::from_millis(1500));
            b.fall_ill();
            thread::sleep(Duration::from_millis(1500));
            let _ = Doctor::start(b.addr.port(), "b", 2);
        });
    });
    let when = ["all are well", "b is ill", "b is back"];
    for (when, count) in when.iter().zip(count.into_inner().unwrap()) {
        let parts: Vec<_> =
            count.iter().map(|(who, n)| format!("{who} {n}")).collect();
        println!("{when:<13} {}", parts.join(", "));
    }
    Ok(())
}

/// Chapter 6: ten doctors, and the fourth one leaves. How many of the
/// visitors of the other nine have to go to somebody new?
pub fn moved() {
    use crate::dice::mix;
    use crate::team::table;
    let names: Vec<String> = (1..=10).map(|n| format!("doctor {n}")).collect();
    let mut less = names.clone();
    less.remove(3);
    let (before, after) = (table(&names), table(&less));
    let (mut plain, mut better, mut others) = (0, 0, 0);
    for visitor in 0..100_000u64 {
        let key = mix(visitor);
        let place = |t: &[u16]| t[key as usize % t.len()] as usize;
        if names[key as usize % 10] != names[3] {
            let new = &less[key as usize % 9];
            plain += (new != &names[key as usize % 10]) as u32;
        }
        if place(&before) != 3 {
            others += 1;
            better += (names[place(&before)] != less[place(&after)]) as u32;
        }
    }
    let part = |n: u32| n as f64 * 100.0 / others as f64;
    println!("the remainder:  {:.1} of 100 have to move", part(plain));
    println!("the table:      {:.1} of 100 have to move", part(better));
    let mut each = [0; 10];
    before.iter().for_each(|who| each[*who as usize] += 1);
    let (few, many) = (each.iter().min().unwrap(), each.iter().max().unwrap());
    println!("places for each doctor: between {few} and {many}");
}

/// Sends one letter on a line of its own and reads everything that comes.
/// The letter has to say "Connection: close".
pub fn post(to: SocketAddr, letter: &str) -> Result<String> {
    let mut line = TcpStream::connect(to)?;
    line.set_read_timeout(Some(Duration::from_secs(5)))?;
    line.write_all(letter.as_bytes())?;
    let mut all = String::new();
    line.read_to_string(&mut all)?;
    Ok(all)
}

pub fn letter(path: &str, host: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
}

/// `text` with the letters a, b, c for the addresses of these doctors.
fn settings(text: &str, doctors: &[Arc<Doctor>]) -> Result<Settings> {
    let mut text = text.to_string();
    for (n, d) in doctors.iter().enumerate() {
        let name = format!("doctor {}", (b'a' + n as u8) as char);
        text = text.replace(&name, &format!("doctor {}", d.addr));
    }
    Settings::read(&text, &[]).map_err(std::io::Error::other)
}

fn doctors(names: &str, millis: u64) -> Result<Vec<Arc<Doctor>>> {
    let one = |c: char| Doctor::start(0, &c.to_string(), millis);
    names.chars().map(one).collect()
}

/// Chapter 7: which letter goes to whom?
pub fn letters() -> Result<()> {
    let text = "layer seven
        team main turns
        doctor a
        doctor b
        team shop turns
        doctor c
        send /shop to shop";
    let (desk, _) = desk::open(settings(text, &doctors("abc", 0)?)?)?;
    for path in ["/", "/", "/shop/shoes", "/news"] {
        let answer = post(desk, &letter(path, "clinic.example"))?;
        let inside = answer.split_once("\r\n\r\n").map_or("", |x| x.1);
        println!("{}", inside.trim_end().replace('\n', "\n   "));
    }
    Ok(())
}

/// Chapter 7: letters that two people could read in two ways.
pub fn smuggle() -> Result<()> {
    let text = "layer seven\nteam main turns\ndoctor a";
    let (desk, _) = desk::open(settings(text, &doctors("a", 0)?)?)?;
    let long = "Content-Length: 5\r\n";
    let chunks = "Transfer-Encoding: chunked\r\n";
    let tries = [
        ("one length", long.to_string()),
        ("a length and chunks", format!("{long}{chunks}")),
        ("two lengths", format!("{long}Content-Length: 6\r\n")),
        ("a gap before the colon", "Content-Length : 5\r\n".into()),
        (
            "something like chunks",
            "Transfer-Encoding: xchunked\r\n".into(),
        ),
        ("a length of +5", "Content-Length: +5\r\n".into()),
    ];
    for (what, fields) in tries {
        let text = format!(
            "POST / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
             {fields}\r\nhello"
        );
        let answer = post(desk, &text)?;
        println!("{what:<24} {}", answer.lines().next().unwrap_or("nothing"));
    }
    Ok(())
}

/// Chapter 7: how many lines to the doctors do 1,000 letters need?
pub fn drawer() -> Result<()> {
    for layer in ["four", "seven"] {
        let doctors = doctors("ab", 1)?;
        let text =
            format!("layer {layer}\nteam main turns\ndoctor a\ndoctor b");
        let mut settings = settings(&text, &doctors)?;
        settings.careless = true; // no knocking, it would be counted
        let (desk, _) = desk::open(settings)?;
        thread::scope(|s| {
            for _ in 0..10 {
                s.spawn(|| {
                    for _ in 0..100 {
                        post(desk, &letter("/", "x")).unwrap();
                    }
                });
            }
        });
        let sum = |f: fn(&Doctor) -> usize| -> usize {
            doctors.iter().map(|d| f(d)).sum()
        };
        let letters = sum(|d| d.seen.load(Relaxed));
        let lines = sum(|d| d.lines.load(Relaxed));
        println!("layer {layer}: {letters} letters, {lines} lines to doctors");
    }
    Ok(())
}

/// A visitor who speaks HTTP/2: asks for all paths at once, and gives back
/// the number of bytes that came for each.
pub fn ask_two(to: SocketAddr, paths: &[String]) -> Result<Vec<usize>> {
    use crate::hpack::pack;
    use crate::line::Tray;
    use crate::two::{DATA, END, HEAD, HEAD_DONE, RESET, WINDOW, frame};
    let mut line = TcpStream::connect(to)?;
    line.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut out = Tray::default();
    out.put(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    frame(&mut out, 4, 0, 0, &[]);
    for (n, path) in paths.iter().enumerate() {
        let field = |(n, v): (&str, &str)| (n.to_string(), v.to_string());
        let fields = [
            (":method", "GET"),
            (":scheme", "http"),
            (":authority", "x"),
            (":path", path),
        ];
        let head = pack(&fields.map(field));
        frame(&mut out, HEAD, HEAD_DONE | END, n as u32 * 2 + 1, &head);
    }
    line.write_all(out.rest())?;
    let (mut got, mut open) = (vec![0; paths.len()], paths.len());
    while open > 0 {
        let mut head = [0; 9];
        line.read_exact(&mut head)?;
        let word = |b: &[u8]| u32::from_be_bytes(*b.first_chunk().unwrap());
        let size = word(&[0, head[0], head[1], head[2]]);
        let (kind, flags, id) = (head[3], head[4], word(&head[5..]));
        line.read_exact(&mut vec![0; size as usize])?;
        if kind == RESET {
            return Err(std::io::Error::other("a stream broke off"));
        }
        if kind == DATA && size > 0 {
            got[id as usize / 2] += size as usize;
            let mut room = Tray::default();
            frame(&mut room, WINDOW, 0, 0, &size.to_be_bytes());
            frame(&mut room, WINDOW, 0, id, &size.to_be_bytes());
            line.write_all(room.rest())?;
        }
        if matches!(kind, DATA | HEAD) && flags & END != 0 {
            open -= 1;
        }
    }
    Ok(got)
}

/// Chapter 8: twenty letters on one line, in the old way and in the new.
pub fn streams() -> Result<()> {
    let text = "layer seven\nteam main turns\ndoctor a\ndoctor b";
    let (desk, _) = desk::open(settings(text, &doctors("ab", 100)?)?)?;
    let start = Instant::now();
    let mut all = letter("/", "x");
    all = all.replace("Connection: close\r\n", "").repeat(19) + &all;
    let answers = post(desk, &all)?.matches("200 OK").count();
    let time = start.elapsed().as_millis();
    println!("HTTP/1.1: {answers} answers after {time} ms");
    let start = Instant::now();
    let answers = ask_two(desk, &vec!["/".to_string(); 20])?.len();
    let time = start.elapsed().as_millis();
    println!("HTTP/2:   {answers} answers after {time} ms");
    Ok(())
}

/// Asks the desk for a line to `name`. Back come the line and the answer.
fn call(desk: SocketAddr, name: &str) -> Result<(TcpStream, String)> {
    let mut line = TcpStream::connect(desk)?;
    line.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(line, "CONNECT {name} HTTP/1.1\r\nHost: {name}\r\n\r\n")?;
    let (mut answer, mut byte) = (vec![], [0]);
    while !answer.ends_with(b"\r\n\r\n") && line.read(&mut byte)? > 0 {
        answer.push(byte[0]);
    }
    let answer = String::from_utf8_lossy(&answer);
    Ok((line, answer.lines().next().unwrap_or("nothing").to_string()))
}

/// Chapter 9: who may call whom?
pub fn calls() -> Result<()> {
    let doctor = Doctor::start(0, "a", 0)?;
    let port = doctor.addr.port();
    let text = format!("layer out\neach 2\nallow * localhost:{port}");
    let mut s = settings(&text, &[])?;
    s.careless = true; // here even inside addresses count as outside
    let (desk, _) = desk::open(s)?;
    let (mut line, answer) = call(desk, &format!("localhost:{port}"))?;
    println!("a name on the list:       {answer}");
    writeln!(line, "hello")?;
    let mut said = String::new();
    BufReader::new(line.try_clone()?).read_line(&mut said)?;
    println!("   and through the line:  {}", said.trim_end());
    let (_, answer) = call(desk, "elsewhere.example:443")?;
    println!("a name that isn't:        {answer}");
    let (_, answer) = call(desk, "localhost:22")?;
    println!("the wrong port:           {answer}");
    let (_second, _) = call(desk, &format!("localhost:{port}"))?;
    let (_, answer) = call(desk, &format!("localhost:{port}"))?;
    println!("a third line at once:     {answer}");
    let (desk, _) = desk::open(settings(&text, &[])?)?;
    let (_, answer) = call(desk, &format!("localhost:{port}"))?;
    println!("on the list, but inside:  {answer}");
    Ok(())
}

/// Chapter 9: how many new lines a second can this machine open to one
/// address, if none is used twice?
pub fn ports() -> Result<()> {
    let ask = |name: &str| -> Result<f64> {
        let mut sysctl = std::process::Command::new("sysctl");
        let out = sysctl.args(["-n", name]).output()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        text.parse().map_err(std::io::Error::other)
    };
    let (first, last, rest) = if cfg!(target_os = "macos") {
        let range = "net.inet.ip.portrange";
        let rest = ask("net.inet.tcp.msl")? * 2.0 / 1000.0;
        (
            ask(&format!("{range}.first"))?,
            ask(&format!("{range}.last"))?,
            rest,
        )
    } else {
        let file = "/proc/sys/net/ipv4/ip_local_port_range";
        let text = std::fs::read_to_string(file)?;
        let mut n = text.split_whitespace().map(|n| n.parse().unwrap());
        (n.next().unwrap(), n.next().unwrap(), 60.0)
    };
    let all = last - first + 1.0;
    println!("numbers {first} to {last}: that makes {all}");
    println!("each one rests for {rest} seconds afterwards");
    println!("new lines a second, for ever: {:.0}", all / rest);
    Ok(())
}

/// Chapter 10: twice as many letters as the doctors can manage, from
/// visitors who wait for half a second and then go.
pub fn rush(what: &str) -> Result<()> {
    let one = |name| Doctor::with_hands(0, name, 20, 4);
    let doctors = [one("a")?, one("b")?];
    let text = match what {
        "open" => "layer seven\nteam main least\ndoctor a\ndoctor b",
        _ => {
            "layer seven\nwait queue 0.2\nteam main least
             doctor a most 4\ndoctor b most 4"
        }
    };
    let (desk, _) = desk::open(settings(text, &doctors)?)?;
    let count = Mutex::new(BTreeMap::<&str, usize>::new());
    thread::scope(|s| {
        for _ in 0..1_600 {
            s.spawn(|| {
                let mut line = TcpStream::connect(desk).unwrap();
                let patience = Some(Duration::from_millis(500));
                line.set_read_timeout(patience).unwrap();
                line.write_all(letter("/", "x").as_bytes()).unwrap();
                let mut answer = String::new();
                let what = match line.read_to_string(&mut answer) {
                    Ok(_) if answer.contains("200 OK") => "helped",
                    Ok(_) => "told at once: not today",
                    Err(_) => "gave up and went",
                };
                *count.lock().unwrap().entry(what).or_default() += 1;
            });
            thread::sleep(Duration::from_micros(1_250));
        }
    });
    for (what, n) in count.into_inner().unwrap() {
        println!("{n:>5} {what}");
    }
    let treated: usize = doctors.iter().map(|d| d.seen.load(Relaxed)).sum();
    println!("{treated:>5} letters have reached the doctors");
    Ok(())
}

/// Chapter 10: new settings while everybody is working.
pub fn change() -> Result<()> {
    let doctors = doctors("abc", 1)?;
    let list = |all: &[usize]| {
        let line = |n: &usize| format!("doctor {}\n", doctors[*n].addr);
        let all: String = all.iter().map(line).collect();
        format!("layer seven\nteam main turns\n{all}")
    };
    let first = Settings::read(&list(&[0, 1]), &[]);
    let (desk, board) = desk::open(first.map_err(std::io::Error::other)?)?;
    // One visitor reads something large, slowly, during the whole time.
    let mut large = TcpStream::connect(desk)?;
    large.write_all(letter("/send/20000000", "x").as_bytes())?;
    let mut got = large.read(&mut [0; 100])?;
    let failed = AtomicUsize::new(0);
    let round = |name: &str| {
        let before = doctors.iter().map(|d| d.seen.load(Relaxed));
        let before: Vec<usize> = before.collect();
        thread::scope(|s| {
            for _ in 0..10 {
                s.spawn(|| {
                    for _ in 0..60 {
                        thread::sleep(Duration::from_millis(8));
                        let answer = post(desk, &letter("/", "x"));
                        let good = answer.is_ok_and(|a| a.contains("200 OK"));
                        failed.fetch_add(!good as usize, Relaxed);
                    }
                });
            }
            if name == "a and c" {
                board.change(&list(&[0, 2])).unwrap();
            }
        });
        let now = doctors.iter().zip(before);
        let new: Vec<usize> =
            now.map(|(d, b)| d.seen.load(Relaxed) - b).collect();
        println!("{name:<9} a {}, b {}, c {}", new[0], new[1], new[2]);
    };
    round("a and b");
    round("a and c");
    thread::sleep(Duration::from_millis(600));
    round("and then");
    println!("letters without an answer: {}", failed.load(Relaxed));
    got += large.read_to_end(&mut vec![])?;
    println!("the large one is complete: {}", got > 20_000_000);
    match board.change("team main turns\ndoctor nobody") {
        Ok(()) => println!("that should not have worked"),
        Err(e) => println!("a mistake in the file: {e}"),
    }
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
        let team = team_of(&[doctor.addr], Way::Turns);
        let desk = desk::open(team).unwrap().0;
        assert_eq!(visit(desk, &["one", "two"]).unwrap(), ["a: one", "a: two"]);
        assert_eq!(large(desk, 30_000_000).unwrap(), 30_000_000);
    }

    #[test]
    fn weights_are_kept_and_spread() {
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 1));
        let cards = [3, 1, 1].map(|w| Arc::new(Card::new(nowhere, w)));
        let team = Arc::new(Team::new("t", Way::Turns, cards.to_vec()));
        for _ in 0..50 {
            team.choose(&mut Dice::new(1), None, 0).unwrap();
        }
        let seen = cards.map(|c| c.seen.load(Relaxed));
        assert_eq!(seen, [30, 10, 10]);
    }

    #[test]
    fn whoever_leaves_is_no_longer_counted() {
        let doctor = Doctor::start(0, "a", 0).unwrap();
        let settings = team_of(&[doctor.addr], Way::Least);
        let card = settings.teams[0].cards[0].clone();
        let (desk, _) = desk::open(settings).unwrap();
        for _ in 0..20 {
            visit(desk, &["hello"]).unwrap();
        }
        thread::sleep(Duration::from_millis(100));
        assert_eq!(card.seen.load(Relaxed), 20);
        assert_eq!(card.busy.load(Relaxed), 0);
    }

    #[test]
    fn nobody_notices_when_one_is_missing() {
        let a = Doctor::start(0, "a", 0).unwrap();
        let b = Doctor::start(0, "b", 0).unwrap();
        b.fall_ill();
        let settings = team_of(&[a.addr, b.addr], Way::Turns);
        let (desk, _) = desk::open(settings).unwrap();
        for _ in 0..20 {
            assert_eq!(visit(desk, &["hello"]).unwrap(), ["a: hello"]);
        }
        let _b = Doctor::start(b.addr.port(), "b", 0).unwrap();
        thread::sleep(Duration::from_millis(2500));
        let answers = (0..4).map(|_| visit(desk, &["hello"]).unwrap());
        assert_eq!(answers.filter(|a| a[0].starts_with('b')).count(), 2);
    }

    #[test]
    fn whoever_is_resting_gets_nobody_new() {
        let a = Doctor::start(0, "a", 0).unwrap();
        let b = Doctor::start(0, "b", 0).unwrap();
        let (a, b) = (a.addr, b.addr);
        let text = format!("team t least\ndoctor {a}\ndoctor {b} resting\n");
        let settings = Settings::read(&text, &[]).unwrap();
        let (desk, _) = desk::open(settings).unwrap();
        for _ in 0..10 {
            assert_eq!(visit(desk, &["hello"]).unwrap(), ["a: hello"]);
        }
    }

    #[test]
    fn the_same_visitor_comes_to_the_same_doctor() {
        let doctors: Vec<_> = ["a", "b", "c"]
            .map(|name| Doctor::start(0, name, 0).unwrap())
            .into();
        let all: Vec<_> = doctors.iter().map(|d| d.addr).collect();
        let (desk, _) = desk::open(team_of(&all, Way::Same)).unwrap();
        let first = visit(desk, &["hello"]).unwrap();
        for _ in 0..10 {
            assert_eq!(visit(desk, &["hello"]).unwrap(), first);
        }
        let who = (first[0].as_bytes()[0] - b'a') as usize;
        doctors[who].fall_ill();
        let second = visit(desk, &["hello"]).unwrap();
        assert_ne!(second, first);
        assert_eq!(visit(desk, &["hello"]).unwrap(), second);
    }

    fn seven(more: &str, all: &[Arc<Doctor>]) -> SocketAddr {
        let text = format!("layer seven\n{more}\nteam main turns\n");
        let names = ["doctor a\n", "doctor b\n", "doctor c\n"];
        let text = text + &names[..all.len()].concat();
        desk::open(settings(&text, all).unwrap()).unwrap().0
    }

    #[test]
    fn letters_and_large_things_pass() {
        let desk = seven("", &doctors("ab", 0).unwrap());
        let answer = post(desk, &letter("/send/3000000", "x")).unwrap();
        assert!(answer.len() > 3_000_000);
        // A body in chunks, and a second letter right behind it.
        let first = "POST /one HTTP/1.1\r\nHost: x\r\n\
            Transfer-Encoding: chunked\r\n\r\n\
            3;note\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        let answer = post(desk, &format!("{first}{}", letter("/two", "x")));
        let answer = answer.unwrap();
        assert!(answer.contains("and 5 bytes"), "{answer}");
        assert!(answer.contains("GET /two"), "{answer}");
    }

    #[test]
    fn what_could_be_read_in_two_ways_is_refused() {
        let desk = seven("", &doctors("a", 0).unwrap());
        for fields in [
            "Content-Length: 5\r\nTransfer-Encoding: chunked\r\n",
            "Content-Length: 5\r\nContent-Length: 6\r\n",
            "Content-Length: 5\r\nContent-Length: 5\r\n",
            "Content-Length : 5\r\n",
            "Transfer-Encoding: xchunked\r\n",
            "Content-Length: +5\r\n",
            "Host: y\r\n",
        ] {
            let text = format!("POST / HTTP/1.1\r\nHost: x\r\n{fields}\r\n");
            let answer = post(desk, &text).unwrap();
            assert!(answer.starts_with("HTTP/1.1 400"), "{fields} {answer}");
        }
        // Nobody can talk us into leaving out the length.
        let text = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\
            Connection: close, content-length\r\n\r\nhello";
        let answer = post(desk, text).unwrap();
        assert!(answer.contains("and 5 bytes"), "{answer}");
    }

    #[test]
    fn a_letter_is_sent_twice_only_if_that_is_safe() {
        // This one takes every letter and never answers.
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let bad = door.local_addr().unwrap();
        thread::spawn(move || {
            for mut line in door.incoming().flatten() {
                thread::spawn(move || line.read(&mut [0; 100]));
            }
        });
        let good = Doctor::start(0, "b", 0).unwrap();
        let text = format!(
            "layer seven\nteam t turns\ndoctor {bad}\ndoctor {}",
            good.addr
        );
        let desk = desk::open(settings(&text, &[]).unwrap()).unwrap().0;
        let post = |text: &str| post(desk, text).unwrap();
        for _ in 0..6 {
            assert!(post(&letter("/", "x")).contains("200 OK"));
        }
        let order = "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\
            Connection: close\r\n\r\n";
        let answers = (0..6).map(|_| post(order));
        assert!(answers.filter(|a| a.contains("502 Bad")).count() >= 2);
    }

    #[test]
    fn the_cookie_leads_back() {
        let all = doctors("abc", 0).unwrap();
        let text = "layer seven\ncookie place\nteam main same
            doctor a\ndoctor b\ndoctor c";
        let desk = desk::open(settings(text, &all).unwrap()).unwrap().0;
        let who =
            |a: &str| a.split("\r\n\r\n").nth(1).unwrap()[..1].to_string();
        for _ in 0..8 {
            let first = post(desk, &letter("/", "x")).unwrap();
            let note = first.split("Set-Cookie: ").nth(1).unwrap();
            let note = note.split(';').next().unwrap();
            let again = letter("/", &format!("x\r\nCookie: q=1; {note}"));
            for _ in 0..4 {
                let answer = post(desk, &again).unwrap();
                assert_eq!(who(&answer), who(&first));
                assert!(!answer.contains("Set-Cookie"));
            }
        }
    }

    #[test]
    fn many_streams_on_one_line() {
        let desk = seven("", &doctors("abc", 0).unwrap());
        let paths: Vec<String> =
            (0..40).map(|n| format!("/send/{}", n * 50_000)).collect();
        let got = ask_two(desk, &paths).unwrap();
        let right: Vec<usize> = (0..40).map(|n| n * 50_000).collect();
        assert_eq!(got, right);
    }

    #[test]
    fn the_example_from_the_rfc_is_unpacked() {
        // RFC 7541, C.4.1: a request with packed letters.
        let raw = [
            0x82, 0x86, 0x84, 0x41, 0x8c, 0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a,
            0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff,
        ];
        let fields = crate::hpack::Unpack::new().fields(&raw).unwrap();
        let text: Vec<_> =
            fields.iter().map(|(n, v)| format!("{n}={v}")).collect();
        let right = ":method=GET :scheme=http :path=/ \
            :authority=www.example.com";
        assert_eq!(text.join(" "), right);
    }

    #[test]
    fn only_what_is_allowed_gets_out() {
        let doctor = Doctor::start(0, "a", 0).unwrap();
        let port = doctor.addr.port();
        let text = format!(
            "layer out\nallow 127.0.0.1 *.example.com\n\
            allow * localhost:{port}"
        );
        let mut s = settings(&text, &[]).unwrap();
        s.careless = true;
        let desk = desk::open(s).unwrap().0;
        let good = format!("localhost:{port}");
        assert!(call(desk, &good).unwrap().1.contains("200"));
        for bad in ["localhost:1", "example.com:443", "badexample.com:443"] {
            assert!(call(desk, bad).unwrap().1.contains("403"), "{bad}");
        }
        let desk = desk::open(settings(&text, &[]).unwrap()).unwrap().0;
        assert!(call(desk, &good).unwrap().1.contains("403"));
        for inside in ["10.1.2.3", "169.254.169.254", "127.0.0.1", "100.64.0.1"]
        {
            let addr = SocketAddr::new(inside.parse().unwrap(), 443);
            assert!(!crate::out::is_outside(&addr));
        }
    }

    #[test]
    fn whoever_writes_too_slowly_or_too_often_is_stopped() {
        let desk = seven("wait head 0.5", &doctors("a", 0).unwrap());
        let mut line = TcpStream::connect(desk).unwrap();
        line.write_all(b"GET / HT").unwrap();
        line.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        assert_eq!(line.read(&mut [0; 10]).unwrap(), 0);
        let desk = seven("rate 1 burst 3", &doctors("a", 0).unwrap());
        let answers = (0..6).map(|_| post(desk, &letter("/", "x")).unwrap());
        assert_eq!(answers.filter(|a| a.contains("200 OK")).count(), 3);
    }

    #[test]
    fn whoever_waits_is_helped_or_told() {
        let doctor = Doctor::with_hands(0, "a", 100, 1).unwrap();
        let text = "layer seven\nwait queue 0.35\nteam t least
            doctor a most 1";
        let desk = desk::open(settings(text, &[doctor]).unwrap()).unwrap().0;
        let answers = thread::scope(|s| {
            let ask = || post(desk, &letter("/", "x")).unwrap();
            let all: Vec<_> = (0..12).map(|_| s.spawn(ask)).collect();
            let all = all.into_iter().map(|t| t.join().unwrap());
            all.collect::<Vec<_>>()
        });
        let count = |what| answers.iter().filter(|a| a.contains(what)).count();
        assert!(count("200 OK") >= 2 && count("503 Service") >= 2);
        assert_eq!(count("200 OK") + count("503 Service"), 12);
    }

    #[test]
    fn new_settings_disturb_nobody() {
        let all = doctors("ab", 0).unwrap();
        let text = |n: usize| {
            format!("layer seven\nteam t turns\ndoctor {}", all[n].addr)
        };
        let first = Settings::read(&text(0), &[]).unwrap();
        let (desk, board) = desk::open(first).unwrap();
        assert!(post(desk, &letter("/", "x")).unwrap().contains("a: GET"));
        assert!(board.change("team t turns\nnonsense").is_err());
        assert!(post(desk, &letter("/", "x")).unwrap().contains("a: GET"));
        board.change(&text(1)).unwrap();
        thread::sleep(Duration::from_millis(700));
        assert!(post(desk, &letter("/", "x")).unwrap().contains("b: GET"));
    }
}
