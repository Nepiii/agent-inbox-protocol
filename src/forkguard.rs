//! The fork-to-exec lock race in the unit tests: the same problem as the integration
//! tests' `tests/support/spawn_guard.rs` (#115, #49), kept apart here by one guard.
//!
//! A child process starts with copies of every open file of the process that starts
//! it, and keeps them until its `exec` closes them. A lock taken with `flock` (an
//! agent's store, a marker store, an endpoint directory) belongs to the open file, so
//! a copy holds it too: a lock that one test thread drops while another thread's child
//! is between its fork and its exec stays held for that moment, and an immediate
//! reopen finds the inbox in use. The unit tests run in parallel threads of one
//! process, and some of them start children (`/bin/sh`, the self-install smoke run,
//! `stty`).
//!
//! In the unit tests (`cfg(test)`), a process-wide guard keeps the two apart:
//!
//! - a lock file is opened through [`LockFile::open`], which takes a shared hold first
//!   and keeps it until the file is closed (the hold is the last field to drop);
//! - a child is started through [`spawning`] or [`output`], which waits until no lock
//!   file is open and keeps any from being opened until `spawn` has returned. The child
//!   then has a copy of no lock file at all, so how long its `exec` takes no longer
//!   matters; [`output`] waits for the child's end outside the guard.
//!
//! A shared hold never waits for a child start that is waiting (a reader-preferring
//! guard): a test may hold a lock while another thread opens one (a second open that
//! must be refused as busy), and that must not wait on a start that waits for both.
//! A thread that holds a lock file must not start a child itself: it would wait for
//! its own hold.
//!
//! Outside the unit tests none of this exists: the hold is a zero-sized value, and
//! [`spawning`] and [`output`] call `spawn` and `output` directly. The program starts
//! no child while it holds a lock (its only children are `stty`, run to its end before
//! a store is opened, and the self-install smoke run, which opens no store).

use std::fs::File;
use std::process::{Command, Output};

/// A lock file, opened under the guard in the unit tests and held until it is closed.
/// It is used as the [`File`] it holds.
pub(crate) struct LockFile {
    file: File,
    /// Declared after `file`, so dropped after it: the hold ends once the file is closed.
    _open: Open,
}

#[cfg(test)]
type Open = imp::Reading;
#[cfg(not(test))]
type Open = ();

impl LockFile {
    /// Opens a lock file with `open`, under the guard.
    pub(crate) fn open<E>(open: impl FnOnce() -> Result<File, E>) -> Result<Self, E> {
        #[cfg(test)]
        let held = imp::reading();
        #[cfg(not(test))]
        let held = ();
        Ok(Self {
            file: open()?,
            _open: held,
        })
    }

    /// Another handle of the same lock, which holds it as long as this one. It counts as
    /// open by itself: an agent's queue keeps one a moment longer than the agent does, and a
    /// child started in that moment would have taken it along.
    pub(crate) fn try_clone(&self) -> std::io::Result<Self> {
        Self::open(|| self.file.try_clone())
    }
}

impl std::ops::Deref for LockFile {
    type Target = File;
    fn deref(&self) -> &File {
        &self.file
    }
}

/// Runs `start` (a `spawn`) while no lock file is open in this process (unit tests
/// only; otherwise it just runs `start`).
#[inline]
pub(crate) fn spawning<T>(start: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    let _held = imp::writing();
    start()
}

/// `command.output()`, with the child started under [`spawning`] and waited for
/// outside it. The caller sets standard input, output and error itself, so that the
/// two ways of running it are the same: `output` would otherwise capture output and
/// error and give no input, and `spawn` inherit all three.
#[inline]
pub(crate) fn output(command: &mut Command) -> std::io::Result<Output> {
    #[cfg(test)]
    {
        spawning(|| command.spawn())?.wait_with_output()
    }
    #[cfg(not(test))]
    {
        command.output()
    }
}

/// How long this thread has waited in [`spawning`] for lock files to be closed, in all. A
/// test that measures time takes it out: the program itself never waits there.
#[cfg(test)]
pub(crate) fn waited() -> std::time::Duration {
    imp::WAITED.get()
}

#[cfg(test)]
mod imp {
    use std::cell::Cell;
    use std::sync::{Condvar, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    thread_local! {
        pub(super) static WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    /// How many lock files are open, and whether a child is being started.
    struct State {
        open: usize,
        starting: bool,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        open: 0,
        starting: false,
    });
    static CHANGED: Condvar = Condvar::new();

    /// The state, also after a test that held it panicked.
    fn state() -> MutexGuard<'static, State> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait(state: MutexGuard<'static, State>) -> MutexGuard<'static, State> {
        CHANGED.wait(state).unwrap_or_else(|e| e.into_inner())
    }

    /// One open lock file. It may be dropped on another thread than it was taken on
    /// (an agent moved between a runtime's threads).
    pub(super) struct Reading(());

    pub(super) fn reading() -> Reading {
        let mut state = state();
        while state.starting {
            state = wait(state);
        }
        state.open += 1;
        Reading(())
    }

    impl Drop for Reading {
        fn drop(&mut self) {
            let mut state = state();
            state.open -= 1;
            if state.open == 0 {
                CHANGED.notify_all();
            }
        }
    }

    /// A child being started.
    pub(super) struct Writing(());

    pub(super) fn writing() -> Writing {
        let from = Instant::now();
        let mut state = state();
        while state.starting || state.open > 0 {
            state = wait(state);
        }
        WAITED.set(WAITED.get() + from.elapsed());
        state.starting = true;
        Writing(())
    }

    impl Drop for Writing {
        fn drop(&mut self) {
            state().starting = false;
            CHANGED.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No child starts while a second handle of a lock is open, though the first is closed:
    /// it would take a copy along, and the lock with it.
    #[test]
    fn a_second_handle_keeps_children_from_starting() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let me = std::env::current_exe().unwrap();
        let first = LockFile::open(|| File::open(&me)).unwrap();
        let second = first.try_clone().unwrap();
        drop(first);
        let started = AtomicBool::new(false);
        std::thread::scope(|threads| {
            threads.spawn(|| spawning(|| started.store(true, Ordering::SeqCst)));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!started.load(Ordering::SeqCst), "a child was let through");
            drop(second);
        });
        assert!(started.load(Ordering::SeqCst));
    }
}
