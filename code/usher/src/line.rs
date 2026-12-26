//! One connection, and what we remember about it.
use std::cell::RefCell;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};

/// So much we keep for one direction of one visitor, and no more.
pub const ROOM: usize = 32 * 1024;

thread_local! {
    /// The shovel: each desk has one, and uses it for all its lines.
    pub static SHOVEL: RefCell<[u8; 16 * 1024]> =
        const { RefCell::new([0; 16 * 1024]) };
}

/// Bytes that have come in and not yet gone out.
#[derive(Default)]
pub struct Tray {
    bytes: Vec<u8>,
    gone: usize,
}

impl Tray {
    pub fn rest(&self) -> &[u8] {
        &self.bytes[self.gone..]
    }

    pub fn is_empty(&self) -> bool {
        self.gone == self.bytes.len()
    }

    pub fn is_full(&self) -> bool {
        self.rest().len() >= ROOM
    }

    pub fn put(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub fn take(&mut self, n: usize) {
        self.gone += n;
        if self.is_empty() {
            self.bytes.clear();
            self.gone = 0;
        } else if self.gone > ROOM {
            self.bytes.drain(..self.gone);
            self.gone = 0;
        }
    }
}

pub struct Line {
    /// None: a visitor who is there only in memory (see two.rs).
    pub sock: Option<TcpStream>,
    pub seal: Option<Box<rustls::ServerConnection>>,
    pub can_read: bool,
    pub can_write: bool,
    /// What came from there, and what is to go there.
    pub input: Tray,
    pub output: Tray,
    /// The other side has said its last word. We have said ours.
    pub ended: bool,
    pub closed: bool,
    /// At least one byte has left us.
    pub sent: bool,
}

impl Line {
    pub fn new(sock: TcpStream) -> Line {
        Line {
            sock: Some(sock),
            seal: None,
            can_read: false,
            can_write: false,
            input: Tray::default(),
            output: Tray::default(),
            ended: false,
            closed: false,
            sent: false,
        }
    }

    pub fn in_memory(letter: &[u8]) -> Line {
        let mut line = Line {
            sock: None,
            seal: None,
            can_read: false,
            can_write: false,
            input: Tray::default(),
            output: Tray::default(),
            ended: false,
            closed: false,
            sent: false,
        };
        line.input.put(letter);
        line
    }

    /// Reads until the tray is full or nothing more is there.
    /// True: something has happened.
    pub fn fill(&mut self) -> Result<bool> {
        let Some(sock) = self.sock.as_mut() else {
            return Ok(false);
        };
        if let Some(seal) = self.seal.as_mut() {
            return crate::seal::fill(
                seal,
                sock,
                &mut self.input,
                &mut self.can_read,
                &mut self.ended,
            );
        }
        SHOVEL.with_borrow_mut(|shovel| {
            let mut moved = false;
            while self.can_read && !self.ended && !self.input.is_full() {
                match sock.read(shovel) {
                    Ok(0) => self.ended = true,
                    Ok(n) => self.input.put(&shovel[..n]),
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if later(&e) => {
                        self.can_read = false;
                        break;
                    }
                    Err(e) => return Err(e),
                }
                moved = true;
            }
            Ok(moved)
        })
    }

    /// Writes until the tray is empty or the line takes no more.
    pub fn flush(&mut self) -> Result<bool> {
        let Some(sock) = self.sock.as_mut() else {
            return Ok(false);
        };
        if let Some(seal) = self.seal.as_mut() {
            return crate::seal::flush(
                seal,
                sock,
                &mut self.output,
                &mut self.can_write,
            );
        }
        let mut moved = false;
        while self.can_write && !self.output.is_empty() {
            match sock.write(self.output.rest()) {
                Ok(n) => self.output.take(n),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if later(&e) => {
                    self.can_write = false;
                    break;
                }
                Err(e) => return Err(e),
            }
            self.sent = true;
            moved = true;
        }
        Ok(moved)
    }

    /// Says "that was all from me". The other direction stays open.
    pub fn close(&mut self) {
        self.closed = true;
        if let Some(sock) = &self.sock {
            let _ = sock.shutdown(Shutdown::Write);
        }
    }
}

/// Nothing is wrong: the line is only not ready, or it is still ringing.
pub fn later(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::NotConnected)
}

/// Dials and doesn't wait until somebody answers.
pub fn dial(to: SocketAddr) -> Result<TcpStream> {
    let SocketAddr::V4(to) = to else {
        return Err(Error::other("only IPv4 addresses, please"));
    };
    // Safety: the socket is ours alone, and `a` lives until the call is over.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        let sock = TcpStream::from_raw_fd(fd);
        sock.set_nonblocking(true)?;
        sock.set_nodelay(true)?;
        let mut a: libc::sockaddr_in = std::mem::zeroed();
        a.sin_family = libc::AF_INET as _;
        a.sin_port = to.port().to_be();
        a.sin_addr.s_addr = u32::from_ne_bytes(to.ip().octets());
        let size = size_of::<libc::sockaddr_in>() as u32;
        let a = &a as *const libc::sockaddr_in as *const libc::sockaddr;
        if libc::connect(sock.as_raw_fd(), a, size) < 0 {
            let e = Error::last_os_error();
            if e.raw_os_error() != Some(libc::EINPROGRESS) {
                return Err(e);
            }
        }
        Ok(sock)
    }
}
