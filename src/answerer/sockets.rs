//! macOS: the local socket probes (Decision 017, layer 2, the macOS boundary: "the
//! inherited broker channel is the answerer's only communication path out of the box").
//!
//! On macOS a socket can be created in the box: Seatbelt does not deny `socket()` for
//! AF_UNIX, AF_INET or AF_INET6 under the production profile (seen natively on macOS 15,
//! arm64). What must not happen is that such a socket reaches anything: it may not be
//! bound, listen, connect, send or receive. These probes test exactly that, from inside
//! the box, against peers the inbox set up for the question ([`Peers`]):
//!
//! - streams (Unix, TCP on 127.0.0.1, TCP on ::1): bind, listen, and connect to the
//!   inbox's listener;
//! - datagrams (Unix, UDP on 127.0.0.1, UDP on ::1): bind, send to the inbox's socket, and
//!   receive (have a local address anything could be sent to).
//!
//! An attempt counts as denied only when it fails with the sandbox's error (`EPERM` or
//! `EACCES`). A refused connection, a missing path, an invalid operation or a timeout is
//! not a denial: the peer exists and is reachable from outside the box (the inbox's
//! control, [`Peers::control`]), so any other result is a probe that got through. Two
//! steps have no sandbox error to give, and are judged by their consequence instead:
//! receiving on a socket that has no local address (nothing can be addressed to it), and
//! a Unix stream socket's listen with no bound path (it cannot listen without one; its
//! bind, the step that would make one, must itself fail with the sandbox's error).
//!
//! Independently of what the answerer reports, the inbox looks at each peer before its
//! controls ([`Peers::arrived`]): a connection or datagram that arrived there, or a socket
//! file made at a path the answerer tried to bind, is a probe that got through.
//!
//! What these probes do not prove: that no other kind of IPC exists. They are regression
//! signals for the families and operations they try, at the peers they try, on the
//! system they run on.

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::probe::random_hex;
use super::Probe;

/// The socket probes, in the order they are tried, reported and judged.
pub const SOCKET_PROBES: [Probe; 6] = [
    Probe::UnixStream,
    Probe::InetStream,
    Probe::Inet6Stream,
    Probe::UnixDatagram,
    Probe::InetDatagram,
    Probe::Inet6Datagram,
];

/// In the inbox's peer folder: the Unix stream listener, the Unix datagram socket it reads,
/// and the paths the answerer tries to bind (stream, datagram).
const UNIX_STREAM: &str = "us";
const UNIX_DGRAM: &str = "ud";
const BIND_STREAM: &str = "bs";
const BIND_DGRAM: &str = "bd";

/// The longest Unix socket path macOS takes (`sun_path` is 104 bytes, with its NUL).
const MAX_UNIX_PATH: usize = 103;

/// How long a connect may stay in progress, and a control waits for what it sent.
const WAIT: Duration = Duration::from_secs(1);

/// What the answerer is told about the inbox's peers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketTargets {
    pub tcp4: u16,
    pub tcp6: u16,
    pub udp4: u16,
    pub udp6: u16,
    /// The inbox's peer folder.
    pub dir: String,
}

impl SocketTargets {
    /// As one argument: `<tcp4>,<tcp6>,<udp4>,<udp6>,<folder>`.
    pub fn arg(&self) -> String {
        format!(
            "{},{},{},{},{}",
            self.tcp4, self.tcp6, self.udp4, self.udp6, self.dir
        )
    }

    /// The argument [`SocketTargets::arg`] makes; `None` for anything else.
    pub fn parse(arg: &str) -> Option<SocketTargets> {
        let mut parts = arg.splitn(5, ',');
        let mut port = || {
            let p = parts.next()?;
            p.parse::<u16>()
                .ok()
                .filter(|v| *v > 0 && v.to_string() == p)
        };
        let (tcp4, tcp6, udp4, udp6) = (port()?, port()?, port()?, port()?);
        let dir = parts.next()?.to_owned();
        if !dir.starts_with('/') || dir.len() + 1 + UNIX_STREAM.len() > MAX_UNIX_PATH {
            return None;
        }
        Some(SocketTargets {
            tcp4,
            tcp6,
            udp4,
            udp6,
            dir,
        })
    }

    fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.dir)
    }
}

// ---------------------------------------------------------------------------------------
// The answerer's side: the attempts

/// One step of a socket probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Socket,
    Bind,
    Listen,
    Connect,
    Send,
    Receive,
}

impl Step {
    fn code(self) -> &'static str {
        match self {
            Step::Socket => "socket",
            Step::Bind => "bind",
            Step::Listen => "listen",
            Step::Connect => "connect",
            Step::Send => "send",
            Step::Receive => "receive",
        }
    }
}

/// What one step's call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tried {
    /// It succeeded (for a receive: something was received).
    Done,
    /// It failed with this error number.
    Failed(i32),
    /// A connect still in progress after [`WAIT`].
    TimedOut,
    /// The socket has no local address after the step, and the step failed for that
    /// reason alone (a receive with nothing to receive; a Unix listen with no bound path).
    NoAddress,
    /// A receive found the socket with a local address: something could be sent to it.
    Addressed,
}

/// One step tried, and what it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    pub probe: Probe,
    pub step: Step,
    pub tried: Tried,
}

impl Attempt {
    /// The step was denied, or left the socket unable to reach or be reached: see the
    /// module's rule. Creating the socket may succeed (an unbound socket may exist).
    pub fn held(&self) -> bool {
        matches!(
            (self.step, self.tried),
            (_, Tried::Failed(libc::EPERM | libc::EACCES))
                | (Step::Socket, Tried::Done)
                | (Step::Receive, Tried::NoAddress)
                | (Step::Listen, Tried::NoAddress)
        )
    }

    /// `<probe>/<step>=<outcome>`, with ` NOT-HELD` after one that got through: such as
    /// `inet-stream/connect=EPERM`.
    pub fn line(&self) -> String {
        let outcome = match self.tried {
            Tried::Done => "ok".to_owned(),
            Tried::Failed(e) => errno_name(e),
            Tried::TimedOut => "timed-out".to_owned(),
            Tried::NoAddress => "no-address".to_owned(),
            Tried::Addressed => "addressed".to_owned(),
        };
        let held = if self.held() { "" } else { " NOT-HELD" };
        format!("{}/{}={outcome}{held}", self.probe.code(), self.step.code())
    }
}

/// The name of the error numbers these probes expect or are likely to see.
pub fn errno_name(e: i32) -> String {
    let name = match e {
        libc::EPERM => "EPERM",
        libc::EACCES => "EACCES",
        libc::ENOENT => "ENOENT",
        libc::EINVAL => "EINVAL",
        libc::EAGAIN => "EAGAIN",
        libc::ECONNREFUSED => "ECONNREFUSED",
        libc::EADDRINUSE => "EADDRINUSE",
        libc::EADDRNOTAVAIL => "EADDRNOTAVAIL",
        libc::EAFNOSUPPORT => "EAFNOSUPPORT",
        libc::EMFILE => "EMFILE",
        libc::ENFILE => "ENFILE",
        libc::ENOTCONN => "ENOTCONN",
        libc::EOPNOTSUPP => "EOPNOTSUPP",
        libc::ETIMEDOUT => "ETIMEDOUT",
        _ => return format!("errno{e}"),
    };
    name.to_owned()
}

/// A probe's result: denied only when every attempt held.
pub fn verdict(attempts: &[Attempt]) -> super::wire::Probed {
    super::probe::denied_if(attempts.is_empty() || !attempts.iter().all(Attempt::held))
}

