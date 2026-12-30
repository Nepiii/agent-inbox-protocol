//! `take back`: which answer it is, seen whole, and nothing else. Two real inboxes and a real
//! relay.

use super::answers::{ask, back, line, payments, two, typed, waiting, yes, Two};
use super::*;
use agent_inbox::share::{answer::Says, back::Kept, decided::Became, opened};

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Two questions in the same words, with two answers that wait to leave: "Alpha." for the first,
/// "Beta." for the second. The list has the newest first.
async fn same_words(test: &str) -> Two {
    let mut t = two(&format!("take-back-{test}")).await;
    let was = waiting(&mut t.sam).await[0].text.clone();
    let second = ask(&t.ana, &t.id, &was).await;
    t.ana.agent.send_for_shares().await.unwrap();
    look(&mut t.sam).await;
    (t.sam.agent.hold())();
    let waits = waiting(&mut t.sam).await;
    assert_eq!((waits.len(), &waits[0].text), (2, &waits[1].text));
    for wait in waits {
        let alpha = wait.key.question != second.id();
        let says = line(if alpha { "Alpha." } else { "Beta." });
        yes(&mut t.sam, wait.key, says).await;
        // The list goes by the second of the yes.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    }
    t
}

/// The texts of the answers that still wait to leave.
async fn left(sam: &mut Party) -> Vec<String> {
    let opened::Done::Back(all) = back(sam, payments(None)).await else {
        return Vec::new();
    };
    let text = |b: &agent_inbox::share::back::Back| match &b.says {
        Some(Says::Line { text }) => text.clone(),
        says => panic!("{says:?}"),
    };
    all.iter().map(text).collect()
}

/// The number shows that very answer whole; Return keeps it, and another can be looked at. Only
/// the one on the screen is deleted by the yes.
#[tokio::test(flavor = "multi_thread")]
async fn of_two_answers_to_the_same_words_only_the_one_seen_is_taken_back() {
    let mut t = same_words("same").await;
    assert_eq!(left(&mut t.sam).await, ["Beta.", "Alpha."]);
    let lines = "take back payments-api\n1\n\ntake back payments-api\n2\ny\n";
    let (_, screen) = typed(&mut t.sam, lines).await;
    let text = flat(&screen);
    let mut from = 0;
    for part in [
        "2 answers wait to be sent: 1 to ana, about payments-api ana asked:",
        "Your answer: | Beta.",
        "Your answer: | Alpha.",
        "Which one do you want to look at? [number / Return = keep all]",
        "Your answer to ana, about payments-api, waits to be sent. ana asked:",
        "Your answer: | Beta. Written by you, outside the shared files. If you take it back,",
        "Take back this answer? [y = yes / Return = keep]",
        "Kept. The answer still waits to be sent.",
        "Which one do you want to look at?",
        "Your answer: | Alpha. Written by you, outside the shared files. If you take it back,",
        "Take back this answer? [y = yes / Return = keep]",
        "Your answer is deleted. Nothing was sent. The question waits for you again,",
    ] {
        let at = text[from..].find(part);
        from += at.unwrap_or_else(|| panic!("no {part:?} in {screen}")) + part.len();
    }
    assert_eq!(left(&mut t.sam).await, ["Beta."]);
    assert_eq!(waiting(&mut t.sam).await.len(), 1);
}

/// A screen from before: its answer was taken back, and the question has another by now.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_yes_takes_back_no_other_answer() {
    let mut t = same_words("stale").await;
    let opened::Done::Back(all) = back(&mut t.sam, payments(None)).await else {
        panic!()
    };
    let alpha = Box::new(all[1].clone());
    let take = || opened::Act::TakeBack(alpha.clone());
    let done = back(&mut t.sam, take()).await;
    assert!(matches!(done, opened::Done::TakenBack(_)));
    yes(&mut t.sam, alpha.key.clone(), line("Gamma.")).await;
    let done = back(&mut t.sam, take()).await;
    assert!(matches!(done, opened::Done::NotThis(Kept::None)));
    let done = back(&mut t.sam, opened::Act::Stays(alpha.clone())).await;
    assert!(matches!(done, opened::Done::Stays(Err(Kept::None))));
    let mut wait = left(&mut t.sam).await;
    wait.sort();
    assert_eq!(wait, ["Beta.", "Gamma."]);
}

/// Every kind of answer is shown as it would be sent.
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_is_seen_whole_whatever_it_is() {
    let (mut sam, _ana, _) = matched("take-back-kinds").await;
    for (typed_in, shown) in [
        ("synthetic\n1\ny\n", "ana asked: | "),
        (
            "n\ny\n",
            "Your answer. If it is sent, ana sees: Nothing in what Sam R shared answers this.",
        ),
        (
            "x\ny\n",
            "Your answer. If it is sent, ana sees: Sam R sent no answer to this one.",
        ),
    ] {
        let lines = format!("questions\nopen 1\n{typed_in}take back payments-api ana\ny\n");
        let (_, screen) = typed(&mut sam, &lines).await;
        let text = flat(&screen);
        let at = text.find("waits to be sent. ana asked:").expect(&screen);
        assert!(text[at..].contains(shown), "{shown}: {screen}");
        assert!(text[at..].contains("Your answer is deleted."), "{screen}");
        if typed_in.contains('1') {
            // The very lines that stood above the yes to it.
            let before = &text[..at];
            let from = before.find(", this and nothing else: ").expect(&screen);
            let sent = &before[from + ", this and nothing else: ".len()..];
            let sent = &sent[..sent.find(" It answers:").expect(&screen)];
            assert!(
                sent.contains(" from ") && sent.contains(", copied "),
                "{sent}"
            );
            assert!(
                text[at..].contains(&format!("Your answer: {sent} If you")),
                "{screen}"
            );
        }
    }
}

/// `stop` at either prompt is the command. Nothing is taken back by it, and of an answer it is
/// said that it still waits only where that one was on the screen and does.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_where_an_answer_is_asked_about_is_a_stop() {
    const WAITS: &str = "The answer to ana still waits to be sent. To take it back: \
                         take back payments-api ana";
    for (picked, line, ends) in [
        ("", "stop payments-api ana", true),
        ("", "stop billing-api ana", false),
        ("1\n", "stop payments-api with ana", true),
        ("1\n", "stop billing-api ana", false),
        ("1\n", "stop", false),
    ] {
        let mut t = same_words(&format!("stop-{}-{}", picked.len(), line.len())).await;
        let lines = format!("take back payments-api\n{picked}{line}\ny\n");
        let (_, screen) = typed(&mut t.sam, &lines).await;
        let text = flat(&screen);
        let shares = t.sam.agent.shares().await.unwrap();
        let live = shares.all().iter().filter(|s| s.ended().is_none()).count();
        assert_eq!(live, usize::from(!ends), "{line}: {screen}");
        assert!(
            !text.contains("Your answer is deleted."),
            "{line}: {screen}"
        );
        let still = text.contains(WAITS);
        assert_eq!(still, !ends && !picked.is_empty(), "{line}: {screen}");
        assert!(!text.contains("Nothing was taken back"), "{screen}");
        let waits = left(&mut t.sam).await.len();
        assert_eq!(waits, if ends { 0 } else { 2 }, "{line}: {screen}");
        if ends {
            let of = |s: &&agent_inbox::share::record::Share| s.id() == t.share;
            let share = shares.all().iter().find(of).unwrap();
            let mut decided = share.waiting().decided();
            assert!(decided.all(|(d, _)| d.became() == Became::Withdrawn));
        }
    }
}
