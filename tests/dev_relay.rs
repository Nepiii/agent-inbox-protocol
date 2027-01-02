//! `scripts/dev-relay.sh`: it uses and deletes only directories it made, follows no
//! link, never announces a listener that is not the relay it started, and stops
//! cleanly. Synthetic directories and sentinel files only; nothing here holds a
//! credential.

mod common;

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use common::process::{
    delete_relay_data_in, dev_relay_once, environ_names, listener_pid, net_namespace,
    relay_pid_under, repo, DevRelay, Running,
};
use common::spawn_guard::Guarded;

fn leaf(name: &str) -> PathBuf {
    repo().join(".relay/dev").join(name)
}

fn name(case: &str) -> String {
    format!("t-{}-{case}", std::process::id())
}

/// Removes the lock file a test's name left in the managed root.
fn forget(name: &str) {
    let _ = std::fs::remove_file(repo().join(".relay/dev").join(format!("{name}.lock")));
}

/// The names and contents of the files in a directory, sorted.
fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap_or_default(),
            )
        })
        .collect();
    all.sort();
    all
}

fn private_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_directory_the_script_did_not_make_is_neither_used_nor_deleted() {
    // The managed root exists (the script makes it on first use).
    let (status, text) = dev_relay_once(&["--name", &name("probe"), "reset"]);
    assert!(status.success(), "{text}");
    for (case, fake_config) in [("unrelated", false), ("lookalike", true)] {
        let n = name(case);
        let dir = leaf(&n);
        private_dir(&dir);
        std::fs::write(dir.join("sentinel"), b"synthetic owner data").unwrap();
        if fake_config {
            // What the earlier version took as proof of ownership.
            std::fs::write(dir.join("tuwunel.toml"), b"server_name = \"relay.test\"\n").unwrap();
        }
        let before = contents(&dir);

        let (status, text) = dev_relay_once(&["--name", &n, "--port", "18999"]);
        assert!(
            !status.success(),
            "{case}: started in a foreign directory: {text}"
        );
        assert!(
            text.contains("was not made by this script; nothing written"),
            "{text}"
        );
        assert!(!text.contains("local relay ready"), "{text}");
        let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
        assert!(
            !status.success(),
            "{case}: reset a foreign directory: {text}"
        );
        assert!(text.contains("nothing deleted"), "{text}");
        assert_eq!(contents(&dir), before, "{case}: the directory was changed");

        std::fs::remove_dir_all(&dir).unwrap();
        forget(&n);
    }
    forget(&name("probe"));
}

#[test]
fn a_link_is_not_followed() {
    let target = common::scratch("dev-relay-link-target");
    std::fs::write(target.join("sentinel"), b"synthetic owner data").unwrap();
    let before = contents(&target);
    let (status, text) = dev_relay_once(&["--name", &name("probe-link"), "reset"]);
    assert!(status.success(), "{text}");
    let n = name("link");
    let link = leaf(&n);
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let (status, text) = dev_relay_once(&["--name", &n, "--port", "18998"]);
    assert!(!status.success(), "started through a link: {text}");
    assert!(!text.contains("local relay ready"), "{text}");
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(!status.success(), "reset through a link: {text}");
    assert_eq!(contents(&target), before, "the link's target was changed");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());

    std::fs::remove_file(&link).unwrap();
    forget(&n);
    forget(&name("probe-link"));
}

/// A harmless synthetic listener that answers every request with 200 is on the port.
/// The script refuses, announces nothing, and never connects to it, so nothing (no
/// credential either) could have been sent to it.
#[test]
fn a_port_in_use_is_never_announced_as_the_relay() {
    let squatter = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = squatter.local_addr().unwrap().port();
    let contacts = Arc::new(AtomicUsize::new(0));
    {
        let contacts = contacts.clone();
        let squatter = squatter.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in squatter.incoming() {
                let Ok(mut stream) = stream else { continue };
                contacts.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}",
                );
            }
        });
    }
    // Positive control: the squatter does answer like a relay would.
    let answered = std::process::Command::new("curl")
        .args(["-fsS", "-o", "/dev/null"])
        .arg(format!("http://127.0.0.1:{port}/_matrix/client/versions"))
        .guarded_status()
        .unwrap();
    assert!(answered.success(), "the synthetic listener does not answer");
    let seen = contacts.load(Ordering::SeqCst);
    assert_eq!(seen, 1, "positive control");

    let n = name("squat");
    let (status, text) = dev_relay_once(&["--name", &n, "--port", &port.to_string()]);
    assert!(!status.success(), "started on a taken port: {text}");
    assert!(text.contains("already in use"), "{text}");
    assert!(
        !text.contains("local relay ready"),
        "a foreign listener was announced: {text}"
    );
    assert_eq!(
        contacts.load(Ordering::SeqCst),
        seen,
        "the script connected to the foreign listener"
    );
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(status.success(), "{text}");
    forget(&n);
}

#[test]
fn a_running_relay_cannot_be_reset_and_a_stopped_one_can() {
    let n = name("lifecycle");
    let relay = DevRelay::start(&n);
    let dir = leaf(&n);
    assert!(
        dir.join(".dev-relay").is_file(),
        "no marker in the relay's directory"
    );
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(!status.success(), "reset a running relay: {text}");
    assert!(text.contains("is running"), "{text}");
    assert!(
        dir.join("db").is_dir(),
        "the running relay's data was touched"
    );
    // A second start of the same name is refused while it runs.
    let (status, text) = dev_relay_once(&["--name", &n, "--port", "18997"]);
    assert!(!status.success(), "{text}");
    assert!(text.contains("already running"), "{text}");
    // Stopped cleanly (exit 0, "local relay stopped"), then reset.
    relay.stop();
    assert!(!dir.exists(), "a stopped relay's data was not deleted");
}

const SYNTHETIC_FAILURE: &str = "a synthetic test failure";

/// A synthetic repository with `.relay/dev/<name>/` as the script makes it (mode 700,
/// marker file, some data) and the name's lock file. Returns the repository.
fn synthetic_relay_data(case: &str, name: &str) -> PathBuf {
    let repo_copy = common::scratch(case);
    private_dir(&repo_copy.join(".relay/dev").join(name));
    for dir in [".relay", ".relay/dev"] {
        private_dir(&repo_copy.join(dir));
    }
    let dir = repo_copy.join(".relay/dev").join(name);
    std::fs::write(dir.join(".dev-relay"), b"").unwrap();
    private_dir(&dir.join("db"));
    std::fs::write(dir.join("db/data"), b"synthetic").unwrap();
    std::fs::write(
        repo_copy.join(".relay/dev").join(format!("{name}.lock")),
        b"",
    )
    .unwrap();
    repo_copy
}

