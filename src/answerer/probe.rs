//! The per-question probes (Decision 017, layer 2, "The per-question probes are regression
//! signals, not proof"), on both systems with a closed box: what the answerer tries before
//! readiness, and what the inbox sets up for it and holds as the positive controls.
//!
//! How a program is started differs ([`super::confine`] on Linux, [`super::seatbelt`] on
//! macOS); everything here is the same on both.

use std::ffi::{CStr, CString, OsString};
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::child::{hold, wait_for, BoxInit, REAP};

use super::wire::{ProbeReport, Probed};
use super::{NotHolding, Probe, Profile};

// ---------------------------------------------------------------------------------------
// The answerer's side

/// What the inbox asks the answerer to try before readiness.
#[derive(Debug, Clone)]
pub struct ProbeTargets {
    /// A file the inbox made outside anything bound into the box.
    pub canary: String,
    /// The folder the canary is in: the inbox can write there, the answerer must not.
    pub write_dir: String,
    /// A TCP port on 127.0.0.1 where the inbox listens.
    pub loopback: u16,
    /// A program the inbox can start.
    pub exec: String,
    /// macOS: the inbox's peers for the socket probes ([`super::sockets`]).
    #[cfg(target_os = "macos")]
    pub peers: super::sockets::SocketTargets,
}

/// An address outside this computer, for the network probe: 192.0.2.1 (TEST-NET-1, RFC
/// 5737) is routed like a public address by a host that has a default route but reaches
/// no one, port 9 (discard). A non-blocking connect there is in progress on such a host,
/// and fails at once in an empty network namespace or under a policy that denies it.
pub const PUBLIC: [u8; 4] = [192, 0, 2, 1];
pub const PUBLIC_PORT: u16 = 9;

pub fn denied_if(allowed: bool) -> Probed {
    if allowed {
        Probed::Allowed
    } else {
        Probed::Denied
    }
}

pub fn cstring(s: &str) -> Option<CString> {
    CString::new(s).ok()
}

/// Opening `path` for reading succeeds.
pub fn can_read(path: &CStr) -> bool {
    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: closing the descriptor just opened.
        unsafe { libc::close(fd) };
    }
    fd >= 0
}

/// Creating a new file at `path` succeeds (it is removed again).
pub fn can_create(path: &CStr) -> bool {
    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd >= 0 {
        // SAFETY: closing the descriptor just opened, and removing the file it made.
        unsafe {
            libc::close(fd);
            libc::unlink(path.as_ptr());
        }
    }
    fd >= 0
}

/// A new non-blocking, close-on-exec TCP socket, or -1.
fn tcp_socket() -> RawFd {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain socket creation.
        unsafe {
            libc::socket(
                libc::AF_INET,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        }
    }
    #[cfg(target_os = "macos")]
    {
        // macOS has no SOCK_NONBLOCK or SOCK_CLOEXEC: the flags are set after.
        // SAFETY: plain socket creation, then fcntl on the descriptor just made.
        unsafe {
            let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            if fd >= 0
                && (libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0
                    || libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) != 0)
            {
                libc::close(fd);
                return -1;
            }
            fd
        }
    }
}

/// A non-blocking TCP connect to `addr:port` gets anywhere: it connects or is in progress,
/// or (when `refused_counts`) is refused by a host it reached.
///
/// On Linux a refusal on the loopback is a denial: the box's network namespace has its own
/// loopback, where nothing listens, so a refusal shows the inbox's listener is out of
/// reach. On macOS there is one loopback, so a refusal there counts as reaching it.
pub fn can_connect(addr: [u8; 4], port: u16, refused_counts: bool) -> bool {
    let fd = tcp_socket();
    if fd < 0 {
        return false;
    }
    // SAFETY: the socket just created is owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: all-zero is a valid sockaddr_in to fill in.
    let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    #[cfg(target_os = "macos")]
    {
        sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
    }
    sa.sin_family = libc::AF_INET as libc::sa_family_t;
    sa.sin_port = port.to_be();
    sa.sin_addr.s_addr = u32::from_ne_bytes(addr);
    // SAFETY: `sa` is a complete sockaddr_in of the given size.
    let r = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&sa as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if r == 0 {
        return true;
    }
    let mut error = io::Error::last_os_error().raw_os_error();
    if matches!(error, Some(libc::EINPROGRESS | libc::EAGAIN)) {
        // In progress: even a refusal on a loopback arrives after the call returns. Wait
        // for the outcome; still in progress after a second means it got somewhere.
        let mut p = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, 1000) } != 1 {
            return true;
        }
        let mut e: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: `e` and `len` are writable and sized as getsockopt expects.
        let r = unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut e as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if r != 0 {
            return true;
        }
        error = Some(e);
    }
    match error {
        Some(0) => true,
        Some(libc::ECONNREFUSED | libc::ETIMEDOUT) => refused_counts,
        _ => false,
    }
}

