use super::super::link::Making;
use super::*;
use crate::relay::Origin;

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
}

fn link(project: &str, from: &str) -> Link {
    let relay = Origin::parse("https://relay.example.org").unwrap();
    let making = Making {
        relay: &relay,
        owner: "@sam:relay.example.org",
        device: "SAMDEV",
        key: &"A".repeat(43),
        master: &"I".repeat(43),
        invite: Some("synthetic-invite"),
        until: now(),
        project,
        from,
    };
    Link::make(making, false).unwrap()
}

fn new() -> Account {
    Account::New("@k3v9x2:relay.example.org".into())
}

fn asked(next: Next) -> (String, bool) {
    match next {
        Next::Ask { text, fresh } => (text, fresh),
        Next::Known => panic!("known"),
        Next::Stop(text) => panic!("stopped: {text}"),
        Next::Use { .. } => panic!("used"),
    }
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn only_two_yeses_use_the_link_and_the_question_is_the_one_shown() {
    let (mut using, first) = Using::start(link("payments-api", "sam"), new(), None);
    assert!(first.contains("Did sam send you this link"), "{first}");
    assert!(flat(&first).contains("an account on relay.example.org. It is made at the end"));
    assert!(matches!(using.answer(" y ", now()), Next::Known));
    let (words, fresh) = asked(using.answer("  Can a refund be partial?  ", now()));
    assert!(words.contains("another way") && !fresh);
    let (all, fresh) = asked(using.answer("split, remainder", now()));
    assert!(fresh, "a yes typed ahead is no answer");
    for part in [
        "https://relay.example.org",
        "@k3v9x2:relay.example.org",
        "payments-api",
        "sam (@sam:relay.example.org)",
        "Can a refund be partial? (split, remainder)",
        "before the digits are compared",
    ] {
        assert!(flat(&all).contains(part), "{part}: {all}");
    }
    let Next::Use { question, link, .. } = using.answer("y", now()) else {
        panic!("not used");
    };
    let question = question.unwrap();
    assert_eq!(
        question.text(),
        "Can a refund be partial? (split, remainder)"
    );
    assert_eq!(link.invite(), Some("synthetic-invite"));
}

#[test]
fn anything_but_a_yes_stops_and_says_that_nothing_was_used() {
    for no in ["", "n", "yess", "ye", "0", "sam"] {
        let (mut using, _) = Using::start(link("payments-api", "sam"), new(), None);
        // A Return alone may be the one after the paste: it is asked about once, afresh.
        if no.is_empty() {
            let (again, fresh) = asked(using.answer(no, now()));
            assert!(again.contains(ONLY_RETURN) && fresh, "{again}");
        }
        let Next::Stop(text) = using.answer(no, now()) else {
            panic!("{no:?} went on");
        };
        assert!(flat(&text).contains("hasn't used the link"), "{text}");
        let (mut using, _) = Using::start(link("payments-api", "sam"), new(), None);
        using.answer("y", now());
        let (all, _) = asked(using.answer("", now()));
        assert!(!all.contains("question:") && !all.contains("confidential"));
        let Next::Stop(text) = using.answer(no, now()) else {
            panic!("{no:?} went on");
        };
        assert!(flat(&text).contains("Nothing was made or sent"), "{text}");
    }
}

#[test]
fn a_question_that_is_too_long_is_asked_again_and_never_cut() {
    let (mut using, _) = Using::start(link("payments-api", "sam"), new(), None);
    using.answer("y", now());
    let (again, _) = asked(using.answer(&"x".repeat(MAX_TEXT + 1), now()));
    assert!(again.contains("at most 2000 characters"), "{again}");
    asked(using.answer(&"x".repeat(MAX_TEXT), now()));
    // With the words it is too long: the question itself is asked for again.
    let (again, _) = asked(using.answer("more", now()));
    assert!(again.contains("at most 2000 characters"), "{again}");
    let (all, fresh) = asked(using.answer("", now()));
    assert!(fresh && all.contains("Do it?"));
}

/// The first question and the words added to it: what is shown before the yes is what is sent.
#[test]
fn a_wide_space_in_a_typed_question_is_an_ordinary_one() {
    let (mut using, _) = Using::start(link("payments-api", "sam"), new(), None);
    using.answer("y", now());
    asked(using.answer("\u{3000}明日\u{3000}晴れ？  a \u{3000}b", now()));
    let (shown, fresh) = asked(using.answer("天気\u{3000}空", now()));
    let sent = "明日 晴れ？  a  b (天気 空)";
    assert!(fresh && shown.contains(sent), "{shown}");
    let Next::Use { question, .. } = using.answer("y", now()) else {
        panic!("not used")
    };
    assert_eq!(question.unwrap().text(), sent);
}

/// A question that was not typed here is not changed: its wide space is shown as what it is.
#[test]
fn a_wide_space_in_a_received_question_stays_and_is_shown_as_its_escape() {
    let text = "明日\u{3000}晴れ？";
    let question = Question::ask(text, now()).unwrap();
    assert_eq!(question.text(), text);
    let shown = crate::share::reply::marked(question.text());
    assert_eq!(shown, "   | 明日\\u{3000}晴れ？\n");
}

#[test]
fn an_account_that_exists_is_kept_and_nobody_is_told_of_a_new_one() {
    let kept = || Account::Kept("@ana:relay.example.org".into());
    let beside = Beside {
        name: "sam".into(),
        projects: vec!["payments-api".into()],
        ends: vec![("payments-api".into(), "stop payments-api".into())],
    };
    for beside in [None, Some(beside)] {
        let known = beside.is_some();
        let (mut using, first) = Using::start(link("design-notes", "sam"), kept(), beside);
        assert!(flat(&first).contains("You keep the account you have. No new one is made."));
        assert!(!first.contains("you get an account"));
        assert_eq!(
            flat(&first).contains("names the same account as payments-api: @sam:relay.example.org"),
            known
        );
        using.answer("y", now());
        let (all, _) = asked(using.answer("", now()));
        assert!(flat(&all).contains("you keep the one you have: @ana:relay.example.org"));
    }
}

#[test]
fn every_line_fits_and_no_screen_has_the_invitation() {
    let long = link(&"p".repeat(40), "Zo\u{eb} of the long name");
    // A name with a character that turns the line around makes no link at all.
    let short = link("a", "s");
    let mut all = Vec::new();
    for link in [long, short] {
        for why in [
            Unfit::Own,
            Unfit::Late,
            Unfit::OtherRelay,
            Unfit::Here { over: false },
            Unfit::Here { over: true },
            Unfit::NotThisInbox,
            Unfit::Taken("payments-api".into(), "sam".into()),
            Unfit::Coded("sam".into()),
            Unfit::Changed("sam".into()),
        ] {
            all.push(unfit(&link, &why));
        }
        all.push(waiting(
            link.project(),
            link.from(),
            "0482",
            Some("on 1 January"),
        ));
        all.push(waiting(link.project(), link.from(), "0482", None));
        for unreached in [false, true] {
            all.push(unsent(&Line {
                unreached,
                ..line(link.project(), link.from(), None, false)
            }));
        }
        let (mut using, first) = Using::start(link, new(), None);
        all.push(first);
        using.answer("y", now());
        all.push(using.question());
        all.push(asked(using.answer(&"long words ".repeat(20), now())).0);
        all.push(asked(using.answer("", now())).0);
    }
    for text in all {
        assert!(!text.contains("AIP1-LINK"));
        assert!(!text.contains("synthetic-invite"), "{text}");
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    }
}

#[test]
fn a_name_that_is_taken_with_this_person_is_asked_for_again() {
    let kept = Account::Kept("@ana:relay.example.org".into());
    let beside = Beside {
        name: "sam".into(),
        projects: vec!["payments-api".into(), "notes".into(), "other".into()],
        ends: vec![
            ("payments-api".into(), "stop payments-api".into()),
            ("other".into(), "stop other from sam".into()),
        ],
    };
    let (mut using, _) = Using::start(link("Payments-API", "sam"), kept, Some(beside));
    let (text, _) = asked(using.answer("y", now()));
    // The command has the name as it is called here.
    let how = "You already have a Payments-API with sam. If you know sam ended that one: press \
               Return, then type  stop payments-api  After that type  connect  and paste the \
               link again. \
               Type another name for this one, or press Return to stop:";
    assert_eq!(flat(&text), flat(how));
    assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    let (text, _) = asked(using.answer("other", now()));
    assert!(
        text.contains("press Return, then type\n  stop other from sam\nAfter that type"),
        "{text}"
    );
    // What this inbox shares with them itself.
    let (text, _) = asked(using.answer("notes", now()));
    let plain = "You already have a notes with sam. Type another name for this one, or press \
                 Return to stop:";
    assert_eq!(flat(&text), plain);
    for (bad, says) in [
        ("PAYMENTS-api", "You already have a PAYMENTS-api with sam."),
        ("notes", "You already have a notes with sam."),
        ("my notes", "A name is one word"),
        (&"x".repeat(65), "A name is one word"),
        ("a\u{202e}b", "A name is one word"),
    ] {
        let (text, _) = asked(using.answer(bad, now()));
        assert!(text.starts_with(says), "{text}");
    }
    assert!(matches!(using.answer("sams-api", now()), Next::Known));
    let (all, _) = asked(using.answer("", now()));
    assert!(all.contains("Payments-API, called sams-api here"), "{all}");
    let Next::Use { called, .. } = using.answer("y", now()) else {
        panic!("not used");
    };
    assert_eq!(called, "sams-api");
}

#[test]
fn a_link_is_read_alone_or_once_in_its_message() {
    let one = link("payments-api", "sam");
    let text = one.text();
    let message = format!("Hi!\n\nYour link:\n  {text}\n\nIt works once.\n");
    for good in [&text, &message] {
        assert!(read(good.as_bytes(), false).as_ref() == Some(&one));
    }
    let cut = &text[..text.len() - 3];
    for bad in [
        "",
        "AIP1-LINK-",
        cut,
        &format!("{text} {text}"),
        &format!("x{text}"),
    ] {
        assert!(read(bad.as_bytes(), false).is_none());
    }
    assert!(!NOT_WHOLE.contains(&text));
}

fn line(project: &str, name: &str, digits: Option<&str>, connected: bool) -> Line {
    Line {
        id: "0".repeat(32),
        project: project.into(),
        theirs: project.into(),
        from: name.into(),
        name: name.into(),
        owner: format!("@{name}:relay.example.org"),
        digits: digits.map(str::to_owned),
        connected,
        linked: connected,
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

#[test]
fn the_list_shows_the_digits_only_while_they_are_waited_for() {
    let text = list(&[
        Line {
            linked: true,
            ..line("notes", "sam", Some("0482"), false)
        },
        line("payments-api", "sam", None, true),
        Line {
            theirs: "payments-api".into(),
            ..line("kims-api", "kim", Some("4821"), false)
        },
        line("other", "zoe", None, false),
    ]);
    assert_eq!(text.matches("From sam").count(), 1);
    for part in [
        "notes    waits for sam\n    Your 4 digits: 0482\n",
        "payments-api    connected",
        "From sam (@sam:relay.example.org), linked, not verified\n",
        "kims-api    waits for kim\n    Send kim:  payments-api: 4821\n",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(text.contains("From zoe (@zoe:relay.example.org), not connected yet\n"));
    assert!(text.contains("other    not connected yet") && list(&[]).is_empty());
}

#[test]
fn a_request_shows_when_its_link_ends_and_whether_the_relay_has_it() {
    if !crate::cli::times_tests::on_clock(
        "share::using::tests::a_request_shows_when_its_link_ends_and_whether_the_relay_has_it",
        "UTC",
    ) {
        return;
    }
    let until = OffsetDateTime::from_unix_timestamp(1_900_000_000).ok();
    let of = |project: &str| Line {
        until,
        ..line(project, "sam", Some("1741"), false)
    };
    let ends = "until 17 March, 17:46:40 (UTC)";
    let text = list(&[of("payments-api")]);
    let row = format!("  payments-api    waits for sam, {ends}\n    Your 4 digits: 1741\n");
    assert!(text.ends_with(&row), "{text}");
    // Where the project's name takes the room, it stands alone.
    let long = "p".repeat(64);
    let text = list(&[of(&long)]);
    let row = format!("  {long}\n    waits for sam, {ends}\n    Your 4 digits: 1741\n");
    assert!(text.ends_with(&row), "{text}");
    // What is sent stays whole: the owner's name for it and the digits, on one line.
    let other = Line {
        theirs: long.clone(),
        ..of("other")
    };
    let text = list(&[other]);
    let row = format!("    Send sam:\n      {long}: 1741\n");
    assert!(text.ends_with(&row), "{text}");
    for (project, name) in [(&*long, "bartholomew-of-synthetic"), ("other", &*long)] {
        for connected in [false, true] {
            let text = list(&[Line {
                until,
                theirs: long.clone(),
                open: 12,
                today: 20,
                ..line(project, name, Some("0031"), connected)
            }]);
            let wide = text
                .lines()
                .filter(|l| !l.starts_with("From ") && !l.contains(&long));
            assert!(wide.clone().all(|l| l.chars().count() <= 80), "{text}");
            assert!(
                connected || text.lines().any(|l| l.ends_with(": 0031")),
                "{text}"
            );
        }
    }
    // Not sent, as far as is known: said once, and not "not connected yet" again.
    let saved = Line {
        digits: None,
        unsent: true,
        ..of("payments-api")
    };
    let text = list(std::slice::from_ref(&saved));
    assert!(text.contains("payments-api    the relay may not have your request yet\n"));
    assert_eq!(text.matches("not connected yet").count(), 1);
    let away = Line {
        unreached: true,
        ..saved.clone()
    };
    let (unclear, away) = (unsent(&saved), unsent(&away));
    assert!(unclear.starts_with("I don't know yet whether the relay has your request"));
    let says = "I couldn't get a complete reply from the relay, so I don't know yet whether it has your \
                request to connect to payments-api, shared by sam. Keep this inbox running. It tries again by \
                itself. If the relay accepts the request in time, you will see the 4 digits.";
    assert_eq!(flat(&away), says);
    assert!(not_known(false).starts_with("I don't know yet whether your account was made."));
    let says = "I couldn't get a complete reply from the relay, so I don't know yet whether your \
                account was made. Keep this inbox running. It checks again by itself.";
    assert_eq!(flat(&not_known(true)), says);
    for text in [unclear, away, not_known(true), not_known(false)] {
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    }
}

#[test]
fn each_line_of_which_one_is_a_command_that_means_one() {
    let row = |whom: &str| Row {
        project: "payments-api".into(),
        folder: "/synthetic".into(),
        whom: whom.into(),
        until: now(),
        link: super::super::acts::LinkState::Connected,
        revision: String::new(),
        ended: None,
        lost: None,
        link_id: None,
        waiting: 0,
        cut: 0,
        leaves: false,
        saved: 0,
    };
    let mine = [line("payments-api", "sam", None, true)];
    // Each line says whose it is, also when the same person shares both ways.
    for whom in ["ana", "sam"] {
        assert_eq!(
            which(&[row(whom)], &mine),
            format!(
                "There are two called payments-api. Which one do you mean?\n\
                 \x20 stop payments-api with {whom}    you share it with {whom}\n\
                 \x20 stop payments-api from sam    sam shares it with you\n\
                 Nothing was ended."
            )
        );
    }
}

#[test]
fn a_project_whose_name_no_command_can_take_gets_one_that_can() {
    let (mut using, _) = Using::start(link("my notes", "sam"), new(), None);
    let (text, _) = asked(using.answer("y", now()));
    assert!(text.starts_with("A name is one word: letters, digits, - or _."));
    assert!(matches!(using.answer("notes", now()), Next::Known));
    let (all, _) = asked(using.answer("", now()));
    assert!(all.contains("my notes, called notes here"), "{all}");
}

/// Held because its owner's leaving is missing: said in the list, and once with the one command
/// that ends exactly that connection, whole on a line of its own.
#[test]
fn a_connection_whose_leaving_is_missing_says_so() {
    let mut held = line("payments-api", "sam", None, true);
    held.leaving = Some(Leaving::Missing);
    held.open = 1;
    for (leaving, says) in [
        (Leaving::Missing, "waits until the relay's history is clear"),
        (
            Leaving::Ending,
            "ending: the relay shows that sam's account has left",
        ),
    ] {
        held.leaving = Some(leaving);
        let text = list(std::slice::from_ref(&held));
        assert!(
            text.contains(&format!("payments-api    {says}\n")),
            "{text}"
        );
    }
    let long = "p".repeat(60);
    for project in ["payments-api", &*long] {
        let text = missing(project, "sam");
        assert!(
            text.contains(&format!("\n  stop {project} from sam\n")),
            "{text}"
        );
        assert!(text.contains("Nothing is sent or received for any contact right now."));
        for line in text
            .lines()
            .filter(|l| !l.starts_with("  ") && !l.contains(&long))
        {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }
}
