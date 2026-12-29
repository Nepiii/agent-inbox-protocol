//! What the window says when somebody has used a link: the question for the digits, what
//! follows an answer, and the claims that can't be from the person the link is for.
//!
//! No screen says who somebody is. A match catches a mix-up; it proves no more.

use time::OffsetDateTime;

use super::record::{Misfit, Shown};
use crate::cli::inert_text;
use crate::cli::local_end;

/// Which share a screen is about, in the words the owner types.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    pub project: &'a str,
    /// The name typed when the link was made.
    pub typed: &'a str,
    /// Where the files came from: what `share` is typed with.
    pub folder: &'a str,
    /// The share's own end.
    pub until: OffsetDateTime,
}

/// "payments-api", or "payments-api and design-notes".
fn listed(projects: &[String]) -> String {
    match projects {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The window's width.
pub(super) const WIDE: usize = 80;

/// Breaks each line at its spaces so that it fits the window. A line that begins with two
/// spaces is a command or a name to copy, and stays whole.
pub(super) fn fit(text: &str) -> String {
    fit_in(text, WIDE)
}

/// The same for a text that is pasted elsewhere, and so narrower.
pub(super) fn fit_in(text: &str, wide: usize) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if line.starts_with("  ") {
            out.push_str(line);
            continue;
        }
        let mut width = 0;
        for word in line.split_inclusive(' ') {
            let long = word.trim_end().chars().count();
            if width > 0 && width + long > wide {
                out.truncate(out.trim_end_matches(' ').len());
                out.push('\n');
                width = 0;
            }
            out.push_str(word);
            width += word.chars().count();
        }
    }
    out
}

/// A text that the window says as news: it puts `* ` before it, which counts for the width.
pub(super) fn fit_news(text: &str) -> String {
    fit(&format!("* {text}"))[2..].to_owned()
}

/// Where the share goes if the digits match. `has`: what that contact has already.
fn place(shown: &Shown, has: &[String], will: &str) -> String {
    let (name, project) = (&shown.place.name, &shown.project);
    match (shown.place.known, has) {
        (false, _) => {
            format!("If the digits match, {name} will be a new contact, with {project}.\n")
        }
        (true, []) => format!("If the digits match, {project} {will} under {name}.\n"),
        (true, has) => format!(
            "If the digits match, {project} {will} under {name}, beside {}.\n",
            listed(has)
        ),
    }
}

/// The question. `soon` is when the digits end, as the owner's clock has it.
pub fn question(shown: &Shown, has: &[String], soon: &str) -> String {
    let (project, typed, name) = (&shown.project, &shown.typed, &shown.place.name);
    let waits = if shown.asked {
        " 1 question is waiting."
    } else {
        ""
    };
    let used = if typed == name {
        format!("Someone used the link to {project} you made for {typed}.{waits}\n")
    } else {
        format!(
            "The link to {project} you made for {typed} was used by the account and device \
             you know as {name}.{waits}\n"
        )
    };
    fit(&format!(
        "{used}{}Which 4 digits did {name} send you for {project}, in the chat where you sent \
         the link?\nNot sure that it is {name}? Press Return, and call {name} on a number you \
         already had.\nThe digits work until {soon}. (Return = later)  ",
        place(shown, has, "will go")
    ))
}

/// The place changed while the owner was typing: what was typed is not used.
pub fn moved(shown: &Shown, has: &[String]) -> String {
    fit(&format!(
        "Something changed while you were typing. Nothing was added.\n{}Type the 4 digits {} \
         sent you for {} again. This used no try.\n(Return = later)  ",
        place(shown, has, "will now go"),
        shown.place.name,
        shown.project
    ))
}

pub fn not_digits() -> &'static str {
    "Type the 4 digits, for example 0482. This used no try. (Return = later)  "
}

pub fn later(about: About<'_>) -> String {
    format!(
        "Later, then. To type them:\n  digits {} {}",
        about.project, about.typed
    )
}

/// Another command was typed instead of them.
pub fn not_checked(project: &str, typed: &str) -> String {
    format!("The digits were not checked. To type them:\n  digits {project} {typed}")
}

