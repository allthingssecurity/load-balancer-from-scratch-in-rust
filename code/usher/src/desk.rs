//! The desk itself: it opens the door, listens to everybody at once and
//! never waits for one of them.
use crate::poll::{Event, Poller};
use crate::settings::Board;
use crate::settings::Settings;
use std::io::{ErrorKind, Result};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const DOOR: usize = usize::MAX;

/// What a desk does with those who come. The loop below does the rest.
pub trait Work {
    fn come(&mut self, visitor: TcpStream, from: SocketAddr) -> Result<()>;
    /// Something happened. True: I'm not finished, call me again soon.
    fn hear(&mut self, e: Event) -> bool;
    /// Called about four times a second, for everything with a clock.
    fn tick(&mut self);
}

pub fn serve(
    door: &TcpListener,
    p: &Poller,
    mut work: impl Work,
) -> Result<()> {
    p.watch_door(door, DOOR)?;
    let (mut events, mut again) = (vec![], vec![]);
    let mut last = std::time::Instant::now();
    loop {
        // If somebody isn't finished yet, we only look and don't wait.
        p.wait(&mut events, if again.is_empty() { 250 } else { 0 })?;
        for token in again.drain(..) {
            events.push(Event {
                token,
                read: false,
                write: false,
            });
        }
        for e in &events {
            if e.token == DOOR {
                welcome(door, &mut work);
            } else if work.hear(*e) {
                again.push(e.token);
            }
        }
        if last.elapsed() > Duration::from_millis(250) {
            last = std::time::Instant::now();
            work.tick();
        }
    }
}

/// Lets in everybody who is at the door, but at most 64 at a time.
fn welcome(door: &TcpListener, work: &mut impl Work) {
    for _ in 0..64 {
        let come = door.accept().and_then(|(visitor, from)| {
            visitor.set_nonblocking(true)?;
            visitor.set_nodelay(true)?;
            work.come(visitor, from)
        });
        match come {
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) if e.raw_os_error() == Some(libc::EMFILE) => {
                eprintln!("no more lines: {e}");
                return thread::sleep(Duration::from_millis(50));
            }
            _ => {}
        }
    }
}

/// Opens the door and puts some desks behind it, one thread each.
pub fn open(settings: Settings) -> Result<(SocketAddr, Arc<Board>)> {
    let addr = SocketAddr::from((settings.host, settings.door));
    let door = TcpListener::bind(addr)?;
    door.set_nonblocking(true)?;
    let (desks, layer) = (settings.desks, settings.layer);
    let board = Arc::new(Board::new(settings));
    crate::health::start(board.clone());
    for n in 0..desks {
        let (door, b) = (door.try_clone()?, board.clone());
        thread::spawn(move || {
            use crate::settings::Layer;
            let end = match layer {
                Layer::Four => crate::four::run(&door, b, n as u64),
                Layer::Seven => crate::seven::run(&door, b, n as u64),
                Layer::Out => crate::out::run(&door, b),
            };
            if let Err(e) = end {
                eprintln!("a desk had to close: {e}");
                std::process::exit(1);
            }
        });
    }
    Ok((door.local_addr()?, board))
}
