//! The process boundary: the inbox starts one answerer process per question with exactly
//! one end of a socketpair ([`ask`]), and the answerer's own internal mode
//! ([`run_answerer`]).
//!
//! The answerer is started as `agent-inbox __answerer --fd <n>`: an internal argument,
//! never in the usage or the documented command line.

#[cfg(any(target_os = "linux", feature = "test-support"))]
use std::io;
#[cfg(feature = "test-support")]
use std::os::fd::AsRawFd;
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
#[cfg(feature = "test-support")]
use std::os::unix::process::CommandExt;
#[cfg(feature = "test-support")]
use std::path::Path;
use std::process::ExitStatus;
#[cfg(feature = "test-support")]
use std::process::{Command, Stdio};
use std::time::Instant;

#[cfg(feature = "test-support")]
use super::serve::serve;
use super::serve::ModelRoute;
use super::snapshot::Snapshot;
use super::wire::{self, FrameError, ProbeReport, Readiness, Reply, Request, Sentence, Span};
#[cfg(feature = "test-support")]
use super::Outcome;
use super::{Bounds, Ended, Profile};

/// The internal argument that starts the answerer mode.
pub const ANSWERER_ARG: &str = "__answerer";

/// How one question run ended, and the process it ran in (already reaped).
#[derive(Debug)]
pub struct Run {
    pub outcome: super::Outcome,
    /// The process the inbox started, if it started one: on Linux bubblewrap for the box
    /// (the answerer runs inside it), on macOS the answerer itself, and the answerer
    /// itself on the test-only unboxed path.
    pub pid: Option<u32>,
    /// How that process ended. bubblewrap reports the answerer's exit code, or 128 plus
    /// the signal that ended it; on macOS it is the answerer's own status.
    pub status: Option<ExitStatus>,
    /// Every process of the question is gone, and with them the box's scratch folder.
    pub torn_down: bool,
}

/// Runs one question: starts the answerer in the closed box and serves it (Decision 017,
/// layer 2).
///
/// On Linux the answerer runs only inside the full profile ([`super::launch`]); on macOS
/// only under Seatbelt, on a validated version ([`super::launch_macos`]). When the box
/// cannot run, nothing is started and the outcome is [`super::Outcome::BoxUnavailable`].
/// On any other system the outcome is always `BoxUnavailable`: there is no path to an
/// answerer without its box.
pub fn ask(
    profile: &Profile,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    #[cfg(target_os = "linux")]
    {
        super::launch::ask_boxed(profile, question, snapshot, route, still_admitted, bounds)
    }
    #[cfg(target_os = "macos")]
    {
        super::launch_macos::ask_boxed(profile, question, snapshot, route, still_admitted, bounds)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (profile, question, snapshot, route, still_admitted, bounds);
        Run {
            outcome: super::Outcome::BoxUnavailable {
                why: super::Unavailable::System,
            },
            pid: None,
            status: None,
            torn_down: true,
        }
    }
}

/// The answerer without its box, for the protocol's own tests only: never in a normal
/// build.
///
/// Starts `program` as the answerer with one end of a new socketpair, at the descriptor
/// number named by `--fd`, and nothing else: standard input, output and error are
/// `/dev/null`, every other descriptor of this process is close-on-exec (the answerer also
/// closes any it finds), the environment is empty and the working folder is `/`. It waits
/// for the answerer's readiness before sending anything. When the question ends, for any
/// reason, the socket is closed and the child is killed and reaped; the wall-clock limit is
/// `bounds.total_time` from the start.
#[cfg(feature = "test-support")]
pub fn ask_unboxed(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    let started = Instant::now();
    let deadline = started + bounds.total_time;
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down: true,
    };
    // Both ends are close-on-exec; only the child's copy of its own end is made
    // inheritable, between fork and exec.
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
    // SAFETY: the closure runs in the child between fork and exec and calls only fcntl,
    // which is async-signal-safe; it touches no memory but its copied argument.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = command.spawn();
    drop(theirs);
    let mut child = match spawned {
        Ok(child) => child,
        Err(_) => return ended(Ended::StartFailed),
    };
    let pid = child.id();
    let ready_by = deadline.min(started + bounds.ready_time);
    let outcome = match await_ready(&mut ours, ready_by) {
        Err(why) => Outcome::Ended(why),
        // Unboxed, the answerer is given no probes and must report none.
        Ok(Some(_)) => Outcome::Ended(Ended::ReadyMalformed),
        Ok(None) => serve(
            &mut ours,
            question,
            snapshot,
            route,
            still_admitted,
            bounds,
            deadline,
        ),
    };
    drop(ours);
    // One process per question: whatever happened, it does not outlive the question. A
    // child that has already exited is only reaped.
    let _ = child.kill();
    let status = child.wait().ok();
    Run {
        outcome,
        pid: Some(pid),
        status,
        torn_down: status.is_some(),
    }
}

