//! Synthetic project and questions only.

use super::super::copy::{stage, Staged};
use super::super::{fs, Choice};
use super::*;

struct Place(std::path::PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const REFUNDS: &str = "# Refunds\n\nA refund can be partial. Send `amount` in cents.\nThe rest \
                       stays refundable.\n";

fn project(name: &str) -> (Place, Staged) {
    let at = std::env::temp_dir().join(format!("aip-reply-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&at);
    let (docs, inbox) = (at.join("project/docs"), at.join("inbox"));
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(
        at.join("project/README.md"),
        "# Payments\n\nSynthetic invite.\n",
    )
    .unwrap();
    std::fs::write(docs.join("refunds.md"), REFUNDS).unwrap();
    let long = format!("# Ledger\n\n{}", "ledger\u{1b}[31m row\n".repeat(20));
    std::fs::write(docs.join("ledger.md"), long).unwrap();
    std::fs::write(docs.join("wide.md"), "wideword ".repeat(1000)).unwrap();
    let many: String = (1..=7)
        .map(|n| format!("## Part {n}\n\nmanyword\n\n"))
        .collect();
    std::fs::write(docs.join("many.md"), many).unwrap();
    let staged = stage(&at.join("project"), &Choice::ReadmeAndDocs, &inbox).unwrap();
    (Place(at), staged)
}

fn start(staged: Staged, text: &str) -> (Reply, String) {
    start_with(staged, text, None)
}

fn start_with(staged: Staged, text: &str, connecting: Option<Times>) -> (Reply, String) {
    let made = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_798_200_000);
    let about = About {
        project: "payments-api".into(),
        whom: "ana".into(),
        from: "sam".into(),
        made,
        connecting,
        place: (2, 3),
    };
    let question = Question::ask(text, made).unwrap();
    let (reply, next) = Reply::start(about, question, staged.snapshot);
    (reply, asked(next))
}

fn asked(next: Next) -> String {
    match next {
        Next::Ask(text) => text,
        other => panic!("{other:?}"),
    }
}

fn confirm(next: Next) -> String {
    match next {
        Next::Confirm(text) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_passage_is_picked_seen_whole_and_sent_only_with_a_y() {
    let (_place, staged) = project("pick");
    let (mut reply, text) = start(staged, "Can a refund be partial?");
    let first =
        "ana asks (2 of 3):\n   | Can a refund be partial?\n\nPlaces that may answer it (1 \
                 of 1 shown):\n  1  docs/refunds.md, lines 1-4\n";
    assert!(text.starts_with(first) && text.ends_with(MENU), "{text}");
    let shown = confirm(reply.line("1"));
    let want = "To ana, about payments-api, this and nothing else:\n   | # Refunds\n   | \n   | A \
                refund can be partial. Send `amount` in cents.\n   | The rest stays \
                refundable.\n   from docs/refunds.md, lines 1-4, copied 25 December (UTC)\nSend it? [y = \
                send / Return = back] ";
    assert_eq!(shown, want);
    // Anything but a y goes back, and a y at the menu is a search.
    for no in ["", "n", "yes", "1"] {
        assert_eq!(asked(reply.line(no)), format!("Nothing was sent.\n{MENU}"));
        confirm(reply.line("1"));
    }
    asked(reply.line(""));
    assert!(asked(reply.line("y")).starts_with("No passage found in the 5 files."));
    asked(reply.line("refund"));
    confirm(reply.line(" 1, 1 "));
    let Next::Said(Says::Quote { passages, copied }) = reply.line("y") else {
        panic!()
    };
    assert_eq!((passages.len(), &*passages[0].text), (1, REFUNDS));
    assert_eq!(copied, "2026-12-25T12:00:00Z");
}

/// The same choices whether something was found or not, and each "no" is said only by the owner.
#[test]
fn nothing_found_changes_no_choice_and_says_nothing_by_itself() {
    let (_place, staged) = project("nothing");
    let (mut reply, text) = start(staged, "Synonymless zebra?");
    assert!(text.ends_with(&format!("\nNo passage found in the 5 files.\n{MENU}")));
    assert!(asked(reply.line("1")).starts_with("There is no place to pick."));
    let shown = confirm(reply.line("n"));
    assert!(shown.contains(":\n   Nothing in what sam shared answers this.\nSend it?"));
    assert!(reply.line("y") == Next::Said(Says::NothingShared {}));
    let shown = confirm(reply.line("x"));
    assert!(shown.contains(":\n   sam sent no answer to this one.\nSend it?"));
    assert!(reply.line("y") == Next::Said(Says::NoAnswer {}));
    assert!(reply.line("") == Next::Later);
}

/// A command typed at the menu is searched for like any words, and that is said, found or not.
#[test]
fn a_command_at_the_menu_is_said_to_be_only_searched_for() {
    let (_place, staged) = project("command");
    let (mut reply, _) = start(staged, "Synonymless zebra?");
    let text = asked(reply.line(" quit "));
    let want = "No passage found in the 5 files.\n\"quit\" was searched for, not carried out. \
                To leave this question, press Return:\nit keeps waiting. Then type  quit\n";
    assert_eq!(text, format!("{want}{MENU}"));
    let more = [
        "links",
        "questions",
        "open",
        "open 3",
        "take back",
        "add invitations",
    ];
    for typed in more {
        let text = asked(reply.line(typed));
        assert!(
            text.contains(&format!("\"{typed}\" was searched for, not")),
            "{text}"
        );
        assert!(
            text.ends_with(&format!("Then type  {typed}\n{MENU}")),
            "{text}"
        );
        assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
    }
    for words in ["quit now", "open refund", "refund", "y"] {
        let text = asked(reply.line(words));
        assert!(!text.contains("not carried out"), "{text}");
    }
    // Also when a file has that word.
    let text = asked(reply.line("invite"));
    assert!(
        text.starts_with("Places that may answer it (1 of 1 shown):"),
        "{text}"
    );
    assert!(
        text.ends_with(&format!("Then type  invite\n{MENU}")),
        "{text}"
    );
    assert!(reply.line("") == Next::Later);
}

#[test]
fn a_line_of_ones_own_is_shown_as_that() {
    let (_place, staged) = project("own");
    let (mut reply, _) = start(staged, "Synonymless zebra?");
    asked(reply.line("w"));
    assert_eq!(asked(reply.line("")), MENU);
    asked(reply.line("w"));
    let again = asked(reply.line(&"a".repeat(MOST_LINE + 1)));
    assert!(again.starts_with("That is not one line of at most 300"));
    let shown = confirm(reply.line("Not yet. It is planned for March."));
    let want = "To ana, about payments-api:\n   | Not yet. It is planned for March.\nWritten by \
                you, outside the shared files. Only send what you could publish.\nSend it? [y = \
                send / Return = back] ";
    assert_eq!(shown, want);
    let text = "Not yet. It is planned for March.".into();
    assert!(reply.line("y") == Next::Said(Says::Line { text }));
}

/// The list is cut and the text before the yes is not; nothing in either reaches the terminal as
/// more than text; what is too long for one answer is not offered as one.
#[test]
fn a_long_place_is_whole_before_the_yes_and_a_too_long_one_is_refused() {
    let (_place, staged) = project("long");
    let (mut reply, text) = start(staged, "Where is the ledger?");
    assert!(
        text.contains("     (10 more lines, shown before you send)\n"),
        "{text}"
    );
    let shown = confirm(reply.line("1"));
    assert_eq!(shown.matches("row\n").count(), 20);
    assert!(!text.contains('\u{1b}') && !shown.contains('\u{1b}'));
    asked(reply.line(""));
    asked(reply.line("wideword"));
    let refused = asked(reply.line("1"));
    assert!(
        refused.starts_with("That place is too long for one answer. Pick another one, or write"),
        "{refused}"
    );
    for wrong in ["0", "2", "99999999999999999999999999"] {
        let text = asked(reply.line(wrong));
        assert!(text.starts_with("There is one place, 1."), "{text}");
    }
}

#[test]
fn the_list_says_when_there_are_more_places() {
    let (_place, staged) = project("many");
    let (mut reply, text) = start(staged, "manyword?");
    let more = "Places that may answer it (5 of 7 shown; search with your own words to find \
                others):\n";
    assert!(text.contains(more), "{text}");
    let shown = confirm(reply.line("5 1"));
    let at = |place: &str| shown.find(place).unwrap();
    assert!(at("| ## Part 5") < at("| ## Part 1") && shown.matches("copied").count() == 2);
}

#[test]
fn a_copy_that_can_not_be_trusted_shows_no_text_to_say_yes_to() {
    let (_place, staged) = project("copy");
    let (mut reply, _) = start(staged, "Can a refund be partial?");
    fs::faults::while_failing(24, || {
        assert!(reply.line("1") == Next::Unread);
    });
}

/// Both times stand there to the second as they are bound, each once, and one if they are one.
#[test]
fn the_two_times_are_said_as_they_are_bound() {
    let connect = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_930_000_010);
    for later in [0, 1] {
        let send = connect + time::Duration::seconds(later);
        let (_place, staged) = project(&format!("times-{later}"));
        let times = Some(Times { connect, send });
        let (mut reply, _) = start_with(staged, "Can a refund be partial?", times);
        let shown = confirm(reply.line("n"));
        let flat = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        let now = OffsetDateTime::now_utc();
        let [connect, send] = [connect, send].map(|t| crate::cli::local_exact(t, now));
        let says = match later {
            0 => format!(
                "This works until {connect}, on this computer's clock. If ana is not connected by \
                 then, or the answer not sent, it is deleted."
            ),
            _ => format!(
                "ana has to be connected by {connect}, on this computer's clock. If still waiting \
                 to connect then, the saved answer is deleted. Once connected in time, it can be \
                 sent until {send}."
            ),
        };
        assert!(flat.contains(&says), "{shown}");
        assert!(shown.lines().all(|l| l.chars().count() <= 80), "{shown}");
    }
}
