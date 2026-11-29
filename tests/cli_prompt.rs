//! The secret prompt on a real terminal (a pseudo-terminal, synthetic input): echo is
//! off before each question appears, nothing typed comes back, and the terminal's
//! settings are restored afterwards. Driven by tests/support/pty_prompt.py.
#![cfg(target_os = "linux")]

use std::{net::TcpListener, process::Command};

#[test]
fn secrets_are_asked_with_echo_off_and_the_terminal_is_restored() {
    // A relay that accepts and never answers keeps the program waiting after the
    // prompts, without it contacting anything real.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = format!("http://127.0.0.1:{}", silent.local_addr().unwrap().port());
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cli-prompt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let helper = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/pty_prompt.py");
    let output = Command::new("python3")
        .args(["-I", helper, env!("CARGO_BIN_EXE_agent-inbox")])
        .arg(&dir)
        .arg(&relay)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    drop(silent);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["prompt1"], true, "{result}");
    assert_eq!(result["prompt2"], true, "{result}");
    assert_eq!(
        result["echo_at_prompt1"], false,
        "echo on at the first question"
    );
    assert_eq!(
        result["echo_at_prompt2"], false,
        "echo on at the second question"
    );
    assert_eq!(result["secret_shown"], false, "a typed secret came back");
    assert_eq!(result["echo_after"], true, "the terminal was not restored");
}
