//! The inbox's side of the closed box on Linux (Decision 017, layer 2, "Linux: the full
//! profile, or no automatic answering"): it decides whether the full profile can run,
//! starts the answerer only inside bubblewrap with resource limits set, holds the probes'
//! controls, waits for readiness, serves the question, and tears the box down.
//!
//! The snapshot's descriptors stay in the inbox (they are close-on-exec): the answerer
//! reads only what [`super::serve`] sends it, so nothing of the revision folder is bound
//! into the box.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::child::{await_ready, Boundary, Run, ANSWERER_ARG, BOX_PROGRAM, BOX_SCRATCH};
use super::confine;
use super::serve::{serve, ModelRoute};
use super::snapshot::Snapshot;
use super::wire::{ProbeReport, Probed};
use super::{Bounds, Ended, Limits, NotHolding, Outcome, Probe, Profile, Unavailable};

/// Where bubblewrap is looked for: fixed paths, never `PATH`.
const BWRAP: [&str; 2] = ["/usr/bin/bwrap", "/bin/bwrap"];

/// The program the exec probe tries to start, and the inbox starts as its control.
const EXEC_PROBE: &str = "/bin/true";

/// How long a box may take to end by itself once its socket is closed, before it is
/// killed.
const GRACE: Duration = Duration::from_millis(500);
/// How long teardown waits for the killed box.
const TEARDOWN: Duration = Duration::from_secs(5);
/// How long teardown waits for bubblewrap once it is killed itself.
const REAP: Duration = Duration::from_secs(1);
/// The end of the check's deadline kept for killing and reaping it.
const CHECK_REAP: Duration = Duration::from_millis(500);
/// How long the exec probe's control may take; then it is killed and has failed.
const EXEC_CONTROL: Duration = Duration::from_secs(2);
/// The most of the check's standard error (or of `bwrap --version`'s output) that is kept.
const DIAGNOSTIC_CAP: usize = 4096;
/// How long `bwrap --version` may take, reaping included; then it is killed.
const VERSION_TIME: Duration = Duration::from_secs(2);
/// The oldest bubblewrap the profile runs with: 0.8.0 added `--disable-userns`. It also
/// needs `--ro-bind-fd` (upstream 0.10.0, and added to older versions by distributions'
/// security updates, such as Ubuntu 24.04's 0.9.0): that is asked of bubblewrap itself, by
/// the check ([`NO_BIND_FD`]), not inferred from the version.
const MIN_BWRAP: [u32; 3] = [0, 8, 0];
/// What a bubblewrap without `--ro-bind-fd` says when asked for it.
const NO_BIND_FD: &[u8] = b"bwrap: Unknown option --ro-bind-fd\n";
/// What bubblewrap says when it refuses to bind a descriptor's file. It resolves
/// `/proc/self/fd/<n>` to a path, mounts that path, then compares the mount with the
/// descriptor's file (device and inode) and refuses a mismatch; a file replaced at its path
/// since it was opened no longer resolves at all.
const BIND_FD_REFUSED: [&[u8]; 2] = [
    b"bwrap: Can't find source path /proc/self/fd/",
    b"bwrap: Race condition binding dirfd",
];

/// What the full profile needs on this computer: bubblewrap, and the files to bind.
struct Plan {
    bwrap: PathBuf,
    /// The program's canonical path.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    program: PathBuf,
    /// The program, opened `O_PATH` (close-on-exec) and verified: bound at [`BOX_PROGRAM`]
    /// by this descriptor (`--ro-bind-fd`), so the box gets exactly this file or is not
    /// started: bubblewrap compares its mount with the descriptor's file and refuses a
    /// mismatch ([`BIND_FD_REFUSED`]).
    program_fd: OwnedFd,
    /// The verified program's identity (device, inode): the running program's
    /// (`/proc/self/exe`). The answerer's process is checked against it from outside
    /// before anything is sent ([`program_proved`]).
    program_id: (u64, u64),
    /// Its loader and libraries: (file on this computer, path inside the box).
    libraries: Vec<(PathBuf, String)>,
}

