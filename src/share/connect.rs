//! The four messages that connect one person through a link, and their proof (Decision 017,
//! layer 1, "First contact", and amendment 1, "Connecting").
//!
//! All four have one form and one MAC: HMAC-SHA256, keyed with the link's secret, over the
//! message's label, a version and fourteen fields, each with its length before it. So nothing
//! in one can be changed, moved to another field, or used as another of the four.
//!
//! The digits and the first question are only in the first message, and are secrets of the
//! two people until they match: nothing here prints them. Reading is strict and says only
//! that it failed; what the inbox does then is silence.

use std::io::{self, Read};

use hmac::{Hmac, KeyInit, Mac};
use ruma::UserId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use super::link::{self, Link};
use crate::pairtext::{decode_base64url, encode_base64url};

/// How long a question waits for its answer.
pub const QUESTION_DAYS: i64 = 7;
/// The most characters in a question.
pub const MAX_TEXT: usize = 2_000;
/// The most bytes in a question's object.
pub const MAX_QUESTION: usize = 8_400;
/// The most bytes in a whole message, as JSON. The question is a text within it, in which
/// its quotation marks and line feeds take one more byte each.
pub const MAX_BYTES: usize = 2 * MAX_QUESTION + 4_096;

/// Which of the four messages it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// From the person who has the link: the request to connect.
    Connect,
    /// From the owner: the link is used by this request.
    Accept,
    /// From the owner: the link was used by another request.
    Refuse,
    /// From the owner: the room made for the two.
    Room,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Connect, Kind::Accept, Kind::Refuse, Kind::Room];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Connect => "aip1/link/connect",
            Kind::Accept => "aip1/link/accept",
            Kind::Refuse => "aip1/link/refuse",
            Kind::Room => "aip1/link/room",
        }
    }
}

/// The type of a later question, encrypted in the room of its share. Its content is the
/// question's object. The first question comes in the connect envelope instead.
pub const QUESTION: &str = "aip1/question";

/// The one answer to a message that is not exactly one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a message of a link")]
pub struct NotAMessage;

/// Four digits, `0000` to `9999`. They catch a mix-up; they prove nobody's identity.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digits([u8; 4]);

impl Digits {
    /// Each of the ten thousand as likely as any other.
    pub fn draw() -> io::Result<Digits> {
        let mut source = std::fs::File::open("/dev/urandom")?;
        loop {
            let mut two = [0u8; 2];
            source.read_exact(&mut two)?;
            let n = u16::from_be_bytes(two);
            // 60,000 is a whole number of times 10,000; what is above would favour some.
            if n < 60_000 {
                let text = format!("{:04}", n % 10_000);
                return Ok(Digits::read(&text).expect("four digits"));
            }
        }
    }

    /// Four digits and nothing else; what a person typed is trimmed by who asks.
    pub fn read(text: &str) -> Option<Digits> {
        let four: [u8; 4] = text.as_bytes().try_into().ok()?;
        four.iter().all(u8::is_ascii_digit).then_some(Digits(four))
    }

    /// To show to the person who sends them on.
    pub fn text(&self) -> String {
        self.0.iter().map(|b| char::from(*b)).collect()
    }

    /// Takes the same time for every entry.
    pub fn same(&self, other: &Digits) -> bool {
        let pairs = self.0.iter().zip(&other.0);
        std::hint::black_box(pairs.fold(0, |d, (a, b)| d | std::hint::black_box(a ^ b))) == 0
    }
}

impl std::fmt::Debug for Digits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Digits(not shown)")
    }
}

impl TryFrom<String> for Digits {
    type Error = NotAMessage;
    fn try_from(text: String) -> Result<Self, NotAMessage> {
        Digits::read(&text).ok_or(NotAMessage)
    }
}

impl From<Digits> for String {
    fn from(digits: Digits) -> String {
        digits.text()
    }
}

/// A question: one object with one canonical text (RFC 8785).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    asked_at: String,
    id: String,
    text: String,
    until: String,
    v: u8,
}

impl std::fmt::Debug for Question {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Question(not shown)")
    }
}

