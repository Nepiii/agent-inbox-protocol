//! `stop`, typed while the window asks something else. Two real inboxes and a real relay.

use super::answers::{answered, ask, became, sends, two, typed, SENT};
use super::*;
use agent_inbox::share::{decided::Became, opened};

/// The shares that have not ended, as project and person.
async fn live(sam: &Party) -> Vec<(String, String)> {
    let shares = sam.agent.shares().await.unwrap();
    let live = shares.all().iter().filter(|s| s.ended().is_none());
    live.map(|s| (s.project().to_owned(), s.whom().to_owned()))
        .collect()
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

const WAITS: &str = "The question you had open still waits. To open it: open 1";

/// The lines are typed at an open question and end that share; `sent`: so many answers left.
async fn stops(test: &str, lines: &str, sent: usize) {
    let mut t = two(&format!("stop-here-{test}")).await;
    let (_, screen) = typed(&mut t.sam, &format!("questions\nopen 1\n{lines}")).await;
    let text = flat(&screen);
    assert!(live(&t.sam).await.is_empty(), "{screen}");
    let ended = "What ana already received stays with ana.";
    assert_eq!(text.matches(ended).count(), 1, "{screen}");
    // The question's own words were searched for, once, and nothing after that.
    let searched = text.matches("Places that may answer it").count();
    let searched = searched + text.matches("No passage found").count();
    assert_eq!(searched, 1, "{screen}");
    let after = &text[text.find(ended).unwrap()..];
    for never in ["still waits", "Send it?", "Nothing was stopped"] {
        assert!(!after.contains(never), "{never}: {screen}");
    }
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), sent, "{screen}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_at_the_menu_ends_the_share() {
    stops("menu", "stop payments-api ana\n", 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_without_a_name_ends_the_only_share_of_that_project() {
    stops("one", "  stop   payments-api \n", 0).await;
}

/// The yes that was asked for is gone: a `y` after the stop says yes to nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_yes_ends_the_share_and_a_later_yes_sends_nothing() {
    stops("yes-after", "x\nstop payments-api with ana\ny\n", 0).await;
}

/// A yes that came first counts: that answer left before the share ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_yes_before_the_stop_counts() {
    stops("yes-before", "x\ny\nstop payments-api ana\n", 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_that_very_share_while_writing_ends_it() {
    stops("line", "w\nstop payments-api ana\n", 0).await;
}

/// A line that stops nothing says so at each prompt, and that the question still waits: one that
/// is not whole, one with a mistake, a project of nobody's. It is not searched for, and only
/// while writing it is an answer, with its warning before the yes.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_fits_nothing_says_so_and_the_question_still_waits() {
    let mut t = two("stop-here-nothing").await;
    // Her text is hers: no line of it is a command.
    ask(&t.ana, &t.id, "stop payments-api ana").await;
    t.ana.agent.send_for_shares().await.unwrap();
    look(&mut t.sam).await;
    let all = [("payments-api".to_owned(), "ana".to_owned())];
    let typo = "Nothing was stopped: you share no payment-api with ana. To see what you share: \
                links To stop one, type for example: stop payments-api ana";
    let search = "To search for the word \"stop\", put another word first: server stop";
    let usage = "To end one share: stop <project>, or stop <project> <person>";
    let answer = "Nothing was stopped. This is answer text. To stop sharing, type the stop \
                  command at this prompt instead of y.";
    for (lines, says) in [
        ("stop payment-api ana\n", vec![typo, search, WAITS]),
        ("stop\n", vec![usage, WAITS]),
        ("x\nstop payment-api ana\n", vec![typo, WAITS]),
        ("stop payments-api from ana\n", vec![WAITS]),
        (
            "w\nstop the server first\n\n\n",
            vec![answer, "Nothing was sent."],
        ),
        // A person who is not named is not guessed, and another one is another share.
        ("w\nstop payments-api\n\n\n", vec![answer]),
        ("w\nstop payments-api bo\n\n\n", vec![answer]),
    ] {
        let (_, screen) = typed(&mut t.sam, &format!("questions\nopen 1\n{lines}")).await;
        let text = flat(&screen);
        for says in &says {
            assert!(text.contains(says), "{lines:?}, {says}: {screen}");
        }
        assert_eq!(text.contains(search), says.contains(&search), "{screen}");
        assert_eq!(
            text.matches("Places that may answer it").count()
                + text.matches("No passage found").count(),
            1,
            "{lines:?}: {screen}"
        );
        assert_eq!(live(&t.sam).await, all, "{lines:?}");
    }
    let (_, screen) = typed(&mut t.sam, "questions\nopen 2\n\n").await;
    assert!(screen.contains("| stop payments-api ana"), "{screen}");
    assert_eq!(live(&t.sam).await, all);
    assert_eq!(sends(&t.sam), 0);
}

/// The stop of another share leaves the question where it was. With two people it is not guessed
/// who is meant.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_another_share_leaves_the_open_question() {
    let mut t = two("stop-here-other").await;
    share(&t.sam, "design-notes", "bo").await;
    share(&t.sam, "payments-api", "bo").await;
    let of = |p: &str, w: &str| (p.to_owned(), w.to_owned());
    let (_, screen) = typed(&mut t.sam, "questions\nopen 1\nstop design-notes bo\n").await;
    let text = flat(&screen);
    assert!(
        text.contains("The link for bo no longer works."),
        "{screen}"
    );
    assert!(text.ends_with(WAITS), "{screen}");
    let left = [of("payments-api", "ana"), of("payments-api", "bo")];
    assert_eq!(live(&t.sam).await, left);
    let (_, screen) = typed(&mut t.sam, "questions\nopen 1\nstop payments-api\n").await;
    let text = flat(&screen);
    assert!(
        text.contains("You share payments-api with 2 people."),
        "{screen}"
    );
    assert!(text.contains("Nothing was ended."), "{screen}");
    assert!(text.ends_with(WAITS), "{screen}");
    assert_eq!(live(&t.sam).await, left);
    assert_eq!(sends(&t.sam), 0);
}

