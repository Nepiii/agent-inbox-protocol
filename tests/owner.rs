//! The owner runtime (spec 8.5, G12): a change of a rule, a fact or a pairing, and the
//! passing of a deadline, take effect on held replies with no further step by anyone.
//! No relay. Synthetic records only.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use agent_inbox::{
    inbox::{load_facts, Decision, MarkerStore, MemoryFacts, Rule, RuleTable, ValidFact},
    owner::{Answer, Owner},
    release::{AlertSurface, Approved, ItemKey, NotCommitted, Outbox, Released},
};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

const PROJECT: &str = "example-garden-app";
const PEER: &str = "pairing-0001";
const BILLING_TEXT: &str = "Invoice 7 for the seed order is 120 euros.";

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

fn example(name: &str) -> Value {
    let path = format!(
        "{}/docs/spec/v0.1/examples/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn billing_fact(statement: &str) -> ValidFact {
    let record = json!({
        "id": "fact-billing", "project": PROJECT, "answers": ["billing.question"], "statement": statement,
        "provenance": { "source": "note:example-003", "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": ["invoice"], "reviewed": true,
    });
    ValidFact::new(serde_json::from_value(record).unwrap()).unwrap()
}

#[derive(Default)]
struct Alerts(usize);

impl AlertSurface for Alerts {
    fn notify(&mut self, _: &[u8]) {
        self.0 += 1;
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Out {
    Reply(String),
    Refusal(String),
}

/// A transport that records what was committed. Its clock is the test's clock.
struct Recorder {
    out: Vec<Out>,
    active: bool,
    down: bool,
    clock: Rc<Cell<OffsetDateTime>>,
}

impl Recorder {
    fn check(&self, not_after: OffsetDateTime) -> Result<(), NotCommitted> {
        if self.clock.get() >= not_after {
            return Err(NotCommitted::Expired);
        }
        if self.down {
            return Err(NotCommitted::Unavailable("connection lost".into()));
        }
        Ok(())
    }
}

impl Outbox for Recorder {
    fn pairing_active(&self, _: &str) -> bool {
        self.active
    }
    async fn commit_reply(&mut self, reply: Approved<'_>) -> Result<(), NotCommitted> {
        self.check(reply.not_after())?;
        self.out.push(Out::Reply(reply.request_id().into()));
        Ok(())
    }
    async fn commit_refusal(
        &mut self,
        _: &str,
        request_id: &str,
        not_after: OffsetDateTime,
    ) -> Result<(), NotCommitted> {
        self.check(not_after)?;
        self.out.push(Out::Refusal(request_id.into()));
        Ok(())
    }
}

struct Bench {
    owner: Owner<Alerts>,
    outbox: Recorder,
    clock: Rc<Cell<OffsetDateTime>>,
}

fn bench(name: &str) -> Bench {
    let (mut facts, _) = load_facts(&json!([example("fact")]));
    facts.push(billing_fact(BILLING_TEXT));
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("owner-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Rc::new(Cell::new(at("2030-02-12T10:01:00Z")));
    let (read_clock, mut n) = (clock.clone(), 0);
    let owner = Owner::new(
        RuleTable::new(serde_json::from_value(example("rules")).unwrap()).unwrap(),
        MemoryFacts::new(facts),
        MarkerStore::create(&dir.join("markers.json")).unwrap(),
        Alerts::default(),
        move || read_clock.get(),
        move || {
            n += 1;
            format!("task-{n}")
        },
    );
    Bench {
        owner,
        outbox: Recorder {
            out: Vec::new(),
            active: true,
            down: false,
            clock: clock.clone(),
        },
        clock,
    }
}

fn billing(id: &str) -> Value {
    let mut message = example("request")["content"]["body"]["message"].clone();
    message["messageId"] = json!(id);
    message["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("billing.question");
    message
}

fn key(id: &str) -> ItemKey {
    ItemKey::new(PEER, id)
}

impl Bench {
    /// One held, approved reply that the transport could not take yet.
    async fn approved_and_waiting(&mut self, id: &str) {
        let answer = self
            .owner
            .on_request(PEER, &billing(id), &mut self.outbox)
            .await
            .unwrap();
        assert_eq!(answer, Answer::Composed(Released::Held));
        let revision = self.owner.review(&key(id)).unwrap().revision;
        self.outbox.down = true;
        assert!(self
            .owner
            .approve(&key(id), revision, &mut self.outbox)
            .await
            .is_err());
        self.outbox.down = false;
        assert_eq!(self.owner.held().count(), 1);
        assert!(self.outbox.out.is_empty());
    }
}

/// The owner changes a rule, a fact or a pairing. The call that makes the change also
/// settles what is held: nothing else has to be called for the reply to be stopped.
#[tokio::test]
async fn a_state_change_settles_held_replies_by_itself() {
    for change in [
        "rule-refuses",
        "rule-removed",
        "fact-replaced",
        "fact-deleted",
        "fact-moved",
        "pairing-revoked",
    ] {
        let mut b = bench(change);
        b.approved_and_waiting("req-b1").await;
        let refuse = Rule {
            peer: PEER.into(),
            request_type: "billing.question".into(),
            project: PROJECT.into(),
            decision: Decision::Refuse,
            require_reviewed: false,
        };
        let settled = match change {
            "rule-refuses" => b.owner.set_rule(refuse, &mut b.outbox).await,
            "rule-removed" => {
                b.owner
                    .remove_rule(PEER, "billing.question", PROJECT, &mut b.outbox)
                    .await
            }
            "fact-replaced" => {
                b.owner
                    .put_fact(billing_fact(BILLING_TEXT), &mut b.outbox)
                    .await
            }
            "fact-deleted" => b.owner.remove_fact("fact-billing", &mut b.outbox).await,
            "fact-moved" => b
                .owner
                .set_fact_scope(
                    "fact-billing",
                    "example-other-project",
                    &["billing.question"],
                    &mut b.outbox,
                )
                .await
                .unwrap(),
            _ => {
                b.outbox.active = false;
                b.owner.pairing_changed(&mut b.outbox).await
            }
        };
        let results: Vec<Released> = settled.into_iter().map(|(_, r)| r.unwrap()).collect();
        let expected = if change == "pairing-revoked" {
            Released::Discarded
        } else {
            Released::Refused
        };
        assert_eq!(results, [expected], "{change}");
        assert_eq!(
            b.owner.held().count(),
            0,
            "{change}: the reply is still held"
        );
        match expected {
            Released::Discarded => assert!(b.outbox.out.is_empty(), "{change}"),
            _ => assert_eq!(b.outbox.out, [Out::Refusal("req-b1".into())], "{change}"),
        }
    }
    // A change that does not affect the reply lets the waiting, approved reply go out.
    let mut b = bench("unrelated-change");
    b.approved_and_waiting("req-b1").await;
    b.owner
        .set_fact_reviewed("fact-0001", false, &mut b.outbox)
        .await
        .unwrap();
    assert_eq!(b.outbox.out, [Out::Reply("req-b1".into())]);
}

/// A held reply expires with nobody doing anything: the runtime's expiry loop waits for
/// the deadline on a timer and destroys it then. Nothing is sent. The clock here is
/// tokio's paused test clock, so the wait is exact and takes no real time.
#[tokio::test(start_paused = true)]
async fn a_held_reply_is_destroyed_at_its_deadline_without_any_action() {
    let mut b = bench("expiry-loop");
    b.approved_and_waiting("req-b1").await;
    let deadline = b.owner.next_expiry().unwrap();
    assert_eq!(deadline, at("2030-02-13T10:00:00Z"));

    // The test clock follows tokio's time from here on.
    let (start, started) = (b.clock.get(), tokio::time::Instant::now());
    let clock = b.clock.clone();
    let tick = move || clock.set(start + Duration::try_from(started.elapsed()).unwrap());
    let sleep_until = |when: OffsetDateTime| {
        let tick = tick.clone();
        async move {
            let wait = when - start - Duration::try_from(started.elapsed()).unwrap();
            tokio::time::sleep(wait.try_into().unwrap_or_default()).await;
            tick();
        }
    };
    let settled = b.owner.run_expiry(&mut b.outbox, sleep_until).await;
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].1.as_ref().unwrap(), &Released::Discarded);
    assert_eq!(
        b.clock.get(),
        deadline,
        "the loop did not wait for the deadline"
    );
    assert!(
        b.outbox.out.is_empty(),
        "something was sent for an expired reply"
    );
    assert_eq!((b.owner.held().count(), b.owner.next_expiry()), (0, None));
}

/// What expired while no program was running is destroyed when the next one starts,
/// before anything else, and whatever that program was started for.
#[tokio::test]
async fn expired_replies_are_destroyed_when_a_program_starts() {
    let mut b = bench("start");
    b.approved_and_waiting("req-b1").await;
    b.clock.set(at("2030-02-13T10:00:00Z"));
    let settled = b.owner.start(&mut b.outbox).await;
    assert_eq!(
        settled
            .into_iter()
            .map(|(_, r)| r.unwrap())
            .collect::<Vec<_>>(),
        [Released::Discarded]
    );
    assert!(b.outbox.out.is_empty());
    assert_eq!(b.owner.held().count(), 0);
}

/// A new request also settles what is already held: an approved reply that was waiting
/// for the transport goes out when the next request is handled.
#[tokio::test]
async fn handling_a_request_settles_other_held_replies() {
    let mut b = bench("request-settles");
    b.approved_and_waiting("req-b1").await;
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    assert_eq!(
        b.owner
            .on_request(PEER, &ordinary, &mut b.outbox)
            .await
            .unwrap(),
        Answer::Composed(Released::Sent)
    );
    assert_eq!(
        b.outbox.out,
        [Out::Reply("req-f1".into()), Out::Reply("req-b1".into())]
    );
    assert_eq!(
        b.owner.alerts().0,
        1,
        "one alert, for the one reply that was held"
    );
}
