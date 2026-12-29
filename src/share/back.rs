//! Taking back an answer before anything of it was handed over (Decision 017, "Waiting
//! questions are kept"). The names only find it: what is taken back is the one answer that was
//! shown, by its ID, and nothing if that has moved on meanwhile.

use time::OffsetDateTime;

use super::decided::Became;
use super::digits::fit;
use super::opened::Key;
use super::record::{same_project, Share, Shares};
use super::reply::marked;
use crate::cli::{inert_text, local_soon};

/// An answer that can still be taken back.
#[derive(Clone, PartialEq, Eq)]
pub struct Back {
    pub key: Key,
    pub answer: String,
    pub project: String,
    pub whom: String,
    pub question: String,
    pub ends: OffsetDateTime,
}

impl std::fmt::Debug for Back {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Back({} to {}: {:?})", self.project, self.whom, self.key)
    }
}

/// Why there is nothing to take back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kept {
    /// The relay has it.
    Sent,
    /// It was handed over, and what became of it is not known.
    Maybe,
    /// There is none, or not this one any more.
    None,
}

fn live(share: &Share, now: OffsetDateTime) -> bool {
    share.ended().is_none() && share.used_by().is_some() && share.until() > now
}

/// The answers that wait to leave for this project and person, the newest first; or else what
/// became of the last one.
pub fn find(
    shares: &Shares,
    project: &str,
    whom: Option<&str>,
    now: OffsetDateTime,
) -> Result<Vec<Back>, Kept> {
    let named = |s: &&Share| {
        same_project(s.project(), project) && whom.is_none_or(|w| s.whom() == w) && live(s, now)
    };
    let (mut all, mut last) = (Vec::new(), None);
    for share in shares.all().iter().filter(named) {
        for (decided, question) in share.waiting().decided() {
            last = last.max(Some((decided.at(), kept(decided.became()))));
            let waits = matches!(decided.became(), Became::Saved | Became::Ready);
            let Some(question) = question.filter(|q| waits && q.until() > now) else {
                continue;
            };
            let back = Back {
                key: Key {
                    share: share.id().to_owned(),
                    question: question.id().to_owned(),
                },
                answer: decided.id().to_owned(),
                project: share.project().to_owned(),
                whom: share.whom().to_owned(),
                question: question.text().to_owned(),
                ends: question.until().min(share.until()),
            };
            all.push((decided.at(), back));
        }
    }
    if all.is_empty() {
        return Err(last.map_or(Kept::None, |(_, kept)| kept));
    }
    all.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    Ok(all.into_iter().map(|(_, back)| back).collect())
}

fn kept(became: Became) -> Kept {
    match became {
        Became::Confirmed => Kept::Sent,
        Became::Handed | Became::Unknown => Kept::Maybe,
        Became::Saved | Became::Ready | Became::Withdrawn => Kept::None,
    }
}

/// The owner's yes to exactly this one. It is told only after the change is written.
pub fn take(shares: &mut Shares, back: &Back, now: OffsetDateTime) -> Result<(), Kept> {
    let of = |s: &&Share| s.id() == back.key.share && live(s, now);
    let Some(share) = shares.all().iter().find(of) else {
        return Err(Kept::None);
    };
    let became = share.waiting().became(&back.key.question, &back.answer);
    let kept = became.map_or(Kept::None, kept);
    let waiting = shares.waiting_of(&back.key.share);
    match waiting.is_some_and(|w| w.take_back(&back.key.question, &back.answer, now)) {
        true => Ok(()),
        false => Err(kept),
    }
}

/// The one that is meant, before the yes.
pub fn ask(back: &Back) -> String {
    let head = format!(
        "Your answer to {}, about {}, waits to be sent:",
        back.whom, back.project
    );
    format!(
        "{}\n{}Take back this saved answer? [y = yes / Return = keep] ",
        fit(&head),
        marked(&back.question)
    )
}

/// Several wait: which one, by a number of its own.
pub fn which(all: &[Back]) -> String {
    let mut text = "Several answers wait to be sent:\n".to_owned();
    for (n, back) in all.iter().enumerate() {
        let head = format!("  {}  to {}, about {}:\n", n + 1, back.whom, back.project);
        text.push_str(&head);
        text.push_str(&marked(&back.question));
    }
    text + "Which one do you want to take back? [number / Return = keep all] "
}

/// `number`: how the window calls its question.
pub fn taken(back: &Back, number: usize, now: OffsetDateTime) -> String {
    fit(&format!(
        "Your answer is deleted. Nothing was sent. The question waits for you again, until {}.\n\
         To open it:  open {number}",
        local_soon(back.ends, now)
    ))
}

/// The one that was shown can't be taken back any more.
pub fn not_this(why: Kept) -> String {
    fit(match why {
        Kept::Sent => "The relay has this answer already. It can't be taken back.",
        Kept::Maybe => "This answer may have been sent. It can't be taken back.",
        Kept::None => "This answer doesn't wait to be sent any more. Nothing was changed.",
    })
}

/// None of this project and person can be taken back.
pub fn not(why: Kept, project: &str, whom: Option<&str>) -> String {
    let project = inert_text(project);
    let to = whom.map_or(String::new(), |w| format!(" to {}", inert_text(w)));
    fit(&match why {
        Kept::Sent => format!(
            "The relay has your last answer{to} about {project} already. It can't be taken back."
        ),
        Kept::Maybe => format!(
            "Your last answer{to} about {project} may have been sent. It can't be taken back."
        ),
        Kept::None => {
            format!("No answer{to} about {project} waits to be sent. Nothing was changed.")
        }
    })
}
