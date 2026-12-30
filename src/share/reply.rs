//! The owner's side of one question: the places that may answer it, what is picked or written,
//! and the exact text before the yes (Decision 017, "An answer is a quote"). It asks and is
//! answered in text, so it knows no terminal; it sends nothing and records nothing. The search
//! only lists places: what is said is the owner's choice each time, and the choices are the same
//! whether something was found or not.

use time::OffsetDateTime;

use super::answer::{copied, line_fits, Answer, NoQuote, Quote, Says, MOST_LINE, MOST_PASSAGES};
use super::connect::Question;
use super::search::{Index, Passage};
use super::snapshot::Snapshot;
use super::talk::day;
use crate::cli::inert_text;

/// The most lines of one place in the list. The whole of it is shown before the yes.
const PREVIEW: usize = 12;

const MENU: &str = "[numbers = pick / words = search again / n = nothing here answers this\n \
                    / w = write one line yourself / x = send no answer / Return = later] ";

/// What the screens name.
#[derive(Debug, Clone)]
pub struct About {
    pub project: String,
    /// Who asks.
    pub whom: String,
    /// What they call the owner.
    pub from: String,
    /// When the copy was made, in the owner's own time zone.
    pub made: OffsetDateTime,
    /// Which of the questions that wait this is, and how many there are.
    pub place: (usize, usize),
    /// The two are still being connected: an answer is saved, and until when that lasts.
    pub connecting: Option<Times>,
}

/// The day of a copy is a word about the text, the same for both who read it: in UTC.
pub(crate) fn copied_on(made: OffsetDateTime) -> String {
    format!("{} (UTC)", day(made.to_offset(time::UtcOffset::UTC)))
}

/// The two times of an answer that is given before the two are connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// They have to be connected before this, or it is deleted.
    pub connect: OffsetDateTime,
    /// Connected in time, it can be sent before this.
    pub send: OffsetDateTime,
}

/// What comes after a line.
#[derive(Clone, PartialEq, Eq)]
pub enum Next {
    /// Show this and wait for a line.
    Ask(String),
    /// Show this, whole; only what is typed after that is the answer. A `y` is a yes.
    Confirm(String),
    /// The owner's yes to exactly this, as it was shown.
    Said(Says),
    /// Nothing was decided. The question waits.
    Later,
    /// A picked file of the copy is not what it was. That is so whatever is there by now: the
    /// share ends.
    Changed,
    /// It can't be read now. The question waits.
    Unread,
}

impl std::fmt::Debug for Next {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Next::Ask(_) => "Ask",
            Next::Confirm(_) => "Confirm",
            Next::Said(_) => "Said",
            Next::Later => "Later",
            Next::Changed => "Changed",
            Next::Unread => "Unread",
        })
    }
}

/// Above an answer that may have been meant as the command.
const NOT_STOPPED: &str =
    "Nothing was stopped. This is answer text. To stop sharing, type the stop\ncommand at this \
     prompt instead of y.\n";

enum At {
    Menu,
    Line,
    Yes(Says),
}

pub struct Reply {
    about: About,
    question: Question,
    copy: Snapshot,
    index: Index,
    found: Vec<Passage>,
    at: At,
}

/// Another person's or a file's text, each line marked as quoted.
pub fn marked(text: &str) -> String {
    let lines = text.split_inclusive('\n');
    let line = |l: &str| format!("   | {}\n", inert_text(l.trim_end_matches(['\n', '\r'])));
    lines.map(line).collect()
}

/// The passages of an answer, each with where it is from.
pub(super) fn quoted(passages: &[Quote], made: OffsetDateTime) -> String {
    let one = |q: &Quote| {
        let (path, place) = (inert_text(&q.path), lines(q.first, q.last));
        let text = marked(&q.text);
        format!(
            "{text}   from {path}, {place}, copied {}\n",
            copied_on(made)
        )
    };
    passages.iter().map(one).collect()
}

pub(super) fn lines(first: u32, last: u32) -> String {
    match first == last {
        true => format!("line {first}"),
        false => format!("lines {first}-{last}"),
    }
}

impl Reply {
    /// Starts with the question's own words as the search.
    pub fn start(about: About, question: Question, copy: Snapshot) -> (Reply, Next) {
        let index = Index::new(&copy);
        let mut reply = Reply {
            about,
            question,
            copy,
            index,
            found: Vec::new(),
            at: At::Menu,
        };
        let (at, of) = reply.about.place;
        let place = match of {
            0 | 1 => String::new(),
            _ => format!(" ({at} of {of})"),
        };
        let asks = format!(
            "{} asks{place}:\n{}\n",
            reply.about.whom,
            marked(reply.question.text())
        );
        let words = reply.question.text().to_owned();
        let places = reply.search(&words);
        (reply, Next::Ask(format!("{asks}{places}{MENU}")))
    }

