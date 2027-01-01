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
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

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
/// [`Approved::take`] **is the hand-over**. It gives the reply's bytes to the caller,
/// once, and at that moment the desk's own copy of the reply and of its approval is
/// destroyed: nothing of them is kept for the time the transport then needs, and
/// nothing can bring them back, whatever the transport reports afterwards and even if
/// its future is dropped. A transport therefore takes the bytes only when it is about
/// to encrypt them, after its own checks.
pub struct Approved<'a> {
    pairing_id: &'a str,
    request_id: &'a str,
    not_after: OffsetDateTime,
    note: crate::owner::ReplyNote,
    parcel: &'a Parcel,
    committing: &'a AtomicBool,
}

/// The desk's copy of a reply and its approval during a hand-over; empty once taken.
type Parcel = Mutex<Option<(Held, Option<ApprovalRecord>)>>;

/// Lets a transport's caller check that the desk's copy is gone after the hand-over.
pub struct Witness<'a>(&'a Parcel);

impl Witness<'_> {
    /// True while the desk still has the reply and its approval.
    pub fn desk_copy_exists(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }
}

impl<'a> Approved<'a> {
    pub fn pairing_id(&self) -> &str {
        self.pairing_id
    }
    pub fn request_id(&self) -> &str {
        self.request_id
    }
    /// The request's `expiresAt`. The transport must not commit at or after this time,
    /// judged on its own clock at the moment of encryption (G2).
    pub fn not_after(&self) -> OffsetDateTime {
        self.not_after
    }
    /// By what its end is told to the owner; kept with it until then.
    pub fn note(&self) -> crate::owner::ReplyNote {
        self.note
    }
    pub fn witness(&self) -> Witness<'a> {
        Witness(self.parcel)
    }
    /// The hand-over (see the type's description). Returns the reply `task` as the exact
    /// bytes that were digested for approval (RFC 8785 canonical JSON); the transport
    /// encrypts these bytes and does not re-serialise them.
    pub fn take(self) -> String {
        self.committing.store(true, Ordering::SeqCst);
        let taken = self.parcel.lock().unwrap_or_else(|e| e.into_inner()).take();
        // The item and the approval record are dropped here; only the bytes go on.
        taken.map(|(held, _record)| held.frozen).unwrap_or_default()
    }
}

/// A uniform refusal on its way into encryption. [`Refusal::take`] is its hand-over:
/// once the request ID was taken, the refusal is not offered again.
pub struct Refusal<'a> {
    pairing_id: &'a str,
    request_id: &'a str,
    not_after: OffsetDateTime,
    kind: Answer,
    taken: &'a AtomicBool,
    committing: Option<&'a AtomicBool>,
}

/// Which content-free answer is owed for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The uniform refusal (D1).
    Refusal,
    /// `unsupported`: the request's version or extension is not supported.
    Unsupported,
}

impl<'a> Refusal<'a> {
    pub fn new(
        pairing_id: &'a str,
        request_id: &'a str,
        not_after: OffsetDateTime,
        taken: &'a AtomicBool,
    ) -> Self {
        Self {
            pairing_id,
            request_id,
            not_after,
            kind: Answer::Refusal,
            taken,
            committing: None,
        }
    }
    /// Which answer this is.
    pub fn kind(&self) -> Answer {
        self.kind
    }
    pub fn pairing_id(&self) -> &str {
        self.pairing_id
    }
    pub fn not_after(&self) -> OffsetDateTime {
        self.not_after
    }
    /// For the transport's own checks before the hand-over. Not for building the
    /// refusal: that is [`Refusal::take`].
    pub fn request_id(&self) -> &str {
        self.request_id
    }
    /// The hand-over: the ID of the request to refuse.
    pub fn take(self) -> &'a str {
        self.taken.store(true, Ordering::SeqCst);
        if let Some(committing) = self.committing {
            committing.store(true, Ordering::SeqCst);
        }
        self.request_id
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
        refusal: Refusal<'_>,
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
    #[error(
        "with this text the reply would be longer than 4000 characters in all; nothing was changed"
    )]
    TooLong,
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
    /// The question the reply answers, as admitted from the peer: untrusted data, shown
    /// to the owner with the reply (A1), and nowhere else. Its `Debug` withholds it.
    pub question: crate::inbox::AskedQuestion,
    pub statements: Vec<String>,
    pub provenance: Vec<Value>,
    /// The exact `task` that would be sent.
    pub snapshot: Value,
}

