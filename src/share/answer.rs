//! An answer to one question, as it leaves (Decision 017, "An answer is a quote"): one object
//! with one canonical text (RFC 8785). It is one of four kinds and never two of them. What was
//! shown to the owner in full is what is in it, and nothing else.
//!
//! What is read here has the right form. Whether it came from the right device, through the
//! right room and for an open question is for the caller to say.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::connect::{is_id, random_id, NotAMessage};
use super::link;
use super::snapshot::{valid_path, Snapshot, SpanError};

/// The type of the message.
pub const ANSWER: &str = "aip1/answer";
/// The type of the message that says a question was not taken.
pub const NOT_TAKEN: &str = "aip1/not-taken";
pub const MOST_PASSAGES: usize = 5;
/// The most characters in all passages of one answer.
pub const MOST_CHARS: usize = 8000;
/// The most characters in a line the owner writes.
pub const MOST_LINE: usize = 300;
/// The most bytes of an answer's object. Encrypted, it still fits one event of a relay (65,536).
/// Characters that need long escapes can reach it before [`MOST_CHARS`].
pub const MOST_BYTES: usize = 40_000;

/// Whole lines of one file, byte for byte.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    pub first: u32,
    pub last: u32,
    /// The file's path inside the share.
    pub path: String,
    pub text: String,
}

/// Why no passage could be taken from the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoQuote {
    /// There are no such lines, or they are not text.
    Lines,
    /// The copy is not what it was.
    Changed,
    /// It can't be read now.
    Unread,
}

impl Quote {
    /// These lines, read again from the copy's file, which is checked whole.
    pub fn from(copy: &Snapshot, path: &str, first: u32, last: u32) -> Result<Quote, NoQuote> {
        let mut entries = 0..u32::try_from(copy.len()).unwrap_or(u32::MAX);
        let entry = entries.find(|e| copy.path(*e) == Some(path));
        let span = copy.verified_span(entry.ok_or(NoQuote::Lines)?, first, last);
        let bytes = span.map_err(|e| match e {
            SpanError::OutOfRange => NoQuote::Lines,
            SpanError::Changed => NoQuote::Changed,
            SpanError::Unread => NoQuote::Unread,
        })?;
        Ok(Quote {
            first,
            last,
            path: path.to_owned(),
            text: String::from_utf8(bytes).map_err(|_| NoQuote::Lines)?,
        })
    }

    fn fits(&self) -> bool {
        let lines = self.text.split_inclusive('\n').count();
        valid_path(&self.path)
            && self.first >= 1
            && self.first <= self.last
            && usize::try_from(self.last - self.first).is_ok_and(|more| lines == more + 1)
    }
}

/// What the owner decided to say.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "kebab-case",
    deny_unknown_fields
)]
pub enum Says {
    /// Passages of the files, as they were when the copy was made.
    Quote {
        copied: String,
        passages: Vec<Quote>,
    },
    /// One line the owner wrote. It is not from the files.
    Line { text: String },
    /// The owner looked: nothing in what was shared answers this.
    NothingShared {},
    /// No answer, without a reason.
    NoAnswer {},
}

impl Says {
    fn fits(&self) -> bool {
        match self {
            Says::Quote { copied, passages } => {
                let chars: usize = passages.iter().map(|p| p.text.chars().count()).sum();
                link::read_moment(copied).is_some()
                    && (1..=MOST_PASSAGES).contains(&passages.len())
                    && passages.iter().all(Quote::fits)
                    && chars <= MOST_CHARS
            }
            Says::Line { text } => line_fits(text),
            Says::NothingShared {} | Says::NoAnswer {} => true,
        }
    }
}

/// Whether a text can be the owner's own line: something, not too long, and one line only.
pub fn line_fits(text: &str) -> bool {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    !text.trim().is_empty() && text.chars().count() <= MOST_LINE && !text.chars().any(breaks)
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The answer's own ID: the same decision never has two.
    id: String,
    /// The ID of the question it is for.
    question: String,
    says: Says,
    v: u8,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer(not shown)")
    }
}

impl std::fmt::Debug for Says {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Says(not shown)")
    }
}

impl Answer {
    /// A new answer with an ID of its own. It fails if what it says does not fit.
    pub fn new(question: &str, says: Says) -> Result<Answer, NotAMessage> {
        let answer = Answer {
            id: random_id().map_err(|_| NotAMessage)?,
            question: question.to_owned(),
            says,
            v: 1,
        };
        // What is made here is read back by the rules for one that arrives.
        Answer::read(&answer.object())
    }

    /// The object's one text.
    pub fn object(&self) -> String {
        serde_json_canonicalizer::to_string(self).expect("an answer is plain data")
    }

    pub fn read(object: &str) -> Result<Answer, NotAMessage> {
        if object.len() > MOST_BYTES {
            return Err(NotAMessage);
        }
        let answer: Answer = serde_json::from_str(object).map_err(|_| NotAMessage)?;
        let fits = answer.v == 1
            && is_id(&answer.id)
            && is_id(&answer.question)
            && answer.says.fits()
            && answer.object() == object;
        fits.then_some(answer).ok_or(NotAMessage)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn question(&self) -> &str {
        &self.question
    }

    /// The other person's words and files, to be shown inert.
    pub fn says(&self) -> &Says {
        &self.says
    }
}

/// When the copy was made, as an answer names it.
pub fn copied(at: OffsetDateTime) -> Option<String> {
    link::moment(at)
}

/// A question was not taken: a limit was reached. It says which question, and no reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotTaken {
    question: String,
    v: u8,
}

impl NotTaken {
    pub fn new(question: &str) -> Result<NotTaken, NotAMessage> {
        let question = question.to_owned();
        NotTaken::read(&NotTaken { question, v: 1 }.object())
    }

    pub fn object(&self) -> String {
        serde_json_canonicalizer::to_string(self).expect("plain data")
    }

    pub fn read(object: &str) -> Result<NotTaken, NotAMessage> {
        // Two members with fixed lengths: anything longer is something else.
        if object.len() > 64 {
            return Err(NotAMessage);
        }
        let not: NotTaken = serde_json::from_str(object).map_err(|_| NotAMessage)?;
        let fits = not.v == 1 && is_id(&not.question) && not.object() == object;
        fits.then_some(not).ok_or(NotAMessage)
    }

    pub fn question(&self) -> &str {
        &self.question
    }
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
