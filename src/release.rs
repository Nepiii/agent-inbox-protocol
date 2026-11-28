//! Holding a composed reply for the owner, approval bound to exactly what the owner was
//! shown, and the release gate (spec 8.4 to 8.6). Independent of the transport, which it
//! sees only as an [`Outbox`].
//!
//! Three properties shape this module:
//!
//! - **Consent is to a revision.** Every held reply has a revision number that is never
//!   reused. The owner is shown one revision and approves that revision; approving any
//!   other is refused, and an edit makes a new revision and deletes the earlier decision.
//! - **Facts are identified, not only named.** A release item records, per statement,
//!   which fact and which content of it was used. The gate compares that with the fact as
//!   it is now, so a replaced fact cannot release a statement composed from the old one.
//! - **The gate hands over itself.** There is no result "you may send this". The gate
//!   checks current state and, in the same call and under the same borrows, gives the
//!   frozen snapshot to the outbox. Nothing that passed the gate is ever returned.
//!
//! The gate never reads fact content: only scope metadata and content identity (G3a).

use std::collections::BTreeMap;
use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{
    digest::canonical_sha256,
    envelope::{AIP_VERSION, REPLY_EXT},
    inbox::{Decision, FactScopes, Outcome, ReleaseItem, Rules},
};

// ---- alerts (8.6) ----------------------------------------------------------------------

/// The whole alert. It is the same for every held reply and names nothing: no text,
/// peer, project, request type or identifier.
pub fn alert() -> Value {
    json!({ "aip": AIP_VERSION, "kind": "alert", "text": "An item is waiting for your review." })
}

/// Where an alert goes. For the pilot this is a local surface only; anything that leaves
/// the machine would see exactly the bytes of [`alert`].
pub trait AlertSurface {
    fn notify(&mut self, alert: &[u8]);
}

// ---- the transport, as this layer sees it ----------------------------------------------

#[derive(Debug, thiserror::Error)]
#[error("the reply could not be handed to the transport: {0}")]
pub struct OutboxError(pub String);

/// The encrypted channel to paired agents. The release gate is the only caller of
/// `send_reply`: a reply reaches the transport from inside the gate or not at all.
pub trait Outbox {
    /// G1: the pairing is active (not revoked, not halted).
    fn pairing_active(&self, pairing_id: &str) -> bool;
    /// Encrypts and sends exactly this reply `task` to that pairing. The transport
    /// re-checks its own session binding before it encrypts and fails if it does not hold.
    fn send_reply(
        &mut self,
        pairing_id: &str,
        task: &Value,
    ) -> impl Future<Output = Result<(), OutboxError>>;
    /// Sends the uniform refusal for a request (D1).
    fn send_refusal(
        &mut self,
        pairing_id: &str,
        request_id: &str,
    ) -> impl Future<Output = Result<(), OutboxError>>;
}

// ---- records ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("the reply cannot be put into canonical form: {0}")]
    Canonical(String),
    #[error("no held reply for this pairing and request")]
    NotHeld,
    #[error("the reply has changed since it was shown; review it again")]
    StaleReview,
    #[error("a reply for this pairing and request is already held")]
    AlreadyHeld,
    #[error(transparent)]
    Outbox(#[from] OutboxError),
}

/// A2: SHA-256 over the reply `task` in RFC 8785 canonical form, as lower-case hex.
pub fn reply_digest(task: &Value) -> Result<String, ReleaseError> {
    canonical_sha256(task).map_err(ReleaseError::Canonical)
}

/// A held reply is identified by its pairing and its request ID together: request IDs
/// are chosen by peers and are unique only within a pairing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ItemKey {
    pub pairing_id: String,
    pub request_id: String,
}

impl ItemKey {
    pub fn new(pairing_id: &str, request_id: &str) -> Self {
        Self {
            pairing_id: pairing_id.to_owned(),
            request_id: request_id.to_owned(),
        }
    }

