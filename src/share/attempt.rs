//! A request to connect through a link, on the side of the person who was sent it
//! (Decision 017, "Connecting", and the requester's states of layer 1).
//!
//! Everything a request says is saved before it is sent the first time, and never changes:
//! what is sent again is made from this record. Pure; the caller commits each change before
//! anything is sent, joined or shown because of it.

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::asking::{Asking, Stands};
use super::connect::{random_id, Claimant, Device, Digits, Envelope, Kind, Question};
use super::link::Link;
use super::record::{Contact, How};
use crate::relay::Origin;

/// How long the connecting may take once the owner has accepted, whatever the link's end.
pub const FINISH: Duration = Duration::hours(24);

/// How far one request is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum State {
    /// The relay has not taken it yet: its digits are not shown.
    Saved {},
    /// The relay took it. The owner has not answered.
    Sent {},
    /// The owner's inbox accepted it. No room is known yet.
    Accepted {},
    /// The owner's inbox named the room. Nobody is connected before the owner's device is
    /// seen in it.
    Announced {
        room: String,
    },
    Connected {
        room: String,
    },
    /// Nothing more comes of it.
    Over {
        why: Over,
        told: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Over {
    /// The link was used by another request.
    Refused,
    /// The link's last moment passed without an answer.
    Late,
    /// This inbox's person gave it up.
    Stopped,
    /// The owner's account shows another device or key than the link.
    Changed,
    /// The owner accepted, and the room was not ready within [`FINISH`].
    Unfinished,
    /// The room is not one for these two alone, made by the owner and encrypted.
    Room,
    /// The relay shows that the owner's account left the room for the two.
    Left,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempt {
    /// This inbox's own four values, and the request's ID.
    by: Claimant,
    /// The link, without its invitation. Gone, and its secret with it, once the request is
    /// connected or over.
    link: Option<Link>,
    link_id: String,
    relay: String,
    owner: Device,
    /// The owner's words, to be shown inert.
    project: String,
    from: String,
    /// What it is called here, if not that.
    called: Option<String>,
    digits: Option<String>,
    /// The first question's object, as it was approved.
    question: Option<String>,
    /// There was one: it is known after the question itself is gone.
    asks: bool,
    /// When the connecting ends if it isn't done: set once, by the owner's first proven accept
    /// or room.
    #[serde(with = "time::serde::rfc3339::option")]
    finish: Option<OffsetDateTime>,
    state: State,
    /// What was asked since the two are connected, the first question among them.
    #[serde(default, skip_serializing_if = "Asking::is_empty")]
    asking: Asking,
}

impl std::fmt::Debug for Attempt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Attempt({:?}, the rest not shown)", self.state)
    }
}

/// Why a link is not used. Nothing was saved or sent for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// This inbox's own link.
    Own,
    Late,
    /// For another relay than this inbox's.
    OtherRelay,
    /// It was used here before. `over`: that has ended.
    Here {
        over: bool,
    },
    /// It makes no account and is only for an inbox that is connected to its owner.
    NotThisInbox,
    /// The owner has a project of this name here already, connected or waiting: the name, and
    /// the owner's.
    Taken(String, String),
    /// Its owner is a contact paired by codes.
    Coded(String),
    /// Its owner is a contact by a link, with another device or key.
    Changed(String),
}

/// A request that came to nothing, as the screens name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub project: String,
    pub from: String,
    pub why: Over,
    /// A question had gone along.
    pub asks: bool,
}

/// A request or a connection of this inbox, as the screens show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: String,
    /// What the project is called here.
    pub project: String,
    /// What its owner calls it: they know it by no other name.
    pub theirs: String,
    /// What the owner called themself.
    pub from: String,
    /// The contact, or what it will be called.
    pub name: String,
    pub owner: String,
    /// To send to the owner, until the owner's inbox has answered.
    pub digits: Option<String>,
    pub connected: bool,
    /// The relay showed that the owner's account left, and the end of it is not done yet.
    pub leaving: Option<Leaving>,
    /// The relay has not taken the request yet, as far as is known.
    pub unsent: bool,
    /// No complete reply came when the request was last sent.
    pub unreached: bool,
    /// Its owner is a contact by a link already, through this project or another.
    pub linked: bool,
    /// A question went along.
    pub asks: bool,
    /// When that question ends, while it is kept.
    pub question_until: Option<OffsetDateTime>,
    /// The last moment to connect.
    pub until: Option<OffsetDateTime>,
    /// The questions that wait for its owner, and how many were asked today (UTC).
    pub open: usize,
    pub today: usize,
}

