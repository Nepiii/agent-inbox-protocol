//! Asking a project this inbox is connected to, and what comes of it, in the words of the
//! window (Decision 017). The record decides what is told, and forgets the texts once it was.

use time::OffsetDateTime;

use super::answer::Says;
use super::asking::{How, NotAsked, Stands};
use super::attempt::Line;
use super::connect::{text_fits, Question, MAX_TEXT};
use super::digits::fit;
use super::opened::Why;
use super::reply::{lines, marked};
use super::talk::day;
use super::using::{yes, OTHER_WORDS};
use super::waiting::{AT_ONCE, A_DAY};
use crate::cli::{inert_text, local_exact, local_hh_mm, plain_spaces};

pub enum Act {
    /// `ask <word> …` was typed. What the word means is decided here, before the words after
    /// it go anywhere.
    Begin {
        word: String,
        /// The contact the word means, if there is one.
        contact: Option<Contact>,
        /// The words after it.
        rest: Vec<String>,
    },
    /// The yes to exactly this question. `id`: the request's.
    Send { id: String, question: Question },
    /// The person was shown how this question stands.
    Shown {
        id: String,
        question: String,
        what: Stands,
    },
}

/// The contact that a word means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub pairing_id: String,
    /// Made by a link: asked through a project, and never as a person.
    pub linked: bool,
}

/// What `ask <word> …` means, with the projects of that name.
#[derive(Debug, PartialEq, Eq)]
pub enum Means {
    /// The contact, and the words after it are for them.
    Person,
    /// These projects, and the question typed with the word.
    Project(Vec<Line>, String),
    /// A contact and a project have this name. Nothing goes to either.
    Both(Vec<Line>),
    Nothing,
}

/// The word is a contact's name or ID. An option after it (`--project general`) is only for a
/// contact. `from <person>` of a project of that name is only for a project, whose own screen
/// shows the question and who it goes to before anything leaves.
pub fn means(contact: Option<&Contact>, mut named: Vec<Line>, rest: &[String]) -> Means {
    let from = match rest {
        [from, name] if from == "from" => named.iter().any(|l| l.name == *name).then_some(name),
        _ => None,
    };
    let asked_directly = contact.is_some_and(|c| !c.linked);
    match contact {
        Some(_) if rest.first().is_some_and(|w| w.starts_with("--")) => return Means::Person,
        Some(_) if named.is_empty() => return Means::Person,
        None if named.is_empty() => return Means::Nothing,
        _ => {}
    }
    match from {
        Some(name) => {
            named.retain(|l| l.name == *name);
            Means::Project(named, String::new())
        }
        None if asked_directly => Means::Both(named),
        None => Means::Project(named, rest.join(" ")),
    }
}

#[derive(Debug)]
pub enum Done {
    /// The contact with this ID is meant, with these words.
    Person(String, Vec<String>),
    /// A contact and these projects have the name.
    Both(String, Vec<Line>),
    Ask(Line, String),
    /// It can't be asked: nothing was sent. `typed`: a question was.
    Not {
        line: Line,
        why: NotAsked,
        typed: bool,
    },
    /// Several are called that.
    Which(Vec<Line>),
    /// Not connected yet, or not any more.
    Waits(Line),
    /// Nothing is called that.
    Unknown(String),
    /// The connection ended meanwhile.
    Gone,
    /// What became of the yes by the end of its turn.
    Sent(Box<Tells>),
    Told,
}

/// Whether both are the same day and minute on this computer's clock, as [`tells`] names them.
pub(crate) fn same_minute(a: OffsetDateTime, b: OffsetDateTime) -> bool {
    let named = |t: OffsetDateTime| (crate::cli::local(t).date(), local_hh_mm(t));
    named(a) == named(b)
}

/// How one question stands, for its person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tells {
    /// The request's ID, and the question's.
    pub id: String,
    pub question: String,
    pub what: Stands,
    pub project: String,
    /// Whose project it is.
    pub name: String,
    pub text: Option<String>,
    pub asked: Option<OffsetDateTime>,
    pub until: Option<OffsetDateTime>,
    pub says: Option<Says>,
    /// The answer came just now, while this inbox was open.
    pub came: Option<OffsetDateTime>,
    /// The relay could not be reached for it.
    pub unreached: bool,
    /// It goes within seconds, as far as is known. If not, that is said then.
    pub sending: bool,
    /// Why the connection is no longer good, if that is known.
    pub why: Option<Why>,
}

enum At {
    Question,
    Words(String),
    Yes(Question),
}

/// The questions up to the yes.
pub struct Asks {
    line: Line,
    at: At,
}

pub enum Next {
    /// `fresh`: a yes or no, so what was typed before it was shown is no answer to it.
    Ask {
        text: String,
        fresh: bool,
    },
    Send {
        id: String,
        question: Question,
    },
    Stop(String),
}

fn ask(text: impl AsRef<str>, fresh: bool) -> Next {
    let text = fit(text.as_ref());
    Next::Ask { text, fresh }
}

fn too_long() -> Next {
    ask(
        format!(
            "A question is one line of at most {MAX_TEXT} characters.\nAsk it in other words, or \
             press Return to stop:"
        ),
        false,
    )
}

