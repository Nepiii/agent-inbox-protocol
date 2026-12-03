//! The program driven by a script or an agent (#71, first part): `--json` results on
//! standard output and JSON errors on standard error, `--non-interactive` never opening
//! the terminal, and the exit code of each class of failure. The built program is run as
//! a process, with synthetic secrets in its environment, on the local test relay.

mod common;

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use common::*;
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_agent-inbox");

struct Ran {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Runs the program with these arguments, these environment variables and this standard
/// input, to its end.
fn run(args: &[&str], env: &[(&str, &str)], stdin: &str) -> Ran {
    let mut child = Command::new(BIN)
        .args(args)
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    Ran {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn secrets(tag: &str) -> [(String, String); 2] {
    let id = std::process::id();
    [
        (
            "AGENT_INBOX_STORE_PASSPHRASE".to_owned(),
            format!("synthetic-pass-{tag}-{id}"),
        ),
        (
            "AGENT_INBOX_ACCOUNT_PASSWORD".to_owned(),
            format!("synthetic-pw-{tag}-{id}"),
        ),
    ]
}

fn env_of(s: &[(String, String); 2]) -> Vec<(&str, &str)> {
    s.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// The JSON error object a failure prints on standard error with `--json`.
fn json_error(r: &Ran) -> Value {
    assert!(
        r.stdout.is_empty(),
        "a failure printed on standard output: {}",
        r.stdout
    );
    let line = r.stderr.trim();
    let error: Value = serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}"));
    assert_eq!(error["exit"], r.code, "{error}");
    error
}

fn dir(name: &str) -> String {
    scratch(name).join("store").to_string_lossy().into_owned()
}

#[test]
fn failures_have_their_exit_code_and_a_json_error() {
    let d = dir("machine-codes");
    // 1: refused input.
    let r = run(&["--json", "--dir", &d, "frobnicate"], &[], "");
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(json_error(&r)["error"]
        .as_str()
        .unwrap()
        .contains("unknown command"));
    // 1: run does not take --json or --non-interactive yet.
    for flag in ["--json", "--non-interactive"] {
        let r = run(&[flag, "--dir", &d, "run"], &[], "");
        assert_eq!(r.code, 1, "{}", r.stderr);
        assert!(
            r.stderr.contains("not available for run yet"),
            "{}",
            r.stderr
        );
    }
    // 3: a secret that is not set, with --non-interactive: refused at once, by name.
    let r = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &d,
            "init",
            "--relay",
            "http://127.0.0.1:9",
            "--user",
            "machine-codes",
        ],
        &[],
        "",
    );
    assert_eq!(r.code, 3, "{}", r.stderr);
    let message = json_error(&r)["error"].as_str().unwrap().to_owned();
    assert!(
        message.contains("is not set") && message.contains("AGENT_INBOX_"),
        "{message}"
    );
    // 2: the relay cannot be reached (nothing listens on port 9 of the loopback).
    let s = secrets("codes");
    let r = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &dir("machine-unreachable"),
            "init",
            "--relay",
            "http://127.0.0.1:9",
            "--user",
            "machine-unreachable",
        ],
        &env_of(&s),
        "",
    );
    assert_eq!(r.code, 2, "{}", r.stderr);
    json_error(&r);
    for (_, value) in &s {
        assert!(
            !r.stdout.contains(value) && !r.stderr.contains(value),
            "a secret was printed"
        );
    }
}

