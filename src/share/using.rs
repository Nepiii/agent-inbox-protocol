//! The questions to the person who was sent a link, up to the one yes (design-ux's screens A4
//! and A5; Decision 017). Pure: until [`Next::Use`] nothing was saved, used or sent, and the
//! relay has heard nothing.

use time::OffsetDateTime;

use super::acts::Row;
use super::attempt::{Leaving, Line, Unfit};
use super::connect::{text_fits, Question, MAX_TEXT};
use super::digits::{fit, fit_news};
use super::link::{name_fits, Link, PREFIX};
use super::record::same_project;
use super::talk::is_word;
use crate::cli::{inert_text, plain_spaces};

/// The account the request comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// Made after the yes, with this user ID.
    New(String),
    /// The inbox has it already.
    Kept(String),
}

/// A contact the link's owner is already, and the projects with them, as they are called here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beside {
    pub name: String,
    pub projects: Vec<String>,
    /// Those of them that a command ends, and nothing else with it: the project and that command.
    pub ends: Vec<(String, String)>,
}

enum Step {
    /// Whether the link came from the person it names.
    Sender,
    /// Another name for the project, as one with this person has it already.
    Name,
    Question,
    /// Other words for the question, to be added to it.
    Words(String),
    Yes(Option<Question>),
}

/// One link's questions. Its text is not kept, and nothing here prints the link.
pub struct Using {
    link: Link,
    account: Account,
    beside: Option<Beside>,
    /// What the project is called here.
    called: String,
    step: Step,
    /// Whether a Return alone was asked about once.
    asked: bool,
}

pub enum Next {
    /// To be asked; the answer goes to [`Using::answer`]. `fresh`: a yes or no, so what was
    /// typed before it was shown is no answer to it.
    Ask { text: String, fresh: bool },
    /// The person says that the link came from who it names. In `setup` the passphrase is
    /// asked for here; [`Using::question`] goes on.
    Known,
    /// Nothing was used.
    Stop(String),
    /// The one yes.
    Use {
        link: Box<Link>,
        called: String,
        question: Option<Question>,
    },
}

/// Why a link is not used, for the person who pasted it.
pub fn unfit(link: &Link, why: &Unfit) -> String {
    let from = inert_text(link.from());
    let unused = "This inbox hasn't used the link.";
    fit(&match why {
        Unfit::Own => format!("This is a link you made yourself. {unused}"),
        Unfit::Late => format!("This link has ended. {unused} Ask {from} for a new one."),
        Unfit::OtherRelay => format!(
            "This link is for another relay: {}.\nThis inbox has its account on another one. \
             {unused} To use it, make a second inbox with  setup  in a folder of its own.",
            inert_text(link.relay())
        ),
        Unfit::Here { over: false } => {
            "You used this link here already. To see where it stands:  links".to_owned()
        }
        Unfit::Here { over: true } => {
            format!("You used this link here already. Ask {from} for a new one.")
        }
        Unfit::Taken(called, name) => format!(
            "You already have a {} with {name}. {unused} Paste it again, and type another name.",
            inert_text(called)
        ),
        Unfit::NotThisInbox => format!(
            "This link is for an inbox that is connected to {from} already, and this one isn't. \
             {unused}\nOpen the inbox you used before, or ask {from} for a link for a new contact."
        ),
        Unfit::Coded(name) => format!(
            "This link names the account of {name}, who is your contact by codes. In this version \
             the same contact can't also share a project by a link. {unused}"
        ),
        Unfit::Changed(name) => format!(
            "This link names {name}'s account with another device or key. {unused}\nAsk {name} \
             another way whether something changed."
        ),
    })
}

pub(super) fn yes(line: &str) -> bool {
    matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES")
}

