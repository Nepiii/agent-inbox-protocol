//! What a room held while this inbox did not look (T2, T4).
//!
//! A `/sync` answer may leave out the older part of what is new in a room (`limited`), and says
//! of the members then only who is there now. What is missing is read forward, in the relay's
//! own order, until the first event of the answer appears: that meeting, and nothing else, shows
//! that the two parts have nothing between them. The same way a room is read once from its
//! creation, for a pairing this inbox has not followed without a gap from its start.
//!
//! It shows what the relay supplies and no more: a relay that leaves an event out of its own
//! history is not found out by this.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use crate::pairing::{Covered, Pin};
use crate::transport::{Method, Transport, TransportError};

/// Events asked for at once. With the largest event a relay takes (64 KiB) a page stays under
/// what is read of one answer.
const PAGE: usize = 50;
/// The most read for one room at one time. Everything the pages hold counts, the last page
/// and what comes twice included; what the sync answer itself held does not.
const MOST_EVENTS: usize = 5_000;
const MOST_PAGES: usize = 300;
const MOST_BYTES: usize = 32 * 1024 * 1024;
/// The longest the reading of one room may take. Then it is tried again. Each room has its
/// own time, so that no room uses up what another one needs.
const MOST_TIME: Duration = Duration::from_secs(60);

/// Why a pairing is suspended when the history of its room cannot be read whole.
pub(crate) fn not_whole(why: &str) -> String {
    format!("earlier events in the pairing room can't be read in full: {why}")
}
/// Why it is suspended when one of the two was away in between: nobody can say what the relay
/// did not show of that time.
pub(crate) const LEFT: &str = "one of you left the pairing room or was removed from it";
/// Why it is suspended when somebody else was in the room.
pub(crate) const THIRD: &str = "a third member appeared in the pairing room";

/// Why a reading ended without its proof.
#[derive(Debug)]
pub(crate) enum Stop {
    /// Nothing is decided by it: the relay could not be reached, was busy or was interrupted.
    Later(TransportError),
    /// Asking again cannot help.
    Never(&'static str),
}

fn stopped(e: TransportError) -> Stop {
    match &e {
        // Only an answer of the relay itself is final, and not of something in front of it.
        TransportError::Status { status, body } => {
            let own = body.get("errcode").is_some_and(Value::is_string);
            if own && matches!(status, 400 | 403 | 404) {
                Stop::Never("the relay refuses it")
            } else {
                Stop::Later(e)
            }
        }
        TransportError::TooLarge => Stop::Never("a page is too large"),
        _ => Stop::Later(e),
    }
}

/// One page: its events in the relay's order, and where the next one starts.
fn page(answer: &Value, room: &str) -> Result<(Vec<Value>, Option<String>), Stop> {
    let bad = Stop::Never("a page is malformed");
    let Some(events) = answer.get("chunk").and_then(Value::as_array) else {
        return Err(bad);
    };
    let whole = |e: &Value| {
        e.get("event_id")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
            && e.get("type").is_some_and(Value::is_string)
            && e.get("room_id").is_none_or(|r| r == room)
    };
    if !events.iter().all(whole) {
        return Err(bad);
    }
    let end = match answer.get("end") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if (1..=crate::agent::MAX_SYNC_TOKEN).contains(&t.len()) => {
            Some(t.clone())
        }
        Some(_) => return Err(bad),
    };
    Ok((events.clone(), end))
}

/// What was read so far for one room.
#[derive(Default)]
struct Spent {
    pages: usize,
    events: usize,
    bytes: usize,
}

impl Spent {
    /// Counts one page, before anything of it is used.
    fn take(&mut self, answer: &Value, events: usize) -> Result<(), Stop> {
        self.pages += 1;
        self.events += events;
        self.bytes += answer.to_string().len();
        if self.pages > MOST_PAGES || self.events > MOST_EVENTS || self.bytes > MOST_BYTES {
            return Err(Stop::Never("there is too much of it"));
        }
        Ok(())
    }
}

fn id(event: &Value) -> &str {
    event["event_id"].as_str().unwrap_or_default()
}

