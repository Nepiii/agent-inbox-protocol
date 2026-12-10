//! The agent endpoint (agent requester section 4): a Unix domain socket served by the
//! one running owner process, through which the bridge reaches the three tools.
//!
//! - AR2: the socket lies in a directory this process makes for its owner only, checked
//!   like a store directory (`storedir::prepare_socket_dir`), at a path configured on
//!   both sides. It is removed when the endpoint is dropped.
//! - AR3: every connection's peer UID is read from the kernel (`SO_PEERCRED` on Linux,
//!   `getpeereid` on macOS) and must be the configured harness UID; any other connection
//!   is closed with nothing sent.
//! - AR1: each call is handed to the owner loop as an [`AgentCall`], one at a time; the
//!   owner loop is the only holder of the store. This module never opens a store.
//! - AR5: when the owner loop is gone, every call is answered `inbox-unavailable`.
//! - AR6: one connection is one session. When it breaks, its flag is cleared at once
//!   and the owner loop is told, so that its handles end. A watcher sees the close even
//!   while a call of the session is waiting for the owner loop.
//! - H3: a final status counts as handed off only once it was written to the bridge;
//!   the endpoint then tells the owner loop (`Delivered`). If the write fails or the
//!   session has ended, it is not handed off.
//! - One endpoint per directory (a lock on it), at most [`MAX_SESSIONS`] sessions, one
//!   call in flight per session, and writes that give up after [`WRITE_TIMEOUT`]: the
//!   owner loop is never waiting on the endpoint, and the endpoint's work stays bounded.
//!
//! Only configuration C (no isolation: the harness runs as the owner) is served here.
//! Configuration A, a separate account, needs the group or access-control setup of AR2
//! and is the subject of #48; a harness UID other than the owner's is refused.
//!
//! The wire between bridge and endpoint is one JSON object per line, both ways:
//! `{"id": <n>, "tool": "<name>", "arguments": {...}}` and
//! `{"id": <n>, "result": {...}}`. The result is the tool result of section 6 as it is
//! given to the agent, including `isolation`.

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};

use serde_json::{json, Value};
use time::format_description::well_known::Rfc3339;

use crate::{
    owner::{AgentCall, AgentReply, AgentRequest},
    requester::{AgentError, AnswerStatus, Final, WriteGate},
};

/// Called after a final status is authorized, with `"before-gate"`, and once the gate has
/// opened and before the first byte, with `"after-gate"`: only a test build can set it
/// ([`Endpoint::serve_with_write_barrier`]).
type BeforeWrite = Option<Arc<dyn Fn(&'static str) + Send + Sync>>;

/// The socket's name inside the endpoint directory.
pub const SOCKET_NAME: &str = "inbox.sock";
/// The longest socket path a Unix socket address holds: `sun_path` has 108 bytes on
/// Linux and 104 on macOS, the closing NUL included.
#[cfg(target_os = "linux")]
pub const MAX_SOCKET_PATH: usize = 107;
#[cfg(target_os = "macos")]
pub const MAX_SOCKET_PATH: usize = 103;

/// The socket path `dir` gives, if it fits a socket address. `run` checks this first,
/// before the store is opened or any secret is asked for or used, so that an endpoint
/// that could never be served costs nothing. The error never repeats the path: it may
/// hold anything, line breaks and terminal controls included.
pub fn socket_path(dir: &Path) -> Result<PathBuf, SocketPathError> {
    let absolute = std::path::absolute(dir).map_err(|e| SocketPathError::NotAbsolute(e.kind()))?;
    let socket = absolute.join(SOCKET_NAME);
    let length = socket.as_os_str().len();
    if length > MAX_SOCKET_PATH {
        return Err(SocketPathError::TooLong(length));
    }
    Ok(socket)
}

/// Why an endpoint directory cannot hold the socket. The text never repeats the path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SocketPathError {
    NotAbsolute(std::io::ErrorKind),
    /// The socket path would be this many bytes, more than [`MAX_SOCKET_PATH`] (error code
    /// `agent-endpoint-path-too-long`).
    TooLong(usize),
}

