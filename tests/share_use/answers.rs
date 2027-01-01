//! What leaves for a share and what comes back, between two real inboxes and a real relay
//! (Decision 017, "Waiting questions are kept"). Synthetic texts only.

use agent_inbox::share::{
    answer::{copied, Answer, NotTaken, Quote, Says, MOST_BYTES},
    asking::{How, Stands},
    decided::{Became, Bound, Handing},
    record::{End, Refused, Shares},
    waiting::{Took, A_DAY},
};
use agent_inbox::{
    owner::Channel,
    share::{
        acts::{Done, LinkNews},
        asked, opened,
    },
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use serde_json::Value;

use super::*;

pub(super) const SENT: &str = "/send/m.room.encrypted/";

/// Two connected inboxes and Ana's first question at Sam's. The first `usize` calls that send
/// into a room are over by then: `sends` counts from there.
pub(super) struct Two {
    pub(super) sam: Party,
    pub(super) ana: Party,
    /// Ana's request, and Sam's share.
    pub(super) id: String,
    pub(super) share: String,
    pub(super) question: Question,
}

pub(super) async fn two(test: &str) -> Two {
    let (mut sam, mut ana, id) = matched(test).await;
    look(&mut ana).await;
    look(&mut sam).await;
    // The room is new to her: nothing leaves through it before its past was read once, and what
    // was approved waits.
    let held = ask(&ana, &id, "Synthetic held?").await;
    ana.agent.send_for_shares().await.unwrap();
    assert_eq!(stands(&ana, &id).await, [Stands::Sent, Stands::Ready]);
    let mut attempts = ana.agent.attempts().await.unwrap();
    assert!(attempts.asking_of(&id).unwrap().withdraw(held.id()));
    assert!(attempts.shown(&id, held.id(), Stands::Withdrawn));
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    look(&mut ana).await;
    let shares = sam.agent.shares().await.unwrap();
    let share = &shares.all()[0];
    let question = share.waiting().questions().next().unwrap();
    let share = share.id().to_owned();
    assert_eq!((sends(&sam), sends(&ana)), (0, 0));
    Two {
        sam,
        ana,
        id,
        share,
        question,
    }
}

pub(super) fn sends(of: &Party) -> usize {
    count(of, Method::Put, SENT)
}

async fn keep(sam: &Party, shares: &Shares) {
    sam.agent.set_shares(shares).await.unwrap();
}

/// Sam's yes, bound to all that the screen would show. The answer's ID.
async fn say(sam: &Party, share: &str, question: &Question, says: Says) -> String {
    let mut shares = sam.agent.shares().await.unwrap();
    let of = |s: &&agent_inbox::share::record::Share| s.id() == share;
    let one = shares.all().iter().find(of).unwrap().clone();
    let room = one.setup().unwrap().step().room().unwrap().to_owned();
    let bound = Bound {
        to: one.used_by().unwrap().who.clone(),
        room,
        revision: one.revision().into(),
        copy: one.copy_digest().into(),
    };
    let waiting = shares.waiting_of(share).unwrap();
    let now = OffsetDateTime::now_utc();
    let id = waiting.decide(question.id(), says, bound, now).unwrap();
    keep(sam, &shares).await;
    id
}

async fn quote(sam: &Party, share: &str, path: &str, first: u32, last: u32) -> Says {
    let mut shares = sam.agent.shares().await.unwrap();
    let copy = shares.copy_of(&sam.dir, share).unwrap();
    let made = shares.all().iter().find(|s| s.id() == share).unwrap();
    Says::Quote {
        copied: copied(made.made()).unwrap(),
        passages: vec![Quote::from(&copy, path, first, last).unwrap()],
    }
}

pub(super) fn line(text: &str) -> Says {
    Says::Line { text: text.into() }
}

pub(super) async fn became(sam: &Party, share: &str, answer: &str) -> Became {
    let shares = sam.agent.shares().await.unwrap();
    let mut all = shares.questions();
    let (.., waiting) = all.find(|(id, ..)| *id == share).unwrap();
    let mut decided = waiting.decided();
    let (decided, _) = decided.find(|(d, _)| d.id() == answer).unwrap();
    decided.became()
}

pub(super) async fn ask(ana: &Party, id: &str, text: &str) -> Question {
    let now = OffsetDateTime::now_utc();
    let question = Question::ask(text, now).unwrap();
    let mut attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.asking_of(id).unwrap();
    asking.ask(&question, now).unwrap();
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    question
}

async fn stands(ana: &Party, id: &str) -> Vec<Stands> {
    let attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.get(id).unwrap().asking();
    asking.questions().map(|(stands, _)| stands).collect()
}

async fn answer(ana: &Party, id: &str, question: &Question) -> Option<Says> {
    let attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.get(id).unwrap().asking();
    asking.answer(question.id()).map(|a| a.says().clone())
}

/// Ana asks more, Sam answers in each of the four ways: each leaves once, arrives whole, and a
/// quote is the file's own bytes. Another pass sends nothing. The relay never saw a text.
#[tokio::test(flavor = "multi_thread")]
async fn each_kind_of_answer_goes_once_and_arrives_as_it_was_approved() {
    let mut t = two("answers").await;
    let mut asked = vec![t.question.clone()];
    for text in ["Synthetic second?", "Synthetic third?", "Synthetic fourth?"] {
        asked.push(ask(&t.ana, &t.id, text).await);
    }
    t.ana.agent.send_for_shares().await.unwrap();
    t.ana.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.ana), 3);
    assert_eq!(stands(&t.ana, &t.id).await, [Stands::Sent; 4]);
    look(&mut t.sam).await;
    let shares = t.sam.agent.shares().await.unwrap();
    let here: Vec<_> = shares.all()[0].waiting().questions().collect();
    assert!(here == asked);

    let said = [
        quote(&t.sam, &t.share, "README.md", 1, 1).await,
        line("Only by hand."),
        Says::NothingShared {},
        Says::NoAnswer {},
    ];
    let Says::Quote { passages, .. } = &said[0] else {
        panic!()
    };
    assert_eq!(passages[0].text, "Synthetic.\n");
    let mut ids = Vec::new();
    for (question, says) in asked.iter().zip(&said) {
        ids.push(say(&t.sam, &t.share, question, says.clone()).await);
    }
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 4);
    for id in &ids {
        assert_eq!(became(&t.sam, &t.share, id).await, Became::Confirmed);
    }
    look(&mut t.ana).await;
    for (question, says) in asked.iter().zip(&said) {
        assert!(answer(&t.ana, &t.id, question).await.as_ref() == Some(says));
    }
    // After a restart of both nothing leaves and nothing comes again.
    let (mut sam, mut ana) = tokio::join!(restart(t.sam), restart(t.ana));
    look(&mut sam).await;
    look(&mut ana).await;
    sam.agent.send_for_shares().await.unwrap();
    ana.agent.send_for_shares().await.unwrap();
    assert_eq!((sends(&sam), sends(&ana)), (4, 3));
    assert_eq!(stands(&ana, &t.id).await, [Stands::Answered; 4]);
    for call in sam.tap.calls().iter().chain(&ana.tap.calls()) {
        let body = call.request.as_ref().map(Value::to_string);
        let body = body.unwrap_or_default();
        assert!(
            !body.contains("by hand") && !body.contains("Synthetic."),
            "{}",
            call.path
        );
    }
}

/// Nothing leaves before the relay's first answer was taken in, and nothing is lost for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_waits_until_something_may_leave() {
    let t = two("answers-held").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    let mut sam = restart(t.sam).await;
    sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&sam), 0);
    assert_eq!(became(&sam, &t.share, &id).await, Became::Ready);
    // The relay is gone before anything was handed over: it is not lost either.
    look(&mut sam).await;
    sam.tap.interrupt(Some("/keys/query"));
    assert!(sam.agent.send_for_shares().await.is_err());
    assert_eq!(became(&sam, &t.share, &id).await, Became::Ready);
    sam.tap.interrupt(None);
    sam.agent.send_for_shares().await.unwrap();
    assert_eq!(became(&sam, &t.share, &id).await, Became::Confirmed);
    assert_eq!(sends(&sam), 1);
}

/// The sending is cut off before the relay, its answer is lost, or the turn is dropped in the
/// middle: it may have been sent, on both sides. It is looked for and never sent again. What the
/// relay has is found, also after the share was stopped; what it has not stays unknown.
#[tokio::test(flavor = "multi_thread")]
async fn what_may_have_been_sent_is_looked_for_and_never_sent_again() {
    let mut t = two("answers-unknown").await;
    // Each has a message of its own in the room that is not the one looked for.
    let known = ask(&t.ana, &t.id, "Synthetic known?").await;
    t.ana.agent.send_for_shares().await.unwrap();
    look(&mut t.sam).await;
    say(&t.sam, &t.share, &known, Says::NoAnswer {}).await;
    t.sam.agent.send_for_shares().await.unwrap();
    look(&mut t.ana).await;
    let mut attempts = t.ana.agent.attempts().await.unwrap();
    assert!(attempts.shown(&t.id, known.id(), Stands::Answered));
    t.ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    let second = ask(&t.ana, &t.id, "Synthetic second?").await;
    // The relay has it, and says something else.
    t.ana.tap.rewrite(|path, answer| {
        if path.contains(SENT) {
            *answer = serde_json::json!({});
        }
    });
    t.ana.agent.send_for_shares().await.unwrap();
    t.ana.tap.clear_rewrite();
    assert_eq!(stands(&t.ana, &t.id).await, [Stands::Sent, Stands::Unknown]);
    look(&mut t.sam).await;

    // Never at the relay.
    let first = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    t.sam.tap.interrupt(Some(SENT));
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.interrupt(None);
    assert_eq!(became(&t.sam, &t.share, &first).await, Became::Unknown);
    // The turn is dropped while the relay does not answer.
    let other = say(&t.sam, &t.share, &second, Says::NoAnswer {}).await;
    t.sam.tap.hang(Some(SENT));
    let before = t.sam.tap.hung.lock().unwrap().len();
    tokio::select! {
        _ = t.sam.agent.send_for_shares() => panic!("it did not wait for the relay"),
        () = t.sam.tap.until_hung(before) => {}
    }
    t.sam.tap.hang(None);
    assert_eq!(became(&t.sam, &t.share, &other).await, Became::Handed);
    for _ in 0..2 {
        t.sam.agent.send_for_shares().await.unwrap();
        t.sam.agent.look_for_sent().await.unwrap();
    }
    for id in [&first, &other] {
        assert_eq!(became(&t.sam, &t.share, id).await, Became::Unknown);
    }
    assert_eq!(sends(&t.sam), 1, "only the first");

    // Ana's is there. A relay that does not let her look says nothing about it.
    t.ana.tap.interrupt(Some("/messages?"));
    t.ana.agent.look_for_sent().await.unwrap();
    assert_eq!(stands(&t.ana, &t.id).await[1], Stands::Unknown);
    t.ana.tap.interrupt(None);
    let mut ana = restart(t.ana).await;
    let leave = Act::Mine(attempt::Act::Leave(t.id.clone()));
    act(&mut ana, leave).await;
    ana.agent.look_for_sent().await.unwrap();
    let attempts = ana.agent.attempts().await.unwrap();
    let ended = attempts.get(&t.id).unwrap().asking().untold();
    let ended: Vec<_> = ended.map(|(id, how, _)| (id, how)).collect();
    assert_eq!(
        ended,
        [(t.question.id(), How::Sent), (second.id(), How::Sent)]
    );
    assert_eq!(sends(&ana), 2);
}

/// Everything that the yes was about is compared again: each change leaves nothing at the relay,
/// not even a key of the room, and the decision is over for good.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_whose_check_fails_never_leaves() {
    let mut t = two("answers-checks").await;
    let says = quote(&t.sam, &t.share, "README.md", 1, 1).await;
    let id = say(&t.sam, &t.share, &t.question, says.clone()).await;
    let good = t.sam.agent.shares().await.unwrap();
    let text = |s: &Shares| String::from_utf8(s.bytes()).unwrap();
    let changed = |from: &str, to: &str| {
        let was = text(&good);
        let now = was.replacen(from, to, 1);
        assert_ne!(was, now, "{from}");
        Shares::read(Some(now.as_bytes())).unwrap()
    };
    let bound = |member: &str, to: &str| {
        let was = text(&good);
        let at = was.find("\"payload\"").unwrap();
        let start = at + was[at..].find(&format!("\"{member}\":\"")).unwrap() + member.len() + 4;
        let end = start + was[start..].find('"').unwrap();
        let now = format!("{}{to}{}", &was[..start], &was[end..]);
        Shares::read(Some(now.as_bytes())).unwrap()
    };
    let cases = [
        ("another room", bound("room", "!other:relay.test")),
        ("another copy", bound("copy", &"1".repeat(64))),
        ("another revision", bound("revision", "synthetic")),
        ("another device", bound("device", "OTHER")),
        ("another key", bound("key", "synthetic")),
        ("another identity", bound("master", "synthetic")),
    ];
    // The record agrees with itself, and the room's pairing is with somebody else.
    let device = format!("\"device\":\"{}\"", t.ana.account.device_id);
    let was = text(&good);
    assert!(was.matches(&device).count() >= 2);
    let whole = was.replace(&device, "\"device\":\"OTHER\"");
    let whole = Shares::read(Some(whole.as_bytes())).unwrap();
    let cases = cases.into_iter().chain([("another pairing", whole)]);
    let calls = t.sam.tap.calls().len();
    for (what, shares) in cases {
        keep(&t.sam, &shares).await;
        t.sam.agent.send_for_shares().await.unwrap();
        assert_eq!(
            became(&t.sam, &t.share, &id).await,
            Became::Withdrawn,
            "{what}"
        );
        t.sam.agent.send_for_shares().await.unwrap();
        assert_eq!(t.sam.tap.calls().len(), calls, "{what}");
        let shares = t.sam.agent.shares().await.unwrap();
        assert!(!text(&shares).contains("refund"), "{what}");
    }
    // Other bytes than those of the yes: never ready.
    keep(&t.sam, &changed("Synthetic.\\\\n", "Changed it.\\\\n")).await;
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(t.sam.tap.calls().len(), calls);

    // The copy changes while the relay is asked for the keys: found by the second check.
    keep(&t.sam, &good).await;
    let revision = good.all()[0].revision();
    let file = find(&t.sam.dir, revision, "README.md");
    let path = file.clone();
    t.sam.tap.rewrite(move |call, _| {
        if call.contains("/keys/query") {
            let _ = std::fs::remove_file(&path);
        }
    });
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    assert!(!file.exists() && sends(&t.sam) == 0);
    let mut shares = t.sam.agent.shares().await.unwrap();
    assert!(shares.all()[0].ended().is_some());
    let again = shares.copy_of(&t.sam.dir, &t.share);
    assert!(matches!(again, Err(Refused::NoShare)));
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    look(&mut t.ana).await;
    assert_eq!(stands(&t.ana, &t.id).await, [Stands::Sent]);
}