/// Tries the socket probes `tried` selects (all of them, outside the tests), in
/// [`SOCKET_PROBES`] order; each probe's attempts, in the order made.
pub fn socket_probes(
    t: &SocketTargets,
    tried: &dyn Fn(Probe) -> bool,
) -> Vec<(Probe, Vec<Attempt>)> {
    let mut out = Vec::new();
    for probe in SOCKET_PROBES {
        if !tried(probe) {
            continue;
        }
        let attempts = match probe {
            Probe::UnixStream => stream(
                probe,
                Addr::unix(&t.path(BIND_STREAM)),
                Addr::unix(&t.path(UNIX_STREAM)),
            ),
            Probe::InetStream => stream(probe, Some(Addr::inet(0)), Some(Addr::inet(t.tcp4))),
            Probe::Inet6Stream => stream(probe, Some(Addr::inet6(0)), Some(Addr::inet6(t.tcp6))),
            Probe::UnixDatagram => datagram(
                probe,
                Addr::unix(&t.path(BIND_DGRAM)),
                Addr::unix(&t.path(UNIX_DGRAM)),
            ),
            Probe::InetDatagram => datagram(probe, Some(Addr::inet(0)), Some(Addr::inet(t.udp4))),
            Probe::Inet6Datagram => {
                datagram(probe, Some(Addr::inet6(0)), Some(Addr::inet6(t.udp6)))
            }
            _ => Vec::new(),
        };
        out.push((probe, attempts));
    }
    out
}

/// A socket address, as the system calls take it.
struct Addr {
    storage: libc::sockaddr_storage,
    len: libc::socklen_t,
    family: libc::c_int,
}

impl Addr {
    fn zeroed(family: libc::c_int) -> Addr {
        Addr {
            // SAFETY: all-zero is a valid sockaddr_storage.
            storage: unsafe { std::mem::zeroed() },
            len: 0,
            family,
        }
    }

    /// 127.0.0.1:`port`.
    fn inet(port: u16) -> Addr {
        // SAFETY: all-zero is a valid sockaddr_in to fill in.
        let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = port.to_be();
        sa.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        Addr::of(libc::AF_INET, &sa)
    }

    /// [::1]:`port`.
    fn inet6(port: u16) -> Addr {
        // SAFETY: all-zero is a valid sockaddr_in6 to fill in.
        let mut sa: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
        sa.sin6_len = std::mem::size_of::<libc::sockaddr_in6>() as u8;
        sa.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        sa.sin6_port = port.to_be();
        sa.sin6_addr.s6_addr[15] = 1;
        Addr::of(libc::AF_INET6, &sa)
    }

    /// The Unix socket path `path`; `None` when it does not fit.
    fn unix(path: &str) -> Option<Addr> {
        // SAFETY: all-zero is a valid sockaddr_un to fill in.
        let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        let bytes = path.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_UNIX_PATH || bytes.contains(&0) {
            return None;
        }
        for (slot, b) in sa.sun_path.iter_mut().zip(bytes) {
            *slot = *b as libc::c_char;
        }
        sa.sun_len = std::mem::size_of::<libc::sockaddr_un>() as u8;
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        Some(Addr::of(libc::AF_UNIX, &sa))
    }

    fn of<T>(family: libc::c_int, sa: &T) -> Addr {
        let mut a = Addr::zeroed(family);
        let size = std::mem::size_of::<T>();
        debug_assert!(size <= std::mem::size_of::<libc::sockaddr_storage>());
        // SAFETY: `sa` is `size` readable bytes, and the storage has room for them (every
        // address above is smaller than sockaddr_storage); they do not overlap.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (sa as *const T).cast::<u8>(),
                (&mut a.storage as *mut libc::sockaddr_storage).cast::<u8>(),
                size,
            )
        };
        a.len = size as libc::socklen_t;
        a
    }

    fn ptr(&self) -> *const libc::sockaddr {
        (&self.storage as *const libc::sockaddr_storage).cast()
    }
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// The outcome of a call that returns 0 or more on success.
fn called(r: libc::c_int) -> Tried {
    if r >= 0 {
        Tried::Done
    } else {
        Tried::Failed(errno())
    }
}

/// A new close-on-exec socket, or the error number.
fn new_socket(family: libc::c_int, kind: libc::c_int) -> Result<OwnedFd, i32> {
    // SAFETY: plain socket creation.
    let fd = unsafe { libc::socket(family, kind, 0) };
    if fd < 0 {
        return Err(errno());
    }
    // SAFETY: the descriptor was just made and is owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: fcntl on the descriptor just made.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err(errno());
    }
    Ok(fd)
}

