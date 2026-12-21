//! The inbox's side of the closed box on macOS (Decision 017, layer 2, "macOS: a conditional
//! path, not cleared for release by this note"): it refuses any macOS not cleared (in a
//! normal build, every one for now: [`CLEARED`]), checks that its work folder is private,
//! starts the answerer directly (no bubblewrap: the answerer applies Seatbelt to itself,
//! [`super::seatbelt`]) with an empty environment, `/` as its folder, `/dev/null` as
//! standard input, output and error, no descriptor but its socket, and the resource
//! limits; watches its memory ([`Watch`]), holds the probes' controls, waits for readiness,
//! serves the question, and tears it all down ([`end_group`]).
//!
//! macOS has no pidfd and no PID namespace. Every process the inbox starts here (the check
//! and the answerer) is a direct child of the inbox, in a process group of its own: until
//! the inbox reaps it, neither its process number nor its group can be anyone else's, so
//! every signal is sent before the reap, and a process not confirmed gone is held unreaped
//! ([`hold`]) and no later question starts ([`Unavailable::CleanupPending`]).
//!
//! Before anything starts, the program to start must be this running program
//! ([`Unavailable::ProgramNotSelf`]).

use std::ffi::CStr;
#[cfg(feature = "test-support")]
use std::fs::Permissions;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
#[cfg(feature = "test-support")]
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::child::{
    await_ready, hold, hold_leftover, reap_held, wait_for, Boundary, BoxInit, GoneCheck, Run,
    ANSWERER_ARG, REAP,
};
use super::probe::Probes;
use super::serve::{serve, ModelRoute};
use super::snapshot::Snapshot;
use super::{Bounds, Ended, Limits, Outcome, Profile, Unavailable};

/// The macOS versions and builds cleared for automatic answering in a normal build, as
/// (`kern.osproductversion`, `kern.osversion`) pairs, such as ("15.7.2", "24G325"). Empty:
/// no combination is cleared until it, and the production launcher with the signed
/// distribution, has passed the native matrix (Decision 017, layer 2, "macOS: a
/// conditional path, not cleared for release by this note"). Until then a normal build
/// answers [`Unavailable::MacosNotCleared`] on every Mac.
#[cfg(any(test, not(feature = "test-support")))]
pub const CLEARED: [(&str, &str); 0] = [];

/// The test-support build's gate, for the native tests in CI: the macOS major versions the
/// hosted runner reports (GitHub's `macos-15`, Apple silicon). A checkpoint for the tests,
/// not a clearance: a normal build does not use it.
#[cfg(any(test, feature = "test-support"))]
pub const VALIDATED_MAJORS: [u32; 1] = [15];

