//! The process boundary: the inbox starts one answerer process per question with exactly
//! one end of a socketpair ([`ask`]), and the answerer's own internal mode
//! ([`run_answerer`]).
//!
//! The answerer is started as `agent-inbox __answerer --fd <n>`: an internal argument,
//! never in the usage or the documented command line.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use super::serve::{serve, ModelRoute};
use super::snapshot::Snapshot;
use super::wire::{self, Reply, Request, Sentence, Span};
use super::{Bounds, Ended, Outcome};

/// The internal argument that starts the answerer mode.
pub const ANSWERER_ARG: &str = "__answerer";

/// How one question run ended, and the answerer process it ran in (already reaped).
#[derive(Debug)]
pub struct Run {
    pub outcome: Outcome,
    /// The answerer's process ID, if it was started.
    pub pid: Option<u32>,
}

/// Test-only switches for [`ask_with_hooks`].
#[cfg(feature = "test-support")]
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    /// The answerer writes the descriptors it holds when it starts, before it closes any,
    /// to this file: one line per descriptor, its number, a tab, and (on Linux) what it is.
    pub report_fds: Option<std::path::PathBuf>,
    /// One step of the descriptor boundary between fork and exec fails, as its system
    /// call would.
    pub fail: Option<BoundaryStep>,
}

/// A step of the descriptor boundary between fork and exec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryStep {
    /// Making every descriptor from 3 up close-on-exec.
    MarkAll,
    /// Making the answerer's socket inheritable again.
    ClearSocket,
}

#[cfg(feature = "test-support")]
type Hooks = TestHooks;

#[cfg(not(feature = "test-support"))]
#[derive(Default)]
struct Hooks {
    _none: (),
}

/// Starts `program` as the answerer for one question and serves it.
///
/// The child gets one end of a new socketpair, at the descriptor number named by `--fd`,
/// and nothing else: standard input, output and error are `/dev/null`, and between fork
/// and exec every descriptor from 3 up is made close-on-exec, then only the socket is made
/// inheritable again; if either step fails, nothing is started. The answerer also closes
/// any other descriptor it finds. The environment is empty and the working folder is `/`.
/// When the question ends, for any reason, the socket is closed and the child is killed
/// and reaped; the wall-clock limit is `bounds.total_time` from the start.
pub fn ask(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    start(
        program,
        question,
        snapshot,
        route,
        still_admitted,
        bounds,
        &Hooks::default(),
    )
}

/// [`ask`], with the test-only switches of `hooks`.
#[cfg(feature = "test-support")]
pub fn ask_with_hooks(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
    hooks: &TestHooks,
) -> Run {
    start(
        program,
        question,
        snapshot,
        route,
        still_admitted,
        bounds,
        hooks,
    )
}

/// The descriptor boundary, applied in the child between fork and exec: the only
/// descriptors that cross exec are 0, 1, 2 (set up by `Command`) and `socket`.
struct Boundary {
    socket: RawFd,
    /// Room for the list of the child's open descriptors, allocated before the fork.
    #[cfg(target_os = "macos")]
    list: Vec<libc::proc_fdinfo>,
    #[cfg(feature = "test-support")]
    fail: Option<BoundaryStep>,
}

impl Boundary {
    fn new(socket: RawFd, _hooks: &Hooks) -> io::Result<Boundary> {
        Ok(Boundary {
            socket,
            #[cfg(target_os = "macos")]
            list: fd_list_room()?,
            #[cfg(feature = "test-support")]
            fail: _hooks.fail,
        })
    }

    /// Whether a test made `step` fail.
    #[cfg(feature = "test-support")]
    fn fails(&self, step: BoundaryStep) -> bool {
        self.fail == Some(step)
    }

    #[cfg(not(feature = "test-support"))]
    fn fails(&self, _step: BoundaryStep) -> bool {
        false
    }

