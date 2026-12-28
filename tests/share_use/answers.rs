//! What leaves for a share and what comes back, between two real inboxes and a real relay
//! (Decision 017, "Waiting questions are kept"). Synthetic texts only.

use agent_inbox::share::{
    answer::{copied, Answer, NotTaken, Quote, Says, MOST_BYTES},
    asking::{How, Stands},
    decided::{Became, Bound, Handing},
    record::{End, Refused, Shares},
    waiting::{Took, A_DAY},
};
use serde_json::Value;

use super::*;

const SENT: &str = "/send/m.room.encrypted/";

/// Two connected inboxes and Ana's first question at Sam's. The first `usize` calls that send
/// into a room are over by then: `sends` counts from there.
struct Two {
    sam: Party,
    ana: Party,
    /// Ana's request, and Sam's share.
    id: String,
    share: String,
    question: Question,
}

async fn two(test: &str) -> Two {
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

fn sends(of: &Party) -> usize {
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

fn line(text: &str) -> Says {
    Says::Line { text: text.into() }
}

async fn became(sam: &Party, share: &str, answer: &str) -> Became {
    let shares = sam.agent.shares().await.unwrap();
    let mut all = shares.questions();
    let (.., waiting) = all.find(|(id, ..)| *id == share).unwrap();
    let mut decided = waiting.decided();
    let (decided, _) = decided.find(|(d, _)| d.id() == answer).unwrap();
    decided.became()
}

async fn ask(ana: &Party, id: &str, text: &str) -> Question {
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
    let turn = t.sam.agent.send_for_shares();
    let turn = tokio::time::timeout(std::time::Duration::from_secs(5), turn).await;
    assert!(turn.is_err());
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
    assert_eq!(stands(&t.ana, &t.id).await[1], Stands::Withdrawn);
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
    t.ana.agent.set_attempts_bytes(&attempts.bytes()).await;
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
}