/// Waits until `deadline` for the answerer's first frame, which must be its readiness.
/// Nothing is sent before it. Returns the probes it reported.
pub(super) fn await_ready(
    stream: &mut UnixStream,
    deadline: Instant,
) -> Result<Option<ProbeReport>, Ended> {
    let left = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(Ended::ReadyTimedOut)?;
    stream
        .set_read_timeout(Some(left))
        .map_err(|_| Ended::ReadyTimedOut)?;
    let body = match wire::read_frame(stream) {
        Ok(body) => body,
        Err(FrameError::TimedOut) => return Err(Ended::ReadyTimedOut),
        Err(FrameError::Oversized) => return Err(Ended::ReadyMalformed),
        Err(FrameError::Closed | FrameError::Truncated | FrameError::Io(_)) => {
            return Err(Ended::ReadyMissing)
        }
    };
    match serde_json::from_slice::<Readiness>(&body) {
        Ok(Readiness::Ready { probes }) => Ok(probes),
        Err(_) => Err(Ended::ReadyMalformed),
    }
}

/// Waits for `child` until `by`, then kills it; its status if it ended by itself.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn wait_until(
    child: &mut std::process::Child,
    by: Instant,
) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < by => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Waits for `child` until `by`; its status if it ended by then.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn wait_for(
    child: &mut std::process::Child,
    by: Instant,
) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < by => {
                std::thread::sleep(std::time::Duration::from_millis(2))
            }
            _ => return None,
        }
    }
}

/// Where the box's scratch folder is, inside the box.
#[cfg(target_os = "linux")]
pub(super) const BOX_SCRATCH: &str = "/scratch";
/// Where the answerer's program is, inside the box.
#[cfg(target_os = "linux")]
pub(super) const BOX_PROGRAM: &str = "/answerer";

/// The answerer's arguments.
#[derive(Debug, Default)]
struct Args {
    /// The socket; `None` in the check mode.
    fd: Option<RawFd>,
    /// `--check`: confine, then exit 0, with no socket and no question. The inbox runs
    /// it to learn whether the full profile can run here.
    check: bool,
    scratch: Option<String>,
    canary: Option<String>,
    write_dir: Option<String>,
    loopback: Option<u16>,
    exec: Option<String>,
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    tests: Vec<String>,
}

const USAGE: &str = "usage: __answerer (--fd <n> | --check) [--scratch <dir>] \
[--canary <file> --write-dir <dir> --loopback <port> --exec <program>]";

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let rest = match args {
        [flag, n, rest @ ..] if flag == "--fd" => {
            a.fd = Some(
                n.parse::<RawFd>()
                    .ok()
                    .filter(|v| *v > 2 && v.to_string() == *n)
                    .ok_or("--fd needs a descriptor number above 2")?,
            );
            rest
        }
        [flag, rest @ ..] if flag == "--check" => {
            a.check = true;
            rest
        }
        _ => return Err(USAGE.into()),
    };
    if rest.len() % 2 != 0 {
        return Err(USAGE.into());
    }
    for pair in rest.chunks(2) {
        let (key, value) = (pair[0].as_str(), pair[1].clone());
        let once = |slot: &mut Option<String>| {
            if slot.replace(value.clone()).is_some() {
                return Err(format!("{key} is given twice"));
            }
            Ok(())
        };
        match key {
            "--scratch" => once(&mut a.scratch)?,
            "--canary" => once(&mut a.canary)?,
            "--write-dir" => once(&mut a.write_dir)?,
            "--exec" => once(&mut a.exec)?,
            "--loopback" => {
                let port = value
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0 && p.to_string() == value)
                    .ok_or("--loopback needs a port")?;
                if a.loopback.replace(port).is_some() {
                    return Err("--loopback is given twice".into());
                }
            }
            #[cfg(feature = "test-support")]
            "--test" => a.tests.push(value),
            _ => return Err(USAGE.into()),
        }
    }
    let probes = [
        a.canary.is_some(),
        a.write_dir.is_some(),
        a.loopback.is_some(),
        a.exec.is_some(),
    ];
    if probes.iter().any(|p| *p) && !probes.iter().all(|p| *p) {
        return Err("the probes need --canary, --write-dir, --loopback and --exec".into());
    }
    if a.check && probes[0] {
        return Err(USAGE.into());
    }
    Ok(a)
}

impl Args {
    /// What the inbox asked the probes to try, when it asked.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn targets(&self) -> Option<super::probe::ProbeTargets> {
        match (&self.canary, &self.write_dir, self.loopback, &self.exec) {
            (Some(canary), Some(write_dir), Some(loopback), Some(exec)) => {
                Some(super::probe::ProbeTargets {
                    canary: canary.clone(),
                    write_dir: write_dir.clone(),
                    loopback,
                    exec: exec.clone(),
                })
            }
            _ => None,
        }
    }
}