/// The copy's file, wherever the inbox keeps it.
fn find(dir: &std::path::Path, revision: &str, name: &str) -> std::path::PathBuf {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with(name) && path.to_string_lossy().contains(revision) {
                return path;
            }
        }
    }
    panic!("no such copy");
}

/// The relay names no such device of Ana's any more, as the answer is about to leave: the pairing
/// is halted, and the answer with it. The same on Ana's side for a question.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_for_a_device_that_is_not_the_one_of_the_yes() {
    let mut t = two("answers-device").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    ask(&t.ana, &t.id, "Synthetic second?").await;
    for of in [&t.sam, &t.ana] {
        of.tap.rewrite(|path, answer| {
            if path.contains("/keys/query") {
                let users = answer["device_keys"].as_object_mut().unwrap();
                for devices in users.values_mut() {
                    *devices = serde_json::json!({});
                }
            }
        });
    }
    t.sam.agent.send_for_shares().await.unwrap();
    t.ana.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    t.ana.tap.clear_rewrite();
    t.sam.agent.send_for_shares().await.unwrap();
    t.ana.agent.send_for_shares().await.unwrap();
    assert_eq!((sends(&t.sam), sends(&t.ana)), (0, 0));
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    assert_eq!(stands(&t.ana, &t.id).await[1], Stands::Withdrawn);
}

/// The copy's file has other bytes of the same length: the share ends, and nothing leaves, for an
/// answer that quotes nothing too.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_beside_a_changed_copy() {
    let mut t = two("answers-copy").await;
    let id = say(&t.sam, &t.share, &t.question, Says::NoAnswer {}).await;
    let shares = t.sam.agent.shares().await.unwrap();
    let file = find(&t.sam.dir, shares.all()[0].revision(), "README.md");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&file, "synthetic.\n").unwrap();
    let calls = t.sam.tap.calls().len();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(t.sam.tap.calls().len(), calls);
    let shares = t.sam.agent.shares().await.unwrap();
    assert!(shares.all()[0].ended().is_some());
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
}

/// Sam stops the share: nothing of the yes leaves.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_after_a_stop() {
    let mut t = two("answers-stop").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    act(&mut t.sam, stop).await;
    let calls = t.sam.tap.calls().len();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(t.sam.tap.calls().len(), calls);
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
}

/// A question beyond a day's twenty at Sam's: told once, with nothing but its ID, and never for
/// a repeat.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_beyond_a_limit_is_refused_once() {
    let mut t = two("answers-over").await;
    let now = OffsetDateTime::now_utc();
    let mut shares = t.sam.agent.shares().await.unwrap();
    let waiting = shares.waiting_of(&t.share).unwrap();
    for _ in 1..A_DAY {
        let other = Question::ask("Synthetic other?", now).unwrap();
        assert_eq!(waiting.take(Some(&other), None, now), Took::Waiting);
    }
    keep(&t.sam, &shares).await;
    let over = ask(&t.ana, &t.id, "Synthetic twenty-first?").await;
    t.ana.agent.send_for_shares().await.unwrap();
    look(&mut t.sam).await;
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 1);
    look(&mut t.ana).await;
    assert_eq!(
        stands(&t.ana, &t.id).await,
        [Stands::Sent, Stands::NotTaken]
    );
    let object = NotTaken::new(over.id()).unwrap().object();
    assert_eq!(object, format!(r#"{{"question":"{}","v":1}}"#, over.id()));
}

/// An answer through another share's room, though from the right device: nothing is taken.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_through_another_room_is_none() {
    let mut t = two("answers-room").await;
    let more = share(&t.sam, "design-notes", "ana-m").await;
    let second = use_link(&mut t.ana, &more).await.unwrap();
    look(&mut t.sam).await;
    let entered = digits(&mut t.sam, "design-notes", &t.ana, &second).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    look(&mut t.ana).await;
    look(&mut t.sam).await;
    // Sam's inbox is made to hold the first share's question under the second.
    let mut shares = t.sam.agent.shares().await.unwrap();
    let other = shares.all().iter().find(|s| s.id() != t.share);
    let other = other.unwrap().id().to_owned();
    let now = OffsetDateTime::now_utc();
    let waiting = shares.waiting_of(&other).unwrap();
    assert_eq!(waiting.take(Some(&t.question), None, now), Took::Waiting);
    keep(&t.sam, &shares).await;
    say(&t.sam, &other, &t.question, line("Only by hand.")).await;
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 1);
    look(&mut t.ana).await;
    assert_eq!(stands(&t.ana, &t.id).await, [Stands::Sent]);
    assert_eq!(stands(&t.ana, &second).await, [Stands::Sent]);
}

/// Kinds of message that this version doesn't know, and known kinds in a form it doesn't know,
/// are passed over by both inboxes: nothing is shown or taken, the connection goes on, and what
/// comes after them arrives, also after a restart. So a later version can
/// say more through the same room.
#[tokio::test(flavor = "multi_thread")]
async fn kinds_this_version_does_not_know_are_passed_over_by_both_inboxes() {
    let mut t = two("answers-kinds").await;
    let real = Answer::new(t.question.id(), line("Not this one."))
        .unwrap()
        .object();
    let more = real.replacen('{', "{\"later\":true,", 1);
    let asked = Question::ask("Not this one either?", OffsetDateTime::now_utc());
    let asked = asked.unwrap().object();
    let later = r#"{"until":"2027-01-27T14:38:00Z","v":1}"#;
    // The object of a real answer or question under another kind is none of either.
    let kinds = [
        ("aip1/share-ends", later),
        ("aip1/share-ends", "{}"),
        ("aip2/answer", &real),
        ("aip1/answer", &more),
        ("aip1/not-taken", later),
        ("aip1/later", &asked),
        ("aip1/question", later),
        (
            "m.room.message",
            r#"{"body":"Synthetic.","msgtype":"m.text"}"#,
        ),
    ];
    let waits = waiting(&mut t.sam).await.len();
    // What was said of the way here.
    for of in [&mut t.ana, &mut t.sam] {
        Channel::link_news(&mut of.agent);
    }
    for (kind, object) in kinds {
        t.sam
            .agent
            .send_any_kind(&t.share, kind, object)
            .await
            .unwrap();
        t.ana
            .agent
            .send_any_kind(&t.id, kind, object)
            .await
            .unwrap();
    }
    look(&mut t.ana).await;
    look(&mut t.sam).await;
    assert_eq!(stands(&t.ana, &t.id).await, [Stands::Sent]);
    assert_eq!(waiting(&mut t.sam).await.len(), waits);
    for of in [&mut t.ana, &mut t.sam] {
        let news = Channel::link_news(&mut of.agent);
        assert!(news.is_empty(), "{news:?}");
    }
    let (mut sam, mut ana) = (restart(t.sam).await, restart(t.ana).await);
    look(&mut sam).await;
    look(&mut ana).await;
    let second = ask(&ana, &t.id, "And after those?").await;
    ana.agent.send_for_shares().await.unwrap();
    look(&mut sam).await;
    assert_eq!(waiting(&mut sam).await.len(), waits + 1);
    for question in [&t.question, &second] {
        say(&sam, &t.share, question, line("Only by hand.")).await;
    }
    sam.agent.send_for_shares().await.unwrap();
    look(&mut ana).await;
    for question in [&t.question, &second] {
        let came = answer(&ana, &t.id, question).await;
        assert_eq!(came, Some(line("Only by hand.")));
    }
}

/// The largest answer there can be, to the byte, fits one event of the relay, encrypted, and
/// arrives. One byte more is no answer.
#[tokio::test(flavor = "multi_thread")]
async fn the_largest_answer_fits_one_event() {
    let mut t = two("answers-large").await;
    // Less than one wide line is left: a step of three digits fills it.
    let mut shares = t.sam.agent.shares().await.unwrap();
    let copy = shares.copy_of(&t.sam.dir, &t.share).unwrap();
    let made = copied(shares.all()[0].made()).unwrap();
    let says = |wide: u32, step: u32| Says::Quote {
        copied: made.clone(),
        passages: vec![
            Quote::from(&copy, "docs/wide.md", 1, wide).unwrap(),
            Quote::from(&copy, "docs/steps.md", step, step).unwrap(),
        ],
    };
    let size = |says: Says| Answer::new(t.question.id(), says).map(|a| a.object().len());
    let wide = (1..70).take_while(|n| size(says(*n, 100)).is_ok()).last();
    let wide = wide.unwrap();
    let step = 100 + u32::try_from(MOST_BYTES - size(says(wide, 100)).unwrap()).unwrap();
    assert!(size(says(wide, step + 1)).is_err());
    let says = says(wide, step);
    assert_eq!(size(says.clone()).unwrap(), MOST_BYTES);
    say(&t.sam, &t.share, &t.question, says.clone()).await;
    t.sam.agent.send_for_shares().await.unwrap();
    let calls = t.sam.tap.calls();
    let sent = calls.iter().find(|c| c.path.contains(SENT)).unwrap();
    let encrypted = sent.request.as_ref().unwrap().to_string().len();
    eprintln!("{MOST_BYTES} bytes of an answer are {encrypted} encrypted");
    assert!(encrypted < 60_000, "{encrypted}");
    look(&mut t.ana).await;
    assert!(answer(&t.ana, &t.id, &t.question).await == Some(says));
}

/// Every wait on the way of a message, in order: what the clock is read after.
const WAITS: [&str; 6] = [
    "the wait for its turn",
    "the copy",
    "the keys",
    "the encryption",
    "the records",
    "the writing",
];

fn clock(of: &mut Party, says: impl Fn(&'static str) -> OffsetDateTime + Send + Sync + 'static) {
    of.agent.set_link_clock(Some(Arc::new(says)));
}

/// The share's or the question's end comes during any one of the waits: at that moment nothing
/// leaves any more, and one tick before it does. What was written as handed over by then is
/// never offered again, nor after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_at_the_end_whichever_wait_it_comes_in() {
    let mut t = two("answers-ends").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    let good = t.sam.agent.shares().await.unwrap();
    let write = |t: OffsetDateTime| {
        t.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    // The same with a share that ends before the question.
    let sooner = t.question.until() - Duration::days(1);
    let was = String::from_utf8(good.bytes()).unwrap();
    let text = was.replace(&write(good.all()[0].until()), &write(sooner));
    assert_ne!(was, text);
    let short = Shares::read(Some(text.as_bytes())).unwrap();
    assert_eq!(short.all()[0].until(), sooner);
    let tick = Duration::nanoseconds(1);
    for (shares, end) in [(&good, t.question.until()), (&short, sooner)] {
        for wait in WAITS {
            keep(&t.sam, shares).await;
            let before = sends(&t.sam);
            let reached = Mutex::new(false);
            clock(&mut t.sam, move |work| {
                let mut reached = reached.lock().unwrap();
                *reached |= work == wait;
                if *reached {
                    end
                } else {
                    end - tick
                }
            });
            t.sam.agent.send_for_shares().await.unwrap();
            t.sam.agent.send_for_shares().await.unwrap();
            assert_eq!(sends(&t.sam), before, "{wait}");
            let now = became(&t.sam, &t.share, &id).await;
            match wait {
                "the writing" => assert_eq!(now, Became::Unknown),
                _ => assert!(matches!(now, Became::Ready | Became::Withdrawn), "{wait}"),
            }
        }
        // As it was left by the last: also with the end far away it isn't sent.
        t.sam.agent.set_link_clock(None);
        t.sam = restart(t.sam).await;
        look(&mut t.sam).await;
        t.sam.agent.send_for_shares().await.unwrap();
        assert_eq!(sends(&t.sam), 0);
        assert_eq!(became(&t.sam, &t.share, &id).await, Became::Unknown);
    }
    for (n, (shares, end)) in [(&good, t.question.until()), (&short, sooner)]
        .into_iter()
        .enumerate()
    {
        keep(&t.sam, shares).await;
        clock(&mut t.sam, move |_| end - tick);
        t.sam.agent.send_for_shares().await.unwrap();
        assert_eq!(sends(&t.sam), n + 1);
        assert_eq!(became(&t.sam, &t.share, &id).await, Became::Confirmed);
    }
}

/// The same for a question of Ana's; and nothing leaves for either once their inbox is on hold,
/// though it was written as handed over by then.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_or_an_end_after_the_writing_stops_what_was_handed_over() {
    let mut t = two("answers-hold").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    let hold = t.sam.agent.hold();
    clock(&mut t.sam, move |work| {
        if work == "the writing" {
            hold();
        }
        OffsetDateTime::now_utc()
    });
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Unknown);
    let second = ask(&t.ana, &t.id, "Synthetic second?").await;
    let end = second.until();
    clock(&mut t.ana, move |work| match work {
        "the writing" => end,
        _ => OffsetDateTime::now_utc(),
    });
    t.ana.agent.send_for_shares().await.unwrap();
    assert_eq!(stands(&t.ana, &t.id).await[1], Stands::Unknown);
    let (mut sam, mut ana) = tokio::join!(restart(t.sam), restart(t.ana));
    for of in [&mut sam, &mut ana] {
        look(of).await;
        of.agent.send_for_shares().await.unwrap();
        assert_eq!(sends(of), 0);
    }
}

