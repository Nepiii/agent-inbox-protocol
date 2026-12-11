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
    // Its error code is one of the published list (docs/spec/v0.1/usage-codes.json).
    let codes: Value =
        serde_json::from_str(include_str!("../docs/spec/v0.1/usage-codes.json")).unwrap();
    let code = error["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no code: {error}"));
    assert!(
        codes["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["code"] == code),
        "{code} is not a published error code"
    );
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
    // run takes --json and --non-interactive; on a directory with no agent it stops at
    // the store (exit 1), and with --json the failure is one JSON object on stderr.
    let r = run(&["--json", "--dir", &d, "run"], &[], "");
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(json_error(&r)["error"]
        .as_str()
        .unwrap()
        .contains("no agent in this directory"));
    assert!(r.stdout.is_empty(), "{}", r.stdout);
    let r = run(&["--non-interactive", "--dir", &d, "run"], &[], "");
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert!(
        r.stderr.contains("no agent in this directory"),
        "{}",
        r.stderr
    );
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
    assert_eq!(json_error(&r)["code"], "secret-missing");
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
    assert_eq!(json_error(&r)["code"], "relay-unreachable");
    for (_, value) in &s {
        assert!(
            !r.stdout.contains(value) && !r.stderr.contains(value),
            "a secret was printed"
        );
    }
}

/// Runs the program on a pseudo-terminal (its controlling terminal), in `cwd`, with no
/// secret in its environment; stops at the first prompt it shows (a secret's or the paste
/// cue) or when it ends. Returns what the terminal showed and the exit code (-9 if it was
/// stopped at a prompt).
fn on_terminal(args: &[&str], cwd: &Path) -> (String, i32) {
    let helper = r#"
import os, pty, select, sys, time
args = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    for k in ("AGENT_INBOX_STORE_PASSPHRASE", "AGENT_INBOX_ACCOUNT_PASSWORD"):
        os.environ.pop(k, None)
    os.execv(args[0], args)
seen = b""
status = None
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
        # A whole prompt ("Passphrase for your inbox's keys: ", "Paste the invite, then press Enter:"),
        # not a message that only names the passphrase variable, and not the first part
        # of a prompt that arrived in two reads.
        if b"keys:" in seen.lower() or b"then press enter:" in seen.lower():
            break
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
if status is None:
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
    let mut full = vec![BIN];
    full.extend_from_slice(args);
    let out = Command::new("python3")
        .args(["-I", "-c", helper])
        .args(&full)
        .current_dir(cwd)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines();
    let screen = lines.next().unwrap_or_default().to_owned();
    let code: i32 = lines.next().unwrap_or("-1").parse().unwrap_or(-1);
    (screen, code)
}

/// With `--non-interactive`, nothing is asked even when a terminal is there: run on a
/// pseudo-terminal, the program fails at once (exit 3) and shows no prompt. Control: the
/// same command without the flag does ask for the store passphrase on that terminal.
#[test]
fn non_interactive_never_asks_on_a_terminal() {
    let d = dir("machine-tty");
    let cwd = scratch("machine-tty-cwd");
    let init = |extra: &[&str]| {
        let mut a: Vec<&str> = extra.to_vec();
        a.extend_from_slice(&[
            "--dir",
            &d,
            "init",
            "--relay",
            "http://127.0.0.1:9",
            "--user",
            "machine-tty",
        ]);
        on_terminal(&a, &cwd)
    };
    let (screen, code) = init(&["--non-interactive"]);
    assert_eq!(code, 3, "{screen}");
    assert!(
        !screen.to_lowercase().contains("passphrase:"),
        "a prompt was shown: {screen}"
    );
    assert!(screen.contains("is not set"), "{screen}");
    // Control: without the flag, the same terminal is asked.
    let (screen, _) = init(&[]);
    assert!(
        screen.contains("Passphrase for your inbox's keys:"),
        "the control saw no prompt: {screen}"
    );
}

/// With `--json` or `--non-interactive`, `pair accept` and `pair confirm` refuse a terminal
/// on standard input before reading anything from it (there is no paste cue in those
/// modes, so nothing may be read from a terminal). Control: without either, the paste cue
/// is shown on the terminal. Piped input is shown working in the pairing test below.
#[test]
fn pairing_lines_are_not_read_from_a_terminal_in_machine_mode() {
    let d = dir("machine-pair-tty");
    let cwd = scratch("machine-pair-tty-cwd");
    for step in ["accept", "confirm"] {
        for flag in ["--json", "--non-interactive"] {
            let (screen, code) = on_terminal(&[flag, "--dir", &d, "pair", step], &cwd);
            assert_eq!(code, 1, "pair {step} {flag}: {screen}");
            assert!(
                screen.contains("not a terminal"),
                "pair {step} {flag}: {screen}"
            );
            assert!(
                !screen.contains("Paste the"),
                "pair {step} {flag}: {screen}"
            );
        }
        let (screen, _) = on_terminal(&["--dir", &d, "pair", step], &cwd);
        let what = if step == "accept" {
            "invite"
        } else {
            "acceptance"
        };
        assert!(
            screen.contains(&format!("Paste the {what}")),
            "control, pair {step}: {screen}"
        );
    }
}