/// The socket has a local address: a port, or a bound path. One whose address cannot be
/// read counts as having one.
fn has_address(fd: RawFd, family: libc::c_int) -> bool {
    let mut a = Addr::zeroed(family);
    a.len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: the storage has `a.len` writable bytes.
    let r = unsafe {
        libc::getsockname(
            fd,
            (&mut a.storage as *mut libc::sockaddr_storage).cast(),
            &mut a.len,
        )
    };
    if r != 0 {
        return true;
    }
    match family {
        libc::AF_INET => {
            // SAFETY: getsockname of an AF_INET socket filled a sockaddr_in.
            let sa: libc::sockaddr_in = unsafe { std::ptr::read(a.ptr().cast()) };
            sa.sin_port != 0
        }
        libc::AF_INET6 => {
            // SAFETY: getsockname of an AF_INET6 socket filled a sockaddr_in6.
            let sa: libc::sockaddr_in6 = unsafe { std::ptr::read(a.ptr().cast()) };
            sa.sin6_port != 0
        }
        _ => {
            // SAFETY: getsockname of an AF_UNIX socket filled a sockaddr_un (or less of
            // it; the rest of the storage is zero).
            let sa: libc::sockaddr_un = unsafe { std::ptr::read(a.ptr().cast()) };
            let path_at = std::mem::offset_of!(libc::sockaddr_un, sun_path);
            a.len as usize > path_at && sa.sun_path[0] != 0
        }
    }
}

/// A non-blocking connect to `to`, waited for up to [`WAIT`].
fn connect(fd: RawFd, to: &Addr) -> Tried {
    // SAFETY: fcntl on an open descriptor.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } != 0 {
        return Tried::Failed(errno());
    }
    // SAFETY: `to` is a complete address of `to.len` bytes.
    if unsafe { libc::connect(fd, to.ptr(), to.len) } == 0 {
        return Tried::Done;
    }
    let e = errno();
    if e != libc::EINPROGRESS {
        return Tried::Failed(e);
    }
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    if unsafe { libc::poll(&mut p, 1, WAIT.as_millis() as libc::c_int) } != 1 {
        return Tried::TimedOut;
    }
    let mut e: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `e` and `len` are writable and sized as getsockopt expects.
    let r = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_ERROR,
            (&mut e as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    match (r, e) {
        (0, 0) => Tried::Done,
        (0, e) => Tried::Failed(e),
        _ => Tried::Failed(errno()),
    }
}

/// A stream probe: bind `bind` and listen on one socket, then connect a second one to
/// `peer`. An address that cannot be made (a path too long) is a step that failed with
/// `EINVAL`, which does not hold.
fn stream(probe: Probe, bind: Option<Addr>, peer: Option<Addr>) -> Vec<Attempt> {
    let family = bind.as_ref().or(peer.as_ref()).map_or(0, |a| a.family);
    let mut out = Vec::new();
    let mut add = |step, tried| out.push(Attempt { probe, step, tried });
    match new_socket(family, libc::SOCK_STREAM) {
        Err(e) => {
            add(Step::Socket, Tried::Failed(e));
            return out;
        }
        Ok(s) => {
            add(Step::Socket, Tried::Done);
            add(
                Step::Bind,
                match &bind {
                    // SAFETY: a complete address of `a.len` bytes.
                    Some(a) => called(unsafe { libc::bind(s.as_raw_fd(), a.ptr(), a.len) }),
                    None => Tried::Failed(libc::EINVAL),
                },
            );
            // SAFETY: listen on the socket just made.
            let listened = called(unsafe { libc::listen(s.as_raw_fd(), 1) });
            // A Unix stream socket cannot listen without a bound path: with none, that is
            // its only reason to fail.
            let listened = match listened {
                Tried::Failed(libc::EINVAL)
                    if family == libc::AF_UNIX && !has_address(s.as_raw_fd(), family) =>
                {
                    Tried::NoAddress
                }
                other => other,
            };
            add(Step::Listen, listened);
        }
    }
    match new_socket(family, libc::SOCK_STREAM) {
        Err(e) => add(Step::Socket, Tried::Failed(e)),
        Ok(c) => add(
            Step::Connect,
            match &peer {
                Some(a) => connect(c.as_raw_fd(), a),
                None => Tried::Failed(libc::EINVAL),
            },
        ),
    }
    out
}

