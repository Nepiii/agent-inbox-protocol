//! The fork-to-exec lock race, handled once for every test (#115, #49).
//!
//! A child process starts with copies of every open file of the test process, and its
//! `exec` closes them (they are all close-on-exec); that close can finish shortly after
//! `Command::spawn` has returned. A file lock (`flock`: an agent's store, a marker store,
//! an endpoint directory) that another test thread drops meanwhile stays held by the
//! copy for that moment, and an immediate reopen sees it in use. Tests run in parallel
//! threads of one process, so this is kept apart by one guard:
//!
//! - every child is started through [`spawn`], [`output`] or [`status`]: under the guard,
//!   which is kept until the child holds none of the close-on-exec files and directories
//!   this process had open when it was started (the copies its `exec` closes; a file given
//!   on purpose, such as standard output redirected to a file, stays and is not waited for) (on Linux, read from `/proc`, failing the test if that
//!   cannot be confirmed; elsewhere, a short settle, a heuristic);
//! - every lock is taken through [`quietly`] or [`quietly_async`], under the guard: so a
//!   lock is never taken between a starter's snapshot and its fork, and every lock a child
//!   can inherit is in the snapshot its starter waits on.
//!
//! The guard is re-entrant on one thread, so a test may also hold it for its whole run
//! ([`hold`]), as the endpoint tests do. The program itself is not affected: it starts no
//! child while it could reopen a lock (its only child is `stty`, run to its end, before
//! the store is opened).

// Each test file includes this module and uses part of it.
#![allow(dead_code)]

use std::cell::Cell;
use std::process::{Child, Command, ExitStatus, Output};
use std::sync::{Mutex, MutexGuard};

static GUARD: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// The guard, or nothing if this thread already holds it.
pub struct Held(Option<MutexGuard<'static, ()>>);

impl Drop for Held {
    fn drop(&mut self) {
        if self.0.is_some() {
            HELD.with(|h| h.set(false));
        }
    }
}

/// Takes the guard (also when a test that held it failed), unless this thread holds it.
pub fn hold() -> Held {
    if HELD.with(Cell::get) {
        return Held(None);
    }
    let guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    HELD.with(|h| h.set(true));
    Held(Some(guard))
}

/// Opens a lock under the guard: no child is being started while it is taken, so no
/// child started from here on can have a copy that the starter does not know about (the
/// starter snapshots this process's files under the guard, before it forks).
pub fn quietly<T>(open: impl FnOnce() -> T) -> T {
    let _held = hold();
    open()
}

/// [`quietly`] for an asynchronous open such as `Agent::open`, which takes its lock
/// synchronously, before its first wait: the guard is held for that first poll only, and
/// released before the open waits on anything (the relay), so that nothing is held up
/// by an open that waits.
pub async fn quietly_async<F: std::future::Future>(open: F) -> F::Output {
    use std::task::Poll;
    let mut open = std::pin::pin!(open);
    let first = {
        let _held = hold();
        std::future::poll_fn(|cx| Poll::Ready(open.as_mut().poll(cx))).await
    };
    match first {
        Poll::Ready(done) => done,
        Poll::Pending => open.await,
    }
}

/// Runs a future's first step now: for an open made with [`quietly_async`], the step that
/// takes the guard and the lock. A test that limits how long an open may take calls this
/// first, so that the limit times the open, not the wait for the guard.
pub async fn first_step<F: std::future::Future>(
    mut open: std::pin::Pin<&mut F>,
) -> std::task::Poll<F::Output> {
    std::future::poll_fn(|cx| std::task::Poll::Ready(open.as_mut().poll(cx))).await
}

/// Starts a child under the guard, and keeps the guard until the child no longer holds
/// copies of this process's files.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let _held = hold();
    let ours = open_files();
    let mut child = command.spawn()?;
    settle(&mut child, &ours);
    Ok(child)
}

/// Runs a child to its end under the guard: once it has exited, it holds nothing.
pub fn output(command: &mut Command) -> std::io::Result<Output> {
    let _held = hold();
    command.output()
}

/// [`output`], for the exit status only.
pub fn status(command: &mut Command) -> std::io::Result<ExitStatus> {
    let _held = hold();
    command.status()
}

/// [`spawn`], [`output`] and [`status`] as methods, so that a test's own `Command` chain
/// starts its child under the guard: `.guarded_status()` in place of `.status()`.
pub trait Guarded {
    fn guarded_spawn(&mut self) -> std::io::Result<Child>;
    fn guarded_output(&mut self) -> std::io::Result<Output>;
    fn guarded_status(&mut self) -> std::io::Result<ExitStatus>;
}

impl Guarded for Command {
    fn guarded_spawn(&mut self) -> std::io::Result<Child> {
        spawn(self)
    }
    fn guarded_output(&mut self) -> std::io::Result<Output> {
        output(self)
    }
    fn guarded_status(&mut self) -> std::io::Result<ExitStatus> {
        status(self)
    }
}

/// The regular files and directories this process has open, as (device, inode): what a
/// lock is held on (an agent's store and a marker store lock a file; an endpoint locks its
/// directory).
#[cfg(target_os = "linux")]
pub fn open_files() -> std::collections::HashSet<(u64, u64)> {
    match files_of("self", true) {
        Ok(Some(files)) => files,
        Ok(None) => unreachable!("this process is running"),
        Err(e) => panic!("this process's open files cannot be read from /proc: {e}"),
    }
}