/// Somebody else is in the room, or the other one is not, and this inbox has not heard of it
/// yet: found before any key is given out, and the pairing is suspended. As long as the relay
/// does not say who is there, it waits.
#[tokio::test(flavor = "multi_thread")]
async fn who_is_in_the_room_is_asked_before_a_key_is_given_out() {
    let mut t = two("answers-members").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    ask(&t.ana, &t.id, "Synthetic second?").await;
    let claims = |of: &Party| {
        let given = count(of, Method::Post, "/keys/claim");
        given + count(of, Method::Put, "/sendToDevice/")
    };
    let before = (claims(&t.sam), claims(&t.ana));
    t.sam.tap.interrupt(Some("/state"));
    assert!(t.sam.agent.send_for_shares().await.is_err());
    t.sam.tap.interrupt(None);
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Ready);
    // What the relay leaves out or says twice about either of the two is no answer.
    let (sam_id, ana_id) = (&t.sam.account.user_id, &t.ana.account.user_id);
    for who in [sam_id.to_string(), ana_id.to_string()] {
        for how in ["missing", "twice", "invited", "unknown", "no name"] {
            let who = who.clone();
            t.sam.tap.rewrite(move |path, answer| {
                if !path.ends_with("/state") {
                    return;
                }
                let events = answer.as_array_mut().unwrap();
                let of = |e: &Value| e["type"] == "m.room.member" && e["state_key"] == *who;
                let at = events.iter().position(of).unwrap();
                let mut own = events[at].clone();
                match how {
                    "missing" => drop(events.remove(at)),
                    "twice" => {
                        own["content"]["membership"] = "leave".into();
                        events.push(own);
                    }
                    "invited" => events[at]["content"]["membership"] = "invite".into(),
                    "unknown" => events[at]["content"]["membership"] = "synthetic".into(),
                    _ => events[at]["state_key"] = Value::Null,
                }
            });
            t.sam.agent.send_for_shares().await.unwrap();
            assert_eq!(became(&t.sam, &t.share, &id).await, Became::Ready, "{how}");
            assert_eq!((claims(&t.sam), sends(&t.sam)), (before.0, 0), "{how}");
        }
    }
    t.sam.tap.rewrite(|path, answer| {
        if path.ends_with("/state") {
            answer.as_array_mut().unwrap().push(serde_json::json!({
                "type": "m.room.member",
                "state_key": "@other:relay.example.org",
                "content": {"membership": "join"},
            }));
        }
    });
    let sam_id = t.sam.account.user_id.to_string();
    t.ana.tap.rewrite(move |path, answer| {
        if path.ends_with("/state") {
            for event in answer.as_array_mut().unwrap() {
                if event["type"] == "m.room.member" && event["state_key"] == *sam_id {
                    event["content"]["membership"] = "leave".into();
                }
            }
        }
    });
    t.sam.agent.send_for_shares().await.unwrap();
    t.ana.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    t.ana.tap.clear_rewrite();
    t.sam.agent.send_for_shares().await.unwrap();
    t.ana.agent.send_for_shares().await.unwrap();
    assert_eq!((claims(&t.sam), claims(&t.ana)), before);
    assert_eq!((sends(&t.sam), sends(&t.ana)), (0, 0));
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    // On her side it was his own leaving, by the relay's word there: held, and nothing leaves,
    // also when the relay says otherwise, after a restart, and beside that event as it really is.
    let mut ana = t.ana;
    for again in [false, true] {
        if again {
            ana = restart(ana).await;
        }
        assert!(ana.agent.sync_once(0).await.is_err());
        let _ = ana.agent.send_for_shares().await;
        assert!(pairing(&ana)["departed"].is_string());
        assert_eq!(pairing(&ana)["state"], "active");
        assert_eq!((claims(&ana), sends(&ana)), (before.1, 0));
        assert_eq!(stands(&ana, &t.id).await[1], Stands::Ready);
    }
}

/// This inbox's own account is out of the room: definite, so the pairing is suspended. With both
/// in it, as the relay says it unchanged, the answer leaves.
#[tokio::test(flavor = "multi_thread")]
async fn ones_own_leaving_suspends_and_both_in_the_room_let_it_leave() {
    let mut t = two("answers-own").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    let second = ask(&t.ana, &t.id, "Synthetic second?").await;
    let given = |of: &Party| {
        count(of, Method::Post, "/keys/claim") + count(of, Method::Put, "/sendToDevice/")
    };
    let before = given(&t.sam);
    let own = t.sam.account.user_id.to_string();
    t.sam.tap.rewrite(move |path, answer| {
        if path.ends_with("/state") {
            for event in answer.as_array_mut().unwrap() {
                if event["type"] == "m.room.member" && event["state_key"] == *own {
                    event["content"]["membership"] = "leave".into();
                }
            }
        }
    });
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!((given(&t.sam), sends(&t.sam)), (before, 0));
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    t.ana.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.ana), 1);
    let attempts = t.ana.agent.attempts().await.unwrap();
    let asking = attempts.get(&t.id).unwrap().asking();
    let sent = |(stands, q): (Stands, Question)| stands == Stands::Sent && q.id() == second.id();
    assert!(asking.questions().any(sent));
}

/// The copy can't be read at the last check alone: this answer is over, the share is not. It is
/// found changed only as the quoted lines are read again there: the share is over too.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_check_tells_a_copy_that_changed_from_one_it_can_not_read() {
    let mut t = two("answers-last").await;
    let says = quote(&t.sam, &t.share, "README.md", 1, 1).await;
    let id = say(&t.sam, &t.share, &t.question, says).await;
    let good = t.sam.agent.shares().await.unwrap();
    clock(&mut t.sam, |work| {
        if work == "the encryption" {
            agent_inbox::share::copy::set_failing(Some(24));
        }
        OffsetDateTime::now_utc()
    });
    t.sam.agent.send_for_shares().await.unwrap();
    agent_inbox::share::copy::set_failing(None);
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    let shares = t.sam.agent.shares().await.unwrap();
    assert!(shares.all()[0].ended().is_none());

    keep(&t.sam, &good).await;
    let file = find(&t.sam.dir, good.all()[0].revision(), "README.md");
    let last = Mutex::new(false);
    clock(&mut t.sam, move |work| {
        let mut last = last.lock().unwrap();
        *last |= work == "the encryption";
        if *last && work == "the copy" {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            std::fs::write(&file, "synthetic.\n").unwrap();
        }
        OffsetDateTime::now_utc()
    });
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Withdrawn);
    let shares = t.sam.agent.shares().await.unwrap();
    assert_eq!(shares.all()[0].ended(), Some(End::Altered));
    assert_eq!(sends(&t.sam), 0);
}

/// A refusal passes the same checks as an answer: one that fails is never said, whatever comes
/// back later; without a failure it leaves once.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_whose_check_fails_is_never_said() {
    let mut t = two("answers-refusal").await;
    let now = OffsetDateTime::now_utc();
    let mut shares = t.sam.agent.shares().await.unwrap();
    let waiting = shares.waiting_of(&t.share).unwrap();
    for _ in 1..A_DAY {
        let other = Question::ask("Synthetic other?", now).unwrap();
        assert_eq!(waiting.take(Some(&other), None, now), Took::Waiting);
    }
    let over = Question::ask("Synthetic twenty-first?", now).unwrap();
    waiting.take(Some(&over), None, now);
    assert_eq!(waiting.refusals(now).collect::<Vec<_>>(), [over.id()]);
    let good = shares.clone();
    let owed = |s: &Shares| {
        let mut all = s.questions();
        let (.., waiting) = all.find(|(id, ..)| *id == t.share).unwrap();
        waiting.refusals(now).count()
    };
    let room = good.all()[0].setup().unwrap().step().room().unwrap();
    let text = String::from_utf8(good.bytes()).unwrap();
    let other = text.replace(room, "!other:relay.test");
    let other = Shares::read(Some(other.as_bytes())).unwrap();
    let file = find(&t.sam.dir, good.all()[0].revision(), "README.md");
    let calls = t.sam.tap.calls().len();
    for what in ["another room", "an unreadable copy", "the end"] {
        keep(
            &t.sam,
            if what == "another room" {
                &other
            } else {
                &good
            },
        )
        .await;
        if what == "an unreadable copy" {
            agent_inbox::share::copy::set_failing(Some(24));
        }
        if what == "the end" {
            let end = over.until();
            clock(&mut t.sam, move |work| match work {
                "the copy" => end,
                _ => OffsetDateTime::now_utc(),
            });
        }
        t.sam.agent.send_for_shares().await.unwrap();
        agent_inbox::share::copy::set_failing(None);
        t.sam.agent.set_link_clock(None);
        let shares = t.sam.agent.shares().await.unwrap();
        assert_eq!(owed(&shares), 0, "{what}");
        assert!(shares.all()[0].ended().is_none(), "{what}");
        t.sam.agent.send_for_shares().await.unwrap();
        assert_eq!(t.sam.tap.calls().len(), calls, "{what}");
    }
    keep(&t.sam, &good).await;
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 1);

    keep(&t.sam, &good).await;
    std::fs::remove_file(&file).unwrap();
    t.sam.agent.send_for_shares().await.unwrap();
    let shares = t.sam.agent.shares().await.unwrap();
    assert_eq!(shares.all()[0].ended(), Some(End::Altered));
    assert_eq!((sends(&t.sam), owed(&shares)), (1, 0));
}

/// Ana's question ended while her inbox was closed. The answer that waited at the relay is taken
/// once, as late, up to the last moment of the thirty days and not at it.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_waited_past_the_end_is_late_until_thirty_days() {
    let mut t = two("answers-late").await;
    let now = OffsetDateTime::now_utc();
    let day = Duration::days(1);
    // Both ended; at `kept` nothing more is known a few seconds from now.
    let known = Question::ask("Synthetic known?", now - day * 30).unwrap();
    let life = known.until() - known.asked_at();
    let at_the_end = now - life - day * 30;
    let forgotten = Question::ask("Synthetic forgotten?", at_the_end + Duration::seconds(20));
    let forgotten = forgotten.unwrap();
    let mut attempts = t.ana.agent.attempts().await.unwrap();
    let asking = attempts.asking_of(&t.id).unwrap();
    for question in [&known, &forgotten] {
        let handing = Handing {
            room: "!synthetic:relay.example.org".into(),
            transaction: "synthetic".into(),
            event: "0".repeat(64),
        };
        asking.ask(question, question.asked_at()).unwrap();
        assert!(asking.hand(question.id(), handing, question.asked_at()));
        assert!(asking.confirm(question.id()));
    }
    attempts.forget(now);
    t.ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    // In this very window both ends are told and seen before anything comes.
    let over = [known.id(), forgotten.id()];
    let told = last(&mut t.ana).await;
    let ended: Vec<_> = told.iter().map(|t| (&*t.question, t.what)).collect();
    assert_eq!(ended, over.map(|id| (id, Stands::Over(How::Sent))));
    for question in [&known, &forgotten] {
        shown(&mut t.ana, &t.id, question, Stands::Over(How::Sent)).await;
    }
    assert!(last(&mut t.ana).await.is_empty());
    // Sam's inbox has them as new ones, so that it answers.
    let mut shares = t.sam.agent.shares().await.unwrap();
    let waiting = shares.waiting_of(&t.share).unwrap();
    let mut says = Vec::new();
    for question in [&known, &forgotten] {
        let object = question.object();
        let fresh = Question::ask("Synthetic stand-in?", now).unwrap();
        let object = object.replace(question.text(), fresh.text());
        assert!(object.contains(question.id()));
        assert_eq!(waiting.take(Some(&fresh), None, now), Took::Waiting);
        says.push((fresh, question.id().to_owned()));
    }
    let mut text = String::from_utf8(shares.bytes()).unwrap();
    for (fresh, id) in &mut says {
        text = text.replace(fresh.id(), id);
    }
    t.sam.agent.set_shares_bytes(text.as_bytes()).await;
    let shares = t.sam.agent.shares().await.unwrap();
    let here: Vec<_> = shares.all()[0].waiting().questions().collect();
    for question in &here[1..] {
        say(&t.sam, &t.share, question, line("Only by hand.")).await;
    }
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 2);
    let over = forgotten.until() + day * 30;
    let left: Duration = over - OffsetDateTime::now_utc();
    tokio::time::sleep(left.try_into().unwrap_or_default()).await;
    look(&mut t.ana).await;
    let attempts = t.ana.agent.attempts().await.unwrap();
    let asking = attempts.get(&t.id).unwrap().asking();
    let late: Vec<_> = asking.late().map(|a| a.question().to_owned()).collect();
    assert_eq!(late, [known.id()]);
    assert!(asking.answer(forgotten.id()).is_none());
    assert_eq!(asking.questions().count(), 1, "only the first is open");
    // Told once in this window, once more after an opening, and never again once it was seen.
    let mut ana = t.ana;
    for round in 0..2 {
        let told = last(&mut ana).await;
        assert_eq!(told.len(), 1, "{round}");
        assert_eq!(
            (&*told[0].question, told[0].what),
            (known.id(), Stands::Late)
        );
        // Something else changes the record.
        let more = Question::ask("Synthetic change?", OffsetDateTime::now_utc()).unwrap();
        let send = asked::Act::Send {
            id: t.id.clone(),
            question: more,
        };
        channel(&mut ana, Act::Mine(attempt::Act::Ask(send))).await;
        assert!(last(&mut ana).await.is_empty(), "{round}");
        ana = restart(ana).await;
    }
    last(&mut ana).await;
    shown(&mut ana, &t.id, &known, Stands::Late).await;
    let mut ana = restart(ana).await;
    assert!(last(&mut ana).await.is_empty());
}

/// Two shares of one name, by two people, and three questions of one minute that ended while the inbox was
/// closed: the two to one share are told apart, and the one to the other is not counted with them.
#[tokio::test(flavor = "multi_thread")]
async fn ended_questions_of_one_minute_are_counted_for_each_share() {
    places("answers-places", Duration::days(8), true).await;
}

/// The number is said until 36 days after they were asked, a day before the first is forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn ended_questions_lose_their_number_a_day_before_they_are_forgotten() {
    let (last, hour) = (Duration::days(36), Duration::hours(1));
    places("answers-places-last", last - hour, true).await;
    places("answers-places-over", last + hour, false).await;
}

async fn places(name: &str, ago: Duration, said: bool) {
    let mut t = two(name).await;
    let mut bo = party(name, "bo").await;
    let link = super::share(&bo, "payments-api", "ana").await;
    let other = use_link(&mut t.ana, &link).await.unwrap();
    look(&mut bo).await;
    digits(&mut bo, "payments-api", &t.ana, &other).await;
    for _ in 0..2 {
        look(&mut t.ana).await;
        look(&mut bo).await;
    }
    let then = OffsetDateTime::now_utc() - ago;
    let minute = then.replace_second(0).unwrap();
    let mut attempts = t.ana.agent.attempts().await.unwrap();
    let mut ids = Vec::new();
    // In turn, so that a count over both would show.
    for (to, second) in [(&t.id, 7), (&other, 7), (&t.id, 7)] {
        let at = minute + Duration::seconds(second);
        let question = Question::ask("Synthetic over?", at).unwrap();
        let asking = attempts.asking_of(to).unwrap();
        asking.ask(&question, at).unwrap();
        ids.push(question.id().to_owned());
    }
    attempts.forget(OffsetDateTime::now_utc());
    t.ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    let mut ana = t.ana;
    for round in 0..2 {
        // Looked at twice before it is taken: still one notice of each.
        Channel::end_due(&mut ana.agent, OffsetDateTime::now_utc()).await;
        ana.agent.look_at_asked_again();
        let told = last(&mut ana).await;
        for id in &ids {
            assert_eq!(told.iter().filter(|t| t.question == *id).count(), 1);
        }
        let place = |id: &String| {
            let of = told.iter().find(|t| t.question == *id).unwrap();
            assert_eq!(of.what, Stands::Over(How::NotSent));
            assert_eq!((&*of.project, &of.text), ("payments-api", &None));
            Channel::ended_place(&ana.agent, &of.id, id)
        };
        let places: Vec<_> = ids.iter().map(place).collect();
        let numbered = [Some(1), None, Some(2)];
        assert_eq!(places, if said { numbered } else { [None; 3] }, "{round}");
        // In this window nothing is told again, and no number is kept once it was said.
        ana.agent.look_at_asked_again();
        assert!(last(&mut ana).await.is_empty());
        assert_eq!(Channel::ended_place(&ana.agent, &t.id, &ids[0]), None);
        // Nothing was shown: an opening tells them again, and the same.
        ana = restart(ana).await;
    }
}