/// How long the answerer may take to end by itself once its socket is closed, before its
/// group is killed.
const GRACE: Duration = Duration::from_millis(500);
/// How long teardown waits for the killed group to be gone.
const TEARDOWN: Duration = Duration::from_secs(5);
/// The end of the check's deadline kept for killing it and confirming it gone.
const CHECK_REAP: Duration = Duration::from_millis(500);
/// How long a held process's group is given, when it is checked again, to be gone.
const HELD_CHECK: Duration = Duration::from_millis(100);
/// The memory watch's sampling window: one reading of the answerer's footprint every
/// 10 ms. The limit is a soft bound: between two readings the answerer can pass it by what
/// it touches in that time.
const WATCH_EVERY: Duration = Duration::from_millis(10);
/// How long the watch may try for its first usable reading (the answerer has just been
/// started) before the question ends with nothing sent.
const WATCH_FIRST: Duration = Duration::from_millis(100);
/// After a failed reading, how long the watch waits to see whether the answerer ended by
/// itself (a reading can fail while a process exits) before it counts the watch lost and
/// kills it: two sampling windows, unwatched.
const WATCH_SETTLE: Duration = Duration::from_millis(20);
/// The most entries the test scratch's removal visits, and how deep it goes.
#[cfg(feature = "test-support")]
const SCRATCH_MAX_ENTRIES: usize = 1024;
#[cfg(feature = "test-support")]
const SCRATCH_MAX_DEPTH: usize = 16;
/// `proc_listpids`'s selector for the processes of one group (`<sys/proc_info.h>`).
const PROC_PGRP_ONLY: u32 = 2;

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
    // Nothing new starts while a process of an earlier question is not confirmed gone.
    if let Err(why) = reap_held() {
        return Run {
            torn_down: false,
            ..unavailable(why)
        };
    }
    let program = match supported(profile) {
        Ok(program) => program,
        Err(why) => return unavailable(why),
    };
    // Nothing is made in the work folder, nor any path in it given to Seatbelt, unless it
    // is private.
    if crate::storedir::check_private_folder(&profile.work).is_err() {
        return unavailable(Unavailable::WorkFolder);
    }
    let faults = Faults::of(profile);
    let ended = |why, torn_down| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down,
    };
    let Ok(mut scratch) = Scratch::for_tests(profile) else {
        return ended(Ended::StartFailed, true);
    };
    if let Err((why, held)) = check(
        &program,
        profile,
        &mut scratch,
        deadline.min(started + bounds.ready_time),
        &faults,
    ) {
        // A check not confirmed gone is held, with the scratch; otherwise the scratch goes.
        let removed = dispose_scratch(scratch.take(), &faults);
        return Run {
            pid: held,
            torn_down: held.is_none() && removed,
            ..unavailable(why)
        };
    }
    let Ok((mut ours, theirs)) = UnixStream::pair() else {
        let removed = dispose_scratch(scratch.take(), &faults);
        return ended(Ended::StartFailed, removed);
    };
    let Ok(probes) = Probes::make(profile) else {
        let removed = dispose_scratch(scratch.take(), &faults);
        return ended(Ended::StartFailed, removed);
    };
    let socket = theirs.as_raw_fd();
    let mut command = Command::new(&program);
    command
        .arg(ANSWERER_ARG)
        .arg("--fd")
        .arg(socket.to_string());
    if let Some(s) = &scratch {
        command.arg("--scratch").arg(&s.0);
    }
    command.args(probes.args());
    #[cfg(feature = "test-support")]
    command.args(&profile.test.answerer_args);
    // Exactly the socket crosses exec.
    let Ok(boundary) = Boundary::new(Some(socket), None) else {
        let removed = probes.remove() & dispose_scratch(scratch.take(), &faults);
        return ended(Ended::StartFailed, removed);
    };
    #[cfg(feature = "test-support")]
    let boundary = boundary.failing(profile.test.fail);
    prepare(&mut command, &profile.limits, boundary);
    let spawned = command.spawn();
    drop(theirs);
    let child = match spawned {
        Ok(child) => child,
        Err(_) => {
            let removed = probes.remove() & dispose_scratch(scratch.take(), &faults);
            return ended(Ended::StartFailed, removed);
        }
    };
    let pid = child.id();
    // One usable reading of the answerer's memory, or nothing is sent.
    let watch = Watch::start(pid as libc::pid_t, profile.limits.memory, &faults);
    let ready_by = deadline.min(Instant::now() + bounds.ready_time);
    #[cfg(feature = "test-support")]
    let mut probes = probes;
    #[cfg(feature = "test-support")]
    probes.break_control(profile.test.break_control);
    #[cfg(feature = "test-support")]
    if let Some(control) = &profile.test.exec_control {
        probes.exec_control = control.clone();
    }
    let outcome = match &watch {
        None => Outcome::Ended(Ended::WatchUnstarted),
        Some(watch) => match await_ready(&mut ours, ready_by) {
            Err(why) => Outcome::Ended(why),
            Ok(None) => Outcome::Ended(Ended::ReadyMalformed),
            Ok(Some(report)) => match probes.judge(&report) {
                Some(not) => Outcome::BoxNotHolding(not),
                // Admission: the question is sent only while the watch holds (no reading
                // failed, the limit not passed), and every model call is made only while
                // it still does.
                None => {
                    test_breach(profile, watch, BreachPoint::BeforeQuestion);
                    match watch.ended() {
                        Some(why) => Outcome::Ended(why),
                        None => {
                            let mut admitted = || {
                                test_breach(profile, watch, BreachPoint::BeforeModelCall);
                                watch.healthy() && still_admitted()
                            };
                            let served = serve(
                                &mut ours,
                                question,
                                snapshot,
                                route,
                                &mut admitted,
                                bounds,
                                deadline,
                            );
                            if matches!(served, Outcome::Answer(_)) {
                                test_breach(profile, watch, BreachPoint::AfterAnswer);
                            }
                            served
                        }
                    }
                }
            },
        },
    };
    drop(ours);
    // The watch ends before the answerer is reaped, so it never signals another process.
    let watched = watch.map(Watch::stop);
    // The answerer may end by itself within GRACE (its socket is closed); then its group
    // is killed, confirmed gone and reaped, or held.
    ended_unreaped(pid as libc::pid_t, Instant::now() + GRACE);
    let status = end_group(child, Instant::now() + TEARDOWN, &mut scratch, &faults);
    // The scratch is removed only once the group is confirmed gone; otherwise it went
    // with the held process, to be removed when that is.
    let scratch_removed = status.is_some() && dispose_scratch(scratch.take(), &faults);
    let probes_removed = probes.remove();
    let torn_down = status.is_some() && scratch_removed && probes_removed;
    // The final gate: no candidate unless the watch ended normally (no breach of the
    // limit seen, no reading failed) and teardown is confirmed. A breach seen at any time
    // ends the question as a resource cutoff, even with an answer already received and
    // its teardown confirmed.
    let outcome = match (outcome, watched) {
        (Outcome::BoxNotHolding(not), _) => Outcome::BoxNotHolding(not),
        (Outcome::Ended(Ended::WatchUnstarted), _) | (_, None) => {
            Outcome::Ended(Ended::WatchUnstarted)
        }
        (_, Some(WatchEnd::Cutoff)) => Outcome::Ended(Ended::ResourceCutoff),
        (_, Some(WatchEnd::Lost)) => Outcome::Ended(Ended::WatchLost),
        (Outcome::Answer(_), Some(WatchEnd::Normal)) if !torn_down => {
            Outcome::Ended(Ended::TeardownUnconfirmed)
        }
        (other, Some(WatchEnd::Normal)) => other,
    };
    Run {
        outcome,
        pid: Some(pid),
        status,
        torn_down,
    }
}

