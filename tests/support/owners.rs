//! What the tests of the built program share (tests/cli_binary.rs, tests/soak.rs): the
//! program under test, an owner with synthetic secrets, Bob's records, waiting for an
//! active pairing, and an MCP client of the bridge. Included with `#[path]` by each.

use std::{
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::common::{
    example,
    process::{wait_exit, Ours, Running},
};

pub(crate) const BILLING: &str = "Invoice 7 for the seed order is 120 euros.";
pub(crate) const DEADLINE: &str = "Seed order is due on 2030-03-01.";
pub(crate) const ACTIVITY: &str = "The owner worked on the seed order on Tuesday evening.";

pub(crate) fn program() -> PathBuf {
    match std::env::var_os("AGENT_INBOX_BIN") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env!("CARGO_BIN_EXE_agent-inbox")),
    }
}

/// One owner: a directory and two synthetic secrets, given through the environment.
pub(crate) struct Owner {
    pub(crate) dir: PathBuf,
    passphrase: String,
    password: String,
}

impl Owner {
    pub(crate) fn new(root: &Path, name: &str) -> Self {
        Self {
            dir: root.join(name),
            passphrase: format!(
                "synthetic store passphrase of {name} {}",
                std::process::id()
            ),
            password: format!("synthetic-relay-password-{name}-{}", std::process::id()),
        }
    }

    pub(crate) fn command(&self, args: &[&str]) -> Command {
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
    pub(crate) fn once(&self, args: &[&str], input: &str) -> (String, String) {
        self.once_as(self.command(args), args, input)
    }

    /// [`Owner::once`], with the command prepared by the caller.
    pub(crate) fn once_as(
        &self,
        mut command: Command,
        args: &[&str],
        input: &str,
    ) -> (String, String) {
        let mut child = Ours(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        // A command may end, or stop reading, before it has read all of this: the write
        // then fails with a broken pipe, which is not a failure of the test. Any other
        // write error is.
        let written = child.stdin.take().unwrap().write_all(input.as_bytes());
        if let Err(e) = written {
            assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
        }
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

    /// `run` on a pseudo-terminal: its commands, approvals included, are read from its
    /// controlling terminal only (#71), so they are typed there.
    pub(crate) fn run(&self) -> Running {
        Running::start_on_terminal(self.command(&["run"]))
    }

    pub(crate) fn secrets(&self) -> [&str; 2] {
        [&self.passphrase, &self.password]
    }
}

/// Bob's rules and facts, written as an owner writes them: the example rules for the
/// pairing, and three synthetic facts.
pub(crate) fn bob_records(dir: &Path, pairing: &str) {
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

/// The last pairing code in `text`: five groups of five digits.
pub(crate) fn printed_code(text: &str) -> String {
    text.lines()
        .rev()
        .find_map(|line| {
            let line = line.trim();
            let groups: Vec<&str> = line.rsplit(' ').take(5).collect();
            (groups.len() == 5
                && groups
                    .iter()
                    .all(|g| g.len() == 5 && g.bytes().all(|b| b.is_ascii_digit())))
            .then(|| line[line.len() - 29..].to_owned())
        })
        .unwrap_or_else(|| panic!("no pairing code in: {text}"))
}

/// Pairs `inviter` with `invitee` through the program, as a script does: each received
/// invite or acceptance is checked with `--code`, the code its sender printed. Returns
/// what `pair accept` and `pair confirm` printed on their standard error and output.
pub(crate) fn pair_by_code(inviter: &Owner, invitee: &Owner) -> (String, String) {
    let (invite, invited) = inviter.once(&["pair", "invite"], "");
    let code = printed_code(&invited);
    let (acceptance, accepted) = invitee.once(
        &["--non-interactive", "pair", "accept", "--code", &code],
        &invite,
    );
    let code = printed_code(&accepted);
    let (confirmed, _) = inviter.once(
        &["--non-interactive", "pair", "confirm", "--code", &code],
        &acceptance,
    );
    (accepted, confirmed)
}

/// Waits until the inviter's pairing is active, from `at` on, and returns the index after
/// the line that shows it. After `pair confirm` the inviter's pairing awaits the peer's
/// room; it becomes active once the inviter's `run` has joined that room, on a sync after
/// it started. Until then a question or a grant on it is not sent (`commit` needs an
/// active pairing). So `peers` is asked until the pairing shows as active: the event, not
/// the start alone, which slow runners showed is a race. `terminal` is whether `run`
/// takes owner words on its terminal (`start_separate`) or on standard input.
pub(crate) fn until_active(r: &mut Running, at: usize, terminal: bool) -> usize {
    let start = std::time::Instant::now();
    loop {
        if terminal {
            r.type_terminal("peers");
        } else {
            r.type_line("peers");
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        if let Some(next) = r.seen(at, |l| l.contains("pairing-0001") && l.contains("(active)")) {
            return next;
        }
        assert!(
            start.elapsed() < crate::common::process::WAIT,
            "pairing-0001 never became active; the output is:\n{}",
            r.text()
        );
    }
}

/// The bridge as an MCP client sees it: one JSON-RPC message per line.
pub(crate) struct Mcp {
    pub(crate) process: Running,
    seen: usize,
    next: u32,
}

impl Mcp {
    /// The bridge, started as an agent harness starts it: no `--dir`, no secret, and an
    /// environment with nothing but `PATH`.
    pub(crate) fn start(socket: &Path, owner_uid: u32) -> Self {
        let mut command = Command::new(program());
        command
            .arg("bridge")
            .arg("--socket")
            .arg(socket)
            .arg("--owner-uid")
            .arg(owner_uid.to_string())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default());
        Mcp {
            process: Running::start(command),
            seen: 0,
            next: 0,
        }
    }

    pub(crate) fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next += 1;
        let id = format!("c{}", self.next);
        let message =
            serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.process.type_line(&message.to_string());
        let (line, next) = self
            .process
            .wait_for(self.seen, &format!("\"id\":\"{id}\""));
        self.seen = next;
        serde_json::from_str(&line).unwrap()
    }

    pub(crate) fn notify(&mut self, method: &str) {
        let message = serde_json::json!({ "jsonrpc": "2.0", "method": method });
        self.process.type_line(&message.to_string());
    }

    /// A modern tools/call (2026-07-28: version and capabilities on every request).
    pub(crate) fn tool(&mut self, name: &str, arguments: serde_json::Value) -> serde_json::Value {
        let reply = self.request(
            "tools/call",
            serde_json::json!({ "name": name, "arguments": arguments, "_meta": modern() }),
        );
        reply["result"]["structuredContent"].clone()
    }

    pub(crate) fn children(&self) -> String {
        let pid = self.process.child.id();
        std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default()
    }
}

pub(crate) fn modern() -> serde_json::Value {
    serde_json::json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "synthetic-test-client", "version": "0" }
    })
}

pub(crate) fn my_uid() -> u32 {
    std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap())
}