/// Not the digits, and more tries are left.
pub fn wrong(shown: &Shown, left: u8) -> String {
    let (name, tries) = (&shown.place.name, if left == 1 { "try" } else { "tries" });
    fit(&format!(
        "These are not the digits on that screen. Nobody is connected yet. {left} {tries} left. Ask \
         {name} to read them again.\nIf {name}'s digits stay different, someone else may have \
         used the link. Call {name}, then replace it:\n  new link {} {}\nThe digits (Return = later):  ",
        shown.project, shown.typed
    ))
}

/// The files stay ready, for the person the link was for.
fn ready(about: About<'_>) -> String {
    format!(
        "Your files stay ready for {}. The share ends {}.\n",
        about.typed,
        local_end(about.until)
    )
}

fn again(about: About<'_>) -> String {
    format!(
        "For a new one:\n  new link {} {}\n",
        about.project, about.typed
    )
}

fn stop(about: About<'_>) -> String {
    format!(
        "To end the share as well:\n  stop {} {}",
        about.project, about.typed
    )
}

fn over(why: &str, about: About<'_>) -> String {
    fit_news(&format!(
        "{why} This link has ended. Nobody was connected.\n{}{}{}",
        ready(about),
        again(about),
        stop(about)
    ))
}

/// The third wrong entry.
pub fn last(about: About<'_>) -> String {
    over("The digits did not match 3 times.", about)
}

/// Nobody typed the digits in time.
pub fn late(about: About<'_>) -> String {
    over("The time for the digits is over.", about)
}

/// The account that asked has another device or key by now.
pub fn gone(about: About<'_>) -> String {
    let name = about.typed;
    fit(&format!(
        "The account that used the link has another device or key now than it had then.\n\
         This link has ended. Nobody was connected.\n\n\
         Call {name} on a number you already had, even if {name} wrote to you about it, before \
         you make a new link.\n{}{}",
        ready(about),
        stop(about)
    ))
}

/// The relay could not say whether the claim still stands.
pub fn unsure() -> String {
    fit(
        "The relay gave no clear answer, so this could not be checked. Nobody is connected yet, \
         and this used no try.\nType the 4 digits again. (Return = later)  ",
    )
}

/// The digits match.
pub fn matched(shown: &Shown) -> String {
    let (project, typed, name) = (&shown.project, &shown.typed, &shown.place.name);
    let place = if shown.place.known {
        format!("{project} under {name}")
    } else {
        format!("{name} to {project}")
    };
    let unused = if typed == name {
        String::new()
    } else {
        format!("\nThe name {typed} is not used.")
    };
    fit(&format!(
        "The digits match. Connecting {place}.\nThis finishes once {name}'s inbox is running and \
         online. You need do nothing.{unused}"
    ))
}

/// The room is ready. `known`: the contact was there before this share. `waits`: how the window
/// calls the question that waits already.
pub fn connected(project: &str, name: &str, known: bool, waits: Option<usize>) -> String {
    let what = if known {
        format!("{project} is now under {name}")
    } else {
        format!("{name} is connected to {project}")
    };
    let next = match waits {
        Some(number) => format!("1 question from {name} waits:\n  open {number}"),
        None => {
            format!(
                "When {name} asks something, it appears here. No answer goes out without your yes."
            )
        }
    };
    fit_news(&format!("{what}: linked, not verified.\n{next}"))
}

/// Somebody used a link just now. A question over what the owner may be typing would take
/// that away, so this only says how to answer.
pub fn used(about: About<'_>) -> String {
    fit_news(&format!(
        "Someone used the link to {} you made for {}.\nTo type the digits:\n  digits {} {}",
        about.project, about.typed, about.project, about.typed
    ))
}

/// The owner ended a contact, and with it what they shared. `projects` may be empty.
pub fn revoked(name: &str, projects: &[String]) -> String {
    let with = if projects.is_empty() {
        String::new()
    } else {
        format!(" Ended with it: {}.", projects.join(", "))
    };
    fit(&format!(
        "{name} is no longer connected.{with}\nWhat {name} already received stays with {name}.\n\
         To free the name:\n  retire {name}"
    ))
}

/// The contact's device or key is another now, so all with this contact has ended.
pub fn changed(name: &str, projects: &[String]) -> String {
    fit_news(&format!(
        "{name}'s device or key is not the one you connected. Ended with it: {}.\nWhat {name} \
         already received stays with {name}.\nCall {name} on a number you already had, even if \
         {name} wrote to you about it.\nThis version can't move a contact to a new device or key.",
        projects.join(", ")
    ))
}

