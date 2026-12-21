//! The process boundary: the inbox starts one answerer process per question with exactly
//! one end of a socketpair ([`ask`]), and the answerer's own internal mode
//! ([`run_answerer`]).
//!
//! The answerer is started as `agent-inbox __answerer --fd <n>`: an internal argument,
//! never in the usage or the documented command line.

#[cfg(any(target_os = "linux", target_os = "macos", feature = "test-support"))]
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

/// A step of the descriptor boundary between fork and exec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryStep {
    /// Making every descriptor from 3 up close-on-exec.
    MarkAll,
    /// Making the answerer's socket inheritable again.
    ClearSocket,
}

/// The answerer without its box, for the protocol's own tests only: never in a normal
/// build.
///
/// Starts `program` as the answerer with one end of a new socketpair, at the descriptor
/// number named by `--fd`, and nothing else: standard input, output and error are
/// `/dev/null`, and between fork and exec every descriptor from 3 up is made
/// close-on-exec, then only the socket is made inheritable again ([`Boundary`]); if either
/// step fails, nothing is started. The answerer also closes any other descriptor it finds.
/// The environment is empty and the working folder is `/`. It waits for the answerer's
/// readiness before sending anything. When the question ends, for any reason, the socket is
/// closed and the child is killed and reaped; the wall-clock limit is `bounds.total_time`
/// from the start.
#[cfg(feature = "test-support")]
pub fn ask_unboxed(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    ask_with_hooks(
        program,
        question,
        snapshot,
        route,
        still_admitted,
        bounds,
        &super::TestHooks::default(),
    )
}

/// [`ask_unboxed`], with the test-only switches of `hooks` that apply to it: `report_fds`
/// and `fail`.
#[cfg(feature = "test-support")]
pub fn ask_with_hooks(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
    hooks: &super::TestHooks,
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

/// The descriptor boundary of every process the inbox starts for an answerer, applied in
/// the child between fork and exec: the only descriptors that cross exec are 0, 1, 2 (set
/// up by `Command`) and the ones it keeps: the answerer's socket and, for bubblewrap, its
/// `--info-fd` pipe and the verified program it binds (`--ro-bind-fd`, [`Boundary::binding`]).
/// Any error fails the spawn.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", feature = "test-support")),
    allow(dead_code)
)]
pub(super) struct Boundary {
    /// The descriptors made inheritable again, the socket first; -1 for none.
    keep: [RawFd; 3],
    /// Room for the list of the child's open descriptors, allocated before the fork.
    #[cfg(target_os = "macos")]
    list: Vec<libc::proc_fdinfo>,
    #[cfg(feature = "test-support")]
    fail: Option<BoundaryStep>,
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", feature = "test-support")),
    allow(dead_code)
)]
impl Boundary {
    /// A boundary that keeps `socket` (if any) and `extra` (if any).
    pub(super) fn new(socket: Option<RawFd>, extra: Option<RawFd>) -> io::Result<Boundary> {
        Ok(Boundary {
            keep: [socket.unwrap_or(-1), extra.unwrap_or(-1), -1],
            #[cfg(target_os = "macos")]
            list: fd_list_room()?,
            #[cfg(feature = "test-support")]
            fail: None,
        })
    }

    /// The boundary also keeps `program`: the descriptor of the verified program, which
    /// bubblewrap binds into the box (`--ro-bind-fd`) and closes before it starts the
    /// answerer.
    #[cfg(target_os = "linux")]
    pub(super) fn binding(mut self, program: RawFd) -> Boundary {
        self.keep[2] = program;
        self
    }

