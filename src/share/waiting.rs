//! What became of each question that came through one share (Decision 017, "Waiting questions
//! are kept"). Only what was decrypted and checked to be from the contact, through this share's
//! room, gets here. One value: a question, its place among the counts and what repairs its
//! replay mark are saved together or not at all.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::connect::Question;
use super::link;
use crate::inbox::SKEW;

/// How many questions one share takes in for each day, by the day they were asked (UTC).
pub const A_DAY: usize = 20;
/// How many may be unresolved at once.
pub const AT_ONCE: usize = 40;
/// How long a question's ID is known after its end.
const KNOWN_AFTER: Duration = Duration::days(30);
/// The most IDs kept. The first question whose ID has no place closes the share for new ones, for
/// good: it could not be told from a repeat later, when there is room again.
const MOST_KNOWN: usize = 2000;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Fate {
    /// The question's object, as it arrived.
    Waiting(String),
    /// Its end came before the owner's decision.
    Ended,
    /// It came beyond a limit. A repeat is not taken in either, also when there is room again.
    Over,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Known {
    id: String,
    asked: String,
    until: String,
    fate: Fate,
}

impl Known {
    fn until(&self) -> Option<OffsetDateTime> {
        link::read_moment(&self.until)
    }
}

/// Where a message stood in its encryption session: what repairs its replay mark.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub session: &'a str,
    pub index: u32,
}

/// What a message turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Took {
    Waiting,
    /// Known already: nothing is counted or shown again.
    Again,
    Ended,
    Over,
    /// Not a question this share can take. Nothing of it is kept but the count.
    Rejected,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waiting {
    known: Vec<Known>,
    /// Ended before the owner decided, and not told yet.
    ended: u32,
    over: u32,
    rejected: u32,
    /// The highest message index that has its place here, for each session.
    marks: BTreeMap<String, u32>,
    /// A question came whose ID could not be kept: no new one is taken in until the share ends.
    /// What waits is not touched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed: Option<Closed>,
}

/// Whether the owner was told that a share takes nothing new.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Closed {
    Untold,
    Told,
}

impl std::fmt::Debug for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Waiting({} known, not shown)", self.known.len())
    }
}

impl Waiting {
    /// Takes in one message: `None` for one that is certainly no question. A failure to find
    /// out is not that, and must not come here.
    pub fn take(
        &mut self,
        question: Option<&Question>,
        place: Option<Place<'_>>,
        now: OffsetDateTime,
    ) -> Took {
        if let Some(Place { session, index }) = place {
            let mark = self.marks.entry(session.to_owned()).or_insert(index);
            *mark = index.max(*mark);
        }
        // What ended by now takes no place any more.
        self.tidy(now);
        let asked = question.filter(|q| q.asked_at() <= now + SKEW);
        let Some(question) = asked else {
            self.rejected = self.rejected.saturating_add(1);
            return Took::Rejected;
        };
        if self.known.iter().any(|k| k.id == question.id()) {
            return Took::Again;
        }
        if self.known.len() >= MOST_KNOWN {
            self.closed = self.closed.or(Some(Closed::Untold));
        }
        if self.closed.is_some() {
            self.over = self.over.saturating_add(1);
            return Took::Over;
        }
        let (fate, took) = if question.until() <= now {
            self.ended = self.ended.saturating_add(1);
            (Fate::Ended, Took::Ended)
        } else if self.unresolved() >= AT_ONCE || self.on_the_day(question.asked_at()) >= A_DAY {
            self.over = self.over.saturating_add(1);
            (Fate::Over, Took::Over)
        } else {
            (Fate::Waiting(question.object()), Took::Waiting)
        };
        let moment = |t| link::moment(t).expect("read from such a text");
        self.known.push(Known {
            id: question.id().to_owned(),
            asked: moment(question.asked_at()),
            until: moment(question.until()),
            fate,
        });
        took
    }

    pub fn is_empty(&self) -> bool {
        *self == Waiting::default()
    }

    /// What waits for the owner, the oldest arrival first.
    pub fn questions(&self) -> impl Iterator<Item = Question> + '_ {
        self.known.iter().filter_map(|k| match &k.fate {
            Fate::Waiting(object) => Question::read(object).ok(),
            Fate::Ended | Fate::Over => None,
        })
    }

    pub fn unresolved(&self) -> usize {
        let waits = |k: &&Known| matches!(k.fate, Fate::Waiting(_));
        self.known.iter().filter(waits).count()
    }

    /// Those taken in for the day `asked` falls on. What came beyond a limit is not among them.
    fn on_the_day(&self, asked: OffsetDateTime) -> usize {
        let day = |t: OffsetDateTime| t.to_offset(time::UtcOffset::UTC).date();
        let same = |k: &&Known| {
            !matches!(k.fate, Fate::Over)
                && link::read_moment(&k.asked).is_some_and(|a| day(a) == day(asked))
        };
        self.known.iter().filter(same).count()
    }

    /// Deletes the text of what has ended, and forgets IDs whose time is over. Whether anything
    /// changed. The replay marks are repaired from [`Waiting::marks`] before this.
    pub fn tidy(&mut self, now: OffsetDateTime) -> bool {
        let before = self.known.len();
        let mut changed = false;
        for known in &mut self.known {
            let over = known.until().is_none_or(|until| until <= now);
            if over && matches!(known.fate, Fate::Waiting(_)) {
                known.fate = Fate::Ended;
                self.ended = self.ended.saturating_add(1);
                changed = true;
            }
        }
        self.known
            .retain(|k| k.until().is_some_and(|until| until + KNOWN_AFTER > now));
        changed || self.known.len() != before
    }

    /// The share is over: no text stays, and nothing waits.
    pub fn end(&mut self) {
        for known in &mut self.known {
            if matches!(known.fate, Fate::Waiting(_)) {
                known.fate = Fate::Ended;
                self.ended = self.ended.saturating_add(1);
            }
        }
    }

    /// Closed for new questions, and the owner has not been told.
    pub fn closing(&self) -> bool {
        self.closed == Some(Closed::Untold)
    }

    pub fn told(&mut self) {
        self.closed = self.closed.map(|_| Closed::Told);
    }

    /// When the first of what waits ends.
    pub fn next_end(&self) -> Option<OffsetDateTime> {
        let waits = |k: &&Known| matches!(k.fate, Fate::Waiting(_));
        self.known
            .iter()
            .filter(waits)
            .filter_map(Known::until)
            .min()
    }

    /// Ended before a decision, beyond a limit, and no questions at all.
    pub fn counts(&self) -> (u32, u32, u32) {
        (self.ended, self.over, self.rejected)
    }

    /// What each session's replay mark is at least.
    pub fn marks(&self) -> &BTreeMap<String, u32> {
        &self.marks
    }
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
