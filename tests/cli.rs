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

/// The request ID that the program printed for the n-th question asked.
fn asked(screen: &str, n: usize) -> String {
    let line = screen
        .lines()
        .filter(|l| l.starts_with("Asked as "))
        .nth(n)
        .unwrap_or_else(|| panic!("question {n} was not asked:\n{screen}"));
    line.trim_start_matches("Asked as ")
        .trim_end_matches('.')
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_owners_pair_ask_and_approve_through_the_program() {
    let relay = &relay().base;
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
    let run_b = cli::run(
        &dir_b,
        &mut bob_secrets,
        tokio::io::BufReader::new(input_b),
        screen_b.clone(),
    );

    let script = async {
        screen_a.wait_for("Type: help", 30).await;
        screen_b.wait_for("Type: help", 30).await;
        // Alice's agent joins the pairing room on its first rounds with the relay.
        tokio::time::sleep(Duration::from_secs(3)).await;

        // 1. An authorised project question.
        let lines = format!(
            "ask {pa} fact.lookup example-garden-app 30\nWhat deadline did we agree for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        let first = asked(&screen_a.wait_for("Asked as ", 10).await, 0);
        let shown = screen_a
            .wait_for(&format!("* Reply to {first} from {pa}: answer"), 30)
            .await;
        assert!(shown.contains(DEADLINE) && shown.contains("source note:example-001"));

        // 2. A billing question: held for Bob, who is told only that something waits.
        let lines = format!(
            "ask {pa} billing.question example-garden-app 30\nWhat is the invoice amount for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let second = asked(&screen_a.text(), 1);
        let alert = screen_b
            .wait_for("A reply is waiting for your review", 30)
            .await;
        assert!(!alert.contains(BILLING) && !alert.contains("note:example-003"));

        // Bob lists (no text), shows (text), edits (a new revision), and tries to
        // approve the revision he was shown before the edit: refused. Then approves
        // the new one.
        keys_b.write_all(b"held\n").await.unwrap();
        let listing = screen_b
            .wait_for(&format!("request {second} from {pb}"), 10)
            .await;
        let line = listing
            .lines()
            .find(|l| l.contains(&second) && l.contains("revision "))
            .unwrap()
            .to_owned();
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
        screen_b.wait_for("Not done:", 10).await;
        keys_b
            .write_all(format!("approve 1 {edited}\n").as_bytes())
            .await
            .unwrap();
        screen_b
            .wait_for(&format!("* Reply to request {second} from {pb}: sent."), 30)
            .await;
        let shown = screen_a
            .wait_for(&format!("* Reply to {second} from {pa}: answer"), 30)
            .await;
        assert!(shown.contains(EDITED), "the edited text did not arrive");

        // 3. A denied activity query: the uniform refusal, no fact.
        let lines = format!(
            "ask {pa} activity.query example-garden-app 30\nWhat did the owner work on for the seed order?\n"
        );
        keys_a.write_all(lines.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let third = asked(&screen_a.text(), 2);
        let shown = screen_a
            .wait_for(&format!("* Reply to {third} from {pa}: "), 30)
            .await;
        let refusal_line = shown
            .lines()
            .find(|l| l.starts_with(&format!("* Reply to {third}")))
            .unwrap();
        assert!(!refusal_line.ends_with(": answer"), "{refusal_line}");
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
}
