//! Every text about an open question or an own one, with the longest names there are: it fits
//! the window, and it says no more than is known. Synthetic texts only.

use time::OffsetDateTime;

use super::acts::{LinkState, Row};
use super::answer::{Quote, Says};
use super::asked::{self, Tells};
use super::asking::{How, NotAsked, Stands};
use super::attempt::Line;
use super::decided::Became;
use super::opened::{self, Said, Why};
use super::record::End;

const PROJECT: &str = "a-project-with-a-long-name-for-this";
const NAME: &str = "bartholomew-of-synthetic";

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_798_200_000).unwrap()
}

fn row(ended: Option<End>) -> Row {
    Row {
        project: PROJECT.into(),
        folder: "/synthetic/project".into(),
        whom: NAME.into(),
        until: now(),
        link: LinkState::Connected,
        revision: "synthetic".into(),
        ended,
        lost: None,
        link_id: None,
        waiting: 0,
        cut: 0,
        leaves: false,
        saved: 0,
    }
}

fn line() -> Line {
    Line {
        id: "synthetic".into(),
        project: PROJECT.into(),
        theirs: PROJECT.into(),
        from: "Sam".into(),
        name: NAME.into(),
        owner: "@sam:relay.example.org".into(),
        digits: None,
        connected: true,
        linked: true,
        asks: false,
        question_until: None,
        unsent: false,
        unreached: false,
        leaving: None,
        until: None,
        open: 0,
        today: 0,
    }
}

fn tells(what: Stands) -> Tells {
    Tells {
        id: "synthetic".into(),
        question: "synthetic".into(),
        what,
        project: PROJECT.into(),
        name: NAME.into(),
        text: Some("Is this\u{1b}[31m synthetic?".into()),
        asked: Some(now() - time::Duration::minutes(12)),
        until: Some(now() + time::Duration::days(5)),
        says: None,
        came: Some(now()),
        unreached: false,
        sending: false,
        why: None,
    }
}

fn fits(text: &str) {
    assert!(!text.contains('\u{1b}'), "{text}");
    for line in text.lines() {
        // A command, a name or another's text stays whole.
        let whole = line.starts_with("  ");
        assert!(whole || line.chars().count() <= 80, "{line}");
    }
    // A name that was not filled in. An escaped character has braces of its own.
    let filled = text.replace("\\u{1b}", "");
    assert!(!filled.contains(['{', '}']), "{text}");
}

/// Wrapped once: no line of this one paragraph ends before the next word would not fit.
fn wrapped_once(text: &str) {
    let lines: Vec<&str> = text.lines().collect();
    for (at, two) in lines.windows(2).enumerate() {
        let mark = if at == 0 { 2 } else { 0 };
        let next = two[1].split(' ').next().unwrap().chars().count();
        let with = mark + two[0].chars().count() + 1 + next;
        assert!(with > 80, "{with}: {text}");
    }
}

#[test]
fn what_is_said_of_an_answer_fits_and_is_true() {
    let all = [
        Became::Ready,
        Became::Handed,
        Became::Unknown,
        Became::Confirmed,
        Became::Withdrawn,
    ];
    let ends = [
        None,
        Some(End::Altered),
        Some(End::Changed),
        Some(End::Stopped),
        Some(End::Expired),
    ];
    for became in all {
        for ended in ends {
            for why in [None, Some(Why::Device), Some(Why::Room)] {
                for unreached in [false, true] {
                    let said = Said {
                        share: "synthetic".into(),
                        answer: "synthetic".into(),
                        row: row(ended),
                        became,
                        ends: now() + time::Duration::days(3),
                        so_far: "So far: 1 answer.".into(),
                        unreached,
                        sending: false,
                        connect_by: None,
                        never: false,
                        found: false,
                        why,
                    };
                    let after = opened::after(&said, "14:32", now());
                    let news = opened::news(&said, "14:32", now());
                    for text in [after, format!("* {news}")] {
                        fits(&text);
                        // Not sent only where it never left; sent only where the relay said so.
                        let text = text.replace('\n', " ");
                        let not = text.contains("ot sent");
                        assert_eq!(not, matches!(became, Became::Ready | Became::Withdrawn));
                        assert_eq!(text.contains("Sent, 14:32"), became == Became::Confirmed);
                    }
                }
            }
        }
    }
    for text in [
        opened::altered(&row(Some(End::Altered))),
        opened::unread(&row(None), 12),
        opened::later(12, now(), now()),
        opened::gone(true),
        opened::gone(false),
    ] {
        fits(&text);
    }
}

