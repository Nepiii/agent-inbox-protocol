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
use crate::share::connect::{Device, Envelope, Kind};
use crate::share::record::{Contact, End, How, Lost, Share, Shares};
use crate::share::setup::Step;

/// The creation content's member with the operation's ID.
const OPERATION: &str = "aip1.operation";
/// The first pause before something is tried again; each next one is twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(3600);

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

    /// Takes every room that is being made as far as it goes now. `news`: whether this batch
    /// from the relay says something about a room; that room is looked at without a pause,
    /// and a relay that fails then fails the batch, so that nothing said in the room between
    /// the join and the pairing is lost.
    pub(super) async fn connect_rooms(
        &mut self,
        news: impl Fn(&str) -> bool,
    ) -> Result<(), AgentError> {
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
            let on = move |work: &'static str| clock.after(work) < until;
            if !on("a step") {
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
                    // The mark stays, and forbids a second try; the first was never made.
                    if !on("the in-flight mark") {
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
        let went = shares.step(id, operation, to, OffsetDateTime::now_utc());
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
    /// and nothing sent, if it is `until` by the time it could be.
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
        let missing = self
            .machine
            .get_missing_sessions([user.as_ref()].into_iter());
        if let Some((txn, request)) = missing.await.map_err(crypto_err)? {
            if self.clock.after("the missing sessions") >= until {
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
        if self.clock.after("the claim") >= until {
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
        if self.clock.after("the sealing") >= until {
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
    /// that asked.
    pub(super) async fn refuse_link(
        &self,
        refusal: &Envelope,
        until: OffsetDateTime,
    ) -> Result<(), AgentError> {
        let pin = pin_of(&refusal.by().who);
        let sent = self.send_sealed(&pin, false, Kind::Refuse, refusal, until);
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
        self.end_person(&contact)?;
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
            };
            self.add_linked(&contact, linked, room)?;
            self.link_news.push(LinkNews::Connected {
                project: share.project().to_owned(),
                name: contact.name,
                known,
            });
        }
        // Whichever way the project goes: a person whose account, device or keys are others
        // now is one no more.
        let halted = |p: &&Pairing| {
            p.linked.as_ref().is_some_and(|l| !l.ended)
                && matches!(p.state, PairingState::Suspended(_))
        };
        let halted: Vec<String> = {
            let all = self.state.pairings.values().filter(halted);
            all.map(|p| p.id.clone()).collect()
        };
        for id in halted {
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
        self.end_person(&contact)?;
        self.link_news.push(LinkNews::Ended {
            name: contact.name,
            projects,
            why: End::Revoked,
            revisions: Vec::new(),
        });
        Ok(())
    }

    /// Marks every pairing with this person: the contact itself is over.
    fn end_person(&mut self, contact: &Contact) -> Result<(), AgentError> {
        let pin = pin_of(&contact.who);
        for pairing in self.state.pairings.values_mut() {
            if let Some(link) = &mut pairing.linked {
                link.ended |= link.relay == contact.relay && pairing.pin == pin;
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
            },
        );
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