// ---------------------------------------------------------------------------------------
// Whether the box can run

/// The answerer's program, when this Mac is one the box may run on: Apple silicon, a
/// cleared macOS version and build (in the test-support build, a validated major version
/// instead), and a program file that resolves.
fn supported(profile: &Profile) -> Result<PathBuf, Unavailable> {
    if !cfg!(target_arch = "aarch64") {
        return Err(Unavailable::Architecture);
    }
    #[cfg(feature = "test-support")]
    {
        let version = profile.test.macos_version.clone().or_else(os_version);
        if !version.as_deref().is_some_and(validated) {
            return Err(Unavailable::MacosVersion);
        }
    }
    #[cfg(not(feature = "test-support"))]
    if !cleared(&CLEARED, os_version().as_deref(), os_build().as_deref()) {
        return Err(Unavailable::MacosNotCleared);
    }
    let program = std::fs::canonicalize(&profile.program).map_err(|_| Unavailable::Program)?;
    let executable = std::fs::metadata(&program)
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if !executable {
        return Err(Unavailable::Program);
    }
    #[cfg(feature = "test-support")]
    let trusted = profile.test.trust_program;
    #[cfg(not(feature = "test-support"))]
    let trusted = false;
    if !trusted && !is_self(&program) {
        return Err(Unavailable::ProgramNotSelf);
    }
    Ok(program)
}

/// `program` (canonical) is the running program: the path the kernel gives for this
/// process's program (`proc_pidpath`), resolved, is `program`, and both name the same file
/// (device and inode, by `stat` of each).
fn is_self(program: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(running) = running_program() else {
        return false;
    };
    let Ok(me) = std::fs::canonicalize(&running) else {
        return false;
    };
    let (Ok(running), Ok(named)) = (std::fs::metadata(&running), std::fs::metadata(program)) else {
        return false;
    };
    me == program && running.dev() == named.dev() && running.ino() == named.ino()
}