/// The relay never said whether it made the room.
pub fn unmade(about: About<'_>) -> String {
    fit_news(&format!(
        "The relay did not confirm this connection within 24 hours. This link has ended, and \
         {} can't ask {} with it.\n{}{}{}",
        about.typed,
        about.project,
        ready(about),
        again(about),
        stop(about)
    ))
}

/// A claim that can't be from the person the link is for: no digits are asked, and the link
/// has ended. The call comes before any command, whatever the chat announced. `has`: what
/// the contact it names has, which does not change.
pub fn misfit(about: About<'_>, why: &Misfit, has: &[String]) -> String {
    let About { project, typed, .. } = about;
    let folder = inert_text(about.folder);
    let used = format!("Someone used the link to {project} you made for {typed}");
    let ended = |name: &str| {
        let kept = match has {
            [] => String::new(),
            [one] => format!(" {one} is unchanged for {name}."),
            _ => format!(" {} are unchanged for {name}.", listed(has)),
        };
        format!(
            "This inbox didn't connect that device or send it a reply.\n\
             This link has ended.{kept}"
        )
    };
    let call = |name: &str, new: &str| {
        format!(
            "Call {name} on a number you already had, even if {name} wrote to you about a new \
             {new}."
        )
    };
    let text = match why {
        Misfit::Account(name) => format!(
            "{used}, but with another account than {name}'s.\n{}\n\n{} If it is {name}'s, share \
             again under a new name.",
            ended(name),
            call(name, "account")
        ),
        Misfit::Device(name) => format!(
            "{used} with {name}'s account, but not with the device or key you connected.\n{}\n\n\
             {} This version can't move a contact to a new device or key.",
            ended(name),
            call(name, "computer")
        ),
        Misfit::Theirs(name) => format!(
            "The link to {project} you made for {typed} was used by the account and device you \
             know as {name}. Nothing was added for {typed} or {name}.\n\
             This link has ended. Did you send it to {name} by mistake?\n\n\
             Before sending another link, call {typed} on a number you already had, even if the \
             chat announced a change.\nTo share with {name}:\n  share {folder}\n  and when it asks who it is for:  {name}\nTo share with {typed}, make a new link:\n  new link {project} {typed}"
        ),
        Misfit::Has(name) => format!(
            "The link you made for {typed} was used by the account and device you know as \
             {name}. {name} already has {project}. Nothing was added. This link has ended."
        ),
    };
    fit(&format!("{text}\n\n{}{}", ready(about), stop(about)))
}

/// Digits that arrive when a request was accepted already come from another one: the inbox
/// that sent them hears no more about it, so it is said here.
fn instead(project: &str, whom: &str) -> String {
    format!(
        "If {whom} just sent you digits for this project that you did not already match, someone \
         else may be connecting or connected in {whom}'s place. Call {whom} on a number you \
         already had. To end it:\n  stop {project} with {whom}"
    )
}