/// One held reply as a listing shows it: identifiers and times, no reply or fact text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldSummary {
    pub key: ItemKey,
    pub request_type: String,
    pub project: String,
    pub revision: u64,
    pub expires_at: OffsetDateTime,
    /// When the desk took the reply (the loop's time at [`Desk::place`]).
    pub received_at: OffsetDateTime,
    /// The owner has decided on the current revision and the hand-over is pending.
    pub decided: bool,
}

/// What became of a reply at the gate (8.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    /// G8: the snapshot was handed to the transport.
    Sent,
    /// G3, G3a, G4, G5: destroyed; the uniform refusal is owed and is handed to the
    /// transport at once or, if the transport cannot take it now, when it next can.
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
    /// When the desk took it: the loop's time at [`Desk::place`]. Recorded then, never
    /// derived later.
    placed_at: OffsetDateTime,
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
    /// Deadline of the refusal that is in the middle of a hand-over, if any.
    refusal_in_hand: Option<OffsetDateTime>,
    /// A refusal was taken and what became of it is not known, since this was last asked.
    refusals_uncertain: bool,
    /// The count behind [`MAX_OWED`], shared with a transport's staging.
    owed_count: std::sync::Arc<OwedCount>,
    /// Set from the moment a transport takes a reply's or an answer's bytes until
    /// that hand-over ends (see [`Desk::committing`]).
    committing: std::sync::Arc<AtomicBool>,
    /// Uniform refusals that are owed and not yet handed over. No reply or fact text.
    refusals: Vec<Owed>,
    /// What became of replies, in the order it happened, until someone asks.
    finished: Vec<(ItemKey, Released)>,
    /// The reply whose hand-over was tried last. The next pass over the desk starts
    /// after it, so that one hand-over that does not finish cannot keep the others
    /// waiting behind it for ever.
    last_tried: Option<ItemKey>,
    /// Counts passes; refusals and replies take turns in going first.
    passes: u64,
    /// Counts recorded outcomes, for whoever reports them.
    outcomes: tokio::sync::watch::Sender<u64>,
    /// When the owner said yes to a held reply, and which yes of that minute it was.
    yeses: BTreeMap<ItemKey, (OffsetDateTime, u32)>,
    /// Replies among `finished` that were sent without asking the owner, under a binding of
    /// their facts; bounded with `finished`.
    unasked: std::collections::BTreeSet<ItemKey>,
    /// Replies among `finished` that were committed by the owner's yes; bounded with `finished`.
    by_a_yes: std::collections::BTreeSet<ItemKey>,
}

/// A uniform refusal that is owed for a request.
struct Owed {
    key: ItemKey,
    not_after: OffsetDateTime,
    kind: Answer,
}

/// Not ready the first time it is polled (and asks to be polled again at once), ready
/// the second time: a point at which whoever drives a pass over the desk can look at
/// other work, and drop the pass, between two items.
#[derive(Default)]
pub(crate) struct GiveWay(bool);

impl Future for GiveWay {
    type Output = ();
    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if std::mem::replace(&mut self.0, true) {
            std::task::Poll::Ready(())
        } else {
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    }
}

/// The most content-free answers that may be owed at one time, counting those owed on
/// the desk, the one being handed over and those a transport has staged but not yet
/// passed to the desk ([`OwedCount`]). A request refused while the bound is reached
/// gets no answer.
pub const MAX_OWED: usize = 64;

/// The one count behind [`MAX_OWED`], shared by the desk and a transport's staging.
#[derive(Debug, Default)]
pub struct OwedCount {
    desk: std::sync::atomic::AtomicUsize,
    staged: std::sync::atomic::AtomicUsize,
}

impl OwedCount {
    /// Everything owed now, wherever it waits.
    pub fn total(&self) -> usize {
        self.desk.load(Ordering::SeqCst) + self.staged.load(Ordering::SeqCst)
    }
    /// Owed on the desk, including the one being handed over.
    pub fn on_desk(&self) -> usize {
        self.desk.load(Ordering::SeqCst)
    }
    /// Staged by the transport.
    pub fn staged(&self) -> usize {
        self.staged.load(Ordering::SeqCst)
    }
    pub(crate) fn set_staged(&self, n: usize) {
        self.staged.store(n, Ordering::SeqCst);
    }
}

/// The most outcomes kept for [`Desk::take_finished`].
const FINISHED_KEPT: usize = 256;

