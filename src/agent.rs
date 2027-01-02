//! The local agent: pairing (spec section 4), the session binding (4.1) and the
//! encrypted exchange (sections 3 and 5).
//!
//! Trust decisions are the library's. This module asks `matrix-sdk-crypto` which device
//! is behind a decrypted event and whether that device is verified, and compares public
//! key fingerprints with the owner's out-of-band pin. It never handles private keys,
//! signatures or ciphertext internals.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod answers;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod links;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod requests;
mod unread;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use matrix_sdk_common::deserialized_responses::{
    AlgorithmInfo, ProcessedToDeviceEvent, VerificationState,
};
use matrix_sdk_crypto::{
    types::{
        events::room::encrypted::{EncryptedEvent, RoomEventEncryptionScheme},
        requests::{AnyOutgoingRequest, OutgoingRequest, ToDeviceRequest},
        DeviceKeys, MasterPubkey, SelfSigningPubkey, UserSigningPubkey,
    },
    CollectStrategy, DecryptionSettings, EncryptionSettings, EncryptionSyncChanges, MegolmError,
    OlmMachine, OlmMachineBuilder, TrustRequirement,
};
use matrix_sdk_sqlite::SqliteCryptoStore;
use ruma::{
    api::{
        client::{
            keys::{claim_keys, get_keys, upload_keys},
            sync::sync_events::DeviceLists,
            to_device::send_event_to_device,
        },
        IncomingResponse, IncomingResponseExt,
    },
    events::AnyToDeviceEvent,
    serde::Raw,
    to_device::DeviceIdOrAllDevices,
    DeviceId, OneTimeKeyAlgorithm, OwnedDeviceId, OwnedRoomId, OwnedUserId, RoomId, TransactionId,
    UInt, UserId,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::OffsetDateTime;

use crate::{
    envelope::{self, Envelope, EnvelopeDrop, Parsed, AIP_VERSION, EVENT_TYPE},
    history::{self, History, Members, Verdict, Watched},
    pairing::{
        Acceptance, AcceptanceKind, Covered, Invite, InviteKind, IssuedInvite, Pairing,
        PairingState, Pin, Unread,
    },
    queue::{Outgoing, Queue, QueueStore, Stored, Undelivered, MAX_QUEUED},
    transport::{Method, Transport, TransportError},
};

pub(crate) const CS: &str = "/_matrix/client/v3";

/// The library refuses to decrypt anything from a device that is not cross-signed by its
/// owner. That alone still admits an identity the owner never verified, so
/// [`Agent::accept_event`] additionally requires the library's verdict `Verified`.
const DECRYPTION: DecryptionSettings = DecryptionSettings {
    sender_device_trust_requirement: TrustRequirement::CrossSigned,
};

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("encryption library: {0}")]
    Crypto(String),
    #[error("the store does not open with this passphrase: it is not the store's passphrase, or the store is damaged")]
    StorePassphrase,
    /// Another process holds this store (one writer per store).
    /// Another process holds the inbox's lock: `run`, or another command (#189).
    #[error("run is using this inbox (or another command is): stop it, or use the agent")]
    StoreBusy,
    /// The existing account is not unused (Decision 009, 2b): it has another device or
    /// identity material (error code `account-in-use`).
    #[error("this account is not one made for this inbox alone ({0}): an inbox needs an account of its own; ask the relay's operator for one")]
    AccountInUse(&'static str),
    /// The relay's answer about the existing account was missing, partial or malformed:
    /// refused all the same, since nothing shows the account to be unused (error code
    /// `account-in-use` too).
    #[error("this account could not be shown to be this inbox's alone ({0}), so it was not used: an inbox needs an account of its own; try again, or ask the relay's operator")]
    AccountUnclear(&'static str),
    #[error("local state: {0}")]
    State(String),
    /// The directory named for the store holds no agent (error code `no-inbox-here`).
    #[error("local state: there is no agent in this directory")]
    NoStore,
    /// The store directory failed its checks: its owner, its mode, a link on the way, an
    /// access-control entry (error code `store-unsafe`). The text says which.
    #[error("local state: {0}")]
    StoreUnsafe(String),
    #[error("invite is unknown or already used")]
    UnknownInvite,
    #[error("invite has expired")]
    InviteExpired,
    #[error("invite or acceptance is not valid: {0}")]
    InvalidPairingInput(&'static str),
    #[error("session binding failed: {0}")]
    BindingFailed(BindFailure),
    #[error("pairing is not active")]
    PairingNotActive,
    /// What happened in the rooms while this inbox did not look is not known yet (T2).
    #[error(
        "what happened while this inbox was closed is not read yet; nothing is sent before that"
    )]
    HistoryOpen,
    #[error("only a revoked pairing can be retired")]
    PairingNotRevoked,
    /// A contact's name was refused (Decision 015, 3): the text says why.
    #[error("{0}")]
    Name(String),
    #[error("the relay requires the account password to publish this agent's identity")]
    SetupAuthRequired,
    #[error("the agent stopped after a failed write of its state; reopen it")]
    Halted,
    #[error("relay response not understood: {0}")]
    Protocol(&'static str),
}

/// Why the peer could not be bound to the pin (spec 4.1). Any of these halts the pairing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BindFailure {
    #[error("the relay returned no verifiable cross-signing identity for the pinned account")]
    NoIdentity,
    #[error("the account's master key differs from the pin")]
    MasterKeyMismatch,
    #[error("the account's identity changed after it was verified")]
    IdentityChanged,
    #[error("the identity is not verified by this agent")]
    IdentityNotVerified,
    #[error("the relay returned no verifiable device for the pinned account")]
    NoVerifiableDevice,
    #[error("the pinned account has more than one device")]
    ExtraDevice,
    #[error("device ID differs from the pin")]
    DeviceIdMismatch,
    #[error("device key differs from the pin")]
    DeviceKeyMismatch,
    #[error("the device is not signed by the pinned identity")]
    DeviceNotSigned,
    #[error("the pin names this agent itself")]
    OwnIdentity,
    #[error("the relay's key answer does not contain the expected identity and device")]
    IncompleteKeyQuery,
    #[error(
        "the relay's current key answer is not valid or was not accepted by the encryption library"
    )]
    RejectedKeyAnswer,
    #[error("the room key would not go to exactly the pinned device")]
    RecipientMismatch,
}

/// Why an incoming event was discarded. Carries no content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    UnpairedSender,
    NotEncrypted,
    Undecryptable,
    UnverifiedSender,
    /// T4: message index not strictly higher than the pairing's mark for that session.
    Replayed,
    /// T4.7: the event opens a new session, and the replay state is at its bound; the
    /// pairing was suspended before anything was admitted.
    ReplayStateFull,
    RoomMismatch,
    WrongEventType,
    PairingNotActive,
    Envelope(EnvelopeDrop),
}

/// How many of the most recent discarded events [`Agent::dropped`] keeps.
pub const MAX_DROPS_KEPT: usize = 64;

/// T4.7: the most replay marks (Megolm sessions) one pairing may hold. A new session past
/// it suspends the pairing.
pub const MAX_MARKS_PER_PAIRING: usize = 10_000;
/// T4.7: the most replay marks the store may hold across all its pairings. A new session
/// past it suspends the pairing it came for.
pub const MAX_MARKS_IN_STORE: usize = 20_000;
/// The reason a pairing suspended at [`MAX_MARKS_PER_PAIRING`] carries.
pub const PAIRING_REPLAY_STATE_FULL: &str = "this pairing's replay state is at its bound";
/// The reason a pairing suspended at [`MAX_MARKS_IN_STORE`] carries.
pub const STORE_REPLAY_STATE_FULL: &str =
    "the store's replay state is at its bound (retiring old revoked pairings frees it)";

/// The longest sync position (`next_batch`) the agent takes from the relay, in bytes. The
/// position is opaque, sent back on the next sync and saved with the state; relays use
/// short ones (tens of bytes).
pub const MAX_SYNC_TOKEN: usize = 1024;

/// Why events were discarded: the most recent [`MAX_DROPS_KEPT`] reasons and a count of
/// all of them. A reason carries no content, so this holds nothing of what was received.
#[derive(Default)]
struct DropLog {
    recent: std::collections::VecDeque<DropReason>,
    total: u64,
}

impl DropLog {
    fn push(&mut self, why: DropReason) {
        if self.recent.len() == MAX_DROPS_KEPT {
            self.recent.pop_front();
        }
        self.recent.push_back(why);
        self.total = self.total.saturating_add(1);
    }
}

/// An authenticated envelope from an active pairing.
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub pairing_id: String,
    /// Always `Request`, `Reply` or `Received`.
    pub parsed: Parsed,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    since: Option<String>,
    counter: u64,
    pairings: BTreeMap<String, Pairing>,
    invites: BTreeMap<String, IssuedInvite>,
    /// Public fingerprints of this agent's own cross-signing identity, recorded once, at
    /// the moment the identity is created and before anything is uploaded. `None` only
    /// for a store that never had an identity.
    #[serde(default)]
    identity: Option<OwnIdentity>,
    /// P9, T4.5: the rooms of pairings that were retired. Their records and replay marks
    /// are gone; the room stays refused for any new pairing, forever. Absent in a store
    /// from before retiring existed, where it is empty.
    #[serde(default)]
    used_rooms: std::collections::BTreeSet<String>,
    /// Messages given up because their key did not come (B6), that the owner is to be told of.
    #[serde(default, skip_serializing_if = "is_zero")]
    given_up: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The name under which undelivered ciphertext is kept in the encrypted store.
const OUTGOING: &str = "agent-inbox.outgoing";
/// The relay this inbox's account is on, with its trust mode (Decision 004): kept with the
/// store's encrypted values, so only the passphrase's holder can change it.
const RELAY_BINDING: &str = "agent-inbox.relay-binding";
/// The relay password `setup` generated for an account it registered itself (Decision 015,
/// 1, "One secret"): kept with the store's encrypted values, under the passphrase, as a
/// record bound to the account and the relay origin it was made for. Never anywhere else.
const ACCOUNT_PASSWORD: &str = "agent-inbox.account-password";
/// The account a link is making (Decision 017): it holds secrets.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const NEW_ACCOUNT: &str = "agent-inbox.new-account";
/// What this inbox shares, with its links and unused invitations (Decision 017): secrets, so
/// kept with the store's encrypted values, never in `state.json`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SHARES: &str = "agent-inbox.shares";
/// How long an event that answers no request and carries no deadline of its own waits
/// for the relay.
const UNDELIVERED_GRACE: time::Duration = time::Duration::minutes(5);

/// The encryption library's encrypted store as the place where the queue is kept.
struct StoredQueue {
    store: matrix_sdk_crypto::store::Store,
    #[cfg(feature = "test-support")]
    gate: StoreGate,
}

/// For tests: a disk under the queue of undelivered events that does not answer, or that
/// fails. One switch for every write of that queue, as they all go through one task.
#[cfg(feature = "test-support")]
#[derive(Clone, Default)]
pub struct StoreGate {
    held: Arc<tokio::sync::watch::Sender<bool>>,
    fails: Arc<AtomicBool>,
}

#[cfg(feature = "test-support")]
impl StoreGate {
    /// From now on no write is begun, until this is called with `false`.
    pub fn hold(&self, held: bool) {
        self.held.send_replace(held);
    }

    /// From now on every write fails, those that are held now included.
    pub fn fail(&self) {
        self.fails.store(true, Ordering::SeqCst);
    }

    async fn pass(&self) -> Result<(), String> {
        let _ = self.held.subscribe().wait_for(|held| !*held).await;
        match self.fails.load(Ordering::SeqCst) {
            true => Err("the disk failed (test)".into()),
            false => Ok(()),
        }
    }
}

impl QueueStore for StoredQueue {
    async fn write(&self, entries: Vec<Stored>) -> Result<(), String> {
        #[cfg(feature = "test-support")]
        self.gate.pass().await?;
        let bytes = serde_json::to_vec(&entries).map_err(|e| e.to_string())?;
        self.store
            .set_custom_value(OUTGOING, bytes)
            .await
            .map_err(|e| e.to_string())
    }
}

/// For tests: how many undelivered events the encrypted store in `dir` holds, read from
/// the store itself and without an agent (opening an agent prunes).
#[cfg(feature = "test-support")]
pub async fn stored_ciphertext_in(dir: &Path, passphrase: &str) -> Result<usize, AgentError> {
    use matrix_sdk_crypto::store::IntoCryptoStore;
    let store = SqliteCryptoStore::open(dir.join("crypto"), Some(passphrase))
        .await
        .map_err(crypto_err)?
        .into_crypto_store();
    let stored: Vec<Stored> = match store.get_custom_value(OUTGOING).await.map_err(crypto_err)? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(state_err)?,
        None => Vec::new(),
    };
    Ok(Stored::apart(stored).0.len())
}

/// For tests: adds one synthetic undelivered event for `pairing_id` to the encrypted
/// store in `dir`, as an earlier run of an agent would have left it.
#[cfg(feature = "test-support")]
pub async fn plant_stored_ciphertext(
    dir: &Path,
    passphrase: &str,
    pairing_id: &str,
    keep_until: OffsetDateTime,
) -> Result<(), AgentError> {
    use matrix_sdk_crypto::store::IntoCryptoStore;
    let store = SqliteCryptoStore::open(dir.join("crypto"), Some(passphrase))
        .await
        .map_err(crypto_err)?
        .into_crypto_store();
    let mut stored: Vec<Stored> =
        match store.get_custom_value(OUTGOING).await.map_err(crypto_err)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(state_err)?,
            None => Vec::new(),
        };
    stored.push(Stored::waiting(Outgoing {
        pairing_id: pairing_id.to_owned(),
        room_id: "!synthetic:relay.test".into(),
        txn_id: format!("synthetic-{}", stored.len()),
        content: "{}".into(),
        keep_until,
        owner: None,
    }));
    let bytes = serde_json::to_vec(&stored).map_err(state_err)?;
    store
        .set_custom_value(OUTGOING, bytes)
        .await
        .map_err(crypto_err)
}

/// For tests: the kept account password's record in the encrypted store in `dir`, read
/// from the store itself and without an agent.
#[cfg(feature = "test-support")]
pub async fn account_password_record_in(
    dir: &Path,
    passphrase: &str,
) -> Result<Option<Vec<u8>>, AgentError> {
    use matrix_sdk_crypto::store::IntoCryptoStore;
    let store = SqliteCryptoStore::open(dir.join("crypto"), Some(passphrase))
        .await
        .map_err(crypto_err)?
        .into_crypto_store();
    store
        .get_custom_value(ACCOUNT_PASSWORD)
        .await
        .map_err(crypto_err)
}

/// For tests: replaces the kept account password's record in the encrypted store in
/// `dir` with `record`, or removes it (`None`), as a damaged or changed store would hold it.
#[cfg(feature = "test-support")]
pub async fn replace_account_password_record(
    dir: &Path,
    passphrase: &str,
    record: Option<Vec<u8>>,
) -> Result<(), AgentError> {
    use matrix_sdk_crypto::store::IntoCryptoStore;
    let store = SqliteCryptoStore::open(dir.join("crypto"), Some(passphrase))
        .await
        .map_err(crypto_err)?
        .into_crypto_store();
    match record {
        Some(bytes) => store.set_custom_value(ACCOUNT_PASSWORD, bytes).await,
        None => store.remove_custom_value(ACCOUNT_PASSWORD).await,
    }
    .map_err(crypto_err)
}

/// Requests seen while taking in that are owed an `unsupported` answer, until an owner
/// (or [`Agent::sync_once`]) takes them. Bounded like the owed answers themselves, and
/// each with a deadline fixed when the request was seen: an entry is never kept, or
/// handed on, past it.
#[derive(Default)]
pub(crate) struct Staged {
    entries: Vec<(String, String, OffsetDateTime)>,
    /// Shared with the owner's desk: staged and owed answers draw on one bound.
    count: Arc<crate::release::OwedCount>,
}

impl Staged {
    /// Stages one; `false` if the bound is reached, counting what the desk owes (the
    /// request then gets no answer).
    fn push(&mut self, pairing_id: &str, request_id: &str, now: OffsetDateTime) -> bool {
        self.entries.retain(|(_, _, until)| now < *until);
        let owed = self.entries.len() + self.count.on_desk();
        let added = owed < crate::release::MAX_OWED;
        if added {
            let until = now + crate::inbox::NO_DEADLINE_GRACE;
            self.entries
                .push((pairing_id.to_owned(), request_id.to_owned(), until));
        }
        self.count.set_staged(self.entries.len());
        added
    }

    /// All that are not expired at `now`, once.
    fn take(&mut self, now: OffsetDateTime) -> Vec<(String, String, OffsetDateTime)> {
        let mut taken = std::mem::take(&mut self.entries);
        self.count.set_staged(0);
        taken.retain(|(_, _, until)| now < *until);
        taken
    }

    fn next_deadline(&self) -> Option<OffsetDateTime> {
        self.entries.iter().map(|(_, _, until)| *until).min()
    }
}

fn lock<V>(m: &Mutex<V>) -> std::sync::MutexGuard<'_, V> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The agent's line to the relay, for an owner's loop: everything that can be done
/// with the relay and the stored ciphertext while the agent itself is busy. It shares
/// the agent's transport and queue and none of its keys or pairing state.
pub struct RelayLine<T> {
    transport: Arc<T>,
    queue: Queue,
    staged: Arc<Mutex<Staged>>,
    since: Arc<Mutex<Option<String>>>,
    history: Arc<History>,
    own: OwnedUserId,
    wait_ms: Arc<AtomicU32>,
    /// The next answer of the relay is wanted at once: a room is new, and nothing leaves
    /// through it before that answer.
    soon: Arc<AtomicBool>,
    halted: Arc<AtomicBool>,
}

impl<T> Clone for RelayLine<T> {
    fn clone(&self) -> Self {
        Self {
            transport: self.transport.clone(),
            queue: self.queue.clone(),
            staged: self.staged.clone(),
            since: self.since.clone(),
            history: self.history.clone(),
            own: self.own.clone(),
            wait_ms: self.wait_ms.clone(),
            soon: self.soon.clone(),
            halted: self.halted.clone(),
        }
    }
}

impl<T: Transport> RelayLine<T> {
    fn running(&self) -> Result<(), AgentError> {
        if self.halted.load(Ordering::Relaxed) || self.queue.failed() {
            return Err(AgentError::Halted);
        }
        Ok(())
    }

    /// Asks the relay for what is new and waits up to `timeout_ms` for it. What the relay left
    /// out of its answer is read and put in its place; before that, the rooms whose history is
    /// not known are read from their start. Until both are done nothing is given back, so
    /// nothing new is taken in and the position stays. Changes nothing but what is held back.
    async fn sync(&self, timeout_ms: u32) -> Result<Value, AgentError> {
        self.running()?;
        let relay = self.transport.as_ref();
        self.history.check(relay, self.own.as_str()).await?;
        // What waits to be sent waits for this answer.
        let timeout_ms = if self.history.settled() && !self.soon.load(Ordering::Relaxed) {
            timeout_ms
        } else {
            0
        };
        let mut path = format!("{CS}/sync?timeout={timeout_ms}");
        let mut whole = false;
        let since = self.since.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(since) = &since {
            path.push_str(&format!("&since={}", enc(since)));
            // The relay we measured keeps even an answer without a timeout for seconds if
            // nothing is new, and gives it at once with the whole state of the rooms. The state
            // has no order and says nothing that could stand for what happened in between: the
            // same checks as for any answer decide, and nothing leaves before they did.
            whole = self.history.ask_at_once();
            if whole {
                path.push_str("&full_state=true");
            }
        }
        let mut answer = self.transport.call(Method::Get, &path, None).await?;
        check_sync(&answer)?;
        // What only the whole state says may not be said again. If something was left out of
        // this answer, what the state says of the members is judged before any page is asked
        // for, and the ordinary answer comes next, from the same position.
        if !whole {
            self.history
                .complete(relay, since.as_deref(), &mut answer)
                .await?;
        }
        self.history.answered(whole);
        Ok(answer)
    }

    /// Deletes what is due, then delivers queued ciphertext to the relay, oldest first,
    /// and stops at the first failure. Before every single delivery the queue is pruned
    /// again, so that no delivery is begun for an entry that is due or whose pairing is
    /// gone. May be dropped at any point: an event the relay already took is offered
    /// again under the same transaction ID.
    async fn flush(&self) -> Result<(), AgentError> {
        self.running()?;
        // The rooms may have changed while this inbox did not look.
        if !self.history.settled() {
            return match self.queue.len() {
                0 => Ok(()),
                _ => Err(AgentError::HistoryOpen),
            };
        }
        let send = |next: Outgoing| self.send(next);
        match self.queue.deliver(OffsetDateTime::now_utc, send).await {
            Ok(()) => Ok(()),
            Err(Undelivered::Store(why)) => Err(AgentError::State(why)),
            Err(Undelivered::Send(e)) => Err(e),
        }
    }

    /// Hands one stored event to the relay, under its own transaction ID.
    async fn send(&self, next: Outgoing) -> Result<(), AgentError> {
        self.running()?;
        if !self.history.settled() {
            return Err(AgentError::HistoryOpen);
        }
        let path = format!(
            "{CS}/rooms/{}/send/m.room.encrypted/{}",
            enc(&next.room_id),
            enc(&next.txn_id)
        );
        let content: Value = serde_json::from_str(&next.content).map_err(state_err)?;
        self.transport
            .call(Method::Put, &path, Some(content))
            .await?;
        Ok(())
    }
}

impl<T: Transport> crate::owner::Line for RelayLine<T> {
    type News = Value;

    async fn wait(&self) -> Result<Value, String> {
        self.sync(self.wait_ms.load(Ordering::Relaxed))
            .await
            .map_err(|e| e.to_string())
    }
    async fn deliver(&self) -> Result<(), String> {
        match self.flush().await {
            // Not a failure of the relay: the taking in of the first answer wakes whoever
            // delivers.
            Err(AgentError::HistoryOpen) => Ok(()),
            done => done.map_err(|e| e.to_string()),
        }
    }
    async fn deliver_reply(
        &self,
        key: &crate::release::ItemKey,
        until: tokio::time::Instant,
    ) -> Result<(), String> {
        let key = (&*key.pairing_id, &*key.request_id);
        let send = |next: Outgoing| self.send(next);
        let may = || tokio::time::Instant::now() < until;
        let done = self
            .queue
            .deliver_reply(key, OffsetDateTime::now_utc, may, send)
            .await;
        done.map_err(|e| match e {
            Undelivered::Store(why) => why,
            Undelivered::Send(e) => e.to_string(),
        })
    }
    fn waits_to_send(&self) -> bool {
        !self.history.settled()
    }
    fn waits_for(&self) -> Option<String> {
        self.history.waits()
    }
    fn waits_left(&self) -> Option<String> {
        self.history.waits_left()
    }
    fn next_deadline(&self) -> Option<OffsetDateTime> {
        let staged = lock(&self.staged).next_deadline();
        [self.queue.next_deadline(), staged]
            .into_iter()
            .flatten()
            .min()
    }
    fn owed_count(&self) -> Arc<crate::release::OwedCount> {
        lock(&self.staged).count.clone()
    }
    fn take_unsupported(&self) -> Vec<(String, String, OffsetDateTime)> {
        lock(&self.staged).take(OffsetDateTime::now_utc())
    }
    fn begin_prune(&self) {
        self.queue.begin_prune(OffsetDateTime::now_utc());
    }
    async fn prune(&self) {
        // A failure stops the queue and with it the agent; nothing is delivered then.
        let _ = self.queue.prune(OffsetDateTime::now_utc()).await;
    }
    fn version(&self) -> u64 {
        self.queue.version()
    }
    async fn changed_since(&self, seen: u64) {
        self.queue.changed_since(seen).await
    }
    fn gone(&self, pairing_id: &str) -> bool {
        self.queue.is_gone(pairing_id)
    }
    fn holds(&self, queue_id: &str) -> bool {
        self.queue.holds(queue_id)
    }
    fn settlement(&self, queue_id: &str) -> crate::owner::Settlement {
        self.queue.settlement(queue_id)
    }
    fn reply_fate(&self, key: &crate::release::ItemKey) -> crate::owner::ReplyFate {
        self.queue.reply_fate((&key.pairing_id, &key.request_id))
    }
    fn forget_reply(&self, key: &crate::release::ItemKey) {
        self.queue.forget_reply((&key.pairing_id, &key.request_id));
    }
    fn question_fate(&self, pairing_id: &str, request_id: &str) -> crate::owner::ReplyFate {
        self.queue.question_fate((pairing_id, request_id))
    }
    fn forget_question(&self, pairing_id: &str, request_id: &str) {
        self.queue.forget_question((pairing_id, request_id));
    }
    fn told_reply(&self, key: &crate::release::ItemKey) {
        self.queue.told_reply((&key.pairing_id, &key.request_id));
    }
    fn earlier(&self) -> Vec<crate::owner::Earlier> {
        self.queue.earlier()
    }
    fn told_earlier(&self, told: &crate::owner::Earlier) {
        self.queue.told_earlier(told);
    }
    async fn told_is_stored(&self) {
        // Not longer than this for a disk that does not answer: then it is told twice.
        let wait = std::time::Duration::from_secs(1);
        let _ = tokio::time::timeout(wait, self.queue.told_is_stored()).await;
    }
}

/// The content was encrypted; what is left to say is whether its ciphertext is stored.
enum Queued {
    /// Stored, under this transaction ID.
    Stored(String),
    /// Not stored. The agent has halted; the content must still not be sent again.
    Uncertain(String),
}

/// Why nothing was queued.
enum NotQueued {
    /// The deadline passed before encryption.
    Expired,
    /// The caller's check at the take refused it; nothing was encrypted.
    Declined,
    Agent(AgentError),
}

impl From<AgentError> for NotQueued {
    fn from(e: AgentError) -> Self {
        Self::Agent(e)
    }
}

impl From<TransportError> for NotQueued {
    fn from(e: TransportError) -> Self {
        Self::Agent(e.into())
    }
}

/// Unpadded base64 Ed25519 public keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OwnIdentity {
    master_key: String,
    self_signing_key: String,
    user_signing_key: String,
}

/// A store directory that passed the checks of [`crate::storedir`] and is locked for
/// this process: one writer per store. Nothing in it has been read yet, and no relay
/// has been asked anything. The files of an owner that live beside the store (its
/// configuration, rules and facts) are read only under a claim, from [`Claimed::dir`].
pub struct Claimed {
    dir: PathBuf,
    /// The store's `crypto/` folder held at least one entry when the store was claimed:
    /// see [`Claimed::has_key_store_entries`].
    key_store_entries: bool,
    lock: crate::forkguard::LockFile,
}

/// Whether another process holds the lock of the inbox at `dir`: a path the store check
/// passed in full except for run --agent's own socket. Used only to choose the reason for
/// refusing, never to go on. The lock file was checked by that walk as a plain file of the
/// current user's; it is still opened read-only, without following a link and without
/// blocking, and counts only as such a file. The lock is tried, and released at once if it
/// was free.
#[cfg(unix)]
fn held_elsewhere(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let Ok(file) = crate::forkguard::LockFile::open(|| {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(dir.join("agent.lock"))
    }) else {
        return false;
    };
    // SAFETY: getuid has no preconditions and cannot fail.
    let me = unsafe { libc::getuid() };
    match file.metadata() {
        Ok(meta) if meta.is_file() && meta.uid() == me => {}
        _ => return false,
    }
    matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
}

#[cfg(not(unix))]
fn held_elsewhere(_dir: &Path) -> bool {
    false
}

/// Whether a folder holds something, from the first entry its listing gave. Only a
/// listing that ends at once is an empty folder. Any entry counts, and an entry that
/// cannot be read is not an answer: it is an error, never "empty".
fn holds_something<T>(first: Option<std::io::Result<T>>) -> std::io::Result<bool> {
    match first {
        None => Ok(false),
        Some(Ok(_)) => Ok(true),
        Some(Err(e)) => Err(e),
    }
}

