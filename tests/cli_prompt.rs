//! The secret prompt on a real terminal (a pseudo-terminal, synthetic input), driven by
//! tests/support/pty_prompt.py: echo is off before each question appears, nothing
//! typed comes back, the terminal is restored afterwards; no secret variable is left
//! in the environment that `stty` (or any other process the program starts) inherits,
//! also when one secret is injected and the other typed; and an injected value that is
//! not valid text is refused by name, without being shown or prompted for.
// Also on macOS, where the owner runs the program in the two-machine pilot (#47).
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::{
    collections::{BTreeMap, BTreeSet},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[allow(dead_code)]
mod common {
    #[path = "process.rs"]
    pub mod process;
    #[path = "../support/spawn_guard.rs"]
    pub mod spawn_guard;
}
use common::process::{driver, spawn, stop, without_terminal, Ours, Running};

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

/// Every running process: its parent and its command line. One that has ended and waits to be
/// collected does not run.
fn processes() -> BTreeMap<u32, (u32, String)> {
    let listed = common::spawn_guard::output(Command::new("ps").args([
        "-A",
        "-ww",
        "-o",
        "pid=,ppid=,stat=,command=",
    ]))
    .unwrap();
    assert!(listed.status.success());
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (pid, parent) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
            if words.next()?.starts_with('Z') {
                return None;
            }
            Some((pid, (parent, words.collect::<Vec<_>>().join(" "))))
        })
        .collect()
}

/// What `root` started, and what those started, with their command lines.
fn started_by(root: u32) -> BTreeMap<u32, String> {
    let all = processes();
    let mut found = BTreeSet::from([root]);
    loop {
        let more: Vec<u32> = all
            .iter()
            .filter(|(pid, (parent, _))| found.contains(parent) && !found.contains(*pid))
            .map(|(pid, _)| *pid)
            .collect();
        if more.is_empty() {
            break;
        }
        found.extend(more);
    }
    found.remove(&root);
    found
        .into_iter()
        .map(|pid| (pid, all[&pid].1.clone()))
        .collect()
}

/// Which of these still run after `within` at most (the same process, with the same command);
/// those are killed.
fn left_of(them: &BTreeMap<u32, String>, within: Duration) -> BTreeMap<u32, String> {
    let start = Instant::now();
    loop {
        let all = processes();
        let mut left = them.clone();
        left.retain(|pid, command| all.get(pid).is_some_and(|(_, now)| now == command));
        if left.is_empty() || start.elapsed() > within {
            // The test fails then; these are ended all the same.
            for pid in left.keys() {
                let _ = common::spawn_guard::status(
                    Command::new("kill").args(["-9", &pid.to_string()]),
                );
            }
            return left;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A program that heeds neither the end of its terminal nor SIGTERM, with one of its own
/// started beside it: only a kill of its whole group ends both.
fn stubborn() -> Command {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "trap '' HUP TERM INT; (while :; do sleep 1; done) & echo ready; while :; do sleep 1; done",
    ]);
    command
}

/// The real program at its first question.
fn at_a_question(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agent-inbox"));
    command
        .arg("setup")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .current_dir(home);
    command
}

/// Waits until the real program runs under this helper: not the helper itself, whose command
/// line names it too.
fn program_of(helper: &Running) {
    let start = Instant::now();
    while real(&started_by(helper.child.id())) == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "it did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn real(them: &BTreeMap<u32, String>) -> usize {
    let program = env!("CARGO_BIN_EXE_agent-inbox");
    them.values().filter(|c| c.starts_with(program)).count()
}

const HOLDER: &str = "AIP_TEST_HOLDS_PROGRAMS";

/// A passed test drops what it still holds: nothing of it may go on. (Before, only a failed
/// one was cleaned up after.)
#[test]
fn a_test_that_passes_leaves_no_program() {
    let home = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cli-prompt-left-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let open = Running::start_on_terminal(at_a_question(&home));
    program_of(&open);
    let hard = Running::start_on_terminal(stubborn());
    hard.wait_for(0, "ready");
    let mut theirs = started_by(open.child.id());
    theirs.extend(started_by(hard.child.id()));
    assert!(real(&theirs) == 1 && theirs.len() >= 3, "{theirs:?}");
    drop((open, hard));
    let left = left_of(&theirs, Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&home);
    assert!(left.is_empty(), "left running: {left:?}");
}

/// A test process that is killed drops nothing: its programs and helpers end by themselves,
/// within seconds. The process killed here is this test binary again, running the helper
/// below alone.
#[test]
fn a_killed_test_process_leaves_no_program() {
    let home = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("cli-prompt-killed-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "holds_programs_until_it_is_killed",
            "--nocapture",
        ])
        .env(HOLDER, &home);
    let mut holder = Running::start(command);
    holder.wait_for(0, "all started");
    let theirs = started_by(holder.child.id());
    let has = |what: &str| theirs.values().filter(|c| c.contains(what)).count();
    // Positive control: the bridges, the driver, the real program twice, the stubborn ones.
    // (The driver's text names the bridge's file as well.)
    assert_eq!(has("pty_bridge.py"), 4, "{theirs:?}");
    assert_eq!(real(&theirs), 2, "{theirs:?}");
    assert!(has("trap '' HUP TERM INT") >= 4, "{theirs:?}");
    // Killed outright: nothing in it runs again, no drop and no handler.
    holder.child.kill().unwrap();
    holder.child.wait().unwrap();
    let left = left_of(&theirs, Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&home);
    assert!(left.is_empty(), "left running: {left:?}");
}

/// Not a test of its own: the process that the test above starts and kills. In any other run
/// it has nothing to do.
#[test]
fn holds_programs_until_it_is_killed() {
    let Some(home) = std::env::var_os(HOLDER) else {
        return;
    };
    let home = Path::new(&home);
    let open = Running::start_on_terminal(at_a_question(home));
    program_of(&open);
    let hard = Running::start_on_terminal(stubborn());
    hard.wait_for(0, "ready");
    // With no terminal, the way `run` is started by a script.
    let mut alone = Ours(spawn(
        without_terminal(&stubborn())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    ));
    let mut first = [0u8; 6];
    std::io::Read::read_exact(alone.stdout.as_mut().unwrap(), &mut first).unwrap();
    // A helper given with -c, as the tests of questions use them.
    let program = "import os, pty, sys, time\npid, fd = pty.fork()\nif pid == 0:\n    os.execv(sys.argv[1], sys.argv[1:])\nos.read(fd, 1)\nprint('asked', flush=True)\ntime.sleep(600)\n";
    let mut command = Command::new("python3");
    command
        .args([
            "-I",
            "-c",
            &driver(program),
            env!("CARGO_BIN_EXE_agent-inbox"),
            "setup",
        ])
        .env("HOME", home)
        .current_dir(home);
    let asked = Running::start(command);
    asked.wait_for(0, "asked");
    println!("all started");
    std::thread::sleep(Duration::from_secs(120));
    stop(&mut alone, Duration::ZERO);
}