/// Reads `room` forward from `from`, or from its first event, until the event `until`, which is
/// not among what is returned. An event in `after` must not come before it.
async fn walk<T: Transport>(
    relay: &T,
    room: &str,
    from: Option<&str>,
    until: &str,
    after: &BTreeSet<&str>,
    spent: &mut Spent,
) -> Result<Vec<Value>, Stop> {
    let mut read: Vec<Value> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursors: BTreeSet<String> = from.map(str::to_owned).into_iter().collect();
    let mut from = from.map(str::to_owned);
    loop {
        let mut path = format!(
            "{}/rooms/{}/messages?dir=f&limit={PAGE}",
            crate::agent::CS,
            crate::agent::enc(room)
        );
        if let Some(from) = &from {
            path.push_str(&format!("&from={}", crate::agent::enc(from)));
        }
        let answer = relay
            .call(Method::Get, &path, None)
            .await
            .map_err(stopped)?;
        let (events, end) = page(&answer, room)?;
        spent.take(&answer, events.len())?;
        for event in events {
            if id(&event) == until {
                return Ok(read);
            }
            if after.contains(id(&event)) {
                return Err(Stop::Never("the relay gives two orders"));
            }
            // Pages may overlap.
            if seen.insert(id(&event).to_owned()) {
                if unreadable(&event) {
                    return Err(Stop::Never(UNREADABLE));
                }
                read.push(event);
            }
        }
        let Some(end) = end else {
            return Err(Stop::Never("it ends too early"));
        };
        if !cursors.insert(end.clone()) {
            return Err(Stop::Never("the relay repeats itself"));
        }
        from = Some(end);
    }
}

const UNREADABLE: &str = "it names a member unreadably";

/// Whether an event about a member says nothing that can be read of it.
fn unreadable(event: &Value) -> bool {
    let known = ["join", "invite", "knock", "leave", "ban"];
    event["type"] == "m.room.member"
        && !(event["state_key"].as_str().is_some_and(|m| !m.is_empty())
            && event["content"]["membership"]
                .as_str()
                .is_some_and(|m| known.contains(&m)))
}

/// What an event says that a pairing's room must never have had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Breach {
    Third,
    Left,
    Unreadable,
}

impl Breach {
    pub(crate) fn reason(self) -> String {
        match self {
            Breach::Third => THIRD.into(),
            Breach::Left => LEFT.into(),
            Breach::Unreadable => not_whole(UNREADABLE),
        }
    }
}

/// Which of the two is known to have joined, as the events are seen in their order.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Members {
    pub own: bool,
    pub peer: bool,
}

impl Members {
    /// Whether this event says that the other side's own account, which had joined, left by itself.
    pub(crate) fn departs(&self, event: &Value, peer: &str) -> bool {
        self.peer && leaves_itself(event, peer)
    }

    /// The only course a pairing's room takes: one makes it and joins, the other is invited
    /// and joins. The program never leaves a pairing's room, and never invites twice. (The room of
    /// a share that ends before its owner's inbox has a pairing for it is left.)
    pub(crate) fn see(&mut self, event: &Value, own: &str, peer: &str) -> Option<Breach> {
        if event["type"] != "m.room.member" {
            return None;
        }
        if unreadable(event) {
            return Some(Breach::Unreadable);
        }
        let membership = event["content"]["membership"].as_str().unwrap_or_default();
        let member = event["state_key"].as_str().unwrap_or_default();
        let joined = if member == own {
            &mut self.own
        } else if member == peer {
            &mut self.peer
        } else {
            // Only a ban does not show that they were there.
            return (membership != "ban").then_some(Breach::Third);
        };
        match membership {
            "join" => *joined = true,
            "invite" if !*joined => {}
            _ => return Some(Breach::Left),
        }
        None
    }
}

/// An account's leaving by its own hand, with an ID to find it by again.
pub(crate) fn leaves_itself(event: &Value, who: &str) -> bool {
    event["type"] == "m.room.member"
        && event["state_key"] == who
        && event["sender"] == who
        && event["content"]["membership"] == "leave"
        && !id(event).is_empty()
}

