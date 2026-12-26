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
    let Next::Use { question, link } = using.answer("y", now()) else {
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

#[test]
fn an_account_that_exists_is_kept_and_nobody_is_told_of_a_new_one() {
    let kept = || Account::Kept("@ana:relay.example.org".into());
    let beside = Beside {
        name: "sam".into(),
        project: Some("payments-api".into()),
    };
    for beside in [None, Some(&beside)] {
        let (mut using, first) = Using::start(link("design-notes", "sam"), kept(), beside);
        assert!(flat(&first).contains("You keep the account you have. No new one is made."));
        assert!(!first.contains("you get an account"));
        assert_eq!(
            flat(&first).contains("names the same account as payments-api: @sam:relay.example.org"),
            beside.is_some()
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
            Unfit::Here,
            Unfit::NotThisInbox,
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
        all.push(unsent(link.from()));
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
