//! Exact-reply approval, the release gate and generic alerts (issue #6, spec 8.4 to 8.6).
//! No relay: this layer is independent of the transport, which here is a recording
//! outbox. Synthetic records only.
//!
//! The outbox records every reply and refusal the gate hands over. Nothing else in these
//! tests can send, so "what went out" is exactly what the outbox recorded. Each property
//! has a positive control showing that the check would notice the failure.

use std::path::PathBuf;

use agent_inbox::{
    inbox::{
        load_facts, Decision, Handled, MarkerStore, MemoryFacts, ReleaseItem, Responder, Rule,
        RuleTable, ValidFact,
    },
    release::{
        alert, reply_digest, AlertSurface, ApprovalRecord, Approved, Desk, Handoff, ItemKey,
        NotCommitted, Outbox, OwnerDecision, Refusal, ReleaseError, Released, World,
    },
};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

const PROJECT: &str = "example-garden-app";
const PEER: &str = "pairing-0001";
const OTHER_PEER: &str = "pairing-0002";
const BILLING_TEXT: &str = "Invoice 7 for the seed order is 120 euros.";
const BILLING_QUESTION: &str = "What is the invoice amount for the seed order?";

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

fn now() -> OffsetDateTime {
    at("2030-02-12T10:01:00Z")
}