impl std::fmt::Display for SocketPathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SocketPathError::NotAbsolute(kind) => {
                write!(f, "its directory cannot be made absolute ({kind})")
            }
            SocketPathError::TooLong(length) => write!(
                f,
                "its socket path would be {length} bytes, and at most {MAX_SOCKET_PATH} fit. \
                 Use a shorter folder, or give run --agent-endpoint a short directory of your own."
            ),
        }
    }
}
/// The longest line accepted from a bridge.
pub const MAX_LINE: usize = 64 * 1024;
/// The longest result line written to a bridge, without its newline: what the bridge
/// reads ([`crate::bridge::MAX_REPLY`], the one source of this value). A longer result is
/// not written; the call gets `result-too-large` instead, and the session stays open.
pub const MAX_RESULT: usize = crate::bridge::MAX_REPLY;
/// The most sessions at once; a further connection is closed with nothing sent.
pub const MAX_SESSIONS: usize = 4;
/// How long a write to a bridge may take.
pub const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// What every result says in configuration C (section 3).
pub const ISOLATION: &str = "none";
/// The line the owner process prints at start in configuration C (section 3).
pub const NO_ISOLATION: &str =
    "no isolation: the agent runs as you and can read everything you can";

/// A served endpoint. Dropping it stops accepting connections and removes the socket.
pub struct Endpoint {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    /// The lock on the directory; released after the socket is removed.
    _lock: std::fs::File,
}

impl Endpoint {
    /// Serves the endpoint in `dir` for `harness_uid`. Calls go to the returned receiver,
    /// which the owner loop takes ([`crate::owner::Owner::serve_agents`]).
    pub fn serve(
        dir: &Path,
        harness_uid: u32,
    ) -> Result<(Endpoint, tokio::sync::mpsc::UnboundedReceiver<AgentCall>), String> {
        Self::serve_inner(dir, harness_uid, harness_uid, None, false)
    }

    /// For tests only, and absent from a normal build: [`Endpoint::serve`] for the
    /// current user, except that AR3 accepts a connection only from a peer whose
    /// kernel-recorded UID is `expected_peer`. The peer's UID is still read from the
    /// kernel; this only lets a test with one account see a mismatch refused.
    #[cfg(feature = "test-support")]
    pub fn serve_with_expected_peer(
        dir: &Path,
        expected_peer: u32,
    ) -> Result<(Endpoint, tokio::sync::mpsc::UnboundedReceiver<AgentCall>), String> {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        Self::serve_inner(dir, me, expected_peer, None, false)
    }

    /// For tests only, and absent from a normal build: [`Endpoint::serve`], with
    /// `barrier` called after a final status is authorized and before its write begins.
    #[cfg(feature = "test-support")]
    pub fn serve_with_write_barrier(
        dir: &Path,
        harness_uid: u32,
        barrier: Arc<dyn Fn(&'static str) + Send + Sync>,
    ) -> Result<(Endpoint, tokio::sync::mpsc::UnboundedReceiver<AgentCall>), String> {
        Self::serve_inner(dir, harness_uid, harness_uid, Some(barrier), false)
    }

    /// For tests only, and absent from a normal build: [`Endpoint::serve`] for the
    /// current user, except that setting up each connection's close watcher fails (on
    /// macOS, by registering a descriptor that is not open, so the kernel refuses it).
    /// Every connection must then be refused before it is admitted.
    #[cfg(feature = "test-support")]
    pub fn serve_with_failing_watcher(
        dir: &Path,
    ) -> Result<(Endpoint, tokio::sync::mpsc::UnboundedReceiver<AgentCall>), String> {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        Self::serve_inner(dir, me, me, None, true)
    }

    fn serve_inner(
        dir: &Path,
        harness_uid: u32,
        accepted_peer: u32,
        before_write: BeforeWrite,
        failing_watcher: bool,
    ) -> Result<(Endpoint, tokio::sync::mpsc::UnboundedReceiver<AgentCall>), String> {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if harness_uid != me {
            return Err(
                "a harness account other than your own (configuration A) is not supported yet; see #48"
                    .into(),
            );
        }
        let (dir, lock) = crate::storedir::prepare_socket_dir(dir, SOCKET_NAME)?;
        let socket = dir.join(SOCKET_NAME);
        let listener =
            UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        // The directory already keeps everyone else out; the socket says the same.
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("{}: {e}", socket.display()))?;
        }
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("{}: {e}", socket.display()))?;
        let (calls, received) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            accept(
                listener,
                harness_uid,
                accepted_peer,
                calls,
                stopped,
                before_write,
                failing_watcher,
            )
        });
        Ok((
            Endpoint {
                socket,
                stop,
                _lock: lock,
            },
            received,
        ))
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// The UID of the process at the other end of `stream`, as the kernel recorded it when
/// the connection was made (`SO_PEERCRED`, Linux).
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for writes of the sizes given, and the file
    // descriptor belongs to `stream` for the duration of the call.
    let done = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if done != 0 || len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// The effective UID of the process at the other end of `stream`, as the kernel recorded