/// How far a connection is whose owner's account left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// What was said before is taken in, and then it ends.
    Ending,
    /// The room's history does not confirm the leaving now: everything waits.
    Missing,
}

/// What this inbox's person does with a link they were sent.
pub enum Act {
    /// Is it for this inbox? Nothing is used. `relay`: the one this session is on.
    Fits { link: Box<Link>, relay: Origin },
    /// The one yes. `called`: what the project is called here.
    Use {
        link: Box<Link>,
        relay: Origin,
        called: String,
        question: Option<Question>,
    },
    /// To be asked about first: ending the connection to a project of this person's.
    Stop { project: String, name: String },
    /// The yes to that: the request's ID.
    Leave(String),
    /// About asking it something.
    Ask(super::asked::Act),
}

/// What that did.
#[derive(Debug)]
pub enum Done {
    Fits {
        link: Box<Link>,
        /// This inbox's own.
        account: String,
        /// The contact its owner is already.
        contact: Option<String>,
        /// What the projects of that contact are called here.
        taken: Vec<String>,
        /// Those of them that a command ends, and nothing else with it: the project and that
        /// command.
        ends: Vec<(String, String)>,
    },
    /// Not for this inbox: nothing was used.
    Unfit(Box<Link>, Unfit),
    /// Saved, and sent if there are digits.
    Used(Line),
    /// Whether to end it is to be asked.
    Leaving(Line),
    Left(Line),
    /// It was saved, and came to nothing at once: the news says why.
    Over,
    /// Nothing of that name.
    None,
    /// About asking it something.
    Ask(super::asked::Done),
}

/// What an answer did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Not an answer to a request that waits for it: nothing changed.
    Nothing,
    Accepted,
    Refused,
    /// The room to join.
    Room(String),
}

/// Every request of this inbox, the oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attempts {
    v: u8,
    attempts: Vec<Attempt>,
}

impl Default for Attempts {
    fn default() -> Self {
        Self {
            v: 1,
            attempts: Vec::new(),
        }
    }
}

impl Attempt {
    /// How it ended, if it has.
    pub fn over(&self) -> Option<Row> {
        let State::Over { why, .. } = self.state else {
            return None;
        };
        Some(Row {
            id: self.id().to_owned(),
            project: self.project().to_owned(),
            from: self.from.clone(),
            why,
            asks: match self.asking.is_empty() {
                true => self.asks,
                false => self.asking.ended_open(OffsetDateTime::now_utc()),
            },
        })
    }

    /// `name`: the contact's. `linked`: it is one already.
    pub fn line(&self, name: String, linked: bool) -> Line {
        let waits = matches!(self.state, State::Sent {});
        let (open, today) = self.asking().counts(OffsetDateTime::now_utc());
        Line {
            id: self.id().to_owned(),
            project: self.project().to_owned(),
            theirs: self.project.clone(),
            from: self.from.clone(),
            name,
            owner: self.owner.user.clone(),
            digits: self.digits().filter(|_| waits).map(|d| d.text()),
            connected: matches!(self.state, State::Connected { .. }),
            linked,
            asks: self.asks,
            question_until: self.first_until(),
            unsent: matches!(self.state, State::Saved {}),
            // Known only to the session that tried.
            unreached: false,
            leaving: None,
            until: self.until(),
            open,
            today,
        }
    }