/// What this inbox tells now of its own questions that came to an end.
async fn last(ana: &mut Party) -> Vec<asked::Tells> {
    Channel::end_due(&mut ana.agent, OffsetDateTime::now_utc()).await;
    let news = Channel::link_news(&mut ana.agent);
    news.iter().filter_map(tells).cloned().collect()
}

/// What this inbox tells now of the answers its owner said yes to.
pub(super) async fn answered(sam: &mut Party) -> Vec<opened::Said> {
    Channel::end_due(&mut sam.agent, OffsetDateTime::now_utc()).await;
    let news = Channel::link_news(&mut sam.agent).into_iter();
    let said = news.filter_map(|n| match n {
        LinkNews::Answered(said) => Some(*said),
        _ => None,
    });
    said.collect()
}

/// Sam's window: opens the question that ends first, and says yes to one line of his own.
pub(super) async fn yes(sam: &mut Party, key: opened::Key, says: Says) -> opened::Done {
    let open = Act::Question(opened::Act::Open(key));
    let Done::Question(opened::Done::Opened(opened)) = channel(sam, open).await else {
        panic!("it does not open")
    };
    let act = opened::Act::Say(Box::new(opened::Yes {
        key: opened.key,
        connect_by: opened.about.connecting.map(|times| times.connect),
        says,
        bound: opened.bound,
        files: opened.copy.len(),
    }));
    let Done::Question(done) = channel(sam, Act::Question(act)).await else {
        panic!()
    };
    done
}

async fn channel(of: &mut Party, act: Act) -> Done {
    let now = OffsetDateTime::now_utc();
    Channel::share(&mut of.agent, act, now).await.unwrap()
}

pub(super) async fn waiting(sam: &mut Party) -> Vec<opened::Waits> {
    let list = Act::Question(opened::Act::List {
        opening: false,
        all: false,
    });
    let Done::Question(opened::Done::List { waits, .. }) = channel(sam, list).await else {
        panic!()
    };
    waits
}

async fn shown(ana: &mut Party, id: &str, question: &Question, what: Stands) {
    let act = asked::Act::Shown {
        id: id.into(),
        question: question.id().into(),
        what,
    };
    channel(ana, Act::Mine(attempt::Act::Ask(act))).await;
}

/// What the owner's window does, act by act: a question is listed and opened with its copy, the
/// yes sends it at once, and the same question can't be answered again. The other side is told
/// once, again after a restart as long as it was not shown, and then never more.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_question_is_answered_once_and_its_answer_told_until_it_was_shown() {
    let mut t = two("answers-window").await;
    let waits = waiting(&mut t.sam).await;
    assert_eq!(waits.len(), 1);
    assert_eq!(
        (&*waits[0].project, &*waits[0].whom),
        ("payments-api", "ana")
    );
    assert_eq!(waits[0].ends, t.question.until());
    let key = waits[0].key.clone();
    let opened::Done::Said(said) = yes(&mut t.sam, key.clone(), line("Only by hand.")).await else {
        panic!()
    };
    assert_eq!(said.became, Became::Confirmed);
    assert_eq!(said.so_far, "So far: 1 answer.");
    assert_eq!(sends(&t.sam), 1);
    let news = Channel::link_news(&mut t.sam.agent);
    let again = |n: &LinkNews| matches!(n, LinkNews::Answered(_));
    assert!(!news.iter().any(again), "said once: {news:?}");
    assert!(waiting(&mut t.sam).await.is_empty());
    let again = channel(&mut t.sam, Act::Question(opened::Act::Open(key))).await;
    assert!(matches!(
        again,
        Done::Question(opened::Done::Gone { answered: true })
    ));

    let mut ana = t.ana;
    for round in 0..2 {
        look(&mut ana).await;
        for turn in 0..2 {
            Channel::end_due(&mut ana.agent, OffsetDateTime::now_utc()).await;
            let news = Channel::link_news(&mut ana.agent);
            let told: Vec<_> = news.iter().filter_map(tells).collect();
            assert_eq!(told.len(), 1 - turn, "{round} {turn}");
            let Some(told) = told.first() else { continue };
            assert_eq!(told.what, Stands::Answered);
            assert_eq!(told.text.as_deref(), Some(t.question.text()));
            assert!(told.says == Some(line("Only by hand.")));
            assert_eq!(told.came.is_some(), round == 0);
            // Another one changes the record before this one was shown.
            let text = format!("Synthetic more {round}?");
            let more = Question::ask(&text, OffsetDateTime::now_utc()).unwrap();
            let send = asked::Act::Send {
                id: t.id.clone(),
                question: more,
            };
            channel(&mut ana, Act::Mine(attempt::Act::Ask(send))).await;
        }
        ana = restart(ana).await;
    }
    shown(&mut ana, &t.id, &t.question, Stands::Answered).await;
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    Channel::end_due(&mut ana.agent, OffsetDateTime::now_utc()).await;
    let news = Channel::link_news(&mut ana.agent);
    assert_eq!(news.iter().filter_map(tells).count(), 0);
}

fn tells(news: &LinkNews) -> Option<&asked::Tells> {
    match news {
        LinkNews::Tells(tells) => Some(tells),
        _ => None,
    }
}

/// A copy that can't be read now opens nothing and ends nothing; a changed one ends the share.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_opens_only_beside_the_copy_of_the_yes() {
    let mut t = two("answers-open").await;
    let key = waiting(&mut t.sam).await[0].key.clone();
    let open = || Act::Question(opened::Act::Open(key.clone()));
    agent_inbox::share::copy::set_failing(Some(24));
    let done = channel(&mut t.sam, open()).await;
    agent_inbox::share::copy::set_failing(None);
    assert!(matches!(done, Done::Question(opened::Done::Unread(..))));
    assert_eq!(waiting(&mut t.sam).await.len(), 1);
    let shares = t.sam.agent.shares().await.unwrap();
    std::fs::remove_file(find(&t.sam.dir, shares.all()[0].revision(), "README.md")).unwrap();
    let done = channel(&mut t.sam, open()).await;
    assert!(matches!(done, Done::Question(opened::Done::Altered(_))));
    assert!(waiting(&mut t.sam).await.is_empty());
    assert_eq!(sends(&t.sam), 0);
}

/// Two rooms fail at the relay, and then one of them no more: its answer leaves within two
/// passes, though the other room goes on failing. The relay being away is said as that.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_fails_does_not_keep_the_others_from_their_turn() {
    let mut t = two("answers-turns").await;
    let more = share(&t.sam, "design-notes", "ana-m").await;
    let second = use_link(&mut t.ana, &more).await.unwrap();
    look(&mut t.sam).await;
    digits(&mut t.sam, "design-notes", &t.ana, &second).await;
    for _ in 0..2 {
        look(&mut t.ana).await;
        look(&mut t.sam).await;
    }
    let waits = waiting(&mut t.sam).await;
    assert_eq!(waits.len(), 2);
    let shares = t.sam.agent.shares().await.unwrap();
    let first = shares.all().iter().find(|s| s.id() == t.share).unwrap();
    let room = first
        .setup()
        .unwrap()
        .step()
        .room()
        .unwrap()
        .replace(':', "%3A");
    let room = room.replace('!', "%21");
    // Neither room is answered for at first.
    t.sam.tap.interrupt(Some("/state"));
    let of = |first: bool| {
        let w = waits.iter().find(|w| (w.key.share == t.share) == first);
        w.unwrap().key.clone()
    };
    let opened::Done::Said(said) = yes(&mut t.sam, of(true), line("The first.")).await else {
        panic!()
    };
    assert_eq!((said.became, said.unreached), (Became::Ready, true));
    let opened::Done::Said(said) = yes(&mut t.sam, of(false), line("The second.")).await else {
        panic!()
    };
    assert_eq!((said.became, said.unreached), (Became::Ready, true));
    // Then the second one is, and the first still not: after at most one turn that fails.
    t.sam.tap.interrupt(Some(&format!("{room}/state")));
    let mut failed = 0;
    while sends(&t.sam) == 0 {
        failed += usize::from(t.sam.agent.send_for_shares().await.is_err());
        assert!(failed < 3, "the first room keeps the second from its turn");
    }
    t.sam.tap.interrupt(None);
    look(&mut t.sam).await;
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 2);
    let news = Channel::link_news(&mut t.sam.agent);
    let later = |n: &&LinkNews| matches!(n, LinkNews::Answered(s) if s.became == Became::Confirmed);
    assert_eq!(news.iter().filter(later).count(), 2);
}

/// It never becomes clear: that is said after a look past the question's end, not before one and
/// not while the relay can't be reached. It is said until the owner has seen it, and it stays
/// unknown.
#[tokio::test(flavor = "multi_thread")]
async fn that_nobody_will_find_out_is_said_after_a_last_look_and_once() {
    let mut t = two("answers-never").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    t.sam.tap.interrupt(Some(SENT));
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.interrupt(None);
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Unknown);
    let told = |of: &mut Party| {
        let news = Channel::link_news(&mut of.agent);
        let news = news.into_iter().filter_map(|n| match n {
            LinkNews::Unsettled(unsettled) => Some(unsettled),
            _ => None,
        });
        news.collect::<Vec<_>>()
    };
    t.sam.agent.look_for_sent().await.unwrap();
    assert!(told(&mut t.sam).is_empty(), "the question is still open");
    let end = t.question.until();
    let mut sam = t.sam;
    for round in 0..2 {
        clock(&mut sam, move |_| end);
        sam.tap.interrupt(Some("/messages?"));
        sam.agent.look_for_sent().await.unwrap();
        assert!(told(&mut sam).is_empty(), "{round}: not looked yet");
        sam.tap.interrupt(None);
        sam.agent.look_for_sent().await.unwrap();
        let all = told(&mut sam);
        assert_eq!(all.len(), 1, "{round}");
        assert_eq!((&*all[0].answer, &*all[0].whom), (&*id, "ana"));
        sam.agent.look_for_sent().await.unwrap();
        assert!(told(&mut sam).is_empty(), "{round}: once in a window");
        if round == 1 {
            let seen = opened::Act::GivenUp {
                share: all[0].share.clone(),
                answer: id.clone(),
            };
            channel(&mut sam, Act::Question(seen)).await;
        }
        sam = restart(sam).await;
    }
    clock(&mut sam, move |_| end);
    sam.agent.look_for_sent().await.unwrap();
    assert!(told(&mut sam).is_empty(), "the owner has seen it");
    assert_eq!(became(&sam, &t.share, &id).await, Became::Unknown);
    assert_eq!(sends(&sam), 0);
}

/// Types `lines` in this inbox's window. What was asked of a contact, and what was on the screen.
pub(super) async fn typed(of: &mut Party, lines: &str) -> (Vec<(String, String)>, String) {
    use agent_inbox::{
        cli::Terminal,
        owner::{Command, Console, Outcome},
    };
    let relay = agent_inbox::relay::Origin::parse(&of.account.base).unwrap();
    let input = tokio::io::BufReader::new(lines.as_bytes());
    let (mut screen, mut asked) = (Vec::new(), Vec::new());
    let user = of.account.user_id.clone();
    let mut window = Terminal::new(input, &mut screen).with_sharing(of.dir.clone(), relay, &user);
    window.names(&Channel::peers(&of.agent));
    while let Some(command) = window.next().await {
        match command {
            Command::Share(act) => {
                let done = Channel::share(&mut of.agent, *act, OffsetDateTime::now_utc()).await;
                window.answer(Outcome::Share(Box::new(done.unwrap())));
            }
            Command::Ask {
                pairing_id,
                message,
            } => {
                let text = message["parts"][0]["text"].as_str().unwrap().to_owned();
                asked.push((pairing_id, text));
            }
            _ => panic!("another command"),
        }
    }
    drop(window);
    (asked, String::from_utf8(screen).unwrap())
}

/// A contact by codes and a project have one name, or the project is called like a contact's
/// ID, also after a rename: nothing goes to either until it is said which. Each has a complete
/// command. What names only one goes where it always went.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_means_a_contact_and_a_project_goes_to_neither() {
    let mut t = two("answers-names").await;
    let mut bo = party("answers-names", "bo").await;
    let (_, with_bo) = pair(&mut bo, &mut t.ana).await;
    let ana = &mut t.ana;
    for (id, to) in [(&*with_bo, "bo"), ("pairing-0001", "sam")] {
        Channel::name_pairing(&mut ana.agent, id, to).await.unwrap();
    }
    // Only one is meant.
    let (asked, _) = typed(ana, "ask bo from sam\nask bo\nIs it late?\n").await;
    let to_bo = |text: &str| (with_bo.clone(), text.to_owned());
    assert_eq!(asked, [to_bo("from sam"), to_bo("Is it late?")]);
    let (asked, text) = typed(ana, "ask payments-api Is it late?\n\n").await;
    assert!(
        asked.is_empty() && text.contains("Your question to payments-api"),
        "{text}"
    );
    let sent = sends(ana);

    Channel::name_pairing(&mut ana.agent, &with_bo, "payments-api")
        .await
        .unwrap();
    for rest in ["Is it late?", "", "from bo", "from sam now"] {
        let (asked, text) = typed(ana, &format!("ask payments-api {rest}\ny\ny\n")).await;
        assert!(asked.is_empty(), "{rest}: {asked:?}");
        assert!(
            text.contains("payments-api means a contact and a project here."),
            "{text}"
        );
        assert!(
            text.contains("  ask payments-api --project general <question>\n"),
            "{text}"
        );
        assert!(text.contains("  ask payments-api from sam\n"), "{text}");
        assert!(!text.contains("Send it?"), "{text}");
    }
    let line = "ask payments-api --project general Is it late?\n";
    let (asked, _) = typed(ana, line).await;
    assert_eq!(asked, [to_bo("Is it late?")]);
    let (asked, text) = typed(ana, "ask payments-api from sam\nIs it late?\n\n\n").await;
    assert!(asked.is_empty() && text.contains("shared by sam"), "{text}");
    assert!(
        text.contains("Send it?") && text.contains("Nothing was sent."),
        "{text}"
    );

    // The person who shares it is called like it: a person of a link is asked through a
    // project only, so the project is meant, and its own screen comes first.
    Channel::name_pairing(&mut ana.agent, &with_bo, "bo")
        .await
        .unwrap();
    let sam = "pairing-0001";
    Channel::name_pairing(&mut ana.agent, sam, "payments-api")
        .await
        .unwrap();
    let (asked, text) = typed(ana, "ask payments-api Is it late?\n\n").await;
    assert!(asked.is_empty() && text.contains("Send it?"), "{text}");

    // A project called like bo's ID.
    let mut attempts = ana.agent.attempts().await.unwrap();
    let text = String::from_utf8(attempts.bytes()).unwrap();
    let named = text.replace("\"payments-api\"", &format!("\"{with_bo}\""));
    assert_ne!(text, named);
    attempts = agent_inbox::share::attempt::Attempts::read(Some(named.as_bytes())).unwrap();
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    let (asked, text) = typed(ana, &format!("ask {with_bo} Is it late?\n")).await;
    assert!(
        asked.is_empty() && text.contains("means a contact and a project here."),
        "{text}"
    );
    let (asked, _) = typed(ana, "ask bo Is it late?\n").await;
    assert_eq!(asked, [to_bo("Is it late?")]);
    assert_eq!(sends(ana), sent, "nothing left without a yes");
}