const STOPPED: &str = "Nothing was asked.";

impl Asks {
    /// `typed`: the question, if it was typed with the command.
    pub fn start(line: Line, typed: &str, now: OffsetDateTime) -> (Asks, Next) {
        let project = inert_text(&line.project);
        let mut asks = Asks {
            line,
            at: At::Question,
        };
        let next = match typed.trim() {
            "" => ask(
                format!(
                    "What would you like to know from {project}?\nIn your own words, or Return to \
                     stop:"
                ),
                false,
            ),
            typed => asks.answer(typed, now),
        };
        (asks, next)
    }

    pub fn answer(&mut self, typed: &str, now: OffsetDateTime) -> Next {
        let typed = &plain_spaces(typed);
        let typed = typed.trim();
        match std::mem::replace(&mut self.at, At::Question) {
            At::Question if typed.is_empty() => Next::Stop(STOPPED.into()),
            At::Question if !text_fits(typed) => too_long(),
            At::Question => {
                self.at = At::Words(typed.to_owned());
                ask(OTHER_WORDS, false)
            }
            At::Words(text) => {
                let text = match typed {
                    "" => text,
                    more => format!("{text} ({more})"),
                };
                let Ok(question) = Question::ask(&text, now) else {
                    return too_long();
                };
                let shown = format!(
                    "Your question to {}, shared by {}:\n{}Ask only what you could publish. Put \
                     nothing confidential in your questions.\nSend it? [y = send / Return = no]",
                    inert_text(&self.line.project),
                    self.line.name,
                    marked(question.text())
                );
                self.at = At::Yes(question);
                ask(shown, true)
            }
            At::Yes(question) if yes(typed) => Next::Send {
                id: self.line.id.clone(),
                question,
            },
            At::Yes(_) => Next::Stop("Nothing was sent.".into()),
        }
    }
}

/// The start of the next day by which questions are counted.
fn next_day(now: OffsetDateTime) -> OffsetDateTime {
    let today = now
        .to_offset(time::UtcOffset::UTC)
        .replace_time(time::Time::MIDNIGHT);
    today + time::Duration::days(1)
}

/// Why this inbox does not send it.
pub fn not(line: &Line, why: NotAsked, typed: bool, now: OffsetDateTime) -> String {
    let project = inert_text(&line.project);
    let one = if typed {
        "This one was not sent."
    } else {
        STOPPED
    };
    fit(&match why {
        NotAsked::Day => format!(
            "You have used the {A_DAY} questions for this day on {project}.\n{one} \
             A new count starts {}.",
            local_exact(next_day(now), now)
        ),
        NotAsked::Open => format!(
            "{AT_ONCE} of your questions to {project} are still open. {one}\nWhen some of them \
             are answered or have ended, you can try again."
        ),
        NotAsked::Ended | NotAsked::Known => format!("That took too long. {one}"),
        NotAsked::Left => format!(
            "Not sent: the relay shows that {name}'s account is no longer part of the connection \
             for {project}. This question isn't kept. Ask {name} another way whether they ended it.",
            name = line.name
        ),
    })
}

/// The same name several times: complete commands.
pub fn which(lines: &[Line]) -> String {
    let mut text = "Which one do you want to ask?\n".to_owned();
    for line in lines {
        let project = inert_text(&line.project);
        text.push_str(&format!("  ask {project} from {}\n", line.name));
    }
    text + STOPPED
}

/// The name is a contact's and a project's: a complete command for each.
/// `word`: as it was typed, which is how the contact is called. A project's name can differ
/// from it in its capitals.
pub fn both(word: &str, lines: &[Line]) -> String {
    let word = inert_text(word);
    let mut text = fit(&format!(
        "{word} means a contact and a project here. {STOPPED}\nTo ask the contact:\n  ask {word} \
         --project general <question>\nTo ask the project:\n"
    ));
    for line in lines {
        text.push_str(&format!(
            "  ask {} from {}\n",
            inert_text(&line.project),
            line.name
        ));
    }
    text.trim_end().to_owned()
}

pub fn waits(line: &Line) -> String {
    fit(&format!(
        "You are not connected to {} yet. {STOPPED}",
        inert_text(&line.project)
    ))
}

/// Why a question never left, as far as it is known, and what is left to do.
fn not_sent(name: &str, why: Option<Why>) -> String {
    match why {
        Some(Why::Device) => format!(
            "{name}'s device or key is not the one you connected to. Call {name} on a number you \
             already had."
        ),
        Some(Why::Room) => {
            format!("The room for this connection changed. If it matters, ask {name} in your chat.")
        }
        None | Some(Why::Replaced) => {
            format!("A last check before sending failed. If it matters, ask {name} in your chat.")
        }
    }
}

/// How a question stands, or what came for it.
pub fn tells(t: &Tells, now: OffsetDateTime) -> String {
    tells_which(t, None, now)
}

