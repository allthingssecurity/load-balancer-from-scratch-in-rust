//! Knocks at every door once a second.
use crate::settings::Board;
use std::net::TcpStream;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub fn start(board: Arc<Board>) {
    thread::spawn(move || {
        loop {
            let s = board.now();
            if s.careless {
                return;
            }
            for team in &s.teams {
                for card in &team.cards {
                    // Each knock on a thread of its own, so that one who
                    // doesn't answer keeps nobody waiting.
                    let card = card.clone();
                    thread::spawn(move || {
                        let time = Duration::from_millis(500);
                        let knock =
                            TcpStream::connect_timeout(&card.addr, time);
                        card.set_well(knock.is_ok());
                    });
                }
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}