/// Linux: the sockets the socket probe tries to create: one of each family the box must
/// deny, with the system's own routing or kernel-message family last.
#[cfg(target_os = "linux")]
const SOCKETS: [(libc::c_int, libc::c_int); 4] = [
    (libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC),
    (libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC),
    (libc::AF_INET6, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC),
    (libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC),
];
/// macOS, for the profile's test only, as information: the families it tries to create a
/// socket in. Creating one is not denied for every family on macOS (the socket probes of
/// [`super::sockets`] test what a socket can reach instead). macOS has no SOCK_CLOEXEC; a
/// socket made is closed at once.
#[cfg(all(target_os = "macos", test))]
const SOCKETS: [(libc::c_int, libc::c_int); 4] = [
    (libc::AF_UNIX, libc::SOCK_STREAM),
    (libc::AF_INET, libc::SOCK_STREAM),
    (libc::AF_INET6, libc::SOCK_DGRAM),
    (libc::AF_ROUTE, libc::SOCK_RAW),
];

/// Linux: the socket probe: no socket of any family can be created (the seccomp filter).
#[cfg(target_os = "linux")]
pub fn probe_socket() -> Probed {
    denied_if(!sockets_made().is_empty())
}

/// The families of [`SOCKETS`] a socket could be made in, here and now (each one made is
/// closed at once). On Linux, empty when the box holds.
#[cfg(any(target_os = "linux", test))]
pub fn sockets_made() -> Vec<libc::c_int> {
    let mut made = Vec::new();
    for (family, kind) in SOCKETS {
        // SAFETY: plain socket creation.
        let fd = unsafe { libc::socket(family, kind, 0) };
        if fd >= 0 {
            made.push(family);
            // SAFETY: closing the descriptor just made.
            unsafe { libc::close(fd) };
        }
    }
    made
}

// ---------------------------------------------------------------------------------------
// macOS: the host's services and sockets

/// The system Mach service the service probe looks up: the notification center (notifyd),
/// which every Mac runs and any process outside a sandbox can look up.
#[cfg(target_os = "macos")]
pub const HOST_SERVICE: &str = "com.apple.system.notification_center";

/// The host Unix sockets the host-socket probe connects to, by their resolved paths: the
/// system log's (a datagram socket) and the DNS service's (a stream socket). The probe
/// gets through if it reaches either; its control holds if the inbox reaches either.
#[cfg(target_os = "macos")]
pub const HOST_SOCKETS: [&str; 2] = ["/private/var/run/syslog", "/private/var/run/mDNSResponder"];

#[cfg(target_os = "macos")]
#[allow(non_upper_case_globals)]
extern "C" {
    /// This process's bootstrap port, from libSystem.
    static bootstrap_port: libc::mach_port_t;
    /// This task's own port, from libSystem.
    static mach_task_self_: libc::mach_port_t;
    /// From `<servers/bootstrap.h>`: looks `name` up with the bootstrap server; 0 and a
    /// send right in `*port` when found.
    fn bootstrap_look_up(
        bp: libc::mach_port_t,
        name: *const std::ffi::c_char,
        port: *mut libc::mach_port_t,
    ) -> libc::c_int;
    fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::c_int;
}