#[test]
fn what_is_said_of_a_question_fits_and_promises_no_answer() {
    let open = [Stands::Ready, Stands::Handed, Stands::Sent, Stands::Unknown];
    let over = [How::NotSent, How::Withdrawn, How::Sent, How::Unknown];
    let over = over.map(Stands::Over);
    let last = [Stands::NotTaken, Stands::Withdrawn];
    for what in open.into_iter().chain(over).chain(last) {
        for why in [None, Some(Why::Device), Some(Why::Room)] {
            for unreached in [false, true] {
                let told = Tells {
                    why,
                    unreached,
                    sending: false,
                    ..tells(what)
                };
                let text = asked::tells(&told, now());
                fits(&text);
                assert!(!text.contains("will appear"), "{text}");
                let unsure = matches!(
                    what,
                    Stands::Handed | Stands::Unknown | Stands::Over(How::Unknown)
                );
                let flat = text.replace('\n', " ");
                assert_eq!(flat.contains("may have been sent"), unsure, "{text}");
                if open.contains(&what) {
                    wrapped_once(&text);
                }
            }
        }
    }
    for why in [NotAsked::Day, NotAsked::Open, NotAsked::Ended] {
        for typed in [false, true] {
            fits(&asked::not(&line(), why, typed, now()));
        }
    }
    fits(&asked::waits(&line()));
}

#[test]
fn each_kind_of_answer_names_where_it_comes_from() {
    let quote = Says::Quote {
        copied: "2026-12-25T12:00:00Z".into(),
        passages: vec![Quote {
            path: "docs/refunds.md".into(),
            first: 2,
            last: 3,
            text: "A refund\u{1b}[2J can\nbe partial.\n".into(),
        }],
    };
    let own = Says::Line {
        text: "In March.".into(),
    };
    for (says, part) in [
        (
            quote,
            "be partial.\n   from docs/refunds.md, lines 2-3, copied 25 December (UTC)",
        ),
        (
            own,
            "   | In March.\n   written by bartholomew-of-synthetic, not from the files",
        ),
        (
            Says::NothingShared {},
            "   Nothing in what bartholomew-of-synthetic shared answers this.\n",
        ),
        (
            Says::NoAnswer {},
            "   bartholomew-of-synthetic sent no answer to this one.",
        ),
    ] {
        let told = Tells {
            says: Some(says),
            ..tells(Stands::Answered)
        };
        let text = asked::tells(&told, now());
        fits(&text);
        assert!(text.contains(part), "{text}");
        assert!(
            text.contains("Answered, 12 minutes after you asked:\n"),
            "{text}"
        );
        // When it came is not known after an opening, and the question is gone after its end.
        let later = Tells {
            came: None,
            ..told.clone()
        };
        assert!(asked::tells(&later, now()).contains("\nThe answer:\n"));
        let late = Tells {
            what: Stands::Late,
            text: None,
            asked: None,
            ..told
        };
        let text = asked::tells(&late, now());
        fits(&text);
        assert!(
            text.replace('\n', " ")
                .contains("came after its question had ended"),
            "{text}"
        );
    }
}

#[test]
fn a_connection_with_and_without_a_question_is_said_in_full() {
    for asks in [true, false] {
        for known in [true, false] {
            fits(&super::joining::joined(PROJECT, NAME, known, asks));
        }
    }
    let text = super::joining::joined(PROJECT, NAME, true, true);
    assert!(text.contains(&format!("If {NAME} answers")), "{text}");
}

