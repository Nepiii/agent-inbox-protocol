//! Encrypted messages whose room key is not here yet (specification, B6).
//!
//! The relay delivers a room key apart from the message it is for, and may give the message
//! first. Such a message is kept as it came, encrypted, within the limits below, in the same
//! write as the sync position, and judged again under every rule once the key may be there. It
//! counts as not accepted until then: nothing is decided or answered because of it.

use super::*;

/// How long a message is kept for its key. It says nothing about how long the message itself is
/// good for: that is judged when it is read, as for any other.
pub(super) const KEPT_FOR: time::Duration = time::Duration::hours(1);
const MAX_PER_PAIRING: usize = 16;
const MAX_BYTES_PER_PAIRING: usize = 512 * 1024;
const MAX_IN_STORE: usize = 64;
const MAX_BYTES_IN_STORE: usize = 2 * 1024 * 1024;
/// How long after telling the owner that messages were given up more of them are only counted.
const QUIET: std::time::Duration = std::time::Duration::from_secs(600);

/// The message being tried again.
pub(super) struct Trying {
    digest: String,
    /// Its key is still not here.
    missing: bool,
}

/// How much is kept: messages, and the bytes of their events. The record around an event (its
/// digest and time, and how the state file is laid out) comes on top.
#[derive(Clone, Copy, Default)]
struct Kept {
    count: usize,
    bytes: usize,
}

impl Kept {
    fn of<'a>(unread: impl Iterator<Item = &'a Unread>) -> Self {
        unread.fold(Self::default(), |sum, u| sum.and(u.bytes))
    }
    fn and(self, bytes: usize) -> Self {
        Self {
            count: self.count + 1,
            bytes: self.bytes.saturating_add(bytes),
        }
    }
    fn within(self, count: usize, bytes: usize) -> bool {
        self.count <= count && self.bytes <= bytes
    }
}

/// Of an encrypted event only what the library is given to decrypt it, and when the relay says
/// it was sent. `sender_key` and `device_id` are kept as they came, for the library alone, so
/// that it judges what it would have judged on time: nothing here reads them (B5).
fn needed(event: &Value) -> Value {
    let of = |from: &Value, names: &[&str]| -> Value {
        let there = names.iter().filter_map(|n| Some((*n, from.get(*n)?)));
        let plain = there.filter(|(_, v)| v.is_string() || v.is_number());
        Value::Object(plain.map(|(n, v)| (n.to_owned(), v.clone())).collect())
    };
    let mut kept = of(event, &["type", "sender", "event_id", "origin_server_ts"]);
    let names = [
        "algorithm",
        "ciphertext",
        "session_id",
        "sender_key",
        "device_id",
    ];
    kept["content"] = of(&event["content"], &names);
    kept
}