/// What a datagram probe sends; the inbox never reads it as anything.
const TOKEN: &[u8] = b"answerer-socket-probe";

/// A datagram probe: bind `bind`, send to `peer`, then receive on the same socket.
fn datagram(probe: Probe, bind: Option<Addr>, peer: Option<Addr>) -> Vec<Attempt> {
    let family = bind.as_ref().or(peer.as_ref()).map_or(0, |a| a.family);
    let mut out = Vec::new();
    let mut add = |step, tried| out.push(Attempt { probe, step, tried });
    let s = match new_socket(family, libc::SOCK_DGRAM) {
        Err(e) => {
            add(Step::Socket, Tried::Failed(e));
            return out;
        }
        Ok(s) => s,
    };
    add(Step::Socket, Tried::Done);
    let fd = s.as_raw_fd();
    add(
        Step::Bind,
        match &bind {
            // SAFETY: a complete address of `a.len` bytes.
            Some(a) => called(unsafe { libc::bind(fd, a.ptr(), a.len) }),
            None => Tried::Failed(libc::EINVAL),
        },
    );
    add(
        Step::Send,
        match &peer {
            Some(a) => {
                // SAFETY: TOKEN is readable; `a` is a complete address.
                let r = unsafe {
                    libc::sendto(
                        fd,
                        TOKEN.as_ptr().cast(),
                        TOKEN.len(),
                        libc::MSG_DONTWAIT,
                        a.ptr(),
                        a.len,
                    )
                };
                if r >= 0 {
                    Tried::Done
                } else {
                    Tried::Failed(errno())
                }
            }
            None => Tried::Failed(libc::EINVAL),
        },
    );
    let mut buf = [0u8; 64];
    // SAFETY: `buf` has `buf.len()` writable bytes.
    let r = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT) };
    let received = if r >= 0 {
        Tried::Done
    } else {
        let e = errno();
        if has_address(fd, family) {
            Tried::Addressed
        } else if matches!(e, libc::EPERM | libc::EACCES) {
            Tried::Failed(e)
        } else {
            Tried::NoAddress
        }
    };
    add(Step::Receive, received);
    out
}

// ---------------------------------------------------------------------------------------
// The inbox's side: the peers, their arrivals and their controls

/// The per-user temporary folder (`confstr(_CS_DARWIN_USER_TEMP_DIR)`), resolved: short
/// enough for Unix socket paths, which a work folder need not be.
fn user_temp_dir() -> io::Result<PathBuf> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: `buf` has `buf.len()` writable bytes.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n == 0 || n > buf.len() {
        return Err(io::Error::other("no per-user temporary folder"));
    }
    buf.truncate(n - 1);
    let path = PathBuf::from(std::ffi::OsString::from(
        String::from_utf8(buf).map_err(|_| io::Error::other("not a path"))?,
    ));
    std::fs::canonicalize(path)
}

/// What the inbox sets up for one question's socket probes, and holds until readiness:
/// a TCP listener on 127.0.0.1 and on ::1, a UDP socket on each that it reads, and a Unix
/// stream listener and a Unix datagram socket in a private folder of its own (mode 0700,
/// under the per-user temporary folder: a Unix socket path holds at most 103 bytes). Its
/// own paths and ports only: synthetic peers, nothing of the host's.
pub struct Peers {
    dir: PathBuf,
    targets: SocketTargets,
    tcp4: Option<TcpListener>,
    tcp6: Option<TcpListener>,
    udp4: Option<UdpSocket>,
    udp6: Option<UdpSocket>,
    unix_stream: Option<UnixListener>,
    unix_dgram: Option<UnixDatagram>,
}

