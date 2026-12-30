//! After the yes: an example for the invitation, with a yes of its own, and the message the
//! owner sends to the person. The message goes to whoever the owner pastes it to, before any
//! digits are compared, so words from the files are in it only after a fresh `y` typed below
//! the whole example.

use super::link::Link;
use super::search::{Index, Passage};
use super::snapshot::{Snapshot, SpanError};
use crate::cli::inert_text;

/// Where a person who has nothing yet starts.
pub const JOIN: &str = "https://agentinboxprotocol.com/join";
/// The only page the install line is taken from.
pub const INSTALL: &str =
    "https://github.com/Nepiii/agent-inbox-protocol/blob/main/docs/install.md#install";
/// The most lines and characters of the files an example may show.
const MOST_LINES: u32 = 6;
const MOST_TEXT: usize = 600;
/// The longest question an example may have.
const MOST_QUESTION: usize = 200;
const FOUND: usize = 3;

/// A question and the passage that answers it, as the owner saw them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Example {
    question: String,
    lines: Vec<String>,
    path: String,
    first: u32,
    last: u32,
}

impl Example {
    fn place(&self) -> String {
        let path = inert_text(&self.path);
        match self.last {
            last if last == self.first => format!("{path}, line {}", self.first),
            last => format!("{path}, lines {}-{last}", self.first),
        }
    }
}

/// What comes after an answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Ask(String),
    /// Show this, whole; only what is typed after that is the answer.
    Confirm(String),
    /// Decided: with this example, or without one.
    Done(Option<Example>),
    /// The copy is no longer the one the owner said yes to: no example, and no message.
    Changed,
}

enum At {
    Question,
    Pick(String, Vec<Passage>),
    Yes(Example),
}

/// The questions about an example.
pub struct Choosing {
    snapshot: Snapshot,
    index: Index,
    whom: String,
    at: At,
}

impl Choosing {
    pub fn start(snapshot: Snapshot, whom: &str) -> (Choosing, String) {
        let choosing = Choosing {
            index: Index::new(&snapshot),
            snapshot,
            whom: whom.to_owned(),
            at: At::Question,
        };
        let text = format!(
            "Add an example to your message? It shows {whom} what an answer looks like.\n\
             Type a question, or press Return to skip:\n  "
        );
        (choosing, text)
    }

    pub fn answer(&mut self, line: &str) -> Next {
        let word = line.trim();
        match std::mem::replace(&mut self.at, At::Question) {
            // Only this letter, and only here, puts words from the files in the message.
            At::Yes(example) if matches!(word, "" | "y") => {
                Next::Done((word == "y").then_some(example))
            }
            At::Yes(example) => {
                self.at = At::Yes(example);
                Next::Confirm("Type y to include it, or press Return to skip. ".into())
            }
            _ if word.is_empty() => Next::Done(None),
            At::Question => self.search(word),
            At::Pick(question, found) => {
                let Ok(n) = word.parse::<usize>() else {
                    return self.search(word);
                };
                match n.checked_sub(1).and_then(|i| found.get(i)) {
                    Some(passage) => self.shown(question, passage),
                    None => {
                        self.at = At::Pick(question, found);
                        Next::Ask("There is no such number. [Return = skip] ".into())
                    }
                }
            }
        }
    }

    fn search(&mut self, question: &str) -> Next {
        if question.chars().count() > MOST_QUESTION {
            return Next::Ask(format!(
                "At most {MOST_QUESTION} characters. Type a shorter one. [Return = skip] "
            ));
        }
        let found = self.index.find(question, FOUND);
        let mut text = String::new();
        let mut kept = Vec::new();
        for passage in found {
            let example = match self.example(question, &passage) {
                Ok(Some(example)) => example,
                Ok(None) => continue,
                Err(why) => return why.next(),
            };
            kept.push(passage);
            text.push_str(&format!("  {}  {}\n", kept.len(), example.place()));
            for line in &example.lines {
                text.push_str(&format!("     | {line}\n"));
            }
        }
        if kept.is_empty() {
            return Next::Ask(
                "Nothing in these files has those words.\n\
                 [words = search again / Return = skip] "
                    .into(),
            );
        }
        self.at = At::Pick(question.to_owned(), kept);
        Next::Ask(format!(
            "Found:\n{text}[number = that one / words = search again / Return = skip] "
        ))
    }

    /// The passage's own lines, checked against the manifest again as they are read: from the
    /// first with text, up to the bounds. None if not one line fits.
    fn example(&self, question: &str, passage: &Passage) -> Result<Option<Example>, NoPassage> {
        let read = self
            .snapshot
            .verified_span(passage.entry, passage.first, passage.last);
        match (read, self.snapshot.path(passage.entry)) {
            (Ok(bytes), Some(path)) => Ok(cut(question, passage, path, bytes)),
            (Err(SpanError::Unread), _) => Err(NoPassage::Unread),
            _ => Err(NoPassage::Changed),
        }
    }

