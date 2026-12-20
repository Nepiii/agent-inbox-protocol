//! The inbox's side of the closed box on macOS (Decision 017, layer 2, "macOS: a conditional
//! path, not cleared for release by this note"): it refuses any macOS version not
//! validated, starts the answerer directly (no bubblewrap: the answerer applies Seatbelt to
//! itself, [`super::seatbelt`]) with an empty environment, `/` as its folder, `/dev/null`
//! as standard input, output and error, no descriptor but its socket, the resource limits
//! and a private scratch folder of its own; holds the probes' controls, waits for
//! readiness, serves the question, and tears it all down.
//!
//! macOS has no pidfd and no PID namespace. The answerer is a direct child of the inbox,
//! in a process group of its own: until the inbox reaps it, neither its process number nor
//! its group can be anyone else's, so every signal is sent before the reap.

use std::ffi::CStr;
use std::fs::Permissions;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::child::{await_ready, wait_for, wait_until, Run, ANSWERER_ARG};
use super::probe::{random_hex, Probes};
use super::serve::{serve, ModelRoute};
use super::snapshot::Snapshot;
use super::{Bounds, Ended, Limits, Outcome, Profile, Unavailable};

/// The macOS major versions where the box has been validated: exactly the one the hosted
/// CI runner (GitHub's `macos-15`, Apple silicon) reports, where the box tests run. Any
/// other version is refused until it is validated the same way.
pub const VALIDATED_MAJORS: [u32; 1] = [15];

/// How long the answerer may take to end by itself once its socket is closed, before it is
/// killed.
const GRACE: Duration = Duration::from_millis(500);
/// How long teardown waits for the killed answerer.
const TEARDOWN: Duration = Duration::from_secs(5);
/// How often the inbox samples the answerer's memory.
const WATCH_EVERY: Duration = Duration::from_millis(10);
/// The highest descriptor limit under which every descriptor is marked close-on-exec one
/// by one (macOS has no close_range).
const MOST_FDS: u64 = 1 << 20;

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
    let program = match supported(profile) {
        Ok(program) => program,
        Err(why) => return unavailable(why),
    };
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down: true,
    };
    let Ok(scratch) = Scratch::make(&profile.work) else {
        return ended(Ended::StartFailed);
    };
    if let Err(why) = check(
        &program,
        profile,
        &scratch.0,
        deadline.min(started + bounds.ready_time),
    ) {
        scratch.remove();
        return unavailable(why);
    }
    let Ok((mut ours, theirs)) = UnixStream::pair() else {
        scratch.remove();
        return ended(Ended::StartFailed);
    };
    let Ok(probes) = Probes::make(profile) else {
        scratch.remove();
        return ended(Ended::StartFailed);
    };
    let socket = theirs.as_raw_fd();
    let mut command = Command::new(&program);
    command
        .arg(ANSWERER_ARG)
        .arg("--fd")
        .arg(socket.to_string())
        .arg("--scratch")
        .arg(&scratch.0)
        .args(probes.args());
    #[cfg(feature = "test-support")]
    command.args(&profile.test.answerer_args);
    let spawned = prepare(&mut command, &profile.limits, Some(socket)).and_then(|()| {
        let mut child = command.spawn()?;
        match Watch::start(child.id(), profile.limits.memory) {
            Ok(watch) => Ok((child, watch)),
            Err(e) => {
                // No memory limit without the watch: the answerer does not run.
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    });
    drop(theirs);
    let (mut child, watch) = match spawned {
        Ok(started) => started,
        Err(_) => {
            probes.remove();
            scratch.remove();
            return ended(Ended::StartFailed);
        }
    };
    let ready_by = deadline.min(Instant::now() + bounds.ready_time);
    #[cfg(feature = "test-support")]
    let mut probes = probes;
    #[cfg(feature = "test-support")]
    probes.break_control(profile.test.break_control);
    let outcome = match await_ready(&mut ours, ready_by) {
        Err(why) => Outcome::Ended(why),
        Ok(None) => Outcome::Ended(Ended::ReadyMalformed),
        Ok(Some(report)) => match probes.judge(&report) {
            Some(not) => Outcome::BoxNotHolding(not),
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
    };
    drop(ours);
    watch.stop();
    let status = teardown(&mut child);
    probes.remove();
    let removed = scratch.remove();
    Run {
        outcome,
        pid: Some(child.id()),
        status,
        torn_down: status.is_some() && removed,
    }
}

// ---------------------------------------------------------------------------------------
// Whether the box can run

/// The answerer's program, when this Mac is one the box is validated on: Apple silicon, a
/// listed macOS version, and a program file that resolves.
fn supported(profile: &Profile) -> Result<PathBuf, Unavailable> {
    if !cfg!(target_arch = "aarch64") {
        return Err(Unavailable::Architecture);
    }
    #[cfg(feature = "test-support")]
    let version = profile.test.macos_version.clone().or_else(os_version);
    #[cfg(not(feature = "test-support"))]
    let version = os_version();
    if !version.as_deref().is_some_and(validated) {
        return Err(Unavailable::MacosVersion);
    }
    let program = std::fs::canonicalize(&profile.program).map_err(|_| Unavailable::Program)?;
    let executable = std::fs::metadata(&program)
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if !executable {
        return Err(Unavailable::Program);
    }
    Ok(program)
}

/// The running macOS version (`kern.osproductversion`, such as "15.7.2").
fn os_version() -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: `buf` has `len` writable bytes; nothing is written to the setting.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if r != 0 {
        return None;
    }
    let text = CStr::from_bytes_until_nul(buf.get(..len)?).ok()?;
    Some(text.to_str().ok()?.to_owned())
}

/// A version of the form `major[.minor[.patch]]`, in digits, whose major is listed in
/// [`VALIDATED_MAJORS`].
fn validated(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    let digits = |p: &&str| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit());
    parts.len() <= 3
        && parts.iter().all(digits)
        && parts[0]
            .parse::<u32>()
            .is_ok_and(|major| VALIDATED_MAJORS.contains(&major))
}