    fn of(item: &ReleaseItem) -> Self {
        Self::new(item.pairing_id(), item.request_id())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnerDecision {
    Approved,
    Declined,
}

/// A2. Local only: it never leaves the machine and nothing on the wire claims it (A4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRecord {
    pub request_id: String,
    /// The local pairing ID.
    pub peer: String,
    pub request_type: String,
    pub project: String,
    pub decision: OwnerDecision,
    /// The revision the owner was shown and decided on.
    pub revision: u64,
    pub reply_sha256: String,
    #[serde(with = "time::serde::rfc3339")]
    pub decided_at: OffsetDateTime,
}

/// What the owner is shown (A1): the complete reply that would be sent, and the revision
/// that an approval has to name.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub key: ItemKey,
    pub revision: u64,
    pub request_type: String,
    pub project: String,
    pub statements: Vec<String>,
    pub provenance: Vec<Value>,
    /// The exact `task` that would be sent.
    pub snapshot: Value,
}

/// What became of a reply at the gate (8.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    /// G8: the snapshot was handed to the transport.
    Sent,
    /// G3, G3a, G4, G5: destroyed; the uniform refusal was handed to the transport.
    Refused,
    /// G6, G7: kept for the owner; nothing was sent.
    Held,
    /// G1, G2: destroyed; nothing was sent, not even a refusal.
    Discarded,
}

/// The owner's current rules and facts, and the time.
pub struct World<'a, R: Rules, F: FactScopes> {
    pub time: OffsetDateTime,
    pub rules: &'a R,
    pub facts: &'a F,
}

struct Held {
    item: ReleaseItem,
    revision: u64,
}

/// The owner's local desk: replies waiting for a decision, and the decisions. Every
/// composed reply goes through it, automatic ones included. Everything here is local.
#[derive(Default)]
pub struct Desk {
    held: BTreeMap<ItemKey, Held>,
    records: BTreeMap<ItemKey, ApprovalRecord>,
    /// The last revision number given out. Never reused, also after items are gone.
    last_revision: u64,
}

enum Verdict {
    Discard,
    Refuse,
    Hold,
    Send,
}

