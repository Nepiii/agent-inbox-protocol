//! The questions to the person who was sent a link, up to the one yes (design-ux's screens A4
//! and A5; Decision 017). Pure: until [`Next::Use`] nothing was saved, used or sent, and the
//! relay has heard nothing.

use time::OffsetDateTime;

use super::attempt::Unfit;
use super::connect::{text_fits, Question, MAX_TEXT};
use super::digits::fit;
use super::link::Link;
use crate::cli::inert_text;

/// The account the request comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// Made after the yes, with this user ID.
    New(String),
    /// The inbox has it already.
    Kept(String),
}

/// A contact the link's owner is already, and a project connected with them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beside {
    pub name: String,
    pub project: Option<String>,
}

enum Step {
    /// Whether the link came from the person it names.
    Sender,
    Question,
    /// Other words for the question, to be added to it.
    Words(String),
    Yes(Option<Question>),
}

/// One link's questions. Its text is not kept, and nothing here prints the link.
pub struct Using {
    link: Link,
    account: Account,
    step: Step,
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
        Unfit::Here => format!(
            "This link was used here before, and each works only once.\nAsk {from} for a new one."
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

fn yes(line: &str) -> bool {
    matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES")
}

impl Using {
    /// The first question. The link fits this inbox.
    pub fn start(link: Link, account: Account, beside: Option<&Beside>) -> (Using, String) {
        let (project, from) = (inert_text(link.project()), inert_text(link.from()));
        let head = format!("{project}, shared by {from}\n(names typed by whoever made the link)");
        let about = match (beside, &account) {
            (Some(b), _) => {
                let owner = inert_text(link.owner());
                let beside = match &b.project {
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
                        "To carry them you get an account on {}. It is made at the end, when you \
                         have said yes to everything.",
                        relay_name(&link)
                    ),
                    Account::Kept(_) => {
                        "You keep the account you have. No new one is made.".to_owned()
                    }
                };
                format!(
                    "You can ask it up to 20 questions a day. Your coding agent can ask, too, \
                     only if you allow it later. {} can read every question. {made} Your inbox \
                     encrypts questions and answers before sending them. The relay still sees \
                     which accounts write to each other, when, and how much.",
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
            link,
            account,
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
            Step::Sender if yes(line) => Next::Known,
            Step::Sender => Next::Stop(fit(&format!(
                "Stopped. This inbox hasn't used the link, and nobody was told.\nAsk {} another \
                 way whether they sent it.",
                inert_text(self.link.from())
            ))),
            Step::Question => match line.trim() {
                "" => {
                    self.step = Step::Yes(None);
                    ask(self.summary(None), true)
                }
                text if !text_fits(text) => ask(self.too_long(), false),
                text => {
                    self.step = Step::Words(text.to_owned());
                    ask(
                        fit(
                            "Would the project say it another way? Like \"log in\": sign in, \
                             auth, session.\nAdd a few words, or press Return to skip:",
                        ),
                        false,
                    )
                }
            },
            Step::Words(text) => {
                let text = match line.trim() {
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
                question,
            },
            Step::Yes(_) => Next::Stop(fit(
                "Stopped. Nothing was made or sent, and this inbox hasn't used the link.\nYou can \
                 paste it again until its last day.",
            )),
        }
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
            "This is what your yes does:\n\n  Relay      {}\n{account}\n  Project    {project}\n  \
             Shared by  {from} ({})\n",
            inert_text(self.link.relay()),
            inert_text(self.link.owner()),
        );
        if let Some(question) = question {
            text.push_str(&format!(
                "\nYour question:\n{}\n\nAsk only what you could publish. Put nothing \
                 confidential in your questions, including those your agent sends. This one \
                 reaches {from}'s computer before the digits are compared.\n",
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
fn capital(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The digits, once the relay has the request. `ends`: when the question ends, in words.
pub fn waiting(project: &str, from: &str, digits: &str, ends: Option<&str>) -> String {
    let (project, from) = (inert_text(project), inert_text(from));
    let mut text = format!(
        "The relay has your request.\nSend this to {from}, in the chat where you got the link:\n  \
         {project}: {digits}\n\nNot connected yet: {from} types them when they next open their \
         inbox."
    );
    if let Some(ends) = ends {
        text.push_str(&format!("\nYour question ends {ends}."));
    }
    fit(&text)
}

/// The request is saved, and the relay may or may not have it.
pub fn unsent(from: &str) -> String {
    fit(&format!(
        "I don't know yet whether the relay has your request to connect to {}. Keep this inbox \
         running. It tries again by itself, and shows the 4 digits when the relay has it.",
        inert_text(from)
    ))
}

#[cfg(test)]
#[path = "using_tests.rs"]
mod tests;
