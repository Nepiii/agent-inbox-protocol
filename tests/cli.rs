//! The command-line program end to end, on the local test relay, with two synthetic
//! owners: `init`, `pair invite / accept / confirm`, and `run` with typed commands.
//! The program's functions are called as the binary calls them; only the terminal is
//! replaced (lines written into a pipe, output collected) and the two secrets come from
//! the test instead of a prompt.
//!
//! Shown here, as the pilot's acceptance asks:
//! - an authorised project question gets a reply with its source;
//! - a billing answer needs the owner's approval, an edit makes the shown revision
//!   void, and the edited text is what arrives;
//! - a denied activity query gets the uniform refusal, and no fact is shown for it;
//! - the owner's listing and the owner's other output carry no reply or fact text
//!   until the owner asks to see a reply.

mod common;

use std::{
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use agent_inbox::cli::{self, Failure, Secret, Secrets};
use common::*;
use serde_json::json;
use tokio::io::AsyncWriteExt;

/// The two secrets of one synthetic owner, made up for this run.
struct Fixed {
    passphrase: String,
    password: String,
}

impl Fixed {
    fn new(name: &str) -> Self {
        Self {
            passphrase: format!("synthetic-store-{name}-{}", std::process::id()),
            password: format!("synthetic-account-{name}-{}", std::process::id()),
        }
    }
}

impl Secrets for &Fixed {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        Ok(match secret {
            Secret::StorePassphrase => self.passphrase.clone(),
            Secret::AccountPassword => self.password.clone(),
            // These relays register openly: an invitation is never asked for.
            Secret::RegistrationToken => return Err(Failure::secret("no invitation in this test")),
        })
    }
}

/// What a terminal shows, shared between the program and the test.
#[derive(Clone, Default)]
struct Screen(Arc<Mutex<Vec<u8>>>);

