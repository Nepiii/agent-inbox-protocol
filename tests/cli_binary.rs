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
    io::BufReader,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc,
    },
};

use common::{
    example,
    process::{spawn, wait_exit, without_terminal, DevRelay, Ours, Running},
    scratch,
};

#[path = "support/owners.rs"]
mod owners;
use owners::*;

const EDITED: &str = "Invoice 7 for the seed order is 120 euros, payable on delivery.";
/// The asker's line once a question to `who` is committed (the ID is not shown there).
fn asked(who: &str) -> String {
    format!("Asked {who}. No answer yet: {who} may need to approve it")
}

/// The answerer's notice that a reply waits for a decision.
const WAITING: &str = "* A reply is waiting for you. Type:  review";

/// The request ID in a `held` listing line ("1. request req-... from ...").
fn held_request_id(line: &str) -> String {
    let id = line
        .split_whitespace()
        .skip_while(|word| *word != "request")
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    assert!(id.starts_with("req-"), "no request ID in {line:?}");
    id
}

/// Waits from `from` for `who`'s answer to `question` on the asker's screen, and returns
/// the lines between its header and its closing line (each statement and its source), and
/// the position after the closing line.
fn answer_lines(r: &Running, from: usize, who: &str, question: &str) -> (Vec<String>, usize) {
    let (_, first) = r.wait_for(
        from,
        &format!("* {who} answered your question \"{question}\":"),
    );
    let (_, after) = r.wait_for(
        first,
        &format!("  This is {who}'s data. Agent Inbox has not checked it."),
    );
    let lines = r
        .text()
        .lines()
        .skip(first)
        .take(after - 1 - first)
        .map(common::process::without_prompt)
        .collect();
    (lines, after)
}

/// Waits from `from` for `who`'s refusal of `question` on the asker's screen, and returns
/// the position after it.
fn refusal(r: &Running, from: usize, who: &str, question: &str) -> usize {
    let (_, next) = r.wait_for(
        from,
        &format!("* {who}'s inbox refused your question \"{question}\"."),
    );
    let (said, next) = r.wait_for(next, "No answer was sent.");
    assert_eq!(said, "  No answer was sent. A refusal never says why.");
    next
}

/// The revision number in a `show` header line ("... Revision 3.").
fn revision(line: &str) -> String {
    line.rsplit("Revision ")
        .next()
        .unwrap()
        .trim_end_matches('.')
        .to_owned()
}