    /// Test-only: `step` fails, as its system call would.
    #[cfg(feature = "test-support")]
    pub(super) fn failing(mut self, step: Option<BoundaryStep>) -> Boundary {
        self.fail = step;
        self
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
    pub(super) fn apply(&mut self) -> io::Result<()> {
        self.mark_all()?;
        // The kept descriptors only: inheritable again.
        for (i, keep) in self.keep.into_iter().enumerate() {
            if keep < 0 {
                continue;
            }
            let fd = if i == 0 && self.fails(BoundaryStep::ClearSocket) {
                -1
            } else {
                keep
            };
            // SAFETY: fcntl on a descriptor number; a bad one fails with EBADF.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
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

#[cfg(feature = "test-support")]
fn start(
    program: &Path,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
    hooks: &super::TestHooks,
) -> Run {
    let started = Instant::now();
    let deadline = started + bounds.total_time;
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down: true,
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
    if let Some(report) = &hooks.report_fds {
        command.arg("--report-fds").arg(report);
    }
    let Ok(boundary) = Boundary::new(Some(fd), None) else {
        return ended(Ended::StartFailed);
    };
    let mut boundary = boundary.failing(hooks.fail);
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
///
/// The stream is made nonblocking and the frame is read by the one `deadline`, however it
/// trickles in ([`wire::read_frame_by`]).
pub(super) fn await_ready(
    stream: &mut UnixStream,
    deadline: Instant,
) -> Result<Option<ProbeReport>, Ended> {
    if Instant::now() >= deadline {
        return Err(Ended::ReadyTimedOut);
    }
    stream
        .set_nonblocking(true)
        .map_err(|_| Ended::ReadyMissing)?;
    let body = match wire::read_frame_by(stream, deadline) {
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

/// How long a process killed at its deadline is waited for before it is held ([`hold`]).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) const REAP: std::time::Duration = std::time::Duration::from_secs(1);

/// What else of a held process must be gone before it is released (on Linux the box's PID
/// 1, on macOS the answerer's process group): checked without waiting, and killed again
/// while it is there. True once it is gone.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) type GoneCheck = Box<dyn FnMut() -> bool + Send>;

/// What is known of the box a held process started.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) enum BoxInit {
    /// It started no box (`bwrap --version`, the exec probe's control): gone once reaped.
    None,
    /// What else must be gone with it, checked by its own [`GoneCheck`]: on Linux the
    /// box's PID 1, by pidfd (every process of a PID namespace ends with its PID 1); on
    /// macOS the answerer's process group, and what the question left. Held until that
    /// check confirms it gone; one never confirmed stays held.
    Known(GoneCheck),
    /// A box whose PID 1 was never identified (on Linux, bubblewrap's report missing or not
    /// verified; the check, which has none). Its processes cannot be proven absent
    /// without an identity: a reaped bubblewrap, or `--die-with-parent`, is not proof. It
    /// is never treated as gone; it stays held for the rest of this process, and every
    /// later boxed question is refused ([`super::Unavailable::LifecycleUnknown`]).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Unknown,
}

/// A process the inbox started that was not confirmed gone by its deadline, or whose box
/// cannot be, with what is known of its box: held, killed, to be reaped later.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Held {
    /// `None` for a leftover held without a process of its own ([`hold_leftover`]).
    child: Option<std::process::Child>,
    init: BoxInit,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
static HELD: std::sync::Mutex<Vec<Held>> = std::sync::Mutex::new(Vec::new());

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn held() -> std::sync::MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// Holds `child`, unreaped (so its number, and on macOS its process group, cannot be
/// anyone else's), until it and its box (`init`) are confirmed gone ([`reap_held`]):
/// never, for a box of unknown PID 1.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn hold(child: std::process::Child, init: BoxInit) {
    held().push(Held {
        child: Some(child),
        init,
    });
}

/// Holds what a question left that is not a process (on macOS, the tests' scratch folder
/// not confirmed removed) until `gone` confirms it gone ([`reap_held`]); later questions
/// are refused until then.
#[cfg(target_os = "macos")]
pub(super) fn hold_leftover(gone: GoneCheck) {
    held().push(Held {
        child: None,
        init: BoxInit::Known(gone),
    });
}

/// Checks, without waiting, what was held: its box first, then the process itself, reaped
/// only once its box is gone; kills again what is still there. `Ok` when nothing is held
/// any more; [`super::Unavailable::LifecycleUnknown`] while a box of unknown PID 1 is held
/// (for good); otherwise [`super::Unavailable::CleanupPending`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn reap_held() -> Result<(), super::Unavailable> {
    let mut held = held();
    held.retain_mut(|h| {
        let gone = match &mut h.init {
            BoxInit::None => true,
            BoxInit::Known(gone) => gone(),
            BoxInit::Unknown => false,
        };
        let Some(child) = h.child.as_mut() else {
            return !gone;
        };
        let reaped = gone && matches!(child.try_wait(), Ok(Some(_)));
        if !reaped {
            let _ = child.kill();
        }
        !reaped
    });
    if held.iter().any(|h| matches!(h.init, BoxInit::Unknown)) {
        Err(super::Unavailable::LifecycleUnknown)
    } else if held.is_empty() {
        Ok(())
    } else {
        Err(super::Unavailable::CleanupPending)
    }
}

/// For the tests only: forgets the held boxes of unknown PID 1 whose bubblewrap is
/// reaped, after the test has seen for itself that none of their processes is left.
/// Returns how many were forgotten. Never in a normal build: there, only a new process
/// ends the refusal.
#[cfg(all(target_os = "linux", feature = "test-support"))]
pub fn forget_unknown_boxes() -> usize {
    let mut held = held();
    let before = held.len();
    held.retain_mut(|h| {
        let reaped = h
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))));
        !(matches!(h.init, BoxInit::Unknown) && reaped)
    });
    before - held.len()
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
    /// macOS: the socket probes' peers (`--peers`).
    #[cfg(target_os = "macos")]
    peers: Option<super::sockets::SocketTargets>,
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    tests: Vec<String>,
    /// Test-only `--report-fds <file>`: the descriptors held at the first instruction.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    report_fds: Option<String>,
}