impl Question {
    /// A new question with an ID of its own.
    pub fn ask(text: &str, now: OffsetDateTime) -> io::Result<Question> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        let until = now + Duration::days(QUESTION_DAYS);
        let question = Question {
            asked_at: link::moment(now).ok_or_else(invalid)?,
            id: random_id()?,
            text: text.to_owned(),
            until: link::moment(until).ok_or_else(invalid)?,
            v: 1,
        };
        // What is made here is read back by the rules for one that arrives.
        Question::read(&question.object()).map_err(|_| invalid())
    }

    /// The object's one text.
    pub fn object(&self) -> String {
        serde_json_canonicalizer::to_string(self).expect("a question is plain data")
    }

    pub fn read(object: &str) -> Result<Question, NotAMessage> {
        if object.len() > MAX_QUESTION {
            return Err(NotAMessage);
        }
        let question: Question = serde_json::from_str(object).map_err(|_| NotAMessage)?;
        let whole = |t: &str| link::read_moment(t).ok_or(NotAMessage);
        let lasts = whole(&question.until)? - whole(&question.asked_at)?;
        let fits = question.v == 1
            && is_id(&question.id)
            && lasts == Duration::days(QUESTION_DAYS)
            && text_fits(&question.text)
            && question.object() == object;
        fits.then_some(question).ok_or(NotAMessage)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The other person's words, to be shown inert.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn asked_at(&self) -> OffsetDateTime {
        link::read_moment(&self.asked_at).expect("checked when it was read")
    }

    pub fn until(&self) -> OffsetDateTime {
        link::read_moment(&self.until).expect("checked when it was read")
    }
}

/// Whether a text can be a question: something, not too long, no control character but the
/// line feed.
pub fn text_fits(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_TEXT
        && !text.chars().any(|c| c.is_control() && c != '\n')
}

/// One device of one account, as pinned: its whole key, and the account's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub user: String,
    pub device: String,
    pub key: String,
    /// The account's master key.
    pub master: String,
}

/// Who claims a link, and with which attempt: what a claimed link belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claimant {
    pub who: Device,
    /// The attempt's own ID: 32 lower-case hex digits.
    pub connect: String,
}

/// One of the four messages.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    v: u8,
    relay: String,
    owner: String,
    owner_device: String,
    owner_key: String,
    owner_master: String,
    link: String,
    user: String,
    device: String,
    key: String,
    master: String,
    connect: String,
    /// Empty but in [`Kind::Room`].
    room: String,
    /// Empty but in [`Kind::Connect`].
    digits: String,
    /// The question's object as a text, so that its bytes arrive as they were approved.
    /// Empty when there is none, and in every message but [`Kind::Connect`].
    question: String,
    mac: String,
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Envelope(not shown)")
    }
}

/// A new attempt's ID, or a question's: 128 random bits.
pub fn random_id() -> io::Result<String> {
    let mut random = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(crate::relay::hex(&random))
}

