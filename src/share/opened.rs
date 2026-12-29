//! A question of a share, opened by the owner in the window, and what their yes becomes
//! (Decision 017). The record decides; here is only what the screens need of it, and their
//! words. An answer is bound to what the screen named: that person, room and copy.

use time::OffsetDateTime;

use super::acts::{LinkState, Me, Row};
use super::answer::Says;
use super::back::{Back, Kept};
use super::connect::Question;
use super::decided::{Became, Bound, Sort};
use super::record::{End, Lost, Refused, Share, Shares};
use super::reply::{About, Times};
use super::snapshot::Snapshot;
use super::waiting::Waiting;
use crate::cli::{inert_text, local_soon};

/// One question at one share. Not shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub share: String,
    pub question: String,
}

/// A question that waits, without its text.
#[derive(Clone, PartialEq, Eq)]
pub struct Waits {
    pub key: Key,
    pub project: String,
    pub whom: String,
    /// The first of its own end and the share's.
    pub ends: OffsetDateTime,
    /// What is asked.
    pub text: String,
    /// They are still being connected.
    pub connecting: bool,
}

impl std::fmt::Debug for Waits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Waits({} from {}: {:?})",
            self.project, self.whom, self.key
        )
    }
}

pub enum Act {
    /// What waits. `opening`: nobody asked for it, so nothing is said if nothing does.
    List {
        opening: bool,
        /// Not only the first ones.
        all: bool,
    },
    Open(Key),
    Say(Box<Yes>),
    /// Which answers to this project and person can be taken back?
    Back {
        project: String,
        whom: Option<String>,
    },
    /// Can this one still be taken back? Nothing is changed.
    Stays(Box<Back>),
    /// The yes to taking back this one.
    TakeBack(Box<Back>),
    /// While the owner picked, a file of this very copy was found changed.
    Changed {
        share: String,
        revision: String,
    },
    /// While the owner picked, a file of the copy could not be read.
    Unread(Key),
    /// The owner has seen that this answer was not sent, or that nobody will find out.
    GivenUp {
        share: String,
        answer: String,
    },
}

/// An answer of which it stays unknown whether it reached the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsettled {
    pub share: String,
    pub answer: String,
    pub project: String,
    pub whom: String,
    /// When the owner said yes.
    pub at: Option<OffsetDateTime>,
}

/// The owner's yes to exactly this.
pub struct Yes {
    pub key: Key,
    /// The two were still being connected when this was shown: the yes was to saving it, and to
    /// its being sent only if they are by this moment.
    pub connect_by: Option<OffsetDateTime>,
    pub says: Says,
    pub bound: Bound,
    /// How many files the copy has.
    pub files: usize,
}

/// All that the screens of one question need.
pub struct Opened {
    pub key: Key,
    pub about: About,
    pub question: Question,
    pub copy: Snapshot,
    pub bound: Bound,
    pub ends: OffsetDateTime,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").field("key", &self.key).finish()
    }
}

/// What became of the owner's yes by the end of the turn that took it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub share: String,
    /// The answer's ID.
    pub answer: String,
    pub row: Row,
    pub became: Became,
    pub ends: OffsetDateTime,
    pub so_far: String,
    /// The relay could not be reached for it.
    pub unreached: bool,
    /// It goes within seconds, as far as is known. If not, that is said then.
    pub sending: bool,
    /// The yes came before the two were connected: until when they had to be. `never`: they were
    /// not when it was over.
    pub connect_by: Option<OffsetDateTime>,
    pub never: bool,
    /// It was found at the relay, later than it was sent.
    pub found: bool,
    /// Why the connection is no longer good, if that is known.
    pub why: Option<Why>,
}

/// What is wrong with a connection, as far as this inbox knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The other one's device or key is not the one that was connected.
    Device,
    /// Not exactly the two are in its room.
    Room,
    /// The share it was for gave its place to another one.
    Replaced,
}