/// The window puts `* ` before its news. With every length of the names, so that each place where
/// a line can break comes to the edge once.
#[test]
fn news_fits_the_window_with_the_mark_before_it() {
    use super::attempt::{self, Over};
    use super::{digits, joining, using, words};
    for long in 1..=PROJECT.len() {
        let project = &PROJECT[..long];
        for name in [&NAME[..3], &NAME[..11], NAME] {
            let mut row = row(None);
            (row.project, row.whom) = (project.into(), name.into());
            let about = || digits::About {
                project,
                typed: name,
                folder: "/synthetic/project",
                until: now(),
            };
            let several = [project.to_owned(), PROJECT.to_owned()];
            let mut asked = waits(1, name, 30);
            asked.project = project.into();
            let mut all = vec![
                digits::used(about()),
                digits::unmade(about()),
                digits::late(about()),
                digits::changed(name, &several),
                digits::connected(project, name, true, None),
                digits::connected(project, name, false, Some(3)),
                joining::accepted(project, name),
                using::waiting(project, name, "4821", Some("30 Dec at 14:32")),
                words::closed(&row),
                opened::arrived(&asked, 12),
            ];
            for (known, asks) in [(true, true), (true, false), (false, true), (false, false)] {
                all.push(joining::joined(project, name, known, asks));
            }
            for why in [
                Over::Refused,
                Over::Late,
                Over::Stopped,
                Over::Changed,
                Over::Unfinished,
                Over::Room,
                Over::Left,
            ] {
                all.push(joining::not_connected(&attempt::Row {
                    id: "0".repeat(32),
                    project: project.into(),
                    from: name.into(),
                    why,
                    asks: true,
                }));
            }
            for text in all {
                assert!(!text.starts_with("* "), "{text}");
                fits(&format!("* {text}"));
            }
        }
    }
}

fn waits(n: usize, whom: &str, hours: i64) -> opened::Waits {
    opened::Waits {
        key: opened::Key {
            share: whom.into(),
            question: n.to_string(),
        },
        project: "payments-api".into(),
        whom: whom.into(),
        ends: now() + time::Duration::hours(hours),
        connecting: false,
        text: format!("Is it number {n}?\n\u{1b}[2J{}", "synthetic ".repeat(12)),
    }
}

#[test]
fn the_list_of_what_waits_shows_how_each_begins() {
    let mut all: Vec<_> = (1..12).map(|n| waits(n, "ana", 30)).collect();
    all.insert(0, waits(12, "ben", 2));
    let number = |key: &opened::Key| key.question.parse().unwrap();
    let text = opened::list(&all, false, now(), number);
    fits(&text);
    for line in text.lines().filter(|l| l.contains(" | ")) {
        assert!(
            line.chars().count() <= 80 && line.contains('\u{2026}'),
            "{line}"
        );
    }
    assert!(
        text.starts_with(
            "12 questions wait for you.\npayments-api, from ben:\n  12  | Is it number 12?"
        ),
        "{text}"
    );
    // Only what ends within a day says so, on a line of its own.
    let end = crate::cli::local_exact(now() + time::Duration::hours(2), now());
    assert_eq!(text.matches("ends ").count(), 1, "{text}");
    assert!(text.contains(&format!("\n        ends {end}\n")), "{text}");
    assert_eq!(text.matches("payments-api, from ana:").count(), 1, "{text}");
    assert_eq!(text.matches("Is it number").count(), 10, "{text}");
    assert!(
        text.contains("2 more. To see them:  questions all\n"),
        "{text}"
    );
    let text = opened::list(&all, true, now(), number);
    assert_eq!(text.matches("Is it number").count(), 12, "{text}");
    assert!(!text.contains(" more."), "{text}");
}

/// An ended question says that the owner may not have seen it only where that is so: not where it
/// never left, where that is not known, or where the owner's inbox answered or did not take it.
#[test]
fn an_ended_question_says_when_it_may_not_have_been_seen() {
    let ended = |what| {
        let told = Tells {
            text: None,
            ..tells(what)
        };
        let text = asked::tells(&told, now());
        fits(&text);
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let seen =
        format!("has ended. No answer arrived. {NAME} may not have seen your question. To ask");
    let text = ended(Stands::Over(How::Sent));
    assert!(text.contains(&seen), "{text}");
    for (what, end) in [
        (Stands::Over(How::NotSent), "It was not sent."),
        (Stands::Over(How::Withdrawn), "It was not sent."),
        (
            Stands::Over(How::Unknown),
            "It may have been sent. No answer arrived.",
        ),
        (Stands::Over(How::NotTaken), "No answer arrived."),
        (Stands::Over(How::Answered), "No answer arrived."),
        (Stands::Late, "No answer arrived."),
    ] {
        let text = ended(what);
        let part = format!("has ended. {end} To ask again:");
        assert!(text.contains(&part), "{what:?}: {text}");
    }
}

/// Two of one minute that ended are told apart, without a word of either.
#[test]
fn an_ended_question_says_which_of_its_minute_it_was() {
    for (place, which) in [
        (None, "question"),
        (Some(1), "first question"),
        (Some(2), "second question"),
        (Some(3), "third question"),
        (Some(20), "question 20"),
    ] {
        let told = Tells {
            text: None,
            ..tells(Stands::Over(How::Sent))
        };
        let text = asked::tells_which(&told, place, now());
        assert_eq!(asked::tells(&told, now()) == text, place.is_none());
        fits(&text);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.starts_with(&format!("Your {which} to {PROJECT} of ")),
            "{text}"
        );
    }
}