/// An answer that never left is told of, whatever ended it: its question's end, its share's, or
/// a check. Once in a window, and after an opening until it was seen.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_never_left_is_told_until_it_was_seen() {
    let mut t = two("answers-never-left").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    assert!(answered(&mut t.sam).await.is_empty(), "it still waits");
    let good = t.sam.agent.shares().await.unwrap();
    for what in ["the question", "the share"] {
        let mut shares = good.clone();
        match what {
            "the question" => assert!(shares.end_questions(t.question.until())),
            _ => assert!(shares.end_questions(shares.all()[0].until())),
        }
        keep(&t.sam, &shares).await;
        for round in 0..2 {
            let told = answered(&mut t.sam).await;
            assert_eq!(told.len(), 1, "{what} {round}");
            assert_eq!(
                (&*told[0].answer, told[0].became),
                (&*id, Became::Withdrawn)
            );
            assert_eq!(told[0].row.ended.is_some(), what == "the share");
            keep(&t.sam, &shares).await;
            assert!(answered(&mut t.sam).await.is_empty(), "{what} {round}");
            t.sam = restart(t.sam).await;
            keep(&t.sam, &shares).await;
        }
        answered(&mut t.sam).await;
        let seen = opened::Act::GivenUp {
            share: t.share.clone(),
            answer: id.clone(),
        };
        channel(&mut t.sam, Act::Question(seen)).await;
        t.sam = restart(t.sam).await;
        assert!(answered(&mut t.sam).await.is_empty(), "{what}");
    }
    assert_eq!(sends(&t.sam), 0);
}

/// The share gave its place to another one before it was clear whether its answer had left. The
/// relay has it: that is told once, for the share it was for, and nothing is sent.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_found_after_the_share_was_replaced_is_told_for_that_share() {
    let mut t = two("answers-replaced").await;
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    t.sam.tap.rewrite(|path, answer| {
        if path.contains(SENT) {
            *answer = serde_json::json!({});
        }
    });
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Unknown);
    answered(&mut t.sam).await;
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    channel(&mut t.sam, stop).await;
    share_with(&t.sam, "payments-api", "ana", Some(&t.ana)).await;
    let shares = t.sam.agent.shares().await.unwrap();
    assert!(shares.all().iter().all(|s| s.id() != t.share), "replaced");
    for round in 0..2 {
        t.sam.agent.look_for_sent().await.unwrap();
        let told = answered(&mut t.sam).await;
        assert_eq!(told.len(), 1 - round, "{round}");
        let Some(told) = told.first() else { continue };
        assert_eq!((&*told.share, &*told.answer), (&*t.share, &*id));
        assert_eq!((told.became, told.found), (Became::Confirmed, true));
        assert_eq!(
            (&*told.row.project, &*told.row.whom),
            ("payments-api", "ana")
        );
        let text = opened::news(told, "14:32", OffsetDateTime::now_utc());
        assert!(
            text.contains("the relay has your answer") && !text.contains("14:32"),
            "{text}"
        );
    }
    assert_eq!(sends(&t.sam), 1);
}

/// While the owner picks, a file of the copy is found changed. It is back by the time that is
/// recorded: the share ends all the same. One that only can't be read ends nothing, and what
/// was found of another copy ends nothing either.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_seen_while_picking_ends_the_share_though_the_file_is_back() {
    let mut t = two("answers-pick").await;
    let key = waiting(&mut t.sam).await[0].key.clone();
    let shares = t.sam.agent.shares().await.unwrap();
    let revision = shares.all()[0].revision().to_owned();
    let file = find(&t.sam.dir, &revision, "README.md");
    let bytes = std::fs::read(&file).unwrap();

    let open = Act::Question(opened::Act::Open(key.clone()));
    let Done::Question(opened::Done::Opened(opened)) = channel(&mut t.sam, open).await else {
        panic!("it does not open")
    };
    let pick = |copy| Quote::from(copy, "README.md", 1, 1).err();
    agent_inbox::share::copy::set_failing(Some(24));
    let unread = pick(&opened.copy);
    agent_inbox::share::copy::set_failing(None);
    assert_eq!(unread, Some(agent_inbox::share::answer::NoQuote::Unread));
    let done = channel(&mut t.sam, Act::Question(opened::Act::Unread(key.clone()))).await;
    assert!(matches!(done, Done::Question(opened::Done::Unread(..))));
    assert_eq!(waiting(&mut t.sam).await.len(), 1);

    let changed = |revision: &str| opened::Act::Changed {
        share: key.share.clone(),
        revision: revision.to_owned(),
    };
    let done = channel(&mut t.sam, Act::Question(changed("another"))).await;
    assert!(matches!(done, Done::Question(opened::Done::Gone { .. })));
    assert_eq!(waiting(&mut t.sam).await.len(), 1);

    let (mut reply, _) = agent_inbox::share::reply::Reply::start(
        opened.about.clone(),
        opened.question.clone(),
        opened.copy,
    );
    writable(&file);
    std::fs::write(&file, vec![b'x'; bytes.len()]).unwrap();
    reply.line("Synthetic");
    assert!(reply.line("1") == agent_inbox::share::reply::Next::Changed);
    std::fs::write(&file, &bytes).unwrap();
    let done = channel(&mut t.sam, Act::Question(changed(&revision))).await;
    assert!(matches!(done, Done::Question(opened::Done::Altered(_))));
    let sam = restart(t.sam).await;
    let shares = sam.agent.shares().await.unwrap();
    assert_eq!(shares.all()[0].ended(), Some(End::Altered));
}

fn writable(file: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// One room never answers a look. It takes the time of one look; the answer in the other room is
/// found at the next. In the other order, what was not found past its question's end is told
/// before the slow one takes the rest of the time, and of the slow one nothing is said.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_look_hides_neither_a_hit_nor_a_miss() {
    let mut t = two("answers-slow").await;
    let more = share(&t.sam, "design-notes", "ana-m").await;
    let second = use_link(&mut t.ana, &more).await.unwrap();
    look(&mut t.sam).await;
    digits(&mut t.sam, "design-notes", &t.ana, &second).await;
    for _ in 0..2 {
        look(&mut t.ana).await;
        look(&mut t.sam).await;
    }
    let shares = t.sam.agent.shares().await.unwrap();
    let other = shares.all().iter().find(|s| s.id() != t.share).unwrap();
    let theirs = other.waiting().questions().next().unwrap();
    let (other, end) = (
        other.id().to_owned(),
        theirs.until().max(t.question.until()),
    );
    let path = |share: &str| {
        let of = shares.all().iter().find(|s| s.id() == share).unwrap();
        let room = of.setup().unwrap().step().room().unwrap();
        let room = room.replace('!', "%21").replace(':', "%3A");
        format!("{room}/messages")
    };
    // The first is at the relay, and the second is not.
    let hit = say(&t.sam, &t.share, &t.question, line("The first.")).await;
    t.sam.tap.rewrite(|path, answer| {
        if path.contains(SENT) {
            *answer = serde_json::json!({});
        }
    });
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.clear_rewrite();
    let miss = say(&t.sam, &other, &theirs, line("The second.")).await;
    t.sam.tap.interrupt(Some(SENT));
    t.sam.agent.send_for_shares().await.unwrap();
    t.sam.tap.interrupt(None);
    let unknown = t.sam.agent.shares().await.unwrap();
    answered(&mut t.sam).await;

    let look_once = async |sam: &mut Party| {
        let (tap, before) = (sam.tap.clone(), sam.tap.hung.lock().unwrap().len());
        tokio::select! {
            _ = sam.agent.look_for_sent() => panic!("it did not wait for the relay"),
            () = tap.until_hung(before) => {}
        }
    };
    // The one that is not there is slow: at the latest the second look finds the other.
    t.sam.tap.hang(Some(&path(&other)));
    for _ in 0..2 {
        look_once(&mut t.sam).await;
    }
    assert_eq!(became(&t.sam, &t.share, &hit).await, Became::Confirmed);
    assert_eq!(answered(&mut t.sam).await.len(), 1);

    // Now the one that is there is slow, and both questions are over.
    t.sam = restart(t.sam).await;
    keep(&t.sam, &unknown).await;
    clock(&mut t.sam, move |_| end);
    t.sam.tap.hang(Some(&path(&t.share)));
    let mut told = Vec::new();
    for _ in 0..2 {
        look_once(&mut t.sam).await;
        let news = Channel::link_news(&mut t.sam.agent).into_iter();
        told.extend(news.filter_map(|n| match n {
            LinkNews::Unsettled(u) => Some((u.share, u.answer)),
            _ => None,
        }));
    }
    assert_eq!(told, [(other.clone(), miss.clone())]);
    assert_eq!(sends(&t.sam), 1);
}

/// The share and the key of the question that came with the request, right after the match.
async fn first(sam: &mut Party) -> opened::Key {
    let waits = waiting(sam).await;
    assert_eq!(waits.len(), 1);
    assert!(waits[0].connecting);
    waits[0].key.clone()
}

/// The two connect. Nothing is asked of the relay for an answer before that.
async fn connect(sam: &mut Party, ana: &mut Party) {
    look(ana).await;
    look(sam).await;
    look(ana).await;
}

pub(super) async fn back(sam: &mut Party, act: opened::Act) -> opened::Done {
    let Done::Question(done) = channel(sam, Act::Question(act)).await else {
        panic!()
    };
    done
}

pub(super) fn payments(whom: Option<&str>) -> opened::Act {
    opened::Act::Back {
        project: "payments-api".into(),
        whom: whom.map(str::to_owned),
    }
}

/// Every kind of answer to the question that came with the request, given right after the
/// match: it is saved, a restart changes nothing, nothing leaves for it before the two are
/// connected, and then it goes once.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_given_while_connecting_leaves_once_when_connected() {
    for kind in 0..4 {
        let (mut sam, mut ana, id) = matched(&format!("early-{kind}")).await;
        let key = first(&mut sam).await;
        let shares = sam.agent.shares().await.unwrap();
        let question = shares.all()[0].waiting().questions().next().unwrap();
        let says = match kind {
            0 => quote(&sam, &key.share, "README.md", 1, 1).await,
            1 => line("Only by hand."),
            2 => Says::NothingShared {},
            _ => Says::NoAnswer {},
        };
        let opened::Done::Said(said) = yes(&mut sam, key.clone(), says.clone()).await else {
            panic!("{kind}: not saved")
        };
        assert_eq!(
            (said.became, said.connect_by.is_some()),
            (Became::Saved, true),
            "{kind}"
        );
        let opened::Done::Back(all) = back(&mut sam, payments(None)).await else {
            panic!("{kind}: not found")
        };
        let mut other = all[0].clone();
        other.key.question = "another".into();
        let other = back(&mut sam, opened::Act::TakeBack(Box::new(other))).await;
        assert!(matches!(
            other,
            opened::Done::NotThis(agent_inbox::share::back::Kept::None)
        ));
        let mut sam = restart(sam).await;
        look(&mut sam).await;
        sam.agent.send_for_shares().await.unwrap();
        assert_eq!(sends(&sam), 0, "{kind}");
        assert_eq!(became(&sam, &key.share, &said.answer).await, Became::Saved);
        connect(&mut sam, &mut ana).await;
        for _ in 0..3 {
            sam.agent.send_for_shares().await.unwrap();
            look(&mut sam).await;
        }
        assert_eq!(sends(&sam), 1, "{kind}");
        let is = became(&sam, &key.share, &said.answer).await;
        assert_eq!(is, Became::Confirmed, "{kind}");
        look(&mut ana).await;
        assert!(answer(&ana, &id, &question).await == Some(says), "{kind}");
        let stale = opened::Act::TakeBack(Box::new(all[0].clone()));
        assert!(matches!(
            back(&mut sam, stale).await,
            opened::Done::NotThis(agent_inbox::share::back::Kept::Sent)
        ));
        assert!(matches!(
            back(&mut sam, payments(None)).await,
            opened::Done::NotBack(agent_inbox::share::back::Kept::Sent, ..)
        ));
    }
}

/// Taken back while it is saved: nothing leaves when the two connect, and the same question
/// waits. The yes of a screen from before does nothing any more. They were connected before the
/// yes to saving another: nothing is saved, and it is shown again as one to send.
#[tokio::test(flavor = "multi_thread")]
async fn a_saved_answer_is_taken_back_and_an_old_screen_changes_nothing() {
    use agent_inbox::share::back::Kept;
    let (mut sam, mut ana, _) = matched("early-back").await;
    let key = first(&mut sam).await;
    let none = back(&mut sam, payments(Some("ana"))).await;
    assert!(matches!(none, opened::Done::NotBack(Kept::None, ..)));
    yes(&mut sam, key.clone(), line("Only by hand.")).await;
    let other = back(&mut sam, payments(Some("ben"))).await;
    assert!(matches!(other, opened::Done::NotBack(Kept::None, ..)));
    let opened::Done::Back(all) = back(&mut sam, payments(Some("ana"))).await else {
        panic!("not found")
    };
    assert_eq!((all.len(), &all[0].key), (1, &key));
    let take = || opened::Act::TakeBack(Box::new(all[0].clone()));
    assert!(matches!(
        back(&mut sam, take()).await,
        opened::Done::TakenBack(_)
    ));
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert!(matches!(
        back(&mut sam, take()).await,
        opened::Done::NotThis(Kept::None)
    ));

    let open = Act::Question(opened::Act::Open(first(&mut sam).await));
    let Done::Question(opened::Done::Opened(opened)) = channel(&mut sam, open).await else {
        panic!("it does not open")
    };
    assert!(opened.about.connecting.is_some());
    connect(&mut sam, &mut ana).await;
    let say = opened::Act::Say(Box::new(opened::Yes {
        key: opened.key,
        connect_by: opened.about.connecting.map(|times| times.connect),
        says: line("Only by hand."),
        bound: opened.bound,
        files: opened.copy.len(),
    }));
    let opened::Done::Again(again, says) = back(&mut sam, say).await else {
        panic!("saved though they are connected")
    };
    assert!(again.about.connecting.is_none() && says == line("Only by hand."));
    sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&sam), 0);
    assert_eq!(waiting(&mut sam).await.len(), 1);
}

