use std::path::{Path, PathBuf};

use time::OffsetDateTime;

use super::super::choose::Choice;
use super::super::copy::{self, Staged};
use super::super::link::Making;
use super::*;
use crate::relay::Origin;

struct Place(PathBuf);

impl Place {
    fn staged(name: &str) -> (Place, Staged) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("message-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("project/docs")).unwrap();
        std::fs::create_dir_all(root.join("inbox")).unwrap();
        let text = "# Refunds\n\nThe refund endpoint takes the amount in cents.\n\n\
                    # Colours\n\nA synthetic \u{1b}[31mred line about colours.\n";
        std::fs::write(root.join("project/docs/refunds.md"), text).unwrap();
        let place = Place(root);
        let (from, to) = (place.0.join("project"), place.0.join("inbox"));
        let staged = copy::stage(&from, &Choice::ReadmeAndDocs, &to).unwrap();
        (place, staged)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = copy::sweep(&self.0.join("inbox"), &[]);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(place: &Place, staged: &Staged) -> Snapshot {
    let inbox = place.0.join("inbox");
    copy::open(&inbox, &staged.revision, staged.snapshot.digest()).unwrap()
}

fn link(invite: Option<&str>) -> Link {
    let relay = Origin::parse("https://relay.example.org").unwrap();
    let making = Making {
        relay: &relay,
        owner: "@sam:relay.example.org",
        device: "SYNTHETICDEV",
        key: &"A".repeat(43),
        master: &"I".repeat(43),
        invite,
        until: OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap(),
        project: "payments-api",
        from: "sam",
    };
    Link::make(making, false).unwrap()
}

/// The end of the share, ten days after the link's.
fn ends() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000 + 10 * 86_400).unwrap()
}

fn asked(next: Next) -> String {
    match next {
        Next::Ask(text) | Next::Confirm(text) => text,
        done => panic!("{done:?}"),
    }
}

#[test]
fn only_a_fresh_y_below_the_whole_example_includes_it() {
    let (place, staged) = Place::staged("yes");
    let question = "Do refunds take cents?";
    for (last, included) in [("y", true), ("", false)] {
        let (mut c, text) = Choosing::start(open(&place, &staged), "ana");
        assert!(text.contains("press Return to skip"));
        let found = asked(c.answer(question));
        assert!(found.contains("  1  docs/refunds.md, line"), "{found}");
        // A y before the example was shown is a word to look for, not a yes.
        assert!(!asked(c.answer("y")).contains("Include this example"));
        asked(c.answer(question));
        let shown = asked(c.answer("1"));
        assert!(shown.contains(question) && shown.contains("takes the amount in cents."));
        assert!(shown.contains("before the digits are checked"), "{shown}");
        for slip in ["Y", "yes", "1"] {
            assert!(matches!(c.answer(slip), Next::Confirm(_)), "{slip}");
        }
        let Next::Done(example) = c.answer(last) else {
            panic!("not decided");
        };
        assert_eq!(example.is_some(), included, "{last}");
        let text = message(&link(Some("synthetic")), ends(), example.as_ref());
        assert_eq!(text.contains("cents"), included);
        assert_eq!(text.contains("refunds.md"), included);
    }
    // Skipped at each question.
    for answers in [&[""][..], &[question, ""]] {
        let (mut c, _) = Choosing::start(open(&place, &staged), "ana");
        let last = answers.iter().map(|a| c.answer(a)).last();
        assert_eq!(last, Some(Next::Done(None)));
    }
}

#[test]
fn an_example_is_what_the_copy_holds_and_shown_as_plain_text() {
    let (place, staged) = Place::staged("plain");
    let (mut c, _) = Choosing::start(open(&place, &staged), "ana");
    assert!(asked(c.answer("elephants")).contains("Nothing in these files"));
    assert!(asked(c.answer(&"x".repeat(201))).contains("shorter"));
    asked(c.answer("Which colours?"));
    assert!(asked(c.answer("9")).contains("no such number"));
    let shown = asked(c.answer("1"));
    assert!(
        shown.contains("red line") && !shown.contains('\u{1b}'),
        "{shown}"
    );
    let Next::Done(Some(example)) = c.answer("y") else {
        panic!("not included");
    };
    let bytes = staged
        .snapshot
        .verified_span(0, example.first, example.last)
        .unwrap();
    let there = String::from_utf8(bytes).unwrap();
    let there: Vec<String> = there.lines().map(inert_text).collect();
    assert_eq!(example.lines, there);
    assert!(!message(&link(None), ends(), Some(&example)).contains('\u{1b}'));
}

#[test]
fn the_message_holds_the_link_once_and_no_command() {
    for (invite, start) in [
        (Some("synthetic"), JOIN),
        (None, "Open the inbox you used before"),
    ] {
        let link = link(invite);
        let text = message(&link, ends(), None);
        assert_eq!(text.matches(&link.text()).count(), 1);
        assert!(
            text.contains(start) && text.contains("It works once, until 17 March, 17:46:40 UTC."),
            "{text}"
        );
        assert_eq!(text.contains(INSTALL), invite.is_some());
        assert_eq!(text.contains(JOIN), invite.is_some());
        for line in text.lines() {
            assert!(
                !line.contains("curl") && !line.starts_with(['$', '#', '|']),
                "{line}"
            );
            let free = line.starts_with("AIP1-LINK-") || line.starts_with("https://");
            assert!(free || line.chars().count() <= 80, "{line}");
        }
    }
}

/// The link's end and the share's are two things, unless they are the same moment.
#[test]
fn the_message_names_the_end_of_the_link_and_of_the_share() {
    for invite in [Some("synthetic"), None] {
        let link = link(invite);
        let flat = |ends| {
            let text = message(&link, ends, None);
            assert!(
                !text.contains("The share")
                    || text
                        .lines()
                        .all(|l| l.starts_with("AIP1-LINK-") || l.chars().count() <= 80),
                "{text}"
            );
            text.replace('\n', " ")
        };
        let two =
            "It works once, until 17 March, 17:46:40 UTC. When you see the 4 digits, send them \
                   to me here. Once connected, you can ask more questions. The share ends by \
                   27 March, 17:46:40 UTC. It may end sooner. ";
        assert!(flat(ends()).ends_with(two), "{}", flat(ends()));
        let one =
            "This link works once. The link and the share both end by 17 March, 17:46:40 UTC. \
                   They may end sooner. When you see the 4 digits, send them to me here. Once \
                   connected, you can ask more questions. ";
        let same = flat(link.until().unwrap());
        assert!(same.ends_with(one), "{same}");
    }
}

#[test]
fn a_copy_that_changed_gives_no_example_and_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let change = |place: &Place, staged: &Staged| {
        let copies = place.0.join("inbox").join(copy::SHARES);
        let file = copies.join(&staged.revision).join("files/docs/refunds.md");
        let mode = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&file, mode).unwrap();
        std::fs::write(&file, "Another text about refunds.\n").unwrap();
    };
    // Before the search, and between the search and the choice.
    for (name, before) in [("changed-1", &[][..]), ("changed-2", &["refund amount"])] {
        let (place, staged) = Place::staged(name);
        let (mut choosing, _) = Choosing::start(open(&place, &staged), "ana");
        for line in before {
            asked(choosing.answer(line));
        }
        change(&place, &staged);
        let line = if before.is_empty() {
            "refund amount"
        } else {
            "1"
        };
        assert_eq!(choosing.answer(line), Next::Changed, "{name}");
    }
}