impl Write for Screen {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Screen {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
    /// Waits until the screen shows `needle`, at most `seconds`.
    async fn wait_for(&self, needle: &str, seconds: u64) -> String {
        for _ in 0..seconds * 10 {
            let text = self.text();
            if text.contains(needle) {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "the screen never showed {needle:?}; it shows:\n{}",
            self.text()
        );
    }
    /// Waits at most `seconds` for the complete `Asked <who>.` line of the `n`-th question
    /// asked (counting from 0). That line is printed once the question is committed; it
    /// does not show the request ID.
    async fn asked(&self, n: usize, who: &str, seconds: u64) {
        let start = format!("Asked {who}. No answer yet:");
        for _ in 0..seconds * 10 {
            let text = self.text();
            let complete = text
                .split_inclusive('\n')
                .filter(|l| l.ends_with('\n') && l.starts_with(&start))
                .nth(n);
            if complete.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("question {n} was not asked:\n{}", self.text());
    }
}

/// An answer from `who` to `question` as the asker's screen shows it: its header, each
/// statement with its source line, and the closing line.
fn answer_block(who: &str, question: &str, lines: &[&str]) -> String {
    let mut block = format!("* {who} answered your question \"{question}\":\n");
    for line in lines {
        block.push_str(&format!("   {line}\n"));
    }
    block.push_str(&format!(
        "  This is {who}'s data. Agent Inbox has not checked it.\n"
    ));
    block
}

const BILLING: &str = "Invoice 7 for the seed order is 120 euros.";
const EDITED: &str = "Invoice 7 for the seed order is 120 euros, payable on delivery.";
const DEADLINE: &str = "Seed order is due on 2030-03-01.";
const ACTIVITY: &str = "The owner worked on the seed order on Tuesday evening.";

/// Bob's own rules and facts, for the pairing he will have with Alice.
fn bob_records(dir: &Path, pairing: &str) {
    let mut rules: Vec<serde_json::Value> = serde_json::from_value(example("rules")).unwrap();
    for rule in &mut rules {
        rule["peer"] = json!(pairing);
    }
    std::fs::write(dir.join("rules.json"), serde_json::to_vec(&rules).unwrap()).unwrap();
    let facts = json!([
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

#[tokio::test(flavor = "multi_thread")]
async fn two_owners_pair_ask_and_approve_through_the_program() {
    // A relay for this run alone, so that what it stores can be searched afterwards.
    let private_relay = start_relay("cli-acceptance");
    let relay = &private_relay.base;
    let root = scratch("cli");
    let (dir_a, dir_b) = (root.join("alice"), root.join("bob"));
    let user = |name: &str| format!("cli-{name}-{}", std::process::id());
    let (alice, bob) = (Fixed::new("alice"), Fixed::new("bob"));

    cli::init(&dir_a, relay, &user("alice"), "ALICEDEVICE", &mut &alice)
        .await
        .unwrap();
    cli::init(&dir_b, relay, &user("bob"), "BOBDEVICE", &mut &bob)
        .await
        .unwrap();
    // The store directories are for their owners only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir_b).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    let invite = cli::pair_invite(&dir_a, 10, &mut &alice).await.unwrap();
    let (pb, acceptance) = cli::pair_accept(&dir_b, &invite, &mut &bob).await.unwrap();
    let pa = cli::pair_confirm(&dir_a, &acceptance, &mut &alice)
        .await
        .unwrap();
    bob_records(&dir_b, &pb);

    let (screen_a, screen_b) = (Screen::default(), Screen::default());
    let (mut keys_a, input_a) = tokio::io::duplex(4096);
    let (mut keys_b, input_b) = tokio::io::duplex(4096);
    let (mut alice_secrets, mut bob_secrets) = (&alice, &bob);
    let run_a = cli::run(
        &dir_a,
        &mut alice_secrets,
        tokio::io::BufReader::new(input_a),
        screen_a.clone(),
    );
    // Every fact Bob's runtime reads is recorded (test-only entry point).
    let read: agent_inbox::inbox::ReadLog = Default::default();
    let run_b = cli::run_observed(
        &dir_b,
        &mut bob_secrets,
        tokio::io::BufReader::new(input_b),
        screen_b.clone(),
        read.clone(),
    );

    let script = async {
        screen_a
            .wait_for("Type help for all the commands.", 30)
            .await;
        screen_b
            .wait_for("Type help for all the commands.", 30)
            .await;
        // Alice's agent joins the pairing room on its first rounds with the relay.
        tokio::time::sleep(Duration::from_secs(3)).await;

        // 1. An authorised project question.
        let lines = format!(
            "ask {pa} --type fact.lookup --project example-garden-app --minutes 30\nWhat deadline did we agree for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        screen_a.asked(0, &pa, 30).await;
        screen_a
            .wait_for(
                &answer_block(
                    &pa,
                    "What deadline did we agree for the seed order?",
                    &[
                        DEADLINE,
                        "source note:example-001, recorded 2030-02-10T09:00:00Z",
                    ],
                ),
                30,
            )
            .await;

        // 2. A billing question: held for Bob, who is told only that something waits.
        let lines = format!(
            "ask {pa} --type billing.question --project example-garden-app --minutes 30\nWhat is the invoice amount for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        screen_a.asked(1, &pa, 30).await;
        let alert = screen_b
            .wait_for("* A reply is waiting for you. Type:  review", 30)
            .await;
        assert!(!alert.contains(BILLING) && !alert.contains("note:example-003"));

        // Bob lists (no text), shows (text), edits (a new revision), and tries to
        // approve the revision he was shown before the edit: refused. Then approves
        // the new one.
        keys_b.write_all(b"held\n").await.unwrap();
        let listing = screen_b
            .wait_for(&format!(" from {pb}: billing.question"), 10)
            .await;
        // The request ID, from Bob's listing (the asker's screen does not show it).
        let line = listing
            .lines()
            .find(|l| l.starts_with("1. request req-") && l.contains("revision "))
            .unwrap()
            .to_owned();
        let second = line.split_whitespace().nth(2).unwrap().to_owned();
        let shown_revision: u64 = line
            .split("revision ")
            .nth(1)
            .and_then(|rest| rest.split(',').next())
            .unwrap()
            .parse()
            .unwrap();
        assert!(listing.contains(&second) && listing.contains("billing.question"));
        assert!(!listing.contains(BILLING), "the listing shows reply text");
        keys_b.write_all(b"show 1\n").await.unwrap();
        screen_b.wait_for(BILLING, 10).await;
        keys_b
            .write_all(format!("edit 1 1\n{EDITED}\n").as_bytes())
            .await
            .unwrap();
        let edited = shown_revision + 1;
        screen_b
            .wait_for(&format!("This is now revision {edited}"), 10)
            .await;
        // The revision Bob was shown before the edit no longer counts.
        keys_b
            .write_all(format!("approve 1 {shown_revision}\n").as_bytes())
            .await
            .unwrap();
        screen_b.wait_for("Show it first", 10).await;
        // Nor can the new one be approved before it was shown.
        keys_b
            .write_all(format!("approve 1 {edited}\n").as_bytes())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            screen_b.text().matches("Show it first").count(),
            2,
            "an unshown revision was decided"
        );
        // Shown, then approved: this is what goes out.
        keys_b.write_all(b"show 1\n").await.unwrap();
        screen_b.wait_for(&format!("Revision {edited}."), 10).await;
        keys_b
            .write_all(format!("approve 1 {edited}\n").as_bytes())
            .await
            .unwrap();
        screen_b
            .wait_for(&format!("* Reply to request {second} from {pb}: sent."), 30)
            .await;
        // Exactly the edited text arrives.
        screen_a
            .wait_for(
                &answer_block(
                    &pa,
                    "What is the invoice amount for the seed order?",
                    &[
                        EDITED,
                        "source note:example-003, recorded 2026-11-01T12:00:00Z",
                    ],
                ),
                30,
            )
            .await;

        // 3. A denied activity query: the uniform refusal, no fact.
        let lines = format!(
            "ask {pa} --type activity.query --project example-garden-app --minutes 30\nWhat did the owner work on for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        screen_a.asked(2, &pa, 30).await;
        // Its outcome names the question in Alice's words, whatever the outcome.
        let needle = "your question \"What did the owner work on for the seed order?\"";
        let shown = screen_a.wait_for(needle, 30).await;
        let refusal_line = shown.lines().find(|l| l.contains(needle)).unwrap();
        assert!(
            refusal_line.starts_with(&format!("* {pa}'s inbox ")),
            "{refusal_line}"
        );
        assert!(!shown.contains(ACTIVITY), "an activity fact was shown");

        keys_a.write_all(b"quit\n").await.unwrap();
        keys_b.write_all(b"quit\n").await.unwrap();
    };

    let (a, b, ()) = tokio::time::timeout(Duration::from_secs(180), async {
        tokio::join!(run_a, run_b, script)
    })
    .await
    .expect("the run did not finish");
    a.unwrap();
    b.unwrap();

    // Over the whole run, Bob's screen shows reply text only after he asked to see it,
    // and never the activity fact.
    let bob_screen = screen_b.text();
    let before_show = bob_screen.split("Request ").next().unwrap();
    assert!(!before_show.contains(BILLING), "reply text before show");
    assert!(!bob_screen.contains(ACTIVITY) && !bob_screen.contains(DEADLINE));
    // No secret appears on either screen.
    for screen in [&bob_screen, &screen_a.text()] {
        for secret in [
            &alice.passphrase,
            &alice.password,
            &bob.passphrase,
            &bob.password,
        ] {
            assert!(!screen.contains(secret.as_str()));
        }
    }
    // And no access token was written into either directory.
    for dir in [&dir_a, &dir_b] {
        let config = std::fs::read_to_string(dir.join("config.json")).unwrap();
        assert!(!config.contains("token"), "{config}");
    }

    // (3) The denied activity query touched no private source: Bob's runtime read the
    // facts for the two allowed questions, and never the activity fact.
    let read = read.lock().unwrap().clone();
    assert!(
        read.contains(&"fact-0001".to_owned()),
        "positive control: {read:?}"
    );
    assert!(
        read.contains(&"fact-billing".to_owned()),
        "positive control: {read:?}"
    );
    assert!(
        !read.contains(&"fact-activity".to_owned()),
        "the activity fact was read"
    );

    // (4) The relay this run used cannot read the contents: none of the session's
    // plaintext is in anything it stored. Positive control on the same relay: an
    // unencrypted message, sent outside the protocol by a third synthetic account, is
    // found by the same search.
    let canary = format!("CANARY-cli-unencrypted-{}", std::process::id());
    let third = register(&private_relay, "cli-canary", "CANARYDEVICE").await;
    let tap = Tap::new(&third);
    let room = tap
        .raw(
            agent_inbox::transport::Method::Post,
            "/_matrix/client/v3/createRoom",
            Some(json!({})),
        )
        .await
        .unwrap()["room_id"]
        .as_str()
        .unwrap()
        .to_owned();
    tap.raw(
        agent_inbox::transport::Method::Put,
        &format!("/_matrix/client/v3/rooms/{room}/send/m.room.message/canary"),
        Some(json!({ "msgtype": "m.text", "body": canary })),
    )
    .await
    .unwrap();
    let needles = [
        "What deadline did we agree for the seed order?",
        "What is the invoice amount for the seed order?",
        "What did the owner work on for the seed order?",
        DEADLINE,
        BILLING,
        EDITED,
        ACTIVITY,
        "note:example-001",
        "note:example-003",
        "example-garden-app",
        "billing.question",
        "activity.query",
    ];
    // What this checks depends on the relay, and is limited to it:
    // - The pinned Tuwunel (the default and CI's relay): a snapshot of its files taken
    //   after it has been stopped cleanly (common::Relay::stop_cleanly; it buffers recent
    //   writes in memory while it runs, and a clean stop writes out what it holds). The
    //   positive control, the unencrypted canary sent last, must be in a file under its
    //   RocksDB directory.
    // - The optional local Synapse (AGENT_INBOX_TEST_RELAY=synapse): it is not stopped
    //   here, and its files are read while it runs, with no claim of a settled snapshot.
    //   The control must be in its SQLite database files (homeserver.db and companions).
    // In both, none of the session's known synthetic plaintext markers appears, as literal
    // bytes, in any file of the relay's directory, and a control hit outside the database
    // (a log) does not count. The control shows the search can see what the database held
    // at that point. It is not a general guarantee about every earlier state of the relay,
    // or about encodings other than the literal bytes searched; what the relay sees while
    // running is shown by the recorded transport in tests/exchange.rs, not here.
    private_relay.stop_cleanly();
    let files = files_under(&private_relay.dir);
    let mut unreadable = Vec::new();
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else {
            unreadable.push(path.clone());
            continue;
        };
        for needle in needles {
            assert!(
                !contains(&bytes, needle),
                "{needle:?} is readable in the relay's {}",
                path.display()
            );
        }
    }
    // A file that could not be read is not evidence of anything.
    assert!(
        unreadable.is_empty(),
        "relay files not searched: {unreadable:?}"
    );
    assert!(
        found_in_database(&private_relay.dir, &canary),
        "the unencrypted canary was not found in the relay's database files ({} files searched): the search cannot see stored content",
        files.len()
    );
}

/// The canary control counts only a hit in the relay's database files, for each backend's
/// own layout: the same marker in a log alone, in the other backend's layout, or nowhere,
/// does not pass it.
#[test]
fn the_stored_content_control_needs_the_database_not_the_log() {
    let marker = "CANARY-control-scope-synthetic";
    // Tuwunel: its RocksDB directory, db/.
    let dir = scratch("control-scope-tuwunel");
    std::fs::create_dir_all(dir.join("db")).unwrap();
    std::fs::write(dir.join("db/000001.log"), b"other bytes").unwrap();
    assert!(
        !found_in_store(&dir, marker, false),
        "found with no hit at all"
    );
    std::fs::write(dir.join("homeserver.log"), marker).unwrap();
    assert!(
        !found_in_store(&dir, marker, false),
        "a log-only hit passed the control"
    );
    std::fs::write(dir.join("homeserver.db"), marker).unwrap();
    assert!(
        !found_in_store(&dir, marker, false),
        "a hit in the other backend's layout passed the control"
    );
    std::fs::write(dir.join("db/000002.sst"), format!("x{marker}y")).unwrap();
    assert!(
        found_in_store(&dir, marker, false),
        "a database hit was not found"
    );
    let _ = std::fs::remove_dir_all(&dir);
    // Synapse: its SQLite database homeserver.db and companions; there is no db/.
    let dir = scratch("control-scope-synapse");
    std::fs::write(dir.join("homeserver.db"), b"other bytes").unwrap();
    assert!(
        !found_in_store(&dir, marker, true),
        "found with no hit at all"
    );
    std::fs::write(dir.join("homeserver.log"), marker).unwrap();
    assert!(
        !found_in_store(&dir, marker, true),
        "a log-only hit passed the control"
    );
    std::fs::create_dir_all(dir.join("db")).unwrap();
    std::fs::write(dir.join("db/000001.sst"), marker).unwrap();
    assert!(
        !found_in_store(&dir, marker, true),
        "a hit in the other backend's layout passed the control"
    );
    std::fs::write(dir.join("homeserver.db-wal"), format!("x{marker}y")).unwrap();
    assert!(
        found_in_store(&dir, marker, true),
        "a hit in the SQLite write-ahead log was not found"
    );
    std::fs::remove_file(dir.join("homeserver.db-wal")).unwrap();
    std::fs::write(dir.join("homeserver.db"), format!("x{marker}y")).unwrap();
    assert!(
        found_in_store(&dir, marker, true),
        "a hit in the SQLite database was not found"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A relay front on 127.0.0.1: it forwards to `relay` until it is made silent, and then
/// accepts connections and answers none, counting them. The inbox stays bound to one
/// origin, as Decision 004's binding requires (a config.json pointed elsewhere is refused
/// before anything is sent), while the test controls whether that origin answers.
struct Front {
    base: String,
    silent: std::sync::Arc<std::sync::atomic::AtomicBool>,
    seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Front {
    fn start(relay: &str) -> Self {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let upstream = relay.strip_prefix("http://").unwrap().to_owned();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let silent = std::sync::Arc::new(AtomicBool::new(false));
        let seen = std::sync::Arc::new(AtomicUsize::new(0));
        let (quiet, count) = (silent.clone(), seen.clone());
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                let Ok(client) = stream else { continue };
                if quiet.load(Ordering::SeqCst) {
                    count.fetch_add(1, Ordering::SeqCst);
                    held.push(client);
                    continue;
                }
                let Ok(server) = std::net::TcpStream::connect(&upstream) else {
                    continue;
                };
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(std::net::Shutdown::Both);
                    });
                }
            }
        });
        Self { base, silent, seen }
    }

    fn silence(&self) {
        self.silent.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn forward(&self) {
        self.silent
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    fn seen(&self) -> usize {
        self.seen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether a connection came in the next 300 ms (while silent).
    fn contacted(&self) -> bool {
        let before = self.seen();
        std::thread::sleep(Duration::from_millis(300));
        self.seen() > before
    }
}

/// The program refuses a directory it must not use before it reads its files or asks
/// any relay anything: a directory others can enter, and one that another process has
/// open. And at start it deletes due ciphertext before it logs in, so that this
/// happens even when the login fails.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_asked_of_the_relay_before_the_store_is_checked_locked_and_cleaned() {
    let front = Front::start(&relay().base);
    let root = scratch("cli-startup");
    let dir = root.join("owner");
    let owner = Fixed::new("startup");
    cli::init(
        &dir,
        &front.base,
        &format!("cli-startup-{}", std::process::id()),
        "STARTDEVICE",
        &mut &owner,
    )
    .await
    .unwrap();
    // The inbox's own relay now answers nothing, and counts what reaches it.
    front.silence();

    // Positive control: a usable directory does contact the relay. The local phase
    // before that takes CPU-bound time of its own (opening the store derives its key
    // from the passphrase: about 1.4 s in this debug build on an idle machine, more on
    // a busy or slower one), so this waits for the connection itself rather than for a
    // fixed time. Then the attempt is dropped and any further connection it opened is
    // cleared, so the checks below start clean.
    let started = std::time::Instant::now();
    let reached = {
        let mut usable = &owner;
        let attempt = cli::pair_invite(&dir, 10, &mut usable);
        tokio::pin!(attempt);
        loop {
            tokio::select! {
                ended = &mut attempt => panic!(
                    "the attempt ended (ok: {}) before the relay was contacted",
                    ended.is_ok()
                ),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            if front.seen() > 0 {
                break true;
            }
            if started.elapsed() > Duration::from_secs(60) {
                break false;
            }
        }
    };
    assert!(
        reached,
        "positive control: the relay was not contacted within {:?}",
        started.elapsed()
    );
    // The attempt is dropped; let any connection it had started arrive and be counted.
    std::thread::sleep(Duration::from_millis(300));

    // A directory others can enter.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o770)).unwrap();
        let refused = cli::pair_invite(&dir, 10, &mut &owner).await;
        assert!(matches!(&refused, Err(Failure(why, ..)) if why.contains("must be mode 700")));
        assert!(!front.contacted(), "an unsafe store led to a relay call");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    // A directory in use.
    let holder = agent_inbox::agent::Claimed::new(&dir, false).unwrap();
    // A one-shot command keeps its words; the session says it in the golden path's.
    for (refused, said) in [
        (
            cli::pair_invite(&dir, 10, &mut &owner).await.map(drop),
            "run is using this inbox",
        ),
        (
            cli::run(&dir, &mut &owner, &b""[..], Screen::default()).await,
            "This inbox is already open in another window. Use that window, or type quit there first.",
        ),
    ] {
        assert!(
            matches!(&refused, Err(Failure(why, cli::Exit::Busy, "store-in-use")) if why == said || why.contains(said)),
            "{:?}",
            refused.err().map(|Failure(why, ..)| why)
        );
    }
    assert!(!front.contacted(), "a store in use led to a relay call");
    drop(holder);

    // Due ciphertext is deleted before the login, which here fails.
    front.forward();
    let past = time::OffsetDateTime::now_utc() - time::Duration::minutes(1);
    agent_inbox::agent::plant_stored_ciphertext(&dir, &owner.passphrase, "pairing-0001", past)
        .await
        .unwrap();
    let stored = || agent_inbox::agent::stored_ciphertext_in(&dir, &owner.passphrase);
    assert_eq!(stored().await.unwrap(), 1, "positive control");
    let wrong = Fixed {
        passphrase: owner.passphrase.clone(),
        password: "not-the-password".into(),
    };
    assert!(
        cli::pair_invite(&dir, 10, &mut &wrong).await.is_err(),
        "logged in with a wrong password"
    );
    assert_eq!(stored().await.unwrap(), 0, "not deleted before the login");
}

/// At start the program deletes due ciphertext even when the owner's other files are
/// broken: with a malformed rules.json, and with the marker file missing, `run` fails,
/// but the expired entry is gone from the store, and no relay was contacted.
#[tokio::test(flavor = "multi_thread")]
async fn due_ciphertext_is_deleted_even_when_the_owner_files_are_broken() {
    let root = scratch("cli-broken-files");
    let owner = Fixed::new("broken");
    for (n, breakage) in ["malformed rules", "missing markers"]
        .into_iter()
        .enumerate()
    {
        let front = Front::start(&relay().base);
        let dir = root.join(format!("owner-{n}"));
        cli::init(
            &dir,
            &front.base,
            &format!("cli-broken-{n}-{}", std::process::id()),
            "BROKENDEVICE",
            &mut &owner,
        )
        .await
        .unwrap();
        let past = time::OffsetDateTime::now_utc() - time::Duration::minutes(1);
        agent_inbox::agent::plant_stored_ciphertext(&dir, &owner.passphrase, "pairing-0001", past)
            .await
            .unwrap();
        let stored = || agent_inbox::agent::stored_ciphertext_in(&dir, &owner.passphrase);
        assert_eq!(stored().await.unwrap(), 1, "positive control");
        match breakage {
            "malformed rules" => std::fs::write(dir.join("rules.json"), b"{ not json").unwrap(),
            _ => std::fs::remove_file(dir.join("markers.json")).unwrap(),
        }
        front.silence();
        let ran = cli::run(&dir, &mut &owner, &b""[..], Screen::default()).await;
        assert!(ran.is_err(), "{breakage}: ran with broken files");
        assert_eq!(
            stored().await.unwrap(),
            0,
            "{breakage}: due ciphertext kept"
        );
        assert!(!front.contacted(), "{breakage}: the relay was contacted");
        assert_eq!(front.seen(), 0, "{breakage}: the relay was contacted");
        let why = ran.err().map(|e| e.0).unwrap_or_default();
        assert!(
            !why.contains("nothing was sent"),
            "{breakage}: refused by the binding: {why}"
        );
    }
}

/// Secrets where the relay password cannot be had (for example an unattended start
/// with only the passphrase injected).
struct PassphraseOnly(String);

impl Secrets for &PassphraseOnly {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        match secret {
            Secret::StorePassphrase => Ok(self.0.clone()),
            Secret::AccountPassword => Err(Failure::secret("no relay password available")),
            Secret::RegistrationToken => Err(Failure::secret("no invitation in this test")),
        }
    }
}

/// Deleting due ciphertext needs the store passphrase only: with the relay password
/// unavailable, the command fails, but the expired entry is gone from the store, and
/// no relay was contacted.
#[tokio::test(flavor = "multi_thread")]
async fn due_ciphertext_is_deleted_with_the_passphrase_alone() {
    let front = Front::start(&relay().base);
    let root = scratch("cli-passphrase-only");
    let dir = root.join("owner");
    let owner = Fixed::new("passphrase-only");
    cli::init(
        &dir,
        &front.base,
        &format!("cli-ponly-{}", std::process::id()),
        "PONLYDEVICE",
        &mut &owner,
    )
    .await
    .unwrap();
    let past = time::OffsetDateTime::now_utc() - time::Duration::minutes(1);
    agent_inbox::agent::plant_stored_ciphertext(&dir, &owner.passphrase, "pairing-0001", past)
        .await
        .unwrap();
    let stored = || agent_inbox::agent::stored_ciphertext_in(&dir, &owner.passphrase);
    assert_eq!(stored().await.unwrap(), 1, "positive control");
    front.silence();
    let only = PassphraseOnly(owner.passphrase.clone());
    for attempt in ["run", "pair invite"] {
        let failed = match attempt {
            "run" => cli::run(&dir, &mut &only, &b""[..], Screen::default()).await,
            _ => cli::pair_invite(&dir, 10, &mut &only).await.map(drop),
        };
        assert!(
            failed.is_err(),
            "{attempt}: went ahead without the relay password"
        );
    }
    assert_eq!(
        stored().await.unwrap(),
        0,
        "due ciphertext kept without the relay password"
    );
    assert!(!front.contacted(), "the relay was contacted");
    assert_eq!(front.seen(), 0, "the relay was contacted");
}

/// A user name the relay already has is refused in words at `init`: what happened and
/// the safe step (another `--user`), as a refusal (exit 1), with no advice to reset any
/// relay. The failed `init` may leave its directory, lock and an empty `crypto/` (made
/// by the directory check before the relay is contacted), but no `config.json` and no
/// key material. Any other refusal of the registration keeps its plain report (here a
/// user name the relay does not accept), and a fresh name is registered (control).
#[tokio::test(flavor = "multi_thread")]
async fn a_taken_user_name_is_refused_in_words() {
    let relay = &relay().base;
    let root = scratch("cli-taken");
    let owner = Fixed::new("taken");
    let name = format!("cli-taken-{}", std::process::id());
    cli::init(
        &root.join("first"),
        relay,
        &name,
        "TAKENDEVICE",
        &mut &owner,
    )
    .await
    .unwrap();

    let second = root.join("second");
    let refused = cli::init(&second, relay, &name, "TAKENDEVICE2", &mut &owner)
        .await
        .expect_err("a taken name was registered again");
    let Failure(why, exit, ..) = refused;
    assert!(why.contains("already taken on this relay"), "{why}");
    assert!(why.ends_with("choose another --user"), "{why}");
    assert!(!why.contains("reset"), "a reset is suggested: {why}");
    assert_eq!(exit, cli::Exit::Refused);
    assert!(!why.contains(&owner.password), "{why}");
    assert!(
        !second.join("config.json").exists(),
        "an owner file was written"
    );
    // The directory check before any contact may make the directory, its lock and an
    // empty `crypto/`; no key material was made.
    assert_eq!(
        std::fs::read_dir(second.join("crypto")).map_or(0, |d| d.count()),
        0,
        "a store was made"
    );

    // Another refusal of the registration: not reported as a taken name.
    let other = cli::init(
        &root.join("bad-name"),
        relay,
        "Not A Valid Name!",
        "BADDEVICE",
        &mut &owner,
    )
    .await
    .expect_err("an invalid user name was registered");
    assert!(!other.0.contains("already taken"), "{}", other.0);
    assert_eq!(other.1, cli::Exit::Refused);

    // Control: a fresh name is registered.
    cli::init(
        &root.join("fresh"),
        relay,
        &format!("{name}-fresh"),
        "FRESHDEVICE",
        &mut &owner,
    )
    .await
    .unwrap();
}

/// Decision 009, 2b: an inbox made from an account that already existed, registered for it
/// by the relay's operator (here a test helper) with no device and no identity, works as
/// any other. It is made on a new random device, pairs with an inbox whose account the
/// program registered, and its rule answers that inbox's question with the fact's source.
#[tokio::test(flavor = "multi_thread")]
async fn an_inbox_from_an_existing_account_pairs_and_answers() {
    let relay = &relay().base;
    let root = scratch("cli-existing");
    let (dir_a, dir_b) = (root.join("alice"), root.join("bob"));
    let user = |name: &str| format!("cli-existing-{name}-{}", std::process::id());
    let (alice, bob) = (Fixed::new("existing-alice"), Fixed::new("existing-bob"));

    cli::init(&dir_a, relay, &user("alice"), "ALICEDEVICE", &mut &alice)
        .await
        .unwrap();
    // Bob's account exists before his inbox does.
    let bob_id = register_without_device(relay, &user("bob"), &bob.password).await;
    let made = cli::init_existing_account(
        &dir_b,
        &cli::system_relay(relay).unwrap(),
        &bob_id,
        &mut &bob,
        false,
    )
    .await
    .unwrap();
    assert_eq!(made.user_id, bob_id);
    assert!(
        made.device_id.starts_with("AGENTINBOX-") && made.device_id.len() == 37,
        "{}",
        made.device_id
    );
    // The inbox's files are those of any inbox, and hold no token and no password.
    let config = std::fs::read_to_string(dir_b.join("config.json")).unwrap();
    assert!(
        config.contains(&made.device_id)
            && !config.contains("token")
            && !config.contains(&bob.password),
        "{config}"
    );

    let invite = cli::pair_invite(&dir_a, 10, &mut &alice).await.unwrap();
    let (pb, acceptance) = cli::pair_accept(&dir_b, &invite, &mut &bob).await.unwrap();
    let pa = cli::pair_confirm(&dir_a, &acceptance, &mut &alice)
        .await
        .unwrap();
    bob_records(&dir_b, &pb);

    let (screen_a, screen_b) = (Screen::default(), Screen::default());
    let (mut keys_a, input_a) = tokio::io::duplex(4096);
    let (mut keys_b, input_b) = tokio::io::duplex(4096);
    let (mut alice_secrets, mut bob_secrets) = (&alice, &bob);
    let run_a = cli::run(
        &dir_a,
        &mut alice_secrets,
        tokio::io::BufReader::new(input_a),
        screen_a.clone(),
    );
    let run_b = cli::run(
        &dir_b,
        &mut bob_secrets,
        tokio::io::BufReader::new(input_b),
        screen_b.clone(),
    );
    let script = async {
        screen_a
            .wait_for("Type help for all the commands.", 30)
            .await;
        screen_b
            .wait_for("Type help for all the commands.", 30)
            .await;
        // Alice's agent joins the pairing room on its first rounds with the relay.
        tokio::time::sleep(Duration::from_secs(3)).await;
        let lines = format!(
            "ask {pa} --type fact.lookup --project example-garden-app --minutes 30\nWhat deadline did we agree for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        screen_a.asked(0, &pa, 30).await;
        screen_a
            .wait_for(
                &answer_block(
                    &pa,
                    "What deadline did we agree for the seed order?",
                    &[
                        DEADLINE,
                        "source note:example-001, recorded 2030-02-10T09:00:00Z",
                    ],
                ),
                30,
            )
            .await;
        keys_a.write_all(b"quit\n").await.unwrap();
        keys_b.write_all(b"quit\n").await.unwrap();
    };
    let (a, b, ()) = tokio::time::timeout(Duration::from_secs(120), async {
        tokio::join!(run_a, run_b, script)
    })
    .await
    .expect("the run did not finish");
    a.unwrap();
    b.unwrap();
}
