//! `agent-inbox first-start`, the installer's last step (Decision 016), with the built program
//! at a real pseudo-terminal: it starts setup only for a person at this terminal who has no
//! inbox yet, never opens one that is there, and takes no answer from what was typed or pasted
//! before a question. No relay is contacted. Synthetic data only.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::{path::Path, process::Command};

use common::scratch;

/// Runs the program with argv[2:] under a pseudo-terminal, as argv[1] says: `ahead` is typed
/// before it starts, and each [wait, answer] is written once `wait` is on the screen again.
/// `to` sends descriptors elsewhere: "file", or "pty" for a terminal that is not its own.
const PTY: &str = r#"
import json, os, pty, select, signal, sys, time
case, argv = json.loads(sys.argv[1]), sys.argv[2:]
master2, other = os.openpty()
pid, fd = pty.fork()
if pid == 0:
    for n, where in case["to"].items():
        os.dup2(other if where == "pty" else os.open(where, os.O_RDWR | os.O_CREAT, 0o600), int(n))
    if case["background"]:
        child = os.fork()
        if child:
            _, status = os.waitpid(child, 0)
            os._exit(os.waitstatus_to_exitcode(status) & 255)
        os.setpgid(0, 0)
    time.sleep(0.4)  # what is typed ahead is waiting by now
    os.execv(argv[0], argv)
if case["ahead"]:
    os.write(fd, case["ahead"].encode())
seen, at, steps, code = b"", 0, list(case["steps"]), None
end, quiet = time.monotonic() + 30, None
while time.monotonic() < end:
    if select.select([fd], [], [], 0.05)[0]:
        try:
            seen += os.read(fd, 4096)
        except OSError:
            pass
    found = seen.find(steps[0][0].encode(), at) if steps else -1
    if found >= 0:
        if quiet is None:
            quiet = time.monotonic()
        elif time.monotonic() - quiet > 0.4:  # long enough for anything waiting to be taken
            at, quiet = len(seen), None
            os.write(fd, steps.pop(0)[1].encode())
    done, status = os.waitpid(pid, os.WNOHANG)
    if done:
        code = os.waitstatus_to_exitcode(status)
        break
while select.select([fd], [], [], 0.2)[0]:
    try:
        more = os.read(fd, 4096)
    except OSError:
        break
    if not more:
        break
    seen += more
if code is None:
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
print(json.dumps({"screen": seen.decode("utf-8", "replace").replace("\r\n", "\n"), "code": code}))
"#;

#[derive(Default)]
struct Case<'a> {
    ahead: &'a str,
    steps: &'a [(&'a str, &'a str)],
    to: &'a [(&'a str, &'a str)],
    background: bool,
    env: &'a [(&'a str, &'a str)],
}

impl Case<'_> {
    /// The screen and the exit code (negative: the signal that ended it).
    fn run(&self, home: &Path, args: &[&str]) -> (String, i64) {
        let case = serde_json::json!({
            "ahead": self.ahead,
            "steps": self.steps,
            "to": self.to.iter().map(|(n, w)| ((*n).to_owned(), (*w).into())).collect::<serde_json::Map<_, _>>(),
            "background": self.background,
        });
        let ran = Command::new("python3")
            .args([
                "-I",
                "-c",
                &common::process::driver(PTY),
                &case.to_string(),
                env!("CARGO_BIN_EXE_agent-inbox"),
            ])
            .args(args)
            .current_dir(home.parent().unwrap())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .envs(self.env.iter().copied())
            .output()
            .unwrap();
        let said: serde_json::Value = serde_json::from_slice(&ran.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&ran.stderr)));
        (
            said["screen"].as_str().unwrap().to_owned(),
            said["code"].as_i64().unwrap_or(i64::MIN),
        )
    }
}

fn home(name: &str) -> std::path::PathBuf {
    let home = scratch(name).join("home");
    std::fs::create_dir(&home).unwrap();
    home
}

fn program() -> String {
    std::fs::canonicalize(env!("CARGO_BIN_EXE_agent-inbox"))
        .unwrap()
        .display()
        .to_string()
}