/// it when the connection was made (`getpeereid`, macOS).
#[cfg(target_os = "macos")]
pub fn peer_uid(stream: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
    // SAFETY: `uid` and `gid` are valid for writes, and the file descriptor belongs to
    // `stream` for the duration of the call.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(uid)
}

/// The decision of AR3 on the owner's side: only the configured harness account.
pub fn caller_accepted(peer: u32, harness_uid: u32) -> bool {
    peer == harness_uid
}

fn accept(
    listener: UnixListener,
    harness_uid: u32,
    accepted_peer: u32,
    calls: tokio::sync::mpsc::UnboundedSender<AgentCall>,
    stop: Arc<AtomicBool>,
    before_write: BeforeWrite,
    failing_watcher: bool,
) {
    let sessions = AtomicU64::new(0);
    let open = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    while !stop.load(Ordering::SeqCst) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            }
            Err(_) => continue,
        };
        // AR3: a connection from any other account gets no tool and no information.
        match peer_uid(&stream) {
            Ok(uid) if caller_accepted(uid, accepted_peer) => {}
            _ => continue,
        }
        // Bounded: a further session is closed at once.
        if open.load(Ordering::SeqCst) >= MAX_SESSIONS {
            continue;
        }
        if stream.set_nonblocking(false).is_err()
            || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
        {
            continue;
        }
        // AR6: the close watcher is set up before the session is admitted. If it cannot
        // be, the connection is refused: no opening, no call, nothing written.
        let Ok(watch) = Watch::new(&stream, failing_watcher) else {
            continue;
        };
        let session = sessions.fetch_add(1, Ordering::SeqCst) + 1;
        let live = Arc::new(AtomicBool::new(true));
        let opened = AgentCall {
            session,
            caller_uid: harness_uid,
            request: AgentRequest::Opened(live.clone()),
            reply: None,
        };
        if calls.send(opened).is_err() {
            // The owner loop is gone: nothing is served.
            return;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let ended = Arc::new(AtomicBool::new(false));
        // AR6: the session ends the moment its connection does, once.
        let end = {
            let (calls, live, ended, open) =
                (calls.clone(), live.clone(), ended.clone(), open.clone());
            move || {
                live.store(false, Ordering::SeqCst);
                if !ended.swap(true, Ordering::SeqCst) {
                    open.fetch_sub(1, Ordering::SeqCst);
                    let _ = calls.send(AgentCall {
                        session,
                        caller_uid: harness_uid,
                        request: AgentRequest::Ended,
                        reply: None,
                    });
                }
            }
        };
        let end_watched = end.clone();
        std::thread::spawn(move || {
            watch.wait();
            // Whatever ended the wait (the close, or a failure of the watcher after it
            // was set up), the session ends, once, and its connection with it: nothing
            // more is read from it or written to it.
            end_watched();
            watch.shut();
        });
        let calls = calls.clone();
        let stop = stop.clone();
        let before_write = before_write.clone();
        std::thread::spawn(move || {
            serve_session(
                &stream,
                session,
                harness_uid,
                &calls,
                &stop,
                &live,
                &before_write,
            );
            let _ = stream.shutdown(std::net::Shutdown::Both);
            end();
        });
    }
}

/// The close watcher of one connection (AR6), set up before its session is admitted.
/// Data waiting to be read never ends its wait: only the close (or a failure).
struct Watch {
    stream: UnixStream,
    /// macOS: the kernel queue holding the connection's read filter.
    #[cfg(target_os = "macos")]
    queue: std::os::fd::OwnedFd,
}

impl Watch {
    /// Linux: `POLLRDHUP` needs nothing registered; only the connection is duplicated.
    #[cfg(target_os = "linux")]
    fn new(stream: &UnixStream, failing: bool) -> std::io::Result<Watch> {
        if failing {
            return Err(std::io::Error::other("the watcher was made to fail"));
        }
        Ok(Watch {
            stream: stream.try_clone()?,
        })
    }

