//! The questions before a share, up to the owner's yes: under which name, which files, a file with more than
//! one name, for whom, and the list the yes is about. It asks and is answered in text, so it
//! knows no terminal; it sends nothing and records nothing. What it copied is removed again
//! unless the answer was a yes.

use std::path::{Path, PathBuf};

use time::OffsetDateTime;

use super::choose::{Choice, Why};
use super::copy::{self, StageError, Staged};
use crate::cli::inert_text;

/// The most lines of a list shown before the owner is asked to go on.
const PAGE: usize = 30;
/// No line of the program's own is wider.
const WIDTH: usize = 80;

/// Who a typed name stands for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whom {
    /// Nobody yet.
    New,
    /// A contact connected by a link. `sharing`: something is shared with them now.
    Linked { sharing: bool },
    /// A contact paired by comparing codes.
    Coded,
    /// A contact a link connected, whose connection has ended. The name stays taken; it is
    /// said how to free it if the owner ended it, and not after a changed device or key.
    Ended { by_owner: bool },
    /// This project is shared with that name already, until then.
    Shared(OffsetDateTime),
}

/// The command that ends a share. `both`: that person shares a project of this name too, so
/// that it has to say which way.
pub fn stop_command(project: &str, whom: &str, both: bool) -> String {
    let with = if both { "with " } else { "" };
    format!("stop {project} {with}{whom}")
}

/// What the questions need to know from the inbox.
pub trait Known {
    /// Another folder that is shared under this project name now.
    fn other_folder(&self, project: &str) -> Option<String>;
    /// Who the name stands for, for a share of this project.
    fn whom(&self, project: &str, name: &str) -> Whom;
    /// Whether that person shares a project of this name with the inbox.
    fn both(&self, project: &str, name: &str) -> bool;
    /// How many new people can still be invited.
    fn invitations(&self) -> usize;
    /// The name others know the owner by: whether the owner gave it, or it is only the
    /// first part of the account's name; empty when that is no name a person has.
    fn from(&self) -> (String, bool);
}

/// What the owner said yes to: exactly the copy whose list was shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreed {
    pub project: String,
    pub folder: String,
    pub whom: String,
    /// What the owner is called in the link.
    pub from: String,
    pub connected: bool,
    pub revision: String,
    pub digest: String,
    /// The end the screen showed.
    pub until: OffsetDateTime,
}

/// What comes after an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Show this and wait for a line.
    Ask(String),
    /// Show this, whole; only what is typed after that is the answer. A `y` is a yes.
    Confirm(String),
    /// A yes. The copy stays; recording it is the caller's.
    Agreed(Agreed),
    /// It is over, and nothing is shared.
    Over(String),
}

enum At {
    /// The project's name; what Return stands for, if anything.
    Name(Option<String>),
    Files,
    Names(Vec<String>),
    OtherNames,
    Whom,
    /// What the people it is shared with call the owner, asked once; Return is this.
    From(String),
    /// The rest of the list, and then the question.
    List(Vec<String>),
    Yes,
}

pub struct Talk {
    folder: PathBuf,
    inbox: PathBuf,
    project: String,
    until: OffsetDateTime,
    at: At,
    staged: Option<Staged>,
    /// The name, and for a contact whether something is shared with them already.
    whom: Option<(String, Option<bool>)>,
    both: bool,
    from: String,
    /// What is asked goes to the owner's own terminal and nowhere else: only there are names
    /// said of files that are not shared.
    own_terminal: bool,
}

impl Drop for Talk {
    /// However it ends: a copy nobody said yes to does not stay.
    fn drop(&mut self) {
        self.forget();
    }
}

/// The project's name in commands and in the link: the folder's, as one word. Every run of
/// other characters is one `-`, with none at an end. None if nothing is left. Only letters
/// that every keyboard has: the name is typed in commands, by both people.
pub fn project_name(folder: &str) -> Option<String> {
    let parts = folder.split(|c: char| !fits(c)).filter(|p| !p.is_empty());
    let word = parts.collect::<Vec<_>>().join("-");
    let word = word.trim_matches(['-', '_']);
    (!word.is_empty() && word.len() <= 64).then(|| word.to_owned())
}

