//! Taking back an answer before anything of it was handed over (Decision 017, "Waiting
//! questions are kept"). The names only find it: what is taken back is the one answer that was
//! shown, by its ID, and nothing if that has moved on meanwhile.

use time::OffsetDateTime;

use super::answer::Says;
use super::decided::Became;
use super::digits::fit;
use super::opened::Key;
use super::record::{same_project, Share, Shares};
use super::reply::{marked, quoted};
use crate::cli::{inert_text, local_exact};

/// An answer that can still be taken back.
#[derive(Clone, PartialEq, Eq)]
pub struct Back {
    pub key: Key,
    pub answer: String,
    pub project: String,
    pub whom: String,
    pub question: String,
    /// What it says. `None` if the record does not hold what the yes was for: that never leaves.
    pub says: Option<Says>,
    /// The name the owner gave.
    pub from: String,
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
/// became of the last one. `from`: the owner's name where none was given yet.
pub fn find(
    shares: &Shares,
    from: &str,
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
                says: decided.waits().map(|a| a.says().clone()),
                from: shares.from().unwrap_or(from).to_owned(),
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

/// Whether this very answer can still be taken back. Nothing is changed.
pub fn stays(shares: &Shares, back: &Back, now: OffsetDateTime) -> Result<(), Kept> {
    let of = |s: &&Share| s.id() == back.key.share && live(s, now);
    let share = shares.all().iter().find(of).ok_or(Kept::None)?;
    let mut decided = share.waiting().decided();
    let its = decided.find(|(d, _)| d.id() == back.answer);
    let (decided, question) = its.ok_or(Kept::None)?;
    let lasts = question.is_some_and(|q| q.until() > now);
    match decided.became() {
        Became::Saved | Became::Ready if lasts => Ok(()),
        became => Err(kept(became)),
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

/// The answer in the form it had before the yes to it.
fn answer(back: &Back) -> String {
    let from = inert_text(&back.from);
    match &back.says {
        Some(Says::Quote { copied, passages }) => quoted(
            passages,
            super::link::read_moment(copied).unwrap_or(back.ends),
        ),
        Some(Says::Line { text }) => format!(
            "{}   Written by you, outside the shared files.\n",
            marked(text)
        ),
        Some(Says::NothingShared {}) => {
            format!("   Nothing in what {from} shared answers this.\n")
        }
        Some(Says::NoAnswer {}) => format!("   {from} sent no answer to this one.\n"),
        None => "   (Its text can't be read any more, so it will not be sent.)\n".to_owned(),
    }
}

/// What the answer is headed by. One that speaks of the owner is not said to have arrived.
fn heads(back: &Back) -> String {
    match back.says {
        Some(Says::NothingShared {} | Says::NoAnswer {}) => {
            format!("Your answer. If it is sent, {} sees:", back.whom)
        }
        _ => "Your answer:".to_owned(),
    }
}

/// The one that is meant, whole, before the yes.
pub fn ask(back: &Back) -> String {
    let (whom, project) = (&back.whom, &back.project);
    let head = format!("Your answer to {whom}, about {project}, waits to be sent.");
    format!(
        "{}\n{whom} asked:\n{}{}\n{}{}\nTake back this answer? [y = yes / Return = keep] ",
        fit(&head),
        marked(&back.question),
        heads(back),
        answer(back),
        fit("If you take it back, it is deleted here, and the question waits for you again.")
    )
}

/// How much of a line of an answer the list shows.
const WIDE: usize = 70;

/// Several wait: which one, by a number of its own. The words of a question do not tell them
/// apart, so each has a line of its answer; the number shows it whole.
pub fn which(all: &[Back]) -> String {
    let mut text = format!("{} answers wait to be sent:\n", all.len());
    for (n, back) in all.iter().enumerate() {
        let answer = answer(back);
        let shown = |l: &&str| {
            let said = l.trim_start().trim_start_matches('|').trim();
            !said.is_empty() && !said.starts_with('#')
        };
        let line = answer.lines().find(shown).or(answer.lines().next());
        let line = line.unwrap_or_default();
        let part: String = line.chars().take(WIDE).collect();
        text.push_str(&format!(
            "  {}  to {}, about {}\n     {} asked:\n{}     {}\n  {}\n",
            n + 1,
            back.whom,
            back.project,
            back.whom,
            indented(&marked(&back.question)),
            heads(back),
            part.trim_end()
        ));
        let cut = part.len() < line.len();
        let more = match answer.lines().count().saturating_sub(1) {
            0 => String::new(),
            1 => "1 more line".to_owned(),
            n => format!("{n} more lines"),
        };
        match (cut, more.is_empty()) {
            (false, true) => {}
            (true, true) => text.push_str("     (cut)\n"),
            (true, false) => text.push_str(&format!("     (cut; {more})\n")),
            (false, false) => text.push_str(&format!("     ({more})\n")),
        }
    }
    text + "Which one do you want to look at? [number / Return = keep all] "
}

fn indented(text: &str) -> String {
    text.lines().map(|l| format!("  {l}\n")).collect()
}

/// The owner kept the one that was shown, and it still waits.
pub const STILL: &str = "Kept. The answer still waits to be sent.";

/// After a `stop` that was typed where this one was asked about: it waits all the same.
pub fn still(back: &Back) -> String {
    let (project, whom) = (&back.project, &back.whom);
    format!(
        "The answer to {whom} still waits to be sent. To take it back:\n  \
         take back {project} {whom}"
    )
}

/// `number`: how the window calls its question.
pub fn taken(back: &Back, number: usize, now: OffsetDateTime) -> String {
    fit(&format!(
        "Your answer is deleted. Nothing was sent. The question waits for you again, until {}.\n\
         To open it:  open {number}",
        local_exact(back.ends, now)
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

#[cfg(test)]
#[path = "back_tests.rs"]
mod tests;