    /// Runs in the child between fork and exec, so it makes only async-signal-safe system
    /// calls and allocates nothing. An error fails the spawn.
    fn apply(&mut self) -> io::Result<()> {
        self.mark_all()?;
        // The socket only: inheritable again.
        let fd = if self.fails(BoundaryStep::ClearSocket) {
            -1
        } else {
            self.socket
        };
        // SAFETY: fcntl on a descriptor number; a bad one fails with EBADF.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Every descriptor from 3 up becomes close-on-exec, whatever its number: one system
    /// call that covers the whole descriptor table, with no limit involved.
    #[cfg(target_os = "linux")]
    fn mark_all(&mut self) -> io::Result<()> {
        // An injected failure asks for a range that ends before it starts: EINVAL.
        let (first, last): (libc::c_uint, libc::c_uint) = if self.fails(BoundaryStep::MarkAll) {
            (4, 3)
        } else {
            (3, libc::c_uint::MAX)
        };
        // SAFETY: close_range only changes this process's descriptor flags. A kernel
        // without CLOSE_RANGE_CLOEXEC (before 5.11) refuses it, and the spawn fails.
        let r = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                first,
                last,
                libc::CLOSE_RANGE_CLOEXEC,
            )
        };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Every open descriptor from 3 up becomes close-on-exec. macOS has no close_range, and
    /// its hard descriptor limit is usually unlimited, so the kernel lists the child's
    /// actually open descriptors (proc_pidinfo, a system call that neither allocates nor
    /// locks), whatever their numbers; a list that may be cut short fails the spawn.
    #[cfg(target_os = "macos")]
    fn mark_all(&mut self) -> io::Result<()> {
        if self.fails(BoundaryStep::MarkAll) {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        for info in open_fds(&mut self.list)? {
            if info.proc_fd > 2 {
                // SAFETY: fcntl on a descriptor the kernel just listed as open.
                if unsafe { libc::fcntl(info.proc_fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok(())
    }

    /// Elsewhere the boundary cannot be established: nothing is started.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn mark_all(&mut self) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::ENOSYS))
    }
}

/// Room for the list of this process's open descriptors, with space for more opened by
/// other threads before the fork.
#[cfg(target_os = "macos")]
fn fd_list_room() -> io::Result<Vec<libc::proc_fdinfo>> {
    // SAFETY: with no buffer, proc_pidinfo only returns the size the list needs now.
    let need = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            std::ptr::null_mut(),
            0,
        )
    };
    if need <= 0 {
        return Err(io::Error::last_os_error());
    }
    let n = need as usize / std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: an all-zero proc_fdinfo is a valid value to be overwritten.
    let zero: libc::proc_fdinfo = unsafe { std::mem::zeroed() };
    Ok(vec![zero; n * 2 + 64])
}

/// This process's open descriptors, listed by the kernel into `room`. A list that fills
/// `room` may have been cut short, and is refused.
#[cfg(target_os = "macos")]
fn open_fds(room: &mut [libc::proc_fdinfo]) -> io::Result<&[libc::proc_fdinfo]> {
    let each = std::mem::size_of::<libc::proc_fdinfo>();
    let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(room)) else {
        return Err(io::Error::from_raw_os_error(libc::EOVERFLOW));
    };
    // SAFETY: `room` is writable for `bytes` bytes.
    let got = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            room.as_mut_ptr().cast(),
            bytes,
        )
    };
    if got <= 0 {
        return Err(io::Error::last_os_error());
    }
    if got >= bytes {
        return Err(io::Error::from_raw_os_error(libc::EMFILE));
    }
    Ok(&room[..got as usize / each])
}

