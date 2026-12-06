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
//!   which is kept until the child holds none of the regular files this process had open
//!   when it was started (on Linux, read from `/proc`; elsewhere, a short settle);
//! - every lock is opened through [`quietly`] or [`quietly_async`], once no child is
//!   being started (the guard is taken and released): a copy of a lock dropped before
//!   then exists only in a child started before the drop, which has settled by then.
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

/// Waits until no child is being started (every child started so far holds no copy of
/// a file this process had open when it started), then opens a lock. A copy of a lock
/// dropped before this call exists only in a child started before the drop, and such a
/// child has settled once the guard is free; a child started after the drop has no copy
/// of it. So the open itself runs outside the guard: an open that waits (on the relay)
/// holds nothing up.
pub fn quietly<T>(open: impl FnOnce() -> T) -> T {
    drop(hold());
    open()
}

/// [`quietly`] for an asynchronous open, such as `Agent::open`.
pub async fn quietly_async<F: std::future::Future>(open: F) -> F::Output {
    drop(hold());
    open.await
}

/// Starts a child under the guard, and keeps the guard until the child no longer holds
/// copies of this process's files.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let _held = hold();
    let ours = open_files();
    let child = command.spawn()?;
    settle(child.id(), &ours);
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

/// The regular files this process has open, as (device, inode).
#[cfg(target_os = "linux")]
fn open_files() -> std::collections::HashSet<(u64, u64)> {
    files_of("self")
}

#[cfg(target_os = "linux")]
fn files_of(pid: &str) -> std::collections::HashSet<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Default::default();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::metadata(e.path()).ok())
        .filter(|m| m.is_file())
        .map(|m| (m.dev(), m.ino()))
        .collect()
}

/// Waits until the child holds none of `ours` (it has exec'd and closed its copies, or
/// it is gone). Bounded: a child given one of our files on purpose keeps it.
#[cfg(target_os = "linux")]
fn settle(pid: u32, ours: &std::collections::HashSet<(u64, u64)>) {
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(2)
        && !files_of(&pid.to_string()).is_disjoint(ours)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(not(target_os = "linux"))]
fn open_files() {}

/// Without `/proc`: a settle long enough for an `exec` to close its copies.
#[cfg(not(target_os = "linux"))]
fn settle(_pid: u32, _ours: &()) {
    std::thread::sleep(std::time::Duration::from_millis(100));
}