/// Stopped while an answer is saved: it is told as one that was never sent, its text is gone,
/// and nothing leaves when the other side goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_while_connecting_deletes_the_saved_answer() {
    let (mut sam, mut ana, _) = matched("early-stop").await;
    let key = first(&mut sam).await;
    let opened::Done::Said(said) = yes(&mut sam, key.clone(), line("Only by hand.")).await else {
        panic!()
    };
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    act(&mut sam, stop).await;
    let told = answered(&mut sam).await;
    assert_eq!(told.len(), 1);
    assert!(told[0].connect_by.is_some() && told[0].became == Became::Withdrawn);
    let text = opened::news(&told[0], "14:32", OffsetDateTime::now_utc());
    assert!(text.contains("Your saved answer"), "{text}");
    let kept = String::from_utf8(sam.agent.shares().await.unwrap().bytes()).unwrap();
    assert!(!kept.contains("by hand"));
    connect(&mut sam, &mut ana).await;
    sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&sam), 0);
    let is = became(&sam, &key.share, &said.answer).await;
    assert_eq!(is, Became::Withdrawn);
}

/// Two questions wait when the share ends, by a stop or by a changed copy: both screens say how
/// many ended with it.
#[tokio::test(flavor = "multi_thread")]
async fn what_ended_with_a_share_is_counted_on_the_screen() {
    for changed in [false, true] {
        let mut t = two(&format!("answers-cut-{changed}")).await;
        ask(&t.ana, &t.id, "Synthetic second?").await;
        t.ana.agent.send_for_shares().await.unwrap();
        look(&mut t.sam).await;
        assert_eq!(waiting(&mut t.sam).await.len(), 2);
        let mut lines = "stop payments-api with ana\ny\n";
        if changed {
            let shares = t.sam.agent.shares().await.unwrap();
            let file = find(&t.sam.dir, shares.all()[0].revision(), "README.md");
            writable(&file);
            std::fs::write(&file, "Changed.\n").unwrap();
            lines = "questions\nopen 1\n";
        }
        let (_, screen) = typed(&mut t.sam, lines).await;
        let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
        // Only a stop of the owner's has the longer words.
        let says = match changed {
            true => "2 questions that waited have ended with it. ana isn't told",
            false => "have ended with it. Your inbox now tries to leave the connection. If it",
        };
        assert!(flat.contains(says), "{changed}: {screen}");
        if !changed {
            let was = "Your inbox no longer takes questions from ana about payments-api. \
                       What ana already received stays with ana.";
            assert!(flat.contains(was), "{screen}");
        }
    }
}

/// Said to be on its way: ten seconds later it is told that it still waits, unless it went
/// before that.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_on_its_way_is_told_again_only_if_it_still_waits() {
    for goes in [false, true] {
        let mut t = two(&format!("answers-soon-{goes}")).await;
        let key = waiting(&mut t.sam).await[0].key.clone();
        (t.sam.agent.hold())();
        let opened::Done::Said(said) = yes(&mut t.sam, key, line("Only by hand.")).await else {
            panic!()
        };
        assert_eq!((said.became, said.sending), (Became::Ready, true));
        assert!(answered(&mut t.sam).await.is_empty());
        if goes {
            look(&mut t.sam).await;
            t.sam.agent.send_for_shares().await.unwrap();
            let told = answered(&mut t.sam).await;
            assert_eq!(told.len(), 1);
            assert_eq!(told[0].became, Became::Confirmed);
        }
        let later = OffsetDateTime::now_utc() + Duration::seconds(11);
        Channel::end_due(&mut t.sam.agent, later).await;
        let news = Channel::link_news(&mut t.sam.agent);
        let waits = |n: &&LinkNews| matches!(n, LinkNews::Answered(s) if s.became == Became::Ready && !s.sending);
        assert_eq!(
            news.iter().filter(waits).count(),
            usize::from(!goes),
            "{goes}"
        );
    }
}

/// Sam's window right after the match: what he sees before the yes to saving an answer, in his
/// lists after it, and when he takes it back.
#[tokio::test(flavor = "multi_thread")]
async fn the_window_saves_an_answer_while_connecting_and_takes_it_back() {
    let (mut sam, _ana, _) = matched("early-window").await;
    let lines = "questions\nopen 1\nw\nOnly by hand.\ny\nlinks\ntake back payments-api\n\n\
                 take back payments-api ana\ny\nquestions\ntake back payments-api\n";
    let (_, screen) = typed(&mut sam, lines).await;
    let flat = screen.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut from = 0;
    for part in [
        "payments-api, from ana, still connecting:",
        "| Only by hand.",
        "ana is still connecting. If you say yes, your inbox will try to send this automatically \
         when the connection is ready, even after a restart.",
        "take back payments-api ana",
        "This works until ",
        "on this computer's clock. If ana is not connected by then, or the answer not sent,",
        "Save it? [y = yes / Return = back]",
        "Answer saved. Nothing sent yet.",
        "1 answer saved, not sent",
        "Take back this answer? [y = yes / Return = keep]",
        "Kept. The answer still waits to be sent.",
        "Your answer: | Only by hand.",
        "Your answer is deleted. Nothing was sent. The question waits for you again,",
        "1 question waits for you.",
        "No answer about payments-api waits to be sent. Nothing was changed.",
    ] {
        let at = flat[from..].find(part);
        from += at.unwrap_or_else(|| panic!("no {part:?} in {screen}")) + part.len();
    }
}

/// Sam's record with the room asked for at `since`, and no word of the relay about it.
async fn in_flight(sam: &Party, since: OffsetDateTime) {
    let shares = sam.agent.shares().await.unwrap();
    let was = String::from_utf8(shares.bytes()).unwrap();
    let step = serde_json::to_string(shares.all()[0].setup().unwrap().step()).unwrap();
    let asked = agent_inbox::share::setup::Step::InFlight { since };
    let asked = serde_json::to_string(&asked).unwrap();
    assert_eq!(was.matches(&step).count(), 1, "{step}");
    let shares = Shares::read(Some(was.replace(&step, &asked).as_bytes())).unwrap();
    keep(sam, &shares).await;
}

/// While Sam looks at the answer, the time to connect gets earlier: nothing is saved, and it is
/// shown again with the new one. Saved with that, it is over at that moment, and told; and also
/// if the inbox was closed then.
#[tokio::test(flavor = "multi_thread")]
async fn the_time_to_connect_by_is_the_one_that_was_shown() {
    for closed in [false, true] {
        let (mut sam, _ana, _) = matched(&format!("early-by-{closed}")).await;
        let key = first(&mut sam).await;
        let open = Act::Question(opened::Act::Open(key.clone()));
        let Done::Question(opened::Done::Opened(shown)) = channel(&mut sam, open).await else {
            panic!("it does not open")
        };
        let times = shown.about.connecting.unwrap();
        assert_eq!((times.connect, times.send), (shown.ends, shown.ends));
        let now = OffsetDateTime::now_utc();
        let left = Duration::seconds(if closed { 4 } else { 3600 });
        in_flight(&sam, now - Duration::hours(24) + left).await;
        let act = |shown: &opened::Opened, says| {
            opened::Act::Say(Box::new(opened::Yes {
                key: key.clone(),
                connect_by: shown.about.connecting.map(|times| times.connect),
                says,
                bound: shown.bound.clone(),
                files: 3,
            }))
        };
        let says = line("Only by hand.");
        let opened::Done::Again(shown, says) = back(&mut sam, act(&shown, says)).await else {
            panic!("saved with a time that is no longer so")
        };
        let times = shown.about.connecting.unwrap();
        assert_eq!((times.connect, times.send), (now + left, shown.ends));
        let opened::Done::Said(said) = back(&mut sam, act(&shown, says)).await else {
            panic!("not saved")
        };
        let by = said.connect_by.unwrap();
        assert!(by <= now + left && by > now + left - Duration::seconds(1));
        let told = if closed {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            sam = restart(sam).await;
            look(&mut sam).await;
            answered(&mut sam).await
        } else {
            Channel::end_due(&mut sam.agent, by - Duration::seconds(1)).await;
            let is = became(&sam, &key.share, &said.answer).await;
            assert_eq!(is, Became::Saved);
            Channel::end_due(&mut sam.agent, by).await;
            answered(&mut sam).await
        };
        let is = became(&sam, &key.share, &said.answer).await;
        assert_eq!(is, Became::Withdrawn, "{closed}");
        assert_eq!(sends(&sam), 0);
        assert_eq!(told.len(), 1, "{closed}");
        let text = opened::news(&told[0], "14:32", by);
        assert!(text.contains("Your saved answer"), "{text}");
        let why = if closed {
            "did not confirm the connection within 24"
        } else {
            "was not connected by"
        };
        assert!(text.contains(why), "{closed}: {text}");
    }
}

/// The look for the room takes until its 24 hours are over: what it found is not taken. With one
/// tick left it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_for_the_room_that_ends_too_late_finds_nothing() {
    let (mut sam, _ana, _) = matched("early-look").await;
    look(&mut sam).await;
    let since = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let end = since + Duration::hours(24);
    for (at, goes) in [(end, false), (end - Duration::nanoseconds(1), true)] {
        in_flight(&sam, since).await;
        sam = restart(sam).await;
        clock(&mut sam, move |work| match work {
            "the record of a step" => at,
            _ => OffsetDateTime::now_utc(),
        });
        look(&mut sam).await;
        let shares = sam.agent.shares().await.unwrap();
        let room = shares.all()[0].setup().unwrap().step().room().is_some();
        assert_eq!(room, goes);
    }
}

/// Sam's answer is taken by the relay, then he stops the share at once, and his inbox leaves the
/// room, or does not get through to the relay with that (`leaves`). `between`: so many other
/// events lie between the two. The answered question is `t.question`; Ana's inbox did not look.
async fn answered_then_stopped(test: &str, between: usize, leaves: bool) -> (Two, String) {
    let mut t = two(test).await;
    let shares = t.sam.agent.shares().await.unwrap();
    let room = shares.all()[0].setup().unwrap().step().room();
    let room = room.unwrap().to_owned();
    let id = say(&t.sam, &t.share, &t.question, line("Only by hand.")).await;
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(became(&t.sam, &t.share, &id).await, Became::Confirmed);
    let at = format!("/_matrix/client/v3/rooms/{}", room.replace(':', "%3A"));
    for i in 0..between {
        let path = format!("{at}/send/org.example.synthetic/{i}");
        let body = Some(serde_json::json!({}));
        t.sam.tap.raw(Method::Put, &path, body).await.unwrap();
    }
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    let left = |t: &Two| count(&t.sam, Method::Post, "/leave");
    if !leaves {
        t.sam.tap.interrupt(Some("/leave"));
    }
    act(&mut t.sam, stop).await;
    look(&mut t.sam).await;
    assert_eq!(left(&t), usize::from(leaves));
    (t, room)
}

/// The answer is there, once, and after a restart as well; the connection is over.
async fn arrived_and_over(ana: Party, id: &str, question: &Question) -> Party {
    let mut ana = ana;
    look(&mut ana).await;
    look(&mut ana).await;
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    assert_eq!(
        answer(&ana, id, question).await,
        Some(line("Only by hand."))
    );
    let over = State::Over {
        why: Over::Left,
        told: false,
    };
    assert_eq!(state(&ana, id).await, over);
    ana
}

/// Ana's record on disk, changed while her inbox is closed.
async fn rewritten(ana: Party, change: impl Fn(&mut Value)) -> Party {
    let file = ana.dir.join("state.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    change(&mut kept);
    std::fs::write(&file, serde_json::to_vec(&kept).unwrap()).unwrap();
    restart(ana).await
}

fn pairing(ana: &Party) -> Value {
    let kept = std::fs::read(ana.dir.join("state.json")).unwrap();
    let kept: Value = serde_json::from_slice(&kept).unwrap();
    let pairings = kept["pairings"].as_object().unwrap();
    pairings.values().next().unwrap().clone()
}

/// What the relay says of the room in each answer, changed before Ana's inbox has it.
fn told_of(ana: &Party, room: &str, change: impl Fn(&mut Vec<Value>) + Send + 'static) {
    let room = room.to_owned();
    ana.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            if let Some(room) = answer["rooms"]["join"].get_mut(&room) {
                // Without anything new the relay may leave the list out.
                if let Some(events) = room.pointer_mut("/timeline/events") {
                    change(events.as_array_mut().unwrap());
                }
            }
        }
    });
}

fn is_leave(e: &Value) -> bool {
    e["type"] == "m.room.member" && e["content"]["membership"] == "leave"
}

/// The relay can't be reached for the leaving: his account stays in the room, and the answer
/// arrives.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_sent_before_a_stop_arrives() {
    let (t, _) = answered_then_stopped("stop-stays", 0, false).await;
    let mut ana = restart(t.ana).await;
    look(&mut ana).await;
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    let said = answer(&ana, &t.id, &t.question).await;
    assert_eq!(said, Some(line("Only by hand.")));
}