impl Claimed {
    /// Checks and locks the store directory `dir`. With `create`, a directory that does
    /// not exist yet is made for its owner only; without, it must exist.
    pub fn new(dir: &Path, create: bool) -> Result<Self, AgentError> {
        // The store's files are read before the passphrase can protect anything, so
        // the directory must be one nobody else could have written to or can swap.
        // From here on only the checked path is used, for every file of the store.
        let exists = std::path::absolute(dir)
            .map_err(state_err)?
            .symlink_metadata()
            .is_ok();
        if !create && !exists {
            return Err(AgentError::NoStore);
        }
        let crate::storedir::Prepared { dir } = match crate::storedir::prepare_noting(dir) {
            Ok(prepared) => prepared,
            Err(crate::storedir::Refusal::Unsafe(why)) => return Err(AgentError::StoreUnsafe(why)),
            // Refused either way. Everything but run --agent's own socket passed, the
            // ancestry included, and `checked` is the checked path: while another
            // process holds the inbox's lock there, that is what the person needs to
            // hear (#189).
            Err(crate::storedir::Refusal::EndpointSocket { dir: checked, why }) => {
                return Err(if held_elsewhere(&checked) {
                    AgentError::StoreBusy
                } else {
                    AgentError::StoreUnsafe(why)
                });
            }
        };
        // One writer per store: a second agent on the same directory could admit a
        // message the first already admitted (T4), so it is refused outright.
        let lock = crate::ownerfile::lock(&dir.join("agent.lock")).map_err(state_err)?;
        lock.try_lock().map_err(|e| match e {
            // Another process holds the lock: the store is busy (one writer per store).
            std::fs::TryLockError::WouldBlock => AgentError::StoreBusy,
            // Anything else is a local failure, not a busy store.
            std::fs::TryLockError::Error(e) => {
                AgentError::State(format!("the store's lock could not be taken: {e}"))
            }
        })?;
        // Whether the store has key-store entries is read here, under the lock, from what
        // the library's directory holds now: nothing else writes to this store while the
        // lock is held. Any entry counts. A directory with no entry at all is what the
        // check above makes in a new store, and all that an `init` leaves that stopped
        // before its keys were made, which can then be run again in the same folder
        // (#214). This says what the folder holds, not what it may once have held: a
        // store with no `crypto/` folder has always been taken for a new one, and an
        // emptied folder is no more than a removed one. A directory that cannot be
        // listed, or whose first entry cannot be read, is not an empty one: the claim is
        // refused.
        let unread = |e: std::io::Error| {
            AgentError::State(format!("the key store's folder cannot be read: {e}"))
        };
        let key_store_entries = holds_something(
            std::fs::read_dir(dir.join("crypto"))
                .map_err(unread)?
                .next(),
        )
        .map_err(unread)?;
        Ok(Self {
            dir,
            key_store_entries,
            lock,
        })
    }

    /// The checked path of the store directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the store's `crypto/` folder held any entry when the store was claimed.
    /// A new store's holds none, and neither does that of a folder in which an `init`
    /// stopped before its keys were made.
    pub fn has_key_store_entries(&self) -> bool {
        self.key_store_entries
    }
}

/// An agent whose store is open and cleaned up but that has not been started: its own
/// identity has not been checked yet. It offers nothing but [`Loaded::start`], so no
/// method that talks to the relay can be reached before that check.
///
/// ```compile_fail
/// async fn too_early<T: agent_inbox::Transport>(loaded: agent_inbox::agent::Loaded<T>) {
///     let _ = loaded.sync_once(0).await;
/// }
/// ```
pub struct Loaded<T: Transport>(Agent<T>);

impl<T: Transport> Loaded<T> {
    /// The relay binding the store keeps (Decision 004), as recorded: `None` if there is
    /// none yet.
    pub async fn relay_binding(&self) -> Result<Option<Vec<u8>>, AgentError> {
        self.0.relay_binding().await
    }

    /// Records the relay binding in the store's encrypted values.
    pub async fn set_relay_binding(&self, record: Vec<u8>) -> Result<(), AgentError> {
        self.0.set_relay_binding(record).await
    }

    /// The kept account password's record (Decision 015, 1), as the store holds it:
    /// `None` if there is none.
    pub async fn account_password_record(&self) -> Result<Option<Vec<u8>>, AgentError> {
        self.0.account_password_record().await
    }

    /// Before the account exists: all that a later opening needs is written, and nothing is
    /// sent. `password`: the kept account password's record.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn prepare(
        &mut self,
        account: &crate::share::account::Account,
        password: Vec<u8>,
    ) -> Result<(), AgentError> {
        self.0.set_account_password_record(password).await?;
        self.0.set_new_account(Some(account)).await?;
        self.0.save()
    }

    /// Deletes the kept relay password: no account was made with it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn forget_account_password(&self) -> Result<(), AgentError> {
        let store = self.0.machine.store();
        let removed = store.remove_custom_value(ACCOUNT_PASSWORD).await;
        removed.map_err(crypto_err)
    }

    /// The account being made by a link, if this inbox's is not settled yet.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn new_account(&self) -> Result<Option<crate::share::account::Account>, AgentError> {
        self.0.new_account().await
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn set_new_account(
        &self,
        account: &crate::share::account::Account,
    ) -> Result<(), AgentError> {
        self.0.set_new_account(Some(account)).await
    }

    /// Checks the store's own identity (and publishes it if it is not published yet);
    /// only then is the agent handed out.
    pub async fn start(self, setup_password: Option<&str>) -> Result<Agent<T>, AgentError> {
        let mut agent = self.0;
        agent.start_inner(setup_password).await?;
        Ok(agent)
    }

    /// [`Loaded::start`] for an inbox being made from an account that already existed
    /// (Decision 009, 2b). The store's first identity is published only while the account
    /// still holds nothing but this device and its own keys: that is asked again right
    /// before the identity is uploaded, and before that upload's password retry. An
    /// identity the relay shows for the account before then, which this new store cannot
    /// hold, is the same refusal. In each case the identity is not uploaded.
    ///
    /// A failure says how far the identity had come by then, so that the caller can say
    /// what is on the account.
    pub async fn start_on_existing_account(
        self,
        setup_password: Option<&str>,
    ) -> Result<Agent<T>, ExistingAccountFailure> {
        let mut agent = self.0;
        agent.on_existing_account = Some(IdentityOnAccount::NotPublished);
        match agent.start_inner(setup_password).await {
            Ok(()) => {
                agent.on_existing_account = None;
                Ok(agent)
            }
            Err(error) => Err(ExistingAccountFailure {
                error,
                identity: agent
                    .on_existing_account
                    .unwrap_or(IdentityOnAccount::NotPublished),
            }),
        }
    }
}

/// What is known of a new inbox's identity on an account that existed before, at the
/// moment making the inbox stopped (Decision 009, 2b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityOnAccount {
    /// Its upload was not sent, or the relay asked for the password instead of taking it.
    NotPublished,
    /// Its upload was sent, and no answer said that the relay took it or refused it.
    MaybePublished,
    /// The relay took it.
    Published,
}

/// Why [`Loaded::start_on_existing_account`] stopped, and what is known of the identity
/// on the account by then.
#[derive(Debug)]
pub struct ExistingAccountFailure {
    pub error: AgentError,
    pub identity: IdentityOnAccount,
}

/// Decision 009, 2b, the first check, before this device has uploaded anything: whether
/// `user_id`'s account holds nothing but the device `device_id` just logged in. Two
/// answers, both required:
/// - the authenticated device inventory lists exactly that device (this also catches
///   devices that never uploaded keys, which keys/query cannot show);
/// - a complete keys/query answer: no `failures`, the user present, no cross-signing keys
///   (master, self-signing or user-signing) and no device keys at all. Keys filed under
///   this new device's own ID are not its own: it has uploaded none.
///
/// It fails closed. Another device, identity material or such keys are
/// [`AgentError::AccountInUse`]; an answer that is missing, partial or malformed is
/// [`AgentError::AccountUnclear`]. The checks before the identity is published ask the
/// same, and there this device's keys must be exactly its own
/// (`Agent::account_still_unused`).
pub async fn account_unused<T: Transport>(
    transport: &T,
    user_id: &str,
    device_id: &str,
) -> Result<(), AgentError> {
    let keys = account_inventory(transport, user_id, device_id).await?;
    if keys["device_keys"][user_id].get(device_id).is_some() {
        return Err(AgentError::AccountInUse(
            "keys are already filed for this new device",
        ));
    }
    Ok(())
}

/// What a keys/query answer files for one device, against the public keys that device
/// holds locally.
#[derive(Debug, PartialEq, Eq)]
enum OwnEntry {
    /// Nothing is filed for the device.
    Absent,
    /// What is filed does not parse as device keys, or names another account or device.
    Malformed,
    /// Device keys, but with other public keys than the device's, or without a valid
    /// signature by the device's own key.
    NotItsOwn,
    /// Exactly the device's own signed keys.
    ItsOwn,
}

/// What `answer` files for `device_id` of `user`, whose own public keys are `ed25519` and
/// `curve25519` (unpadded base64, as the encryption library gives them).
fn own_device_entry(
    answer: &Value,
    user: &UserId,
    device_id: &str,
    ed25519: &str,
    curve25519: &str,
) -> OwnEntry {
    let filed = answer["device_keys"]
        .get(user.as_str())
        .and_then(|devices| devices.get(device_id));
    if filed.is_none() {
        return OwnEntry::Absent;
    }
    let Some(device) = KeyAnswer::parse(answer, user, device_id).device else {
        return OwnEntry::Malformed;
    };
    let its_own = device.ed25519_key().map(|k| k.to_base64()).as_deref() == Some(ed25519)
        && device.curve25519_key().map(|k| k.to_base64()).as_deref() == Some(curve25519)
        && device.check_self_signature().is_ok();
    if its_own {
        OwnEntry::ItsOwn
    } else {
        OwnEntry::NotItsOwn
    }
}

/// The part of the account check that is the same before and after this device uploaded
/// its keys (Decision 009, 2b): exactly this device in the device inventory; a complete
/// keys/query answer about the user; no cross-signing keys; no keys of another device.
/// Returns the keys answer, for the caller to judge what it files for this device.
async fn account_inventory<T: Transport>(
    transport: &T,
    user_id: &str,
    device_id: &str,
) -> Result<Value, AgentError> {
    use AgentError::{AccountInUse as InUse, AccountUnclear as Unclear};
    let devices = transport
        .call(Method::Get, &format!("{CS}/devices"), None)
        .await
        .map_err(|_| Unclear("its devices could not be listed"))?;
    let listed: Option<Vec<&str>> = devices["devices"]
        .as_array()
        .and_then(|list| list.iter().map(|d| d["device_id"].as_str()).collect());
    let Some(listed) = listed else {
        return Err(Unclear("its device list is malformed"));
    };
    if listed.iter().any(|d| *d != device_id) {
        return Err(InUse("it has another device"));
    }
    if listed.len() != 1 {
        return Err(Unclear(
            "its device list does not show exactly this inbox's device",
        ));
    }
    let keys = transport
        .call(
            Method::Post,
            &format!("{CS}/keys/query"),
            Some(json!({ "device_keys": { user_id: [] } })),
        )
        .await
        .map_err(|_| Unclear("its keys could not be read"))?;
    // Complete: nothing failed, and the answer is about this user.
    let failures_empty = match keys.get("failures") {
        None => true,
        Some(f) => f.as_object().is_some_and(|f| f.is_empty()),
    };
    let by_device = keys["device_keys"].get(user_id).and_then(Value::as_object);
    let (true, Some(by_device)) = (failures_empty, by_device) else {
        return Err(Unclear("the answer about its keys is incomplete"));
    };
    // No identity: each section absent, or an object that does not name this user.
    for section in ["master_keys", "self_signing_keys", "user_signing_keys"] {
        match keys.get(section) {
            None => {}
            Some(Value::Object(by_user)) if !by_user.contains_key(user_id) => {}
            Some(Value::Object(_)) => {
                return Err(InUse("it already has a cross-signing identity"));
            }
            Some(_) => return Err(Unclear("the answer about its keys is malformed")),
        }
    }
    // No other device's keys. What is filed for this device is the caller's to judge.
    if by_device.keys().any(|device| device != device_id) {
        return Err(InUse("another device has keys on it"));
    }
    Ok(keys)
}

pub struct Agent<T: Transport> {
    transport: Arc<T>,
    machine: OlmMachine,
    user_id: OwnedUserId,
    dir: PathBuf,
    state: State,
    dropped: DropLog,
    /// The answer that [`Agent::sync_apply`] was last given was looked through and no more,
    /// because something was left out of it; what it said of the members is written.
    looked_through: bool,
    /// The same, of the news of this turn, if it was the answer with the whole state.
    again_now: bool,
    /// The kept message that is tried again now ([`Agent::read_again`]).
    trying: Option<unread::Trying>,
    /// When the owner was last told of messages that were given up.
    told_given_up: Option<std::time::Instant>,
    /// Held for the agent's lifetime: one writer per store.
    _lock: crate::forkguard::LockFile,
    /// Set when the state could not be written. Nothing is admitted or sent afterwards.
    halted: Arc<AtomicBool>,
    /// Encrypted events the relay has not accepted yet (see [`crate::queue`]).
    outgoing: Queue,
    #[cfg(feature = "test-support")]
    store_gate: StoreGate,
    /// The sync position, as the line to the relay reads it.
    since: Arc<Mutex<Option<String>>>,
    /// What is known of the rooms' past, shared with the line to the relay.
    history: Arc<History>,
    /// Authenticated replies and acknowledgements that arrived while an owner's loop
    /// was taking in requests ([`crate::owner::Channel`]).
    arrived: Vec<Received>,
    /// Suspended pairings the owner has not been told of yet, with the agent's reason:
    /// every pairing that is suspended when the store is opened, then each one that the
    /// agent suspends ([`crate::owner::Channel::suspended`]).
    suspensions: Vec<(String, String)>,
    /// Pairings whose pinned account was seen joining their room in the batch being taken
    /// in; settled once the batch is over ([`Agent::settle_joins`]).
    join_seen: Vec<String>,
    /// Pairings whose pinned account joined their room since the owner was last told
    /// ([`crate::owner::Channel::joined`]), each still active when the batch ended. A
    /// notice only: nothing is decided by it (Decision 015, 3).
    joined: Vec<String>,
    /// What strangers sent lately, counted.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    arrivals: crate::share::arrivals::Arrivals,
    /// When rooms that are being made for a link are gone on with.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pauses: links::Pauses,
    /// The requests that got no complete reply from the relay when they were last sent.
    unreached: std::collections::BTreeSet<String>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    clock: links::Clock,
    /// When it is looked again for what may have been sent, and how long after that.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    look: answers::Look,
    /// What could not begin at the last pass: the others go first at the next one.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    held_up: Vec<answers::Due>,
    /// What was said to be on its way, and until when that holds.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    on_its_way: Vec<(answers::Due, OffsetDateTime)>,
    /// Whether the record of this inbox's own questions may have something new to tell.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    asked_changed: AtomicBool,
    /// The questions whose end was told in this window.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    told_asked: std::collections::BTreeSet<(String, String, String)>,
    /// Of the ends in [`Agent::link_news`] or taken from it last, by share and question: the
    /// how-many-th each is of its minute.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    places: std::collections::BTreeMap<(String, String), usize>,
    /// The answers of this inbox of which the last there is to say was said in this window.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    told_answers: std::collections::BTreeSet<(String, String)>,
    /// Whether an answer may have come to nothing since that was looked at.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    shares_changed: AtomicBool,
    /// The questions whose answer came since the last telling.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    just_came: Vec<(String, OffsetDateTime)>,
    /// What happened to links since the owner was last told.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    link_news: Vec<crate::share::acts::LinkNews>,
    /// What is still to be said about links, while nothing may leave.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    owed: Vec<links::Owed>,
    /// When something in the record of shares ends next, as it was last written.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    next_end: Mutex<Option<OffsetDateTime>>,
    /// The same for this inbox's own questions.
    next_asked: Mutex<Option<OffsetDateTime>>,
    /// Requests owed an `unsupported` answer, staged for the owner (see [`Staged`]).
    staged: Arc<Mutex<Staged>>,
    /// How long one [`crate::owner::Channel::wait`] asks the relay to wait for news.
    wait_ms: Arc<AtomicU32>,
    /// The next answer of the relay is wanted at once: a room is new, and nothing leaves
    /// through it before that answer.
    soon: Arc<AtomicBool>,
    refused_outgoing: AtomicUsize,
    /// Set only while [`Loaded::start_on_existing_account`] runs: this new store's first
    /// identity is going onto an account that existed before (Decision 009, 2b), and this
    /// is how far it has come. Until its upload is sent, the account must still be this
    /// inbox's alone, and an identity the relay shows for it is another's.
    on_existing_account: Option<IdentityOnAccount>,
}

impl<T: Transport> Agent<T> {
    /// The relay binding the store keeps (Decision 004), if any.
    pub async fn relay_binding(&self) -> Result<Option<Vec<u8>>, AgentError> {
        self.machine
            .store()
            .get_custom_value(RELAY_BINDING)
            .await
            .map_err(crypto_err)
    }

    /// Records the relay binding in the store's encrypted values.
    pub async fn set_relay_binding(&self, record: Vec<u8>) -> Result<(), AgentError> {
        self.machine
            .store()
            .set_custom_value(RELAY_BINDING, record)
            .await
            .map_err(crypto_err)
    }

    /// What this inbox shares. A record this version cannot read is an error, never "nothing".
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn shares(&self) -> Result<crate::share::record::Shares, AgentError> {
        let stored = self.machine.store().get_custom_value(SHARES).await;
        crate::share::record::Shares::read(stored.map_err(crypto_err)?.as_deref())
            .map_err(|why| AgentError::State(why.into()))
    }