/// A missing option value is refused before anything is touched: `--dir
/// --non-interactive init ...` exits 1 on a terminal without asking anything and without
/// creating a directory named "--non-interactive" (nor one for "--json").
#[test]
fn a_missing_value_touches_nothing() {
    let cwd = scratch("machine-missing-value");
    for flag in ["--non-interactive", "--json"] {
        let (screen, code) = on_terminal(
            &[
                "--dir",
                flag,
                "init",
                "--relay",
                "http://127.0.0.1:9",
                "--user",
                "synthetic",
            ],
            &cwd,
        );
        assert_eq!(code, 1, "{flag}: {screen}");
        assert!(screen.contains("needs a value"), "{flag}: {screen}");
        assert!(
            !screen.to_lowercase().contains("passphrase:"),
            "{flag}: {screen}"
        );
        assert!(
            !cwd.join(flag).exists(),
            "a directory named {flag} was created"
        );
    }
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
    // What the code is taken over is passed on as it is, with the code the sender printed.
    let invite_line = invite_json["text"].as_str().unwrap().to_owned();
    let invite_code = invite_json["code"].as_str().unwrap().to_owned();
    let accept = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &b,
            "pair",
            "accept",
            "--code",
            &invite_code,
        ],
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
            "--code",
            accepted["code"].as_str().unwrap(),
        ],
        &env_of(&sa),
        &format!("{}\n", accepted["text"].as_str().unwrap()),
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
    // Each result has exactly the fields that --help --json declares for its command.
    let help = run(&["--help", "--json"], &[], "");
    assert_eq!(help.code, 0, "{}", help.stderr);
    let help: Value = serde_json::from_str(help.stdout.trim()).unwrap();
    // On Linux, the real program lists bridge and run's --agent-endpoint (macOS leaves
    // them out: scripts/macos-check.sh checks that on the macOS build).
    assert_eq!(help["platform"], "linux");
    assert!(help["commands"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["path"] == serde_json::json!(["bridge"])));
    assert!(help.to_string().contains("--agent-endpoint"));
    let declared = |path: &[&str]| -> Vec<String> {
        let c = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == serde_json::json!(path))
            .unwrap_or_else(|| panic!("{path:?} is not in --help --json"));
        let mut fields: Vec<String> = c["json"]["ok"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_owned())
            .collect();
        fields.sort();
        fields
    };
    let keys = |v: &Value| {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    let first_init: Value = serde_json::from_str(outputs[0].stdout.trim()).unwrap();
    assert_eq!(keys(&first_init), declared(&["init"]));
    assert_eq!(keys(&invite_json), declared(&["pair", "invite"]));
    assert_eq!(keys(&accepted), declared(&["pair", "accept"]));
    assert_eq!(keys(&confirmed), declared(&["pair", "confirm"]));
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

    // 4: the store is held by a running `run` (one writer per store). That `run` has no
    // controlling terminal (setsid): it reads no owner command at all, and standard input
    // (piped here) only for listings: the owner verbs on it are refused, its end closes
    // it alone, and run keeps serving until SIGTERM stops it cleanly (#71).
    let mut held = Command::new("setsid")
        .args([BIN, "--dir", &a, "run"])
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .envs(env_of(&sa))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let held_lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let reader = {
        let out = held.stdout.take().unwrap();
        let held_lines = held_lines.clone();
        std::thread::spawn(move || {
            for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(Result::ok)
            {
                held_lines.lock().unwrap().push(line);
            }
        })
    };
    let wait_for = |needle: &str, count: usize| {
        let start = std::time::Instant::now();
        loop {
            let seen = held_lines
                .lock()
                .unwrap()
                .iter()
                .filter(|l| l.contains(needle))
                .count();
            if seen >= count {
                return;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(60),
                "no {count} line(s) with {needle:?}: {:?}",
                held_lines.lock().unwrap()
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    wait_for("agent-inbox is running", 1);
    {
        let mut stdin = held.stdin.take().unwrap();
        stdin.write_all(b"approve 1 1\nquit\nheld\n").unwrap();
    } // standard input ends here
    wait_for("Refused on standard input", 2);
    wait_for("Nothing is held.", 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        held.try_wait().unwrap().is_none(),
        "run ended on a piped quit or at the end of standard input"
    );
    let r = run(
        &["--json", "--non-interactive", "--dir", &a, "pair", "invite"],
        &env_of(&sa),
        "",
    );
    assert_eq!(r.code, 4, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "store-in-use");
    outputs.push(r);
    // SIGTERM stops it as quit does: cleanly, with exit code 0.
    assert!(Command::new("kill")
        .args(["-TERM", &held.id().to_string()])
        .status()
        .unwrap()
        .success());
    let status = held.wait().unwrap();
    assert!(
        status.success(),
        "run did not stop cleanly on SIGTERM: {status}"
    );
    // Its standard output, read to its end: without a terminal, the stop notice is not
    // printed there (it belongs on an owner terminal only).
    reader.join().unwrap();
    assert!(
        !held_lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("agent-inbox stopped")),
        "the stop notice reached standard output: {:?}",
        held_lines.lock().unwrap()
    );
    assert!(
        !held_lines
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("Recorded.")),
        "a decision was recorded from standard input"
    );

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

/// With no controlling terminal (setsid) and standard output never read, run never waits
/// for it (#71): its own notices and the machine answers go through one bounded buffer,
/// so with that output full and the machine input flooded, the first SIGTERM still ends
/// run at once (exit 0), and its agent endpoint's socket is removed.
#[test]
fn a_headless_run_with_unread_output_still_stops_at_once() {
    let relay = &relay().base;
    let id = std::process::id();
    let d = dir("machine-headless");
    let s = secrets("headless");
    let r = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &d,
            "init",
            "--relay",
            relay,
            "--user",
            &format!("machine-headless-{id}"),
        ],
        &env_of(&s),
        "",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    std::fs::write(
        Path::new(&d).join("templates.json"),
        serde_json::to_vec(&example("templates")).unwrap(),
    )
    .unwrap();
    // A short name: a Unix socket path has at most 107 bytes, and the runners' target
    // directory is long (this path is 102 bytes there, as in tests/cli_binary.rs).
    let endpoint = scratch("headless-ep").join("ep");
    let socket = endpoint.join("inbox.sock");
    let mut held = Command::new("setsid")
        .args([
            BIN,
            "--dir",
            &d,
            "run",
            "--agent-endpoint",
            endpoint.to_str().unwrap(),
        ])
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .envs(env_of(&s))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped()) // never read
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !socket.exists() {
        if let Some(status) = held.try_wait().unwrap() {
            panic!("run ended before its endpoint started: {status}");
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(60),
            "the endpoint did not start"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Far more answers than standard output's pipe and the buffer hold.
    let mut stdin = held.stdin.take().unwrap();
    for _ in 0..3000 {
        if stdin.write_all(b"help\n").is_err() {
            break;
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(held.try_wait().unwrap().is_none(), "run ended by itself");
    let start = std::time::Instant::now();
    assert!(Command::new("kill")
        .args(["-TERM", &held.id().to_string()])
        .status()
        .unwrap()
        .success());
    loop {
        if let Some(status) = held.try_wait().unwrap() {
            assert!(status.success(), "run ended with {status}");
            break;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the first SIGTERM did not stop a headless run with its output full"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!socket.exists(), "the endpoint's socket was left behind");
    drop(stdin);
}

/// An agent endpoint whose socket path is too long for a socket address is refused at
/// once (exit 1), before the store is opened or any secret is asked for or used, and
/// nothing is created for it. (Secrets in the environment are still taken, and cleared
/// from it, at start as always.) The refusal is one plain line that does not repeat the
/// path, though this one holds a line break. It does not depend on the store: a store
/// directory that does not exist gives the same refusal. Control: the same run with a
/// short endpoint path goes on to the store, whose passphrase is not set here (exit 3),
/// and with a missing store, to the store's own refusal.
#[test]
fn an_endpoint_path_too_long_is_refused_before_the_store_or_a_secret_prompt() {
    let relay = &relay().base;
    let id = std::process::id();
    let d = dir("machine-long-ep");
    let s = secrets("long-ep");
    let r = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &d,
            "init",
            "--relay",
            relay,
            "--user",
            &format!("machine-long-ep-{id}"),
        ],
        &env_of(&s),
        "",
    );
    assert_eq!(r.code, 0, "{}", r.stderr);
    let root = scratch("long-ep-dir");
    let missing = scratch("long-ep-nostore").join("no-store-here");
    let run_on = |store: &str, endpoint: &Path| {
        let out = Command::new("setsid")
            .args([
                BIN,
                "--dir",
                store,
                "run",
                "--agent-endpoint",
                endpoint.to_str().unwrap(),
            ])
            .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
            .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let long = root.join(format!("synthetic\nforged line {}", "e".repeat(100)));
    for store in [d.as_str(), missing.to_str().unwrap()] {
        let (code, stderr) = run_on(store, &long);
        assert_eq!(code, Some(1), "{stderr}");
        assert!(
            stderr.contains("the agent endpoint was not started: its socket path would be"),
            "{stderr}"
        );
        assert!(stderr.contains("at most 107 fit"), "{stderr}");
        // The way out, and its error code (Decision 005).
        assert!(
            stderr
                .contains("run --agent-endpoint with a short private directory instead of --agent"),
            "{stderr}"
        );
        assert!(
            stderr
                .trim_end()
                .ends_with("[agent-endpoint-path-too-long]"),
            "{stderr}"
        );
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert!(
            !stderr.contains("forged"),
            "the path was repeated: {stderr}"
        );
        assert!(
            !stderr.contains("is not set"),
            "a secret was asked for: {stderr}"
        );
        assert!(!long.exists(), "the endpoint directory was created");
    }
    assert!(!missing.exists(), "the missing store was created");
    // With --json, the same refusal carries its code in the failure object.
    let r = run(
        &[
            "--json",
            "--non-interactive",
            "--dir",
            &d,
            "run",
            "--agent-endpoint",
            long.to_str().unwrap(),
        ],
        &[],
        "",
    );
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "agent-endpoint-path-too-long");

    let short = root.join("ep");
    let (code, stderr) = run_on(&d, &short);
    assert_eq!(code, Some(3), "control: {stderr}");
    assert!(stderr.contains("is not set"), "control: {stderr}");
    let (code, stderr) = run_on(missing.to_str().unwrap(), &short);
    assert_ne!(code, Some(0), "control: {stderr}");
    assert!(
        !stderr.contains("socket path would be"),
        "control: {stderr}"
    );
}

/// Runs the program on a pseudo-terminal, answers `answer` when it asks `[y/N]`, and
/// returns the screen and the exit code (-1 if it had to be stopped: it was still
/// waiting, at a secret prompt). The secret variables are not passed on.
fn answering_on_terminal(args: &[&str], cwd: &Path, answer: &str) -> (String, i32) {
    let helper = r#"
import os, pty, select, sys, time
answer = sys.argv[1].encode()
args = sys.argv[2:]
pid, fd = pty.fork()
if pid == 0:
    for k in ("AGENT_INBOX_STORE_PASSPHRASE", "AGENT_INBOX_ACCOUNT_PASSWORD"):
        os.environ.pop(k, None)
    os.execv(args[0], args)
seen = b""
answered = False
status = None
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
        if not answered and b"[y/N]" in seen:
            os.write(fd, answer + b"\n")
            answered = True
        if b"passphrase:" in seen.lower():
            break
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
# The read side can end (EIO) before the exit is seen: give the exit a moment.
grace = time.monotonic() + 3
while status is None and time.monotonic() < grace and b"passphrase:" not in seen.lower():
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
    else:
        time.sleep(0.05)
# What the child wrote just before it ended may still be in the terminal: read it.
while True:
    r, _, _ = select.select([fd], [], [], 0.2)
    if not r:
        break
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    seen += chunk
if status is None:
    try:
        os.kill(pid, 9)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)
    code = -1
else:
    code = os.waitstatus_to_exitcode(status)
sys.stdout.write(seen.decode("utf-8", "replace"))
sys.stdout.write("\nEXIT %d\n" % code)
"#;
    let program = env!("CARGO_BIN_EXE_agent-inbox");
    let mut all = vec!["-I", "-c", helper, answer, program];
    all.extend_from_slice(args);
    let out = Command::new("python3")
        .args(&all)
        .current_dir(cwd)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let code = text
        .rsplit("EXIT ")
        .next()
        .and_then(|c| c.trim().parse().ok())
        .unwrap();
    (text, code)
}

/// Decision 002, 3b, at a real terminal: `pair accept <file>` shows the file's code and
/// asks on the terminal before anything else. A "no" is refused before any secret is
/// asked (nothing is opened); a "yes" goes on to the secrets. The flags are refused at
/// a terminal, also before anything is asked.
#[test]
fn pairing_at_a_terminal_compares_the_code_before_anything_else() {
    let cwd = scratch("machine-pair-ask-files");
    let invite = cwd.join("invite.aip");
    let example = include_bytes!("../docs/spec/v0.1/examples/invite.json");
    std::fs::write(&invite, example).unwrap();
    let code = agent_inbox::pairfile::code(agent_inbox::pairfile::Kind::Invite, example);
    let d = dir("machine-pair-ask-inbox");
    let accept = ["--dir", &d, "pair", "accept", "invite.aip"];

    let (screen, exit) = answering_on_terminal(&accept, &cwd, "n");
    assert_eq!(exit, 1, "{screen}");
    assert!(screen.contains(&code.to_string()), "{screen}");
    assert!(screen.contains("Same digits? [y/N]"), "{screen}");
    assert!(screen.contains("nothing was done"), "{screen}");
    assert!(!screen.to_lowercase().contains("passphrase:"), "{screen}");
    assert!(!Path::new(&d).exists(), "the inbox directory was touched");

    // Control: "y" goes on, to opening the inbox (here there is none, so it stops
    // there, still before any secret is asked).
    let (screen, exit) = answering_on_terminal(&accept, &cwd, "y");
    assert_eq!(exit, 1, "{screen}");
    assert!(!screen.contains("nothing was done"), "{screen}");
    assert!(screen.contains("no agent in this directory"), "{screen}");

    // The flags are for scripts: refused at a terminal, and nothing is asked.
    let flagged = [
        "--dir",
        &d,
        "pair",
        "accept",
        "invite.aip",
        "--code",
        "00000 00000 00000 00000 00000",
    ];
    let (screen, exit) = answering_on_terminal(&flagged, &cwd, "y");
    assert_eq!(exit, 1, "{screen}");
    assert!(screen.contains("for scripts"), "{screen}");
    assert!(!screen.contains("[y/N]"), "{screen}");
}

/// Decision 009, 2a, with the pinned relay registering by invitation only: without the
/// invitation nothing carrying one is sent (secret-missing); a wrong one is refused as
/// invitation-refused; the right one makes the inbox. The invitation is never shown, and
/// never written into the inbox's folder.
#[test]
fn an_invitation_makes_the_account_and_is_never_shown() {
    const TOKEN: &str = "synthetic-invitation-cm-0001";
    let relay = common::start_relay_by_invitation("invitation-relay", TOKEN);
    let id = std::process::id();
    let s = secrets("invitation");
    let base = env_of(&s);
    let init = |name: &str, token: Option<&str>| {
        let mut env = base.clone();
        if let Some(token) = token {
            env.push(("AGENT_INBOX_REGISTRATION_TOKEN", token));
        }
        let folder = dir(&format!("invitation-{name}"));
        let r = run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                &folder,
                "init",
                "--relay",
                &relay.base,
                "--user",
                &format!("inv{name}{id}"),
            ],
            &env,
            "",
        );
        (r, folder)
    };
    let mut outputs = Vec::new();

    let (r, _) = init("none", None);
    assert_eq!(r.code, 3, "{}", r.stderr);
    let error = json_error(&r);
    assert_eq!(error["code"], "secret-missing", "{error}");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("AGENT_INBOX_REGISTRATION_TOKEN"),
        "{error}"
    );
    outputs.push(r);

    let (r, _) = init("wrong", Some("synthetic-not-the-invitation"));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "invitation-refused");
    assert!(
        !r.stderr.contains("synthetic-not-the-invitation"),
        "{}",
        r.stderr
    );
    outputs.push(r);

    let (r, folder) = init("right", Some(TOKEN));
    assert_eq!(r.code, 0, "{}", r.stderr);
    let made: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap();
    assert_eq!(made["userId"], format!("@invright{id}:relay.test"));
    outputs.push(r);

    for r in &outputs {
        assert!(
            !r.stdout.contains(TOKEN) && !r.stderr.contains(TOKEN),
            "{} {}",
            r.stdout,
            r.stderr
        );
    }
    let mut stack = vec![std::path::PathBuf::from(&folder)];
    while let Some(path) = stack.pop() {
        for entry in std::fs::read_dir(&path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                assert!(
                    !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
                    "the invitation is in {}",
                    path.display()
                );
            }
        }
    }
}

