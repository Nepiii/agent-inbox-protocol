//! This inbox's own questions to one project that is shared with it, and what came back
//! (Decision 017, "A question"). The other side's record is [`super::waiting`].
//!
//! Each question is saved before it is sent, is handed over at most once, and is answered at
//! most once. An answer is taken only for a question that is open here; that it came from the
//! owner's device and through their room was checked before.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::answer::{Answer, NotTaken};
use super::connect::Question;
use super::decided::Handing;
use super::link;
use super::waiting::{Place, AT_ONCE, A_DAY};

/// How long a question is known after its end, without its text; an answer that waits to be
/// shown is kept as long.
const KNOWN_AFTER: Duration = Duration::days(30);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
enum Fate {
    /// Approved, and not handed over.
    Ready { question: String },
    /// Written before the relay is asked.
    Handed { question: String, handing: Handing },
    /// The relay has it.
    Sent { question: String },
    /// It may have been sent. It is looked for and never sent again.
    Unknown { question: String, handing: Handing },
    /// The answer waits to be shown. Without its question, it came after that one's end.
    Answered {
        question: Option<String>,
        answer: String,
    },
    /// The other inbox did not take it. The person has not been told.
    NotTaken { question: String },
    /// Not sent, and it never will be. The person has not been told.
    Withdrawn { question: String },
    /// No text is kept. What is known of it is, and does not become less by the end.
    Over {
        how: How,
        /// What finds it, while it may have been sent.
        handing: Option<Handing>,
        told: bool,
    },
}

/// How a question without a text here ended up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum How {
    /// Its end came before it left.
    NotSent,
    Withdrawn,
    /// The relay has it, and no answer is known.
    Sent,
    /// It may have been sent, and no answer is known.
    Unknown,
    NotTaken,
    /// The answer was shown.
    Answered,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    id: String,
    asked: String,
    until: String,
    fate: Fate,
}

/// How a question stands, as the screens tell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    Ready,
    Handed,
    Sent,
    Unknown,
    Answered,
    /// Its answer came here after its end. That says nothing about when it was sent.
    Late,
    NotTaken,
    Withdrawn,
    /// No text of it is here.
    Over(How),
}

/// Why this inbox does not send a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotAsked {
    /// [`A_DAY`] were asked on its day (UTC).
    Day,
    /// [`AT_ONCE`] are open.
    Open,
    /// Its end has passed.
    Ended,
    /// It is known here already.
    Known,
    /// The relay shows that the owner's account left the connection.
    Left,
}

/// What an arrived message did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    Answered,
    NotTaken,
    /// Not for an open question of this inbox: nothing of it is kept.
    Nothing,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asking {
    asked: Vec<Asked>,
    /// The ID of the one that went along with the request to connect.
    first: Option<String>,
    /// The highest message index that has its place here, for each session.
    marks: BTreeMap<String, u32>,
}

impl std::fmt::Debug for Asking {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Asking({} known, not shown)", self.asked.len())
    }
}

impl Asked {
    fn until(&self) -> Option<OffsetDateTime> {
        link::read_moment(&self.until)
    }

    fn question(&self) -> Option<&str> {
        match &self.fate {
            Fate::Ready { question }
            | Fate::Handed { question, .. }
            | Fate::Sent { question }
            | Fate::Unknown { question, .. }
            | Fate::NotTaken { question }
            | Fate::Withdrawn { question } => Some(question),
            Fate::Answered { question, .. } => question.as_deref(),
            Fate::Over { .. } => None,
        }
    }

    fn stands(&self) -> Stands {
        match self.fate {
            Fate::Ready { .. } => Stands::Ready,
            Fate::Handed { .. } => Stands::Handed,
            Fate::Sent { .. } => Stands::Sent,
            Fate::Unknown { .. } => Stands::Unknown,
            Fate::Answered { question: None, .. } => Stands::Late,
            Fate::Answered { .. } => Stands::Answered,
            Fate::NotTaken { .. } => Stands::NotTaken,
            Fate::Withdrawn { .. } => Stands::Withdrawn,
            Fate::Over { how, .. } => Stands::Over(how),
        }
    }