/// The cleanup a dropped relay runs deletes nothing while the name is held, and only a
/// directory the script made; the lock file always stays. In a synthetic repository; a
/// lock taken here stands in for a relay that did not stop.
#[test]
fn a_dropped_relay_cleanup_keeps_what_it_may_not_delete() {
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    let n = "t-held";
    let repo_copy = synthetic_relay_data("relay-cleanup-held", n);
    let dir = repo_copy.join(".relay/dev").join(n);
    let lock_path = repo_copy.join(".relay/dev").join(format!("{n}.lock"));
    // Opened and locked under the spawn guard, as every lock a test takes is.
    let holder = common::spawn_guard::quietly(|| {
        let holder = std::fs::File::options()
            .append(true)
            .open(&lock_path)
            .unwrap();
        holder.lock().unwrap();
        holder
    });
    // Held: nothing is deleted.
    let why = delete_relay_data_in(&repo_copy, n).expect_err("deleted while the name was held");
    assert!(why.contains("still held"), "{why}");
    assert!(dir.join("db/data").is_file() && lock_path.is_file());
    drop(holder);
    // Not marked as the script's: nothing is deleted.
    std::fs::remove_file(dir.join(".dev-relay")).unwrap();
    let why = delete_relay_data_in(&repo_copy, n)
        .expect_err("deleted a directory the script did not make");
    assert!(why.contains("not made by the script"), "{why}");
    assert!(dir.join("db/data").is_file() && lock_path.is_file());
    // A FIFO in place of the lock file (with no reader) is refused within a deadline,
    // not waited on, and is left as it is.
    let fifo_name = "t-fifo";
    let fifo_dir = repo_copy.join(".relay/dev").join(fifo_name);
    private_dir(&fifo_dir);
    std::fs::write(fifo_dir.join(".dev-relay"), b"").unwrap();
    let fifo = repo_copy
        .join(".relay/dev")
        .join(format!("{fifo_name}.lock"));
    let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    let in_thread = repo_copy.clone();
    std::thread::spawn(move || {
        let _ = tx.send(delete_relay_data_in(&in_thread, fifo_name));
    });
    let answer = rx.recv_timeout(std::time::Duration::from_secs(5));
    if answer.is_err() {
        // Release the blocked open, so that the test fails instead of hanging.
        let _ = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo);
        panic!("the cleanup blocked on a FIFO in place of the lock file");
    }
    let why = answer.unwrap().expect_err("a FIFO lock was taken");
    assert!(why.contains("not a regular file"), "{why}");
    assert!(fifo_dir.join(".dev-relay").is_file());
    assert!(std::fs::symlink_metadata(&fifo)
        .unwrap()
        .file_type()
        .is_fifo());
    // Not one path component: refused before anything is opened.
    for bad in ["", ".", "..", "../dev/t-held", "a/b"] {
        let why = delete_relay_data_in(&repo_copy, bad).expect_err(bad);
        assert!(why.contains("one path component"), "{bad:?}: {why}");
    }
    // A link inside the data is deleted, not followed.
    let outside = repo_copy.join("outside");
    std::fs::write(&outside, b"synthetic owner data").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("db/link")).unwrap();
    // Free and marked: the data goes, the lock file stays.
    std::fs::write(dir.join(".dev-relay"), b"").unwrap();
    delete_relay_data_in(&repo_copy, n).unwrap();
    assert!(!dir.exists(), "the data was not deleted");
    assert!(lock_path.is_file(), "the lock file was removed");
    assert_eq!(std::fs::read(&outside).unwrap(), b"synthetic owner data");
    // Nothing left to delete is not a failure.
    delete_relay_data_in(&repo_copy, n).unwrap();
}

/// The cleanup checks `.relay` and `.relay/dev` as the script does, and deletes nothing
/// when one is a link, is not a directory of this user's, or can be written by others,
/// nor when the data directory itself is a link. What the redirected path leads to (a
/// marked directory and a lock file, elsewhere) is left exactly as it was.
#[test]
fn a_dropped_relay_cleanup_refuses_a_redirected_or_open_root() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let n = "t-redirected";
    let set_mode = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    // (case, what the refusal names, how the synthetic repository is changed)
    type Case<'a> = (&'a str, &'a str, &'a dyn Fn(&Path, &Path));
    let cases: [Case; 5] = [
        (
            ".relay is a link",
            ".relay",
            &|repo_copy: &Path, elsewhere: &Path| {
                std::fs::remove_dir_all(repo_copy.join(".relay")).unwrap();
                symlink(elsewhere.join(".relay"), repo_copy.join(".relay")).unwrap();
            },
        ),
        (
            ".relay/dev is a link",
            ".relay/dev",
            &|repo_copy: &Path, elsewhere: &Path| {
                std::fs::remove_dir_all(repo_copy.join(".relay/dev")).unwrap();
                symlink(elsewhere.join(".relay/dev"), repo_copy.join(".relay/dev")).unwrap();
            },
        ),
        (
            "the data directory is a link",
            "its directory",
            &|repo_copy: &Path, elsewhere: &Path| {
                let dir = repo_copy.join(".relay/dev").join(n);
                std::fs::remove_dir_all(&dir).unwrap();
                symlink(elsewhere.join(".relay/dev").join(n), &dir).unwrap();
            },
        ),
        (
            ".relay others can write",
            ".relay",
            &|repo_copy: &Path, _: &Path| {
                set_mode(&repo_copy.join(".relay"), 0o777);
            },
        ),
        (
            ".relay/dev not 700",
            ".relay/dev",
            &|repo_copy: &Path, _: &Path| {
                set_mode(&repo_copy.join(".relay/dev"), 0o755);
            },
        ),
    ];
    for (i, (case, named, redirect)) in cases.into_iter().enumerate() {
        let repo_copy = synthetic_relay_data(&format!("relay-cleanup-root-{i}"), n);
        let elsewhere = synthetic_relay_data(&format!("relay-cleanup-elsewhere-{i}"), n);
        redirect(&repo_copy, &elsewhere);
        let target = elsewhere.join(".relay/dev").join(n);
        let lock_path = elsewhere.join(".relay/dev").join(format!("{n}.lock"));
        let before = (
            contents(&target.join("db")),
            std::fs::read(&lock_path).unwrap(),
        );
        let why = delete_relay_data_in(&repo_copy, n).expect_err(case);
        assert!(why.contains(named), "{case}: {why}");
        assert!(
            target.join(".dev-relay").is_file(),
            "{case}: the marker went"
        );
        assert_eq!(
            (
                contents(&target.join("db")),
                std::fs::read(&lock_path).unwrap()
            ),
            before,
            "{case}: what the path led to was changed"
        );
        // The checked tree, where it was not redirected, is unchanged too.
        let own = repo_copy.join(".relay/dev").join(n);
        if std::fs::symlink_metadata(&own).is_ok_and(|m| m.is_dir()) {
            assert!(own.join("db/data").is_file(), "{case}: the own data went");
        }
        set_mode(&repo_copy.join(".relay"), 0o700);
    }
}