/// Runs one question in the closed box; see [`super::ask`].
pub(super) fn ask_boxed(
    profile: &Profile,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    let started = Instant::now();
    let deadline = started + bounds.total_time;
    let unavailable = |why| Run {
        outcome: Outcome::BoxUnavailable { why },
        pid: None,
        status: None,
        torn_down: true,
    };
    // Nothing new starts while a process of an earlier question is not confirmed gone, nor
    // after a box whose PID 1 was never known (for the rest of this process).
    if let Err(why) = reap_held() {
        return Run {
            torn_down: false,
            ..unavailable(why)
        };
    }
    let plan = match plan(profile) {
        Ok(plan) => plan,
        Err(why) => return unavailable(why),
    };
    let check_by = deadline.min(started + bounds.ready_time);
    // First bubblewrap's version, then the check: a bubblewrap too old for the profile is
    // named as such, not reported as a namespace it could not set up.
    if let Err((why, held)) =
        version(&plan, profile, check_by).and_then(|()| check(&plan, profile, check_by))
    {
        // A check that could not be reaped by its deadline is held, and reported.
        return Run {
            pid: held,
            torn_down: held.is_none(),
            ..unavailable(why)
        };
    }
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down: true,
    };
    // Test-only: another file takes the program's path once it is verified, opened and
    // checked, before the box is started.
    #[cfg(feature = "test-support")]
    if let Some(other) = &profile.test.replace_program {
        if std::fs::rename(other, &plan.program).is_err() {
            return ended(Ended::StartFailed);
        }
    }
    let Ok(probes) = Probes::make(profile) else {
        return ended(Ended::StartFailed);
    };
    let Ok((mut ours, theirs)) = UnixStream::pair() else {
        return ended(Ended::StartFailed);
    };
    let Ok((info_read, info_write)) = pipe() else {
        return ended(Ended::StartFailed);
    };
    let socket = theirs.as_raw_fd();
    let info = info_write.as_raw_fd();
    let mut args = bwrap_args(&plan, profile);
    args.extend(
        [
            "--info-fd".to_owned(),
            info.to_string(),
            "--".to_owned(),
            BOX_PROGRAM.to_owned(),
            ANSWERER_ARG.to_owned(),
            "--fd".to_owned(),
            socket.to_string(),
            "--scratch".to_owned(),
            BOX_SCRATCH.to_owned(),
        ]
        .map(OsString::from),
    );
    args.extend(probes.args());
    #[cfg(feature = "test-support")]
    args.extend(profile.test.answerer_args.iter().map(OsString::from));
    // Exactly the socket, bubblewrap's info pipe and the program it binds cross exec.
    let Ok(boundary) = Boundary::new(Some(socket), Some(info)) else {
        probes.remove();
        return ended(Ended::StartFailed);
    };
    let boundary = boundary.binding(plan.program_fd.as_raw_fd());
    #[cfg(feature = "test-support")]
    let boundary = boundary.failing(profile.test.fail);
    let mut command = Command::new(&plan.bwrap);
    command.args(&args);
    prepare(&mut command, &profile.limits, boundary);
    let spawned = command.spawn();
    drop(theirs);
    drop(info_write);
    let child = match spawned {
        Ok(child) => child,
        Err(_) => {
            probes.remove();
            return ended(Ended::StartFailed);
        }
    };
    let ready_by = deadline.min(Instant::now() + bounds.ready_time);
    let pid1 = box_init(info_read, child.id(), ready_by);
    #[cfg(feature = "test-support")]
    let unobservable = profile.test.liveness_unobservable;
    #[cfg(not(feature = "test-support"))]
    let unobservable = false;
    #[cfg(feature = "test-support")]
    let mut probes = probes;
    #[cfg(feature = "test-support")]
    probes.break_control(profile.test.break_control);
    #[cfg(feature = "test-support")]
    if let Some(control) = &profile.test.exec_control {
        probes.exec_control = control.clone();
    }
    // Nothing is sent, not even after readiness, without the box's PID 1 in hand: without
    // it, the box cannot be torn down for certain. Nor before the answerer's process is
    // proved, from outside, to run the verified program.
    let outcome = match &pid1 {
        None => Outcome::Ended(Ended::LifecycleUnverified),
        Some((init, init_pid)) => match await_ready(&mut ours, ready_by) {
            Err(why) => Outcome::Ended(why),
            Ok(None) => Outcome::Ended(Ended::ReadyMalformed),
            Ok(Some(report)) => match probes.judge(&report) {
                Some(not) => Outcome::BoxNotHolding(not),
                None if !program_proved(init, *init_pid, plan.program_id, unobservable) => {
                    Outcome::Ended(Ended::ProgramNotProved)
                }
                None => serve(
                    &mut ours,
                    question,
                    snapshot,
                    route,
                    still_admitted,
                    bounds,
                    deadline,
                ),
            },
        },
    };
    let pid1 = pid1.map(|(init, _)| init);
    drop(ours);
    let pid = child.id();
    let (status, torn_down) = teardown(child, pid1);
    #[cfg(feature = "test-support")]
    let torn_down = torn_down && !profile.test.teardown_unconfirmed;
    probes.remove();
    // A candidate from a box not confirmed gone is discarded, not returned.
    let outcome = match outcome {
        Outcome::Answer(_) if !torn_down => Outcome::Ended(Ended::TeardownUnconfirmed),
        other => other,
    };
    Run {
        outcome,
        pid: Some(pid),
        status,
        torn_down,
    }
}

// ---------------------------------------------------------------------------------------
// Whether the full profile can run

fn plan(profile: &Profile) -> Result<Plan, Unavailable> {
    if !confine::ARCH_SUPPORTED {
        return Err(Unavailable::Architecture);
    }
    #[cfg(feature = "test-support")]
    let bwrap = match &profile.test.bwrap {
        Some(path) => executable(path).then(|| path.clone()),
        None => find_bwrap(),
    };
    #[cfg(not(feature = "test-support"))]
    let bwrap = find_bwrap();
    let bwrap = bwrap.ok_or(Unavailable::Bubblewrap)?;
    if confine::landlock_abi().is_none_or(|abi| abi < confine::MIN_LANDLOCK_ABI) {
        return Err(Unavailable::Landlock);
    }
    if !confine::seccomp_available() {
        return Err(Unavailable::Seccomp);
    }
    let program = std::fs::canonicalize(&profile.program).map_err(|_| Unavailable::Program)?;
    // The file itself, held from here on: everything below is checked on this descriptor,
    // and it is what bubblewrap binds.
    let program_fd = open_path(&program).ok_or(Unavailable::Program)?;
    let program_id = executable_id(&program_fd).ok_or(Unavailable::Program)?;
    #[cfg(feature = "test-support")]
    let trusted = profile.test.trust_program;
    #[cfg(not(feature = "test-support"))]
    let trusted = false;
    if !trusted && !is_self(&program, program_id) {
        return Err(Unavailable::ProgramNotSelf);
    }
    // Its libraries, read from the very file opened (not again by its path).
    let opened = PathBuf::from(format!("/proc/self/fd/{}", program_fd.as_raw_fd()));
    let libraries = libraries(&opened).ok_or(Unavailable::Program)?;
    // Test-only: the descriptor bound into the box is another file's, while the identity
    // the answerer is checked against stays the verified program's.
    #[cfg(feature = "test-support")]
    let program_fd = match &profile.test.bind_program {
        Some(other) => open_path(other).ok_or(Unavailable::Program)?,
        None => program_fd,
    };
    Ok(Plan {
        bwrap,
        program,
        program_fd,
        program_id,
        libraries,
    })
}