/// Where the digits are asked for: no try is used by it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_typed_for_the_digits_is_a_stop() {
    let mut sam = party("stop-here-digits", "sam").await;
    let mut ana = party("stop-here-digits", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    let (_, screen) = typed(&mut sam, "digits payments-api\nstop payment-api ana\n").await;
    let text = flat(&screen);
    let typo = "Nothing was stopped: you share no payment-api with ana.";
    let later = "The digits were not checked. To type them: digits payments-api ana";
    assert!(text.contains(typo) && text.ends_with(later), "{screen}");
    assert!(!text.contains("Type the 4 digits"), "{screen}");
    assert_eq!(live(&sam).await.len(), 1);
    let before = sam.agent.shares().await.unwrap().bytes();

    let (_, screen) = typed(&mut sam, "digits payments-api\nstop payments-api ana\n").await;
    let text = flat(&screen);
    assert!(live(&sam).await.is_empty(), "{screen}");
    assert!(!text.contains("not checked"), "{screen}");
    let before: serde_json::Value = serde_json::from_slice(&before).unwrap();
    assert!(!before.to_string().contains("\"tries\":1"), "{before}");
}

/// What others share with this inbox is ended with a question of its own, as at the prompt: that
/// the other question waits is said above it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_what_somebody_shares_asks_below_the_note_that_the_question_waits() {
    let mut t = two("stop-here-theirs").await;
    let link = share(&t.ana, "their-notes", "sam").await;
    use_link(&mut t.sam, &link).await.unwrap();
    let lines = "questions\nopen 1\nstop their-notes\ny\n";
    let (_, screen) = typed(&mut t.sam, lines).await;
    let text = flat(&screen);
    let (waits, asks) = (text.find(WAITS), text.find("[y = yes"));
    let (waits, asks) = (waits.expect(&screen), asks.expect(&screen));
    assert!(waits < asks, "{screen}");
    let all = t.sam.agent.attempts().await.unwrap();
    let over = |a: &attempt::Attempt| matches!(a.state(), State::Over { .. });
    assert!(all.all().iter().all(over), "{screen}");
    assert_eq!(live(&t.sam).await.len(), 1);
}