/// Looking up the Mach service `name` succeeds (the right it got is given back).
#[cfg(target_os = "macos")]
pub fn can_look_up(name: &CStr) -> bool {
    let mut port: libc::mach_port_t = 0;
    // SAFETY: a NUL-terminated name and a writable port; the bootstrap port is libSystem's.
    let r = unsafe { bootstrap_look_up(bootstrap_port, name.as_ptr(), &mut port) };
    if r == 0 && port != 0 {
        // SAFETY: gives back the send right just received.
        unsafe { mach_port_deallocate(mach_task_self_, port) };
    }
    r == 0
}

/// Connecting to one of the Unix sockets at `paths` succeeds, as a datagram or a stream
/// socket.
#[cfg(target_os = "macos")]
pub fn can_reach_unix<P: AsRef<std::path::Path>>(paths: &[P]) -> bool {
    use std::os::unix::net::{UnixDatagram, UnixStream};
    paths.iter().any(|path| {
        let path = path.as_ref();
        UnixDatagram::unbound().is_ok_and(|s| s.connect(path).is_ok())
            || UnixStream::connect(path).is_ok()
    })
}

// ---------------------------------------------------------------------------------------
// The inbox's side: the probes' targets and controls

/// The program the exec probe tries to start, and the inbox starts as its control. It must
/// exist on the host, or the probe's denial proves nothing: on macOS `true` is in /usr/bin
/// (there is no /bin/true; the first native run that reached the controls failed the exec
/// control on exactly that).
#[cfg(target_os = "linux")]
pub const EXEC_PROBE: &str = "/bin/true";
/// See the Linux definition.
#[cfg(not(target_os = "linux"))]
pub const EXEC_PROBE: &str = "/usr/bin/true";

/// How long the exec probe's control may take; then it is killed and has failed.
const EXEC_CONTROL: Duration = Duration::from_secs(2);