/// Where in these events the leaving with this ID stands. Only one event there has the ID, and it
/// says that `who` left: pages are read without repeats, but one answer of the relay may hold an ID
/// twice, and then its place is not known.
pub(crate) fn leaving_at(events: &[Value], named: &str, who: &str) -> Option<usize> {
    let mut at = events.iter().enumerate().filter(|(_, e)| id(e) == named);
    let (place, event) = at.next()?;
    (at.next().is_none() && leaves_itself(event, who)).then_some(place)
}

/// What the reading of a pairing's room came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// From its creation to that event, nobody but the two.
    Clean(Covered),
    Third,
    Left,
    /// Nobody but the two, until the other side's own account left by itself: until where it was
    /// read, and the ID of the event that says so.
    Departed(Covered, String),
    /// And why.
    NotWhole(&'static str),
}

/// [`whole`], for a room that was just joined.
pub(crate) async fn check_one<T: Transport>(
    relay: &T,
    own: &str,
    room: &str,
    pin: &Pin,
) -> Result<Verdict, TransportError> {
    match tokio::time::timeout(MOST_TIME, whole(relay, own, room, pin)).await {
        Ok(read) => read,
        Err(_) => Err(too_slow()),
    }
}

/// The most events of a room's past, newest first, among which a message of this account is
/// looked for, however many the relay puts on a page.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const LOOK_EVENTS: usize = 500;
/// The most pages for that: a relay may give smaller ones than it was asked for.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const LOOK_PAGES: usize = 50;

/// Whether the relay has an event of this account in this room that `is` the one looked for.
/// Reads a bounded part of the room's past and changes nothing. False says nothing: it was not
/// found there, or the relay gave no clear answer. `None`: the relay could not be reached.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn has_own<T: Transport>(
    relay: &T,
    own: &str,
    room: &str,
    is: impl Fn(&Value) -> bool,
) -> Option<bool> {
    let look = async {
        let mut from: Option<String> = None;
        let mut spent = Spent::default();
        let mut left = LOOK_EVENTS;
        for _ in 0..LOOK_PAGES {
            let mut path = format!(
                "{}/rooms/{}/messages?dir=b&limit={PAGE}",
                crate::agent::CS,
                crate::agent::enc(room)
            );
            if let Some(from) = &from {
                path.push_str(&format!("&from={}", crate::agent::enc(from)));
            }
            let answer = match relay.call(Method::Get, &path, None).await {
                Ok(answer) => answer,
                Err(TransportError::Unreachable(_)) => return None,
                Err(_) => return Some(false),
            };
            let Ok((events, end)) = page(&answer, room) else {
                return Some(false);
            };
            if spent.take(&answer, events.len()).is_err() {
                return Some(false);
            }
            let looked = events.iter().take(left);
            if looked.into_iter().any(|e| e["sender"] == own && is(e)) {
                return Some(true);
            }
            left = left.saturating_sub(events.len());
            if left == 0 || end.is_none() || end == from {
                return Some(false);
            }
            from = end;
        }
        Some(false)
    };
    tokio::time::timeout(MOST_TIME, look).await.ok().flatten()
}

fn too_slow() -> TransportError {
    TransportError::Unreachable("the history of a room took too long to read".into())
}