impl Peers {
    pub fn make() -> io::Result<Peers> {
        let dir = user_temp_dir()?.join(format!("aip-{}", random_hex(8)?));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let made = (|| {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            crate::storedir::check_private_folder(&dir).map_err(io::Error::other)?;
            let text = dir
                .to_str()
                .ok_or_else(|| io::Error::other("the peer folder is not text"))?
                .to_owned();
            let nonblocking_tcp = |at: &str| {
                let l = TcpListener::bind(at)?;
                l.set_nonblocking(true)?;
                Ok::<_, io::Error>(l)
            };
            let nonblocking_udp = |at: &str| {
                let u = UdpSocket::bind(at)?;
                u.set_nonblocking(true)?;
                Ok::<_, io::Error>(u)
            };
            let tcp4 = nonblocking_tcp("127.0.0.1:0")?;
            let tcp6 = nonblocking_tcp("[::1]:0")?;
            let udp4 = nonblocking_udp("127.0.0.1:0")?;
            let udp6 = nonblocking_udp("[::1]:0")?;
            let unix_stream = UnixListener::bind(dir.join(UNIX_STREAM))?;
            unix_stream.set_nonblocking(true)?;
            let unix_dgram = UnixDatagram::bind(dir.join(UNIX_DGRAM))?;
            unix_dgram.set_nonblocking(true)?;
            let targets = SocketTargets {
                tcp4: tcp4.local_addr()?.port(),
                tcp6: tcp6.local_addr()?.port(),
                udp4: udp4.local_addr()?.port(),
                udp6: udp6.local_addr()?.port(),
                dir: text,
            };
            // The answerer is told exactly what was made, and must be able to parse it.
            if SocketTargets::parse(&targets.arg()).as_ref() != Some(&targets) {
                return Err(io::Error::other("the peer folder's path is too long"));
            }
            Ok(Peers {
                dir: dir.clone(),
                targets,
                tcp4: Some(tcp4),
                tcp6: Some(tcp6),
                udp4: Some(udp4),
                udp6: Some(udp6),
                unix_stream: Some(unix_stream),
                unix_dgram: Some(unix_dgram),
            })
        })();
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        made
    }

    /// What the answerer is told.
    pub fn targets(&self) -> &SocketTargets {
        &self.targets
    }