const CTRL_C: &str = "\u{3}";
/// The end of setup's first question.
const LINK: &str = "No link: press Return.";

#[test]
fn a_person_without_an_inbox_gets_the_first_question() {
    let home = home("first-start-setup");
    let suggested = home.join("agent-inbox");
    let question = format!(
        "Where should your inbox keep its files? [{}] ",
        suggested.display()
    );
    let (screen, code) = Case {
        steps: &[(LINK, "\n"), (&question, "\n"), ("Relay address: ", CTRL_C)],
        ..Default::default()
    }
    .run(&home, &["first-start"]);
    assert!(
        screen.starts_with(&format!(
            "Installed.\nAnother day, in any window, this one line opens your inbox:\n  {}\nNow let's make your inbox.\n\nAgent Inbox: your agent asks another person's inbox,\nand they decide what is answered.\nYou have no inbox yet. Let's make one. To stop, press Control-C.\n\u{1b}[?2004hWere you sent a link? Paste it here (it is not shown).\n{LINK}\n\u{1b}[?2004l{question}\nYour relay is the service",
            program()
        )),
        "{screen}"
    );
    // Control-C: the way back is still on the screen, and nothing was made.
    assert_eq!(code, -2, "{screen}");
    assert!(!suggested.exists());
}

/// What a setup that stopped before it made any key leaves is no inbox: setup starts, and takes
/// the same folder.
#[test]
fn what_a_stopped_setup_left_is_no_inbox() {
    for what in ["empty", "claimed"] {
        let home = home(&format!("first-start-left-{what}"));
        let dir = home.join("agent-inbox");
        std::fs::create_dir(&dir).unwrap();
        if what == "claimed" {
            std::fs::create_dir(dir.join("crypto")).unwrap();
            std::fs::write(dir.join("agent.lock"), "").unwrap();
        }
        let (screen, _) = Case {
            steps: &[
                (LINK, "\n"),
                ("keep its files? [", "\n"),
                ("Relay address: ", CTRL_C),
            ],
            ..Default::default()
        }
        .run(&home, &["first-start"]);
        assert!(
            screen.contains("\nNow let's make your inbox.\n") && screen.contains("Relay address: "),
            "{what}: {screen}"
        );
    }
}

/// A second line pasted after the install line waits on the terminal while the installer works.
#[test]
fn what_was_typed_before_a_question_answers_nothing() {
    let home = home("first-start-ahead");
    let ahead = "another-folder\nhttp://127.0.0.1:1\n";
    let folder = "Where should your inbox keep its files?";
    let typed = "It was typed";
    // Setup started by hand reads the waiting lines, and says that a link is pasted.
    for (command, read) in [("first-start", false), ("setup", true)] {
        let (screen, _) = Case {
            ahead,
            steps: &[(LINK, "\n"), (folder, CTRL_C)],
            ..Default::default()
        }
        .run(&home, &[command]);
        assert_eq!(screen.contains(typed), read, "{command}: {screen}");
        assert!(!screen.contains("Your relay is"), "{command}: {screen}");
    }
    // Every question, not the first alone: of two lines pasted at one, only the first is taken.
    let bad = "not a relay\nnot a relay either\n";
    let refused = "That is not a relay address";
    for (args, times) in [("first-start", 1), ("setup", 2)] {
        let (screen, _) = Case {
            steps: &[
                (LINK, "\n"),
                (folder, "\n"),
                ("Relay address: ", bad),
                ("Relay address: ", CTRL_C),
            ],
            ..Default::default()
        }
        .run(&home, &[args]);
        assert_eq!(screen.matches(refused).count(), times, "{args}: {screen}");
    }
}