    /// The fate it has once its texts go.
    fn without_text(&self, told: bool) -> Fate {
        let (how, handing) = match &self.fate {
            Fate::Ready { .. } => (How::NotSent, None),
            Fate::Withdrawn { .. } => (How::Withdrawn, None),
            Fate::Sent { .. } => (How::Sent, None),
            Fate::Handed { handing, .. } | Fate::Unknown { handing, .. } => {
                (How::Unknown, Some(handing.clone()))
            }
            Fate::NotTaken { .. } => (How::NotTaken, None),
            Fate::Answered { .. } => (How::Answered, None),
            Fate::Over { how, handing, .. } => (*how, handing.clone()),
        };
        Fate::Over { how, handing, told }
    }

    /// Its time or the connection is over: its text goes, with an answer or without. Whether
    /// anything changed: an answer that is here stays whole until it was shown.
    fn end(&mut self) -> bool {
        let ends = !matches!(self.fate, Fate::Answered { .. } | Fate::Over { .. });
        if ends {
            self.fate = self.without_text(false);
        }
        ends
    }

    /// When a text of it has to go, if nothing else happens.
    fn text_ends(&self) -> Option<OffsetDateTime> {
        match self.fate {
            Fate::Over { .. } => None,
            Fate::Answered { .. } => self.until().map(|u| u + KNOWN_AFTER),
            _ => self.until(),
        }
    }

    /// Whether an answer may still come before its end. One that may have been sent is among
    /// them: only the other inbox knows.
    fn open(&self) -> bool {
        matches!(
            self.fate,
            Fate::Handed { .. } | Fate::Sent { .. } | Fate::Unknown { .. }
        )
    }

    /// Whether an answer may still be taken: also after its end, if it was handed over.
    fn takes(&self) -> bool {
        self.open() || matches!(self.stands(), Stands::Over(How::Sent | How::Unknown))
    }
}

fn day(t: OffsetDateTime) -> time::Date {
    t.to_offset(time::UtcOffset::UTC).date()
}

impl Asking {
    /// Whether a question asked at `asked` may be sent at `now`. Every yes counts for the day of
    /// its question, as the other inbox counts, whatever became of it.
    fn may(&self, asked: OffsetDateTime, now: OffsetDateTime) -> Result<(), NotAsked> {
        let same = |a: &&Asked| link::read_moment(&a.asked).is_some_and(|t| day(t) == day(asked));
        if self.asked.iter().filter(same).count() >= A_DAY {
            return Err(NotAsked::Day);
        }
        let lasts = |a: &Asked| a.until().is_some_and(|u| u > now);
        let counts = |a: &&Asked| lasts(a) && (a.open() || a.stands() == Stands::Ready);
        if self.asked.iter().filter(counts).count() >= AT_ONCE {
            return Err(NotAsked::Open);
        }
        Ok(())
    }

    /// The questions that may still be answered, and how many were asked on this day.
    pub fn counts(&self, now: OffsetDateTime) -> (usize, usize) {
        let waits = |a: &&Asked| {
            a.until().is_some_and(|u| u > now) && (a.open() || a.stands() == Stands::Ready)
        };
        let same = |a: &&Asked| link::read_moment(&a.asked).is_some_and(|t| day(t) == day(now));
        let count = |of: &dyn Fn(&&Asked) -> bool| self.asked.iter().filter(|a| of(a)).count();
        (count(&waits), count(&same))
    }

    /// Whether another question may be asked now.
    pub fn may_ask(&self, now: OffsetDateTime) -> Result<(), NotAsked> {
        self.may(now, now)
    }

    /// The person's yes to exactly this question.
    pub fn ask(&mut self, question: &Question, now: OffsetDateTime) -> Result<(), NotAsked> {
        if self.asked.iter().any(|a| a.id == question.id()) {
            return Err(NotAsked::Known);
        }
        if question.until() <= now {
            return Err(NotAsked::Ended);
        }
        self.may(question.asked_at(), now)?;
        self.keep(question, |question| Fate::Ready { question });
        Ok(())
    }

    /// The first question, which went along with the request to connect: the owner's inbox has
    /// it, as it said yes to that request. There is one for each connection.
    pub fn first(&mut self, question: &Question) {
        if self.first.is_none() {
            self.first = Some(question.id().to_owned());
            self.keep(question, |question| Fate::Sent { question });
        }
    }

    /// The end of that very question, while its text is here.
    pub fn first_until(&self) -> Option<OffsetDateTime> {
        let first = self.first.as_ref()?;
        let kept = |a: &&Asked| a.id == *first && a.question().is_some();
        self.asked.iter().find(kept)?.until()
    }

    fn keep(&mut self, question: &Question, fate: impl FnOnce(String) -> Fate) {
        let moment = |t| link::moment(t).expect("read from such a text");
        self.asked.push(Asked {
            id: question.id().to_owned(),
            asked: moment(question.asked_at()),
            until: moment(question.until()),
            fate: fate(question.object()),
        });
    }