fn start(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
    hooks: &Hooks,
) -> Run {
    let deadline = Instant::now() + bounds.total_time;
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
    };
    // Both ends are close-on-exec; between fork and exec, every descriptor of the child
    // from 3 up is made close-on-exec, then only its copy of its own end inheritable.
    let Ok((mut ours, theirs)) = UnixStream::pair() else {
        return ended(Ended::StartFailed);
    };
    let fd = theirs.as_raw_fd();
    if fd <= 2 {
        return ended(Ended::StartFailed);
    }
    let mut command = Command::new(program);
    command
        .arg(ANSWERER_ARG)
        .arg("--fd")
        .arg(fd.to_string())
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(feature = "test-support")]
    if let Some(report) = &hooks.report_fds {
        command.arg("--report-fds").arg(report);
    }
    let Ok(mut boundary) = Boundary::new(fd, hooks) else {
        return ended(Ended::StartFailed);
    };
    // SAFETY: the closure runs in the child between fork and exec; Boundary::apply makes
    // only async-signal-safe system calls and writes only memory it owns, allocated
    // before the fork.
    unsafe {
        command.pre_exec(move || boundary.apply());
    }
    let spawned = command.spawn();
    drop(theirs);
    let mut child = match spawned {
        Ok(child) => child,
        Err(_) => return ended(Ended::StartFailed),
    };
    let pid = child.id();
    let outcome = serve(
        &mut ours,
        question,
        snapshot,
        route,
        still_admitted,
        bounds,
        deadline,
    );
    drop(ours);
    // One process per question: whatever happened, it does not outlive the question. A
    // child that has already exited is only reaped.
    let _ = child.kill();
    let _ = child.wait();
    Run {
        outcome,
        pid: Some(pid),
    }
}

/// The answerer's internal mode: `args` are what follows [`ANSWERER_ARG`], exactly
/// `--fd <n>`. It closes every descriptor except 0, 1, 2 and `n`, refuses to run unless
/// `n` is a Unix stream socket, then runs the answerer loop on it.
pub fn run_answerer(args: &[String]) -> Result<(), String> {
    let (n, _report) = match args {
        [flag, n] if flag == "--fd" => (n, None::<&String>),
        #[cfg(feature = "test-support")]
        [flag, n, report_flag, report] if flag == "--fd" && report_flag == "--report-fds" => {
            (n, Some(report))
        }
        _ => return Err("usage: __answerer --fd <n>".into()),
    };
    let fd = n
        .parse::<RawFd>()
        .ok()
        .filter(|v| *v > 2 && v.to_string() == *n)
        .ok_or("--fd needs a descriptor number above 2")?;
    #[cfg(feature = "test-support")]
    if let Some(report) = _report {
        report_fds(Path::new(report))?;
    }
    close_others(fd)?;
    check_socket(fd)?;
    // SAFETY: `fd` is open (check_socket) and nothing else in this process owns it.
    let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
    // Not inherited by anything this process could start; if that cannot be made so,
    // the answerer does not run.
    // SAFETY: plain fcntl on an open descriptor.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return Err("could not make the socket close-on-exec".into());
    }
    answer_loop(&mut stream)
}

/// Test-only: writes the descriptors this process holds, before it closes any.
#[cfg(feature = "test-support")]
fn report_fds(to: &Path) -> Result<(), String> {
    let mut out = String::new();
    #[cfg(target_os = "linux")]
    for e in std::fs::read_dir("/proc/self/fd")
        .map_err(|_| "could not list the descriptors")?
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        let target = std::fs::read_link(e.path())
            .map(|t| t.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!("{name}\t{target}\n"));
    }
    // macOS: the kernel's own list (proc_pidinfo), which opens no descriptor to list them,
    // so every descriptor in it was there before; each is described by fstat, since there
    // are no links to read.
    #[cfg(target_os = "macos")]
    {
        let mut room = fd_list_room().map_err(|_| "could not list the descriptors")?;
        let held = open_fds(&mut room).map_err(|_| "could not list the descriptors")?;
        for info in held {
            out.push_str(&format!("{}\t{}\n", info.proc_fd, described(info.proc_fd)));
        }
    }
    std::fs::write(to, out).map_err(|_| "could not write the descriptor report".into())
}