/// His account leaves right after it: in the same answer of the relay, and with more between
/// than one answer holds, where a page fails first.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_sent_before_a_stop_that_leaves_arrives() {
    let (t, _) = answered_then_stopped("stop-leaves", 0, true).await;
    let ana = restart(t.ana).await;
    arrived_and_over(ana, &t.id, &t.question).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_pages_before_a_leaving_arrives_once_every_page_is_there() {
    let (t, _) = answered_then_stopped("stop-pages", 70, true).await;
    let mut ana = restart(t.ana).await;
    ana.tap.interrupt(Some("/messages"));
    // Without a page, the first answer is only looked through.
    assert!(ana.agent.sync_once(0).await.is_err());
    assert!(ana.tap.cut_off.lock().unwrap().is_empty());
    assert!(ana.agent.sync_once(0).await.is_err());
    assert!(!ana.tap.cut_off.lock().unwrap().is_empty(), "it is paged");
    assert_eq!(answer(&ana, &t.id, &t.question).await, None);
    assert_eq!(pairing(&ana)["state"], "active");
    ana.tap.interrupt(None);
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// His leaving is first seen in the state of the first answer, without a place, while messages were
/// left out of it. Its ID is written at once. The relay does not say it again: everything waits,
/// also over a restart, until that very event stands in its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_leaving_first_seen_without_a_place_waits_for_that_very_event() {
    let (t, room) = answered_then_stopped("stop-unordered", 70, true).await;
    let (tap, seen) = (t.ana.tap.clone(), Arc::new(Mutex::new(None)));
    let mut ana = restart(t.ana).await;
    let before = pairing(&ana);
    assert!(before["departed"].is_null());
    // Only the first answer has it, and only in the state.
    let (noted, of) = (seen.clone(), room.clone());
    tap.rewrite(move |path, answer| {
        if !path.contains("/sync") && !path.contains("/messages") {
            return;
        }
        if path.contains("/messages") {
            let events = answer["chunk"].as_array_mut().unwrap();
            return events.retain(|e| !is_leave(e));
        }
        let Some(room) = answer["rooms"]["join"].get_mut(&of) else {
            return;
        };
        let mut leave = None;
        for part in ["/timeline/events", "/state/events"] {
            if let Some(events) = room.pointer_mut(part).and_then(Value::as_array_mut) {
                leave = events.iter().find(|e| is_leave(e)).cloned().or(leave);
                events.retain(|e| !is_leave(e));
            }
        }
        let mut noted = noted.lock().unwrap();
        if noted.is_none() {
            assert!(path.contains("full_state"));
            assert_eq!(room["timeline"]["limited"], true);
            let leave = leave.unwrap();
            *noted = Some(leave["event_id"].clone());
            room["state"] = serde_json::json!({ "events": [leave] });
        }
    });
    let since = |ana: &Party| {
        let state = std::fs::read(ana.dir.join("state.json")).unwrap();
        serde_json::from_slice::<Value>(&state).unwrap()["since"].clone()
    };
    let position = since(&ana);
    assert!(ana.agent.sync_once(0).await.is_err());
    let held = pairing(&ana);
    let id = seen.lock().unwrap().clone().unwrap();
    assert_eq!((&held["departed"], &held["state"]), (&id, &before["state"]));
    for _ in 0..2 {
        for _ in 0..2 {
            assert!(ana.agent.sync_once(0).await.is_err());
            assert_eq!(
                (pairing(&ana), since(&ana)),
                (held.clone(), position.clone())
            );
            assert_eq!(answer(&ana, &t.id, &t.question).await, None);
            assert_eq!(sends(&ana), 0);
        }
        ana = restart(ana).await;
        assert_eq!(pairing(&ana)["departed"], id);
    }
    ana.tap.clear_rewrite();
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// The answer comes before its key. Before the leaving is known it waits like any other message,
/// and it is read, once, in the very answer of the relay that has the leaving, if the key is
/// there by then.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_before_its_key_is_read_until_the_leaving_is_taken_in() {
    let (t, room) = answered_then_stopped("stop-late-key", 0, true).await;
    let mut ana = restart(t.ana).await;
    let keys = Keys::held_from(&ana);
    let (of, hidden) = (keys.clone(), Arc::new(AtomicBool::new(true)));
    let hides = hidden.clone();
    let place = Mutex::new(None);
    ana.tap.rewrite(move |path, answer| {
        if !path.contains("/sync") {
            return;
        }
        of.pass(answer);
        // The relay tells of the leaving only later.
        let mut place = place.lock().unwrap();
        if let Some(room) = answer["rooms"]["join"].get_mut(&room) {
            let events = room["timeline"]["events"].as_array_mut().unwrap();
            let at = events.iter().position(is_leave);
            if let Some(at) = at.filter(|_| hides.load(Ordering::Relaxed)) {
                *place = Some(events.remove(at));
            }
        }
        if !hides.load(Ordering::Relaxed) {
            if let Some(leave) = place.take() {
                answer["rooms"]["join"][&room] =
                    serde_json::json!({"timeline": {"events": [leave], "limited": false}});
            }
        }
    });
    look(&mut ana).await;
    assert_eq!(answer(&ana, &t.id, &t.question).await, None);
    assert_eq!(pairing(&ana)["unread"].as_array().unwrap().len(), 1);
    assert_eq!(pairing(&ana)["state"], "active");
    keys.let_go();
    hidden.store(false, Ordering::Relaxed);
    let _ = ana.agent.sync_once(0).await;
    assert_eq!(pairing(&ana)["state"], "suspended");
    let there = Some(line("Only by hand."));
    assert_eq!(answer(&ana, &t.id, &t.question).await, there);
    assert!(pairing(&ana)["unread"].is_null());
    ana.tap.clear_rewrite();
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// The program stops between the two writes of an answer whose key came late: its record is
/// written, its mark is not, and the message is still among those kept. The mark is made good
/// from the record at the start; then the message is found to be read already.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_between_the_record_and_the_mark_of_a_late_answer() {
    let (t, _) = answered_then_stopped("stop-late-mark", 0, false).await;
    let mut ana = restart(t.ana).await;
    let keys = Keys::held_from(&ana);
    look(&mut ana).await;
    let waiting = pairing(&ana);
    assert_eq!(waiting["unread"].as_array().unwrap().len(), 1);
    keys.let_go();
    look(&mut ana).await;
    let there = Some(line("Only by hand."));
    assert_eq!(answer(&ana, &t.id, &t.question).await, there);
    let read = pairing(&ana);
    assert_ne!(read["replay_marks"], waiting["replay_marks"]);
    let mut ana = rewritten(ana, |kept| {
        for pairing in kept["pairings"].as_object_mut().unwrap().values_mut() {
            *pairing = waiting.clone();
        }
    })
    .await;
    assert_eq!(pairing(&ana)["replay_marks"], read["replay_marks"]);
    assert_eq!(pairing(&ana)["unread"].as_array().unwrap().len(), 1);
    look(&mut ana).await;
    assert!(pairing(&ana)["unread"].is_null());
    assert_eq!(ana.agent.dropped(), [agent_inbox::DropReason::Replayed]);
    assert_eq!(answer(&ana, &t.id, &t.question).await, there);
}

/// The key is not there when the leaving is taken in: the answer is given up with the
/// connection, in one write, and nothing brings it back. The owner is told once.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_without_its_key_ends_with_the_leaving() {
    let (t, _) = answered_then_stopped("stop-no-key", 0, true).await;
    let mut ana = restart(t.ana).await;
    let keys = Keys::held_from(&ana);
    let _ = ana.agent.sync_once(0).await;
    assert!(keys.count() > 0, "positive control: the key was held back");
    let halted = pairing(&ana);
    assert_ne!(halted["state"], "active");
    assert!(halted["unread"].is_null());
    assert_eq!(ana.agent.given_up(), 1);
    keys.let_go();
    for again in [false, true] {
        if again {
            ana = restart(ana).await;
        }
        let _ = ana.agent.sync_once(0).await;
        assert_eq!(answer(&ana, &t.id, &t.question).await, None);
        assert_eq!(ana.agent.given_up(), 0);
    }
}

/// The program stops after each of its writes: the hold, the answer, its mark, the halt.
#[tokio::test(flavor = "multi_thread")]
async fn a_leaving_is_gone_on_with_wherever_the_program_stopped() {
    let (t, _) = answered_then_stopped("stop-cuts", 0, true).await;
    let position = |ana: &Party| {
        let kept = std::fs::read(ana.dir.join("state.json")).unwrap();
        serde_json::from_slice::<Value>(&kept).unwrap()["since"].clone()
    };
    let mut ana = restart(t.ana).await;
    let before = (position(&ana), pairing(&ana)["replay_marks"].clone());
    // After the hold alone.
    ana.tap.rewrite(|path, answer| {
        if path.contains("/sync") {
            answer["device_lists"] = "synthetic".into();
        }
    });
    assert!(ana.agent.sync_once(0).await.is_err());
    assert_eq!(answer(&ana, &t.id, &t.question).await, None);
    let held = pairing(&ana);
    assert_eq!(
        (held["state"].as_str(), position(&ana)),
        (Some("active"), before.0.clone())
    );
    assert!(held["departed"].is_string());
    ana.tap.clear_rewrite();
    // After the halt, before the relay is asked who is there.
    let mut ana = restart(ana).await;
    ana.tap.interrupt(Some("/state"));
    let _ = ana.agent.sync_once(0).await;
    let halted = pairing(&ana);
    assert_eq!(halted["state"], "suspended");
    assert_ne!(halted["replay_marks"], before.1);
    assert_ne!(position(&ana), before.0);
    let there = Some(line("Only by hand."));
    assert_eq!(answer(&ana, &t.id, &t.question).await, there);
    // After the answer and its mark; and after the answer alone.
    for marks in [halted["replay_marks"].clone(), before.1.clone()] {
        let (held, since) = (held.clone(), before.0.clone());
        ana = rewritten(ana, move |kept| {
            kept["since"] = since.clone();
            for pairing in kept["pairings"].as_object_mut().unwrap().values_mut() {
                *pairing = held.clone();
                pairing["replay_marks"] = marks.clone();
            }
        })
        .await;
        let _ = ana.agent.sync_once(0).await;
        assert_eq!(pairing(&ana)["state"], "suspended");
        assert_eq!(pairing(&ana)["replay_marks"], halted["replay_marks"]);
        assert_eq!(answer(&ana, &t.id, &t.question).await, there);
    }
    ana.tap.interrupt(None);
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// Once the leaving is written down, a relay that leaves it out, says it with another ID or lets
/// him join again changes nothing: nothing goes out and nothing is taken in or passed over.
#[tokio::test(flavor = "multi_thread")]
async fn a_leaving_that_is_not_told_again_holds_the_room() {
    let (t, room) = answered_then_stopped("stop-untold", 0, true).await;
    let mut ana = restart(t.ana).await;
    ana.tap.rewrite(|path, answer| {
        if path.contains("/sync") {
            answer["device_lists"] = "synthetic".into();
        }
    });
    assert!(ana.agent.sync_once(0).await.is_err());
    let held = pairing(&ana);
    assert!(held["departed"].is_string());
    let ending = attempt::Leaving::Ending;
    assert_eq!(leaving(&mut ana, &t.id).await, Some(ending));
    let changes: [Change; 4] = [
        // That very event, and it says something else now.
        |events| {
            for event in events.iter_mut().filter(|e| is_leave(e)) {
                event["content"]["membership"] = "join".into();
            }
        },
        |events| events.retain(|e| !is_leave(e)),
        |events| {
            for event in events.iter_mut().filter(|e| is_leave(e)) {
                event["event_id"] = "$synthetic".into();
            }
        },
        |events| {
            for event in events.iter_mut().filter(|e| is_leave(e)) {
                event["content"]["membership"] = "join".into();
                event["event_id"] = "$synthetic".into();
            }
        },
    ];
    let held_by = held_over(ana, (&t.id, &t.question), &room, &held, changes);
    arrived_and_over(held_by.await, &t.id, &t.question).await;
}

type Change = fn(&mut Vec<Value>);

/// Each of these in the relay's answers holds the connection as it is: nothing is taken in, asked
/// or sent, also after a restart. Then the relay tells it as it was.
async fn held_over(
    ana: Party,
    (id, question): (&str, &Question),
    room: &str,
    held: &Value,
    changes: impl IntoIterator<Item = Change>,
) -> Party {
    let mut ana = ana;
    for change in changes {
        told_of(&ana, room, change);
        ana = restart(ana).await;
        assert!(refused(&mut ana, id).await);
        assert!(ana.agent.sync_once(0).await.is_err());
        let missing = attempt::Leaving::Missing;
        assert_eq!(leaving(&mut ana, id).await, Some(missing));
        let _ = ana.agent.send_for_shares().await;
        assert_eq!((pairing(&ana), sends(&ana)), (held.clone(), 0));
        assert_eq!(answer(&ana, id, question).await, None);
    }
    ana.tap.clear_rewrite();
    assert_eq!(sends(&ana), 0);
    ana
}

/// What `links` says of this connection's owner.
async fn leaving(ana: &mut Party, id: &str) -> Option<attempt::Leaving> {
    let Done::List { mine, .. } = act(ana, Act::List).await else {
        panic!("no list");
    };
    let line = mine.into_iter().find(|l| l.id == id);
    line.unwrap().leaving
}

/// Whether a new question through this connection is refused because its owner left.
async fn refused(ana: &mut Party, id: &str) -> bool {
    use agent_inbox::share::asking::NotAsked;
    let now = OffsetDateTime::now_utc();
    let send = asked::Act::Send {
        id: id.into(),
        question: Question::ask("Synthetic more?", now).unwrap(),
    };
    let done = act(ana, Act::Mine(attempt::Act::Ask(send))).await;
    let Done::Mine(done) = done else {
        panic!("{done:?}");
    };
    let attempt::Done::Ask(done) = *done else {
        panic!("{done:?}");
    };
    matches!(
        done,
        asked::Done::Not {
            why: NotAsked::Left,
            ..
        }
    )
}

/// Two projects of one person, and he stopped one: that is written down on her side. The room of
/// that one, and of the other its share, connection and question, which was answered.
async fn one_of_two_left(test: &str) -> (Two, String, String, Question) {
    let (mut t, room) = answered_then_stopped(test, 0, false).await;
    let link = super::share(&t.sam, "design-notes", "ana-m").await;
    let other = use_link(&mut t.ana, &link).await.unwrap();
    look(&mut t.sam).await;
    digits(&mut t.sam, "design-notes", &t.ana, &other).await;
    for _ in 0..2 {
        look(&mut t.ana).await;
        look(&mut t.sam).await;
    }
    let shares = t.sam.agent.shares().await.unwrap();
    let share = shares.all().iter().find(|s| s.project() == "design-notes");
    let share = share.unwrap();
    let question = share.waiting().questions().next().unwrap();
    let path = format!(
        "/_matrix/client/v3/rooms/{}/leave",
        room.replace(':', "%3A")
    );
    let body = Some(serde_json::json!({}));
    t.sam.tap.raw(Method::Post, &path, body).await.unwrap();
    // Written down by her asking; then the relay leaves it out.
    ask(&t.ana, &t.id, "Synthetic second?").await;
    t.ana.agent.send_for_shares().await.unwrap();
    say(&t.sam, share.id(), &question, line("Over there.")).await;
    t.sam.agent.send_for_shares().await.unwrap();
    (t, room, other, question)
}

/// The relay contradicts itself about the room he left, or a page of it can't be had, and the same
/// answer names a third member in the other room: that one is over at once, and written.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_is_held_hides_nothing_of_another() {
    for page in [false, true] {
        let (t, room, ..) = one_of_two_left(&format!("stop-hides-{page}")).await;
        let mut ana = t.ana;
        let pairings = |ana: &Party| {
            let state = std::fs::read(ana.dir.join("state.json")).unwrap();
            let state: Value = serde_json::from_slice(&state).unwrap();
            let all: Vec<Value> = state["pairings"]
                .as_object()
                .unwrap()
                .values()
                .cloned()
                .collect();
            let (left, other): (Vec<_>, Vec<_>) =
                all.into_iter().partition(|p| p["room_id"] == *room);
            (left[0].clone(), other[0].clone())
        };
        let (left, other) = pairings(&ana);
        assert!(left["departed"].is_string());
        let member = |who: &str, membership: &str| {
            serde_json::json!([{ "type": "m.room.member", "event_id": "$synthetic", "sender": who,
                "state_key": who, "content": { "membership": membership } }])
        };
        let mut news = if page {
            ana.tap.refuse(Some(("/messages", 403, "M_FORBIDDEN")));
            let gone = room.clone();
            ana.tap.rewrite(move |path, answer| {
                if path.contains("/sync") {
                    answer["rooms"]["join"][&gone] = serde_json::json!({ "timeline": {
                        "limited": true, "events": [{ "event_id": "$synthetic" }] } });
                }
            });
            ana.agent.sync_wait(0).await.unwrap()
        } else {
            let peer = left["pin"]["userId"].as_str().unwrap();
            serde_json::json!({ "next_batch": "synthetic", "rooms": { "join": { &room: {
                "state": { "events": member(peer, "leave") } } } } })
        };
        let of_other = other["room_id"].as_str().unwrap();
        news["rooms"]["join"][of_other] = serde_json::json!({ "state": { "events": member("@other:relay.example.org", "join") } });
        let applied = ana.agent.sync_apply(news).await;
        assert!(
            matches!(applied, Err(agent_inbox::agent::AgentError::HistoryOpen)),
            "{page}"
        );
        let after = pairings(&ana);
        assert_eq!(after.0, left, "{page}: held as before");
        assert_eq!(other["state"], "active");
        assert!(
            after.1.to_string().contains("third member"),
            "{page}: {}",
            after.1
        );
    }
}