    /// The same question and answer again, to be looked at once more: something changed that the
    /// yes would have been about.
    pub fn again(about: About, question: Question, copy: Snapshot, says: Says) -> (Reply, Next) {
        let (mut reply, _) = Reply::start(about, question, copy);
        let next = reply.confirm(says);
        (reply, next)
    }

    fn search(&mut self, words: &str) -> String {
        let mut found = self.index.find(words, usize::MAX);
        let all = found.len();
        found.truncate(MOST_PASSAGES);
        self.found = found;
        if self.found.is_empty() {
            let files = match self.copy.len() {
                1 => "file".to_owned(),
                n => format!("{n} files"),
            };
            return format!("No passage found in the {files}.\n");
        }
        let shown = self.found.len();
        let others = match all > shown {
            true => "; search with your own words to find others",
            false => "",
        };
        let mut text = format!("Places that may answer it ({shown} of {all} shown{others}):\n");
        for (n, passage) in self.found.iter().enumerate() {
            let path = self.copy.path(passage.entry).unwrap_or_default();
            let place = lines(passage.first, passage.last);
            text.push_str(&format!("  {}  {}, {place}\n", n + 1, inert_text(path)));
            let bytes = self.copy.read(passage.entry, passage.first, passage.last);
            let body = String::from_utf8_lossy(bytes.unwrap_or_default());
            let more = body.lines().count().saturating_sub(PREVIEW);
            let body: String = body.split_inclusive('\n').take(PREVIEW).collect();
            for line in marked(&body).lines() {
                text.push_str(&format!("  {line}\n"));
            }
            if more > 0 {
                let lines = if more == 1 { "line" } else { "lines" };
                text.push_str(&format!(
                    "     ({more} more {lines}, shown before you send)\n"
                ));
            }
        }
        text
    }

    fn menu(&mut self, before: &str) -> Next {
        self.at = At::Menu;
        Next::Ask(format!("{before}{MENU}"))
    }

    /// What the owner typed.
    pub fn line(&mut self, typed: &str) -> Next {
        let typed = typed.trim();
        match std::mem::replace(&mut self.at, At::Menu) {
            At::Yes(says) => match typed {
                "y" | "Y" => Next::Said(says),
                _ if self.about.connecting.is_some() => self.menu("Nothing was saved.\n"),
                _ => self.menu("Nothing was sent.\n"),
            },
            At::Line => self.own(typed),
            At::Menu => match typed {
                "" => Next::Later,
                "n" | "N" => self.confirm(Says::NothingShared {}),
                "x" | "X" => self.confirm(Says::NoAnswer {}),
                "w" | "W" => {
                    self.at = At::Line;
                    Next::Ask(format!(
                        "Your answer, on one line, at most {MOST_LINE} characters:\n  "
                    ))
                }
                _ => match numbers(typed) {
                    Some(picked) => self.pick(&picked),
                    None => {
                        let mut places = self.search(typed);
                        // Said as well when there are places: a command may have been meant.
                        if is_command(typed) {
                            places.push_str(&only_searched(typed));
                        }
                        self.menu(&places)
                    }
                },
            },
        }
    }

    fn own(&mut self, typed: &str) -> Next {
        if typed.is_empty() {
            return self.menu("");
        }
        if !line_fits(typed) {
            self.at = At::Line;
            return Next::Ask(format!(
                "That is not one line of at most {MOST_LINE} characters. \
                 Type it again, or Return to go back:\n  "
            ));
        }
        self.confirm(Says::Line { text: typed.into() })
    }

    fn pick(&mut self, picked: &[usize]) -> Next {
        let most = self.found.len();
        if picked.iter().any(|n| !(1..=most).contains(n)) {
            return self.menu(&match most {
                0 => "There is no place to pick. To search for a number, add a word.\n".to_owned(),
                1 => "There is one place, 1. To search for a number, add a word.\n".to_owned(),
                2 => "Pick 1 or 2. To search for a number, add a word.\n".to_owned(),
                _ => format!("The places are 1 to {most}. To search for a number, add a word.\n"),
            });
        }
        let mut passages: Vec<Quote> = Vec::new();
        for n in picked {
            let place = &self.found[n - 1];
            let path = self.copy.path(place.entry).unwrap_or_default();
            // From the file, checked whole: what is shown now is what the yes is about.
            match Quote::from(&self.copy, path, place.first, place.last) {
                Ok(quote) if passages.contains(&quote) => {}
                Ok(quote) => passages.push(quote),
                Err(NoQuote::Lines) => {
                    return self.menu(&format!("Place {n} is not plain text. Pick another one.\n"))
                }
                Err(NoQuote::Changed) => return Next::Changed,
                Err(NoQuote::Unread) => return Next::Unread,
            }
        }
        let Some(copied) = copied(self.about.made) else {
            return Next::Unread;
        };
        let says = Says::Quote { copied, passages };
        if Answer::new(self.question.id(), says.clone()).is_err() {
            return self.menu(match picked.len() {
                1 => {
                    "That place is too long for one answer. Pick another one, or write one line \
                     yourself (w).\n"
                }
                _ => "Together these places are too long for one answer. Pick fewer.\n",
            });
        }
        self.confirm(says)
    }