/// Runs the answerer once in its check mode (it applies the profile and exits 0, with no
/// socket and no question): a profile that cannot be applied here refuses the box before
/// any question.
fn check(
    program: &Path,
    profile: &Profile,
    scratch: &Path,
    by: Instant,
) -> Result<(), Unavailable> {
    let mut command = Command::new(program);
    command
        .arg(ANSWERER_ARG)
        .arg("--check")
        .arg("--scratch")
        .arg(scratch);
    #[cfg(feature = "test-support")]
    command.args(&profile.test.check_args);
    prepare(&mut command, &profile.limits, None).map_err(|_| Unavailable::Confinement)?;
    let mut child = command.spawn().map_err(|_| Unavailable::Program)?;
    match wait_until(&mut child, by) {
        Some(status) if status.success() => Ok(()),
        _ => Err(Unavailable::Confinement),
    }
}

/// Sets what every process the inbox starts for the box gets: an empty environment, `/`
/// as its folder, `/dev/null` as standard input, output and error, a process group of its
/// own, the resource limits, and no descriptor but `keep` (in the child, every other one is
/// made close-on-exec and `keep` inheritable).
fn prepare(command: &mut Command, limits: &Limits, keep: Option<RawFd>) -> io::Result<()> {
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // Every descriptor this process can hold is below a bound that a lowered soft limit
    // does not shrink: the hard limit when it is finite, otherwise the kernel's per-process
    // maximum (kern.maxfilesperproc). Without a bound we can trust, nothing is started.
    let top = descriptor_bound()?;
    // macOS enforces no address-space limit a process can start under (RLIMIT_AS cannot
    // be set below what its shared library region already maps): the memory limit is the
    // inbox's watch of the answerer's footprint ([`Watch`]).
    let limits = [
        (libc::RLIMIT_CPU, limits.cpu_seconds),
        (libc::RLIMIT_FSIZE, limits.file_size),
        (libc::RLIMIT_NOFILE, limits.open_files),
        // No core file: it would hold the question and the passages.
        (libc::RLIMIT_CORE, 0),
    ];
    // SAFETY: the closure runs in the child between fork and exec and makes only
    // async-signal-safe system calls (fcntl, setrlimit) on copied values.
    unsafe {
        command.pre_exec(move || {
            for fd in 3..top {
                if Some(fd) != keep {
                    // A number that is not open fails with EBADF, which is fine.
                    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            if let Some(fd) = keep {
                if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            for (resource, value) in limits {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok(())
}

/// The bound below which every descriptor of this process lies, whatever the soft limit
/// is now: the hard RLIMIT_NOFILE when finite, else `kern.maxfilesperproc`. It fails
/// closed when neither can be read or the bound is above [`MOST_FDS`].
fn descriptor_bound() -> io::Result<RawFd> {
    // SAFETY: an all-zero rlimit is a valid value to be overwritten.
    let mut now: libc::rlimit = unsafe { std::mem::zeroed() };
    // SAFETY: `now` is writable.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut now) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let bound = if now.rlim_max != libc::RLIM_INFINITY {
        now.rlim_max
    } else {
        let mut value: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let name = b"kern.maxfilesperproc\0";
        // SAFETY: the name is NUL-terminated; `value` and `size` are writable and match.
        let r = unsafe {
            libc::sysctlbyname(
                name.as_ptr().cast(),
                (&mut value as *mut libc::c_int).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 || value <= 0 {
            return Err(io::Error::other(
                "the descriptor bound cannot be read: nothing was started",
            ));
        }
        value as libc::rlim_t
    };
    if bound > MOST_FDS {
        return Err(io::Error::other("too many descriptors to close"));
    }
    Ok(bound as RawFd)
}

// ---------------------------------------------------------------------------------------
// The scratch folder

/// The question's private scratch folder: made by the inbox (mode 0700) under its private
/// work folder, as a real path (Seatbelt matches resolved paths), and removed after.
struct Scratch(PathBuf);

impl Scratch {
    fn make(work: &Path) -> io::Result<Scratch> {
        let path = std::fs::canonicalize(work)?.join(format!("scratch-{}", random_hex(8)?));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        std::fs::set_permissions(&path, Permissions::from_mode(0o700))?;
        Ok(Scratch(path))
    }

    /// Removes the folder and whatever the answerer left in it; whether it is gone.
    fn remove(self) -> bool {
        open_up(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
        std::fs::symlink_metadata(&self.0).is_err()
    }
}

/// Clears the flags of `path` and everything beneath it (an immutable flag would stop the
/// removal) and gives the owner every right on each folder, never following a link.
fn open_up(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
        // SAFETY: a NUL-terminated path; lchflags does not follow a link.
        unsafe { libc::lchflags(c.as_ptr(), 0) };
    }
    if meta.is_dir() {
        let _ = std::fs::set_permissions(path, Permissions::from_mode(0o700));
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            open_up(&entry.path());
        }
    }
}

// ---------------------------------------------------------------------------------------
// The answerer's process

/// The memory limit on macOS: a thread of the inbox samples the answerer's physical
/// footprint every [`WATCH_EVERY`] and kills it past the limit. Between two samples the
/// answerer can pass the limit by what it writes in that time.
struct Watch {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Watch {
    fn start(pid: u32, limit: u64) -> io::Result<Watch> {
        let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("answerer-memory".into())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    if footprint(pid).is_some_and(|bytes| bytes > limit) {
                        // SAFETY: the answerer is reaped only after this thread is joined
                        // ([`Watch::stop`]), so `pid` is still the answerer's.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                        return;
                    }
                    std::thread::sleep(WATCH_EVERY);
                }
            })?;
        Ok(Watch { stop, thread })
    }

    /// Stops the watch; returns once it can no longer signal anything.
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

/// The physical footprint of process `pid`, in bytes.
fn footprint(pid: libc::pid_t) -> Option<u64> {
    // SAFETY: an all-zero rusage_info_v2 is a valid value to be overwritten.
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a writable rusage_info_v2, the flavour asked for.
    let r = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            (&mut info as *mut libc::rusage_info_v2).cast(),
        )
    };
    (r == 0).then_some(info.ri_phys_footprint)
}

/// Whether process `pid`, a child of this one, has ended by `by`, without reaping it.
fn ended_unreaped(pid: libc::pid_t, by: Instant) -> bool {
    loop {
        // SAFETY: an all-zero siginfo_t is a valid value to be overwritten.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is writable; WNOWAIT leaves the child to be reaped later.
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if r == 0 && info.si_pid == pid {
            return true;
        }
        if r != 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Ends the answerer: it may end by itself within [`GRACE`] (its socket is closed); then,
/// still unreaped, its whole process group is killed (the answerer, and anything it could
/// have started despite the profile), and it is reaped. Its status, when it was reaped.
fn teardown(child: &mut Child) -> Option<ExitStatus> {
    let pid = child.id() as libc::pid_t;
    ended_unreaped(pid, Instant::now() + GRACE);
    // SAFETY: the answerer is not reaped yet, so its group (its own number, from
    // `process_group(0)`) is still its own.
    unsafe { libc::killpg(pid, libc::SIGKILL) };
    let mut status = wait_for(child, Instant::now() + TEARDOWN);
    if status.is_none() {
        let _ = child.kill();
        status = child.wait().ok();
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_versions_are_validated() {
        for ok in ["15", "15.0", "15.7.2"] {
            assert!(validated(ok), "{ok}");
        }
        for bad in [
            "", "14.7", "16.0", "26.1", "1.15", "15.", ".15", "15.0.0.1", "15a", "+15", " 15",
            "015x",
        ] {
            assert!(!validated(bad), "{bad}");
        }
    }

    #[test]
    fn this_mac_reports_a_version() {
        let v = os_version().expect("kern.osproductversion");
        assert!(v.split('.').next().unwrap().parse::<u32>().is_ok(), "{v}");
    }
}