/// [`tells`], where one that ended is named as the how-many-th (`place`) of its minute:
/// [`super::asking::Asking::place`].
pub(crate) fn tells_which(t: &Tells, place: Option<usize>, now: OffsetDateTime) -> String {
    // The window can put a mark of two characters before it.
    let text = fit(&format!("* {}", tells_text(t, place, now)));
    text[2..].to_owned()
}

fn tells_text(t: &Tells, place: Option<usize>, now: OffsetDateTime) -> String {
    let (project, name) = (inert_text(&t.project), &t.name);
    let text = t.text.as_deref().map(marked).unwrap_or_default();
    let until = t.until.map(|u| local_exact(u, now)).unwrap_or_default();
    match (t.what, &t.says) {
        (Stands::Answered | Stands::Late, Some(says)) => {
            let head = match (t.what, t.asked) {
                (Stands::Late, _) => {
                    format!(
                    "An answer from {project} came after its question had ended. Your inbox no \
                     longer has the question:"
                )
                }
                (_, Some(asked)) if t.came.is_some_and(|came| came >= asked) => {
                    let after = took(t.came.unwrap_or(asked) - asked);
                    format!("You asked {project}:\n{text}Answered, {after} after you asked:")
                }
                _ => format!("You asked {project}:\n{text}The answer:"),
            };
            format!("{head}\n{}", said(says, name))
        }
        (Stands::Sent, _) => {
            format!(
            "The relay has your question to {project}. It can reach {name} once their inbox is \
             running and online. Your question ends {until}. If {name} answers, it appears here."
        )
        }
        (Stands::Unknown | Stands::Handed, _) => {
            format!(
            "Your question to {project} may have been sent. Your inbox is checking, and tells you \
             if it finds out. It is not sent again by itself. If an answer comes, it appears here."
        )
        }
        (Stands::Ready, _) => {
            if t.sending {
                return "Sending…".to_owned();
            }
            let why = match t.unreached {
                true => "Not sent yet: the relay can't be reached.",
                false => "Not sent yet: your inbox can't send it now.",
            };
            format!(
                "{why} It keeps trying to send your question to {project}, while it is open. \
                 Your question ends {until}."
            )
        }
        (Stands::NotTaken, _) => {
            let why = format!(
                "The limit of {A_DAY} questions a day or {AT_ONCE} waiting was reached. {name} \
                 doesn't see this one, and it won't be answered. You can try again later."
            );
            format!("{name}'s inbox did not take this question about {project}:\n{text}{why}")
        }
        (Stands::Withdrawn, _) => format!(
            "Your question to {project} was not sent:\n{text}{}",
            not_sent(name, t.why)
        ),
        (Stands::Over(_) | Stands::Answered | Stands::Late, _) => {
            // Its words are gone: when it was asked tells which it was.
            let asked = t
                .asked
                .map(|at| format!(" of {}, {}", day(crate::cli::local(at)), local_hh_mm(at)));
            let asked = asked.unwrap_or_default();
            let which = match place {
                None => "question".to_owned(),
                Some(1) => "first question".to_owned(),
                Some(2) => "second question".to_owned(),
                Some(3) => "third question".to_owned(),
                Some(n) => format!("question {n}"),
            };
            let end = match t.what {
                Stands::Over(How::NotSent | How::Withdrawn) => "It was not sent.",
                Stands::Over(How::Unknown) => "It may have been sent. No answer arrived.",
                // The relay had it. Whether the other person ever saw it is not known here.
                Stands::Over(How::Sent) => {
                    &format!("No answer arrived. {name} may not have seen your question.")
                }
                _ => "No answer arrived.",
            };
            let chat = match t.what {
                Stands::Over(How::NotSent | How::Withdrawn) => String::new(),
                _ => format!("\nOr ask {name} in your chat."),
            };
            format!(
                "Your {which} to {project}{asked}, has ended. {end}\nTo ask again:\n  ask \
                 {project}{chat}"
            )
        }
    }
}

/// How long something took, in the largest whole unit.
fn took(t: time::Duration) -> String {
    let (n, unit) = match t.whole_minutes() {
        ..1 => return "less than a minute".into(),
        m @ 1..120 => (m, "minute"),
        m @ 120..2880 => (m / 60, "hour"),
        m => (m / 1440, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn said(says: &Says, name: &str) -> String {
    match says {
        Says::Quote { copied, passages } => {
            let copied = super::link::read_moment(copied)
                .map(super::reply::copied_on)
                .unwrap_or_default();
            let one = |q: &super::answer::Quote| {
                let (path, place) = (inert_text(&q.path), lines(q.first, q.last));
                format!(
                    "{}   from {path}, {place}, copied {copied}\n",
                    marked(&q.text)
                )
            };
            let all: String = passages.iter().map(one).collect();
            all.trim_end_matches('\n').to_owned()
        }
        Says::Line { text } => format!("{}   written by {name}, not from the files", marked(text)),
        Says::NothingShared {} => format!(
            "   Nothing in what {name} shared answers this.\n{}",
            fit(&format!(
                "Your question arrived and {name} looked. Ask them in your chat, or try another \
                 one."
            ))
        ),
        Says::NoAnswer {} => format!("   {name} sent no answer to this one."),
    }
}
