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
//! Writes are made one at a time. A handle to the queue ([`Queue`] is cheap to clone)
//! can prune it while the agent itself is busy with the relay.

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
pub(crate) trait QueueStore {
    fn write(&self, entries: &[Outgoing]) -> impl Future<Output = Result<(), String>>;
}

struct Inner<S> {
    store: S,
    /// Held for the length of every write, so that writes cannot overtake each other.
    writer: Arc<tokio::sync::Mutex<()>>,
    entries: Mutex<Vec<Outgoing>>,
    /// Pairings that are revoked or halted. Their entries are due at once.
    gone: Mutex<BTreeSet<String>>,
    /// Set when a write failed: memory and store may differ.
    failed: AtomicBool,
}

pub(crate) struct Queue<S>(Arc<Inner<S>>);

impl<S> Clone for Queue<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// The right to write next. Taken before an event is encrypted, so that nothing waits
/// between the encryption and the event's place in the queue.
pub(crate) struct Slot {
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl<S: QueueStore> Queue<S> {
    /// `stored` is what the store held when it was opened.
    pub fn new(store: S, stored: Vec<Outgoing>) -> Self {
        Self(Arc::new(Inner {
            store,
            writer: Arc::default(),
            entries: Mutex::new(stored),
            gone: Mutex::default(),
            failed: AtomicBool::new(false),
        }))
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn first(&self) -> Option<Outgoing> {
        self.entries().first().cloned()
    }

    /// True once a write failed. Nothing more is queued or delivered then.
    pub fn failed(&self) -> bool {
        self.0.failed.load(Ordering::SeqCst)
    }

    /// The pairings whose entries must go, replacing what was said before.
    pub fn set_gone(&self, pairings: BTreeSet<String>) {
        *self.0.gone.lock().unwrap_or_else(|e| e.into_inner()) = pairings;
    }

    /// The earliest time at which an entry is due for deletion: its own deadline, or at
    /// once if its pairing is gone. `None` if nothing is queued, or after a failed write.
    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        if self.failed() {
            return None;
        }
        let gone = self.gone();
        self.entries()
            .iter()
            .map(|e| {
                if gone.contains(&e.pairing_id) {
                    OffsetDateTime::UNIX_EPOCH
                } else {
                    e.keep_until
                }
            })
            .min()
    }

    pub async fn reserve(&self) -> Slot {
        Slot {
            _turn: self.0.writer.clone().lock_owned().await,
        }
    }

    /// Adds an entry: to memory at once, then to the store.
    pub async fn push(&self, slot: Slot, entry: Outgoing) -> Result<(), String> {
        let all = {
            let mut entries = self.entries();
            entries.push(entry);
            entries.clone()
        };
        let written = self.write(&all).await;
        drop(slot);
        written
    }

    /// Deletes the entry with this transaction ID: from the store, then from memory.
    pub async fn remove(&self, txn_id: &str) -> Result<(), String> {
        self.remove_where(|e| e.txn_id == txn_id).await
    }

    /// Deletes every entry whose deadline is reached at `now` or whose pairing is gone:
    /// from the store, then from memory. Needs nothing but the store.
    pub async fn prune(&self, now: OffsetDateTime) -> Result<(), String> {
        let gone = self.gone();
        self.remove_where(|e| now >= e.keep_until || gone.contains(&e.pairing_id))
            .await
    }

    async fn remove_where(&self, goes: impl Fn(&Outgoing) -> bool) -> Result<(), String> {
        if self.failed() {
            return Err("the queue of undelivered events is not usable".into());
        }
        let _slot = self.reserve().await;
        let kept: Vec<Outgoing> = {
            let entries = self.entries();
            if !entries.iter().any(&goes) {
                return Ok(());
            }
            entries.iter().filter(|e| !goes(e)).cloned().collect()
        };
        // The store first. If this is cut short, memory still shows the entries and
        // the removal is made again; if it fails, the queue stops.
        self.write(&kept).await?;
        *self.entries() = kept;
        Ok(())
    }

    async fn write(&self, entries: &[Outgoing]) -> Result<(), String> {
        let written = self.0.store.write(entries).await;
        if written.is_err() {
            self.0.failed.store(true, Ordering::SeqCst);
        }
        written
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, Vec<Outgoing>> {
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
    use std::{
        pin::{pin, Pin},
        task::{Context, Poll, Waker},
    };

    use super::*;

    /// A store that needs several attempts for each write, so that a write can be cut
    /// short at any of them. `disk` is what a restart would find.
    #[derive(Clone, Default)]
    struct SlowDisk {
        disk: Arc<Mutex<Vec<Outgoing>>>,
        writes: Arc<Mutex<usize>>,
    }

    struct GiveWay(bool);

    impl Future for GiveWay {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
            if std::mem::replace(&mut self.0, true) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }
    }

    const ATTEMPTS: usize = 3;

    impl QueueStore for SlowDisk {
        async fn write(&self, entries: &[Outgoing]) -> Result<(), String> {
            for _ in 0..ATTEMPTS {
                GiveWay(false).await;
            }
            *self.disk.lock().unwrap() = entries.to_vec();
            *self.writes.lock().unwrap() += 1;
            Ok(())
        }
    }

    /// Runs `work` for at most `steps` attempts, then drops it.
    fn run_for<T>(steps: usize, work: impl Future<Output = T>) -> Option<T> {
        let mut work = pin!(work);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..steps {
            if let Poll::Ready(done) = work.as_mut().poll(&mut cx) {
                return Some(done);
            }
        }
        None
    }

    fn entry(txn: &str, pairing: &str, keep_until: i64) -> Outgoing {
        Outgoing {
            pairing_id: pairing.into(),
            room_id: "!room:relay.example".into(),
            txn_id: txn.into(),
            content: "{}".into(),
            keep_until: OffsetDateTime::from_unix_timestamp(keep_until).unwrap(),
        }
    }

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(seconds).unwrap()
    }

    /// Three entries on disk and in memory: one overdue at time 100, one for a pairing
    /// that is gone, one that stays.
    fn stocked() -> (Queue<SlowDisk>, SlowDisk, Vec<Outgoing>) {
        let all = vec![
            entry("overdue", "pairing-0001", 100),
            entry("revoked", "pairing-0002", 900),
            entry("stays", "pairing-0001", 900),
        ];
        let disk = SlowDisk::default();
        *disk.disk.lock().unwrap() = all.clone();
        let queue = Queue::new(disk.clone(), all.clone());
        queue.set_gone(["pairing-0002".to_owned()].into());
        (queue, disk, all)
    }

    fn ids(entries: &[Outgoing]) -> Vec<String> {
        entries.iter().map(|e| e.txn_id.clone()).collect()
    }

    /// A removal (by pruning, and after a confirmed delivery) is cut short at every point.
    /// Whatever the store then holds, memory holds too, so nothing deleted from memory
    /// is left for a restart to bring back; and the same removal, made again, finishes
    /// the job in both places.
    #[test]
    fn a_removal_cut_short_leaves_nothing_in_the_store_that_memory_forgot() {
        for removal in ["prune", "delivered"] {
            let mut cut_short = 0;
            for steps in 1..=ATTEMPTS + 2 {
                let (queue, disk, _) = stocked();
                let finished = match removal {
                    "prune" => run_for(steps, queue.prune(at(100))),
                    _ => run_for(steps, queue.remove("overdue")),
                };
                let on_disk = ids(&disk.disk.lock().unwrap());
                let in_memory = ids(&queue.entries());
                assert!(
                    on_disk.iter().all(|id| in_memory.contains(id)),
                    "{removal} cut after {steps}: the store has {on_disk:?}, memory {in_memory:?}"
                );
                if finished.is_none() {
                    cut_short += 1;
                    assert_eq!(in_memory.len(), 3, "published before it was written");
                    // The deadline is still shown, so the timer comes back for it.
                    assert!(queue.next_deadline().is_some_and(|t| t <= at(100)));
                }
                // Made again, it completes; a "restart" then finds exactly what memory has.
                run_for(100, queue.prune(at(100))).unwrap().unwrap();
                assert_eq!(ids(&queue.entries()), ["stays"]);
                assert_eq!(ids(&disk.disk.lock().unwrap()), ["stays"]);
                assert_eq!(queue.next_deadline(), Some(at(900)));
            }
            assert!(
                cut_short >= ATTEMPTS,
                "{removal}: the cut was not exercised"
            );
        }
    }

    /// Pruning from a second handle while the first is in the middle of adding an entry:
    /// the two writes do not overtake each other, and both changes are in the store.
    #[test]
    fn a_prune_and_an_addition_at_the_same_time_are_both_kept() {
        let (queue, disk, _) = stocked();
        let pruner = queue.clone();
        let mut cx = Context::from_waker(Waker::noop());
        let slot = run_for(1, queue.reserve()).unwrap();
        let mut adding = pin!(queue.push(slot, entry("new", "pairing-0001", 900)));
        let mut pruning = pin!(pruner.prune(at(100)));
        let (mut added, mut pruned) = (false, false);
        // The prune is asked first every time, and still has to wait its turn.
        for _ in 0..50 {
            if !pruned {
                pruned = pruning.as_mut().poll(&mut cx).is_ready();
            }
            if !added {
                added = adding.as_mut().poll(&mut cx).is_ready();
            }
        }
        assert!(added && pruned);
        assert_eq!(*disk.writes.lock().unwrap(), 2);
        assert_eq!(ids(&disk.disk.lock().unwrap()), ["stays", "new"]);
        assert_eq!(ids(&queue.entries()), ["stays", "new"]);
    }

    /// An addition cut short is in memory and not yet in the store; the next write of
    /// any kind stores it.
    #[test]
    fn an_addition_cut_short_is_stored_by_the_next_write() {
        let (queue, disk, _) = stocked();
        let slot = run_for(1, queue.reserve()).unwrap();
        assert!(run_for(2, queue.push(slot, entry("new", "pairing-0001", 900))).is_none());
        assert_eq!(queue.len(), 4);
        assert_eq!(disk.disk.lock().unwrap().len(), 3);
        run_for(100, queue.prune(at(100))).unwrap().unwrap();
        assert_eq!(ids(&disk.disk.lock().unwrap()), ["stays", "new"]);
    }
}