/// What `init` left in `folder`, by name.
fn left_in(folder: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// #214: `init` run again in the folder that a failed `init` left. A first `init` that
/// stops before its keys are made (no account password, nothing answering at the relay's
/// address, a taken name) leaves the folder with its lock and an empty `crypto/`, and
/// nothing on the relay. The next `init` there, with everything right, makes the inbox:
/// the account it registers is the inbox's own, and the inbox can then be used.
#[test]
fn init_again_in_the_folder_a_failed_init_left_makes_the_inbox() {
    let relay = &relay().base;
    let id = std::process::id();
    let s = secrets("again");
    let full = env_of(&s);
    let passphrase_only = vec![full[0]];
    let init = |folder: &str, relay: &str, user: &str, env: &[(&str, &str)]| {
        run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                folder,
                "init",
                "--relay",
                relay,
                "--user",
                user,
            ],
            env,
            "",
        )
    };
    // A name that is taken, for the third case.
    let taken = format!("again-holder-{id}");
    let r = init(&dir("again-holder"), relay, &taken, &full);
    assert_eq!(r.code, 0, "{}", r.stderr);

    let again = |label: &str, first: &dyn Fn(&str) -> Ran, exit: i32, code: &str| {
        let folder = dir(&format!("again-{label}"));
        let r = first(&folder);
        assert_eq!(r.code, exit, "{label}: {}", r.stderr);
        assert_eq!(json_error(&r)["code"], code, "{label}");
        // What the first one left: its lock and an empty crypto/. No key, no inbox.
        assert_eq!(left_in(&folder), ["agent.lock", "crypto"], "{label}");
        assert_eq!(
            std::fs::read_dir(Path::new(&folder).join("crypto"))
                .unwrap()
                .count(),
            0,
            "{label}: a key store was made"
        );

        let user = format!("again-{label}-{id}");
        let r = init(&folder, relay, &user, &full);
        assert_eq!(r.code, 0, "{label}: {}", r.stderr);
        let made: Value = serde_json::from_str(r.stdout.trim()).unwrap();
        assert_eq!(made["userId"], format!("@{user}:relay.test"), "{label}");
        assert!(
            Path::new(&folder).join("config.json").exists(),
            "{label}: no config.json"
        );
        // The folder is an inbox that works: its store opens, it logs in, and it makes
        // an invite.
        let invite = Path::new(&folder).join("invite.aip");
        let r = run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                &folder,
                "pair",
                "invite",
                "--out",
                invite.to_str().unwrap(),
            ],
            &full,
            "",
        );
        assert_eq!(r.code, 0, "{label}: {}", r.stderr);
    };
    again(
        "no-password",
        &|folder| {
            init(
                folder,
                relay,
                &format!("again-no-password-{id}"),
                &passphrase_only,
            )
        },
        3,
        "secret-missing",
    );
    again(
        "no-relay",
        &|folder| {
            init(
                folder,
                "http://127.0.0.1:9",
                &format!("again-no-relay-{id}"),
                &full,
            )
        },
        2,
        "relay-unreachable",
    );
    again(
        "taken-name",
        &|folder| init(folder, relay, &taken, &full),
        1,
        "name-taken",
    );
}

