//! Exact-reply approval, the release gate and generic alerts (issue #6, spec 8.4 to 8.6).
//! No relay: this layer is independent of the transport. Synthetic records only.
//!
//! Every reply the gate lets through is checked by `assert_release_is_what_was_approved`.
//! That check is itself proven: an approval made to "survive" an edit is caught by it.

use std::path::PathBuf;

use agent_inbox::{
    inbox::{
        load_facts, Decision, Handled, MarkerStore, MemoryFacts, ReleaseItem, Responder, Rule,
        RuleTable, ValidFact,
    },
    release::{
        alert, gate, reply_digest, AlertSurface, ApprovalRecord, Desk, Gate, Now, OwnerDecision,
    },
};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

const PROJECT: &str = "example-garden-app";
const PEER: &str = "pairing-0001";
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

fn fact(
    id: &str,
    project: &str,
    answers: &[&str],
    statement: &str,
    synonyms: &[&str],
    reviewed: bool,
) -> ValidFact {
    let record = json!({
        "id": id, "project": project, "answers": answers, "statement": statement,
        "provenance": { "source": format!("note:{id}"), "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": synonyms, "reviewed": reviewed,
    });
    ValidFact::new(serde_json::from_value(record).unwrap()).unwrap()
}

fn billing_fact(answers: &[&str], project: &str, reviewed: bool) -> ValidFact {
    fact(
        "fact-billing",
        project,
        answers,
        BILLING_TEXT,
        &["invoice"],
        reviewed,
    )
}

/// Alerts as a surface outside the machine would receive them: bytes only.
#[derive(Default)]
struct Alerts(Vec<Vec<u8>>);

impl AlertSurface for Alerts {
    fn notify(&mut self, alert: &[u8]) {
        self.0.push(alert.to_vec());
    }
}

/// The owner's local state for one test.
struct Owner {
    facts: MemoryFacts,
    rules: RuleTable,
    markers: MarkerStore,
    desk: Desk,
    alerts: Alerts,
    pairing_active: bool,
}

impl Owner {
    fn new(name: &str) -> Self {
        let (mut facts, rejected) = load_facts(&json!([example("fact")]));
        assert!(rejected.is_empty());
        facts.push(billing_fact(&["billing.question"], PROJECT, true));
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("release-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            facts: MemoryFacts::new(facts),
            rules: RuleTable::new(serde_json::from_value(example("rules")).unwrap()).unwrap(),
            markers: MarkerStore::create(&dir.join("markers.json")).unwrap(),
            desk: Desk::default(),
            alerts: Alerts::default(),
            pairing_active: true,
        }
    }

    /// A request arrives and is decided (issue #5); the result goes to the gate, and a
    /// reply the gate holds goes to the desk, which raises the alert.
    fn receive(&mut self, id: &str, request_type: &str, question: &str) -> Gate {
        let mut message = example("request")["content"]["body"]["message"].clone();
        message["messageId"] = json!(id);
        message["parts"] = json!([{ "text": question }]);
        message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!(request_type);
        let mut responder = Responder {
            facts: &self.facts,
            rules: &self.rules,
            markers: &mut self.markers,
        };
        let item = match responder
            .handle(PEER, &message, now(), &format!("task-{id}"))
            .unwrap()
        {
            Handled::Release(item) => item,
            Handled::Refuse => return Gate::Refuse,
            Handled::NoResponse => panic!("unexpected repeat"),
        };
        let world = Now {
            time: now(),
            pairing_active: self.pairing_active,
            rules: &self.rules,
            facts: &self.facts,
        };
        let result = gate(&item, None, &world);
        if result == Gate::Hold {
            self.desk.hold(item, &mut self.alerts);
        }
        result
    }

    fn release(&mut self, id: &str) -> Gate {
        self.release_at(id, now())
    }

    fn release_at(&mut self, id: &str, time: OffsetDateTime) -> Gate {
        let world = Now {
            time,
            pairing_active: self.pairing_active,
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk.release(id, &world).unwrap()
    }

    fn rule(&mut self, request_type: &str, decision: Decision, require_reviewed: bool) {
        self.rules.set(Rule {
            peer: PEER.into(),
            request_type: request_type.into(),
            project: PROJECT.into(),
            decision,
            require_reviewed,
        });
    }
}

/// The invariant every release must satisfy: what goes out is exactly what the owner
/// approved. Returns the reason it is not, if any.
fn release_differs_from_approval(sent: &Value, record: &ApprovalRecord) -> Option<String> {
    if record.decision != OwnerDecision::Approved {
        return Some("the record is not an approval".into());
    }
    let digest = reply_digest(sent).unwrap();
    (digest != record.reply_sha256)
        .then(|| format!("sent {digest}, approved {}", record.reply_sha256))
}

fn assert_release_is_what_was_approved(sent: &Value, record: &ApprovalRecord) {
    assert_eq!(
        release_differs_from_approval(sent, record),
        None,
        "a reply went out that the owner did not approve"
    );
}

fn text_of(snapshot: &Value) -> String {
    snapshot["artifacts"][0]["parts"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

// ---- what the pilot is judged on -------------------------------------------------------

/// A billing answer is held for approval: nothing is sent, the owner is shown the whole
/// reply, and after approval exactly that reply is released.
#[test]
fn a_billing_answer_is_held_until_the_owner_approves_exactly_it() {
    let mut owner = Owner::new("billing");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    assert_eq!(
        owner.release("req-b1"),
        Gate::Hold,
        "released without approval"
    );

    let review = owner.desk.review("req-b1").unwrap();
    assert_eq!(review.statements, [BILLING_TEXT]);
    assert_eq!(review.provenance.len(), 1);
    assert_eq!(review.provenance[0]["source"], "note:fact-billing");
    assert_eq!(
        (review.project.as_str(), review.request_type.as_str()),
        (PROJECT, "billing.question")
    );

    let record = owner.desk.approve("req-b1", now()).unwrap().clone();
    assert_eq!(record.reply_sha256, reply_digest(&review.snapshot).unwrap());
    assert_eq!(
        (record.request_id.as_str(), record.peer.as_str()),
        ("req-b1", PEER)
    );
    let Gate::Send(sent) = owner.release("req-b1") else {
        panic!("an approved reply was not released")
    };
    assert_eq!(sent, review.snapshot);
    assert_release_is_what_was_approved(&sent, &record);
    // Released once: the item and its record are gone.
    assert!(owner.desk.review("req-b1").is_err() && owner.desk.record("req-b1").is_none());

    // An ordinary project question under the `auto` rule is not held at all.
    assert!(matches!(
        owner.receive("req-f1", "fact.lookup", "When is the seed order due?"),
        Gate::Send(_)
    ));
    assert_eq!(owner.desk.held().count(), 0);
}

/// Approval binds to the exact reply. Any edit after approval voids it: the edited reply
/// is not released until the owner approves that text.
#[test]
fn an_edit_after_approval_invalidates_it() {
    let mut owner = Owner::new("edit");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    let approved = owner.desk.approve("req-b1", now()).unwrap().clone();

    // One character is enough.
    owner
        .desk
        .edit_statement("req-b1", 0, "Invoice 7 for the seed order is 220 euros.")
        .unwrap();
    assert_eq!(
        owner.release("req-b1"),
        Gate::Hold,
        "an edited reply was released on the old approval"
    );
    // A second, different edit: still not what was approved.
    owner
        .desk
        .edit_statement("req-b1", 0, "Invoice 7 for the seed order is 220 euros!")
        .unwrap();
    assert_eq!(owner.release("req-b1"), Gate::Hold);

    let review = owner.desk.review("req-b1").unwrap();
    assert_eq!(
        review.statements,
        ["Invoice 7 for the seed order is 220 euros!"]
    );
    let reapproved = owner.desk.approve("req-b1", now()).unwrap().clone();
    assert_ne!(reapproved.reply_sha256, approved.reply_sha256);
    let Gate::Send(sent) = owner.release("req-b1") else {
        panic!("the re-approved reply was not released")
    };
    assert_eq!(text_of(&sent), "Invoice 7 for the seed order is 220 euros!");
    assert_release_is_what_was_approved(&sent, &reapproved);
    // The first approval never covered what was sent.
    assert!(release_differs_from_approval(&sent, &approved).is_some());
}

/// Positive control. If an approval were allowed to survive an edit (here: a record
/// rewritten to carry the digest of the edited text, as a faulty gate would effectively
/// accept), the check used by every test above reports it.
#[test]
fn the_check_catches_an_approval_that_survives_an_edit() {
    let mut owner = Owner::new("control");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    let approved = owner.desk.approve("req-b1", now()).unwrap().clone();
    let approved_snapshot = owner.desk.review("req-b1").unwrap().snapshot;
    owner
        .desk
        .edit_statement("req-b1", 0, "Invoice 7 for the seed order is 999 euros.")
        .unwrap();
    let edited = owner.desk.review("req-b1").unwrap().snapshot;

    // What a gate that ignored the digest would send: the edited snapshot.
    assert_eq!(
        release_differs_from_approval(&approved_snapshot, &approved),
        None
    );
    let caught = release_differs_from_approval(&edited, &approved);
    assert!(
        caught.is_some(),
        "the check accepted an edited reply under the old approval"
    );
    // And the real gate does not send it.
    assert_eq!(owner.release("req-b1"), Gate::Hold);
}

/// A record that is for another request, pairing, type or project, or that is not an
/// approval, releases nothing.
#[test]
fn an_approval_for_something_else_releases_nothing() {
    let mut owner = Owner::new("mismatch");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    let item: ReleaseItem = owner.desk.held().next().unwrap().clone();
    let good = owner.desk.approve("req-b1", now()).unwrap().clone();
    let world = Now {
        time: now(),
        pairing_active: true,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    assert!(matches!(gate(&item, Some(&good), &world), Gate::Send(_)));

    type Change = Box<dyn Fn(&mut ApprovalRecord)>;
    let changes: Vec<(&str, Change)> = vec![
        (
            "other request",
            Box::new(|r| r.request_id = "req-b2".into()),
        ),
        (
            "other pairing",
            Box::new(|r| r.peer = "pairing-0002".into()),
        ),
        (
            "other type",
            Box::new(|r| r.request_type = "fact.lookup".into()),
        ),
        (
            "other project",
            Box::new(|r| r.project = "example-other-project".into()),
        ),
        (
            "other digest",
            Box::new(|r| r.reply_sha256 = "0".repeat(64)),
        ),
    ];
    for (name, change) in &changes {
        let mut record = good.clone();
        change(&mut record);
        assert_eq!(gate(&item, Some(&record), &world), Gate::Hold, "{name}");
    }
    assert_eq!(gate(&item, None, &world), Gate::Hold);
}

// ---- current state at release (G1, G2, G4, G9) ------------------------------------------

/// The rule is looked up again at release. A rule removed or turned into a refusal while
/// a reply is held, also an approved one, stops the send with the uniform refusal.
#[test]
fn a_rule_withdrawn_before_release_stops_the_send() {
    for withdraw in ["refuse", "remove"] {
        let mut owner = Owner::new(&format!("rule-{withdraw}"));
        assert_eq!(
            owner.receive("req-b1", "billing.question", BILLING_QUESTION),
            Gate::Hold
        );
        owner.desk.approve("req-b1", now()).unwrap();
        match withdraw {
            "refuse" => owner.rule("billing.question", Decision::Refuse, false),
            _ => owner.rules.remove(PEER, "billing.question", PROJECT),
        }
        assert_eq!(
            owner.release("req-b1"),
            Gate::Refuse,
            "{withdraw}: an approved reply went out after its rule was withdrawn"
        );
        assert!(
            owner.desk.review("req-b1").is_err(),
            "{withdraw}: the refused reply was kept"
        );
    }
}

/// A request that expired while its reply was held is not answered, approved or not, and
/// gets no refusal either. The same when the pairing was revoked.
#[test]
fn expiry_or_revocation_before_release_sends_nothing_at_all() {
    let expires = at("2030-02-13T10:00:00Z");
    let mut owner = Owner::new("expired");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    owner.desk.approve("req-b1", now()).unwrap();
    assert_eq!(
        owner.release_at("req-b1", expires),
        Gate::Discard,
        "released at the moment of expiry"
    );

    let mut owner = Owner::new("expired-just-before");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    owner.desk.approve("req-b1", now()).unwrap();
    assert!(matches!(
        owner.release_at("req-b1", expires - Duration::seconds(1)),
        Gate::Send(_)
    ));

    let mut owner = Owner::new("revoked");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    owner.desk.approve("req-b1", now()).unwrap();
    owner.pairing_active = false;
    assert_eq!(
        owner.release("req-b1"),
        Gate::Discard,
        "an approved reply went out after revocation"
    );
    assert_eq!(owner.desk.held().count(), 0);
}

/// An automatic reply that was not yet sent is held if the rule has become
/// `needs-approval`, or if `requireReviewed` now applies to an unreviewed fact.
#[test]
fn a_tightened_rule_holds_a_reply_composed_as_automatic() {
    let mut owner = Owner::new("tightened");
    let mut message = example("request")["content"]["body"]["message"].clone();
    message["messageId"] = json!("req-f1");
    let mut responder = Responder {
        facts: &owner.facts,
        rules: &owner.rules,
        markers: &mut owner.markers,
    };
    let Handled::Release(item) = responder.handle(PEER, &message, now(), "task-f1").unwrap() else {
        panic!()
    };
    assert_eq!(item.decision, Decision::Auto);

    owner.rule("fact.lookup", Decision::NeedsApproval, false);
    let world = Now {
        time: now(),
        pairing_active: true,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    assert_eq!(gate(&item, None, &world), Gate::Hold);

    // requireReviewed with a fact that is no longer reviewed.
    owner.rule("fact.lookup", Decision::Auto, true);
    let world = Now {
        time: now(),
        pairing_active: true,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    assert!(matches!(gate(&item, None, &world), Gate::Send(_)));
    let mut unreviewed: agent_inbox::inbox::Fact = serde_json::from_value(example("fact")).unwrap();
    unreviewed.reviewed = false;
    owner.facts.put(ValidFact::new(unreviewed).unwrap());
    let world = Now {
        time: now(),
        pairing_active: true,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    assert_eq!(gate(&item, None, &world), Gate::Hold);
}

/// A5: the owner declines; the reply is destroyed and the uniform refusal is owed.
#[test]
fn a_declined_reply_is_refused() {
    let mut owner = Owner::new("declined");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    assert_eq!(
        owner.desk.decline("req-b1", now()).unwrap().decision,
        OwnerDecision::Declined
    );
    assert_eq!(owner.release("req-b1"), Gate::Refuse);
    assert_eq!(owner.desk.held().count(), 0);
}

// ---- the facts behind a held reply (G3, G3a) ---------------------------------------------

/// A held or approved reply is refused if a fact it used is no longer eligible: the
/// request's type removed from its `answers`, the fact moved to another project, or the
/// fact deleted. A matching approval does not override this.
#[test]
fn a_reply_whose_fact_lost_eligibility_is_refused_despite_approval() {
    for change in ["type-removed", "moved-project", "deleted"] {
        let mut owner = Owner::new(&format!("eligibility-{change}"));
        assert_eq!(
            owner.receive("req-b1", "billing.question", BILLING_QUESTION),
            Gate::Hold
        );
        let record = owner.desk.approve("req-b1", now()).unwrap().clone();
        let snapshot = owner.desk.review("req-b1").unwrap().snapshot;
        assert_eq!(
            release_differs_from_approval(&snapshot, &record),
            None,
            "{change}: the approval does match"
        );
        match change {
            "type-removed" => owner
                .facts
                .put(billing_fact(&["activity.query"], PROJECT, true)),
            "moved-project" => owner.facts.put(billing_fact(
                &["billing.question"],
                "example-other-project",
                true,
            )),
            _ => owner.facts.remove("fact-billing"),
        }
        assert_eq!(
            owner.release("req-b1"),
            Gate::Refuse,
            "{change}: released although the fact no longer qualifies"
        );
    }
}

/// The fact list of a release item must be complete: an answer with a missing or short
/// list is refused, never held for approval. "No facts" with an empty list is correct. A
/// snapshot that answers another request or cites another project is refused.
#[test]
fn an_incomplete_fact_list_or_a_foreign_snapshot_is_refused() {
    let mut owner = Owner::new("factlist");
    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    let item: ReleaseItem = owner.desk.held().next().unwrap().clone();
    let record = owner.desk.approve("req-b1", now()).unwrap().clone();
    let world = Now {
        time: now(),
        pairing_active: true,
        rules: &owner.rules,
        facts: &owner.facts,
    };
    assert!(matches!(gate(&item, Some(&record), &world), Gate::Send(_)));

    let mut empty = item.clone();
    empty.fact_ids.clear();
    assert_eq!(
        gate(&empty, Some(&record), &world),
        Gate::Refuse,
        "an answer without its fact list was not refused"
    );
    assert_eq!(
        gate(&empty, None, &world),
        Gate::Refuse,
        "an answer without its fact list was held instead of refused"
    );

    let mut unknown = item.clone();
    unknown.fact_ids = vec!["fact-that-never-existed".into()];
    assert_eq!(gate(&unknown, Some(&record), &world), Gate::Refuse);

    let mut other_request = item.clone();
    other_request.snapshot["metadata"]["urn:agent-inbox:v0:reply"]["inReplyTo"] =
        json!("req-other");
    assert_eq!(gate(&other_request, Some(&record), &world), Gate::Refuse);

    let mut other_project = item.clone();
    other_project.snapshot["artifacts"][0]["metadata"]["urn:agent-inbox:v0:reply"]["provenance"]
        [0]["project"] = json!("example-other-project");
    assert_eq!(gate(&other_project, Some(&record), &world), Gate::Refuse);

    // "No facts" under needs-approval: held with an empty list, released when approved.
    assert_eq!(
        owner.receive("req-b2", "billing.question", "What colour is the fence?"),
        Gate::Hold
    );
    owner.desk.approve("req-b2", now()).unwrap();
    let Gate::Send(sent) = owner.release("req-b2") else {
        panic!("an approved 'no facts' reply was not released")
    };
    assert_eq!(
        sent["metadata"]["urn:agent-inbox:v0:reply"]["outcome"],
        "no-facts"
    );
    assert!(sent.get("artifacts").is_none());
}

// ---- alerts (8.6) ------------------------------------------------------------------------

/// One alert per held reply, always the same bytes, equal to the spec's example, and
/// containing nothing of the request, the reply, the fact, the peer or the project.
/// Nothing is alerted for an automatic reply or a refusal.
#[test]
fn alerts_carry_no_content() {
    let mut owner = Owner::new("alerts");
    assert!(matches!(
        owner.receive("req-f1", "fact.lookup", "When is the seed order due?"),
        Gate::Send(_)
    ));
    assert_eq!(
        owner.receive("req-a1", "activity.query", "What did the owner work on?"),
        Gate::Refuse
    );
    assert!(
        owner.alerts.0.is_empty(),
        "an alert was raised for an automatic reply or a refusal"
    );

    assert_eq!(
        owner.receive("req-b1", "billing.question", BILLING_QUESTION),
        Gate::Hold
    );
    assert_eq!(
        owner.receive("req-b2", "billing.question", "Is invoice 7 paid?"),
        Gate::Hold
    );
    assert_eq!(owner.alerts.0.len(), 2);
    assert_eq!(
        owner.alerts.0[0], owner.alerts.0[1],
        "alerts differ, so they say something about the item"
    );
    let sent: Value = serde_json::from_slice(&owner.alerts.0[0]).unwrap();
    assert_eq!(sent, example("alert"));
    assert_eq!(sent, alert());

    let review = owner.desk.review("req-b1").unwrap();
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
        "note:fact-billing",
        "fact-billing",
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