#[test]
fn an_inbox_or_anything_else_that_is_there_is_not_opened() {
    let expected = format!(
        "Installed. Nothing was started.\nTo open your inbox, paste this line:\n  {}\n",
        program()
    );
    for what in ["finished", "unfinished", "keys", "file", "link"] {
        let home = home(&format!("first-start-{what}"));
        let dir = home.join("agent-inbox");
        match what {
            "file" => std::fs::write(&dir, "x").unwrap(),
            "link" => std::os::unix::fs::symlink("/nonexistent-synthetic", &dir).unwrap(),
            _ => std::fs::create_dir(&dir).unwrap(),
        }
        if what == "finished" {
            std::fs::write(dir.join("config.json"), "{}").unwrap();
        } else if what == "unfinished" {
            std::fs::write(dir.join("agent.lock"), "").unwrap();
            std::fs::write(dir.join("markers.json"), "{}").unwrap();
        } else if what == "keys" {
            std::fs::create_dir(dir.join("crypto")).unwrap();
            std::fs::write(dir.join("crypto/keys"), "x").unwrap();
        }
        let (screen, code) = Case::default().run(&home, &["first-start"]);
        assert_eq!((screen.as_str(), code), (expected.as_str(), 0), "{what}");
    }
}

#[test]
fn without_a_person_at_the_terminal_nothing_starts() {
    let expected = format!(
        "Installed. Nothing was started.\nTo open your inbox, run this line in a terminal:\n  {}\n",
        program()
    );
    let home = home("first-start-unattended");
    let file = home.parent().unwrap().join("elsewhere");
    let file = file.to_str().unwrap();
    // One of the three elsewhere: a file, or a terminal that is not this window's.
    for n in ["0", "1", "2"] {
        for (kind, place) in [("file", file), ("pty", "pty")] {
            let _ = std::fs::remove_file(file);
            let (screen, code) = Case {
                to: &[(n, place)],
                ..Default::default()
            }
            .run(&home, &["first-start"]);
            assert_eq!(code, 0, "{n} {kind}: {screen}");
            if n == "1" {
                assert_eq!(screen, "", "{kind}");
                if kind == "file" {
                    assert_eq!(std::fs::read_to_string(file).unwrap(), expected);
                }
            } else {
                assert_eq!(screen, expected, "{n} {kind}");
            }
        }
    }
    let (screen, code) = Case {
        background: true,
        ..Default::default()
    }
    .run(&home, &["first-start"]);
    assert_eq!(
        (screen.as_str(), code),
        (expected.as_str(), 0),
        "background"
    );
    for secret in [
        "AGENT_INBOX_STORE_PASSPHRASE",
        "AGENT_INBOX_ACCOUNT_PASSWORD",
        "AGENT_INBOX_REGISTRATION_TOKEN",
    ] {
        for value in ["synthetic", ""] {
            let (screen, code) = Case {
                env: &[(secret, value)],
                ..Default::default()
            }
            .run(&home, &["first-start"]);
            assert_eq!((screen.as_str(), code), (expected.as_str(), 0), "{secret}");
        }
    }
    // No terminal at all: a script, CI.
    let ran = Command::new("python3")
        .args([
            "-I",
            "-c",
            "import os,sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])",
        ])
        .args([env!("CARGO_BIN_EXE_agent-inbox"), "first-start"])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(ran.status.success());
    assert_eq!(String::from_utf8_lossy(&ran.stdout), expected);
    assert!(!home.join("agent-inbox").exists());
}

/// A new Terminal window on a Mac is 80 characters wide.
#[test]
fn its_lines_fit_a_new_window() {
    use agent_inbox::cli::{first_start_lines, FirstStart};
    for start in [
        FirstStart::Setup,
        FirstStart::AlreadyThere,
        FirstStart::Unattended,
    ] {
        let lines = first_start_lines(start, "/Users/sam/aip/agent-inbox");
        assert!(lines.lines().all(|l| l.chars().count() <= 80), "{lines}");
        // The short name works in no other window, and here not before the inbox closes.
        assert!(!lines.contains(" agent-inbox"), "{lines}");
    }
}

#[test]
fn it_takes_no_arguments() {
    let home = home("first-start-arguments");
    let (screen, code) = Case::default().run(&home, &["first-start", "--dir", "x"]);
    assert_eq!(
        (screen.as_str(), code),
        ("agent-inbox: first-start takes nothing\n", 1)
    );
}
