//! Decision 007 with the built program: `rule add`, `fact add` and `template add` at a real pseudo-terminal
//! on a paired inbox, the listings, `run` loading what was written, and the refusals
//! (no terminal, `--json`, `--non-interactive`, `run` holding the inbox). Synthetic data
//! only.

mod common;

use std::{
    io::{BufReader, Read, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};

use common::{
    process::{driver, wait_exit, DevRelay, Running},
    scratch,
};

#[path = "support/owners.rs"]
#[allow(dead_code)]
mod owners;
use owners::*;

/// Runs `args` under a pseudo-terminal, answering each prompt in `pairs` (prompt text,
/// answer) once it appears, in order. Returns the screen and the exit status.
const PTY: &str = r#"
import os, pty, select, sys, time
program = sys.argv[1]
split = sys.argv.index("--")
args, pairs = sys.argv[2:split], sys.argv[split + 1:]
steps = [(pairs[i].encode(), pairs[i + 1].encode()) for i in range(0, len(pairs), 2)]
out = os.environ.get("PTY_STDOUT")
pid, fd = pty.fork()
if pid == 0:
    if out:
        # Standard output redirected to a file; the terminal stays the controlling one.
        f = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        os.dup2(f, 1)
    os.execv(program, [program] + args)
seen = b""
answered = 0
status = None
end = time.monotonic() + 60
while time.monotonic() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            chunk = b""
        if chunk:
            seen += chunk
    if answered < len(steps) and seen.count(steps[answered][0]) > [s[0] for s in steps[:answered]].count(steps[answered][0]):
        time.sleep(0.05)
        answer = steps[answered][1]
        if answer == b"MODIFY+y":
            # The file changes while the question is open, then the owner says yes.
            with open(os.environ["PTY_MODIFY"], "ab") as f:
                f.write(b" ")
            answer = b"y"
        os.write(fd, answer + b"\n")
        answered += 1
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
while True:
    r, _, _ = select.select([fd], [], [], 0.3)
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
    os.kill(pid, 9)
    os.waitpid(pid, 0)
    code = -1
else:
    code = os.waitstatus_to_exitcode(status)
sys.stdout.write(seen.decode("utf-8", "replace"))
sys.stdout.write("\nEXIT %d\n" % code)
"#;

fn at_terminal(dir: &Path, args: &[&str], pairs: &[&str]) -> String {
    at_terminal_to(dir, args, pairs, None)
}

/// [`at_terminal`], with standard output redirected to `out` when given.
fn at_terminal_to(dir: &Path, args: &[&str], pairs: &[&str], out: Option<&Path>) -> String {
    at_terminal_with(dir, args, pairs, out, None)
}

/// [`at_terminal_to`]; an answer `MODIFY+y` first appends a byte to `modify`, then says y.
fn at_terminal_with(
    dir: &Path,
    args: &[&str],
    pairs: &[&str],
    out: Option<&Path>,
    modify: Option<&Path>,
) -> String {
    let mut argv = vec![
        "-I".to_owned(),
        "-c".to_owned(),
        driver(PTY),
        program().to_string_lossy().into_owned(),
        "--dir".to_owned(),
        dir.to_string_lossy().into_owned(),
    ];
    argv.extend(args.iter().map(|a| (*a).to_owned()));
    argv.push("--".to_owned());
    argv.extend(pairs.iter().map(|p| (*p).to_owned()));
    let mut command = Command::new("python3");
    command
        .args(&argv)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    if let Some(out) = out {
        command.env("PTY_STDOUT", out);
    }
    if let Some(modify) = modify {
        command.env("PTY_MODIFY", modify);
    }
    let ran = command.output().unwrap();
    String::from_utf8_lossy(&ran.stdout).into_owned()
}

/// The program in a new session, so it has no controlling terminal; standard input is
/// a pipe carrying answers that must never be read. Returns its exit code and stderr.
fn without_terminal(owner: &Owner, args: &[&str]) -> (i32, String) {
    let mut command = owner.command(args);
    // SAFETY: setsid is async-signal-safe; nothing else runs between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(b"1\n1\nexample-garden-app\n2\ny\ny\ny\n");
    let mut err = String::new();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let status = wait_exit(&mut child, &format!("agent-inbox {args:?}"));
    stderr.read_to_string(&mut err).unwrap();
    (status.code().unwrap_or(-1), err)
}

fn file(dir: &Path, name: &str) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join(name)).unwrap()).unwrap()
}