/// #214, with the pinned relay registering by invitation only. A first `init` that stops
/// before its keys are made (no invitation given; a taken name) leaves a folder in which
/// the next `init`, with the invitation, makes the inbox.
#[test]
fn init_again_with_an_invitation_makes_the_inbox_in_the_same_folder() {
    const TOKEN: &str = "synthetic-invitation-cm-0214";
    let relay = common::start_relay_by_invitation("invitation-again-relay", TOKEN);
    let id = std::process::id();
    let s = secrets("invitation-again");
    let base = env_of(&s);
    let init = |folder: &str, user: &str, token: Option<&str>| {
        let mut env = base.clone();
        if let Some(token) = token {
            env.push(("AGENT_INBOX_REGISTRATION_TOKEN", token));
        }
        run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                folder,
                "init",
                "--relay",
                &relay.base,
                "--user",
                user,
            ],
            &env,
            "",
        )
    };
    let made = |r: &Ran, user: &str, folder: &str| {
        assert_eq!(r.code, 0, "{}", r.stderr);
        let made: Value = serde_json::from_str(r.stdout.trim()).unwrap();
        assert_eq!(made["userId"], format!("@{user}:relay.test"));
        assert!(Path::new(folder).join("config.json").exists());
    };

    // No invitation given: nothing carrying one is sent, and no key is made.
    let folder = dir("invitation-again-none");
    let first = format!("invagain{id}");
    let r = init(&folder, &first, None);
    assert_eq!(r.code, 3, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "secret-missing");
    assert_eq!(left_in(&folder), ["agent.lock", "crypto"]);
    // Again in that folder, with the invitation.
    made(&init(&folder, &first, Some(TOKEN)), &first, &folder);

    // A taken name, then a free one, in one folder.
    let folder = dir("invitation-again-taken");
    let r = init(&folder, &first, Some(TOKEN));
    assert_eq!(r.code, 1, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "name-taken");
    assert_eq!(left_in(&folder), ["agent.lock", "crypto"]);
    let second = format!("invagainb{id}");
    made(&init(&folder, &second, Some(TOKEN)), &second, &folder);
}