/// A test that ends without `stop` (an early return, a failed assertion) leaves no relay
/// data behind: dropping the relay stops it and deletes its data. Its lock file stays.
#[test]
fn a_relay_dropped_without_stop_leaves_no_data() {
    let n = name("dropped");
    let dir = leaf(&n);
    let relay = DevRelay::start(&n);
    assert!(dir.join("db").is_dir(), "the relay has no data to delete");
    drop(relay);
    assert!(!dir.exists(), "a dropped relay's data was left behind");
    // A failing test is the same case: the relay is dropped while the test unwinds.
    // It is started and has data first; only the deliberate panic is caught.
    let relay = DevRelay::start(&n);
    assert!(
        dir.join("db").is_dir(),
        "the second relay has no data to delete"
    );
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _relay = relay;
        std::panic::panic_any(SYNTHETIC_FAILURE);
    }));
    let payload = unwound.expect_err("the synthetic failure did not happen");
    assert_eq!(
        payload.downcast_ref::<&str>(),
        Some(&SYNTHETIC_FAILURE),
        "another panic than the synthetic failure"
    );
    assert!(!dir.exists(), "a failed test's relay data was left behind");
}

/// "local relay stopped" means the relay has ended: a reset right after it is never
/// refused because the relay in the sandbox still holds the name. Before the stop
/// waited for that, about one stop in three was followed by a refused reset; five
/// rounds make a return of that race very likely to show.
#[test]
fn a_stopped_relay_has_let_go_of_its_name() {
    let n = name("stopped");
    for _ in 0..5 {
        // `stop` resets the name immediately after the stop and asserts it succeeds.
        DevRelay::start(&n).stop();
    }
}

/// A `.relay` that group or others can write is refused, and left as it is: the script
/// changes neither its mode nor anything in it. In a synthetic repository of its own,
/// so that the project's `.relay` is not touched.
#[test]
fn a_relay_directory_others_can_write_is_refused_and_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let (repo_copy, curl_ran) = synthetic_repo("dev-relay-writable");
    let relay = repo_copy.join(".relay");
    std::fs::create_dir_all(relay.join("dev")).unwrap();
    std::fs::write(relay.join("sentinel"), b"synthetic owner data").unwrap();
    std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o775)).unwrap();
    let before = contents(&relay);
    for command in [
        "scripts/dev-relay.sh --port 18996",
        "scripts/dev-relay.sh reset",
    ] {
        let output = run_in(&repo_copy, "077", command);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{command}: went on: {text}");
        assert!(text.contains("can be written by group or others"), "{text}");
    }
    assert!(!curl_ran.exists(), "a download was attempted");
    assert_eq!(
        std::fs::metadata(&relay).unwrap().permissions().mode() & 0o777,
        0o775,
        "the mode was changed"
    );
    assert_eq!(contents(&relay), before, ".relay was changed");
}

/// In a directory the script made, a database path that is a link is refused before the
/// relay is started, and the link's target is not touched.
#[test]
fn a_database_path_that_is_a_link_is_refused() {
    let n = name("db-link");
    // A directory of the script's own, without a database yet: a start that stops at a
    // taken port leaves exactly that.
    let squatter = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = squatter.local_addr().unwrap().port().to_string();
    let (status, text) = dev_relay_once(&["--name", &n, "--port", &port]);
    assert!(
        !status.success() && text.contains("already in use"),
        "{text}"
    );
    // The squatter stays bound: the old number is reliably occupied for the rest of the
    // test, and nothing below depends on it.
    let dir = leaf(&n);
    assert!(
        dir.join(".dev-relay").is_file(),
        "positive control: the script's own directory"
    );

    let target = common::scratch("dev-relay-db-target");
    std::fs::write(target.join("sentinel"), b"synthetic owner data").unwrap();
    let before = contents(&target);
    std::os::unix::fs::symlink(&target, dir.join("db")).unwrap();
    // --port 0 (the forwarder binds a free port): with the old number still occupied,
    // the link is what is refused.
    let (status, text) = dev_relay_once(&["--name", &n, "--port", "0"]);
    assert!(!status.success(), "started with a linked database: {text}");
    assert!(text.contains("db is a link"), "{text}");
    assert!(!text.contains("local relay ready"), "{text}");
    assert_eq!(contents(&target), before, "the link's target was changed");

    std::fs::remove_file(dir.join("db")).unwrap();
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(status.success(), "{text}");
    forget(&n);
}