/// Reads the whole room of a pairing once, from its creation to an event that was its newest
/// when this began. Looks at the members only.
async fn whole<T: Transport>(
    relay: &T,
    own: &str,
    room: &str,
    pin: &Pin,
) -> Result<Verdict, TransportError> {
    let read = async {
        let path = format!(
            "{}/rooms/{}/messages?dir=b&limit=1",
            crate::agent::CS,
            crate::agent::enc(room)
        );
        let newest = relay
            .call(Method::Get, &path, None)
            .await
            .map_err(stopped)?;
        let mut spent = Spent::default();
        let (events, _) = page(&newest, room)?;
        spent.take(&newest, events.len())?;
        let newest = events;
        let Some(newest) = newest.into_iter().next() else {
            return Err(Stop::Never("the room is empty"));
        };
        let mut events = walk(relay, room, None, id(&newest), &BTreeSet::new(), &mut spent).await?;
        if unreadable(&newest) {
            return Err(Stop::Never(UNREADABLE));
        }
        events.push(newest);
        let first = &events[0];
        if first["type"] != "m.room.create" || first["state_key"] != "" {
            return Err(Stop::Never("its start is not there"));
        }
        Ok(events)
    };
    let events = match read.await {
        Ok(events) => events,
        Err(Stop::Later(e)) => return Err(e),
        Err(Stop::Never(why)) => return Ok(Verdict::NotWhole(why)),
    };
    let covered = |boundary: &str, peer_joined| Covered {
        room_id: room.to_owned(),
        pin: pin.clone(),
        boundary: boundary.to_owned(),
        peer_joined,
    };
    let mut members = Members::default();
    for (i, event) in events.iter().enumerate() {
        if members.own && members.departs(event, &pin.user_id) {
            let until = covered(id(&events[i - 1]), true);
            return Ok(Verdict::Departed(until, id(event).to_owned()));
        }
        match members.see(event, own, &pin.user_id) {
            None => {}
            Some(Breach::Third) => return Ok(Verdict::Third),
            Some(Breach::Left) => return Ok(Verdict::Left),
            Some(Breach::Unreadable) => return Ok(Verdict::NotWhole(UNREADABLE)),
        }
    }
    if !members.own {
        return Ok(Verdict::NotWhole("your own joining is not there"));
    }
    let boundary = events.last().map(id).unwrap_or_default();
    Ok(Verdict::Clean(covered(boundary, members.peer)))
}

/// A room of a pairing that may be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watched {
    pub pairing_id: String,
    pub pin: Pin,
    /// Active, and its history is not known to be whole.
    pub unchecked: bool,
}

/// What a reading found, for the agent to act on before anything else.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub pairing_id: String,
    pub room: String,
    pub pin: Pin,
    pub verdict: Verdict,
}

#[derive(Default)]
struct Known {
    rooms: BTreeMap<String, Watched>,
    found: Vec<Found>,
    /// A sync answer was taken in whole since the store was opened, and none was cut off since.
    settled: bool,
    /// The relay was asked, since the store was opened, for an answer that it gives at once.
    asked_at_once: bool,
    /// The last answer that was given back is the one to that question.
    whole: bool,
    /// The pairing whose history could not be read just now.
    waits: Option<String>,
    /// The project it is for, if the other side's leaving was shown and is missing now.
    left: Option<String>,
}

/// Shared by the agent and its line to the relay.
#[derive(Default)]
pub(crate) struct History(Mutex<Known>);

impl History {
    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn watch(&self, rooms: BTreeMap<String, Watched>) {
        self.known().rooms = rooms;
    }

    /// Whether anything may leave: not before the first sync answer after opening was taken in,
    /// and not while one is known to be cut off.
    pub(crate) fn settled(&self) -> bool {
        self.known().settled
    }

    pub(crate) fn settle(&self) {
        let mut known = self.known();
        known.settled = true;
        // Also for a new inbox, whose first answer was whole anyway.
        known.asked_at_once = true;
        (known.waits, known.left) = (None, None);
    }

    pub(crate) fn hold(&self) {
        self.known().settled = false;
    }

    /// Whether to ask for an answer that the relay gives at once although nothing is new: once
    /// after the opening. Later there is something new whenever everything is held, and the
    /// ordinary answer comes at once. Whether something waits to be sent makes no difference, so
    /// that the relay does not learn it from this. After a failure the relay is asked as always.
    pub(crate) fn ask_at_once(&self) -> bool {
        let mut known = self.known();
        !std::mem::replace(&mut known.asked_at_once, true)
    }

    /// Whether the last answer that was given back is the one with the whole state.
    pub(crate) fn answered(&self, whole: bool) {
        self.known().whole = whole;
    }

    /// The same, asked by whoever takes that answer in; true once.
    pub(crate) fn take_whole(&self) -> bool {
        std::mem::take(&mut self.known().whole)
    }

    pub(crate) fn take_found(&self) -> Vec<Found> {
        std::mem::take(&mut self.known().found)
    }

    /// The pairing that everything waits for, if the history of its room could not be read.
    pub(crate) fn waits(&self) -> Option<String> {
        self.known().waits.clone()
    }