/// A stand-in relay on 127.0.0.1 for one run of the program: it answers the requests it
/// gets, each on its own connection, with these (status, body) pairs in turn, and then
/// answers no more (the next connection is refused). It records the first line of each
/// request that reached it.
fn stand_in_relay(
    answers: Vec<(u16, Value)>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::Read as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for (status, body) in answers {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let text = String::from_utf8_lossy(&head).into_owned();
            let length: usize = text
                .to_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:").map(str::to_owned))
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or(0);
            let mut rest = vec![0u8; length];
            let _ = stream.read_exact(&mut rest);
            log.lock()
                .unwrap()
                .push(text.lines().next().unwrap_or_default().to_owned());
            let reply = body.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    (base, seen)
}

/// #214, the other half: an `init` that stopped after its keys were made. Here the relay
/// registers the account and then stops answering, so the first `init` ends with its key
/// store made and no inbox. That folder cannot become a new inbox, and the next `init`
/// there says so before it reads a secret (none is given here) and before it asks the
/// relay anything (the stand-in, which would answer, gets no request): no second account
/// is registered for an inbox that cannot be made. Nothing in the folder is changed.
#[test]
fn init_is_refused_over_the_keys_an_unfinished_init_left_before_anything_is_asked() {
    let id = std::process::id();
    let s = secrets("unfinished");
    let folder = dir("unfinished");
    let user = format!("unfinished{id}");
    let registered = serde_json::json!({
        "user_id": format!("@{user}:relay.test"),
        "access_token": "synthetic-access-token",
        "device_id": "AGENTINBOX",
    });
    let init = |relay: &str, env: &[(&str, &str)]| {
        run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                &folder,
                "init",
                "--relay",
                relay,
                "--user",
                &user,
            ],
            env,
            "",
        )
    };
    let inside = |sub: &str| -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(Path::new(&folder).join(sub))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // The first init: registered, then nothing answers.
    let (relay, seen) = stand_in_relay(vec![(200, registered.clone())]);
    let r = init(&relay, &env_of(&s));
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert_eq!(json_error(&r)["code"], "relay-unreachable");
    let first = seen.lock().unwrap().clone();
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].starts_with("POST /_matrix/client/v3/register "),
        "{first:?}"
    );
    assert!(!Path::new(&folder).join("config.json").exists());
    assert!(!inside("crypto").is_empty(), "no key store was made");
    let (before, keys_before) = (inside(""), inside("crypto"));

    // The next init in that folder, with no secret given, at a relay that would answer.
    let (relay, seen) = stand_in_relay(vec![(200, registered.clone()), (200, registered)]);
    let r = init(&relay, &[]);
    assert_eq!(r.code, 1, "{}", r.stderr);
    let error = json_error(&r);
    assert_eq!(error["code"], "other", "{error}");
    let why = error["error"].as_str().unwrap();
    assert!(why.contains("already holds keys or state"), "{why}");
    assert!(why.contains("use a new, empty folder"), "{why}");
    assert!(why.ends_with("nothing was asked of the relay"), "{why}");
    assert!(
        seen.lock().unwrap().is_empty(),
        "the relay was asked: {:?}",
        seen.lock().unwrap()
    );
    assert_eq!((inside(""), inside("crypto")), (before, keys_before));
}

