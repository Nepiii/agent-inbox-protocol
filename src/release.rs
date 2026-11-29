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
//!   which fact and which stored generation of it was used. The gate compares that with
//!   the fact's current generation, so a replaced fact cannot release a statement composed
//!   from the old one, even if the replacement says the same.
//! - **The gate hands over itself.** There is no result "you may send this". The gate
//!   checks current state and, in the same call and under the same borrows, gives the
//!   frozen snapshot to the outbox. Nothing that passed the gate is ever returned.
//!
//! The gate never reads fact content: only scope metadata and content identity (G3a).

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// A reply that has passed the gate, on its way into encryption. It can only be created
/// inside this module, by the gate, so holding one is the only way to call
/// [`Outbox::commit_reply`]: no other code can ask a transport to send a reply.
///
/// Reading the reply's bytes with [`Approved::task_json`] **is the hand-over**: from that
/// moment the desk treats the reply as gone, whatever the transport reports afterwards
/// and even if the transport's future is dropped. A transport therefore reads the bytes
/// only when it is about to encrypt them, after its own checks.
pub struct Approved<'a> {
    pairing_id: &'a str,
    request_id: &'a str,
    task_json: &'a str,
    not_after: OffsetDateTime,
    taken: &'a AtomicBool,
}

impl Approved<'_> {
    pub fn pairing_id(&self) -> &str {
        self.pairing_id
    }
    pub fn request_id(&self) -> &str {
        self.request_id
    }
    /// The reply `task` as the exact bytes that were digested for approval (RFC 8785
    /// canonical JSON). The transport encrypts these bytes; it does not re-serialise them.
    /// Calling this is the hand-over (see the type's description): it cannot be undone.
    pub fn task_json(&self) -> &str {
        self.taken.store(true, Ordering::SeqCst);
        self.task_json
    }
    /// The request's `expiresAt`. The transport must not commit at or after this time,
    /// judged on its own clock at the moment of encryption (G2).
    pub fn not_after(&self) -> OffsetDateTime {
        self.not_after
    }
}

/// The transport encrypted the content. In both cases the release layer keeps nothing
/// and never offers the same content again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Handoff {
    /// The ciphertext is stored by the transport, which will deliver it.
    Committed,
    /// Encrypted, but the transport could not store the ciphertext. It may never be
    /// delivered, and it will not be encrypted a second time.
    Uncertain(String),
}

/// Why a transport did not commit. In every case nothing was encrypted.
#[derive(Debug, PartialEq, Eq)]
pub enum NotCommitted {
    /// The deadline had passed at the moment of encryption.
    Expired,
    /// The pairing is revoked or its session binding no longer holds.
    PairingGone,
    /// Something else failed before encryption (for example the relay is unreachable).
    Unavailable(String),
}

/// The encrypted channel to paired agents.
///
/// **Commit** means: encrypted for exactly that pairing and stored by the transport as
/// ciphertext. It is the point of no return (G10). A commit does not wait for the relay:
/// delivery happens after it, separately, may fail and be retried, and involves only that
/// ciphertext; the release layer is not told about it and keeps nothing once a reply is
/// handed over.
///
/// Both commit calls may be dropped before they finish. A transport must leave itself
/// usable when that happens.
pub trait Outbox {
    /// G1: the pairing is active (not revoked, not halted).
    fn pairing_active(&self, pairing_id: &str) -> bool;
    /// Commits exactly this reply. The transport re-checks its session binding and the
    /// deadline immediately before encrypting.
    fn commit_reply(
        &mut self,
        reply: Approved<'_>,
    ) -> impl Future<Output = Result<Handoff, NotCommitted>>;
    /// Commits the uniform refusal for a request (D1), under the same deadline rule.
    fn commit_refusal(
        &mut self,
        pairing_id: &str,
        request_id: &str,
        not_after: OffsetDateTime,
    ) -> impl Future<Output = Result<Handoff, NotCommitted>>;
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
    #[error("the transport could not take the reply now: {0}")]
    Unavailable(String),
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
    /// The reply was handed over and is destroyed here, but the transport did not confirm
    /// that its ciphertext is stored. It may or may not arrive; it is never sent again.
    Uncertain,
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
    /// The snapshot as canonical JSON text. These bytes are what the digest covers and
    /// what is handed to the transport. Made when the revision is made.
    frozen: String,
}

fn freeze(snapshot: &Value) -> Result<String, ReleaseError> {
    let bytes = serde_json_canonicalizer::to_vec(snapshot)
        .map_err(|e| ReleaseError::Canonical(e.to_string()))?;
    String::from_utf8(bytes).map_err(|e| ReleaseError::Canonical(e.to_string()))
}