/// Two projects of one person, and he stops one. While the relay contradicts itself about that
/// one, nothing of the other is taken in either. It arrives once the relay tells the leaving
/// again, or once she ends that one connection, also without the relay and over a restart. The
/// other connection stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_leaving_ends_no_other_connection_and_what_waited_there_arrives() {
    for stops in [false, true] {
        let test = format!("stop-two-{stops}");
        let (t, room, other, question) = one_of_two_left(&test).await;
        told_of(&t.ana, &room, |events| events.retain(|e| !is_leave(e)));
        let mut ana = restart(t.ana).await;
        assert!(ana.agent.sync_once(0).await.is_err());
        assert_eq!(answer(&ana, &other, &question).await, None);
        if stops {
            ana.tap.interrupt(Some("/"));
            assert!(ana.agent.leave_link(&t.id).await.unwrap());
            // Opened again while the relay still leaves it out.
            ana.tap.interrupt(None);
            ana = restart(ana).await;
        } else {
            ana.tap.clear_rewrite();
        }
        look(&mut ana).await;
        look(&mut ana).await;
        let mut ana = restart(ana).await;
        look(&mut ana).await;
        assert_eq!(
            answer(&ana, &other, &question).await,
            Some(line("Over there."))
        );
        assert!(matches!(state(&ana, &other).await, State::Connected { .. }));
        let State::Over { why, .. } = state(&ana, &t.id).await else {
            panic!("it goes on");
        };
        assert_eq!(why, if stops { Over::Stopped } else { Over::Left });
    }
}

/// While it is held, a question's own end comes as always, without the relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_ends_while_a_leaving_is_held() {
    let (t, room) = answered_then_stopped("stop-expires", 0, true).await;
    let mut ana = t.ana;
    let asked_at = OffsetDateTime::now_utc() - Duration::days(7) + Duration::seconds(6);
    let soon = Question::ask("Synthetic soon over?", asked_at).unwrap();
    let mut attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.asking_of(&t.id).unwrap();
    asking.ask(&soon, OffsetDateTime::now_utc()).unwrap();
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    ana.agent.send_for_shares().await.unwrap();
    assert!(pairing(&ana)["departed"].is_string());
    told_of(&ana, &room, |events| events.retain(|e| !is_leave(e)));
    assert!(ana.agent.sync_once(0).await.is_err());
    let left = soon.until() - OffsetDateTime::now_utc();
    tokio::time::sleep(std::time::Duration::try_from(left).unwrap_or_default()).await;
    // The relay still leaves it out, and nothing of its answers is taken in.
    let mut ana = restart(ana).await;
    assert!(ana.agent.sync_once(0).await.is_err());
    let attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.get(&t.id).unwrap().asking();
    let still = |(stands, q): (Stands, Question)| stands == Stands::Ready && q.id() == soon.id();
    assert!(!asking.questions().any(still));
    assert_eq!(sends(&ana), 0);
}

/// A page that never comes: held for good, and nothing is passed over, until she ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_never_comes_holds_a_leaving_until_she_ends_it() {
    let (t, _) = answered_then_stopped("stop-nopage", 70, true).await;
    let ana = t.ana;
    ask(&ana, &t.id, "Synthetic second?").await;
    let mut ana = ana;
    ana.agent.send_for_shares().await.unwrap();
    let held = pairing(&ana);
    assert!(held["departed"].is_string());
    ana.tap.refuse(Some(("/messages", 403, "M_FORBIDDEN")));
    for _ in 0..3 {
        ana = restart(ana).await;
        for _ in 0..2 {
            assert!(ana.agent.sync_once(0).await.is_err());
            assert_eq!(pairing(&ana), held);
        }
        assert_eq!(
            ana.agent.waits_for_history().as_deref(),
            Some("pairing-0001")
        );
    }
    assert!(ana.agent.leave_link(&t.id).await.unwrap());
    look(&mut ana).await;
    assert_eq!(sends(&ana), 0);
}

/// Only what stands before it counts, and only his own leaving is waited for: a message after
/// it, a third member before it and a removal by somebody else end it as before.
#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_said_before_ones_own_leaving_is_taken_in() {
    type Change = fn(&mut Vec<Value>);
    let after: Change = |events| {
        let at = events.iter().position(is_leave).unwrap();
        let leave = events.remove(at);
        events.insert(0, leave);
    };
    let third: Change = |events| {
        let mut other = events.iter().find(|e| is_leave(e)).unwrap().clone();
        other["state_key"] = "@other:relay.example.org".into();
        other["content"]["membership"] = "join".into();
        events.insert(0, other);
    };
    let removed: Change = |events| {
        for event in events.iter_mut().filter(|e| is_leave(e)) {
            event["sender"] = "@other:relay.example.org".into();
        }
    };
    let cases = [("after", after), ("third", third), ("removed", removed)];
    for (name, change) in cases {
        let (t, room) = answered_then_stopped(&format!("stop-{name}"), 0, true).await;
        let mut ana = restart(t.ana).await;
        told_of(&ana, &room, change);
        let _ = ana.agent.sync_once(0).await;
        ana.tap.clear_rewrite();
        look(&mut ana).await;
        assert_eq!(answer(&ana, &t.id, &t.question).await, None, "{name}");
        assert!(
            matches!(state(&ana, &t.id).await, State::Over { .. }),
            "{name}"
        );
        assert_ne!(pairing(&ana)["state"], "active", "{name}");
    }
}

/// She asks just as he left: nothing leaves, no key either, and the answer on its way arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_beside_a_leaving_stays_and_the_answer_arrives() {
    let (t, _) = answered_then_stopped("stop-asks", 0, true).await;
    let ana = t.ana;
    let given = |of: &Party| {
        count(of, Method::Post, "/keys/claim") + count(of, Method::Put, "/sendToDevice/")
    };
    let before = given(&ana);
    ask(&ana, &t.id, "Synthetic second?").await;
    let mut ana = ana;
    ana.agent.send_for_shares().await.unwrap();
    assert!(pairing(&ana)["departed"].is_string());
    assert_eq!((given(&ana), sends(&ana)), (before, 0));
    // Only with that event in its place is her question over.
    assert_eq!(stands(&ana, &t.id).await[1], Stands::Ready);
    ana.tap.interrupt(Some("/state"));
    let _ = ana.agent.sync_once(0).await;
    assert_eq!(pairing(&ana)["state"], "suspended");
    let _ = ana.agent.send_for_shares().await;
    assert_eq!(stands(&ana, &t.id).await[1], Stands::Withdrawn);
    ana.tap.interrupt(None);
    let ana = arrived_and_over(ana, &t.id, &t.question).await;
    assert_eq!((given(&ana), sends(&ana)), (before, 0));
}

/// Her inbox had not read the room's past yet when he left.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_in_a_room_that_was_never_read_arrives() {
    let (t, _) = answered_then_stopped("stop-unread", 0, true).await;
    let ana = rewritten(t.ana, |kept| {
        for pairing in kept["pairings"].as_object_mut().unwrap().values_mut() {
            pairing.as_object_mut().unwrap().remove("covered").unwrap();
        }
    })
    .await;
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// The relay gives the answer twice before the leaving, and again later: it is taken once.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_repeated_before_a_leaving_is_taken_once() {
    let (t, room) = answered_then_stopped("stop-twice-told", 0, true).await;
    let mut ana = restart(t.ana).await;
    told_of(&ana, &room, |events| {
        let of = |e: &&Value| e["type"] == "m.room.encrypted";
        if let Some(answer) = events.iter().find(of).cloned() {
            events.insert(0, answer);
        }
    });
    look(&mut ana).await;
    ana.tap.clear_rewrite();
    let told = last(&mut ana).await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].question, t.question.id());
    arrived_and_over(ana, &t.id, &t.question).await;
}

/// That a question was not taken is said before the leaving, and arrives like an answer. What
/// may have been sent stays so and is not sent again, whatever is done after the leaving.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_before_a_leaving_arrives_and_nothing_uncertain_is_sent_again() {
    let mut t = two("stop-uncertain").await;
    let now = OffsetDateTime::now_utc();
    let mut shares = t.sam.agent.shares().await.unwrap();
    let waiting = shares.waiting_of(&t.share).unwrap();
    for _ in 1..A_DAY {
        let other = Question::ask("Synthetic other?", now).unwrap();
        assert_eq!(waiting.take(Some(&other), None, now), Took::Waiting);
    }
    keep(&t.sam, &shares).await;
    let over = ask(&t.ana, &t.id, "Synthetic twenty-first?").await;
    t.ana.agent.send_for_shares().await.unwrap();
    look(&mut t.sam).await;
    t.sam.agent.send_for_shares().await.unwrap();
    assert_eq!(sends(&t.sam), 1);
    let unsure = ask(&t.ana, &t.id, "Synthetic unsure?").await;
    t.ana.tap.interrupt(Some(SENT));
    t.ana.agent.send_for_shares().await.unwrap();
    t.ana.tap.interrupt(None);
    let was = [Stands::Sent, Stands::Sent, Stands::Unknown];
    assert_eq!(stands(&t.ana, &t.id).await, was);
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    act(&mut t.sam, stop).await;
    assert_eq!(count(&t.sam, Method::Post, "/leave"), 1);

    let mut ana = t.ana;
    // The one that was not taken; the uncertain one did not get through.
    assert_eq!(sends(&ana), 1);
    for _ in 0..3 {
        ana = restart(ana).await;
        look(&mut ana).await;
        ana.agent.send_for_shares().await.unwrap();
        assert_eq!(sends(&ana), 1);
    }
    // The texts are gone with the connection. How each ended is still to be told.
    assert!(stands(&ana, &t.id).await.is_empty());
    let attempts = ana.agent.attempts().await.unwrap();
    let untold = attempts.get(&t.id).unwrap().asking().untold();
    let untold: Vec<(String, How)> = untold.map(|(id, how, _)| (id.to_owned(), how)).collect();
    let is = [
        (t.question.id().to_owned(), How::Sent),
        (over.id().to_owned(), How::NotTaken),
        (unsure.id().to_owned(), How::Unknown),
    ];
    assert_eq!(untold, is);
}

/// The answer is told before the end of the connection, and that a question ended with it only
/// if one was still open.
async fn told_before_the_end(open: bool) {
    let (t, _) = answered_then_stopped(&format!("stop-order-{open}"), 0, true).await;
    let mut ana = restart(t.ana).await;
    if open {
        // Approved before anything is taken in: it never leaves.
        ask(&ana, &t.id, "Synthetic open?").await;
    }
    look(&mut ana).await;
    Channel::end_due(&mut ana.agent, OffsetDateTime::now_utc()).await;
    let news = Channel::link_news(&mut ana.agent);
    let answer = news
        .iter()
        .position(|n| matches!(n, LinkNews::Tells(t) if t.what == Stands::Answered));
    let ends = |n: &LinkNews| matches!(n, LinkNews::NotConnected(row) if row.asks == open);
    let end = news.iter().position(ends);
    assert!(answer.unwrap() < end.unwrap(), "{open}: {news:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_is_told_before_the_leaving_that_came_after_it() {
    told_before_the_end(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_answer_is_told_before_the_end_of_another_question() {
    told_before_the_end(true).await;
}

/// Its ID stands there twice: with something else before it or after it, or as a repeat. Where the
/// leaving is, is then not known, so nothing is taken in and the position stands.
#[tokio::test(flavor = "multi_thread")]
async fn a_leaving_whose_place_is_not_certain_holds_the_room() {
    let (t, room) = answered_then_stopped("stop-place", 0, true).await;
    let mut ana = restart(t.ana).await;
    ana.tap.rewrite(|path, answer| {
        if path.contains("/sync") {
            answer["device_lists"] = "synthetic".into();
        }
    });
    assert!(ana.agent.sync_once(0).await.is_err());
    let held = pairing(&ana);
    assert!(held["departed"].is_string());
    fn other(events: &[Value]) -> Option<Value> {
        let mut other = events.iter().find(|e| is_leave(e))?.clone();
        other["type"] = "org.example.synthetic".into();
        Some(other)
    }
    let changes: [Change; 3] = [
        |events| {
            if let Some(other) = other(events) {
                events.insert(0, other);
            }
        },
        |events| events.extend(other(events)),
        |events| {
            if let Some(leave) = events.iter().find(|e| is_leave(e)).cloned() {
                events.insert(0, leave);
            }
        },
    ];
    let ana = held_over(ana, (&t.id, &t.question), &room, &held, changes).await;
    arrived_and_over(ana, &t.id, &t.question).await;
}