/// A front before the relay that refuses this address with HTTP 403 and no relay answer
/// behind it (no body, or a page): the program says that the relay refused this address,
/// with the code relay-access-refused, as for a relay's own refusal (Decision 009, 2c).
/// The front here is a listener of this test that answers every request that way.
#[test]
fn a_front_that_refuses_this_address_is_said_to_refuse_it() {
    use std::io::{Read as _, Write as _};
    let s = secrets("refusing-front");
    let env = env_of(&s);
    for (case, kind, body) in [
        ("empty", "text/plain", ""),
        (
            "page",
            "text/html",
            "<html><body><h1>403 Forbidden</h1></body></html>",
        ),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let front = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let length: usize = String::from_utf8_lossy(&head)
                    .to_lowercase()
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(str::to_owned))
                    .and_then(|n| n.trim().parse().ok())
                    .unwrap_or(0);
                let mut rest = vec![0u8; length];
                let _ = stream.read_exact(&mut rest);
                let _ = write!(
                    stream,
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let folder = dir(&format!("refusing-front-{case}"));
        let r = run(
            &[
                "--json",
                "--non-interactive",
                "--dir",
                &folder,
                "init",
                "--relay",
                &front,
                "--user",
                "alice",
            ],
            &env,
            "",
        );
        assert_eq!(r.code, 1, "{case}: {}", r.stderr);
        let error = json_error(&r);
        assert_eq!(error["code"], "relay-access-refused", "{case}: {error}");
        let text = error["error"].as_str().unwrap();
        assert!(
            text.contains("the relay refused this address")
                && text.contains("nothing was registered"),
            "{case}: {text}"
        );
        assert!(!Path::new(&folder).join("config.json").exists(), "{case}");
    }
}