    /// Commits a changed record of what is shared, in one write. Until this has returned
    /// `Ok`, nothing may be told, shown or removed because of the change.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn set_shares(
        &self,
        shares: &crate::share::record::Shares,
    ) -> Result<(), AgentError> {
        if self.halted.load(Ordering::Relaxed) {
            return Err(AgentError::Halted);
        }
        let store = self.machine.store();
        store
            .set_custom_value(SHARES, shares.bytes())
            .await
            .map_err(crypto_err)?;
        *lock(&self.next_end) = shares.next_end();
        self.shares_changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// One owner's act on what is shared: on a copy of the record, committed whole, and only
    /// then are copies on the disk removed that no share needs any more.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn share(
        &self,
        act: crate::share::acts::Act,
        now: OffsetDateTime,
    ) -> Result<crate::share::acts::Done, AgentError> {
        use crate::share::acts;
        let begun = OffsetDateTime::now_utc();
        if let acts::Act::Heard(id) = &act {
            let mut attempts = self.attempts().await?;
            if attempts.told(id) {
                self.set_attempts(&attempts).await?;
            }
        }
        let before = self.shares().await?;
        let mut shares = before.clone();
        let device = self.machine.device_id().to_string();
        let key = self.machine.identity_keys().ed25519.to_base64();
        let master = if act.makes_link() {
            self.pin().await?.master_key
        } else {
            String::new()
        };
        let from = self.user_id.localpart().to_owned();
        let stands = self.still_stands(&before, &act).await?;
        // The relay may have taken long to answer: what passed meanwhile has passed, and is
        // said as that whatever the relay said.
        let clock = || now + (OffsetDateTime::now_utc() - begun).max(time::Duration::ZERO);
        let stands = match (&act, stands) {
            (acts::Act::Enter { shown, .. }, Stands::Unknown(_) | Stands::Gone(_))
                if !shares.clone().waits(shown, clock()) =>
            {
                Stands::Yes
            }
            (_, stands) => stands,
        };
        let me = acts::Me {
            inbox: &self.dir,
            user: self.user_id.as_str(),
            device: &device,
            key: &key,
            master: &master,
            from: &from,
            contacts: &self.contacts(),
        };
        let done = match stands {
            Stands::Yes => acts::act(&mut shares, &me, act, &clock),
            Stands::Unknown(shown) => acts::Done::Unsure(shown),
            Stands::Gone(shown) => {
                let row = shares.all().iter().find(|s| s.id() == shown.share);
                match row.map(acts::Row::of) {
                    None => acts::Done::Refused(crate::share::record::Refused::Over),
                    Some(row) => {
                        let look = crate::share::record::Look::Nothing;
                        let asked = acts::asked(&shares, row, &look);
                        acts::Done::Entered(asked, shares.gone(&shown))
                    }
                }
            }
        };
        if shares != before {
            self.set_shares(&shares).await?;
        }
        let mut done = done;
        if let acts::Done::List { mine, .. } = &mut done {
            *mine = self.lines().await?;
        }
        // If it does not work now, the next act or the next start tries again. Until then the
        // share stays ended: nothing can be asked of such a copy, and nobody is told that it
        // was removed.
        let _ = shares.tidy(&self.dir);
        Ok(done)
    }

    /// The account being made by a link (Decision 017), if it is not settled yet.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn new_account(&self) -> Result<Option<crate::share::account::Account>, AgentError> {
        let stored = self.machine.store().get_custom_value(NEW_ACCOUNT).await;
        let stored = stored.map_err(crypto_err)?;
        let read = stored.as_deref().map(crate::share::account::Account::read);
        read.transpose()
            .map_err(|why| AgentError::State(why.into()))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub async fn set_new_account(
        &self,
        account: Option<&crate::share::account::Account>,
    ) -> Result<(), AgentError> {
        let store = self.machine.store();
        match account {
            Some(account) => store.set_custom_value(NEW_ACCOUNT, account.bytes()).await,
            None => store.remove_custom_value(NEW_ACCOUNT).await,
        }
        .map_err(crypto_err)
    }

    /// The kept account password's record (Decision 015, 1), if any: read from the
    /// store's encrypted values only.
    pub async fn account_password_record(&self) -> Result<Option<Vec<u8>>, AgentError> {
        self.machine
            .store()
            .get_custom_value(ACCOUNT_PASSWORD)
            .await
            .map_err(crypto_err)
    }

    /// Keeps the account password's record in the store's encrypted values, under the
    /// passphrase (Decision 015, 1). Only `setup`, for an account it registered.
    pub async fn set_account_password_record(&self, record: Vec<u8>) -> Result<(), AgentError> {
        self.machine
            .store()
            .set_custom_value(ACCOUNT_PASSWORD, record)
            .await
            .map_err(crypto_err)
    }

    /// Opens (or creates) the agent's local state in `dir`. Device keys live in the
    /// library's SQLite store, encrypted with `passphrase`.
    pub async fn open(
        transport: T,
        user_id: &str,
        device_id: &str,
        dir: &Path,
        passphrase: &str,
        setup_password: Option<&str>,
    ) -> Result<Self, AgentError> {
        let claimed = Claimed::new(dir, true)?;
        Self::open_claimed(
            claimed,
            transport,
            user_id,
            device_id,
            passphrase,
            setup_password,
        )
        .await
    }

    /// [`Agent::open`] on a store directory that was already checked and locked with
    /// [`Claimed::new`]. Nothing is asked of the relay before ciphertext that is due,
    /// or that belongs to no active pairing, has been deleted.
    pub async fn open_claimed(
        claimed: Claimed,
        transport: T,
        user_id: &str,
        device_id: &str,
        passphrase: &str,
        setup_password: Option<&str>,
    ) -> Result<Self, AgentError> {
        Self::load_claimed(claimed, transport, user_id, device_id, passphrase)
            .await?
            .start(setup_password)
            .await
    }

    /// The local half of [`Agent::open_claimed`]: opens the encrypted store, loads the
    /// state and deletes ciphertext that is due or belongs to no active pairing. The
    /// transport is not used. What comes back can do nothing but [`Loaded::start`].
    pub async fn load_claimed(
        claimed: Claimed,
        transport: T,
        user_id: &str,
        device_id: &str,
        passphrase: &str,
    ) -> Result<Loaded<T>, AgentError> {
        let user_id =
            UserId::parse(user_id).map_err(|_| AgentError::State("invalid user ID".into()))?;
        let device_id: OwnedDeviceId = device_id.into();
        let Claimed {
            dir,
            key_store_entries,
            lock,
        } = claimed;
        let dir = dir.as_path();

        let store = SqliteCryptoStore::open(dir.join("crypto"), Some(passphrase))
            .await
            .map_err(|e| match e {
                // The store's own key could not be unlocked with this passphrase.
                matrix_sdk_sqlite::OpenStoreError::InitCipher(_) => AgentError::StorePassphrase,
                e => crypto_err(e),
            })?;
        let machine = OlmMachineBuilder::new(&user_id, &device_id)
            .with_crypto_store(store)
            .build()
            .await
            .map_err(crypto_err)?;
        // Keys without state means the pairings and their replay marks are gone while
        // old session keys are still usable. That must not look like a fresh agent.
        let state = match std::fs::read(dir.join("state.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(state_err)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !key_store_entries => {
                State::default()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AgentError::State(
                    "the state file is missing although the key store exists".into(),
                ));
            }
            Err(e) => return Err(state_err(e)),
        };
        let stored: Vec<Stored> = match machine
            .store()
            .get_custom_value(OUTGOING)
            .await
            .map_err(crypto_err)?
        {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(state_err)?,
            None => Vec::new(),
        };
        #[cfg(feature = "test-support")]
        let store_gate = StoreGate::default();
        // The queue's writing task keeps the store lock until its last write is done.
        let outgoing = Queue::new(
            StoredQueue {
                store: machine.store().clone(),
                #[cfg(feature = "test-support")]
                gate: store_gate.clone(),
            },
            stored,
            lock.try_clone().map_err(state_err)?,
        );
        let since = Arc::new(Mutex::new(state.since.clone()));
        let suspensions = state
            .pairings
            .values()
            .filter_map(|p| match &p.state {
                PairingState::Suspended(why) => Some((p.id.clone(), why.clone())),
                _ => None,
            })
            .collect();
        let mut agent = Self {
            transport: Arc::new(transport),
            since,
            history: Arc::default(),
            machine,
            user_id,
            dir: dir.to_owned(),
            state,
            dropped: DropLog::default(),
            trying: None,
            told_given_up: None,
            _lock: lock,
            halted: Arc::new(AtomicBool::new(false)),
            outgoing,
            arrived: Vec::new(),
            suspensions,
            join_seen: Vec::new(),
            looked_through: false,
            again_now: false,
            joined: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            arrivals: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            pauses: Default::default(),
            unreached: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            clock: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            look: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            held_up: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            on_its_way: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            asked_changed: AtomicBool::new(true),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            told_asked: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            places: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            told_answers: Default::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            shares_changed: AtomicBool::new(true),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            just_came: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            link_news: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            owed: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            next_end: Mutex::default(),
            next_asked: Mutex::default(),
            staged: Arc::default(),
            #[cfg(feature = "test-support")]
            store_gate,
            wait_ms: Arc::new(AtomicU32::new(30_000)),
            soon: Arc::default(),
            refused_outgoing: AtomicUsize::new(0),
            on_existing_account: None,
        };
        // Before anything else, and before the relay is asked anything: ciphertext that
        // fell due, or whose pairing went, while no agent was running is deleted.
        agent.prune_outgoing().await?;
        let old_ends = agent.outgoing.forget_old_ends(OffsetDateTime::now_utc());
        old_ends.await.map_err(AgentError::State)?;
        agent.outgoing.tidy();
        agent.end_unread(OffsetDateTime::now_utc());
        // The state file exists from the first moment the key store does.
        agent.save()?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // The record leads. A stop between its write and that of a mark is made good
            // before anything in it is forgotten, and before the relay is asked. If the record
            // can't be read, neither is sure, so the inbox does not open, and the record stays.
            let shares = agent.shares().await;
            let mut shares = shares.map_err(|e| {
                not_opened(e, "the record of what is shared", "The record of shares")
            })?;
            agent.marks_from_shares(&shares)?;
            let unsure = shares.reopened();
            if shares.end_questions(OffsetDateTime::now_utc()) || unsure {
                agent.set_shares(&shares).await?;
            }
            agent.next_end = Mutex::new(shares.next_end());
            // Read again when they are looked at: what is over by then says so.
            let waiting = shares.all().iter().filter(|s| s.claimed());
            agent.link_news = waiting
                .map(|s| crate::share::acts::LinkNews::Used {
                    row: crate::share::acts::Row::of(s),
                    opening: true,
                })
                .collect();
            agent.closing_news(&shares);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // The same holds for this one: what may have been sent must be known as that.
            let attempts = agent.attempts().await;
            let mut attempts = attempts.map_err(|e| {
                not_opened(
                    e,
                    "the record of links you used",
                    "The record of those links",
                )
            })?;
            agent.marks_from_attempts(&attempts)?;
            let unsure = attempts.reopened();
            // Also when the relay can't be reached.
            if attempts.forget(OffsetDateTime::now_utc()) || unsure {
                agent.set_attempts(&attempts).await?;
            }
            agent.next_asked = Mutex::new(attempts.next_end());
            agent.news_of_ends(&attempts);
        }
        Ok(Loaded(agent))
    }

    /// The relay half of [`Agent::open_claimed`]: checks the identity this store holds,
    /// and publishes it if it is not published yet.
    async fn start_inner(&mut self, setup_password: Option<&str>) -> Result<(), AgentError> {
        // Before any relay answer can reach the library: what identity does this store hold?
        self.check_local_identity().await?;
        self.process_outgoing().await?;
        self.publish_identity(setup_password).await
    }

    /// Separates a new store from one that was set up before. A store with a recorded
    /// identity must still hold exactly those keys; if they are missing or different the
    /// agent stops, and never creates a replacement. Local keys without a record (setup
    /// stopped between the library saving them and this agent recording them) are
    /// recorded now: the local store is the authority for the agent's own identity.
    async fn check_local_identity(&mut self) -> Result<(), AgentError> {
        let complete = self.machine.cross_signing_status().await.is_complete();
        let local = self
            .machine
            .get_identity(&self.user_id, None)
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.own())
            .and_then(|own| {
                Some(OwnIdentity {
                    master_key: own.master_key().get_first_key()?.to_base64(),
                    self_signing_key: own.self_signing_key().get_first_key()?.to_base64(),
                    user_signing_key: own.user_signing_key().get_first_key()?.to_base64(),
                })
            });
        match (&self.state.identity, complete, local) {
            (None, false, _) => Ok(()),
            (None, true, Some(local)) => {
                self.state.identity = Some(local);
                self.save()
            }
            (Some(recorded), true, Some(local)) if *recorded == local => Ok(()),
            _ => Err(AgentError::State(
                "this agent's identity keys are missing from its key store or differ from its record".into(),
            )),
        }
    }

    /// How a keys/query answer relates to this agent's own identity. Decided before the
    /// library sees the answer: the library replaces its record of the own identity, and
    /// discards every private key that no longer matches, when an answer shows a
    /// different one. So the comparison covers what the library compares: for each of
    /// the three keys (master, self-signing, user-signing) the account, the usage and the
    /// complete key map, which must hold exactly one key. The answer's objects are parsed
    /// into the library's types and compared with the public identity the library holds
    /// locally, using the library's own equality. No private key is read for this.
    async fn own_identity_in(&self, answer: &Value) -> Result<OwnAnswer, AgentError> {
        let section = |name: &str| answer.get(name).and_then(|s| s.get(self.user_id.as_str()));
        let raw = (
            section("master_keys"),
            section("self_signing_keys"),
            section("user_signing_keys"),
        );
        let (master, self_signing, user_signing) = match raw {
            (None, None, None) => return Ok(OwnAnswer::Absent),
            (Some(m), Some(s), Some(u)) => (m, s, u),
            // Some keys without the others is not a state this agent ever publishes.
            _ => return Ok(OwnAnswer::Malformed),
        };
        let one_key = |v: &Value| {
            v.get("keys")
                .and_then(Value::as_object)
                .is_some_and(|keys| keys.len() == 1)
        };
        if !(one_key(master) && one_key(self_signing) && one_key(user_signing)) {
            return Ok(OwnAnswer::Malformed);
        }
        let (Ok(master), Ok(self_signing), Ok(user_signing)) = (
            serde_json::from_value::<MasterPubkey>(master.clone()),
            serde_json::from_value::<SelfSigningPubkey>(self_signing.clone()),
            serde_json::from_value::<UserSigningPubkey>(user_signing.clone()),
        ) else {
            return Ok(OwnAnswer::Malformed);
        };
        let local = self
            .machine
            .get_identity(&self.user_id, None)
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.own());
        let Some(local) = local else {
            // An identity on the relay for an account whose store has none.
            return Ok(OwnAnswer::Differs);
        };
        let same = &master == local.master_key()
            && &self_signing == local.self_signing_key()
            && &user_signing == local.user_signing_key();
        Ok(if same {
            OwnAnswer::Matches
        } else {
            OwnAnswer::Differs
        })
    }

    /// Hands a keys/query answer to the library only if it is confined to the accounts
    /// that were asked about and does not show a different identity for this agent.
    async fn accept_key_answer(
        &self,
        id: &TransactionId,
        asked: &[&UserId],
        answer: &Value,
    ) -> Result<(), AgentError> {
        key_answer_is_well_formed(answer, asked)?;
        match self.own_identity_in(answer).await? {
            OwnAnswer::Absent | OwnAnswer::Matches => {}
            OwnAnswer::Differs => {
                return Err(self.or_account_in_use(AgentError::State(
                    "the relay shows a different identity for this account than this agent's store"
                        .into(),
                )));
            }
            OwnAnswer::Malformed => {
                return Err(self.or_account_unclear(AgentError::Protocol(
                    "the relay's keys for this agent's own account are malformed or partial",
                )));
            }
        }
        let response: get_keys::v3::Response = typed(answer)?;
        self.machine
            .mark_request_as_sent(id, &response)
            .await
            .map_err(crypto_err)
    }

    /// Makes sure this account's cross-signing identity exists, is on the relay, and has
    /// signed this device. Whether that is so is established from the relay's answer on
    /// every start, not inferred from the local keys: the library saves a new identity
    /// before anything is uploaded, so an interrupted first setup leaves complete local
    /// keys and nothing published. In that case the same identity is uploaded again. An
    /// identity is created only in a store that never had one and only if the relay holds
    /// none for the account; it is never replaced here. The relay may ask for the account
    /// password for the upload (user-interactive auth); it is used once and not kept.
    async fn publish_identity(&mut self, setup_password: Option<&str>) -> Result<(), AgentError> {
        let established = self.state.identity.is_some();
        match self.own_publication().await? {
            Publication::Complete if established => return Ok(()),
            Publication::Missing | Publication::DeviceUnsigned if established => {}
            Publication::Missing if !established => {}
            _ => {
                return Err(self.or_account_in_use(AgentError::State(
                    "the relay holds an identity for this account that is not the one in this agent's store".into(),
                )));
            }
        }
        // A store that never had an identity creates one; otherwise the existing one is
        // emitted again (`reset` is never set, and `check_local_identity` has confirmed
        // that an established store still holds its keys).
        let bootstrap = self
            .machine
            .bootstrap_cross_signing(false)
            .await
            .map_err(crypto_err)?;
        let keys = &bootstrap.upload_signing_keys_req;
        let fingerprint = |key: &Option<matrix_sdk_crypto::types::CrossSigningKey>| {
            key.as_ref()
                .and_then(|k| k.get_first_key_and_id())
                .map(|(_, k)| k.to_base64())
        };
        let (Some(master_key), Some(self_signing_key), Some(user_signing_key)) = (
            fingerprint(&keys.master_key),
            fingerprint(&keys.self_signing_key),
            fingerprint(&keys.user_signing_key),
        ) else {
            return Err(AgentError::Crypto(
                "the library produced an incomplete identity".into(),
            ));
        };
        let emitted = OwnIdentity {
            master_key,
            self_signing_key,
            user_signing_key,
        };
        match &self.state.identity {
            None => {
                // Recorded before anything is uploaded.
                self.state.identity = Some(emitted);
                self.save()?;
            }
            Some(recorded) if *recorded == emitted => {}
            Some(_) => {
                return Err(AgentError::State(
                    "the library emitted a different identity than the recorded one".into(),
                ))
            }
        }
        if let Some(request) = &bootstrap.upload_keys_req {
            self.send_outgoing(request).await?;
        }
        let mut body = json!({
            "master_key": keys.master_key,
            "self_signing_key": keys.self_signing_key,
            "user_signing_key": keys.user_signing_key,
        });
        let path = format!("{CS}/keys/device_signing/upload");
        // On an account that existed before, the identity is published only if the account
        // is still this inbox's alone (Decision 009, 2b): asked again right before the
        // upload. From the moment the upload is sent until an answer says what became of
        // it, the identity may be on the account.
        if self.guards_existing_account() {
            self.account_still_unused().await?;
        }
        self.identity_reached(IdentityOnAccount::MaybePublished);
        match self
            .transport
            .call(Method::Post, &path, Some(body.clone()))
            .await
        {
            Ok(_) => {}
            Err(TransportError::Status {
                status: 401,
                body: challenge,
            }) => {
                // The relay did not take it: it asks for the account's password first.
                self.identity_reached(IdentityOnAccount::NotPublished);
                let (Some(password), Some(session)) = (setup_password, challenge.get("session"))
                else {
                    return Err(AgentError::SetupAuthRequired);
                };
                // And again before the password retry.
                if self.guards_existing_account() {
                    self.account_still_unused().await?;
                }
                body["auth"] = json!({
                    "type": "m.login.password",
                    "identifier": { "type": "m.id.user", "user": self.user_id },
                    "password": password,
                    "session": session,
                });
                self.identity_reached(IdentityOnAccount::MaybePublished);
                self.transport.call(Method::Post, &path, Some(body)).await?;
            }
            Err(e) => return Err(e.into()),
        }
        // The identity is on the account now: what the relay shows from here on is judged
        // as for any established store.
        self.identity_reached(IdentityOnAccount::Published);
        let signatures = serde_json::to_value(&bootstrap.upload_signatures_req.signed_keys)
            .map_err(crypto_err)?;
        self.upload_signatures(signatures).await?;
        match self.own_publication().await? {
            Publication::Complete => Ok(()),
            _ => Err(AgentError::Protocol(
                "the relay does not show this agent's identity after publishing it",
            )),
        }
    }

    /// The account check before the identity is published (Decision 009, 2b), and before
    /// that upload's password retry. As [`account_unused`]: still no other device and no
    /// identity. This device's keys were uploaded by now, so the answer must file them,
    /// and they must be exactly its own: the public keys this store holds, signed by this
    /// device. Anything else filed under its ID is not this inbox's.
    async fn account_still_unused(&self) -> Result<(), AgentError> {
        let device_id = self.machine.device_id().as_str();
        let keys =
            account_inventory(self.transport.as_ref(), self.user_id.as_str(), device_id).await?;
        let local = self.machine.identity_keys();
        match own_device_entry(
            &keys,
            &self.user_id,
            device_id,
            &local.ed25519.to_base64(),
            &local.curve25519.to_base64(),
        ) {
            OwnEntry::ItsOwn => Ok(()),
            OwnEntry::Absent => Err(AgentError::AccountUnclear(
                "the answer about its keys does not show this device's",
            )),
            OwnEntry::Malformed => Err(AgentError::AccountUnclear(
                "the keys filed for this device are malformed",
            )),
            OwnEntry::NotItsOwn => Err(AgentError::AccountInUse(
                "the keys filed for this device are not its own",
            )),
        }
    }

    /// Whether this new store's first identity is going onto an account that existed
    /// before, and has not been sent yet (Decision 009, 2b).
    fn guards_existing_account(&self) -> bool {
        self.on_existing_account == Some(IdentityOnAccount::NotPublished)
    }

    /// Records how far the identity has come, for an inbox being made from an existing
    /// account; nothing for any other store.
    fn identity_reached(&mut self, reached: IdentityOnAccount) {
        if self.on_existing_account.is_some() {
            self.on_existing_account = Some(reached);
        }
    }

    /// While this new store's first identity is going onto an account that existed before
    /// (Decision 009, 2b), an identity the relay shows for the account cannot be this
    /// store's, which holds none yet: it is the account's refusal, in place of
    /// `otherwise`.
    fn or_account_in_use(&self, otherwise: AgentError) -> AgentError {
        if self.guards_existing_account() {
            AgentError::AccountInUse("an identity appeared on it")
        } else {
            otherwise
        }
    }

    /// The same for an identity the relay shows malformed or in part: nothing then shows
    /// the account to be unused.
    fn or_account_unclear(&self, otherwise: AgentError) -> AgentError {
        if self.guards_existing_account() {
            AgentError::AccountUnclear("the relay's keys for it are malformed or partial")
        } else {
            otherwise
        }
    }

    /// Uploads signatures and treats a per-key failure reported in a successful
    /// response as a failure.
    async fn upload_signatures(&self, signed_keys: Value) -> Result<(), AgentError> {
        let v = self
            .transport
            .call(
                Method::Post,
                &format!("{CS}/keys/signatures/upload"),
                Some(signed_keys),
            )
            .await?;
        if v.get("failures")
            .and_then(Value::as_object)
            .is_some_and(|f| !f.is_empty())
        {
            return Err(AgentError::Protocol("the relay refused a signature"));
        }
        Ok(())
    }

    /// What the relay currently publishes for this agent's own account. The raw answer is
    /// compared with the recorded identity first; it reaches the library only if it shows
    /// that same identity, and the device signature is then judged with the library's
    /// checks on that answer.
    async fn own_publication(&self) -> Result<Publication, AgentError> {
        let user = self.user_id.clone();
        self.machine
            .update_tracked_users([user.as_ref()])
            .await
            .map_err(crypto_err)?;
        let (id, request) = self.machine.query_keys_for_users([user.as_ref()]);
        let body = json!({ "device_keys": request.device_keys, "timeout": 10_000 });
        let v = self
            .transport
            .call(Method::Post, &format!("{CS}/keys/query"), Some(body))
            .await?;
        // "No identity published" may only be concluded from a well-formed, successful
        // answer to this very query: the right shape, no reported failure, nothing about
        // other accounts, and this agent's own device in it (the relay knows that device,
        // because its keys were uploaded before this point). Anything else is unknown,
        // not absent, and stops here.
        key_answer_is_well_formed(&v, &[user.as_ref()])?;
        // The record for this device must be this agent's own signed device keys: the
        // account and device it is filed under, the public keys this agent holds, and a
        // valid self-signature (checked by the library). An empty or foreign object is
        // not an answer about this device. A cross-signature is not required here: before
        // an identity exists there cannot be one. This shows that the answer is a real
        // one about this device; it does not show that the relay is not withholding an
        // identity it holds.
        let local_keys = self.machine.identity_keys();
        let describes_this_device = own_device_entry(
            &v,
            &user,
            self.machine.device_id().as_str(),
            &local_keys.ed25519.to_base64(),
            &local_keys.curve25519.to_base64(),
        ) == OwnEntry::ItsOwn;
        if !describes_this_device {
            return Err(AgentError::Protocol(
                "the relay's answer about this agent's own account does not contain this device's signed keys",
            ));
        }
        match self.own_identity_in(&v).await? {
            OwnAnswer::Absent => return Ok(Publication::Missing),
            OwnAnswer::Differs => return Ok(Publication::Different),
            // Not "missing": a malformed or partial answer must never lead to an upload.
            OwnAnswer::Malformed => {
                return Err(self.or_account_unclear(AgentError::Protocol(
                    "the relay's keys for this agent's own account are malformed or partial",
                )));
            }
            OwnAnswer::Matches => {}
        }
        self.accept_key_answer(&id, &[user.as_ref()], &v).await?;

        // Complete means: the chain in THIS answer is valid. The master key's signatures
        // over the two subkeys cannot be checked through a public library call, so, as
        // for peers, the subkey objects are compared whole (signatures included) with
        // what the library holds after it processed the answer; it keeps its earlier
        // objects when it rejects new ones. The device signature is checked directly.
        let section = |name: &str| v.get(name).and_then(|s| s.get(user.as_str())).cloned();
        let held = self
            .machine
            .get_identity(&user, None)
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.own());
        let chain_is_current = held.as_ref().is_some_and(|own| {
            own.is_verified()
                && serde_json::to_value(own.self_signing_key().as_ref()).ok()
                    == section("self_signing_keys")
                && serde_json::to_value(own.user_signing_key().as_ref()).ok()
                    == section("user_signing_keys")
        });
        if !chain_is_current {
            return Err(AgentError::Protocol(
                "the relay's keys for this agent's own account do not carry the signatures this agent made",
            ));
        }
        let answer = KeyAnswer::parse(&v, &user, self.machine.device_id().as_str());
        let Some(self_signing) = &answer.self_signing else {
            return Err(AgentError::Protocol(
                "the relay's keys for this agent's own account are malformed or partial",
            ));
        };
        let own_device_key = self.machine.identity_keys().ed25519;
        match &answer.device {
            Some(device)
                if device.ed25519_key() == Some(own_device_key)
                    && device.check_self_signature().is_ok()
                    && self_signing.verify_device_keys(device).is_ok() =>
            {
                Ok(Publication::Complete)
            }
            _ => Ok(Publication::DeviceUnsigned),
        }
    }

    /// Refreshes a peer from the relay and requires the relay's **current answer** to be
    /// valid and to agree with the pin. The checks on the answer are the library's:
    /// the device keys' self-signature and the self-signing key's signature over them.
    /// The answer is then handed to the library, and what the library holds afterwards
    /// must be exactly what the relay just sent. This matters because the library keeps
    /// its previous copy when it rejects an update, so its cache alone cannot show that
    /// the current answer was acceptable.
    async fn refresh_peer(&self, user: &UserId, pin: &Pin) -> Result<(), AgentError> {
        let fail = |why| AgentError::BindingFailed(why);
        self.machine
            .update_tracked_users([user])
            .await
            .map_err(crypto_err)?;
        let (id, request) = self.machine.query_keys_for_users([user]);
        let body = json!({ "device_keys": request.device_keys, "timeout": 10_000 });
        let v = self
            .transport
            .call(Method::Post, &format!("{CS}/keys/query"), Some(body))
            .await?;

        // P11: the answer must contain the expected entries, and only them.
        if v.get("failures")
            .and_then(Value::as_object)
            .is_some_and(|f| !f.is_empty())
        {
            return Err(fail(BindFailure::IncompleteKeyQuery));
        }
        for section in ["master_keys", "self_signing_keys"] {
            if !v
                .get(section)
                .and_then(|s| s.get(user.as_str()))
                .is_some_and(Value::is_object)
            {
                return Err(fail(BindFailure::IncompleteKeyQuery));
            }
        }
        let Some(devices) = v
            .get("device_keys")
            .and_then(|d| d.get(user.as_str()))
            .and_then(Value::as_object)
        else {
            return Err(fail(BindFailure::IncompleteKeyQuery));
        };
        if !devices.contains_key(&pin.device_id) {
            return Err(fail(BindFailure::IncompleteKeyQuery));
        }
        if devices.len() != 1 {
            return Err(fail(BindFailure::ExtraDevice));
        }

        // The answer itself, checked with the library's signature verification.
        let answer = KeyAnswer::parse(&v, user, &pin.device_id);
        let (Some(master), Some(self_signing), Some(device)) =
            (&answer.master, &answer.self_signing, &answer.device)
        else {
            return Err(fail(BindFailure::RejectedKeyAnswer));
        };
        if master.get_first_key().map(|k| k.to_base64()).as_deref() != Some(pin.master_key.as_str())
        {
            return Err(fail(BindFailure::MasterKeyMismatch));
        }
        if device.ed25519_key().map(|k| k.to_base64()).as_deref() != Some(pin.device_key.as_str()) {
            return Err(fail(BindFailure::DeviceKeyMismatch));
        }
        if device.check_self_signature().is_err()
            || self_signing.verify_device_keys(device).is_err()
        {
            return Err(fail(BindFailure::RejectedKeyAnswer));
        }

        self.accept_key_answer(&id, &[user], &v).await?;
        self.process_outgoing().await?;

        // The library must now hold exactly this answer, not an older copy it kept
        // because it rejected the new one (for example a self-signing key that the
        // master key did not sign).
        let held_identity = self
            .machine
            .get_identity(user, None)
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.other());
        let held_device = self
            .machine
            .get_device(user, pin.device_id.as_str().into(), None)
            .await
            .map_err(crypto_err)?;
        // Key equality in the library ignores signatures, and the master key's signature
        // over the self-signing key is the one link of the chain this agent cannot check
        // through a public library call. So the self-signing key object is compared
        // whole, signatures included: the library stores such an object only after
        // verifying that signature, and keeps the old one when it rejects a new one. If
        // the current answer is byte-for-byte what the library holds, the library has
        // verified exactly this signed object.
        let whole = |key: &SelfSigningPubkey| serde_json::to_value(key.as_ref()).ok();
        let signed_by_master = self_signing
            .as_ref()
            .signatures
            .get(user)
            .is_some_and(|by_user| {
                master
                    .as_ref()
                    .get_first_key_and_id()
                    .is_some_and(|(master_id, _)| by_user.contains_key(master_id))
            });
        let current = signed_by_master
            && held_identity.is_some_and(|i| {
                i.master_key() == master
                    && i.self_signing_key() == self_signing
                    && whole(i.self_signing_key()).is_some()
                    && whole(i.self_signing_key()) == whole(self_signing)
            })
            && held_device.is_some_and(|d| d.as_device_keys() == device);
        if !current {
            return Err(fail(BindFailure::RejectedKeyAnswer));
        }
        Ok(())
    }

    /// Automatic to-device messages the library queued and this agent refused to send.
    pub fn refused_outgoing(&self) -> usize {
        self.refused_outgoing.load(Ordering::Relaxed)
    }

    fn ensure_running(&self) -> Result<(), AgentError> {
        if self.halted.load(Ordering::Relaxed) || self.outgoing.failed() {
            return Err(AgentError::Halted);
        }
        Ok(())
    }

    /// True if `room_id` belongs, or ever belonged, to a pairing of this agent, including
    /// one that was retired. Such a room is never used for a new pairing: its old Megolm
    /// sessions must not meet an empty replay history (T4).
    fn room_was_used(&self, room_id: &str) -> bool {
        self.state.used_rooms.contains(room_id)
            || self
                .state
                .pairings
                .values()
                .any(|p| p.room_id.as_deref() == Some(room_id))
    }

    /// This agent's own pin, to be given to a peer out of band.
    pub async fn pin(&self) -> Result<Pin, AgentError> {
        let own = self
            .machine
            .get_identity(&self.user_id, None)
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.own());
        let master_key = own
            .filter(|o| o.is_verified())
            .and_then(|o| o.master_key().get_first_key())
            .ok_or_else(|| {
                AgentError::State("this agent has no verified identity of its own".into())
            })?;
        Ok(Pin {
            user_id: self.user_id.to_string(),
            device_id: self.machine.device_id().to_string(),
            master_key: master_key.to_base64(),
            device_key: self.machine.identity_keys().ed25519.to_base64(),
        })
    }

    pub fn pairing_state(&self, pairing_id: &str) -> Option<&PairingState> {
        self.state.pairings.get(pairing_id).map(|p| &p.state)
    }

    /// The Matrix room of a pairing, once known. Visible to the relay anyway.
    pub fn pairing_room(&self, pairing_id: &str) -> Option<&str> {
        self.state
            .pairings
            .get(pairing_id)
            .and_then(|p| p.room_id.as_deref())
    }

    /// Why the most recent discarded events (at most [`MAX_DROPS_KEPT`]) were
    /// discarded, oldest first.
    pub fn dropped(&self) -> Vec<DropReason> {
        self.dropped.recent.iter().copied().collect()
    }

    /// How many events were discarded since the agent was opened.
    pub fn dropped_total(&self) -> u64 {
        self.dropped.total
    }

    // ---- pairing (section 4) ----------------------------------------------------

    /// Step 1. The invite is single use and expires (P1).
    pub async fn create_invite(&mut self, valid_for: Duration) -> Result<Invite, AgentError> {
        self.ensure_running()?;
        let invite = Invite {
            aip: AIP_VERSION.into(),
            kind: InviteKind::Invite,
            invite_id: TransactionId::new().to_string(),
            inviter: self.pin().await?,
            expires_at: OffsetDateTime::now_utc() + valid_for,
        };
        self.state.invites.insert(
            invite.invite_id.clone(),
            IssuedInvite {
                expires_at: invite.expires_at,
            },
        );
        self.save()?;
        Ok(invite)
    }

    /// Step 2, on the invitee. Binds the inviter's device to the pin in the invite,
    /// creates the pairing room and returns the acceptance to hand back out of band.
    pub async fn accept_invite(
        &mut self,
        invite: &Invite,
    ) -> Result<(String, Acceptance), AgentError> {
        if invite.aip != AIP_VERSION {
            return Err(AgentError::InvalidPairingInput("unsupported version"));
        }
        self.ensure_running()?;
        if OffsetDateTime::now_utc() >= invite.expires_at {
            return Err(AgentError::InviteExpired);
        }
        self.bind(&invite.inviter, true).await?;
        // M1: no name, topic, alias or avatar. Encryption is on from the first event.
        let created = self
            .transport
            .call(
                Method::Post,
                &format!("{CS}/createRoom"),
                Some(json!({
                    "preset": "private_chat",
                    "invite": [invite.inviter.user_id],
                    "initial_state": [{
                        "type": "m.room.encryption",
                        "state_key": "",
                        "content": { "algorithm": "m.megolm.v1.aes-sha2" }
                    }]
                })),
            )
            .await?;
        let room_id = created
            .get("room_id")
            .and_then(Value::as_str)
            .ok_or(AgentError::Protocol("createRoom"))?
            .to_owned();
        // The relay names the room. It must be a new one for this agent.
        if RoomId::parse(&room_id).is_err() || self.room_was_used(&room_id) {
            return Err(AgentError::InvalidPairingInput(
                "the relay returned a room that cannot be used",
            ));
        }
        let id = self.add_pairing(
            invite.inviter.clone(),
            Some(room_id.clone()),
            PairingState::Active,
        )?;
        let acceptance = Acceptance {
            aip: AIP_VERSION.into(),
            kind: AcceptanceKind::Acceptance,
            invite_id: invite.invite_id.clone(),
            invitee: self.pin().await?,
            room_id,
        };
        Ok((id, acceptance))
    }

    /// Step 3, on the inviter. Consumes the invite, binds the invitee to the pin in the
    /// acceptance and records the room the acceptance names. That room, and no other, is
    /// joined when the pinned account's invitation to it arrives (on sync).
    pub async fn confirm(&mut self, acceptance: &Acceptance) -> Result<String, AgentError> {
        self.ensure_running()?;
        if acceptance.aip != AIP_VERSION {
            return Err(AgentError::InvalidPairingInput("unsupported version"));
        }
        if RoomId::parse(&acceptance.room_id).is_err() {
            return Err(AgentError::InvalidPairingInput("room ID"));
        }
        if self.room_was_used(&acceptance.room_id) {
            return Err(AgentError::InvalidPairingInput(
                "the room was already used by a pairing",
            ));
        }
        let issued = self
            .state
            .invites
            .remove(&acceptance.invite_id)
            .ok_or(AgentError::UnknownInvite)?;
        self.save()?;
        if OffsetDateTime::now_utc() >= issued.expires_at {
            return Err(AgentError::InviteExpired);
        }
        self.bind(&acceptance.invitee, true).await?;
        self.add_pairing(
            acceptance.invitee.clone(),
            Some(acceptance.room_id.clone()),
            PairingState::AwaitingRoom,
        )
    }

    /// P7: effective at once, with no cooperation from the peer or the relay.
    /// For a contact made by a link, all of its shares end with it, and every pairing they
    /// had (Decision 017).
    pub async fn revoke(&mut self, pairing_id: &str) -> Result<(), AgentError> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self.state.pairings.contains_key(pairing_id) {
            self.end_shares_with(pairing_id).await?;
            for id in self.same_person(pairing_id) {
                self.stop_pairing(&id).await?;
            }
            return Ok(());
        }
        self.stop_pairing(pairing_id).await
    }

    async fn stop_pairing(&mut self, pairing_id: &str) -> Result<(), AgentError> {
        let pairing = self
            .state
            .pairings
            .get_mut(pairing_id)
            .ok_or(AgentError::PairingNotActive)?;
        pairing.state = PairingState::Revoked;
        pairing.unread.clear();
        pairing.given_up.clear();
        let room = pairing.room_id.clone();
        self.outgoing.mark_gone(pairing_id);
        self.save()?;
        // Ciphertext still waiting for this pairing is deleted with it.
        self.prune_outgoing().await?;
        if let Some(room) = room.and_then(|r| RoomId::parse(r).ok()) {
            self.machine
                .discard_room_key(&room)
                .await
                .map_err(crypto_err)?;
        }
        Ok(())
    }

    /// T4.5: retires a revoked pairing. Its record and its replay marks are deleted and
    /// its room is kept in the record of used rooms, in one write of the state: the room
    /// stays refused for any new pairing (P9), and the capacity its marks took is free
    /// again (T4.7). The pairing ID is not reused. Only a revoked pairing can be retired;
    /// nothing else changes. If the write fails, the agent halts as for any failed write.
    /// Reopened, the state is the old one (still revoked, with its marks) when the write
    /// failed before replacing the file, and may be the new one (retired) when it failed
    /// after, syncing the directory; never a mix, and in both the room stays refused.
    /// Gives a pairing the owner's own name for its contact, or changes it (Decision 015,
    /// 3). The name follows [`crate::names::check`] and must not be the name of another
    /// pairing this agent keeps; it is stored with the pairing, locally, and never sent.
    /// Nothing else about the pairing changes.
    pub fn name_pairing(&mut self, pairing_id: &str, name: &str) -> Result<(), AgentError> {
        self.name_free(pairing_id, name)?;
        if self.halted.load(Ordering::Relaxed) {
            return Err(AgentError::Halted);
        }
        if !self.state.pairings.contains_key(pairing_id) {
            return Err(AgentError::Name("no such pairing".into()));
        }
        // A person whom links connected may have several, one for each share.
        let mut before = Vec::new();
        for id in self.same_person(pairing_id) {
            if let Some(pairing) = self.state.pairings.get_mut(&id) {
                before.push((id, pairing.name.replace(name.to_owned())));
            }
        }
        // As every state write: if it fails, the agent stops (save). The name it tried is
        // taken back out of memory at once, so that it is never shown, resolved or written
        // by a later write of this session: the owner was told it failed. What the file
        // holds (the write may have got as far as replacing it) is what the inbox has when
        // it is opened again.
        if let Err(e) = self.save() {
            for (id, name) in before {
                if let Some(pairing) = self.state.pairings.get_mut(&id) {
                    pairing.name = name;
                }
            }
            return Err(e);
        }
        Ok(())
    }

    /// Whether this contact can have this name: a proper one, and no other contact's.
    fn name_free(&self, pairing_id: &str, name: &str) -> Result<(), AgentError> {
        crate::names::check(name).map_err(|why| AgentError::Name(why.into()))?;
        let same = self.same_person(pairing_id);
        let taken = |p: &Pairing| !same.contains(&p.id) && p.name.as_deref() == Some(name);
        if self.state.pairings.values().any(taken) {
            return Err(AgentError::Name(format!(
                "{name} is already the name of another contact"
            )));
        }
        Ok(())
    }

    fn is_linked(&self, pairing_id: &str) -> bool {
        let pairing = self.state.pairings.get(pairing_id);
        pairing.is_some_and(|p| p.linked.is_some())
    }

    /// What is shared now with a contact a link made; none for another.
    fn shared_with(&self, with: &Pairing) -> Option<Vec<String>> {
        with.linked.as_ref()?;
        let same = self.same_person(&with.id);
        let gives = |p: &Pairing| p.linked.as_ref().is_some_and(|l| !l.mine);
        let live =
            |p: &&Pairing| same.contains(&p.id) && p.state == PairingState::Active && gives(p);
        let all = self.state.pairings.values().filter(live);
        let project = |p: &Pairing| p.linked.as_ref().map(|l| l.project.clone());
        Some(all.filter_map(project).collect())
    }

    /// The pairings with the same person that links made, this one among them. For a pairing
    /// by codes, itself alone.
    fn same_person(&self, pairing_id: &str) -> Vec<String> {
        let Some(this) = self.state.pairings.get(pairing_id) else {
            return Vec::new();
        };
        let Some(link) = &this.linked else {
            return vec![pairing_id.to_owned()];
        };
        let same = |p: &&Pairing| {
            p.pin == this.pin && p.linked.as_ref().is_some_and(|l| l.relay == link.relay)
        };
        let all = self.state.pairings.values().filter(same);
        all.map(|p| p.id.clone()).collect()
    }

    /// After a batch was taken in: each pairing whose pinned account was seen joining its
    /// room is told to the owner only if it still waits for its peer and is active now,
    /// after the whole batch (a pairing the batch suspended, or one suspended or revoked
    /// before, is not). Its mark is cleared with a state write first; if that write fails,
    /// the agent stops (save) and nothing is told.
    fn settle_joins(&mut self) {
        for pairing_id in std::mem::take(&mut self.join_seen) {
            let Some(pairing) = self.state.pairings.get_mut(&pairing_id) else {
                continue;
            };
            if !pairing.awaiting_peer || pairing.state != PairingState::Active {
                continue;
            }
            pairing.awaiting_peer = false;
            if self.save().is_err() {
                // Not told; the mark stays, so that no later write records it as told.
                if let Some(pairing) = self.state.pairings.get_mut(&pairing_id) {
                    pairing.awaiting_peer = true;
                }
                return;
            }
            self.joined.push(pairing_id);
        }
    }

    pub fn retire(&mut self, pairing_id: &str) -> Result<(), AgentError> {
        if self.halted.load(Ordering::Relaxed) {
            return Err(AgentError::Halted);
        }
        match self.state.pairings.get(pairing_id) {
            None => return Err(AgentError::PairingNotActive),
            Some(p)
                if p.state != PairingState::Revoked
                    || p.linked.as_ref().is_some_and(|l| !l.ended) =>
            {
                return Err(AgentError::PairingNotRevoked)
            }
            Some(_) => {}
        }
        // All of a person's together, so that the name is free then. One that a stop left
        // active is no reason to keep the others: it is revoked at the next pass.
        for id in self.same_person(pairing_id) {
            let over = |p: &Pairing| p.state == PairingState::Revoked;
            if !self.state.pairings.get(&id).is_some_and(over) {
                continue;
            }
            let retired = self.state.pairings.remove(&id);
            if let Some(room) = retired.and_then(|p| p.room_id) {
                self.state.used_rooms.insert(room);
            }
        }
        self.save()
    }

    fn add_pairing(
        &mut self,
        pin: Pin,
        room_id: Option<String>,
        state: PairingState,
    ) -> Result<String, AgentError> {
        if self.state.pairings.values().any(|p| {
            p.pin.user_id == pin.user_id
                && matches!(p.state, PairingState::Active | PairingState::AwaitingRoom)
        }) {
            return Err(AgentError::InvalidPairingInput(
                "already paired with this user",
            ));
        }
        // The side that accepted makes the room and starts active: it waits to see the
        // other side join.
        let awaiting_peer = state == PairingState::Active;
        self.state.counter += 1;
        let id = format!("pairing-{:04}", self.state.counter);
        // Its own new room is followed from its creation: the sync position is older.
        let covered = room_id
            .clone()
            .filter(|_| awaiting_peer)
            .map(|room_id| Covered {
                room_id,
                pin: pin.clone(),
                boundary: String::new(),
                peer_joined: false,
            });
        self.state.pairings.insert(
            id.clone(),
            Pairing {
                id: id.clone(),
                pin,
                room_id,
                state,
                replay_marks: BTreeMap::new(),
                shared_session: None,
                key_share_open: false,
                name: None,
                awaiting_peer,
                paired_on: Some(today()),
                linked: None,
                covered,
                departed: None,
                unread: Vec::new(),
                given_up: Vec::new(),
            },
        );
        self.save()?;
        Ok(id)
    }

    fn suspend(&mut self, pairing_id: &str, reason: &str) -> Result<(), AgentError> {
        if let Some(p) = self.state.pairings.get_mut(pairing_id) {
            if matches!(p.state, PairingState::Active | PairingState::AwaitingRoom) {
                p.state = PairingState::Suspended(reason.to_owned());
                p.unread.clear();
                p.given_up.clear();
                self.suspensions
                    .push((pairing_id.to_owned(), reason.to_owned()));
            }
        }
        // At this moment, before anything else is done or asked of the relay: no
        // stored ciphertext of this pairing is delivered any more, and whoever watches
        // the queue (an owner's loop) is woken to delete it and to clear its desk.
        self.outgoing.mark_gone(pairing_id);
        self.save()
    }

    // ---- session binding (4.1) --------------------------------------------------

    /// Refreshes the peer's identity and devices from the relay and checks them against
    /// the pin. With `establish`, which only pairing sets, an identity whose master key
    /// equals the owner-supplied pin is verified (signed with this agent's user-signing
    /// key). Later calls never verify anything; they only confirm nothing has changed.
    async fn bind(&self, pin: &Pin, establish: bool) -> Result<(), AgentError> {
        self.bind_while(pin, establish, &|_| true).await.map(drop)
    }

    /// [`Agent::bind`], going on only while `on` holds: it is asked after the relay's answers,
    /// and after the signing, just before the signature is handed over. False if it did not.
    async fn bind_while(
        &self,
        pin: &Pin,
        establish: bool,
        on: &(dyn Fn(&'static str) -> bool + Sync),
    ) -> Result<bool, AgentError> {
        let user =
            UserId::parse(&pin.user_id).map_err(|_| AgentError::InvalidPairingInput("user ID"))?;
        if user == self.user_id {
            return Err(AgentError::BindingFailed(BindFailure::OwnIdentity));
        }
        self.refresh_peer(&user, pin).await?;
        if establish {
            // Nothing is published before the whole candidate matched the pin: identity,
            // exactly one device, its ID and key, and the identity's signature on it.
            let identity = self.peer_identity(&user, pin).await?;
            self.pinned_device(&user, pin, false).await?;
            if !identity.is_verified() {
                if !on("the peer's keys") {
                    return Ok(false);
                }
                let request = identity.verify().await.map_err(crypto_err)?;
                let body = serde_json::to_value(&request.signed_keys).map_err(crypto_err)?;
                if !on("signing") {
                    return Ok(false);
                }
                self.upload_signatures(body).await?;
                self.refresh_peer(&user, pin).await?;
            }
        }
        self.check_bound(&user, pin).await?;
        Ok(on("the binding"))
    }

    /// The peer's identity as the library holds it, if its master key is the pinned one.
    async fn peer_identity(
        &self,
        user: &UserId,
        pin: &Pin,
    ) -> Result<matrix_sdk_crypto::OtherUserIdentity, AgentError> {
        let identity = self
            .machine
            .get_identity(user, Some(Duration::from_secs(10)))
            .await
            .map_err(crypto_err)?
            .and_then(|i| i.other())
            .ok_or(AgentError::BindingFailed(BindFailure::NoIdentity))?;
        if identity
            .master_key()
            .get_first_key()
            .map(|k| k.to_base64())
            .as_deref()
            != Some(pin.master_key.as_str())
        {
            return Err(AgentError::BindingFailed(BindFailure::MasterKeyMismatch));
        }
        Ok(identity)
    }

    /// B1, T2, P5, from the library's current state and without talking to the relay:
    /// the pinned identity is verified and unchanged, and the account has exactly the
    /// pinned device, signed by that identity. Returns that device.
    async fn check_bound(
        &self,
        user: &UserId,
        pin: &Pin,
    ) -> Result<matrix_sdk_crypto::Device, AgentError> {
        let fail = |why| AgentError::BindingFailed(why);
        let identity = self.peer_identity(user, pin).await?;
        if identity.has_verification_violation() {
            return Err(fail(BindFailure::IdentityChanged));
        }
        if !identity.is_verified() {
            return Err(fail(BindFailure::IdentityNotVerified));
        }
        self.pinned_device(user, pin, true).await
    }

    /// The account's one device, if it is exactly the pinned one. With `trusted`, the
    /// library must report it as signed by an identity this agent verified; without, as
    /// signed by the account's own identity (used before that identity is verified).
    async fn pinned_device(
        &self,
        user: &UserId,
        pin: &Pin,
        trusted: bool,
    ) -> Result<matrix_sdk_crypto::Device, AgentError> {
        let fail = |why| AgentError::BindingFailed(why);
        let devices = self
            .machine
            .get_user_devices(user, None)
            .await
            .map_err(crypto_err)?;
        let mut devices = devices.devices();
        let device = devices
            .next()
            .ok_or(fail(BindFailure::NoVerifiableDevice))?;
        if devices.next().is_some() {
            return Err(fail(BindFailure::ExtraDevice));
        }
        if device.device_id().as_str() != pin.device_id {
            return Err(fail(BindFailure::DeviceIdMismatch));
        }
        if device.ed25519_key().map(|k| k.to_base64()).as_deref() != Some(pin.device_key.as_str())
            || device.curve25519_key().is_none()
        {
            return Err(fail(BindFailure::DeviceKeyMismatch));
        }
        let signed = if trusted {
            device.is_cross_signing_trusted()
        } else {
            device.is_cross_signed_by_owner()
        };
        if !signed {
            return Err(fail(BindFailure::DeviceNotSigned));
        }
        Ok(device)
    }

    // ---- sending ----------------------------------------------------------------

    /// Sends a request to a paired agent (spec section 6).
    pub async fn send_request(
        &mut self,
        pairing_id: &str,
        message: Value,
    ) -> Result<(), AgentError> {
        self.send(pairing_id, &Envelope::request(message)).await
    }

    /// Sends any envelope, with no release gate in front. For tests of the transport
    /// only: it is not compiled into a normal build, where a reply can leave only through
    /// the release gate ([`crate::release::Outbox`]).
    #[cfg(feature = "test-support")]
    pub async fn send_unguarded(
        &mut self,
        pairing_id: &str,
        envelope: &Envelope,
    ) -> Result<(), AgentError> {
        self.send(pairing_id, envelope).await
    }

    /// Events committed (encrypted and stored) but not yet accepted by the relay.
    pub fn pending_outgoing(&self) -> usize {
        self.outgoing.len()
    }

    /// Sets how long the relay is asked to wait for news when this agent is an owner's
    /// channel. Must stay well below the transport's read limit.
    pub fn set_wait_ms(&mut self, wait_ms: u32) {
        self.wait_ms.store(wait_ms.min(60_000), Ordering::Relaxed);
    }

    /// Replies and acknowledgements set aside by [`crate::owner::Channel::take_in`].
    pub fn take_arrived(&mut self) -> Vec<Received> {
        std::mem::take(&mut self.arrived)
    }

    /// Commits an envelope and tries to deliver it. An error after the commit means the
    /// event is queued and will be delivered by a later [`Agent::flush_outgoing`] or sync.
    /// A request is not encrypted at or after its own `expiresAt`, and is not kept in
    /// the queue beyond it; other events are kept for a short fixed time.
    async fn send(&mut self, pairing_id: &str, envelope: &Envelope) -> Result<(), AgentError> {
        let content = serde_json::to_string(envelope.content()).map_err(crypto_err)?;
        let deadline = envelope
            .content()
            .pointer("/body/message")
            .and_then(crate::inbox::expiry_of);
        match self.commit(pairing_id, || Some(content), deadline).await {
            Ok(Queued::Stored(_)) => self.flush_outgoing().await,
            Ok(Queued::Uncertain(why)) => Err(AgentError::State(why)),
            Err(NotQueued::Agent(e)) => Err(e),
            Err(NotQueued::Expired | NotQueued::Declined) => {
                Err(AgentError::Protocol("deadline passed"))
            }
        }
    }

    /// The earliest time at which a queued event is due for deletion.
    pub fn next_outgoing_deadline(&self) -> Option<OffsetDateTime> {
        self.outgoing.next_deadline()
    }

    /// Deletes queued ciphertext whose deadline is reached or whose pairing is no longer
    /// active: from the encrypted store first, then from memory. Local only.
    pub async fn prune_outgoing(&mut self) -> Result<(), AgentError> {
        let active = self.mark_gone_pairings();
        // Also what belongs to no active pairing at all: a pairing this store does not
        // know, or one that never became active.
        self.outgoing
            .prune_except(OffsetDateTime::now_utc(), &active)
            .await
            .map_err(AgentError::State)
    }

    /// The same without waiting for the store, for what an owner's loop waits for: what is due
    /// or of an ended pairing is not delivered any more, and its deletion goes on by itself.
    fn begin_prune_outgoing(&self) {
        self.mark_gone_pairings();
        self.outgoing.begin_prune(OffsetDateTime::now_utc());
    }

    /// Tells the queue which pairings have ended, and returns the active ones.
    fn mark_gone_pairings(&self) -> std::collections::BTreeSet<String> {
        let mut active = std::collections::BTreeSet::new();
        for pairing in self.state.pairings.values() {
            match pairing.state {
                PairingState::Active => {
                    active.insert(pairing.id.clone());
                }
                PairingState::Suspended(_) | PairingState::Revoked => {
                    self.outgoing.mark_gone(&pairing.id);
                }
                PairingState::AwaitingRoom => {}
            }
        }
        active
    }

    /// Deletes what is due, then delivers queued ciphertext to the relay, oldest first,
    /// and stops at the first failure. Nothing here involves plaintext or a decision:
    /// these events were committed earlier.
    pub async fn flush_outgoing(&mut self) -> Result<(), AgentError> {
        self.ensure_running()?;
        self.prune_outgoing().await?;
        self.line().flush().await
    }

    /// For tests: the switch of the disk under the queue of undelivered events.
    #[cfg(feature = "test-support")]
    pub fn store_gate(&self) -> StoreGate {
        self.store_gate.clone()
    }

    /// For tests: stages an `unsupported` answer as if its request had just been seen,
    /// but with the given deadline.
    #[cfg(feature = "test-support")]
    pub fn stage_unsupported(&self, pairing_id: &str, request_id: &str, until: OffsetDateTime) {
        let mut staged = lock(&self.staged);
        staged
            .entries
            .push((pairing_id.to_owned(), request_id.to_owned(), until));
        let n = staged.entries.len();
        staged.count.set_staged(n);
    }

    /// The line to the relay that an owner's loop uses beside the agent.
    pub fn line(&self) -> RelayLine<T> {
        RelayLine {
            transport: self.transport.clone(),
            queue: self.outgoing.clone(),
            staged: self.staged.clone(),
            since: self.since.clone(),
            history: self.history.clone(),
            own: self.user_id.clone(),
            wait_ms: self.wait_ms.clone(),
            soon: self.soon.clone(),
            halted: self.halted.clone(),
        }
    }

    /// Everything up to and including the commit point of one event: the binding is
    /// re-checked against the relay, the room key is shared with exactly the pinned
    /// device, the deadline (if any) is checked on this agent's own clock, and only then
    /// is `content` called for the bytes, which are encrypted exactly as given and stored
    /// as ciphertext. Nothing here waits for the relay to take the event.
    ///
    /// `content` may refuse, by returning `None`: then nothing is encrypted and
    /// `NotQueued::Declined` is returned. That call is the take (agent requester G5).
    ///
    /// `Err` before `content` was called means nothing was encrypted and nothing queued.
    /// After `content` gave the bytes there is no retry, whatever is returned. Dropping
    /// this future is allowed at any point; the next call cleans up after it.
    async fn commit(
        &mut self,
        pairing_id: &str,
        content: impl FnOnce() -> Option<String>,
        not_after: Option<OffsetDateTime>,
    ) -> Result<Queued, NotQueued> {
        self.commit_as(
            pairing_id,
            content,
            not_after,
            TransactionId::new().to_string(),
            None,
        )
        .await
    }

    /// [`Agent::commit`], storing the event under `txn_id`, which the caller fixed
    /// before the take, so that it can ask the queue about it whatever happens later.
    /// Asked again after everything a commit waits for: listening goes on beside it and may
    /// have found an answer cut off.
    fn not_held(&self) -> Result<(), AgentError> {
        if self.history.settled() {
            Ok(())
        } else {
            Err(AgentError::HistoryOpen)
        }
    }

    async fn commit_as(
        &mut self,
        pairing_id: &str,
        content: impl FnOnce() -> Option<String>,
        not_after: Option<OffsetDateTime>,
        txn_id: String,
        note: Option<crate::owner::ReplyNote>,
    ) -> Result<Queued, NotQueued> {
        self.ensure_running()?;
        if self.outgoing.len() >= MAX_QUEUED {
            self.prune_outgoing().await?;
            if self.outgoing.len() >= MAX_QUEUED {
                return Err(AgentError::Protocol("too many undelivered events").into());
            }
        }
        // Nothing ordinary leaves through a share either: every ordinary send comes through here.
        if self.is_linked(pairing_id) {
            return Err(AgentError::PairingNotActive.into());
        }
        let (room, batch) = self.keyed(pairing_id).await?;

        // The deadline is checked here, after the relay round-trips above and immediately
        // before encryption, on this agent's clock.
        if not_after.is_some_and(|deadline| OffsetDateTime::now_utc() >= deadline) {
            return Err(NotQueued::Expired);
        }
        self.not_held()?;
        // ---- The hand-over. From here on nothing is retried and nothing waits for the
        // relay.
        let Some(bytes) = content() else {
            // Refused at the take. The room key prepared above stays unused and is
            // discarded by the next commit (`key_share_open`).
            return Err(NotQueued::Declined);
        };
        let ciphertext = self
            .sealed(pairing_id, &room, batch, EVENT_TYPE, bytes)
            .await?;
        let entry = Outgoing {
            pairing_id: pairing_id.to_owned(),
            room_id: room.to_string(),
            txn_id: txn_id.clone(),
            content: ciphertext,
            keep_until: not_after.unwrap_or_else(|| OffsetDateTime::now_utc() + UNDELIVERED_GRACE),
            owner: note,
        };
        // Commit point: the ciphertext is in memory at once and then in the encrypted
        // store; the state file follows.
        let stored = match self.outgoing.push(entry).await {
            Ok(()) => self.save().map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        // Stored only after its own deadline: it is deleted, not delivered.
        let late = not_after.is_some_and(|deadline| OffsetDateTime::now_utc() >= deadline);
        Ok(match stored {
            Ok(()) if late => Queued::Uncertain("its deadline passed meanwhile".into()),
            Ok(()) => Queued::Stored(txn_id),
            Err(e) => Queued::Uncertain(e),
        })
    }

    /// Checks the pairing and its binding, and gives the room's key to exactly the pinned
    /// device. Everything that needs the relay before a message can be encrypted.
    async fn keyed(&mut self, pairing_id: &str) -> Result<(OwnedRoomId, KeyBatch), AgentError> {
        let pairing = self
            .state
            .pairings
            .get(pairing_id)
            .ok_or(AgentError::PairingNotActive)?;
        let (PairingState::Active, Some(room)) = (&pairing.state, &pairing.room_id) else {
            return Err(AgentError::PairingNotActive);
        };
        let room = RoomId::parse(room).map_err(|_| AgentError::State("room ID".into()))?;
        // Not even a room key leaves before it is known who was in the room meanwhile, nor after
        // the other side left.
        if !pairing.is_covered() || pairing.departed.is_some() {
            return Err(AgentError::HistoryOpen);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let hears_out = pairing.hears_out();
        self.not_held()?;
        let pin = pairing.pin.clone();
        let user = UserId::parse(&pin.user_id).map_err(|_| AgentError::State("user ID".into()))?;

        // T2, P5: re-check the binding before every send; halt on any change.
        if let Err(e) = self.bind(&pin, false).await {
            return self.halt(pairing_id, e);
        }
        // Who is in a share's room is asked before any work on its keys: this inbox may not have
        // heard yet what changed there. It is what the relay says at that moment, and no more.
        // Without a clear answer about both it waits.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self.is_linked(pairing_id) {
            let (together, left) = self.together(room.as_str(), &user).await?;
            // What was said before that is on its way here, and comes first.
            if let Some(event) = left.filter(|_| hears_out) {
                self.depart(pairing_id, &event)?;
                return Err(AgentError::HistoryOpen);
            }
            let wrong = match together {
                links::Together::Both => None,
                links::Together::Left => Some(history::LEFT),
                links::Together::Third => Some(history::THIRD),
                links::Together::Unclear => return Err(AgentError::HistoryOpen),
            };
            if let Some(why) = wrong {
                self.suspend(pairing_id, why)?;
                return Err(AgentError::PairingNotActive);
            }
            self.not_held()?;
        }

        // An earlier attempt may have stopped between offering a room key and using it
        // (an error, a passed deadline, a dropped future, a crash). Its session is not
        // used: a fresh one is made and its key shared again.
        let unfinished = self
            .state
            .pairings
            .get(pairing_id)
            .is_some_and(|p| p.key_share_open);
        if unfinished {
            self.machine
                .discard_room_key(&room)
                .await
                .map_err(crypto_err)?;
        }
        if let Some(p) = self.state.pairings.get_mut(pairing_id) {
            if unfinished {
                p.shared_session = None;
            }
            p.key_share_open = true;
        }
        self.save()?;
        self.not_held()?;

        if let Some((txn, request)) = self
            .machine
            .get_missing_sessions([user.as_ref()].into_iter())
            .await
            .map_err(crypto_err)?
        {
            let body = json!({ "one_time_keys": request.one_time_keys, "timeout": 10_000 });
            self.not_held()?;
            let v = self
                .transport
                .call(Method::Post, &format!("{CS}/keys/claim"), Some(body))
                .await?;
            let response: claim_keys::v3::Response = typed(&v)?;
            self.machine
                .mark_request_as_sent(&txn, &response)
                .await
                .map_err(crypto_err)?;
        }

        // B7: ask the library to share the room key with verified devices only.
        let settings = EncryptionSettings {
            sharing_strategy: CollectStrategy::OnlyTrustedDevices,
            ..Default::default()
        };
        let key_requests = self
            .machine
            .share_room_key(&room, [user.as_ref()].into_iter(), settings)
            .await
            .map_err(crypto_err)?;
        // The strategy is not the last word. What the library actually prepared must be
        // a key for exactly the pinned device, or nothing at all (judged below).
        let batch = key_batch(
            key_requests.iter().map(|r| r.as_ref()),
            &user,
            &pin.device_id,
        );
        if batch == KeyBatch::Other {
            self.machine
                .discard_room_key(&room)
                .await
                .map_err(crypto_err)?;
            return self.halt(
                pairing_id,
                AgentError::BindingFailed(BindFailure::RecipientMismatch),
            );
        }
        for request in key_requests {
            self.not_held()?;
            self.send_to_device(&request).await?;
        }

        Ok((room, batch))
    }

    /// Encrypts these bytes for the room whose key was just given out, and gives the encrypted
    /// content. Asks the relay nothing. The bytes become the event content as they are; they are
    /// not parsed and serialised again on the way into the encryption library, and are dropped
    /// when it returns the ciphertext.
    async fn sealed(
        &mut self,
        pairing_id: &str,
        room: &RoomId,
        batch: KeyBatch,
        event_type: &str,
        bytes: String,
    ) -> Result<String, AgentError> {
        let encrypted = {
            let plaintext = serde_json::value::RawValue::from_string(bytes).map_err(crypto_err)?;
            let plaintext = Raw::<Value>::from_json(plaintext).cast_unchecked();
            self.machine
                .encrypt_room_event_raw(room, event_type, &plaintext)
                .await
                .map_err(crypto_err)?
        };
        let ciphertext = encrypted.content.json().get().to_owned();
        let session_id = serde_json::from_str::<Value>(&ciphertext)
            .ok()
            .and_then(|body| Some(body.get("session_id")?.as_str()?.to_owned()))
            .unwrap_or_default();

        // B7: an empty batch proves nothing. It is acceptable only for the session whose
        // key this agent already sent to the bound device; before any key was shared,
        // "no recipient" is a failure and the message is not sent.
        let previously_shared = self
            .state
            .pairings
            .get(pairing_id)
            .and_then(|p| p.shared_session.clone());
        if !sharing_allowed(batch, previously_shared.as_deref(), &session_id) {
            self.machine
                .discard_room_key(room)
                .await
                .map_err(crypto_err)?;
            return self.halt(
                pairing_id,
                AgentError::BindingFailed(BindFailure::RecipientMismatch),
            );
        }
        if let Some(p) = self.state.pairings.get_mut(pairing_id) {
            if batch == KeyBatch::ExactlyPinned {
                p.shared_session = Some(session_id);
            }
            p.key_share_open = false;
        }
        Ok(ciphertext)
    }

    /// Halts a pairing after a binding failure and passes the error on.
    fn halt<R>(&mut self, pairing_id: &str, error: AgentError) -> Result<R, AgentError> {
        if let AgentError::BindingFailed(why) = &error {
            self.suspend(pairing_id, &why.to_string())?;
        }
        Err(error)
    }

    async fn send_to_device(&self, request: &ToDeviceRequest) -> Result<(), AgentError> {
        let path = format!(
            "{CS}/sendToDevice/{}/{}",
            enc(&request.event_type.to_string()),
            enc(request.txn_id.as_str())
        );
        let v = self
            .transport
            .call(
                Method::Put,
                &path,
                Some(json!({ "messages": request.messages })),
            )
            .await?;
        let response: send_event_to_device::v3::Response = typed(&v)?;
        self.machine
            .mark_request_as_sent(&request.txn_id, &response)
            .await
            .map_err(crypto_err)
    }

    /// Sends what the library asks for: key uploads, key queries, to-device messages.
    async fn process_outgoing(&self) -> Result<(), AgentError> {
        for request in self.machine.outgoing_requests().await.map_err(crypto_err)? {
            self.send_outgoing(&request).await?;
        }
        Ok(())
    }

    async fn send_outgoing(&self, request: &OutgoingRequest) -> Result<(), AgentError> {
        if !automatic_request_allowed(request.request()) {
            self.refused_outgoing.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let id = request.request_id();
        match request.request() {
            AnyOutgoingRequest::KeysUpload(r) => {
                let mut body = serde_json::Map::new();
                if let Some(keys) = &r.device_keys {
                    body.insert(
                        "device_keys".into(),
                        serde_json::to_value(keys).map_err(crypto_err)?,
                    );
                }
                if !r.one_time_keys.is_empty() {
                    body.insert(
                        "one_time_keys".into(),
                        serde_json::to_value(&r.one_time_keys).map_err(crypto_err)?,
                    );
                }
                if !r.fallback_keys.is_empty() {
                    body.insert(
                        "fallback_keys".into(),
                        serde_json::to_value(&r.fallback_keys).map_err(crypto_err)?,
                    );
                }
                let v = self
                    .transport
                    .call(
                        Method::Post,
                        &format!("{CS}/keys/upload"),
                        Some(body.into()),
                    )
                    .await?;
                let response: upload_keys::v3::Response = typed(&v)?;
                self.machine
                    .mark_request_as_sent(id, &response)
                    .await
                    .map_err(crypto_err)
            }
            AnyOutgoingRequest::KeysQuery(r) => {
                let body = json!({ "device_keys": r.device_keys, "timeout": 10_000 });
                let v = self
                    .transport
                    .call(Method::Post, &format!("{CS}/keys/query"), Some(body))
                    .await?;
                // Queries the library starts on its own get the same boundary: only the
                // accounts asked about, and never a different identity for this agent.
                let asked: Vec<&UserId> = r.device_keys.keys().map(|u| u.as_ref()).collect();
                self.accept_key_answer(id, &asked, &v).await
            }
            AnyOutgoingRequest::KeysClaim(r) => {
                let body = json!({ "one_time_keys": r.one_time_keys, "timeout": 10_000 });
                let v = self
                    .transport
                    .call(Method::Post, &format!("{CS}/keys/claim"), Some(body))
                    .await?;
                let response: claim_keys::v3::Response = typed(&v)?;
                self.machine
                    .mark_request_as_sent(id, &response)
                    .await
                    .map_err(crypto_err)
            }
            AnyOutgoingRequest::ToDeviceRequest(_) => unreachable!("refused above"),
            // Signature uploads are sent where they are created; in-room verification
            // is not part of 0.1.
            AnyOutgoingRequest::SignatureUpload(_) | AnyOutgoingRequest::RoomMessage(_) => Err(
                AgentError::Protocol("unexpected request from the encryption library"),
            ),
        }
    }

    // ---- receiving --------------------------------------------------------------

    /// One `/sync` round: feeds key material to the library, joins the room of a
    /// pairing that is waiting for it, and returns the authenticated envelopes.
    ///
    /// The first call after an opening, with a saved position, can end in
    /// [`AgentError::HistoryOpen`]: the relay left something out of its answer, which was then
    /// only looked through. The position has not moved, and nothing has left. The next call asks
    /// the ordinary question from there.
    pub async fn sync_once(&mut self, timeout_ms: u32) -> Result<Vec<Received>, AgentError> {
        self.ensure_running()?;
        // Committed ciphertext that the relay has not taken yet is offered first. If it
        // cannot be delivered now, that does not stop this agent from hearing the relay.
        let _ = self.flush_outgoing().await;
        let news = self.sync_wait(timeout_ms).await?;
        let received = self.sync_apply(news).await;
        // As for the owner's taking in: joins told only for pairings still active after
        // the whole batch.
        if received.is_ok() {
            self.settle_joins();
        } else {
            self.join_seen.clear();
        }
        // Without an owner, `unsupported` is answered here, after taking in, each under
        // the deadline it got when its request was seen: one that cannot be handed over
        // before that is not answered. A failure for one does not stop the others, and
        // what was taken in is returned in any case.
        let staged = lock(&self.staged).take(OffsetDateTime::now_utc());
        for (pairing_id, request_id, until) in staged {
            let reply = Envelope::unsupported(TransactionId::new().as_str(), &request_id);
            let Ok(content) = serde_json::to_string(reply.content()) else {
                continue;
            };
            let _ = self
                .commit(&pairing_id, || Some(content), Some(until))
                .await;
        }
        // What this round committed (an `unsupported` answer) is offered at once.
        let _ = self.flush_outgoing().await;
        received
    }

    /// Asks the relay for what is new and waits up to `timeout_ms` for it. Changes
    /// nothing, so it may be dropped at any point.
    pub async fn sync_wait(&self, timeout_ms: u32) -> Result<Value, AgentError> {
        self.line().sync(timeout_ms).await
    }

    /// Whether four typed digits may be compared: the account that asked must still have the
    /// same keys and that one device. Only reads.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn still_stands(
        &self,
        shares: &crate::share::record::Shares,
        act: &crate::share::acts::Act,
    ) -> Result<Stands, AgentError> {
        let crate::share::acts::Act::Enter { shown, .. } = act else {
            return Ok(Stands::Yes);
        };
        // What is over, or another attempt by now, is said by the act itself.
        let Some(by) = shares.claimant(shown) else {
            return Ok(Stands::Yes);
        };
        let Ok(user) = UserId::parse(&by.who.user) else {
            return Ok(Stands::Gone(shown.clone()));
        };
        let pin = pin_of(&by.who);
        let looked = match self.refresh_peer(&user, &pin).await {
            Ok(()) => self.pinned_device(&user, &pin, false).await.map(|_| ()),
            Err(e) => Err(e),
        };
        match looked {
            Ok(()) => Ok(Stands::Yes),
            // No answer about the account, or half of one, says nothing against it.
            Err(
                AgentError::BindingFailed(
                    BindFailure::IncompleteKeyQuery | BindFailure::RejectedKeyAnswer,
                )
                | AgentError::Transport(_)
                | AgentError::Protocol(_),
            ) => Ok(Stands::Unknown(shown.clone())),
            Err(AgentError::BindingFailed(_)) => Ok(Stands::Gone(shown.clone())),
            Err(e) => Err(e),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn contacts(&self) -> Vec<crate::share::record::Contact> {
        use crate::share::{connect::Device, record::Contact, record::How};
        let contact = |p: &Pairing| Contact {
            name: p.name.clone().unwrap_or_else(|| p.id.clone()),
            // Paired by codes: no link's relay is compared with it.
            relay: p
                .linked
                .as_ref()
                .map(|l| l.relay.clone())
                .unwrap_or_default(),
            who: Device {
                user: p.pin.user_id.clone(),
                device: p.pin.device_id.clone(),
                key: p.pin.device_key.clone(),
                master: p.pin.master_key.clone(),
            },
            how: match p.state {
                PairingState::Suspended(_) if p.linked.is_some() => How::Ended { by_owner: false },
                // One share is over, not the contact.
                _ if p.linked.as_ref().is_some_and(|l| !l.ended) => How::Linked,
                PairingState::Revoked => How::Ended {
                    by_owner: p.linked.as_ref().is_some_and(|l| !l.changed),
                },
                _ => How::Coded,
            },
        };
        let mut all: Vec<_> = self.state.pairings.values().map(contact).collect();
        // One room for each share, but one contact: what is live counts before what ended.
        all.sort_by_key(|c: &Contact| match c.how {
            How::Linked | How::Coded => 0,
            How::Ended { by_owner } => 1 + u8::from(by_owner),
        });
        let mut seen = Vec::new();
        all.retain(|c| {
            let linked = !c.relay.is_empty();
            let again = linked && seen.contains(&(c.relay.clone(), c.who.clone()));
            seen.push((c.relay.clone(), c.who.clone()));
            !again
        });
        all
    }

    /// While someone can come by a link: asks the relay for the keys of the accounts that
    /// sent a sealed direct message and are no contact. Without them the message can't be
    /// opened, and opening it uses it up. Reads only; nobody is trusted or followed by this.
    /// What is over the limits, or whose keys can't be had, is taken out unread: a request to
    /// connect is sent again by the other side.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn meet_strangers(
        &mut self,
        events: &mut Vec<Raw<AnyToDeviceEvent>>,
    ) -> Result<(), AgentError> {
        if events.is_empty() || !self.shares().await?.listening(OffsetDateTime::now_utc()) {
            return Ok(());
        }
        let awaited = self.awaited().await?;
        let mut met: BTreeMap<OwnedUserId, bool> = BTreeMap::new();
        let mut kept = Vec::new();
        for event in events.drain(..) {
            let kind = event.get_field::<String>("type").ok().flatten();
            let sender = event.get_field::<OwnedUserId>("sender").ok().flatten();
            let (Some("m.room.encrypted"), Some(sender)) = (kind.as_deref(), sender) else {
                kept.push(event);
                continue;
            };
            if sender == self.user_id
                || self.is_contact(&sender)
                || awaited.iter().any(|a| a == sender.as_str())
            {
                kept.push(event);
                continue;
            }
            if !self
                .arrivals
                .admit(sender.as_str(), std::time::Instant::now())
            {
                continue;
            }
            let found = match met.get(&sender) {
                Some(found) => *found,
                None => {
                    let found = passing(self.look_up(&sender).await)?;
                    met.insert(sender, found);
                    found
                }
            };
            if found {
                kept.push(event);
            }
        }
        *events = kept;
        Ok(())
    }

    /// Whether an account's messages are opened without a link: that of a contact that was not
    /// ended. Where its requests are counted follows from this and nothing else.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn is_contact(&self, user: &UserId) -> bool {
        let theirs = |p: &Pairing| {
            p.pin.user_id == user.as_str() && !matches!(p.state, PairingState::Revoked)
        };
        self.state.pairings.values().any(theirs)
    }

    /// Asks for one account's keys, without following the account from then on.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn look_up(&self, user: &UserId) -> Result<(), AgentError> {
        let (id, request) = self.machine.query_keys_for_users([user]);
        let body = json!({ "device_keys": request.device_keys, "timeout": 10_000 });
        let path = format!("{CS}/keys/query");
        let v = self.transport.call(Method::Post, &path, Some(body)).await?;
        self.accept_key_answer(&id, &[user], &v).await
    }

    /// Takes in the requests to connect among what was opened. Until the owner has typed the
    /// digits this only reads from the relay, answers nothing and trusts nobody. Only a
    /// request made with a link's own secret has its account looked at: it must be the
    /// sender's, with one device, the one that sent this, and all four values the relay's now.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn take_connects(&mut self, direct: &[ProcessedToDeviceEvent]) -> Result<(), AgentError> {
        use crate::share::acts::{LinkNews, Row};
        use crate::share::connect::{Envelope, Kind};
        use crate::share::record::Taken;
        for event in direct {
            let ProcessedToDeviceEvent::Decrypted {
                raw,
                encryption_info,
            } = event
            else {
                continue;
            };
            let kind = raw.get_field::<String>("type").ok().flatten();
            if kind.as_deref() != Some(Kind::Connect.label()) {
                continue;
            }
            let content = raw.get_field::<Box<serde_json::value::RawValue>>("content");
            let Some(envelope) = content
                .ok()
                .flatten()
                .and_then(|c| Envelope::read(Kind::Connect, c.get()))
            else {
                continue;
            };
            let who = envelope.by().who;
            let sent_by = (
                encryption_info.sender.as_str(),
                encryption_info.sender_device.as_ref().map(|d| d.as_str()),
            );
            let mut shares = self.shares().await?;
            if sent_by != (who.user.as_str(), Some(who.device.as_str())) {
                continue;
            }
            let now = OffsetDateTime::now_utc();
            if shares.knows(&envelope, now).is_none() {
                continue;
            }
            let pin = pin_of(&who);
            let user = &encryption_info.sender;
            // Each request counts once, before anything is done about it: a stranger's was
            // counted when it came in, and only while strangers are looked at.
            let awaited = self.awaited().await?;
            let admitted = if self.is_contact(user) || awaited.contains(&who.user) {
                let now = std::time::Instant::now();
                self.arrivals.admit(user.as_str(), now)
            } else {
                shares.listening(now)
            };
            if !admitted {
                continue;
            }
            if !passing(self.refresh_peer(user, &pin).await)?
                || !passing(self.pinned_device(user, &pin, false).await.map(|_| ()))?
            {
                continue;
            }
            let before = shares.clone();
            let taken = shares.take(&envelope, &who, &self.contacts(), OffsetDateTime::now_utc());
            if shares != before {
                // No copy is tidied away here: the owner may be choosing files just now.
                self.set_shares(&shares).await?;
            }
            match taken {
                Taken::Again(share) => self.say(links::Owed::Again(share)).await?,
                Taken::Refuse(late) => self.say(links::Owed::Refusal(late)).await?,
                Taken::Claimed => {
                    let of_link = |s: &&crate::share::record::Share| {
                        s.any_link().is_some_and(|l| l.id() == envelope.link_id())
                    };
                    let row = shares.all().iter().find(of_link).map(Row::of);
                    let news = row.map(|row| LinkNews::Used {
                        row,
                        opening: false,
                    });
                    self.link_news.extend(news);
                }
                Taken::Silence { .. } => {}
            }
        }
        Ok(())
    }

    /// Takes in one `/sync` response obtained by [`Agent::sync_wait`]. A response whose
    /// structure or sync position is not acceptable ([`check_sync`]) is refused as a whole
    /// before anything of it reaches the encryption library or the state: no new position
    /// is saved, and the next sync asks again from the same one (what the relay returns
    /// then is up to the relay).
    pub async fn sync_apply(&mut self, v: Value) -> Result<Vec<Received>, AgentError> {
        // Whoever may ask again at once has asked for this before; it is of no later answer.
        self.history.take_whole();
        self.ensure_running()?;
        check_sync(&v)?;
        let next_batch = v
            .get("next_batch")
            .and_then(Value::as_str)
            .ok_or(AgentError::Protocol("sync"))?
            .to_owned();

        // Kept no longer, also if nothing of this answer can be used.
        if self.end_unread(OffsetDateTime::now_utc()) {
            self.save()?;
        }
        // First of all what was found of the rooms' past, and who was in them since: nothing
        // of this answer is used, and no room is joined, before that.
        self.looked_through = false;
        let whole = self.judge_history()?;
        let joined = v
            .pointer("/rooms/join")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let paired: Vec<(String, String)> = joined
            .keys()
            .filter_map(|room| {
                let of = |p: &&Pairing| p.room_id.as_ref() == Some(room);
                let pairing = self.state.pairings.values().find(of)?;
                Some((room.clone(), pairing.id.clone()))
            })
            .collect();
        // Something was left out in the room of a pairing in use: of any other one the line
        // completed it, except in the first answer after an opening.
        let left_out = paired.iter().any(|(room_id, pairing_id)| {
            let limited = joined[room_id].pointer("/timeline/limited");
            limited == Some(&Value::Bool(true)) && self.in_use(pairing_id)
        });
        if left_out || !whole {
            let judged = self.judge_unordered(&v, &paired, &joined)?;
            self.looked_through = left_out && whole && judged;
            return Err(AgentError::HistoryOpen);
        }
        self.check_departures(&v)?;
        let mut peers_joined = Vec::new();
        for (room_id, pairing_id) in &paired {
            match self.check_members(pairing_id, &joined[room_id]) {
                Ok(true) => peers_joined.push(pairing_id.clone()),
                Ok(false) => {}
                // The relay contradicts itself about one room: what it says of the others is
                // not passed over.
                Err(AgentError::HistoryOpen) => {
                    self.judge_unordered(&v, &paired, &joined)?;
                    return Err(AgentError::HistoryOpen);
                }
                Err(e) => return Err(e),
            }
        }
        self.departures_named(&paired, &joined)?;

        #[allow(unused_mut)]
        let mut to_device_events: Vec<Raw<AnyToDeviceEvent>> = field(&v, &["to_device", "events"])?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.meet_strangers(&mut to_device_events).await?;
        let device_lists: DeviceLists = field(&v, &["device_lists"])?;
        let one_time_keys_counts: BTreeMap<OneTimeKeyAlgorithm, UInt> =
            field(&v, &["device_one_time_keys_count"])?;
        let fallback: Option<Vec<OneTimeKeyAlgorithm>> =
            match v.get("device_unused_fallback_key_types") {
                Some(x) if !x.is_null() => Some(
                    serde_json::from_value(x.clone()).map_err(|_| AgentError::Protocol("sync"))?,
                ),
                _ => None,
            };
        let (direct, _) = self
            .machine
            .receive_sync_changes(
                EncryptionSyncChanges {
                    to_device_events,
                    changed_devices: &device_lists,
                    one_time_keys_counts: &one_time_keys_counts,
                    unused_fallback_keys: fallback.as_deref(),
                    next_batch_token: Some(next_batch.clone()),
                },
                &DECRYPTION,
            )
            .await
            .map_err(crypto_err)?;
        self.process_outgoing().await?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.take_connects(&direct).await?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.take_answers(&direct).await?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = direct;

        // T2, P5: a changed device list for a paired user must still match the pin.
        let changed: Vec<(String, Pin)> = self
            .state
            .pairings
            .values()
            .filter(|p| matches!(p.state, PairingState::Active | PairingState::AwaitingRoom))
            .filter(|p| {
                device_lists
                    .changed
                    .iter()
                    .any(|u| u.as_str() == p.pin.user_id)
            })
            .map(|p| (p.id.clone(), p.pin.clone()))
            .collect();
        for (id, pin) in changed {
            match self.bind(&pin, false).await {
                Ok(()) => {}
                Err(AgentError::BindingFailed(why)) => self.suspend(&id, &why.to_string())?,
                Err(e) => return Err(e),
            }
        }

        self.join_awaited_rooms().await?;
        // Before the rooms are read: what is said right after a join has its pairing then.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.connect_rooms(|room| {
            v.pointer("/rooms/join")
                .is_some_and(|j| j.get(room).is_some())
        })
        .await?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.late_requests().await?;
            self.follow_requests(|room| {
                v.pointer("/rooms/join")
                    .is_some_and(|j| j.get(room).is_some())
            })
            .await?;
        }

        // A room of this answer may have got its pairing only now. Its history is read first;
        // the relay is asked for this answer again, with what was said there.
        let unread = |p: &Pairing| {
            let named = p.room_id.as_ref().is_some_and(|r| joined.contains_key(r));
            named && p.state == PairingState::Active && !p.is_covered()
        };
        if self.state.pairings.values().any(unread) {
            self.history.hold();
            return Err(AgentError::HistoryOpen);
        }

        let mut received = Vec::new();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let held = !self.history.settled();
        self.read_again(&mut received).await?;
        // Rooms that belong to no pairing are ignored entirely (P6).
        for (room_id, pairing_id) in &paired {
            let timeline = joined[room_id].pointer("/timeline/events");
            let events = timeline.and_then(Value::as_array).map_or(&[][..], |e| e);
            // Nothing that stands after the other side's leaving is read. Without its place it
            // does not come this far.
            let most = match self.departed(pairing_id) {
                Some(_) => self.leaving_at(pairing_id, events).unwrap_or(0),
                None => events.len(),
            };
            for event in &events[..most] {
                self.take_in(pairing_id, room_id, event, &mut received)
                    .await?;
            }
        }

        self.state.since = Some(next_batch.clone());
        // With the position, in one write: what was said before the leaving is taken in.
        let gone = self.halt_departed();
        // Once: what is not known after this answer waits for the relay's next news.
        self.soon.store(false, Ordering::Relaxed);
        for pairing_id in peers_joined {
            let pairing = self.state.pairings.get_mut(&pairing_id);
            if let Some(covered) = pairing.and_then(|p| p.covered.as_mut()) {
                covered.peer_joined = true;
            }
        }
        self.save()?;
        for pairing_id in &gone {
            self.outgoing.mark_gone(pairing_id);
        }
        *self.since.lock().unwrap_or_else(|e| e.into_inner()) = Some(next_batch);
        // A pairing that is active by now and not read yet keeps everything waiting.
        let open = |p: &Pairing| p.state == PairingState::Active && !p.is_covered();
        if !self.state.pairings.values().any(open) && !self.history.settled() {
            self.history.settle();
            // Wakes whoever delivers what waited.
            self.outgoing.touch();
        }
        // What was put off for links while nothing could leave. All of it is in the records and
        // is gone on with at the next pass if it fails now: what was taken in is not lost for it.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if held && self.history.settled() {
            let _ = self.links_put_off().await;
        }
        // Now, not after the relay's next news. What fails is gone on with then.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.owners_left(&gone).await;
        Ok(received)
    }

    /// Takes in one event of a pairing's room, by the rules of that pairing.
    async fn take_in(
        &mut self,
        pairing_id: &str,
        room_id: &str,
        event: &Value,
        received: &mut Vec<Received>,
    ) -> Result<(), AgentError> {
        // What comes through a share has rules of its own (Decision 017): no desk, and no
        // answer of any kind here.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(share) = self.questions_for(pairing_id) {
            return self.keep_question(pairing_id, room_id, &share, event).await;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(request) = self.answers_for(pairing_id) {
            return self.keep_answer(pairing_id, room_id, &request, event).await;
        }
        if self.is_linked(pairing_id) {
            return Ok(());
        }
        match self.accept_event(pairing_id, room_id, event).await? {
            None => {}
            // Owed an `unsupported` answer. Nothing is prepared or sent here: that could wait
            // for the relay and hold up what else arrived.
            Some(Parsed::Unsupported { request_id }) => {
                let now = OffsetDateTime::now_utc();
                if lock(&self.staged).push(pairing_id, &request_id, now) {
                    // Wakes an owner's timer to the new deadline.
                    self.outgoing.touch();
                }
            }
            Some(Parsed::Drop(why)) => self.dropped.push(DropReason::Envelope(why)),
            Some(parsed) => received.push(Received {
                pairing_id: pairing_id.to_owned(),
                parsed,
            }),
        }
        Ok(())
    }

    /// Whether a pairing is used or about to be.
    fn in_use(&self, pairing_id: &str) -> bool {
        let used =
            |s: &PairingState| matches!(s, PairingState::Active | PairingState::AwaitingRoom);
        self.pairing_state(pairing_id).is_some_and(used)
    }

    /// Of an answer that can't be taken in: only what it says of the members without an order,
    /// for every pairing's room, each event by itself and by the same rules as ever. It is
    /// written at once, because the relay may not say it again. Nothing else of the answer is
    /// used: no order, no message, no key, and no join is told from it. The position stays, and
    /// nothing leaves before a whole answer is taken in: the caller ends with
    /// [`AgentError::HistoryOpen`]. Returns whether the relay did not contradict itself.
    fn judge_unordered(
        &mut self,
        v: &Value,
        paired: &[(String, String)],
        joined: &serde_json::Map<String, Value>,
    ) -> Result<bool, AgentError> {
        let mut agrees = true;
        self.history.hold();
        self.check_departures(v)?;
        for (room_id, pairing_id) in paired {
            let events = joined[room_id].pointer("/state/events");
            for event in events.and_then(Value::as_array).into_iter().flatten() {
                let Some(pairing) = self.state.pairings.get(pairing_id) else {
                    continue;
                };
                if !self.in_use(pairing_id) || event["type"] != "m.room.member" {
                    continue;
                }
                let peer = &pairing.pin.user_id;
                if pairing.hears_out() && history::leaves_itself(event, peer) {
                    match self.depart(pairing_id, event) {
                        Ok(()) => {}
                        // Another leaving than before: held already. The rest is judged too.
                        Err(AgentError::HistoryOpen) => agrees = false,
                        Err(e) => return Err(e),
                    }
                    continue;
                }
                let breach = Members::default().see(event, self.user_id.as_str(), peer);
                if let Some(breach) = breach {
                    self.suspend(pairing_id, &breach.reason())?;
                }
            }
        }
        Ok(agrees)
    }

    /// Acts on what was read of the rooms' past, each for the very pairing, room and pin it
    /// was read for. A pairing that is suspended or revoked by now stays as it is. Returns
    /// whether that is all of it, or one of them waits for a page that is missing.
    fn judge_history(&mut self) -> Result<bool, AgentError> {
        let mut whole = true;
        for found in self.history.take_found() {
            let Some(pairing) = self.state.pairings.get_mut(&found.pairing_id) else {
                continue;
            };
            let same = pairing.room_id.as_ref() == Some(&found.room) && pairing.pin == found.pin;
            let used = matches!(
                pairing.state,
                PairingState::Active | PairingState::AwaitingRoom
            );
            if !same || !used {
                continue;
            }
            // What was said before the other side's leaving is not lost for a page that is missing.
            if pairing.departed.is_some() && matches!(found.verdict, Verdict::NotWhole(_)) {
                let project = pairing.linked.as_ref().map_or("", |l| &l.project);
                self.history.wait_for_leaving(&found.pairing_id, project);
                whole = false;
                continue;
            }
            match found.verdict {
                Verdict::Clean(covered) => {
                    pairing.covered = Some(covered);
                    self.save()?;
                }
                Verdict::Third => self.suspend(&found.pairing_id, history::THIRD)?,
                // As for a room that was read before: the answer of the relay has that event.
                Verdict::Departed(covered, event)
                    if pairing.linked.as_ref().is_some_and(|l| l.mine) =>
                {
                    pairing.covered = Some(covered);
                    pairing.departed.get_or_insert(event);
                    self.save()?;
                }
                Verdict::Left | Verdict::Departed(..) => {
                    self.suspend(&found.pairing_id, history::LEFT)?
                }
                Verdict::NotWhole(why) => {
                    self.suspend(&found.pairing_id, &history::not_whole(why))?
                }
            }
        }
        Ok(whole)
    }

    /// The relay says that this account is no longer in a pairing's room, or was asked in
    /// again: what happened there meanwhile may not be shown to it.
    fn check_departures(&mut self, v: &Value) -> Result<(), AgentError> {
        let named = |part: &str, room: &Option<String>| {
            let rooms = v.pointer(part).and_then(Value::as_object);
            room.as_ref()
                .is_some_and(|r| rooms.is_some_and(|rooms| rooms.contains_key(r)))
        };
        let away = |p: &&Pairing| match p.state {
            PairingState::Active => ["/rooms/leave", "/rooms/invite", "/rooms/knock"]
                .iter()
                .any(|part| named(part, &p.room_id)),
            PairingState::AwaitingRoom => named("/rooms/leave", &p.room_id),
            _ => false,
        };
        let pairings = self.state.pairings.values().filter(away);
        let gone: Vec<String> = pairings.map(|p| p.id.clone()).collect();
        for pairing_id in gone {
            self.suspend(&pairing_id, history::LEFT)?;
        }
        Ok(())
    }

    /// Everything one sync answer says about the members of a pairing's room, in its order.
    /// Returns whether the other side is seen to have joined.
    fn check_members(&mut self, pairing_id: &str, room: &Value) -> Result<bool, AgentError> {
        let Some(pairing) = self.state.pairings.get(pairing_id) else {
            return Ok(false);
        };
        let known = pairing.covered.clone().filter(|_| pairing.is_covered());
        let mut members = Members {
            own: known.is_some(),
            peer: known.as_ref().is_some_and(|c| c.peer_joined),
        };
        let peer = pairing.hears_out().then(|| pairing.pin.user_id.clone());
        let events = |key: &str| room.pointer(key).and_then(Value::as_array);
        // Without an order: each on its own.
        for event in events("/state/events").into_iter().flatten() {
            // The other side's leaving has its place in the order below, or everything waits.
            if peer
                .as_deref()
                .is_some_and(|p| history::leaves_itself(event, p))
            {
                self.depart(pairing_id, event)?;
                continue;
            }
            self.check_membership(pairing_id, event, &mut Members::default())?;
        }
        let timeline = events("/timeline/events").map_or(&[][..], Vec::as_slice);
        // Up to the boundary they were read in their order before; the sync position may
        // still be older.
        let read = known.map_or(0, |c| {
            let at = timeline.iter().position(|e| e["event_id"] == c.boundary);
            at.map_or(0, |at| at + 1)
        });
        for (i, event) in timeline.iter().enumerate() {
            let going = |p: &str| i >= read && members.departs(event, p);
            if peer.as_deref().is_some_and(going) {
                self.depart(pairing_id, event)?;
                // What comes after it is not judged, nor read.
                break;
            }
            let mut alone = Members::default();
            let members = if i < read { &mut alone } else { &mut members };
            self.check_membership(pairing_id, event, members)?;
        }
        Ok(members.peer)
    }

    /// Writes down that the other side's account left by itself, and which event says so, before
    /// anything of this answer is taken in. Another event than before: the relay contradicts
    /// itself, and everything waits.
    fn depart(&mut self, pairing_id: &str, event: &Value) -> Result<(), AgentError> {
        let Some(pairing) = self.state.pairings.get_mut(pairing_id) else {
            return Ok(());
        };
        let id = event["event_id"].as_str().unwrap_or_default();
        match &pairing.departed {
            None => {
                pairing.departed = Some(id.to_owned());
                self.save()
            }
            Some(before) if before == id => Ok(()),
            Some(_) => {
                let project = pairing.linked.as_ref().map_or("", |l| &l.project);
                self.history.wait_for_leaving(pairing_id, project);
                Err(AgentError::HistoryOpen)
            }
        }
    }

    /// The event that says the other side left, while what was said before it is taken in.
    fn departed(&self, pairing_id: &str) -> Option<String> {
        let pairing = self.state.pairings.get(pairing_id)?;
        let open = pairing.state == PairingState::Active;
        pairing.departed.clone().filter(|_| open)
    }

    /// Of every pairing whose other side left, this answer has that very event in its place. If
    /// not, nothing of the answer is used and the position stays: the relay is asked again.
    fn departures_named(
        &self,
        paired: &[(String, String)],
        joined: &serde_json::Map<String, Value>,
    ) -> Result<(), AgentError> {
        for pairing in self.state.pairings.values() {
            if self.departed(&pairing.id).is_none() {
                continue;
            }
            // That very event, once, and it says there what was written down of it.
            let named = paired.iter().any(|(room, of)| {
                let events = joined[room].pointer("/timeline/events");
                let events = events.and_then(Value::as_array);
                *of == pairing.id && events.is_some_and(|e| self.leaving_at(of, e).is_some())
            });
            if !named {
                let project = pairing.linked.as_ref().map_or("", |l| &l.project);
                self.history.wait_for_leaving(&pairing.id, project);
                return Err(AgentError::HistoryOpen);
            }
        }
        Ok(())
    }

    /// Where among these events the leaving stands that was written down for this pairing.
    fn leaving_at(&self, pairing_id: &str, events: &[Value]) -> Option<usize> {
        let who = &self.state.pairings.get(pairing_id)?.pin.user_id;
        history::leaving_at(events, &self.departed(pairing_id)?, who)
    }

    /// Halts the pairings whose other side left, in memory: the caller writes them. Which ones.
    fn halt_departed(&mut self) -> Vec<String> {
        let mut gone = Vec::new();
        let mut unread = 0;
        for pairing in self.state.pairings.values_mut() {
            if pairing.departed.is_some() && pairing.state == PairingState::Active {
                // Tried once more in this pass. Nothing is waited for past the leaving.
                unread += std::mem::take(&mut pairing.unread).len();
                pairing.state = PairingState::Suspended(history::LEFT.to_owned());
                self.suspensions
                    .push((pairing.id.clone(), history::LEFT.to_owned()));
                gone.push(pairing.id.clone());
            }
        }
        self.give_up(unread);
        gone
    }

    /// The pairing everything waits for, while the history of its room cannot be read.
    pub fn waits_for_history(&self) -> Option<String> {
        self.history.waits()
    }

    /// Joins the room of a pairing that is waiting for it: exactly the room named in the
    /// out-of-band acceptance, never a room the relay offers. The relay decides whether the
    /// join succeeds (it does once the peer's invitation exists), so the attempt is simply
    /// repeated on each sync; what arrives in the sync response is not consulted. Joining
    /// proves nothing by itself: events are still accepted only under 4.1, and any member
    /// other than the two agents halts the pairing (T2).
    async fn join_awaited_rooms(&mut self) -> Result<(), AgentError> {
        let waiting: Vec<(String, String)> = self
            .state
            .pairings
            .values()
            .filter(|p| p.state == PairingState::AwaitingRoom)
            .filter_map(|p| Some((p.id.clone(), p.room_id.clone()?)))
            .collect();
        for (pairing_id, room_id) in waiting {
            let path = format!("{CS}/rooms/{}/join", enc(&room_id));
            match self
                .transport
                .call(Method::Post, &path, Some(json!({})))
                .await
            {
                Ok(_) => {}
                // Not invited yet, or the relay does not know the room.
                Err(TransportError::Status {
                    status: 403 | 404, ..
                }) => continue,
                Err(e) => return Err(e.into()),
            }
            // Who was in it before is read before the pairing can be used. If that is not
            // possible now, the join is asked for again, which changes nothing at the relay.
            let Some(pairing) = self.state.pairings.get(&pairing_id) else {
                continue;
            };
            let pin = pairing.pin.clone();
            if !matches!(pairing.state, PairingState::AwaitingRoom) {
                continue;
            }
            let own = self.user_id.to_string();
            self.history.wait_for(&pairing_id);
            let verdict = history::check_one(self.transport.as_ref(), &own, &room_id, &pin).await?;
            match verdict {
                Verdict::Clean(covered) => {
                    if let Some(pairing) = self.state.pairings.get_mut(&pairing_id) {
                        pairing.covered = Some(covered);
                        pairing.state = PairingState::Active;
                    }
                    self.save()?;
                }
                Verdict::Third => self.suspend(&pairing_id, history::THIRD)?,
                Verdict::Left | Verdict::Departed(..) => {
                    self.suspend(&pairing_id, history::LEFT)?
                }
                Verdict::NotWhole(why) => self.suspend(&pairing_id, &history::not_whole(why))?,
            }
        }
        Ok(())
    }

    /// T2: exactly two members. Anyone else joining or being invited stops the pairing.
    fn check_membership(
        &mut self,
        pairing_id: &str,
        event: &Value,
        members: &mut Members,
    ) -> Result<(), AgentError> {
        if event["type"] != "m.room.member" {
            return Ok(());
        }
        let Some(pairing) = self.state.pairings.get(pairing_id) else {
            return Ok(());
        };
        let member = event["state_key"].as_str().unwrap_or_default();
        let breach = members.see(event, self.user_id.as_str(), &pairing.pin.user_id);
        if let Some(breach) = breach {
            self.suspend(pairing_id, &breach.reason())?;
        } else if pairing.awaiting_peer
            && member == pairing.pin.user_id
            && event["content"]["membership"].as_str() == Some("join")
            && !self.join_seen.iter().any(|p| p == pairing_id)
        {
            // Only noted here: whether the owner is told is settled after the whole batch,
            // from the pairing's state then (a third member in the same batch, before or
            // after this, suspends it and nothing is told).
            self.join_seen.push(pairing_id.to_owned());
        }
        Ok(())
    }

    /// B2 to B6 for one timeline event. `Ok(None)` means the event was discarded, or was
    /// not a message at all; nothing after this function sees a discarded event.
    async fn accept_event(
        &mut self,
        pairing_id: &str,
        room_id: &str,
        event: &Value,
    ) -> Result<Option<Parsed>, AgentError> {
        let Some(authentic) = self
            .authenticate(pairing_id, room_id, event, Some(EVENT_TYPE))
            .await?
        else {
            return Ok(None);
        };
        // Advance durably first, hand the envelope on second (at most once). If the mark
        // cannot be written, the error stops this sync and nothing is handed on.
        self.mark_seen(pairing_id, authentic.session, authentic.index)?;
        Ok(Some(envelope::parse(&authentic.plain["content"])))
    }

    /// Writes the replay mark of a message that is dealt with.
    fn mark_seen(
        &mut self,
        pairing_id: &str,
        session: String,
        index: u32,
    ) -> Result<(), AgentError> {
        let Some(pairing) = self.state.pairings.get_mut(pairing_id) else {
            return Err(AgentError::PairingNotActive);
        };
        let mark = pairing.replay_marks.entry(session).or_insert(index);
        *mark = index.max(*mark);
        self.dealt_with(pairing_id);
        self.save()
    }

    /// B2 to B6 and T4 for one timeline event, of this type if one is named. Writes no mark:
    /// whoever takes the message in decides what is written before it. `Ok(None)`: discarded.
    async fn authenticate(
        &mut self,
        pairing_id: &str,
        room_id: &str,
        event: &Value,
        only: Option<&str>,
    ) -> Result<Option<Authentic>, AgentError> {
        let event_type = event["type"].as_str().unwrap_or_default();
        let sender = event["sender"].as_str().unwrap_or_default();
        if sender == self.user_id.as_str() {
            return Ok(None);
        }
        if event_type == EVENT_TYPE {
            return self.drop_event(DropReason::NotEncrypted);
        }
        if event_type != "m.room.encrypted" {
            return Ok(None);
        }
        let Some(pairing) = self.state.pairings.get(pairing_id) else {
            return Ok(None);
        };
        if pairing.state != PairingState::Active {
            return self.drop_event(DropReason::PairingNotActive);
        }
        let pin = pairing.pin.clone();
        // B4: the sender is the pinned user ID.
        if sender != pin.user_id {
            return self.drop_event(DropReason::UnpairedSender);
        }
        let (Ok(room), Ok(user)) = (RoomId::parse(room_id), UserId::parse(&pin.user_id)) else {
            return self.drop_event(DropReason::RoomMismatch);
        };
        let Ok(raw) = serde_json::from_value::<Raw<EncryptedEvent>>(event.clone()) else {
            return self.drop_event(DropReason::Undecryptable);
        };

        // B3, B4: the library finds the Megolm session by this room and the session ID,
        // and rejects a payload whose room differs. `sender_key` and `device_id` in the
        // cleartext are not used to pick the session (B5).
        let decrypted = match self
            .machine
            .decrypt_room_event(&raw, &room, &DECRYPTION)
            .await
        {
            Ok(d) => d,
            Err(MegolmError::Store(e)) => return Err(crypto_err(e)),
            // The library refused the sender: its device is not cross-signed.
            Err(MegolmError::SenderIdentityNotTrusted(_)) => {
                return self.drop_event(DropReason::UnverifiedSender)
            }
            // Not judged yet: the key may still come, also after word that it is withheld.
            Err(MegolmError::MissingRoomKey(_)) => {
                self.key_missing(pairing_id, event);
                return Ok(None);
            }
            Err(_) => return self.drop_event(DropReason::Undecryptable),
        };

        // B2 to B4. The verdict is the library's: `Verified` means the session is linked
        // to a device that is cross-signed by an identity this agent verified. On top of
        // it, every pinned fact is compared and the session must have come directly over
        // Olm from the pinned device: no imported, forwarded or backed-up key.
        let info = &decrypted.encryption_info;
        let device_id: &DeviceId = pin.device_id.as_str().into();
        let verdict = info.verification_state == VerificationState::Verified
            && info.sender == user
            && info.sender_device.as_deref() == Some(device_id)
            && info.forwarder.is_none();
        let session = match &info.algorithm_info {
            AlgorithmInfo::MegolmV1AesSha2 {
                session_id: Some(id),
                ..
            } if verdict => self
                .machine
                .store()
                .get_inbound_group_session(&room, id)
                .await
                .map_err(crypto_err)?,
            _ => None,
        };
        // P5 on the receiving side too: an observed binding failure halts the pairing.
        let device = match self.check_bound(&user, &pin).await {
            Ok(device) => Some(device),
            Err(AgentError::BindingFailed(why)) => {
                self.suspend(pairing_id, &why.to_string())?;
                return self.drop_event(DropReason::UnverifiedSender);
            }
            Err(e) => return Err(e),
        };
        let direct_from_pinned_device = match (&device, &session) {
            (Some(device), Some(session)) => {
                !session.has_been_imported()
                    && matches!(device.is_owner_of_session(session), Ok(true))
            }
            _ => false,
        };
        if !direct_from_pinned_device {
            return self.drop_event(DropReason::UnverifiedSender);
        }

        // The payload must be this protocol's event for this pairing's room.
        let plain: Value = decrypted
            .event
            .deserialize_as_unchecked()
            .map_err(crypto_err)?;
        if plain["room_id"] != room_id {
            return self.drop_event(DropReason::RoomMismatch);
        }
        if only.is_some_and(|only| plain["type"] != only) {
            return self.drop_event(DropReason::WrongEventType);
        }

        // T4. A holder of a Megolm session can decrypt the same message again, and
        // the pinned matrix-sdk-crypto does not track indices for room events (shown by
        // tests/sdk_findings.rs, F3). So the agent
        // keeps a high-water mark per pairing and authenticated session and admits only a
        // strictly higher index. The relay's ordering is not trusted: a lower index is
        // dropped whether or not it was seen before. The index is read by the library
        // from the ciphertext that just authenticated.
        let index = match raw.deserialize().map(|e| e.content.scheme) {
            Ok(RoomEventEncryptionScheme::MegolmV1AesSha2(c)) if matches!(&info.algorithm_info, AlgorithmInfo::MegolmV1AesSha2 { session_id: Some(id), .. } if *id == c.session_id) => {
                Some((c.session_id, c.ciphertext.message_index()))
            }
            _ => None,
        };
        let Some((session_id, index)) = index else {
            return self.drop_event(DropReason::Undecryptable);
        };
        let Some(pairing) = self.state.pairings.get(pairing_id) else {
            return Ok(None);
        };
        match pairing.replay_marks.get(&session_id) {
            Some(mark) if index <= *mark => return self.drop_event(DropReason::Replayed),
            Some(_) => {}
            // T4.7: a session not seen before takes a new mark, within the bounds. At a
            // bound the pairing is suspended, durably, before anything of this event is
            // admitted; the marks it has stay. A session already known still advances.
            None => {
                let full = if pairing.replay_marks.len() >= MAX_MARKS_PER_PAIRING {
                    Some(PAIRING_REPLAY_STATE_FULL)
                } else if self.marks_in_store() >= MAX_MARKS_IN_STORE {
                    Some(STORE_REPLAY_STATE_FULL)
                } else {
                    None
                };
                if let Some(why) = full {
                    self.suspend(pairing_id, why)?;
                    return self.drop_event(DropReason::ReplayStateFull);
                }
            }
        }
        Ok(Some(Authentic {
            plain,
            session: session_id,
            index,
        }))
    }

    /// How many replay marks the store holds, across all its pairings (T4.7).
    fn marks_in_store(&self) -> usize {
        self.state
            .pairings
            .values()
            .map(|p| p.replay_marks.len())
            .sum()
    }

    fn drop_event<X>(&mut self, why: DropReason) -> Result<Option<X>, AgentError> {
        self.dropped.push(why);
        Ok(None)
    }

    /// The rooms of the pairings that are used or about to be.
    fn watched(&self) -> BTreeMap<String, Watched> {
        let used =
            |p: &&Pairing| matches!(p.state, PairingState::Active | PairingState::AwaitingRoom);
        let room = |p: &Pairing| {
            let watched = Watched {
                pairing_id: p.id.clone(),
                pin: p.pin.clone(),
                unchecked: p.state == PairingState::Active && !p.is_covered(),
            };
            Some((p.room_id.clone()?, watched))
        };
        let pairings = self.state.pairings.values();
        pairings.filter(used).filter_map(room).collect()
    }

    /// Writes the state so that it is on stable storage when this returns: new file,
    /// sync, atomic rename over the old one, sync of the directory.
    fn save(&self) -> Result<(), AgentError> {
        let written = self.write_state();
        if written.is_err() {
            // What is in memory may now be ahead of what is on disk. Stop everything.
            self.halted.store(true, Ordering::Relaxed);
        }
        written
    }

    fn write_state(&self) -> Result<(), AgentError> {
        use std::io::Write;
        self.history.watch(self.watched());
        let tmp = self.dir.join("state.json.tmp");
        // A new owner-only file each time, never a leftover reused.
        let mut file = crate::ownerfile::staging(&tmp).map_err(state_err)?;
        file.write_all(&serde_json::to_vec_pretty(&self.state).map_err(state_err)?)
            .map_err(state_err)?;
        file.sync_all().map_err(state_err)?;
        std::fs::rename(&tmp, self.dir.join("state.json")).map_err(state_err)?;
        std::fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(state_err)
    }
}