/// The regular files and directories process `pid` has open: `Ok(None)` if it is gone or
/// has exited (a zombie holds nothing), and an error if they cannot be read now. A process
/// that is exiting cannot be read for a moment (Linux releases its memory before its files,
/// and refuses `/proc/<pid>/fd` in between, with EACCES), so the caller tries again.
#[cfg(target_os = "linux")]
pub fn files_of(
    pid: &str,
    close_on_exec_only: bool,
) -> std::io::Result<Option<std::collections::HashSet<(u64, u64)>>> {
    use std::os::unix::fs::MetadataExt;
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound || exited(pid);
    let entries = match std::fs::read_dir(format!("/proc/{pid}/fd")) {
        Ok(entries) => entries,
        Err(e) if gone(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut files = std::collections::HashSet::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if gone(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        if close_on_exec_only {
            match close_on_exec(pid, &entry.file_name().to_string_lossy()) {
                Ok(Some(true)) => {}
                // Not close-on-exec (given on purpose), or closed meanwhile.
                Ok(Some(false) | None) => continue,
                Err(e) if gone(&e) => return Ok(None),
                Err(e) => return Err(e),
            }
        }
        match std::fs::metadata(entry.path()) {
            Ok(m) if m.is_file() || m.is_dir() => {
                files.insert((m.dev(), m.ino()));
            }
            Ok(_) => {}
            // That descriptor was closed meanwhile.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) if gone(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(Some(files))
}

/// Whether descriptor `fd` of `pid` is close-on-exec (`O_CLOEXEC` in its fdinfo flags):
/// the copies an `exec` closes. Others are given to a child on purpose (its standard
/// input, output and error, when they are files) and stay. Every lock is opened
/// close-on-exec. `Ok(None)`: the descriptor was closed meanwhile. A record that cannot
/// be read or understood is an error, not a "no".
#[cfg(target_os = "linux")]
fn close_on_exec(pid: &str, fd: &str) -> std::io::Result<Option<bool>> {
    match std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")) {
        Ok(info) => cloexec_in_fdinfo(&info).map(Some).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("/proc/{pid}/fdinfo/{fd} has no flags line"),
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `O_CLOEXEC` from an fdinfo record (`flags:` in octal), or `None` if it has no such line.
pub fn cloexec_in_fdinfo(info: &str) -> Option<bool> {
    const O_CLOEXEC: u32 = 0o2000000;
    let flags = info.lines().find_map(|l| l.strip_prefix("flags:"))?;
    u32::from_str_radix(flags.trim(), 8)
        .ok()
        .map(|flags| flags & O_CLOEXEC != 0)
}

/// The state letter of a `/proc/<pid>/stat` line, or `None` if it is not one. The state
/// follows the command name, which is in parentheses and may hold spaces and `)`.
pub fn state_in_stat(stat: &str) -> Option<&str> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().next()
}

/// The paths of the child's descriptors that are among `ours`, for the failure message.
#[cfg(target_os = "linux")]
fn shared_paths(pid: &str, ours: &std::collections::HashSet<(u64, u64)>) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| std::fs::metadata(e.path()).is_ok_and(|m| ours.contains(&(m.dev(), m.ino()))))
        .map(|e| {
            let target = std::fs::read_link(e.path()).unwrap_or_default();
            format!(
                "{} -> {}",
                e.file_name().to_string_lossy(),
                target.display()
            )
        })
        .collect()
}

/// Whether `pid` has exited: it is gone, or its state reads Z (a zombie not yet waited
/// for) or X (dead). Its descriptors are all closed then, and Linux refuses to list a
/// zombie's (EACCES). Anything else, an unreadable or unexpected state included, is not
/// proof of exit.
#[cfg(target_os = "linux")]
fn exited(pid: &str) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => state_in_stat(&stat).is_some_and(|state| matches!(state, "Z" | "X")),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Waits until the child holds none of `ours` (it has exec'd and closed its copies, or it
/// is gone). If it still does after two seconds, the child is ended and the test fails:
/// the guard is never given up on an assumption.
#[cfg(target_os = "linux")]
fn settle(child: &mut Child, ours: &std::collections::HashSet<(u64, u64)>) {
    let pid = child.id().to_string();
    let start = std::time::Instant::now();
    loop {
        let why = match files_of(&pid, false) {
            Ok(None) => return,
            Ok(Some(theirs)) if theirs.is_disjoint(ours) => return,
            Ok(Some(_)) => format!("it still held {:?}", shared_paths(&pid, ours)),
            Err(e) => format!("its files could not be read: {e}"),
        };
        if start.elapsed() > std::time::Duration::from_secs(2) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child {pid} was not confirmed free of this process's files after 2 s: {why}");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(not(target_os = "linux"))]
fn open_files() {}

/// Without `/proc` (macOS): a settle long enough for an `exec` to close its copies. This
/// is a heuristic, not a check; the tests whose scenario reopens a lock at once also hold
/// the guard for the whole scenario (`spawning()` in the endpoint tests).
#[cfg(not(target_os = "linux"))]
fn settle(_child: &mut Child, _ours: &()) {
    std::thread::sleep(std::time::Duration::from_millis(100));
}