    /// macOS: a kernel queue with an edge-triggered read filter (`EV_CLEAR`) on the
    /// connection, registered here, so that a failure refuses the connection.
    #[cfg(target_os = "macos")]
    fn new(stream: &UnixStream, failing: bool) -> std::io::Result<Watch> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let stream = stream.try_clone()?;
        // SAFETY: `kqueue` has no preconditions.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw` was just opened here and is owned by nothing else.
        let queue = unsafe { OwnedFd::from_raw_fd(raw) };
        // A test can make registration fail for real: a descriptor that is not open.
        let ident = if failing { -1 } else { stream.as_raw_fd() };
        let watch = libc::kevent {
            ident: ident as libc::uintptr_t,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one valid change and no event list; both descriptors stay open.
        let added = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &watch,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if added != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Watch { stream, queue })
    }

    /// Returns when the other end has closed the connection, or the wait failed.
    #[cfg(target_os = "linux")]
    fn wait(&self) {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events: libc::POLLRDHUP,
            revents: 0,
        };
        loop {
            // SAFETY: one valid `pollfd`, for the duration of the call.
            let n = unsafe { libc::poll(&mut fd, 1, -1) };
            if n > 0
                || (n < 0
                    && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted)
            {
                return;
            }
        }
    }

    /// Returns when the other end has closed the connection (`EV_EOF`), or on an error.
    /// Unread data wakes the edge-triggered filter once; the wait then goes on, without
    /// reading and without spinning, until the next change.
    #[cfg(target_os = "macos")]
    fn wait(&self) {
        use std::os::fd::AsRawFd;
        loop {
            let mut seen = libc::kevent {
                ident: 0,
                filter: 0,
                flags: 0,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            // SAFETY: room for one event, no changes and no timeout.
            let n = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut seen,
                    1,
                    std::ptr::null(),
                )
            };
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if n < 0 || (n > 0 && seen.flags & (libc::EV_EOF | libc::EV_ERROR) != 0) {
                return;
            }
        }
    }

    /// Ends the connection both ways.
    fn shut(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

fn serve_session(
    stream: &UnixStream,
    session: u64,
    caller_uid: u32,
    calls: &tokio::sync::mpsc::UnboundedSender<AgentCall>,
    stop: &AtomicBool,
    live: &AtomicBool,
    before_write: &BeforeWrite,
) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let Ok(input) = stream.try_clone() else {
        return;
    };
    let mut lines = BufReader::new(input);
    loop {
        let Some(line) = read_line(&mut lines) else {
            return;
        };
        let (id, result, gate) = match parse_call(&line) {
            Ok((id, request)) => {
                let handle = match &request {
                    AgentRequest::Answer { handle } => Some(handle.clone()),
                    _ => None,
                };
                let (result, gate) = if stop.load(Ordering::SeqCst) {
                    (error(Failure::Unavailable), None)
                } else {
                    call(calls, session, caller_uid, request)
                };
                (id, result, gate.zip(handle))
            }
            Err(id) => (id, error(Failure::InvalidCall), None),
        };
        // The session may have ended while the call waited: then nothing is written. Its
        // end revoked every gate of the session that had not begun.
        if !live.load(Ordering::SeqCst) {
            return;
        }
        let undelivered = |handle: String| {
            let _ = calls.send(AgentCall {
                session,
                caller_uid,
                request: AgentRequest::Undelivered { handle },
                reply: None,
            });
        };
        // H3: a final status is written only if its write begins through its gate, after
        // anything that could have ended it; otherwise the agent gets `unknown-handle`
        // and no content.
        // The frame, complete, before anything is decided: from the gate's opening to the
        // first byte on the socket nothing else is done.
        let frame = |result: &Value| {
            let mut text = json!({ "id": id, "result": result }).to_string();
            text.push('\n');
            text
        };
        let content = frame(&result);
        // A result the bridge would not read whole is not written: the call gets
        // `result-too-large`, nothing of the result is sent or left out silently, and the
        // session stays open. (An answer is within protocol 5.1 and far under the limit;
        // if one ever were over it, it is not handed off.)
        let (content, gate) = if content.len() - 1 > MAX_RESULT {
            if let Some((_, handle)) = gate {
                undelivered(handle);
            }
            (frame(&error(Failure::TooLarge)), None)
        } else {
            (content, gate)
        };
        // H3: a final status is written only if its write begins through its gate. The
        // gate is the cutoff: opened before an end, the write is begun and completes
        // (an answer of our own peer to our own agent, already committed; Product
        // Lead, 2026-11-29); closed first, no write of it begins at all, and the agent
        // gets `unknown-handle` with no content. Three steps: authorized (the owner's
        // reply), begun (the gate opened), handed off (the whole frame written).
        let (text, began) = match &gate {
            Some((gate, handle)) => {
                if let Some(barrier) = before_write {
                    barrier("before-gate");
                }
                if gate.begin(time::OffsetDateTime::now_utc()) {
                    if let Some(barrier) = before_write {
                        barrier("after-gate");
                    }
                    (content, true)
                } else {
                    undelivered(handle.clone());
                    (
                        frame(&error(Failure::Agent(AgentError::UnknownHandle))),
                        false,
                    )
                }
            }
            None => (content, false),
        };
        let written = out.write_all(text.as_bytes()).is_ok() && out.flush().is_ok();
        // Handed off only once the whole frame was written; a write that began and
        // failed is not.
        if let (true, Some((_, handle))) = (began, gate) {
            if written {
                let _ = calls.send(AgentCall {
                    session,
                    caller_uid,
                    request: AgentRequest::Delivered { handle },
                    reply: None,
                });
            } else {
                undelivered(handle);
            }
        }
        if !written {
            return;
        }
    }
}