/// Which of the requests the library queues on its own may be sent. Key uploads, key
/// queries and one-time-key claims are relay bookkeeping. A to-device message is content
/// for another device: the only ones this agent sends are room keys for the pinned
/// device, prepared and checked in `send` (B7). Whatever the library queues by itself
/// (key requests, session repair, verification, withheld notices) is refused.
fn automatic_request_allowed(request: &AnyOutgoingRequest) -> bool {
    match request {
        AnyOutgoingRequest::KeysUpload(_)
        | AnyOutgoingRequest::KeysQuery(_)
        | AnyOutgoingRequest::KeysClaim(_) => true,
        AnyOutgoingRequest::ToDeviceRequest(_) => false,
        // Not part of 0.1; `send_outgoing` reports these as an error.
        AnyOutgoingRequest::SignatureUpload(_) | AnyOutgoingRequest::RoomMessage(_) => true,
    }
}

/// The outer shape of a keys/query answer: a JSON object, no failure reported for any
/// server, each key section (if present) an object of accounts, and no account that was
/// not asked about. An answer that fails this is neither "keys" nor "no keys".
fn key_answer_is_well_formed(answer: &Value, asked: &[&UserId]) -> Result<(), AgentError> {
    let Some(answer) = answer.as_object() else {
        return Err(AgentError::Protocol(
            "the relay's key answer is not an object",
        ));
    };
    match answer.get("failures") {
        None => {}
        Some(Value::Object(failures)) if failures.is_empty() => {}
        Some(_) => {
            return Err(AgentError::Protocol(
                "the relay reported a failed key query",
            ))
        }
    }
    for section in [
        "device_keys",
        "master_keys",
        "self_signing_keys",
        "user_signing_keys",
    ] {
        match answer.get(section) {
            None => {}
            Some(Value::Object(accounts)) => {
                if accounts
                    .keys()
                    .any(|account| !asked.iter().any(|a| a.as_str() == account))
                {
                    return Err(AgentError::Protocol(
                        "the relay sent keys for an account that was not asked about",
                    ));
                }
            }
            Some(_) => {
                return Err(AgentError::Protocol(
                    "the relay's key answer has a malformed section",
                ))
            }
        }
    }
    Ok(())
}