/// The path of this process's program, as the kernel gives it (`proc_pidpath`).
fn running_program() -> Option<PathBuf> {
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` has `buf.len()` writable bytes; getpid cannot fail.
    let n =
        unsafe { libc::proc_pidpath(libc::getpid(), buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    let bytes = buf.get(..n as usize)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

/// A text setting of the kernel, such as `kern.osproductversion`.
fn sysctl_text(name: &CStr) -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: `buf` has `len` writable bytes; nothing is written to the setting.
    let r = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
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

/// The running macOS version (`kern.osproductversion`, such as "15.7.2").
fn os_version() -> Option<String> {
    sysctl_text(c"kern.osproductversion")
}

/// The running macOS build (`kern.osversion`, such as "24G325").
#[cfg(any(test, not(feature = "test-support")))]
fn os_build() -> Option<String> {
    sysctl_text(c"kern.osversion")
}

/// This version and build are, both exactly, one of the `list`'s pairs.
#[cfg(any(test, not(feature = "test-support")))]
fn cleared(list: &[(&str, &str)], version: Option<&str>, build: Option<&str>) -> bool {
    match (version, build) {
        (Some(v), Some(b)) => list.iter().any(|(cv, cb)| *cv == v && *cb == b),
        _ => false,
    }
}

/// A version of the form `major[.minor[.patch]]`, in digits, whose major is listed in
/// [`VALIDATED_MAJORS`].
#[cfg(any(test, feature = "test-support"))]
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
/// any question. The check goes through the same cleanup as the answerer ([`end_group`]):
/// it is killed at [`CHECK_REAP`] before `by`, and a check not confirmed gone by `by` is
/// held and its pid returned with [`Unavailable::CleanupPending`].
fn check(
    program: &Path,
    profile: &Profile,
    scratch: &mut Option<Scratch>,
    by: Instant,
    faults: &Faults,
) -> Result<(), (Unavailable, Option<u32>)> {
    let refused = |why| (why, None);
    let mut command = Command::new(program);
    command.arg(ANSWERER_ARG).arg("--check");
    if let Some(s) = scratch.as_ref() {
        command.arg("--scratch").arg(&s.0);
    }
    #[cfg(feature = "test-support")]
    command.args(&profile.test.check_args);
    // No descriptor crosses exec but the standard ones.
    let boundary = Boundary::new(None, None).map_err(|_| refused(Unavailable::Confinement))?;
    prepare(&mut command, &profile.limits, boundary);
    let child = command.spawn().map_err(|_| refused(Unavailable::Program))?;
    let pid = child.id();
    let kill_by = by.checked_sub(CHECK_REAP).unwrap_or(by);
    let ended = ended_unreaped(pid as libc::pid_t, kill_by);
    match (ended, end_group(child, by, scratch, faults)) {
        (_, None) => Err((Unavailable::CleanupPending, Some(pid))),
        (true, Some(status)) if status.success() => Ok(()),
        (true, Some(_)) => Err(refused(Unavailable::Confinement)),
        (false, Some(_)) => Err(refused(Unavailable::CheckTimedOut)),
    }
}

/// Sets what every process the inbox starts for the box gets: an empty environment, `/`
/// as its folder, `/dev/null` as standard input, output and error, a process group of its
/// own, the resource limits, and no descriptor but the ones `boundary` keeps: the inbox's
/// one descriptor boundary ([`Boundary`]), the same as for every answerer it starts. Any
/// error fails the spawn.
fn prepare(command: &mut Command, limits: &Limits, mut boundary: Boundary) {
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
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
    // async-signal-safe system calls (Boundary::apply's proc_pidinfo and fcntl, then
    // setrlimit) on copied values and memory it owns, allocated before the fork.
    unsafe {
        command.pre_exec(move || {
            boundary.apply()?;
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
}

// ---------------------------------------------------------------------------------------
// Simulated failures, for the tests

/// A failure the tests can switch on ([`super::Faults`]).
#[derive(Clone, Copy)]
enum Fault {
    Watch,
    Killpg,
    GroupSurvives,
    ScratchRemoval,
}

/// The failures switched on: the profile's in the test-support build; none in a normal
/// build.
#[cfg(feature = "test-support")]
#[derive(Clone)]
struct Faults(Arc<super::Faults>);

#[cfg(not(feature = "test-support"))]
#[derive(Clone)]
struct Faults;

impl Faults {
    fn of(profile: &Profile) -> Faults {
        #[cfg(feature = "test-support")]
        {
            Faults(profile.test.faults.clone())
        }
        #[cfg(not(feature = "test-support"))]
        {
            let _ = profile;
            Faults
        }
    }

    fn on(&self, which: Fault) -> bool {
        #[cfg(feature = "test-support")]
        {
            let f = &self.0;
            super::Faults::on(match which {
                Fault::Watch => &f.watch,
                Fault::Killpg => &f.killpg,
                Fault::GroupSurvives => &f.group_survives,
                Fault::ScratchRemoval => &f.scratch_removal,
            })
        }
        #[cfg(not(feature = "test-support"))]
        {
            let _ = which;
            false
        }
    }
}

/// Where the launcher lets a test mark a breach of the memory limit
/// ([`super::TestHooks::breach_at`]).
#[derive(Clone, Copy)]
enum BreachPoint {
    BeforeQuestion,
    BeforeModelCall,
    AfterAnswer,
}

/// In the test-support build, when the test chose this point: the watch sees a breach
/// here, as a reading past the limit would ([`Watch::cut_off`]). Nothing in a normal
/// build.
fn test_breach(profile: &Profile, watch: &Watch, here: BreachPoint) {
    #[cfg(feature = "test-support")]
    {
        use super::BreachAt;
        let chosen = matches!(
            (profile.test.breach_at, here),
            (Some(BreachAt::BeforeQuestion), BreachPoint::BeforeQuestion)
                | (
                    Some(BreachAt::BeforeModelCall),
                    BreachPoint::BeforeModelCall
                )
                | (Some(BreachAt::AfterAnswer), BreachPoint::AfterAnswer)
        );
        if chosen {
            watch.cut_off();
        }
    }
    #[cfg(not(feature = "test-support"))]
    {
        let _ = (profile, watch, here);
    }
}

// ---------------------------------------------------------------------------------------
// The scratch folder (the tests' acts only)

/// A scratch folder for the tests' acts: the test-support build makes one under the work
/// folder (mode 0700) when a test asks ([`super::TestHooks::scratch`]). A production
/// (normal) build never makes one: its answerer has no writable scratch and can write
/// nothing, so it never has a scratch to remove.
///
/// A scratch is removed only once every process that could write there is confirmed
/// gone, and it is kept, with the admission of later questions held
/// ([`Unavailable::CleanupPending`]), until its absence is confirmed ([`dispose_scratch`]).
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
struct Scratch(PathBuf);

impl Scratch {
    /// The test scratch, if the test asked for one. `work` was checked private.
    fn for_tests(profile: &Profile) -> io::Result<Option<Scratch>> {
        #[cfg(feature = "test-support")]
        if profile.test.scratch {
            let path = profile
                .work
                .join(format!("scratch-{}", super::probe::random_hex(8)?));
            std::fs::DirBuilder::new().mode(0o700).create(&path)?;
            std::fs::set_permissions(&path, Permissions::from_mode(0o700))?;
            return Ok(Some(Scratch(path)));
        }
        let _ = profile;
        Ok(None)
    }

    /// Removes the folder and what is in it, within a bound: at most
    /// [`SCRATCH_MAX_ENTRIES`] entries, [`SCRATCH_MAX_DEPTH`] folders deep, never following
    /// a link. Called only once every process that could write there is confirmed gone,
    /// and again until it is confirmed gone. Whether the folder is confirmed gone: only
    /// `NotFound` says so.
    fn remove(&self, faults: &Faults) -> bool {
        if faults.on(Fault::ScratchRemoval) {
            return false;
        }
        #[cfg(feature = "test-support")]
        {
            let mut budget = SCRATCH_MAX_ENTRIES;
            let _ = remove_tree(&self.0, 0, &mut budget);
        }
        std::fs::symlink_metadata(&self.0).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    }
}

/// Removes the scratch, if there is one, once every process that could write there is
/// confirmed gone; whether it is confirmed gone now. One not confirmed gone is kept and
/// held ([`hold_leftover`]): later questions are refused ([`Unavailable::CleanupPending`])
/// until a later removal confirms its absence.
fn dispose_scratch(scratch: Option<Scratch>, faults: &Faults) -> bool {
    let Some(scratch) = scratch else {
        return true;
    };
    if scratch.remove(faults) {
        return true;
    }
    let faults = faults.clone();
    hold_leftover(Box::new(move || scratch.remove(&faults)));
    false
}

/// Removes `path` and what is beneath it, never following a link: its flags are cleared
/// (an immutable flag would stop the removal) and each folder is made the owner's to
/// empty. Stops, with an error, past the entry budget or the depth.
#[cfg(feature = "test-support")]
fn remove_tree(path: &Path, depth: usize, budget: &mut usize) -> io::Result<()> {
    if *budget == 0 || depth > SCRATCH_MAX_DEPTH {
        return Err(io::Error::other("the scratch is beyond the removal bound"));
    }
    *budget -= 1;
    let meta = std::fs::symlink_metadata(path)?;
    if let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
        // SAFETY: a NUL-terminated path; lchflags does not follow a link.
        unsafe { libc::lchflags(c.as_ptr(), 0) };
    }
    if meta.is_dir() {
        // A folder by lstat: not a link, so setting its mode does not follow one.
        std::fs::set_permissions(path, Permissions::from_mode(0o700))?;
        for entry in std::fs::read_dir(path)? {
            remove_tree(&entry?.path(), depth + 1, budget)?;
        }
        std::fs::remove_dir(path)
    } else {
        std::fs::remove_file(path)
    }
}

// ---------------------------------------------------------------------------------------
// The answerer's memory

const WATCHING: u8 = 0;
/// The answerer passed the limit and was killed: a resource cutoff. Terminal: no question
/// or model call is admitted after it, and no candidate is kept.
const EXCEEDED: u8 = 1;
/// A reading failed while the answerer ran: it was killed, and the watch failed.
const LOST: u8 = 2;

/// How the watch ended ([`Watch::stop`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchEnd {
    /// No breach seen and no reading failed: the answerer ran, or ended, within the limit.
    Normal,
    /// A reading failed while the answerer ran, or the watch thread failed.
    Lost,
    /// A reading passed the limit: the answerer was cut off.
    Cutoff,
}

/// The memory limit on macOS: a thread of the inbox reads the answerer's physical
/// footprint every [`WATCH_EVERY`] (the sampling window) and kills its group past the
/// limit. It is a sampled, soft bound, not a hard cap: between two readings the answerer
/// can pass the limit by what it touches in that time.
///
/// It fails closed. Without a usable first reading the watch does not start, and nothing is
/// sent ([`Ended::WatchUnstarted`]). A reading that fails while the answerer runs (one that
/// did not end by itself within [`WATCH_SETTLE`]) kills it and marks the watch lost, as
/// does a watch thread that cannot be joined; no candidate comes from a question whose
/// watch did not end healthy ([`Ended::WatchLost`]). A reading past the limit kills it
/// and is terminal too: no question or model call is admitted after it, and no candidate
/// is kept, even one already received ([`Ended::ResourceCutoff`]).
struct Watch {
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    pid: libc::pid_t,
    state: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Watch {
    /// Takes the first reading here (tried for up to [`WATCH_FIRST`]), then watches; `None`
    /// without a usable first reading or a thread to watch with.
    fn start(pid: libc::pid_t, limit: u64, faults: &Faults) -> Option<Watch> {
        let by = Instant::now() + WATCH_FIRST;
        let first = loop {
            match reading(pid, faults) {
                Some(bytes) => break bytes,
                None if Instant::now() < by => std::thread::sleep(Duration::from_millis(2)),
                None => return None,
            }
        };
        let state = Arc::new(AtomicU8::new(WATCHING));
        if first > limit {
            mark(&state, EXCEEDED, pid);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (stopped, marked, faults) = (stop.clone(), state.clone(), faults.clone());
        let thread = std::thread::Builder::new()
            .name("answerer-memory".into())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) && marked.load(Ordering::Acquire) == WATCHING
                {
                    match reading(pid, &faults) {
                        Some(bytes) if bytes > limit => mark(&marked, EXCEEDED, pid),
                        Some(_) => std::thread::sleep(WATCH_EVERY),
                        // Nothing left to watch: it ended by itself.
                        None if ended_unreaped(pid, Instant::now() + WATCH_SETTLE) => return,
                        None => mark(&marked, LOST, pid),
                    }
                }
            })
            .ok()?;
        Some(Watch {
            pid,
            state,
            stop,
            thread,
        })
    }

    /// No reading has failed and the limit has not been passed, so far.
    fn healthy(&self) -> bool {
        self.ended().is_none()
    }

    /// Why the question must end because of the watch so far: a breach of the limit seen
    /// ([`Ended::ResourceCutoff`]) or a reading failed ([`Ended::WatchLost`]).
    fn ended(&self) -> Option<Ended> {
        match self.state.load(Ordering::Acquire) {
            WATCHING => None,
            EXCEEDED => Some(Ended::ResourceCutoff),
            _ => Some(Ended::WatchLost),
        }
    }

    /// The tests' breach ([`test_breach`]): what a reading past the limit does.
    #[cfg(feature = "test-support")]
    fn cut_off(&self) {
        mark(&self.state, EXCEEDED, self.pid);
    }

    /// Stops the watch; returns once it can no longer signal anything. How it ended: a
    /// breach seen is a cutoff, whatever else happened; a failed reading, or a thread that
    /// could not be joined, is a lost watch.
    fn stop(self) -> WatchEnd {
        self.stop.store(true, Ordering::Release);
        let joined = self.thread.join().is_ok();
        match self.state.load(Ordering::Acquire) {
            EXCEEDED => WatchEnd::Cutoff,
            WATCHING if joined => WatchEnd::Normal,
            _ => WatchEnd::Lost,
        }
    }
}

/// Marks the watch's end (`EXCEEDED` or `LOST`), then kills the answerer's group: marked
/// first, so admission refuses from no later than the kill. The first mark stands.
fn mark(state: &AtomicU8, why: u8, pid: libc::pid_t) {
    let _ = state.compare_exchange(WATCHING, why, Ordering::AcqRel, Ordering::Acquire);
    kill_now(pid);
}

/// SIGKILL to the answerer's group, from the watch. The answerer is reaped only after the
/// watch is joined ([`Watch::stop`]), so its group is still its own; teardown confirms the
/// group gone.
fn kill_now(pid: libc::pid_t) {
    // SAFETY: a signal to the group of a child not reaped yet.
    unsafe { libc::killpg(pid, libc::SIGKILL) };
}

/// One reading of the answerer's footprint.
fn reading(pid: libc::pid_t, faults: &Faults) -> Option<u64> {
    if faults.on(Fault::Watch) {
        return None;
    }
    footprint(pid)
}

/// The physical footprint of process `pid`, in bytes (`proc_pid_rusage`).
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

// ---------------------------------------------------------------------------------------
// The processes' end: one contract for the check and the answerer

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

/// SIGKILL to the group of `pid` (a child not reaped yet, the leader of its own group);
/// whether that worked: sent, or no process of the group was left to send it to.
///
/// On macOS, a group whose only member is its ended, unreaped leader answers `EPERM`, not
/// `ESRCH` (seen on the Apple silicon runner: `killpg` = -1, errno 1, while
/// `proc_listpids` still listed the zombie leader and nothing else). That answer counts as
/// "nothing left to signal" only when the leader is confirmed ended and no other process is
/// listed in the group; any other refusal is a failure.
fn kill_group(pid: libc::pid_t, faults: &Faults) -> bool {
    if faults.on(Fault::Killpg) {
        return false;
    }
    // SAFETY: a signal to the group of a child not reaped yet: still its own.
    let r = unsafe { libc::killpg(pid, libc::SIGKILL) };
    if r == 0 {
        return true;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => true,
        Some(libc::EPERM) => {
            ended_unreaped(pid, Instant::now()) && others_in_group(pid, pid) == Some(0)
        }
        _ => false,
    }
}

/// The processes of group `pgid` other than `leader`, or `None` when they cannot be
/// listed. A full buffer counts as at least one.
fn others_in_group(pgid: libc::pid_t, leader: libc::pid_t) -> Option<usize> {
    let mut pids = [0 as libc::pid_t; 64];
    let size = std::mem::size_of_val(&pids) as libc::c_int;
    // SAFETY: `pids` has `size` writable bytes.
    let r =
        unsafe { libc::proc_listpids(PROC_PGRP_ONLY, pgid as u32, pids.as_mut_ptr().cast(), size) };
    if r < 0 {
        return None;
    }
    let n = (r as usize / std::mem::size_of::<libc::pid_t>()).min(pids.len());
    Some(pids[..n].iter().filter(|&&p| p != 0 && p != leader).count())
}

/// Whether the group of `pid` is gone by `by`: its leader (`pid`, unreaped) has ended,
/// and no other process is listed in the group.
fn group_gone(pid: libc::pid_t, by: Instant, faults: &Faults) -> bool {
    loop {
        if faults.on(Fault::GroupSurvives) {
            return false;
        }
        if ended_unreaped(pid, Instant::now()) && others_in_group(pid, pid) == Some(0) {
            return true;
        }
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Ends `child` and its group, by `by`: the group is killed (the result checked), confirmed
/// gone, and the child reaped; its status then. Every wait has a deadline. Otherwise
/// `None`, and the child is held unreaped ([`hold`]), its number and group still its own,
/// with the scratch, which is removed only once the group is confirmed gone; later
/// questions are refused until then ([`Unavailable::CleanupPending`]).
fn end_group(
    mut child: Child,
    by: Instant,
    scratch: &mut Option<Scratch>,
    faults: &Faults,
) -> Option<ExitStatus> {
    let pid = child.id() as libc::pid_t;
    if kill_group(pid, faults) && group_gone(pid, by, faults) {
        // The leader has ended: its reap is immediate.
        if let Some(status) = wait_for(&mut child, Instant::now() + REAP) {
            return Some(status);
        }
    }
    hold(
        child,
        BoxInit::Known(held_check(pid, scratch.take(), faults.clone())),
    );
    None
}

/// What a held process's group must be before it is released: killed again, and gone
/// (within [`HELD_CHECK`]); only then is its scratch removed, and the process is released
/// only once the scratch's absence is confirmed. Until then the scratch is kept, and its
/// removal tried again at each check.
fn held_check(pid: libc::pid_t, mut scratch: Option<Scratch>, faults: Faults) -> GoneCheck {
    Box::new(move || {
        if !(kill_group(pid, &faults) && group_gone(pid, Instant::now() + HELD_CHECK, &faults)) {
            return false;
        }
        if scratch.as_ref().is_some_and(|s| !s.remove(&faults)) {
            return false;
        }
        scratch = None;
        true
    })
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
    fn no_mac_is_cleared_for_a_normal_build_yet() {
        assert!(CLEARED.is_empty());
        assert!(!cleared(
            &CLEARED,
            os_version().as_deref(),
            os_build().as_deref()
        ));
        // A listed pair clears exactly that version and build.
        let list = [("15.7.2", "24G325")];
        assert!(cleared(&list, Some("15.7.2"), Some("24G325")));
        for (v, b) in [
            (Some("15.7.2"), Some("24G326")),
            (Some("15.7.3"), Some("24G325")),
            (Some("15.7"), Some("24G325")),
            (None, Some("24G325")),
            (Some("15.7.2"), None),
        ] {
            assert!(!cleared(&list, v, b), "{v:?} {b:?}");
        }
    }

    #[test]
    fn this_mac_reports_a_version_and_a_build() {
        let v = os_version().expect("kern.osproductversion");
        assert!(v.split('.').next().unwrap().parse::<u32>().is_ok(), "{v}");
        let b = os_build().expect("kern.osversion");
        assert!(
            !b.is_empty() && b.bytes().all(|c| c.is_ascii_alphanumeric()),
            "{b}"
        );
    }
}
