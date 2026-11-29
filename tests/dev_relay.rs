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
