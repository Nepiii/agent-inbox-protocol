//! What became of each question that came through one share (Decision 017, "Waiting questions
//! are kept"). Only what was decrypted and checked to be from the contact, through this share's
//! room, gets here. One value: a question, its place among the counts and what repairs its
//! replay mark are saved together or not at all.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::answer::{Answer, Says};
use super::connect::Question;
use super::decided::{Became, Bound, Decided, Handing, Ready};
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
    Over(Refusal),
    /// The owner said yes to an answer.
    Decided(Box<Decided>),
}

/// Whether the other side was told that a question was not taken. At most once: this is
/// written before the relay is asked, and what becomes of that message is not followed.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Refusal {
    Owed,
    Handed,
    /// Its question or its share ended first: it is never said.
    Never,
}

/// Why a decision was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDecided {
    /// That question does not wait any more: it ended, or was decided.
    Gone,
    /// The answer has not the form of one, or is too large.
    Form,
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

    /// Its time or its share is over: no text of it stays. Whether anything changed.
    fn end(&mut self, ended: &mut u32) -> bool {
        match &mut self.fate {
            Fate::Waiting(_) => {
                self.fate = Fate::Ended;
                *ended = ended.saturating_add(1);
                true
            }
            Fate::Decided(d) => d.end(),
            Fate::Over(refusal @ Refusal::Owed) => {
                *refusal = Refusal::Never;
                true
            }
            Fate::Ended | Fate::Over(_) => false,
        }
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
            (Fate::Over(Refusal::Owed), Took::Over)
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

    /// Whether any question is known here, by its ID at least.
    pub fn knows_any(&self) -> bool {
        !self.known.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        *self == Waiting::default()
    }

    /// What waits for the owner, the oldest arrival first.
    pub fn questions(&self) -> impl Iterator<Item = Question> + '_ {
        self.known.iter().filter_map(|k| match &k.fate {
            Fate::Waiting(object) => Question::read(object).ok(),
            Fate::Ended | Fate::Over(_) | Fate::Decided(_) => None,
        })
    }

    /// What counts against [`AT_ONCE`]: what waits for the owner, and what may still leave or is
    /// leaving. What may have left is never sent again, so it takes no place.
    pub fn unresolved(&self) -> usize {
        let open = |k: &&Known| match &k.fate {
            Fate::Waiting(_) => true,
            Fate::Decided(d) => {
                matches!(d.became(), Became::Saved | Became::Ready | Became::Handed)
            }
            Fate::Ended | Fate::Over(_) => false,
        };
        self.known.iter().filter(open).count()
    }

    /// The owner's yes to exactly this answer. It is ready to leave from here on, and nothing
    /// more: it is checked again before it does.
    pub fn decide(
        &mut self,
        question: &str,
        says: Says,
        bound: Bound,
        now: OffsetDateTime,
    ) -> Result<String, NotDecided> {
        self.decide_for(question, says, bound, None, now)
    }

    /// The same before there is a room for the two: it waits for the one that `operation`
    /// makes, until `connect_by`, and nothing sends it until [`Waiting::bind`].
    pub fn save(
        &mut self,
        question: &str,
        says: Says,
        bound: Bound,
        operation: &str,
        connect_by: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<String, NotDecided> {
        if connect_by <= now {
            return Err(NotDecided::Gone);
        }
        self.decide_for(question, says, bound, Some((operation, connect_by)), now)
    }

    fn decide_for(
        &mut self,
        question: &str,
        says: Says,
        bound: Bound,
        operation: Option<(&str, OffsetDateTime)>,
        now: OffsetDateTime,
    ) -> Result<String, NotDecided> {
        let waits = |k: &&mut Known| k.id == question && k.until().is_some_and(|u| u > now);
        let known = self.known.iter_mut().find(waits).ok_or(NotDecided::Gone)?;
        let Fate::Waiting(object) = &known.fate else {
            return Err(NotDecided::Gone);
        };
        let answer = Answer::new(question, says).map_err(|_| NotDecided::Form)?;
        let object = object.clone();
        let decided = match operation {
            None => Decided::new(object, &answer, bound, now),
            Some((its, by)) => Decided::saved(object, &answer, bound, its.to_owned(), by, now),
        };
        let decided = decided.ok_or(NotDecided::Form)?;
        known.fate = Fate::Decided(Box::new(decided));
        Ok(answer.id().to_owned())
    }

    /// The two are connected in `room`: in the same commit, what was saved for that is ready.
    pub(super) fn bind(&mut self, operation: &str, room: &str, now: OffsetDateTime) {
        for known in &mut self.known {
            if let Fate::Decided(d) = &mut known.fate {
                d.bind(operation, room, now);
            }
        }
    }

    /// The owner takes back exactly this answer. Only before anything was handed over, and
    /// before the question's end: the same question waits again, with its end, and the answer
    /// and its ID are gone for good.
    pub fn take_back(&mut self, question: &str, answer: &str, now: OffsetDateTime) -> bool {
        for known in &mut self.known {
            let lasts = known.until().is_some_and(|u| u > now);
            let Fate::Decided(d) = &known.fate else {
                continue;
            };
            if known.id == question && d.id() == answer {
                let question = d.taken_back().filter(|_| lasts);
                let Some(question) = question else {
                    return false;
                };
                known.fate = Fate::Waiting(question);
                return true;
            }
        }
        false
    }

    /// Every decision that is still known, with its question while that is kept.
    pub fn decided(&self) -> impl Iterator<Item = (&Decided, Option<Question>)> {
        self.known.iter().filter_map(|k| match &k.fate {
            Fate::Decided(d) => Some((&**d, d.question().and_then(|q| Question::read(q).ok()))),
            _ => None,
        })
    }

    /// The answers of which nobody knows whether they left, though their question is over: they
    /// are looked for no longer once the owner was told.
    pub fn unsettled(&self, now: OffsetDateTime) -> impl Iterator<Item = &Decided> {
        let over = move |k: &&Known| k.until().is_none_or(|u| u <= now);
        self.known
            .iter()
            .filter(over)
            .filter_map(|k| match &k.fate {
                Fate::Decided(d) if d.looked_for().is_some() => Some(&**d),
                _ => None,
            })
    }

    /// What became of exactly this answer to exactly this question.
    pub fn became(&self, question: &str, answer: &str) -> Option<super::decided::Became> {
        self.known.iter().find_map(|k| match &k.fate {
            Fate::Decided(d) if k.id == question && d.id() == answer => Some(d.became()),
            _ => None,
        })
    }

    /// The answers that wait until the two are connected.
    pub fn saved(&self) -> usize {
        let saved = |k: &&Known| matches!(&k.fate, Fate::Decided(d) if d.became() == Became::Saved);
        self.known.iter().filter(saved).count()
    }

    /// Those that ended undecided before their own time: with the share.
    pub fn cut_short(&self, now: OffsetDateTime) -> usize {
        let cut = |k: &&Known| k.fate == Fate::Ended && k.until().is_some_and(|u| u > now);
        self.known.iter().filter(cut).count()
    }

    /// Whether the owner decided about this question already.
    pub fn is_decided(&self, question: &str) -> bool {
        let of = |k: &Known| k.id == question && matches!(k.fate, Fate::Decided(_));
        self.known.iter().any(of)
    }

    /// The owner was told so.
    pub fn give_up(&mut self, answer: &str) -> bool {
        self.answer(answer).is_some_and(|(d, _)| d.give_up())
    }

    /// The end of the question that this answer is for.
    pub fn answer_until(&self, answer: &str) -> Option<OffsetDateTime> {
        let of = |k: &&Known| matches!(&k.fate, Fate::Decided(d) if d.id() == answer);
        self.known.iter().find(of)?.until()
    }

    /// The answers that may leave at `now` if everything else about them holds.
    pub fn ready(&self, now: OffsetDateTime) -> impl Iterator<Item = Ready> + '_ {
        let lasts = move |k: &&Known| k.until().is_some_and(|u| u > now);
        self.known
            .iter()
            .filter(lasts)
            .filter_map(|k| match &k.fate {
                Fate::Decided(d) => d.ready(),
                _ => None,
            })
    }

    fn answer(&mut self, id: &str) -> Option<(&mut Decided, Option<OffsetDateTime>)> {
        self.known.iter_mut().find_map(|k| {
            let until = k.until();
            match &mut k.fate {
                Fate::Decided(d) if d.id() == id => Some((&mut **d, until)),
                _ => None,
            }
        })
    }

    /// Written before the relay is asked. False, and nothing changed, if it may not leave.
    pub fn hand(&mut self, id: &str, handing: Handing, now: OffsetDateTime) -> bool {
        let lasts = |until: Option<OffsetDateTime>| until.is_some_and(|u| u > now);
        self.answer(id)
            .is_some_and(|(d, until)| lasts(until) && d.hand(handing))
    }

    pub fn confirm(&mut self, id: &str) -> bool {
        self.answer(id).is_some_and(|(d, _)| d.confirm())
    }

    pub fn unsure(&mut self, id: &str) -> bool {
        self.answer(id).is_some_and(|(d, _)| d.unsure())
    }

    /// It is not sent: a check failed, or the owner took it back.
    pub fn withdraw(&mut self, id: &str) -> bool {
        self.answer(id).is_some_and(|(d, _)| d.withdraw())
    }

    /// At an opening, before the relay is asked: whatever was handed over has no answer that
    /// could still come.
    pub fn reopened(&mut self) -> bool {
        let mut changed = false;
        for known in &mut self.known {
            if let Fate::Decided(d) = &mut known.fate {
                changed |= d.unsure();
            }
        }
        changed
    }

    /// The questions whose refusal is still to be said at `now`.
    pub fn refusals(&self, now: OffsetDateTime) -> impl Iterator<Item = &str> {
        let owed = move |k: &&Known| {
            matches!(k.fate, Fate::Over(Refusal::Owed)) && k.until().is_some_and(|u| u > now)
        };
        self.known.iter().filter(owed).map(|k| k.id.as_str())
    }

    /// A check of that refusal failed: it is never said.
    pub fn retire(&mut self, question: &str) -> bool {
        let mut any = false;
        for known in self.known.iter_mut().filter(|k| k.id == question) {
            if let Fate::Over(refusal @ Refusal::Owed) = &mut known.fate {
                *refusal = Refusal::Never;
                any = true;
            }
        }
        any
    }

    /// The end of a question that is known here.
    pub fn until(&self, question: &str) -> Option<OffsetDateTime> {
        self.known.iter().find(|k| k.id == question)?.until()
    }

    /// Written before that refusal is handed over: it is not said again.
    pub fn refuse(&mut self, question: &str, now: OffsetDateTime) -> bool {
        let owed = self.refusals(now).any(|id| id == question);
        for known in self.known.iter_mut().filter(|k| owed && k.id == question) {
            known.fate = Fate::Over(Refusal::Handed);
        }
        owed
    }

    /// Those taken in for the day `asked` falls on. What came beyond a limit is not among them.
    fn on_the_day(&self, asked: OffsetDateTime) -> usize {
        let day = |t: OffsetDateTime| t.to_offset(time::UtcOffset::UTC).date();
        let same = |k: &&Known| {
            !matches!(k.fate, Fate::Over(_))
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
            changed |= over && known.end(&mut self.ended);
            if let Fate::Decided(d) = &mut known.fate {
                changed |= d.too_late(now);
            }
        }
        self.known
            .retain(|k| k.until().is_some_and(|until| until + KNOWN_AFTER > now));
        changed || self.known.len() != before
    }

    /// The share is over: no text stays, and nothing waits.
    pub fn end(&mut self) {
        for known in &mut self.known {
            known.end(&mut self.ended);
        }
    }

    /// Closed for new questions, and the owner has not been told.
    pub fn closing(&self) -> bool {
        self.closed == Some(Closed::Untold)
    }

    pub fn told(&mut self) {
        self.closed = self.closed.map(|_| Closed::Told);
    }

    /// When the first text that is kept here ends.
    pub fn next_end(&self) -> Option<OffsetDateTime> {
        let ends = |k: &Known| match &k.fate {
            Fate::Waiting(_) => k.until(),
            Fate::Decided(d) if d.became() == Became::Saved => d.connect_by().min(k.until()),
            Fate::Decided(d) => d.question().and_then(|_| k.until()),
            Fate::Ended | Fate::Over(_) => None,
        };
        self.known.iter().filter_map(ends).min()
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
