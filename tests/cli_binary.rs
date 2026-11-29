//! The pilot path through the built `agent-inbox` program, as separate processes, the
//! way an owner runs it: the relay started with `scripts/dev-relay.sh`, each owner's
//! commands run as their own process, `run` driven through its standard input. Nothing
//! here calls the program's functions in-process.
//!
//! The program is the one cargo builds for this test, or, when `AGENT_INBOX_BIN` names
//! one, that file: the acceptance run sets it to the release build, the program as
//! shipped. Secrets reach the program the way a secret manager would give them, in its
//! environment (asking on the terminal is tested in `cli_prompt.rs`). Synthetic accounts
//! and content only; the relay listens on 127.0.0.1.

mod common;

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::{example, scratch};

const WAIT: Duration = Duration::from_secs(120);
const BILLING: &str = "Invoice 7 for the seed order is 120 euros.";
const EDITED: &str = "Invoice 7 for the seed order is 120 euros, payable on delivery.";
const DEADLINE: &str = "Seed order is due on 2030-03-01.";
const ACTIVITY: &str = "The owner worked on the seed order on Tuesday evening.";

fn program() -> PathBuf {
    match std::env::var_os("AGENT_INBOX_BIN") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env!("CARGO_BIN_EXE_agent-inbox")),
    }
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A running process whose standard output and error are collected, line by line.
struct Running {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Running {
    fn start(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        for stream in [
            Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>,
            Box::new(child.stderr.take().unwrap()),
        ] {
            let lines = lines.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    lines.lock().unwrap().push(line);
                }
            });
        }
        let stdin = child.stdin.take();
        Self {
            child,
            stdin,
            lines,
        }
    }

    fn type_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    fn text(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }

    fn count(&self) -> usize {
        self.lines.lock().unwrap().len()
    }

    /// Waits until a line from `from` on contains `needle`; returns that line and the
    /// position after it.
    fn wait_for(&self, from: usize, needle: &str) -> (String, usize) {
        let start = Instant::now();
        loop {
            {
                let lines = self.lines.lock().unwrap();
                if let Some((i, line)) = lines
                    .iter()
                    .enumerate()
                    .skip(from)
                    .find(|(_, l)| l.contains(needle))
                {
                    return (line.clone(), i + 1);
                }
            }
            assert!(
                start.elapsed() < WAIT,
                "no line with {needle:?} after {:?} of waiting; the output is:\n{}",
                start.elapsed(),
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Waits for a process to end, with a bound: a hang fails the test instead of the job.
fn wait_exit(child: &mut Child, what: &str) -> std::process::ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > WAIT {
            let _ = child.kill();
            panic!("{what} did not end after {:?}", start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The relay as the quickstart starts it, stopped (by its own Ctrl-C handling) when the
/// test ends.
struct DevRelay {
    script: Running,
    url: String,
}

impl DevRelay {
    fn start(data: &Path) -> Self {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut command = Command::new(repo().join("scripts/dev-relay.sh"));
        command
            .args(["--port", &port.to_string(), "--data"])
            .arg(data)
            .current_dir(repo());
        let script = Running::start(command);
        let (line, _) = script.wait_for(0, "local relay ready: ");
        let url = format!("http://127.0.0.1:{port}");
        assert!(line.contains(&url), "{line}");
        Self { script, url }
    }

    /// Stops it the way the script's Ctrl-C does, and checks that it ended cleanly.
    fn stop(mut self) {
        let pid = self.script.child.id().to_string();
        assert!(Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success());
        let status = wait_exit(&mut self.script.child, "the relay script");
        assert!(status.success(), "the relay script ended with {status}");
        self.script.wait_for(0, "local relay stopped");
    }
}

impl Drop for DevRelay {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-TERM", &self.script.child.id().to_string()])
            .status();
        let _ = self.script.child.wait();
    }
}

/// One owner: a directory and two synthetic secrets, given through the environment.
struct Owner {
    dir: PathBuf,
    passphrase: String,
    password: String,
}

impl Owner {
    fn new(root: &Path, name: &str) -> Self {
        Self {
            dir: root.join(name),
            passphrase: format!(
                "synthetic store passphrase of {name} {}",
                std::process::id()
            ),
            password: format!("synthetic-relay-password-{name}-{}", std::process::id()),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(program());
        command
            .arg("--dir")
            .arg(&self.dir)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("AGENT_INBOX_STORE_PASSPHRASE", &self.passphrase)
            .env("AGENT_INBOX_ACCOUNT_PASSWORD", &self.password);
        command
    }

    /// A one-shot command; `input` is its standard input. Returns stdout and stderr.
    fn once(&self, args: &[&str], input: &str) -> (String, String) {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        // The output is read while the command runs, so that a full pipe cannot block
        // it; its end is waited for with a bound.
        let read = |stream: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut text = String::new();
                BufReader::new(stream).read_to_string(&mut text).unwrap();
                text
            })
        };
        let out = read(Box::new(child.stdout.take().unwrap()));
        let err = read(Box::new(child.stderr.take().unwrap()));
        let status = wait_exit(&mut child, &format!("agent-inbox {args:?}"));
        let (out, err) = (out.join().unwrap(), err.join().unwrap());
        assert!(status.success(), "agent-inbox {args:?} failed: {err}");
        (out, err)
    }

    fn run(&self) -> Running {
        Running::start(self.command(&["run"]))
    }

    fn secrets(&self) -> [&str; 2] {
        [&self.passphrase, &self.password]
    }
}

/// Bob's rules and facts, written as an owner writes them: the example rules for the
/// pairing, and three synthetic facts.
fn bob_records(dir: &Path, pairing: &str) {
    let mut rules: Vec<serde_json::Value> = serde_json::from_value(example("rules")).unwrap();
    for rule in &mut rules {
        rule["peer"] = serde_json::json!(pairing);
    }
    std::fs::write(dir.join("rules.json"), serde_json::to_vec(&rules).unwrap()).unwrap();
    let facts = serde_json::json!([
        example("fact"),
        {
            "id": "fact-billing", "project": "example-garden-app", "answers": ["billing.question"],
            "statement": BILLING,
            "provenance": { "source": "note:example-003", "recordedAt": "2026-11-01T12:00:00Z" },
            "synonyms": ["invoice"], "reviewed": true
        },
        {
            "id": "fact-activity", "project": "example-garden-app", "answers": ["activity.query"],
            "statement": ACTIVITY,
            "provenance": { "source": "note:example-002", "recordedAt": "2026-11-01T20:00:00Z" },
            "synonyms": ["seed order"], "reviewed": true
        }
    ]);
    std::fs::write(dir.join("facts.json"), serde_json::to_vec(&facts).unwrap()).unwrap();
}

/// The request ID in an "Asked as ..." line.
fn request_id(line: &str) -> String {
    line.trim()
        .trim_start_matches("Asked as ")
        .trim_end_matches('.')
        .to_owned()
}

/// The revision number in a `show` header line ("... Revision 3.").
fn revision(line: &str) -> String {
    line.rsplit("Revision ")
        .next()
        .unwrap()
        .trim_end_matches('.')
        .to_owned()
}

#[test]
fn the_built_program_pairs_asks_holds_and_releases_only_what_was_approved() {
    assert!(program().is_file(), "no program at {}", program().display());
    let root = scratch("cli-binary");
    let relay = DevRelay::start(&root.join("relay"));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));

    // Set-up, one process per command.
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        let (out, _) = owner.once(&["init", "--relay", &relay.url, "--user", name], "");
        assert!(
            out.contains(&format!("Created the agent of @{name}:relay.test.")),
            "{out}"
        );
    }
    let (invite, _) = alice.once(&["pair", "invite"], "");
    let (acceptance, accepted) = bob.once(&["pair", "accept"], &invite);
    assert!(accepted.contains("Paired as pairing-0001."), "{accepted}");
    let (confirmed, _) = alice.once(&["pair", "confirm"], &acceptance);
    assert!(confirmed.contains("Paired as pairing-0001."), "{confirmed}");
    bob_records(&bob.dir, "pairing-0001");

    let mut b = bob.run();
    b.wait_for(0, "3 rule(s), 3 fact(s) loaded, 0 fact record(s) rejected.");
    let mut a = alice.run();
    let mut at = a.wait_for(0, "agent-inbox is running.").1;

    // 1. An authorised question: answered automatically, with its source.
    a.type_line("ask pairing-0001 fact.lookup example-garden-app");
    a.wait_for(at, "Your question (one line):");
    a.type_line("When is the seed order due?");
    let (asked, next) = a.wait_for(at, "Asked as ");
    let first = request_id(&asked);
    at = a
        .wait_for(next, &format!("Reply to {first} from pairing-0001: answer"))
        .1;
    let (statement, next) = a.wait_for(at, "1. ");
    assert_eq!(statement.trim(), format!("1. {DEADLINE}"));
    a.wait_for(next, "source note:example-001, project example-garden-app");

    // 2. A billing question: held for Bob, with nothing sent and only the fixed alert.
    let mut bt = b.count();
    a.type_line("ask pairing-0001 billing.question example-garden-app");
    a.wait_for(at, "Your question (one line):");
    a.type_line("What is the invoice amount for the seed order?");
    let (asked, next) = a.wait_for(at, "Asked as ");
    let billing = request_id(&asked);
    at = next;
    bt = b
        .wait_for(bt, "* A reply is waiting for your review. Type: held")
        .1;
    b.type_line("held");
    bt = b
        .wait_for(
            bt,
            &format!("1. request {billing} from pairing-0001: billing.question"),
        )
        .1;
    b.type_line("show 1");
    let (header, next) = b.wait_for(bt, "Revision ");
    let shown = revision(&header);
    bt = b.wait_for(next, &format!("1. {BILLING}")).1;

    // The edit invalidates what was shown and approved before it.
    b.type_line("edit 1 1");
    b.wait_for(bt, "New text of the statement (one line):");
    b.type_line(EDITED);
    let (changed, next) = b.wait_for(bt, "Changed. This is now revision ");
    let edited = changed
        .trim_start_matches("Changed. This is now revision ")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    assert_ne!(edited, shown);
    bt = next;
    b.type_line(&format!("approve 1 {shown}"));
    bt = b.wait_for(bt, "Show it first: show 1.").1;
    // A revision made by the edit and not shown yet cannot be approved either.
    b.type_line(&format!("approve 1 {edited}"));
    bt = b.wait_for(bt, "Show it first: show 1.").1;
    // Then shown and approved: exactly the edited reply is sent.
    b.type_line("show 1");
    let (header, next) = b.wait_for(bt, "Revision ");
    assert_eq!(revision(&header), edited);
    bt = b.wait_for(next, &format!("1. {EDITED}")).1;
    b.type_line(&format!("approve 1 {edited}"));
    bt = b
        .wait_for(
            bt,
            &format!("Reply to request {billing} from pairing-0001: sent."),
        )
        .1;
    at = a
        .wait_for(at, &format!("Reply to {billing} from pairing-0001: answer"))
        .1;
    let (statement, next) = a.wait_for(at, "1. ");
    assert_eq!(statement.trim(), format!("1. {EDITED}"));
    at = next;

    // 3. A denied activity query: the uniform refusal, and the activity fact never
    // appears.
    a.type_line("ask pairing-0001 activity.query example-garden-app 30");
    a.wait_for(at, "Your question (one line):");
    a.type_line("What did the owner work on for the seed order?");
    let (asked, next) = a.wait_for(at, "Asked as ");
    let denied = request_id(&asked);
    at = a
        .wait_for(
            next,
            &format!("Reply to {denied} from pairing-0001: refused"),
        )
        .1;
    // Bob's screen says so, with identifiers only.
    bt = b
        .wait_for(
            bt,
            &format!("* Reply to request {denied} from pairing-0001: activity.query / example-garden-app, refused by your rules or as invalid"),
        )
        .1;

    // 4. Bob refuses a held reply: Alice gets the same uniform refusal.
    a.type_line("ask pairing-0001 billing.question example-garden-app");
    a.wait_for(at, "Your question (one line):");
    a.type_line("Is invoice 7 paid?");
    let (asked, next) = a.wait_for(at, "Asked as ");
    let refused = request_id(&asked);
    at = next;
    bt = b
        .wait_for(bt, "* A reply is waiting for your review. Type: held")
        .1;
    // `n` refers to the latest `held` listing, so the owner lists first.
    b.type_line("held");
    bt = b
        .wait_for(bt, &format!("1. request {refused} from pairing-0001"))
        .1;
    b.type_line("show 1");
    let (header, next) = b.wait_for(bt, "Revision ");
    bt = next;
    b.type_line(&format!("refuse 1 {}", revision(&header)));
    b.wait_for(
        bt,
        &format!("Reply to request {refused} from pairing-0001: refused (the peer gets the uniform refusal)."),
    );
    at = a
        .wait_for(
            at,
            &format!("Reply to {refused} from pairing-0001: refused"),
        )
        .1;

    // 5. Revocation: at once, and a question on the revoked pairing is not sent.
    a.type_line("revoke pairing-0001");
    a.type_line("peers");
    at = a.wait_for(at, "pairing-0001: @bob:relay.test (revoked)").1;
    a.type_line("ask pairing-0001 fact.lookup example-garden-app");
    a.wait_for(at, "Your question (one line):");
    a.type_line("When is the seed order due?");
    a.wait_for(at, "Not done: that pairing is not active");

    // Both stop cleanly.
    for (owner, mut running) in [("alice", a), ("bob", b)] {
        running.type_line("quit");
        drop(running.stdin.take());
        let status = wait_exit(&mut running.child, &format!("{owner}'s run"));
        assert!(status.success(), "{owner}'s run ended with {status}");
        let text = running.text();
        assert!(
            !text.contains(ACTIVITY),
            "{owner} was shown the activity fact"
        );
        for secret in alice.secrets().into_iter().chain(bob.secrets()) {
            assert!(!text.contains(secret), "{owner}'s output contains a secret");
        }
    }
    relay.stop();
}