fn example(name: &str) -> Value {
    let path = format!(
        "{}/docs/spec/v0.1/examples/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn billing_fact(answers: &[&str], project: &str, statement: &str, reviewed: bool) -> ValidFact {
    let record = json!({
        "id": "fact-billing", "project": project, "answers": answers, "statement": statement,
        "provenance": { "source": "note:example-003", "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": ["invoice"], "reviewed": reviewed,
    });
    ValidFact::new(serde_json::from_value(record).unwrap()).unwrap()
}

/// Alerts as a surface outside the machine would receive them: bytes only.
#[derive(Default)]
struct Alerts(Vec<Vec<u8>>);

impl AlertSurface for Alerts {
    fn notify(&mut self, alert: &[u8]) {
        self.0.push(alert.to_vec());
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Out {
    Reply { pairing: String, task: Value },
    Refusal { pairing: String, request: String },
}

/// The transport as a recorder. `revoked` pairings are not active; `fail` makes a
/// hand-over fail as a transport would on a broken connection.
#[derive(Default)]
struct Recorder {
    out: Vec<Out>,
    /// The exact bytes of each committed reply, as the transport would encrypt them.
    committed_bytes: Vec<String>,
    /// Whether each was committed as one that nobody was asked about.
    unasked: Vec<bool>,
    revoked: Vec<String>,
    fail: bool,
    /// Fails for this request only.
    fail_for: Option<String>,
    /// The transport's own clock at the moment of commit, if the test sets one.
    clock_at_commit: Option<OffsetDateTime>,
}

impl Recorder {
    fn refuse_commit(&self, request_id: &str, not_after: OffsetDateTime) -> Option<NotCommitted> {
        if self.clock_at_commit.is_some_and(|now| now >= not_after) {
            return Some(NotCommitted::Expired);
        }
        (self.fail || self.fail_for.as_deref() == Some(request_id))
            .then(|| NotCommitted::Unavailable("connection lost".into()))
    }
}

impl Outbox for Recorder {
    fn pairing_active(&self, pairing_id: &str) -> bool {
        !self.revoked.iter().any(|p| p == pairing_id)
    }

    async fn commit_reply(&mut self, reply: Approved<'_>) -> Result<Handoff, NotCommitted> {
        if let Some(why) = self.refuse_commit(reply.request_id(), reply.not_after()) {
            return Err(why);
        }
        let pairing = reply.pairing_id().to_owned();
        self.unasked.push(reply.note().unasked);
        let bytes = reply.take();
        self.out.push(Out::Reply {
            pairing,
            task: serde_json::from_str(&bytes).unwrap(),
        });
        self.committed_bytes.push(bytes);
        Ok(Handoff::Committed)
    }

    async fn commit_refusal(&mut self, refusal: Refusal<'_>) -> Result<Handoff, NotCommitted> {
        if let Some(why) = self.refuse_commit(refusal.request_id(), refusal.not_after()) {
            return Err(why);
        }
        let pairing_id = refusal.pairing_id().to_owned();
        let request_id = refusal.take();
        self.out.push(Out::Refusal {
            pairing: pairing_id,
            request: request_id.into(),
        });
        Ok(Handoff::Committed)
    }
}

/// The owner's local state for one test.
struct Owner {
    facts: MemoryFacts,
    rules: RuleTable,
    markers: MarkerStore,
    desk: Desk,
    alerts: Alerts,
    outbox: Recorder,
    time: OffsetDateTime,
}

impl Owner {
    fn new(name: &str) -> Self {
        let (mut facts, rejected) = load_facts(&json!([example("fact")]));
        assert!(rejected.is_empty());
        facts.push(billing_fact(
            &["billing.question"],
            PROJECT,
            BILLING_TEXT,
            true,
        ));
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("release-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The example rules for the first pairing, and the same for a second one.
        let mut rules: Vec<Rule> = serde_json::from_value(example("rules")).unwrap();
        let second: Vec<Rule> = rules
            .iter()
            .cloned()
            .map(|r| Rule {
                peer: OTHER_PEER.into(),
                ..r
            })
            .collect();
        rules.extend(second);
        Self {
            facts: MemoryFacts::new(facts),
            rules: RuleTable::new(rules).unwrap(),
            markers: MarkerStore::create(&dir.join("markers.json")).unwrap(),
            desk: Desk::default(),
            alerts: Alerts::default(),
            outbox: Recorder::default(),
            time: now(),
        }
    }

    fn compose(
        &mut self,
        peer: &str,
        id: &str,
        request_type: &str,
        question: &str,
    ) -> Option<ReleaseItem> {
        let mut message = example("request")["content"]["body"]["message"].clone();
        message["messageId"] = json!(id);
        message["parts"] = json!([{ "text": question }]);
        message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!(request_type);
        let mut responder = Responder {
            facts: &self.facts,
            rules: &self.rules,
            markers: &mut self.markers,
        };
        match responder
            .handle(peer, &message, now(), &format!("task-{id}"))
            .unwrap()
        {
            Handled::Release(item) => Some(item),
            Handled::Refuse => None,
            Handled::NoResponse => panic!("unexpected repeat"),
        }
    }

    /// A request arrives, is decided (issue #5) and goes straight through the gate.
    async fn receive_from(
        &mut self,
        peer: &str,
        id: &str,
        request_type: &str,
        question: &str,
    ) -> Released {
        let Some(item) = self.compose(peer, id, request_type, question) else {
            return Released::Refused;
        };
        let world = World {
            time: self.time,
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .submit(item, &world, &mut self.outbox, &mut self.alerts)
            .await
            .unwrap()
    }

    async fn receive(&mut self, id: &str, request_type: &str, question: &str) -> Released {
        self.receive_from(PEER, id, request_type, question).await
    }

    async fn approve(&mut self, key: &ItemKey, revision: u64) -> Result<Released, ReleaseError> {
        let world = World {
            time: self.time,
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .approve(key, revision, &world, &mut self.outbox)
            .await
    }

    /// Approves while the transport is down, so that an approved reply is still held.
    async fn approve_but_do_not_send(&mut self, key: &ItemKey) -> Value {
        let review = self.desk.review(key).unwrap();
        self.outbox.fail = true;
        assert!(matches!(
            self.approve(key, review.revision).await,
            Err(ReleaseError::Unavailable(_))
        ));
        self.outbox.fail = false;
        assert!(
            self.desk.record(key).is_some(),
            "the approval was not recorded"
        );
        review.snapshot
    }

    async fn release(&mut self, key: &ItemKey) -> Released {
        let world = World {
            time: self.time,
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .release(key, &world, &mut self.outbox)
            .await
            .unwrap()
    }

    async fn reevaluate(&mut self) -> Vec<(ItemKey, Released)> {
        let world = World {
            time: self.time,
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .reevaluate(&world, &mut self.outbox)
            .await
            .into_iter()
            .map(|(key, result)| (key, result.unwrap()))
            .collect()
    }

    fn rule(&mut self, request_type: &str, decision: Decision, require_reviewed: bool) {
        self.rules.set(Rule {
            peer: PEER.into(),
            request_type: request_type.into(),
            project: PROJECT.into(),
            decision,
            require_reviewed,
            without_asking: None,
        });
    }

    fn replies(&self) -> Vec<&Value> {
        self.outbox
            .out
            .iter()
            .filter_map(|o| {
                if let Out::Reply { task, .. } = o {
                    Some(task)
                } else {
                    None
                }
            })
            .collect()
    }
}

fn key(id: &str) -> ItemKey {
    ItemKey::new(PEER, id)
}

fn refusal(id: &str) -> Out {
    Out::Refusal {
        pairing: PEER.into(),
        request: id.into(),
    }
}

/// The invariant: what went out is exactly what the owner was shown and approved.
fn release_differs_from_consent(
    sent: &Value,
    shown: &Value,
    record: &ApprovalRecord,
) -> Option<&'static str> {
    if record.decision != OwnerDecision::Approved {
        return Some("the record is not an approval");
    }
    if sent != shown {
        return Some("what was sent is not what was shown");
    }
    (reply_digest(sent).unwrap() != record.reply_sha256)
        .then_some("what was sent is not what was approved")
}

// ---- what the pilot is judged on -------------------------------------------------------

/// A billing answer is held for approval: nothing is handed to the transport, the owner
/// is shown the whole reply, and after approval of that revision exactly that reply goes
/// out, once.
#[tokio::test]
async fn a_billing_answer_is_held_until_the_owner_approves_exactly_it() {
    let mut owner = Owner::new("billing");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    assert_eq!(owner.release(&key("req-b1")).await, Released::Held);
    assert!(
        owner.outbox.out.is_empty(),
        "something was handed to the transport without approval"
    );

    let review = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(review.statements, [BILLING_TEXT]);
    assert_eq!(review.provenance.len(), 1);
    assert_eq!(review.provenance[0]["source"], "note:example-003");
    assert_eq!(
        (review.project.as_str(), review.request_type.as_str()),
        (PROJECT, "billing.question")
    );

    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
    assert_eq!(
        owner.outbox.out,
        [Out::Reply {
            pairing: PEER.into(),
            task: review.snapshot.clone()
        }]
    );
    // Sent once: the item and its record are gone, and asking again sends nothing.
    assert!(
        owner.desk.review(&key("req-b1")).is_err() && owner.desk.record(&key("req-b1")).is_none()
    );
    assert!(owner.reevaluate().await.is_empty());
    assert_eq!(owner.outbox.out.len(), 1);

    // An ordinary project question under the `auto` rule is handed over at once, unheld.
    assert_eq!(
        owner
            .receive("req-f1", "fact.lookup", "When is the seed order due?")
            .await,
        Released::Sent
    );
    assert_eq!(owner.desk.held().count(), 0);
    assert_eq!(
        owner.replies()[1]["artifacts"][0]["parts"][0]["text"],
        "Seed order is due on 2030-03-01."
    );
}

/// Protocol 5.1: an answer is at most 4000 characters in all. An edit that keeps it there
/// is made; one that would take it past, across two statements, is refused before
/// anything changes: the revision, the text and what can be approved stay as they were.
#[tokio::test]
async fn an_edit_keeps_the_answer_within_the_limit() {
    let mut owner = Owner::new("edit-limit");
    let second = json!({
        "id": "fact-billing-2", "project": PROJECT, "answers": ["billing.question"],
        "statement": "Invoice 8 for the seed order is 80 euros.",
        "provenance": { "source": "note:example-004", "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": ["invoice"], "reviewed": true,
    });
    owner
        .facts
        .put(ValidFact::new(serde_json::from_value(second).unwrap()).unwrap());
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let shown = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(shown.statements.len(), 2);
    let other = shown.statements[1].chars().count();

    // Exactly 4000 characters across the two statements (multibyte ones count once).
    let fits = "\u{e9}".repeat(4000 - other);
    let revision = owner.desk.edit_statement(&key("req-b1"), 0, &fits).unwrap();
    let before = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(before.revision, revision);

    // One more: refused, and nothing changed.
    let over = "\u{e9}".repeat(4001 - other);
    assert!(matches!(
        owner.desk.edit_statement(&key("req-b1"), 0, &over),
        Err(ReleaseError::TooLong)
    ));
    let after = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.snapshot, before.snapshot);

    // What is approved and sent is the answer within the limit.
    assert_eq!(
        owner.approve(&key("req-b1"), after.revision).await.unwrap(),
        Released::Sent
    );
    let sent = format!("{:?}", owner.outbox.out);
    assert!(!sent.contains(&over));
}

/// Consent is to what was shown. An edit makes a new revision: approving the revision
/// seen before the edit is refused, and it does not become valid again when the text is
/// changed back.
#[tokio::test]
async fn stale_consent_is_refused_also_after_the_text_is_changed_back() {
    let mut owner = Owner::new("stale");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let shown = owner.desk.review(&key("req-b1")).unwrap();

    // The reply changes after the owner looked at it and before they approve.
    let edited = owner
        .desk
        .edit_statement(
            &key("req-b1"),
            0,
            "Invoice 7 for the seed order is 999 euros.",
        )
        .unwrap();
    assert_ne!(edited, shown.revision);
    let stale = owner.approve(&key("req-b1"), shown.revision).await;
    assert!(
        matches!(stale, Err(ReleaseError::StaleReview)),
        "approved a text the owner never saw: {stale:?}"
    );
    assert!(owner.desk.record(&key("req-b1")).is_none());

    // Changing the text back gives the same text under a new revision, not the old one.
    let back = owner
        .desk
        .edit_statement(&key("req-b1"), 0, BILLING_TEXT)
        .unwrap();
    assert!(
        back != shown.revision && back != edited,
        "a revision number was reused"
    );
    assert_eq!(
        owner.desk.review(&key("req-b1")).unwrap().snapshot,
        shown.snapshot
    );
    assert!(matches!(
        owner.approve(&key("req-b1"), shown.revision).await,
        Err(ReleaseError::StaleReview)
    ));
    assert_eq!(owner.release(&key("req-b1")).await, Released::Held);
    assert!(
        owner.outbox.out.is_empty(),
        "consent to an earlier revision released the reply"
    );

    // The owner edits, looks again, and approves what is now shown.
    owner
        .desk
        .edit_statement(
            &key("req-b1"),
            0,
            "Invoice 7 for the seed order is 220 euros.",
        )
        .unwrap();
    let review = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(
        review.statements,
        ["Invoice 7 for the seed order is 220 euros."]
    );
    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
    assert_eq!(owner.replies(), [&review.snapshot]);
}

/// An approval that was given, then an edit: the approval is deleted and the edited
/// reply is held. Positive control: the invariant check reports a release that differs
/// from what was shown or approved.
#[tokio::test]
async fn an_approval_does_not_survive_an_edit() {
    let mut owner = Owner::new("survive");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let shown = owner.approve_but_do_not_send(&key("req-b1")).await;
    let record = owner.desk.record(&key("req-b1")).cloned().unwrap();
    assert_eq!(
        owner.desk.held().count(),
        1,
        "a reply that could not be sent was lost"
    );
    assert_eq!(release_differs_from_consent(&shown, &shown, &record), None);

    // The owner edits while the approved reply is still waiting.
    owner
        .desk
        .edit_statement(
            &key("req-b1"),
            0,
            "Invoice 7 for the seed order is 999 euros.",
        )
        .unwrap();
    assert!(
        owner.desk.record(&key("req-b1")).is_none(),
        "the approval survived the edit"
    );
    assert_eq!(owner.release(&key("req-b1")).await, Released::Held);
    assert!(
        owner.outbox.out.is_empty(),
        "an edited reply went out on the old approval"
    );
    // Also when the text is changed back to what was approved.
    owner
        .desk
        .edit_statement(&key("req-b1"), 0, BILLING_TEXT)
        .unwrap();
    assert_eq!(owner.release(&key("req-b1")).await, Released::Held);
    assert!(
        owner.outbox.out.is_empty(),
        "the old approval came back with the old text"
    );

    // Positive control: had an edited reply gone out under that approval, the check sees it.
    owner
        .desk
        .edit_statement(
            &key("req-b1"),
            0,
            "Invoice 7 for the seed order is 999 euros.",
        )
        .unwrap();
    let edited = owner.desk.review(&key("req-b1")).unwrap().snapshot;
    assert_eq!(
        release_differs_from_consent(&edited, &shown, &record),
        Some("what was sent is not what was shown")
    );
    assert_eq!(
        release_differs_from_consent(&edited, &edited, &record),
        Some("what was sent is not what was approved")
    );
}

/// Held replies are kept per pairing. The same request ID from two pairings gives two
/// items; approving one releases only that one, to its own pairing. A second reply for a
/// pairing and request already held never replaces the first.
#[tokio::test]
async fn pairings_do_not_share_or_replace_held_replies() {
    let mut owner = Owner::new("pairings");
    assert_eq!(
        owner
            .receive_from(PEER, "req-same", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    assert_eq!(
        owner
            .receive_from(OTHER_PEER, "req-same", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    assert_eq!(
        owner.desk.held().count(),
        2,
        "one pairing's reply replaced the other's"
    );
    let (first, second) = (
        ItemKey::new(PEER, "req-same"),
        ItemKey::new(OTHER_PEER, "req-same"),
    );
    let (review_1, review_2) = (
        owner.desk.review(&first).unwrap(),
        owner.desk.review(&second).unwrap(),
    );
    assert_ne!(review_1.revision, review_2.revision);

    // The revision shown for one pairing does not approve the other's reply.
    assert!(matches!(
        owner.approve(&second, review_1.revision).await,
        Err(ReleaseError::StaleReview)
    ));
    assert_eq!(
        owner.approve(&first, review_1.revision).await.unwrap(),
        Released::Sent
    );
    assert_eq!(
        owner.outbox.out,
        [Out::Reply {
            pairing: PEER.into(),
            task: review_1.snapshot
        }]
    );
    assert_eq!(owner.desk.held().collect::<Vec<_>>(), [&second]);

    // The same pairing and request again while one is held: refused, the held one stays.
    let duplicate = owner
        .compose(
            OTHER_PEER,
            "req-other",
            "billing.question",
            BILLING_QUESTION,
        )
        .unwrap();
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let first_time = owner
        .desk
        .submit(
            duplicate.clone(),
            &world,
            &mut owner.outbox,
            &mut owner.alerts,
        )
        .await;
    assert_eq!(first_time.unwrap(), Released::Held);
    let again = owner
        .desk
        .submit(duplicate, &world, &mut owner.outbox, &mut owner.alerts)
        .await;
    assert!(matches!(again, Err(ReleaseError::AlreadyHeld)));
    assert_eq!(owner.desk.review(&second).unwrap(), review_2);
}

// ---- current state at release (G1, G2, G4, G9, G12) --------------------------------------

/// The rule is looked up again when a reply is released. A rule removed or turned into a
/// refusal while an approved reply waits stops it: the uniform refusal goes out instead.
#[tokio::test]
async fn a_rule_withdrawn_before_release_stops_the_send() {
    for withdraw in ["refuse", "remove"] {
        let mut owner = Owner::new(&format!("rule-{withdraw}"));
        assert_eq!(
            owner
                .receive("req-b1", "billing.question", BILLING_QUESTION)
                .await,
            Released::Held
        );
        owner.approve_but_do_not_send(&key("req-b1")).await;
        match withdraw {
            "refuse" => owner.rule("billing.question", Decision::Refuse, false),
            _ => owner.rules.remove(PEER, "billing.question", PROJECT),
        }
        assert_eq!(
            owner.reevaluate().await,
            [(key("req-b1"), Released::Refused)],
            "{withdraw}"
        );
        assert_eq!(owner.outbox.out, [refusal("req-b1")], "{withdraw}");
        assert_eq!(
            owner.desk.held().count(),
            0,
            "{withdraw}: the refused reply was kept"
        );
    }
}

/// A request that expired while its reply was held is not answered, approved or not, and
/// gets no refusal either. The same when the pairing was revoked. Re-evaluation at the
/// time the desk names clears it.
#[tokio::test]
async fn expiry_or_revocation_before_release_sends_nothing_at_all() {
    let expires = at("2030-02-13T10:00:00Z");
    for case in ["expired", "revoked"] {
        let mut owner = Owner::new(case);
        assert_eq!(
            owner
                .receive("req-b1", "billing.question", BILLING_QUESTION)
                .await,
            Released::Held
        );
        assert_eq!(owner.desk.next_expiry(), Some(expires));
        owner.approve_but_do_not_send(&key("req-b1")).await;
        match case {
            "expired" => owner.time = expires,
            _ => owner.outbox.revoked.push(PEER.into()),
        }
        assert_eq!(
            owner.reevaluate().await,
            [(key("req-b1"), Released::Discarded)],
            "{case}"
        );
        assert!(
            owner.outbox.out.is_empty(),
            "{case}: something was sent: {:?}",
            owner.outbox.out
        );
        assert_eq!(
            (owner.desk.held().count(), owner.desk.next_expiry()),
            (0, None),
            "{case}"
        );
    }
    // One second before expiry an approved reply still goes out.
    let mut owner = Owner::new("not-yet-expired");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    owner.time = expires - Duration::seconds(1);
    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
}

/// A reply the transport could not take stays held and goes out on a later
/// re-evaluation, unchanged. If the transport fails because the pairing is gone, the
/// reply is discarded instead.
#[tokio::test]
async fn a_failed_handover_keeps_the_reply_unless_the_pairing_is_gone() {
    let mut owner = Owner::new("handover");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let approved = owner.approve_but_do_not_send(&key("req-b1")).await;
    assert_eq!(owner.desk.held().count(), 1);
    assert_eq!(owner.reevaluate().await, [(key("req-b1"), Released::Sent)]);
    assert_eq!(owner.replies(), [&approved]);

    /// A transport whose binding check fails at the moment of encryption.
    struct BindingLost(bool);
    impl Outbox for BindingLost {
        fn pairing_active(&self, _: &str) -> bool {
            self.0
        }
        async fn commit_reply(&mut self, _: Approved<'_>) -> Result<Handoff, NotCommitted> {
            self.0 = false;
            Err(NotCommitted::PairingGone)
        }
        async fn commit_refusal(&mut self, _: Refusal<'_>) -> Result<Handoff, NotCommitted> {
            panic!("a refusal was sent on a pairing that is gone")
        }
    }
    let mut owner = Owner::new("binding-lost");
    let item = owner
        .compose(PEER, "req-f1", "fact.lookup", "When is the seed order due?")
        .unwrap();
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let released = owner
        .desk
        .submit(item, &world, &mut BindingLost(true), &mut owner.alerts)
        .await
        .unwrap();
    assert_eq!(released, Released::Discarded);
    assert_eq!(owner.desk.held().count(), 0);
}

/// An automatic reply that could not be sent yet is held for the owner if the rule has
/// since become `needs-approval`, or if `requireReviewed` now applies to an unreviewed fact.
#[tokio::test]
async fn a_tightened_rule_holds_a_reply_composed_as_automatic() {
    for tighten in ["needs-approval", "require-reviewed"] {
        let mut owner = Owner::new(&format!("tightened-{tighten}"));
        owner.outbox.fail = true;
        let item = owner
            .compose(PEER, "req-f1", "fact.lookup", "When is the seed order due?")
            .unwrap();
        assert_eq!(item.decision(), Decision::Auto);
        let world = World {
            time: now(),
            rules: &owner.rules,
            facts: &owner.facts,
        };
        assert!(owner
            .desk
            .submit(item, &world, &mut owner.outbox, &mut owner.alerts)
            .await
            .is_err());
        owner.outbox.fail = false;
        match tighten {
            "needs-approval" => owner.rule("fact.lookup", Decision::NeedsApproval, false),
            _ => {
                owner.rule("fact.lookup", Decision::Auto, true);
                // Only the review flag changes: the same stored fact, so not a replacement.
                owner.facts.set_reviewed("fact-0001", false).unwrap();
            }
        }
        assert_eq!(
            owner.reevaluate().await,
            [(key("req-f1"), Released::Held)],
            "{tighten}"
        );
        assert!(owner.outbox.out.is_empty(), "{tighten}");
        // The owner can now approve it like any held reply.
        let review = owner.desk.review(&key("req-f1")).unwrap();
        assert_eq!(
            owner
                .approve(&key("req-f1"), review.revision)
                .await
                .unwrap(),
            Released::Sent,
            "{tighten}"
        );
    }
}

/// A5: the owner declines; the reply is destroyed and the uniform refusal goes out.
#[tokio::test]
async fn a_declined_reply_is_refused() {
    let mut owner = Owner::new("declined");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let stale = owner
        .desk
        .decline(
            &key("req-b1"),
            review.revision + 1,
            &world,
            &mut owner.outbox,
        )
        .await;
    assert!(matches!(stale, Err(ReleaseError::StaleReview)));
    let released = owner
        .desk
        .decline(&key("req-b1"), review.revision, &world, &mut owner.outbox)
        .await
        .unwrap();
    assert_eq!(released, Released::Refused);
    assert_eq!(owner.outbox.out, [refusal("req-b1")]);
    assert_eq!(owner.desk.held().count(), 0);
}

/// v0.2.1: a decline while the transport cannot take the refusal is still the owner's
/// recorded refusal (`Released::Refused`), with nothing handed over yet: the owner's lines
/// for it must say only that it is recorded and what it says if it arrives.
#[tokio::test]
async fn a_decline_is_refused_locally_while_the_transport_is_down() {
    let mut owner = Owner::new("declined-down");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    owner.outbox.fail = true;
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let released = owner
        .desk
        .decline(&key("req-b1"), review.revision, &world, &mut owner.outbox)
        .await
        .unwrap();
    assert_eq!(released, Released::Refused);
    assert!(owner.outbox.out.is_empty(), "nothing was handed over");
    assert_eq!(owner.desk.held().count(), 0);
}

// ---- the facts behind a held reply (G3a) -------------------------------------------------

/// A held, approved reply is refused if a fact behind it is no longer the stored fact it
/// was composed from, or is no longer eligible. Replacing a fact always counts, whatever
/// the new content: a correction, the very same content stored again, or a correction
/// followed by the original text. So does deleting it, removing the request's type from
/// it, or moving it to another project. Editing only its scope in a way that keeps it
/// eligible, or its review flag, does not.
///
/// The gate decides this from metadata: while it runs, no fact content is read.
#[tokio::test]
async fn a_reply_whose_fact_was_replaced_or_lost_eligibility_is_refused_despite_approval() {
    let cases = [
        ("corrected", Released::Refused),
        ("same-content-stored-again", Released::Refused),
        ("corrected-then-restored", Released::Refused),
        ("deleted", Released::Refused),
        ("type-removed", Released::Refused),
        ("moved-project", Released::Refused),
        ("scope-widened-and-unreviewed", Released::Sent),
    ];
    for (change, expected) in cases {
        let mut owner = Owner::new(&format!("fact-{change}"));
        let read: agent_inbox::inbox::ReadLog = Default::default();
        owner.facts = std::mem::take(&mut owner.facts).observed(read.clone());
        assert_eq!(
            owner
                .receive("req-b1", "billing.question", BILLING_QUESTION)
                .await,
            Released::Held
        );
        let approved = owner.approve_but_do_not_send(&key("req-b1")).await;
        let original = || billing_fact(&["billing.question"], PROJECT, BILLING_TEXT, true);
        let corrected = || {
            billing_fact(
                &["billing.question"],
                PROJECT,
                "Invoice 7 for the seed order is 150 euros.",
                true,
            )
        };
        match change {
            "corrected" => owner.facts.put(corrected()),
            "same-content-stored-again" => owner.facts.put(original()),
            "corrected-then-restored" => {
                owner.facts.put(corrected());
                owner.facts.put(original());
            }
            "deleted" => owner.facts.remove("fact-billing"),
            "type-removed" => owner
                .facts
                .set_scope("fact-billing", PROJECT, &["activity.query"])
                .unwrap(),
            "moved-project" => {
                owner
                    .facts
                    .set_scope(
                        "fact-billing",
                        "example-other-project",
                        &["billing.question"],
                    )
                    .unwrap();
            }
            _ => {
                owner
                    .facts
                    .set_scope(
                        "fact-billing",
                        PROJECT,
                        &["billing.question", "fact.lookup"],
                    )
                    .unwrap();
                owner.facts.set_reviewed("fact-billing", false).unwrap();
            }
        }
        let reads_before = read.lock().unwrap().len();
        assert_eq!(
            owner.reevaluate().await,
            [(key("req-b1"), expected)],
            "{change}"
        );
        assert_eq!(
            read.lock().unwrap().len(),
            reads_before,
            "{change}: the gate read fact content"
        );
        match expected {
            Released::Sent => assert_eq!(owner.replies(), [&approved], "{change}"),
            _ => assert_eq!(owner.outbox.out, [refusal("req-b1")], "{change}"),
        }
    }
    // Control for "no content read": composing a reply does show up in the same log.
    let mut owner = Owner::new("fact-read-control");
    let read: agent_inbox::inbox::ReadLog = Default::default();
    owner.facts = std::mem::take(&mut owner.facts).observed(read.clone());
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    assert_eq!(*read.lock().unwrap(), ["fact-billing"]);
}

/// "No facts" under `needs-approval` is held and released like an answer.
#[tokio::test]
async fn no_facts_is_held_and_released_on_approval() {
    let mut owner = Owner::new("nofacts");
    assert_eq!(
        owner
            .receive("req-b2", "billing.question", "What colour is the fence?")
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b2")).unwrap();
    assert!(review.statements.is_empty() && review.provenance.is_empty());
    assert_eq!(
        owner
            .approve(&key("req-b2"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
    let sent = owner.replies()[0];
    assert_eq!(
        sent["metadata"]["urn:agent-inbox:v0:reply"]["outcome"],
        "no-facts"
    );
    assert!(sent.get("artifacts").is_none());
}

/// Local fact identifiers stay local: the fact ID is in nothing handed to the transport,
/// and a reply has no field that could carry a generation.
#[tokio::test]
async fn fact_identity_is_not_sent() {
    let mut owner = Owner::new("identity");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
    let sent = format!("{:?}", owner.outbox.out);
    assert!(
        !sent.contains("fact-billing") && !sent.contains("generation"),
        "local fact identity was sent: {sent}"
    );
    // The whole reply, key by key: nothing but the spec's fields.
    let task = owner.replies()[0];
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(task), ["artifacts", "id", "metadata", "status"]);
    assert_eq!(
        keys(&task["artifacts"][0]),
        ["artifactId", "metadata", "parts"]
    );
    let provenance = &task["artifacts"][0]["metadata"]["urn:agent-inbox:v0:reply"]["provenance"][0];
    assert_eq!(keys(provenance), ["project", "recordedAt", "source"]);
}

// ---- alerts (8.6) ------------------------------------------------------------------------

/// One alert per held reply, always the same bytes, equal to the spec's example, and
/// containing nothing of the request, the reply, the fact, the peer or the project.
/// Nothing is alerted for an automatic reply or a refusal.
#[tokio::test]
async fn alerts_carry_no_content() {
    let mut owner = Owner::new("alerts");
    assert_eq!(
        owner
            .receive("req-f1", "fact.lookup", "When is the seed order due?")
            .await,
        Released::Sent
    );
    assert_eq!(
        owner
            .receive("req-a1", "activity.query", "What did the owner work on?")
            .await,
        Released::Refused
    );
    assert!(
        owner.alerts.0.is_empty(),
        "an alert was raised for an automatic reply or a refusal"
    );

    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    assert_eq!(
        owner
            .receive("req-b2", "billing.question", "Is invoice 7 paid?")
            .await,
        Released::Held
    );
    assert_eq!(owner.alerts.0.len(), 2);
    assert_eq!(
        owner.alerts.0[0], owner.alerts.0[1],
        "alerts differ, so they say something about the item"
    );
    let sent: Value = serde_json::from_slice(&owner.alerts.0[0]).unwrap();
    assert_eq!(sent, example("alert"));
    assert_eq!(sent, alert());

    let review = owner.desk.review(&key("req-b1")).unwrap();
    let forbidden = [
        BILLING_QUESTION,
        "Is invoice 7 paid?",
        BILLING_TEXT,
        "120",
        "invoice",
        "Invoice",
        "seed",
        "req-b1",
        "req-b2",
        "task-req-b1",
        PEER,
        "pairing",
        PROJECT,
        "garden",
        "billing",
        "note:example-003",
        "fact-billing",
        "revision",
        review.provenance[0]["recordedAt"].as_str().unwrap(),
    ];
    for bytes in &owner.alerts.0 {
        let text = String::from_utf8(bytes.clone()).unwrap();
        for needle in forbidden {
            assert!(
                !text.contains(needle),
                "the alert contains {needle:?}: {text}"
            );
        }
    }
    // The check is able to find such content: the held reply itself contains it.
    let held = review.snapshot.to_string();
    assert!(held.contains(BILLING_TEXT) && held.contains(PROJECT) && held.contains("req-b1"));
}

// ---- commit, deadline at hand-over, frozen bytes (G2, G10, G11) --------------------------

/// What reaches the transport is the frozen, canonical text whose digest the owner
/// approved, byte for byte.
#[tokio::test]
async fn the_committed_bytes_are_the_approved_bytes() {
    let mut owner = Owner::new("bytes");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    owner.outbox.fail = true;
    assert!(owner
        .approve(&key("req-b1"), review.revision)
        .await
        .is_err());
    owner.outbox.fail = false;
    let record = owner.desk.record(&key("req-b1")).cloned().unwrap();
    assert_eq!(owner.reevaluate().await, [(key("req-b1"), Released::Sent)]);

    let bytes = &owner.outbox.committed_bytes[0];
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(bytes.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        digest, record.reply_sha256,
        "the bytes handed over are not the bytes that were approved"
    );
    assert_eq!(
        serde_json::from_str::<Value>(bytes).unwrap(),
        review.snapshot
    );
}

/// The deadline is enforced by the transport at the moment of commit, on its own clock.
/// A reply that passed the gate in time but reaches encryption late (a slow check against
/// the relay) is not committed, and it is destroyed: nothing is sent.
#[tokio::test]
async fn a_reply_that_reaches_encryption_after_its_deadline_is_not_committed() {
    let expires = at("2030-02-13T10:00:00Z");
    let mut owner = Owner::new("late");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    // The gate's own reading is one second before the deadline; the transport's, taken
    // after its checks against the relay, is the deadline.
    owner.time = expires - Duration::seconds(1);
    owner.outbox.clock_at_commit = Some(expires);
    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Discarded
    );
    assert!(
        owner.outbox.out.is_empty(),
        "a reply was committed at its deadline"
    );
    assert_eq!(owner.desk.held().count(), 0);

    // Control: with the transport's clock still before the deadline it is committed.
    let mut owner = Owner::new("in-time");
    assert_eq!(
        owner
            .receive("req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let review = owner.desk.review(&key("req-b1")).unwrap();
    owner.time = expires - Duration::seconds(1);
    owner.outbox.clock_at_commit = Some(expires - Duration::seconds(1));
    assert_eq!(
        owner
            .approve(&key("req-b1"), review.revision)
            .await
            .unwrap(),
        Released::Sent
    );
}

/// Settling treats each held reply on its own. One that the transport cannot take now
/// stays held and reports its error; the others are still refused, discarded or sent.
#[tokio::test]
async fn a_failure_for_one_reply_does_not_stop_the_others() {
    let mut owner = Owner::new("independent");
    for id in ["req-1", "req-2", "req-3"] {
        assert_eq!(
            owner
                .receive(id, "billing.question", BILLING_QUESTION)
                .await,
            Released::Held
        );
    }
    for id in ["req-1", "req-2", "req-3"] {
        owner.approve_but_do_not_send(&key(id)).await;
    }
    // The first cannot be taken; the second and third can.
    owner.outbox.fail_for = Some("req-1".into());
    let world = World {
        time: owner.time,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let results = owner.desk.reevaluate(&world, &mut owner.outbox).await;
    let summary: Vec<(&str, Result<Released, bool>)> = results
        .iter()
        .map(|(k, r)| {
            (
                k.request_id.as_str(),
                r.as_ref().map(|x| *x).map_err(|_| true),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("req-1", Err(true)),
            ("req-2", Ok(Released::Sent)),
            ("req-3", Ok(Released::Sent))
        ]
    );
    assert_eq!(owner.replies().len(), 2);
    assert_eq!(
        owner.desk.held().collect::<Vec<_>>(),
        [&key("req-1")],
        "the reply that failed was lost or the others kept"
    );
}

// ---- the hand-over itself (G10) ----------------------------------------------------------

/// What a transport reports at the end of a hand-over.
type Report = fn() -> Result<Handoff, NotCommitted>;

/// A transport in slow motion: it gives way `before` times, reads the reply's bytes (and
/// with that "encrypts and queues" them), gives way `after` times, and then reports
/// `report`. The test drops it at every point on the way.
struct SlowMotion {
    before: usize,
    after: usize,
    report: Report,
    /// Ciphertext queued: one entry for each time the bytes were read.
    queued: Vec<String>,
    /// Whether the desk still had its copy of the reply and approval: looked at just
    /// before the bytes were taken, and at every pause after.
    desk_copy_before: Vec<bool>,
    desk_copy_after: Vec<bool>,
}

/// Not ready the first time it is asked, ready the second time.
struct GiveWay(bool);

impl std::future::Future for GiveWay {
    type Output = ();
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if std::mem::replace(&mut self.0, true) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    }
}

impl Outbox for SlowMotion {
    fn pairing_active(&self, _: &str) -> bool {
        true
    }
    async fn commit_reply(&mut self, reply: Approved<'_>) -> Result<Handoff, NotCommitted> {
        for _ in 0..self.before {
            GiveWay(false).await;
        }
        let witness = reply.witness();
        self.desk_copy_before.push(witness.desk_copy_exists());
        self.queued.push(reply.take());
        self.desk_copy_after.push(witness.desk_copy_exists());
        for _ in 0..self.after {
            GiveWay(false).await;
            self.desk_copy_after.push(witness.desk_copy_exists());
        }
        (self.report)()
    }
    async fn commit_refusal(&mut self, _: Refusal<'_>) -> Result<Handoff, NotCommitted> {
        panic!("no refusal is expected here")
    }
}

/// Runs `work` for at most `steps` attempts, then drops it. `None` if it was dropped.
fn run_for<T>(steps: usize, work: impl std::future::Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    for _ in 0..steps {
        if let std::task::Poll::Ready(done) = work.as_mut().poll(&mut cx) {
            return Some(done);
        }
    }
    None
}

/// An approved reply on the desk, about to be handed over.
async fn approved(name: &str) -> (Owner, u64) {
    let mut owner = Owner::new(name);
    owner.outbox.fail = true;
    assert_eq!(
        owner
            .receive_from(PEER, "req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let revision = owner.desk.review(&key("req-b1")).unwrap().revision;
    (owner, revision)
}

/// The hand-over is dropped at every point it can be dropped at: while the transport is
/// still preparing, at the moment it has read the bytes, and afterwards. At no point is
/// the reply both on the desk and in the transport's queue. Dropped before the bytes
/// were read, the reply and its approval are still on the desk, and a later attempt
/// sends it once. Dropped after, the desk has nothing left, and a later attempt sends
/// nothing: the queued ciphertext is the only copy.
#[tokio::test]
async fn a_dropped_hand_over_never_leaves_the_reply_in_two_places() {
    let (before, after) = (3, 3);
    let mut seen = (0, 0, 0);
    // One attempt more than the transport needs, so the last round is not dropped.
    for steps in 1..=before + after + 1 {
        let (mut owner, revision) = approved(&format!("dropped-{steps}")).await;
        let world = World {
            time: now(),
            rules: &owner.rules,
            facts: &owner.facts,
        };
        let mut transport = SlowMotion {
            before,
            after,
            report: || Ok(Handoff::Committed),
            queued: Vec::new(),
            desk_copy_before: Vec::new(),
            desk_copy_after: Vec::new(),
        };
        let finished = run_for(
            steps,
            owner
                .desk
                .approve(&key("req-b1"), revision, &world, &mut transport),
        );
        let held = owner.desk.held().count();
        assert!(
            held + transport.queued.len() == 1,
            "after {steps} steps: {held} held, {} queued",
            transport.queued.len()
        );
        match (finished, held) {
            (None, 1) => {
                seen.0 += 1;
                // Nothing was read. The approval is still good: the next attempt sends.
                assert!(owner.desk.record(&key("req-b1")).is_some());
                let again = run_for(100, owner.desk.reevaluate(&world, &mut transport)).unwrap();
                assert_eq!(again[0].1.as_ref().unwrap(), &Released::Sent);
            }
            (None, 0) => {
                seen.1 += 1;
                assert!(owner.desk.record(&key("req-b1")).is_none());
                let again = run_for(100, owner.desk.reevaluate(&world, &mut transport));
                assert!(again.unwrap().is_empty());
            }
            (Some(result), 0) => {
                seen.2 += 1;
                assert_eq!(result.unwrap(), Released::Sent);
            }
            other => panic!("after {steps} steps: {other:?}"),
        }
        assert_eq!(transport.queued.len(), 1, "sent twice or lost");
        // The desk's own copy of the reply and approval exists up to the moment the
        // transport takes the bytes (positive control) and at no pause after it, also
        // while the transport is still at work and has not reported anything.
        assert!(transport.desk_copy_before.iter().all(|&exists| exists));
        assert!(
            transport.desk_copy_after.iter().all(|&exists| !exists),
            "after {steps} steps: the desk kept its copy after the hand-over"
        );
        assert_eq!(owner.desk.held().count(), 0);
    }
    assert_eq!(
        seen,
        (before, after, 1),
        "not every kind of drop was exercised"
    );
}

/// After the bytes were read, nothing the transport reports brings the reply back: not
/// "encrypted but the ciphertext could not be stored", and not an error. The owner is
/// told the outcome is uncertain, and the reply is not sent a second time. A transport
/// that fails before reading the bytes is the positive control: there the reply stays.
#[tokio::test]
async fn an_uncertain_hand_over_destroys_the_reply_and_is_not_repeated() {
    let reports: [(Report, &str); 2] = [
        (|| Ok(Handoff::Uncertain("disk full".into())), "uncertain"),
        (
            || Err(NotCommitted::Unavailable("lost after encryption".into())),
            "error-after-reading",
        ),
    ];
    for (report, name) in reports {
        let (mut owner, revision) = approved(name).await;
        let world = World {
            time: now(),
            rules: &owner.rules,
            facts: &owner.facts,
        };
        let mut transport = SlowMotion {
            before: 0,
            after: 0,
            report,
            queued: Vec::new(),
            desk_copy_before: Vec::new(),
            desk_copy_after: Vec::new(),
        };
        let released = owner
            .desk
            .approve(&key("req-b1"), revision, &world, &mut transport)
            .await
            .unwrap();
        assert_eq!(released, Released::Uncertain, "{name}");
        assert_eq!(owner.desk.held().count(), 0, "{name}: still held");
        assert!(owner.desk.record(&key("req-b1")).is_none(), "{name}");
        assert!(owner
            .desk
            .reevaluate(&world, &mut transport)
            .await
            .is_empty());
        assert_eq!(transport.queued.len(), 1, "{name}: offered again");
    }

    // Positive control: the same failure before the bytes were read keeps the reply.
    let (mut owner, revision) = approved("error-before-reading").await;
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    let failed = owner
        .desk
        .approve(&key("req-b1"), revision, &world, &mut owner.outbox)
        .await;
    assert!(matches!(failed, Err(ReleaseError::Unavailable(_))));
    assert_eq!(owner.desk.held().count(), 1);
    assert!(owner.desk.record(&key("req-b1")).is_some());
}

/// A refusal that the transport cannot take is still owed: the reply is destroyed at
/// once, and the refusal is handed over when the transport can take it, once. If the
/// attempt is dropped before the transport took it, it is still owed; dropped after,
/// it is not offered again.
#[tokio::test]
async fn an_owed_refusal_is_handed_over_once_when_the_transport_can_take_it() {
    let mut owner = Owner::new("owed-refusal");
    owner.outbox.fail = true;
    assert_eq!(
        owner
            .receive_from(PEER, "req-b1", "billing.question", BILLING_QUESTION)
            .await,
        Released::Held
    );
    let revision = owner.desk.review(&key("req-b1")).unwrap().revision;
    let world = World {
        time: now(),
        rules: &owner.rules,
        facts: &owner.facts,
    };
    // Declined while the transport is down: destroyed, refusal owed, nothing sent.
    assert_eq!(
        owner
            .desk
            .decline(&key("req-b1"), revision, &world, &mut owner.outbox)
            .await
            .unwrap(),
        Released::Refused
    );
    assert_eq!(owner.desk.held().count(), 0);
    assert!(
        owner.outbox.out.is_empty(),
        "positive control: not sent yet"
    );

    // The transport is back: the refusal goes out, once.
    owner.outbox.fail = false;
    for _ in 0..3 {
        assert!(owner
            .desk
            .reevaluate(&world, &mut owner.outbox)
            .await
            .is_empty());
    }
    assert_eq!(
        owner.outbox.out,
        [Out::Refusal {
            pairing: PEER.into(),
            request: "req-b1".into()
        }]
    );
    assert_eq!(
        owner.desk.take_finished(),
        [(key("req-b1"), Released::Refused)]
    );
}

/// At most `MAX_OWED` content-free answers are owed at once. Beyond that a refusal is
/// not owed (the request gets no answer), and nothing already owed is pushed out.
#[test]
fn owed_answers_are_bounded() {
    use agent_inbox::release::MAX_OWED;
    let mut desk = Desk::default();
    let until = now() + Duration::hours(1);
    for n in 0..MAX_OWED {
        assert!(desk.refuse(PEER, &format!("req-{n}"), until), "{n}");
    }
    assert!(!desk.refuse(PEER, "req-one-too-many", until));
    assert!(!desk.unsupported(PEER, "req-one-too-many-2", until));
    let owed = desk.owed();
    assert_eq!(owed.len(), MAX_OWED);
    assert_eq!(owed[0].0, key("req-0"));
}

/// Whether anybody was asked goes with the reply to the transport, for what its end is called:
/// one by a plain `auto` rule was sent without asking, one that waited for a yes was not, also
/// if it was handed over only at the second try.
#[tokio::test]
async fn a_reply_says_whether_the_owner_was_asked() {
    let mut owner = Owner::new("asked");
    let question = "When is the seed order due?";
    let sent = owner.receive("req-f1", "fact.lookup", question).await;
    assert_eq!(sent, Released::Sent);
    let question = "What is the invoice amount for the seed order?";
    let held = owner.receive("req-b1", "billing.question", question).await;
    assert_eq!(held, Released::Held);
    owner.approve_but_do_not_send(&key("req-b1")).await;
    assert_eq!(owner.release(&key("req-b1")).await, Released::Sent);
    assert_eq!(owner.outbox.unasked, [true, false]);
}