/// One line of at most [`MAX_LINE`] bytes, without its newline; `None` at the end of the
/// connection, on a read error, or for a longer line (the connection is then closed).
fn read_line(input: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    loop {
        let available = input.fill_buf().ok()?;
        if available.is_empty() {
            return None;
        }
        let (taken, done) = match available.iter().position(|b| *b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        line.extend_from_slice(&available[..taken]);
        input.consume(taken);
        if line.len() > MAX_LINE + 1 {
            return None;
        }
        if done {
            line.pop();
            return String::from_utf8(line).ok();
        }
    }
}

/// The call on one line, or the call's `id` (if it had a usable one) for an error.
fn parse_call(line: &str) -> Result<(Value, AgentRequest), Value> {
    // A repeated key makes the call invalid (protocol 5.1 L4).
    let value = crate::envelope::strict_json(line.as_bytes()).ok_or(Value::Null)?;
    let id = match &value["id"] {
        Value::Number(n) => Value::Number(n.clone()),
        Value::String(s) if s.len() <= 64 => Value::String(s.clone()),
        _ => return Err(Value::Null),
    };
    let object = value.as_object().ok_or(id.clone())?;
    if object
        .keys()
        .any(|k| !["id", "tool", "arguments"].contains(&k.as_str()))
    {
        return Err(id);
    }
    let empty = serde_json::Map::new();
    let args = match object.get("arguments") {
        None => &empty,
        Some(Value::Object(args)) => args,
        Some(_) => return Err(id),
    };
    let text = |name: &str| args.get(name).and_then(Value::as_str).map(str::to_owned);
    let only = |names: &[&str]| args.keys().all(|k| names.contains(&k.as_str()));
    let request = match object.get("tool").and_then(Value::as_str) {
        Some("inbox_grants") if args.is_empty() => AgentRequest::Grants,
        Some("inbox_ask") if only(&["grant", "template", "inputs"]) => {
            let (Some(grant), Some(template)) = (text("grant"), text("template")) else {
                return Err(id);
            };
            let inputs = match args.get("inputs") {
                Some(Value::Object(inputs)) => inputs.clone(),
                _ => return Err(id),
            };
            AgentRequest::Ask {
                grant,
                template,
                inputs,
            }
        }
        Some("inbox_answer") if only(&["handle"]) => {
            let Some(handle) = text("handle") else {
                return Err(id);
            };
            AgentRequest::Answer { handle }
        }
        _ => return Err(id),
    };
    Ok((id, request))
}

fn call(
    calls: &tokio::sync::mpsc::UnboundedSender<AgentCall>,
    session: u64,
    caller_uid: u32,
    request: AgentRequest,
) -> (Value, Option<WriteGate>) {
    let (reply, answer) = tokio::sync::oneshot::channel();
    let sent = calls.send(AgentCall {
        session,
        caller_uid,
        request,
        reply: Some(reply),
    });
    if sent.is_err() {
        return (error(Failure::Unavailable), None);
    }
    match answer.blocking_recv() {
        Ok(AgentReply::Final { status, gate }) => (result(AgentReply::Answer(status)), Some(gate)),
        Ok(reply) => (result(reply), None),
        Err(_) => (error(Failure::Unavailable), None),
    }
}

/// Errors of this layer, beside the requester's own.
enum Failure {
    Unavailable,
    InvalidCall,
    TooLarge,
    Agent(AgentError),
}

fn error(e: Failure) -> Value {
    let mut out = json!({ "isolation": ISOLATION });
    match e {
        Failure::Unavailable => out["error"] = json!("inbox-unavailable"),
        Failure::InvalidCall => out["error"] = json!("invalid-call"),
        Failure::TooLarge => out["error"] = json!("result-too-large"),
        Failure::Agent(e) => {
            out["error"] = json!(e.code());
            if let AgentError::InvalidInput(Some(name)) = e {
                out["input"] = json!(name);
            }
        }
    }
    out
}

fn stamp(t: time::OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

/// The tool result of section 6 for one reply of the owner loop.
fn result(reply: AgentReply) -> Value {
    match reply {
        AgentReply::Grants(grants) => json!({ "isolation": ISOLATION, "grants": grants }),
        AgentReply::Asked { handle, expires_at } => json!({
            "isolation": ISOLATION, "handle": handle, "expiresAt": stamp(expires_at),
        }),
        AgentReply::Answer(AnswerStatus::Pending) => {
            json!({ "isolation": ISOLATION, "status": "pending" })
        }
        AgentReply::Answer(AnswerStatus::Final(done)) => {
            let status = match &done {
                Final::Answered(_) => "answered",
                Final::NoFacts => "no-facts",
                Final::Refused => "refused",
                Final::Expired => "expired",
                Final::Uncertain => "uncertain",
            };
            let mut out = json!({ "isolation": ISOLATION, "status": status });
            if let Final::Answered(statements) = done {
                // H4: the statements' text and provenance as plain, escaped strings.
                let inert = crate::cli::inert;
                out["untrusted"] = json!(true);
                out["statements"] = statements
                    .iter()
                    .map(|s| {
                        json!({
                            "text": inert(&s.text),
                            "provenance": {
                                "source": inert(&s.source),
                                "project": inert(&s.project),
                                "recordedAt": inert(&s.recorded_at),
                            }
                        })
                    })
                    .collect();
            }
            out
        }
        AgentReply::Error(e) => error(Failure::Agent(e)),
        AgentReply::Final { status, .. } => result(AgentReply::Answer(status)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call with a repeated key is invalid (5.1 L4), wherever the key is repeated.
    #[test]
    fn a_call_with_a_repeated_key_is_invalid() {
        let good = r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#;
        assert!(parse_call(good).is_ok());
        for repeated in [
            r#"{"id":1,"id":2,"tool":"inbox_grants","arguments":{}}"#,
            r#"{"id":1,"tool":"inbox_ask","tool":"inbox_grants","arguments":{}}"#,
            r#"{"id":1,"tool":"inbox_answer","arguments":{"handle":"h","handle":"h2"}}"#,
        ] {
            assert!(parse_call(repeated).is_err(), "{repeated}");
        }
    }

    /// Mutation (#49): parse_call never panics on a mutated call, as a value or as bytes.
    #[test]
    fn mutated_calls_are_parsed_without_panic() {
        use crate::mutate::{each_case, mutate_bytes, mutate_value};
        let seeds = [
            json!({ "id": 1, "tool": "inbox_grants", "arguments": {} }),
            json!({ "id": "c2", "tool": "inbox_ask", "arguments": { "grant": "g-1", "template": "t", "inputs": { "x": "seed" } } }),
            json!({ "id": 3, "tool": "inbox_answer", "arguments": { "handle": "h-1" } }),
        ];
        each_case(
            "endpoint::parse_call",
            0xE3,
            std::time::Duration::from_secs(1),
            |rng, n| {
                let seed = &seeds[n % seeds.len()];
                let _ = parse_call(&mutate_value(rng, seed).to_string());
                let bytes = mutate_bytes(rng, seed.to_string().as_bytes());
                let _ = parse_call(&String::from_utf8_lossy(&bytes));
            },
        );
    }

    /// `MAX_SOCKET_PATH` bytes fit (107 on Linux, 103 on macOS), one more does not; a
    /// relative directory is measured as its absolute path.
    #[test]
    fn a_socket_path_must_fit_a_socket_address() {
        let fits = format!(
            "/{}",
            "a".repeat(MAX_SOCKET_PATH - 1 - SOCKET_NAME.len() - 1)
        );
        let socket = socket_path(Path::new(&fits)).unwrap();
        assert_eq!(socket.as_os_str().len(), MAX_SOCKET_PATH);
        let over = format!("{fits}b");
        let refused = socket_path(Path::new(&over)).unwrap_err();
        assert_eq!(refused, SocketPathError::TooLong(MAX_SOCKET_PATH + 1));
        assert_eq!(
            refused.to_string(),
            format!(
                "its socket path would be {} bytes, and at most {MAX_SOCKET_PATH} fit. Use a shorter folder, or give run --agent-endpoint a short directory of your own.",
                MAX_SOCKET_PATH + 1
            )
        );
        // A relative directory is measured as the absolute path the socket gets: here the
        // relative part alone fits, and the working directory's prefix is what crosses.
        let here = std::env::current_dir().unwrap();
        let room = MAX_SOCKET_PATH - here.as_os_str().len() - 1 - SOCKET_NAME.len() - 1;
        let relative = "c".repeat(room);
        assert!(relative.len() + 1 + SOCKET_NAME.len() <= MAX_SOCKET_PATH);
        let socket = socket_path(Path::new(&relative)).unwrap();
        assert_eq!(socket, here.join(&relative).join(SOCKET_NAME));
        assert_eq!(socket.as_os_str().len(), MAX_SOCKET_PATH);
        let one_more = format!("{relative}c");
        assert!(one_more.len() + 1 + SOCKET_NAME.len() <= MAX_SOCKET_PATH);
        assert!(socket_path(Path::new(&one_more)).is_err());
    }

    /// The refusal never repeats the path, which may hold line breaks or terminal
    /// controls: it is one plain line whatever the directory is called.
    #[test]
    fn the_refusal_never_repeats_the_path() {
        let hostile = format!(
            "/tmp/synthetic\nforged line\u{1b}[2J{}",
            "x".repeat(MAX_SOCKET_PATH)
        );
        let refused = socket_path(Path::new(&hostile)).unwrap_err().to_string();
        assert!(
            !refused.contains("synthetic") && !refused.contains("forged"),
            "{refused}"
        );
        assert!(!refused.chars().any(char::is_control), "{refused:?}");
    }
    use crate::requester::Statement;

    #[test]
    fn calls_are_exactly_the_three_tools() {
        let parsed = |line: &str| parse_call(line).map(|(_, r)| r);
        assert!(matches!(
            parsed(r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#),
            Ok(AgentRequest::Grants)
        ));
        assert!(matches!(
            parsed(
                r#"{"id":"a","tool":"inbox_ask","arguments":{"grant":"g","template":"t","inputs":{"x":"y"}}}"#
            ),
            Ok(AgentRequest::Ask { .. })
        ));
        assert!(matches!(
            parsed(r#"{"id":2,"tool":"inbox_answer","arguments":{"handle":"h"}}"#),
            Ok(AgentRequest::Answer { .. })
        ));
        // Nothing else is a call: owner commands, raw sends, extra fields.
        for line in [
            r#"{"id":1,"tool":"approve","arguments":{}}"#,
            r#"{"id":1,"tool":"send","arguments":{"envelope":{}}}"#,
            r#"{"id":1,"tool":"revoke","arguments":{"peer":"pairing-0001"}}"#,
            r#"{"id":1,"tool":"inbox_grants","arguments":{"all":true}}"#,
            r#"{"id":1,"tool":"inbox_answer","arguments":{"handle":"h","as":"owner"}}"#,
            r#"{"id":1,"tool":"inbox_ask","arguments":{"grant":"g","template":"t","inputs":"free text"}}"#,
            r#"{"id":1,"tool":"inbox_grants","arguments":{},"command":"quit"}"#,
            r#"{"tool":"inbox_grants"}"#,
            r#"not json"#,
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }

    #[test]
    fn results_carry_isolation_and_only_their_fields() {
        let answered = result(AgentReply::Answer(AnswerStatus::Final(Final::Answered(
            vec![Statement {
                text: "Due \u{1b}[2J on 2030-03-01.".into(),
                source: "order-log".into(),
                project: "example-garden-app".into(),
                recorded_at: "2030-02-10T09:30:00Z".into(),
            }],
        ))));
        assert_eq!(answered["isolation"], "none");
        assert_eq!(answered["untrusted"], true);
        let keys: Vec<&String> = answered.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 4, "{keys:?}");
        assert_eq!(
            answered["statements"][0]["text"],
            "Due \\u{1b}[2J on 2030-03-01."
        );
        let named = result(AgentReply::Error(AgentError::InvalidInput(Some(
            "item".into(),
        ))));
        assert_eq!(
            (named["error"].as_str(), named["input"].as_str()),
            (Some("invalid-input"), Some("item"))
        );
        let unnamed = result(AgentReply::Error(AgentError::InvalidInput(None)));
        assert!(unnamed.get("input").is_none());
        for r in [
            error(Failure::Unavailable),
            result(AgentReply::Grants(vec![])),
        ] {
            assert_eq!(r["isolation"], "none");
        }
    }

    /// Every result the endpoint can give conforms to its tool's published outputSchema,
    /// and each tool's error codes are exactly the ones that tool can return: the owner
    /// answers not-permitted to any call from a caller or session it does not accept; a
    /// call that is not one of the three gives invalid-call; a stopped inbox gives
    /// inbox-unavailable; inbox_ask adds invalid-input (with its input name or without)
    /// and too-many-open; inbox_answer adds unknown-handle. Each code is also refused for
    /// the tools that cannot return it.
    #[test]
    fn every_result_fits_its_tools_output_schema() {
        use crate::bridge::schema;
        use crate::requester::{GrantSpec, Requester, Templates};
        let fits = |tool: &str, value: &Value| {
            schema::check(&schema::output(tool), value, tool)
                .unwrap_or_else(|e| panic!("{e}\n{value}"))
        };

        // inbox_grants: none, and a real listing with all four input kinds.
        let (templates, rejected) = Templates::load(&json!([{
            "id": "all-kinds", "type": "fact.lookup", "project": "example-garden-app",
            "text": "Is {item} due on {date}, in {n} parts, for {ref}?",
            "inputs": {
                "item": { "kind": "choice", "values": ["seed", "soil"] },
                "date": { "kind": "date" },
                "n": { "kind": "integer", "min": 1, "max": 3 },
                "ref": { "kind": "reference", "maxLength": 16 }
            },
            "validMinutes": 60
        }]));
        assert!(rejected.is_empty());
        let mut requester = Requester::new(templates, || "0".repeat(32));
        let now = time::OffsetDateTime::UNIX_EPOCH;
        let spec = GrantSpec {
            peer: "pairing-0001".into(),
            templates: vec!["all-kinds".into()],
            purpose: "Synthetic purpose".into(),
            max_asks: 2,
            minutes: 30,
        };
        requester.create_grant(&spec, 1000, now, true).unwrap();
        let listing = requester.grants_for(1000, now);
        assert_eq!(listing.len(), 1);
        fits("inbox_grants", &result(AgentReply::Grants(vec![])));
        fits("inbox_grants", &result(AgentReply::Grants(listing)));

        // inbox_ask.
        fits(
            "inbox_ask",
            &result(AgentReply::Asked {
                handle: format!("h-{}", "1".repeat(32)),
                expires_at: now,
            }),
        );

        // inbox_answer: pending and every final status.
        let answered = Final::Answered(vec![Statement {
            text: "Synthetic \u{1b}[2J statement.".into(),
            source: "note:example-001".into(),
            project: "example-garden-app".into(),
            recorded_at: "2030-02-10T09:30:00Z".into(),
        }]);
        for status in [
            AnswerStatus::Pending,
            AnswerStatus::Final(answered),
            AnswerStatus::Final(Final::NoFacts),
            AnswerStatus::Final(Final::Refused),
            AnswerStatus::Final(Final::Expired),
            AnswerStatus::Final(Final::Uncertain),
        ] {
            fits("inbox_answer", &result(AgentReply::Answer(status)));
        }

        // Errors: each tool's codes, both ways.
        let every = || {
            vec![
                error(Failure::Unavailable),
                error(Failure::InvalidCall),
                error(Failure::TooLarge),
                error(Failure::Agent(AgentError::NotPermitted)),
                error(Failure::Agent(AgentError::InvalidInput(Some(
                    "item".into(),
                )))),
                error(Failure::Agent(AgentError::InvalidInput(None))),
                error(Failure::Agent(AgentError::TooManyOpen)),
                error(Failure::Agent(AgentError::UnknownHandle)),
            ]
        };
        let common = [
            "inbox-unavailable",
            "invalid-call",
            "not-permitted",
            "result-too-large",
        ];
        for (tool, own) in [
            ("inbox_grants", vec![]),
            ("inbox_ask", vec!["invalid-input", "too-many-open"]),
            ("inbox_answer", vec!["unknown-handle"]),
        ] {
            for e in every() {
                let code = e["error"].as_str().unwrap();
                let allowed = common.contains(&code) || own.contains(&code);
                let checked = schema::check(&schema::output(tool), &e, tool);
                assert_eq!(checked.is_ok(), allowed, "{tool}: {e}: {checked:?}");
            }
        }
    }

    /// The published examples conform too.
    #[test]
    fn the_published_examples_fit_the_schemas() {
        use crate::bridge::schema;
        let examples: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/agent-tools.json"))
                .unwrap();
        for tool in crate::bridge::TOOL_NAMES {
            let example = &examples[tool]["result"];
            assert!(example.is_object(), "{tool}");
            schema::check(&schema::output(tool), example, tool).unwrap();
        }
    }

    #[test]
    fn only_the_harness_uid_is_accepted() {
        assert!(caller_accepted(1000, 1000));
        assert!(!caller_accepted(1001, 1000));
        assert!(!caller_accepted(0, 1000), "not even root");
    }

    #[test]
    fn a_line_is_bounded() {
        let long = format!("{}\n", "x".repeat(MAX_LINE + 2));
        assert_eq!(read_line(&mut long.as_bytes()), None);
        let ok = "{}\nrest";
        let mut input = ok.as_bytes();
        assert_eq!(read_line(&mut input).as_deref(), Some("{}"));
    }
}