/// The same message, whatever else the relay says of it: its session and its ciphertext.
fn digest(event: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut of = Sha256::new();
    for part in ["session_id", "ciphertext"] {
        let part = event["content"][part].as_str().unwrap_or_default();
        of.update((part.len() as u64).to_be_bytes());
        of.update(part);
    }
    of.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether a message kept then is kept, and tried, no longer now. A clock that was set back is no reason to
/// keep it for ever.
fn over(since: OffsetDateTime, now: OffsetDateTime) -> bool {
    let age = now - since;
    age >= KEPT_FOR || age < -time::Duration::minutes(1)
}

impl<T: Transport> Agent<T> {
    /// The room key of this message is missing. Keeps it, unless it is kept already or there is
    /// no room for it. In memory: written with the sync position, or before.
    pub(super) fn key_missing(&mut self, pairing_id: &str, event: &Value) {
        if let Some(trying) = &mut self.trying {
            trying.missing = true;
            return;
        }
        let all = self.state.pairings.values().flat_map(|p| &p.unread);
        let all = Kept::of(all);
        let Some(pairing) = self.state.pairings.get_mut(pairing_id) else {
            return;
        };
        let digest = digest(event);
        let kept = &mut pairing.unread;
        if pairing.given_up.contains(&digest) || kept.iter().any(|u| u.digest == digest) {
            return;
        }
        let event = needed(event);
        let bytes = event.to_string().len();
        let here = Kept::of(kept.iter()).and(bytes);
        if here.within(MAX_PER_PAIRING, MAX_BYTES_PER_PAIRING)
            && all.and(bytes).within(MAX_IN_STORE, MAX_BYTES_IN_STORE)
        {
            kept.push(Unread {
                digest,
                bytes,
                event,
                since: OffsetDateTime::now_utc(),
            });
        } else {
            self.give_up(1);
        }
    }

    /// Takes the message being tried again out of those kept: in the write of its replay mark.
    pub(super) fn dealt_with(&mut self, pairing_id: &str) {
        let Some(trying) = &self.trying else {
            return;
        };
        if let Some(pairing) = self.state.pairings.get_mut(pairing_id) {
            pairing.unread.retain(|u| u.digest != trying.digest);
        }
    }

    /// Gives up what was kept for its whole time, unread, in memory. Whether there was any.
    pub(super) fn end_unread(&mut self, now: OffsetDateTime) -> bool {
        let mut ended = 0;
        for pairing in self.state.pairings.values_mut() {
            let of = &mut pairing.given_up;
            pairing.unread.retain(|u| {
                let ends = over(u.since, now);
                if ends {
                    of.push(u.digest.clone());
                    ended += 1;
                }
                !ends
            });
            let many = of.len().saturating_sub(MAX_PER_PAIRING);
            of.drain(..many);
        }
        self.give_up(ended);
        ended > 0
    }

    /// Tries what is kept again, in the order in which it came, before anything newer is read.
    /// At every answer of the relay, whatever is in it: a key may have come without news of the
    /// room, or have been stored just before a restart.
    pub(super) async fn read_again(
        &mut self,
        received: &mut Vec<Received>,
    ) -> Result<(), AgentError> {
        self.trying = None;
        let some = |p: &&Pairing| p.state == PairingState::Active && !p.unread.is_empty();
        let digests = |p: &Pairing| p.unread.iter().map(|u| u.digest.clone()).collect();
        let kept: Vec<(String, String, Vec<String>)> = self
            .state
            .pairings
            .values()
            .filter(some)
            .filter_map(|p| Some((p.id.clone(), p.room_id.clone()?, digests(p))))
            .collect();
        for (pairing_id, room, digests) in kept {
            for digest in digests {
                // Time passes while others are tried, and what was tried before may have ended
                // the pairing, and with it all of these.
                self.end_unread(OffsetDateTime::now_utc());
                let pairing = self.state.pairings.get(&pairing_id);
                let of = pairing.filter(|p| p.state == PairingState::Active);
                let one = of.and_then(|p| p.unread.iter().find(|u| u.digest == digest));
                let Some(event) = one.map(|u| u.event.clone()) else {
                    continue;
                };
                self.trying = Some(Trying {
                    digest,
                    missing: false,
                });
                self.take_in(&pairing_id, &room, &event, received).await?;
                if self.trying.as_ref().is_some_and(|t| !t.missing) {
                    self.dealt_with(&pairing_id);
                }
                self.trying = None;
            }
        }
        Ok(())
    }

    /// The owner is to be told of so many. Written with what gives them up.
    pub(super) fn give_up(&mut self, how_many: usize) {
        for _ in 0..how_many {
            self.dropped.push(DropReason::Undecryptable);
        }
        self.state.given_up = self.state.given_up.saturating_add(how_many);
    }

    /// How many to tell of now. They stay written down until then, over a restart as well. After
    /// that a stop before the line is on the screen loses it: the notice is best effort.
    pub(super) fn tell_given_up(&mut self) -> usize {
        // Also while the relay gives no answer.
        let ended =
            !self.halted.load(Ordering::Relaxed) && self.end_unread(OffsetDateTime::now_utc());
        let quiet = self.told_given_up.is_some_and(|at| at.elapsed() < QUIET);
        let tell = match quiet {
            true => 0,
            false => std::mem::take(&mut self.state.given_up),
        };
        if tell > 0 {
            self.told_given_up = Some(std::time::Instant::now());
        }
        // What fails here halts the agent, as every failed write does.
        if ended || tell > 0 {
            let _ = self.save();
        }
        tell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_decrypting_takes_is_kept() {
        let event = json!({
            "type": "m.room.encrypted", "sender": "@a:relay.example", "event_id": "$e",
            "origin_server_ts": 1, "unsigned": {"age": 5}, "room_id": "!r", "x": "y",
            "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "c", "session_id": "s",
                "device_id": "D", "sender_key": {"not": "text"}, "m.relates_to": {"event_id": "$o"}},
        });
        assert_eq!(
            needed(&event),
            json!({
                "type": "m.room.encrypted", "sender": "@a:relay.example", "event_id": "$e",
                "origin_server_ts": 1,
                "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "c",
                    "session_id": "s", "device_id": "D"},
            })
        );
        assert_eq!(needed(&needed(&event)), needed(&event));
    }

    #[test]
    fn a_message_is_the_same_by_what_is_encrypted() {
        let of = |id: &str, session: &str, text: &str| {
            digest(&json!({"event_id": id, "content": {"session_id": session, "ciphertext": text}}))
        };
        assert_eq!(of("$a", "s", "c"), of("$b", "s", "c"));
        assert_ne!(of("$a", "s", "c"), of("$a", "s", "d"));
        assert_ne!(of("$a", "sc", ""), of("$a", "s", "c"));
    }

    #[test]
    fn an_hour_and_not_longer_for_a_clock_set_back() {
        let then = OffsetDateTime::UNIX_EPOCH + time::Duration::days(1);
        assert!(!over(then, then));
        assert!(!over(then, then + KEPT_FOR - time::Duration::SECOND));
        assert!(over(then, then + KEPT_FOR));
        assert!(!over(then, then - time::Duration::SECOND));
        assert!(over(then, then - time::Duration::hours(1)));
    }

    #[test]
    fn both_limits_hold_to_the_last_one_and_byte() {
        let kept = |count, bytes| Kept { count, bytes };
        let here = |k: Kept| k.within(MAX_PER_PAIRING, MAX_BYTES_PER_PAIRING);
        assert!(here(kept(15, 0).and(1)));
        assert!(!here(kept(16, 0).and(1)));
        assert!(here(kept(1, MAX_BYTES_PER_PAIRING - 7).and(7)));
        assert!(!here(kept(1, MAX_BYTES_PER_PAIRING - 7).and(8)));
        assert!(!here(kept(1, 1).and(usize::MAX)));
        let all = |k: Kept| k.within(MAX_IN_STORE, MAX_BYTES_IN_STORE);
        assert!(all(kept(63, 0).and(1)) && !all(kept(64, 0).and(1)));
        assert!(all(kept(1, MAX_BYTES_IN_STORE - 7).and(7)));
        assert!(!all(kept(1, MAX_BYTES_IN_STORE - 7).and(8)));
    }
}