    /// Keeps one result for a pairing with this room and this pin. What stops it is final.
    fn found(&self, room: &str, watched: &Watched, verdict: Verdict) {
        let mut known = self.known();
        let same = |f: &&mut Found| {
            f.pairing_id == watched.pairing_id && f.room == room && f.pin == watched.pin
        };
        if let Some(before) = known.found.iter_mut().find(same) {
            if matches!(before.verdict, Verdict::Clean(_)) {
                before.verdict = verdict;
            }
            return;
        }
        known.found.push(Found {
            pairing_id: watched.pairing_id.clone(),
            room: room.to_owned(),
            pin: watched.pin.clone(),
            verdict,
        });
    }

    pub(crate) fn wait_for(&self, pairing_id: &str) {
        let mut known = self.known();
        known.settled = false;
        known.waits = Some(pairing_id.to_owned());
        known.left = None;
    }

    /// The same, because a leaving that the relay showed is not in its history now.
    pub(crate) fn wait_for_leaving(&self, pairing_id: &str, project: &str) {
        self.wait_for(pairing_id);
        self.known().left = Some(project.to_owned());
    }

    /// The project of the connection whose leaving is missing.
    pub(crate) fn waits_left(&self) -> Option<String> {
        self.known().left.clone()
    }

    /// Reads the rooms not known to be whole, each from its start.
    /// A room that was read by an earlier try is not read again: the sync position has not
    /// moved since, so the next answer still begins before the end of that reading.
    pub(crate) async fn check<T: Transport>(
        &self,
        relay: &T,
        own: &str,
    ) -> Result<(), TransportError> {
        let rooms = self.known().rooms.clone();
        for (room, watched) in rooms.iter().filter(|(_, w)| w.unchecked) {
            let read = |f: &Found| {
                f.pairing_id == watched.pairing_id && f.room == *room && f.pin == watched.pin
            };
            if self.known().found.iter().any(read) {
                continue;
            }
            // Also if this is dropped halfway.
            self.wait_for(&watched.pairing_id);
            let verdict = check_one(relay, own, room, &watched.pin).await?;
            self.found(room, watched, verdict);
        }
        Ok(())
    }

    /// Puts what a sync answer left out in its place, for every room of a pairing. `since`: the
    /// position the answer was asked from. A room that can't be completed stays `limited`.
    pub(crate) async fn complete<T: Transport>(
        &self,
        relay: &T,
        since: Option<&str>,
        answer: &mut Value,
    ) -> Result<(), TransportError> {
        let rooms = self.known().rooms.clone();
        for (room, watched) in &rooms {
            let Some(timeline) = cut_off(answer, room) else {
                continue;
            };
            self.wait_for(&watched.pairing_id);
            let live = timeline["events"].as_array().cloned().unwrap_or_default();
            let missed = match live.first().map(id).filter(|first| !first.is_empty()) {
                None => Err(Stop::Never("nothing to meet")),
                Some(first) => {
                    let after = live.iter().skip(1).map(id).collect();
                    let mut spent = Spent::default();
                    let walk = walk(relay, room, since, first, &after, &mut spent);
                    match tokio::time::timeout(MOST_TIME, walk).await {
                        Ok(read) => read,
                        Err(_) => Err(Stop::Later(too_slow())),
                    }
                }
            };
            match missed {
                Ok(mut events) => {
                    events.extend(live);
                    timeline["events"] = Value::Array(events);
                    timeline["limited"] = Value::Bool(false);
                }
                Err(Stop::Later(e)) => return Err(e),
                Err(Stop::Never(why)) => self.found(room, watched, Verdict::NotWhole(why)),
            }
        }
        Ok(())
    }
}

/// The timeline of a room in a sync answer, if the relay left something out of it.
pub(crate) fn cut_off<'a>(answer: &'a mut Value, room: &str) -> Option<&'a mut Value> {
    let rooms = answer.get_mut("rooms")?.get_mut("join")?;
    let timeline = rooms.get_mut(room)?.get_mut("timeline")?;
    (timeline.get("limited") == Some(&Value::Bool(true))).then_some(timeline)
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