/// Test-only, off Linux: what descriptor `fd` is, in the words the Linux report uses
/// ("socket:", "/dev/null"), or "dir" or "other".
#[cfg(all(feature = "test-support", not(target_os = "linux")))]
fn described(fd: i32) -> String {
    // SAFETY: all-zero stat values are valid to be overwritten.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let mut null: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `st` and `null` are writable; the path is NUL-terminated.
    let ok = unsafe { libc::fstat(fd, &mut st) } == 0;
    let null_ok = unsafe { libc::stat(c"/dev/null".as_ptr(), &mut null) } == 0;
    if !ok {
        return "other".into();
    }
    match st.st_mode & libc::S_IFMT {
        libc::S_IFSOCK => "socket:".into(),
        libc::S_IFDIR => "dir".into(),
        libc::S_IFCHR if null_ok && st.st_rdev == null.st_rdev => "/dev/null".into(),
        _ => "other".into(),
    }
}

/// Closes every descriptor above 2 except `keep`.
#[cfg(target_os = "linux")]
fn close_others(keep: RawFd) -> Result<(), String> {
    let close_range = |from: libc::c_uint, to: libc::c_uint| {
        let flags: libc::c_uint = 0;
        // SAFETY: close_range only closes descriptors of this process.
        unsafe { libc::syscall(libc::SYS_close_range, from, to, flags) }
    };
    let keep = keep as libc::c_uint;
    let below = if keep > 3 {
        close_range(3, keep - 1)
    } else {
        0
    };
    if below == 0 && close_range(keep + 1, libc::c_uint::MAX) == 0 {
        return Ok(());
    }
    if io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
        return Err("could not close the inherited descriptors".into());
    }
    // A kernel before close_range (5.9), which the launcher already refuses: every
    // number below the hard limit.
    close_below_hard_limit(keep as RawFd)
}

/// Closes every descriptor above 2 except `keep`: the kernel lists the ones open,
/// whatever their numbers (the hard limit is usually unlimited on macOS).
#[cfg(target_os = "macos")]
fn close_others(keep: RawFd) -> Result<(), String> {
    let refused = |_| "could not list the inherited descriptors".to_owned();
    let mut room = fd_list_room().map_err(refused)?;
    let open: Vec<RawFd> = open_fds(&mut room)
        .map_err(refused)?
        .iter()
        .map(|info| info.proc_fd)
        .collect();
    for n in open {
        // SAFETY: closing a descriptor this process holds; nothing in this process uses
        // any but `keep` from here on. A failed close leaves no descriptor behind.
        if n > 2 && n != keep && unsafe { libc::close(n) } != 0 {
            let e = io::Error::last_os_error().raw_os_error();
            if e != Some(libc::EINTR) {
                return Err("could not close the inherited descriptors".into());
            }
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn close_others(keep: RawFd) -> Result<(), String> {
    close_below_hard_limit(keep)
}

/// Closes every descriptor number from 3 below the hard descriptor limit, except
/// `keep`; refused if that limit is unlimited or above 2^20. It cannot see a descriptor
/// opened above the hard limit before that limit was lowered: it is only the fallback
/// behind the launcher's own boundary.
#[cfg(not(target_os = "macos"))]
fn close_below_hard_limit(keep: RawFd) -> Result<(), String> {
    // SAFETY: an all-zero rlimit is a valid value to be overwritten.
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: `limit` is writable.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err("could not read the descriptor limit".into());
    }
    const MOST: u64 = 1 << 20;
    let top = limit.rlim_max as u64;
    if limit.rlim_max == libc::RLIM_INFINITY || top > MOST {
        return Err("the descriptor limit is too high to close every descriptor".into());
    }
    for n in 3..top as RawFd {
        if n != keep {
            // SAFETY: closing a descriptor number this process may hold; nothing in this
            // process uses any but `keep` from here on.
            unsafe { libc::close(n) };
        }
    }
    Ok(())
}

/// `fd` must be a connected Unix stream socket.
fn check_socket(fd: RawFd) -> Result<(), String> {
    let refused = || Err(format!("descriptor {fd} is not the answerer's socket"));
    // SAFETY: all-zero is a valid `stat` to be overwritten.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is writable; fstat on a closed number fails with EBADF.
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return refused();
    }
    let mut kind: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `kind` and `len` are writable and sized as getsockopt expects.
    let r = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_TYPE,
            (&mut kind as *mut libc::c_int).cast(),
            &mut len,
        )
    };
    if r != 0 || kind != libc::SOCK_STREAM {
        return refused();
    }
    // SAFETY: all-zero is a valid sockaddr_storage to be overwritten.
    let mut addr: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `addr` and `len` are writable and sized as getsockname expects.
    let r = unsafe {
        libc::getsockname(
            fd,
            (&mut addr as *mut libc::sockaddr_storage).cast(),
            &mut len,
        )
    };
    if r != 0 || libc::c_int::from(addr.ss_family) != libc::AF_UNIX {
        return refused();
    }
    Ok(())
}

