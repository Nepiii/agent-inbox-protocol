//! Encrypted events that the relay has not accepted yet (spec 8.5, G10b).
//!
//! The queue lives in two places: in memory, and in the encryption library's encrypted
//! store. One rule keeps them honest when a write is interrupted or fails:
//!
//! **Whatever is in the store is also in memory.** An entry is added to memory first and
//! then written; an entry is removed from the store first and only then from memory. So
//! a removal that was cut short is still visible and is made again, and nothing that
//! was deleted from memory can come back from the store after a restart.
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

/// Where the queue is kept at rest. A write replaces everything stored before.
pub(crate) trait QueueStore: Send + 'static {
    fn write(&self, entries: Vec<Outgoing>) -> impl Future<Output = Result<(), String>> + Send;
}

struct Entry {
    event: Outgoing,
    /// Its removal has been sent to the store. It is no longer delivered, and it leaves
    /// memory when the store confirms.
    leaving: bool,
}

/// What is kept alive for as long as a write is on its way.
type HeldOpen = Arc<dyn std::any::Any + Send + Sync>;

type Job = (
    Vec<Outgoing>,
    tokio::sync::oneshot::Sender<Result<(), String>>,
    HeldOpen,
);

struct Inner {
    /// To the one task that writes the store. A snapshot sent here is written in the
    /// order it was sent, to the end, whether or not its sender is still waiting.
    writer: tokio::sync::mpsc::UnboundedSender<Job>,
    entries: Mutex<Vec<Entry>>,
    /// Pairings that are revoked or halted. Their entries are due at once.
    gone: Mutex<BTreeSet<String>>,
    /// Set when a write failed: memory and store may differ.
    failed: Arc<AtomicBool>,
    /// Counts every change of the entries or of `gone`.
    version: tokio::sync::watch::Sender<u64>,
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
        // The only place the store is written. A write is never abandoned half-way:
        // dropping the future of whoever asked for it does not reach this task, and
        // the next write is not started before this one has finished.
        tokio::spawn(async move {
            while let Some((snapshot, done, held_open)) = jobs.recv().await {
                let written = store.write(snapshot).await;
                if written.is_err() {
                    write_failed.store(true, Ordering::SeqCst);
                }
                drop(held_open);
                let _ = done.send(written);
            }
        });
        Self(Arc::new(Inner {
            writer,
            entries: Mutex::new(
                stored
                    .into_iter()
                    .map(|event| Entry {
                        event,
                        leaving: false,
                    })
                    .collect(),
            ),
            gone: Mutex::default(),
            failed,
            version: tokio::sync::watch::Sender::new(0),
            held_open: Arc::new(held_open),
        }))
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// The oldest entry that may still be delivered.
    pub fn first(&self) -> Option<Outgoing> {
        let gone = self.gone();
        self.entries()
            .iter()
            .find(|e| !e.leaving && !gone.contains(&e.event.pairing_id))
            .map(|e| e.event.clone())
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
    /// once if its pairing is gone or its removal is under way. `None` if nothing is
    /// queued, or after a failed write.
    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        if self.failed() {
            return None;
        }
        let gone = self.gone();
        self.entries()
            .iter()
            .map(|e| {
                if e.leaving || gone.contains(&e.event.pairing_id) {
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
            entries.push(Entry {
                event: entry,
                leaving: false,
            });
            self.submit(&entries)
        };
        self.changed();
        Self::confirmed(written).await
    }

    /// Deletes the entry with this transaction ID: from the store, then from memory.
    pub async fn remove(&self, txn_id: &str) -> Result<(), String> {
        self.remove_where(|e| e.txn_id == txn_id).await
    }

    /// Deletes every entry whose deadline is reached at `now`, whose pairing is gone,
    /// or whose removal was started and not finished: from the store, then from memory.
    /// Needs nothing but the store.
    pub async fn prune(&self, now: OffsetDateTime) -> Result<(), String> {
        let gone = self.gone();
        self.remove_where(|e| now >= e.keep_until || gone.contains(&e.pairing_id))
            .await
    }

    async fn remove_where(&self, goes: impl Fn(&Outgoing) -> bool) -> Result<(), String> {
        if self.failed() {
            return Err("the queue of undelivered events is not usable".into());
        }
        // Marked and sent to the store in one step. From here the entries are not
        // delivered any more, and no later write of the queue contains them.
        let written = {
            let mut entries = self.entries();
            for entry in entries.iter_mut() {
                if goes(&entry.event) {
                    entry.leaving = true;
                }
            }
            if !entries.iter().any(|e| e.leaving) {
                return Ok(());
            }
            self.submit(&entries)
        };
        self.changed();
        // If this wait is dropped, the write still happens; the entries stay in memory,
        // marked, and are due at once, so the removal is finished by the next prune.
        Self::confirmed(written).await?;
        self.entries().retain(|e| !e.leaving);
        self.changed();
        Ok(())
    }

    /// Sends what the store should hold now to the writing task: every entry that is
    /// not leaving. Called with the entries locked, so writes are sent in the order of
    /// the changes they record.
    fn submit(&self, entries: &[Entry]) -> tokio::sync::oneshot::Receiver<Result<(), String>> {
        let snapshot = entries
            .iter()
            .filter(|e| !e.leaving)
            .map(|e| e.event.clone())
            .collect();
        let (done, written) = tokio::sync::oneshot::channel();
        if self
            .0
            .writer
            .send((snapshot, done, self.0.held_open.clone()))
            .is_err()
        {
            self.0.failed.store(true, Ordering::SeqCst);
        }
        written
    }

    async fn confirmed(
        written: tokio::sync::oneshot::Receiver<Result<(), String>>,
    ) -> Result<(), String> {
        written
            .await
            .unwrap_or_else(|_| Err("the store was not written".into()))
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
    }

    impl Disk {
        fn holding(entries: &[Outgoing]) -> Self {
            Self {
                disk: Arc::new(Mutex::new(entries.to_vec())),
                started: Arc::default(),
                gate: Arc::new(tokio::sync::Semaphore::new(0)),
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
            *self.started.lock().unwrap() += 1;
            self.gate.acquire().await.unwrap().forget();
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
            // Memory has not forgotten what the store still holds, the entries are not
            // offered for delivery, and they are due at once.
            assert_eq!(in_memory(&queue).len(), 3);
            assert_eq!(queue.next_deadline(), Some(OffsetDateTime::UNIX_EPOCH));
            assert_ne!(queue.first().map(|e| e.txn_id), Some("overdue".into()));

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

            // The removal is finished by the next prune; store and memory agree.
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
        assert_eq!(queue.first(), None, "a gone pairing's entry was offered");
        queue.prune(at(0)).await.unwrap();
        assert!(disk.ids().is_empty() && queue.len() == 0);
    }
}