/// Whether a keys/query answer shows this agent's recorded identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnAnswer {
    /// No cross-signing keys for this account in the answer.
    Absent,
    /// Master, self-signing and user-signing keys all equal the local identity.
    Matches,
    /// A well-formed identity that is not the local one, including any identity where
    /// this store has none.
    Differs,
    /// Some of the three keys missing, a key map without exactly one key, or an object
    /// that does not parse.
    Malformed,
}

/// What the relay publishes for this agent's own account.
enum Publication {
    /// This agent's identity is there and has signed this device.
    Complete,
    /// No identity for the account.
    Missing,
    /// This agent's identity is there, but this device is not (validly) signed by it.
    DeviceUnsigned,
    /// Another identity is there.
    Different,
}

/// Whether the relay still shows the account, device and keys a request was made with: asked
/// once more before digits are compared, only by reading.
#[cfg(any(target_os = "linux", target_os = "macos"))]
enum Stands {
    Yes,
    Unknown(Box<crate::share::record::Shown>),
    Gone(Box<crate::share::record::Shown>),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn pin_of(who: &crate::share::connect::Device) -> Pin {
    Pin {
        user_id: who.user.clone(),
        device_id: who.device.clone(),
        master_key: who.master.clone(),
        device_key: who.key.clone(),
    }
}

/// A message that is from the pinned device, in this room, and newer than the mark of its
/// encryption session.
struct Authentic {
    plain: Value,
    session: String,
    index: u32,
}

/// Whether a look at a stranger's account came out well. What only says that it did not, or
/// that the relay gave no good answer, stops nothing else; the rest is this inbox's own.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn passing(looked: Result<(), AgentError>) -> Result<bool, AgentError> {
    match looked {
        Ok(()) => Ok(true),
        Err(AgentError::BindingFailed(_) | AgentError::Transport(_) | AgentError::Protocol(_)) => {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The parts of one keys/query answer that concern one account and one device, parsed
/// into the library's types. A part that is absent or does not parse is `None`.
struct KeyAnswer {
    master: Option<MasterPubkey>,
    self_signing: Option<SelfSigningPubkey>,
    device: Option<DeviceKeys>,
}

impl KeyAnswer {
    fn parse(answer: &Value, user: &UserId, device_id: &str) -> Self {
        fn part<D: serde::de::DeserializeOwned>(v: Option<&Value>) -> Option<D> {
            serde_json::from_value(v?.clone()).ok()
        }
        let of_user = |section: &str| answer.get(section).and_then(|s| s.get(user.as_str()));
        let device: Option<DeviceKeys> =
            part(of_user("device_keys").and_then(|d| d.get(device_id)));
        Self {
            master: part(of_user("master_keys")),
            self_signing: part(of_user("self_signing_keys")),
            // The object must describe the account and device it is filed under.
            device: device.filter(|d| d.user_id == user && d.device_id.as_str() == device_id),
        }
    }
}

/// The agent as the release layer's way out (spec 8.5). A reply can be committed only
/// with a permit that the release gate alone can create. Committing re-checks the session
/// binding against the relay, then the deadline on this agent's clock, then encrypts the
/// permit's bytes as they are and stores the ciphertext; delivery follows and is retried
/// from that ciphertext if it fails.
impl<T: Transport> crate::release::Outbox for Agent<T> {
    fn pairing_active(&self, pairing_id: &str) -> bool {
        self.pairing_state(pairing_id) == Some(&PairingState::Active)
    }

    async fn commit_reply(
        &mut self,
        reply: crate::release::Approved<'_>,
    ) -> Result<crate::release::Handoff, crate::release::NotCommitted> {
        let pairing_id = reply.pairing_id().to_owned();
        let (not_after, note) = (reply.not_after(), reply.note());
        // What becomes of it is noted from before it can be delivered.
        let txn_id = TransactionId::new().to_string();
        self.outgoing
            .watch_reply((&pairing_id, reply.request_id()), &txn_id, not_after);
        // The permit's bytes are taken only at the moment of encryption (that is the
        // hand-over). Only the outer object is built around them; the task is used as
        // it is.
        let content = || {
            format!(
                r#"{{"aip":"{AIP_VERSION}","body":{{"task":{}}},"kind":"reply"}}"#,
                reply.take()
            )
        };
        self.commit_for_release(&pairing_id, content, not_after, txn_id, Some(note))
            .await
    }

    async fn commit_refusal(
        &mut self,
        refusal: crate::release::Refusal<'_>,
    ) -> Result<crate::release::Handoff, crate::release::NotCommitted> {
        let pairing_id = refusal.pairing_id().to_owned();
        let not_after = refusal.not_after();
        let kind = refusal.kind();
        // Taken only at the moment of encryption, like a reply. The answer on the wire
        // is the one the permit names.
        let content = || {
            let id = TransactionId::new();
            let envelope = match kind {
                crate::release::Answer::Refusal => Envelope::refusal(id.as_str(), refusal.take()),
                crate::release::Answer::Unsupported => {
                    Envelope::unsupported(id.as_str(), refusal.take())
                }
            };
            envelope.content().to_string()
        };
        let txn_id = TransactionId::new().to_string();
        self.commit_for_release(&pairing_id, content, not_after, txn_id, None)
            .await
    }
}

impl<T: Transport> Agent<T> {
    /// Returns when the outcome of the hand-over is known. It does not wait for the
    /// relay to take the event: that is [`Agent::flush_outgoing`].
    async fn commit_for_release(
        &mut self,
        pairing_id: &str,
        content: impl FnOnce() -> String,
        not_after: OffsetDateTime,
        txn_id: String,
        note: Option<crate::owner::ReplyNote>,
    ) -> Result<crate::release::Handoff, crate::release::NotCommitted> {
        use crate::release::{Handoff, NotCommitted};
        match self
            .commit_as(
                pairing_id,
                || Some(content()),
                Some(not_after),
                txn_id,
                note,
            )
            .await
        {
            Ok(Queued::Stored(_)) => Ok(Handoff::Committed),
            Ok(Queued::Uncertain(why)) => Ok(Handoff::Uncertain(why)),
            Err(NotQueued::Expired | NotQueued::Declined) => Err(NotCommitted::Expired),
            Err(NotQueued::Agent(_))
                if self.pairing_state(pairing_id) != Some(&PairingState::Active) =>
            {
                // Halted while preparing: what was stored for the pairing goes with it.
                self.begin_prune_outgoing();
                Err(NotCommitted::PairingGone)
            }
            Err(NotQueued::Agent(e)) => Err(NotCommitted::Unavailable(e.to_string())),
        }
    }
}

/// The agent as an owner's channel: the relay is waited on without holding the agent,
/// and what arrives is taken in as a separate step.
impl<T: Transport> crate::owner::Channel for Agent<T> {
    type Line = RelayLine<T>;

    async fn invite(&mut self, valid_for: Duration) -> Result<Invite, String> {
        self.create_invite(valid_for)
            .await
            .map_err(|e| e.to_string())
    }

    async fn accept(&mut self, invite: &Invite) -> Result<(String, Acceptance), String> {
        self.accept_invite(invite).await.map_err(|e| e.to_string())
    }

    async fn confirm(&mut self, acceptance: &Acceptance) -> Result<String, String> {
        Agent::confirm(self, acceptance)
            .await
            .map_err(|e| e.to_string())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn share(
        &mut self,
        act: crate::share::acts::Act,
        now: OffsetDateTime,
    ) -> Result<crate::share::acts::Done, String> {
        use crate::share::acts::{Act, Done};
        use crate::share::record::Entered;
        let act = match act {
            Act::Mine(act) => {
                let done = self.mine(act, now).await.map_err(|e| e.to_string())?;
                return Ok(Done::Mine(Box::new(done)));
            }
            Act::Still(came) => {
                let still = self.still_there(&came).await;
                return still.map(Done::Still).map_err(|e| e.to_string());
            }
            Act::Stop { project, whom } => {
                let means = self.stop_means(&project, whom.as_deref()).await;
                if let Some(done) = means.map_err(|e| e.to_string())? {
                    return Ok(done);
                }
                Act::Stop { project, whom }
            }
            act => act,
        };
        let done = Agent::share(self, act, now)
            .await
            .map_err(|e| e.to_string())?;
        if matches!(&done, Done::Entered(_, Entered::Matched { .. })) {
            // At once, not when the relay next has news. The match is committed whatever
            // comes of this, and what fails now is gone on with after the next news.
            let _ = self.connect_rooms(|_| false).await;
        }
        if matches!(&done, Done::Stopped { row, .. } if row.leaves) {
            // The same: the end is committed, and what is not left now is left later.
            let _ = self.leave_rooms().await;
        }
        if let Done::Question(crate::share::opened::Done::Taken {
            share,
            answer,
            files,
        }) = &done
        {
            let said = self.send_now(share, answer, *files).await;
            return said.map(Done::Question).map_err(|e| e.to_string());
        }
        Ok(done)
    }

    async fn name_pairing(&mut self, pairing_id: &str, name: &str) -> Result<(), String> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.name_free(pairing_id, name)
                .map_err(|e| e.to_string())?;
            self.rename_shares_with(pairing_id, name)
                .await
                .map_err(|e| e.to_string())?;
        }
        Agent::name_pairing(self, pairing_id, name).map_err(|e| e.to_string())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn next_end(&self) -> Option<OffsetDateTime> {
        let (shares, asked) = (*lock(&self.next_end), *lock(&self.next_asked));
        let soon = self.on_its_way.iter().map(|(_, at)| *at);
        shares.into_iter().chain(asked).chain(soon).min()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn end_due(&mut self, now: OffsetDateTime) {
        let due = |end: &Mutex<Option<OffsetDateTime>>| lock(end).is_some_and(|t| t <= now);
        // The store did not give or take a record: that one later again, and not at once and for
        // ever.
        let later = Some(now + time::Duration::minutes(1));
        if due(&self.next_end) && self.end_questions(now).await.is_err() {
            *lock(&self.next_end) = later;
        }
        if due(&self.next_asked) && self.end_asked(now).await.is_err() {
            *lock(&self.next_asked) = later;
        }
        let _ = self.tell_waits(now).await;
        if self.asked_changed.swap(false, Ordering::Relaxed) {
            // Tried again after the next change.
            let _ = self.tell_asked().await;
        }
        if self.shares_changed.swap(false, Ordering::Relaxed) {
            let _ = self.tell_withdrawn().await;
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ended_place(&self, share: &str, question: &str) -> Option<usize> {
        let of = (share.to_owned(), question.to_owned());
        self.places.get(&of).copied()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news(&mut self) -> Vec<crate::share::acts::LinkNews> {
        let mut news = std::mem::take(&mut self.link_news);
        // What came through a connection is said before that it ended.
        news.sort_by_key(|n| matches!(n, crate::share::acts::LinkNews::NotConnected(_)));
        self.places.retain(|(share, question), _| {
            news.iter().any(|n| {
                matches!(n, crate::share::acts::LinkNews::Tells(t)
                    if matches!(t.what, crate::share::asking::Stands::Over(_))
                        && t.id == *share && t.question == *question)
            })
        });
        news
    }

    fn line(&self) -> RelayLine<T> {
        Agent::line(self)
    }

    fn asks_again_now(&mut self) -> bool {
        std::mem::take(&mut self.again_now)
    }

    async fn take_in(&mut self, news: Value) -> Result<Vec<crate::owner::Incoming>, String> {
        let whole = self.history.take_whole();
        let applied = self.sync_apply(news).await;
        // Of this very news, and written: not of anything that failed.
        self.again_now =
            whole && self.looked_through && matches!(applied, Err(AgentError::HistoryOpen));
        // A pairing that was halted by this news loses its stored ciphertext now, in
        // the same call, whatever else went wrong. The store finishes that by itself.
        self.begin_prune_outgoing();
        // Joins seen in the batch, told only for pairings still active after all of it; a
        // batch that failed tells none.
        if applied.is_ok() {
            self.settle_joins();
        } else {
            self.join_seen.clear();
        }
        let received = applied.map_err(|e| e.to_string())?;
        // What waited for this: an answer, a question of this inbox, a refusal. What fails now
        // is tried after the next news.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let _ = self.send_for_shares().await;
            self.look_if_due().await;
        }
        let mut requests = Vec::new();
        for item in received {
            match item.parsed {
                Parsed::Request { message, .. } => requests.push(crate::owner::Incoming {
                    pairing_id: item.pairing_id,
                    message,
                }),
                parsed => self.arrived.push(Received {
                    pairing_id: item.pairing_id,
                    parsed,
                }),
            }
        }
        Ok(requests)
    }

    async fn revoke(&mut self, pairing_id: &str) -> Result<(), String> {
        Agent::revoke(self, pairing_id)
            .await
            .map_err(|e| e.to_string())
    }

    fn retire(&mut self, pairing_id: &str) -> Result<(), String> {
        Agent::retire(self, pairing_id).map_err(|e| e.to_string())
    }

    async fn request(
        &mut self,
        pairing_id: &str,
        message: &Value,
    ) -> Result<(), crate::owner::Unsent> {
        use crate::owner::Unsent;
        // Committed only; delivery is the line's. Not encrypted at or after the
        // request's own deadline, and not kept in the queue beyond it.
        let envelope = Envelope::request(message.clone());
        let content =
            serde_json::to_string(envelope.content()).map_err(|e| Unsent::Never(e.to_string()))?;
        let deadline = crate::inbox::expiry_of(message);
        // What becomes of it is noted from before it can be delivered.
        let txn_id = TransactionId::new().to_string();
        if let (Some(id), Some(until)) = (message["messageId"].as_str(), deadline) {
            self.outgoing
                .watch_question((pairing_id, id), &txn_id, until);
        }
        let sent = self
            .commit_as(pairing_id, || Some(content), deadline, txn_id, None)
            .await;
        let sent = match sent {
            Ok(Queued::Stored(_)) => Ok(()),
            // Past the queue, with an outcome that is not known: not "not now", which
            // would mean nothing was queued.
            Ok(Queued::Uncertain(why)) => return Err(Unsent::Uncertain(why)),
            Err(NotQueued::Agent(e)) => Err(e),
            Err(NotQueued::Expired | NotQueued::Declined) => {
                Err(AgentError::Protocol("the request has expired"))
            }
        };
        match sent {
            Ok(()) => Ok(()),
            Err(AgentError::Protocol(why)) => Err(Unsent::Never(why.into())),
            // A pairing still waiting for its room (after `pair confirm`, until `run` has
            // joined it) becomes active on a later sync: not now, and tried again until
            // the request's deadline. Any other inactive pairing never will.
            Err(e) => match self.pairing_state(pairing_id) {
                Some(PairingState::Active | PairingState::AwaitingRoom) => {
                    Err(Unsent::NotNow(e.to_string()))
                }
                _ => Err(Unsent::Never(e.to_string())),
            },
        }
    }

    async fn request_once(
        &mut self,
        pairing_id: &str,
        message: &Value,
        take: impl FnOnce(&str) -> bool,
    ) -> crate::owner::TakeResult {
        use crate::owner::{TakeResult, Unsent};
        let txn_id = TransactionId::new().to_string();
        let envelope = Envelope::request(message.clone());
        let Ok(content) = serde_json::to_string(envelope.content()) else {
            return TakeResult::NotTaken(Unsent::Never("the request could not be encoded".into()));
        };
        let deadline = crate::inbox::expiry_of(message);
        // Whether the take was allowed, and so whether the bytes reached encryption.
        let taken = std::cell::Cell::new(false);
        let result = self
            .commit_as(
                pairing_id,
                || {
                    if take(&txn_id) {
                        taken.set(true);
                        Some(content)
                    } else {
                        None
                    }
                },
                deadline,
                txn_id.clone(),
                None,
            )
            .await;
        if taken.get() {
            // After the take nothing is retried (G6): an error now leaves the outcome
            // unknown.
            return match result {
                Ok(Queued::Stored(txn_id)) => TakeResult::Stored(Some(txn_id)),
                Ok(Queued::Uncertain(_))
                | Err(NotQueued::Agent(_))
                | Err(NotQueued::Expired | NotQueued::Declined) => TakeResult::Failed(txn_id),
            };
        }
        match result {
            Err(NotQueued::Declined) => TakeResult::Declined,
            Err(NotQueued::Expired) => {
                TakeResult::NotTaken(Unsent::Never("the request has expired".into()))
            }
            Err(NotQueued::Agent(AgentError::Protocol(why))) => {
                TakeResult::NotTaken(Unsent::Never(why.into()))
            }
            Err(NotQueued::Agent(e))
                if self.pairing_state(pairing_id) != Some(&PairingState::Active) =>
            {
                TakeResult::NotTaken(Unsent::Never(e.to_string()))
            }
            Err(NotQueued::Agent(e)) => TakeResult::NotTaken(Unsent::NotNow(e.to_string())),
            // Stored without a take cannot happen: the content comes only from the take.
            Ok(_) => TakeResult::Failed("stored without a take".into()),
        }
    }

    fn suspended(&mut self) -> Vec<(String, String)> {
        let mut told = std::mem::take(&mut self.suspensions);
        // With a contact a link made, everything ends, and that is told as one
        // (`link_news`).
        let linked = |id: &str| {
            self.state
                .pairings
                .get(id)
                .is_some_and(|p| p.linked.is_some())
        };
        told.retain(|(id, _)| !linked(id));
        told
    }

    fn joined(&mut self) -> Vec<String> {
        std::mem::take(&mut self.joined)
    }

    fn given_up(&mut self) -> usize {
        self.tell_given_up()
    }

    fn arrived(&mut self) -> Vec<crate::owner::Arrival> {
        std::mem::take(&mut self.arrived)
            .into_iter()
            .filter_map(|item| {
                let (in_reply_to, task) = match item.parsed {
                    Parsed::Reply { in_reply_to, task } => (in_reply_to, Some(task)),
                    Parsed::Received { in_reply_to } => (in_reply_to, None),
                    _ => return None,
                };
                Some(crate::owner::Arrival {
                    pairing_id: item.pairing_id,
                    in_reply_to,
                    task,
                })
            })
            .collect()
    }

    fn peers(&self) -> Vec<crate::owner::Peer> {
        // What is live comes first: with several of one name, a name means that one.
        let mut all: Vec<&Pairing> = self.state.pairings.values().collect();
        all.sort_by_key(|p| p.state == PairingState::Revoked && p.linked.is_some());
        all.into_iter()
            .map(|p| crate::owner::Peer {
                pairing_id: p.id.clone(),
                name: p.name.clone(),
                user_id: p.pin.user_id.clone(),
                paired_on: p.paired_on.clone(),
                projects: self.shared_with(p),
                state: match p.state {
                    PairingState::Revoked if p.linked.as_ref().is_some_and(|l| !l.ended) => {
                        "nothing-shared"
                    }
                    PairingState::Active if p.linked.is_some() => "linked",
                    PairingState::Active => "active",
                    PairingState::AwaitingRoom => "awaiting-room",
                    PairingState::Suspended(_) => "suspended",
                    PairingState::Revoked => "revoked",
                },
            })
            .collect()
    }
}

/// What the library prepared when asked to share a room key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyBatch {
    /// No key message at all.
    Empty,
    /// Key messages for exactly the pinned device of the pinned account.
    ExactlyPinned,
    /// Anything else: another account, another device, a wildcard.
    Other,
}

fn key_batch<'a>(
    requests: impl IntoIterator<Item = &'a ToDeviceRequest>,
    user: &UserId,
    device_id: &str,
) -> KeyBatch {
    let mut any = false;
    for request in requests {
        for (to_user, devices) in &request.messages {
            for device in devices.keys() {
                let pinned = to_user == user
                    && matches!(device, DeviceIdOrAllDevices::DeviceId(id) if id.as_str() == device_id);
                if !pinned {
                    return KeyBatch::Other;
                }
                any = true;
            }
        }
    }
    if any {
        KeyBatch::ExactlyPinned
    } else {
        KeyBatch::Empty
    }
}

/// B7. `session_id` is the session the message was just encrypted under;
/// `previously_shared` is the session whose key this agent sent to the bound device.
fn sharing_allowed(batch: KeyBatch, previously_shared: Option<&str>, session_id: &str) -> bool {
    match batch {
        KeyBatch::ExactlyPinned => !session_id.is_empty(),
        KeyBatch::Empty => !session_id.is_empty() && previously_shared == Some(session_id),
        KeyBatch::Other => false,
    }
}

fn typed<R: IncomingResponse>(body: &Value) -> Result<R, AgentError> {
    let bytes = serde_json::to_vec(body).map_err(|_| AgentError::Protocol("response body"))?;
    let response = http::Response::builder()
        .status(200)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(bytes.as_slice())
        .map_err(|_| AgentError::Protocol("response body"))?;
    R::try_from_http_response(response).map_err(|_| AgentError::Protocol("typed response"))
}

/// The structure of the parts of a `/sync` response the agent reads, checked before any
/// of it is used: an object with a sync position of 1 to [`MAX_SYNC_TOKEN`] bytes; where
/// present (and not null), a `to_device` object; and `rooms` and `rooms.join` objects
/// whose rooms are objects, whose `state` and `timeline` are objects, and whose `events`
/// are arrays of objects. The sections the encryption library reads (to-device events,
/// device lists, key counts) are converted to their types before the library is called,
/// which checks them further. This is a check of structure only: what each event says is
/// checked where the event is used.
fn check_sync(v: &Value) -> Result<(), AgentError> {
    fn present<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
        v.get(key).filter(|x| !x.is_null())
    }
    let bad = || AgentError::Protocol("sync");
    if !v.is_object() {
        return Err(bad());
    }
    let position = v
        .get("next_batch")
        .and_then(Value::as_str)
        .ok_or_else(bad)?;
    if !(1..=MAX_SYNC_TOKEN).contains(&position.len()) {
        return Err(bad());
    }
    if present(v, "to_device").is_some_and(|t| !t.is_object()) {
        return Err(bad());
    }
    let Some(rooms) = present(v, "rooms") else {
        return Ok(());
    };
    if !rooms.is_object() {
        return Err(bad());
    }
    for part in ["leave", "invite", "knock"] {
        if present(rooms, part).is_some_and(|r| !r.is_object()) {
            return Err(bad());
        }
    }
    let Some(join) = present(rooms, "join") else {
        return Ok(());
    };
    for room in join.as_object().ok_or_else(bad)?.values() {
        if !room.is_object() {
            return Err(bad());
        }
        for part in ["state", "timeline"] {
            let Some(part) = present(room, part) else {
                continue;
            };
            if !part.is_object() || present(part, "limited").is_some_and(|l| !l.is_boolean()) {
                return Err(bad());
            }
            if let Some(events) = present(part, "events") {
                let events = events.as_array().ok_or_else(bad)?;
                if !events.iter().all(Value::is_object) {
                    return Err(bad());
                }
            }
        }
    }
    Ok(())
}

fn field<D: serde::de::DeserializeOwned + Default>(
    v: &Value,
    path: &[&str],
) -> Result<D, AgentError> {
    let mut cur = v;
    for key in path {
        match cur.get(key) {
            Some(next) if !next.is_null() => cur = next,
            _ => return Ok(D::default()),
        }
    }
    serde_json::from_value(cur.clone()).map_err(|_| AgentError::Protocol("sync"))
}

/// Percent-encodes one path or query component.
pub(crate) fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A record that decides what may be sent can't be read at an opening.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn not_opened(e: AgentError, what: &str, record: &str) -> AgentError {
    let why = match e {
        AgentError::State(why) => why,
        e => format!("{what} cannot be read: {e}"),
    };
    AgentError::State(format!(
        "{why}. The inbox did not open. {record} was left as it was."
    ))
}

fn crypto_err(e: impl std::fmt::Display) -> AgentError {
    AgentError::Crypto(e.to_string())
}

/// A pairing as the state file records it, for a read-only listing (`status`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingRecord {
    pub pairing_id: String,
    /// The owner's own name for the contact, if it has one (Decision 015, 3).
    pub name: Option<String>,
    pub user_id: String,
    /// `active`, `awaiting-room`, `suspended` or `revoked`.
    pub state: &'static str,
    /// The agent's own reason, for a suspended pairing.
    pub reason: Option<String>,
}

/// The pairings of the agent in `dir`, read from its state file only: the store is not
/// opened, no lock is taken and nothing is written or deleted. The state file is
/// replaced in one step when it is written, so it is read whole or not at all.
pub fn read_pairings(dir: &Path) -> Result<Vec<PairingRecord>, AgentError> {
    let bytes = std::fs::read(dir.join("state.json")).map_err(state_err)?;
    let state: State = serde_json::from_slice(&bytes).map_err(state_err)?;
    Ok(state
        .pairings
        .values()
        .map(|p| {
            let (state, reason) = match &p.state {
                PairingState::Active => ("active", None),
                PairingState::AwaitingRoom => ("awaiting-room", None),
                PairingState::Suspended(why) => ("suspended", Some(why.clone())),
                PairingState::Revoked => ("revoked", None),
            };
            PairingRecord {
                pairing_id: p.id.clone(),
                name: p.name.clone(),
                user_id: p.pin.user_id.clone(),
                state,
                reason,
            }
        })
        .collect())
}

/// Today, in UTC, as year-month-day.
fn today() -> String {
    let d = OffsetDateTime::now_utc().date();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

fn state_err(e: impl std::fmt::Display) -> AgentError {
    AgentError::State(e.to_string())
}

#[cfg(test)]
mod tests {
    /// A transport with one canned answer for the device list and one for keys/query;
    /// `None` is a request that fails.
    struct Canned(Option<serde_json::Value>, Option<serde_json::Value>);
    impl super::Transport for Canned {
        fn call(
            &self,
            method: super::Method,
            path: &str,
            _: Option<serde_json::Value>,
        ) -> impl std::future::Future<Output = Result<serde_json::Value, super::TransportError>> + Send
        {
            let answer = match (method, path.ends_with("/devices")) {
                (super::Method::Get, true) => self.0.clone(),
                _ => self.1.clone(),
            };
            async move {
                answer.ok_or_else(|| super::TransportError::Unreachable("synthetic".to_owned()))
            }
        }
    }

    /// Decision 017: what is shared is kept over a restart, only with the encrypted values,
    /// and a halted agent changes nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn the_record_of_shares_is_kept_encrypted() {
        use super::{Agent, AgentError, Claimed, Ordering};
        use time::{Duration, OffsetDateTime};
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("agent-shares-{}", std::process::id()));
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        let load = || async {
            let claimed = Claimed::new(&dir, true).unwrap();
            let (user, words) = ("@sam:relay.test", "synthetic words only");
            let none = Canned(None, None);
            let loaded = Agent::load_claimed(claimed, none, user, "SYNTHETICDEV", words);
            loaded.await.unwrap().0
        };
        let invite = "synthetic-invitation-to-look-for";
        let now = OffsetDateTime::now_utc();
        {
            let agent = load().await;
            let mut shares = agent.shares().await.unwrap();
            assert!(shares.all().is_empty());
            shares
                .add_guests(&[invite], now + Duration::days(1), now)
                .unwrap();
            agent.set_shares(&shares).await.unwrap();
        }
        {
            let agent = load().await;
            let mut shares = agent.shares().await.unwrap();
            assert_eq!(shares.guests_left(now).0, 1);
            shares
                .add_guests(&["another"], now + Duration::days(1), now)
                .unwrap();
            agent.halted.store(true, Ordering::Relaxed);
            let refused = agent.set_shares(&shares).await;
            assert!(matches!(refused, Err(AgentError::Halted)));
            assert_eq!(agent.shares().await.unwrap().guests_left(now).0, 1);
            // A record of another version is no empty one.
            let other = br#"{"v":2}"#.to_vec();
            let store = agent.machine.store();
            store.set_custom_value(super::SHARES, other).await.unwrap();
            assert!(matches!(agent.shares().await, Err(AgentError::State(_))));
        }
        let (mut dirs, mut files) = (vec![dir.clone()], 0);
        while let Some(at) = dirs.pop() {
            for entry in std::fs::read_dir(at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    files += 1;
                    let found = bytes.windows(invite.len()).any(|w| w == invite.as_bytes());
                    assert!(!found, "{}", path.display());
                }
            }
        }
        assert!(files > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A terminal that takes so many bytes and then fails, at the flush at the latest.
    struct Closed(usize);
    impl std::io::Write for Closed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let n = bytes.len().min(self.0);
            self.0 -= n;
            match n {
                0 => Err(std::io::Error::other("synthetic: the terminal is gone")),
                n => Ok(n),
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("synthetic: the terminal is gone"))
        }
    }

    async fn told(agent: &super::Agent<Canned>) -> String {
        let mut out = Vec::new();
        crate::cli::tell_ended_shares(agent, &mut out).await;
        String::from_utf8(out).unwrap()
    }

    /// A share ends while the window is open, and the owner's next word is `share`: the end
    /// is said and saved first, and the copy made after it is still there at the yes.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_end_said_at_share_does_not_take_the_new_copy() {
        use super::{Agent, Claimed};
        use crate::cli::Terminal;
        use crate::owner::{Command, Console, Outcome};
        use crate::share::{acts::Act, choose::Choice, copy, talk::Agreed};
        use time::{Duration, OffsetDateTime};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("agent-next-{}", std::process::id()));
        let (folder, inbox) = (root.join("payments-api"), root.join("inbox"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
        let claimed = Claimed::new(&inbox, true).unwrap();
        let (user, words) = ("@sam:relay.test", "synthetic words only");
        let transport = Canned(None, None);
        let loaded = Agent::load_claimed(claimed, transport, user, "SYNTHETICDEV", words);
        let agent = loaded.await.unwrap().0;
        agent.machine.bootstrap_cross_signing(false).await.unwrap();
        // Two shares from forty days ago: nobody looked since their end.
        let then = OffsetDateTime::now_utc() - Duration::days(40);
        let invites = (0..3).map(|i| format!("synthetic-{i}")).collect();
        let act = Act::AddGuests {
            invites,
            until: then + Duration::days(60),
        };
        agent.share(act, then).await.unwrap();
        let relay = crate::relay::Origin::parse("https://relay.test").unwrap();
        for whom in ["ana", "bo"] {
            let staged = copy::stage(&folder, &Choice::ReadmeAndDocs, &inbox).unwrap();
            let agreed = Agreed {
                project: "payments-api".into(),
                folder: folder.to_string_lossy().into_owned(),
                whom: whom.into(),
                from: "sam".into(),
                connected: false,
                digest: staged.snapshot.digest().to_owned(),
                revision: staged.revision,
                until: then + Duration::days(30),
            };
            let act = Act::Share {
                agreed,
                bound: None,
                relay: relay.clone(),
            };
            agent.share(act, then).await.unwrap();
        }
        // The same person again, README and docs by Return, no example.
        let typed = format!("share {}\n\nana\ny\n\nlinks\n", folder.display());
        let input = tokio::io::BufReader::new(typed.as_bytes());
        let mut screen = Vec::new();
        let mut window = Terminal::new(input, &mut screen).with_sharing(inbox.clone(), relay, user);
        while let Some(command) = window.next().await {
            let Command::Share(act) = command else {
                panic!("another command");
            };
            let done = agent.share(*act, OffsetDateTime::now_utc()).await.unwrap();
            window.answer(Outcome::Share(Box::new(done)));
        }
        drop(window);
        let screen = String::from_utf8(screen).unwrap();
        for whom in ["ana", "bo"] {
            let ended = format!("payments-api for {whom} has ended");
            assert_eq!(screen.matches(&ended).count(), 1, "{screen}");
        }
        assert_eq!(screen.matches("AIP1-LINK-").count(), 1, "{screen}");
        let mut shares = agent.shares().await.unwrap();
        assert_eq!(shares.untold().count(), 0);
        assert!(shares.open(&inbox, "payments-api", "ana").is_ok());
        let link = shares.all().iter().find_map(|s| s.link()).unwrap();
        assert!(screen.contains(&link.text()));
        let copies = std::fs::read_dir(inbox.join(copy::SHARES)).unwrap();
        assert_eq!(copies.count(), 1);
        drop(agent);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// At opening: a share past its end ends, its copy goes, a copy no share names goes,
    /// and it is said once. A record that cannot be read is said, and does not stop the inbox.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_ended_share_is_said_once_when_the_inbox_opens() {
        use super::{Agent, Claimed};
        use crate::share::{acts::Act, choose::Choice, copy, talk::Agreed};
        use time::{Duration, OffsetDateTime};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("agent-ended-{}", std::process::id()));
        let (folder, inbox) = (root.join("project"), root.join("inbox"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
        let claimed = Claimed::new(&inbox, true).unwrap();
        let (user, words) = ("@sam:relay.test", "synthetic words only");
        let transport = Canned(None, None);
        let loaded = Agent::load_claimed(claimed, transport, user, "SYNTHETICDEV", words);
        let agent = loaded.await.unwrap().0;
        assert_eq!(told(&agent).await, "");

        let then = OffsetDateTime::now_utc() - Duration::days(40);
        let invites = vec!["synthetic".to_owned()];
        let until = then + Duration::days(30);
        agent
            .share(Act::AddGuests { invites, until }, then)
            .await
            .unwrap();
        let stage = || copy::stage(&folder, &Choice::ReadmeAndDocs, &inbox).unwrap();
        let staged = stage();
        let agreed = Agreed {
            project: "payments-api".into(),
            folder: "/synthetic".into(),
            whom: "ana".into(),
            from: "sam".into(),
            connected: false,
            digest: staged.snapshot.digest().to_owned(),
            revision: staged.revision,
            until,
        };
        let relay = crate::relay::Origin::parse("http://127.0.0.1:8008").unwrap();
        let act = Act::Share {
            agreed,
            bound: None,
            relay,
        };
        agent.machine.bootstrap_cross_signing(false).await.unwrap();
        agent.share(act, then).await.unwrap();
        stage();
        let copies = || std::fs::read_dir(inbox.join(copy::SHARES)).unwrap().count();
        assert_eq!(copies(), 2);
        // A terminal that takes nothing, or fails at the flush, was not told.
        for room in [0, 40, usize::MAX] {
            crate::cli::tell_ended_shares(&agent, &mut Closed(room)).await;
            let shares = agent.shares().await.unwrap();
            assert_eq!(shares.untold().count(), 1);
        }
        let said = told(&agent).await;
        assert!(
            said.starts_with("payments-api for ana has ended by itself, on "),
            "{said}"
        );
        assert_eq!(copies(), 0);
        assert_eq!(told(&agent).await, "");

        let other = br#"{"v":2}"#.to_vec();
        let store = agent.machine.store();
        store.set_custom_value(super::SHARES, other).await.unwrap();
        let said = told(&agent).await;
        assert!(said.contains("can't be read"), "{said}");
        drop(agent);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An inbox that stops at any point between the end of a share and the removal of its copy
    /// goes on from there: the end stands, it is told once, and the copy goes when it can.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_end_stands_over_a_restart_and_the_copy_is_removed_later() {
        use super::{Agent, AgentError, Claimed};
        use crate::share::{acts::Act, choose::Choice, copy, record::Refused, talk::Agreed};
        use std::os::unix::fs::PermissionsExt;
        use time::{Duration, OffsetDateTime};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("agent-restart-{}", std::process::id()));
        let (folder, inbox) = (root.join("project"), root.join("inbox"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
        let start = || async {
            let claimed = Claimed::new(&inbox, true).unwrap();
            let (user, words) = ("@sam:relay.test", "synthetic words only");
            let canned = Canned(None, None);
            let loaded = Agent::load_claimed(claimed, canned, user, "SYNTHETICDEV", words);
            loaded.await.unwrap().0
        };
        let now = OffsetDateTime::now_utc();
        let bits = |path: &std::path::Path, bits| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
        };
        let kept = inbox.join(copy::SHARES);
        let copies = || std::fs::read_dir(&kept).unwrap().count();

        let agent = start().await;
        let invites = vec!["synthetic-1".to_owned(), "synthetic-2".to_owned()];
        let until = now + Duration::days(30);
        agent
            .share(Act::AddGuests { invites, until }, now)
            .await
            .unwrap();
        let mut revisions = Vec::new();
        for whom in ["ana", "bo"] {
            let staged = copy::stage(&folder, &Choice::ReadmeAndDocs, &inbox).unwrap();
            revisions.push(staged.revision.clone());
            let agreed = Agreed {
                project: "payments-api".into(),
                folder: "/synthetic".into(),
                whom: whom.into(),
                from: "sam".into(),
                connected: false,
                digest: staged.snapshot.digest().to_owned(),
                revision: staged.revision,
                until,
            };
            let relay = || crate::relay::Origin::parse("http://127.0.0.1:8008").unwrap();
            let bound = None;
            let act = Act::Share {
                agreed,
                bound,
                relay: relay(),
            };
            if whom == "ana" {
                // An inbox without an identity of its own makes no link: nothing in one is
                // left for the relay to say.
                let act = Act::NewLink {
                    project: "x".into(),
                    whom: None,
                    relay: relay(),
                };
                assert!(matches!(
                    agent.share(act, now).await,
                    Err(AgentError::State(_))
                ));
                agent.machine.bootstrap_cross_signing(false).await.unwrap();
            }
            agent.share(act, now).await.unwrap();
        }
        // Ana's copy is found changed, and that is committed. Then the inbox stops.
        let mut shares = agent.shares().await.unwrap();
        let (own, link) = (agent.pin().await.unwrap(), shares.all()[0].link().unwrap());
        let in_link = (link.owner(), link.device(), link.key(), link.master());
        assert_eq!(
            in_link,
            (
                own.user_id.as_str(),
                own.device_id.as_str(),
                own.device_key.as_str(),
                own.master_key.as_str()
            )
        );
        let file = kept.join(&revisions[0]).join("files/README.md");
        bits(&file, 0o600);
        std::fs::write(&file, "Another text.\n").unwrap();
        let open = shares.open(&inbox, "payments-api", "ana");
        assert!(matches!(open, Err(Refused::Altered)));
        agent.set_shares(&shares).await.unwrap();
        drop(agent);

        // Its text is put back: it stays ended. The other share is not touched by it.
        std::fs::write(&file, "Synthetic.\n").unwrap();
        let agent = start().await;
        let mut shares = agent.shares().await.unwrap();
        let open = shares.open(&inbox, "payments-api", "ana");
        assert!(matches!(open, Err(Refused::NoShare)));
        assert!(shares.open(&inbox, "payments-api", "bo").is_ok());
        assert_eq!(copies(), 2, "it is kept until the owner has been told");
        // The terminal fails, and the inbox stops: the warning and the copy are kept.
        crate::cli::tell_ended_shares(&agent, &mut Closed(40)).await;
        assert_eq!(copies(), 2);
        drop(agent);
        let agent = start().await;
        // Told now, but the copy can't be removed: nobody is told that it was.
        bits(&kept, 0o500);
        let said = told(&agent).await;
        bits(&kept, 0o700);
        assert!(
            said.contains("The copy of payments-api for ana has changed"),
            "{said}"
        );
        assert!(
            !said.contains("removed") && !said.contains("deleted"),
            "{said}"
        );
        // SAFETY: it only asks who runs this test; root is stopped by no mode.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(copies(), 2);
        }
        drop(agent);
        let agent = start().await;
        assert_eq!(told(&agent).await, "", "said once");
        assert_eq!(copies(), 1);

        // Bo's share is stopped, and the inbox stops between that commit and the removal.
        let mut shares = agent.shares().await.unwrap();
        shares.stop("payments-api", "bo").unwrap();
        agent.set_shares(&shares).await.unwrap();
        drop(agent);
        let agent = start().await;
        assert_eq!(copies(), 1);
        assert_eq!(told(&agent).await, "");
        assert_eq!(copies(), 0);
        drop(agent);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Decision 009, 2b, the first check, before the new device has uploaded anything:
    /// account_unused accepts only a device list of exactly this device and a complete
    /// keys answer with the user present, no identity and no device keys at all, not even
    /// under the new device's own ID. Another device, identity material or any such keys
    /// are "in use"; an answer that is missing, partial or malformed is "unclear". Both
    /// are refusals.
    #[tokio::test]
    async fn an_account_is_unused_only_when_every_answer_says_so() {
        use serde_json::{json, Value};
        #[derive(Debug, PartialEq)]
        enum Want {
            Unused,
            InUse(&'static str),
            Unclear(&'static str),
        }
        use Want::{InUse, Unclear, Unused};
        let me = "@alice:relay.test";
        let mine = || Some(json!({ "devices": [{ "device_id": "NEW" }] }));
        let keys = |device_keys: Value| Some(json!({ "device_keys": { me: device_keys } }));
        let clean = || keys(json!({}));
        let own = json!({ "user_id": me, "device_id": "NEW", "keys": { "ed25519:NEW": "k" } });
        let with = |section: &str, value: Value| {
            let mut answer = clean().unwrap();
            answer[section] = value;
            Some(answer)
        };
        let cases: Vec<(&str, Option<Value>, Option<Value>, Want)> = vec![
            ("clean", mine(), clean(), Unused),
            (
                "clean, with every optional part present and empty",
                mine(),
                Some(json!({
                    "device_keys": { me: {} }, "failures": {}, "master_keys": {},
                    "self_signing_keys": {}, "user_signing_keys": {},
                })),
                Unused,
            ),
            // Another device, with or without keys, and identity material.
            (
                "another device listed",
                Some(json!({ "devices": [{ "device_id": "NEW" }, { "device_id": "OLD" }] })),
                clean(),
                InUse("another device"),
            ),
            (
                "only another device listed",
                Some(json!({ "devices": [{ "device_id": "OLD" }] })),
                clean(),
                InUse("another device"),
            ),
            (
                "another device's keys",
                mine(),
                keys(json!({ "OLD": { "user_id": me, "device_id": "OLD", "keys": {} } })),
                InUse("another device has keys"),
            ),
            (
                "keys under this device's ID and another device's",
                mine(),
                keys(json!({ "NEW": own, "OLD": {} })),
                InUse("another device has keys"),
            ),
            (
                "a master key",
                mine(),
                with("master_keys", json!({ me: {} })),
                InUse("identity"),
            ),
            (
                "a self-signing key alone",
                mine(),
                with("self_signing_keys", json!({ me: {} })),
                InUse("identity"),
            ),
            (
                "a user-signing key alone",
                mine(),
                with("user_signing_keys", json!({ me: {} })),
                InUse("identity"),
            ),
            // Keys under the new device's own ID: it has uploaded none, so they are not
            // its own, whatever they look like.
            (
                "keys under this device's ID",
                mine(),
                keys(json!({ "NEW": own })),
                InUse("already filed"),
            ),
            (
                "an empty entry under this device's ID",
                mine(),
                keys(json!({ "NEW": {} })),
                InUse("already filed"),
            ),
            (
                "a null entry under this device's ID",
                mine(),
                keys(json!({ "NEW": null })),
                InUse("already filed"),
            ),
            // Missing, partial or malformed answers.
            (
                "the device list fails",
                None,
                clean(),
                Unclear("could not be listed"),
            ),
            (
                "no device listed",
                Some(json!({ "devices": [] })),
                clean(),
                Unclear("exactly"),
            ),
            (
                "this device listed twice",
                Some(json!({ "devices": [{ "device_id": "NEW" }, { "device_id": "NEW" }] })),
                clean(),
                Unclear("exactly"),
            ),
            (
                "a device list that is no list",
                Some(json!({ "devices": "x" })),
                clean(),
                Unclear("malformed"),
            ),
            (
                "a device without an ID",
                Some(json!({ "devices": [{ "id": "NEW" }] })),
                clean(),
                Unclear("malformed"),
            ),
            (
                "no device list",
                Some(json!({})),
                clean(),
                Unclear("malformed"),
            ),
            (
                "the keys query fails",
                mine(),
                None,
                Unclear("could not be read"),
            ),
            (
                "failures",
                mine(),
                with("failures", json!({ "relay.test": {} })),
                Unclear("incomplete"),
            ),
            (
                "failures that are no object",
                mine(),
                with("failures", Value::Null),
                Unclear("incomplete"),
            ),
            (
                "no device_keys",
                mine(),
                Some(json!({})),
                Unclear("incomplete"),
            ),
            (
                "the user absent",
                mine(),
                Some(json!({ "device_keys": {} })),
                Unclear("incomplete"),
            ),
            (
                "the user's keys no object",
                mine(),
                keys(json!([])),
                Unclear("incomplete"),
            ),
            (
                "an identity section that is no object",
                mine(),
                with("master_keys", json!("x")),
                Unclear("malformed"),
            ),
            (
                "an identity section that is null",
                mine(),
                with("user_signing_keys", Value::Null),
                Unclear("malformed"),
            ),
        ];
        for (case, devices, keys, want) in cases {
            let got = match super::account_unused(&Canned(devices, keys), me, "NEW").await {
                Ok(()) => Unused,
                Err(super::AgentError::AccountInUse(why)) => InUse(why),
                Err(super::AgentError::AccountUnclear(why)) => Unclear(why),
                Err(other) => panic!("{case}: {other:?}"),
            };
            let same = match (&got, &want) {
                (Unused, Unused) => true,
                (InUse(why), InUse(part)) | (Unclear(why), Unclear(part)) => why.contains(part),
                _ => false,
            };
            assert!(same, "{case}: got {got:?}, wanted {want:?}");
        }
    }

    /// The signed device keys a new in-memory device would upload, and its two public
    /// keys as the store gives them.
    async fn new_device(user: &ruma::UserId, device: &str) -> (serde_json::Value, String, String) {
        let machine = super::OlmMachine::new(user, device.into()).await;
        let local = machine.identity_keys();
        for request in machine.outgoing_requests().await.unwrap() {
            if let super::AnyOutgoingRequest::KeysUpload(upload) = request.request() {
                if let Some(keys) = &upload.device_keys {
                    return (
                        serde_json::to_value(keys).unwrap(),
                        local.ed25519.to_base64(),
                        local.curve25519.to_base64(),
                    );
                }
            }
        }
        panic!("a new device has no keys to upload")
    }

    /// Decision 009, 2b, the checks before the identity is published: what the relay files
    /// under this device's ID must be exactly its own signed keys. Real keys of two devices
    /// with the same account and device ID stand for this device and for another's
    /// material filed in its place.
    #[tokio::test]
    async fn a_devices_own_keys_are_told_from_others_filed_under_its_id() {
        use super::OwnEntry::{Absent, ItsOwn, Malformed, NotItsOwn};
        use serde_json::{json, Value};
        let me = <&ruma::UserId>::try_from("@alice:relay.test").unwrap();
        let (mine, ed25519, curve25519) = new_device(me, "NEW").await;
        let (others, _, others_curve25519) = new_device(me, "NEW").await;
        assert_ne!(mine, others);
        let filed = |entry: Value| json!({ "device_keys": { me.as_str(): { "NEW": entry } } });
        let altered = |change: &dyn Fn(&mut Value)| {
            let mut entry = mine.clone();
            change(&mut entry);
            filed(entry)
        };
        let cases: Vec<(&str, Value, super::OwnEntry)> = vec![
            ("its own signed keys", filed(mine.clone()), ItsOwn),
            (
                "nothing filed",
                json!({ "device_keys": { me.as_str(): {} } }),
                Absent,
            ),
            ("the user absent", json!({ "device_keys": {} }), Absent),
            (
                "its keys filed under another device's ID only",
                json!({ "device_keys": { me.as_str(): { "OLD": mine.clone() } } }),
                Absent,
            ),
            ("an empty entry", filed(json!({})), Malformed),
            ("an entry that is no object", filed(json!("x")), Malformed),
            ("a null entry", filed(Value::Null), Malformed),
            (
                "an entry naming another user",
                altered(&|e| e["user_id"] = json!("@bob:relay.test")),
                Malformed,
            ),
            (
                "an entry naming another device",
                altered(&|e| e["device_id"] = json!("OLD")),
                Malformed,
            ),
            (
                "an entry without keys",
                altered(&|e| e["keys"] = json!({})),
                NotItsOwn,
            ),
            // Another device's keys, validly signed by that device, filed under this ID.
            (
                "another device's signed keys",
                filed(others.clone()),
                NotItsOwn,
            ),
            // Its own entry with one key replaced: the signature no longer covers it.
            (
                "its entry with another encryption key",
                altered(&|e| e["keys"]["curve25519:NEW"] = json!(others_curve25519)),
                NotItsOwn,
            ),
            // Its own public keys, but not as it signed them.
            (
                "its keys with something it did not sign",
                altered(&|e| e["algorithms"] = json!(["m.olm.v1.curve25519-aes-sha2"])),
                NotItsOwn,
            ),
            (
                "its keys without their signature",
                altered(&|e| e["signatures"] = json!({})),
                NotItsOwn,
            ),
        ];
        for (case, answer, want) in cases {
            let got = super::own_device_entry(&answer, me, "NEW", &ed25519, &curve25519);
            assert_eq!(got, want, "{case}");
        }
    }

    /// #189: an inbox that fails the store check only because of what run put in it (its
    /// agent socket) is reported as in use while its lock is held, and as before once the
    /// lock is free. A lock file that is a link is never followed.
    #[cfg(unix)]
    #[test]
    fn a_held_inbox_is_reported_as_in_use() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agent")).unwrap();
        for d in [dir.clone(), dir.join("agent")] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let _socket = std::os::unix::net::UnixListener::bind(dir.join("agent/inbox.sock")).unwrap();
        std::fs::write(dir.join("agent.lock"), b"").unwrap();
        std::fs::set_permissions(
            dir.join("agent.lock"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        // Free: the store check's own refusal, as before.
        assert!(matches!(
            super::Claimed::new(&dir, false),
            Err(super::AgentError::StoreUnsafe(why)) if why.contains("inbox.sock")
        ));
        // Held by another open file (as run holds it): in use.
        let run = crate::forkguard::LockFile::open(|| std::fs::File::open(dir.join("agent.lock")))
            .unwrap();
        run.try_lock().unwrap();
        let busy = super::Claimed::new(&dir, false).err().unwrap();
        assert!(matches!(busy, super::AgentError::StoreBusy));
        assert!(
            busy.to_string().contains("run is using this inbox"),
            "{busy}"
        );

        // Held, but the inbox reached through a directory alias: the link refusal, and no
        // look at the lock through the alias.
        let alias = dir.with_extension("alias");
        let _ = std::fs::remove_file(&alias);
        std::os::unix::fs::symlink(&dir, &alias).unwrap();
        assert!(matches!(
            super::Claimed::new(&alias, false),
            Err(super::AgentError::StoreUnsafe(why)) if why.contains("through a link")
        ));
        std::fs::remove_file(&alias).unwrap();
        // Held, with unrelated unsafe contents as well: their own refusal, not in use.
        let other = std::os::unix::net::UnixListener::bind(dir.join("other.sock")).unwrap();
        assert!(matches!(
            super::Claimed::new(&dir, false),
            Err(super::AgentError::StoreUnsafe(why)) if why.contains("other.sock")
        ));
        drop(other);
        std::fs::remove_file(dir.join("other.sock")).unwrap();
        // Held, with a socket of the endpoint's name in another folder: refused as before.
        std::fs::create_dir(dir.join("elsewhere")).unwrap();
        std::fs::set_permissions(
            dir.join("elsewhere"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let misplaced =
            std::os::unix::net::UnixListener::bind(dir.join("elsewhere/inbox.sock")).unwrap();
        assert!(matches!(
            super::Claimed::new(&dir, false),
            Err(super::AgentError::StoreUnsafe(why)) if why.contains("elsewhere")
        ));
        drop(misplaced);
        std::fs::remove_dir_all(dir.join("elsewhere")).unwrap();

        // A link in the lock's place, to a held lock elsewhere: refused by the walk, not
        // followed.
        let elsewhere = dir.with_extension("lock");
        std::fs::write(&elsewhere, b"").unwrap();
        let other_lock =
            crate::forkguard::LockFile::open(|| std::fs::File::open(&elsewhere)).unwrap();
        other_lock.try_lock().unwrap();
        drop(run);
        std::fs::remove_file(dir.join("agent.lock")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("agent.lock")).unwrap();
        assert!(!super::held_elsewhere(&dir));
        assert!(matches!(
            super::Claimed::new(&dir, false),
            Err(super::AgentError::StoreUnsafe(_))
        ));
        drop(other_lock);
        std::fs::remove_file(&elsewhere).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #214: whether a store has key-store entries is what its `crypto/` folder holds when
    /// the store is claimed, under its lock: any entry counts. A new store has none.
    /// Neither has a folder that was only claimed before (an `init` that stopped before
    /// its keys were made leaves exactly that: the lock and an empty `crypto/`).
    ///
    /// Each folder here is claimed once: this test never takes a lock a second time on a
    /// file that a child process started by another test could still hold open.
    #[cfg(unix)]
    #[test]
    fn a_store_has_key_store_entries_only_if_its_crypto_folder_holds_something() {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("held-keys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let private = |path: &std::path::Path| {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(path)
                .unwrap();
        };

        // A new store, and what claiming it makes.
        let new = super::Claimed::new(&root.join("new"), true).unwrap();
        assert!(!new.has_key_store_entries(), "a new store");
        let mut made: Vec<_> = std::fs::read_dir(new.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        made.sort();
        assert_eq!(made, ["agent.lock", "crypto"]);

        // The same on disk, there before the claim: the folder a second `init` finds.
        let before = root.join("claimed-before");
        private(&before.join("crypto"));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(before.join("agent.lock"))
            .unwrap();
        let again = super::Claimed::new(&before, true).unwrap();
        assert!(
            !again.has_key_store_entries(),
            "a folder that was only claimed before"
        );

        // Anything in the library's folder: the store has key-store entries.
        let keys = root.join("with-keys");
        private(&keys.join("crypto"));
        std::fs::write(keys.join("crypto/synthetic.sqlite3"), b"synthetic").unwrap();
        let held = super::Claimed::new(&keys, false).unwrap();
        assert!(
            held.has_key_store_entries(),
            "a store with something in crypto/"
        );

        // A folder that cannot be listed is not an empty one: the claim is refused. (Not
        // shown for a superuser, whom the mode does not stop.)
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            let closed = root.join("unreadable");
            private(&closed.join("crypto"));
            std::fs::write(closed.join("crypto/synthetic.sqlite3"), b"synthetic").unwrap();
            let mode = |m: u32| {
                std::fs::set_permissions(closed.join("crypto"), std::fs::Permissions::from_mode(m))
                    .unwrap()
            };
            mode(0o300);
            let refused = super::Claimed::new(&closed, false);
            mode(0o700);
            assert!(
                refused.is_err(),
                "a key store that cannot be listed was claimed"
            );
        }

        drop((new, again, held));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The rule itself, for what a listing can give first: nothing is an empty folder, an
    /// entry is something, and an entry that cannot be read is an error, never "empty".
    #[test]
    fn a_folder_whose_first_entry_cannot_be_read_is_not_empty() {
        use std::io::{Error, ErrorKind};
        assert!(!super::holds_something::<()>(None).unwrap());
        assert!(super::holds_something(Some(Ok(()))).unwrap());
        let unread =
            super::holds_something::<()>(Some(Err(Error::from(ErrorKind::PermissionDenied))));
        assert_eq!(unread.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }

    /// Staging of `unsupported` answers is bounded where it starts, and each keeps the
    /// deadline it got when its request was seen: taken late, an expired one is gone,
    /// not given a new deadline.
    #[test]
    fn staged_unsupported_answers_are_bounded_and_keep_their_first_deadline() {
        use super::Staged;
        let t0 = OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000);
        let grace = crate::inbox::NO_DEADLINE_GRACE;
        let mut staged = Staged::default();
        for n in 0..crate::release::MAX_OWED {
            assert!(staged.push("pairing-0001", &format!("req-{n}"), t0), "{n}");
        }
        assert_eq!(staged.count.staged(), crate::release::MAX_OWED);
        assert!(!staged.push("pairing-0001", "req-overflow", t0));
        assert_eq!(staged.next_deadline(), Some(t0 + grace));
        // Taken just before the deadline: all there, with the first deadline.
        let taken = staged.take(t0 + grace - time::Duration::seconds(1));
        assert_eq!(taken.len(), crate::release::MAX_OWED);
        assert!(taken.iter().all(|(_, _, until)| *until == t0 + grace));
        assert!(staged.take(t0).is_empty(), "taken twice");
        // Staged, then taken late: nothing.
        assert!(staged.push("pairing-0001", "req-late", t0));
        assert!(staged.take(t0 + grace).is_empty());
        assert_eq!(staged.next_deadline(), None);
        // Room again once expired entries are gone.
        for n in 0..crate::release::MAX_OWED {
            assert!(staged.push("pairing-0001", &format!("old-{n}"), t0));
        }
        assert!(staged.push("pairing-0001", "after-expiry", t0 + grace));
    }

    /// Staged and owed answers share one bound: with the desk holding all but one
    /// owed answer, staging takes one more and then refuses; the desk refuses while
    /// staging holds the rest.
    #[test]
    fn staging_and_the_desk_share_one_bound() {
        use super::Staged;
        use crate::release::{Desk, MAX_OWED};
        let t0 = OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000);
        let until = t0 + time::Duration::hours(1);
        let mut staged = Staged::default();
        let mut desk = Desk::default();
        desk.share_owed_count(staged.count.clone());
        for n in 0..MAX_OWED - 1 {
            assert!(
                desk.refuse("pairing-0001", &format!("req-{n}"), until),
                "{n}"
            );
        }
        assert!(staged.push("pairing-0001", "staged-1", t0));
        assert!(
            !staged.push("pairing-0001", "staged-2", t0),
            "beyond the bound"
        );
        assert!(
            !desk.refuse("pairing-0001", "one-more", until),
            "beyond the bound"
        );
        assert_eq!(staged.count.total(), MAX_OWED);
        // Moving the staged one to the desk keeps the total.
        let taken = staged.take(t0);
        assert_eq!(staged.count.total(), MAX_OWED - 1);
        for (pairing, request, until) in taken {
            assert!(desk.unsupported(&pairing, &request, until));
        }
        assert_eq!(staged.count.total(), MAX_OWED);
    }

    use ruma::{events::ToDeviceEventType, user_id, OwnedUserId};

    use super::*;

    /// Mutation (#49): the /sync check never panics, and a response it passes has a sync
    /// position within its bound.
    #[test]
    fn mutated_sync_responses_are_checked_without_panic() {
        use crate::mutate::{each_case, mutate_value};
        let seed = json!({
            "next_batch": "s72594_4483_1934",
            "to_device": { "events": [{ "type": "m.room.encrypted", "content": {} }] },
            "device_lists": { "changed": ["@a:x"] },
            "rooms": { "join": { "!r:x": {
                "state": { "events": [] },
                "timeline": { "events": [{ "type": "m.room.encrypted", "content": {} }] }
            } } }
        });
        each_case(
            "agent::check_sync",
            0xEC,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let mutant = mutate_value(rng, &seed);
                if check_sync(&mutant).is_ok() {
                    let position = mutant["next_batch"].as_str().unwrap();
                    assert!((1..=MAX_SYNC_TOKEN).contains(&position.len()));
                }
            },
        );
    }

    /// The sync position and the parts of a /sync response the agent reads are checked
    /// before any of it is used; anything else is a protocol error for the whole response.
    #[test]
    fn a_sync_response_is_checked_whole_before_use() {
        let event = json!({ "type": "m.room.encrypted", "content": {} });
        let room = json!({ "timeline": { "events": [event] }, "state": { "events": [] } });
        let good = [
            json!({ "next_batch": "s1" }),
            json!({ "next_batch": "s".repeat(MAX_SYNC_TOKEN) }),
            json!({ "next_batch": "s1", "rooms": null }),
            json!({ "next_batch": "s1", "to_device": null }),
            json!({ "next_batch": "s1", "to_device": {} }),
            json!({ "next_batch": "s1", "to_device": { "events": [] } }),
            json!({ "next_batch": "s1", "rooms": { "leave": {} } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": room } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": {} } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "timeline": { "events": null } } } } }),
        ];
        for v in &good {
            assert!(check_sync(v).is_ok(), "{v}");
        }
        let bad = [
            json!([]),
            json!({}),
            json!({ "next_batch": 1 }),
            json!({ "next_batch": "" }),
            json!({ "next_batch": "s".repeat(MAX_SYNC_TOKEN + 1) }),
            json!({ "next_batch": "s1", "to_device": [] }),
            json!({ "next_batch": "s1", "to_device": "x" }),
            json!({ "next_batch": "s1", "to_device": 1 }),
            json!({ "next_batch": "s1", "rooms": [] }),
            json!({ "next_batch": "s1", "rooms": { "join": [] } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": [] } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "timeline": [] } } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "state": "x" } } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "timeline": { "events": {} } } } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "timeline": { "events": [1] } } } } }),
            json!({ "next_batch": "s1", "rooms": { "join": { "!r:x": { "state": { "events": [null] } } } } }),
        ];
        for v in &bad {
            assert!(
                matches!(check_sync(v), Err(AgentError::Protocol("sync"))),
                "{v}"
            );
        }
    }

    /// The drop log keeps the most recent reasons only, and counts all of them.
    #[test]
    fn the_drop_log_is_bounded_and_counts_everything() {
        let mut log = DropLog::default();
        for _ in 0..MAX_DROPS_KEPT {
            log.push(DropReason::Replayed);
        }
        for _ in 0..1000 {
            log.push(DropReason::NotEncrypted);
        }
        log.push(DropReason::Undecryptable);
        assert_eq!(log.recent.len(), MAX_DROPS_KEPT);
        assert_eq!(log.recent.back(), Some(&DropReason::Undecryptable));
        assert!(!log.recent.contains(&DropReason::Replayed));
        assert_eq!(log.total, MAX_DROPS_KEPT as u64 + 1001);
    }

    fn request(recipients: &[(&str, DeviceIdOrAllDevices)]) -> ToDeviceRequest {
        let mut messages: BTreeMap<OwnedUserId, BTreeMap<DeviceIdOrAllDevices, _>> =
            BTreeMap::new();
        for (user, device) in recipients {
            let content = Raw::new(&json!({})).unwrap().cast_unchecked();
            messages
                .entry(UserId::parse(*user).unwrap())
                .or_default()
                .insert(device.clone(), content);
        }
        ToDeviceRequest {
            event_type: ToDeviceEventType::RoomEncrypted,
            txn_id: TransactionId::new(),
            messages,
        }
    }

    fn device(id: &str) -> DeviceIdOrAllDevices {
        DeviceIdOrAllDevices::DeviceId(id.into())
    }

    #[test]
    fn room_keys_go_to_exactly_the_pinned_device_or_nowhere() {
        let bob = user_id!("@bob-agent:relay.example");
        let ok = request(&[("@bob-agent:relay.example", device("BOBDEVICE"))]);
        assert_eq!(key_batch([&ok], bob, "BOBDEVICE"), KeyBatch::ExactlyPinned);
        assert_eq!(
            key_batch([&ok, &ok], bob, "BOBDEVICE"),
            KeyBatch::ExactlyPinned
        );
        assert_eq!(
            key_batch(std::iter::empty(), bob, "BOBDEVICE"),
            KeyBatch::Empty
        );
        assert_eq!(
            key_batch([&request(&[])], bob, "BOBDEVICE"),
            KeyBatch::Empty
        );

        let second_device = request(&[
            ("@bob-agent:relay.example", device("BOBDEVICE")),
            ("@bob-agent:relay.example", device("OTHER")),
        ]);
        let wildcard = request(&[("@bob-agent:relay.example", DeviceIdOrAllDevices::AllDevices)]);
        let other_account = request(&[("@carol-agent:relay.example", device("BOBDEVICE"))]);
        for bad in [&second_device, &wildcard, &other_account] {
            assert_eq!(key_batch([bad], bob, "BOBDEVICE"), KeyBatch::Other);
            assert_eq!(key_batch([&ok, bad], bob, "BOBDEVICE"), KeyBatch::Other);
        }
    }

    #[test]
    fn key_answers_must_be_well_formed_successful_and_scoped() {
        let alice = user_id!("@alice-agent:relay.example");
        let asked = [alice];
        let ok = |v: Value| key_answer_is_well_formed(&v, &asked).is_ok();
        assert!(ok(json!({})));
        assert!(ok(
            json!({ "failures": {}, "device_keys": { "@alice-agent:relay.example": {} } })
        ));
        assert!(ok(
            json!({ "master_keys": { "@alice-agent:relay.example": {} }, "unrelated": 1 })
        ));
        // Not an answer at all.
        assert!(!ok(json!([])) && !ok(json!("ok")) && !ok(json!(null)));
        // A reported failure, in any form.
        assert!(!ok(json!({ "failures": { "relay.example": {} } })));
        assert!(!ok(json!({ "failures": "timeout" })) && !ok(json!({ "failures": null })));
        // A section that is not an object of accounts.
        for section in [
            "device_keys",
            "master_keys",
            "self_signing_keys",
            "user_signing_keys",
        ] {
            assert!(!ok(json!({ section: [] })), "{section}");
            assert!(!ok(json!({ section: "x" })), "{section}");
            assert!(!ok(json!({ section: null })), "{section}");
            // An account that was not asked about.
            assert!(
                !ok(json!({ section: { "@mallory:relay.example": {} } })),
                "{section}"
            );
        }
    }

    #[test]
    fn automatic_to_device_requests_are_refused() {
        for event_type in [
            "m.room_key_request",
            "m.dummy",
            "m.room.encrypted",
            "m.room_key.withheld",
            "m.key.verification.request",
        ] {
            for recipient in [
                device("BOBDEVICE"),
                device("OTHER"),
                DeviceIdOrAllDevices::AllDevices,
            ] {
                let mut r = request(&[("@bob-agent:relay.example", recipient)]);
                r.event_type = event_type.into();
                assert!(
                    !automatic_request_allowed(&AnyOutgoingRequest::ToDeviceRequest(r)),
                    "{event_type}"
                );
            }
        }
    }

    #[test]
    fn an_empty_key_batch_is_not_evidence() {
        // A key was just sent to exactly the pinned device.
        assert!(sharing_allowed(KeyBatch::ExactlyPinned, None, "session-1"));
        // Nothing was sent now, but this very session's key was sent before.
        assert!(sharing_allowed(
            KeyBatch::Empty,
            Some("session-1"),
            "session-1"
        ));
        // No eligible recipient before any key was shared: refuse.
        assert!(!sharing_allowed(KeyBatch::Empty, None, "session-1"));
        // Nothing sent now, and the earlier key was for another session: refuse.
        assert!(!sharing_allowed(
            KeyBatch::Empty,
            Some("session-0"),
            "session-1"
        ));
        // Any other recipient: refuse, whatever was shared before.
        assert!(!sharing_allowed(
            KeyBatch::Other,
            Some("session-1"),
            "session-1"
        ));
        // A message with no session cannot be accounted for.
        assert!(!sharing_allowed(KeyBatch::ExactlyPinned, None, ""));
        assert!(!sharing_allowed(KeyBatch::Empty, Some(""), ""));
    }
}
