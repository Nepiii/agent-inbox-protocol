//! Encrypted events that the relay has not accepted yet (spec 8.5, G10b).
//!
//! The queue lives in two places: in memory, and in the encryption library's encrypted
//! store. One rule keeps them honest when a write is interrupted or fails:
//!
//! **Whatever is in the store is also in memory.** An entry is added to memory first and
//! then written; an entry is removed from the store first and only then from memory. So
//! nothing that was deleted from memory can come back from the store after a restart. The
//! task that writes the store also forgets what a confirmed write left out, so a removal is
//! finished whether or not whoever asked for it still waits.
//!
//! Writes are made by one task, one at a time and each to its end, in the order of the
//! changes they record. Dropping the future of whoever asked for a write does not stop
//! or delay it, so an older state of the queue can never be written after a newer one.
//! A handle to the queue ([`Queue`] is cheap to clone) can prune it while the agent
//! itself is busy with the relay.

use std::{
    collections::BTreeSet,
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::owner::{Earlier, ReplyEnd, ReplyFate, ReplyNote};
use crate::release::ItemKey;

/// The most encrypted events that may wait for the relay at one time.
pub(crate) const MAX_QUEUED: usize = 64;

/// One encrypted room event waiting for the relay: ciphertext and routing only, never
/// plaintext or a key. The transaction ID makes a retry idempotent at the relay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Outgoing {
    pub pairing_id: String,
    pub room_id: String,
    pub txn_id: String,
    /// The `m.room.encrypted` content as JSON text.
    pub content: String,
    /// At this time the event is deleted instead of delivered.
    #[serde(with = "time::serde::rfc3339")]
    pub keep_until: OffsetDateTime,
    /// Only for a reply released to a contact: what its end is told by, also after a restart
    /// (#363). An entry without it (a refusal, a question, one that an older version stored)
    /// ends without a word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<ReplyNote>,
}

/// The end of a reply that the owner has not been told yet. It holds nothing that could be
/// sent, and is kept apart from the entries: no delivery, deadline or limit of theirs sees it.
#[derive(Clone, Debug)]
pub(crate) struct Untold {
    pub pairing_id: String,
    pub note: ReplyNote,
    pub why: ReplyEnd,
    /// When it ended: its own deadline if that was reached.
    pub at: OffsetDateTime,
    /// In memory only: the entry it was, if its end is told as that of a watched reply. Every
    /// other one is told as of an earlier run ([`Queue::earlier`]).
    txn_id: Option<String>,
}

impl Untold {
    /// Whether it is kept no longer.
    fn over(&self, now: OffsetDateTime) -> bool {
        now - self.at >= UNTOLD_KEPT
    }
}

/// How often an open inbox looks for ends that are kept no longer.
const TIDIED_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The most ends that are kept untold, and for how long after the end.
pub(crate) const MAX_UNTOLD: usize = 64;
pub(crate) const UNTOLD_KEPT: time::Duration = time::Duration::days(30);

/// Before any time that a clock shows.
const DUE_LONG_AGO: OffsetDateTime = match time::Date::from_ordinal_date(1, 1) {
    Ok(day) => day.midnight().assume_utc(),
    Err(_) => OffsetDateTime::UNIX_EPOCH,
};

/// One element of the stored list: an entry, or an end that was not told yet. The end is
/// written in the form of an entry that was due in the year 1 and has no room, no transaction
/// ID and no content: v0.2.2, v0.3.0 and v0.3.1 were seen to delete it when they open the store,
/// before any delivery, with a clock that works. This version tells it by its form, whatever the
/// clock says.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Stored {
    #[serde(flatten)]
    event: Outgoing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended: Option<Ended>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Ended {
    why: StoredEnd,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum StoredEnd {
    Confirmed,
    TimeOver,
    Stopped,
    #[serde(other)]
    Unknown,
}

impl Stored {
    pub fn waiting(event: Outgoing) -> Self {
        Self { event, ended: None }
    }

    fn untold(untold: &Untold) -> Self {
        let why = match untold.why {
            ReplyEnd::Relayed => StoredEnd::Confirmed,
            ReplyEnd::TimeOver => StoredEnd::TimeOver,
            ReplyEnd::Stopped => StoredEnd::Stopped,
            ReplyEnd::Unknown => StoredEnd::Unknown,
        };
        Self {
            event: Outgoing {
                pairing_id: untold.pairing_id.clone(),
                room_id: String::new(),
                txn_id: String::new(),
                content: String::new(),
                keep_until: DUE_LONG_AGO,
                owner: Some(untold.note),
            },
            ended: Some(Ended { why, at: untold.at }),
        }
    }

    /// Takes the stored list apart. What is marked as ended, or could not be sent, is never an
    /// entry, whatever else it says.
    pub fn apart(stored: Vec<Self>) -> (Vec<Outgoing>, Vec<Untold>) {
        let (mut waiting, mut untold) = (Vec::new(), Vec::new());
        for Self { event, ended } in stored {
            match (ended, event.owner) {
                (Some(ended), Some(note)) => untold.push(Untold {
                    pairing_id: event.pairing_id,
                    note,
                    why: match ended.why {
                        StoredEnd::Confirmed => ReplyEnd::Relayed,
                        StoredEnd::TimeOver => ReplyEnd::TimeOver,
                        StoredEnd::Stopped => ReplyEnd::Stopped,
                        StoredEnd::Unknown => ReplyEnd::Unknown,
                    },
                    at: ended.at,
                    txn_id: None,
                }),
                (None, _) if !event.txn_id.is_empty() && !event.content.is_empty() => {
                    waiting.push(event);
                }
                _ => {}
            }
        }
        (waiting, untold)
    }
}

/// Why [`Queue::deliver`] stopped.
#[derive(Debug)]
pub(crate) enum Undelivered<E> {
    /// The store could not be written; the queue has stopped.
    Store(String),
    /// `send` failed for an entry, which stays queued.
    Send(E),
}

/// A reply whose outcome the owner is told: what became of its entry, kept in memory only
/// until the owner took it ([`Queue::forget_reply`]).
struct Watched {
    /// The pairing and the request it answers.
    key: (String, String),
    txn_id: String,
    until: OffsetDateTime,
    /// Set once and never changed.
    end: Option<ReplyEnd>,
}

fn watch(watched: &mut Vec<Watched>, key: (&str, &str), txn_id: &str, until: OffsetDateTime) {
    let key = (key.0.to_owned(), key.1.to_owned());
    watched.retain(|w| w.key != key);
    // More than the queue holds are here only if nobody takes the ends: the oldest goes,
    // and is "not known" from then on.
    if watched.len() >= 2 * MAX_QUEUED {
        let oldest = watched.iter().position(|w| w.end.is_some()).unwrap_or(0);
        watched.remove(oldest);
    }
    watched.push(Watched {
        key,
        txn_id: txn_id.to_owned(),
        until,
        end: None,
    });
}

/// Where the queue is kept at rest. A write replaces everything stored before.
pub(crate) trait QueueStore: Send + 'static {
    fn write(&self, entries: Vec<Stored>) -> impl Future<Output = Result<(), String>> + Send;
}

struct Entry {
    event: Outgoing,
    /// The number of the first write that contains it (0 for what the store held when
    /// the queue was opened). It may be delivered only once the store has confirmed
    /// that write: nothing is dispatched that is not stored (agent requester G6).
    added_in: u64,
    /// Set when its removal has been sent to the store: the number of the first write
    /// that no longer contains it. It is no longer delivered, and the writing task takes it
    /// out of memory when the store has confirmed that write or a later one.
    leaving: Option<u64>,
}

/// What is kept alive for as long as a write is on its way.
type HeldOpen = Arc<dyn std::any::Any + Send + Sync>;

type Job = (
    u64,
    Vec<Stored>,
    tokio::sync::oneshot::Sender<Result<(), String>>,
    HeldOpen,
);

struct Inner {
    /// To the one task that writes the store. A snapshot sent here is written in the
    /// order it was sent, to the end, whether or not its sender is still waiting.
    writer: tokio::sync::mpsc::UnboundedSender<Job>,
    /// Shared with the writing task, which forgets what the store has confirmed as gone.
    entries: Arc<Mutex<Vec<Entry>>>,
    /// The ends that the owner was not told yet, oldest first. Changed only with the entries
    /// locked, and then written in the same write as they are.
    untold: Mutex<Vec<Untold>>,
    /// Pairings that are revoked or halted. Their entries are due at once.
    gone: Mutex<BTreeSet<String>>,
    /// The replies being watched. Locked after the entries, never before.
    watched: Mutex<Vec<Watched>>,
    /// This owner's own questions, by the same rules but apart: the ID of a question somebody
    /// asked here is theirs to choose, and may be that of one asked from here.
    questions: Mutex<Vec<Watched>>,
    /// Set when a write failed: memory and store may differ.
    failed: Arc<AtomicBool>,
    /// Counts every change of the entries or of `gone`, and every confirmed write.
    version: Arc<tokio::sync::watch::Sender<u64>>,
    /// The number of the last write the store confirmed. Writes are confirmed in order.
    confirmed: Arc<std::sync::atomic::AtomicU64>,
    /// The number of the last write sent to the writing task. Only changed with the
    /// entries locked, so the numbers are in the order of the writes.
    writes: std::sync::atomic::AtomicU64,
    /// The last of them that forgets an end because the owner was told.
    told_in: std::sync::atomic::AtomicU64,
    held_open: HeldOpen,
}

/// The queue. Cheap to clone; all clones are the same queue.
#[derive(Clone)]
pub(crate) struct Queue(Arc<Inner>);