/// `digits` where there are none to type.
pub fn none(project: &str, whom: &str, state: super::acts::LinkState) -> String {
    use super::acts::LinkState;
    fit(&match state {
        LinkState::Unused(until) => format!(
            "No request for that link has reached your inbox yet. The link ends {}.",
            local_end(until)
        ),
        LinkState::Connecting => format!(
            "{whom} is being connected to {project}. There is nothing to type.\n\n{}",
            instead(project, whom)
        ),
        LinkState::Connected => format!(
            "{whom} is connected to {project} already. There is nothing to type.\n\n{}",
            instead(project, whom)
        ),
        LinkState::Claimed(_) | LinkState::None => {
            format!("That link has ended. For a new one:\n  new link {project} {whom}")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::acts::LinkState;
    use super::super::record::Place;
    use super::*;

    fn at() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
    }

    fn shown(project: &str, typed: &str, name: &str, known: bool) -> Shown {
        Shown {
            share: "s".into(),
            connect: "c".into(),
            project: project.into(),
            typed: typed.into(),
            place: Place {
                name: name.into(),
                known,
            },
            asked: true,
            ends: at(),
            left: 3,
        }
    }

    fn all(project: &str, typed: &str, name: &str, has: &[String]) -> Vec<String> {
        let about = About {
            project,
            typed,
            folder: "/synthetic/payments-api",
            until: at(),
        };
        let mut texts = Vec::new();
        for known in [false, true] {
            let s = shown(project, typed, name, known);
            texts.push(question(&s, has, "tomorrow, 08:05"));
            texts.extend([moved(&s, has), matched(&s), wrong(&s, 2), wrong(&s, 1)]);
        }
        texts.extend([
            later(about),
            last(about),
            late(about),
            gone(about),
            unsure(),
            not_digits().into(),
        ]);
        for why in [
            Misfit::Account as fn(String) -> Misfit,
            Misfit::Device,
            Misfit::Theirs,
            Misfit::Has,
        ] {
            texts.push(misfit(about, &why(name.into()), has));
        }
        texts.extend([used(about), revoked(name, has), changed(name, has)]);
        texts.extend([unmade(about), connected(project, name, false, None)]);
        texts.push(connected(project, name, true, Some(12)));
        let ends = [
            LinkState::Unused(at()),
            LinkState::Connecting,
            LinkState::Connected,
        ];
        texts.extend(ends.map(|s| none(project, typed, s)));
        texts.push(none(project, typed, LinkState::None));
        texts
    }

    /// The longest names there can be: no line is wider than the window.
    #[test]
    fn every_screen_fits_the_window() {
        let (p, n) = ("p".repeat(32), "n".repeat(32));
        let m = format!("{}m", "n".repeat(31));
        for (project, typed, name, has) in [
            ("payments-api", "ana", "ana", vec![]),
            (&*p, &*n, &*n, vec!["q".repeat(32)]),
            (&*p, &*m, &*n, vec!["q".repeat(32)]),
        ] {
            for text in all(project, typed, name, &has) {
                for line in text.lines() {
                    // A command is never broken: it is there to be copied.
                    let whole = line.starts_with("  ");
                    assert!(whole || line.chars().count() <= 80, "{line}");
                }
            }
        }
    }

    #[test]
    fn a_worrying_claim_offers_the_call_first_and_no_new_link() {
        let about = About {
            project: "design-notes",
            typed: "ana",
            folder: "/synthetic/payments-api",
            until: at(),
        };
        let has = ["payments-api".to_owned()];
        for why in [Misfit::Account("ana".into()), Misfit::Device("ana".into())] {
            let text = misfit(about, &why, &has);
            assert!(!text.contains("new link"), "{text}");
            let call = text.find("Call ana on a number you already had").unwrap();
            assert!(call < text.find("stop design-notes ana").unwrap());
            assert!(
                text.contains("payments-api is unchanged for ana."),
                "{text}"
            );
        }
        let text = gone(about);
        assert!(!text.contains("  new link"), "{text}");
        assert!(text.find("Call ana").unwrap() < text.find("  stop").unwrap());
        let text = misfit(about, &Misfit::Theirs("ben".into()), &has);
        assert!(text.find("call ana").unwrap() < text.find("new link").unwrap());
    }

    #[test]
    fn a_changed_device_brings_the_call_and_no_way_round_it() {
        let text = changed("ana", &["payments-api".to_owned()]);
        assert!(
            text.contains("Call ana on a number you already had"),
            "{text}"
        );
        assert!(
            !text.contains("retire") && !text.contains("share again"),
            "{text}"
        );
    }

    #[test]
    fn the_question_says_where_the_share_goes_and_not_what_was_asked() {
        let new = question(
            &shown("payments-api", "ana", "ana", false),
            &[],
            "today, 18:05",
        );
        assert!(new.starts_with("Someone used the link to payments-api you made for ana."));
        assert!(new.contains("ana will be a new contact"), "{new}");
        assert!(new.contains("1 question is waiting."), "{new}");
        let has = ["payments-api".to_owned()];
        let s = shown("design-notes", "ana-m", "ana", true);
        let known = question(&s, &has, "today, 18:05");
        assert!(
            known.replace('\n', " ").contains("you know as ana."),
            "{known}"
        );
        let flat = known.replace('\n', " ");
        assert!(flat.contains("under ana, beside payments-api."), "{known}");
        let after = matched(&s).replace('\n', " ");
        assert!(after.ends_with("The name ana-m is not used."), "{after}");
        assert!(after.starts_with("The digits match. Connecting design-notes under ana."));
        assert!(!after.contains("connected"), "only a ready room is that");
    }
}
