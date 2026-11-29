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

use common::process::{dev_relay_once, repo, DevRelay};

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
        .status()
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

/// A `.relay` that group or others can write is refused, and left as it is: the script
/// changes neither its mode nor anything in it. In a synthetic repository of its own,
/// so that the project's `.relay` is not touched.
#[test]
fn a_relay_directory_others_can_write_is_refused_and_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let repo_copy = common::scratch("dev-relay-writable");
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo_copy)
        .status()
        .unwrap()
        .success());
    std::fs::create_dir_all(repo_copy.join("scripts")).unwrap();
    std::fs::copy(
        repo().join("scripts/dev-relay.sh"),
        repo_copy.join("scripts/dev-relay.sh"),
    )
    .unwrap();
    let relay = repo_copy.join(".relay");
    std::fs::create_dir_all(relay.join("dev")).unwrap();
    std::fs::write(relay.join("sentinel"), b"synthetic owner data").unwrap();
    std::fs::set_permissions(&relay, std::fs::Permissions::from_mode(0o775)).unwrap();
    let before = contents(&relay);
    for args in [vec!["--port", "18996"], vec!["reset"]] {
        let output = std::process::Command::new(repo_copy.join("scripts/dev-relay.sh"))
            .args(&args)
            .current_dir(&repo_copy)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}: went on: {text}");
        assert!(text.contains("can be written by group or others"), "{text}");
    }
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
    drop(squatter);
    let dir = leaf(&n);
    assert!(
        dir.join(".dev-relay").is_file(),
        "positive control: the script's own directory"
    );

    let target = common::scratch("dev-relay-db-target");
    std::fs::write(target.join("sentinel"), b"synthetic owner data").unwrap();
    let before = contents(&target);
    std::os::unix::fs::symlink(&target, dir.join("db")).unwrap();
    let (status, text) = dev_relay_once(&["--name", &n, "--port", &port]);
    assert!(!status.success(), "started with a linked database: {text}");
    assert!(text.contains("db is a link"), "{text}");
    assert!(!text.contains("local relay ready"), "{text}");
    assert_eq!(contents(&target), before, "the link's target was changed");

    std::fs::remove_file(dir.join("db")).unwrap();
    let (status, text) = dev_relay_once(&["--name", &n, "reset"]);
    assert!(status.success(), "{text}");
    forget(&n);
}

/// With a permissive umask (002, the default on many desktops), installing the relay into
/// a fresh checkout makes `.relay` private all the same: `dev-relay.sh` then accepts it
/// without the owner changing any mode. In a synthetic repository of its own, with a
/// `curl` that fails at once, so that nothing is downloaded: the directories are made
/// before the download.
#[test]
fn a_fresh_relay_directory_is_private_whatever_the_umask() {
    use std::os::unix::fs::PermissionsExt;
    let repo_copy = common::scratch("dev-relay-umask");
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo_copy)
        .status()
        .unwrap()
        .success());
    std::fs::create_dir_all(repo_copy.join("scripts")).unwrap();
    for script in ["test-relay.sh", "dev-relay.sh"] {
        std::fs::copy(
            repo().join("scripts").join(script),
            repo_copy.join("scripts").join(script),
        )
        .unwrap();
    }
    let fake = repo_copy.join("fake-bin");
    std::fs::create_dir_all(&fake).unwrap();
    std::fs::write(fake.join("curl"), "#!/bin/sh\nexit 22\n").unwrap();
    std::fs::set_permissions(fake.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        fake.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |command: &str| {
        std::process::Command::new("sh")
            .args(["-c", &format!("umask 002; exec {command}")])
            .current_dir(&repo_copy)
            .env("PATH", &path)
            .output()
            .unwrap()
    };

    let install = run("scripts/test-relay.sh");
    assert!(
        !install.status.success(),
        "the fake curl was not used: {}",
        String::from_utf8_lossy(&install.stdout)
    );
    for dir in [".relay", ".relay/tuwunel"] {
        let mode = std::fs::metadata(repo_copy.join(dir))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode & 0o022, 0, "{dir} was made with mode {mode:o}");
    }
    let reset = run("scripts/dev-relay.sh reset");
    assert!(
        reset.status.success(),
        "dev-relay.sh refused the fresh .relay: {}",
        String::from_utf8_lossy(&reset.stderr)
    );
}