/// Runs the program on a pseudo-terminal with these variables: when it asks for a pasted
/// block, `paste` is written in one go (as a terminal paste arrives); when it asks
/// `[y/N]`, `answer` is typed. Returns the screen and the exit code (-1 if it had to be
/// stopped).
fn pasting_on_terminal(
    args: &[&str],
    env: &[(&str, &str)],
    paste: &str,
    answer: &str,
) -> (String, i32) {
    let helper = r#"
import os, pty, select, sys, time
paste, answer = sys.argv[1].encode(), sys.argv[2].encode()
args = sys.argv[3:]
pid, fd = pty.fork()
if pid == 0:
    os.execv(args[0], args)
seen, pasted, answered, status = b"", False, False, None
end = time.monotonic() + 30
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
        if not pasted and b"to the line AIP1-END:" in seen:
            time.sleep(0.2)
            os.write(fd, paste)
            pasted = True
        if pasted and not answered and b"[y/N]" in seen:
            time.sleep(0.2)
            os.write(fd, answer + b"\n")
            answered = True
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
grace = time.monotonic() + 3
while status is None and time.monotonic() < grace:
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
    else:
        time.sleep(0.05)
while True:
    r, _, _ = select.select([fd], [], [], 0.2)
    if not r:
        break
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        break
    if not chunk:
        break
    seen += chunk
if status is None:
    try:
        os.kill(pid, 9)
    except ProcessLookupError:
        pass
    os.waitpid(pid, 0)
    code = -1
else:
    code = os.waitstatus_to_exitcode(status)
sys.stdout.write(seen.decode("utf-8", "replace"))
sys.stdout.write("\nEXIT %d\n" % code)
"#;
    let program = env!("CARGO_BIN_EXE_agent-inbox");
    let mut all = vec!["-I", "-c", helper, paste, answer, program];
    all.extend_from_slice(args);
    let out = Command::new("python3")
        .args(&all)
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let code = text
        .rsplit("EXIT ")
        .next()
        .and_then(|c| c.trim().parse().ok())
        .unwrap_or(-2);
    (text, code)
}

/// The block in a screen: from its opening line to `AIP1-END`, as printed.
fn block_in(screen: &str, header: &str) -> String {
    let start = screen
        .find(header)
        .unwrap_or_else(|| panic!("no {header} in {screen}"));
    let end = screen[start..].find("AIP1-END").unwrap() + start + "AIP1-END".len();
    screen[start..end].replace('\r', "")
}