pub(super) fn is_id(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A text's length in four bytes, the highest first, then its bytes.
fn put(to: &mut Vec<u8>, text: &str) {
    let length = u32::try_from(text.len()).expect("a short text");
    to.extend(length.to_be_bytes());
    to.extend(text.as_bytes());
}

impl Envelope {
    /// The request to connect.
    pub fn connect(
        link: &Link,
        by: &Claimant,
        digits: &Digits,
        question: Option<&Question>,
    ) -> Result<Envelope, NotAMessage> {
        let question = question.map(Question::object).unwrap_or_default();
        Envelope::sealed(Kind::Connect, link, by, "", digits.text(), question)
    }

    /// The owner's word that the link is used by this request, or by another one.
    pub fn answer(link: &Link, by: &Claimant, accepted: bool) -> Result<Envelope, NotAMessage> {
        let kind = if accepted { Kind::Accept } else { Kind::Refuse };
        Envelope::sealed(kind, link, by, "", String::new(), String::new())
    }

    /// The owner's word which room is the two people's.
    pub fn room(link: &Link, by: &Claimant, room: &str) -> Result<Envelope, NotAMessage> {
        Envelope::sealed(Kind::Room, link, by, room, String::new(), String::new())
    }

    fn sealed(
        kind: Kind,
        link: &Link,
        by: &Claimant,
        room: &str,
        digits: String,
        question: String,
    ) -> Result<Envelope, NotAMessage> {
        let mut made = Envelope {
            v: 1,
            relay: link.relay().to_owned(),
            owner: link.owner().to_owned(),
            owner_device: link.device().to_owned(),
            owner_key: link.key().to_owned(),
            owner_master: link.master().to_owned(),
            link: link.id().to_owned(),
            user: by.who.user.clone(),
            device: by.who.device.clone(),
            key: by.who.key.clone(),
            master: by.who.master.clone(),
            connect: by.connect.clone(),
            room: room.to_owned(),
            digits,
            question,
            mac: String::new(),
        };
        let mac = made.mac(kind, link).ok_or(NotAMessage)?;
        made.mac = encode_base64url(&mac.finalize().into_bytes());
        // What is made here is read back by the rules for one that arrives.
        Envelope::read(kind, &made.json())
            .filter(|e| e.proves(kind, link))
            .ok_or(NotAMessage)
    }

    /// The message's content, to be encrypted to the one device it is for.
    pub fn json(&self) -> String {
        serde_json_canonicalizer::to_string(self).expect("a message is plain data")
    }

    /// Reads the content of a message that arrived as `kind`. Its form only: nothing in it is
    /// true before [`Envelope::proves`] says so.
    pub fn read(kind: Kind, json: &str) -> Option<Envelope> {
        if json.len() > MAX_BYTES {
            return None;
        }
        let e: Envelope = serde_json::from_str(json).ok()?;
        let account = |u: &str| UserId::parse(u).is_ok();
        let first = kind == Kind::Connect;
        let fits = e.v == 1
            && account(&e.owner)
            && account(&e.user)
            && link::invitation_fits(&e.owner_device)
            && link::invitation_fits(&e.device)
            && link::key(&e.owner_key)
            && link::key(&e.owner_master)
            && link::key(&e.key)
            && link::key(&e.master)
            && is_id(&e.link)
            && is_id(&e.connect)
            && (if kind == Kind::Room {
                ruma::RoomId::parse(&e.room).is_ok()
            } else {
                e.room.is_empty()
            })
            && (if first {
                Digits::read(&e.digits).is_some()
                    && (e.question.is_empty() || Question::read(&e.question).is_ok())
            } else {
                e.digits.is_empty() && e.question.is_empty()
            });
        fits.then_some(e)
    }

    /// Whether whoever made this message had the link: the relay, the owner's device and the
    /// link are this one's, and the MAC is right. It says nothing about who sent it; the
    /// caller compares [`Envelope::by`] with the device the message was encrypted by.
    pub fn proves(&self, kind: Kind, link: &Link) -> bool {
        let names = self.relay == link.relay()
            && self.owner == link.owner()
            && self.owner_device == link.device()
            && self.owner_key == link.key()
            && self.owner_master == link.master()
            && self.link == link.id();
        let Some(mac) = decode_base64url(self.mac.as_bytes()) else {
            return false;
        };
        // `verify_slice` takes the same time wherever the first difference is.
        names
            && self
                .mac(kind, link)
                .is_some_and(|m| m.verify_slice(&mac).is_ok())
    }

    fn mac(&self, kind: Kind, link: &Link) -> Option<Hmac<Sha256>> {
        let secret = decode_base64url(link.secret().as_bytes())?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&secret).ok()?;
        mac.update(&self.input(kind));
        Some(mac)
    }

    /// What the MAC covers: the label, the version, the fourteen fields.
    fn input(&self, kind: Kind) -> Vec<u8> {
        let question = if self.question.is_empty() {
            String::new()
        } else {
            crate::relay::hex(&Sha256::digest(self.question.as_bytes()))
        };
        let mut input = Vec::new();
        put(&mut input, kind.label());
        input.push(1);
        for field in [
            &self.relay,
            &self.owner,
            &self.owner_device,
            &self.owner_key,
            &self.owner_master,
            &self.link,
            &self.user,
            &self.device,
            &self.key,
            &self.master,
            &self.connect,
            &self.room,
            &self.digits,
            &question,
        ] {
            put(&mut input, field);
        }
        input
    }

    /// Which link it is about, to find the one to check it with.
    pub fn link_id(&self) -> &str {
        &self.link
    }

    /// Who it says made the request.
    pub fn by(&self) -> Claimant {
        Claimant {
            who: Device {
                user: self.user.clone(),
                device: self.device.clone(),
                key: self.key.clone(),
                master: self.master.clone(),
            },
            connect: self.connect.clone(),
        }
    }

    pub fn room_id(&self) -> &str {
        &self.room
    }

    /// The digits, in a request to connect.
    pub fn digits(&self) -> Option<Digits> {
        Digits::read(&self.digits)
    }

    /// The first question, if one was asked.
    pub fn question(&self) -> Option<Question> {
        Question::read(&self.question).ok()
    }
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