/// The answerer's internal mode: `args` are what follows [`ANSWERER_ARG`]. It closes every
/// descriptor except 0, 1, 2 and the socket, refuses to run unless that is a Unix stream
/// socket, confines itself and runs the probes (on Linux and macOS), reports ready, and only then
/// reads the question and runs the answerer loop.
pub fn run_answerer(args: &[String]) -> Result<(), String> {
    let a = parse(args)?;
    #[cfg(feature = "test-support")]
    let mut acts = super::testacts::Acts::parse(&a.tests)?;
    #[cfg(feature = "test-support")]
    acts.at_start();
    close_others(a.fd)?;
    let mut stream = match a.fd {
        Some(fd) => {
            check_socket(fd)?;
            // SAFETY: `fd` is open (check_socket) and nothing else in this process owns it.
            let stream = unsafe { UnixStream::from_raw_fd(fd) };
            // Not inherited by anything this process could start.
            // SAFETY: plain fcntl on an open descriptor.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            Some(stream)
        }
        None => None,
    };
    #[cfg(feature = "test-support")]
    {
        acts.scratch = a.scratch.clone();
    }
    #[cfg(target_os = "linux")]
    let mut probes = {
        use super::{confine, probe};
        #[cfg(feature = "test-support")]
        let skip_landlock = acts.skip_landlock;
        #[cfg(not(feature = "test-support"))]
        let skip_landlock = false;
        confine::no_new_privs()?;
        if !skip_landlock {
            confine::landlock(a.scratch.as_deref())?;
        }
        let mut report = a.targets().as_ref().map(confine::probe_before_filter);
        #[cfg(feature = "test-support")]
        acts.before_filter();
        confine::install(&confine::worker_filter())?;
        if let Some(r) = report.as_mut() {
            r.socket = probe::probe_socket();
        }
        confine::install(&confine::seal_filter())?;
        report
    };
    // macOS: Seatbelt, in this process, before anything is read from the socket; then the
    // probes, under it.
    #[cfg(target_os = "macos")]
    let mut probes = {
        use super::seatbelt;
        #[cfg(feature = "test-support")]
        let (skip, profile) = (
            acts.skip_seatbelt,
            if acts.bad_seatbelt {
                seatbelt::BROKEN
            } else {
                seatbelt::PROFILE
            },
        );
        #[cfg(not(feature = "test-support"))]
        let (skip, profile) = (false, seatbelt::PROFILE);
        if !skip {
            seatbelt::confine(profile, a.scratch.as_deref())?;
        }
        let report = a.targets().as_ref().map(seatbelt::probe);
        #[cfg(feature = "test-support")]
        acts.before_filter();
        report
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let mut probes: Option<ProbeReport> = {
        #[cfg(feature = "test-support")]
        acts.before_filter();
        None
    };
    #[cfg(feature = "test-support")]
    acts.fake(&mut probes);
    let Some(mut stream) = stream.take() else {
        // The check mode: confined, nothing more to do.
        return Ok(());
    };
    #[cfg(feature = "test-support")]
    if let Some(done) = acts.instead_of_ready(&mut stream) {
        return done;
    }
    let ready = Readiness::Ready {
        probes: probes.take(),
    };
    wire::write_frame(&mut stream, &ready.to_bytes()).map_err(|_| "the inbox is gone")?;
    let question = match receive(&mut stream)? {
        Reply::Question { text } => text,
        _ => return Err("the inbox did not send the question first".into()),
    };
    #[cfg(feature = "test-support")]
    if let Some(report) = acts.after_question() {
        return send(
            &mut stream,
            &Request::Answer {
                sentences: vec![Sentence {
                    text: report,
                    cites: vec![Span {
                        entry: 0,
                        first: 1,
                        last: 1,
                    }],
                }],
            },
        );
    }
    answer_loop(&mut stream, &question)
}

/// Closes every descriptor above 2 except `keep`.
fn close_others(keep: Option<RawFd>) -> Result<(), String> {
    // With nothing to keep, "keep" a number no descriptor can have.
    let keep = keep.unwrap_or(RawFd::MAX);
    #[cfg(target_os = "linux")]
    {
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
    }
    // Without close_range: every number up to the descriptor limit.
    // SAFETY: an all-zero rlimit is a valid value to be overwritten.
    let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: `limit` is writable.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err("could not read the descriptor limit".into());
    }
    const MOST: u64 = 1 << 20;
    let top = limit.rlim_cur as u64;
    if limit.rlim_cur == libc::RLIM_INFINITY || top > MOST {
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
fn answer_loop(stream: &mut UnixStream, question: &str) -> Result<(), String> {
    send(stream, &Request::List {})?;
    let Reply::List { .. } = receive(stream)? else {
        return Err("the inbox did not list the snapshot".into());
    };
    let words = words_of(question);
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
