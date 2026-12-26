//! A small server to stand behind our desk. It answers each line it gets.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub struct Doctor {
    pub addr: SocketAddr,
    name: String,
    millis: u64,
    /// How many questions there have been.
    pub seen: AtomicUsize,
    gone: AtomicBool,
    /// The lines that are open now, so that we can drop them all at once.
    open: Mutex<HashMap<usize, TcpStream>>,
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
            gone: false.into(),
            open: Mutex::default(),
        });
        let me = doctor.clone();
        thread::spawn(move || {
            for (n, visitor) in door.incoming().flatten().enumerate() {
                if me.gone.load(Relaxed) {
                    return; // and the door closes behind us
                }
                let _ = visitor.set_nodelay(true);
                let Ok(copy) = visitor.try_clone() else {
                    continue;
                };
                me.open.lock().unwrap().insert(n, copy);
                let me = me.clone();
                thread::spawn(move || {
                    let _ = me.serve(visitor);
                    me.open.lock().unwrap().remove(&n);
                });
            }
        });
        Ok(doctor)
    }

    /// Drops everything at once, as if the machine had been switched off.
    pub fn fall_ill(&self) {
        self.gone.store(true, Relaxed);
        // Each knock wakes the thread at the door, until the door is shut.
        while TcpStream::connect(self.addr).is_ok() {
            thread::sleep(Duration::from_millis(1));
        }
        for visitor in self.open.lock().unwrap().values() {
            let _ = visitor.shutdown(Shutdown::Both);
        }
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