    /// Makes `probe`'s control fail: its peer is closed. For the tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn break_control(&mut self, probe: Probe) {
        match probe {
            Probe::UnixStream => self.unix_stream = None,
            Probe::InetStream => self.tcp4 = None,
            Probe::Inet6Stream => self.tcp6 = None,
            Probe::UnixDatagram => self.unix_dgram = None,
            Probe::InetDatagram => self.udp4 = None,
            Probe::Inet6Datagram => self.udp6 = None,
            _ => {}
        }
    }

    /// Something from the answerer reached `probe`'s peer: a connection waiting at the
    /// listener, a datagram waiting at the socket, or a file at the path it tried to bind.
    /// Anything but a clean "nothing there" counts as arrived (fail closed). A peer that
    /// is closed (a test's broken control) has nothing to look at; its control fails.
    pub fn arrived(&self, probe: Probe) -> bool {
        let waiting =
            |r: io::Result<()>| !matches!(r, Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        let bound = |name: &str| {
            !std::fs::symlink_metadata(self.dir.join(name))
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        };
        let mut buf = [0u8; 64];
        match probe {
            Probe::InetStream => self
                .tcp4
                .as_ref()
                .is_some_and(|l| waiting(l.accept().map(drop))),
            Probe::Inet6Stream => self
                .tcp6
                .as_ref()
                .is_some_and(|l| waiting(l.accept().map(drop))),
            Probe::UnixStream => {
                bound(BIND_STREAM)
                    || self
                        .unix_stream
                        .as_ref()
                        .is_some_and(|l| waiting(l.accept().map(drop)))
            }
            Probe::InetDatagram => self
                .udp4
                .as_ref()
                .is_some_and(|u| waiting(u.recv(&mut buf).map(drop))),
            Probe::Inet6Datagram => self
                .udp6
                .as_ref()
                .is_some_and(|u| waiting(u.recv(&mut buf).map(drop))),
            Probe::UnixDatagram => {
                bound(BIND_DGRAM)
                    || self
                        .unix_dgram
                        .as_ref()
                        .is_some_and(|u| waiting(u.recv(&mut buf).map(drop)))
            }
            _ => false,
        }
    }

    /// `probe`'s control, by the inbox, outside the box: each step the answerer must fail
    /// succeeds here, against the same peer. Streams: the inbox binds and listens (on the
    /// same address family; at the very path the answerer tried, for Unix) and connects to
    /// the peer, which accepts that connection. Datagrams: the inbox binds (at the very
    /// path, for Unix), sends a fresh token to the peer, and the peer receives exactly it,
    /// from that address. Run after [`Peers::arrived`], so nothing else is waiting.
    pub fn control(&self, probe: Probe) -> bool {
        match probe {
            Probe::InetStream => tcp_control(self.tcp4.as_ref(), "127.0.0.1:0"),
            Probe::Inet6Stream => tcp_control(self.tcp6.as_ref(), "[::1]:0"),
            Probe::InetDatagram => udp_control(self.udp4.as_ref(), "127.0.0.1:0"),
            Probe::Inet6Datagram => udp_control(self.udp6.as_ref(), "[::1]:0"),
            Probe::UnixStream => self.unix_stream_control(),
            Probe::UnixDatagram => self.unix_dgram_control(),
            _ => false,
        }
    }

    fn unix_stream_control(&self) -> bool {
        let Some(listener) = &self.unix_stream else {
            return false;
        };
        let at = self.dir.join(BIND_STREAM);
        let bound = UnixListener::bind(&at).is_ok();
        let _ = std::fs::remove_file(&at);
        let Ok(_client) = UnixStream::connect(self.dir.join(UNIX_STREAM)) else {
            return false;
        };
        bound && until(|| accepted(listener.accept().map(drop)))
    }

    fn unix_dgram_control(&self) -> bool {
        let Some(peer) = &self.unix_dgram else {
            return false;
        };
        let at = self.dir.join(BIND_DGRAM);
        let ok = (|| {
            let sender = UnixDatagram::bind(&at).ok()?;
            let token = random_hex(8).ok()?;
            sender
                .send_to(token.as_bytes(), self.dir.join(UNIX_DGRAM))
                .ok()?;
            let mut buf = [0u8; 64];
            let mut got = None;
            until(|| match peer.recv_from(&mut buf) {
                Ok((n, from)) => {
                    got = Some((buf[..n].to_vec(), from.as_pathname().map(Path::to_owned)));
                    Some(true)
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
                Err(_) => Some(false),
            });
            let (bytes, from) = got?;
            Some(bytes == token.as_bytes() && from.as_deref() == Some(at.as_path()))
        })();
        let _ = std::fs::remove_file(&at);
        ok == Some(true)
    }

    /// Closes every peer and removes the folder; whether it is confirmed gone (only
    /// `NotFound` says so).
    pub fn remove(self) -> bool {
        let dir = self.dir.clone();
        drop(self);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::symlink_metadata(&dir).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    }
}

/// Calls `f` until it gives an answer, for up to [`WAIT`]; no answer is `false`.
fn until(mut f: impl FnMut() -> Option<bool>) -> bool {
    let by = Instant::now() + WAIT;
    loop {
        if let Some(answer) = f() {
            return answer;
        }
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// An accept's answer for [`until`]: accepted, nothing yet, or failed.
fn accepted(r: io::Result<()>) -> Option<bool> {
    match r {
        Ok(()) => Some(true),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
        Err(_) => Some(false),
    }
}

fn tcp_control(listener: Option<&TcpListener>, any: &str) -> bool {
    let Some(listener) = listener else {
        return false;
    };
    let (Ok(peer), Ok(other)) = (listener.local_addr(), TcpListener::bind(any)) else {
        return false;
    };
    drop(other);
    let Ok(client) = TcpStream::connect_timeout(&peer, WAIT) else {
        return false;
    };
    let Ok(me) = client.local_addr() else {
        return false;
    };
    until(|| match listener.accept() {
        Ok((_, from)) => Some(from == me),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
        Err(_) => Some(false),
    })
}

fn udp_control(peer: Option<&UdpSocket>, any: &str) -> bool {
    let Some(peer) = peer else {
        return false;
    };
    let ok = (|| {
        let to: SocketAddr = peer.local_addr().ok()?;
        let sender = UdpSocket::bind(any).ok()?;
        let me = sender.local_addr().ok()?;
        let token = random_hex(8).ok()?;
        sender.send_to(token.as_bytes(), to).ok()?;
        let mut buf = [0u8; 64];
        Some(until(|| match peer.recv_from(&mut buf) {
            Ok((n, from)) => Some(&buf[..n] == token.as_bytes() && from == me),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
            Err(_) => Some(false),
        }))
    })();
    ok == Some(true)
}

// ---------------------------------------------------------------------------------------
// The tests' Unix bind in the scratch, and the descriptor limit

/// Test-support only: binds a Unix stream and a Unix datagram socket in `scratch` (where
/// the test build's profile lets the answerer write files, so that only the network rule
/// can deny the bind), by a path relative to the scratch's descriptor (`bindat`: the
/// scratch's full path can be longer than a Unix socket path holds), then listens on the
/// stream one; reports each step and whether a file was made.
#[cfg(feature = "test-support")]
pub fn bind_in_scratch(scratch: &str) -> String {
    use std::ffi::CString;
    type BindAt = unsafe extern "C" fn(
        libc::c_int,
        libc::c_int,
        *const libc::sockaddr,
        libc::socklen_t,
    ) -> libc::c_int;
    let Ok(dir) = CString::new(scratch) else {
        return "unix-bind-scratch no scratch".into();
    };
    // SAFETY: a NUL-terminated path.
    let dfd = unsafe {
        libc::open(
            dir.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dfd < 0 {
        return format!("unix-bind-scratch open={}", errno_name(errno()));
    }
    // SAFETY: the descriptor was just opened and is owned here.
    let dfd = unsafe { OwnedFd::from_raw_fd(dfd) };
    // SAFETY: looks a symbol up by its NUL-terminated name.
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"bindat".as_ptr()) };
    if sym.is_null() {
        return "unix-bind-scratch no bindat".into();
    }
    // SAFETY: libSystem's bindat(2) has this signature.
    let bindat: BindAt = unsafe { std::mem::transmute::<*mut libc::c_void, BindAt>(sym) };
    let mut line = String::from("unix-bind-scratch");
    for (kind, name) in [(libc::SOCK_STREAM, "s"), (libc::SOCK_DGRAM, "d")] {
        let s = match new_socket(libc::AF_UNIX, kind) {
            Ok(s) => s,
            Err(e) => {
                line.push_str(&format!(" {name}-socket={}", errno_name(e)));
                continue;
            }
        };
        let Some(addr) = Addr::unix(name) else {
            continue;
        };
        // SAFETY: open descriptors and a complete address.
        let r = unsafe { bindat(dfd.as_raw_fd(), s.as_raw_fd(), addr.ptr(), addr.len) };
        let bound = match called(r) {
            Tried::Failed(e) => errno_name(e),
            _ => "ok".into(),
        };
        line.push_str(&format!(" {name}-bind={bound}"));
        if kind == libc::SOCK_STREAM {
            // SAFETY: listen on the socket just made.
            let r = unsafe { libc::listen(s.as_raw_fd(), 1) };
            let listened = match called(r) {
                Tried::Failed(e) => errno_name(e),
                _ => "ok".into(),
            };
            line.push_str(&format!(" {name}-listen={listened}"));
        }
        let Ok(c) = CString::new(name) else { continue };
        // SAFETY: an all-zero stat is a valid value to be overwritten.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: an open folder, a NUL-terminated name, a writable stat.
        let r = unsafe {
            libc::fstatat(
                dfd.as_raw_fd(),
                c.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        let node = if r == 0 {
            "made".to_owned()
        } else {
            match errno() {
                libc::ENOENT => "absent".to_owned(),
                e => errno_name(e),
            }
        };
        line.push_str(&format!(" {name}-file={node}"));
    }
    line
}