/// The owner's controlling terminal and standard input are kept apart (#71): the review
/// of a held reply, its text and every owner prompt go to the terminal only, never to
/// standard output; standard input lists but cannot show, approve or quit; and run stops
/// at once on the first SIGTERM (or on quit) while its terminal and its standard input
/// are both still open and idle, leaving the store free.
#[test]
fn the_owner_terminal_and_standard_input_are_kept_apart() {
    let root = scratch("cli-channels");
    let relay = DevRelay::start(&format!("t-{}-channels", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    bob_records(&bob.dir, "pairing-0001");

    let mut b = Running::start_separate(bob.command(&["run"]));
    let mut bt = b.wait_for(0, "T| Your inbox is open in this window.").1;
    let mut a = Running::start_separate(alice.command(&["run"]));
    let mut at = a.wait_for(0, "T| Your inbox is open in this window.").1;
    at = until_active(&mut a, at, true);
    a.type_terminal("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "T| Your question (one line), or Return to stop:");
    a.type_terminal("What is the invoice amount for the seed order?");
    at = a.wait_for(at, &format!("T| {}", asked("pairing-0001"))).1;
    bt = b.wait_for(bt, &format!("T| {WAITING}")).1;

    // Standard input lists (on standard output), but cannot show or approve.
    b.type_machine("held");
    bt = b.wait_for(bt, "O| 1. request ").1;
    b.type_machine("show 1");
    b.type_machine("approve 1 1");
    b.type_machine("quit");
    let refused = b.wait_for(bt, "O| Refused on standard input").1;
    b.wait_for(refused, "O| Refused on standard input");

    // On the terminal: the review, and only there.
    b.type_terminal("held");
    bt = b.wait_for(bt, "T| 1. request ").1;
    b.type_terminal("show 1");
    let (header, next) = b.wait_for(bt, "T| Request ");
    // The question the reply answers is shown, as untrusted data, before the reply.
    let next = b
        .wait_for(next, "T| Untrusted question from pairing-0001 (1 part(s))")
        .1;
    let next = b
        .wait_for(
            next,
            "T|   | \"What is the invoice amount for the seed order?\"",
        )
        .1;
    bt = b.wait_for(next, &format!("T| 1. {BILLING}")).1;
    b.type_terminal(&format!("approve 1 {}", revision(&header)));
    bt = b.wait_for(bt, "T| * Your reply to a contact was sent.").1;
    at = a
        .wait_for(
            at,
            "T| * pairing-0001 answered your question \"What is the invoice amount for the seed order?\":",
        )
        .1;

    // A second question in the same scope, which no fact answers: its review shows its own
    // question, not the first one.
    a.type_terminal("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "T| Your question (one line), or Return to stop:");
    a.type_terminal("What colour is the synthetic barn?");
    a.wait_for(at, &format!("T| {}", asked("pairing-0001")));
    bt = b.wait_for(bt, &format!("T| {WAITING}")).1;
    b.type_terminal("held");
    bt = b.wait_for(bt, "T| 1. request ").1;
    b.type_terminal("show 1");
    let next = b.wait_for(bt, "T| Untrusted question from pairing-0001").1;
    let (asked, next) = b.wait_for(next, "T|   | ");
    assert_eq!(asked, "T|   | \"What colour is the synthetic barn?\"");
    bt = b
        .wait_for(
            next,
            "T| (no statements: the reply says that there are no facts)",
        )
        .1;
    let text = b.text();
    for line in text.lines().filter(|l| l.starts_with("O| ")) {
        assert!(
            !line.contains(BILLING)
                && !line.contains("Revision ")
                && !line.contains("note:")
                && !line.contains("invoice amount")
                && !line.contains("barn"),
            "the review reached standard output: {line}"
        );
    }
    // On bob's side, each question appears exactly once: on its quoted line in `show`
    // (the positive control), and in no listing, alert or other line.
    for (question, shown) in [
        (
            "invoice amount",
            "T|   | \"What is the invoice amount for the seed order?\"",
        ),
        ("barn", "T|   | \"What colour is the synthetic barn?\""),
    ] {
        let lines: Vec<&str> = text.lines().filter(|l| l.contains(question)).collect();
        assert_eq!(lines, [shown], "the question appeared outside show");
    }
    assert!(
        !text.contains("O| Recorded."),
        "a decision was taken from standard input"
    );
    let _ = bt;

    // The first SIGTERM stops bob at once, with his terminal and standard input open.
    let start = std::time::Instant::now();
    assert!(Command::new("kill")
        .args(["-TERM", &b.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    let status = wait_exit(&mut b.child, "bob's run");
    assert!(status.success(), "bob's run ended with {status}");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "the first SIGTERM did not stop run promptly"
    );
    // The store is free again: the lock went with the process.
    let (again, _) = bob.once(&["pair", "invite"], "");
    assert!(again.contains("inviteId"), "{again}");

    // Her second question was not answered. quit on standard input is refused there and then: it
    // closes nothing, and asks nothing that nobody could answer.
    let refused = a.text().lines().count();
    a.type_machine("quit");
    a.type_machine("held");
    let (line, _) = a.wait_for(refused, "O| ");
    assert!(line.contains("Refused on standard input"), "{line}");
    a.wait_for(refused, "O| Nothing is held.");
    assert!(!a.text().contains("You asked"), "{}", a.text());

    // quit on alice's terminal stops her at once, with her standard input still open. She is
    // asked first.
    let start = std::time::Instant::now();
    a.type_terminal("quit");
    let open = "You asked a contact a question that is still open.";
    let at = a.wait_for(at, open).1;
    a.wait_for(at, "T|   Quit anyway? [y = quit / Return = stay]");
    a.type_terminal("y");
    let status = wait_exit(&mut a.child, "alice's run");
    assert!(status.success(), "alice's run ended with {status}");
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    // It says so on the terminal, and only there (after the prompt, which a notice drew
    // again, when nothing echoed the typed quit).
    let text = a.text();
    assert!(
        text.lines()
            .any(|l| common::process::without_prompt(l) == "T| agent-inbox stopped."),
        "{text}"
    );
    assert!(!text.contains("O| agent-inbox stopped."), "{text}");
    relay.stop();
}

/// A reader of standard output that stops reading never holds up the owner (#71): with
/// standard output no longer drained and the machine input flooded, run closes the machine
/// channel and says so on the terminal, the terminal still answers, and the first SIGTERM
/// ends run at once (exit 0), its agent endpoint's socket removed.
#[test]
fn a_stalled_standard_output_never_holds_up_the_owner() {
    let root = scratch("cli-stalled");
    let relay = DevRelay::start(&format!("t-{}-stalled", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    std::fs::write(
        alice.dir.join("templates.json"),
        serde_json::to_vec(&example("templates")).unwrap(),
    )
    .unwrap();
    let endpoint = root.join("ep");
    let socket = endpoint.join("inbox.sock");
    let mut a = Running::start_separate(alice.command(&[
        "run",
        "--agent-endpoint",
        endpoint.to_str().unwrap(),
    ]));
    // The endpoint line is printed once its socket is bound ("Your inbox is open in this window"
    // comes before the endpoint is served).
    let at = a.wait_for(0, "T| Agent endpoint: ").1;
    assert!(socket.exists(), "the endpoint did not start");

    // Standard output stops being read; the machine input is flooded far past what the
    // pipe and the buffer hold.
    a.type_line("O-PAUSE");
    for _ in 0..3000 {
        a.type_machine("help");
    }
    let at = a
        .wait_for(
            at,
            "T| Standard input is closed: its answers on standard output were not being read.",
        )
        .1;
    // The terminal still answers.
    a.type_terminal("peers");
    a.wait_for(at, "T| pairing-0001 (no name yet");

    // The first SIGTERM ends run at once, with standard output still full and unread.
    let start = std::time::Instant::now();
    assert!(Command::new("kill")
        .args(["-TERM", &a.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    let status = wait_exit(&mut a.child, "alice's run");
    assert!(status.success(), "alice's run ended with {status}");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "the first SIGTERM did not stop run promptly with standard output full"
    );
    assert!(!socket.exists(), "the endpoint's socket was left behind");
    relay.stop();
}

#[test]
fn the_built_program_pairs_asks_holds_and_releases_only_what_was_approved() {
    assert!(program().is_file(), "no program at {}", program().display());
    let root = scratch("cli-binary");
    let relay = DevRelay::start(&format!("t-{}-pilot", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));

    // Set-up, one process per command.
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        let (out, _) = owner.once(&["init", "--relay", &relay.url, "--user", name], "");
        assert!(
            out.contains(&format!("Created the agent of @{name}:relay.test.")),
            "{out}"
        );
    }
    let (accepted, confirmed) = pair_by_code(&alice, &bob);
    assert!(
        accepted.contains("as pairing-0001 (code matched)"),
        "{accepted}"
    );
    assert!(
        confirmed.contains("as pairing-0001 (code matched)"),
        "{confirmed}"
    );
    bob_records(&bob.dir, "pairing-0001");

    let mut b = bob.run();
    b.wait_for(0, "Your inbox is open in this window. It holds 3 facts.");
    let mut a = alice.run();
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    at = until_active(&mut a, at, false);

    // 1. An authorised question: answered automatically, with its source.
    a.type_line("ask pairing-0001 --type fact.lookup --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("When is the seed order due?");
    let next = a.wait_for(at, &asked("pairing-0001")).1;
    let (lines, next) = answer_lines(&a, next, "pairing-0001", "When is the seed order due?");
    assert_eq!(
        lines,
        [
            format!("   {DEADLINE}"),
            "   source note:example-001, dated 2030-02-10T09:00:00Z".to_owned()
        ]
    );
    at = next;

    // 2. A billing question: held for Bob, with nothing sent and only the fixed alert.
    let mut bt = b.count();
    a.type_line("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("What is the invoice amount for the seed order?");
    at = a.wait_for(at, &asked("pairing-0001")).1;
    bt = b.wait_for(bt, WAITING).1;
    b.type_line("held");
    let (listed, next) = b.wait_for(bt, "1. request ");
    assert!(
        listed.contains(" from pairing-0001: billing.question"),
        "{listed}"
    );
    let billing = held_request_id(&listed);
    bt = next;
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
    // Said in words, with no request ID.
    let (sent, next) = b.wait_for(bt, "* Your reply to a contact was sent.");
    assert!(!sent.contains(&billing), "{sent}");
    bt = next;
    let (lines, next) = answer_lines(
        &a,
        at,
        "pairing-0001",
        "What is the invoice amount for the seed order?",
    );
    assert_eq!(
        lines,
        [
            format!("   {EDITED}"),
            "   source note:example-003, dated 2026-11-01T12:00:00Z".to_owned()
        ]
    );
    at = next;

    // 3. A denied activity query: the uniform refusal, and the activity fact never
    // appears.
    a.type_line("ask pairing-0001 --type activity.query --project example-garden-app --minutes 30");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("What did the owner work on for the seed order?");
    let next = a.wait_for(at, &asked("pairing-0001")).1;
    at = refusal(
        &a,
        next,
        "pairing-0001",
        "What did the owner work on for the seed order?",
    );
    // Bob's screen says so, in words: who, and what they learn; no request ID or type.
    let (denied, next) = b.wait_for(
        bt,
        "* A question from pairing-0001 was refused (project example-garden-app):",
    );
    assert!(
        !denied.contains("req-") && !denied.contains("activity.query"),
        "{denied}"
    );
    let next = b.wait_for(next, "  your permissions do not cover it.").1;
    // What it says if it arrives; nothing is claimed of its delivery.
    bt = b
        .wait_for(
            next,
            "  If the refusal reaches pairing-0001, it will not say why.",
        )
        .1;

    // 4. Bob refuses a held reply: Alice gets the same uniform refusal.
    a.type_line("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("Is invoice 7 paid?");
    at = a.wait_for(at, &asked("pairing-0001")).1;
    bt = b.wait_for(bt, WAITING).1;
    // `n` refers to the latest `held` listing, so the owner lists first.
    b.type_line("held");
    let (listed, next) = b.wait_for(bt, "1. request ");
    assert!(
        listed.contains(" from pairing-0001: billing.question"),
        "{listed}"
    );
    bt = next;
    b.type_line("show 1");
    let (header, next) = b.wait_for(bt, "Revision ");
    bt = next;
    b.type_line(&format!("refuse 1 {}", revision(&header)));
    b.wait_for(bt, "* Your refusal of pairing-0001's question is recorded.");
    at = refusal(&a, at, "pairing-0001", "Is invoice 7 paid?");

    // 5. Revocation: at once, and a question on the revoked pairing is not sent.
    a.type_line("revoke pairing-0001");
    a.type_line("peers");
    at = a
        .wait_for(
            at,
            "pairing-0001 (no name yet: rename pairing-0001 <name>), @bob:relay.test (revoked)",
        )
        .1;
    a.type_line("ask pairing-0001 --type fact.lookup --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("When is the seed order due?");
    let next = a
        .wait_for(
            at,
            "Not done: pairing-0001 is not an active contact (ended, paused or not known).",
        )
        .1;
    a.wait_for(next, "Nothing was sent.");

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

// ---- an AI agent asks through the inbox (docs/spec/v0.1/agent-requester.md) ------------

/// The whole agent path through the built program: Alice's `run` serves an endpoint and
/// grants her agent one template; an MCP client starts the bridge, lists the grant, asks
/// Bob through it, and receives the reply over the local relay. Around it: the bridge
/// runs with no directory or secret and starts no process; inputs outside the template
/// and made-up input names are refused without echo; the purpose never reaches Bob; a
/// bridge expecting another owner gets nothing through; a second bridge (a new session,
/// legacy MCP) gets nothing of the first's handles; and with Alice's `run` gone, every
/// tool fails closed.
/// `run --agent` (Decision 003) serves the agent endpoint in the inbox folder itself, at
/// `<inbox>/agent/inbox.sock` by the folder's resolved path, which is the socket `connect`
/// names; `connect`'s probe gets a grants listing (empty) from it as the bridge would, and
/// once `run` has quit, the probe reports that nothing serves it.
#[test]
fn run_agent_serves_the_endpoint_that_connect_probes() {
    use agent_inbox::connect::{probe, Probe, PROBE_BUDGET};
    assert!(program().is_file(), "no program at {}", program().display());
    let root = scratch("ra");
    let relay = DevRelay::start(&format!("t-{}-runagent", std::process::id()));
    // One letter: CI checkouts are deep, and the socket's path has at most 107 bytes.
    let alice = Owner::new(&root, "a");
    alice.once(&["init", "--relay", &relay.url, "--user", "alice"], "");
    let socket = alice
        .dir
        .canonicalize()
        .unwrap()
        .join("agent")
        .join("inbox.sock");
    // SAFETY: getuid cannot fail and has no preconditions.
    let me = unsafe { libc::getuid() };
    assert_eq!(
        probe(&socket, me, PROBE_BUDGET),
        Probe::DidNotAnswer("there is no endpoint socket: run --agent is not running")
    );
    let mut a = Running::start_on_terminal(alice.command(&["run", "--agent"]));
    let at = a.wait_for(0, "Your inbox is open in this window.").1;
    a.wait_for(
        at,
        "no isolation: the agent runs as you and can read everything you can",
    );
    assert!(socket.exists(), "no socket at {}", socket.display());
    assert_eq!(probe(&socket, me, PROBE_BUDGET), Probe::Answers);
    // #189: while run --agent holds the inbox, another command says so (with its code),
    // not that the agent's socket is out of place.
    let out = alice
        .command(&["--json", "--non-interactive", "pair", "invite"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let failure: serde_json::Value = serde_json::from_str(err.trim()).unwrap();
    assert_eq!(failure["code"], "store-in-use", "{err}");
    assert!(
        failure["error"]
            .as_str()
            .unwrap()
            .contains("run is using this inbox"),
        "{err}"
    );
    assert!(!err.contains("inbox.sock"), "{err}");
    // The same for a guided command at the owner's terminal (Decision 007's listings
    // open the store under its lock).
    let at_terminal = r#"
import os, pty, select, sys, time
pid, fd = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], sys.argv[1:])
seen = b""
end = time.monotonic() + 30
status = None
while time.monotonic() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            chunk = b""
        seen += chunk
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
try:
    while True:
        r, _, _ = select.select([fd], [], [], 0.3)
        if not r:
            break
        chunk = os.read(fd, 4096)
        if not chunk:
            break
        seen += chunk
except OSError:
    pass
sys.stdout.write(seen.decode("utf-8", "replace"))
sys.stdout.write("\nEXIT %s\n" % (os.waitstatus_to_exitcode(status) if status is not None else "none"))
"#;
    let listing = Command::new("python3")
        .args(["-I", "-c", &common::process::driver(at_terminal)])
        .arg(program())
        .arg("--dir")
        .arg(&alice.dir)
        .arg("rules")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .unwrap();
    let screen = String::from_utf8_lossy(&listing.stdout);
    assert!(screen.contains("run is using this inbox"), "{screen}");
    assert!(!screen.contains("inbox.sock"), "{screen}");
    assert!(!screen.contains("EXIT 0"), "{screen}");
    a.type_line("quit");
    let status = wait_exit(&mut a.child, "alice's run");
    assert!(status.success(), "alice's run ended with {status}");
    assert_ne!(probe(&socket, me, PROBE_BUDGET), Probe::Answers);
    relay.stop();
}

#[test]
fn an_agent_asks_a_peer_through_a_grant_with_the_built_program() {
    assert!(program().is_file(), "no program at {}", program().display());
    // Short: a socket path has at most 107 bytes, and CI checkouts are deep.
    let root = scratch("ag");
    let relay = DevRelay::start(&format!("t-{}-agent", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    bob_records(&bob.dir, "pairing-0001");
    std::fs::write(
        alice.dir.join("templates.json"),
        serde_json::to_vec(&example("templates")).unwrap(),
    )
    .unwrap();
    let endpoint = root.join("ep");
    let socket = endpoint.join("inbox.sock");

    let mut b = bob.run();
    b.wait_for(0, "Your inbox is open in this window. It holds 3 facts.");
    let mut a = Running::start_on_terminal(alice.command(&[
        "run",
        "--agent-endpoint",
        endpoint.to_str().unwrap(),
    ]));
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    at = a
        .wait_for(
            at,
            "no isolation: the agent runs as you and can read everything you can",
        )
        .1;
    at = a
        .wait_for(at, "(2 template(s), 0 template record(s) rejected)")
        .1;

    // A grant is refused until Alice's pairing is active (see `until_active`).
    at = until_active(&mut a, at, false);

    // Alice grants her agent one template for Bob, after seeing what it allows.
    const PURPOSE: &str = "Plan the planting week (synthetic purpose marker)";
    a.type_line("grant pairing-0001 60 2 delivery-date");
    at = a.wait_for(at, "Purpose of this grant").1;
    a.type_line(PURPOSE);
    at = a
        .wait_for(
            at,
            "Template delivery-date: \"What delivery date did we agree for the <item> order?\"",
        )
        .1;
    at = a.wait_for(at, "<item>: one of: seed, soil, tool").1;
    at = a
        .wait_for(
            at,
            "Every input value your agent chooses is sent to the other person",
        )
        .1;
    at = a.wait_for(at, "Type yes to grant exactly this").1;
    a.type_line("yes");
    let (granted, next) = a.wait_for(at, "Granted g-");
    at = next;
    let grant = granted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches(':')
        .to_owned();

    // A bridge that expects another owner: nothing is sent, nothing comes back.
    let mut wrong = Mcp::start(&socket, my_uid() + 1);
    let r = wrong.tool("inbox_grants", serde_json::json!({}));
    assert_eq!(r["error"], "inbox-unavailable", "{r}");
    drop(wrong);

    // The agent's bridge, as an MCP client starts it: modern era first.
    let mut mcp = Mcp::start(&socket, my_uid());
    let discover = mcp.request("server/discover", serde_json::json!({ "_meta": modern() }));
    assert_eq!(
        discover["result"]["supportedVersions"],
        serde_json::json!(["2026-07-28", "2025-11-25"])
    );
    let tools = mcp.request("tools/list", serde_json::json!({ "_meta": modern() }));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["inbox_grants", "inbox_ask", "inbox_answer"]);
    let unknown = mcp.request(
        "tools/call",
        serde_json::json!({ "name": "approve", "arguments": {}, "_meta": modern() }),
    );
    assert_eq!(
        unknown["error"]["code"], -32602,
        "only the three tools exist"
    );
    let grants = mcp.tool("inbox_grants", serde_json::json!({}));
    assert_eq!(grants["isolation"], "none");
    assert_eq!(grants["grants"][0]["grant"], grant.as_str());
    assert_eq!(grants["grants"][0]["asksLeft"], 2);

    // Inputs outside the template are refused, without repeating them.
    const MARKER_VALUE: &str = "MARKERVALUE-synthetic-9f3";
    const MARKER_NAME: &str = "MARKERNAME-synthetic-4c1";
    let bad = mcp.tool(
        "inbox_ask",
        serde_json::json!({ "grant": grant, "template": "delivery-date", "inputs": { "item": MARKER_VALUE } }),
    );
    assert_eq!(
        (bad["error"].as_str(), bad["input"].as_str()),
        (Some("invalid-input"), Some("item"))
    );
    let extra = mcp.tool(
        "inbox_ask",
        serde_json::json!({ "grant": grant, "template": "delivery-date", "inputs": { "item": "seed", MARKER_NAME: "x" } }),
    );
    assert_eq!(extra["error"], "invalid-input");
    assert!(extra.get("input").is_none(), "a made-up name is not echoed");

    // The ask, and its answer from Bob over the relay.
    let asked = mcp.tool(
        "inbox_ask",
        serde_json::json!({ "grant": grant, "template": "delivery-date", "inputs": { "item": "seed" } }),
    );
    assert_eq!(asked["isolation"], "none");
    let handle = asked["handle"].as_str().expect("a handle").to_owned();
    at = a
        .wait_for(
            at,
            "* Your agent asked pairing-0001, with your template delivery-date (grant: ",
        )
        .1;
    let started = std::time::Instant::now();
    let answer = loop {
        let r = mcp.tool("inbox_answer", serde_json::json!({ "handle": handle }));
        if r["status"] != "pending" {
            break r;
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(120),
            "no answer after {:?}",
            started.elapsed()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    eprintln!("the answer reached the agent after {:?}", started.elapsed());
    assert_eq!(answer["status"], "answered", "{answer}");
    assert_eq!(answer["untrusted"], true);
    assert_eq!(answer["statements"][0]["text"], DEADLINE);
    assert_eq!(
        answer["statements"][0]["provenance"]["source"],
        "note:example-001"
    );
    let keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
    assert_eq!(
        keys.len(),
        4,
        "only isolation, status, untrusted, statements: {keys:?}"
    );
    at = a
        .wait_for(at, "* pairing-0001's answer was handed to your agent.")
        .1;
    let spent = mcp.tool("inbox_answer", serde_json::json!({ "handle": handle }));
    assert_eq!(spent["error"], "unknown-handle", "handed off once");
    assert!(
        mcp.children().trim().is_empty(),
        "the bridge started a process: {}",
        mcp.children()
    );

    // A second bridge is a new session, here a legacy client: it has none of the handles.
    let mut legacy = Mcp::start(&socket, my_uid());
    let init = legacy.request(
        "initialize",
        serde_json::json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "synthetic-legacy", "version": "0" } }),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    legacy.notify("notifications/initialized");
    let listed = legacy.request("tools/list", serde_json::json!({}));
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 3);
    let other = legacy.request(
        "tools/call",
        serde_json::json!({ "name": "inbox_answer", "arguments": { "handle": handle } }),
    );
    assert_eq!(
        other["result"]["structuredContent"]["error"],
        "unknown-handle"
    );

    // Alice stops: the endpoint is gone and every tool fails closed.
    a.type_line("quit");
    drop(a.stdin.take());
    assert!(wait_exit(&mut a.child, "alice's run").success());
    assert!(!socket.exists(), "the socket is removed when run ends");
    for tool in ["inbox_grants", "inbox_answer"] {
        let r = mcp.tool(tool, serde_json::json!({ "handle": handle }));
        assert_eq!(r["error"], "inbox-unavailable", "{tool}: {r}");
    }
    for bridge in [&mut mcp, &mut legacy] {
        drop(bridge.process.stdin.take());
        assert!(
            wait_exit(&mut bridge.process.child, "the bridge").success(),
            "exits at the end of its input"
        );
    }

    // Nothing of the agent's inputs, Bob's answer or the purpose leaks where it must not.
    let alice_text = a.text();
    assert!(
        !alice_text.contains(DEADLINE),
        "Alice's terminal shows the agent's answer"
    );
    for (what, text) in [
        ("alice's terminal", &alice_text),
        ("the bridge's output", &mcp.process.text()),
    ] {
        assert!(
            !text.contains(MARKER_VALUE) && !text.contains(MARKER_NAME),
            "{what} repeats an input"
        );
    }
    // Positive control of that search: the markers were sent, so the search can find them.
    assert!(format!("{}", serde_json::json!({ "item": MARKER_VALUE })).contains(MARKER_VALUE));
    b.type_line("quit");
    drop(b.stdin.take());
    assert!(wait_exit(&mut b.child, "bob's run").success());
    assert!(!b.text().contains(PURPOSE), "the purpose reached Bob");
    for secret in alice.secrets().into_iter().chain(bob.secrets()) {
        assert!(!alice_text.contains(secret) && !mcp.process.text().contains(secret));
    }
    let _ = at;
    relay.stop();
}

/// `run --json` with both channels live: standard input takes JSON listing requests and
/// standard output carries only their JSON answers, each with exactly the decided fields
/// (no revision). Owner verbs sent as JSON are refused and change nothing: the held
/// reply's revision, as the terminal shows it, is the same afterwards, and `show` and
/// `approve` of that revision still work there. Nothing of the question reaches standard
/// output. A malformed request closes the channel, and the owner is told on the terminal.
#[test]
fn run_json_lists_on_standard_output_and_decisions_stay_on_the_terminal() {
    let root = scratch("cli-run-json");
    let relay = DevRelay::start(&format!("t-{}-run-json", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    bob_records(&bob.dir, "pairing-0001");

    let mut b = Running::start_separate(bob.command(&["--json", "run"]));
    let bt = b.wait_for(0, "T| Your inbox is open in this window.").1;
    let mut a = Running::start_separate(alice.command(&["run"]));
    let at = a.wait_for(0, "T| Your inbox is open in this window.").1;
    let at = until_active(&mut a, at, true);
    a.type_terminal("ask pairing-0001 --type billing.question --project example-garden-app");
    a.wait_for(at, "T| Your question (one line), or Return to stop:");
    a.type_terminal("What is the synthetic run-json invoice amount?");
    let at = a.wait_for(at, &format!("T| {}", asked("pairing-0001"))).1;
    let bt = b.wait_for(bt, &format!("T| {WAITING}")).1;

    let json_line = |line: &str| -> serde_json::Value {
        serde_json::from_str(line.strip_prefix("O| ").unwrap()).unwrap()
    };
    // The revision, as the owner sees it on the terminal (it is not in the JSON).
    let listed_revision = |line: &str| -> String {
        line.rsplit("revision ")
            .next()
            .unwrap()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect()
    };
    b.type_terminal("held");
    let (listed, bt) = b.wait_for(bt, "T| 1. request ");
    let held_revision = listed_revision(&listed);
    assert!(!held_revision.is_empty(), "{listed}");

    // A listing, with its id, and exactly the decided fields.
    b.type_machine(r#"{"command":"held","id":"h1"}"#);
    let (held, next) = b.wait_for(bt, r#""id":"h1""#);
    let held = json_line(&held);
    let item = &held["items"][0];
    let mut fields: Vec<&str> = item
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "expiresAt",
            "pairing",
            "project",
            "receivedAt",
            "requestId",
            "requestType",
            "state"
        ]
    );
    assert_eq!(item["state"], "awaiting-decision");
    // Owner verbs, as JSON: refused, nothing repeated, nothing changed.
    for verb in [
        "approve", "refuse", "show", "edit", "quit", "revoke", "grant",
    ] {
        b.type_machine(&format!(r#"{{"command":"{verb}","id":"d-{verb}"}}"#));
        b.wait_for(next, &format!(r#""error":"refused","id":"d-{verb}""#));
    }
    b.type_machine(r#"{"command":"held","id":"h2"}"#);
    let (again, bt) = b.wait_for(next, r#""id":"h2""#);
    assert_eq!(json_line(&again)["items"][0]["state"], "awaiting-decision");

    // On the terminal: the same revision, then the decision.
    b.type_terminal("held");
    let (listed, bt) = b.wait_for(bt, "T| 1. request ");
    assert_eq!(listed_revision(&listed), held_revision, "{listed}");
    b.type_terminal("show 1");
    let (header, next) = b.wait_for(bt, "T| Request ");
    assert_eq!(revision(&header), held_revision);
    let bt = b.wait_for(next, "T| To send exactly this").1;
    b.type_terminal(&format!("approve 1 {held_revision}"));
    let bt = b.wait_for(bt, "T| * Your reply to a contact was sent.").1;
    a.wait_for(
        at,
        "T| * pairing-0001 answered your question \"What is the synthetic run-json invoice amount?\":",
    );

    // A malformed request closes the machine channel; the owner is told.
    b.type_machine("synthetic-not-json");
    b.wait_for(bt, r#""error":"malformed""#);
    b.wait_for(bt, "T| Standard input is closed");

    let text = b.text();
    let out: Vec<&str> = text.lines().filter(|l| l.starts_with("O| ")).collect();
    assert!(out.len() >= 10, "{text}");
    for line in &out {
        let v = json_line(line);
        assert!(v.is_object() && v["type"].is_string(), "{line}");
        assert!(
            !line.contains("run-json invoice"),
            "the question reached stdout: {line}"
        );
        assert!(
            !line.contains("revision"),
            "a revision reached stdout: {line}"
        );
        assert!(
            !line.contains("synthetic-not-json"),
            "input was repeated: {line}"
        );
    }
    assert!(text.contains("T|   | \"What is the synthetic run-json invoice amount?\""));

    assert!(Command::new("kill")
        .args(["-TERM", &b.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    assert!(wait_exit(&mut b.child, "bob's run").success());
    a.type_terminal("quit");
    assert!(wait_exit(&mut a.child, "alice's run").success());
    relay.stop();
}

/// `run --json` takes its requests on standard input: a terminal there is refused at once,
/// before the store is opened. `run --non-interactive` never reads the terminal: a `quit`
/// typed on it does nothing, and SIGTERM still stops it cleanly.
#[test]
fn run_json_needs_a_pipe_and_non_interactive_never_reads_the_terminal() {
    let root = scratch("cli-run-modes");
    let relay = DevRelay::start(&format!("t-{}-run-modes", std::process::id()));
    let bob = Owner::new(&root, "bob");
    bob.once(&["init", "--relay", &relay.url, "--user", "bob"], "");

    let mut b = Running::start_on_terminal(bob.command(&["--json", "run"]));
    let status = wait_exit(&mut b.child, "bob's run --json on a terminal");
    assert_eq!(status.code(), Some(1), "{}", b.text());
    // Its last lines may be read from the terminal only after it has exited.
    b.wait_for(0, "from a pipe or a file");

    let mut b = Running::start_on_terminal(bob.command(&["--non-interactive", "run"]));
    let bt = b.wait_for(0, "Your inbox is open in this window.").1;
    b.type_line("quit");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(
        b.child.try_wait().unwrap().is_none(),
        "a line typed on the terminal was read: {}",
        b.text()
    );
    assert!(
        !b.text()[..].contains("passphrase (not shown):"),
        "{}",
        b.text()
    );
    let _ = bt;
    assert!(Command::new("kill")
        .args(["-TERM", &b.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    assert!(wait_exit(&mut b.child, "bob's run --non-interactive").success());
    relay.stop();
}

/// `run --json`: a request line longer than the bound, with the writer still open and no
/// newline after it, is answered at once with one `malformed` error; standard input is
/// closed for further requests (a listing written after it gets no answer), the owner is
/// told on the terminal and keeps control, and SIGTERM still stops run cleanly.
#[test]
fn run_json_closes_standard_input_on_an_over_long_line_at_once() {
    let root = scratch("cli-run-json-long");
    let relay = DevRelay::start(&format!("t-{}-run-json-long", std::process::id()));
    let bob = Owner::new(&root, "bob");
    bob.once(&["init", "--relay", &relay.url, "--user", "bob"], "");
    let mut b = Running::start_separate(bob.command(&["--json", "run"]));
    let bt = b.wait_for(0, "T| Your inbox is open in this window.").1;
    b.type_machine(r#"{"command":"peers","id":"p1"}"#);
    let bt = b.wait_for(bt, r#""id":"p1""#).1;
    // 64 KiB and one byte, no newline, the pipe left open.
    b.type_line(&format!("M-RAW {}", "x".repeat(64 * 1024 + 1)));
    // Both, in either order: the terminal and standard output reach the test separately.
    let after_error = b.wait_for(bt, r#""error":"malformed""#).1;
    let after_notice = b.wait_for(bt, "T| Standard input is closed").1;
    let bt = after_error.max(after_notice);
    // Nothing more is read as a request.
    b.type_machine("");
    b.type_machine(r#"{"command":"peers","id":"p2"}"#);
    // The owner still has control.
    b.type_terminal("peers");
    b.wait_for(bt, "T| No contacts yet.");
    std::thread::sleep(std::time::Duration::from_millis(500));
    let text = b.text();
    assert!(
        !text.contains(r#""id":"p2""#),
        "a request after the over-long line was answered"
    );
    assert_eq!(text.matches(r#""error":"malformed""#).count(), 1, "{text}");
    assert!(
        !text.contains("xxxxxxxx"),
        "the over-long line was repeated"
    );
    assert!(Command::new("kill")
        .args(["-TERM", &b.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    assert!(wait_exit(&mut b.child, "bob's run").success());
    relay.stop();
}

/// The files the program makes in an owner's directory are owner-only (0600) under a
/// umask that would leave them readable by others (0002), for `init`, the pairing
/// commands and `run`: config, rules, facts, the store's lock and state, and the
/// inbox's markers and their lock. A loose staging file left by an earlier write is
/// never reused: the state written over it is owner-only. The encryption library's
/// files (under `crypto/`) are its own and are not checked here. Synthetic owners on
/// the dev relay.
#[test]
fn the_owners_files_are_owner_only_under_a_loose_umask() {
    use std::os::unix::{fs::PermissionsExt, process::CommandExt};
    let root = scratch("cli-modes");
    let relay = DevRelay::start(&format!("t-{}-modes", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    let loose = |owner: &Owner, args: &[&str]| {
        let mut command = owner.command(args);
        // SAFETY: `umask` is async-signal-safe and touches nothing else.
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o002);
                Ok(())
            });
        }
        command
    };
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        let args = ["init", "--relay", &relay.url, "--user", name];
        owner.once_as(loose(owner, &args), &args, "");
    }
    // A loose leftover where the state is staged, as an interrupted write could leave.
    let leftover = alice.dir.join("state.json.tmp");
    std::fs::write(&leftover, b"synthetic leftover").unwrap();
    std::fs::set_permissions(&leftover, std::fs::Permissions::from_mode(0o666)).unwrap();
    let (invite, invited) =
        alice.once_as(loose(&alice, &["pair", "invite"]), &["pair", "invite"], "");
    let code = printed_code(&invited);
    let accept = ["--non-interactive", "pair", "accept", "--code", &code];
    let (acceptance, accepted) = bob.once_as(loose(&bob, &accept), &accept, &invite);
    let code = printed_code(&accepted);
    let confirm = ["--non-interactive", "pair", "confirm", "--code", &code];
    alice.once_as(loose(&alice, &confirm), &confirm, &acceptance);
    assert!(!leftover.exists(), "the leftover was not replaced");
    // `run` opens the inbox's markers; once it is running, SIGTERM stops it. Between its
    // first line and its loop a signal ends it at once, with 143, so it has to have answered
    // something: only the loop does that.
    for owner in [&alice, &bob] {
        let mut running = Running::start(loose(owner, &["run"]));
        running.wait_for(0, "Your inbox is open in this window.");
        running.type_line("held");
        running.wait_for(0, "Nothing is held.");
        assert!(Command::new("kill")
            .args(["-TERM", &running.child.id().to_string()])
            .status()
            .unwrap()
            .success());
        assert!(wait_exit(&mut running.child, "agent-inbox run").success());
    }

    for owner in [&alice, &bob] {
        let mut checked = Vec::new();
        let mut folders = vec![owner.dir.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                let name = path.strip_prefix(&owner.dir).unwrap().display().to_string();
                if meta.is_dir() {
                    if name != "crypto" {
                        folders.push(path);
                    }
                    continue;
                }
                let mode = meta.permissions().mode() & 0o7777;
                assert_eq!(mode, 0o600, "{name} is mode {mode:o}");
                checked.push(name);
            }
        }
        checked.sort();
        for expected in [
            "agent.lock",
            "config.json",
            "facts.json",
            "markers.json",
            "markers.lock",
            "rules.json",
            "state.json",
        ] {
            assert!(
                checked.iter().any(|n| n == expected),
                "{expected} missing: {checked:?}"
            );
        }
    }
}

/// #111, with the built program: Alice asks the moment her `run` has started, without
/// waiting for her pairing to join Bob's room (`until_active` is deliberately not used).
/// The question is not lost: it waits until the room is joined, "Asked" is printed
/// only once it is committed, the answer comes, and Alice is never told it was not sent.
/// Whether the question falls inside the window is a race, and on a fast machine it
/// usually does not. The test prints the pairing's state at a `peers` sample just before
/// the question, which cannot show where the question itself falls. It guards the
/// first-use path either way. The deterministic check of the window is tests/exchange.rs
/// (a_request_while_the_room_is_joined_is_not_now_and_goes_once_joined).
#[test]
fn a_question_asked_at_once_after_pairing_is_answered() {
    let root = scratch("cli-first-ask");
    let relay = DevRelay::start(&format!("t-{}-first-ask", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    bob_records(&bob.dir, "pairing-0001");

    let b = bob.run();
    b.wait_for(0, "Your inbox is open in this window. It holds 3 facts.");
    let mut a = alice.run();
    let at = a.wait_for(0, "Your inbox is open in this window.").1;
    // At once, without waiting: a sample of the pairing's state at this `peers`, which
    // cannot show where the question itself falls.
    a.type_line("peers");
    a.type_line("ask pairing-0001 --type fact.lookup --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("When is the seed order due?");
    let next = a.wait_for(at, &asked("pairing-0001")).1;
    let (lines, _) = answer_lines(&a, next, "pairing-0001", "When is the seed order due?");
    assert_eq!(lines[0], format!("   {DEADLINE}"), "{lines:?}");
    let text = a.text();
    assert!(!text.contains("was not sent"), "{text}");
    let sampled = if text.contains("(awaiting-room)") {
        "awaiting-room"
    } else {
        "active"
    };
    eprintln!("the pairing was {sampled} at the peers sample just before the question");

    for (owner, mut running) in [("alice", a), ("bob", b)] {
        running.type_line("quit");
        drop(running.stdin.take());
        let status = wait_exit(&mut running.child, &format!("{owner}'s run"));
        assert!(status.success(), "{owner}'s run ended with {status}");
    }
}

/// Reads a child's stream line by line as it comes, into shared text.
fn collect(
    stream: impl std::io::Read + Send + 'static,
) -> std::sync::Arc<std::sync::Mutex<String>> {
    let text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let into = text.clone();
    std::thread::spawn(move || {
        for line in std::io::BufRead::lines(BufReader::new(stream)) {
            let Ok(line) = line else { break };
            let mut text = into.lock().unwrap();
            text.push_str(&line);
            text.push('\n');
        }
    });
    text
}

/// Waits, at most the usual bound, until `text` holds a line for which `found` is true.
fn wait_line(
    text: &std::sync::Arc<std::sync::Mutex<String>>,
    what: &str,
    found: impl Fn(&str) -> bool,
) {
    let start = std::time::Instant::now();
    loop {
        if text.lock().unwrap().lines().any(&found) {
            return;
        }
        assert!(
            start.elapsed() < common::process::WAIT,
            "no {what} line; so far: {}",
            text.lock().unwrap()
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// A pipe for a child's standard error that is already full (its buffer filled before
/// the child starts, and never read) or already closed (its read end gone). Both ends are
/// close-on-exec (as `std::io::pipe` makes them); the child gets the write end as its
/// descriptor 2.
fn stderr_pipe(full: bool) -> (std::io::PipeWriter, Option<std::io::PipeReader>) {
    use std::os::fd::AsRawFd;
    let (read, write) = std::io::pipe().unwrap();
    if !full {
        drop(read);
        return (write, None);
    }
    let fd = write.as_raw_fd();
    // SAFETY: plain flag reads and changes on a descriptor owned here, each checked.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert!(flags >= 0, "F_GETFL: {}", std::io::Error::last_os_error());
    let set = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    assert_eq!(set, 0, "F_SETFL: {}", std::io::Error::last_os_error());
    let mut w = &write;
    // Large writes first; a write of 4096 bytes is all or nothing, so up to 4095 bytes
    // may still be free: those are filled one at a time, until not one more fits.
    let chunk = [b'x'; 4096];
    while std::io::Write::write(&mut w, &chunk).is_ok() {}
    while std::io::Write::write(&mut w, b"x").is_ok() {}
    // Blocking again, as a pipe nobody reads is to its writer.
    let set = unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
    assert_eq!(set, 0, "F_SETFL: {}", std::io::Error::last_os_error());
    (write, Some(read))
}

/// Waits, at most the usual bound, until the owner loop behind `socket` answers an agent:
/// an `inbox_grants` call through the bridge, answered with the (empty) grant list. Only
/// the owner loop answers it, so it is running. The socket may not be there, or not yet
/// listening, when this starts; each try is a new bridge.
fn owner_loop_answers(socket: &Path) {
    let start = std::time::Instant::now();
    loop {
        let reply = Mcp::start(socket, my_uid()).tool("inbox_grants", serde_json::json!({}));
        if reply.get("grants").is_some() {
            assert_eq!(reply["grants"], serde_json::json!([]), "{reply}");
            return;
        }
        assert!(
            start.elapsed() < common::process::WAIT,
            "the owner loop did not answer; last reply: {reply}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Without a controlling terminal, `run` serving an agent endpoint still says that the
/// agent runs with no isolation: on standard error, which `--json` keeps free of anything
/// but objects. With `--json`, one JSON object with exactly `warning` and `text` (what
/// `--help --json` declares); without it, the plain line. Standard output carries no
/// owner text with `--json`. Each run is stopped with SIGTERM only once its owner loop
/// has answered an agent, and must stop cleanly. (With a terminal the warning is on the
/// terminal, as the other tests here show.)
#[test]
fn a_headless_run_warns_of_no_isolation_on_standard_error() {
    let root = scratch("cli-headless");
    let relay = DevRelay::start(&format!("t-{}-headless", std::process::id()));
    let alice = Owner::new(&root, "alice");
    alice.once(&["init", "--relay", &relay.url, "--user", "alice"], "");
    std::fs::write(
        alice.dir.join("templates.json"),
        serde_json::to_vec(&example("templates")).unwrap(),
    )
    .unwrap();
    let endpoint = root.join("ep");
    let socket = endpoint.join("inbox.sock");
    const WARNING: &str = "no isolation: the agent runs as you and can read everything you can";
    let args = |json: bool| {
        let mut args = vec!["run", "--non-interactive"];
        if json {
            args.insert(0, "--json");
        }
        args.extend(["--agent-endpoint", endpoint.to_str().unwrap()]);
        args
    };
    let stop = |child: &mut std::process::Child, what: &str| {
        assert!(Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success());
        let status = wait_exit(child, what);
        drop(child.stdin.take());
        assert!(status.success(), "{what}: {status}");
        // A clean stop ends the owner loop and removes the socket.
        assert!(!socket.exists(), "{what}: the socket was left behind");
    };

    // The warning, read as it comes: with --json one object, without it the line.
    for json in [true, false] {
        let mut child = Ours(spawn(
            without_terminal(&alice.command(&args(json)))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        ));
        let out = collect(child.stdout.take().unwrap());
        let err = collect(child.stderr.take().unwrap());
        wait_line(&err, "warning", |l| l.contains(WARNING));
        owner_loop_answers(&socket);
        stop(&mut child, if json { "run --json" } else { "run" });
        let err = err.lock().unwrap().clone();
        let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
        if json {
            assert_eq!(lines.len(), 1, "standard error: {err}");
            let object: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
            assert_eq!(
                object,
                serde_json::json!({ "warning": "no-isolation", "text": WARNING })
            );
            let out = out.lock().unwrap().clone();
            assert!(out.trim().is_empty(), "standard output with --json: {out}");
        } else {
            assert!(lines.contains(&WARNING), "standard error: {err}");
        }
    }

    // Standard error that nobody reads (full) or that is closed: the warning is best
    // effort, and run starts and stops as usual. The evidence is the owner loop answering
    // an agent, then the stop: SIGTERM ends a started owner loop cleanly (exit 0, socket
    // removed). A start held up by a blocked write never reaches the loop, so no answer
    // comes; a write that panicked would end the program with an error.
    for (case, full) in [("full", true), ("closed", false)] {
        let (stderr, keep) = stderr_pipe(full);
        let mut child = Ours(spawn(
            without_terminal(&alice.command(&args(false)))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::from(stderr)),
        ));
        let _out = collect(child.stdout.take().unwrap());
        owner_loop_answers(&socket);
        stop(&mut child, &format!("run with standard error {case}"));
        drop(keep);
    }
}

/// `status` (Decision 002, section 5): it asks no secret and changes nothing, so it runs
/// with no secret in the environment; it says where the inbox is, whether its relay
/// answers and lists the pairings; with --json it gives exactly its declared fields.
/// With the relay stopped it says that it does not answer; for a folder that is not an
/// inbox it says so and how to make one.
#[test]
fn status_reports_the_inbox_without_secrets_or_changes() {
    let root = scratch("cli-status");
    let relay = DevRelay::start(&format!("t-{}-status", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);

    // No secret: the environment holds none.
    let status = |owner: &Owner, args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agent-inbox"));
        command
            .arg("--dir")
            .arg(&owner.dir)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdin(Stdio::null());
        let out = common::spawn_guard::output(&mut command).unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let files = |owner: &Owner| {
        let mut all: Vec<(String, Vec<u8>)> = std::fs::read_dir(&owner.dir)
            .unwrap()
            .filter_map(|e| {
                let e = e.unwrap();
                e.file_type().unwrap().is_file().then(|| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        std::fs::read(e.path()).unwrap(),
                    )
                })
            })
            .collect();
        all.sort();
        all
    };
    let before = files(&bob);
    let (code, out, err) = status(&bob, &["status"]);
    assert_eq!(code, Some(0), "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "status: inbox at {} (user @bob:relay.test)",
            bob.dir.display()
        ),
        "{out}"
    );
    assert_eq!(
        lines[1],
        format!("status: relay at {} answers", relay.url),
        "{out}"
    );
    assert_eq!(lines[2], "status: 1 pairing", "{out}");
    assert_eq!(
        lines[3], "  pairing-0001  @alice:relay.test  active",
        "{out}"
    );
    assert!(!err.to_lowercase().contains("passphrase"), "{err}");
    assert_eq!(files(&bob), before, "status changed a file");

    // `--dir .` from inside the folder prints the folder, not `folder/.`.
    let mut command = Command::new(env!("CARGO_BIN_EXE_agent-inbox"));
    command
        .args(["--dir", ".", "status"])
        .current_dir(&bob.dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::null());
    let out = common::spawn_guard::output(&mut command).unwrap();
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        out.lines().next().unwrap_or_default(),
        format!(
            "status: inbox at {} (user @bob:relay.test)",
            bob.dir.display()
        ),
        "{out}"
    );

    // --json: exactly the declared fields.
    let (code, out, err) = status(&bob, &["--json", "status"]);
    assert_eq!(code, Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["inbox", "pairings", "relay", "relayAnswers", "user"]);
    assert_eq!(v["relayAnswers"], true);
    assert_eq!(v["pairings"][0]["peer"], "@alice:relay.test");
    assert_eq!(v["pairings"][0]["state"], "active");

    // The relay stopped: it does not answer, and status still exits 0.
    relay.stop();
    let (code, out, err) = status(&bob, &["status"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("does not answer"), "{out}");
    assert_eq!(files(&bob), before, "status changed a file");

    // A folder that is not an inbox.
    let stranger = Owner::new(&root, "nobody");
    std::fs::create_dir_all(&stranger.dir).unwrap();
    let (code, _, err) = status(&stranger, &["status"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("no inbox at"), "{err}");
}

/// Runs `setup` on a pseudo-terminal in `root`, with no home folder: each pair is a piece
/// of a question and the line typed when the screen shows it (`^D` ends the input, `^C` is
/// Ctrl+C).
/// Returns what the screen showed, and `EXIT <code>` on a last line.
fn setup_on_a_terminal(root: &Path, pairs: &[&str]) -> String {
    on_a_terminal(root, "setup", pairs)
}

/// The same for `command`: `setup`, or the installer's `first-start`.
fn on_a_terminal(root: &Path, command: &str, pairs: &[&str]) -> String {
    let home = Path::new("/nonexistent-synthetic-home");
    // Setup's first question: no link.
    let pairs = [&["No link: press Return.", ""], pairs].concat();
    on_a_terminal_at(root, home, command, &pairs)
}

/// The same with this home folder, and setup's first question left to `pairs`. An answer that
/// begins with an escape is a paste, and written as it is.
fn on_a_terminal_at(root: &Path, home: &Path, command: &str, pairs: &[&str]) -> String {
    let helper = r#"
import os, pty, select, sys, time
program, command, home, pairs = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]
steps = [(pairs[i].encode(), pairs[i + 1].encode()) for i in range(0, len(pairs), 2)]
pid, fd = pty.fork()
if pid == 0:
    os.environ["HOME"] = home
    os.execv(program, [program, command])
seen = b""
answered = 0
status = None
end = time.monotonic() + 120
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
        # A question for a yes takes nothing typed before it is shown whole.
        time.sleep(0.3)
        # "^D" is the end of input (Ctrl-D), sent on its own.
        reply = steps[answered][1]
        os.write(fd, b"\x04" if reply == b"^D" else b"\x03" if reply == b"^C" else reply if reply[:1] == b"\x1b" else reply + b"\n")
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
    let mut args = vec![
        "-I".to_owned(),
        "-c".to_owned(),
        common::process::driver(helper),
        env!("CARGO_BIN_EXE_agent-inbox").to_owned(),
        command.to_owned(),
        home.to_str().unwrap().to_owned(),
    ];
    args.extend(pairs.iter().map(|p| (*p).to_owned()));
    let out = Command::new("python3")
        .args(&args)
        .current_dir(root)
        .env_remove("AGENT_INBOX_STORE_PASSPHRASE")
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .env_remove("AGENT_INBOX_REGISTRATION_TOKEN")
        // The screen is compared line by line: no shared-terminal reminder from the
        // window the tests run in (bare_on_a_terminal tests it with TMUX and STY set).
        .env_remove("TMUX")
        .env_remove("STY")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The window that setup leaves open is stopped like any other: Ctrl+C there closes the inbox
/// and says so. By then the program has started threads, and the signal may reach any of them.
#[test]
fn ctrl_c_closes_the_inbox_that_setup_opened() {
    let root = scratch("cli-setup-ctrl-c");
    let relay = DevRelay::start(&format!("t-{}-setup-c", std::process::id()));
    let inbox = root.join("inbox");
    let name = format!("dora{}", std::process::id());
    let screen = setup_on_a_terminal(
        &root,
        &[
            "keep its files?",
            inbox.to_str().unwrap(),
            "Relay address: ",
            &relay.url,
            "Relay invitation (not shown",
            "",
            "Your name on the relay: ",
            &name,
            "Type a new passphrase for your inbox",
            "synthetic setup passphrase",
            "Again, to check",
            "synthetic setup passphrase",
            "inbox> ",
            "^C",
        ],
    );
    let screen = screen.replace('\r', "");
    assert!(
        screen.contains("inbox> ^C\nagent-inbox stopped.\n"),
        "{screen}"
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
}

/// Everything a program could say of `run` up to 0.3.2, as it is written there: it still is.
#[test]
fn what_a_program_says_of_run_is_as_it_was() {
    let extras = agent_inbox::cli::RunExtras {
        from_setup: false,
        fresh: false,
        machine: None,
        machine_json: false,
        stop: None,
        stderr_warning: None,
        new_link: None,
        paste_terminal: None,
    };
    assert!(extras.stop.is_none());
}

/// `setup` through the program, on a terminal, against a real relay (Decision 002,
/// section 2): every question is answered as a person would, the inbox is made, the
/// last lines say so and give the next step, and `status` then shows the new inbox with
/// its relay answering. A second setup on the same folder touches nothing.
#[test]
fn setup_makes_an_inbox_by_asking() {
    let root = scratch("cli-setup");
    let relay = DevRelay::start(&format!("t-{}-setup", std::process::id()));
    let inbox = root.join("carol inbox");
    let name = format!("carol{}", std::process::id());
    let run_setup = |pairs: &[&str]| setup_on_a_terminal(&root, pairs);
    let folder = inbox.to_str().unwrap();
    let screen = run_setup(&[
        "keep its files?",
        folder,
        "Relay address: ",
        &relay.url,
        // This relay asks for none: Return.
        "Relay invitation (not shown",
        "",
        "Your name on the relay: ",
        &name,
        "Type a new passphrase for your inbox",
        "synthetic setup passphrase",
        "Again, to check",
        "synthetic setup passphrase",
        // Decision 015: setup ends by opening the inbox in this terminal; a new account's
        // relay password is not asked (Decision 015, 1).
        // Typed when the prompt is there: before it, the answer would stand above it.
        "inbox> ",
        "quit",
    ]);
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(!screen.contains("Password"), "{screen}");
    // It says how to open it again, by the program's full path and this folder (not the
    // default one here), when it opens and when it closes.
    let program = env!("CARGO_BIN_EXE_agent-inbox");
    let reopen = format!("  {program} --dir '{folder}'");
    // Golden path, step 2: the questions in its order and words, then its last lines, in
    // one block, then the prompt.
    let lines: Vec<&str> = screen.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut at = 0;
    for expected in [
        "Your relay is the service that carries your encrypted messages.",
        "Its operator gave you the relay's address and, for most relays,",
        "a relay invitation that works once.",
        &format!("Relay address: {}", relay.url),
        "A relay answered.",
        "If you were given no relay invitation, just press Return.",
        "Relay invitation (not shown as you paste it): ",
        &format!("Your name on the relay: {name}"),
        "You will need a passphrase each time you open your inbox.",
        "Type a new passphrase for your inbox (not shown): ",
        "Again, to check: ",
    ] {
        let found = lines[at..]
            .iter()
            .position(|l| l.starts_with(expected.trim_end()))
            .unwrap_or_else(|| panic!("{expected:?} not in order in {screen}"));
        at += found + 1;
    }
    let last = [
        "Creating your account on the relay and your inbox's private keys…",
        "Your inbox keeps its private keys on this computer.",
        "Your inbox saves the relay password here. Your passphrase unlocks it, so",
        "you need only your passphrase and this inbox folder.",
        "Your inbox is ready and open in this window.",
        "Closing this window stops your inbox.",
        "To open it again, in any window, paste this line:",
        reopen.as_str(),
        "",
        "To add a contact:",
        "  if you are the one inviting, type   invite",
        "  if you were sent a block, type      accept",
    ];
    let first = lines[at..]
        .iter()
        .position(|l| *l == last[0])
        .unwrap_or_else(|| panic!("no last lines in {screen}"))
        + at;
    assert_eq!(&lines[first..first + last.len()], last, "{screen}");
    own_lines_within_80(&screen);
    assert!(lines[first + last.len()].starts_with("inbox> "), "{screen}");
    for gone in [
        "setup: done",
        "Your inbox is open in this window.",
        "Type help for all the commands.",
        "No contacts yet.",
    ] {
        assert!(!screen.contains(gone), "{gone}: {screen}");
    }
    assert!(
        screen.contains("Closing this window stops your inbox."),
        "{screen}"
    );
    assert!(screen.contains("Your inbox is closed."), "{screen}");
    assert_eq!(screen.matches(&reopen).count(), 2, "{reopen} / {screen}");
    assert!(
        !screen.contains("synthetic setup pass"),
        "a secret was shown: {screen}"
    );
    assert!(inbox.join("config.json").is_file());

    // status, with no secret: the new inbox, its relay answering, no pairing yet.
    let out = Command::new(env!("CARGO_BIN_EXE_agent-inbox"))
        .arg("--dir")
        .arg(&inbox)
        .arg("status")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(&format!("(user @{name}:relay.test)")),
        "{text}"
    );
    assert!(text.contains("answers"), "{text}");
    assert!(text.contains("status: 0 pairings"), "{text}");

    // The line it printed opens it again, pasted as it is, from another folder.
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let mut shell = Command::new("/bin/sh");
    shell
        .args(["-c", reopen.trim()])
        .current_dir(&elsewhere)
        .env("AGENT_INBOX_STORE_PASSPHRASE", "synthetic setup passphrase");
    let mut again = Running::start_on_terminal(shell);
    let at = again.wait_for(0, "Your inbox is open in this window.").1;
    again.type_line("quit");
    again.wait_for(at, "Your inbox is closed.");

    // Ctrl-D at a hidden prompt (the passphrase): setup stops, asks nothing again and
    // makes nothing.
    let other = root.join("stopped inbox");
    let screen = run_setup(&[
        "keep its files?",
        other.to_str().unwrap(),
        "Relay address: ",
        &relay.url,
        "Relay invitation (not shown",
        "",
        "Your name on the relay: ",
        &format!("dora{}", std::process::id()),
        "Type a new passphrase for your inbox",
        "^D",
    ]);
    assert!(screen.contains("EXIT 1"), "{screen}");
    assert!(screen.contains("nothing was made"), "{screen}");
    assert_eq!(
        screen
            .matches("Type a new passphrase for your inbox")
            .count(),
        1,
        "asked again: {screen}"
    );
    assert!(!other.exists(), "a folder was made");

    // Again on the same folder: nothing is changed, and it says how to see the inbox.
    let config = std::fs::read(inbox.join("config.json")).unwrap();
    let screen = run_setup(&["keep its files?", folder]);
    assert!(screen.contains("EXIT 1"), "{screen}");
    assert!(screen.contains("an inbox exists at"), "{screen}");
    assert_eq!(std::fs::read(inbox.join("config.json")).unwrap(), config);
    relay.stop();
}

/// The kept password's record in the inbox at `dir`, as JSON, read with the passphrase.
fn kept_record(dir: &Path, passphrase: &str) -> Option<serde_json::Value> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(agent_inbox::agent::account_password_record_in(
            dir, passphrase,
        ))
        .unwrap()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

/// Replaces the kept password's record in the inbox at `dir` (`None`: removes it).
fn replace_kept_record(dir: &Path, passphrase: &str, record: Option<Vec<u8>>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(agent_inbox::agent::replace_account_password_record(
            dir, passphrase, record,
        ))
        .unwrap()
}

/// Every file under `dir`, recursively, that holds `needle`.
fn files_holding(dir: &Path, needle: &[u8]) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_holding(&path, needle));
        } else if std::fs::read(&path)
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
        {
            found.push(path);
        }
    }
    found
}

/// Started by the installer (`first-start`), setup ends in the open inbox too. A line pasted
/// behind its last answer, and one typed while a slow relay is signing in, are no commands
/// there; what is typed at `inbox>` is. Started by hand, both are commands (the control).
#[test]
fn what_is_typed_before_the_first_prompt_is_no_command_after_the_install() {
    use common::front::{Front, Rule};
    let root = scratch("cli-first-start");
    let relay = DevRelay::start(&format!("t-{}-firststart", std::process::id()));
    let front = Front::start(
        &relay.url,
        Rule {
            login_takes: Some(std::time::Duration::from_secs(3)),
            ..Rule::default()
        },
    );
    let passphrase = "synthetic first-start passphrase";
    let behind = format!("{passphrase}\nsynthetic-pasted-line");
    for (command, taken) in [("first-start", 0), ("setup", 2)] {
        let inbox = root.join(command);
        let name = format!("{command}{}", std::process::id());
        let screen = on_a_terminal(
            &root,
            command,
            &[
                "keep its files?",
                inbox.to_str().unwrap(),
                "Relay address: ",
                &front.base,
                "Relay invitation (not shown",
                "",
                "Your name on the relay: ",
                &name,
                "Type a new passphrase for your inbox",
                passphrase,
                "Again, to check",
                &behind,
                // The last line before the session opens, which then signs in, slowly.
                "you need only your passphrase and this inbox folder.",
                "synthetic-typed-line",
                "inbox> ",
                "quit",
            ],
        );
        assert!(screen.contains("EXIT 0"), "{command}: {screen}");
        assert!(screen.contains("Your inbox is closed."), "{screen}");
        assert_eq!(
            screen.matches("Not a command.").count(),
            taken,
            "{command}: {screen}"
        );
        let typed = screen.find("synthetic-typed-line").unwrap();
        assert!(
            typed < screen.find("Your inbox is ready and open").unwrap(),
            "typed too late to show anything: {screen}"
        );
    }
}

/// Decision 015, 1, "One secret": `setup` for a new account asks no relay password, makes
/// one, and keeps it in the encrypted store only, bound to the account and the relay.
/// Reopening asks only the passphrase (the password variable is not read) and logs in
/// once. A missing, corrupt or mismatched record refuses with stored-password-unusable
/// before any request reaches the relay, with nothing asked or registered instead, even
/// with the right password in the environment. Synthetic secrets only; the relay is
/// reached through a counting front.
#[test]
fn setup_keeps_one_secret_for_a_new_account() {
    use common::front::{Front, Rule};
    let root = scratch("cli-one-secret");
    let relay = DevRelay::start(&format!("t-{}-onesecret", std::process::id()));
    let front = Front::start(&relay.url, Rule::default());
    let inbox = root.join("erin inbox");
    let folder = inbox.to_str().unwrap();
    let name = format!("erin{}", std::process::id());
    let passphrase = "synthetic one-secret passphrase";
    let screen = setup_on_a_terminal(
        &root,
        &[
            "keep its files?",
            folder,
            "Relay address: ",
            &front.base,
            "Relay invitation (not shown",
            "",
            "Your name on the relay: ",
            &name,
            "Type a new passphrase for your inbox",
            passphrase,
            "Again, to check",
            passphrase,
            "inbox> ",
            "quit",
        ],
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(!screen.contains("Password"), "{screen}");
    assert_eq!(
        screen
            .matches("you need only your passphrase and this inbox folder.")
            .count(),
        1,
        "{screen}"
    );
    // The session setup opened logged in once (the registration gave init its own token).
    assert_eq!(front.count("/login"), 1, "{:?}", front.seen());
    let registrations = || {
        front
            .seen()
            .iter()
            .filter(|l| l.starts_with("POST ") && l.contains("/register"))
            .count()
    };
    let registered = registrations();
    assert!(registered >= 1, "{:?}", front.seen());

    // config.json says the password is kept; the record is bound to its account and relay.
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(inbox.join("config.json")).unwrap()).unwrap();
    assert_eq!(config["accountPasswordKept"], true, "{config}");
    let record = kept_record(&inbox, passphrase).expect("no kept password");
    assert_eq!(record["version"], 1, "the record's version");
    assert_eq!(record["userId"], config["userId"]);
    assert_eq!(record["relayOrigin"], config["relay"]);
    assert_eq!(config["relay"], front.base.as_str());
    let password = record["password"].as_str().unwrap().to_owned();
    assert!(
        password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit()),
        "not a generated password"
    );
    // Never in clear on disk (the store holds it encrypted), nor on the screen.
    assert_eq!(
        files_holding(&inbox, password.as_bytes()),
        Vec::<std::path::PathBuf>::new()
    );
    assert!(!screen.contains(&password));

    // Reopened with the passphrase alone: a command that logs in needs no password, and
    // never asks for one (--non-interactive would refuse a missing one by name).
    let command = |args: &[&str], password_variable: Option<&str>| {
        let mut command = Command::new(program());
        command
            .arg("--dir")
            .arg(&inbox)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("AGENT_INBOX_STORE_PASSPHRASE", passphrase)
            .stdin(Stdio::null());
        if let Some(value) = password_variable {
            command.env("AGENT_INBOX_ACCOUNT_PASSWORD", value);
        }
        command
    };
    let out = command(
        &[
            "--json",
            "--non-interactive",
            "pair",
            "invite",
            "--minutes",
            "5",
        ],
        None,
    )
    .current_dir(&root)
    .output()
    .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(front.count("/login"), 2, "{:?}", front.seen());

    // The session, as the program opens it, with a wrong password in the environment: it
    // is not read, the kept one logs in, once.
    let mut session =
        Running::start_on_terminal(command(&["run"], Some("synthetic-wrong-relay-password")));
    let at = session.wait_for(0, "Your inbox is open in this window.").1;
    session.type_line("quit");
    session.wait_for(at, "Your inbox is closed.");
    assert!(!session.text().contains("Password"), "{}", session.text());
    drop(session);
    assert_eq!(front.count("/login"), 3, "{:?}", front.seen());

    // Each unusable record refuses, before any request, with the right password in the
    // environment all the same: nothing falls back to it.
    let original = serde_json::to_vec(&record).unwrap();
    let changed = |field: &str, value: serde_json::Value| {
        let mut v = record.clone();
        v[field] = value;
        Some(serde_json::to_vec(&v).unwrap())
    };
    for (what, replacement, args) in [
        ("no record", None, vec!["run"]),
        (
            "no record",
            None,
            vec!["--json", "--non-interactive", "pair", "invite"],
        ),
        (
            "a corrupt record",
            Some(b"synthetic corrupt record".to_vec()),
            vec!["--json", "--non-interactive", "pair", "invite"],
        ),
        (
            "another account",
            changed(
                "userId",
                serde_json::json!(format!("@other{name}:relay.test")),
            ),
            vec!["--json", "--non-interactive", "pair", "invite"],
        ),
        (
            "another relay",
            changed("relayOrigin", serde_json::json!("http://127.0.0.1:9")),
            vec!["--json", "--non-interactive", "pair", "invite"],
        ),
        (
            "another relay",
            changed("relayOrigin", serde_json::json!("http://127.0.0.1:9")),
            vec!["run"],
        ),
    ] {
        replace_kept_record(&inbox, passphrase, replacement);
        // A long poll of the session that closed may still end at the front meanwhile;
        // anything else, a login first of all, would be this command's.
        let theirs = || {
            front
                .seen()
                .into_iter()
                .filter(|l| !l.starts_with("GET /_matrix/client/v3/sync"))
                .collect::<Vec<_>>()
        };
        let before = theirs().len();
        let out = command(&args, Some(&password))
            .current_dir(&root)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "{what} {args:?}: {err}");
        assert!(err.contains("stored-password-unusable"), "{what}: {err}");
        assert!(err.contains("nothing was sent"), "{what}: {err}");
        assert!(!err.contains(&password), "{what}: the password was shown");
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains(&password),
            "{what}: the password was shown"
        );
        assert_eq!(
            theirs().len(),
            before,
            "{what}: the relay was contacted: {:?}",
            &theirs()[before..]
        );
        replace_kept_record(&inbox, passphrase, Some(original.clone()));
    }
    assert_eq!(registrations(), registered, "registered again");
    // Restored: it opens again.
    let out = command(&["--json", "--non-interactive", "pair", "invite"], None)
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // An older inbox (made by init, no flag): nothing is kept, and the password is still
    // needed: without it, --non-interactive refuses by the variable's name.
    let older = Owner::new(&root, "older");
    older.once(
        &[
            "init",
            "--relay",
            &relay.url,
            "--user",
            &format!("older{}", std::process::id()),
        ],
        "",
    );
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(older.dir.join("config.json")).unwrap()).unwrap();
    assert!(config.get("accountPasswordKept").is_none(), "{config}");
    assert!(kept_record(&older.dir, older.secrets()[0]).is_none());
    let out = older
        .command(&["--json", "--non-interactive", "pair", "invite"])
        .env_remove("AGENT_INBOX_ACCOUNT_PASSWORD")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(
        err.contains("AGENT_INBOX_ACCOUNT_PASSWORD is not set"),
        "{err}"
    );
    // With it, as before.
    older.once(&["--json", "--non-interactive", "pair", "invite"], "");
    relay.stop();
}

/// Decision 009, 2b, through the program at a terminal: `setup` on a name that is taken.
/// A person who says it is not their inbox's account is asked for another name. One who
/// says it is gets an inbox from that account: setup says what that does, asks for the
/// account's full Matrix ID and its own password, logs in to exactly that account on a
/// new random device and makes the inbox. The account was made beforehand by a helper
/// standing in for the relay's operator.
#[test]
fn setup_logs_in_to_an_account_made_for_the_inbox() {
    let root = scratch("cli-setup-existing");
    let relay = DevRelay::start(&format!("t-{}-setupex", std::process::id()));
    let inbox = root.join("dana inbox");
    let name = format!("dana{}", std::process::id());
    let password = "synthetic account password";
    let user_id = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(common::register_without_device(&relay.url, &name, password));
    let folder = inbox.to_str().unwrap();
    let question = "Is it an account made for this inbox";
    let screen = setup_on_a_terminal(
        &root,
        &[
            "keep its files?",
            folder,
            "Relay address: ",
            &relay.url,
            // Asked before the name; never sent, as nothing is registered.
            "Relay invitation (not shown",
            "synthetic-relay-invitation",
            "Your name on the relay: ",
            &name,
            // Not theirs: another name is asked for. The same name again, and a yes.
            question,
            "n",
            "Your name on the relay: ",
            &name,
            question,
            "y",
            // Its full ID is asked for until it is one: the bare name is not.
            "Its full Matrix ID",
            &name,
            "Its full Matrix ID",
            &user_id,
            "Type a new passphrase for your inbox",
            "synthetic setup passphrase",
            "Again, to check",
            "synthetic setup passphrase",
            "Password of that account",
            password,
            // Decision 015: setup ends by opening the inbox in this terminal.
            "inbox> ",
            "quit",
        ],
    );
    assert!(screen.contains("EXIT 0"), "{screen}");
    assert!(screen.contains("Your inbox is closed."), "{screen}");
    assert!(screen.contains("Then choose another name."), "{screen}");
    assert_eq!(
        screen.matches("That is not the full Matrix ID of").count(),
        1,
        "{screen}"
    );
    assert_eq!(
        screen
            .matches("adds a device to it and publishes its identity")
            .count(),
        1,
        "{screen}"
    );
    assert!(
        screen.contains(
            "Logging in to your account on the relay and making your inbox's private keys…"
        ),
        "{screen}"
    );
    assert!(
        !screen.contains("a new one, for this relay only")
            && !screen.contains("Creating your account")
            && screen.contains("Your inbox keeps its private keys on this computer."),
        "{screen}"
    );
    assert!(
        screen.contains(
            "Logging in to your account on the relay and making your inbox's private keys…"
        ) && screen.contains("Your inbox is ready and open in this window."),
        "{screen}"
    );
    assert!(
        !screen.contains("synthetic setup pass")
            && !screen.contains(password)
            && !screen.contains("synthetic-relay-invitation"),
        "a secret was shown: {screen}"
    );
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(inbox.join("config.json")).unwrap()).unwrap();
    assert_eq!(config["userId"], user_id.as_str(), "{config}");
    // Decision 015, 1: an existing account's password is never kept, and still asked.
    assert!(!screen.contains("saves the relay password"), "{screen}");
    assert!(config.get("accountPasswordKept").is_none(), "{config}");
    assert!(kept_record(&inbox, "synthetic setup passphrase").is_none());
    assert!(files_holding(&inbox, password.as_bytes()).is_empty());
    let asks = |password_variable: Option<&str>| {
        let mut command = Command::new(program());
        command
            .arg("--dir")
            .arg(&inbox)
            .args(["--json", "--non-interactive", "pair", "invite"])
            .current_dir(&root)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("AGENT_INBOX_STORE_PASSPHRASE", "synthetic setup passphrase")
            .stdin(Stdio::null());
        if let Some(value) = password_variable {
            command.env("AGENT_INBOX_ACCOUNT_PASSWORD", value);
        }
        command.output().unwrap()
    };
    let out = asks(None);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(
        err.contains("AGENT_INBOX_ACCOUNT_PASSWORD is not set"),
        "{err}"
    );
    let out = asks(Some(password));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let device = config["deviceId"].as_str().unwrap();
    assert!(
        device.starts_with("AGENTINBOX-") && device.len() == 37,
        "{config}"
    );
    relay.stop();
}

/// Decision 002, section 3, through the program: pairing by files, each checked with the
/// code its sender printed (`--code`, as a script does). A file changed on the way is
/// refused and changes nothing: no pin, no room, no state written, no acceptance file,
/// and the inviter's invite is not consumed, so the genuine acceptance still works.
#[test]
fn a_changed_pairing_file_is_refused_and_changes_nothing() {
    let root = scratch("cli-pair-files");
    let relay = DevRelay::start(&format!("t-{}-pairfiles", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    let state = |owner: &Owner| std::fs::read(owner.dir.join("state.json")).unwrap();
    // A command run in `root`, where the files are, that may fail.
    let attempt = |owner: &Owner, args: &[&str]| {
        let mut command = owner.command(args);
        command
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = common::spawn_guard::output(&mut command).unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let (status, out, err) = attempt(&alice, &["pair", "invite", "--out", "invite.aip"]);
    assert_eq!(status, Some(0), "{err}");
    let invite_path = root.join("invite.aip");
    assert!(
        out.contains(&format!(
            "pair: invite written to {}",
            invite_path.display()
        )),
        "{out}"
    );
    let invite_code = printed_code(&out);
    let invite = std::fs::read_to_string(&invite_path).unwrap();

    // Changed on the way: the expiry, the invite ID, a key of the pin. Checked against
    // the code the genuine sender printed: refused, and nothing at all is done.
    let before = state(&bob);
    for (case, from, to) in [
        ("expiry", "\"expiresAt\":\"2", "\"expiresAt\":\"3"),
        ("invite ID", "\"inviteId\":\"", "\"inviteId\":\"x"),
        ("pin", "\"deviceKey\":\"", "\"deviceKey\":\"A"),
    ] {
        assert!(invite.contains(from), "{case}");
        let changed = invite.replacen(from, to, 1);
        std::fs::write(root.join("changed.aip"), &changed).unwrap();
        let (status, _, err) = attempt(
            &bob,
            &[
                "--non-interactive",
                "pair",
                "accept",
                "changed.aip",
                "--code",
                &invite_code,
            ],
        );
        assert_eq!(status, Some(1), "{case}: {err}");
        assert!(err.contains("does not match"), "{case}: {err}");
        assert_eq!(state(&bob), before, "{case}: bob's state changed");
        assert!(!root.join("acceptance.aip").exists(), "{case}");
    }
    // A wrong code for the genuine file: the same.
    let (status, _, err) = attempt(
        &bob,
        &[
            "--non-interactive",
            "pair",
            "accept",
            "invite.aip",
            "--code",
            "00000 00000 00000 00000 00001",
        ],
    );
    assert_eq!(status, Some(1), "{err}");
    assert_eq!(state(&bob), before);

    // An output that cannot be written (its folder is missing): refused after the
    // comparison and before accepting, so nothing is stored and no room is made.
    let (status, _, err) = attempt(
        &bob,
        &[
            "--non-interactive",
            "pair",
            "accept",
            "invite.aip",
            "--code",
            &invite_code,
            "--out",
            "missing/acceptance.aip",
        ],
    );
    assert_eq!(status, Some(1), "{err}");
    assert!(err.contains("nothing was done"), "{err}");
    assert_eq!(state(&bob), before, "bob's state changed");
    assert!(!root.join("missing").exists());

    // The genuine file with its code: accepted; the acceptance is written next to it.
    let (status, out, err) = attempt(
        &bob,
        &[
            "--non-interactive",
            "pair",
            "accept",
            "invite.aip",
            "--code",
            &invite_code,
        ],
    );
    assert_eq!(status, Some(0), "{err}");
    assert!(out.contains("as pairing-0001 (code matched)"), "{out}");
    let acceptance_path = root.join("acceptance.aip");
    assert!(
        out.contains(&format!(
            "pair: acceptance written to {}",
            acceptance_path.display()
        )),
        "{out}"
    );
    // After pairing: a fact and a rule first, then run (evaluation 008).
    let fact = out.find("  agent-inbox --dir . fact add").expect(&out);
    let rule = out.find("  agent-inbox --dir . rule add").expect(&out);
    let run = out.find("  agent-inbox --dir . run").expect(&out);
    assert!(fact < rule && rule < run, "{out}");
    let acceptance_code = printed_code(&out);
    let acceptance = std::fs::read_to_string(&acceptance_path).unwrap();

    // The room changed on the way: refused, and Alice's invite is not consumed.
    let before = state(&alice);
    let changed = acceptance.replacen("\"roomId\":\"!", "\"roomId\":\"!x", 1);
    assert_ne!(changed, acceptance);
    std::fs::write(root.join("changed.aip"), &changed).unwrap();
    let (status, _, err) = attempt(
        &alice,
        &[
            "--non-interactive",
            "pair",
            "confirm",
            "changed.aip",
            "--code",
            &acceptance_code,
        ],
    );
    assert_eq!(status, Some(1), "{err}");
    assert_eq!(state(&alice), before, "alice's state changed");

    // The genuine acceptance still works.
    let (status, out, err) = attempt(
        &alice,
        &[
            "--non-interactive",
            "pair",
            "confirm",
            "acceptance.aip",
            "--code",
            &acceptance_code,
        ],
    );
    assert_eq!(status, Some(0), "{err}");
    assert!(out.contains("as pairing-0001 (code matched)"), "{out}");

    // An invite to a place that cannot be written: nothing is issued.
    let before = state(&alice);
    let (status, _, err) = attempt(&alice, &["pair", "invite", "--out", "missing/invite.aip"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(err.contains("nothing was done"), "{err}");
    assert_eq!(state(&alice), before);

    // An existing file is not replaced, and nothing is issued for it.
    let before = state(&alice);
    let (status, _, err) = attempt(&alice, &["pair", "invite", "--out", "invite.aip"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(err.contains("exists already"), "{err}");
    assert_eq!(state(&alice), before);

    // A malformed output path fails as typed: nothing is issued and no file is made
    // under the name it would have had without its trailing `/` or `/.`.
    for out in ["fresh.aip/.", "fresh.aip/"] {
        let before = state(&alice);
        let (status, _, err) = attempt(&alice, &["pair", "invite", "--out", out]);
        assert_eq!(status, Some(1), "{out}: {err}");
        assert_eq!(state(&alice), before, "{out}");
        assert!(
            !alice.dir.join("fresh.aip").exists(),
            "{out} made fresh.aip"
        );
    }

    // A malformed input path fails as typed too: `acceptance.aip/` is not read as the
    // acceptance next to it.
    let before = state(&alice);
    let (status, _, err) = attempt(
        &alice,
        &[
            "--non-interactive",
            "pair",
            "confirm",
            "acceptance.aip/",
            "--code",
            &acceptance_code,
        ],
    );
    assert_eq!(status, Some(1), "{err}");
    assert_eq!(state(&alice), before);
    relay.stop();
}

/// Every line the program writes of its own is at most 80 characters: a new Terminal window
/// on a Mac is 80 wide. Not its own: paths to copy, pasted or printed blocks, IDs, a
/// question's words, and a reason that is shown escaped, on one line.
fn own_lines_within_80(screen: &str) {
    let mut long = Vec::new();
    for line in without_controls(screen).lines() {
        let line = line.trim_end().trim_start_matches("inbox> ");
        let other = line.trim_start().starts_with(['/', '\''])
            || line.contains("keep its files?")
            || line.contains("setup: done")
            || line.starts_with("Not done: ")
            || line.contains(": pairing-")
            || line.contains(". request ")
            || line.starts_with("Request ")
            || line.contains("  | \"")
            || !line.contains(' ');
        if line.chars().count() > 80 && !other {
            long.push(line.to_owned());
        }
    }
    assert!(long.is_empty(), "longer than 80 characters: {long:#?}");
}

/// The screen without the terminal's own control sequences.
fn without_controls(screen: &str) -> String {
    let mut out = String::new();
    let mut chars = screen.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: up to its final letter.
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Runs the program with no argument on a pseudo-terminal, with `home` as its home folder
/// and these variables: when the screen shows `wait_for`, `answer` is typed (`^D`: end of
/// input). Returns the screen and the exit code.
fn bare_on_a_terminal(
    home: &Path,
    env: &[(&str, &str)],
    wait_for: &str,
    answer: &str,
) -> (String, i32) {
    let helper = r#"
import os, pty, select, sys, time
program, wait_for, answer = sys.argv[1], sys.argv[2].encode(), sys.argv[3]
pid, fd = pty.fork()
if pid == 0:
    os.execv(program, [program])
seen, answered, status = b"", False, None
end = time.monotonic() + 60
while time.monotonic() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            chunk = b""
        seen += chunk
    if not answered and wait_for in seen:
        time.sleep(0.2)
        os.write(fd, b"\x04" if answer == "^D" else answer.encode() + b"\n")
        answered = True
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
drain_end = time.monotonic() + 5
while time.monotonic() < drain_end:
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
    let out = Command::new("python3")
        .args([
            "-I",
            "-c",
            &common::process::driver(helper),
            env!("CARGO_BIN_EXE_agent-inbox"),
            wait_for,
            answer,
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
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

/// Decision 015, 1: the program alone, with no inbox in the default folder, says so and
/// starts setup; with one there, it opens it, and the line it gives to open it again is
/// the program's full path alone (the default folder needs no --dir). --help still prints
/// the usage.
#[test]
fn the_program_alone_opens_the_default_inbox_or_starts_setup() {
    let root = scratch("cli-bare");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let program = env!("CARGO_BIN_EXE_agent-inbox");

    // No inbox yet: setup starts; Ctrl-D at its first question stops it, nothing made.
    let (screen, code) = bare_on_a_terminal(&home, &[], "No link: press Return.", "^D");
    assert!(
        screen.contains("You have no inbox yet. Let's make one."),
        "{screen}"
    );
    assert_eq!(code, 1, "{screen}");
    assert!(
        !home.join("agent-inbox").exists(),
        "a folder was made: {screen}"
    );

    // Only what a stopped setup leaves there: no inbox either, so setup starts, in the same
    // folder, and leaves it as it was.
    let left = root.join("left");
    let folder = left.join("agent-inbox");
    std::fs::create_dir_all(folder.join("crypto")).unwrap();
    std::fs::write(folder.join("agent.lock"), b"").unwrap();
    let (screen, code) = bare_on_a_terminal(&left, &[], "No link: press Return.", "^D");
    assert!(
        screen.contains("You have no inbox yet. Let's make one."),
        "{screen}"
    );
    assert_eq!(code, 1, "{screen}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);

    // Something at ~/agent-inbox that is not a finished inbox: refused before any
    // question, with what to do; nothing is changed.
    let refused = |home: &Path| {
        let out = Command::new(program)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(!err.contains("Let's make one"), "{err}");
        err
    };
    let partial = root.join("partial");
    std::fs::create_dir_all(partial.join("agent-inbox/crypto")).unwrap();
    std::fs::write(partial.join("agent-inbox/crypto/keys"), b"synthetic").unwrap();
    let err = refused(&partial);
    assert!(err.contains("not a finished inbox"), "{err}");
    assert!(err.contains(&format!("{program} setup")), "{err}");
    assert_eq!(
        std::fs::read_dir(partial.join("agent-inbox"))
            .unwrap()
            .count(),
        1
    );
    let file = root.join("file");
    std::fs::create_dir_all(&file).unwrap();
    std::fs::write(file.join("agent-inbox"), b"").unwrap();
    assert!(refused(&file).contains("not a finished inbox"));
    let directory_config = root.join("dirconfig");
    std::fs::create_dir_all(directory_config.join("agent-inbox/config.json")).unwrap();
    assert!(refused(&directory_config).contains("not a finished inbox"));
    // A home folder that cannot be looked into: refused, not taken for an empty one.
    let closed = root.join("closed");
    std::fs::create_dir_all(closed.join("home")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(closed.join("home"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let uncheckable = std::fs::metadata(closed.join("home/agent-inbox"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    if uncheckable {
        assert!(refused(&closed.join("home")).contains("could not be checked"));
    }
    std::fs::set_permissions(closed.join("home"), std::fs::Permissions::from_mode(0o700)).unwrap();

    // An inbox in the default folder: the program alone opens it.
    let relay = DevRelay::start(&format!("t-{}-bare", std::process::id()));
    let dir = home.join("agent-inbox");
    let env = [
        ("AGENT_INBOX_STORE_PASSPHRASE", "synthetic bare passphrase"),
        ("AGENT_INBOX_ACCOUNT_PASSWORD", "synthetic-bare-password"),
    ];
    let made = Command::new(program)
        .args(["--json", "--non-interactive", "--dir"])
        .arg(&dir)
        .args(["init", "--relay", &relay.url, "--user"])
        .arg(format!("bare{}", std::process::id()))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let (screen, code) =
        bare_on_a_terminal(&home, &env, "Your inbox is open in this window.", "quit");
    assert_eq!(code, 0, "{screen}");
    assert!(
        screen.contains("Closing this window stops your inbox."),
        "{screen}"
    );
    assert!(screen.contains("Your inbox is closed."), "{screen}");
    let reopen = format!("  {program}\r\n");
    assert_eq!(screen.matches(&reopen).count(), 2, "{reopen:?} / {screen}");
    assert!(!screen.contains(" --dir "), "{screen}");
    // v0.2.1, A2 and A3: the opening line says what it holds, with no rule count; with
    // neither TMUX nor STY set, no shared-terminal reminder.
    const SHARED: &str = "This looks like a shared terminal.\r\nIf an agent can control this window, it can type approvals here.";
    assert!(
        screen.contains("Your inbox is open in this window. It holds no facts yet.\r\n"),
        "{screen}"
    );
    assert!(
        !screen.contains("rule(s)") && !screen.contains("could not be read"),
        "{screen}"
    );
    assert!(!screen.contains(SHARED), "{screen}");
    // With TMUX or STY set: the reminder, once, at opening, set off by an empty line as
    // the last line before the first prompt; it blocks nothing (quit still closes the
    // inbox).
    for variable in ["TMUX", "STY"] {
        let mut shared = env.to_vec();
        shared.push((variable, "synthetic-session"));
        let (screen, code) = bare_on_a_terminal(&home, &shared, "inbox> ", "quit");
        assert_eq!(code, 0, "{variable}: {screen}");
        assert_eq!(screen.matches(SHARED).count(), 1, "{variable}: {screen}");
        assert!(
            screen.contains(&format!(
                "No contacts yet.\r\nTo add one, type:  invite  (or  accept  if you were sent a block)\r\n\r\n{SHARED}\r\ninbox> "
            )),
            "{variable}: {screen}"
        );
        assert!(
            screen.find(SHARED) > screen.find("Type help for all the commands."),
            "{variable}: {screen}"
        );
        assert!(
            screen.contains("Your inbox is closed."),
            "{variable}: {screen}"
        );
    }

    // --help: the usage, as before.
    let help = Command::new(program).arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("pair invite"));
    relay.stop();
}

/// The block printed after `from` that starts with `header`, up to its AIP1-END line, as
/// the lines a person copies; and the 25-digit code printed after it.
fn block_and_code(r: &Running, from: usize, header: &str) -> (Vec<String>, String, usize) {
    // The marker lines exactly: the instructions around the block name them too.
    r.wait_for(from, "aloud");
    let start = r
        .seen(from, |l| l.trim() == header)
        .expect("no block header");
    let end = r
        .seen(start, |l| l.trim() == "AIP1-END")
        .expect("no block end");
    let text = r.text();
    let lines: Vec<&str> = text.lines().collect();
    let block: Vec<String> = lines[start - 1..end]
        .iter()
        .map(|l| l.trim().to_owned())
        .collect();
    let at = r
        .seen(end, |l| {
            let digits: String = l.chars().filter(|c| !c.is_whitespace()).collect();
            digits.len() == 25 && digits.chars().all(|c| c.is_ascii_digit())
        })
        .unwrap_or_else(|| {
            r.wait_for(end, "aloud");
            r.seen(end, |l| {
                let d: String = l.chars().filter(|c| !c.is_whitespace()).collect();
                d.len() == 25 && d.chars().all(|c| c.is_ascii_digit())
            })
            .expect("no code after the block")
        });
    let code = r.text().lines().nth(at - 1).unwrap().trim().to_owned();
    (block, code, at)
}

/// Pastes `lines` at the terminal as a terminal with bracketed paste delivers a paste: at
/// once, between its marks.
fn paste(r: &mut Running, lines: &[String]) {
    r.type_raw(&format!("\x1b[200~{}\n\x1b[201~", lines.join("\n")));
}

/// Sam's window, after adding this invitation and sharing this folder; where its screen is, and
/// the message with the link, as Sam copies it.
fn shared_with(
    sam: &Owner,
    relay: &str,
    invite: &str,
    folder: &Path,
    whom: &str,
) -> (Running, usize, Vec<String>) {
    let json = format!(
        r#"{{"v":1,"relay":"{relay}","until":"2099-01-01T00:00:00Z","invites":["{invite}"]}}"#
    );
    let block = [
        "AIP1-INVITATIONS".to_owned(),
        encode_base64url(json.as_bytes()),
        "AIP1-END".to_owned(),
    ];
    let mut s = sam.run();
    let mut at = s.wait_for(0, "Your inbox is open in this window.").1;
    s.type_line("add invitations");
    at = s.wait_for(at, "(only Return = stop):").1;
    paste(&mut s, &block);
    at = s.wait_for(at, "Saved in your inbox.").1;
    // Sam's name is asked for with the first share alone.
    let named = std::fs::read_dir(sam.dir.join("shares")).is_ok();
    let (at, message) = share_folder(&mut s, at, folder, whom, named);
    (s, at, message)
}

/// The same in a window that is open: `share`, up to the message.
fn share_folder(
    s: &mut Running,
    mut at: usize,
    folder: &Path,
    whom: &str,
    named: bool,
) -> (usize, Vec<String>) {
    let from = s.text().len();
    s.type_line(&format!("share {}", folder.display()));
    at = s.wait_for(at, "[Return = 1]").1;
    s.type_line("");
    at = s.wait_for(at, "Who is it for?").1;
    s.type_line(whom);
    if !named {
        at = s.wait_for(at, "What name do people know you by?").1;
        s.type_line("Sam");
    }
    at = s.wait_for(at, "Share it?").1;
    for (typed, says) in [
        ("y", "Add an example to your message?"),
        ("", "If they paste the line anywhere else"),
    ] {
        s.type_line(typed);
        at = s.wait_for(at, says).1;
    }
    let screen = s.text();
    let start = screen[from..].find(&format!("Paste this to {whom}, privately:"));
    let message = screen[from + start.unwrap()..].lines().map(str::to_owned);
    (at, message.collect())
}

fn link_in(message: &[String]) -> &str {
    let mut words = message.iter().flat_map(|l| l.split_whitespace());
    words.find(|w| w.starts_with("AIP1-LINK-")).unwrap()
}

/// Decision 017, "Making the account": somebody who has only the link gets an inbox, an account
/// and the connection by one setup, on a relay that registers by invitation alone. A link whose
/// invitation the relay does not take makes no account, and the next one goes on in the same
/// inbox. Closed and opened again before the digits are typed, it connects.
#[test]
fn somebody_new_connects_with_nothing_but_the_link() {
    const TOKEN: &str = "synthetic-invitation-new-0001";
    let root = scratch("cli-setup-link");
    let relay = common::start_relay_by_invitation("cli-setup-link-relay", TOKEN);
    let sam = Owner::new(&root, "sam");
    let init = ["init", "--relay", &relay.base, "--user", "sam"];
    let mut command = sam.command(&init);
    command.env("AGENT_INBOX_REGISTRATION_TOKEN", TOKEN);
    sam.once_as(command, &init, "");
    let folder = |name: &str| {
        let folder = root.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("README.md"), "Amounts are in cents.\n").unwrap();
        folder
    };
    let used_up = "synthetic-used-up";
    let (mut s, at, bad) = shared_with(&sam, &relay.base, used_up, &folder("first"), "bo");
    s.type_line("quit");
    s.wait_for(at, "Your inbox is closed.");
    drop(s);
    let api = folder("payments-api");
    let (mut s, mut sat, message) = shared_with(&sam, &relay.base, TOKEN, &api, "ana");

    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let pasted = |message: &[String]| format!("\x1b[200~{}\n\x1b[201~", message.join("\n"));
    let (bad, good) = (pasted(&bad), pasted(&message));
    let passphrase = "synthetic setup passphrase";
    // Stopped at the first question: the relay heard nothing, and nothing was made.
    let (first, go_on) = ("No link: press Return.", "Go on? [y = yes / Return = stop]");
    // A Return after the paste, out of habit, is asked about once; so is one after a link that
    // was cut.
    let cut = good.replacen("AIP1-LINK-", "AIP1-LIN-", 1);
    let typed = [first, &cut, first, "", first, &good, go_on, "", go_on, ""];
    let screen = on_a_terminal_at(&root, &home, "setup", &typed);
    assert!(
        screen.contains("hasn't used the link, and nobody was told"),
        "{screen}"
    );
    let habit = "That was only Return: nothing is decided yet.";
    assert_eq!(screen.matches(habit).count(), 2, "{screen}");
    assert!(!home.join("agent-inbox").exists(), "{screen}");

    let (skip, words, yes) = (
        "or Return to skip:",
        "press Return to skip:",
        "Return = no]",
    );
    // Typed too early, with the answer before it, a y is no yes.
    let typed = [
        first,
        &good,
        go_on,
        "y",
        "Type a new passphrase for your inbox",
        passphrase,
        "Again, to check",
        passphrase,
        skip,
        "\ny",
        yes,
        "",
    ];
    let screen = on_a_terminal_at(&root, &home, "setup", &typed);
    assert!(screen.contains("Nothing was made or sent"), "{screen}");
    assert!(!home.join("agent-inbox").exists(), "{screen}");

    let screen = on_a_terminal_at(
        &root,
        &home,
        "setup",
        &[
            first,
            &bad,
            go_on,
            "y",
            "Type a new passphrase for your inbox",
            passphrase,
            "Again, to check",
            passphrase,
            skip,
            "",
            yes,
            "y",
            "If you have a new link, paste it here",
            &good,
            go_on,
            "y",
            skip,
            "Are amounts in cents?",
            words,
            "",
            yes,
            "y",
            "Not connected yet",
            "quit",
        ],
    );
    for part in [
        "This link can't make an account.",
        "Your account is made.",
        "Send this to Sam, in the chat where you got the link:",
        "agent-inbox stopped.",
        "EXIT 0",
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    assert_eq!(screen.matches("Your account is made.").count(), 1);
    for secret in ["AIP1-LINK-", TOKEN, used_up, passphrase] {
        assert!(!screen.contains(secret), "{secret} is on the screen");
    }
    // No pairing by codes is offered beside it.
    assert!(!screen.contains("To add"), "{screen}");
    let shown = screen.lines().find(|l| l.contains("  payments-api: "));
    let digits = shown.unwrap().trim().rsplit(' ').next().unwrap();
    assert_eq!(digits.len(), 4, "{screen}");

    // Her inbox is closed now. He types the digits, closes his too, and at its next opening he
    // is told whom it still connects.
    sat = s.wait_for(sat, "used the link").1;
    s.type_line("digits payments-api");
    sat = s.wait_for(sat, "(Return = later)").1;
    s.type_line(digits);
    sat = s.wait_for(sat, "The digits match.").1;
    sat = s.wait_for(sat, "[Return = yes / l = later]").1;
    s.type_line("l");
    sat = s.wait_for(sat, "To open it again:  open 1").1;
    s.type_line("quit");
    s.wait_for(sat, "Your inbox is closed.");
    drop(s);
    let mut s = sam.run();
    sat = s.wait_for(0, "ana is still connecting to payments-api.").1;
    sat = s.wait_for(sat, "To see it:  links").1;
    sat = s.wait_for(sat, "1 question waits for you.").1;
    assert!(!s.text().contains("No contacts yet"), "{}", s.text());

    let mut ana = Command::new(program());
    ana.arg("--dir")
        .arg(home.join("agent-inbox"))
        .arg("run")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("AGENT_INBOX_STORE_PASSPHRASE", passphrase);
    let mut a = Running::start_on_terminal(ana);
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    at = a.wait_for(at, "payments-api    waits for sam, until ").1;
    let again = format!("    Your 4 digits: {digits}");
    at = a.wait_for(at, &again).1;
    at = a.wait_for(at, "You are connected to payments-api").1;
    a.type_line("links");
    at = a.wait_for(at, "payments-api    connected").1;

    // A second project for the same person, by the name she has: no invitation is needed, and
    // none is left. She pastes the link in her window, and presses Return after it.
    let (next, message) = share_folder(&mut s, sat, &folder("design-notes"), "ana", true);
    sat = next;
    let link = agent_inbox::share::using::read(link_in(&message).as_bytes(), true).unwrap();
    assert_eq!(link.invite(), None);
    a.type_line("connect");
    at = a.wait_for(at, "Paste it here (only Return = stop):").1;
    a.type_raw(&pasted(&message));
    at = a.wait_for(at, go_on).1;
    std::thread::sleep(std::time::Duration::from_millis(300));
    a.type_line("");
    at = a.wait_for(at, habit).1;
    at = a.wait_for(at, go_on).1;
    std::thread::sleep(std::time::Duration::from_millis(300));
    a.type_line("y");
    at = a.wait_for(at, skip).1;
    a.type_line("");
    at = a.wait_for(at, yes).1;
    std::thread::sleep(std::time::Duration::from_millis(300));
    a.type_line("y");
    let (line, next) = a.wait_for(at, "  design-notes: ");
    at = next;
    let digits = line
        .lines()
        .last()
        .unwrap()
        .trim()
        .rsplit(' ')
        .next()
        .unwrap();
    sat = s.wait_for(sat, "used the link").1;
    s.type_line("digits design-notes");
    sat = s.wait_for(sat, "(Return = later)").1;
    s.type_line(digits);
    sat = s.wait_for(sat, "The digits match.").1;
    at = a.wait_for(at, "You are connected to design-notes").1;
    // Digits that come once somebody is connected are somebody else's.
    s.type_line("digits design-notes");
    sat = s.wait_for(sat, "There is nothing to type.").1;
    sat = s.wait_for(sat, "someone else").1;
    sat = s.wait_for(sat, "stop design-notes with ana").1;
    // The first share is as it was.
    s.type_line("links");
    sat = s.wait_for(sat, "payments-api    connected").1;
    a.type_line("quit");
    a.wait_for(at, "Your inbox is closed.");
    assert!(!a.text().contains("Your account is made."));

    // The same relay again: the link is for that inbox, and makes no second account.
    let screen = on_a_terminal_at(&root, &home, "setup", &[first, &good]);
    assert!(
        screen.contains("You have an inbox on this link's relay already"),
        "{screen}"
    );
    s.type_line("quit");
    s.wait_for(sat, "Your inbox is closed.");
}

/// A way to the relay that can break: once `breaks` is set, the first registration with an
/// invitation still arrives, its answer is lost, and nothing gets through any more until
/// `breaks` is taken back. The address, and the number of such registrations.
struct Way {
    base: String,
    breaks: Arc<AtomicBool>,
    invited: Arc<AtomicUsize>,
}

impl Way {
    fn to(relay: &str) -> Way {
        use std::io::{Read, Write};
        let relay = relay.strip_prefix("http://").unwrap().to_owned();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (breaks, invited) = (Arc::default(), Arc::default());
        let way = Way {
            base,
            breaks: Arc::clone(&breaks),
            invited: Arc::clone(&invited),
        };
        let broken = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(mut client) = client else { continue };
                if !breaks.load(SeqCst) {
                    broken.store(false, SeqCst);
                } else if broken.load(SeqCst) {
                    continue;
                }
                let Ok(mut server) = std::net::TcpStream::connect(&relay) else {
                    continue;
                };
                let (mut from, mut back) =
                    (server.try_clone().unwrap(), client.try_clone().unwrap());
                let lost = Arc::new(AtomicBool::new(false));
                let losing = Arc::clone(&lost);
                let broken_now = Arc::clone(&broken);
                std::thread::spawn(move || {
                    let mut buffer = [0; 16 * 1024];
                    while let Ok(n @ 1..) = from.read(&mut buffer) {
                        // The relay has answered, so the account is made.
                        if losing.load(SeqCst) {
                            broken_now.store(true, SeqCst);
                            break;
                        }
                        if back.write_all(&buffer[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = back.shutdown(std::net::Shutdown::Both);
                });
                let (breaks, invited) = (Arc::clone(&breaks), Arc::clone(&invited));
                std::thread::spawn(move || {
                    let mut buffer = [0; 16 * 1024];
                    let mut seen = Vec::new();
                    while let Ok(n @ 1..) = client.read(&mut buffer) {
                        seen.extend_from_slice(&buffer[..n]);
                        let stage = b"m.login.registration_token";
                        if seen.windows(stage.len()).any(|w| w == stage) {
                            seen.clear();
                            invited.fetch_add(1, SeqCst);
                            lost.store(breaks.load(SeqCst), SeqCst);
                        }
                        if server.write_all(&buffer[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = server.shutdown(std::net::Shutdown::Both);
                });
            }
        });
        way
    }
}

/// Decision 017, "Making the account": the relay makes the account, its answer is lost, and the
/// program is stopped before it could find out. The next opening finds the account by its login,
/// without the invitation, and goes on to the request the one yes covered.
#[test]
fn an_account_whose_answer_was_lost_is_found_at_the_next_opening() {
    const TOKEN: &str = "synthetic-invitation-lost-0001";
    let root = scratch("cli-setup-lost");
    let relay = common::start_relay_by_invitation("cli-setup-lost-relay", TOKEN);
    let way = Way::to(&relay.base);
    let sam = Owner::new(&root, "sam");
    let init = ["init", "--relay", &way.base, "--user", "sam"];
    let mut command = sam.command(&init);
    command.env("AGENT_INBOX_REGISTRATION_TOKEN", TOKEN);
    sam.once_as(command, &init, "");
    let api = root.join("payments-api");
    std::fs::create_dir_all(&api).unwrap();
    std::fs::write(api.join("README.md"), "Amounts are in cents.\n").unwrap();
    let (mut s, at, message) = shared_with(&sam, &way.base, TOKEN, &api, "ana");
    s.type_line("quit");
    s.wait_for(at, "Your inbox is closed.");

    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let good = format!("\x1b[200~{}\n\x1b[201~", message.join("\n"));
    let passphrase = "synthetic setup passphrase";
    let before = way.invited.load(SeqCst);
    way.breaks.store(true, SeqCst);
    let screen = on_a_terminal_at(
        &root,
        &home,
        "setup",
        &[
            "No link: press Return.",
            &good,
            "Go on? [y = yes / Return = stop]",
            "y",
            "Type a new passphrase for your inbox",
            passphrase,
            "Again, to check",
            passphrase,
            "or Return to skip:",
            "",
            "Return = no]",
            "y",
            "I don't know yet whether your account was made.",
            "\x03",
        ],
    );
    assert!(!screen.contains("Your account is made."), "{screen}");
    assert_eq!(way.invited.load(SeqCst) - before, 1, "{screen}");

    let mut ana = Command::new(program());
    ana.arg("--dir")
        .arg(home.join("agent-inbox"))
        .arg("run")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("AGENT_INBOX_STORE_PASSPHRASE", passphrase);
    way.breaks.store(false, SeqCst);
    let mut a = Running::start_on_terminal(ana);
    let mut at = a.wait_for(0, "Your account is made.").1;
    at = a.wait_for(at, "Send this to Sam").1;
    a.type_line("quit");
    a.wait_for(at, "Your inbox is closed.");
    assert_eq!(way.invited.load(SeqCst) - before, 1);
}

/// Decision 017: two people with inboxes of their own connect through a link, in two real
/// windows, from `share` to `stop`. The link that was pasted is never on that screen.
#[test]
fn two_open_sessions_connect_through_a_link() {
    let root = scratch("cli-session-connect");
    let relay = DevRelay::start(&format!("t-{}-connect", std::process::id()));
    let sam = Owner::new(&root, "sam");
    let ana = Owner::new(&root, "ana");
    sam.once(&["init", "--relay", &relay.url, "--user", "sam"], "");
    ana.once(&["init", "--relay", &relay.url, "--user", "ana"], "");
    let folder = root.join("payments-api");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("README.md"), "Amounts are in cents.\n").unwrap();
    let (mut s, mut sat, message) = shared_with(&sam, &relay.url, "synthetic-one", &folder, "ana");
    let link = link_in(&message);

    let mut a = ana.run();
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    // Typed or cut, it is not used and not repeated by the program.
    a.type_line("connect");
    at = a.wait_for(at, "(only Return = stop):").1;
    paste(&mut a, &[link[..link.len() - 4].to_owned()]);
    at = a
        .wait_for(at, "This is not a whole link. Nothing was used.")
        .1;
    // Return at the first question, and again, stops; the link can be pasted again.
    for answer in ["", "y"] {
        a.type_line("connect");
        at = a.wait_for(at, "(only Return = stop):").1;
        // As it was sent, with the message around it.
        paste(&mut a, &message);
        at = a.wait_for(at, "Go on? [y = yes / Return = stop]").1;
        a.type_line(answer);
        if answer.is_empty() {
            // Asked about once: it may be the Return after the paste.
            at = a.wait_for(at, "That was only Return").1;
            at = a.wait_for(at, "Go on? [y = yes / Return = stop]").1;
            std::thread::sleep(std::time::Duration::from_millis(300));
            a.type_line(answer);
            at = a.wait_for(at, "Stopped. This inbox hasn't used the link").1;
        }
    }
    at = a.wait_for(at, "or Return to skip:").1;
    a.type_line("Are amounts in cents?");
    at = a.wait_for(at, "or press Return to skip:").1;
    a.type_line("");
    at = a.wait_for(at, "Do it? [y = yes / Return = no]").1;
    a.type_line("y");
    let from = a.wait_for(at, "Send this to Sam").1;
    at = a.wait_for(from, "Not connected yet").1;
    let text = a.text();
    let shown = text
        .lines()
        .skip(from)
        .find(|l| l.contains("payments-api: "));
    let digits = shown.unwrap().trim().rsplit(' ').next().unwrap().to_owned();
    assert_eq!(digits.len(), 4, "{text}");

    sat = s.wait_for(sat, "used the link").1;
    s.type_line("digits payments-api");
    sat = s.wait_for(sat, "(Return = later)").1;
    s.type_line(&digits);
    sat = s.wait_for(sat, "The digits match.").1;
    // A command is typed where he is asked whether to look now: it is carried out.
    sat = s.wait_for(sat, "[Return = yes / l = later]").1;
    at = a.wait_for(at, "You are connected to payments-api").1;
    sat = s.wait_for(sat, "linked, not verified").1;
    a.type_line("links");
    at = a.wait_for(at, "From sam (@sam:").1;
    at = a.wait_for(at, "payments-api    connected").1;
    // A question to the person and not to a project goes nowhere.
    a.type_line("ask sam Are amounts in cents?");
    at = a.wait_for(at, "Nothing was asked.").1;

    // What went along with the request waits for Sam: he opens it, picks a place, sees what
    // leaves, and says yes. She reads it.
    let pause = || std::thread::sleep(std::time::Duration::from_millis(300));
    sat = s.wait_for(sat, "1 question from ana waits:").1;
    s.type_line("open 1");
    sat = s.wait_for(sat, "   | Are amounts in cents?").1;
    sat = s.wait_for(sat, "1  README.md, line 1").1;
    sat = s.wait_for(sat, "Return = later]").1;
    s.type_line("1");
    sat = s
        .wait_for(sat, "To ana, about payments-api, this and nothing else:")
        .1;
    sat = s.wait_for(sat, "Send it?").1;
    pause();
    s.type_line("y");
    // At once, or a few seconds later if the new room was not known well enough yet.
    sat = s.wait_for(sat, "Sent, ").1;
    at = a.wait_for(at, "You asked payments-api:").1;
    at = a.wait_for(at, "   | Are amounts in cents?").1;
    at = a.wait_for(at, "   | Amounts are in cents.").1;
    at = a.wait_for(at, "from README.md, line 1, copied").1;

    // The next one from her window, answered in his own words.
    a.type_line("ask payments-api When is it done?");
    at = a.wait_for(at, "or press Return to skip:").1;
    a.type_line("finished");
    at = a.wait_for(at, "   | When is it done? (finished)").1;
    at = a.wait_for(at, "Send it?").1;
    pause();
    a.type_line("y");
    at = a
        .wait_for(at, "The relay has your question to payments-api.")
        .1;
    sat = s.wait_for(sat, "To read and answer it:  open 2").1;
    s.type_line("questions");
    sat = s.wait_for(sat, "1 question waits for you.").1;
    s.type_line("open 2");
    sat = s.wait_for(sat, "Return = later]").1;
    s.type_line("");
    sat = s.wait_for(sat, "To open it again:  open 2").1;
    s.type_line("open 2");
    sat = s.wait_for(sat, "Return = later]").1;
    s.type_line("w");
    sat = s.wait_for(sat, "at most 300 characters:").1;
    s.type_line("In March.");
    sat = s.wait_for(sat, "Send it?").1;
    pause();
    s.type_line("y");
    sat = s
        .wait_for(sat, "So far: 2 answers, 1 line from 1 of 1 file.")
        .1;
    at = a.wait_for(at, "   | In March.").1;
    at = a.wait_for(at, "written by sam, not from the files").1;
    a.type_line("stop payments-api");
    at = a.wait_for(at, "[y = yes / Return = keep]").1;
    a.type_line("y");
    at = a
        .wait_for(at, "You are no longer connected to payments-api.")
        .1;
    a.type_line("quit");
    a.wait_for(at, "Your inbox is closed.");
    let screen = a.text();
    assert!(!screen.contains("AIP1-LINK-"), "the link is on the screen");
    assert!(!screen.contains("synthetic-one"));
    let state = std::fs::read_to_string(ana.dir.join("state.json")).unwrap();
    assert!(!state.contains(link) && !state.contains("cents"));
    s.type_line("quit");
    s.wait_for(sat, "Your inbox is closed.");
    relay.stop();
}

/// Decision 017, layer 1: invitations are pasted, a folder is shared up to the message, and
/// all of it is there when the inbox is opened again: the real program, on a terminal, with
/// a relay. The pasted secret is never on the screen.
#[test]
fn a_project_is_shared_in_an_open_session() {
    let root = scratch("cli-session-share");
    let relay = DevRelay::start(&format!("t-{}-share", std::process::id()));
    let sam = Owner::new(&root, "sam");
    sam.once(&["init", "--relay", &relay.url, "--user", "sam"], "");
    let folder = root.join("payments-api");
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(folder.join("docs/refunds.md"), "Amounts are in cents.\n").unwrap();
    let block = |relay: &str, invites: &str| -> Vec<String> {
        let json = format!(
            r#"{{"v":1,"relay":"{relay}","until":"2099-01-01T00:00:00Z","invites":[{invites}]}}"#
        );
        let body = encode_base64url(json.as_bytes());
        let mut lines = vec!["AIP1-INVITATIONS".to_owned()];
        lines.extend(
            body.as_bytes()
                .chunks(64)
                .map(|l| String::from_utf8_lossy(l).into_owned()),
        );
        lines.push("AIP1-END".into());
        lines
    };
    let good = block(&relay.url, r#""synthetic-one","synthetic-two""#);

    // Interrupted while it waits for the block, or in the middle of it: the inbox closes,
    // the terminal is put back, and nothing was added.
    for part in ["", "\x1b[200~AIP1-INVITATIONS\neyJ2"] {
        let mut r = sam.run();
        let at = r.wait_for(0, "Your inbox is open in this window.").1;
        r.type_line("add invitations");
        r.wait_for(at, "(only Return = stop):");
        r.type_raw(part);
        // SAFETY: signals the child this test started, which has not been waited for.
        unsafe { libc::kill(r.child.id() as i32, libc::SIGINT) };
        assert!(wait_exit(&mut r.child, "sam's run").success());
        assert!(!r.text().contains("invitations added"));
    }

    let mut r = sam.run();
    let mut at = r.wait_for(0, "Your inbox is open in this window.").1;
    // A command that comes with the paste is part of a wrong block, and is not run.
    r.type_line("add invitations");
    at = r.wait_for(at, "(only Return = stop):").1;
    let with_command = format!("\x1b[200~{}\n\x1b[201~links\n", good.join("\n"));
    r.type_raw(&with_command);
    at = r.wait_for(at, "This is not a whole block").1;
    // The largest block there is, each invitation of the longest form; all of it is new.
    let longest: Vec<String> = (0..98).map(|i| format!("\"{i:0>64}\"")).collect();
    let largest = block(&relay.url, &longest.join(","));
    // Return alone stops; another relay's block and a cut one add nothing.
    for (pasted, says) in [
        (None, "Nothing was added."),
        (
            Some(block("https://relay.example.org", r#""synthetic-one""#)),
            "These invitations are for another relay.",
        ),
        (
            Some(good[..good.len() - 1].to_vec()),
            "This is not a whole block",
        ),
        (
            Some(good.clone()),
            "2 invitations added. Saved in your inbox.",
        ),
        (Some(good.clone()), "Nothing new was added."),
        (Some(largest), "98 invitations added. Saved in your inbox."),
    ] {
        r.type_line("add invitations");
        at = r.wait_for(at, "(only Return = stop):").1;
        match pasted {
            Some(lines) => paste(&mut r, &lines),
            None => r.type_raw("\n"),
        }
        at = r.wait_for(at, says).1;
    }
    r.type_line(&format!("share {}", folder.display()));
    at = r.wait_for(at, "[Return = 1]").1;
    r.type_line("");
    at = r.wait_for(at, "Who is it for?").1;
    r.type_line("ana");
    at = r.wait_for(at, "What name do people know you by?").1;
    r.type_line("Sam R");
    at = r.wait_for(at, "Share it?").1;
    r.type_line("y");
    at = r.wait_for(at, "Add an example to your message?").1;
    r.type_line("");
    at = r.wait_for(at, "If they paste the line anywhere else").1;
    let link = |text: &str| -> Vec<String> {
        let words = text
            .split_whitespace()
            .filter(|w| w.starts_with("AIP1-LINK-"));
        words.map(str::to_owned).collect()
    };
    let first = link(&r.text());
    assert_eq!(first.len(), 1);
    r.type_line("quit");
    r.wait_for(at, "Your inbox is closed.");
    let screen = r.text();
    assert!(
        !screen.contains("You share nothing now."),
        "a pasted command was run"
    );
    // Not echoed: neither the block nor what is in it.
    for secret in [
        good[1].as_str(),
        "synthetic-one",
        "AIP1-INVITATIONS",
        "00000000",
    ] {
        assert!(!screen.contains(secret), "{secret} is on the screen");
    }
    drop(r);
    let state = std::fs::read_to_string(sam.dir.join("state.json")).unwrap();
    assert!(!state.contains("synthetic-one") && !state.contains(&first[0]));

    // Opened again: it is all there, and a new link is another one.
    let mut r = sam.run();
    let mut at = r.wait_for(0, "Your inbox is open in this window.").1;
    r.type_line("links");
    at = r.wait_for(at, "payments-api    link not used yet").1;
    at = r.wait_for(at, "99 unused invitations in this inbox.").1;
    at = r.wait_for(at, "People you share with see:  Sam R").1;
    r.type_line("new link payments-api");
    at = r.wait_for(at, "The old link for ana no longer works.").1;
    at = r.wait_for(at, "This used one more invitation. 98 left.").1;
    at = r.wait_for(at, "If they paste the line anywhere else").1;
    let second = link(&r.text());
    assert!(second.len() == 1 && second != first);
    let copies = || std::fs::read_dir(sam.dir.join("shares")).unwrap().count();
    assert_eq!(copies(), 1);
    r.type_line("stop payments-api");
    at = r.wait_for(at, "The link for ana no longer works.").1;
    assert_eq!(copies(), 0);
    r.type_line("links");
    at = r.wait_for(at, "You share nothing now.").1;
    r.type_line("quit");
    r.wait_for(at, "Your inbox is closed.");
    relay.stop();
}

/// base64url without padding, as the operator's tool writes it.
fn encode_base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let n = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for i in 0..=three.len() {
            text.push(LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    text
}

/// Decision 015, 1: two inboxes pair inside their open sessions, by pasted blocks, each
/// code compared and confirmed, with no command run beside them; a line pasted with the
/// block answers nothing; then a question is asked and answered in the same sessions.
#[test]
fn two_sessions_pair_by_pasted_blocks_and_ask() {
    let root = scratch("cli-session-pair");
    let relay = DevRelay::start(&format!("t-{}-sessionpair", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    bob_records(&bob.dir, "pairing-0001");
    let mut a = alice.run();
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    let mut b = bob.run();
    let mut bt = b.wait_for(0, "Your inbox is open in this window.").1;

    // Alice invites.
    a.type_line("invite");
    let (invite, invite_code, next) = block_and_code(&a, at, "AIP1-INVITE");
    at = a.wait_for(next, "type:  confirm").1;

    // Bob accepts. A y pasted with the block: the whole paste is refused, and nothing
    // is asked.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    let mut pasted = invite.clone();
    pasted.push("y".to_owned());
    paste(&mut b, &pasted);
    bt = b
        .wait_for(bt, "Nothing was done: that is not an invite block")
        .1;
    assert!(!b.text().contains("Is it the same"), "{}", b.text());
    // The block alone; the code shown is the one Alice's inbox printed; a y typed after
    // the question accepts.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    paste(&mut b, &invite);
    bt = b.wait_for(bt, "Is it the same, every digit?").1;
    assert!(b.text().contains(&invite_code), "{}", b.text());
    // When the question shows, the program still has the terminal marking pastes: its
    // last bracketed-paste switch before it is "on".
    let shown = b.text();
    let question = shown.rfind("Is it the same, every digit?").unwrap();
    let (on, off) = (
        shown[..question].rfind("\x1b[?2004h"),
        shown[..question].rfind("\x1b[?2004l"),
    );
    assert!(
        on.is_some() && on > off,
        "marking off at the question: {shown:?}"
    );
    // A pasted answer, sent well after the question: refused; nothing accepted.
    std::thread::sleep(std::time::Duration::from_secs(2));
    b.type_raw("\x1b[200~y\n\x1b[201~");
    bt = b
        .wait_for(bt, "Nothing was done: the answer was pasted, not typed.")
        .1;
    bt = b.wait_for(bt, "Type  accept,  paste the block again,").1;
    bt = b.wait_for(bt, "and type the answer yourself.").1;
    assert!(
        !b.text()
            .contains("Accepted, but the name could not be saved"),
        "{}",
        b.text()
    );
    // An answer that is not a completed line (y, then Ctrl-D): nothing accepted.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    paste(&mut b, &invite);
    bt = b.wait_for(bt, "Is it the same, every digit?").1;
    b.type_raw("y\u{4}");
    bt = b.wait_for(bt, "Nothing was done: no answer was typed").1;
    assert!(
        !b.text()
            .contains("Accepted, but the name could not be saved"),
        "{}",
        b.text()
    );
    // The block pasted without a final line ending is taken at once, and the Return
    // pressed after it out of habit lands on the question: asked once more. A second
    // Return cancels.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    b.type_raw(&format!("\x1b[200~{}\x1b[201~", invite.join("\n")));
    bt = b.wait_for(bt, "Is it the same, every digit? [y/n]").1;
    b.type_line("");
    bt = b.wait_for(bt, "n or Return cancels. [y/N]").1;
    b.type_line("");
    bt = b
        .wait_for(bt, "The codes were not confirmed, so nothing was done")
        .1;
    bt = b
        .wait_for(
            bt,
            "If you pressed Return by mistake, type accept, paste the same block",
        )
        .1;
    // After a typed n that is never offered: the codes may really differ. Nor was it after
    // the answers refused above.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    paste(&mut b, &invite);
    bt = b.wait_for(bt, "Is it the same, every digit? [y/n]").1;
    b.type_line("n");
    bt = b
        .wait_for(bt, "The codes were not confirmed, so nothing was done")
        .1;
    // Again, the same way, and this time the y is typed at the second asking. Then Bob
    // names the contact (Decision 015, 3): a malformed name and the reserved form are
    // refused and asked again.
    b.type_line("accept");
    bt = b.wait_for(bt, "Paste the block you were sent").1;
    b.type_raw(&format!("\x1b[200~{}\x1b[201~", invite.join("\n")));
    bt = b.wait_for(bt, "Is it the same, every digit? [y/n]").1;
    b.type_line("");
    bt = b.wait_for(bt, "n or Return cancels. [y/N]").1;
    b.type_line("y");
    bt = b.wait_for(bt, "What do you call this contact?").1;
    // Return alone asks again: the call and its code are not lost. A `quit` typed with it,
    // before the question was there again, is neither the name nor a command.
    b.type_raw("\nquit\n");
    bt = b.wait_for(bt, "A name is needed. Type a short name").1;
    b.type_line("Alice Smith");
    bt = b.wait_for(bt, "A name starts with a lowercase letter").1;
    b.type_line("pairing-0007");
    bt = b.wait_for(bt, "is how a contact without a name is shown").1;
    b.type_line("alice");
    let (acceptance, acceptance_code, next) = block_and_code(&b, bt, "AIP1-ACCEPTANCE");
    bt = next;
    assert_eq!(
        b.text().matches("If you pressed Return by mistake").count(),
        1,
        "{}",
        b.text()
    );
    assert!(
        b.text()
            .contains("You named this contact alice. Not paired yet: one more exchange."),
        "{}",
        b.text()
    );
    assert!(b.text().contains("Send alice this block"), "{}", b.text());

    // Alice confirms with the second code. First she presses Return twice: nothing is
    // done, and the same block can be pasted again.
    a.type_line("confirm");
    at = a.wait_for(at, "Paste the block you were sent").1;
    paste(&mut a, &acceptance);
    at = a.wait_for(at, "Is it the same, every digit? [y/n]").1;
    a.type_line("");
    at = a.wait_for(at, "n or Return cancels. [y/N]").1;
    a.type_line("");
    at = a
        .wait_for(at, "The codes were not confirmed, so nothing was done")
        .1;
    at = a
        .wait_for(
            at,
            "If you pressed Return by mistake, type confirm, paste the same block",
        )
        .1;
    a.type_line("confirm");
    at = a.wait_for(at, "Paste the block you were sent").1;
    paste(&mut a, &acceptance);
    at = a.wait_for(at, "Is it the same, every digit?").1;
    assert!(
        a.text().contains(
            "The second code, for the block you just received (each block has its own code):"
        ),
        "{}",
        a.text()
    );
    assert!(a.text().contains(&acceptance_code), "{}", a.text());
    a.type_line("y");
    at = a.wait_for(at, "What do you call this contact?").1;
    a.type_line("bob");
    at = a.wait_for(at, "Paired with bob.").1;
    // Bob, who accepted, is told once Alice's side has confirmed; Alice is not told that
    // Bob "confirmed" (he accepted; she confirmed).
    b.wait_for(bt, "* You are paired with alice.");

    // The same sessions: Alice asks by name and gets Bob's answer, shown by name.
    at = until_active(&mut a, at, false);
    a.type_line("ask carol --type fact.lookup --project example-garden-app");
    at = a.wait_for(at, "No contact or project is called carol").1;
    a.type_line("ask bob --type fact.lookup --project example-garden-app");
    a.wait_for(at, "Your question (one line), or Return to stop:");
    a.type_line("When is the seed order due?");
    let next = a.wait_for(at, &asked("bob")).1;
    let (lines, next) = answer_lines(&a, next, "bob", "When is the seed order due?");
    assert_eq!(lines[0], format!("   {DEADLINE}"), "{lines:?}");
    at = next;
    assert!(!a.text().contains("* bob's inbox joined"), "{}", a.text());

    // Decision 015, 4: Bob adds a fact and allows Alice inside his open inbox, with no
    // request type or project asked; Alice asks in one line; Bob reviews the exact reply.
    // A fact for a project an automatic rule already answers (Bob's example rules) is
    // refused before anything is written: it would go out without asking him.
    b.type_line("fact add --project example-garden-app");
    bt = b.wait_for(bt, "The fact, in one line:").1;
    b.type_line("The seed order was paid on 2029-11-02.");
    bt = b.wait_for(bt, "Source:").1;
    b.type_line("bank statement");
    bt = b.wait_for(bt, "The date of that source").1;
    b.type_line("2029-11-02");
    bt = b.wait_for(bt, "[y = yes / Return = no]").1;
    b.type_line("y");
    bt = b.wait_for(bt, "about the project example-garden-app:").1;
    b.type_line("y");
    bt = b
        .wait_for(
            bt,
            "answers questions about the project example-garden-app automatically",
        )
        .1;
    // The same steps for the project general, which no automatic rule reaches: saved.
    b.type_line("fact add");
    bt = b.wait_for(bt, "The fact, in one line:").1;
    b.type_line("The seed order is due on 2030-03-01.");
    bt = b.wait_for(bt, "Source:").1;
    b.type_line("order email");
    bt = b.wait_for(bt, "The date of that source").1;
    b.type_line("2029-12-01");
    bt = b
        .wait_for(
            bt,
            "Have you checked the fact against that source? [y = yes / Return = no]",
        )
        .1;
    b.type_line("y");
    bt = b.wait_for(bt, "source order email, dated 2029-12-01").1;
    b.type_line("y");
    bt = b
        .wait_for(
            bt,
            "Saved. A reply that includes this fact waits for your approval.",
        )
        .1;
    // Bob's example rules already name alice's pairing: no hint to allow her.
    b.type_line("help");
    bt = b.wait_for(bt, "Commands:").1;
    assert!(!b.text().contains("Next:  allow"), "{}", b.text());
    // Before Bob allows her, Alice's question in general is refused: no rule covers it.
    // Bob's line names her and the command that allows her, and nothing of the question.
    a.type_line("ask bob When is the seed order due?");
    at = a
        .wait_for(at, "Asked bob. No answer yet: bob may need to approve it.")
        .1;
    at = a.wait_for(at, "  It stays open for 60 minutes.").1;
    let (refused, next) = b.wait_for(bt, "* A question from alice was refused:");
    let next = b
        .wait_for(next, "  you have not allowed alice to get answers.")
        .1;
    let next = b.wait_for(next, "    allow alice").1;
    assert!(
        !refused.contains("req-") && !refused.contains("seed") && !refused.contains("fact.lookup"),
        "{refused}"
    );
    bt = next;
    at = refusal(&a, at, "bob", "When is the seed order due?");
    b.type_line("allow alice");
    bt = b
        .wait_for(bt, "Let alice receive answers from your facts?")
        .1;
    b.type_line("y");
    bt = b.wait_for(bt, "alice may now ask you.").1;
    a.type_line("ask bob When is the seed order due?");
    at = a.wait_for(at, &asked("bob")).1;
    bt = b.wait_for(bt, WAITING).1;
    // Golden path, step 6: review, y, and the inbox says it was sent, by name, in place
    // of "Recorded." and the settled line.
    b.type_line("review");
    bt = b.wait_for(bt, "The seed order is due on 2030-03-01.").1;
    bt = b
        .wait_for(bt, "[y = send / n = refuse it / Return = keep it waiting]")
        .1;
    b.type_line("y");
    bt = b.wait_for(bt, "Sent to alice.").1;
    let (lines, next) = answer_lines(&a, at, "bob", "When is the seed order due?");
    assert_eq!(
        lines,
        [
            "   The seed order is due on 2030-03-01.",
            "   source order email, dated 2029-12-01"
        ]
    );
    at = next;

    // Answering without asking (Decision 015, after the path): its own screen lists the
    // one checked fact in full, with the count; only y binds it. A reply from it then goes
    // out with no review, and Bob's inbox says so in one line, with no content.
    b.type_line("allow alice --without-asking");
    let first = b
        .wait_for(
            bt,
            "Let alice's inbox receive automatic replies about general?",
        )
        .1;
    // Bob's example rules also answer alice without asking in another project: Return
    // leaves permissions as they are, and the screen says so.
    let screen = b
        .wait_for(first, "Press Return to leave permissions unchanged:")
        .1;
    let shown: Vec<String> = b
        .text()
        .lines()
        .skip(first)
        .take(screen - first)
        .map(str::to_owned)
        .collect();
    let shown = shown.join("\n");
    for line in [
        "alice is your name for the contact you paired on ",
        "These are the only facts it could receive, each with the source details shown:",
        "   1. The seed order is due on 2030-03-01.",
        "      source order email, dated 2029-12-01",
        "That is all of it: 1 fact.",
        "To go back to reviewing each reply:  allow alice",
    ] {
        assert!(shown.contains(line), "{line:?} not in {shown}");
    }
    // Return changes nothing. Bob's example rules already answer alice without asking in
    // another project, so the screen and the line say that, not that each reply waits.
    b.type_line("");
    bt = b
        .wait_for(
            screen,
            "Some replies to alice can still go out without asking you.",
        )
        .1;
    b.type_line("allow alice --without-asking");
    bt = b
        .wait_for(bt, "Press Return to leave permissions unchanged:")
        .1;
    b.type_line("y");
    bt = b
        .wait_for(
            bt,
            "alice's inbox now gets automatic replies about general,",
        )
        .1;
    bt = b.wait_for(bt, "from this 1 fact only.").1;
    a.type_line("ask bob When is the seed order due?");
    at = a.wait_for(at, &asked("bob")).1;
    let (lines, next) = answer_lines(&a, at, "bob", "When is the seed order due?");
    assert_eq!(
        lines[0], "   The seed order is due on 2030-03-01.",
        "{lines:?}"
    );
    at = next;
    bt = b
        .wait_for(bt, "* A reply was sent to alice without asking you.")
        .1;
    assert!(
        !b.text()
            .lines()
            .skip(bt.saturating_sub(4))
            .any(|l| l.contains(WAITING)),
        "{}",
        b.text()
    );
    // A fact added after the yes is not under it: a reply that carries it waits.
    b.type_line("fact add");
    bt = b.wait_for(bt, "The fact, in one line:").1;
    b.type_line("The seed delivery is due on 2030-04-15.");
    bt = b.wait_for(bt, "Source:").1;
    b.type_line("order email");
    bt = b.wait_for(bt, "The date of that source").1;
    b.type_line("2029-12-05");
    bt = b.wait_for(bt, "[y = yes / Return = no]").1;
    b.type_line("y");
    bt = b.wait_for(bt, "Save this fact? [y = yes / Return = no]").1;
    b.type_line("y");
    bt = b
        .wait_for(
            bt,
            "Saved. A reply that includes this fact waits for your review.",
        )
        .1;
    a.type_line("ask bob When is the seed delivery due?");
    at = a.wait_for(at, &asked("bob")).1;
    bt = b.wait_for(bt, WAITING).1;
    // Going back asks its own question, and review-first holds again.
    b.type_line("allow alice");
    bt = b
        .wait_for(bt, "Switch alice's inbox back to review-first for general?")
        .1;
    bt = b.wait_for(bt, "[y = yes / Return = no]").1;
    b.type_line("y");
    bt = b
        .wait_for(bt, "Replies about general now wait for your review.")
        .1;
    a.type_line("ask bob When is the seed order due?");
    at = a.wait_for(at, &asked("bob")).1;
    bt = b.wait_for(bt, WAITING).1;
    assert!(
        !b.text()
            .lines()
            .skip(bt)
            .any(|l| l.contains("without asking you.")),
        "{}",
        b.text()
    );

    // A question with a short validity that Bob does not review closes unanswered: Alice
    // is told, with her question and its validity.
    a.type_line("ask bob --minutes 1 When is the seed harvest due?");
    at = a
        .wait_for(at, "Asked bob. No answer yet: bob may need to approve it.")
        .1;
    at = a.wait_for(at, "  It stays open for 1 minute.").1;
    bt = b.wait_for(bt, WAITING).1;
    at = a
        .wait_for(
            at,
            "* Your question to bob \"When is the seed harvest due?\" got no answer before",
        )
        .1;
    at = a.wait_for(at, "  its time ran out (1 minute).").1;
    at = a
        .wait_for(
            at,
            "  bob may not have seen it. Ask again if you still need it.",
        )
        .1;

    // A rename changes only the name: the pairing ID still works, the new name too.
    a.type_line("rename bob robert");
    a.type_line("peers");
    a.wait_for(at, "robert: pairing-0001,");

    // Alice quits with two questions that Bob still can answer, those he is asked about below.
    a.type_line("quit");
    at = a
        .wait_for(at, "You asked robert 2 questions that are still open.")
        .1;
    at = a
        .wait_for(at, "  If you quit now, you will not see the answers.")
        .1;
    at = a
        .wait_for(at, "  To get them, you would have to ask again.")
        .1;
    at = a
        .wait_for(at, "  Quit anyway? [y = quit / Return = stay]")
        .1;
    a.type_line("y");
    a.wait_for(at, "Your inbox is closed.");
    // Bob quits with two replies waiting for him (the seed delivery and the last seed
    // order question): asked first. Return stays; y quits.
    let quit_question = "2 replies to alice are waiting and will be dropped;";
    let quit_choice = "  Review them first, or quit anyway? [y = quit / Return = stay]";
    b.type_line("quit");
    bt = b.wait_for(bt, quit_question).1;
    bt = b.wait_for(bt, "  alice will not be told.").1;
    bt = b.wait_for(bt, quit_choice).1;
    b.type_line("");
    b.type_line("peers");
    bt = b.wait_for(bt, "alice: pairing-").1;
    assert!(!b.text().contains("Your inbox is closed."), "{}", b.text());
    b.type_line("quit");
    bt = b.wait_for(bt, quit_question).1;
    bt = b.wait_for(bt, "  alice will not be told.").1;
    bt = b.wait_for(bt, quit_choice).1;
    b.type_line("y");
    b.wait_for(bt, "Your inbox is closed.");
    // Reopened, an inbox says who is in it, by name.
    let mut again = alice.run();
    let gt = again.wait_for(0, "Your contacts: robert.").1;
    // Bob's fact and rule were written: his inbox opened again loads one more of each.
    let mut bob_again = bob.run();
    bob_again.wait_for(0, "Your inbox is open in this window. It holds 5 facts.");
    // Who may ask, after the contacts: not alice. `allow` gave her a rule whose replies
    // wait, but Bob's example rules also answer her without asking in another project, so
    // "each reply waits for you" would not be true of her and is not said.
    bob_again.wait_for(0, "Your contacts: alice.");
    bob_again.type_line("quit");
    bob_again.wait_for(0, "Your inbox is closed.");
    assert!(
        !bob_again.text().contains("may ask you"),
        "{}",
        bob_again.text()
    );
    let _ = bt;

    own_lines_within_80(&a.text());
    own_lines_within_80(&b.text());
    own_lines_within_80(&bob_again.text());

    // The relay goes away while Alice's inbox is open. Her question waits in it, and after
    // a while she is told so, once. Quitting would lose it: asked first. Return stays; y
    // quits.
    relay.stop();
    again.type_line("ask robert Is the seed delivery on time?");
    let not_yet = "Your inbox cannot yet confirm whether your question to robert was sent.";
    let gt = again.wait_for(gt, &format!("* {not_yet}")).1;
    let gt = again
        .wait_for(
            gt,
            "  Keep this inbox open. It can retry while the question is open.",
        )
        .1;
    let mut gt = again
        .wait_for(gt, "  If you ask again, robert may get it twice.")
        .1;
    let choice = "  Quit anyway? [y = quit / Return = stay]";
    for answer in ["", "y"] {
        again.type_line("quit");
        gt = again.wait_for(gt, not_yet).1;
        gt = again.wait_for(gt, "  If you quit now, it may be lost.").1;
        gt = again.wait_for(gt, choice).1;
        again.type_line(answer);
    }
    again.wait_for(gt, "Your inbox is closed.");
    assert!(!again.text().contains("Asked robert."), "{}", again.text());
    assert_eq!(again.text().matches("* Your inbox cannot yet").count(), 1);
    own_lines_within_80(&again.text());
}

/// Decision 015, 1: a session stopped (SIGTERM) while `accept` waits for the pasted block,
/// or for the typed answer to its code, ends at once with no more input; the terminal is
/// put back (canonical input again, paste marking off) and nothing is paired.
#[test]
fn a_session_stopped_during_pairing_puts_the_terminal_back() {
    let root = scratch("cli-session-stop");
    let relay = DevRelay::start(&format!("t-{}-sessionstop", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    let mut a = alice.run();
    let at = a.wait_for(0, "Your inbox is open in this window.").1;
    a.type_line("invite");
    let (invite, _, _) = block_and_code(&a, at, "AIP1-INVITE");

    for answer_step in [false, true] {
        let mut command = bob.command(&["run"]);
        command.env("PTY_BRIDGE_REPORT_MODE", "1");
        let mut b = Running::start_on_terminal(command);
        let mut bt = b.wait_for(0, "Your inbox is open in this window.").1;
        b.type_line("accept");
        bt = b.wait_for(bt, "Paste the block you were sent").1;
        if answer_step {
            paste(&mut b, &invite);
            b.wait_for(bt, "Is it the same, every digit?");
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        // SAFETY: kill sends a signal to the bridge this test started; it passes it on.
        unsafe { libc::kill(b.child.id() as i32, libc::SIGTERM) };
        let start = std::time::Instant::now();
        let status = wait_exit(&mut b.child, "bob's session");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "the session did not stop promptly"
        );
        assert!(status.success(), "{status} / {}", b.text());
        // The mode report is the bridge's last line, after everything the terminal showed:
        // waiting for it means the snapshot holds all of the session's output.
        b.wait_for(0, "TTY-MODE");
        let shown = b.text();
        assert!(shown.contains("TTY-MODE icanon=1"), "{shown:?}");
        let (on, off) = (shown.rfind("\x1b[?2004h"), shown.rfind("\x1b[?2004l"));
        assert!(on.is_some() && off > on, "paste marking left on: {shown:?}");
        assert!(
            !shown.contains("Accepted, but the name could not be saved"),
            "{shown}"
        );
        let (status, _) = bob.once(&["status"], "");
        assert!(status.contains("status: 0 pairings"), "{status}");
    }
    a.type_line("quit");
    a.wait_for(0, "Your inbox is closed.");
    relay.stop();
}

/// Decision 015, 3: a name that cannot be written stops the inbox, as any failed write of its
/// state does; no later name is taken in that session, and the inbox opened again has the
/// mapping its file has (here: no name).
#[test]
fn a_name_that_cannot_be_saved_stops_the_inbox() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return; // root writes through a read-only folder
    }
    let root = scratch("cli-name-write");
    let relay = DevRelay::start(&format!("t-{}-namewrite", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    pair_by_code(&alice, &bob);
    let mut a = alice.run();
    let mut at = a.wait_for(0, "Your inbox is open in this window.").1;
    // The inbox's folder can no longer be written: the next state write fails.
    let mode = std::fs::metadata(&alice.dir).unwrap().permissions().mode();
    std::fs::set_permissions(&alice.dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    a.type_line("rename pairing-0001 sam");
    at = a.wait_for(at, "Not done:").1;
    a.type_line("rename pairing-0001 ann");
    at = a
        .wait_for(at, "the agent stopped after a failed write of its state")
        .1;
    std::fs::set_permissions(&alice.dir, std::fs::Permissions::from_mode(mode)).unwrap();
    a.type_line("rename pairing-0001 ann");
    at = a
        .wait_for(at, "the agent stopped after a failed write of its state")
        .1;
    // In the same session, with the folder writable again: the name whose save failed is
    // neither shown nor taken, and a later write does not record it.
    a.type_line("peers");
    at = a
        .wait_for(at, "pairing-0001 (no name yet: rename pairing-0001 <name>)")
        .1;
    a.type_line("revoke sam");
    at = a.wait_for(at, "No contact is called sam").1;
    a.type_line("revoke pairing-0001");
    a.type_line("peers");
    a.wait_for(at, "(revoked)");
    a.type_line("quit");
    a.wait_for(0, "Your inbox is closed.");
    let state = std::fs::read_to_string(alice.dir.join("state.json")).unwrap();
    assert!(
        !state.contains("\"sam\""),
        "the failed name was written: {state}"
    );
    // Opened again: the file's mapping, which never got a name.
    let mut again = alice.run();
    let ot = again.wait_for(0, "Your inbox is open in this window.").1;
    again.type_line("peers");
    again.wait_for(ot, "pairing-0001 (no name yet: rename pairing-0001 <name>)");
    again.type_line("quit");
    again.wait_for(0, "Your inbox is closed.");
    relay.stop();
}