const USAGE: &str = "usage: __answerer (--fd <n> | --check) [--scratch <dir>] \
[--canary <file> --write-dir <dir> --loopback <port> --exec <program>] \
(macOS, with the probes: --peers <tcp4>,<tcp6>,<udp4>,<udp6>,<dir>)";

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
            #[cfg(target_os = "macos")]
            "--peers" => {
                let peers = super::sockets::SocketTargets::parse(&value)
                    .ok_or("--peers needs <tcp4>,<tcp6>,<udp4>,<udp6>,<dir>")?;
                if a.peers.replace(peers).is_some() {
                    return Err("--peers is given twice".into());
                }
            }
            #[cfg(feature = "test-support")]
            "--test" => a.tests.push(value),
            #[cfg(feature = "test-support")]
            "--report-fds" => once(&mut a.report_fds)?,
            _ => return Err(USAGE.into()),
        }
    }
    let probes = [
        a.canary.is_some(),
        a.write_dir.is_some(),
        a.loopback.is_some(),
        a.exec.is_some(),
        #[cfg(target_os = "macos")]
        a.peers.is_some(),
    ];
    if probes.iter().any(|p| *p) && !probes.iter().all(|p| *p) {
        #[cfg(target_os = "macos")]
        return Err("the probes need --canary, --write-dir, --loopback, --exec and --peers".into());
        #[cfg(not(target_os = "macos"))]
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
                    #[cfg(target_os = "macos")]
                    peers: self.peers.clone()?,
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
    if let Some(report) = &a.report_fds {
        report_fds(Path::new(report))?;
    }
    #[cfg(feature = "test-support")]
    let mut acts = super::testacts::Acts::parse(&a.tests)?;
    #[cfg(feature = "test-support")]
    acts.at_start();
    // With no socket (the check mode), "keep" a number no descriptor can have.
    close_others(a.fd.unwrap_or(RawFd::MAX))?;
    let mut stream = match a.fd {
        Some(fd) => {
            check_socket(fd)?;
            // SAFETY: `fd` is open (check_socket) and nothing else in this process owns it.
            let stream = unsafe { UnixStream::from_raw_fd(fd) };
            // Not inherited by anything this process could start; if that cannot be made
            // so, the answerer does not run.
            // SAFETY: plain fcntl on an open descriptor.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                return Err("could not make the socket close-on-exec".into());
            }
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
            r.socket = Some(probe::probe_socket());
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
        // A scratch folder only in the test-support build, for the tests' acts: a normal
        // build's answerer can write nothing ([`seatbelt::PROFILE`]), and refuses one.
        if !skip {
            seatbelt::confine(profile, a.scratch.as_deref())?;
        }
        #[cfg(feature = "test-support")]
        let tried = |p: super::Probe| acts.tries_socket_probe(p);
        #[cfg(not(feature = "test-support"))]
        let tried = |_: super::Probe| true;
        let probed = a.targets().as_ref().map(|t| seatbelt::probe(t, &tried));
        let report = probed.map(|(report, _lines)| {
            #[cfg(feature = "test-support")]
            {
                acts.attempts = _lines;
            }
            report
        });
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