/// A synthetic repository with copies of the relay scripts only, and a `curl` that
/// leaves a marker and fails, so that nothing is downloaded and a download attempt is
/// seen. Returns the repository and the marker's path.
fn synthetic_repo(name: &str) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::scratch(name);
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .guarded_status()
        .unwrap()
        .success());
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    for script in [
        "test-relay.sh",
        "dev-relay.sh",
        "relay-pins.sh",
        "relay-sandbox.sh",
        "relay-forward.py",
    ] {
        std::fs::copy(
            repo().join("scripts").join(script),
            dir.join("scripts").join(script),
        )
        .unwrap();
    }
    let fake = dir.join("fake-bin");
    std::fs::create_dir_all(&fake).unwrap();
    let marker = dir.join("curl-was-run");
    std::fs::write(
        fake.join("curl"),
        format!("#!/bin/sh\ntouch '{}'\nexit 22\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(fake.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, marker)
}

/// Runs a command in a synthetic repository, with its fake `curl` first on the path.
fn run_in(dir: &Path, umask: &str, command: &str) -> std::process::Output {
    common::process::output(
        std::process::Command::new("sh")
            .args(["-c", &format!("umask {umask}; exec {command}")])
            .current_dir(dir)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    dir.join("fake-bin").display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            ),
    )
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

/// With a permissive umask (002, the default on many desktops), installing the relay into
/// a fresh checkout makes `.relay` private all the same: `dev-relay.sh` then accepts it
/// without the owner changing any mode. The directories are made before the download,
/// which the fake `curl` stops (positive control: it was reached).
#[test]
fn a_fresh_relay_directory_is_private_whatever_the_umask() {
    let (dir, curl_ran) = synthetic_repo("dev-relay-umask");
    let install = run_in(&dir, "002", "scripts/test-relay.sh");
    assert!(
        !install.status.success(),
        "the install went on without a download"
    );
    assert!(
        curl_ran.exists(),
        "positive control: the download was not reached"
    );
    for sub in [".relay", ".relay/tuwunel"] {
        let m = mode(&dir.join(sub));
        assert_eq!(m & 0o022, 0, "{sub} was made with mode {m:o}");
    }
    let reset = run_in(&dir, "002", "scripts/dev-relay.sh reset");
    assert!(
        reset.status.success(),
        "dev-relay.sh refused the fresh .relay: {}",
        String::from_utf8_lossy(&reset.stderr)
    );
}

/// The real relay binary of this checkout, copied into a synthetic repository as an
/// install would leave it (private modes, the stamp), or changed as the case asks.
fn install_copy(dir: &Path, binary: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let relay = dir.join(".relay/tuwunel");
    std::fs::create_dir_all(&relay).unwrap();
    std::fs::set_permissions(dir.join(".relay"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(relay.join("tuwunel"), binary).unwrap();
    std::fs::set_permissions(
        relay.join("tuwunel"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::copy(repo().join(".relay/tuwunel/VERSION"), relay.join("VERSION")).unwrap();
    std::fs::set_permissions(
        relay.join("VERSION"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
}

fn digest(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Every file under a directory with its mode and a digest of its content, for
/// "nothing was changed".
fn snapshot(dir: &Path) -> Vec<(PathBuf, u32, u64)> {
    let mut all = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        all.push((d.clone(), mode(&d), 0));
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let meta = std::fs::symlink_metadata(&p).unwrap();
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_symlink() {
                let target = std::fs::read_link(&p).unwrap();
                all.push((p.clone(), 0, digest(target.as_os_str().as_encoded_bytes())));
            } else {
                all.push((p.clone(), mode(&p), digest(&std::fs::read(&p).unwrap())));
            }
        }
    }
    all.sort();
    all
}

/// An install that is not safe to run is refused, by the installer and by the launcher,
/// before anything in it is run and without a download, and is left exactly as it was:
/// a binary, its directory or its stamp that group can write; a binary that is a link;
/// a binary that is not the pinned one (a script that would leave a marker if run); and
/// the real binary with one byte changed.
#[test]
fn an_unsafe_or_unverified_relay_install_is_refused_before_it_runs() {
    use std::os::unix::fs::PermissionsExt;
    let real = std::fs::read(repo().join(".relay/tuwunel/tuwunel")).unwrap();
    let mut changed = real.clone();
    changed.push(0);
    for case in [
        "writable binary",
        "writable directory",
        "writable stamp",
        "linked binary",
        "other binary",
        "changed binary",
    ] {
        let (dir, curl_ran) =
            synthetic_repo(&format!("dev-relay-unsafe-{}", case.replace(' ', "-")));
        let ran = dir.join("binary-was-run");
        let script = format!("#!/bin/sh\ntouch '{}'\n", ran.display());
        let relay = dir.join(".relay/tuwunel");
        match case {
            "other binary" => install_copy(&dir, script.as_bytes()),
            "changed binary" => install_copy(&dir, &changed),
            _ => install_copy(&dir, &real),
        }
        match case {
            "writable binary" => std::fs::set_permissions(
                relay.join("tuwunel"),
                std::fs::Permissions::from_mode(0o770),
            )
            .unwrap(),
            "writable directory" => {
                std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o770)).unwrap()
            }
            "writable stamp" => std::fs::set_permissions(
                relay.join("VERSION"),
                std::fs::Permissions::from_mode(0o660),
            )
            .unwrap(),
            "linked binary" => {
                let elsewhere = dir.join("elsewhere");
                std::fs::write(&elsewhere, script.as_bytes()).unwrap();
                std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o700))
                    .unwrap();
                std::fs::remove_file(relay.join("tuwunel")).unwrap();
                std::os::unix::fs::symlink(&elsewhere, relay.join("tuwunel")).unwrap();
            }
            _ => {}
        }
        let before = snapshot(&dir.join(".relay"));
        for command in ["scripts/test-relay.sh", "scripts/dev-relay.sh --port 18994"] {
            let out = run_in(&dir, "077", command);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{case}: {command} went on: {err}");
            assert!(
                err.contains("the relay is not used") && err.contains("Nothing was changed"),
                "{case}: {command}: {err}"
            );
            assert!(
                err.contains("check (read-only): stat"),
                "{case}: {command}: {err}"
            );
            assert!(!ran.exists(), "{case}: {command} ran the binary");
            assert!(!curl_ran.exists(), "{case}: {command} went for a download");
            assert!(
                !String::from_utf8_lossy(&out.stdout).contains("local relay ready"),
                "{case}"
            );
        }
        assert_eq!(
            snapshot(&dir.join(".relay")),
            before,
            "{case}: the install was changed"
        );
    }
}

/// The good case: a private install with the pinned binary is accepted by the installer
/// without a download and started by the launcher, which then stops cleanly. Also from a
/// project folder so deep that the relay's socket, by its full path, would be longer than
/// a socket address allows (107 bytes): the socket is used by its name in its directory.
#[test]
fn a_verified_relay_install_starts() {
    for name in [
        "dev-relay-good".to_owned(),
        format!("deep-{}", "d".repeat(80)),
    ] {
        verified_install_starts(&name);
    }
}

fn verified_install_starts(name: &str) {
    let real = std::fs::read(repo().join(".relay/tuwunel/tuwunel")).unwrap();
    let (dir, curl_ran) = synthetic_repo(name);
    if name.starts_with("deep-") {
        let full = dir.join(".relay/dev/default/relay.sock");
        assert!(
            full.as_os_str().len() > 108,
            "precondition: the deep folder must make the socket's full path too long"
        );
    }
    install_copy(&dir, &real);
    let install = run_in(&dir, "077", "scripts/test-relay.sh");
    assert!(
        install.status.success(),
        "{}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(String::from_utf8_lossy(&install.stdout).contains("test relay: tuwunel"));
    assert!(
        !curl_ran.exists(),
        "a verified install was downloaded again"
    );

    // On a free port the forwarder binds itself (--port 0): nothing picks a port that
    // another process could take first.
    let mut command = std::process::Command::new(dir.join("scripts/dev-relay.sh"));
    command.args(["--port", "0"]).current_dir(&dir);
    let mut relay = common::process::Running::start(command);
    relay.wait_for(0, "local relay ready: http://127.0.0.1:");
    assert!(std::process::Command::new("kill")
        .args(["-TERM", &relay.child.id().to_string()])
        .guarded_status()
        .unwrap()
        .success());
    let status = common::process::wait_exit(&mut relay.child, "the relay script");
    assert!(status.success(), "{status}");
    relay.wait_for(0, "local relay stopped");
}

/// Synthetic values that would undo the relay's file settings if it inherited them:
/// overrides of two settings the file turns off. (A variable naming another config file,
/// `TUWUNEL_CONFIG`, is removed by `env -i` exactly like these; it is not used here, since
/// a relay that inherited one naming a missing file would not start, and the check below
/// would not be reached.)
const INHERITED: [(&str, &str); 2] = [
    ("TUWUNEL_ROOMS__POLICY_SERVER__ENABLE", "true"),
    ("TUWUNEL_TELEMETRY__SENTRY__ENABLE", "true"),
];

/// The relay at `pid` has an empty environment. Diagnostics are counts only: nothing of
/// the inspected environment is printed.
fn assert_contained(pid: u32, what: &str) {
    let names = match environ_names(pid) {
        Ok(names) => names,
        Err(why) => panic!("{what}: {why}"),
    };
    let prefixed = names
        .iter()
        .filter(|n| {
            ["TUWUNEL_", "CONDUWUIT_", "CONDUIT_"]
                .iter()
                .any(|p| n.starts_with(p))
        })
        .count();
    assert_eq!(
        prefixed, 0,
        "{what}: the relay inherited {prefixed} configuration variable(s)"
    );
    // The sandbox clears the environment; bubblewrap itself always sets PWD.
    let others = names.iter().filter(|n| n.as_str() != "PWD").count();
    assert_eq!(
        others, 0,
        "{what}: the relay's environment has {others} entries besides PWD"
    );
}

/// The launcher has every synthetic variable (by name): the control that they were there
/// to be inherited.
fn assert_offered(pid: u32, what: &str) {
    let names = environ_names(pid).unwrap_or_else(|why| panic!("{what}: {why}"));
    let missing = INHERITED
        .iter()
        .filter(|(k, _)| !names.iter().any(|n| n == k))
        .count();
    assert_eq!(
        missing, 0,
        "control: {what} lacks {missing} of the synthetic variables"
    );
}

/// The relay `scripts/dev-relay.sh` starts inherits nothing from the script's
/// environment (#54). Control: the script itself has the synthetic variables.
#[test]
fn the_dev_relay_starts_with_an_empty_environment() {
    let n = name("environment");
    let relay = DevRelay::start_with_env(&n, &INHERITED);
    let pid = relay_pid_under(relay.script.child.id()).expect("the relay's process");
    assert_offered(relay.script.child.id(), "dev-relay.sh");
    assert_contained(pid, "dev-relay.sh");
    relay.stop();
}

/// The script refuses when something else listens on the port its forwarder was given, and says
/// what it saw in kinds and process numbers only. A test then starts it again, at most twice.
/// The other listener is a stand-in: an `ss` that adds a line of its own, without a process, as
/// long as the file beside it says so.
#[test]
fn a_taken_port_is_described_and_the_relay_is_started_again() {
    use std::os::unix::fs::PermissionsExt;
    let n = name("taken-port");
    let dir = common::scratch("taken-port-ss");
    let (ss, left) = (dir.join("ss"), dir.join("left"));
    let script = r#"#!/bin/bash
real="$(PATH="${PATH#*:}" command -v ss)"
out="$("$real" "$@")"
[ -z "$out" ] || echo "$out"
left="$(cat "${0%/*}/left")"
if [ "$1" = -Hltnp ] && [ -n "$out" ] && [ "$left" -gt 0 ]; then
  echo $((left - 1)) > "${0%/*}/left"
  echo "LISTEN 0 5 127.0.0.2:${2##*:} 0.0.0.0:*"
fi
"#;
    std::fs::write(&ss, script).unwrap();
    std::fs::set_permissions(&ss, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", dir.display());
    let env = [("PATH", path.as_str())];
    let refusals = |n: u32| std::fs::write(&left, n.to_string()).unwrap();
    let remaining = || std::fs::read_to_string(&left).unwrap().trim().to_owned();

    refusals(1);
    let began = std::time::Instant::now();
    let Err((code, said)) = DevRelay::start_once(&n, &env) else {
        panic!("the relay started beside another listener");
    };
    assert!(common::process::port_taken(code, &said), "{code:?} {said}");
    assert!(
        began.elapsed() < common::process::WAIT / 2,
        "{:?}",
        began.elapsed()
    );
    let seen: Vec<&str> = said.lines().filter(|l| l.contains("seen: ")).collect();
    assert_eq!(seen.len(), 2, "{said}");
    let own = "  seen: a listener on 127.0.0.1, process ";
    assert!(seen[0].starts_with(own) && seen[0].ends_with("(the forwarder started here)"));
    assert_eq!(
        seen[1],
        "  seen: a listener on another loopback address, no process shown"
    );
    assert!(seen.iter().all(|l| !l.contains('/') && !l.contains('"')));

    // Twice, and the third start is ready.
    refusals(2);
    let relay = DevRelay::start_with_env(&n, &env);
    assert_eq!(remaining(), "0");
    relay.stop();

    // Never a fourth start.
    refusals(9);
    let started = std::panic::catch_unwind(|| drop(DevRelay::start_with_env(&n, &env)));
    assert!(started.is_err());
    assert_eq!(remaining(), "6");
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(status.success(), "{text}");
}

/// Only that refusal is a reason for another start: the script's own sentence, whole, once, and
/// its exit code. Here the script is ended before its first line, with what it is given to say.
#[test]
fn nothing_but_that_refusal_starts_the_relay_again() {
    let dir = common::scratch("no-second-start");
    let (early, starts) = (dir.join("early"), dir.join("starts"));
    // The script's own bash reads this first. It names no script: bash before 5.2 does not know
    // the script's name yet.
    let ends = r#"echo start >> "$TEST_STARTS"
echo "$TEST_SAYS" >&2
exit "$TEST_CODE"
"#;
    std::fs::write(&early, ends).unwrap();
    let taken = "another process listens on port 40123; the relay was stopped and nothing is ready";
    let port = |p: &str| taken.replace("40123", p);
    for (says, code, expected) in [
        (taken.to_owned(), "1", 3),
        (taken.to_owned(), "2", 1),
        (taken.to_owned(), "0", 1),
        ("the relay did not become ready".to_owned(), "1", 1),
        (String::new(), "1", 1),
        (format!("{taken}."), "1", 1),
        (format!("note: {taken}"), "1", 1),
        (format!("{taken}\n{taken}"), "1", 1),
        (taken.replace(" and nothing is ready", ""), "1", 1),
        (port("0"), "1", 1),
        (port("65536"), "1", 1),
        (port("+5"), "1", 1),
        (port("05"), "1", 1),
        (port(""), "1", 1),
    ] {
        std::fs::write(&starts, "").unwrap();
        let env = [
            ("BASH_ENV", early.to_str().unwrap()),
            ("TEST_STARTS", starts.to_str().unwrap()),
            ("TEST_SAYS", says.as_str()),
            ("TEST_CODE", code),
        ];
        let n = name("no-second-start");
        let started = std::panic::catch_unwind(|| drop(DevRelay::start_with_env(&n, &env)));
        assert!(started.is_err(), "{says:?} {code}");
        let count = std::fs::read_to_string(&starts).unwrap().lines().count();
        assert_eq!(count, expected, "{says:?} {code}");
    }
}

/// The same for the relay the tests start (tests/common). The synthetic variables go to
/// its launcher only, not to this test process. Control: the launcher has them.
#[test]
fn the_test_relay_starts_with_an_empty_environment() {
    let relay = common::start_relay_with_env("env-ctd", &INHERITED);
    let pid = relay_pid_under(relay.launcher_pid).expect("the relay's process");
    assert_offered(relay.launcher_pid, "the relay's launcher");
    assert_contained(pid, "tests/common");
}

/// A process that cannot be read is an error, never an empty environment.
#[test]
fn an_unreadable_process_is_not_an_empty_environment() {
    // A pid that no process has: above the kernel's maximum.
    let max: u32 = std::fs::read_to_string("/proc/sys/kernel/pid_max")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(4_194_304);
    assert!(environ_names(max + 1).is_err());
    // Control: this process can be read.
    assert!(environ_names(std::process::id()).is_ok());
}

// ---- enforced egress (#47) -----------------------------------------------------------

/// A probe in the relay's own sandbox cannot reach this machine: neither a TCP listener
/// nor a UDP listener on 127.0.0.1 hears from it (the sandbox's loopback is its own, and
/// it has no other network). Control: the same probe outside the sandbox reaches both.
/// This is the test that fails if the relay could make an unexpected outbound
/// connection.
#[test]
fn nothing_in_the_relay_sandbox_reaches_the_network() {
    use std::net::UdpSocket;
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_nonblocking(true).unwrap();
    let (tport, uport) = (
        tcp.local_addr().unwrap().port(),
        udp.local_addr().unwrap().port(),
    );
    let probe = format!(
        "exec 3<>/dev/tcp/127.0.0.1/{tport} && echo tcp-reached; \
         echo synthetic-probe >/dev/udp/127.0.0.1/{uport} && echo udp-sent; true"
    );
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sbx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let heard = |tcp: &TcpListener, udp: &UdpSocket| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut buf = [0u8; 64];
        (tcp.accept().is_ok(), udp.recv_from(&mut buf).is_ok())
    };
    // Control: outside the sandbox, both are reached.
    let outside = std::process::Command::new("/usr/bin/bash")
        .args(["-c", &probe])
        .guarded_output()
        .unwrap();
    assert_eq!(
        heard(&tcp, &udp),
        (true, true),
        "control: {}",
        String::from_utf8_lossy(&outside.stdout)
    );
    // In the relay's sandbox, through the same launcher the relay uses: neither.
    let inside = std::process::Command::new(repo().join("scripts/relay-sandbox.sh"))
        .arg(&dir)
        .args(["/usr/bin/bash", "-c", &probe])
        .guarded_output()
        .unwrap();
    assert!(
        inside.status.success(),
        "the sandbox did not run: {}",
        String::from_utf8_lossy(&inside.stderr)
    );
    let said = String::from_utf8_lossy(&inside.stdout).into_owned();
    assert!(
        !said.contains("tcp-reached"),
        "a TCP connection left the sandbox"
    );
    assert_eq!(
        heard(&tcp, &udp),
        (false, false),
        "something left the sandbox: {said}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh project directory under /tmp, created exclusively (mode 0700) under a new name,
/// and removed on drop. Nothing that already exists is reused or deleted.
struct FreshTmpProject(PathBuf);

impl FreshTmpProject {
    fn new() -> Self {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        for attempt in 0..64u32 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos();
            let path = PathBuf::from("/tmp").join(format!(
                "aip-sbx-project-{}-{nanos:09}-{attempt}",
                std::process::id()
            ));
            if std::fs::DirBuilder::new().mode(0o700).create(&path).is_ok() {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
                return FreshTmpProject(path);
            }
        }
        panic!("could not create a fresh project directory under /tmp");
    }
}

impl Drop for FreshTmpProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A project folder under /tmp works: the sandbox's private /tmp is mounted first, so the
/// installed relay and the relay's directory, bound after it, stay visible inside. What the
/// command writes to /tmp itself stays private. Fails if /tmp is mounted after the binds.
#[test]
fn the_relay_sandbox_works_for_a_project_under_tmp() {
    let project = FreshTmpProject::new();
    let scripts = project.0.join("scripts");
    let relay = project.0.join(".relay/tuwunel");
    let dir = project.0.join(".relay/dev/default");
    for d in [&scripts, &relay, &dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::copy(
        repo().join("scripts/relay-sandbox.sh"),
        scripts.join("relay-sandbox.sh"),
    )
    .unwrap();
    std::fs::write(relay.join("synthetic-relay-marker"), "synthetic").unwrap();
    // A synthetic name derived from the fresh project: it must not exist on this machine,
    // before or after; nothing here is deleted.
    let private = format!("{}-private-marker", project.0.display());
    assert!(
        !std::path::Path::new(&private).exists(),
        "{private} already exists; nothing was changed"
    );
    let probe = format!(
        "pwd; test -f {}/synthetic-relay-marker && echo relay-visible; echo x > {private} && echo tmp-written",
        relay.display()
    );
    let inside = std::process::Command::new("/usr/bin/bash")
        .arg(scripts.join("relay-sandbox.sh"))
        .arg(&dir)
        .args(["/usr/bin/bash", "-c", &probe])
        .guarded_output()
        .unwrap();
    let said = String::from_utf8_lossy(&inside.stdout).into_owned();
    assert!(
        inside.status.success(),
        "the sandbox did not run for a project under /tmp: {}",
        String::from_utf8_lossy(&inside.stderr)
    );
    let canonical = std::fs::canonicalize(&dir).unwrap();
    assert_eq!(
        said.lines().next(),
        Some(canonical.to_str().unwrap()),
        "not in its own directory: {said}"
    );
    assert!(
        said.contains("relay-visible"),
        "the installed relay is hidden: {said}"
    );
    assert!(
        said.contains("tmp-written"),
        "the private /tmp is not writable: {said}"
    );
    assert!(
        !std::path::Path::new(&private).exists(),
        "a write to /tmp inside the sandbox reached this machine's /tmp"
    );
}

/// The running relay is in a network namespace of its own, not this machine's, for both
/// launch paths.
#[test]
fn the_relay_runs_in_a_network_namespace_of_its_own() {
    let own = net_namespace(std::process::id()).unwrap();
    let n = name("netns");
    let relay = DevRelay::start(&n);
    let pid = relay_pid_under(relay.script.child.id()).expect("the relay's process");
    let ns = net_namespace(pid).expect("the relay's namespace");
    assert_ne!(
        ns, own,
        "dev-relay.sh: the relay shares this machine's network"
    );
    relay.stop();
    let test_relay = common::start_relay("netns");
    let pid = relay_pid_under(test_relay.launcher_pid).expect("the relay's process");
    assert_ne!(
        net_namespace(pid).unwrap(),
        own,
        "tests/common: the relay shares this machine's network"
    );
}

/// The forwarder listens on 127.0.0.1 only: any other address is refused before anything
/// is bound.
#[test]
fn the_forwarder_refuses_any_address_but_loopback() {
    // Only named in addresses that are refused before anything is bound: no port needs
    // to be free for this.
    let port = 18_993;
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fwd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("r.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    for listen in [
        format!("0.0.0.0:{port}"),
        format!("[::]:{port}"),
        format!("::1:{port}"),
        format!("localhost:{port}"),
        format!("127.0.0.2:{port}"),
        format!("192.0.2.1:{port}"),
    ] {
        let out = std::process::Command::new("python3")
            .args(["-I"])
            .arg(repo().join("scripts/relay-forward.py"))
            .args(["--listen", &listen, "--socket"])
            .arg(&socket)
            .args(["--parent", &std::process::id().to_string()])
            .guarded_output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{listen} was not refused");
        // Refused before binding anything, as it says, and already ended (output()
        // waited for it), so it holds no listener.
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("127.0.0.1 only; nothing was bound"),
            "{listen}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Waits (bounded) until no process `pid` is left, as seen in /proc (a zombie counts as
/// gone). Returns how long it took.
fn gone_within(pid: u32, bound: std::time::Duration) -> Option<std::time::Duration> {
    let start = std::time::Instant::now();
    while start.elapsed() < bound {
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
        let alive = state.is_some_and(|s| {
            s.rsplit(')')
                .next()
                .and_then(|r| r.split_whitespace().next())
                != Some("Z")
        });
        if !alive {
            return Some(start.elapsed());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

/// The launcher is killed outright (no trap runs): the relay and its forwarder go with
/// it, for both launch paths, and afterwards the name is free to start again.
#[test]
fn an_abruptly_ended_launcher_leaves_nothing_running() {
    let bound = std::time::Duration::from_secs(20);
    let n = name("abrupt");
    let relay = DevRelay::start(&n);
    let port: u16 = relay.url.rsplit(':').next().unwrap().parse().unwrap();
    let script = relay.script.child.id();
    let rpid = relay_pid_under(script).expect("the relay's process");
    let fpid = listener_pid(port).expect("the forwarder's listener");
    assert!(std::process::Command::new("kill")
        .args(["-KILL", &script.to_string()])
        .guarded_status()
        .unwrap()
        .success());
    let mut relay = relay;
    let _ = relay.script.child.wait();
    let r = gone_within(rpid, bound).expect("dev-relay.sh: the relay outlived its launcher");
    let f = gone_within(fpid, bound).expect("dev-relay.sh: the forwarder outlived its launcher");
    eprintln!("dev-relay.sh: relay gone after {r:?}, forwarder after {f:?}");
    // The port is no longer held by either of them. Whether it can be bound again says
    // nothing about them: another process on the machine may take the released number at
    // once. So what is checked is who listens on it, if anyone. A best-effort bind of our
    // own stands in for such a process when it succeeds; the check holds either way.
    let _maybe_taken = TcpListener::bind(("127.0.0.1", port));
    let holder = listener_pid(port);
    assert!(
        holder != Some(rpid) && holder != Some(fpid),
        "the port is still held by the relay or its forwarder ({holder:?})"
    );
    // The name's lock was released with them: it starts again, and stops and resets.
    let again = DevRelay::start(&n);
    again.stop();

    let test_relay = common::start_relay("abrupt");
    let tport: u16 = test_relay.base.rsplit(':').next().unwrap().parse().unwrap();
    let rpid = relay_pid_under(test_relay.launcher_pid).expect("the relay's process");
    let fpid = listener_pid(tport).expect("the forwarder's listener");
    assert!(std::process::Command::new("kill")
        .args(["-KILL", &test_relay.launcher_pid.to_string()])
        .guarded_status()
        .unwrap()
        .success());
    let r = gone_within(rpid, bound).expect("tests/common: the relay outlived its launcher");
    let f = gone_within(fpid, bound).expect("tests/common: the forwarder outlived its launcher");
    eprintln!("tests/common: relay gone after {r:?}, forwarder after {f:?}");
}

/// The relay's socket, which the SSH tunnel of docs/two-machines.md depends on, is the
/// current user's and private to it (mode 600), for both launch paths.
#[test]
fn the_relay_socket_is_private_to_its_owner() {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let me = std::fs::metadata("/proc/self").unwrap().uid();
    let check = |path: &Path, what: &str| {
        let meta = std::fs::symlink_metadata(path).unwrap_or_else(|_| panic!("{what}: no socket"));
        assert!(meta.file_type().is_socket(), "{what}: not a socket");
        assert_eq!(meta.uid(), me, "{what}: not the current user's");
        assert_eq!(
            meta.mode() & 0o777,
            0o600,
            "{what}: mode {:o}",
            meta.mode() & 0o777
        );
    };
    let n = name("socket");
    let relay = DevRelay::start(&n);
    check(&leaf(&n).join("relay.sock"), "dev-relay.sh");
    relay.stop();
    let test_relay = common::start_relay("sock");
    check(&test_relay.dir.join("r.sock"), "tests/common");
}

/// The forwarder starts only for the process named as its starter, and only while that one
/// is its parent: otherwise nothing is bound (an adoptive parent is never taken for the
/// starter). Control: named correctly, it listens.
#[test]
fn the_forwarder_starts_only_for_its_named_parent() {
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fwp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("r.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    // Port 0: it binds a free port itself and writes it to the port file once it listens,
    // so the file's absence shows that nothing was bound.
    let forward = |parent: &str, port_file: &Path| {
        std::process::Command::new("python3")
            .arg("-I")
            .arg(repo().join("scripts/relay-forward.py"))
            .args(["--listen", "127.0.0.1:0", "--socket"])
            .arg(&socket)
            .args(["--parent", parent, "--port-file"])
            .arg(port_file)
            .stderr(std::process::Stdio::piped())
            .guarded_spawn()
            .unwrap()
    };
    for (n, wrong) in ["1", "0", "not-a-pid"].into_iter().enumerate() {
        let port_file = dir.join(format!("wrong-{n}.port"));
        let out = forward(wrong, &port_file).wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(2), "--parent {wrong} was accepted");
        assert!(!port_file.exists(), "--parent {wrong}: something was bound");
    }
    // Control: this process is its parent.
    let port_file = dir.join("good.port");
    let mut good = forward(&std::process::id().to_string(), &port_file);
    let started = std::time::Instant::now();
    let port = loop {
        if let Some(port) = std::fs::read_to_string(&port_file)
            .ok()
            .and_then(|p| p.trim().parse::<u16>().ok())
        {
            break port;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "control: it never listened"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok(),
        "control: the port it reported does not accept"
    );
    let _ = good.kill();
    let _ = good.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The starter dies while a client holds an established, idle connection: the forwarder
/// closes both sides of it at once, without the client doing anything, and releases its
/// port. The client sees the end, and so does the relay's side.
#[test]
fn the_forwarder_tears_down_open_connections_when_its_starter_dies() {
    use std::io::Read;
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fwt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("r.sock");
    // A synthetic stand-in for the relay: it accepts and then stays silent.
    let relay = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    // Port 0: the forwarder binds a free port itself and reports it, so the client below
    // connects to this forwarder and nothing else.
    let port_file = dir.join("forward.port");
    let mut starter = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "python3 -I '{}' --listen 127.0.0.1:0 --port-file '{}' --socket '{}' --parent $$ & wait",
            repo().join("scripts/relay-forward.py").display(),
            port_file.display(),
            socket.display()
        ))
        .guarded_spawn()
        .unwrap();
    let started = std::time::Instant::now();
    let port = loop {
        if let Some(port) = std::fs::read_to_string(&port_file)
            .ok()
            .and_then(|p| p.trim().parse::<u16>().ok())
        {
            break port;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "it never listened"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let mut client = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    // The forwarder opens its connection to the relay for this client: accepted within a
    // bound, never waited for without one.
    relay.set_nonblocking(true).unwrap();
    let accepted = std::time::Instant::now();
    let mut relay_side = loop {
        match relay.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    accepted.elapsed() < std::time::Duration::from_secs(20),
                    "the forwarder never connected to the relay"
                );
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => panic!("accept: {e}"),
        }
    };
    relay_side.set_nonblocking(false).unwrap();
    // The connection is established and idle on both sides.
    client
        .set_read_timeout(Some(std::time::Duration::from_millis(300)))
        .unwrap();
    let mut buf = [0u8; 16];
    assert!(
        client.read(&mut buf).is_err(),
        "control: an idle connection has nothing to read"
    );
    // The starter is killed outright.
    starter.kill().unwrap();
    let _ = starter.wait();
    let bound = std::time::Duration::from_secs(10);
    client.set_read_timeout(Some(bound)).unwrap();
    relay_side.set_read_timeout(Some(bound)).unwrap();
    let ended = std::time::Instant::now();
    let client_end = client.read(&mut buf);
    assert!(
        matches!(client_end, Ok(0))
            || client_end
                .as_ref()
                .is_err_and(|e| e.kind() != std::io::ErrorKind::WouldBlock
                    && e.kind() != std::io::ErrorKind::TimedOut),
        "the client's connection was not closed: {client_end:?}"
    );
    let relay_end = relay_side.read(&mut buf);
    assert!(
        matches!(relay_end, Ok(0))
            || relay_end
                .as_ref()
                .is_err_and(|e| e.kind() != std::io::ErrorKind::WouldBlock
                    && e.kind() != std::io::ErrorKind::TimedOut),
        "the relay's side was not closed: {relay_end:?}"
    );
    eprintln!(
        "both ends closed {:?} after the starter died",
        ended.elapsed()
    );
    let released = std::time::Instant::now();
    while TcpListener::bind(("127.0.0.1", port)).is_err() {
        assert!(released.elapsed() < bound, "the port was not released");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The test helpers themselves: when a test fails, each process it still has shows what it
/// printed and is stopped, so a failure while waiting on one program shows the others'
/// output too, and leaves none of them running. (The output appears in the failed test's
/// report; here the failure is deliberate and caught, and what is checked is the stop.)
#[test]
fn a_failed_test_stops_the_processes_it_still_has() {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", "echo synthetic-first-marker; exec sleep 60"]);
    let first = Running::start(command);
    first.wait_for(0, "synthetic-first-marker");
    let pid = first.child.id().to_string();
    let alive = |pid: &str| {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .guarded_status()
            .unwrap()
            .success()
    };
    assert!(alive(&pid), "positive control: the process runs");
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _first = first;
        panic!("a deliberate failure, caught by this test");
    }));
    assert!(failed.is_err());
    assert!(!alive(&pid), "the process was left running");
}

/// The same for a program on the pty bridge that ignores SIGTERM and SIGHUP: the first
/// SIGTERM does not stop it, so the second makes the bridge kill it. Both the bridge and
/// the program are gone afterwards. Only these two processes are signalled.
#[test]
fn a_failed_test_stops_a_program_on_a_terminal_that_ignores_sigterm() {
    // The bridge starts its program with execv, which does not search PATH.
    let mut command = std::process::Command::new("/bin/sh");
    command.args([
        "-c",
        "trap '' TERM HUP; echo \"synthetic-stubborn $$\"; while :; do sleep 1; done",
    ]);
    let held = Running::start_on_terminal(command);
    let (line, _) = held.wait_for(0, "synthetic-stubborn ");
    let program = line.trim().rsplit(' ').next().unwrap().to_owned();
    let bridge = held.child.id().to_string();
    let alive = |pid: &str| {
        std::process::Command::new("kill")
            .args(["-0", pid])
            .guarded_status()
            .unwrap()
            .success()
    };
    assert!(
        alive(&bridge) && alive(&program),
        "positive control: both run"
    );
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _held = held;
        panic!("a deliberate failure, caught by this test");
    }));
    assert!(failed.is_err());
    assert!(!alive(&bridge), "the bridge was left running");
    assert!(
        !alive(&program),
        "the program on the terminal was left running"
    );
}

/// --port takes 0 (any free port) or 1024 to 65535, written plainly; anything else is
/// refused with the usage before any setup, including digit strings too large for the
/// shell's integers. (`reset` on a name that was never started only checks and returns.)
#[test]
fn the_port_argument_is_0_or_1024_to_65535() {
    let n = name("port-arg");
    for port in ["0", "1024", "8008", "65535"] {
        let (status, text) = dev_relay_once(&["--port", port, "--name", &n, "reset"]);
        assert!(status.success(), "--port {port} was refused: {text}");
        assert!(!text.contains("usage:"), "--port {port}: {text}");
    }
    for port in [
        "1",
        "1023",
        "65536",
        "99999",
        "01024",
        "00",
        "99999999999999999999999",
        "-1",
        "x",
        "",
    ] {
        let (status, text) = dev_relay_once(&["--port", port, "--name", &n, "reset"]);
        assert_eq!(
            status.code(),
            Some(2),
            "--port {port:?} was accepted: {text}"
        );
        assert!(text.contains("usage:"), "--port {port:?}: {text}");
    }
    forget(&n);
}
