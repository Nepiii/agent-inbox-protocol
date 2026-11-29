//! What removing the secret variables from the process's own environment does, and
//! does not do, on this platform (Linux): observed, not assumed.
//!
//! The program is started with a synthetic passphrase and password in its environment
//! and a relay that accepts the connection and never answers, so that it stays alive
//! after it has read and removed both variables. Then its environment is looked at
//! from outside, as another process of the same user could.
#![cfg(target_os = "linux")]

use std::{
    io::Read,
    net::TcpListener,
    process::{Command, Stdio},
    time::Duration,
};

#[test]
fn the_secret_variables_stay_readable_in_proc_after_removal() {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cli-environment-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let passphrase = format!("synthetic-environment-passphrase-{}", std::process::id());
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-inbox"))
        .args(["--dir", dir.to_str().unwrap(), "init", "--relay"])
        .arg(format!("http://127.0.0.1:{port}"))
        .args(["--user", "synthetic"])
        .env("AGENT_INBOX_STORE_PASSPHRASE", &passphrase)
        .env(
            "AGENT_INBOX_ACCOUNT_PASSWORD",
            "synthetic-environment-password",
        )
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The program has read both secrets once it contacts the relay.
    let (_connection, _) = silent.accept().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let environ = std::fs::read(format!("/proc/{}/environ", child.id())).unwrap();
    let _ = child.kill();
    let mut stderr = String::new();
    let _ = child.wait();
    let _ = child.stderr.take().unwrap().read_to_string(&mut stderr);
    let _ = std::fs::remove_dir_all(&dir);
    let found = environ
        .split(|b| *b == 0)
        .any(|entry| entry == format!("AGENT_INBOX_STORE_PASSPHRASE={passphrase}").as_bytes());
    // Observed on Linux: the environment the process was started with is still there.
    // Removing the variable only keeps it from processes this one starts.
    assert!(
        found,
        "the variable is no longer in /proc/<pid>/environ: the documentation must change"
    );
    assert!(!stderr.contains(&passphrase), "the passphrase was printed");
}