/// With `--non-interactive`, nothing is asked even when a terminal is there: run on a
/// pseudo-terminal, the program fails at once (exit 3) and shows no prompt. Control: the
/// same command without the flag does ask for the store passphrase on that terminal.
#[test]
fn non_interactive_never_asks_on_a_terminal() {
    let helper = r#"
import os, pty, select, sys, time
args = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    for k in ("AGENT_INBOX_STORE_PASSPHRASE", "AGENT_INBOX_ACCOUNT_PASSWORD"):
        os.environ.pop(k, None)
    os.execv(args[0], args)
seen = b""
end = time.monotonic() + 15
while time.monotonic() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            break
        if not chunk:
            break
        seen += chunk
        # Stop at a prompt ("Store passphrase: "), not at a message that only names the
        # passphrase variable.
        if b"passphrase:" in seen.lower():
            break
    done, status = os.waitpid(pid, os.WNOHANG)
    if done:
        break
else:
    status = None
try:
    os.kill(pid, 9)
except ProcessLookupError:
    pass
try:
    _, status = os.waitpid(pid, 0)
except ChildProcessError:
    pass
code = os.waitstatus_to_exitcode(status) if status is not None else -1
print(repr(seen.decode(errors="replace")))
print(code)
"#;
    let d = dir("machine-tty");
    let drive = |extra: &[&str]| {
        let mut args = vec![BIN];
        args.extend_from_slice(extra);
        args.extend_from_slice(&[
            "--dir",
            &d,
            "init",
            "--relay",
            "http://127.0.0.1:9",
            "--user",
            "machine-tty",
        ]);
        let out = Command::new("python3")
            .args(["-I", "-c", helper])
            .args(&args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut lines = text.lines();
        let screen = lines.next().unwrap_or_default().to_owned();
        let code: i32 = lines.next().unwrap_or("-1").parse().unwrap_or(-1);
        (screen, code)
    };
    let (screen, code) = drive(&["--non-interactive"]);
    assert_eq!(code, 3, "{screen}");
    assert!(
        !screen.to_lowercase().contains("passphrase:"),
        "a prompt was shown: {screen}"
    );
    assert!(screen.contains("is not set"), "{screen}");
    // Control: without the flag, the same terminal is asked.
    let (screen, _) = drive(&[]);
    assert!(
        screen.contains("Store passphrase:"),
        "the control saw no prompt: {screen}"
    );
}

/// `init` and the three pairing steps as JSON, on the local test relay; then a wrong
/// passphrase is exit 3 and a store held by a running `run` is exit 4.
#[test]
fn init_and_pairing_as_json_and_the_store_codes() {
    let relay = &relay().base;
    let id = std::process::id();
    let (a, b) = (dir("machine-a"), dir("machine-b"));
    let (sa, sb) = (secrets("a"), secrets("b"));
    let init = |d: &str, user: &str, s: &[(String, String); 2]| {
        let r = run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                d,
                "init",
                "--relay",
                relay,
                "--user",
                user,
            ],
            &env_of(s),
            "",
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        let v: Value = serde_json::from_str(r.stdout.trim()).unwrap();
        assert!(v["userId"].as_str().unwrap().contains(user), "{v}");
        assert!(
            v["deviceId"].is_string() && v["relay"] == relay.as_str(),
            "{v}"
        );
        r
    };
    let mut outputs = vec![
        init(&a, &format!("machine-a-{id}"), &sa),
        init(&b, &format!("machine-b-{id}"), &sb),
    ];
    let invite = run(
        &["--json", "--non-interactive", "--dir", &a, "pair", "invite"],
        &env_of(&sa),
        "",
    );
    assert_eq!(invite.code, 0, "{}", invite.stderr);
    let invite_json: Value = serde_json::from_str(invite.stdout.trim()).unwrap();
    let invite_line = invite_json["invite"].to_string();
    let accept = run(
        &["--json", "--non-interactive", "--dir", &b, "pair", "accept"],
        &env_of(&sb),
        &format!("{invite_line}\n"),
    );
    assert_eq!(accept.code, 0, "{}", accept.stderr);
    let accepted: Value = serde_json::from_str(accept.stdout.trim()).unwrap();
    assert!(
        accepted["pairing"]
            .as_str()
            .unwrap()
            .starts_with("pairing-"),
        "{accepted}"
    );
    let confirm = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &a,
            "pair",
            "confirm",
        ],
        &env_of(&sa),
        &format!("{}\n", accepted["acceptance"]),
    );
    assert_eq!(confirm.code, 0, "{}", confirm.stderr);
    let confirmed: Value = serde_json::from_str(confirm.stdout.trim()).unwrap();
    assert!(
        confirmed["pairing"]
            .as_str()
            .unwrap()
            .starts_with("pairing-"),
        "{confirmed}"
    );
    outputs.extend([invite, accept, confirm]);

    // 3: a passphrase that does not open the store.
    let wrong = [
        (
            "AGENT_INBOX_STORE_PASSPHRASE".to_owned(),
            format!("synthetic-wrong-{id}"),
        ),
        sa[1].clone(),
    ];
    let r = run(
        &["--json", "--non-interactive", "--dir", &a, "pair", "invite"],
        &env_of(&wrong),
        "",
    );
    assert_eq!(r.code, 3, "{}", r.stderr);
    json_error(&r);
    outputs.push(r);

    // 4: the store is held by a running `run` (one writer per store).
    let mut held = Command::new(BIN)
        .args(["--dir", &a, "run"])
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .envs(env_of(&sa))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut held_out = std::io::BufReader::new(held.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        let n = std::io::BufRead::read_line(&mut held_out, &mut line).unwrap();
        assert!(n > 0, "run ended before it was running");
        if line.contains("agent-inbox is running") {
            break;
        }
    }
    let r = run(
        &["--json", "--non-interactive", "--dir", &a, "pair", "invite"],
        &env_of(&sa),
        "",
    );
    held.stdin.take().unwrap().write_all(b"quit\n").unwrap();
    let _ = held.wait();
    assert_eq!(r.code, 4, "{}", r.stderr);
    json_error(&r);
    outputs.push(r);

    // No secret value in anything any of these printed.
    for r in &outputs {
        for (_, value) in sa.iter().chain(sb.iter()) {
            assert!(
                !r.stdout.contains(value) && !r.stderr.contains(value),
                "a secret was printed"
            );
        }
    }
    let _ = (Path::new(&a), Path::new(&b));
}
