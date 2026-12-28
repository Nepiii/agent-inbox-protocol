//! What the owner decided about one question, and what became of the message (Decision 017,
//! "Waiting questions are kept"): two things, recorded apart. A text is here only while it can
//! still be needed.
//!
//! ```text
//! ready ──► handed ──► confirmed
//!   │          └─────► unknown ──► confirmed
//!   └─► withdrawn
//! ```
//!
//! `handed` is written before the relay is asked, and nothing leads back from it: a message
//! that may have left is looked for, and never sent again.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::answer::{Answer, Quote, Says};
use super::connect::Device;
use super::link;

/// Who an answer is for, through which room, and from which copy: what the owner's yes was
/// about, compared again before it leaves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bound {
    pub to: Device,
    pub room: String,
    /// The copy's own ID and its digest.
    pub revision: String,
    pub copy: String,
}

/// The kind of an answer, with the place of what was quoted and none of its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Sort {
    Quote(Vec<Lines>),
    Line,
    NothingShared,
    NoAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lines {
    pub path: String,
    pub first: u32,
    pub last: u32,
}

impl Sort {
    fn of(says: &Says) -> Sort {
        let lines = |q: &Quote| Lines {
            path: q.path.clone(),
            first: q.first,
            last: q.last,
        };
        match says {
            Says::Quote { passages, .. } => Sort::Quote(passages.iter().map(lines).collect()),
            Says::Line { .. } => Sort::Line,
            Says::NothingShared {} => Sort::NothingShared,
            Says::NoAnswer {} => Sort::NoAnswer,
        }
    }
}

/// What finds a message again that may have left: made before it is handed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handing {
    /// The room it was for.
    pub room: String,
    pub transaction: String,
    /// The SHA-256 of the encrypted event's content, as it is sent.
    pub event: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Became {
    Ready,
    Handed,
    Confirmed,
    Unknown,
    Withdrawn,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Delivery {
    Ready {
        /// The question's object and the answer's, as they were shown.
        question: String,
        answer: String,
    },
    Handed {
        /// The question's object, until its end.
        question: Option<String>,
        handing: Handing,
    },
    Unknown {
        question: Option<String>,
        handing: Handing,
    },
    Confirmed {},
    Withdrawn {},
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decided {
    /// The answer's own ID.
    id: String,
    /// When the owner said yes.
    at: String,
    sort: Sort,
    /// The SHA-256 of the answer's object: the exact text of the yes, also when that is gone.
    payload: String,
    bound: Bound,
    delivery: Delivery,
    /// The owner was told the last there is to say: that it was not sent, or that this stays
    /// unknown. It is not looked for any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    given_up: bool,
}

/// An answer that may leave once everything about it is checked again.
pub struct Ready {
    pub answer: Answer,
    pub bound: Bound,
}

fn digest(object: &str) -> String {
    crate::relay::hex(&Sha256::digest(object.as_bytes()))
}

impl Decided {
    pub(super) fn new(
        question: String,
        answer: &Answer,
        bound: Bound,
        now: OffsetDateTime,
    ) -> Option<Decided> {
        Some(Decided {
            id: answer.id().to_owned(),
            at: link::moment(now)?,
            sort: Sort::of(answer.says()),
            payload: digest(&answer.object()),
            bound,
            delivery: Delivery::Ready {
                question,
                answer: answer.object(),
            },
            given_up: false,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn sort(&self) -> &Sort {
        &self.sort
    }

    pub fn payload(&self) -> &str {
        &self.payload
    }

    pub fn bound(&self) -> &Bound {
        &self.bound
    }

    pub fn at(&self) -> Option<OffsetDateTime> {
        link::read_moment(&self.at)
    }

    pub fn became(&self) -> Became {
        match self.delivery {
            Delivery::Ready { .. } => Became::Ready,
            Delivery::Handed { .. } => Became::Handed,
            Delivery::Confirmed {} => Became::Confirmed,
            Delivery::Unknown { .. } => Became::Unknown,
            Delivery::Withdrawn {} => Became::Withdrawn,
        }
    }

    /// The question's object, while it is kept.
    pub(super) fn question(&self) -> Option<&str> {
        match &self.delivery {
            Delivery::Ready { question, .. } => Some(question),
            Delivery::Handed { question, .. } | Delivery::Unknown { question, .. } => {
                question.as_deref()
            }
            Delivery::Confirmed {} | Delivery::Withdrawn {} => None,
        }
    }

    /// Only the very bytes of the yes, for this decision.
    pub(super) fn ready(&self) -> Option<Ready> {
        let Delivery::Ready { answer, .. } = &self.delivery else {
            return None;
        };
        let same = digest(answer) == self.payload;
        let answer = Answer::read(answer).ok().filter(|a| a.id() == self.id);
        Some(Ready {
            answer: answer.filter(|_| same)?,
            bound: self.bound.clone(),
        })
    }

    /// What finds the message, while nobody knows whether it left.
    pub fn looked_for(&self) -> Option<&Handing> {
        match &self.delivery {
            Delivery::Unknown { handing, .. } if !self.given_up => Some(handing),
            _ => None,
        }
    }

    /// Before the relay is asked. The answer's text goes here: it is never sent a second time.
    pub(super) fn hand(&mut self, handing: Handing) -> bool {
        let Delivery::Ready { question, .. } = &self.delivery else {
            return false;
        };
        self.delivery = Delivery::Handed {
            question: Some(question.clone()),
            handing,
        };
        true
    }

    /// The relay said yes to exactly this message, or it was found there.
    pub(super) fn confirm(&mut self) -> bool {
        let may = matches!(self.became(), Became::Handed | Became::Unknown);
        if may {
            self.delivery = Delivery::Confirmed {};
        }
        may
    }

    /// Nobody will say any more what became of it: after a restart, or without a clear answer.
    pub(super) fn unsure(&mut self) -> bool {
        let Delivery::Handed { question, handing } = &self.delivery else {
            return false;
        };
        self.delivery = Delivery::Unknown {
            question: question.clone(),
            handing: handing.clone(),
        };
        true
    }

    /// It was not sent, and the owner does not know.
    pub fn untold(&self) -> bool {
        self.became() == Became::Withdrawn && !self.given_up
    }

    /// The owner was told that it was not sent, or that this stays unknown.
    pub(super) fn give_up(&mut self) -> bool {
        let may = self.looked_for().is_some() || self.untold();
        self.given_up |= may;
        may
    }

    /// It has not left and never will.
    pub(super) fn withdraw(&mut self) -> bool {
        let may = self.became() == Became::Ready;
        if may {
            self.delivery = Delivery::Withdrawn {};
        }
        may
    }

    /// The question's end, or the share's: what has not left never will, what was being handed
    /// over may have left, and no text is kept.
    pub(super) fn end(&mut self) -> bool {
        let unsure = self.unsure();
        let ended = match &mut self.delivery {
            Delivery::Ready { .. } => self.withdraw(),
            Delivery::Handed { question, .. } | Delivery::Unknown { question, .. } => {
                question.take().is_some()
            }
            Delivery::Confirmed {} | Delivery::Withdrawn {} => false,
        };
        unsure || ended
    }
}
