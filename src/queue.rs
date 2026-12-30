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

use crate::owner::{ReplyEnd, ReplyFate};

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

/// Where the queue is kept at rest. A write replaces everything stored before.
pub(crate) trait QueueStore: Send + 'static {
    fn write(&self, entries: Vec<Outgoing>) -> impl Future<Output = Result<(), String>> + Send;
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
    Vec<Outgoing>,
    tokio::sync::oneshot::Sender<Result<(), String>>,
    HeldOpen,
);

struct Inner {
    /// To the one task that writes the store. A snapshot sent here is written in the
    /// order it was sent, to the end, whether or not its sender is still waiting.
    writer: tokio::sync::mpsc::UnboundedSender<Job>,
    /// Shared with the writing task, which forgets what the store has confirmed as gone.
    entries: Arc<Mutex<Vec<Entry>>>,
    /// Pairings that are revoked or halted. Their entries are due at once.
    gone: Mutex<BTreeSet<String>>,
    /// The replies being watched. Locked after the entries, never before.
    watched: Mutex<Vec<Watched>>,
    /// Set when a write failed: memory and store may differ.
    failed: Arc<AtomicBool>,
    /// Counts every change of the entries or of `gone`, and every confirmed write.
    version: Arc<tokio::sync::watch::Sender<u64>>,
    /// The number of the last write the store confirmed. Writes are confirmed in order.
    confirmed: Arc<std::sync::atomic::AtomicU64>,
    /// The number of the last write sent to the writing task. Only changed with the
    /// entries locked, so the numbers are in the order of the writes.
    writes: std::sync::atomic::AtomicU64,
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
        stored: Vec<Outgoing>,
        held_open: impl Send + Sync + 'static,
    ) -> Self {
        let (writer, mut jobs) = tokio::sync::mpsc::unbounded_channel::<Job>();
        let failed = Arc::new(AtomicBool::new(false));
        let write_failed = failed.clone();
        let version = Arc::new(tokio::sync::watch::Sender::new(0));
        let confirmed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (announce, confirm) = (version.clone(), confirmed.clone());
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
                drop(held_open);
                let _ = done.send(written);
            }
        });
        Self(Arc::new(Inner {
            writer,
            entries,
            gone: Mutex::default(),
            watched: Mutex::default(),
            failed,
            version,
            confirmed,
            writes: std::sync::atomic::AtomicU64::new(0),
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
        let mut watched = self.watched();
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

    /// What is known of a watched reply now. That its entry is gone says nothing by itself.
    pub fn reply_fate(&self, key: (&str, &str)) -> ReplyFate {
        let entries = self.entries();
        let watched = self.watched();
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
        let mut watched = self.watched();
        if let Some(w) = watched.iter_mut().find(|w| w.txn_id == txn_id) {
            w.end.get_or_insert(end);
        }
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
            self.remove(&txn_id).await.map_err(Undelivered::Store)?;
        }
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
    pub async fn remove(&self, txn_id: &str) -> Result<(), String> {
        self.remove_where(|e| (e.txn_id == txn_id).then_some(ReplyEnd::Unknown))
            .await
    }

    /// Deletes every entry whose deadline is reached at `now`, whose pairing is gone,
    /// or whose removal was started and not finished: from the store, then from memory.
    /// Needs nothing but the store.
    pub async fn prune(&self, now: OffsetDateTime) -> Result<(), String> {
        let gone = self.gone();
        self.remove_where(|e| due(e, now, gone.contains(&e.pairing_id)))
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
        self.remove_where(|e| {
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
        let _ = self.begin_removal(|e| due(e, now, gone.contains(&e.pairing_id)));
    }

    async fn remove_where(
        &self,
        goes: impl Fn(&Outgoing) -> Option<ReplyEnd>,
    ) -> Result<(), String> {
        let Some(until) = self.begin_removal(goes)? else {
            return Ok(());
        };
        // If this wait is dropped, the write still happens, and the writing task forgets
        // the entries once the store has confirmed it.
        let mut version = self.0.version.subscribe();
        let ended = |_: &u64| self.failed() || self.0.confirmed.load(Ordering::SeqCst) >= until;
        let _ = version.wait_for(ended).await;
        match self.0.confirmed.load(Ordering::SeqCst) >= until {
            true => Ok(()),
            false => Err("the store was not written".into()),
        }
    }

    /// Marks what goes and sends the write without it to the writing task. Returns the number
    /// of the write that has to be confirmed before nothing marked is stored any more, also
    /// what an earlier call marked. Nothing is written for what is on its way already. `goes`
    /// says which go, and what that means for a watched reply.
    fn begin_removal(
        &self,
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

    /// Sends what the store should hold now to the writing task: every entry that is
    /// not leaving. Called with the entries locked, so writes are sent in the order of
    /// the changes they record.
    fn submit(
        &self,
        entries: &[Entry],
    ) -> (u64, tokio::sync::oneshot::Receiver<Result<(), String>>) {
        let number = self.0.writes.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = entries
            .iter()
            .filter(|e| e.leaving.is_none())
            .map(|e| e.event.clone())
            .collect();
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
        started: Arc<Mutex<usize>>,
        gate: Arc<tokio::sync::Semaphore>,
        /// The write with this number (counted from 1) fails.
        fails: Arc<Mutex<Option<usize>>>,
    }

    impl Disk {
        fn holding(entries: &[Outgoing]) -> Self {
            Self {
                disk: Arc::new(Mutex::new(entries.to_vec())),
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
        async fn write(&self, entries: Vec<Outgoing>) -> Result<(), String> {
            let number = {
                let mut started = self.started.lock().unwrap();
                *started += 1;
                *started
            };
            self.gate.acquire().await.unwrap().forget();
            if *self.fails.lock().unwrap() == Some(number) {
                return Err("disk full".into());
            }
            *self.disk.lock().unwrap() = entries;
            Ok(())
        }
    }

    fn entry(txn: &str, pairing: &str, keep_until: i64) -> Outgoing {
        Outgoing {
            pairing_id: pairing.into(),
            room_id: "!room:relay.example".into(),
            txn_id: txn.into(),
            content: "{}".into(),
            keep_until: at(keep_until),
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
        let queue = Queue::new(disk.clone(), all.to_vec(), ());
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
            let queue = Queue::new(disk.clone(), all.to_vec(), ());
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
        let queue = Queue::new(disk.clone(), all.to_vec(), ());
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
        let restarted = Queue::new(disk.clone(), disk.disk.lock().unwrap().clone(), ());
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
                    Queue::new(disk.clone(), kept, ())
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
}