impl Using {
    /// The first question. The link fits this inbox.
    pub fn start(link: Link, account: Account, beside: Option<Beside>) -> (Using, String) {
        let (project, from) = (inert_text(link.project()), inert_text(link.from()));
        let head = format!("{project}, shared by {from}\n(names typed by whoever made the link)");
        let about = match (&beside, &account) {
            (Some(b), _) => {
                let owner = inert_text(link.owner());
                let beside = match b.projects.first() {
                    Some(p) => format!(
                        "This link names the same account as {}: {owner}. {project} comes beside \
                         it.",
                        inert_text(p)
                    ),
                    None => format!("This link names the account of {}: {owner}.", b.name),
                };
                format!("{beside} You keep the account you have. No new one is made.")
            }
            (None, account) => {
                let made = match account {
                    Account::New(_) => format!(
                        "For this you get an account on {}. It is made at the end, when you \
                         have said yes to everything.",
                        relay_name(&link)
                    ),
                    Account::Kept(_) => {
                        "You keep the account you have. No new one is made.".to_owned()
                    }
                };
                format!(
                    "You can ask it up to {} questions a day. {} can read every question. No answer \
                     comes without {from}'s yes. \
                     {made} Your inbox encrypts your questions before \
                     sending. The relay still sees which accounts write to each other, when, \
                     and how much.",
                    super::waiting::A_DAY,
                    capital(&from)
                )
            }
        };
        let text = fit(&format!(
            "{head}\n\n{about}\n\nDid {from} send you this link, in a chat where you know it is \
             {from}?\nNot sure? Press Return, and ask {from} another way. This inbox hasn't used \
             the link.\nGo on? [y = yes / Return = stop]"
        ));
        let using = Using {
            account,
            called: link.project().to_owned(),
            beside,
            link,
            asked: false,
            step: Step::Sender,
        };
        (using, text)
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// The question about a first question.
    pub fn question(&self) -> String {
        fit(
            "What would you like to know first? It goes along with your request.\nIn your own \
             words, or Return to skip:",
        )
    }

    pub fn answer(&mut self, line: &str, now: OffsetDateTime) -> Next {
        let ask = |text: String, fresh| Next::Ask { text, fresh };
        match std::mem::replace(&mut self.step, Step::Question) {
            Step::Sender if yes(line) => match self.unusable(&self.called) {
                Some(why) => {
                    self.step = Step::Name;
                    ask(why, false)
                }
                None => Next::Known,
            },
            Step::Name => {
                let name = line.trim();
                if name.is_empty() {
                    return Next::Stop(self.stopped());
                }
                self.step = Step::Name;
                if let Some(why) = self.unusable(name) {
                    return ask(why, false);
                }
                (self.called, self.step) = (name.to_owned(), Step::Question);
                Next::Known
            }
            // The paste ends by itself, and Return is pressed after it out of habit.
            Step::Sender if line.trim().is_empty() && !std::mem::replace(&mut self.asked, true) => {
                self.step = Step::Sender;
                ask(
                    format!("{ONLY_RETURN}\nGo on? [y = yes / Return = stop]"),
                    true,
                )
            }
            Step::Sender => Next::Stop(fit(&format!(
                "Stopped. This inbox hasn't used the link, and nobody was told.\nAsk {} another \
                 way whether they sent it.",
                inert_text(self.link.from())
            ))),
            Step::Question => match plain_spaces(line).trim() {
                "" => {
                    self.step = Step::Yes(None);
                    ask(self.summary(None), true)
                }
                text if !text_fits(text) => ask(self.too_long(), false),
                text => {
                    self.step = Step::Words(text.to_owned());
                    ask(fit(OTHER_WORDS), false)
                }
            },
            Step::Words(text) => {
                let text = match plain_spaces(line).trim() {
                    "" => text,
                    more => format!("{text} ({more})"),
                };
                match Question::ask(&text, now) {
                    Ok(question) => {
                        let shown = self.summary(Some(&question));
                        self.step = Step::Yes(Some(question));
                        ask(shown, true)
                    }
                    Err(_) => ask(self.too_long(), false),
                }
            }
            Step::Yes(question) if yes(line) => Next::Use {
                link: Box::new(self.link.clone()),
                called: self.called.clone(),
                question,
            },
            Step::Yes(_) => Next::Stop(self.stopped()),
        }
    }

    fn stopped(&self) -> String {
        fit(&format!(
            "Stopped. Nothing was made or sent, and this inbox hasn't used the link.\nYou can \
             paste it again before the time in {}'s message.",
            inert_text(self.link.from())
        ))
    }

    /// The contact who has a project of this name here already.
    fn taken(&self, name: &str) -> Option<String> {
        let beside = self.beside.as_ref()?;
        let has = beside.projects.iter().any(|p| same_project(p, name));
        has.then(|| beside.name.clone())
    }

    /// Why the project can't be called this here, and the question for another name: every
    /// command takes it as one word.
    fn unusable(&self, name: &str) -> Option<String> {
        if !is_word(name) || !name_fits(name) {
            return Some(fit(
                "A name is one word: letters, digits, - or _.\nType a name for this project, or \
                 press Return to stop:",
            ));
        }
        let person = self.taken(name)?;
        // As it is called here: the link may write it another way.
        let ends = self.beside.iter().flat_map(|b| &b.ends);
        let ended = ends.into_iter().find(|(p, _)| same_project(p, name));
        let ended = ended.map(|(_, stop)| {
            format!(
                "\nIf you know {person} ended that one: press Return, then type\n  {}\nAfter \
                 that type  connect  and paste the link again.",
                inert_text(stop)
            )
        });
        Some(fit(&format!(
            "You already have a {name} with {person}.{}\nType another name for this one, or \
             press Return to stop:",
            ended.unwrap_or_default()
        )))
    }

    fn too_long(&self) -> String {
        fit(&format!(
            "A question is one line of at most {MAX_TEXT} characters.\nAsk it in other words, or \
             press Return to skip:"
        ))
    }

    /// Everything the yes does, on one screen.
    fn summary(&self, question: Option<&Question>) -> String {
        let (project, from) = (
            inert_text(self.link.project()),
            inert_text(self.link.from()),
        );
        let called = match &self.called {
            same if same == self.link.project() => String::new(),
            other => format!(", called {} here", inert_text(other)),
        };
        // Long values stand whole on lines of their own: a line that starts with two spaces is
        // not broken.
        let account = match &self.account {
            Account::New(id) => {
                format!("  Account    a new one is made for you there:\n             {id}")
            }
            Account::Kept(id) => {
                format!("  Account    you keep the one you have:\n             {id}")
            }
        };
        let mut text = format!(
            "This is what your yes does:\n\n  Relay      {}\n{account}\n  Project    {project}{called}\n  \
             Shared by  {from} ({})\n",
            inert_text(self.link.relay()),
            inert_text(self.link.owner()),
        );
        if let Some(question) = question {
            text.push_str(&format!(
                "\nYour question:\n{}\n\nAsk only what you could publish. Put nothing \
                 confidential in your questions. This one \
                 can reach {from}'s computer before the digits are compared.\n",
                inert_text(question.text())
            ));
        }
        text.push_str(&format!(
            "\nYou then get 4 digits to send to {from}. They help catch a mix-up. They do not \
             prove who you are. We'll ask to connect. You're connected only when {from}'s inbox \
             confirms it.\nDo it? [y = yes / Return = no]"
        ));
        fit(&text)
    }
}

/// The relay's name without the scheme.
fn relay_name(link: &Link) -> String {
    let relay = link.relay();
    inert_text(relay.split_once("://").map_or(relay, |(_, name)| name))
}

/// A name at the start of a sentence.
pub(super) fn capital(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Offered after a question, as a plain word search over the files finds its answer.
pub(super) const OTHER_WORDS: &str =
    "Would the project say it another way? Like \"log in\": sign in, \
                                      auth, session.\nAdd a few words, or press Return to skip:";

/// What is asked before the paste.
pub const ASK: &str = "Paste the link you were sent. It is not shown.\n\
                       Never give a link to an agent.\n\
                       Paste it here (only Return = stop):";

/// A Return alone where one may have been pressed out of habit, after a paste.
pub const ONLY_RETURN: &str = "That was only Return: nothing is decided yet.";

pub const NOT_WHOLE: &str = "This is not a whole link. Nothing was used.\n\
                             Copy it again, from AIP1-LINK to its last character.";

/// The link in what was pasted: alone, or once in the message it came with.
pub fn read(pasted: &[u8], development: bool) -> Option<Link> {
    let text = std::str::from_utf8(pasted).ok()?;
    let mut links = text.split_whitespace().filter(|w| w.starts_with(PREFIX));
    match (links.next(), links.next()) {
        (Some(link), None) => Link::read(link, development).ok(),
        _ => None,
    }
}

/// How wide this is on a line below a project's name.
fn below(text: &str) -> usize {
    4 + text.chars().count()
}

/// The parts of what is said of a project, with commas between them. One that has no room goes
/// whole to the next line.
fn in_row(parts: impl Iterator<Item = String>) -> String {
    let mut text = String::new();
    for part in parts {
        let last = text.lines().last().unwrap_or_default().trim_start();
        text = match last {
            "" => part,
            last if below(&format!("{last}, {part}")) <= super::digits::WIDE => {
                format!("{text}, {part}")
            }
            _ => format!("{text},\n    {part}"),
        };
    }
    text
}

/// The relay showed that this contact's account left the connection, and does not show it now.
/// Told after a mark.
pub fn missing(project: &str, name: &str) -> String {
    let project = inert_text(project);
    fit(&format!(
        "Nothing is sent or received for any contact right now.\n\
         The relay showed that {name}'s account left the connection for {project}. Your \
         inbox can't confirm that in this connection's history yet. It waits until this is clear, and \
         keeps trying. What waits can expire.\n\
         To go on without this connection:\n  stop {project} from {name}\n\
         Answers still on the way there may then be lost. Your other connections stay."
    ))
}

/// What others share with this inbox, for the list.
pub fn list(mine: &[Line]) -> String {
    let mut text = String::new();
    let mut last = None;
    for line in mine {
        let (project, name) = (inert_text(&line.project), &line.name);
        if last != Some(&line.owner) {
            let how = if line.linked {
                "linked, not verified"
            } else {
                "not connected yet"
            };
            text.push_str(&format!(
                "\nFrom {name} ({}), {how}\n",
                inert_text(&line.owner)
            ));
            last = Some(&line.owner);
        }
        let state = match (&line.digits, line.connected) {
            _ if line.leaving == Some(Leaving::Missing) => {
                "waits until the relay's history is clear".to_owned()
            }
            _ if line.leaving == Some(Leaving::Ending) => {
                format!("ending: the relay shows that {name}'s account has left")
            }
            (_, true) => {
                let waits = match line.open {
                    0 => None,
                    1 => Some("1 question not answered yet".to_owned()),
                    n => Some(format!("{n} questions not answered yet")),
                };
                let today = match line.today {
                    0 => None,
                    n => Some(format!("{n} of {} asked today", super::waiting::A_DAY)),
                };
                in_row(
                    ["connected".to_owned()]
                        .into_iter()
                        .chain(waits)
                        .chain(today),
                )
            }
            (Some(digits), _) => {
                // The link's own end.
                let until = line.until.map(crate::cli::local_end);
                let until = until.map(|at| format!("until {at}"));
                let state = in_row([format!("waits for {name}")].into_iter().chain(until));
                if line.theirs == line.project {
                    format!("{state}\n    Your 4 digits: {digits}")
                } else {
                    // To be sent under the name its owner knows: whole, so that it can be copied.
                    let send = format!("{}: {digits}", inert_text(&line.theirs));
                    let whole = format!("Send {name}:  {send}");
                    match below(&whole) <= super::digits::WIDE {
                        true => format!("{state}\n    {whole}"),
                        false => format!("{state}\n    Send {name}:\n      {send}"),
                    }
                }
            }
            (None, _) if line.unsent => "the relay may not have your request yet".to_owned(),
            (None, _) => "not connected yet".to_owned(),
        };
        // A name that leaves no room stands alone, and the rest below it.
        let first = state.lines().next().unwrap_or_default();
        let row = format!("  {project}    {first}");
        let gap = match row.chars().count() <= super::digits::WIDE {
            true => "    ",
            false => "\n    ",
        };
        text.push_str(&format!("  {project}{gap}{state}\n"));
    }
    text
}

/// The same name both ways, or several times: complete commands, one for each.
pub fn which(rows: &[Row], mine: &[Line]) -> String {
    let project = mine.first().map(|l| inert_text(&l.project));
    let count = rows.len() + mine.len();
    let count = if count == 2 {
        "two".to_owned()
    } else {
        count.to_string()
    };
    let mut lines = Vec::new();
    for row in rows {
        let whom = &row.whom;
        lines.push((
            format!("  stop {} with {whom}", row.project),
            format!("you share it with {whom}"),
        ));
    }
    for line in mine {
        let name = &line.name;
        lines.push((
            format!("  stop {} from {name}", inert_text(&line.project)),
            format!("{name} shares it with you"),
        ));
    }
    let wide = lines.iter().map(|(c, _)| c.chars().count()).max();
    let wide = wide.unwrap_or_default();
    let mut text = format!(
        "There are {count} called {}. Which one do you mean?\n",
        project.unwrap_or_default()
    );
    for (command, what) in lines {
        text.push_str(&format!("{command:<wide$}    {what}\n"));
    }
    text + "Nothing was ended."
}

/// Whether to end it.
pub fn leaving(line: &Line) -> String {
    let (project, name) = (inert_text(&line.project), &line.name);
    fit(&if line.connected {
        format!(
            "End your connection to {project}, shared by {name}? You can't ask it any more. \
             You will not see answers to questions you already sent.\nTo connect again \
             you need a new link from {name}.\n[y = yes / Return = keep]"
        )
    } else {
        format!(
            "Give up your request to connect to {project}? It stops here. What was already sent \
             may still reach {name}. To try again you need a new link from {name}.\n[y = yes / Return = keep]"
        )
    })
}

pub fn left(line: &Line) -> String {
    let (project, name) = (inert_text(&line.project), &line.name);
    let what = if line.connected {
        format!("You are no longer connected to {project}.")
    } else {
        let question = super::joining::question_ended(line.asks);
        format!("Your request to connect to {project} has ended.{question}")
    };
    fit(&format!(
        "{what} No message goes to {name} about this: if {name} should know, tell them yourself."
    ))
}

/// [`waiting`] for one that is waited for: with the name its owner knows, and with the end of
/// the question that is kept for it.
pub fn to_send(line: &Line) -> Option<String> {
    let ends = line
        .question_until
        .map(|u| crate::cli::local_exact(u, OffsetDateTime::now_utc()));
    let digits = line.digits.as_ref()?;
    Some(waiting(&line.theirs, &line.from, digits, ends.as_deref()))
}

/// The digits, once the relay has the request. `ends`: when the question ends, in words.
pub fn waiting(project: &str, from: &str, digits: &str, ends: Option<&str>) -> String {
    let (project, from) = (inert_text(project), inert_text(from));
    let mut text = format!(
        "The relay has your request.\nSend this to {from}, in the chat where you got the link:\n  \
         {project}: {digits}\n\nNot connected yet: {from} types them when they next open their \
         inbox.\nStill not connected a day after you sent them? Call {from} on a number you \
         already had."
    );
    if let Some(ends) = ends {
        text.push_str(&format!("\nYour question ends {ends}."));
    }
    fit_news(&text)
}

/// `setup`'s first question.
pub const ASK_FIRST: &str =
    "Were you sent a link? Paste it here (it is not shown).\nNo link: press Return.\n";

/// The same, when the first link could not make the account.
pub const ASK_NEW: &str =
    "If you have a new link, paste it here (it is not shown).\nNot yet: press Return.\n";

/// No answer settled it yet. `away`: no complete one came.
pub fn not_known(away: bool) -> String {
    fit(if away {
        "I couldn't get a complete reply from the relay, so I don't know yet whether your account \
         was made. Keep this inbox running. It checks again by itself."
    } else {
        "I don't know yet whether your account was made. Keep this inbox running. It can check \
         again when the relay answers."
    })
}

/// The relay does not take the invitation in the link, and the account is not there.
pub const NO_ACCOUNT: &str =
    "This link can't make an account. Ask the person who sent it for a new one.";

pub fn ask_for_another(reopen: &str) -> String {
    format!("No account was made with the link.\nWhen you have a new one, open your inbox again:\n{reopen}")
}

/// The account is there.
pub fn made(dir: &std::path::Path) -> String {
    fit(&format!(
        "Your account is made. To open your inbox again on this computer you need your \
         passphrase, and this folder:\n  {}\nKeep the passphrase safe.\nIf you forget it, Agent \
         Inbox can't recover it for you.",
        inert_text(&dir.to_string_lossy())
    ))
}

/// The request is saved, and the relay may or may not have it.
pub fn unsent(line: &Line) -> String {
    let (project, from) = (inert_text(&line.theirs), inert_text(&line.from));
    if line.unreached {
        return fit(&format!(
            "I couldn't get a complete reply from the relay, so I don't know yet whether it has \
             your request to connect to {project}, shared by {from}. Keep this inbox running. It tries again by \
             itself. If the relay accepts the request in time, you will see the 4 digits."
        ));
    }
    fit(&format!(
        "I don't know yet whether the relay has your request to connect to {}. Keep this inbox \
         running. It tries again by itself, and shows the 4 digits when the relay has it.",
        from
    ))
}

#[cfg(test)]
#[path = "using_tests.rs"]
mod tests;