/// The owner's local desk: replies waiting for a decision, and the decisions. Every
/// composed reply goes through it, automatic ones included. Everything here is local.
pub struct Desk {
    held: BTreeMap<ItemKey, Held>,
    records: BTreeMap<ItemKey, ApprovalRecord>,
    /// The last revision number given out. Never reused, also after items are gone.
    last_revision: u64,
    /// The earliest deadline among held replies, for whoever keeps the timer. A reply
    /// that is in the middle of a hand-over still counts.
    deadline: tokio::sync::watch::Sender<Option<OffsetDateTime>>,
    /// Deadline of the reply that is in the middle of a hand-over, if any.
    in_hand: Option<OffsetDateTime>,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
            records: BTreeMap::new(),
            last_revision: 0,
            deadline: tokio::sync::watch::Sender::new(None),
            in_hand: None,
        }
    }
}

/// A reply taken off the desk for the length of one hand-over. If it is dropped before
/// the transport read the reply's bytes (the commit failed early, or its future was
/// dropped), the reply and its decision go back on the desk unchanged. Once the bytes
/// were read, they do not go back, however the hand-over ends.
struct Handover<'d> {
    desk: &'d mut Desk,
    key: ItemKey,
    held: Option<Held>,
    record: Option<ApprovalRecord>,
    taken: AtomicBool,
}