#[test]
fn rules_and_facts_are_written_by_answering_and_run_loads_them() {
    // Short names: run --agent's socket path (in bob's folder) has at most 107 bytes,
    // and CI checkouts are deep.
    let root = scratch("gd");
    let relay = DevRelay::start(&format!("t-{}-guided", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "a"), Owner::new(&root, "b"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);

    // Without a controlling terminal, nothing is asked, read or written, whatever
    // standard input holds; --json and --non-interactive are refused.
    let rules_before = std::fs::read(bob.dir.join("rules.json")).unwrap();
    for args in [
        &["rule", "add"][..],
        &["fact", "add"],
        &["rule", "remove", "1"],
        &["fact", "remove", "1"],
        &["template", "add"],
        &["template", "remove", "1"],
    ] {
        let (code, err) = without_terminal(&bob, args);
        assert_ne!(code, 0, "{args:?}");
        assert!(
            err.contains("asks its questions at your terminal"),
            "{args:?}: {err}"
        );
    }
    for args in [&["rules"][..], &["facts"]] {
        let (code, err) = without_terminal(&bob, args);
        assert_ne!(code, 0, "{args:?}");
        assert!(
            err.contains("prints only to your terminal"),
            "{args:?}: {err}"
        );
    }
    for args in [
        &["--json", "rule", "add"][..],
        &["--non-interactive", "fact", "add"],
        &["--json", "facts"],
    ] {
        let (code, err) = without_terminal(&bob, args);
        assert_ne!(code, 0, "{args:?}");
        assert!(err.contains("are not available for"), "{args:?}: {err}");
    }
    assert_eq!(
        std::fs::read(bob.dir.join("rules.json")).unwrap(),
        rules_before
    );

    // A rule for Alice, needs-approval (the default), at the terminal.
    let screen = at_terminal(
        &bob.dir,
        &["rule", "add"],
        &[
            "Number: ",
            "1",
            "Number: ",
            "1",
            "Which project?",
            "example-garden-app",
            "Number [1]: ",
            "",
            "Write this rule?",
            "y",
        ],
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(
        screen.contains("@alice:relay.test (pairing pairing-0001, active)"),
        "{screen}"
    );
    assert!(screen.contains("Rule 1 written."), "{screen}");
    assert!(
        screen.contains("The previous rules.json is kept as rules.json.bak."),
        "{screen}"
    );
    assert_eq!(
        file(&bob.dir, "rules.json"),
        serde_json::json!([{"peer": "pairing-0001", "requestType": "fact.lookup",
            "project": "example-garden-app", "decision": "needs-approval",
            "requireReviewed": false}])
    );
    assert_eq!(
        std::fs::read(bob.dir.join("rules.json.bak")).unwrap(),
        rules_before
    );

    // A fact, checked against its source.
    let screen = at_terminal(
        &bob.dir,
        &["fact", "add"],
        &[
            "Which project?",
            "1",
            "The fact, in one line",
            "The synthetic seed order is due on 2026-04-01.",
            "Numbers, separated by commas",
            "1",
            "Source label:",
            "synthetic-order-book",
            "Date (YYYY-MM-DD)",
            "2026-03-01",
            "checked this statement",
            "y",
            "Other wordings",
            "",
            "Write this fact?",
            "y",
        ],
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(
        screen.contains("rule 1: @alice:relay.test (pairing pairing-0001) may ask fact.lookup"),
        "{screen}"
    );
    assert!(screen.contains("Fact 1 written."), "{screen}");
    let facts = file(&bob.dir, "facts.json");
    assert_eq!(facts[0]["id"], "fact-1");
    assert_eq!(facts[0]["reviewed"], true);
    assert_eq!(facts[0]["provenance"]["recordedAt"], "2026-03-01T00:00:00Z");

    // The listings, at the terminal: numbered, a fact's text never shown. Redirected,
    // they print nothing.
    let rules = at_terminal(&bob.dir, &["rules"], &[]);
    assert!(rules.contains("EXIT 0"), "{rules}");
    assert!(rules.contains("rules.json: 1 rule"), "{rules}");
    assert!(rules.contains("1. @alice:relay.test (pairing pairing-0001) may ask fact.lookup about project \"example-garden-app\": needs-approval"), "{rules}");
    let listed = at_terminal(&bob.dir, &["facts"], &[]);
    assert!(listed.contains("fact 1: project \"example-garden-app\", answers fact.lookup, source \"synthetic-order-book\""), "{listed}");
    assert!(!listed.contains("seed order is due"), "{listed}");
    let redirected = root.join("listing.txt");
    for args in [&["rules"][..], &["facts"]] {
        let screen = at_terminal_to(&bob.dir, args, &[], Some(&redirected));
        assert!(
            screen.contains("prints only to your terminal"),
            "{args:?}: {screen}"
        );
        assert!(!screen.contains("EXIT 0"), "{args:?}: {screen}");
        assert_eq!(std::fs::read(&redirected).unwrap(), b"", "{args:?}");
    }

    // run loads exactly what was written; while it runs, the commands refuse.
    // A template for Bob's agent, at the terminal.
    let screen = at_terminal(
        &bob.dir,
        &["template", "add"],
        &[
            "Its ID",
            "order-due",
            "Number: ",
            "1",
            "Which project?",
            "1",
            "Question: ",
            "When is order {order_ref} due?",
            "Number: ",
            "4",
            "longest length",
            "12",
            "stay valid",
            "",
            "Write this template?",
            "y",
        ],
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(
        screen.contains("The peer reads, for example: When is order REF-0042 due?"),
        "{screen}"
    );
    let listed = at_terminal(&bob.dir, &["templates"], &[]);
    assert!(
        listed.contains("template 1: order-due, fact.lookup about project \"example-garden-app\": When is order <order_ref> due?"),
        "{listed}"
    );

    let mut b = Running::start_on_terminal(bob.command(&["run", "--agent"]));
    b.wait_for(0, "(1 template(s), 0 template record(s) rejected)");
    b.wait_for(0, "Your inbox is open in this window. It holds 1 fact.");
    for args in [
        &["rule", "add"][..],
        &["rules"],
        &["facts"],
        &["template", "add"],
        &["templates"],
    ] {
        let files = ["rules.json", "facts.json", "templates.json"]
            .map(|f| std::fs::read(bob.dir.join(f)).unwrap());
        let screen = at_terminal(&bob.dir, args, &[]);
        // With run --agent, its socket in the inbox is told apart from other contents
        // (#189): the person hears that run is using the inbox, never about the socket;
        // nothing is asked or written.
        assert!(
            screen.contains("run is using this inbox"),
            "{args:?}: {screen}"
        );
        assert!(!screen.contains("inbox.sock"), "{args:?}: {screen}");
        assert!(!screen.contains("EXIT 0"), "{args:?}: {screen}");
        assert_eq!(
            ["rules.json", "facts.json", "templates.json"]
                .map(|f| std::fs::read(bob.dir.join(f)).unwrap()),
            files,
            "{args:?}"
        );
    }
    b.type_line("quit");
    b.wait_for(0, "agent-inbox stopped.");

    // template remove at the terminal: the entry's scope shown; a change to the file
    // while the question is open writes nothing; then a remove that goes through.
    let templates = bob.dir.join("templates.json");
    let screen = at_terminal_with(
        &bob.dir,
        &["template", "remove", "1"],
        &["Remove entry 1?", "MODIFY+y"],
        None,
        Some(&templates),
    );
    assert!(screen.contains("Template 1: order-due, fact.lookup about project \"example-garden-app\", valid 60 minutes."), "{screen}");
    assert!(
        screen.contains("changed while you were answering"),
        "{screen}"
    );
    let changed = std::fs::read(&templates).unwrap();
    assert_eq!(changed.last(), Some(&b' '), "the test's change is kept");
    let screen = at_terminal(
        &bob.dir,
        &["template", "remove", "1"],
        &["Remove entry 1?", "y"],
    );
    assert!(screen.contains("Entry 1 removed."), "{screen}");
    assert_eq!(file(&bob.dir, "templates.json"), serde_json::json!([]));
    assert_eq!(
        std::fs::read(bob.dir.join("templates.json.bak")).unwrap(),
        changed
    );
}
