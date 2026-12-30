//! Making the room for two people a link connects, on the owner's side (Decision 017): each
//! step is committed in the record of shares before what follows it is done, so a stop at any
//! moment goes on where it was, with one contact and one room.
//!
//! The record of shares is the truth. The pairing is made from it once the room is ready, and
//! again at the next pass if the program stopped between the two writes. Before that there is
//! no pairing, so nothing can be asked or answered in the room.

use std::time::Instant;

use super::*;
use crate::pairing::Linked;
use crate::share::acts::{LinkNews, Row};
use crate::share::attempt::Over;
use crate::share::bell::Arrival;
use crate::share::connect::{Device, Envelope, Kind, Question, QUESTION};
use crate::share::record::{Contact, End, How, Late, Leave, Lost, Share, Shares};
use crate::share::setup::Step;
use crate::share::waiting::{Place, Took};

/// The creation content's member with the operation's ID.
const OPERATION: &str = "aip1.operation";
/// The first pause before something is tried again; each next one is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(3600);

/// How long one pass waits for the relay in all, about rooms that are left, however many there
/// are; and in all about who is still in the rooms of halted connections. The work with the
/// store comes on top.
const LEAVING: Duration = Duration::from_secs(3);
const CHECKING: Duration = Duration::from_secs(2);

/// Something to say to a device about a link.
pub(super) enum Owed {
    /// The answer to a request that came again, for this share.
    Again(String),
    /// The refusal of a request that came too late, if it is still due then.
    Refusal(Box<Late>),
}

/// The most of it that is kept while nothing may leave. It is in memory: what is lost with it
/// is said when the request comes again.
const MOST_OWED: usize = 100;

/// When each unfinished operation is tried again. In memory: a restart tries at once.
#[derive(Default)]
pub(super) struct Pauses(BTreeMap<String, (Instant, Duration)>);

impl Pauses {
    pub(super) fn due(&self, operation: &str, now: Instant) -> bool {
        self.0.get(operation).is_none_or(|(at, _)| *at <= now)
    }

    fn wait(&mut self, operation: &str, now: Instant) {
        self.wait_from(operation, now, FIRST_PAUSE);
    }

    pub(super) fn wait_from(&mut self, operation: &str, now: Instant, first: Duration) {
        let last = self.0.get(operation).map(|(_, pause)| *pause);
        let pause = last.map_or(first, |p| (p * 2).min(LONGEST_PAUSE));
        self.0.insert(operation.to_owned(), (now + pause, pause));
    }

    /// What was never tried comes first, then what has been due the longest.
    fn turn(&self, operation: &str) -> Option<Instant> {
        self.0.get(operation).map(|(at, _)| *at)
    }

    pub(super) fn forget(&mut self, operation: &str) {
        self.0.remove(operation);
    }
}

/// What one look at the room's members said.
pub(super) enum Members {
    Alone,
    Invited,
    Joined,
    /// Somebody who is neither of the two.
    Stranger,
}

/// Who is in the room of a share, right before something is sent into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Together {
    Both,
    /// One of the two left or was removed.
    Left,
    Third,
    /// The relay did not say it clearly: nothing is known.
    Unclear,
}

fn together_in(state: &[Value], own: &str, peer: &str) -> Together {
    let mut said: BTreeMap<&str, &str> = BTreeMap::new();
    for event in state.iter().filter(|e| e["type"] == "m.room.member") {
        let who = event["state_key"].as_str();
        let membership = event["content"]["membership"].as_str();
        let (Some(who), Some(membership)) = (who, membership) else {
            return Together::Unclear;
        };
        if !matches!(membership, "join" | "invite" | "knock" | "leave" | "ban")
            || said.insert(who, membership).is_some()
        {
            return Together::Unclear;
        }
    }
    let here = |m: &str| matches!(m, "join" | "invite" | "knock");
    if said
        .iter()
        .any(|(who, m)| *who != own && *who != peer && here(m))
    {
        return Together::Third;
    }
    let both = [said.get(own), said.get(peer)];
    if both.iter().any(|m| matches!(m, Some(&("leave" | "ban")))) {
        Together::Left
    } else if both == [Some(&"join"); 2] {
        Together::Both
    } else {
        Together::Unclear
    }
}

/// Whether the relay clearly says that this account is in the room and the other's is not any
/// more. Whatever it leaves out, or says twice, is not clear.
pub(super) fn alone(state: &[Value], own: &str, peer: &str) -> bool {
    let is = |who: &str, what: &[&str]| {
        state.iter().any(|e| {
            let membership = e["content"]["membership"].as_str();
            e["type"] == "m.room.member"
                && e["state_key"] == who
                && membership.is_some_and(|m| what.contains(&m))
        })
    };
    together_in(state, own, peer) == Together::Left
        && is(own, &["join"])
        && is(peer, &["leave", "ban"])
}

/// The time, as the making of a connection reads it: each time after some work, which it names,
/// because that work may have taken long.
#[derive(Clone, Default)]
pub(super) struct Clock {
    #[cfg(feature = "test-support")]
    says: Option<Says>,
}