impl Drop for Handover<'_> {
    fn drop(&mut self) {
        self.desk.in_hand = None;
        if !self.taken.load(Ordering::SeqCst) {
            if let Some(held) = self.held.take() {
                self.desk.held.insert(self.key.clone(), held);
                if let Some(record) = self.record.take() {
                    self.desk.records.insert(self.key.clone(), record);
                }
            }
        }
        self.desk.announce();
    }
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
    // The frozen bytes are the snapshot. If they are not, nothing here can be trusted.
    if freeze(&item.snapshot).ok().as_deref() != Some(held.frozen.as_str()) {
        return Verdict::Refuse;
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
    // same stored generation it was when the statement was composed, and is still in
    // scope. Metadata only; no statement is read.
    let mut all_reviewed = true;
    for used in &item.uses {
        match world.facts.scope(&used.fact_id) {
            Some(now)
                if now.generation == used.generation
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
        let frozen = freeze(&item.snapshot)?;
        let revision = self.next_revision();
        self.held.insert(
            key.clone(),
            Held {
                item,
                revision,
                frozen,
            },
        );
        self.announce();
        let released = self.release(&key, world, outbox).await?;
        if released == Released::Held {
            alerts.notify(alert().to_string().as_bytes());
        }
        Ok(released)
    }

    pub fn held(&self) -> impl Iterator<Item = &ItemKey> {
        self.held.keys()
    }

    /// The earliest deadline among held replies, kept current: the receiver is told of
    /// every change, so a timer armed on an older value can be armed again.
    pub fn deadlines(&self) -> tokio::sync::watch::Receiver<Option<OffsetDateTime>> {
        self.deadline.subscribe()
    }

    fn announce(&self) {
        let next = self
            .held
            .values()
            .map(|h| h.item.expires_at)
            .chain(self.in_hand)
            .min();
        self.deadline.send_if_modified(|current| {
            let changed = *current != next;
            *current = next;
            changed
        });
    }

    /// G1: destroys every held reply of a pairing that `gone` names, with its decision.
    /// Nothing is sent. Needs nothing but the desk.
    pub fn discard(&mut self, gone: impl Fn(&str) -> bool) -> Vec<ItemKey> {
        let lost: Vec<ItemKey> = self
            .held
            .keys()
            .filter(|key| gone(&key.pairing_id))
            .cloned()
            .collect();
        for key in &lost {
            self.forget(key);
        }
        lost
    }

    /// True while a reply for this pairing and request is on the desk.
    pub fn holds(&self, key: &ItemKey) -> bool {
        self.held.contains_key(key)
    }

    /// The earliest time at which a held reply expires, so that the caller can come back
    /// then (G12).
    pub fn next_expiry(&self) -> Option<OffsetDateTime> {
        self.held.values().map(|h| h.item.expires_at).min()
    }

    /// G2, G12: destroys every held reply whose deadline has been reached, with its
    /// decision. Nothing is sent. This needs nothing but the desk, so it can be done at
    /// the deadline whatever else is going on.
    pub fn expire(&mut self, now: OffsetDateTime) -> Vec<ItemKey> {
        let due: Vec<ItemKey> = self
            .held
            .iter()
            .filter(|(_, held)| now >= held.item.expires_at)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &due {
            self.forget(key);
        }
        due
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
        held.frozen = freeze(&held.item.snapshot)?;
        held.revision = revision;
        self.records.remove(key);
        Ok(revision)
    }

    /// The gate and the commit, as one step (G10, G11). While this runs the desk is
    /// borrowed mutably, the rules and facts immutably and the outbox mutably, so no
    /// approval, decline, edit, rule change, fact change or other send can come between
    /// the checks and the commit. What is committed is the frozen text stored with the
    /// item; nothing that passed the gate is copied out or returned. Once the transport
    /// has committed, the item and its record are destroyed: from then on only the
    /// transport's ciphertext exists.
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
        let not_after = held.item.expires_at;
        match verdict(held, self.records.get(key), world) {
            Verdict::Hold => return Ok(Released::Held),
            Verdict::Discard => {
                self.forget(key);
                return Ok(Released::Discarded);
            }
            Verdict::Refuse => {
                // The reply is destroyed whatever becomes of the refusal.
                self.forget(key);
                return match outbox
                    .commit_refusal(&key.pairing_id, &key.request_id, not_after)
                    .await
                {
                    Ok(_) => Ok(Released::Refused),
                    Err(NotCommitted::Expired | NotCommitted::PairingGone) => {
                        Ok(Released::Discarded)
                    }
                    Err(NotCommitted::Unavailable(why)) => Err(ReleaseError::Unavailable(why)),
                };
            }
            Verdict::Send => {}
        }
        // The reply leaves the desk for the hand-over. It comes back only if the
        // transport never read its bytes.
        let held = self.held.remove(key);
        let record = self.records.remove(key);
        self.in_hand = Some(not_after);
        let mut handover = Handover {
            desk: self,
            key: key.clone(),
            held,
            record,
            taken: AtomicBool::new(false),
        };
        let committed = {
            let Some(held) = handover.held.as_ref() else {
                return Err(ReleaseError::NotHeld);
            };
            let reply = Approved {
                pairing_id: &key.pairing_id,
                request_id: &key.request_id,
                task_json: &held.frozen,
                not_after,
                taken: &handover.taken,
            };
            outbox.commit_reply(reply).await
        };
        let taken = handover.taken.load(Ordering::SeqCst);
        match committed {
            Ok(Handoff::Committed) => {
                handover.held = None;
                Ok(Released::Sent)
            }
            Ok(Handoff::Uncertain(_)) => {
                handover.held = None;
                Ok(Released::Uncertain)
            }
            // The transport read the bytes and then reported a failure. Whether anything
            // was encrypted is not known here, so the reply is not offered again.
            Err(_) if taken => Ok(Released::Uncertain),
            // The deadline passed, or the binding failed, before anything was read.
            Err(NotCommitted::Expired | NotCommitted::PairingGone) => {
                handover.held = None;
                Ok(Released::Discarded)
            }
            // Nothing was read; the reply goes back on the desk and can be tried again.
            Err(NotCommitted::Unavailable(why)) => Err(ReleaseError::Unavailable(why)),
        }
    }

    /// G12: puts every held reply through the gate again, each on its own: a failure for
    /// one does not stop the others from being sent, refused or discarded. Replies that
    /// are still waiting for the owner stay held.
    pub async fn reevaluate<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Vec<(ItemKey, Result<Released, ReleaseError>)> {
        let keys: Vec<ItemKey> = self.held.keys().cloned().collect();
        let mut results = Vec::new();
        for key in keys {
            let released = self.release(&key, world, outbox).await;
            results.push((key, released));
        }
        results
    }

    fn forget(&mut self, key: &ItemKey) {
        self.held.remove(key);
        self.records.remove(key);
        self.announce();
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
                generation: 7,
            })
        }
    }

    fn held() -> Held {
        let mut held = unfrozen();
        held.frozen = freeze(&held.item.snapshot).unwrap();
        held
    }

    fn unfrozen() -> Held {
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
            frozen: String::new(),
            item: ReleaseItem {
                pairing_id: "pairing-0001".into(),
                request_id: "req-1".into(),
                request_type: "fact.lookup".into(),
                project: "example-garden-app".into(),
                expires_at: OffsetDateTime::UNIX_EPOCH + time::Duration::days(30_000),
                uses: vec![FactUse {
                    fact_id: "fact-1".into(),
                    generation: 7,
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
            generation: 7,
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
        replaced_fact.item.uses[0].generation = 6;
        assert!(
            refuses(&replaced_fact),
            "a statement composed from an earlier generation of the fact"
        );
    }
}