    fn shown(&mut self, question: String, passage: &Passage) -> Next {
        let example = match self.example(&question, passage) {
            Ok(Some(example)) => example,
            Ok(None) => return Next::Ask("No line of that fits. [Return = skip] ".into()),
            Err(why) => return why.next(),
        };
        let quote: String = example
            .lines
            .iter()
            .map(|l| format!("   | {l}\n"))
            .collect();
        let text = format!(
            "The example, in full:\n   {}\n{quote}   from {}\n\n\
             Include this example in your private chat invitation to {}? Anyone with the\n\
             message can read it before the digits are checked.\n\
             [y = include / Return = skip] ",
            example.question,
            example.place(),
            self.whom
        );
        self.at = At::Yes(example);
        Next::Confirm(text)
    }
}

/// Why there is no passage to show.
enum NoPassage {
    /// The copy was no longer the one the owner said yes to.
    Changed,
    /// It could not be read now.
    Unread,
}

impl NoPassage {
    fn next(self) -> Next {
        match self {
            NoPassage::Changed => Next::Changed,
            NoPassage::Unread => Next::Ask(
                "The copy can't be verified now, so no example was added.\n\
                 [words = search again / Return = skip] "
                    .into(),
            ),
        }
    }
}

/// The lines of a passage that an example may show.
fn cut(question: &str, passage: &Passage, path: &str, bytes: Vec<u8>) -> Option<Example> {
    let text = String::from_utf8(bytes).ok()?;
    let all: Vec<&str> = text.lines().collect();
    let skip = all.iter().position(|l| !l.trim().is_empty())?;
    let (mut lines, mut size) = (Vec::new(), 0);
    for line in all[skip..].iter().take(MOST_LINES as usize) {
        size += line.len();
        if size > MOST_TEXT {
            break;
        }
        lines.push(inert_text(line));
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let first = passage.first + u32::try_from(skip).ok()?;
    let last = first + u32::try_from(lines.len()).ok()?.checked_sub(1)?;
    Some(Example {
        question: inert_text(question),
        lines,
        path: path.to_owned(),
        first,
        last,
    })
}

/// The message, as the owner pastes it. It holds the link, so it is as secret as that.
/// No line of it is a command. `ends`: the end of the share itself.
pub fn message(link: &Link, ends: time::OffsetDateTime, example: Option<&Example>) -> String {
    let project = inert_text(link.project());
    // Her clock is not known here, and may be another.
    let until = link.until().map(crate::cli::utc_end).unwrap_or_default();
    // A link without an invitation is for a person who has the program already.
    let again = link.invite().is_none();
    let example_follows = example.map_or("", |_| " For example:");
    let mut text = filled(&format!(
        "You can ask my {project} project questions. I read each answer before it is sent.\
         {example_follows}"
    ));
    if let Some(example) = example {
        text.push_str(&format!("\n\n  {}\n", example.question));
        for line in &example.lines {
            text.push_str(&format!("  > {line}\n"));
        }
        text.push_str(&format!("  ({})", example.place()));
    }
    if again {
        text.push_str(
            "\n\nOpen the inbox you used before and type:  connect\n\
             When it asks for your link, paste the line below. It is a secret: never at\n\
             Terminal's own prompt, in a browser or to an agent.",
        );
    } else {
        text.push_str(&format!(
            "\n\nStart here, on a Mac or Linux:\n{JOIN}\n\n\
             Take the install line only from this page:\n{INSTALL}\n\n\
             When Agent Inbox itself asks for your link, paste the line below. It is\n\
             a secret: never at Terminal's own prompt, in a browser or to an agent."
        ));
    }
    text.push_str(&format!(
        "\n\n{}\n\n{}\n",
        link.text(),
        filled(&until_when(&until, &crate::cli::utc_end(ends)))
    ));
    text
}

/// One paragraph of the message, as wide as the rest of it.
fn filled(text: &str) -> String {
    super::digits::fit_in(text, 70)
}

/// Until when the link works, and until when it can be asked after that. The digits connect
/// nobody by themselves, and a share can end sooner in more ways than one.
fn until_when(link: &str, share: &str) -> String {
    let digits = "When you see the 4 digits, send them to me here.";
    let then = "Once connected, you can ask more questions.";
    if link == share {
        return format!(
            "This link works once. The link and the share both end by {share}. They may end \
             sooner. {digits} {then}"
        );
    }
    format!(
        "It works once, until {link}. {digits} {then} The share ends by {share}. It may end \
         sooner."
    )
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;