#[derive(Debug)]
pub enum Done {
    List {
        waits: Vec<Waits>,
        opening: bool,
        all: bool,
    },
    Opened(Box<Opened>),
    /// They were connected before the owner said yes to saving this, or the time for that is
    /// another by now. Nothing was saved: the same answer is shown again, as it is now.
    Again(Box<Opened>, Says),
    /// What can be taken back, or why nothing can.
    Back(Vec<Back>),
    NotBack(Kept, String, Option<String>),
    /// Whether that very one still waits.
    Stays(Result<(), Kept>),
    /// The very one that was shown.
    NotThis(Kept),
    TakenBack(Box<Back>),
    /// It does not wait any more: it ended, or its share is over; or it was `answered`.
    Gone {
        answered: bool,
    },
    /// The copy is not the one of the yes: the share has ended. Nothing was said.
    Altered(Row),
    /// The copy can't be read now. The question still waits.
    Unread(Row, Key),
    /// The answer is recorded. The agent sends it, and fills in what became of it.
    Taken {
        share: String,
        answer: String,
        files: usize,
    },
    Said(Box<Said>),
    Told,
}

pub fn unsettled(shares: &Shares, now: OffsetDateTime) -> Vec<Unsettled> {
    let mut all = Vec::new();
    for (share, project, whom, waiting) in shares.questions() {
        all.extend(waiting.unsettled(now).map(|d| Unsettled {
            share: share.to_owned(),
            answer: d.id().to_owned(),
            project: project.to_owned(),
            whom: whom.to_owned(),
            at: d.at(),
        }));
    }
    all
}

const GONE: Done = Done::Gone { answered: false };

fn ends(share: &Share, question: &Question) -> OffsetDateTime {
    question.until().min(share.until())
}

/// The digits matched. What came with the request can be answered from then on.
fn connecting(share: &Share) -> bool {
    share.ended().is_none() && Row::of(share).link == LinkState::Connecting
}

fn connected(share: &Share) -> bool {
    share.ended().is_none() && Row::of(share).link == LinkState::Connected
}

/// Until when the two have to be connected for an answer that is saved now. It is no later than
/// the end of the question; after a connection in time, that end is what counts.
fn connect_by(share: &Share, question: &Question) -> OffsetDateTime {
    let looks = share.setup().and_then(|s| s.looks_until());
    looks.map_or(ends(share, question), |at| at.min(ends(share, question)))
}

/// What waits at the shares whose person is connected, the one that ends first before the
/// others.
pub fn waits(shares: &Shares, now: OffsetDateTime) -> Vec<Waits> {
    let mut all = Vec::new();
    for share in shares
        .all()
        .iter()
        .filter(|s| connected(s) || connecting(s))
    {
        all.extend(share.waiting().questions().map(|question| Waits {
            key: Key {
                share: share.id().to_owned(),
                question: question.id().to_owned(),
            },
            project: share.project().to_owned(),
            whom: share.whom().to_owned(),
            ends: ends(share, &question),
            text: question.text().to_owned(),
            connecting: connecting(share),
        }));
    }
    all.retain(|w| w.ends > now);
    // The room is looked for no longer: the link ends at the next turn.
    let lost = |w: &Waits| {
        let share = shares.all().iter().find(|s| s.id() == w.key.share);
        share.is_some_and(|s| s.setup().is_some_and(|setup| setup.given_up(now)))
    };
    all.retain(|w| !lost(w));
    all.sort_by_key(|w| w.ends);
    all
}