    pub fn id(&self) -> &str {
        &self.by.connect
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn relay(&self) -> &str {
        &self.relay
    }

    pub fn owner(&self) -> &Device {
        &self.owner
    }

    /// Whether this link names the very same: relay, account, device and both keys. One account
    /// with anything else is not known to be the same person's inbox.
    pub fn is_by_owner_of(&self, link: &Link) -> bool {
        self.relay == link.relay() && self.owner == owner(link)
    }

    /// What the project is called here.
    pub fn project(&self) -> &str {
        self.called.as_ref().unwrap_or(&self.project)
    }

    /// Whether a question went along.
    pub fn asks(&self) -> bool {
        self.asks
    }

    pub fn from(&self) -> &str {
        &self.from
    }

    /// The last moment to connect, while that matters.
    pub fn until(&self) -> Option<OffsetDateTime> {
        self.link.as_ref()?.until()
    }

    /// To send to the owner in the chat: only once the relay has the request.
    pub fn digits(&self) -> Option<Digits> {
        let sent = !matches!(self.state, State::Saved {});
        Digits::read(self.digits.as_ref().filter(|_| sent)?)
    }

    /// When the first question ends, while it is kept.
    fn first_until(&self) -> Option<OffsetDateTime> {
        let waits = self.question().map(|q| q.until());
        waits.or_else(|| self.asking.first_until())
    }

    /// This inbox's questions to that project, once the two are connected.
    pub fn asking(&self) -> &Asking {
        &self.asking
    }

    /// The first question, while the two are not connected.
    pub fn question(&self) -> Option<Question> {
        Question::read(self.question.as_deref()?).ok()
    }

    /// The last moment to join, sign and connect, once the owner has accepted.
    pub fn finish(&self) -> Option<OffsetDateTime> {
        self.finish
    }

    /// The room, once the owner named it.
    pub fn room(&self) -> Option<&str> {
        match &self.state {
            State::Announced { room } | State::Connected { room } => Some(room),
            _ => None,
        }
    }

    /// The last moment to send the request: the first of the link's end, the end of the question
    /// that went along, and the end of the connecting once it was accepted. None if it can't be
    /// sent as it was made.
    pub fn sends_until(&self) -> Option<OffsetDateTime> {
        let mut last = self.until()?;
        if self.asks {
            last = last.min(self.question()?.until());
        }
        Some(self.finish.map_or(last, |f| last.min(f)))
    }

    /// The request, the same each time, while it is to be sent: until the owner named the
    /// room, and never past the link's last moment, after which nobody answers it. Never without
    /// the question that went along at first: past that question's end it is not sent again.
    pub fn request(&self, now: OffsetDateTime) -> Option<Envelope> {
        let waits = matches!(
            self.state,
            State::Saved {} | State::Sent {} | State::Accepted {}
        );
        let link = self.link.as_ref().filter(|_| waits)?;
        if self.sends_until().is_none_or(|u| u <= now) {
            return None;
        }
        let (digits, question) = (Digits::read(self.digits.as_ref()?)?, self.question());
        Envelope::connect(link, &self.by, &digits, question.as_ref()).ok()
    }

    /// Whether anything is still to come for it.
    pub fn open(&self) -> bool {
        !matches!(self.state, State::Connected { .. } | State::Over { .. })
    }

    fn end(&mut self, why: Over) {
        // The secret, the digits and the question go with it.
        (self.link, self.digits, self.question) = (None, None, None);
        self.asking.end();
        // Who stopped it has read it in the answer.
        let told = why == Over::Stopped;
        self.state = State::Over { why, told };
    }
}

/// Whether this inbox can use a link, before anything is saved or sent: the name of the
/// contact its project goes under, if its owner is one already. `me`: this inbox's account.
pub fn fits(
    link: &Link,
    me: &str,
    relay: &str,
    contacts: &[Contact],
    now: OffsetDateTime,
) -> Result<Option<String>, Unfit> {
    if link.owner() == me {
        return Err(Unfit::Own);
    }
    if link.until().is_none_or(|u| u <= now) {
        return Err(Unfit::Late);
    }
    if link.relay() != relay {
        return Err(Unfit::OtherRelay);
    }
    let owner = owner(link);
    let theirs = || contacts.iter().filter(|c| c.who.user == owner.user);
    if let Some(c) = theirs().find(|c| c.how == How::Coded) {
        return Err(Unfit::Coded(c.name.clone()));
    }
    // One that was ended is no contact to go under, and its pins still say who it was.
    if let Some(c) = theirs().find(|c| c.relay != link.relay() || c.who != owner) {
        return Err(Unfit::Changed(c.name.clone()));
    }
    let known = theirs().find(|c| c.how == How::Linked);
    if known.is_none() && link.invite().is_none() {
        return Err(Unfit::NotThisInbox);
    }
    Ok(known.map(|c| c.name.clone()))
}

pub(crate) fn owner(link: &Link) -> Device {
    Device {
        user: link.owner().to_owned(),
        device: link.device().to_owned(),
        key: link.key().to_owned(),
        master: link.master().to_owned(),
    }
}

impl Attempts {
    /// Reads what [`Attempts::bytes`] wrote; none stored is none made. A record this version
    /// does not understand is an error, never taken for an empty one.
    pub fn read(stored: Option<&[u8]>) -> Result<Attempts, &'static str> {
        let Some(bytes) = stored else {
            return Ok(Attempts::default());
        };
        match serde_json::from_slice::<Attempts>(bytes) {
            Ok(read) if read.v == 1 => Ok(read),
            _ => Err("the record of links you used cannot be read by this version"),
        }
    }