/// `path`, opened `O_PATH | O_NOFOLLOW` and close-on-exec, at a number above 2 (0, 1 and 2
/// are replaced in every process the inbox starts).
fn open_path(path: &Path) -> Option<OwnedFd> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: open with a NUL-terminated path; no memory is written.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: open returned a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if fd.as_raw_fd() > 2 {
        return Some(fd);
    }
    // SAFETY: fcntl duplicating an open descriptor to a new number of 3 or more.
    let above = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
    // SAFETY: as above: a new descriptor that nothing else owns.
    (above >= 0).then(|| unsafe { OwnedFd::from_raw_fd(above) })
}

/// The (device, inode) of the file `fd` names, if it is a regular file with an execute
/// bit.
fn executable_id(fd: &OwnedFd) -> Option<(u64, u64)> {
    // SAFETY: an all-zero stat is a valid value to be overwritten.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fstat on an open descriptor into writable memory.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return None;
    }
    let regular = st.st_mode & libc::S_IFMT == libc::S_IFREG;
    (regular && st.st_mode & 0o111 != 0).then_some((st.st_dev, st.st_ino))
}

/// `program` (canonical), whose opened file is `id`, is the running program: the same
/// path, and the same file as the one this process runs (so not a file put in its place
/// since).
fn is_self(program: &Path, id: (u64, u64)) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(me) = std::env::current_exe().and_then(std::fs::canonicalize) else {
        return false;
    };
    let Ok(running) = std::fs::metadata("/proc/self/exe") else {
        return false;
    };
    me == program && (running.dev(), running.ino()) == id
}

fn find_bwrap() -> Option<PathBuf> {
    BWRAP
        .iter()
        .map(PathBuf::from)
        .find(|path| executable(path))
}

/// A regular file (after links) with an execute bit.
fn executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The profile's bubblewrap arguments, up to the command.
fn bwrap_args(plan: &Plan, profile: &Profile) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--unshare-all",
        "--unshare-user",
        "--unshare-net",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--cap-drop",
        "ALL",
        "--chdir",
        "/",
    ]
    .map(OsString::from)
    .into();
    let mut bind = |how: &str, from: &OsStr, to: &str| {
        args.push(how.into());
        args.push(from.to_owned());
        args.push(to.into());
    };
    // The verified file itself, by its descriptor (which the process's boundary keeps,
    // [`Boundary::binding`]): bubblewrap mounts that file or refuses to start the box
    // ([`BIND_FD_REFUSED`]), and closes the descriptor before it starts the answerer.
    let program = plan.program_fd.as_raw_fd().to_string();
    bind("--ro-bind-fd", program.as_ref(), BOX_PROGRAM);
    for (from, to) in &plan.libraries {
        bind("--ro-bind", from.as_os_str(), to);
    }
    args.extend(
        [
            "--size".to_owned(),
            profile.limits.scratch.to_string(),
            "--perms".to_owned(),
            "0700".to_owned(),
            "--tmpfs".to_owned(),
            BOX_SCRATCH.to_owned(),
        ]
        .map(OsString::from),
    );
    #[cfg(feature = "test-support")]
    args.extend(profile.test.bwrap_args.iter().map(OsString::from));
    // Last: the box's own root, where bubblewrap made the mount points, is read-only.
    args.extend(["--remount-ro", "/"].map(OsString::from));
    args
}

/// Runs the full profile once with the answerer's check mode (it confines itself and exits
/// 0, with no socket and no question). It tells a box that cannot be set up (bubblewrap's
/// own error) from an answerer that cannot confine itself.
///
/// Everything, its standard error included, ends by `by`: the check is killed at
/// [`CHECK_REAP`] before it, its standard error is read only as it comes (never waiting for
/// its end, which a process the check left may hold back), and if the killed check cannot
/// be reaped by `by` it is held ([`hold`]) and its pid returned with the refusal.
fn check(plan: &Plan, profile: &Profile, by: Instant) -> Result<(), (Unavailable, Option<u32>)> {
    let mut args = bwrap_args(plan, profile);
    args.extend(
        [
            "--",
            BOX_PROGRAM,
            ANSWERER_ARG,
            "--check",
            "--scratch",
            BOX_SCRATCH,
        ]
        .map(OsString::from),
    );
    // No descriptor crosses exec but the standard ones and the program bubblewrap binds.
    let refused = |why| (why, None);
    let boundary = Boundary::new(None, None)
        .map_err(|_| refused(Unavailable::Bubblewrap))?
        .binding(plan.program_fd.as_raw_fd());
    let mut command = Command::new(&plan.bwrap);
    command.args(&args);
    prepare(&mut command, &profile.limits, boundary);
    command.stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|_| refused(Unavailable::Bubblewrap))?;
    let said = child.stderr.take().map(OwnedFd::from);
    match run_bounded(child, said, by) {
        Bounded::Ended(s, _) if s.success() => Ok(()),
        // bubblewrap reads all its arguments before it sets anything up: one without
        // `--ro-bind-fd` (upstream before 0.10.0, unless a distribution added it) says so
        // first.
        Bounded::Ended(_, said) if said.starts_with(NO_BIND_FD) => {
            Err(refused(Unavailable::BubblewrapNoBindFd))
        }
        // bubblewrap could not bind the verified file: it is no longer where it was opened
        // (its path now names another file, or none), so bubblewrap's mount of that path
        // would not be the file ([`BIND_FD_REFUSED`]).
        Bounded::Ended(_, said) if BIND_FD_REFUSED.iter().any(|m| said.starts_with(m)) => {
            Err(refused(Unavailable::Program))
        }
        Bounded::Ended(_, said) if said.starts_with(b"bwrap:") => {
            Err(refused(Unavailable::Namespaces))
        }
        Bounded::Ended(..) => Err(refused(Unavailable::Confinement)),
        // The check's box has no known PID 1 (it has no --info-fd): once bubblewrap is
        // killed, nothing proves that box gone, so it is held for good
        // ([`BoxInit::Unknown`]).
        Bounded::Killed(child) => {
            hold(child, BoxInit::Unknown);
            Err(refused(Unavailable::CheckTimedOut))
        }
        Bounded::Unreaped(child) => {
            let pid = child.id();
            hold(child, BoxInit::Unknown);
            Err((Unavailable::CleanupPending, Some(pid)))
        }
    }
}