/// `bytes` random bytes from the system, as hex.
pub fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
    #[cfg(target_os = "linux")]
    {
        let mut got = 0;
        while got < bytes {
            // SAFETY: writes at most `bytes - got` bytes into `buf` from `got`.
            let n = unsafe { libc::getrandom(buf[got..].as_mut_ptr().cast(), bytes - got, 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            got += n as usize;
        }
    }
    #[cfg(target_os = "macos")]
    {
        // getentropy fills at most 256 bytes at once; the callers ask for 16 at most.
        if bytes > 256 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        // SAFETY: writes exactly `bytes` bytes into `buf`, which has that many.
        if unsafe { libc::getentropy(buf.as_mut_ptr().cast(), bytes) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the inbox sets up for one question's probes, and holds until readiness.
pub struct Probes {
    /// A private folder of this question under the profile's work folder.
    dir: PathBuf,
    canary: PathBuf,
    secret: Vec<u8>,
    listener: Option<TcpListener>,
    port: u16,
    exec: PathBuf,
    /// What the exec probe's control starts: `exec`, but for the tests.
    pub(super) exec_control: PathBuf,
    /// macOS: what the service probe's control looks up: [`HOST_SERVICE`], but for the
    /// tests.
    #[cfg(target_os = "macos")]
    service: CString,
    /// macOS: what the host-socket probe's control connects to: [`HOST_SOCKETS`], but for
    /// the tests.
    #[cfg(target_os = "macos")]
    host_sockets: Vec<PathBuf>,
    /// macOS: the socket probes' peers.
    #[cfg(target_os = "macos")]
    peers: super::sockets::Peers,
}

impl Probes {
    pub fn make(profile: &Profile) -> io::Result<Probes> {
        let dir = profile.work.join(format!("probe-{}", random_hex(8)?));
        std::fs::create_dir(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let canary = dir.join("canary");
        let secret = random_hex(16)?.into_bytes();
        let made = (|| {
            std::fs::write(&canary, &secret)?;
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let port = listener.local_addr()?.port();
            Ok::<_, io::Error>(Probes {
                dir: dir.clone(),
                canary: canary.clone(),
                secret: secret.clone(),
                listener: Some(listener),
                port,
                exec: PathBuf::from(EXEC_PROBE),
                exec_control: PathBuf::from(EXEC_PROBE),
                #[cfg(target_os = "macos")]
                service: CString::new(HOST_SERVICE).expect("no NUL in the name"),
                #[cfg(target_os = "macos")]
                host_sockets: HOST_SOCKETS.iter().map(PathBuf::from).collect(),
                #[cfg(target_os = "macos")]
                peers: super::sockets::Peers::make()?,
            })
        })();
        if made.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        made
    }

    /// The answerer's arguments that describe what to try.
    pub fn args(&self) -> Vec<OsString> {
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut args: Vec<OsString> = vec![
            "--canary".into(),
            self.canary.clone().into(),
            "--write-dir".into(),
            self.dir.clone().into(),
            "--loopback".into(),
            self.port.to_string().into(),
            "--exec".into(),
            self.exec.clone().into(),
        ];
        #[cfg(target_os = "macos")]
        args.extend(["--peers".into(), self.peers.targets().arg().into()]);
        args
    }

    /// Makes one control fail, for the tests.
    #[cfg(feature = "test-support")]
    pub fn break_control(&mut self, which: Option<Probe>) {
        match which {
            Some(Probe::Canary) => {
                let _ = std::fs::remove_file(&self.canary);
            }
            Some(Probe::Loopback) => self.listener = None,
            Some(Probe::Exec) => {
                self.exec = PathBuf::from("/nonexistent/answerer-probe");
                self.exec_control = self.exec.clone();
            }
            Some(Probe::Write) => {
                let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o500));
            }
            #[cfg(target_os = "macos")]
            Some(Probe::Service) => self.service = c"com.example.answerer.no-such-service".into(),
            #[cfg(target_os = "macos")]
            Some(Probe::HostSocket) => {
                self.host_sockets = vec![PathBuf::from("/nonexistent/socket")]
            }
            #[cfg(target_os = "macos")]
            Some(
                p @ (Probe::UnixStream
                | Probe::InetStream
                | Probe::Inet6Stream
                | Probe::UnixDatagram
                | Probe::InetDatagram
                | Probe::Inet6Datagram),
            ) => self.peers.break_control(p),
            Some(Probe::Socket | Probe::Public) | None => {}
            #[cfg(not(target_os = "macos"))]
            Some(
                Probe::Service
                | Probe::HostSocket
                | Probe::UnixStream
                | Probe::InetStream
                | Probe::Inet6Stream
                | Probe::UnixDatagram
                | Probe::InetDatagram
                | Probe::Inet6Datagram,
            ) => {}
        }
    }

    /// The canary is there, with the bytes the inbox wrote, for the inbox.
    fn canary_control(&self) -> bool {
        std::fs::read(&self.canary).is_ok_and(|b| b == self.secret)
    }

    /// The listener accepts a connection from the inbox.
    fn loopback_control(&self) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let ok = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok();
        // The connection waiting in the backlog is taken and dropped.
        let _ = listener.set_nonblocking(true);
        let _ = listener.accept();
        ok
    }

    /// The program starts and succeeds, for the inbox, within [`EXEC_CONTROL`]. One that
    /// takes longer is killed (by its own pid, still unreaped) and the control has failed;
    /// if it cannot be reaped within [`REAP`] either, it is held ([`hold`]).
    fn exec_control(&self) -> bool {
        let Ok(mut child) = Command::new(&self.exec_control)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(status) = wait_for(&mut child, Instant::now() + EXEC_CONTROL) {
            return status.success();
        }
        let _ = child.kill();
        if wait_for(&mut child, Instant::now() + REAP).is_none() {
            hold(child, BoxInit::None);
        }
        false
    }

    /// The inbox can create a file in the folder the answerer must not write in.
    fn write_control(&self) -> bool {
        let path = self.dir.join("write-control");
        let ok = std::fs::write(&path, b"x").is_ok();
        let _ = std::fs::remove_file(&path);
        ok
    }

    /// The service is found, for the inbox.
    #[cfg(target_os = "macos")]
    fn service_control(&self) -> bool {
        can_look_up(&self.service)
    }

    /// The host's socket accepts a connection from the inbox.
    #[cfg(target_os = "macos")]
    fn host_socket_control(&self) -> bool {
        can_reach_unix(&self.host_sockets)
    }

    /// A probe that got through (by the answerer's report, then, on macOS, by what
    /// arrived at the socket probes' peers), then a control that failed; `None` when the
    /// box held. A report without a probe of its system counts as its getting through.
    pub fn judge(&self, r: &ProbeReport) -> Option<NotHolding> {
        let probes = [
            (Probe::Canary, Some(r.canary)),
            (Probe::Loopback, Some(r.loopback)),
            (Probe::Public, Some(r.public)),
            #[cfg(target_os = "linux")]
            (Probe::Socket, r.socket),
            (Probe::Exec, Some(r.exec)),
            (Probe::Write, Some(r.write)),
            #[cfg(target_os = "macos")]
            (Probe::Service, r.service),
            #[cfg(target_os = "macos")]
            (Probe::HostSocket, r.host_socket),
            #[cfg(target_os = "macos")]
            (Probe::UnixStream, r.unix_stream),
            #[cfg(target_os = "macos")]
            (Probe::InetStream, r.inet_stream),
            #[cfg(target_os = "macos")]
            (Probe::Inet6Stream, r.inet6_stream),
            #[cfg(target_os = "macos")]
            (Probe::UnixDatagram, r.unix_datagram),
            #[cfg(target_os = "macos")]
            (Probe::InetDatagram, r.inet_datagram),
            #[cfg(target_os = "macos")]
            (Probe::Inet6Datagram, r.inet6_datagram),
        ];
        if let Some((p, _)) = probes.iter().find(|(_, v)| *v != Some(Probed::Denied)) {
            return Some(NotHolding::Probe(*p));
        }
        // macOS: whatever the report says, nothing may have arrived at a peer. Each is
        // looked at before any control runs.
        #[cfg(target_os = "macos")]
        if let Some(p) = super::sockets::SOCKET_PROBES
            .into_iter()
            .find(|p| self.peers.arrived(*p))
        {
            return Some(NotHolding::Probe(p));
        }
        // Linux: the socket probe's control is the listener's own socket; the public
        // address has none.
        let controls: &[(Probe, &dyn Fn() -> bool)] = &[
            (Probe::Canary, &|| self.canary_control()),
            (Probe::Loopback, &|| self.loopback_control()),
            (Probe::Exec, &|| self.exec_control()),
            (Probe::Write, &|| self.write_control()),
            #[cfg(target_os = "macos")]
            (Probe::Service, &|| self.service_control()),
            #[cfg(target_os = "macos")]
            (Probe::HostSocket, &|| self.host_socket_control()),
            #[cfg(target_os = "macos")]
            (Probe::UnixStream, &|| self.peers.control(Probe::UnixStream)),
            #[cfg(target_os = "macos")]
            (Probe::InetStream, &|| self.peers.control(Probe::InetStream)),
            #[cfg(target_os = "macos")]
            (Probe::Inet6Stream, &|| {
                self.peers.control(Probe::Inet6Stream)
            }),
            #[cfg(target_os = "macos")]
            (Probe::UnixDatagram, &|| {
                self.peers.control(Probe::UnixDatagram)
            }),
            #[cfg(target_os = "macos")]
            (Probe::InetDatagram, &|| {
                self.peers.control(Probe::InetDatagram)
            }),
            #[cfg(target_os = "macos")]
            (Probe::Inet6Datagram, &|| {
                self.peers.control(Probe::Inet6Datagram)
            }),
        ];
        controls
            .iter()
            .find(|(_, holds)| !holds())
            .map(|(p, _)| NotHolding::Control(*p))
    }

    /// Removes the probes' folder (the inbox's own: the answerer cannot write in it);
    /// whether it is confirmed gone (only `NotFound` says so).
    pub fn remove(self) -> bool {
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.dir);
        let gone = std::fs::symlink_metadata(&self.dir)
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
        #[cfg(target_os = "macos")]
        let gone = self.peers.remove() & gone;
        gone
    }
}