pub(super) fn act(shares: &mut Shares, me: &Me<'_>, act: Act, now: OffsetDateTime) -> Done {
    match act {
        Act::List { opening, all } => Done::List {
            waits: waits(shares, now),
            opening,
            all,
        },
        Act::Open(key) => open(shares, me, key, now),
        Act::Changed { share, revision } => {
            let of = |s: &&Share| s.id() == share && s.revision() == revision;
            let Some(row) = shares.all().iter().find(of).map(Row::of) else {
                return GONE;
            };
            shares.altered(&share);
            Done::Altered(super::acts::after(shares, row))
        }
        Act::Unread(key) => {
            let share = shares.all().iter().find(|s| s.id() == key.share);
            match share.filter(|s| s.ended().is_none()).map(Row::of) {
                Some(row) => Done::Unread(row, key),
                None => GONE,
            }
        }
        Act::Back { project, whom } => {
            match super::back::find(shares, me.from, &project, whom.as_deref(), now) {
                Ok(all) => Done::Back(all),
                Err(why) => Done::NotBack(why, project, whom),
            }
        }
        Act::Stays(back) => Done::Stays(super::back::stays(shares, &back, now)),
        Act::TakeBack(back) => match super::back::take(shares, &back, now) {
            Ok(()) => Done::TakenBack(back),
            Err(why) => Done::NotThis(why),
        },
        Act::GivenUp { share, answer } => {
            shares.answer_given_up(&share, &answer);
            Done::Told
        }
        Act::Say(yes) => {
            let share = shares.all().iter().find(|s| s.id() == yes.key.share);
            let setup = share.and_then(|s| s.setup()).cloned();
            // Only what was shown is saved: with a time that still comes, and no later than the
            // connection can take now.
            let holds = |by: OffsetDateTime| {
                let of = |q: &Question| q.id() == yes.key.question;
                let question = share.and_then(|s| s.waiting().questions().find(of));
                let last = share.zip(question).map(|(s, q)| connect_by(s, &q));
                !setup.as_ref().is_some_and(|s| s.ready())
                    && by > now
                    && last.is_none_or(|last| by <= last)
            };
            if yes.connect_by.is_some_and(|by| !holds(by)) {
                return match open(shares, me, yes.key, now) {
                    Done::Opened(opened) => Done::Again(opened, yes.says),
                    other => other,
                };
            }
            let Yes {
                key,
                connect_by,
                says,
                bound,
                files,
            } = *yes;
            let waiting = shares.waiting_of(&key.share);
            let operation = setup.map(|s| s.operation().to_owned());
            let decided = waiting.map(|w| match (connect_by, &operation) {
                (Some(by), Some(its)) => w.save(&key.question, says, bound, its, by, now),
                (Some(_), None) => Err(super::waiting::NotDecided::Gone),
                (None, _) => w.decide(&key.question, says, bound, now),
            });
            match decided {
                Some(Ok(answer)) => Done::Taken {
                    share: key.share,
                    answer,
                    files,
                },
                _ => GONE,
            }
        }
    }
}

fn open(shares: &mut Shares, me: &Me<'_>, key: Key, now: OffsetDateTime) -> Done {
    let all = waits(shares, now);
    let Some(at) = all.iter().position(|w| w.key == key) else {
        let of = |s: &&Share| s.id() == key.share;
        let share = shares.all().iter().find(of);
        let answered = share.is_some_and(|s| s.waiting().is_decided(&key.question));
        return Done::Gone { answered };
    };
    let from = shares.from().unwrap_or(me.from).to_owned();
    let share = shares.all().iter().find(|s| s.id() == key.share).cloned();
    let Some(share) = share else {
        return GONE;
    };
    let question = share.waiting().questions().find(|q| q.id() == key.question);
    // Before they are connected there is no room to be bound to yet.
    let still = connecting(&share);
    let room = share.setup().and_then(|s| s.step().room());
    let room = if still { Some("") } else { room };
    let (Some(question), Some(room), Some(used)) = (question, room, share.used_by()) else {
        return GONE;
    };
    let row = Row::of(&share);
    let copy = match shares.copy_of(me.inbox, &key.share) {
        Ok(copy) => copy,
        Err(Refused::Altered) => return Done::Altered(super::acts::after(shares, row)),
        Err(Refused::Unread) => return Done::Unread(row, key),
        Err(_) => return GONE,
    };
    let bound = Bound {
        to: used.who.clone(),
        room: room.to_owned(),
        revision: share.revision().to_owned(),
        copy: share.copy_digest().to_owned(),
    };
    let about = About {
        project: share.project().to_owned(),
        whom: share.whom().to_owned(),
        from,
        made: share.made(),
        place: (at + 1, all.len()),
        connecting: still.then(|| Times {
            connect: connect_by(&share, &question),
            send: ends(&share, &question),
        }),
    };
    Done::Opened(Box::new(Opened {
        key,
        about,
        question,
        copy,
        bound,
        ends: all[at].ends,
    }))
}