/// What a test has the clock say after this work.
#[cfg(feature = "test-support")]
pub type Says = std::sync::Arc<dyn Fn(&'static str) -> OffsetDateTime + Send + Sync>;

impl Clock {
    pub(super) fn after(&self, _work: &'static str) -> OffsetDateTime {
        #[cfg(feature = "test-support")]
        if let Some(says) = &self.says {
            return says(_work);
        }
        OffsetDateTime::now_utc()
    }
}

impl<T: Transport> Agent<T> {
    #[cfg(feature = "test-support")]
    pub fn set_link_clock(&mut self, says: Option<Says>) {
        self.clock.says = says;
    }

    /// Whether something may leave for a link: as for contacts, not before what happened while
    /// this inbox was closed is known.
    pub(super) fn open_for_links(&self) -> bool {
        self.history.settled()
    }

    #[cfg(feature = "test-support")]
    pub fn hold(&self) -> impl Fn() + Send + Sync + 'static {
        let history = self.history.clone();
        move || history.hold()
    }

    /// Puts these bytes where the record of shares is.
    #[cfg(feature = "test-support")]
    pub async fn set_shares_bytes(&self, bytes: &[u8]) {
        let store = self.machine.store();
        let set = store.set_custom_value(SHARES, bytes.to_vec()).await;
        set.unwrap();
    }

    /// Says it now, or once something may leave.
    pub(super) async fn say(&mut self, owed: Owed) -> Result<(), AgentError> {
        if self.open_for_links() {
            match &owed {
                Owed::Again(share) => self.answer_again(share).await?,
                Owed::Refusal(late) => self.refuse_link(late).await?,
            }
            if self.open_for_links() {
                return Ok(());
            }
        }
        // Held before, or by the time it could have left.
        let same = |o: &Owed| match (o, &owed) {
            (Owed::Again(a), Owed::Again(b)) => a == b,
            (Owed::Refusal(a), Owed::Refusal(b)) => a == b,
            _ => false,
        };
        if self.owed.len() < MOST_OWED && !self.owed.iter().any(same) {
            self.owed.push(owed);
        }
        Ok(())
    }

    /// After a hold: what was put off, once.
    pub(super) async fn links_put_off(&mut self) -> Result<(), AgentError> {
        for owed in std::mem::take(&mut self.owed) {
            self.say(owed).await?;
        }
        self.connect_rooms(|_| false).await?;
        self.follow_requests(|_| false).await
    }

    /// Questions whose time is over are ended, whatever the relay does.
    pub(super) async fn end_questions(&mut self, now: OffsetDateTime) -> Result<(), AgentError> {
        let mut shares = self.shares().await?;
        if shares.end_questions(now) {
            self.set_shares(&shares).await?;
        }
        *lock(&self.next_end) = shares.next_end();
        Ok(())
    }

    /// The same for the questions this inbox asked. The two records have each their own deadline,
    /// and one that can't be read or written now holds up nothing of the other.
    pub(super) async fn end_asked(&mut self, now: OffsetDateTime) -> Result<(), AgentError> {
        let mut attempts = self.attempts().await?;
        if attempts.forget(now) {
            self.set_attempts(&attempts).await?;
        }
        *lock(&self.next_asked) = attempts.next_end();
        Ok(())
    }

    /// Says of each share once in this window that it takes no new questions.
    pub(super) fn closing_news(&mut self, shares: &Shares) {
        for share in shares.closing() {
            let news = LinkNews::Closed(Row::of(share));
            let of = |n: &LinkNews| matches!(n, LinkNews::Closed(row) if row.revision == share.revision());
            if !self.link_news.iter().any(of) {
                self.link_news.push(news);
            }
        }
    }

    /// Takes every room that is being made as far as it goes now. `news`: whether this batch
    /// from the relay says something about a room; that room is looked at without a pause,
    /// and a relay that fails then fails the batch, so that nothing said in the room between
    /// the join and the pairing is lost.
    pub(super) async fn connect_rooms(
        &mut self,
        news: impl Fn(&str) -> bool,
    ) -> Result<(), AgentError> {
        self.leave_rooms().await?;
        let now = OffsetDateTime::now_utc();
        let mut shares = self.shares().await?;
        if shares.give_up(now) {
            self.set_shares(&shares).await?;
            // Said again at the next opening if it is not told now.
            let over = shares.late().filter(|s| s.lost() == Some(Lost::Room));
            self.link_news
                .extend(over.map(|s| LinkNews::Over(Row::of(s))));
        }
        let open: Vec<Share> = shares
            .connecting()
            .filter(|s| s.until() > now)
            .cloned()
            .collect();
        for share in open {
            let Some(setup) = share.setup() else { continue };
            let operation = setup.operation().to_owned();
            let named = setup.step().room().is_some_and(&news);
            if !named && !self.pauses.due(&operation, Instant::now()) {
                continue;
            }
            match self.connect_one(share.id(), &operation).await {
                // Put off, not tried: it goes on as soon as something may leave.
                Ok(_) if !self.open_for_links() => self.pauses.forget(&operation),
                Ok(true) => self.pauses.forget(&operation),
                Ok(false) => self.pauses.wait(&operation, Instant::now()),
                Err(
                    e @ (AgentError::Transport(_)
                    | AgentError::Protocol(_)
                    | AgentError::BindingFailed(
                        BindFailure::IncompleteKeyQuery | BindFailure::RejectedKeyAnswer,
                    )),
                ) => {
                    self.pauses.wait(&operation, Instant::now());
                    if named {
                        return Err(e);
                    }
                }
                // Not the account, device and keys the digits were for.
                Err(AgentError::BindingFailed(_)) => self.end_linked(share.id()).await?,
                Err(e) => return Err(e),
            }
        }
        self.pairings_from_shares().await
    }

    /// Whether any of what came for the bell is still there: digits to type, a connection, a
    /// question that waits, an answer's connection. The records say it, not the relay.
    pub(super) async fn still_there(&self, came: &[Arrival]) -> Result<bool, AgentError> {
        let shares = self.shares().await?;
        let lines = self.lines().await?;
        let attempts = self.attempts().await?;
        // After the reading: what ended meanwhile is over.
        let now = OffsetDateTime::now_utc();
        let live = |s: &&Share| s.ended().is_none() && s.until() > now;
        Ok(came.iter().any(|came| match came {
            Arrival::Used { revision } => {
                let mut live = shares.all().iter().filter(live);
                live.any(|s| s.revision() == revision && s.waits_for_digits(now))
            }
            Arrival::Connected { project, whom } => {
                let mut live = shares.all().iter().filter(live);
                live.any(|s| {
                    s.project() == project
                        && s.whom() == whom
                        && s.setup().is_some_and(|setup| setup.ready())
                })
            }
            Arrival::Joined { project, name } => {
                let mut on = lines.iter().filter(|l| l.connected);
                on.any(|l| l.project == *project && l.name == *name)
            }
            Arrival::Asked(key) => {
                let mut live = shares.all().iter().filter(live);
                live.any(|s| {
                    let mut waiting = s.waiting().questions();
                    s.id() == key.share
                        && waiting.any(|q| q.id() == key.question && q.until() > now)
                })
            }
            Arrival::Answered { id } => attempts.get(id).is_some(),
        }))
    }

    /// Leaves the rooms of shares that ended before their two people were connected, or that were
    /// stopped by their owner: exactly those
    /// written down with the end, as this account, and only while something may leave. What gets
    /// no clear answer stays written down and is tried again later, also after a restart, until
    /// the share's end. One pass waits [`LEAVING`] at most for the relay, for all of them, and
    /// the next one goes on with those that waited longest.
    pub(super) async fn leave_rooms(&mut self) -> Result<(), AgentError> {
        if !self.open_for_links() {
            return Ok(());
        }
        // Its own pause: the connecting may have been put off just before.
        let pause = |leave: &Leave| format!("leave {}", leave.operation);
        // What needs no relay is forgotten first, all of it at once.
        let mut shares = self.shares().await?;
        let mut before = shares.leaves().to_vec();
        before.retain(|leave| self.nothing_to_leave(&shares, leave));
        for leave in &before {
            self.pauses.forget(&pause(leave));
            shares.left(leave);
        }
        if !before.is_empty() {
            self.set_shares(&shares).await?;
        }
        let mut all = shares.leaves().to_vec();
        all.sort_by_key(|leave| self.pauses.turn(&pause(leave)));
        let end = Instant::now() + LEAVING;
        for leave in all {
            let now = Instant::now();
            if now >= end {
                break;
            }
            if !self.pauses.due(&pause(&leave), now) {
                continue;
            }
            let shares = self.shares().await?;
            // All of it is looked at after the store was: nothing is asked for at the very end.
            if !self.open_for_links() {
                return Ok(());
            }
            if self.nothing_to_leave(&shares, &leave) {
                continue;
            }
            // Over here first: its own leaving would look like a connection that broke.
            let open = self.pairing_left(&leave);
            let open = open.filter(|p| p.state != PairingState::Revoked);
            if let Some(id) = open.map(|p| p.id.clone()) {
                self.stop_pairing(&id).await?;
            }
            // The store may have taken what was left of this pass. A call with no time left would
            // still be started once. Its turn stays as it was.
            let now = Instant::now();
            if now >= end {
                break;
            }
            // The work above took time, and a hold may have come meanwhile. Nothing is waited for
            // between this and the asking.
            if self.clock.after("the handoff") >= leave.until {
                continue;
            }
            if !self.open_for_links() {
                return Ok(());
            }
            // Before it is asked: a relay that never answers is not asked at each turn.
            self.pauses.wait(&pause(&leave), now);
            // Cut off, it may have been done: the next try finds that out.
            let left = end.saturating_duration_since(now);
            let gone = tokio::time::timeout(left, self.gone_from(&leave));
            if !matches!(gone.await, Ok(true)) {
                continue;
            }
            self.pauses.forget(&pause(&leave));
            let mut shares = self.shares().await?;
            if shares.left(&leave) {
                self.set_shares(&shares).await?;
            }
        }
        Ok(())
    }

    /// Its time is over, it is another account's, or the room is one that is used.
    fn nothing_to_leave(&self, shares: &Shares, leave: &Leave) -> bool {
        self.clock.after("the leaves") >= leave.until
            || leave.user != self.user_id.as_str()
            || RoomId::parse(&leave.room).is_err()
            || shares.has_room(&leave.room)
            || (self.room_was_used(&leave.room) && self.pairing_left(leave).is_none())
    }

    /// The pairing of the very share whose room is to be left, in that room.
    fn pairing_left(&self, leave: &Leave) -> Option<&Pairing> {
        self.state.pairings.values().find(|p| {
            let link = p.linked.as_ref();
            link.is_some_and(|l| !l.mine && l.share == leave.share)
                && p.room_id.as_deref() == Some(&*leave.room)
        })
    }

    /// Leaves this room. True once this account is not in it, by the relay's clear word.
    async fn gone_from(&self, leave: &Leave) -> bool {
        let path = format!("{CS}/rooms/{}/leave", enc(&leave.room));
        let left = self.transport.call(Method::Post, &path, Some(json!({})));
        match left.await {
            Ok(_) => true,
            // Refused: it may be out already. Only the list of its rooms says so.
            Err(TransportError::Status {
                status: 403 | 404, ..
            }) => {
                if self.clock.after("the leaving") >= leave.until || !self.open_for_links() {
                    return false;
                }
                let path = format!("{CS}/joined_rooms");
                let Ok(joined) = self.transport.call(Method::Get, &path, None).await else {
                    return false;
                };
                let rooms = joined["joined_rooms"].as_array();
                rooms.is_some_and(|all| {
                    all.iter().all(Value::is_string) && all.iter().all(|r| *r != *leave.room)
                })
            }
            Err(_) => false,
        }
    }

    /// Goes on with one room until it is ready (true) or has to wait (false).
    async fn connect_one(&mut self, id: &str, operation: &str) -> Result<bool, AgentError> {
        loop {
            // Read again at every step: what is stopped meanwhile takes no other.
            let shares = self.shares().await?;
            let Some(share) = shares.all().iter().find(|s| s.id() == id) else {
                return Ok(true);
            };
            let (Some(setup), Some(link), Some(by)) =
                (share.setup(), share.any_link(), share.used_by())
            else {
                return Ok(true);
            };
            if setup.operation() != operation {
                return Ok(true);
            }
            // Every answer of the relay may have taken long: a share that is over by then has
            // nothing more signed, sent or made for it.
            let until = share.until();
            let clock = self.clock.clone();
            let in_time = |work: &'static str| clock.after(work) < until;
            if !in_time("a step") {
                return Ok(true);
            }
            // And nothing is while it is not known what happened meanwhile. Reading goes on, so
            // that what is said in a room right after a join has its pairing.
            let history = self.history.clone();
            let on = |work: &'static str| in_time(work) && history.settled();
            let leaves = matches!(
                setup.step(),
                Step::NotSent {} | Step::Created { .. } | Step::Invited { .. }
            );
            if leaves && !history.settled() {
                return Ok(true);
            }
            let pin = pin_of(&by.who);
            let peer = UserId::parse(&by.who.user)
                .map_err(|_| AgentError::InvalidPairingInput("user ID"))?;
            let next = match setup.step().clone() {
                Step::Ready { .. } => return Ok(true),
                Step::NotSent {} => {
                    if !self.bind_while(&pin, true, &on).await? {
                        return Ok(true);
                    }
                    let accept = Envelope::answer(link, by, true);
                    let accept = accept.map_err(|_| AgentError::Protocol("link answer"))?;
                    let sent = self.send_sealed(&pin, true, Kind::Accept, &accept, until);
                    if !sent.await? {
                        return Ok(true);
                    }
                    let since = OffsetDateTime::now_utc();
                    if !self.step(id, operation, Step::InFlight { since }).await? {
                        return Ok(true);
                    }
                    if !on("the in-flight mark") {
                        // Over: the mark stays, and nothing was made. Held: it was not asked for,
                        // which is known only here, so the mark is taken back.
                        if !history.settled() {
                            let mut shares = self.shares().await?;
                            if shares.not_asked(id, operation) {
                                self.set_shares(&shares).await?;
                            }
                        }
                        return Ok(true);
                    }
                    // Whatever comes instead of a room, a refusal too, does not prove that
                    // none was made: from here on it is only looked for.
                    let room = self.make_room(operation).await?;
                    Step::Created { room }
                }
                Step::InFlight { .. } => match self.find_room(operation).await? {
                    Some(room) => Step::Created { room },
                    None => return Ok(false),
                },
                Step::Created { room } => {
                    self.bind(&pin, false).await?;
                    match self.members(&room, &peer).await? {
                        Members::Stranger => return self.end_linked(id).await.map(|()| true),
                        Members::Invited | Members::Joined => {}
                        Members::Alone if !on("the room's members") => return Ok(true),
                        Members::Alone => {
                            let path = format!("{CS}/rooms/{}/invite", enc(&room));
                            let body = json!({ "user_id": peer });
                            self.transport.call(Method::Post, &path, Some(body)).await?;
                        }
                    }
                    Step::Invited { room }
                }
                Step::Invited { room } => {
                    self.bind(&pin, false).await?;
                    let named = Envelope::room(link, by, &room);
                    let named = named.map_err(|_| AgentError::Protocol("link room"))?;
                    let sent = self.send_sealed(&pin, true, Kind::Room, &named, until);
                    if !sent.await? {
                        return Ok(true);
                    }
                    Step::Announced { room }
                }
                Step::Announced { room } => {
                    match self.members(&room, &peer).await? {
                        Members::Stranger => return self.end_linked(id).await.map(|()| true),
                        Members::Alone | Members::Invited => return Ok(false),
                        Members::Joined => {}
                    }
                    self.bind(&pin, false).await?;
                    Step::Ready { room }
                }
            };
            if !self.step(id, operation, next).await? {
                return Ok(true);
            }
        }
    }

    /// Commits one step. False if the share is over by now.
    async fn step(&self, id: &str, operation: &str, to: Step) -> Result<bool, AgentError> {
        let mut shares = self.shares().await?;
        let went = shares.step(id, operation, to, self.clock.after("the record of a step"));
        if went {
            self.set_shares(&shares).await?;
        }
        Ok(went)
    }

    /// Asks the relay for the room, once. It gets no name and no topic (M1), and nobody is
    /// invited yet; encryption is on from the first event.
    async fn make_room(&self, operation: &str) -> Result<String, AgentError> {
        let body = json!({
            "preset": "private_chat",
            "creation_content": { OPERATION: operation },
            "initial_state": [{
                "type": "m.room.encryption",
                "state_key": "",
                "content": { "algorithm": "m.megolm.v1.aes-sha2" }
            }]
        });
        let path = format!("{CS}/createRoom");
        let made = self.transport.call(Method::Post, &path, Some(body)).await?;
        let room = made["room_id"].as_str().unwrap_or_default();
        if RoomId::parse(room).is_err() || self.room_was_used(room) {
            return Err(AgentError::Protocol("createRoom"));
        }
        Ok(room.to_owned())
    }

    /// Looks among the joined rooms for the one with this operation's ID, made by this
    /// account. That none is there proves nothing.
    async fn find_room(&self, operation: &str) -> Result<Option<String>, AgentError> {
        let path = format!("{CS}/joined_rooms");
        let joined = self.transport.call(Method::Get, &path, None).await?;
        let rooms = joined["joined_rooms"].as_array();
        for room in rooms.into_iter().flatten().filter_map(Value::as_str) {
            if RoomId::parse(room).is_err() || self.room_was_used(room) {
                continue;
            }
            let events = self.room_state(room).await?;
            let made = events.iter().any(|e| {
                e["type"] == "m.room.create"
                    && e["sender"] == self.user_id.as_str()
                    && e["content"][OPERATION] == operation
            });
            if made {
                return Ok(Some(room.to_owned()));
            }
        }
        Ok(None)
    }

    pub(super) async fn room_state(&self, room: &str) -> Result<Vec<Value>, AgentError> {
        let path = format!("{CS}/rooms/{}/state", enc(room));
        match self.transport.call(Method::Get, &path, None).await? {
            Value::Array(events) => Ok(events),
            _ => Err(AgentError::Protocol("room state")),
        }
    }

    async fn members(&self, room: &str, peer: &UserId) -> Result<Members, AgentError> {
        Ok(self.members_in(&self.room_state(room).await?, peer))
    }

    /// Whether exactly these two are in a share's room, by what the relay says of it now. Only a
    /// clear answer about both counts, and not what is left out or said twice. With the event
    /// that says that the other one left by itself, if it is that.
    pub(super) async fn together(
        &self,
        room: &str,
        peer: &UserId,
    ) -> Result<(Together, Option<Value>), AgentError> {
        let state = self.room_state(room).await?;
        let (own, peer) = (self.user_id.as_str(), peer.as_str());
        let together = together_in(&state, own, peer);
        let gone = |e: &Value| history::leaves_itself(e, peer);
        let left = alone(&state, own, peer).then(|| state.into_iter().find(gone));
        Ok((together, left.flatten()))
    }

    pub(super) fn members_in(&self, state: &[Value], peer: &UserId) -> Members {
        let mut found = Members::Alone;
        for event in state {
            if event["type"] != "m.room.member" {
                continue;
            }
            let who = event["state_key"].as_str().unwrap_or_default();
            let membership = event["content"]["membership"].as_str();
            match membership {
                Some("join" | "invite" | "knock") if who == self.user_id.as_str() => {}
                Some("join") if who == peer.as_str() => found = Members::Joined,
                Some("invite") if who == peer.as_str() => found = Members::Invited,
                Some("join" | "invite" | "knock") => return Members::Stranger,
                _ => {}
            }
        }
        found
    }

    /// Seals one message for exactly the pinned device and hands it to the relay. `trusted`:
    /// the account's identity was verified here, as it is for whom the digits matched. False,
    /// and nothing sent, if it is `until` by the time it could be, or if nothing may leave then.
    pub(super) async fn send_sealed(
        &self,
        pin: &Pin,
        trusted: bool,
        kind: Kind,
        envelope: &Envelope,
        until: OffsetDateTime,
    ) -> Result<bool, AgentError> {
        let user =
            UserId::parse(&pin.user_id).map_err(|_| AgentError::InvalidPairingInput("user ID"))?;
        let device = if trusted {
            self.check_bound(&user, pin).await?
        } else {
            self.pinned_device(&user, pin, false).await?
        };
        let on = |work: &'static str| self.clock.after(work) < until && self.open_for_links();
        if !self.open_for_links() {
            return Ok(false);
        }
        let missing = self
            .machine
            .get_missing_sessions([user.as_ref()].into_iter());
        if let Some((txn, request)) = missing.await.map_err(crypto_err)? {
            if !on("the missing sessions") {
                return Ok(false);
            }
            let body = json!({ "one_time_keys": request.one_time_keys, "timeout": 10_000 });
            let path = format!("{CS}/keys/claim");
            let v = self.transport.call(Method::Post, &path, Some(body)).await?;
            let response: claim_keys::v3::Response = typed(&v)?;
            self.machine
                .mark_request_as_sent(&txn, &response)
                .await
                .map_err(crypto_err)?;
        }
        let content: Value = serde_json::from_str(&envelope.json())
            .map_err(|_| AgentError::Protocol("link message"))?;
        if !on("the claim") {
            return Ok(false);
        }
        // Which device it is was settled above; the library is not asked to choose one.
        let sealed = device
            .encrypt_event_raw(kind.label(), &content, CollectStrategy::AllDevices)
            .await
            .map_err(crypto_err)?;
        let path = format!(
            "{CS}/sendToDevice/m.room.encrypted/{}",
            enc(ruma::TransactionId::new().as_str())
        );
        let body = json!({ "messages": { user.as_str(): { &pin.device_id: sealed } } });
        // Sealing waits for the store: the time that counts is that of the handing over.
        if !on("the sealing") {
            return Ok(false);
        }
        self.transport.call(Method::Put, &path, Some(body)).await?;
        Ok(true)
    }

    /// The same request came again: the other side has not heard the answer, or not the room.
    /// Both are said again; nothing is made again. What fails is said at its next request.
    pub(super) async fn answer_again(&mut self, id: &str) -> Result<(), AgentError> {
        let shares = self.shares().await?;
        let Some(share) = shares.all().iter().find(|s| s.id() == id) else {
            return Ok(());
        };
        let (Some(setup), Some(link), Some(by)) =
            (share.setup(), share.any_link(), share.used_by())
        else {
            return Ok(());
        };
        let Some(until) = link.until().map(|u| u.min(share.until())) else {
            return Ok(());
        };
        let pin = pin_of(&by.who);
        let mut said = Vec::new();
        // Before the first step the accept was not sent yet, and the pass sends it.
        if !matches!(setup.step(), Step::NotSent {}) {
            said.push((Kind::Accept, Envelope::answer(link, by, true)));
        }
        if let Step::Announced { room } | Step::Ready { room } = setup.step() {
            said.push((Kind::Room, Envelope::room(link, by, room)));
        }
        for (kind, envelope) in said {
            let Ok(envelope) = envelope else { continue };
            let sent = self.send_sealed(&pin, true, kind, &envelope, until).await;
            if !passing(sent.map(drop))? {
                break;
            }
        }
        self.pauses.forget(setup.operation());
        Ok(())
    }

    /// Tells one who came too late that the link is used: the fixed refusal, to the device
    /// that asked. The record says whether that still holds: this may have waited.
    pub(super) async fn refuse_link(&self, late: &Late) -> Result<(), AgentError> {
        let now = self.clock.after("the refusal");
        let Some((refusal, until)) = self.shares().await?.refusal(late, now) else {
            return Ok(());
        };
        let pin = pin_of(&refusal.by().who);
        let sent = self.send_sealed(&pin, false, Kind::Refuse, &refusal, until);
        passing(sent.await.map(drop)).map(drop)
    }

    /// The account, device or keys of a share's person are not the ones that were connected,
    /// or somebody else is in the room: every share with that person ends.
    async fn end_linked(&mut self, id: &str) -> Result<(), AgentError> {
        let shares = self.shares().await?;
        let contact = shares.all().iter().find(|s| s.id() == id).and_then(linked);
        match contact {
            Some(contact) => self.end_changed(contact).await,
            None => Ok(()),
        }
    }

    /// Ends everything with a person whose account, device or keys are not the pinned ones
    /// any more: what is shared with them, and what they share.
    pub(super) async fn end_changed(&mut self, contact: Contact) -> Result<(), AgentError> {
        let mut shares = self.shares().await?;
        let before: Vec<String> = shares.untold().map(|s| s.revision().to_owned()).collect();
        let projects = shares.end_contact(&contact, End::Changed);
        let untold = shares.untold().map(|s| s.revision().to_owned());
        let revisions = untold.filter(|r| !before.contains(r)).collect();
        self.set_shares(&shares).await?;
        self.end_links_with(&contact, Over::Changed).await?;
        self.end_person(&contact, true)?;
        if !projects.is_empty() {
            self.link_news.push(LinkNews::Ended {
                name: contact.name,
                projects,
                why: End::Changed,
                revisions,
            });
        }
        Ok(())
    }

    /// Brings the pairings in line with the record of shares: a share whose room is ready has
    /// one; a linked pairing that was halted ends the shares with that person, and one whose
    /// share is over is revoked.
    async fn pairings_from_shares(&mut self) -> Result<(), AgentError> {
        let shares = self.shares().await?;
        let now = OffsetDateTime::now_utc();
        for (share, room) in ready(&shares, now) {
            let has = |p: &Pairing| {
                let link = p.linked.as_ref();
                link.is_some_and(|l| !l.mine && l.share == share.id())
            };
            if self.state.pairings.values().any(has) {
                continue;
            }
            let Some(contact) = linked(share) else {
                continue;
            };
            let known = self.state.pairings.values().any(|p| {
                p.linked.as_ref().is_some_and(|l| !l.ended) && p.pin.user_id == contact.who.user
            });
            let linked = Linked {
                share: share.id().to_owned(),
                project: share.project().to_owned(),
                relay: contact.relay.clone(),
                mine: false,
                ended: false,
                changed: false,
            };
            self.add_linked(&contact, linked, room)?;
            let waits = crate::share::opened::waits(&shares, OffsetDateTime::now_utc());
            self.link_news.push(LinkNews::Connected {
                project: share.project().to_owned(),
                name: contact.name,
                known,
                waits: waits.into_iter().find(|w| w.key.share == share.id()),
            });
        }
        // Whichever way the project goes: a person whose account, device or keys are others
        // now is one no more.
        let halted = |p: &&Pairing| {
            p.linked.as_ref().is_some_and(|l| !l.ended)
                && matches!(p.state, PairingState::Suspended(_))
        };
        let mut halted: Vec<String> = {
            let all = self.state.pairings.values().filter(halted);
            all.map(|p| p.id.clone()).collect()
        };
        halted.sort_by_key(|id| self.pauses.turn(&format!("left {id}")));
        let end = Instant::now() + CHECKING;
        for id in halted {
            // Somebody left the room of a link that was used here: that says nothing about the
            // owner's account, device or keys, and ends no other connection. Looked at after the
            // rooms' past was read, like the leaving: so once in a turn that reads it, too.
            if self.left_mine(&id) {
                if self.open_for_links() {
                    self.owner_left(&id, end).await?;
                }
                continue;
            }
            if let Some(contact) = self.linked_contact(&id) {
                self.end_changed(contact).await?;
            }
        }
        let shares = self.shares().await?;
        let live = |id: &str| ready(&shares, now).any(|(s, _)| s.id() == id);
        let over: Vec<String> = self
            .state
            .pairings
            .values()
            .filter(|p| p.state != PairingState::Revoked)
            .filter(|p| {
                p.linked
                    .as_ref()
                    .is_some_and(|l| !l.mine && !live(&l.share))
            })
            .map(|p| p.id.clone())
            .collect();
        for id in over {
            self.stop_pairing(&id).await?;
        }
        Ok(())
    }

    /// A connection through a link used here that was halted because one of the two left.
    fn left_mine(&self, pairing_id: &str) -> bool {
        let pairing = self.state.pairings.get(pairing_id);
        pairing.is_some_and(|p| {
            p.linked.as_ref().is_some_and(|l| l.mine)
                && matches!(&p.state, PairingState::Suspended(why) if why == history::LEFT)
        })
    }

    /// Ends the connections that were halted just now.
    pub(super) async fn owners_left(&mut self, gone: &[String]) {
        let end = Instant::now() + CHECKING;
        for id in gone {
            if self.open_for_links() && self.left_mine(id) {
                let _ = self.owner_left(id, end).await;
            }
        }
    }

    /// Ends such a connection, and only it, once the relay clearly says that its owner is not in
    /// the room any more. Until then it stays halted: nothing goes through it, and it is looked
    /// at again after a pause. No look of this pass waits for the relay beyond `end`.
    async fn owner_left(&mut self, pairing_id: &str, end: Instant) -> Result<(), AgentError> {
        let pairing = self.state.pairings.get(pairing_id);
        let Some((link, room)) = pairing.and_then(|p| p.linked.as_ref().zip(p.room_id.as_ref()))
        else {
            return Ok(());
        };
        let peer = pairing.map(|p| p.pin.user_id.clone()).unwrap_or_default();
        let (asked, room) = (link.share.clone(), room.clone());
        let (now, pause) = (Instant::now(), format!("left {pairing_id}"));
        if now >= end || !self.pauses.due(&pause, now) {
            return Ok(());
        }
        self.pauses.wait(&pause, now);
        let state = tokio::time::timeout(end - now, self.room_state(&room)).await;
        if matches!(state, Ok(Ok(state)) if alone(&state, self.user_id.as_str(), &peer)) {
            self.pauses.forget(&pause);
            self.end_request(&asked, Over::Left).await?;
        }
        Ok(())
    }

    /// The contact of a pairing a link made.
    fn linked_contact(&self, pairing_id: &str) -> Option<Contact> {
        let pairing = self.state.pairings.get(pairing_id)?;
        Some(Contact {
            name: pairing.name.clone()?,
            relay: pairing.linked.as_ref()?.relay.clone(),
            who: Device {
                user: pairing.pin.user_id.clone(),
                device: pairing.pin.device_id.clone(),
                key: pairing.pin.device_key.clone(),
                master: pairing.pin.master_key.clone(),
            },
            how: How::Linked,
        })
    }

    /// Before a contact is ended: all it can use ends in the record of shares, which is the
    /// truth. If the program stops here, the pairings follow at the next pass.
    pub(super) async fn end_shares_with(&mut self, pairing_id: &str) -> Result<(), AgentError> {
        let Some(contact) = self.linked_contact(pairing_id) else {
            return Ok(());
        };
        let mut shares = self.shares().await?;
        let before = shares.clone();
        let mut projects = shares.end_contact(&contact, End::Revoked);
        if shares != before {
            self.set_shares(&shares).await?;
        }
        projects.extend(self.end_links_with(&contact, Over::Stopped).await?);
        self.end_person(&contact, false)?;
        self.link_news.push(LinkNews::Ended {
            name: contact.name,
            projects,
            why: End::Revoked,
            revisions: Vec::new(),
        });
        Ok(())
    }

    /// Marks every pairing with this person: the contact itself is over.
    /// `changed`: because of another account, device or key.
    fn end_person(&mut self, contact: &Contact, changed: bool) -> Result<(), AgentError> {
        let pin = pin_of(&contact.who);
        for pairing in self.state.pairings.values_mut() {
            if let Some(link) = &mut pairing.linked {
                let theirs = link.relay == contact.relay && pairing.pin == pin;
                link.ended |= theirs;
                link.changed |= theirs && changed;
            }
        }
        self.save()
    }

    /// Before a contact gets another name: its shares have it first.
    pub(super) async fn rename_shares_with(
        &mut self,
        pairing_id: &str,
        name: &str,
    ) -> Result<(), AgentError> {
        let Some(contact) = self.linked_contact(pairing_id) else {
            return Ok(());
        };
        let mut shares = self.shares().await?;
        shares.rename(&contact, name);
        self.set_shares(&shares).await
    }

    /// The share whose questions come through this pairing's room: one the owner made.
    pub(super) fn questions_for(&self, pairing_id: &str) -> Option<String> {
        let linked = self.state.pairings.get(pairing_id)?.linked.as_ref()?;
        (!linked.mine).then(|| linked.share.clone())
    }

    /// Takes in one event of a share's room. The record of shares is written first, with what
    /// became of the message and what repairs its mark; then the mark. If either fails, the
    /// error stops this sync: nothing later is taken in, and the position stays.
    ///
    /// Within one encryption session a message is taken in only after all with a lower index
    /// that were given before it; one that the relay gives later than a higher one is dropped,
    /// as for every pairing (T4).
    pub(super) async fn keep_question(
        &mut self,
        pairing_id: &str,
        room: &str,
        share: &str,
        event: &Value,
    ) -> Result<(), AgentError> {
        let Some(authentic) = self.authenticate(pairing_id, room, event, None).await? else {
            return Ok(());
        };
        let plain = &authentic.plain;
        let object = serde_json_canonicalizer::to_string(&plain["content"]).ok();
        let question = object
            .filter(|_| plain["type"] == QUESTION)
            .and_then(|object| Question::read(&object).ok());
        let mut shares = self.shares().await?;
        let place = Place {
            session: &authentic.session,
            index: authentic.index,
        };
        let now = OffsetDateTime::now_utc();
        let took = shares.take_question(share, room, question.as_ref(), place, now);
        // The share is over by now: its pairing ends at the next pass.
        if took.is_none() {
            return Ok(());
        }
        self.set_shares(&shares).await?;
        if took == Some(Took::Waiting) {
            let mut waits = crate::share::opened::waits(&shares, now).into_iter();
            let id = question.as_ref().map(Question::id);
            let new = waits.find(|w| w.key.share == share && Some(&*w.key.question) == id);
            self.link_news.extend(new.map(LinkNews::Asked));
        }
        self.closing_news(&shares);
        self.mark_seen(pairing_id, authentic.session, authentic.index)
    }

    /// Each replay mark is at least what the record of shares knows of its session.
    pub(super) fn marks_from_shares(&mut self, shares: &Shares) -> Result<(), AgentError> {
        self.repair_marks(|linked| {
            let of = |s: &&Share| !linked.mine && linked.share == s.id();
            shares.all().iter().find(of).map(|s| s.waiting().marks())
        })
    }

    /// Raises the replay marks of each linked pairing to those its record has.
    pub(super) fn repair_marks<'a>(
        &mut self,
        known: impl Fn(&Linked) -> Option<&'a BTreeMap<String, u32>>,
    ) -> Result<(), AgentError> {
        let mut repaired = false;
        for pairing in self.state.pairings.values_mut() {
            let Some(marks) = pairing.linked.as_ref().and_then(&known) else {
                continue;
            };
            for (session, index) in marks {
                let mark = pairing.replay_marks.get(session);
                if mark.is_none_or(|mark| mark < index) {
                    pairing.replay_marks.insert(session.clone(), *index);
                    repaired = true;
                }
            }
        }
        if repaired {
            self.save()?;
        }
        Ok(())
    }

    /// Unlike a pairing by codes, a person may have several of these: one room for each share.
    pub(super) fn add_linked(
        &mut self,
        who: &Contact,
        linked: Linked,
        room: &str,
    ) -> Result<(), AgentError> {
        self.state.counter += 1;
        let id = format!("pairing-{:04}", self.state.counter);
        self.state.pairings.insert(
            id.clone(),
            Pairing {
                id,
                pin: pin_of(&who.who),
                room_id: Some(room.to_owned()),
                state: PairingState::Active,
                replay_marks: BTreeMap::new(),
                shared_session: None,
                key_share_open: false,
                name: Some(who.name.clone()),
                awaiting_peer: false,
                paired_on: Some(today()),
                linked: Some(linked),
                // Its room is read from its creation before it is used (T2).
                covered: None,
                departed: None,
                unread: Vec::new(),
                given_up: Vec::new(),
            },
        );
        self.soon.store(true, Ordering::Relaxed);
        self.save()
    }
}

/// Whom a used share is with.
fn linked(share: &Share) -> Option<Contact> {
    let who: Device = share.used_by()?.who.clone();
    Some(Contact {
        name: share.whom().to_owned(),
        relay: share.any_link()?.relay().to_owned(),
        who,
        how: How::Linked,
    })
}

/// The shares that go on and whose room is ready, with it.
fn ready(shares: &Shares, now: OffsetDateTime) -> impl Iterator<Item = (&Share, &str)> {
    shares
        .all()
        .iter()
        .filter_map(move |s| match s.setup()?.step() {
            Step::Ready { room } if s.until() > now => Some((s, room.as_str())),
            _ => None,
        })
}