impl Queue {
    /// `stored` is what the store held when it was opened. `held_open` is kept for as
    /// long as the queue exists and, beyond that, until the last write that was asked
    /// for has finished (the agent passes its store lock, so that the store is not
    /// opened again while a write is still on its way). Must be called inside a tokio
    /// runtime: the writing task is started here.
    pub fn new<S: QueueStore>(
        store: S,
        stored: Vec<Stored>,
        held_open: impl Send + Sync + 'static,
    ) -> Self {
        let (writer, mut jobs) = tokio::sync::mpsc::unbounded_channel::<Job>();
        let failed = Arc::new(AtomicBool::new(false));
        let write_failed = failed.clone();
        let version = Arc::new(tokio::sync::watch::Sender::new(0));
        let confirmed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (announce, confirm) = (version.clone(), confirmed.clone());
        let (stored, untold) = Stored::apart(stored);
        let stored = stored.into_iter().map(|event| Entry {
            event,
            added_in: 0,
            leaving: None,
        });
        let entries = Arc::new(Mutex::new(stored.collect::<Vec<_>>()));
        let kept = entries.clone();
        // The only place the store is written. A write is never abandoned half-way:
        // dropping the future of whoever asked for it does not reach this task, and
        // the next write is not started before this one has finished.
        tokio::spawn(async move {
            while let Some((number, snapshot, done, held_open)) = jobs.recv().await {
                let written = store.write(snapshot).await;
                // The write is over. Whoever is told so may open the store again at once.
                drop(held_open);
                if written.is_err() {
                    write_failed.store(true, Ordering::SeqCst);
                    // Announced too: whoever waits for this entry's fate (a grant's
                    // report) learns of it even if no caller waits for the write.
                    announce.send_modify(|v| *v += 1);
                } else if !write_failed.load(Ordering::SeqCst) {
                    // What this write holds is stored from now on; a delivery waiting
                    // for it is woken. Exactly what it and every earlier one left out is
                    // forgotten, whether or not whoever asked still waits. An entry that a
                    // later removal marked meanwhile is still in the store, in this very
                    // write, and stays in memory until its own write is confirmed.
                    confirm.store(number, Ordering::SeqCst);
                    kept.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .retain(|e| e.leaving.is_none_or(|left_out_by| left_out_by > number));
                    announce.send_modify(|v| *v += 1);
                }
                let _ = done.send(written);
            }
        });
        Self(Arc::new(Inner {
            writer,
            entries,
            untold: Mutex::new(untold),
            gone: Mutex::default(),
            watched: Mutex::default(),
            questions: Mutex::default(),
            failed,
            version,
            confirmed,
            writes: std::sync::atomic::AtomicU64::new(0),
            told_in: std::sync::atomic::AtomicU64::new(0),
            held_open: Arc::new(held_open),
        }))
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// What became of the entry with this transaction ID, as far as this process knows.
    pub fn settlement(&self, txn_id: &str) -> crate::owner::Settlement {
        use crate::owner::Settlement;
        let entries = self.entries();
        match entries.iter().find(|e| e.event.txn_id == txn_id) {
            None => Settlement::Gone,
            Some(e) if e.leaving.is_some() => Settlement::Gone,
            Some(e) if self.stored(e) => Settlement::Queued,
            Some(_) if self.failed() => Settlement::Failed,
            Some(_) => Settlement::Pending,
        }
    }

    /// Watches the reply that is about to be stored under `txn_id`. Called before it is: the
    /// relay may have it before whoever stored it goes on. An earlier try for the same request
    /// is forgotten.
    pub fn watch_reply(&self, key: (&str, &str), txn_id: &str, until: OffsetDateTime) {
        watch(&mut self.watched(), key, txn_id, until);
    }

    /// The same for a question of this owner, by its own ID.
    pub fn watch_question(&self, key: (&str, &str), txn_id: &str, until: OffsetDateTime) {
        watch(&mut self.questions(), key, txn_id, until);
    }

    /// What is known of a watched reply now. That its entry is gone says nothing by itself.
    pub fn reply_fate(&self, key: (&str, &str)) -> ReplyFate {
        let entries = self.entries();
        self.fate(&entries, &self.watched(), key)
    }

    /// The same for a watched question.
    pub fn question_fate(&self, key: (&str, &str)) -> ReplyFate {
        let entries = self.entries();
        self.fate(&entries, &self.questions(), key)
    }

    /// The question was answered, or nothing more is told of its way.
    pub fn forget_question(&self, key: (&str, &str)) {
        self.questions()
            .retain(|w| w.key.0 != key.0 || w.key.1 != key.1);
    }

    fn fate(&self, entries: &[Entry], watched: &[Watched], key: (&str, &str)) -> ReplyFate {
        let Some(w) = watched
            .iter()
            .find(|w| w.key.0 == key.0 && w.key.1 == key.1)
        else {
            return ReplyFate::Ended(ReplyEnd::Unknown);
        };
        let waits = || entries.iter().any(|e| e.event.txn_id == w.txn_id);
        match w.end {
            Some(end) => ReplyFate::Ended(end),
            None if self.failed() || !waits() => ReplyFate::Ended(ReplyEnd::Unknown),
            None => ReplyFate::OnItsWay(w.until),
        }
    }

    /// Its outcome was taken, or is told in another way.
    pub fn forget_reply(&self, key: (&str, &str)) {
        self.watched()
            .retain(|w| w.key.0 != key.0 || w.key.1 != key.1);
    }

    /// The first end of an entry is the one that counts.
    fn ended(&self, txn_id: &str, end: ReplyEnd) {
        for mut watched in [self.watched(), self.questions()] {
            if let Some(w) = watched.iter_mut().find(|w| w.txn_id == txn_id) {
                w.end.get_or_insert(end);
            }
        }
    }

    fn questions(&self) -> std::sync::MutexGuard<'_, Vec<Watched>> {
        self.0.questions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn watched(&self) -> std::sync::MutexGuard<'_, Vec<Watched>> {
        self.0.watched.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True once the store has confirmed a write that contains the entry. A write that
    /// failed is never confirmed, and no later write is either.
    fn stored(&self, entry: &Entry) -> bool {
        self.0.confirmed.load(Ordering::SeqCst) >= entry.added_in
    }

    /// True while the entry with this transaction ID is stored and not being removed:
    /// it may still be delivered.
    pub fn holds(&self, txn_id: &str) -> bool {
        self.entries()
            .iter()
            .any(|e| e.event.txn_id == txn_id && e.leaving.is_none())
    }

    /// The oldest entry for which a delivery may be begun at `now`: not due, not being
    /// removed, and of a pairing that is not gone. To be asked immediately before the
    /// delivery is begun, with the time as it then is.
    pub fn first(&self, now: OffsetDateTime) -> Option<Outgoing> {
        let gone = self.gone();
        self.entries()
            .iter()
            .find(|e| {
                e.leaving.is_none()
                    && self.stored(e)
                    && now < e.event.keep_until
                    && !gone.contains(&e.event.pairing_id)
            })
            .map(|e| e.event.clone())
    }

    /// Deletes what is due, then hands the remaining entries to `send`, oldest first,
    /// and deletes each one that `send` accepted. Stops at the first failure. Which
    /// entry may be sent is decided anew, on a fresh reading of `clock`, immediately
    /// before every single `send`: an entry that fell due, or whose pairing went, while
    /// an earlier step was waiting is not begun.
    pub async fn deliver<E, F: Future<Output = Result<(), E>>>(
        &self,
        clock: impl Fn() -> OffsetDateTime,
        send: impl Fn(Outgoing) -> F,
    ) -> Result<(), Undelivered<E>> {
        loop {
            self.prune(clock()).await.map_err(Undelivered::Store)?;
            let Some(next) = self.first(clock()) else {
                return Ok(());
            };
            let txn_id = next.txn_id.clone();
            send(next).await.map_err(Undelivered::Send)?;
            // Only here: the relay answered this very event with success. Known whatever
            // becomes of the removal.
            self.ended(&txn_id, ReplyEnd::Relayed);
            self.remove_as(&txn_id, ReplyEnd::Relayed, clock())
                .await
                .map_err(Undelivered::Store)?;
        }
    }

    /// One try for this watched reply, and only if it is the next to go: nothing else is
    /// delivered by this, and nothing that waits is overtaken. As in [`Queue::deliver`], what
    /// is due or gone is deleted first, and the store has confirmed that; what may be sent is
    /// decided after that wait. So is whether it may still be begun: `may`.
    pub async fn deliver_reply<E, F: Future<Output = Result<(), E>>>(
        &self,
        key: (&str, &str),
        clock: impl Fn() -> OffsetDateTime,
        may: impl Fn() -> bool,
        send: impl FnOnce(Outgoing) -> F,
    ) -> Result<(), Undelivered<E>> {
        self.prune(clock()).await.map_err(Undelivered::Store)?;
        let txn_id = {
            let watched = self.watched();
            let of = |w: &&Watched| w.key.0 == key.0 && w.key.1 == key.1 && w.end.is_none();
            watched.iter().find(of).map(|w| w.txn_id.clone())
        };
        let next = self.first(clock()).filter(|_| !self.failed() && may());
        let Some(next) = next.filter(|next| Some(&next.txn_id) == txn_id.as_ref()) else {
            return Ok(());
        };
        let txn_id = next.txn_id.clone();
        send(next).await.map_err(Undelivered::Send)?;
        self.ended(&txn_id, ReplyEnd::Relayed);
        self.remove_as(&txn_id, ReplyEnd::Relayed, clock())
            .await
            .map_err(Undelivered::Store)
    }

    /// True once a write failed. Nothing more is queued or delivered then.
    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::SeqCst)
    }

    /// A pairing was revoked or halted: from this moment its entries are not delivered
    /// and are due for deletion.
    pub fn mark_gone(&self, pairing_id: &str) {
        let added = self
            .0
            .gone
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pairing_id.to_owned());
        if added {
            self.changed();
        }
    }

    pub fn is_gone(&self, pairing_id: &str) -> bool {
        self.gone().contains(pairing_id)
    }

    /// The earliest time at which an entry is due for deletion: its own deadline, or at
    /// once if its pairing is gone. An entry whose removal is with the writing task is not
    /// due: that task finishes it by itself (after a failed write the queue has stopped).
    /// `None` if there is no other entry, or after a failed write.
    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        if self.failed() {
            return None;
        }
        let gone = self.gone();
        self.entries()
            .iter()
            .filter(|e| e.leaving.is_none())
            .map(|e| {
                if gone.contains(&e.event.pairing_id) {
                    OffsetDateTime::UNIX_EPOCH
                } else {
                    e.event.keep_until
                }
            })
            .min()
    }

    /// A number that changes whenever the entries or the gone pairings change.
    pub fn version(&self) -> u64 {
        *self.0.version.borrow()
    }

    /// Returns once [`Queue::version`] is no longer `seen`.
    pub async fn changed_since(&self, seen: u64) {
        let mut version = self.0.version.subscribe();
        let _ = version.wait_for(|now| *now != seen).await;
    }

    /// Adds an entry: to memory at once, then to the store. Nothing is awaited before
    /// the entry is in memory and its write is on its way.
    pub async fn push(&self, entry: Outgoing) -> Result<(), String> {
        let written = {
            let mut entries = self.entries();
            // The number of the write about to be sent, which is the first to hold it.
            let number = self.0.writes.load(Ordering::SeqCst) + 1;
            entries.push(Entry {
                event: entry,
                added_in: number,
                leaving: None,
            });
            let (sent, written) = self.submit(&entries);
            debug_assert_eq!(sent, number);
            written
        };
        self.changed();
        Self::confirmed(written).await
    }

    /// Deletes the entry with this transaction ID: from the store, then from memory.
    #[cfg(test)]
    pub async fn remove(&self, txn_id: &str) -> Result<(), String> {
        self.remove_as(txn_id, ReplyEnd::Unknown, OffsetDateTime::now_utc())
            .await
    }

    /// The same, for this reason.
    async fn remove_as(
        &self,
        txn_id: &str,
        end: ReplyEnd,
        now: OffsetDateTime,
    ) -> Result<(), String> {
        self.remove_where(now, |e| (e.txn_id == txn_id).then_some(end))
            .await
    }

    /// The replies of an earlier run: their untold ends, and those that still wait, which are
    /// watched from now on. In the order of the yeses.
    pub fn earlier(&self) -> Vec<Earlier> {
        let entries = self.entries();
        let mut earlier: Vec<Earlier> = Vec::new();
        for u in self.untold().iter().filter(|u| u.txn_id.is_none()) {
            earlier.push(Earlier {
                key: ItemKey {
                    pairing_id: u.pairing_id.clone(),
                    request_id: String::new(),
                },
                note: u.note,
                fate: ReplyFate::Ended(u.why),
                at: u.at,
            });
        }
        let before = entries
            .iter()
            .filter(|e| e.added_in == 0 && e.leaving.is_none());
        for e in before {
            let Some(note) = e.event.owner else { continue };
            let (key, until) = (
                ItemKey {
                    pairing_id: e.event.pairing_id.clone(),
                    request_id: e.event.txn_id.clone(),
                },
                e.event.keep_until,
            );
            self.watch_reply((&key.pairing_id, &key.request_id), &key.request_id, until);
            earlier.push(Earlier {
                key,
                note,
                fate: ReplyFate::OnItsWay(until),
                at: until,
            });
        }
        earlier.sort_by_key(|e| (e.note.at, e.note.nth));
        earlier
    }

    /// The owner was told this end of an earlier run: it is not kept any longer. Only after the
    /// line was written to the owner without an error. Of two that say the same, one goes.
    pub fn told_earlier(&self, told: &Earlier) {
        let mut one = false;
        let write = self.forget_untold(|u| {
            let this = !one
                && u.txn_id.is_none()
                && u.pairing_id == told.key.pairing_id
                && (u.note, ReplyFate::Ended(u.why), u.at) == (told.note, told.fate, told.at);
            one |= this;
            this
        });
        self.told_in(write);
    }

    /// The same for an end of this process, by the watched reply.
    pub fn told_reply(&self, key: (&str, &str)) {
        let txn_id = self
            .watched()
            .iter()
            .find(|w| w.key.0 == key.0 && w.key.1 == key.1)
            .map(|w| w.txn_id.clone());
        let Some(txn_id) = txn_id else { return };
        // Told although it is still here (it was not known whether it was stored): no second
        // end is told of it.
        let mut noted = false;
        for entry in self.entries().iter_mut() {
            if entry.event.txn_id == txn_id {
                noted |= entry.leaving.is_none() && entry.event.owner.take().is_some();
            }
        }
        let ends = self.forget_untold(|u| u.txn_id.as_ref() == Some(&txn_id));
        self.told_in(ends);
        if noted && !self.failed() {
            let write = self.submit(&self.entries()).0;
            self.told_in(Some(write));
        }
    }

    /// Forgets what ended [`UNTOLD_KEPT`] ago or longer, and waits until the store has
    /// confirmed it. For the opening of the store, before [`Queue::tidy`].
    pub async fn forget_old_ends(&self, now: OffsetDateTime) -> Result<(), String> {
        match self.forget_untold(|u| u.over(now)) {
            Some(until) => self.confirmed_until(until).await,
            None if self.failed() => Err("the store was not written".into()),
            None => Ok(()),
        }
    }

    /// While the store is open, looks every minute for what ended [`UNTOLD_KEPT`] ago or longer.
    /// In a task of its own, and no deadline of whoever delivers or listens: nothing they do is
    /// cut short for it. It ends with the queue. Begun once the opening's own cleanup is
    /// confirmed: before that it could take an end away whose deletion the opening would then
    /// neither wait for nor see fail.
    pub fn tidy(&self) {
        let queue = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TIDIED_EVERY).await;
                let Some(inner) = queue.upgrade() else { return };
                let now = OffsetDateTime::now_utc();
                let _ = Queue(inner).forget_untold(|u| u.over(now));
            }
        });
    }

    /// Returns the number of the write that leaves them out, if there were any.
    fn forget_untold(&self, mut goes: impl FnMut(&Untold) -> bool) -> Option<u64> {
        if self.failed() {
            return None;
        }
        let entries = self.entries();
        let some = {
            let mut untold = self.untold();
            let before = untold.len();
            untold.retain(|u| !goes(u));
            untold.len() != before
        };
        // Nobody waits for it: if it fails, the queue stops as after every failed write, and
        // the end is told again at the next start.
        some.then(|| self.submit(&entries).0)
    }

    /// `write`: the one that forgets what was told.
    fn told_in(&self, write: Option<u64>) {
        if let Some(number) = write {
            self.0.told_in.fetch_max(number, Ordering::SeqCst);
        }
    }

    /// Waits until the store has confirmed that what was told is not kept any longer, or has
    /// failed. For the end of the program: else the owner would be told again.
    pub async fn told_is_stored(&self) {
        let _ = self
            .confirmed_until(self.0.told_in.load(Ordering::SeqCst))
            .await;
    }

    /// Waits until the store has confirmed this write.
    async fn confirmed_until(&self, until: u64) -> Result<(), String> {
        let mut version = self.0.version.subscribe();
        let ended = |_: &u64| self.failed() || self.0.confirmed.load(Ordering::SeqCst) >= until;
        let _ = version.wait_for(ended).await;
        match self.0.confirmed.load(Ordering::SeqCst) >= until {
            true => Ok(()),
            false => Err("the store was not written".into()),
        }
    }

    fn untold(&self) -> std::sync::MutexGuard<'_, Vec<Untold>> {
        self.0.untold.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Deletes every entry whose deadline is reached at `now`, whose pairing is gone,
    /// or whose removal was started and not finished: from the store, then from memory.
    /// Needs nothing but the store.
    pub async fn prune(&self, now: OffsetDateTime) -> Result<(), String> {
        let gone = self.gone();
        self.remove_where(now, |e| due(e, now, gone.contains(&e.pairing_id)))
            .await
    }

    /// Deletes every entry of a pairing that is not in `active`, besides what
    /// [`Queue::prune`] deletes. For the start of an agent: an entry whose pairing is
    /// unknown, or known but not active, must not be delivered.
    pub async fn prune_except(
        &self,
        now: OffsetDateTime,
        active: &BTreeSet<String>,
    ) -> Result<(), String> {
        let gone = self.gone();
        self.remove_where(now, |e| {
            let ended = gone.contains(&e.pairing_id) || !active.contains(&e.pairing_id);
            due(e, now, ended)
        })
        .await
    }

    /// [`Queue::prune`] without waiting for the store: from the return on nothing that is due
    /// is delivered, and the writing task deletes it. Until the store has confirmed that, it
    /// stays in memory as leaving. If the write fails the queue stops; if the program ends
    /// first, the next start deletes what is due before it asks the relay anything.
    pub fn begin_prune(&self, now: OffsetDateTime) {
        let gone = self.gone();
        // An error means that the queue has stopped already.
        let _ = self.begin_removal(now, |e| due(e, now, gone.contains(&e.pairing_id)));
    }

    async fn remove_where(
        &self,
        now: OffsetDateTime,
        goes: impl Fn(&Outgoing) -> Option<ReplyEnd>,
    ) -> Result<(), String> {
        let Some(until) = self.begin_removal(now, goes)? else {
            return Ok(());
        };
        // If this wait is dropped, the write still happens, and the writing task forgets
        // the entries once the store has confirmed it.
        self.confirmed_until(until).await
    }

    /// Marks what goes and sends the write without it to the writing task. Returns the number
    /// of the write that has to be confirmed before nothing marked is stored any more, also
    /// what an earlier call marked. Nothing is written for what is on its way already. `goes`
    /// says which go, and what that means for a watched reply.
    fn begin_removal(
        &self,
        now: OffsetDateTime,
        goes: impl Fn(&Outgoing) -> Option<ReplyEnd>,
    ) -> Result<Option<u64>, String> {
        if self.failed() {
            return Err("the queue of undelivered events is not usable".into());
        }
        // Marked and sent to the store in one step. From here the entries are not
        // delivered any more, and no later write of the queue contains them.
        let (until, new) = {
            let mut entries = self.entries();
            let number = self.0.writes.load(Ordering::SeqCst) + 1;
            let mut new = false;
            for entry in entries.iter_mut() {
                if entry.leaving.is_some() {
                    continue;
                }
                if let Some(end) = goes(&entry.event) {
                    entry.leaving = Some(number);
                    self.ended(&entry.event.txn_id, end);
                    self.keep_untold(&entry.event, end, now);
                    new = true;
                }
            }
            if new {
                let _ = self.submit(&entries);
            }
            (entries.iter().filter_map(|e| e.leaving).max(), new)
        };
        if new {
            self.changed();
        }
        Ok(until)
    }

    /// Keeps the end of a released reply until the owner is told. Called with the entries
    /// locked, right before the write that leaves the entry out.
    fn keep_untold(&self, event: &Outgoing, why: ReplyEnd, now: OffsetDateTime) {
        let Some(note) = event.owner else { return };
        let watched = {
            let watched = self.watched();
            let this = watched.iter().find(|w| w.txn_id == event.txn_id);
            this.map(|w| w.end)
        };
        // The first end stands, as for a watched reply: it may have been confirmed just before.
        let why = watched.flatten().unwrap_or(why);
        let mut untold = self.untold();
        untold.push(Untold {
            pairing_id: event.pairing_id.clone(),
            note,
            why,
            at: match why {
                ReplyEnd::TimeOver => event.keep_until,
                _ => now,
            },
            txn_id: watched.is_some().then(|| event.txn_id.clone()),
        });
        // The bounds hold for this one as for the others: an old end that is noticed late takes
        // no place from a newer one.
        untold.retain(|u| !u.over(now));
        untold.sort_by_key(|u| u.at);
        let more = untold.len().saturating_sub(MAX_UNTOLD);
        untold.drain(..more);
    }

    /// Sends what the store should hold now to the writing task: every end that was not told
    /// yet, and every entry that is not leaving. Called with the entries locked, so writes are
    /// sent in the order of the changes they record.
    fn submit(
        &self,
        entries: &[Entry],
    ) -> (u64, tokio::sync::oneshot::Receiver<Result<(), String>>) {
        let number = self.0.writes.fetch_add(1, Ordering::SeqCst) + 1;
        let mut snapshot: Vec<Stored> = self.untold().iter().map(Stored::untold).collect();
        let waiting = entries.iter().filter(|e| e.leaving.is_none());
        snapshot.extend(waiting.map(|e| Stored::waiting(e.event.clone())));
        let (done, written) = tokio::sync::oneshot::channel();
        if self
            .0
            .writer
            .send((number, snapshot, done, self.0.held_open.clone()))
            .is_err()
        {
            self.0.failed.store(true, Ordering::SeqCst);
        }
        (number, written)
    }

    async fn confirmed(
        written: tokio::sync::oneshot::Receiver<Result<(), String>>,
    ) -> Result<(), String> {
        written
            .await
            .unwrap_or_else(|_| Err("the store was not written".into()))
    }

    /// Wakes whoever waits for a change of the queue, without changing it.
    pub fn touch(&self) {
        self.changed();
    }

    fn changed(&self) {
        self.0.version.send_modify(|v| *v += 1);
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.0.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn gone(&self) -> BTreeSet<String> {
        self.0
            .gone
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Whether an entry is due, and why: its own time, or its pairing.
fn due(entry: &Outgoing, now: OffsetDateTime, pairing_ended: bool) -> Option<ReplyEnd> {
    if now >= entry.keep_until {
        Some(ReplyEnd::TimeOver)
    } else {
        pairing_ended.then_some(ReplyEnd::Stopped)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A store like the real one in the way that matters here: a write that was started
    /// goes on by itself. Each write waits for a permit from the test and then replaces
    /// `disk`, which is what a restart would find.
    #[derive(Clone)]
    struct Disk {
        disk: Arc<Mutex<Vec<Outgoing>>>,
        /// The same with the untold ends: everything that was written.
        all: Arc<Mutex<Vec<Stored>>>,
        started: Arc<Mutex<usize>>,
        gate: Arc<tokio::sync::Semaphore>,
        /// The write with this number (counted from 1) fails.
        fails: Arc<Mutex<Option<usize>>>,
    }

    impl Disk {
        fn holding(entries: &[Outgoing]) -> Self {
            Self {
                disk: Arc::new(Mutex::new(entries.to_vec())),
                all: Arc::new(Mutex::new(waiting(entries))),
                started: Arc::default(),
                gate: Arc::new(tokio::sync::Semaphore::new(0)),
                fails: Arc::default(),
            }
        }
        fn ids(&self) -> Vec<String> {
            ids(&self.disk.lock().unwrap())
        }
        /// Lets this many writes finish.
        fn let_through(&self, writes: usize) {
            self.gate.add_permits(writes);
        }
    }

    impl QueueStore for Disk {
        async fn write(&self, entries: Vec<Stored>) -> Result<(), String> {
            let number = {
                let mut started = self.started.lock().unwrap();
                *started += 1;
                *started
            };
            self.gate.acquire().await.unwrap().forget();
            if *self.fails.lock().unwrap() == Some(number) {
                return Err("disk full".into());
            }
            *self.all.lock().unwrap() = entries.clone();
            *self.disk.lock().unwrap() = Stored::apart(entries).0;
            Ok(())
        }
    }

    fn waiting(entries: &[Outgoing]) -> Vec<Stored> {
        entries.iter().cloned().map(Stored::waiting).collect()
    }

    fn entry(txn: &str, pairing: &str, keep_until: i64) -> Outgoing {
        Outgoing {
            pairing_id: pairing.into(),
            room_id: "!room:relay.example".into(),
            txn_id: txn.into(),
            content: "{}".into(),
            keep_until: at(keep_until),
            owner: None,
        }
    }

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(seconds).unwrap()
    }

    fn ids(entries: &[Outgoing]) -> Vec<String> {
        entries.iter().map(|e| e.txn_id.clone()).collect()
    }

    fn in_memory(queue: &Queue) -> Vec<String> {
        queue
            .entries()
            .iter()
            .map(|e| e.event.txn_id.clone())
            .collect()
    }

    /// Three entries on disk and in memory: one overdue at time 100, one for a pairing
    /// that is gone, one that stays.
    fn stocked() -> (Queue, Disk) {
        let all = [
            entry("overdue", "pairing-0001", 100),
            entry("revoked", "pairing-0002", 900),
            entry("stays", "pairing-0001", 900),
        ];
        let disk = Disk::holding(&all);
        let queue = Queue::new(disk.clone(), waiting(&all), ());
        queue.mark_gone("pairing-0002");
        (queue, disk)
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    /// The caller of a removal goes away while the store is still writing. The write
    /// goes on by itself. A later addition is written after it, not before, so the
    /// removed entries do not come back; whatever the store holds at any moment,
    /// memory holds too; and when all writes are done, a "restart" finds exactly what
    /// memory has. Both for pruning and for the removal after a confirmed delivery.
    #[tokio::test]
    async fn a_write_whose_caller_went_away_finishes_and_is_not_overtaken() {
        for removal in ["prune", "delivered"] {
            let (queue, disk) = stocked();
            {
                let removing = async {
                    match removal {
                        "prune" => queue.prune(at(100)).await,
                        _ => queue.remove("overdue").await,
                    }
                };
                // The caller gives up while the write is held at the store.
                assert!(tokio::time::timeout(Duration::from_millis(20), removing)
                    .await
                    .is_err());
            }
            assert_eq!(
                *disk.started.lock().unwrap(),
                1,
                "{removal}: no write started"
            );
            assert_eq!(disk.ids().len(), 3, "positive control: not written yet");
            // Memory has not forgotten what the store still holds, and the entries are not
            // offered for delivery. They are no deadline either: their removal is under way.
            // Another entry that is due (here: its pairing is gone) still is one.
            assert_eq!(in_memory(&queue).len(), 3);
            let due = match removal {
                "prune" => at(900),
                _ => OffsetDateTime::UNIX_EPOCH,
            };
            assert_eq!(queue.next_deadline(), Some(due), "{removal}");
            assert_ne!(
                queue.first(at(50)).map(|e| e.txn_id),
                Some("overdue".into())
            );

            // Something is added while the abandoned write is still on its way.
            let adding = queue.push(entry("new", "pairing-0001", 900));
            let mut adding = std::pin::pin!(adding);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), adding.as_mut())
                    .await
                    .is_err()
            );
            // The abandoned write lands first, then the addition: one at a time.
            disk.let_through(1);
            settle().await;
            assert!(!disk.ids().contains(&"overdue".to_owned()), "{removal}");
            assert!(disk.ids().iter().all(|id| in_memory(&queue).contains(id)));
            disk.let_through(1);
            adding.await.unwrap();
            assert!(
                !disk.ids().contains(&"overdue".to_owned()),
                "{removal}: an older write overtook a newer one"
            );
            assert!(disk.ids().contains(&"new".to_owned()));

            // The abandoned removal is finished in memory too, and nobody asked again.
            assert!(!in_memory(&queue).contains(&"overdue".to_owned()));
            disk.let_through(8);
            queue.prune(at(100)).await.unwrap();
            assert_eq!(in_memory(&queue), ["stays", "new"]);
            assert_eq!(disk.ids(), ["stays", "new"]);
            assert_eq!(queue.next_deadline(), Some(at(900)));
        }
    }

    /// Every change is announced, so that a timer armed for an older state can re-arm:
    /// an entry added to an empty queue, an earlier deadline, a pairing that is gone.
    #[tokio::test]
    async fn every_change_of_the_queue_is_announced() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        assert_eq!(queue.next_deadline(), None);

        let seen = queue.version();
        let waiting = queue.changed_since(seen);
        let mut waiting = std::pin::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), waiting.as_mut())
                .await
                .is_err()
        );
        queue
            .push(entry("late", "pairing-0001", 900))
            .await
            .unwrap();
        waiting.await;
        assert_eq!(queue.next_deadline(), Some(at(900)));

        let seen = queue.version();
        queue
            .push(entry("early", "pairing-0001", 500))
            .await
            .unwrap();
        queue.changed_since(seen).await;
        assert_eq!(queue.next_deadline(), Some(at(500)));

        let seen = queue.version();
        queue.mark_gone("pairing-0001");
        queue.changed_since(seen).await;
        assert_eq!(queue.next_deadline(), Some(OffsetDateTime::UNIX_EPOCH));
        assert_eq!(
            queue.first(at(0)),
            None,
            "a gone pairing's entry was offered"
        );
        queue.prune(at(0)).await.unwrap();
        assert!(disk.ids().is_empty() && queue.len() == 0);
    }

    /// Two removals overlap: the second marks its entry while the first is still being
    /// written. The acknowledgement of the first write forgets only what that write
    /// left out. The second entry is still in the store then, and still in memory; it
    /// is forgotten when its own write is confirmed. If that second write fails, the
    /// entry stays in memory (the store still has it), is not offered for delivery,
    /// and the queue stops.
    #[tokio::test]
    async fn an_acknowledgement_forgets_only_what_its_own_write_removed() {
        for second_write_fails in [false, true] {
            let all = [
                entry("first", "pairing-0001", 900),
                entry("second", "pairing-0001", 900),
                entry("stays", "pairing-0001", 900),
            ];
            let disk = Disk::holding(&all);
            if second_write_fails {
                *disk.fails.lock().unwrap() = Some(2);
            }
            let queue = Queue::new(disk.clone(), waiting(&all), ());
            let (one, two) = (queue.clone(), queue.clone());
            let removing_first = tokio::spawn(async move { one.remove("first").await });
            settle().await;
            let removing_second = tokio::spawn(async move { two.remove("second").await });
            settle().await;
            assert_eq!(disk.ids().len(), 3, "positive control: nothing written yet");

            // The first write is confirmed.
            disk.let_through(1);
            removing_first.await.unwrap().unwrap();
            assert_eq!(disk.ids(), ["second", "stays"]);
            assert_eq!(
                in_memory(&queue),
                ["second", "stays"],
                "forgotten before its deletion reached the store"
            );
            assert_eq!(queue.first(at(0)).unwrap().txn_id, "stays");

            // The second write.
            disk.let_through(1);
            let second = removing_second.await.unwrap();
            if second_write_fails {
                assert!(second.is_err() && queue.failed());
                assert_eq!(disk.ids(), ["second", "stays"]);
                assert_eq!(in_memory(&queue), ["second", "stays"]);
                assert_eq!(queue.first(at(0)).unwrap().txn_id, "stays");
            } else {
                second.unwrap();
                assert_eq!(disk.ids(), ["stays"]);
                assert_eq!(in_memory(&queue), ["stays"]);
            }
        }
    }

    /// A deletion that nobody waits for: begun at once behind a write that hangs, marked, not
    /// delivered and no deadline any more, but in memory until the store confirms it. It is
    /// written once however often it is begun. Whoever does wait, waits for that write. If it
    /// fails, the entry stays in memory, is not delivered, and the queue stops.
    #[tokio::test]
    async fn a_deletion_that_is_begun_waits_for_nobody_and_forgets_nothing_early() {
        for fails in [false, true] {
            let (queue, disk) = stocked();
            if fails {
                *disk.fails.lock().unwrap() = Some(2);
            }
            let pushing = queue.clone();
            let pushing =
                tokio::spawn(async move { pushing.push(entry("new", "pairing-0001", 900)).await });
            settle().await;
            queue.begin_prune(at(100));
            queue.begin_prune(at(100));
            assert_eq!(in_memory(&queue).len(), 4, "forgotten too early");
            assert_eq!(disk.ids(), ["overdue", "revoked", "stays"]);
            assert_eq!(queue.next_deadline(), Some(at(900)));
            assert_eq!(queue.first(at(50)).unwrap().txn_id, "stays");
            assert!(!queue.holds("overdue") && !queue.holds("revoked"));

            let mut waiting = std::pin::pin!(queue.prune(at(100)));
            for _ in 0..2 {
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), waiting.as_mut())
                        .await
                        .is_err(),
                    "told of a deletion that is not on the disk"
                );
                // The write of the new entry, which still holds all of them.
                if *disk.started.lock().unwrap() == 1 {
                    disk.let_through(1);
                    settle().await;
                    assert_eq!(disk.ids().len(), 4);
                    assert_eq!(in_memory(&queue).len(), 4);
                }
            }
            pushing.await.unwrap().unwrap();
            disk.let_through(1);
            assert_eq!(waiting.await.is_err(), fails);
            assert_eq!(*disk.started.lock().unwrap(), 2, "written more than once");
            let left: &[&str] = match fails {
                false => &["stays", "new"],
                true => &["overdue", "revoked", "stays", "new"],
            };
            assert_eq!(in_memory(&queue), left);
            assert_eq!(disk.ids(), left);
            assert_eq!(queue.failed(), fails);
            assert!(!queue.holds("overdue"));
        }
    }

    /// Which entry may be sent is decided at the moment of sending. While the deletion
    /// of one entry is held up at the store, a second entry reaches its deadline: no
    /// delivery of it is begun. Delivery then works again for what is still valid.
    #[tokio::test]
    async fn no_delivery_is_begun_for_an_entry_that_fell_due_while_waiting() {
        let all = [
            entry("overdue", "pairing-0001", 100),
            entry("falls-due", "pairing-0001", 500),
            entry("valid", "pairing-0001", 900),
        ];
        let disk = Disk::holding(&all);
        let queue = Queue::new(disk.clone(), waiting(&all), ());
        let now = Arc::new(Mutex::new(at(100)));
        let sent = Arc::new(Mutex::new(Vec::<String>::new()));
        let (clock, log) = (now.clone(), sent.clone());
        let delivering = {
            let queue = queue.clone();
            tokio::spawn(async move {
                queue
                    .deliver(
                        || *clock.lock().unwrap(),
                        |e| {
                            log.lock().unwrap().push(e.txn_id);
                            async { Ok::<(), ()>(()) }
                        },
                    )
                    .await
            })
        };
        settle().await;
        // The first deletion is at the store and held there. Positive control: at this
        // moment the second entry is still valid and would be sent.
        assert_eq!(*disk.started.lock().unwrap(), 1);
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(queue.first(at(100)).unwrap().txn_id, "falls-due");
        // Time passes its deadline while the store is busy.
        *now.lock().unwrap() = at(600);
        disk.let_through(100);
        delivering.await.unwrap().unwrap();
        assert_eq!(
            *sent.lock().unwrap(),
            ["valid"],
            "a delivery was begun for an entry that was due"
        );
        assert!(disk.ids().is_empty() && queue.len() == 0);
    }

    /// An entry is not delivered before the store has confirmed it, whatever the order
    /// in which the queue is polled (agent requester G6). Its write held at the store:
    /// no delivery begins. Confirmed: it is delivered. A failed write: never delivered,
    /// also after a restart, where the store does not have it.
    #[tokio::test]
    async fn no_delivery_is_begun_before_the_store_has_the_entry() {
        let disk = Disk::holding(&[]);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        let pushing = {
            let queue = queue.clone();
            tokio::spawn(async move { queue.push(entry("new", "pairing-0001", 900)).await })
        };
        settle().await;
        assert_eq!(
            *disk.started.lock().unwrap(),
            1,
            "the write is at the store"
        );
        assert_eq!(in_memory(&queue), ["new"], "in memory at once");
        assert!(queue.first(at(100)).is_none(), "but not deliverable");
        let sent = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = sent.clone();
        // A delivery while the write is held finds nothing to send.
        queue
            .deliver(
                || at(100),
                |e| {
                    log.lock().unwrap().push(e.txn_id);
                    async { Ok::<(), ()>(()) }
                },
            )
            .await
            .unwrap();
        assert!(
            sent.lock().unwrap().is_empty(),
            "dispatched before it was stored"
        );
        // Positive control: once the store confirms, it is delivered.
        let seen = queue.version();
        disk.let_through(1);
        pushing.await.unwrap().unwrap();
        queue.changed_since(seen).await;
        assert_eq!(queue.first(at(100)).unwrap().txn_id, "new");
        disk.let_through(100);
        let log = sent.clone();
        queue
            .deliver(
                || at(100),
                |e| {
                    log.lock().unwrap().push(e.txn_id);
                    async { Ok::<(), ()>(()) }
                },
            )
            .await
            .unwrap();
        assert_eq!(*sent.lock().unwrap(), ["new"]);

        // A write that fails: the entry is never delivered, and a restart does not have it.
        let disk = Disk::holding(&[]);
        *disk.fails.lock().unwrap() = Some(1);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        disk.let_through(100);
        assert!(queue
            .push(entry("lost", "pairing-0001", 900))
            .await
            .is_err());
        assert!(queue.first(at(100)).is_none());
        let restarted = Queue::new(disk.clone(), disk.all.lock().unwrap().clone(), ());
        assert!(restarted.first(at(100)).is_none() && disk.ids().is_empty());
    }

    /// What the queue says of an entry: pending while its write is held, queued once
    /// confirmed, gone once removed; failed if its write failed.
    #[tokio::test]
    async fn the_settlement_of_an_entry_follows_its_writes() {
        use crate::owner::Settlement;
        let disk = Disk::holding(&[]);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        let pushing = {
            let queue = queue.clone();
            tokio::spawn(async move { queue.push(entry("e", "pairing-0001", 900)).await })
        };
        settle().await;
        assert_eq!(queue.settlement("e"), Settlement::Pending);
        assert_eq!(queue.settlement("never"), Settlement::Gone);
        disk.let_through(1);
        pushing.await.unwrap().unwrap();
        assert_eq!(queue.settlement("e"), Settlement::Queued);
        disk.let_through(1);
        queue.remove("e").await.unwrap();
        assert_eq!(queue.settlement("e"), Settlement::Gone);

        let disk = Disk::holding(&[]);
        *disk.fails.lock().unwrap() = Some(1);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        disk.let_through(1);
        assert!(queue.push(entry("f", "pairing-0001", 900)).await.is_err());
        assert_eq!(queue.settlement("f"), Settlement::Failed);
    }

    /// A failed write is announced as a change, also when nobody waits for it (its
    /// caller went away), so that a watcher of the queue learns of it with no other
    /// activity.
    #[tokio::test]
    async fn a_failed_write_is_announced_with_no_caller_waiting() {
        let disk = Disk::holding(&[]);
        *disk.fails.lock().unwrap() = Some(1);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        let pushing = {
            let queue = queue.clone();
            tokio::spawn(async move { queue.push(entry("f", "pairing-0001", 900)).await })
        };
        settle().await;
        pushing.abort(); // the caller goes away while the write is held at the store
        let seen = queue.version();
        assert_eq!(queue.settlement("f"), crate::owner::Settlement::Pending);
        disk.let_through(1);
        tokio::time::timeout(Duration::from_secs(5), queue.changed_since(seen))
            .await
            .expect("the failure was not announced");
        assert_eq!(queue.settlement("f"), crate::owner::Settlement::Failed);
    }

    struct Nothing;
    impl crate::inbox::FactScopes for Nothing {
        fn scope(&self, _: &str) -> Option<crate::inbox::FactScope> {
            None
        }
    }

    /// Encrypts a refusal and stores it, as the agent does.
    struct Wire {
        queue: Queue,
        encrypted: Vec<String>,
    }
    impl crate::release::Outbox for Wire {
        fn pairing_active(&self, _: &str) -> bool {
            true
        }
        async fn commit_reply(
            &mut self,
            _: crate::release::Approved<'_>,
        ) -> Result<crate::release::Handoff, crate::release::NotCommitted> {
            unreachable!("nothing is held")
        }
        async fn commit_refusal(
            &mut self,
            refusal: crate::release::Refusal<'_>,
        ) -> Result<crate::release::Handoff, crate::release::NotCommitted> {
            use crate::release::Handoff;
            let pairing = refusal.pairing_id().to_owned();
            let request = refusal.take().to_owned();
            self.encrypted.push(request.clone());
            Ok(
                match self.queue.push(entry(&request, &pairing, 900)).await {
                    Ok(()) => Handoff::Committed,
                    Err(why) => Handoff::Uncertain(why),
                },
            )
        }
    }

    /// The hand-over of a refusal is dropped after its ciphertext went to the store's writing
    /// task. The owner is told that it may not have gone out. That very ciphertext is still
    /// stored, and is in the queue for the relay once, after a restart too; taken off once, as
    /// after a delivery, it does not come back. (No relay is part of this test.) The refusal is
    /// not offered again, so nothing is encrypted a second time. If the write fails, nothing is
    /// there to send, and nothing is made again either.
    #[tokio::test]
    async fn a_refusal_whose_caller_went_away_is_uncertain_and_its_stored_copy_goes_once() {
        for write in ["works", "works, restart", "fails"] {
            let disk = Disk::holding(&[]);
            let queue = Queue::new(disk.clone(), Vec::new(), ());
            let mut wire = Wire {
                queue: queue.clone(),
                encrypted: Vec::new(),
            };
            let rules = crate::inbox::RuleTable::default();
            let world = crate::release::World {
                time: at(100),
                rules: &rules,
                facts: &Nothing,
            };
            let mut desk = crate::release::Desk::default();
            assert!(desk.refuse("pairing-0001", "r1", at(900)));
            {
                // Dropped as soon as the store's writing task has begun, however long that takes.
                let begun = async {
                    while *disk.started.lock().unwrap() == 0 {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                };
                tokio::select! {
                    _ = desk.reevaluate(&world, &mut wire) => panic!("ended without the store"),
                    _ = begun => {}
                }
            }
            assert_eq!(*disk.started.lock().unwrap(), 1, "the write had begun");
            assert!(disk.ids().is_empty(), "positive control: not written yet");
            assert!(queue.first(at(101)).is_none(), "sent before it was stored");
            assert!(desk.take_refusals_uncertain(), "{write}: not told");
            assert!(!desk.take_refusals_uncertain(), "{write}: told twice");

            if write == "fails" {
                *disk.fails.lock().unwrap() = Some(1);
            }
            disk.let_through(1);
            while queue.settlement("r1") == crate::owner::Settlement::Pending {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let queue = match write {
                "works, restart" => {
                    let kept = disk.disk.lock().unwrap().clone();
                    Queue::new(disk.clone(), waiting(&kept), ())
                }
                _ => queue,
            };
            let mut taken_off = Vec::new();
            disk.let_through(4);
            while let Some(next) = queue.first(at(102)) {
                assert!(taken_off.len() < 3, "it comes back");
                queue.remove(&next.txn_id).await.unwrap();
                taken_off.push(next.txn_id);
            }
            let once: &[&str] = if write == "fails" { &[] } else { &["r1"] };
            assert_eq!(taken_off, once, "{write}");
            assert!(disk.ids().is_empty(), "{write}: left in the store");

            // Later passes hand over nothing more, and there is nothing more to tell.
            desk.reevaluate(&world, &mut wire).await;
            desk.reevaluate(&world, &mut wire).await;
            assert_eq!(wire.encrypted, ["r1"], "{write}: encrypted again");
            assert!(desk.owed().is_empty());
            assert!(!desk.take_refusals_uncertain(), "{write}");
        }
    }

    const KEY: (&str, &str) = ("pairing-0001", "req-1");
    const ENDED: fn(ReplyEnd) -> ReplyFate = ReplyFate::Ended;

    /// A queue on an empty disk, with one watched reply due at 900.
    async fn watching(writes: usize) -> (Queue, Disk) {
        let disk = Disk::holding(&[]);
        disk.let_through(writes);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        queue.watch_reply(KEY, "a", at(900));
        queue.push(entry("a", "pairing-0001", 900)).await.unwrap();
        (queue, disk)
    }

    /// Whoever waits for a write may close the store and open it again as soon as the write is
    /// confirmed. So the writing task has let go of what keeps the store open by then: this looks
    /// at the very moment the wait is woken.
    #[tokio::test]
    async fn a_confirmed_write_no_longer_keeps_the_store_open() {
        struct Looks(HeldOpen, Mutex<Vec<usize>>);
        impl std::task::Wake for Looks {
            fn wake(self: Arc<Self>) {
                self.1.lock().unwrap().push(Arc::strong_count(&self.0));
            }
        }
        for fails in [None, Some(2)] {
            let (queue, disk) = watching(9).await;
            *disk.fails.lock().unwrap() = fails;
            let looks = Arc::new(Looks(queue.0.held_open.clone(), Mutex::default()));
            let mut due = std::pin::pin!(queue.prune(at(900)));
            let waker = looks.clone().into();
            let mut context = std::task::Context::from_waker(&waker);
            assert!(due.as_mut().poll(&mut context).is_pending());
            // Not asked again before it was woken: that would put another waker in its place.
            while looks.1.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            assert_eq!(due.await.is_ok(), fails.is_none());
            // The queue itself and this test.
            assert_eq!(*looks.1.lock().unwrap(), [2], "{fails:?}");
        }
    }

    /// Only the relay's answer to this very event makes a reply "relayed": not its storing,
    /// not another one's delivery, not that its entry is gone. An answer that was lost changes
    /// nothing: the same event goes again under the same ID, and it ends once.
    #[tokio::test]
    async fn a_reply_is_relayed_only_when_the_relay_answered_for_it() {
        let (queue, _disk) = watching(9).await;
        let other = ("pairing-0001", "req-2");
        queue.watch_reply(other, "b", at(900));
        queue.push(entry("b", "pairing-0001", 900)).await.unwrap();
        let waits = ReplyFate::OnItsWay(at(900));
        assert_eq!(
            (queue.reply_fate(KEY), queue.reply_fate(other)),
            (waits, waits)
        );

        // The first is taken; the answer to the second is lost, although the relay has it.
        let sent = Arc::new(Mutex::new(Vec::new()));
        let send = |lost: Option<&'static str>| {
            let sent = sent.clone();
            move |e: Outgoing| {
                sent.lock().unwrap().push(e.txn_id.clone());
                async move {
                    (lost != Some(e.txn_id.as_str()))
                        .then_some(())
                        .ok_or("lost")
                }
            }
        };
        assert!(queue.deliver(|| at(100), send(Some("b"))).await.is_err());
        let relayed = ENDED(ReplyEnd::Relayed);
        assert_eq!(
            (queue.reply_fate(KEY), queue.reply_fate(other)),
            (relayed, waits)
        );
        queue.deliver(|| at(100), send(None)).await.unwrap();
        assert_eq!(queue.reply_fate(other), relayed);
        assert_eq!(*sent.lock().unwrap(), ["a", "b", "b"]);
        // The first end counts, whatever comes later; and it is there until it is taken.
        queue.mark_gone("pairing-0001");
        queue.prune(at(901)).await.unwrap();
        assert_eq!(
            (queue.reply_fate(KEY), queue.reply_fate(other)),
            (relayed, relayed)
        );
        queue.forget_reply(KEY);
        assert_eq!(queue.reply_fate(KEY), ENDED(ReplyEnd::Unknown));
        assert_eq!(queue.reply_fate(other), relayed, "the other one is kept");
    }

    /// Deleted undelivered: for its time, or for its pairing. Never "relayed", also when the
    /// delivery under way is dropped and the relay may have taken it.
    #[tokio::test]
    async fn a_reply_that_is_deleted_undelivered_says_why() {
        for (now, revoked, end) in [
            (900, false, ReplyEnd::TimeOver),
            (899, true, ReplyEnd::Stopped),
        ] {
            let (queue, _disk) = watching(9).await;
            let under_way = queue.deliver(|| at(100), |_| std::future::pending::<Result<(), ()>>());
            assert!(tokio::time::timeout(Duration::from_millis(20), under_way)
                .await
                .is_err());
            queue.begin_prune(at(899));
            assert_eq!(queue.reply_fate(KEY), ReplyFate::OnItsWay(at(900)));
            if revoked {
                queue.mark_gone("pairing-0001");
            }
            queue.begin_prune(at(now));
            assert_eq!(queue.reply_fate(KEY), ENDED(end));
        }
        let (queue, _disk) = watching(9).await;
        queue.prune_except(at(100), &BTreeSet::new()).await.unwrap();
        assert_eq!(queue.reply_fate(KEY), ENDED(ReplyEnd::Stopped));
    }

    /// The store fails. What the relay had confirmed stays confirmed, although its entry could
    /// not be removed; what it had not is "not known", and does not wait for ever.
    #[tokio::test]
    async fn a_failed_store_makes_no_reply_relayed_and_takes_none_back() {
        for (confirmed, end) in [(true, ReplyEnd::Relayed), (false, ReplyEnd::Unknown)] {
            let (queue, disk) = watching(9).await;
            *disk.fails.lock().unwrap() = Some(2);
            if confirmed {
                let sent = queue.deliver(|| at(100), |_| async { Ok::<(), ()>(()) });
                assert!(matches!(sent.await, Err(Undelivered::Store(_))));
            } else {
                assert!(queue.push(entry("b", "pairing-0001", 900)).await.is_err());
            }
            assert_eq!(queue.reply_fate(KEY), ENDED(end));
        }
    }

    /// A question of this owner may have the ID that somebody chose for theirs: what becomes of
    /// one is never said of the other. A question ends as a reply does.
    #[tokio::test]
    async fn a_question_and_a_reply_of_one_id_are_told_apart() {
        let (queue, _disk) = watching(9).await;
        queue.watch_question(KEY, "q", at(800));
        queue.push(entry("q", "pairing-0001", 800)).await.unwrap();
        assert_eq!(queue.reply_fate(KEY), ReplyFate::OnItsWay(at(900)));
        assert_eq!(queue.question_fate(KEY), ReplyFate::OnItsWay(at(800)));
        // The relay takes the reply, which is the first, and not the question.
        let only = |e: Outgoing| {
            let taken = if e.txn_id == "a" { Ok(()) } else { Err(()) };
            std::future::ready(taken)
        };
        assert!(queue.deliver(|| at(100), only).await.is_err());
        assert_eq!(queue.reply_fate(KEY), ENDED(ReplyEnd::Relayed));
        assert_eq!(queue.question_fate(KEY), ReplyFate::OnItsWay(at(800)));
        queue.forget_reply(KEY);
        assert_eq!(queue.question_fate(KEY), ReplyFate::OnItsWay(at(800)));
        queue.prune(at(800)).await.unwrap();
        assert_eq!(queue.question_fate(KEY), ENDED(ReplyEnd::TimeOver));
        queue.forget_question(KEY);
        assert_eq!(queue.question_fate(KEY), ENDED(ReplyEnd::Unknown));
    }

    /// The one try for a reply sends that reply or nothing: never what waits before it, which
    /// it does not overtake either, and not what ended, is not watched, or is not stored.
    #[tokio::test]
    async fn one_try_for_a_reply_sends_nothing_else() {
        let (queue, _disk) = watching(9).await;
        let later = ("pairing-0001", "req-2");
        queue.watch_reply(later, "b", at(900));
        queue.push(entry("b", "pairing-0001", 900)).await.unwrap();
        let sent = Mutex::new(Vec::new());
        let send = |e: Outgoing| {
            sent.lock().unwrap().push(e.txn_id);
            std::future::ready(Ok::<(), ()>(()))
        };
        let now = || at(100);
        for key in [later, ("pairing-0001", "req-3")] {
            assert!(queue.deliver_reply(key, now, || true, send).await.is_ok());
        }
        assert!(sent.lock().unwrap().is_empty());
        // Its try fails: it waits as before, and is tried once.
        let fails = |_: Outgoing| std::future::ready(Err(()));
        assert!(queue.deliver_reply(KEY, now, || true, fails).await.is_err());
        assert_eq!(queue.reply_fate(KEY), ReplyFate::OnItsWay(at(900)));
        for _ in 0..2 {
            assert!(queue.deliver_reply(KEY, now, || true, send).await.is_ok());
            assert_eq!(*sent.lock().unwrap(), ["a"]);
        }
        assert_eq!(queue.reply_fate(KEY), ENDED(ReplyEnd::Relayed));
        // Now it is the first, but its time is over: it is deleted, and never sent.
        for time in [900, 100] {
            let tried = queue.deliver_reply(later, || at(time), || true, send);
            assert!(tried.await.is_ok());
        }
        assert_eq!(*sent.lock().unwrap(), ["a"]);
        assert_eq!(queue.reply_fate(later), ENDED(ReplyEnd::TimeOver));
    }

    /// The same barrier as for every delivery: an older entry is due or gone, and its deletion
    /// hangs at the store, or fails. Nothing is sent before the store has confirmed it, and
    /// nothing at all after a failure. What may be sent is decided after that wait.
    #[tokio::test]
    async fn one_try_for_a_reply_waits_for_every_deletion() {
        for (fails, later, may, sends) in [
            (false, 100, true, true),
            (true, 100, true, false),
            (false, 900, true, false),
            (false, 100, false, false),
        ] {
            for gone in [false, true] {
                let disk = Disk::holding(&[]);
                disk.let_through(2);
                let queue = Queue::new(disk.clone(), Vec::new(), ());
                let old = entry("old", "pairing-0002", if gone { 900 } else { 100 });
                queue.push(old).await.unwrap();
                queue.watch_reply(KEY, "a", at(900));
                queue.push(entry("a", "pairing-0001", 900)).await.unwrap();
                if gone {
                    queue.mark_gone("pairing-0002");
                }
                // Begun already, as the loop does it.
                queue.begin_prune(at(100));
                *disk.fails.lock().unwrap() = fails.then_some(3);
                let (now, allowed) = (Arc::new(Mutex::new(at(100))), Arc::new(Mutex::new(true)));
                let sent = Arc::new(Mutex::new(Vec::new()));
                let trying = {
                    let (queue, sent) = (queue.clone(), sent.clone());
                    let (now, allowed) = (now.clone(), allowed.clone());
                    tokio::spawn(async move {
                        let send = |e: Outgoing| {
                            sent.lock().unwrap().push(e.txn_id);
                            std::future::ready(Ok::<(), ()>(()))
                        };
                        let clock = || *now.lock().unwrap();
                        let may = || *allowed.lock().unwrap();
                        queue.deliver_reply(KEY, clock, may, send).await.is_ok()
                    })
                };
                settle().await;
                assert!(sent.lock().unwrap().is_empty(), "before the deletion");
                // Meanwhile its own time, or the time for it, ran out, or not.
                *now.lock().unwrap() = at(later);
                *allowed.lock().unwrap() = may;
                disk.let_through(9);
                assert_eq!(trying.await.unwrap(), !fails);
                assert_eq!(
                    sent.lock().unwrap().len(),
                    usize::from(sends),
                    "{fails} {later}"
                );
            }
        }
    }

    /// What nobody takes stays bounded: the oldest ended one goes first.
    #[tokio::test]
    async fn the_watched_replies_are_bounded() {
        let (queue, _disk) = watching(9).await;
        queue.mark_gone("pairing-0001");
        queue.prune(at(100)).await.unwrap();
        let ids: Vec<String> = (0..3 * MAX_QUEUED).map(|n| format!("more-{n}")).collect();
        for id in &ids {
            queue.watch_reply(("pairing-0002", id), id, at(900));
            assert!(queue.watched().len() <= 2 * MAX_QUEUED);
        }
        assert_eq!(queue.reply_fate(KEY), ENDED(ReplyEnd::Unknown));
        let first = ("pairing-0002", ids[0].as_str());
        queue.watch_reply(first, "again", at(900));
        queue.watch_reply(first, "and-again", at(900));
        let of_first = |w: &&Watched| w.key.1 == ids[0];
        assert_eq!(queue.watched().iter().filter(of_first).count(), 1);
    }

    // ---- the ends that were not told yet (#363) ----

    /// A released reply: the `nth` yes of the minute of `yes`.
    fn reply(txn: &str, pairing: &str, keep_until: i64, yes: i64, nth: u32) -> Outgoing {
        Outgoing {
            owner: Some(ReplyNote::new(at(yes), nth, false)),
            ..entry(txn, pairing, keep_until)
        }
    }

    impl Disk {
        /// What a restart finds.
        fn reopened(&self) -> Queue {
            // Through the stored bytes, as the program does.
            let bytes = serde_json::to_vec(&*self.all.lock().unwrap()).unwrap();
            Queue::new(self.clone(), serde_json::from_slice(&bytes).unwrap(), ())
        }
        fn writes(&self) -> usize {
            *self.started.lock().unwrap()
        }
    }

    fn ends(queue: &Queue) -> Vec<(u32, ReplyFate, OffsetDateTime)> {
        let earlier = queue.earlier();
        earlier.iter().map(|e| (e.note.nth, e.fate, e.at)).collect()
    }

    fn sent() -> impl Fn(Outgoing) -> std::future::Ready<Result<(), ()>> {
        |_| std::future::ready(Ok(()))
    }

    #[tokio::test]
    async fn an_end_is_kept_in_the_write_that_deletes_the_reply_until_it_is_told() {
        let all = [
            reply("a", "p1", 900, 65, 1),
            reply("b", "p1", 300, 65, 2),
            reply("c", "p2", 900, 65, 3),
            entry("refusal", "p1", 900),
        ];
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let queue = Queue::new(disk.clone(), waiting(&all), ());
        queue.mark_gone("p2");
        let before = disk.writes();
        queue.prune(at(400)).await.unwrap();
        assert_eq!(disk.writes(), before + 1, "one write for both");
        assert_eq!(disk.ids(), ["a", "refusal"]);
        queue.deliver(|| at(500), sent()).await.unwrap();
        assert_eq!(queue.len(), 0);
        let all_ends = [
            (1, ReplyFate::Ended(ReplyEnd::Relayed), at(500)),
            // By its own deadline, not by when it was noticed.
            (2, ReplyFate::Ended(ReplyEnd::TimeOver), at(300)),
            (3, ReplyFate::Ended(ReplyEnd::Stopped), at(400)),
        ];
        let reopened = disk.reopened();
        assert_eq!(ends(&reopened), all_ends);
        // Another command opened the store and closed it: still there.
        assert_eq!(ends(&disk.reopened()), all_ends);
        // The first is told, the program ends, and only the others are told again.
        reopened.told_earlier(&reopened.earlier()[0]);
        reopened.told_is_stored().await;
        assert_eq!(ends(&disk.reopened()), all_ends[1..]);
    }

    #[tokio::test]
    async fn an_untold_end_holds_nothing_that_could_be_sent() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let all = [reply("txn-secret", "p1", 900, 119, 2)];
        let queue = Queue::new(disk.clone(), waiting(&all), ());
        queue.deliver(|| at(500), sent()).await.unwrap();
        let stored = serde_json::to_value(&*disk.all.lock().unwrap()).unwrap();
        // Exactly this. The first five are what older versions read: due since the year 1.
        assert_eq!(
            stored,
            serde_json::json!([{
                "pairing_id": "p1",
                "room_id": "",
                "txn_id": "",
                "content": "",
                "keep_until": "0001-01-01T00:00:00Z",
                "owner": { "at": rfc3339(at(60)), "nth": 2, "unasked": false },
                "ended": { "why": "confirmed", "at": rfc3339(at(500)) },
            }])
        );
        // Whatever the clock says, it is no entry: not delivered, not due, not counted.
        let queue = disk.reopened();
        assert_eq!((queue.len(), queue.next_deadline()), (0, None));
        for now in [at(-9_999), OffsetDateTime::UNIX_EPOCH, at(500)] {
            assert_eq!(queue.first(now), None);
        }
        // Nor is one that was tampered with, or that a later version would write.
        let mut odd = stored[0].clone();
        odd["content"] = "{}".into();
        odd["txn_id"] = "x".into();
        odd["room_id"] = "!r:relay.example".into();
        odd["keep_until"] = rfc3339(at(9_999)).into();
        odd["ended"]["why"] = "somethingNew".into();
        let mut bare = stored[0].clone();
        bare.as_object_mut().unwrap().remove("ended");
        let odd = serde_json::from_value(serde_json::json!([odd, bare])).unwrap();
        let queue = Queue::new(Disk::holding(&[]), odd, ());
        assert_eq!((queue.len(), queue.first(at(0))), (0, None));
        assert_eq!(ends(&queue)[0].1, ReplyFate::Ended(ReplyEnd::Unknown));
    }

    fn rfc3339(at: OffsetDateTime) -> String {
        at.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    }

    #[tokio::test]
    async fn what_an_older_version_stored_ends_without_a_word() {
        let old = serde_json::json!([{
            "pairing_id": "p1", "room_id": "!r:relay.example", "txn_id": "a",
            "content": "{}", "keep_until": rfc3339(at(900)),
        }]);
        let disk = Disk::holding(&[]);
        disk.let_through(10);
        let queue = Queue::new(disk.clone(), serde_json::from_value(old).unwrap(), ());
        assert_eq!((queue.len(), queue.earlier()), (1, vec![]));
        queue.prune(at(900)).await.unwrap();
        assert!(disk.all.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn untold_ends_are_bounded_in_number_and_time() {
        let disk = Disk::holding(&[]);
        disk.let_through(1000);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        let all = MAX_UNTOLD as i64 + 3;
        for n in 0..all {
            let id = n.to_string();
            let one = reply(&id, "p1", 1000 + n, 60 * n, 1);
            queue.push(one).await.unwrap();
            queue.prune(at(1000 + n)).await.unwrap();
        }
        let kept = disk.reopened();
        let oldest = kept.earlier().iter().map(|e| e.at).min();
        assert_eq!((kept.earlier().len(), oldest), (MAX_UNTOLD, Some(at(1003))));
        // From the end itself, however often the store was opened since.
        let (last, days) = (at(1000 + all - 1), UNTOLD_KEPT);
        let second = time::Duration::SECOND;
        kept.forget_old_ends(last + days - second).await.unwrap();
        assert_eq!(kept.earlier().len(), 1);
        // Gone from the disk when this returns, without another write.
        kept.forget_old_ends(last + days).await.unwrap();
        assert!(disk.all.lock().unwrap().is_empty());
        let writes = disk.writes();
        kept.forget_old_ends(last + days).await.unwrap();
        assert_eq!(disk.writes(), writes, "nothing to write");
    }

    /// A deadline that is noticed late, after newer ends: by the time of the end, not by when it
    /// was noticed, the newest are kept, and one that is over already is not kept at all.
    #[tokio::test]
    async fn an_old_end_noticed_late_takes_no_place_from_a_newer_one() {
        let disk = Disk::holding(&[]);
        disk.let_through(1000);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        let most = MAX_UNTOLD as i64;
        let far = 100 * 86_400;
        // Due long before, and not looked at until the end.
        for (id, due) in [("late", 9_000), ("over", 10)] {
            let old = reply(id, "p1", due, 0, 1);
            queue.push(old).await.unwrap();
        }
        let times = |queue: &Queue| {
            let mut at: Vec<_> = queue.earlier().iter().map(|e| e.at).collect();
            at.sort();
            at
        };
        // The newest ends first, the older after them.
        for n in (0..most).rev() {
            let id = n.to_string();
            queue.push(reply(&id, "p1", far, 60 * n, 1)).await.unwrap();
            let one = queue.remove_as(&id, ReplyEnd::Relayed, at(10_000 + n));
            one.await.unwrap();
        }
        let newest: Vec<_> = (0..most).map(|n| at(10_000 + n)).collect();
        assert_eq!(times(&queue), newest);
        queue.prune(at(10) + UNTOLD_KEPT).await.unwrap();
        assert_eq!((queue.len(), times(&queue)), (0, newest.clone()));
        assert_eq!(times(&disk.reopened()), newest);

        // With room for it, one that is over already is not kept, and takes along what is.
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        for (id, due) in [("late", 9_000), ("over", 10)] {
            queue.push(reply(id, "p1", due, 0, 1)).await.unwrap();
        }
        queue.prune(at(10) + UNTOLD_KEPT).await.unwrap();
        assert_eq!(times(&disk.reopened()), [at(9_000)]);
    }

    /// The deletion of an old end that fails is said to whoever opens the store.
    #[tokio::test]
    async fn an_old_end_that_cannot_be_deleted_is_a_failure() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let queue = Queue::new(disk.clone(), waiting(&[reply("a", "p1", 900, 60, 1)]), ());
        queue.prune(at(900)).await.unwrap();
        let reopened = disk.reopened();
        *disk.fails.lock().unwrap() = Some(disk.writes() + 1);
        let over = at(900) + UNTOLD_KEPT;
        assert!(reopened.forget_old_ends(over).await.is_err());
        assert!(reopened.forget_old_ends(over).await.is_err());
        assert_eq!(disk.all.lock().unwrap().len(), 1, "still there");
    }

    /// The first cleanup of an opening takes minutes on a slow disk: until it is over nothing
    /// else takes an old end away, so the opening waits for that deletion too, and sees it fail.
    #[tokio::test(start_paused = true)]
    async fn an_opening_sees_its_own_cleanup_fail_however_slow_the_disk_is() {
        for fails in [false, true] {
            let now = OffsetDateTime::now_utc();
            let old = Stored::untold(&Untold {
                pairing_id: "p1".into(),
                note: ReplyNote::new(now, 1, false),
                why: ReplyEnd::Stopped,
                at: now - UNTOLD_KEPT - time::Duration::DAY,
                txn_id: None,
            });
            let disk = Disk::holding(&[]);
            let mut stored = waiting(&[entry("due", "p1", 900)]);
            stored.push(old);
            *disk.all.lock().unwrap() = stored.clone();
            *disk.fails.lock().unwrap() = fails.then_some(2);
            let queue = Queue::new(disk.clone(), stored, ());
            // As the agent opens its store.
            let opened = tokio::spawn({
                let queue = queue.clone();
                async move {
                    queue.prune(now).await?;
                    queue.forget_old_ends(now).await?;
                    queue.tidy();
                    Ok::<_, String>(())
                }
            });
            tokio::time::sleep(TIDIED_EVERY * 5).await;
            assert_eq!((disk.writes(), queue.earlier().len()), (1, 1), "{fails}");
            disk.let_through(1);
            tokio::time::sleep(TIDIED_EVERY * 5).await;
            assert!(!opened.is_finished(), "{fails}: the deletion is not stored");
            assert_eq!(disk.all.lock().unwrap().len(), 1, "{fails}");
            disk.let_through(1);
            assert_eq!(opened.await.unwrap().is_err(), fails);
            let left = disk.all.lock().unwrap().len();
            assert_eq!(left, usize::from(fails));
        }
    }

    /// An inbox that stays open deletes it by itself, and nothing that delivers is woken for it
    /// or has it as a deadline.
    #[tokio::test(start_paused = true)]
    async fn an_open_inbox_forgets_an_old_end_by_itself() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let now = OffsetDateTime::now_utc();
        let soon = now - UNTOLD_KEPT + time::Duration::milliseconds(300);
        let ended = |at| {
            Stored::untold(&Untold {
                pairing_id: "p1".into(),
                note: ReplyNote::new(at, 1, false),
                why: ReplyEnd::Stopped,
                at,
                txn_id: None,
            })
        };
        let queue = Queue::new(disk.clone(), vec![ended(soon), ended(now)], ());
        queue.forget_old_ends(now).await.unwrap();
        queue.tidy();
        assert_eq!((queue.earlier().len(), queue.next_deadline()), (2, None));
        // The clock of the machine, which this test cannot move.
        std::thread::sleep(Duration::from_millis(400));
        tokio::time::sleep(TIDIED_EVERY + Duration::from_secs(1)).await;
        assert_eq!(disk.all.lock().unwrap().len(), 1);
        assert_eq!(disk.reopened().earlier()[0].at, now);
    }

    #[tokio::test]
    async fn a_reply_has_one_end_whatever_comes_later() {
        const KEY: (&str, &str) = ("p1", "request");
        // Its time runs out while the relay is asked; then the relay confirms it.
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let queue = Queue::new(disk.clone(), Vec::new(), ());
        queue.watch_reply(KEY, "a", at(900));
        queue.push(reply("a", "p1", 900, 60, 1)).await.unwrap();
        let inner = queue.clone();
        let late = move |_| {
            inner.begin_prune(at(900));
            std::future::ready(Ok::<_, ()>(()))
        };
        queue.deliver(|| at(500), late).await.unwrap();
        let end = ReplyEnd::TimeOver;
        assert_eq!(queue.reply_fate(KEY), ReplyFate::Ended(end));
        let reopened = disk.reopened();
        assert_eq!(ends(&reopened), [(1, ReplyFate::Ended(end), at(900))]);
        // Told in this process, it is not told again; until then it is not "earlier" here.
        assert_eq!(queue.earlier(), vec![]);
        queue.told_reply(KEY);
        queue.forget_reply(KEY);
        queue.push(entry("x", "p1", 9_000)).await.unwrap();
        assert_eq!(ends(&disk.reopened()), []);

        // Confirmed, and its time is over before the entry is removed: confirmed.
        queue.watch_reply(KEY, "c", at(900));
        queue.push(reply("c", "p1", 900, 60, 3)).await.unwrap();
        queue.ended("c", ReplyEnd::Relayed);
        queue.prune(at(901)).await.unwrap();
        let end = ReplyFate::Ended(ReplyEnd::Relayed);
        assert_eq!(disk.reopened().earlier()[0].fate, end);
        queue.told_reply(KEY);
        queue.forget_reply(KEY);
        queue.told_is_stored().await;
        assert_eq!(ends(&disk.reopened()), []);

        // Told as "not known" while it is still stored: it ends without a second word.
        queue.watch_reply(KEY, "b", at(900));
        queue.push(reply("b", "p1", 900, 60, 1)).await.unwrap();
        queue.told_reply(KEY);
        queue.forget_reply(KEY);
        assert!(queue.holds("b"));
        queue.prune(at(900)).await.unwrap();
        assert_eq!(ends(&disk.reopened()), []);
    }

    #[tokio::test]
    async fn a_reply_that_waited_from_before_is_watched_and_ends_once() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let all = [reply("a", "p1", 900, 60, 1), reply("b", "p1", 900, 60, 2)];
        let queue = Queue::new(disk.clone(), waiting(&all), ());
        // Confirmed before anybody asked: told as an end of an earlier run.
        let first = queue.clone();
        let only_a = move |e: Outgoing| {
            let ok = e.txn_id == "a" && first.len() == 2;
            std::future::ready(ok.then_some(()).ok_or(()))
        };
        assert!(queue.deliver(|| at(500), only_a).await.is_err());
        let earlier = queue.earlier();
        assert_eq!(earlier[0].fate, ReplyFate::Ended(ReplyEnd::Relayed));
        assert_eq!(earlier[1].fate, ReplyFate::OnItsWay(at(900)));
        queue.told_earlier(&earlier[0]);
        // The other is watched from now on, by a key that is not its request.
        let key = (&*earlier[1].key.pairing_id, &*earlier[1].key.request_id);
        queue.deliver(|| at(600), sent()).await.unwrap();
        assert_eq!(queue.reply_fate(key), ReplyFate::Ended(ReplyEnd::Relayed));
        assert_eq!(queue.earlier(), vec![]);
        // The program ends before the line is out: told at the next start.
        let end = (2, ReplyFate::Ended(ReplyEnd::Relayed), at(600));
        assert_eq!(ends(&disk.reopened()), [end]);
        queue.told_reply(key);
        queue.push(entry("x", "p1", 9_000)).await.unwrap();
        assert_eq!(ends(&disk.reopened()), []);
    }

    #[tokio::test]
    async fn a_failed_write_loses_no_end_that_was_stored() {
        let disk = Disk::holding(&[]);
        disk.let_through(100);
        let queue = Queue::new(disk.clone(), waiting(&[reply("a", "p1", 900, 60, 1)]), ());
        queue.prune(at(900)).await.unwrap();
        let reopened = disk.reopened();
        *disk.fails.lock().unwrap() = Some(disk.writes() + 1);
        reopened.told_earlier(&reopened.earlier()[0]);
        while !reopened.failed() {
            tokio::task::yield_now().await;
        }
        // Told twice rather than never.
        let end = (1, ReplyFate::Ended(ReplyEnd::TimeOver), at(900));
        assert_eq!(ends(&disk.reopened()), [end]);
    }
}