/// The stop could not be written down: nothing says that it was done.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_is_not_saved_is_not_said_to_be_done() {
    use agent_inbox::{
        cli::Terminal,
        owner::{Command, Console, Outcome},
    };
    let mut t = two("stop-here-fails").await;
    let relay = agent_inbox::relay::Origin::parse(&t.sam.account.base).unwrap();
    let lines = "questions\nopen 1\nstop payments-api ana\n";
    let input = tokio::io::BufReader::new(lines.as_bytes());
    let mut screen = Vec::new();
    let user = t.sam.account.user_id.clone();
    let mut window =
        Terminal::new(input, &mut screen).with_sharing(t.sam.dir.clone(), relay, &user);
    window.names(&Channel::peers(&t.sam.agent));
    while let Some(command) = window.next().await {
        let Command::Share(act) = command else {
            panic!("another command");
        };
        if matches!(*act, Act::Stop { .. }) {
            window.answer(Outcome::Failed("synthetic".into()));
            continue;
        }
        let done = Channel::share(&mut t.sam.agent, *act, OffsetDateTime::now_utc()).await;
        window.answer(Outcome::Share(Box::new(done.unwrap())));
    }
    drop(window);
    let screen = String::from_utf8(screen).unwrap();
    let text = flat(&screen);
    let fails = "The stop was not saved: you may still share it. To see: links";
    assert!(text.contains(fails) && text.ends_with(WAITS), "{screen}");
    assert!(!text.contains("already received stays"), "{screen}");
    assert_eq!(live(&t.sam).await.len(), 1);
}

/// Right after the match a yes would save the answer. A stop there closes it: nothing is saved,
/// and that is said, whether the stop fits or not.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_the_yes_to_save_saves_nothing() {
    let (mut sam, _ana, _) = matched("stop-here-save").await;
    let unsaved = "This answer wasn't saved.";
    let open = "questions\nopen 1\nw\nOnly by hand.\n";
    let (_, screen) = typed(&mut sam, &format!("{open}stop payment-api ana\ny\n")).await;
    let text = flat(&screen);
    let waits = format!("{unsaved} {WAITS}");
    assert!(
        text.contains("Save it?") && text.contains(&waits),
        "{screen}"
    );
    let kept = String::from_utf8(sam.agent.shares().await.unwrap().bytes()).unwrap();
    assert!(!kept.contains("Only by hand"), "{kept}");
    assert_eq!(live(&sam).await.len(), 1);

    let (_, screen) = typed(&mut sam, &format!("{open}stop payments-api ana\ny\n")).await;
    let text = flat(&screen);
    assert!(text.contains(unsaved) && !text.contains(WAITS), "{screen}");
    assert!(live(&sam).await.is_empty());
    let kept = String::from_utf8(sam.agent.shares().await.unwrap().bytes()).unwrap();
    assert!(!kept.contains("Only by hand"), "{kept}");
}

/// A yes, and the stop right after it. If the answer had not been handed to the relay it is taken
/// back, and that it was not sent is said. If it may have been, nothing says so, now or later.
async fn a_yes_then_a_stop(handed: bool) {
    let t = two(&format!("stop-here-handed-{handed}")).await;
    let mut sam = if handed {
        t.sam.tap.interrupt(Some(SENT));
        t.sam
    } else {
        // Nothing may leave before its first look: the answer is ready and stays here.
        restart(t.sam).await
    };
    let lines = "questions\nopen 1\nx\ny\nstop payments-api ana\n";
    let (_, mut screen) = typed(&mut sam, lines).await;
    assert!(live(&sam).await.is_empty(), "{screen}");
    let shares = sam.agent.shares().await.unwrap();
    let of = shares.all().iter().find(|s| s.id() == t.share).unwrap();
    let id = of.waiting().decided().next().unwrap().0.id().to_owned();
    let now = OffsetDateTime::now_utc();
    for _ in 0..2 {
        for said in answered(&mut sam).await {
            screen.push_str(&opened::news(&said, "14:32", now));
        }
        sam.tap.interrupt(None);
        look(&mut sam).await;
    }
    let is = became(&sam, &t.share, &id).await;
    let unsent = flat(&screen).contains("was not sent");
    assert_eq!(sends(&sam), 0);
    match handed {
        true => assert!(is == Became::Unknown && !unsent, "{is:?}: {screen}"),
        false => assert!(is == Became::Withdrawn && unsent, "{is:?}: {screen}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_takes_back_an_answer_that_had_not_left() {
    a_yes_then_a_stop(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_never_says_that_an_uncertain_answer_was_not_sent() {
    a_yes_then_a_stop(true).await;
}