    /// The value to store.
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("the record is plain data")
    }

    pub fn all(&self) -> &[Attempt] {
        &self.attempts
    }

    pub fn get(&self, id: &str) -> Option<&Attempt> {
        self.attempts.iter().find(|a| a.id() == id)
    }

    fn at(&mut self, id: &str) -> Option<&mut Attempt> {
        self.attempts.iter_mut().find(|a| a.id() == id)
    }

    /// Whether this link was used here before.
    pub fn used(&self, link: &Link) -> Option<Unfit> {
        let asked = self.attempts.iter().find(|a| a.link_id == link.id())?;
        Some(Unfit::Here {
            over: matches!(asked.state, State::Over { .. }),
        })
    }

    /// A new request, after the one yes. It draws the digits. The link's invitation is not
    /// kept: it is for making the account, which is done by now or was not needed.
    pub fn begin(
        &mut self,
        link: &Link,
        me: Device,
        relay: &str,
        question: Option<&Question>,
        contacts: &[Contact],
        now: OffsetDateTime,
    ) -> std::io::Result<Result<&Attempt, Unfit>> {
        if let Some(why) = self.used(link) {
            return Ok(Err(why));
        }
        if let Err(why) = fits(link, &me.user, relay, contacts, now) {
            return Ok(Err(why));
        }
        self.attempts.push(Attempt {
            by: Claimant {
                who: me,
                connect: random_id()?,
            },
            link_id: link.id().to_owned(),
            relay: link.relay().to_owned(),
            owner: owner(link),
            project: link.project().to_owned(),
            from: link.from().to_owned(),
            called: None,
            link: Some(link.without_invite()),
            digits: Some(Digits::draw()?.text()),
            question: question.map(Question::object),
            asks: question.is_some(),
            finish: None,
            state: State::Saved {},
            asking: Asking::default(),
        });
        Ok(Ok(self.attempts.last().expect("just added")))
    }

    /// What the project is called here, if the owner's name for it can't be used.
    pub fn call(&mut self, id: &str, name: &str) {
        if let Some(a) = self.at(id) {
            a.called = Some(name.to_owned()).filter(|n| *n != a.project);
        }
    }

    /// The relay took the request.
    pub fn sent(&mut self, id: &str) -> bool {
        let Some(a) = self.at(id).filter(|a| a.state == State::Saved {}) else {
            return false;
        };
        a.state = State::Sent {};
        true
    }

    /// An answer that was decrypted from `sender`: the account, device and keys the relay
    /// shows now and the message was encrypted by. It counts only if it was made with the
    /// link's secret, for this very request, and by the owner's device that the link names.
    pub fn hear(
        &mut self,
        kind: Kind,
        answer: &Envelope,
        sender: &Device,
        now: OffsetDateTime,
    ) -> Heard {
        let by = answer.by();
        let Some(a) = self.at(&by.connect) else {
            return Heard::Nothing;
        };
        let proven = a.link.as_ref().is_some_and(|l| answer.proves(kind, l));
        if !proven || by != a.by || *sender != a.owner {
            return Heard::Nothing;
        }
        match (kind, &a.state) {
            (Kind::Accept, State::Saved {} | State::Sent {}) => {
                a.finish.get_or_insert(now + FINISH);
                a.state = State::Accepted {};
                Heard::Accepted
            }
            (Kind::Refuse, State::Saved {} | State::Sent {}) => {
                a.end(Over::Refused);
                Heard::Refused
            }
            // The first room that is named is the only one.
            (Kind::Room, State::Saved {} | State::Sent {} | State::Accepted {}) => {
                let room = answer.room_id().to_owned();
                a.finish.get_or_insert(now + FINISH);
                a.state = State::Announced { room: room.clone() };
                Heard::Room(room)
            }
            _ => Heard::Nothing,
        }
    }

    /// The room was joined and the owner's device seen in it, in time.
    pub fn connected(&mut self, id: &str, now: OffsetDateTime) -> bool {
        let in_time = |a: &&mut Attempt| a.finish.is_some_and(|f| now < f);
        let Some(a) = self.at(id).filter(in_time) else {
            return false;
        };
        let State::Announced { room } = &a.state else {
            return false;
        };
        a.state = State::Connected { room: room.clone() };
        (a.link, a.digits) = (None, None);
        // The owner's inbox accepted the request, and the question was in it.
        if let Some(first) = a.question() {
            a.asking.first(&first);
        }
        a.question = None;
        true
    }

    /// Ends a request, connected or not.
    pub fn stop(&mut self, id: &str, why: Over) -> bool {
        let over = |a: &&mut Attempt| matches!(a.state, State::Over { .. });
        let Some(a) = self.at(id).filter(|a| !over(a)) else {
            return false;
        };
        a.end(why);
        true
    }

    /// Ends everything with one person. The names of the projects that were connected.
    pub fn end_with(&mut self, relay: &str, who: &Device, why: Over) -> Vec<String> {
        let mut ended = Vec::new();
        for a in &mut self.attempts {
            if a.relay != relay || a.owner != *who || matches!(a.state, State::Over { .. }) {
                continue;
            }
            if !a.open() {
                ended.push(a.project().to_owned());
            }
            a.end(why);
        }
        ended
    }

    /// Deletes each question whose own time is over, whatever became of its request and whatever
    /// the relay does.
    pub fn forget(&mut self, now: OffsetDateTime) -> bool {
        let mut any = false;
        for a in &mut self.attempts {
            let ended = a.question().is_none_or(|q| q.until() <= now);
            any |= ended && a.question.take().is_some();
            any |= a.asking.tidy(now);
        }
        any
    }

    /// When [`Attempts::forget`] has a text to delete next.
    pub fn next_end(&self) -> Option<OffsetDateTime> {
        let of = |a: &Attempt| {
            let first = a.question().map(|q| q.until());
            first.into_iter().chain(a.asking.next_end()).min()
        };
        self.attempts.iter().filter_map(of).min()
    }

    /// The person was shown how one of their questions ended up, also after the connection.
    pub fn shown(&mut self, id: &str, question: &str, what: Stands) -> bool {
        self.at(id).is_some_and(|a| a.asking.shown(question, what))
    }

    /// What may have been sent was found at the relay, also after the connection.
    pub fn found(&mut self, id: &str, question: &str) -> bool {
        self.at(id).is_some_and(|a| a.asking.confirm(question))
    }

    /// Ends what waited for an answer past its link's last moment, and what was accepted and
    /// not done in its own time. Only after everything the
    /// relay kept was taken in: an answer from before that moment counts.
    pub fn expire(&mut self, now: OffsetDateTime) -> bool {
        let mut any = false;
        for a in &mut self.attempts {
            let waits = matches!(a.state, State::Saved {} | State::Sent {});
            // Not taken by the relay before its question ended: it can't be sent any more.
            let unsent = a.state == State::Saved {} && a.asks && a.question.is_none();
            if unsent || waits && a.until().is_none_or(|u| u <= now) {
                a.end(Over::Late);
                any = true;
            }
        }
        self.unfinished(now) || any
    }

    /// Ends what was accepted and not done in its own time. At any moment: no answer that still
    /// waits at the relay changes that.
    pub fn unfinished(&mut self, now: OffsetDateTime) -> bool {
        let mut any = false;
        for a in &mut self.attempts {
            let connecting = matches!(a.state, State::Accepted {} | State::Announced { .. });
            if connecting && a.finish.is_none_or(|f| f <= now) {
                a.end(Over::Unfinished);
                any = true;
            }
        }
        any
    }

    /// The questions of one connection, to change them: `None` if it is not connected.
    pub fn asking_of(&mut self, id: &str) -> Option<&mut Asking> {
        let connected = |a: &&mut Attempt| matches!(a.state, State::Connected { .. });
        self.at(id).filter(connected).map(|a| &mut a.asking)
    }

    /// At an opening, before the relay is asked: a question that was being handed over when the
    /// inbox stopped may have left. Whether there was one.
    pub fn reopened(&mut self) -> bool {
        let mut any = false;
        for a in &mut self.attempts {
            any |= a.asking.reopened();
        }
        any
    }

    /// The ends this inbox's person has not been told of.
    pub fn untold(&self) -> impl Iterator<Item = &Attempt> {
        let untold = |a: &&Attempt| matches!(a.state, State::Over { told: false, .. });
        self.attempts.iter().filter(untold)
    }

    pub fn told(&mut self, id: &str) -> bool {
        match self.at(id).map(|a| &mut a.state) {
            Some(State::Over { told, .. }) if !*told => {
                *told = true;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "attempt_tests.rs"]
mod tests;