/// Whether a command can take this name.
pub(super) fn is_word(name: &str) -> bool {
    !name.is_empty() && name.chars().all(fits)
}

fn fits(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

impl Talk {
    /// Starts for a folder. `until` is the day the share would end.
    pub fn start(
        folder: &Path,
        inbox: &Path,
        until: OffsetDateTime,
        known: &dyn Known,
    ) -> (Option<Talk>, Next) {
        Talk::begin(folder, inbox, until, known, false)
    }

    /// [`Talk::start`], for the program. `own_terminal`: whether all of it is shown on the
    /// owner's own terminal only.
    pub(crate) fn begin(
        folder: &Path,
        inbox: &Path,
        until: OffsetDateTime,
        known: &dyn Known,
        own_terminal: bool,
    ) -> (Option<Talk>, Next) {
        let mut talk = Talk {
            folder: folder.to_owned(),
            inbox: inbox.to_owned(),
            project: String::new(),
            until,
            at: At::Name(None),
            staged: None,
            whom: None,
            both: false,
            from: String::new(),
            own_terminal,
        };
        let own = folder.file_name().map(|n| n.to_string_lossy().into_owned());
        let next = match own.as_deref().map(|n| (n, project_name(n))) {
            Some((own, Some(name))) if own == name => talk.name(Some(&name), known),
            Some((_, Some(name))) => {
                let text = format!(
                    "The people you share it with will see this name:  {name}\n\
                     [Return = use it / or type another name] "
                );
                talk.at = At::Name(Some(name));
                Next::Ask(text)
            }
            _ => talk.ask_name(
                "This project needs a short name, in letters a-z, digits, - or _ .\n\
                 The people you share it with will see it. Type one:  ",
            ),
        };
        let going = matches!(next, Next::Ask(_));
        (going.then_some(talk), next)
    }

    fn ask_name(&mut self, text: &str) -> Next {
        self.at = At::Name(None);
        Next::Ask(text.into())
    }

    fn name(&mut self, name: Option<&str>, known: &dyn Known) -> Next {
        let Some(name) = name else {
            return Next::Over("Nothing was shared.".into());
        };
        if project_name(name).as_deref() != Some(name) {
            return self.ask_name(
                "Use letters a-z, digits, - or _ . For example:  my-project\nType a name:  ",
            );
        }
        if let Some(other) = known.other_folder(name) {
            self.at = At::Name(None);
            return Next::Ask(format!(
                "You already share another folder as {name}:\n  {}\n\
                 Type another name for this one:  ",
                inert_text(&other)
            ));
        }
        self.project = name.to_owned();
        self.files()
    }

    fn forget(&mut self) {
        if let Some(staged) = self.staged.take() {
            // One that cannot be removed now is swept later: no record names it.
            let _ = copy::remove(&self.inbox, &staged.revision);
        }
    }

    fn files(&mut self) -> Next {
        self.forget();
        let from = inert_text(&self.folder.to_string_lossy());
        let title = title(&self.project, &from);
        let copied = match self.own_terminal {
            true => copy::stage_docs(&self.folder, &self.inbox)
                .map(|(staged, beside)| (staged, outside(&beside))),
            false => copy::stage(&self.folder, &Choice::ReadmeAndDocs, &self.inbox)
                .map(|staged| (staged, String::new())),
        };
        match copied {
            Ok((staged, beside)) => {
                let count = files(staged.snapshot.len());
                let rest = left_out(&staged);
                self.staged = Some(staged);
                self.at = At::Files;
                Next::Ask(format!(
                    "{title}\nWhat may they ask about?\n  \
                     1  README and docs      {count}   (most people start here)\n  \
                     2  let me choose files by name\n\
                     {beside}\
                     Left out: hidden files, and names that look like secrets (.env, *.pem).\n\
                     {rest}A secret written inside another file is not noticed: read the list.\n\
                     [Return = 1] "
                ))
            }
            Err(StageError::Nothing(_)) => {
                let none = "There is no README and no text in docs here.\n";
                self.names(format!("{title}\n{none}"))
            }
            Err(e) => match refusal(&e) {
                (true, why) => self.names(format!("{title}\n{why}\n")),
                (false, why) => Next::Over(format!("{why}\nNothing was shared.")),
            },
        }
    }

    fn names(&mut self, before: String) -> Next {
        self.forget();
        self.at = At::Names(Vec::new());
        Next::Ask(format!(
            "{before}Type the files, one on each line, as they are named in the project,\n\
             for example docs/setup.md. An empty line ends the list.\n  "
        ))
    }

    /// Tries one name by itself, at once, and keeps it if it can be shared.
    fn one_more(&mut self, mut names: Vec<String>, word: &str) -> Next {
        let name = word.strip_prefix("./").unwrap_or(word).to_owned();
        let alone = Choice::Named(vec![name.clone()]);
        let why = match copy::stage(&self.folder, &alone, &self.inbox) {
            Ok(staged) => {
                let _ = copy::remove(&self.inbox, &staged.revision);
                if !names.contains(&name) {
                    names.push(name);
                }
                return self.next_name(String::new(), names);
            }
            Err(StageError::Refused {
                why: Why::NotAFile, ..
            }) if self.folder.join(&name).is_dir() => {
                "it is a folder. Name the files in it".to_owned()
            }
            Err(StageError::Refused { why, .. }) => reason(why).to_owned(),
            Err(StageError::Nothing(_)) => reason(Why::NotText).to_owned(),
            Err(e) => match refusal(&e) {
                (true, why) => why.trim_end_matches('.').to_owned(),
                (false, why) => return Next::Over(format!("{why}\nNothing was shared.")),
            },
        };
        self.next_name(format!("{}: {why}.", inert_text(&name)), names)
    }

    /// Asks for the next file; `wrong` is about one that was not taken.
    fn next_name(&mut self, wrong: String, names: Vec<String>) -> Next {
        let kept = match (wrong.is_empty(), names.len()) {
            (true, _) => String::new(),
            (false, 0) => format!("{wrong}\n"),
            (false, _) => format!("{wrong} The others are kept.\n"),
        };
        let text = format!(
            "{kept}  {}. The next one, or an empty line to end:\n  ",
            files(names.len())
        );
        self.at = At::Names(names);
        Next::Ask(text)
    }

    /// The owner's answer. `known` is the inbox as it is now.
    pub fn answer(&mut self, line: &str, known: &dyn Known) -> Next {
        let word = line.trim();
        match std::mem::replace(&mut self.at, At::Files) {
            At::Name(offer) => {
                let name = if word.is_empty() {
                    offer.as_deref()
                } else {
                    Some(word)
                };
                self.name(name, known)
            }
            At::Files => match word {
                "" | "1" => self.chosen(),
                "2" => self.names(String::new()),
                _ => Next::Ask("Type 1 or 2. [Return = 1] ".into()),
            },
            At::Names(names) if !word.is_empty() => self.one_more(names, word),
            At::Names(names) if names.is_empty() => {
                Next::Over("No file was named. Nothing was shared.".into())
            }
            At::Names(names) => {
                match copy::stage(&self.folder, &Choice::Named(names.clone()), &self.inbox) {
                    Ok(staged) => {
                        self.staged = Some(staged);
                        self.chosen()
                    }
                    // Each could be read when it was named, so this one has changed since.
                    Err(StageError::Refused { path, why }) => {
                        let names = names.into_iter().filter(|n| *n != path).collect();
                        self.next_name(format!("{}: {}.", inert_text(&path), reason(why)), names)
                    }
                    Err(e) => match refusal(&e) {
                        (true, why) => self.names(format!("{why}\nNo file was taken.\n")),
                        (false, why) => Next::Over(format!("{why}\nNothing was shared.")),
                    },
                }
            }
            At::OtherNames => match word {
                "" => self.ask_whom(String::new()),
                "c" => self.files(),
                _ => {
                    self.at = At::OtherNames;
                    Next::Ask("[Return = go on / c = choose the files again] ".into())
                }
            },
            At::Whom => self.named(word, known),
            At::List(rest) => self.list(rest),
            At::Yes if !matches!(word, "" | "y") => {
                // Not a yes and not a no: nothing is lost by a slip.
                self.at = At::Yes;
                Next::Confirm("Type y to share it, or press Return for no. ".into())
            }
            At::From(offer) => {
                let name = if word.is_empty() {
                    offer.as_str()
                } else {
                    word
                };
                if !super::link::name_fits(name) {
                    self.at = At::From(offer);
                    return Next::Ask("Use up to 64 ordinary characters. Type a name:  ".into());
                }
                self.from = name.to_owned();
                self.whole()
            }
            At::Yes => match (word, self.staged.take(), self.whom.take()) {
                ("y", Some(staged), Some((whom, connected))) => Next::Agreed(Agreed {
                    project: self.project.clone(),
                    folder: self.folder.to_string_lossy().into_owned(),
                    whom,
                    from: self.from.clone(),
                    connected: connected.is_some(),
                    digest: staged.snapshot.digest().to_owned(),
                    revision: staged.revision,
                    until: self.until,
                }),
                (_, staged, _) => {
                    self.staged = staged;
                    self.forget();
                    Next::Over("Nothing was shared.".into())
                }
            },
        }
    }

    fn chosen(&mut self) -> Next {
        let names = self.staged.iter().flat_map(|s| &s.other_names);
        let names: Vec<String> = names.map(|n| format!("  {}\n", inert_text(n))).collect();
        let (these, them) = match names.len() {
            0 => return self.ask_whom(String::new()),
            1 => ("this file", "it"),
            _ => ("these files", "them"),
        };
        let ending = if names.len() == 1 { " it" } else { "" };
        self.at = At::OtherNames;
        Next::Ask(format!(
            "When I copied {these}, your computer reported more than one name for{ending}:\n{}\
             I don't know where the other names are, maybe in another folder.\n\
             Check that you meant to include {them}.\n\
             [Return = go on / c = choose the files again] ",
            names.concat()
        ))
    }

    fn ask_whom(&mut self, before: String) -> Next {
        self.at = At::Whom;
        Next::Ask(format!(
            "{before}Who is it for? A short name you choose, like ana. (Return = stop)  "
        ))
    }

    fn named(&mut self, word: &str, known: &dyn Known) -> Next {
        if word.is_empty() {
            self.forget();
            return Next::Over("Nothing was shared.".into());
        }
        if let Err(why) = crate::names::check(word) {
            let why = format!("{why}, for example ana.\n");
            return self.ask_whom(why[..1].to_uppercase() + &why[1..]);
        }
        let project = self.project.clone();
        let over = |text: String| Next::Over(text);
        let connected = match known.whom(&project, word) {
            Whom::New if known.invitations() == 0 => {
                self.forget();
                return over(format!(
                    "{word} needs an invitation to your relay, and you have none left.\n\
                     Ask your relay's operator for more, then type:  add invitations\n\
                     Nothing was shared."
                ));
            }
            Whom::New => None,
            Whom::Linked { sharing } => Some(sharing),
            Whom::Ended { by_owner } => {
                let free = if by_owner {
                    format!("Type another name, or free it first:  retire {word}\n")
                } else {
                    "Type another name.\n".into()
                };
                return self.ask_whom(format!(
                    "The connection you had with {word} has ended, and the name is still taken.\n{free}"
                ));
            }
            Whom::Coded => {
                self.forget();
                return over(format!(
                    "You paired with {word} by comparing codes. In this version, you can't share a\n\
                     project with a contact like that.\nNo share was created."
                ));
            }
            Whom::Shared(until) => {
                self.forget();
                let stop = stop_command(&project, word, known.both(&project, word));
                return over(format!(
                    "You already share {project} with {word}.\nIt ends {}.\n\
                     To end it:        {stop}\n\
                     For a new link:   new link {project} {word}",
                    crate::cli::local_end(until)
                ));
            }
        };
        self.both = known.both(&project, word);
        self.whom = Some((word.to_owned(), connected));
        let (from, given) = known.from();
        if given {
            self.from = from;
            return self.whole();
        }
        let text = if from.is_empty() {
            format!("What name do people know you by? {word} will see it.\nType a name:  ")
        } else {
            format!("What name do people know you by? {word} will see it. [Return = {from}]  ")
        };
        self.at = At::From(from);
        Next::Ask(text)
    }

    /// The whole of what the yes is about, from its first line.
    fn whole(&mut self) -> Next {
        let (Some(staged), Some((whom, connected))) = (&self.staged, &self.whom) else {
            return Next::Over("Nothing was shared.".into());
        };
        let project = &self.project;
        let note = if let Some(sharing) = *connected {
            let beside = match sharing {
                true => " beside what you share now",
                false => "",
            };
            format!(
                "{whom} is already connected. This adds {project}{beside}.\n\
                 Each project keeps its own files, its own 20 questions a day and its own end.\n\n"
            )
        } else {
            String::new()
        };
        let title = format!("{note}{project}, for {whom}: not shared yet\n\n");
        let list = listing(staged.snapshot.list().iter().map(|l| l.path.as_str()));
        match self.list(list) {
            Next::Ask(text) => Next::Ask(title + text.as_str()),
            Next::Confirm(text) => Next::Confirm(title + text.as_str()),
            other => other,
        }
    }

    /// A page of the list, or its end and the question.
    fn list(&mut self, mut lines: Vec<String>) -> Next {
        let rest = lines.split_off(lines.len().min(PAGE));
        let page = lines.concat();
        if !rest.is_empty() {
            self.at = At::List(rest);
            return Next::Ask(format!("{page}[Return = more] "));
        }
        let (Some(staged), Some((whom, _))) = (&self.staged, &self.whom) else {
            return Next::Over("Nothing was shared.".into());
        };
        let (project, count) = (&self.project, staged.snapshot.len());
        let (these, their) = match count {
            1 => ("this file, with its name".to_owned(), "its"),
            n => (format!("these {n} files, with file names"), "their"),
        };
        let until = crate::cli::local_end_at(self.until);
        let from = &self.from;
        let stop = stop_command(project, whom, self.both);
        // Indented like the lines above, which a line that begins so is not broken for.
        let shows = super::digits::fit_in(
            &format!(
                "If you stop sharing, {whom} and the relay may see that your account left this \
                 connection, and when. Your inbox sends no reason."
            ),
            super::digits::WIDE - 2,
        );
        let shows = format!("  {}", shows.replace('\n', "\n  "));
        self.at = At::Yes;
        Next::Confirm(format!(
            "{page}\n\
             What {whom} gets\n  quotes from {these} and line numbers.\n  \
             Over time that could be all of {their} text.\n  \
             {whom} will see: {project}, shared by {from}\n\
             Who decides\n  you: nothing is sent until you have read it and said yes\n\
             Which version\n  a copy made now. Your later edits are not in it\n\
             Until when\n  It ends by itself on {until}, or when you type:\n  {stop}\n{shows}\n\n\
             Share only material you have permission to publish. Nothing confidential yet.\n\
             Share it? [y = yes / Return = no] "
        ))
    }
}

/// Whether other files can be chosen after this, and what is said.
fn refusal(e: &StageError) -> (bool, String) {
    match e {
        StageError::Folder(_) => (false, "This folder could not be opened.".into()),
        StageError::Inbox => (
            false,
            "This folder holds your Agent Inbox, or is inside it. It can't be shared.".into(),
        ),
        StageError::Refused { path, why } => (
            true,
            format!("{}\n  can't be shared: {}.", inert_text(path), reason(*why)),
        ),
        StageError::Nothing(_) => (true, "There is no text in these files.".into()),
        StageError::Changing(path) => (
            true,
            format!("{}\n  kept changing while it was copied.", inert_text(path)),
        ),
        StageError::TooManyFiles | StageError::TooManyBytes => {
            (true, format!("That is too much for one project: {e}."))
        }
        StageError::TooManyNames => (true, "This folder is too large to look through.".into()),
        StageError::Write(_) | StageError::Verify(_) => (
            false,
            "The copy could not be made in your inbox's folder.".into(),
        ),
    }
}

fn reason(why: Why) -> &'static str {
    match why {
        Why::Hidden => "hidden files are never shared",
        Why::SecretName => "its name looks like that of a secret",
        Why::OddName => "its name is not plain text",
        Why::Link => "it is a link to another file",
        Why::NotAFile => "it is not a file",
        Why::NotText => "it is not text",
        Why::Unreadable => "it could not be read",
        Why::Missing => "there is no such file",
    }
}