    /// The questions with a text here, the oldest first.
    pub fn questions(&self) -> impl Iterator<Item = (Stands, Question)> + '_ {
        self.asked.iter().filter_map(|a| {
            let question = Question::read(a.question()?).ok()?;
            Some((a.stands(), question))
        })
    }

    /// What the person has not been told of questions that ended here: the ID, how, and the end.
    pub fn untold(&self) -> impl Iterator<Item = (&str, How, OffsetDateTime)> {
        self.asked.iter().filter_map(|a| match a.fate {
            Fate::Over {
                how, told: false, ..
            } => Some((a.id.as_str(), how, a.until()?)),
            _ => None,
        })
    }

    /// Whether a question ended here before its time and without an answer: with the connection.
    pub fn ended_open(&self, now: OffsetDateTime) -> bool {
        self.asked.iter().any(|a| {
            let open = matches!(
                a.fate,
                Fate::Over {
                    how: How::NotSent | How::Sent | How::Unknown,
                    ..
                }
            );
            open && a.until().is_some_and(|until| until > now)
        })
    }

    /// When this question was asked, also once its text is gone.
    pub fn asked_on(&self, question: &str) -> Option<OffsetDateTime> {
        let asked = self.asked.iter().find(|a| a.id == question)?;
        link::read_moment(&asked.asked)
    }

    /// The how-many-th this question is of those asked at a time that reads the same (`same`), in
    /// the order they were asked and whatever became of them; none if it is the only one. None as
    /// well from a day before the first of them may be forgotten here: the count would then change.
    pub(crate) fn place(
        &self,
        question: &str,
        now: OffsetDateTime,
        same: impl Fn(OffsetDateTime, OffsetDateTime) -> bool,
    ) -> Option<usize> {
        let this = self.asked.iter().find(|a| a.id == question)?;
        if this.until()? + KNOWN_AFTER - Duration::days(1) <= now {
            return None;
        }
        let at = link::read_moment(&this.asked)?;
        let beside = |a: &&Asked| link::read_moment(&a.asked).is_some_and(|t| same(t, at));
        let beside: Vec<&Asked> = self.asked.iter().filter(beside).collect();
        let place = beside.iter().position(|a| a.id == question)? + 1;
        (beside.len() > 1).then_some(place)
    }

    /// The answers that came after their question's end and were not shown.
    pub fn late(&self) -> impl Iterator<Item = Answer> + '_ {
        self.asked.iter().filter_map(|a| match &a.fate {
            Fate::Answered {
                question: None,
                answer,
            } => Answer::read(answer).ok(),
            _ => None,
        })
    }

    pub fn answer(&self, question: &str) -> Option<Answer> {
        let asked = self.asked.iter().find(|a| a.id == question)?;
        match &asked.fate {
            Fate::Answered { answer, .. } => Answer::read(answer).ok(),
            _ => None,
        }
    }

    /// Changes the fate of one question, if `f` gives it another.
    fn change(&mut self, id: &str, f: impl FnOnce(&Asked) -> Option<Fate>) -> bool {
        let asked = self.asked.iter_mut().find(|a| a.id == id);
        let Some((asked, to)) = asked.and_then(|a| f(a).map(|to| (a, to))) else {
            return false;
        };
        asked.fate = to;
        true
    }

    /// Written before the relay is asked. False, and nothing changed, if it may not leave.
    pub fn hand(&mut self, id: &str, handing: Handing, now: OffsetDateTime) -> bool {
        self.change(id, |a| match &a.fate {
            Fate::Ready { question } if a.until().is_some_and(|u| u > now) => Some(Fate::Handed {
                question: question.clone(),
                handing,
            }),
            _ => None,
        })
    }

    /// The relay has it: it said so, or the message was found there.
    pub fn confirm(&mut self, id: &str) -> bool {
        self.change(id, |a| match &a.fate {
            Fate::Handed { question, .. } | Fate::Unknown { question, .. } => Some(Fate::Sent {
                question: question.clone(),
            }),
            Fate::Over {
                how: How::Unknown,
                told,
                ..
            } => Some(Fate::Over {
                how: How::Sent,
                handing: None,
                told: *told,
            }),
            _ => None,
        })
    }

    /// Nobody will say any more what became of it.
    pub fn unsure(&mut self, id: &str) -> bool {
        self.change(id, |a| match &a.fate {
            Fate::Handed { question, handing } => Some(Fate::Unknown {
                question: question.clone(),
                handing: handing.clone(),
            }),
            _ => None,
        })
    }

    /// It has not left and never will.
    pub fn withdraw(&mut self, id: &str) -> bool {
        self.change(id, |a| match &a.fate {
            Fate::Ready { question } => Some(Fate::Withdrawn {
                question: question.clone(),
            }),
            _ => None,
        })
    }

    /// At an opening, before the relay is asked.
    pub fn reopened(&mut self) -> bool {
        let mut changed = false;
        for asked in &mut self.asked {
            if let Fate::Handed { question, handing } = &asked.fate {
                asked.fate = Fate::Unknown {
                    question: question.clone(),
                    handing: handing.clone(),
                };
                changed = true;
            }
        }
        changed
    }

    /// What finds the questions that may have been sent, by their IDs, also after their end.
    pub fn looked_for(&self) -> impl Iterator<Item = (&str, &Handing)> {
        self.asked.iter().filter_map(|a| match &a.fate {
            Fate::Unknown { handing, .. }
            | Fate::Over {
                handing: Some(handing),
                ..
            } => Some((a.id.as_str(), handing)),
            _ => None,
        })
    }

    fn mark(&mut self, place: Option<Place<'_>>) {
        if let Some(Place { session, index }) = place {
            let mark = self.marks.entry(session.to_owned()).or_insert(index);
            *mark = index.max(*mark);
        }
    }

    /// Takes in an answer: `None` for a message that is certainly none. Once for each question,
    /// and after its end too, if it was handed over. That opens nothing again.
    pub fn answered(&mut self, answer: Option<&Answer>, place: Option<Place<'_>>) -> Came {
        self.mark(place);
        let took = answer.is_some_and(|answer| {
            self.change(answer.question(), |a| {
                a.takes().then(|| Fate::Answered {
                    question: a.question().map(str::to_owned),
                    answer: answer.object(),
                })
            })
        });
        if took {
            Came::Answered
        } else {
            Came::Nothing
        }
    }

    pub fn not_taken(&mut self, not: Option<&NotTaken>, place: Option<Place<'_>>) -> Came {
        self.mark(place);
        let took = not.is_some_and(|not| {
            self.change(not.question(), |a| match (a.question(), &a.fate) {
                _ if !a.takes() => None,
                (Some(question), _) => Some(Fate::NotTaken {
                    question: question.to_owned(),
                }),
                (None, Fate::Over { told, .. }) => Some(Fate::Over {
                    how: How::NotTaken,
                    handing: None,
                    told: *told,
                }),
                (None, _) => None,
            })
        });
        if took {
            Came::NotTaken
        } else {
            Came::Nothing
        }
    }

    /// The person was shown how this question ended up: its answer, or why there is none. False,
    /// and nothing changed, if it stands otherwise by now. Its texts go with it.
    pub fn shown(&mut self, id: &str, what: Stands) -> bool {
        let last = matches!(
            what,
            Stands::Answered
                | Stands::Late
                | Stands::NotTaken
                | Stands::Withdrawn
                | Stands::Over(_)
        );
        self.change(id, |a| {
            (last && a.stands() == what).then(|| a.without_text(true))
        })
    }

    /// Deletes the text of each question past its end, whatever the relay does, and forgets
    /// those whose time is over.
    pub fn tidy(&mut self, now: OffsetDateTime) -> bool {
        let before = self.asked.len();
        let mut changed = false;
        for asked in &mut self.asked {
            changed |= asked.until().is_none_or(|u| u <= now) && asked.end();
        }
        self.asked
            .retain(|a| a.until().is_some_and(|u| u + KNOWN_AFTER > now));
        changed || self.asked.len() != before
    }

    /// When [`Asking::tidy`] has a text to delete next.
    pub fn next_end(&self) -> Option<OffsetDateTime> {
        self.asked.iter().filter_map(Asked::text_ends).min()
    }

    /// The connection is over: nothing leaves and nothing comes any more. An answer that is here
    /// can still be shown to the person.
    pub fn end(&mut self) {
        for asked in &mut self.asked {
            asked.end();
        }
    }

    /// What each session's replay mark is at least.
    pub fn marks(&self) -> &BTreeMap<String, u32> {
        &self.marks
    }

    pub fn is_empty(&self) -> bool {
        *self == Asking::default()
    }
}

#[cfg(test)]
#[path = "asking_tests.rs"]
mod tests;