fn send(stream: &mut UnixStream, request: &Request) -> Result<(), String> {
    wire::write_frame(stream, &request.to_bytes()).map_err(|_| "the inbox is gone".to_owned())
}

fn receive(stream: &mut UnixStream) -> Result<Reply, String> {
    let body = wire::read_frame(stream).map_err(|_| "the inbox is gone".to_owned())?;
    serde_json::from_slice(&body).map_err(|_| "the inbox sent something unexpected".to_owned())
}

/// The words of the question worth searching for: letters and digits, at least three,
/// lower case, each once, at most eight.
fn words_of(question: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for w in question.split(|c: char| !c.is_alphanumeric()) {
        let w: String = w.to_lowercase().chars().take(64).collect();
        if w.chars().count() >= 3 && !words.contains(&w) {
            words.push(w);
        }
        if words.len() == 8 {
            break;
        }
    }
    words
}

/// The answerer for this layer: deterministic, with no model of its own. It lists the
/// snapshot, searches the question's words, consults the model about the best spans, and
/// answers with those spans quoted and cited.
fn answer_loop(stream: &mut UnixStream) -> Result<(), String> {
    let question = match receive(stream)? {
        Reply::Question { text } => text,
        _ => return Err("the inbox did not send the question first".into()),
    };
    send(stream, &Request::List {})?;
    let Reply::List { .. } = receive(stream)? else {
        return Err("the inbox did not list the snapshot".into());
    };
    let words = words_of(&question);
    let mut spans: Vec<Span> = Vec::new();
    if !words.is_empty() {
        send(stream, &Request::Search { words })?;
        if let Reply::Search { hits } = receive(stream)? {
            spans = hits
                .iter()
                .take(3)
                .map(|h| Span {
                    entry: h.entry,
                    first: h.first,
                    last: h.last,
                })
                .collect();
        }
    }
    if !spans.is_empty() {
        send(
            stream,
            &Request::Consult {
                spans: spans.clone(),
            },
        )?;
        // The model's text is not used by this answerer.
        let _ = receive(stream)?;
    }
    let mut sentences = Vec::new();
    for span in spans {
        send(
            stream,
            &Request::Read {
                entry: span.entry,
                first: span.first,
                last: span.last,
            },
        )?;
        if let Reply::Read { text } = receive(stream)? {
            let text: String = text.trim().chars().take(2000).collect();
            if !text.is_empty() {
                sentences.push(Sentence {
                    text,
                    cites: vec![span],
                });
            }
        }
    }
    send(stream, &Request::Answer { sentences })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(
            words_of("How do REFUNDS work? refunds, ok"),
            vec!["how", "refunds", "work"]
        );
    }

    #[test]
    fn the_arguments_are_exact() {
        for bad in [
            vec![],
            vec!["--fd".to_owned()],
            vec!["--fd".to_owned(), "2".to_owned()],
            vec!["--fd".to_owned(), "+5".to_owned()],
            vec!["--fd".to_owned(), "5".to_owned(), "x".to_owned()],
            vec!["--fx".to_owned(), "5".to_owned()],
        ] {
            assert!(run_answerer(&bad).is_err(), "{bad:?}");
        }
    }
}
