//! The first desk: two threads for each visitor, one for each direction.
use std::io::{Read, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::thread;

pub fn run(door: TcpListener, doctor: SocketAddr) {
    for visitor in door.incoming().flatten() {
        thread::spawn(move || {
            if let Err(e) = pass_on(visitor, doctor) {
                eprintln!("a visit ended early: {e}");
            }
        });
    }
}

/// Carries bytes both ways until both sides have finished.
fn pass_on(visitor: TcpStream, doctor: SocketAddr) -> Result<()> {
    let doctor = TcpStream::connect(doctor)?;
    visitor.set_nodelay(true)?;
    doctor.set_nodelay(true)?;
    let (visitor2, doctor2) = (visitor.try_clone()?, doctor.try_clone()?);
    let back = thread::spawn(move || carry(doctor2, visitor2));
    carry(visitor, doctor)?;
    back.join().unwrap()
}

/// Everything that comes from `from` goes to `to`. When `from` has said
/// its last word, we tell `to`, and the other direction goes on.
fn carry(mut from: TcpStream, mut to: TcpStream) -> Result<()> {
    let mut tray = [0; 16_384];
    loop {
        let n = from.read(&mut tray)?;
        if n == 0 {
            return to.shutdown(Shutdown::Write);
        }
        to.write_all(&tray[..n])?;
    }
}