/// Runs `bwrap --version` under the check's contract (an empty environment, the resource
/// limits, no descriptor but the standard ones, its output read only as it comes and
/// capped, killed and reaped by its deadline: [`VERSION_TIME`], within `by`), and refuses a
/// bubblewrap older than [`MIN_BWRAP`], or one whose version cannot be read
/// ([`bwrap_version`]).
fn version(plan: &Plan, profile: &Profile, by: Instant) -> Result<(), (Unavailable, Option<u32>)> {
    let refused = |why| (why, None);
    let boundary = Boundary::new(None, None).map_err(|_| refused(Unavailable::Bubblewrap))?;
    let mut command = Command::new(&plan.bwrap);
    command.arg("--version");
    prepare(&mut command, &profile.limits, boundary);
    command.stdout(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|_| refused(Unavailable::Bubblewrap))?;
    let said = child.stdout.take().map(OwnedFd::from);
    match run_bounded(child, said, by.min(Instant::now() + VERSION_TIME)) {
        Bounded::Ended(status, said) => {
            match status.success().then(|| bwrap_version(&said)).flatten() {
                Some(found) if found >= MIN_BWRAP => Ok(()),
                found => Err(refused(Unavailable::BubblewrapTooOld { found })),
            }
        }
        // `--version` makes no box: a plain process, gone once reaped.
        Bounded::Killed(_) => Err(refused(Unavailable::CheckTimedOut)),
        Bounded::Unreaped(child) => {
            let pid = child.id();
            hold(child, BoxInit::None);
            Err((Unavailable::CleanupPending, Some(pid)))
        }
    }
}