    fn confirm(&mut self, says: Says) -> Next {
        let About {
            project,
            whom,
            from,
            made,
            connecting,
            ..
        } = &self.about;
        let from = inert_text(from);
        let only = "this and nothing else";
        let (head, body, end) = match &says {
            Says::Quote { passages, .. } => (only, quoted(passages, *made), ""),
            Says::Line { text } => (
                "",
                match text.split_whitespace().next() {
                    Some("stop") => format!("{NOT_STOPPED}{}", marked(text)),
                    _ => marked(text),
                },
                "Written by you, outside the shared files. Only send what you could publish.\n",
            ),
            Says::NothingShared {} => {
                let text = format!("   Nothing in what {from} shared answers this.\n");
                (only, text, "")
            }
            Says::NoAnswer {} => {
                let text = format!("   {from} sent no answer to this one.\n");
                (only, text, "")
            }
        };
        let head = match head {
            "" => String::new(),
            head => format!(", {head}"),
        };
        self.at = At::Yes(says);
        let ask = match connecting {
            None => "Send it? [y = send / Return = back] ".to_owned(),
            Some(times) => {
                let now = OffsetDateTime::now_utc();
                let connect = crate::cli::local_exact(times.connect, now);
                let send = crate::cli::local_exact(times.send, now);
                let until = if connect == send {
                    format!(
                        "This works until {connect}, on this computer's clock. If {whom} is not \
                         connected by then, or the answer not sent, it is deleted."
                    )
                } else {
                    format!(
                        "{whom} has to be connected by {connect}, on this computer's clock. If \
                         still waiting to connect then, the saved answer is deleted. Once \
                         connected in time, it can be sent until {send}."
                    )
                };
                let still = super::digits::fit(&format!(
                    "{whom} is still connecting. If you say yes, your inbox will try to send this \
                     automatically when the connection is ready, even after a restart.\nUntil \
                     sending starts, you can take it back with:\n  take back {project} {whom}\n\
                     {until}\n"
                ));
                let question = marked(self.question.text());
                format!("It answers:\n{question}\n{still}Save it? [y = yes / Return = back] ")
            }
        };
        Next::Confirm(format!(
            "To {whom}, about {project}{head}:\n{body}{end}{ask}"
        ))
    }

    /// Whether this line is the command `stop`, and not for this screen: it is never searched for,
    /// and takes back a yes that was asked for. A line of the owner's own may begin with the word:
    /// there it is only a stop of the very share this question came through, with its person.
    pub fn stops(&self, typed: &str) -> bool {
        let words: Vec<&str> = typed.split_whitespace().collect();
        match (&self.at, &*words) {
            (At::Menu | At::Yes(_), ["stop", ..]) => true,
            (At::Line, ["stop", project, whom] | ["stop", project, "with", whom]) => {
                super::record::same_project(project, &self.about.project)
                    && *whom == self.about.whom
            }
            _ => false,
        }
    }

    /// Whether a yes was asked for, to an answer that is saved until the two are connected.
    pub fn saves(&self) -> bool {
        matches!(self.at, At::Yes(_)) && self.about.connecting.is_some()
    }

    /// Whether a line is searched for here.
    pub fn searches(&self) -> bool {
        matches!(self.at, At::Menu)
    }

    pub fn about(&self) -> &About {
        &self.about
    }

    pub fn question(&self) -> &Question {
        &self.question
    }
}

/// One of the window's commands, alone on its line, or `open` with a number.
fn is_command(typed: &str) -> bool {
    let words: Vec<&str> = typed.split_whitespace().collect();
    match *words {
        ["open", n] if numbers(n).is_some() => true,
        _ => {
            let line = words.join(" ");
            crate::cli::RUN_COMMANDS.iter().any(|c| c.name == line)
        }
    }
}

fn only_searched(typed: &str) -> String {
    let said = format!(
        "\"{typed}\" was searched for, not carried out. \
         To leave this question, press Return: it keeps waiting."
    );
    let said = super::digits::fit_in(&said, 80);
    let then = format!("Then type  {typed}");
    // The command stays whole.
    let last = said.lines().last().unwrap_or_default().chars().count();
    let between = match last + 1 + then.chars().count() > 80 {
        true => "\n",
        false => " ",
    };
    format!("{said}{between}{then}\n")
}

/// The numbers typed, if there is nothing else.
fn numbers(typed: &str) -> Option<Vec<usize>> {
    let parts = typed.split([' ', ',']).filter(|p| !p.is_empty());
    let digits = |p: &str| p.chars().all(|c| c.is_ascii_digit());
    // One that is too large for a number is no place either.
    let number = |p: &str| digits(p).then(|| p.parse().unwrap_or(usize::MAX));
    let numbers: Option<Vec<usize>> = parts.map(number).collect();
    numbers.filter(|n| !n.is_empty())
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