/// Decision 011, A: pairing with blocks pasted at a terminal, as two people would through
/// a chat, with the two codes compared as for files. And what must not happen: text
/// pasted after a block refuses it, and cannot answer the question about the code.
#[test]
fn pairing_by_pasted_blocks() {
    let relay = &relay().base;
    let id = std::process::id();
    let (a, b, c) = (dir("text-a"), dir("text-b"), dir("text-c"));
    let (sa, sb, sc) = (secrets("text-a"), secrets("text-b"), secrets("text-c"));
    for (d, user, s) in [(&a, "texta", &sa), (&b, "textb", &sb), (&c, "textc", &sc)] {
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
                &format!("{user}{id}"),
            ],
            &env_of(s),
            "",
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
    }

    // Alice's invite, as a block on standard output, its code on standard error.
    let r = run(&["--dir", &a, "pair", "invite", "--text"], &env_of(&sa), "");
    assert_eq!(r.code, 0, "{}", r.stderr);
    let invite = block_in(&r.stdout, "AIP1-INVITE");
    assert!(r.stderr.contains("not in the chat"), "{}", r.stderr);
    let invite_code: String = r.stderr.lines().last().unwrap().trim().to_owned();

    // --text reads only a terminal: from a pipe it is refused, before anything is read.
    let r = run(
        &["--dir", &c, "pair", "accept", "--text"],
        &env_of(&sc),
        &invite,
    );
    assert_ne!(r.code, 0, "{}", r.stdout);
    assert!(r.stderr.contains("pasted at a terminal"), "{}", r.stderr);

    // A terminal marks a paste (bracketed paste, which the program turns on).
    let marked = |text: &str| format!("\x1b[200~{text}\x1b[201~");
    // No marks: a terminal that does not mark pastes, or typing. Refused before any
    // question: where a paste cannot be told from typing, nothing is accepted.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &c, "pair", "accept", "--text"],
        &env_of(&sc),
        &format!("{invite}\n"),
        "y",
    );
    assert_ne!(code, 0, "{screen}");
    assert!(
        screen.contains("this terminal does not mark a paste"),
        "{screen}"
    );
    assert!(!screen.contains("[y/N]"), "{screen}");
    // Text pasted with the block: refused as a whole, and the "y" answers nothing.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &c, "pair", "accept", "--text"],
        &env_of(&sc),
        &marked(&format!("{invite}\ny\n")),
        "y",
    );
    assert_ne!(code, 0, "{screen}");
    assert!(screen.contains("that is not an invite block"), "{screen}");
    assert!(!screen.contains("[y/N]"), "{screen}");
    assert!(!screen.contains("pair: accepted"), "{screen}");
    // A second block after the first: the same.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &c, "pair", "accept", "--text"],
        &env_of(&sc),
        &marked(&format!("{invite}\n{invite}\n")),
        "y",
    );
    assert_ne!(code, 0, "{screen}");
    assert!(!screen.contains("[y/N]"), "{screen}");
    // The block, then an answer that is itself a paste: refused, whatever its timing
    // (the helper sends it well after the question). Nothing is accepted.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &c, "pair", "accept", "--text"],
        &env_of(&sc),
        &marked(&format!("{invite}\n")),
        "\x1b[200~y\n\x1b[201~",
    );
    assert_ne!(code, 0, "{screen}");
    assert!(screen.contains("[y/N]"), "{screen}");
    assert!(
        screen.contains("the answer was pasted, not typed"),
        "{screen}"
    );
    assert!(!screen.contains("pair: accepted"), "{screen}");

    // Bob pastes it, wrapped as a chat app may (another width, line ends with \r\n);
    // the code he is shown is Alice's, and his yes accepts.
    let wrapped: String = {
        let lines: Vec<&str> = invite.lines().collect();
        let body: String = lines[1..lines.len() - 1].concat();
        let chunks: Vec<String> = body
            .as_bytes()
            .chunks(37)
            .map(|c| String::from_utf8(c.to_vec()).unwrap())
            .collect();
        format!("AIP1-INVITE\r\n{}\r\nAIP1-END\r\n", chunks.join(" \r\n"))
    };
    let (screen, code) = pasting_on_terminal(
        &["--dir", &b, "pair", "accept", "--text"],
        &env_of(&sb),
        &marked(&wrapped),
        "y",
    );
    assert_eq!(code, 0, "{screen}");
    assert!(screen.contains(&invite_code), "{invite_code} / {screen}");
    assert!(screen.contains("pair: accepted"), "{screen}");
    let acceptance = block_in(&screen, "AIP1-ACCEPTANCE");

    // Alice pastes Bob's block back; her yes pairs them.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &a, "pair", "confirm", "--text"],
        &env_of(&sa),
        &marked(&format!("{acceptance}\n")),
        "y",
    );
    assert_eq!(code, 0, "{screen}");
    assert!(screen.contains("pair: paired with"), "{screen}");
    assert!(screen.contains("(code matched)"), "{screen}");

    // The other kind's block is refused before any question.
    let (screen, code) = pasting_on_terminal(
        &["--dir", &c, "pair", "confirm", "--text"],
        &env_of(&sc),
        &marked(&format!("{invite}\n")),
        "y",
    );
    assert_ne!(code, 0, "{screen}");
    assert!(
        screen.contains("it is an invite, not an acceptance"),
        "{screen}"
    );
    assert!(!screen.contains("[y/N]"), "{screen}");
}
