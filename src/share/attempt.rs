//! A request to connect through a link, on the side of the person who was sent it
//! (Decision 017, "Connecting", and the requester's states of layer 1).
//!
//! Everything a request says is saved before it is sent the first time, and never changes:
//! what is sent again is made from this record. Pure; the caller commits each change before
//! anything is sent, joined or shown because of it.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::connect::{random_id, Claimant, Device, Digits, Envelope, Kind, Question};
use super::link::Link;
use super::record::{Contact, How};
use crate::relay::Origin;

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
    digits: Option<String>,
    /// The first question's object, as it was approved.
    question: Option<String>,
    state: State,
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
    /// It was used here before.
    Here,
    /// It makes no account and is only for an inbox that is connected to its owner.
    NotThisInbox,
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
}

/// A request or a connection of this inbox, as the screens show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: String,
    pub project: String,
    /// What the owner called themself.
    pub from: String,
    /// The contact, or what it will be called.
    pub name: String,
    pub owner: String,
    /// To send to the owner, until the owner's inbox has answered.
    pub digits: Option<String>,
    pub connected: bool,
    /// The last moment to connect.
    pub until: Option<OffsetDateTime>,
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
    },
    /// Not for this inbox: nothing was used.
    Unfit(Box<Link>, Unfit),
    /// Saved, and sent if there are digits.
    Used(Line),
    /// Whether to end it is to be asked.
    Leaving(Line),
    Left(Line),
    /// Nothing of that name.
    None,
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
            project: self.project.clone(),
            from: self.from.clone(),
            why,
        })
    }

    /// `name`: the contact's.
    pub fn line(&self, name: String) -> Line {
        let waits = matches!(self.state, State::Sent {});
        Line {
            id: self.id().to_owned(),
            project: self.project.clone(),
            from: self.from.clone(),
            name,
            owner: self.owner.user.clone(),
            digits: self.digits().filter(|_| waits).map(|d| d.text()),
            connected: matches!(self.state, State::Connected { .. }),
            until: self.until(),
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

    pub fn project(&self) -> &str {
        &self.project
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

    pub fn question(&self) -> Option<Question> {
        Question::read(self.question.as_deref()?).ok()
    }

    /// The room, once the owner named it.
    pub fn room(&self) -> Option<&str> {
        match &self.state {
            State::Announced { room } | State::Connected { room } => Some(room),
            _ => None,
        }
    }

    /// The request, the same each time, while it is to be sent: until the owner named the
    /// room, and never past the link's last moment, after which nobody answers it.
    pub fn request(&self, now: OffsetDateTime) -> Option<Envelope> {
        let waits = matches!(
            self.state,
            State::Saved {} | State::Sent {} | State::Accepted {}
        );
        let link = self.link.as_ref().filter(|_| waits)?;
        if link.until().is_none_or(|u| u <= now) {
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

fn owner(link: &Link) -> Device {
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
        if self.attempts.iter().any(|a| a.link_id == link.id()) {
            return Ok(Err(Unfit::Here));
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
            link: Some(link.without_invite()),
            digits: Some(Digits::draw()?.text()),
            question: question.map(Question::object),
            state: State::Saved {},
        });
        Ok(Ok(self.attempts.last().expect("just added")))
    }

    /// What the project is called here, if the owner's name for it is taken already.
    pub fn call(&mut self, id: &str, name: &str) {
        if let Some(a) = self.at(id) {
            a.project = name.to_owned();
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
    pub fn hear(&mut self, kind: Kind, answer: &Envelope, sender: &Device) -> Heard {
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
                a.state = State::Announced { room: room.clone() };
                Heard::Room(room)
            }
            _ => Heard::Nothing,
        }
    }

    /// The room was joined and the owner's device seen in it.
    pub fn connected(&mut self, id: &str) -> bool {
        let Some(a) = self.at(id) else { return false };
        let State::Announced { room } = &a.state else {
            return false;
        };
        a.state = State::Connected { room: room.clone() };
        (a.link, a.digits) = (None, None);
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
                ended.push(a.project.clone());
            }
            a.end(why);
        }
        ended
    }

    /// Ends what waited for an answer past its link's last moment. Only after everything the
    /// relay kept was taken in: an answer from before that moment counts.
    pub fn expire(&mut self, now: OffsetDateTime) -> bool {
        let mut any = false;
        for a in &mut self.attempts {
            let waits = matches!(a.state, State::Saved {} | State::Sent {});
            if waits && a.until().is_none_or(|u| u <= now) {
                a.end(Over::Late);
                any = true;
            }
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
