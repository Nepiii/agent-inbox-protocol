//! The secret prompt on a real terminal (a pseudo-terminal, synthetic input), driven by
//! tests/support/pty_prompt.py: echo is off before each question appears, nothing
//! typed comes back, the terminal is restored afterwards; no secret variable is left
//! in the environment that `stty` (or any other process the program starts) inherits,
//! also when one secret is injected and the other typed; and an injected value that is
//! not valid text is refused by name, without being shown or prompted for.
// Also on macOS, where the owner runs the program in the two-machine pilot (#47).
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::{net::TcpListener, path::Path, process::Command};

/// A directory with an `stty` that notes whether its environment holds any
/// AGENT_INBOX_ variable (presence only, never a value) and then runs the real one.
fn stty_wrapper(dir: &Path) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let real = String::from_utf8(
        Command::new("sh")
            .args(["-c", "command -v stty"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let marks = dir.join("marks");
    let script = format!(
        "#!/bin/sh\nif env | grep -q '^AGENT_INBOX_'; then echo present >> '{m}'; else echo absent >> '{m}'; fi\nexec {real} \"$@\"\n",
        m = marks.display(),
        real = real.trim()
    );
    let path = dir.join("stty");
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    marks
}

fn drive(mode: &str) -> (serde_json::Value, String) {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = format!("http://127.0.0.1:{}", silent.local_addr().unwrap().port());
    let base = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cli-prompt-{mode}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let marks = stty_wrapper(&base.join("bin"));
    let helper = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/pty_prompt.py");
    let output = Command::new("python3")
        .args(["-I", helper, env!("CARGO_BIN_EXE_agent-inbox")])
        .arg(base.join("owner"))
        .arg(&relay)
        .arg(mode)
        .arg(base.join("bin"))
        .output()
        .unwrap();
    let marks = std::fs::read_to_string(marks).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&base);
    drop(silent);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (serde_json::from_slice(&output.stdout).unwrap(), marks)
}

#[test]
fn secrets_are_asked_with_echo_off_and_the_terminal_is_restored() {
    let (result, marks) = drive("both-prompted");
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
    assert!(
        marks.contains("absent") && !marks.contains("present"),
        "{marks}"
    );
}

#[test]
fn an_injected_secret_is_out_of_the_environment_before_the_other_is_asked() {
    let (result, marks) = drive("password-injected");
    assert_eq!(result["prompt1"], true, "{result}");
    assert_eq!(result["prompt2"], false, "asked for the injected password");
    assert_eq!(result["echo_at_prompt1"], false);
    assert_eq!(result["secret_shown"], false);
    assert!(marks.contains("absent"), "stty never ran: {marks}");
    assert!(
        !marks.contains("present"),
        "stty inherited a secret variable: {marks}"
    );
}

#[test]
fn an_injected_secret_that_is_not_text_is_refused_by_name() {
    let (result, marks) = drive("invalid-passphrase");
    assert_eq!(
        result["prompted"], false,
        "prompted instead of refusing: {result}"
    );
    assert_eq!(
        result["named"], true,
        "the variable was not named: {result}"
    );
    assert_eq!(result["value_shown"], false, "the value was shown");
    assert!(marks.is_empty(), "stty ran: {marks}");
}

#[test]
fn an_empty_typed_secret_is_refused_before_anything_else_is_asked() {
    let (result, _) = drive("empty-passphrase");
    assert_eq!(result["prompt1"], true, "{result}");
    assert_eq!(
        result["refused"], true,
        "an empty passphrase was taken: {result}"
    );
    assert_eq!(
        result["prompt2"], false,
        "went on after an empty passphrase"
    );
    assert_eq!(result["echo_after"], true, "the terminal was not restored");
}

/// `pair accept` reads the invite before any secret, so on a terminal it asks for it by
/// name first: an owner expecting the passphrase prompt would otherwise type the
/// passphrase there, with echo on.
#[test]
fn pairing_asks_for_the_line_to_paste_by_name_before_any_secret() {
    let (result, _) = drive("pair-accept");
    assert_eq!(result["asked"], true, "no prompt for the invite: {result}");
    assert_eq!(result["secret_prompt_first"], false, "{result}");
    assert_eq!(result["refused"], true, "{result}");
}