#[test]
fn both_sides_see_in_their_lists_what_is_open() {
    let asked = |open, today| super::attempt::Line {
        open,
        today,
        ..line()
    };
    let text = super::using::list(&[asked(1, 3)]);
    let part = "connected, 1 question not answered yet, 3 of 20 asked today";
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains(part), "{text}");
    let wide = text.lines().filter(|l| !l.starts_with("From "));
    assert!(wide.clone().all(|l| l.chars().count() <= 80), "{text}");
    assert!(super::using::list(&[asked(0, 0)]).contains("    connected\n"));
}

/// Every way to type it, against who and what has the name.
#[test]
fn a_word_after_ask_means_one_thing_or_nothing_is_asked() {
    use super::asked::{means, Contact, Means};
    let contact = |linked| Contact {
        pairing_id: "pairing-0001".into(),
        linked,
    };
    let rest = |text: &str| -> Vec<String> { text.split_whitespace().map(Into::into).collect() };
    let from = format!("from {NAME}");
    let project = |text: &str| Means::Project(vec![line()], text.to_owned());
    for (who, named, typed, is) in [
        (None, false, "Is it?", Means::Nothing),
        (None, true, "Is it?", project("Is it?")),
        (None, true, &*from, project("")),
        (None, true, "from where?", project("from where?")),
        (Some(false), false, "Is it?", Means::Person),
        (Some(false), false, &*from, Means::Person),
        (Some(false), true, "Is it?", Means::Both(vec![line()])),
        (Some(false), true, "", Means::Both(vec![line()])),
        (Some(false), true, "from where?", Means::Both(vec![line()])),
        (Some(false), true, &*from, project("")),
        (Some(false), true, "--project general Is it?", Means::Person),
        (Some(true), false, "Is it?", Means::Person),
        (Some(true), true, "Is it?", project("Is it?")),
    ] {
        let lines = if named { vec![line()] } else { vec![] };
        let who = who.map(contact);
        assert_eq!(
            means(who.as_ref(), lines, &rest(typed)),
            is,
            "{who:?} {named} {typed}"
        );
    }
}

/// A contact's name counts its capitals and a project's does not: each command has its own.
#[test]
fn each_command_after_a_shared_name_reaches_its_own() {
    let bo = super::attempt::Line {
        project: "Bo".into(),
        ..line()
    };
    let text = super::asked::both("bo", &[bo]);
    assert!(
        text.contains("  ask bo --project general <question>"),
        "{text}"
    );
    assert!(text.contains(&format!("  ask Bo from {NAME}")), "{text}");
}

/// How long it took ends when it came, and not when it is shown. With a clock that was set
/// back meanwhile nothing is said of it.
#[test]
fn the_time_of_an_answer_ends_when_it_came() {
    for (came, says) in [(5, "Answered, 5 minutes after"), (-5, "The answer:")] {
        let mut tells = tells(super::asking::Stands::Answered);
        tells.says = Some(super::answer::Says::Line {
            text: "Yes.".into(),
        });
        tells.asked = Some(now());
        tells.came = Some(now() + time::Duration::minutes(came));
        let text = super::asked::tells(&tells, now() + time::Duration::hours(3));
        assert!(text.contains(says), "{text}");
    }
}

#[test]
fn an_opening_says_who_is_still_connecting() {
    let mut row = row(None);
    fits(&super::words::still_connecting(&row));
    row.saved = 1;
    let text = super::words::still_connecting(&row);
    fits(&text);
    assert!(text.contains("1 saved answer waits"), "{text}");
}