/// Which project from which folder: on one line, or on two if that is too wide.
fn title(project: &str, from: &str) -> String {
    let title = format!("Share {project}      from {from}\n");
    if title.chars().count() > WIDTH + 1 {
        return format!("Share {project}, from\n  {from}\n");
    }
    title
}

/// What else was met and not copied: counted, as there may be many pictures.
fn left_out(staged: &Staged) -> String {
    let count = |which: &[Why]| {
        let out = staged.left_out.iter().filter(|l| which.contains(&l.why));
        out.count()
    };
    let mut text = String::new();
    for (which, what) in [
        (&[Why::NotText, Why::NotAFile][..], "not text"),
        (&[Why::Link][..], "a link to another place"),
        (&[Why::OddName][..], "a name that is not plain text"),
        (&[Why::Unreadable, Why::Missing][..], "could not be read"),
    ] {
        match count(which) {
            0 => {}
            n => text.push_str(&format!("Also left out: {n} ({what}).\n")),
        }
    }
    text
}

/// The files beside README and docs, which choice 1 does not take: up to three by name.
fn outside(beside: &copy::Beside) -> String {
    let (count, names) = (beside.count, &beside.names);
    if count == 0 {
        return String::new();
    }
    let line = |what: String| format!("Outside choice 1 in this folder: {what}.");
    let named = match (count > copy::Beside::NAMED, names.first()) {
        (true, Some(one)) => Some(line(format!("{}, like {one}", files(count)))),
        (false, _) if names.len() == count => Some(line(names.join(", "))),
        _ => None,
    };
    let first = named
        .filter(|l| l.chars().count() <= WIDTH)
        .unwrap_or_else(|| line(files(count)));
    format!(
        "{first}\nTo choose files by name, use 2. Name every file you want,\n\
         including the README if you want it.\n"
    )
}

fn files(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

/// The day of `t` on the clock that it has: `24 January`. A share ends within a month, so no year.
pub fn day(t: OffsetDateTime) -> String {
    format!("{} {}", t.day(), t.month())
}

/// Every file, by folder: the folder on a line of its own, its files below, as many on a
/// line as fit. A name is never cut and never left out.
fn listing<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut folders: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
    for path in paths {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        folders.entry(folder).or_default().push(inert_text(name));
    }
    let mut lines = Vec::new();
    for (folder, names) in folders {
        let indent = if folder.is_empty() {
            "  "
        } else {
            lines.push(format!("  {}/\n", inert_text(folder)));
            "    "
        };
        let mut line = String::new();
        for name in names {
            let wide = line.chars().count() + 3 + name.chars().count() + indent.len();
            if !line.is_empty() && wide > WIDTH {
                lines.push(format!("{indent}{line}\n"));
                line.clear();
            }
            if !line.is_empty() {
                line += "   ";
            }
            line.push_str(&name);
        }
        lines.push(format!("{indent}{line}\n"));
    }
    lines
}

#[cfg(test)]
#[path = "talk_tests.rs"]
mod tests;