/// What became of this answer, for the screen. `None`: it is not known here.
pub fn said(shares: &Shares, share: &str, answer: &str, files: usize) -> Option<Said> {
    let (id, project, whom, waiting) = shares.questions().find(|(id, ..)| *id == share)?;
    let (decided, _) = waiting.decided().find(|(d, _)| d.id() == answer)?;
    let until = waiting.answer_until(answer)?;
    let here = shares.all().iter().find(|s| s.id() == share);
    // One that gave its place to another: its name and its answers are all that is left.
    let replaced = || Row {
        project: project.to_owned(),
        folder: String::new(),
        whom: whom.to_owned(),
        until,
        link: LinkState::None,
        revision: String::new(),
        ended: None,
        lost: None,
        link_id: None,
        waiting: 0,
        cut: 0,
        leaves: false,
        saved: 0,
    };
    Some(Said {
        share: id.to_owned(),
        answer: answer.to_owned(),
        row: here.map_or_else(replaced, Row::of),
        became: decided.became(),
        ends: here.map_or(until, |s| until.min(s.until())),
        so_far: so_far(waiting, files),
        unreached: false,
        sending: false,
        connect_by: decided.connect_by(),
        never: decided.bound().room.is_empty(),
        found: false,
        why: here.is_none().then_some(Why::Replaced),
    })
}