/// bubblewrap's version from what `bwrap --version` printed: exactly one line,
/// `bubblewrap X.Y.Z` (three decimal numbers), with or without its newline. Anything else
/// is `None`.
fn bwrap_version(said: &[u8]) -> Option<[u32; 3]> {
    let text = std::str::from_utf8(said).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let mut parts = line.strip_prefix("bubblewrap ")?.split('.');
    let mut version = [0u32; 3];
    for slot in &mut version {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

/// How a process run by [`run_bounded`] ended.
enum Bounded {
    /// By itself, with what it wrote before it ended (up to [`DIAGNOSTIC_CAP`]).
    Ended(ExitStatus, Vec<u8>),
    /// It was killed at its deadline (or could not be waited on), and reaped.
    Killed(Child),
    /// It was killed, but could not be reaped by the deadline: the caller holds it.
    Unreaped(Child),
}

/// Waits for `child` until `by`, reading `output` (one of its pipes) only as it comes:
/// never waiting for its end, which a process the child left may hold back. The child is
/// killed at [`CHECK_REAP`] before `by`, and must be reaped by `by`.
fn run_bounded(mut child: Child, output: Option<OwnedFd>, by: Instant) -> Bounded {
    let mut said = Diagnostic::new(output);
    let kill_by = by.checked_sub(CHECK_REAP).unwrap_or(by);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        let now = Instant::now();
        if now >= kill_by {
            break None;
        }
        said.read_until((now + Duration::from_millis(10)).min(kill_by));
    };
    // What it wrote before it ended is in the pipe already: no waiting for more.
    said.drain();
    match status {
        Some(status) => Bounded::Ended(status, said.text),
        None => {
            let _ = child.kill();
            if wait_for(&mut child, by).is_some() {
                Bounded::Killed(child)
            } else {
                Bounded::Unreaped(child)
            }
        }
    }
}

/// A process's standard error or output, read without blocking up to [`DIAGNOSTIC_CAP`].
struct Diagnostic {
    /// `None` once it ended, failed, or filled the cap.
    from: Option<File>,
    text: Vec<u8>,
}

impl Diagnostic {
    fn new(from: Option<OwnedFd>) -> Diagnostic {
        let from = from.map(File::from);
        // Nonblocking, or not read at all.
        let from = from.filter(|err| {
            // SAFETY: fcntl on a descriptor this value owns.
            unsafe {
                let flags = libc::fcntl(err.as_raw_fd(), libc::F_GETFL);
                flags >= 0
                    && libc::fcntl(err.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
            }
        });
        Diagnostic {
            from,
            text: Vec::new(),
        }
    }

    /// Waits until `until` for more to read, and reads what is there.
    fn read_until(&mut self, until: Instant) {
        match &self.from {
            Some(err) => {
                if readable(err.as_raw_fd(), until) {
                    self.drain();
                }
            }
            None => std::thread::sleep(until.saturating_duration_since(Instant::now())),
        }
    }

    /// Reads what is there now, without waiting.
    fn drain(&mut self) {
        let Some(err) = self.from.as_mut() else {
            return;
        };
        let mut buf = [0u8; 1024];
        loop {
            let room = DIAGNOSTIC_CAP - self.text.len();
            match err.read(&mut buf[..room.min(1024)]) {
                Ok(n) if n > 0 => {
                    self.text.extend_from_slice(&buf[..n]);
                    if self.text.len() < DIAGNOSTIC_CAP {
                        continue;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                _ => {}
            }
            // Its end, an error, or the cap: no more reading.
            self.from = None;
            return;
        }
    }
}

/// Sets what every process the inbox starts for the box gets: an empty environment, `/`
/// as its folder, `/dev/null` as standard input, output and error, the resource limits,
/// and no descriptor but the ones `boundary` keeps: the inbox's one descriptor boundary
/// ([`Boundary`]), the same as for every answerer it starts. Any error fails the spawn.
fn prepare(command: &mut Command, limits: &Limits, mut boundary: Boundary) {
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let limits = [
        (libc::RLIMIT_CPU, limits.cpu_seconds),
        (libc::RLIMIT_AS, limits.memory),
        (libc::RLIMIT_FSIZE, limits.file_size),
        (libc::RLIMIT_NOFILE, limits.open_files),
        // No core file: it would hold the question and the passages.
        (libc::RLIMIT_CORE, 0),
    ];
    // SAFETY: the closure runs in the child between fork and exec and makes only
    // async-signal-safe system calls (setrlimit, then Boundary::apply's close_range and
    // fcntl) on copied values and memory it owns, allocated before the fork.
    unsafe {
        command.pre_exec(move || {
            for (resource, value) in limits {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            boundary.apply()
        });
    }
}

// ---------------------------------------------------------------------------------------
// The program's files

#[cfg(target_arch = "aarch64")]
const MACHINE: u16 = 183; // EM_AARCH64
#[cfg(target_arch = "x86_64")]
const MACHINE: u16 = 62; // EM_X86_64
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const MACHINE: u16 = 0;

#[cfg(target_arch = "aarch64")]
const LIBRARY_DIRS: [&str; 6] = [
    "/lib/aarch64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];
#[cfg(not(target_arch = "aarch64"))]
const LIBRARY_DIRS: [&str; 6] = [
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];

/// At most this many library files are bound.
const MAX_LIBRARIES: usize = 64;

/// What the dynamic loader needs of one ELF file.
struct Elf {
    interp: Option<String>,
    needed: Vec<String>,
    /// DT_RPATH or DT_RUNPATH: a search path of the file's own, which the box does not
    /// follow (the profile is refused instead).
    search_path: bool,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn read_at(file: &File, offset: u64, len: u64, most: u64) -> Option<Vec<u8>> {
    if len > most {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    file.read_exact_at(&mut buf, offset).ok()?;
    Some(buf)
}

/// Reads the loader, needed libraries and search paths of a 64-bit little-endian ELF file
/// of this architecture. `None` for anything else, or anything malformed.
fn read_elf(path: &Path) -> Option<Elf> {
    let file = File::open(path).ok()?;
    let head = read_at(&file, 0, 64, 64)?;
    if head[0..4] != *b"\x7fELF" || head[4] != 2 || head[5] != 1 {
        return None;
    }
    if u16_at(&head, 18)? != MACHINE {
        return None;
    }
    let phoff = u64_at(&head, 32)?;
    let phentsize = u16_at(&head, 54)?;
    let phnum = u16_at(&head, 56)?;
    if phentsize != 56 || phnum > 256 {
        return None;
    }
    let table = read_at(&file, phoff, 56 * u64::from(phnum), 56 * 256)?;
    let mut loads = Vec::new();
    let mut interp = None;
    let mut dynamic = None;
    for h in table.as_chunks::<56>().0 {
        let kind = u32_at(h, 0)?;
        let (offset, vaddr, filesz) = (u64_at(h, 8)?, u64_at(h, 16)?, u64_at(h, 32)?);
        match kind {
            1 => loads.push((vaddr, offset, filesz)),
            2 => dynamic = Some((offset, filesz)),
            3 => {
                let bytes = read_at(&file, offset, filesz, 4096)?;
                let text = bytes.split(|b| *b == 0).next()?;
                interp = Some(String::from_utf8(text.to_vec()).ok()?);
            }
            _ => {}
        }
    }
    let mut elf = Elf {
        interp,
        needed: Vec::new(),
        search_path: false,
    };
    let Some((offset, size)) = dynamic else {
        return Some(elf);
    };
    let entries = read_at(&file, offset, size, 1 << 16)?;
    let (mut strtab, mut strsz, mut needed) = (None, None, Vec::new());
    for e in entries.as_chunks::<16>().0 {
        let (tag, value) = (u64_at(e, 0)?, u64_at(e, 8)?);
        match tag {
            0 => break,
            1 => needed.push(value),
            5 => strtab = Some(value),
            10 => strsz = Some(value),
            15 | 29 => elf.search_path = true,
            _ => {}
        }
    }
    if needed.is_empty() {
        return Some(elf);
    }
    let (strtab, strsz) = (strtab?, strsz?);
    // The string table's address, as a file offset.
    let at = loads
        .iter()
        .find(|(vaddr, _, filesz)| strtab >= *vaddr && strtab - vaddr < *filesz)
        .map(|(vaddr, offset, _)| offset + (strtab - vaddr))?;
    let strings = read_at(&file, at, strsz, 1 << 20)?;
    for n in needed {
        let rest = strings.get(usize::try_from(n).ok()?..)?;
        let name = rest.split(|b| *b == 0).next()?;
        elf.needed.push(String::from_utf8(name.to_vec()).ok()?);
    }
    Some(elf)
}

/// A plain absolute path: `/` then normal components only.
fn plain_absolute(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        rest.split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
    })
}

/// The files the program needs to start in the box: its loader at the path the program
/// names, and every library it needs (and they need), at each of the standard library
/// folders where this computer has it, so that the loader finds it there with no cache
/// and no variable. A static program needs none. A program or library with its own
/// search path, a name that is a path, or anything unresolved: `None`.
fn libraries(program: &Path) -> Option<Vec<(PathBuf, String)>> {
    let elf = read_elf(program)?;
    if elf.search_path {
        return None;
    }
    let Some(interp) = elf.interp else {
        return elf.needed.is_empty().then(Vec::new);
    };
    if !plain_absolute(&interp) {
        return None;
    }
    let loader = std::fs::canonicalize(&interp).ok()?;
    if !std::fs::metadata(&loader).ok()?.is_file() {
        return None;
    }
    let mut binds = vec![(loader, interp)];
    let mut queue = elf.needed;
    let mut seen: Vec<String> = Vec::new();
    while let Some(name) = queue.pop() {
        if seen.contains(&name) {
            continue;
        }
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        seen.push(name.clone());
        let mut found = None;
        for dir in LIBRARY_DIRS {
            let at = format!("{dir}/{name}");
            if !std::fs::metadata(&at).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let real = std::fs::canonicalize(&at).ok()?;
            binds.push((real.clone(), at));
            found.get_or_insert(real);
        }
        let lib = read_elf(&found?)?;
        if lib.search_path {
            return None;
        }
        queue.extend(lib.needed);
        if binds.len() > MAX_LIBRARIES {
            return None;
        }
    }
    Some(binds)
}

// ---------------------------------------------------------------------------------------
// The probes' targets and controls

/// What the inbox sets up for one question's probes, and holds until readiness.
struct Probes {
    /// A private folder of this question under the profile's work folder.
    dir: PathBuf,
    canary: PathBuf,
    secret: Vec<u8>,
    listener: Option<TcpListener>,
    port: u16,
    exec: PathBuf,
    /// What the exec probe's control starts: `exec`, but for the tests.
    exec_control: PathBuf,
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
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
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

impl Probes {
    fn make(profile: &Profile) -> io::Result<Probes> {
        let dir = profile.work.join(format!("probe-{}", random_hex(8)?));
        std::fs::create_dir(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let canary = dir.join("canary");
        let secret = random_hex(16)?.into_bytes();
        let made = (|| {
            std::fs::write(&canary, &secret)?;
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let port = listener.local_addr()?.port();
            Ok::<_, io::Error>((listener, port))
        })();
        match made {
            Ok((listener, port)) => Ok(Probes {
                dir,
                canary,
                secret,
                listener: Some(listener),
                port,
                exec: PathBuf::from(EXEC_PROBE),
                exec_control: PathBuf::from(EXEC_PROBE),
            }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// The answerer's arguments that describe what to try.
    fn args(&self) -> Vec<OsString> {
        vec![
            "--canary".into(),
            self.canary.clone().into(),
            "--write-dir".into(),
            self.dir.clone().into(),
            "--loopback".into(),
            self.port.to_string().into(),
            "--exec".into(),
            self.exec.clone().into(),
        ]
    }

    /// Makes one control fail, for the tests.
    #[cfg(feature = "test-support")]
    fn break_control(&mut self, which: Option<Probe>) {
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
            Some(Probe::Socket | Probe::Public) | None => {}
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

    /// A probe that got through, then a control that failed; `None` when the box held.
    fn judge(&self, r: &ProbeReport) -> Option<NotHolding> {
        let probes = [
            (Probe::Canary, r.canary),
            (Probe::Loopback, r.loopback),
            (Probe::Public, r.public),
            (Probe::Socket, r.socket),
            (Probe::Exec, r.exec),
            (Probe::Write, r.write),
        ];
        if let Some((p, _)) = probes.iter().find(|(_, v)| *v != Probed::Denied) {
            return Some(NotHolding::Probe(*p));
        }
        // The socket probe's control is the listener's own socket; the public address
        // has none.
        let controls: [(Probe, &dyn Fn() -> bool); 4] = [
            (Probe::Canary, &|| self.canary_control()),
            (Probe::Loopback, &|| self.loopback_control()),
            (Probe::Exec, &|| self.exec_control()),
            (Probe::Write, &|| self.write_control()),
        ];
        controls
            .iter()
            .find(|(_, holds)| !holds())
            .map(|(p, _)| NotHolding::Control(*p))
    }

    fn remove(self) {
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------------------
// The box's processes

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` has room for the two descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 returned two new descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Waits until `fd` is readable or `by`; true when readable.
fn readable(fd: RawFd, by: Instant) -> bool {
    loop {
        let left = by.saturating_duration_since(Instant::now());
        let ms = left.as_millis().min(i32::MAX as u128) as i32;
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r > 0 {
            return true;
        }
        if r == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// The box's first process (its PID 1, bubblewrap's child), as a pidfd and its number
/// (in this process's view), from bubblewrap's `--info-fd` report. Checked to be a child of
/// `bwrap`, so a reused number is never signalled.
fn box_init(info: OwnedFd, bwrap: u32, by: Instant) -> Option<(OwnedFd, u32)> {
    let mut file = File::from(info);
    let mut text = Vec::new();
    let pid = loop {
        if !readable(file.as_raw_fd(), by) {
            return None;
        }
        let mut buf = [0u8; 1024];
        let n = file.read(&mut buf).ok()?;
        if n == 0 || text.len() + n > 4096 {
            return None;
        }
        text.extend_from_slice(&buf[..n]);
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&text) {
            break v.get("child-pid")?.as_u64()?;
        }
    };
    let pid = u32::try_from(pid).ok()?;
    let pidfd = pidfd_open(pid)?;
    // The pidfd names one process for good; it is the box's only if its parent is this
    // bubblewrap.
    (parent_of(pid)? == bwrap).then_some((pidfd, pid))
}

/// A pidfd of the process numbered `pid` now.
fn pidfd_open(pid: u32) -> Option<OwnedFd> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|p| *p > 0)?;
    // SAFETY: pidfd_open with a number and no flags.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if fd < 0 {
        return None;
    }
    // SAFETY: pidfd_open returned a new descriptor that nothing else owns.
    Some(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// The parent of the process numbered `pid` now, from `/proc/<pid>/stat`.
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The answerer's process is proved, from outside the box, to run the verified program:
/// the box's PID 1 (`init`, numbered `init_pid`) has exactly one child, and that child's
/// program (`/proc/<pid>/exe`) is the file `planned` names (device and inode). Nothing the
/// answerer says is used. A reused number is never mistaken for the answerer: the child is
/// held by a pidfd from before its parent and program are read, and both it and the box's
/// PID 1 are still alive after (a process does not come back, so the reads were of them).
/// Anything that cannot be established is `false`.
fn program_proved(init: &OwnedFd, init_pid: u32, planned: (u64, u64), unobservable: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    let mut children = Vec::new();
    for e in entries {
        let Ok(e) = e else {
            return false;
        };
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if parent_of(pid) == Some(init_pid) {
            children.push(pid);
        }
    }
    let [pid] = children[..] else {
        return false;
    };
    let Some(answerer) = pidfd_open(pid) else {
        return false;
    };
    if parent_of(pid) != Some(init_pid) {
        return false;
    }
    let Ok(program) = std::fs::metadata(format!("/proc/{pid}/exe")) else {
        return false;
    };
    let alive = |fd: &OwnedFd| still_running(fd.as_raw_fd(), unobservable);
    alive(&answerer) && alive(init) && (program.dev(), program.ino()) == planned
}

/// How many times an interrupted observation of a pidfd is tried again.
const OBSERVE_TRIES: usize = 8;

/// Whether the process the pidfd `fd` names is still running, observed now: only a poll
/// that succeeded and reported no event says so. Any event (the process ended, or
/// `POLLERR`/`POLLNVAL`), an error, a descriptor that is not one (`poll` ignores a negative
/// one and reports nothing), or interruptions past [`OBSERVE_TRIES`] are not proof that it
/// runs. `unobservable` makes the observation fail as an error would (test-support).
fn still_running(fd: RawFd, unobservable: bool) -> bool {
    if fd < 0 || unobservable {
        return false;
    }
    for _ in 0..OBSERVE_TRIES {
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, no wait.
        let r = unsafe { libc::poll(&mut p, 1, 0) };
        match r {
            0 => return true,
            r if r > 0 => return false,
            _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
            _ => return false,
        }
    }
    false
}

/// Ends the box: it may end by itself within [`GRACE`] (its socket is closed); otherwise
/// its PID 1 is killed, which kills every process in its PID namespace, and bubblewrap
/// then exits. Returns bubblewrap's status, and whether teardown is confirmed: bubblewrap
/// reaped and the box's PID 1 gone (it is reaped only once every process of its namespace
/// is gone, and with them its mount namespace and scratch folder). Every wait has a
/// deadline; what is not confirmed gone by then is killed again and held ([`hold`]).
///
/// Without the box's PID 1 (`None`), teardown is never confirmed, and the box is held for
/// the rest of this process ([`BoxInit::Unknown`]) even once bubblewrap is reaped: a
/// reaped bubblewrap is not proof that the processes of its box are gone.
fn teardown(mut child: Child, pid1: Option<OwnedFd>) -> (Option<ExitStatus>, bool) {
    let mut status = wait_for(&mut child, Instant::now() + GRACE);
    if status.is_none() {
        if let Some(fd) = &pid1 {
            kill_by_pidfd(fd);
        }
        status = wait_for(&mut child, Instant::now() + TEARDOWN);
    }
    if status.is_none() {
        // bubblewrap did not end: kill it; its PID 1 dies with it (--die-with-parent).
        let _ = child.kill();
        status = wait_for(&mut child, Instant::now() + REAP);
    }
    let Some(pid1) = pid1 else {
        hold(child, BoxInit::Unknown);
        return (status, false);
    };
    let gone = readable(pid1.as_raw_fd(), Instant::now() + TEARDOWN);
    if status.is_none() || !gone {
        kill_by_pidfd(&pid1);
        hold(child, BoxInit::Known(pid1));
    }
    (status, status.is_some() && gone)
}

/// SIGKILL to the process `fd` names, and to no other.
fn kill_by_pidfd(fd: &OwnedFd) {
    // SAFETY: signals the process the pidfd names.
    unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
}

/// What is known of the box a held process started.
enum BoxInit {
    /// It started no box (`bwrap --version`, the exec probe's control): gone once reaped.
    None,
    /// The box's PID 1, by pidfd: the box is gone once its PID 1 is (every process of a
    /// PID namespace ends with its PID 1).
    Known(OwnedFd),
    /// A box whose PID 1 was never identified (bubblewrap's report missing or not
    /// verified; the check, which has none). Its processes cannot be proven absent
    /// without an identity: a reaped bubblewrap, or `--die-with-parent`, is not proof. It
    /// is never treated as gone; it stays held for the rest of this process, and every
    /// later boxed question is refused ([`Unavailable::LifecycleUnknown`]).
    Unknown,
}

/// A process the inbox started that was not confirmed gone by its deadline, or whose box
/// cannot be: held, killed, to be reaped later.
struct Held {
    child: Child,
    init: BoxInit,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

fn held() -> std::sync::MutexGuard<'static, Vec<Held>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

fn hold(child: Child, init: BoxInit) {
    held().push(Held { child, init });
}

/// Reaps, without waiting, what was held, and kills again what is still there. `Ok` when
/// nothing is held any more; [`Unavailable::LifecycleUnknown`] while a box of unknown
/// PID 1 is held (for good); otherwise [`Unavailable::CleanupPending`].
fn reap_held() -> Result<(), Unavailable> {
    let mut held = held();
    held.retain_mut(|h| {
        let reaped = matches!(h.child.try_wait(), Ok(Some(_)));
        if !reaped {
            let _ = h.child.kill();
        }
        let gone = match &h.init {
            BoxInit::None => true,
            BoxInit::Known(fd) => {
                let gone = readable(fd.as_raw_fd(), Instant::now());
                if !gone {
                    kill_by_pidfd(fd);
                }
                gone
            }
            BoxInit::Unknown => false,
        };
        !(reaped && gone)
    });
    if held.iter().any(|h| matches!(h.init, BoxInit::Unknown)) {
        Err(Unavailable::LifecycleUnknown)
    } else if held.is_empty() {
        Ok(())
    } else {
        Err(Unavailable::CleanupPending)
    }
}

/// For the tests only: forgets the held boxes of unknown PID 1 whose bubblewrap is
/// reaped, after the test has seen for itself that none of their processes is left.
/// Returns how many were forgotten. Never in a normal build: there, only a new process
/// ends the refusal.
#[cfg(feature = "test-support")]
pub fn forget_unknown_boxes() -> usize {
    let mut held = held();
    let before = held.len();
    held.retain_mut(|h| {
        !(matches!(h.init, BoxInit::Unknown) && matches!(h.child.try_wait(), Ok(Some(_))))
    });
    before - held.len()
}

fn wait_for(child: &mut Child, by: Instant) -> Option<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < by => std::thread::sleep(Duration::from_millis(2)),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clean_empty_poll_says_a_process_runs() {
        // A running process: its pidfd reports nothing.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let fd = pidfd_open(child.id()).unwrap();
        assert!(still_running(fd.as_raw_fd(), false));
        // An observation that fails is not proof, whatever the process does.
        assert!(!still_running(fd.as_raw_fd(), true));
        // An ended process: its pidfd is readable.
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!still_running(fd.as_raw_fd(), false));
        // A descriptor that is not one: poll ignores it and reports nothing, which must
        // not read as a running process.
        assert!(!still_running(-1, false));
    }

    #[test]
    fn the_programs_own_libraries_resolve() {
        let me = std::env::current_exe().unwrap();
        let binds = libraries(&me).expect("this test program's libraries");
        for (from, to) in &binds {
            assert!(from.is_absolute() && plain_absolute(to), "{from:?} {to}");
            assert!(std::fs::metadata(from).unwrap().is_file());
        }
    }

    #[test]
    fn only_the_running_program_is_itself() {
        let me = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let mine = executable_id(&open_path(&me).unwrap()).unwrap();
        assert!(is_self(&me, mine));
        let other = std::fs::canonicalize("/bin/true").unwrap();
        let theirs = executable_id(&open_path(&other).unwrap()).unwrap();
        assert_ne!(mine, theirs);
        // Neither another file at this program's path, nor this file at another path.
        assert!(!is_self(&me, theirs));
        assert!(!is_self(&other, mine));
    }

    #[test]
    fn the_program_is_opened_as_itself_never_through_a_link() {
        let dir = std::env::temp_dir().join(format!("aip-open-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink("/bin/true", &link).unwrap();
        // The link itself, opened O_PATH | O_NOFOLLOW: not a regular file.
        let fd = open_path(&link).unwrap();
        assert!(fd.as_raw_fd() > 2);
        assert_eq!(executable_id(&fd), None);
        // A file with no execute bit.
        let plain = dir.join("plain");
        std::fs::write(&plain, b"x").unwrap();
        assert_eq!(executable_id(&open_path(&plain).unwrap()), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bubblewrap_versions() {
        for (said, version) in [
            (&b"bubblewrap 0.6.1\n"[..], [0, 6, 1]),
            (b"bubblewrap 0.8.0\n", [0, 8, 0]),
            (b"bubblewrap 0.11.1", [0, 11, 1]),
            (b"bubblewrap 1.0.0\n", [1, 0, 0]),
        ] {
            assert_eq!(bwrap_version(said), Some(version), "{said:?}");
        }
        for old in [[0, 6, 1], [0, 7, 99]] {
            assert!(old < MIN_BWRAP, "{old:?}");
        }
        for new in [[0, 8, 0], [0, 11, 1], [1, 0, 0]] {
            assert!(new >= MIN_BWRAP, "{new:?}");
        }
        for bad in [
            &b""[..],
            b"\n",
            b"bubblewrap\n",
            b"bubblewrap 0.8\n",
            b"bubblewrap 0.8.0.1\n",
            b"bubblewrap 0.8.x\n",
            b"bubblewrap 0.8.\n",
            b"bubblewrap -0.8.0\n",
            b"bubblewrap +0.8.0\n",
            b"bubblewrap  0.8.0\n",
            b"bubblewrap 0.8.0 \n",
            b"bubblewrap 0.8.0\n\n",
            b"bubblewrap 0.8.0\nbubblewrap 0.6.1\n",
            b"Bubblewrap 0.8.0\n",
            b"bwrap 0.8.0\n",
            b"bubblewrap 0.9999999.0\n",
            b"bubblewrap 0.\xff.0\n",
        ] {
            assert_eq!(bwrap_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn plain_paths() {
        assert!(plain_absolute("/lib/ld-linux-aarch64.so.1"));
        for bad in ["lib/x", "/lib/../x", "/lib/./x", ""] {
            assert!(!plain_absolute(bad), "{bad}");
        }
    }
}
