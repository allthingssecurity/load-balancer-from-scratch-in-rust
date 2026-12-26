//! A small server to stand behind our desk. It answers each line it gets.
use std::io::{BufRead, BufReader, Result, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::Duration;

pub struct Doctor {
    pub addr: SocketAddr,
    name: String,
    millis: u64,
    /// How many questions there have been.
    pub seen: AtomicUsize,
}

impl Doctor {
    /// Port 0 means: any port that is free.
    pub fn start(port: u16, name: &str, millis: u64) -> Result<Arc<Doctor>> {
        let door = TcpListener::bind(("127.0.0.1", port))?;
        let doctor = Arc::new(Doctor {
            addr: door.local_addr()?,
            name: name.to_string(),
            millis,
            seen: 0.into(),
        });
        let me = doctor.clone();
        thread::spawn(move || {
            for visitor in door.incoming().flatten() {
                let _ = visitor.set_nodelay(true);
                let me = me.clone();
                thread::spawn(move || me.serve(visitor));
            }
        });
        Ok(doctor)
    }

    fn serve(&self, visitor: TcpStream) -> Result<()> {
        let mut from = BufReader::new(visitor.try_clone()?);
        let mut to = visitor;
        let mut line = String::new();
        while from.read_line(&mut line)? > 0 {
            self.seen.fetch_add(1, Relaxed);
            thread::sleep(Duration::from_millis(self.millis));
            if let Some(n) = line.trim().strip_prefix("send ") {
                // "send 5000000": that many bytes, for trying large things.
                let part = [b'x'; 64 * 1024];
                let mut left: usize = n.parse().unwrap_or(0);
                while left > 0 {
                    let n = left.min(part.len());
                    to.write_all(&part[..n])?;
                    left -= n;
                }
            } else {
                to.write_all(format!("{}: {line}", self.name).as_bytes())?;
            }
            line.clear();
        }
        Ok(())
    }
}