fn count(n: usize, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

/// What this person got through this share: only what the relay took counts as sent.
pub fn so_far(waiting: &Waiting, files: usize) -> String {
    let (mut answers, mut nothing, mut unsure) = (0, 0, 0);
    let mut lines = std::collections::BTreeSet::new();
    for (decided, _) in waiting.decided() {
        match (decided.became(), decided.sort()) {
            (Became::Unknown | Became::Handed, _) => unsure += 1,
            (Became::Confirmed, Sort::NothingShared) => nothing += 1,
            (Became::Confirmed, Sort::Line) => answers += 1,
            (Became::Confirmed, Sort::Quote(quoted)) => {
                answers += 1;
                for q in quoted {
                    lines.extend((q.first..=q.last).map(|n| (&q.path, n)));
                }
            }
            _ => {}
        }
    }
    let from: std::collections::BTreeSet<_> = lines.iter().map(|(path, _)| path).collect();
    let mut parts = Vec::new();
    if answers > 0 || (nothing == 0 && unsure == 0) {
        parts.push(count(answers, "answer", "answers"));
    }
    if !lines.is_empty() {
        parts.push(format!(
            "{} from {} of {}",
            count(lines.len(), "line", "lines"),
            from.len(),
            count(files, "file", "files")
        ));
    }
    let mut text = parts.join(", ");
    if nothing > 0 {
        let more = count(nothing, "question", "questions") + " with nothing here";
        text = join(text, &more);
    }
    if unsure > 0 {
        text = join(text, &format!("{unsure} that may have been sent"));
    }
    format!("So far: {text}.")
}

fn join(before: String, more: &str) -> String {
    match before.is_empty() {
        true => more.to_owned(),
        false => format!("{before}, and {more}"),
    }
}

/// The list of what waits. `number`: how the window calls each.
/// The most that are shown unasked for all.
const FIRST: usize = 10;

pub fn list(
    waits: &[Waits],
    all: bool,
    now: OffsetDateTime,
    number: impl Fn(&Key) -> usize,
) -> String {
    if waits.is_empty() {
        return "No question waits for you.".into();
    }
    let mut text = match waits.len() {
        1 => "1 question waits for you.\n".to_owned(),
        n => format!("{n} questions wait for you.\n"),
    };
    let most = if all { waits.len() } else { FIRST };
    // By project and person, in the order of the one that ends first.
    let mut left: Vec<&Waits> = waits.iter().take(most).collect();
    while let Some(first) = left.first().copied() {
        let same = |w: &&Waits| (&w.project, &w.whom) == (&first.project, &first.whom);
        let (these, others) = left.into_iter().partition(same);
        left = others;
        let these: Vec<&Waits> = these;
        let still = if first.connecting {
            ", still connecting"
        } else {
            ""
        };
        let head = format!("{}, from {}{still}:\n", first.project, first.whom);
        text.push_str(&head);
        for w in these {
            let ends = match w.ends - now < time::Duration::days(1) {
                true => format!("  (ends {})", local_soon(w.ends, now)),
                false => String::new(),
            };
            let before = format!("  {:>2}  | ", number(&w.key));
            let room = super::digits::WIDE - before.chars().count() - ends.chars().count();
            text.push_str(&format!("{before}{}{ends}\n", begins(&w.text, room)));
        }
    }
    if waits.len() > most {
        let more = waits.len() - most;
        text.push_str(&format!("{more} more. To see them:  questions all\n"));
    }
    let first = number(&waits[0].key);
    text.push_str(&format!(
        "To read and answer one:  open {first}\nNo answer goes out without your yes."
    ));
    text
}

/// How a text begins, on one line.
fn begins(text: &str, room: usize) -> String {
    let line = crate::cli::inert_text(&text.replace(['\n', '\r'], " "));
    if line.chars().count() <= room {
        return line;
    }
    let cut: String = line.chars().take(room.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// At an opening: only that some wait. Another's words are shown when they are asked for.
pub fn some_wait(n: usize) -> String {
    match n {
        1 => "1 question waits for you. To see it:  questions".into(),
        n => format!("{n} questions wait for you. To see them:  questions"),
    }
}

/// One came while the window is open.
pub fn arrived(waits: &Waits, number: usize) -> String {
    format!(
        "{} asks something about {}.\n  To read and answer it:  open {number}",
        waits.whom, waits.project
    )
}

/// `answered`: the owner did it.
pub fn gone(answered: bool) -> String {
    let what = match answered {
        true => "You answered that question already.",
        false => "That question is no longer waiting. Nothing was sent.",
    };
    format!("{what}\nTo see what waits:  questions")
}

/// The owner went away from it without an answer.
/// Another command was typed while it was open, and it is not over by that.
pub fn put_back(number: usize) -> String {
    format!("The question you had open still waits. To open it:  open {number}")
}

pub fn later(number: usize, ends: OffsetDateTime, now: OffsetDateTime) -> String {
    let ends = local_soon(ends, now);
    format!("Nothing was sent. It waits until {ends}.\nTo open it again:  open {number}")
}

fn changed(row: &Row) -> String {
    let (project, whom) = (&row.project, &row.whom);
    super::digits::fit(&format!(
        "The copy of {project} for {whom} has changed. That share has ended, and {whom} can't ask \
         it any more.{}\n\
         If you didn't change it, find out what did before you share it again:\n  share {}",
        super::words::cut_short(row),
        inert_text(&row.folder)
    ))
}

/// The copy was found changed before anything was said.
pub fn altered(row: &Row) -> String {
    format!("Nothing was sent to {}.\n{}", row.whom, changed(row))
}

pub fn unread(row: &Row, number: usize) -> String {
    let (project, whom) = (&row.project, &row.whom);
    super::digits::fit(&format!(
        "The copy of {project} for {whom} can't be verified now. Nothing was sent.\n\
         The question still waits. To look again:  open {number}"
    ))
}

/// What became of the yes. `clock`: the time on this computer.
pub fn after(said: &Said, clock: &str, now: OffsetDateTime) -> String {
    super::digits::fit(&after_text(said, clock, now))
}

fn after_text(said: &Said, clock: &str, now: OffsetDateTime) -> String {
    let (project, whom) = (&said.row.project, &said.row.whom);
    let so_far = &said.so_far;
    let yours = if said.connect_by.is_some() {
        "Your saved answer"
    } else {
        "Your answer"
    };
    match said.became {
        Became::Confirmed => format!(
            "Sent, {clock}: the relay has it. {whom} can get it once their inbox is running and \
             online.\n{so_far}"
        ),
        Became::Handed | Became::Unknown => format!(
            "This may have been sent to {whom}. Your inbox is checking, and tells you if it finds \
             out.\n{so_far}"
        ),
        Became::Saved => format!(
            "Answer saved. Nothing sent yet. If the connection is ready in time and the checks \
             pass, your inbox will try to send it.\nUntil sending starts, you can take it back \
             with:\n  take back {project} {whom}"
        ),
        Became::Ready if said.sending => "Sending…".to_owned(),
        Became::Ready => {
            let ends = local_soon(said.ends, now);
            let back = format!("\nTo take it back:\n  take back {project} {whom}");
            match said.unreached {
                true => format!(
                    "Not sent yet: the relay can't be reached. Your inbox keeps trying until \
                     {ends}, while it is open. Before each try it checks again that nothing has \
                     changed."
                ),
                false => format!(
                    "Not sent yet: your inbox can't send it now. It keeps trying until {ends}, \
                     while it is open. Before each try it checks again that nothing has changed.{back}"
                ),
            }
        }
        Became::Withdrawn => {
            let first = format!("{yours} to {whom} about {project} was not sent, and is deleted.");
            format!("{first}\n{}", not_sent(said, now))
        }
    }
}

/// Why an answer never left, as far as it is known, and what is left to do.
fn not_sent(said: &Said, now: OffsetDateTime) -> String {
    let whom = &said.row.whom;
    let tell = format!("If {whom} should know, tell them in your chat.");
    super::digits::fit(&match (said.row.ended, said.why) {
        (Some(End::Altered), _) => return format!("{}\n{tell}", changed(&said.row)),
        (Some(End::Changed), _) | (None, Some(Why::Device)) => format!(
            "{whom}'s device or key is not the one you connected. Call {whom} on a number you \
             already had."
        ),
        (Some(End::Stopped | End::Revoked), _) => format!("You ended this share. {tell}"),
        (Some(End::Expired), _) => format!(
            "This share ended on {}. {tell}",
            crate::cli::local_end_at(said.row.until)
        ),
        (None, Some(Why::Replaced)) => format!("The share it was for has ended. {tell}"),
        (None, Some(Why::Room)) => format!("The room for this connection changed. {tell}"),
        (None, None) if said.never && said.row.lost == Some(Lost::Room) => format!(
            "The relay did not confirm the connection within 24 hours.\nTo make a new link:\n  new \
             link {} {whom}",
            said.row.project
        ),
        (None, None) if said.never && said.connect_by.is_some_and(|by| by <= now) => format!(
            "{whom} was not connected by {}. {tell}",
            crate::cli::local_exact(said.connect_by.unwrap_or(now), now)
        ),
        (None, None) if said.ends <= now => {
            format!("The question ended before your inbox could send it. {tell}")
        }
        (None, None) => format!("A last check before sending failed. {tell}"),
    })
}

/// The inbox stops looking: said once.
pub fn never_known(u: &Unsettled, clock: impl Fn(OffsetDateTime) -> String) -> String {
    let at = u.at.map(|at| {
        let day = super::talk::day(crate::cli::local(at));
        format!(", {day} at {}", clock(at))
    });
    let text = format!(
        "* Your inbox couldn't find out whether this answer reached the relay:\n   to {}, about {}{}\n\
         It is not sent again. If it matters, ask {} in your chat.",
        u.whom,
        u.project,
        at.unwrap_or_default(),
        u.whom
    );
    // The window puts a mark of two characters before it.
    super::digits::fit(&text)[2..].to_owned()
}

/// What became of an answer after the turn of its yes.
pub fn news(said: &Said, clock: &str, now: OffsetDateTime) -> String {
    // The window puts a mark of two characters before it.
    let text = super::digits::fit(&format!("* {}", news_text(said, clock, now)));
    text[2..].to_owned()
}

fn news_text(said: &Said, clock: &str, now: OffsetDateTime) -> String {
    let (project, whom) = (&said.row.project, &said.row.whom);
    let saved = if said.connect_by.is_some() {
        "saved "
    } else {
        ""
    };
    match said.became {
        Became::Confirmed if said.found => {
            format!("Found: the relay has your {saved}answer to {whom} about {project}.")
        }
        Became::Confirmed => {
            format!("Sent, {clock}: the relay has your {saved}answer to {whom} about {project}.")
        }
        Became::Handed | Became::Unknown => {
            format!(
            "Your {saved}answer to {whom} about {project} may have been sent. Your inbox is checking, \
             and tells you if it finds out."
        )
        }
        Became::Saved | Became::Ready | Became::Withdrawn => after(said, clock, now),
    }
}