impl Default for Desk {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
            records: BTreeMap::new(),
            last_revision: 0,
            deadline: tokio::sync::watch::Sender::new(None),
            in_hand: None,
            refusal_in_hand: None,
            refusals_uncertain: false,
            owed_count: std::sync::Arc::default(),
            committing: std::sync::Arc::default(),
            refusals: Vec::new(),
            finished: Vec::new(),
            last_tried: None,
            passes: 0,
            outcomes: tokio::sync::watch::Sender::new(0),
            yeses: BTreeMap::new(),
            unasked: std::collections::BTreeSet::new(),
            by_a_yes: std::collections::BTreeSet::new(),
        }
    }
}

/// A reply taken off the desk for the length of one hand-over. Until the transport
/// takes the bytes, the reply and its decision are in the parcel, and go back on the
/// desk unchanged if the attempt ends or is dropped. Once the bytes were taken, the
/// parcel is empty: there is nothing left to put back.
struct Handover<'d> {
    desk: &'d mut Desk,
    key: ItemKey,
    parcel: Parcel,
    /// The outcome was recorded by the gate. Otherwise, if the bytes were taken, the
    /// attempt was dropped after the hand-over and the outcome is uncertain.
    reported: bool,
}

impl Drop for Handover<'_> {
    fn drop(&mut self) {
        self.desk.committing.store(false, Ordering::SeqCst);
        self.desk.in_hand = None;
        let left = self.parcel.lock().unwrap_or_else(|e| e.into_inner()).take();
        match left {
            Some((held, record)) => {
                self.desk.held.insert(self.key.clone(), held);
                if let Some(record) = record {
                    self.desk.records.insert(self.key.clone(), record);
                }
            }
            None if !self.reported => self.desk.finish(&self.key, Released::Uncertain),
            None => {}
        }
        self.desk.announce();
    }
}

/// An owed refusal taken off the list for one attempt; it goes back if the attempt
/// ends or is dropped before the transport took it.
struct RefusalInHand<'d> {
    desk: &'d mut Desk,
    owed: Option<Owed>,
    taken: AtomicBool,
    /// What became of it is known. Otherwise, if it was taken, the attempt was dropped after
    /// the hand-over, and its outcome is uncertain.
    known: bool,
}

