//! The guard of tests/support/spawn_guard.rs, against the fork-to-exec lock race: the
//! ordering it must exclude, and its monitor of a child's inherited files.

#[path = "support/spawn_guard.rs"]
mod spawn_guard;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// A lock is never taken while a child is being started: `quietly` waits while another
/// thread holds the guard (as `spawn` does from its snapshot to its settle), and runs at
/// once when it is free. So no lock can be taken between a starter's snapshot and fork.
#[test]
fn no_lock_is_taken_while_a_child_is_being_started() {
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let starter = std::thread::spawn(move || {
        let _held = spawn_guard::hold();
        held_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    held_rx.recv().unwrap();
    let taken = Arc::new(AtomicBool::new(false));
    let flag = taken.clone();
    let opener =
        std::thread::spawn(move || spawn_guard::quietly(|| flag.store(true, Ordering::SeqCst)));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !taken.load(Ordering::SeqCst),
        "a lock was taken while a child was being started"
    );
    release_tx.send(()).unwrap();
    starter.join().unwrap();
    opener.join().unwrap();
    assert!(taken.load(Ordering::SeqCst));
}

/// An asynchronous open holds the guard for its first poll only, where its lock is taken
/// (`Agent::open` takes it in `Claimed::new`, before its first wait): while the open then
/// waits, another thread can take the guard at once.
#[test]
fn an_open_that_waits_holds_nothing_up() {
    let (wake_tx, wake_rx) = tokio::sync::oneshot::channel::<()>();
    let taken = Arc::new(AtomicBool::new(false));
    let flag = taken.clone();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (waiting_tx, waiting_rx) = mpsc::channel();
    let opener = std::thread::spawn(move || {
        runtime.block_on(spawn_guard::quietly_async(async move {
            flag.store(true, Ordering::SeqCst); // the synchronous part: the lock
            waiting_tx.send(()).unwrap();
            wake_rx.await.unwrap(); // the wait: the relay
        }))
    });
    waiting_rx.recv().unwrap();
    assert!(taken.load(Ordering::SeqCst));
    let (got_tx, got_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _held = spawn_guard::hold();
        got_tx.send(()).unwrap();
    });
    got_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the guard was kept while the open waited");
    wake_tx.send(()).unwrap();
    opener.join().unwrap();
}

/// On Linux, a child started through the guard is waited for until it holds none of the
/// files and directories this process had open (directories too: an endpoint locks one),
/// and a child that keeps one of them fails the test after its bound instead of being let
/// through.
#[cfg(target_os = "linux")]
#[test]
fn a_child_that_keeps_one_of_our_files_is_not_let_through() {
    let dir = std::env::temp_dir().join(format!("sg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join("held")).unwrap();
    let _dir_handle = std::fs::File::open(&dir).unwrap();

    // A child that execs at once settles, and then shares none of our close-on-exec files
    // (whatever else it inherits from the environment that started this test).
    let ours = spawn_guard::open_files();
    let mut child = spawn_guard::spawn(std::process::Command::new("sleep").arg("5")).unwrap();
    let theirs = spawn_guard::files_of(&child.id().to_string(), false)
        .unwrap()
        .expect("the child is running");
    assert!(
        theirs.is_disjoint(&ours),
        "the child still shares our files"
    );
    child.kill().unwrap();
    child.wait().unwrap();

    // A child that has exited and was not waited for yet (a zombie, whose descriptors
    // Linux will not list) holds nothing: its start settles.
    let mut quick = spawn_guard::spawn(&mut std::process::Command::new("true")).unwrap();
    quick.wait().unwrap();

    // A descriptor of ours that is not close-on-exec (as standard output redirected to a
    // file is, when the test binary runs as `tests > log`) is inherited on purpose: it is
    // the only handle to its file here (the close-on-exec original is closed first), it
    // stays in a child that keeps running, and the start does not wait for it.
    let log = std::fs::File::create(dir.join("log")).unwrap();
    // SAFETY: duplicates a descriptor owned here; `dup` does not set close-on-exec.
    let inherited = unsafe { libc::dup(std::os::fd::AsRawFd::as_raw_fd(&log)) };
    assert!(inherited >= 0);
    drop(log);
    let start = std::time::Instant::now();
    let mut given = spawn_guard::spawn(std::process::Command::new("sleep").arg("5")).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "the start waited for a descriptor given on purpose"
    );
    given.kill().unwrap();
    given.wait().unwrap();
    // SAFETY: closes the duplicate made above, owned by nothing else.
    unsafe { libc::close(inherited) };

    // A child that keeps one of our close-on-exec files past its exec (given to it as its
    // output) fails the start after the bound.
    let started = std::panic::catch_unwind(|| {
        spawn_guard::spawn(
            std::process::Command::new("sleep")
                .arg("5")
                .stdout(std::process::Stdio::from(file.try_clone().unwrap())),
        )
    });
    assert!(started.is_err(), "a child holding our file was let through");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the monitor reads from /proc is parsed strictly: a flags line it cannot read, or a
/// stat line without a state, is not taken as "not close-on-exec" or "exited".
#[test]
fn the_monitor_reads_proc_strictly() {
    assert_eq!(
        spawn_guard::cloexec_in_fdinfo("pos:\t0\nflags:\t02100002\nmnt_id:\t9\n"),
        Some(true)
    );
    assert_eq!(
        spawn_guard::cloexec_in_fdinfo("pos:\t0\nflags:\t0100002\n"),
        Some(false)
    );
    for bad in ["", "pos:\t0\n", "flags:\tzz\n", "flags:\n"] {
        assert_eq!(spawn_guard::cloexec_in_fdinfo(bad), None, "{bad:?}");
    }
    assert_eq!(spawn_guard::state_in_stat("12 (sleep) Z 1 12"), Some("Z"));
    assert_eq!(
        spawn_guard::state_in_stat("12 (a (b)) c) R 1 12"),
        Some("R")
    );
    for bad in ["", "12 sleep Z 1", "12 (sleep)"] {
        assert_eq!(spawn_guard::state_in_stat(bad), None, "{bad:?}");
    }
}