/// 8.5, G2 to G9 in order, on current state. G1 is checked by the caller on the outbox.
fn verdict<R: Rules, F: FactScopes>(
    held: &Held,
    record: Option<&ApprovalRecord>,
    world: &World<'_, R, F>,
) -> Verdict {
    let item = &held.item;
    // G2.
    if world.time >= item.expires_at {
        return Verdict::Discard;
    }
    // G3: the snapshot answers this request and stays inside its project.
    let reply = &item.snapshot["metadata"][REPLY_EXT];
    if reply["inReplyTo"] != item.request_id.as_str() {
        return Verdict::Refuse;
    }
    let artifacts = item
        .snapshot
        .get("artifacts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut statements = 0;
    let mut cited = 0;
    for artifact in &artifacts {
        statements += artifact["parts"].as_array().map_or(0, Vec::len);
        let Some(provenance) = artifact["metadata"][REPLY_EXT]["provenance"].as_array() else {
            return Verdict::Refuse;
        };
        if provenance
            .iter()
            .any(|p| p["project"] != item.project.as_str())
        {
            return Verdict::Refuse;
        }
        cited += provenance.len();
    }
    // G3a, association: one recorded fact per statement and per provenance entry, made
    // with this snapshot; none for "no facts".
    let associated = match item.outcome {
        Outcome::Answer => {
            !item.uses.is_empty() && item.uses.len() == statements && item.uses.len() == cited
        }
        Outcome::NoFacts => item.uses.is_empty() && artifacts.is_empty(),
    };
    let outcome_matches = reply["outcome"]
        == if item.outcome == Outcome::Answer {
            "answer"
        } else {
            "no-facts"
        };
    if !(associated && outcome_matches) {
        return Verdict::Refuse;
    }
    // G3a, eligibility and identity: every fact behind a statement still exists, is the
    // same content it was when the statement was composed, and is still in scope.
    // Metadata and identity only; no statement is read.
    let mut all_reviewed = true;
    for used in &item.uses {
        match world.facts.scope(&used.fact_id) {
            Some(now)
                if now.content_id == used.content_id
                    && now.project == item.project
                    && now.answers.contains(&item.request_type) =>
            {
                all_reviewed &= now.reviewed;
            }
            _ => return Verdict::Refuse,
        }
    }
    // G4, G9: the effective decision, recomputed from the current rule and review state.
    let Some(rule) = world
        .rules
        .lookup(&item.pairing_id, &item.request_type, &item.project)
    else {
        return Verdict::Refuse;
    };
    let effective = match rule.decision {
        Decision::Refuse => return Verdict::Refuse,
        Decision::Auto if !(rule.require_reviewed && !all_reviewed) => Decision::Auto,
        _ => Decision::NeedsApproval,
    };
    // A record counts only for this item, this revision and this exact snapshot.
    let current_digest = reply_digest(&item.snapshot).ok();
    let binding = record.filter(|r| {
        r.request_id == item.request_id
            && r.peer == item.pairing_id
            && r.request_type == item.request_type
            && r.project == item.project
            && r.revision == held.revision
            && Some(&r.reply_sha256) == current_digest.as_ref()
    });
    // G5.
    if binding.is_some_and(|r| r.decision == OwnerDecision::Declined) {
        return Verdict::Refuse;
    }
    // G6 to G8.
    if effective == Decision::Auto || binding.is_some_and(|r| r.decision == OwnerDecision::Approved)
    {
        Verdict::Send
    } else {
        Verdict::Hold
    }
}

impl Desk {
    fn next_revision(&mut self) -> u64 {
        self.last_revision += 1;
        self.last_revision
    }

    /// Takes a reply the responder composed and puts it through the gate at once. An
    /// automatic reply is handed to the transport; one that needs approval is kept and
    /// the generic alert is raised; a refused one gets the uniform refusal. A second
    /// reply for a pairing and request that is already held is refused as a mistake of
    /// the caller: it never replaces what the owner may be looking at.
    pub async fn submit<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        item: ReleaseItem,
        world: &World<'_, R, F>,
        outbox: &mut O,
        alerts: &mut dyn AlertSurface,
    ) -> Result<Released, ReleaseError> {
        let key = ItemKey::of(&item);
        if self.held.contains_key(&key) {
            return Err(ReleaseError::AlreadyHeld);
        }
        let revision = self.next_revision();
        self.held.insert(key.clone(), Held { item, revision });
        let released = self.release(&key, world, outbox).await?;
        if released == Released::Held {
            alerts.notify(alert().to_string().as_bytes());
        }
        Ok(released)
    }

    pub fn held(&self) -> impl Iterator<Item = &ItemKey> {
        self.held.keys()
    }

    /// The earliest time at which a held reply expires, so that the caller can come back
    /// then (G12).
    pub fn next_expiry(&self) -> Option<OffsetDateTime> {
        self.held.values().map(|h| h.item.expires_at).min()
    }

    /// A1: the complete reply as it stands, text and provenance, with its revision.
    pub fn review(&self, key: &ItemKey) -> Result<Review, ReleaseError> {
        let held = self.held.get(key).ok_or(ReleaseError::NotHeld)?;
        let artifact = &held.item.snapshot["artifacts"][0];
        let texts = artifact["parts"].as_array().cloned().unwrap_or_default();
        Ok(Review {
            key: key.clone(),
            revision: held.revision,
            request_type: held.item.request_type.clone(),
            project: held.item.project.clone(),
            statements: texts
                .iter()
                .filter_map(|p| p["text"].as_str().map(str::to_owned))
                .collect(),
            provenance: artifact["metadata"][REPLY_EXT]["provenance"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            snapshot: held.item.snapshot.clone(),
        })
    }

    pub fn record(&self, key: &ItemKey) -> Option<&ApprovalRecord> {
        self.records.get(key)
    }

    /// A2: the owner approves the revision they were shown. If the reply has changed
    /// since (another revision), nothing is recorded and the owner has to look again.
    /// The item is then put through the gate (G12).
    pub async fn approve<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Result<Released, ReleaseError> {
        self.decide(key, shown_revision, OwnerDecision::Approved, world.time)?;
        self.release(key, world, outbox).await
    }

    /// A5: the owner declines the revision they were shown. The reply is destroyed and
    /// the uniform refusal goes out through the gate.
    pub async fn decline<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Result<Released, ReleaseError> {
        self.decide(key, shown_revision, OwnerDecision::Declined, world.time)?;
        self.release(key, world, outbox).await
    }

    fn decide(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
        decision: OwnerDecision,
        at: OffsetDateTime,
    ) -> Result<(), ReleaseError> {
        let held = self.held.get(key).ok_or(ReleaseError::NotHeld)?;
        if held.revision != shown_revision {
            return Err(ReleaseError::StaleReview);
        }
        let record = ApprovalRecord {
            request_id: held.item.request_id.clone(),
            peer: held.item.pairing_id.clone(),
            request_type: held.item.request_type.clone(),
            project: held.item.project.clone(),
            decision,
            revision: held.revision,
            reply_sha256: reply_digest(&held.item.snapshot)?,
            decided_at: at,
        };
        self.records.insert(key.clone(), record);
        Ok(())
    }

    /// A3: the owner changes the text of one statement. This makes a new revision and
    /// deletes any decision made on an earlier one; it does not come back if the text is
    /// later changed back. Returns the new revision.
    pub fn edit_statement(
        &mut self,
        key: &ItemKey,
        index: usize,
        text: &str,
    ) -> Result<u64, ReleaseError> {
        let revision = self.next_revision();
        let held = self.held.get_mut(key).ok_or(ReleaseError::NotHeld)?;
        let Some(part) = held.item.snapshot["artifacts"][0]["parts"].get_mut(index) else {
            return Err(ReleaseError::NotHeld);
        };
        part["text"] = json!(text);
        held.revision = revision;
        self.records.remove(key);
        Ok(revision)
    }

    /// The gate and the hand-over, as one step (G10, G11). While this runs the desk is
    /// borrowed mutably, the rules and facts immutably and the outbox mutably, so no
    /// approval, decline, edit, rule change, fact change or other send can come between
    /// the checks and the hand-over of the snapshot. The snapshot handed over is the one
    /// stored in the item; it is not copied out, edited or returned.
    pub async fn release<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        key: &ItemKey,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Result<Released, ReleaseError> {
        let held = self.held.get(key).ok_or(ReleaseError::NotHeld)?;
        // G1 first: for a revoked or halted pairing nothing is sent, not even a refusal.
        if !outbox.pairing_active(&key.pairing_id) {
            self.forget(key);
            return Ok(Released::Discarded);
        }
        match verdict(held, self.records.get(key), world) {
            Verdict::Hold => Ok(Released::Held),
            Verdict::Discard => {
                self.forget(key);
                Ok(Released::Discarded)
            }
            Verdict::Refuse => {
                self.forget(key);
                outbox
                    .send_refusal(&key.pairing_id, &key.request_id)
                    .await?;
                Ok(Released::Refused)
            }
            Verdict::Send => match outbox
                .send_reply(&key.pairing_id, &held.item.snapshot)
                .await
            {
                Ok(()) => {
                    self.forget(key);
                    Ok(Released::Sent)
                }
                // The transport refused at its own binding check: the pairing is gone.
                Err(_) if !outbox.pairing_active(&key.pairing_id) => {
                    self.forget(key);
                    Ok(Released::Discarded)
                }
                // Otherwise the reply was not sent and stays held; the caller may retry.
                Err(e) => Err(e.into()),
            },
        }
    }

    /// G12: puts every held reply through the gate again. To be called after any change
    /// of a rule, a fact or a pairing, and when [`Desk::next_expiry`] is reached. Replies
    /// that are still waiting for the owner stay; everything else is resolved.
    pub async fn reevaluate<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Result<Vec<(ItemKey, Released)>, ReleaseError> {
        let keys: Vec<ItemKey> = self.held.keys().cloned().collect();
        let mut results = Vec::new();
        for key in keys {
            let released = self.release(&key, world, outbox).await?;
            results.push((key, released));
        }
        Ok(results)
    }

    fn forget(&mut self, key: &ItemKey) {
        self.held.remove(key);
        self.records.remove(key);
    }
}

#[cfg(test)]
mod tests {
    //! Cases that need a release item no caller can build: the fields of a `ReleaseItem`
    //! are private to this crate, so a tampered one exists only in these tests.

    use super::*;
    use crate::inbox::{FactScope, FactUse, Rule};

    struct OneRule(Decision);
    impl Rules for OneRule {
        fn lookup(&self, peer: &str, request_type: &str, project: &str) -> Option<Rule> {
            Some(Rule {
                peer: peer.into(),
                request_type: request_type.into(),
                project: project.into(),
                decision: self.0,
                require_reviewed: false,
            })
        }
    }

    struct OneFact;
    impl FactScopes for OneFact {
        fn scope(&self, fact_id: &str) -> Option<FactScope> {
            (fact_id == "fact-1").then(|| FactScope {
                project: "example-garden-app".into(),
                answers: vec!["fact.lookup".into()],
                reviewed: true,
                content_id: "content-1".into(),
            })
        }
    }

    fn held() -> Held {
        let snapshot = json!({
            "id": "task-1",
            "status": { "state": "TASK_STATE_COMPLETED" },
            "artifacts": [{
                "artifactId": "task-1-a1",
                "parts": [{ "text": "Seed order is due on 2030-03-01." }],
                "metadata": { REPLY_EXT: { "provenance": [
                    { "source": "note:example-001", "project": "example-garden-app", "recordedAt": "2030-02-10T09:00:00Z" }
                ] } },
            }],
            "metadata": { REPLY_EXT: { "inReplyTo": "req-1", "outcome": "answer" } },
        });
        Held {
            revision: 1,
            item: ReleaseItem {
                pairing_id: "pairing-0001".into(),
                request_id: "req-1".into(),
                request_type: "fact.lookup".into(),
                project: "example-garden-app".into(),
                expires_at: OffsetDateTime::UNIX_EPOCH + time::Duration::days(30_000),
                uses: vec![FactUse {
                    fact_id: "fact-1".into(),
                    content_id: "content-1".into(),
                }],
                outcome: Outcome::Answer,
                snapshot,
                decision: Decision::Auto,
            },
        }
    }

    fn sends(held: &Held) -> bool {
        let world = World {
            time: OffsetDateTime::UNIX_EPOCH,
            rules: &OneRule(Decision::Auto),
            facts: &OneFact,
        };
        matches!(verdict(held, None, &world), Verdict::Send)
    }

    fn refuses(held: &Held) -> bool {
        let world = World {
            time: OffsetDateTime::UNIX_EPOCH,
            rules: &OneRule(Decision::Auto),
            facts: &OneFact,
        };
        matches!(verdict(held, None, &world), Verdict::Refuse)
    }

    #[test]
    fn the_untampered_item_is_sent() {
        assert!(sends(&held()));
    }

    #[test]
    fn an_answer_whose_fact_list_does_not_match_its_snapshot_is_refused() {
        let mut missing = held();
        missing.item.uses.clear();
        assert!(refuses(&missing), "an answer without its facts");

        let mut extra_statement = held();
        extra_statement.item.snapshot["artifacts"][0]["parts"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "text": "And the invoice is 120 euros." }));
        assert!(
            refuses(&extra_statement),
            "a statement with no fact behind it"
        );

        let mut extra_fact = held();
        extra_fact.item.uses.push(FactUse {
            fact_id: "fact-1".into(),
            content_id: "content-1".into(),
        });
        assert!(refuses(&extra_fact), "more facts recorded than statements");

        let mut uncited = held();
        uncited.item.snapshot["artifacts"][0]["metadata"][REPLY_EXT]["provenance"] = json!([]);
        assert!(refuses(&uncited), "a statement without provenance");

        let mut no_facts_with_text = held();
        no_facts_with_text.item.outcome = Outcome::NoFacts;
        assert!(
            refuses(&no_facts_with_text),
            "'no facts' that carries an answer"
        );
    }

    #[test]
    fn a_snapshot_for_another_request_project_or_fact_is_refused() {
        let mut other_request = held();
        other_request.item.snapshot["metadata"][REPLY_EXT]["inReplyTo"] = json!("req-other");
        assert!(refuses(&other_request));

        let mut other_project = held();
        other_project.item.snapshot["artifacts"][0]["metadata"][REPLY_EXT]["provenance"][0]
            ["project"] = json!("example-other-project");
        assert!(refuses(&other_project));

        let mut unknown_fact = held();
        unknown_fact.item.uses[0].fact_id = "fact-that-never-existed".into();
        assert!(refuses(&unknown_fact));

        let mut replaced_fact = held();
        replaced_fact.item.uses[0].content_id = "content-of-an-earlier-version".into();
        assert!(
            refuses(&replaced_fact),
            "a statement composed from content the fact no longer has"
        );
    }
}