impl Drop for RefusalInHand<'_> {
    fn drop(&mut self) {
        self.desk.committing.store(false, Ordering::SeqCst);
        self.desk.refusal_in_hand = None;
        if self.taken.load(Ordering::SeqCst) && !self.known {
            self.desk.refusals_uncertain = true;
            self.desk.outcomes.send_modify(|n| *n += 1);
        }
        if !self.taken.load(Ordering::SeqCst) {
            if let Some(owed) = self.owed.take() {
                // To the back: the next attempt starts with another one.
                self.desk.refusals.push(owed);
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
    /// Sent without asking the owner, under a binding of the facts it carries
    /// ([`crate::unasked::Binding`]).
    SendUnasked,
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
    } else if all_reviewed && bound_without_asking(item, &rule) {
        Verdict::SendUnasked
    } else {
        Verdict::Hold
    }
}

/// Answering without asking: true only if `rule` carries a binding that checks out, and
/// every fact this reply carries is bound in it with an identical digest, recomputed here
/// from the reply exactly as it would be sent (each statement with its provenance entry).
/// A reply with no fact, or in any other shape, is not covered.
fn bound_without_asking(item: &ReleaseItem, rule: &crate::inbox::Rule) -> bool {
    let Some(binding) = crate::unasked::Binding::of_rule(rule) else {
        return false;
    };
    let Some([artifact]) = item
        .snapshot
        .get("artifacts")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
    else {
        return false;
    };
    let parts = artifact["parts"].as_array();
    let provenance = artifact["metadata"][REPLY_EXT]["provenance"].as_array();
    let (Some(parts), Some(provenance)) = (parts, provenance) else {
        return false;
    };
    if item.outcome != Outcome::Answer
        || parts.len() != item.uses.len()
        || provenance.len() != item.uses.len()
    {
        return false;
    }
    let sent: Vec<(&str, Option<String>)> = item
        .uses
        .iter()
        .zip(parts.iter().zip(provenance))
        .map(|(used, (part, entry))| {
            let digest = part["text"]
                .as_str()
                .and_then(|text| crate::unasked::fact_sha256(&used.fact_id, text, entry));
            (used.fact_id.as_str(), digest)
        })
        .collect();
    binding.covers(&item.pairing_id, &item.request_type, &item.project, &sent)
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
        let key = self.place(item, world, alerts)?;
        self.release(&key, world, outbox).await
    }

    /// Puts a composed reply on the desk without handing anything over, and raises the
    /// generic alert if it has to wait for the owner. Local: no transport is involved.
    /// The reply goes through the gate at the next [`Desk::release`] or
    /// [`Desk::reevaluate`].
    pub fn place<R: Rules, F: FactScopes>(
        &mut self,
        item: ReleaseItem,
        world: &World<'_, R, F>,
        alerts: &mut dyn AlertSurface,
    ) -> Result<ItemKey, ReleaseError> {
        let key = ItemKey::of(&item);
        if self.held.contains_key(&key) {
            return Err(ReleaseError::AlreadyHeld);
        }
        let frozen = freeze(&item.snapshot)?;
        // At most MAX_QUESTIONS_KEPT held replies keep their question (A1); each question
        // is bounded in parts and text, so this bounds what is kept. Past it, this reply
        // keeps none of its question, and so cannot be approved. Only the held entries
        // are counted, not their text.
        let mut item = item;
        if item.question.is_kept() {
            let kept = self
                .held
                .values()
                .filter(|h| h.item.question.is_kept())
                .count();
            if kept >= crate::inbox::MAX_QUESTIONS_KEPT {
                item.question = crate::inbox::AskedQuestion::NotKept;
            }
        }
        let revision = self.next_revision();
        let held = Held {
            placed_at: world.time,
            item,
            revision,
            frozen,
        };
        if matches!(verdict(&held, None, world), Verdict::Hold) {
            alerts.notify(alert().to_string().as_bytes());
        }
        self.held.insert(key.clone(), held);
        self.announce();
        Ok(key)
    }

    /// A uniform refusal is owed for a request that was refused before anything was
    /// composed. It is handed over at the next [`Desk::reevaluate`]. Returns `false`,
    /// and owes nothing, if [`MAX_OWED`] answers are already owed.
    pub fn refuse(
        &mut self,
        pairing_id: &str,
        request_id: &str,
        not_after: OffsetDateTime,
    ) -> bool {
        self.owe(
            ItemKey::new(pairing_id, request_id),
            not_after,
            Answer::Refusal,
        )
    }

    /// An `unsupported` answer is owed for a request. Handed over like a refusal.
    /// Returns `false`, and owes nothing, if [`MAX_OWED`] answers are already owed.
    pub fn unsupported(
        &mut self,
        pairing_id: &str,
        request_id: &str,
        not_after: OffsetDateTime,
    ) -> bool {
        self.owe(
            ItemKey::new(pairing_id, request_id),
            not_after,
            Answer::Unsupported,
        )
    }

    fn owe(&mut self, key: ItemKey, not_after: OffsetDateTime, kind: Answer) -> bool {
        if self.owed_count.total() >= MAX_OWED {
            return false;
        }
        self.refusals.push(Owed {
            key,
            not_after,
            kind,
        });
        self.announce();
        true
    }

    /// What became of replies since this was last asked: sent, refused, discarded or
    /// uncertain, in the order it happened. Nothing is lost when a hand-over is dropped
    /// half-way: its outcome is recorded all the same.
    pub fn take_finished(&mut self) -> Vec<(ItemKey, Released)> {
        self.take_finished_marked()
            .into_iter()
            .map(|(key, released, _)| (key, released))
            .collect()
    }

    /// [`Desk::take_finished`], each with whether the reply went out without asking the
    /// owner, under a binding of its facts ([`crate::unasked`]).
    pub fn take_finished_marked(&mut self) -> Vec<(ItemKey, Released, bool)> {
        let unasked = std::mem::take(&mut self.unasked);
        self.by_a_yes.clear();
        std::mem::take(&mut self.finished)
            .into_iter()
            .map(|(key, released)| {
                let marked = released == Released::Sent && unasked.contains(&key);
                (key, released, marked)
            })
            .collect()
    }

    /// Changes whenever an outcome is recorded, also in the middle of a pass over the
    /// desk, so that it can be reported without waiting for the pass to end.
    pub fn outcomes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.outcomes.subscribe()
    }

    /// Whether the outcome of a refusal became uncertain since this was last asked: it was
    /// taken, and is not offered again. Not which, nor how many.
    pub fn take_refusals_uncertain(&mut self) -> bool {
        std::mem::take(&mut self.refusals_uncertain)
    }

    /// The outcome recorded for this reply and not yet taken, if any.
    pub fn finished(&self, key: &ItemKey) -> Option<Released> {
        self.finished
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, released)| *released)
    }

    fn finish(&mut self, key: &ItemKey, released: Released) {
        if self.finished.len() >= FINISHED_KEPT {
            let (dropped, _) = self.finished.remove(0);
            self.unasked.remove(&dropped);
            self.by_a_yes.remove(&dropped);
        }
        self.unasked.remove(key);
        self.by_a_yes.remove(key);
        self.yeses.remove(key);
        self.finished.push((key.clone(), released));
        self.outcomes.send_modify(|n| *n += 1);
    }

    /// Hands over the refusals that are owed, oldest first. One whose deadline has
    /// passed or whose pairing is gone is dropped (G1, G2). Stops at the first that the
    /// transport cannot take now; that one stays owed.
    async fn send_refusals<O: Outbox>(&mut self, now: OffsetDateTime, outbox: &mut O) {
        for _ in 0..self.refusals.len() {
            if self.refusals.is_empty() {
                return;
            }
            let owed = self.refusals.remove(0);
            if now >= owed.not_after || !outbox.pairing_active(&owed.key.pairing_id) {
                self.announce();
                continue;
            }
            self.refusal_in_hand = Some(owed.not_after);
            self.announce();
            let committing = self.committing.clone();
            let mut in_hand = RefusalInHand {
                desk: self,
                owed: Some(owed),
                taken: AtomicBool::new(false),
                known: false,
            };
            let committed = {
                let Some(owed) = in_hand.owed.as_ref() else {
                    return;
                };
                let refusal = Refusal {
                    pairing_id: &owed.key.pairing_id,
                    request_id: &owed.key.request_id,
                    not_after: owed.not_after,
                    kind: owed.kind,
                    taken: &in_hand.taken,
                    committing: Some(&committing),
                };
                outbox.commit_refusal(refusal).await
            };
            let taken = in_hand.taken.load(Ordering::SeqCst);
            if matches!(committed, Err(NotCommitted::Unavailable(_))) && !taken {
                // Still owed: it goes to the back of the list when `in_hand` is dropped.
                continue;
            }
            // Handed over, or never to be: expired or the pairing is gone.
            in_hand.known = !taken || committed == Ok(Handoff::Committed);
            in_hand.taken.store(true, Ordering::SeqCst);
            drop(in_hand);
            GiveWay::default().await;
        }
    }

    pub fn held(&self) -> impl Iterator<Item = &ItemKey> {
        self.held.keys()
    }

    /// The earliest deadline among held replies, kept current: the receiver is told of
    /// every change, so a timer armed on an older value can be armed again.
    pub fn deadlines(&self) -> tokio::sync::watch::Receiver<Option<OffsetDateTime>> {
        self.deadline.subscribe()
    }

    /// True from the moment a transport has taken a reply's or an answer's bytes until
    /// that hand-over has ended. What remains of a hand-over then is the transport's
    /// own local work (encryption, its store); a caller that can choose should let it
    /// finish rather than drop it, since a reply dropped then is lost as uncertain.
    pub fn committing(&self) -> std::sync::Arc<AtomicBool> {
        self.committing.clone()
    }

    /// Shares the count behind [`MAX_OWED`] with a transport's staging, so that both
    /// draw on the one bound.
    pub fn share_owed_count(&mut self, count: std::sync::Arc<OwedCount>) {
        self.owed_count = count;
        self.announce();
    }

    fn announce(&self) {
        let on_desk = self.refusals.len() + usize::from(self.refusal_in_hand.is_some());
        self.owed_count.desk.store(on_desk, Ordering::SeqCst);
        let next = self
            .held
            .values()
            .map(|h| h.item.expires_at)
            .chain(self.in_hand)
            .chain(self.refusals.iter().map(|owed| owed.not_after))
            .chain(self.refusal_in_hand)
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
            self.finish(key, Released::Discarded);
        }
        self.refusals.retain(|owed| !gone(&owed.key.pairing_id));
        self.announce();
        lost
    }

    /// The content-free answers that are owed, with their deadlines, including the one
    /// whose hand-over is under way. Identifiers and times only.
    pub fn owed(&self) -> Vec<(ItemKey, Answer, OffsetDateTime)> {
        self.refusals
            .iter()
            .map(|owed| (owed.key.clone(), owed.kind, owed.not_after))
            .collect()
    }

    /// True while a refusal or `unsupported` answer is being handed over.
    pub fn answer_in_hand(&self) -> bool {
        self.refusal_in_hand.is_some()
    }

    /// True if the reply is on the desk and no decision of the owner is recorded for
    /// its current revision.
    pub fn waits_for_owner(&self, key: &ItemKey) -> bool {
        self.held.contains_key(key) && !self.records.contains_key(key)
    }

    /// What is held, without any of its text: for a listing.
    pub fn summaries(&self) -> Vec<HeldSummary> {
        self.held
            .iter()
            .map(|(key, held)| HeldSummary {
                key: key.clone(),
                request_type: held.item.request_type.clone(),
                project: held.item.project.clone(),
                revision: held.revision,
                expires_at: held.item.expires_at,
                received_at: held.placed_at,
                decided: self.records.contains_key(key),
            })
            .collect()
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
            self.finish(key, Released::Discarded);
        }
        self.refusals.retain(|owed| now < owed.not_after);
        self.announce();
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
            question: held.item.question.clone(),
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

    pub(crate) fn decide(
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
        let parts = &held.item.snapshot["artifacts"][0]["parts"];
        if parts.get(index).is_none() {
            return Err(ReleaseError::NotHeld);
        }
        // The answer stays within protocol 5.1 with the new text, counted before anything
        // is changed: a refused edit leaves the revision, the text and any decision as
        // they were.
        let limit = crate::envelope::MAX_TEXT_CHARS;
        let mut chars = crate::envelope::chars_up_to(text, limit);
        for (n, other) in parts.as_array().into_iter().flatten().enumerate() {
            if n != index {
                chars += crate::envelope::chars_up_to(other["text"].as_str().unwrap_or(""), limit);
            }
        }
        if chars > limit {
            return Err(ReleaseError::TooLong);
        }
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
    /// item; nothing that passed the gate is copied out or returned. At the moment the
    /// transport takes that text, the item and its record are destroyed: from then on
    /// the desk has nothing of the reply, also while the transport is still at work.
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
            self.finish(key, Released::Discarded);
            return Ok(Released::Discarded);
        }
        let not_after = held.item.expires_at;
        let judged = verdict(held, self.records.get(key), world);
        let unasked = matches!(judged, Verdict::SendUnasked);
        match judged {
            Verdict::Hold => return Ok(Released::Held),
            Verdict::Discard => {
                self.forget(key);
                self.finish(key, Released::Discarded);
                return Ok(Released::Discarded);
            }
            Verdict::Refuse => {
                // The reply is destroyed now. The refusal is owed from here on and is
                // handed over at once if the transport can take it, otherwise later.
                self.forget(key);
                self.finish(key, Released::Refused);
                self.owe(key.clone(), not_after, Answer::Refusal);
                self.send_refusals(world.time, outbox).await;
                return Ok(Released::Refused);
            }
            Verdict::Send | Verdict::SendUnasked => {}
        }
        // The reply leaves the desk for the hand-over. It comes back only if the
        // transport never took its bytes.
        let Some(held) = self.held.remove(key) else {
            return Err(ReleaseError::NotHeld);
        };
        let record = self.records.remove(key);
        let by_a_yes = record.is_some() && !unasked;
        // By the owner's yes as the console named it (kept if the reply comes back). Without
        // an approval, as by a plain `auto` rule, nobody was asked.
        let note = match (&record, self.yeses.get(key)) {
            (Some(_), Some(&(at, nth))) if !unasked => crate::owner::ReplyNote::new(at, nth, false),
            (Some(_), None) if !unasked => crate::owner::ReplyNote::new(world.time, 1, false),
            _ => crate::owner::ReplyNote::new(world.time, 1, true),
        };
        self.in_hand = Some(not_after);
        let committing = self.committing.clone();
        let mut handover = Handover {
            desk: self,
            key: key.clone(),
            parcel: Mutex::new(Some((held, record))),
            reported: false,
        };
        let committed = {
            let reply = Approved {
                pairing_id: &key.pairing_id,
                request_id: &key.request_id,
                not_after,
                note,
                parcel: &handover.parcel,
                committing: &committing,
            };
            outbox.commit_reply(reply).await
        };
        let taken = handover
            .parcel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_none();
        let released = match committed {
            Ok(Handoff::Committed) => Released::Sent,
            Ok(Handoff::Uncertain(_)) => Released::Uncertain,
            // The transport took the bytes and then reported a failure. Whether anything
            // was encrypted is not known here, and the reply no longer exists.
            Err(_) if taken => Released::Uncertain,
            // The deadline passed, or the binding failed, before anything was taken.
            Err(NotCommitted::Expired | NotCommitted::PairingGone) => Released::Discarded,
            // Nothing was taken; the reply goes back on the desk and can be tried again.
            Err(NotCommitted::Unavailable(why)) => return Err(ReleaseError::Unavailable(why)),
        };
        // Whatever the transport left in the parcel is destroyed with the outcome.
        handover
            .parcel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        handover.reported = true;
        handover.desk.finish(key, released);
        if released == Released::Sent {
            if unasked {
                handover.desk.unasked.insert(key.clone());
            } else if by_a_yes {
                handover.desk.by_a_yes.insert(key.clone());
            }
        }
        Ok(released)
    }

    /// Notes by what the owner's yes to a held reply is called.
    pub(crate) fn note_yes(&mut self, key: &ItemKey, at: OffsetDateTime, nth: u32) {
        if self.held.contains_key(key) {
            self.yeses.insert(key.clone(), (at, nth));
        }
    }

    /// The replies here that the owner said yes to, in the order of the yeses.
    pub(crate) fn approved(&self) -> Vec<ItemKey> {
        let yes = |key: &ItemKey| {
            let record = self.records.get(key);
            record.filter(|r| r.decision == OwnerDecision::Approved)
        };
        let mut all: Vec<_> = self
            .held
            .keys()
            .filter_map(|key| Some((yes(key)?.decided_at, key.clone())))
            .collect();
        all.sort();
        all.into_iter().map(|(_, key)| key).collect()
    }

    /// A reply that the owner said yes to is given up before any of it was taken: it and the
    /// decision are destroyed, so that nothing here can send it later.
    pub(crate) fn give_up(&mut self, key: &ItemKey) {
        self.forget(key);
    }

    /// The replies committed by a yes whose outcome nobody has taken yet ([`Desk::take_finished`]),
    /// in that order.
    pub(crate) fn just_committed(&self) -> Vec<ItemKey> {
        self.finished
            .iter()
            .filter(|(key, end)| *end == Released::Sent && self.by_a_yes.contains(key))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Whether [`Desk::release`] would hand over this reply now, by the owner's yes to this very
    /// revision: nothing is refused, dropped or sent without asking by it.
    pub(crate) fn goes_by_a_yes<R: Rules, F: FactScopes>(
        &self,
        key: &ItemKey,
        world: &World<'_, R, F>,
    ) -> bool {
        let record = self.records.get(key);
        let held = self.held.get(key);
        record.is_some_and(|r| r.decision == OwnerDecision::Approved)
            && held.is_some_and(|h| matches!(verdict(h, record, world), Verdict::Send))
    }

    /// G12: puts every held reply through the gate again, each on its own: a failure for
    /// one does not stop the others from being sent, refused or discarded. Replies that
    /// are still waiting for the owner stay held.
    pub async fn reevaluate<R: Rules, F: FactScopes, O: Outbox>(
        &mut self,
        world: &World<'_, R, F>,
        outbox: &mut O,
    ) -> Vec<(ItemKey, Result<Released, ReleaseError>)> {
        self.passes += 1;
        let refusals_first = self.passes % 2 == 1;
        if refusals_first {
            self.send_refusals(world.time, outbox).await;
        }
        // In key order, beginning after the reply that was tried last.
        let mut keys: Vec<ItemKey> = self.held.keys().cloned().collect();
        if let Some(last) = &self.last_tried {
            let after = keys.iter().position(|k| k > last).unwrap_or(0);
            keys.rotate_left(after);
        }
        let mut results = Vec::new();
        for key in keys {
            self.last_tried = Some(key.clone());
            let released = self.release(&key, world, outbox).await;
            results.push((key, released));
            // A point at which the caller may stop the pass between two hand-overs:
            // whatever it has to do (a revocation the owner typed, say) comes before
            // the next reply is taken.
            GiveWay::default().await;
        }
        if !refusals_first {
            self.send_refusals(world.time, outbox).await;
        }
        results
    }

    fn forget(&mut self, key: &ItemKey) {
        self.held.remove(key);
        self.records.remove(key);
        self.yeses.remove(key);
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
                without_asking: None,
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
            placed_at: OffsetDateTime::UNIX_EPOCH,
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
                question: crate::inbox::AskedQuestion::admit(["When is the seed order due?"]),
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

    struct NoAlerts;
    impl AlertSurface for NoAlerts {
        fn notify(&mut self, _: &[u8]) {}
    }

    /// At most MAX_QUESTIONS_KEPT held replies keep their question, whatever its size:
    /// an empty question, sixteen empty parts or a one-character one counts as much as a
    /// full one. Past it, a newly held reply keeps none of its question (and so cannot be
    /// approved). Expiry and revocation give the place back.
    #[test]
    fn at_most_so_many_held_replies_keep_their_question() {
        use crate::inbox::{
            AskedQuestion, MAX_QUESTIONS_KEPT, MAX_QUESTION_PARTS, MAX_QUESTION_SHOWN,
        };
        let world = World {
            time: OffsetDateTime::UNIX_EPOCH,
            rules: &OneRule(Decision::NeedsApproval),
            facts: &OneFact,
        };
        let full = "q".repeat(MAX_QUESTION_SHOWN);
        let empties = vec![""; MAX_QUESTION_PARTS];
        let mut tiny = vec![""; MAX_QUESTION_PARTS - 1];
        tiny.push("x");
        let shapes = [
            AskedQuestion::admit([full.as_str()]),
            AskedQuestion::admit(empties),
            AskedQuestion::admit(tiny),
            AskedQuestion::admit([""]),
            AskedQuestion::admit(Vec::<&str>::new()),
        ];
        assert!(shapes.iter().all(AskedQuestion::is_kept));
        let item = |n: usize, pairing: &str, days: i64, question: AskedQuestion| {
            let mut item = unfrozen().item;
            item.pairing_id = pairing.into();
            item.request_id = format!("req-{n}");
            item.expires_at = OffsetDateTime::UNIX_EPOCH + time::Duration::days(days);
            item.question = question;
            item
        };
        let kept = |desk: &Desk, n: usize, pairing: &str| {
            desk.review(&ItemKey::new(pairing, &format!("req-{n}")))
                .unwrap()
                .question
        };
        let mut desk = Desk::default();
        // The first item expires early, the second's pairing is revoked; the rest stay.
        for n in 0..MAX_QUESTIONS_KEPT {
            let (pairing, days) = match n {
                0 => ("pairing-0001", 1),
                1 => ("pairing-0002", 30_000),
                _ => ("pairing-0001", 30_000),
            };
            let question = shapes[n % shapes.len()].clone();
            desk.place(
                item(n, pairing, days, question.clone()),
                &world,
                &mut NoAlerts,
            )
            .unwrap();
            assert_eq!(kept(&desk, n, pairing), question, "item {n}");
        }
        // Full: the next one keeps nothing, whatever its shape, the smallest included.
        let mut n = MAX_QUESTIONS_KEPT;
        for question in &shapes {
            desk.place(
                item(n, "pairing-0001", 30_000, question.clone()),
                &world,
                &mut NoAlerts,
            )
            .unwrap();
            assert_eq!(
                kept(&desk, n, "pairing-0001"),
                AskedQuestion::NotKept,
                "{question:?}"
            );
            n += 1;
        }
        // A reply whose question was already not kept takes no place.
        desk.place(
            item(n, "pairing-0001", 30_000, AskedQuestion::TooLong),
            &world,
            &mut NoAlerts,
        )
        .unwrap();
        assert_eq!(kept(&desk, n, "pairing-0001"), AskedQuestion::TooLong);
        n += 1;

        // Expiry gives its place back: one more is kept, then none again.
        desk.expire(OffsetDateTime::UNIX_EPOCH + time::Duration::days(2));
        let empty = shapes[1].clone();
        desk.place(
            item(n, "pairing-0001", 30_000, empty.clone()),
            &world,
            &mut NoAlerts,
        )
        .unwrap();
        assert_eq!(kept(&desk, n, "pairing-0001"), empty);
        n += 1;
        desk.place(
            item(n, "pairing-0001", 30_000, empty.clone()),
            &world,
            &mut NoAlerts,
        )
        .unwrap();
        assert_eq!(kept(&desk, n, "pairing-0001"), AskedQuestion::NotKept);
        n += 1;
        // Revocation gives its place back.
        desk.discard(|pairing| pairing == "pairing-0002");
        desk.place(
            item(n, "pairing-0001", 30_000, shapes[0].clone()),
            &world,
            &mut NoAlerts,
        )
        .unwrap();
        assert_eq!(kept(&desk, n, "pairing-0001"), shapes[0]);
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
