//! "Wake me when something happens": epoll on Linux, kqueue on macOS.
//! Each change is told only once. Whoever hears it has to remember it.
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

#[derive(Clone, Copy)]
pub struct Event {
    pub token: usize,
    pub read: bool,
    pub write: bool,
}

pub struct Poller(OwnedFd);

const MOST: usize = 256;

/// The system says -1 when something went wrong.
fn check(n: i32) -> Result<i32> {
    if n < 0 {
        Err(Error::last_os_error())
    } else {
        Ok(n)
    }
}

/// Being woken for nothing is no mistake.
fn awake(n: i32) -> Result<usize> {
    match check(n) {
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(0),
        n => Ok(n? as usize),
    }
}

/// Something to read, or room to write: tell us once each time.
#[cfg(target_os = "linux")]
const BOTH: i32 =
    libc::EPOLLIN | libc::EPOLLOUT | libc::EPOLLRDHUP | libc::EPOLLET;

#[cfg(target_os = "linux")]
impl Poller {
    pub fn new() -> Result<Poller> {
        // Safety: a new descriptor that belongs to nobody else.
        unsafe {
            let fd = check(libc::epoll_create1(libc::EPOLL_CLOEXEC))?;
            Ok(Poller(OwnedFd::from_raw_fd(fd)))
        }
    }

    fn tell(&self, how: i32, fd: i32, token: usize, on: i32) -> Result<()> {
        let mut e = libc::epoll_event {
            events: on as u32,
            u64: token as u64,
        };
        // Safety: `e` lives until the call is over.
        check(unsafe { libc::epoll_ctl(self.0.as_raw_fd(), how, fd, &mut e) })?;
        Ok(())
    }

    /// Tells us once whenever this line becomes readable or writable.
    pub fn watch(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        self.tell(libc::EPOLL_CTL_ADD, fd.as_raw_fd(), token, BOTH)
    }

    /// The line is on the board already and only gets a new number.
    pub fn renumber(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        self.tell(libc::EPOLL_CTL_MOD, fd.as_raw_fd(), token, BOTH)
    }

    /// Tells one of the desks for as long as somebody is at the door.
    pub fn watch_door(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        let events = libc::EPOLLIN | libc::EPOLLEXCLUSIVE;
        self.tell(libc::EPOLL_CTL_ADD, fd.as_raw_fd(), token, events)
    }

    pub fn wait(&self, out: &mut Vec<Event>, millis: i32) -> Result<()> {
        let mut raw = [libc::epoll_event { events: 0, u64: 0 }; MOST];
        // Safety: there is room for MOST events.
        let n = awake(unsafe {
            let me = self.0.as_raw_fd();
            libc::epoll_wait(me, raw.as_mut_ptr(), MOST as i32, millis)
        })?;
        let trouble = libc::EPOLLERR | libc::EPOLLHUP;
        let read = (libc::EPOLLIN | libc::EPOLLRDHUP | trouble) as u32;
        let write = (libc::EPOLLOUT | trouble) as u32;
        out.clear();
        out.extend(raw[..n].iter().map(|e| Event {
            token: e.u64 as usize,
            read: e.events & read != 0,
            write: e.events & write != 0,
        }));
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl Poller {
    pub fn new() -> Result<Poller> {
        // Safety: a new descriptor that belongs to nobody else.
        unsafe { Ok(Poller(OwnedFd::from_raw_fd(check(libc::kqueue())?))) }
    }

    fn tell(
        &self,
        fd: i32,
        token: usize,
        filter: i16,
        flags: u16,
    ) -> Result<()> {
        let k = libc::kevent {
            ident: fd as usize,
            filter,
            flags: libc::EV_ADD | flags,
            fflags: 0,
            data: 0,
            udata: token as *mut _,
        };
        let (none, now) = (std::ptr::null_mut(), std::ptr::null());
        // Safety: `k` lives until the call is over, and we want no answer.
        check(unsafe {
            libc::kevent(self.0.as_raw_fd(), &k, 1, none, 0, now)
        })?;
        Ok(())
    }

    /// Tells us once whenever this line becomes readable or writable.
    pub fn watch(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        let fd = fd.as_raw_fd();
        self.tell(fd, token, libc::EVFILT_READ, libc::EV_CLEAR)?;
        self.tell(fd, token, libc::EVFILT_WRITE, libc::EV_CLEAR)
    }

    /// The line is on the board already and only gets a new number.
    pub fn renumber(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        self.watch(fd, token)
    }

    /// Tells us for as long as somebody is at the door.
    pub fn watch_door(&self, fd: &impl AsRawFd, token: usize) -> Result<()> {
        self.tell(fd.as_raw_fd(), token, libc::EVFILT_READ, 0)
    }

    pub fn wait(&self, out: &mut Vec<Event>, millis: i32) -> Result<()> {
        // Safety: all zeros is a valid empty event.
        let mut raw: [libc::kevent; MOST] = unsafe { std::mem::zeroed() };
        let time = libc::timespec {
            tv_sec: (millis / 1000) as i64,
            tv_nsec: (millis % 1000) as i64 * 1_000_000,
        };
        let (me, room) = (self.0.as_raw_fd(), MOST as i32);
        // Safety: there is room for MOST events.
        let n = awake(unsafe {
            libc::kevent(me, std::ptr::null(), 0, raw.as_mut_ptr(), room, &time)
        })?;
        out.clear();
        out.extend(raw[..n].iter().map(|k| Event {
            token: k.udata as usize,
            read: k.filter == libc::EVFILT_READ,
            write: k.filter == libc::EVFILT_WRITE,
        }));
        Ok(())
    }
}
