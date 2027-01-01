//! Synthetic questions only.

use super::super::answer::Says;
use super::*;

/// 26 December 2026, 12:00 UTC.
const NOON: OffsetDateTime =
    OffsetDateTime::UNIX_EPOCH.saturating_add(Duration::seconds(1_798_286_400));

fn ask(at: OffsetDateTime) -> Question {
    Question::ask("Can a refund be partial?", at).unwrap()
}

fn handing() -> Handing {
    Handing {
        room: "!synthetic:relay.example.org".into(),
        transaction: "synthetic-transaction".into(),
        event: "1".repeat(64),
    }
}

fn says(to: &Question) -> Answer {
    let text = "Partly, by hand.".into();
    Answer::new(to.id(), Says::Line { text }).unwrap()
}

fn text(kept: &Asking) -> String {
    serde_json::to_string(kept).unwrap()
}

fn again(kept: &Asking) -> Asking {
    serde_json::from_str(&text(kept)).unwrap()
}

fn stands(kept: &Asking) -> Vec<Stands> {
    kept.questions().map(|(s, _)| s).collect()
}

fn at(index: u32) -> Option<Place<'static>> {
    let session = "synthetic-session";
    Some(Place { session, index })
}

/// One question the relay has.
fn sent() -> (Asking, Question) {
    let mut kept = Asking::default();
    let question = ask(NOON);
    kept.ask(&question, NOON).unwrap();
    assert!(kept.hand(question.id(), handing(), NOON) && kept.confirm(question.id()));
    (again(&kept), question)
}

#[test]
fn a_question_is_handed_over_once_and_answered_once() {
    let mut kept = Asking::default();
    let question = ask(NOON);
    kept.ask(&question, NOON).unwrap();
    let id = question.id();
    assert_eq!(stands(&kept), [Stands::Ready]);
    // Nothing can answer what has not left.
    assert_eq!(kept.answered(Some(&says(&question)), at(1)), Came::Nothing);
    assert!(!kept.confirm(id) && !kept.hand(id, handing(), question.until()));
    assert!(kept.hand(id, handing(), NOON) && !kept.hand(id, handing(), NOON));
    assert!(!kept.withdraw(id), "it may have left");
    // An opening in between: looked for, never sent again.
    let mut kept = again(&kept);
    assert!(kept.reopened() && !kept.reopened());
    assert_eq!(stands(&kept), [Stands::Unknown]);
    assert_eq!(kept.looked_for().collect::<Vec<_>>(), [(id, &handing())]);
    assert!(!kept.hand(id, handing(), NOON));
    // The answer shows that it had left. A second one changes nothing.
    let answer = says(&question);
    assert_eq!(kept.answered(Some(&answer), at(3)), Came::Answered);
    let mut kept = again(&kept);
    assert_eq!(kept.answered(Some(&says(&question)), at(4)), Came::Nothing);
    let not = NotTaken::new(id).unwrap();
    assert_eq!(kept.not_taken(Some(&not), at(5)), Came::Nothing);
    assert!(kept.answer(id).unwrap() == answer);
    assert_eq!(kept.marks()["synthetic-session"], 5);
    // It stays until it was shown, past the end too, and leaves no text then.
    assert!(!kept.tidy(question.until()));
    assert!(!kept.shown(id, Stands::Late) && kept.shown(id, Stands::Answered));
    let left = text(&kept);
    assert!(!left.contains("refund") && !left.contains("Partly"));
    assert_eq!(kept.answered(Some(&answer), None), Came::Nothing);
    assert_eq!(stands(&kept), []);
}

#[test]
fn an_opening_leaves_none_as_being_handed_over() {
    let mut kept = Asking::default();
    for _ in 0..3 {
        let question = ask(NOON);
        kept.ask(&question, NOON).unwrap();
        assert!(kept.hand(question.id(), handing(), NOON));
    }
    assert!(kept.reopened() && !kept.reopened());
    assert_eq!(stands(&kept), [Stands::Unknown; 3]);
}

#[test]
fn what_is_for_no_open_question_here_is_not_kept() {
    let (mut kept, question) = sent();
    let other = says(&ask(NOON));
    let not = NotTaken::new(other.question()).unwrap();
    assert_eq!(kept.answered(Some(&other), at(1)), Came::Nothing);
    assert_eq!(kept.answered(None, at(2)), Came::Nothing);
    assert_eq!(kept.not_taken(Some(&not), at(3)), Came::Nothing);
    assert_eq!(kept.not_taken(None, at(4)), Came::Nothing);
    assert!(!text(&kept).contains("Partly"));
    assert_eq!(stands(&kept), [Stands::Sent]);
    assert_eq!(kept.marks()["synthetic-session"], 4, "read all the same");
    let not = NotTaken::new(question.id()).unwrap();
    assert_eq!(kept.not_taken(Some(&not), at(5)), Came::NotTaken);
    assert_eq!(kept.answered(Some(&says(&question)), at(6)), Came::Nothing);
    assert!(kept.shown(question.id(), Stands::NotTaken) && !text(&kept).contains("refund"));
}

/// The six ways a question can stand when its text goes, by its end or by the connection's: each
/// is still told apart, over a restart too, and none has a text.
#[test]
fn an_end_takes_the_text_and_not_what_is_known() {
    let ask_one = |kept: &mut Asking| {
        let question = ask(NOON);
        kept.ask(&question, NOON).unwrap();
        question.id().to_owned()
    };
    let mut kept = Asking::default();
    let ids: Vec<_> = (0..6).map(|_| ask_one(&mut kept)).collect();
    let [_, withdrawn, handed, unknown, sent, not_taken] = &ids[..] else {
        panic!()
    };
    assert!(kept.withdraw(withdrawn));
    for id in [handed, unknown, sent, not_taken] {
        assert!(kept.hand(id, handing(), NOON));
    }
    assert!(kept.unsure(unknown) && kept.confirm(sent));
    let not = NotTaken::new(not_taken).unwrap();
    assert_eq!(kept.not_taken(Some(&not), None), Came::NotTaken);
    let end = kept.questions().next().unwrap().1.until();
    let hows = [
        How::NotSent,
        How::Withdrawn,
        How::Unknown,
        How::Unknown,
        How::Sent,
        How::NotTaken,
    ];
    let by_time = {
        let mut kept = kept.clone();
        assert!(!kept.tidy(end - Duration::nanoseconds(1)));
        assert_eq!(kept.next_end(), Some(end));
        assert!(kept.tidy(end) && !kept.tidy(end));
        kept
    };
    kept.end();
    for mut kept in [by_time, again(&kept)] {
        assert!(!kept.reopened());
        let untold: Vec<_> = again(&kept).untold().map(|(_, how, _)| how).collect();
        assert_eq!(untold, hows);
        assert!(!text(&kept).contains("refund") && kept.next_end().is_none());
        assert_eq!(kept.looked_for().count(), 2);
        // Told, and still known. What is found later is known then.
        for (id, how) in ids.iter().zip(hows) {
            assert!(!kept.shown(id, Stands::Withdrawn) && kept.shown(id, Stands::Over(how)));
            assert!(!kept.hand(id, handing(), NOON));
        }
        assert!(kept.confirm(handed) && !kept.confirm(handed));
        let mut kept = again(&kept);
        assert_eq!((kept.untold().count(), kept.looked_for().count()), (0, 1));
        assert!(!kept.tidy(end) && kept.tidy(end + KNOWN_AFTER) && kept.is_empty());
    }
}

/// Only what was handed over can be answered after its end, once, and nothing is open by that.
#[test]
fn an_answer_after_the_end_is_shown_once_as_late() {
    let (mut kept, question) = sent();
    let (never, unknown, not) = (ask(NOON), ask(NOON), ask(NOON));
    for q in [&never, &unknown, &not] {
        kept.ask(q, NOON).unwrap();
    }
    for q in [&unknown, &not] {
        assert!(kept.hand(q.id(), handing(), NOON));
    }
    let end = question.until();
    assert!(kept.tidy(end));
    assert_eq!(kept.answered(Some(&says(&never)), at(1)), Came::Nothing);
    let refusal = NotTaken::new(not.id()).unwrap();
    assert_eq!(kept.not_taken(Some(&refusal), at(2)), Came::NotTaken);
    assert_eq!(kept.answered(Some(&says(&not)), at(3)), Came::Nothing);
    // Told already that none came: it is shown all the same.
    assert!(kept.shown(question.id(), Stands::Over(How::Sent)));
    for (q, index) in [(&question, 4), (&unknown, 5)] {
        assert_eq!(kept.answered(Some(&says(q)), at(index)), Came::Answered);
        assert_eq!(kept.answered(Some(&says(q)), at(index)), Came::Nothing);
    }
    let mut kept = again(&kept);
    assert_eq!((kept.late().count(), stands(&kept).len()), (2, 0));
    assert_eq!(kept.looked_for().count(), 0);
    assert!(!kept.hand(question.id(), handing(), NOON) && kept.may_ask(end).is_ok());
    assert!(!kept.shown(question.id(), Stands::Answered));
    assert!(kept.shown(question.id(), Stands::Late) && !kept.shown(question.id(), Stands::Late));
    assert_eq!(kept.answered(Some(&says(&question)), at(6)), Came::Nothing);
    // One that is never shown goes with the last that is known of it.
    assert_eq!(kept.next_end(), Some(end + KNOWN_AFTER));
    assert!(kept.tidy(end + KNOWN_AFTER) && !text(&kept).contains("Partly"));
}

#[test]
fn an_answer_that_is_here_outlives_the_end_until_it_is_shown() {
    let (mut kept, question) = sent();
    assert_eq!(kept.answered(Some(&says(&question)), None), Came::Answered);
    let end = question.until();
    assert!(!kept.tidy(end + KNOWN_AFTER - Duration::nanoseconds(1)));
    let mut stopped = kept.clone();
    stopped.end();
    let mut stopped = again(&stopped);
    assert_eq!(stands(&stopped), [Stands::Answered]);
    assert!(stopped.shown(question.id(), Stands::Answered));
    assert!(!text(&stopped).contains("Partly") && !text(&stopped).contains("refund"));
    assert!(kept.tidy(end + KNOWN_AFTER) && kept.is_empty());
}

/// The day is the question's own, as the other inbox counts it: shown before midnight and
/// approved after it, it is one of yesterday's.
#[test]
fn a_question_counts_for_its_own_day_and_is_asked_once() {
    let midnight = NOON + Duration::hours(12);
    let before = midnight - Duration::seconds(1);
    let mut kept = Asking::default();
    for _ in 0..A_DAY {
        kept.ask(&ask(before), midnight).unwrap();
    }
    assert_eq!(kept.may_ask(midnight), Ok(()));
    assert_eq!(kept.ask(&ask(before), midnight), Err(NotAsked::Day));
    let today = ask(midnight);
    kept.ask(&today, midnight).unwrap();
    let was = kept.clone();
    assert_eq!(kept.ask(&today, midnight), Err(NotAsked::Known));
    let old = ask(midnight);
    assert_eq!(kept.ask(&old, old.until()), Err(NotAsked::Ended));
    assert!(kept == was);
    let just = Duration::nanoseconds(1);
    assert!(kept.clone().ask(&old, old.until() - just).is_ok());
}

#[test]
fn the_first_question_is_that_very_one() {
    let mut kept = Asking::default();
    let (first, next) = (ask(NOON), ask(NOON + Duration::hours(1)));
    kept.first(&first);
    kept.first(&next);
    assert_eq!(stands(&kept), [Stands::Sent]);
    kept.ask(&next, next.asked_at()).unwrap();
    assert_eq!(kept.first_until(), Some(first.until()));
    assert_eq!(kept.answered(Some(&says(&first)), None), Came::Answered);
    assert!(kept.shown(first.id(), Stands::Answered));
    assert_eq!(again(&kept).first_until(), None, "not the next one's");
}

#[test]
fn it_stops_at_twenty_a_day_and_forty_open() {
    let mut kept = Asking::default();
    let late = NOON + Duration::hours(12) - Duration::seconds(1);
    for _ in 0..A_DAY {
        kept.ask(&ask(late), late).unwrap();
    }
    let one = kept.clone();
    assert_eq!(kept.ask(&ask(late), late), Err(NotAsked::Day));
    // One that was not sent counts for its day all the same.
    let first = kept.questions().next().unwrap().1;
    assert!(kept.withdraw(first.id()));
    assert_eq!(kept.may_ask(late), Err(NotAsked::Day));
    // A new day in UTC, and forty open.
    let mut kept = one;
    let next = late + Duration::seconds(1);
    for _ in 0..A_DAY {
        kept.ask(&ask(next), next).unwrap();
    }
    let third = next + Duration::days(1);
    assert_eq!(kept.ask(&ask(third), third), Err(NotAsked::Open));
    let first = kept.questions().next().unwrap().1;
    let full = Err(NotAsked::Open);
    assert!(kept.hand(first.id(), handing(), next));
    assert_eq!(kept.may_ask(third), full, "one being handed over is open");
    // Nobody knows about it, over a restart too: it is open as long as an answer may come.
    let mut other = kept.clone();
    assert!(other.unsure(first.id()) && other.may_ask(third) == full);
    let mut kept = again(&kept);
    assert!(kept.reopened() && again(&kept).may_ask(third) == full);
    assert_eq!(stands(&kept)[0], Stands::Unknown);
    assert!(kept.confirm(first.id()));
    assert_eq!(kept.may_ask(third), full, "sent ones are open");
    assert_eq!(kept.answered(Some(&says(&first)), None), Came::Answered);
    assert_eq!(kept.may_ask(third), Ok(()));
}

/// Questions of one minute are told apart by their order, which outlives a restart and every end.
#[test]
fn questions_of_one_minute_have_their_places() {
    let minute = |a: OffsetDateTime, b: OffsetDateTime| {
        a.unix_timestamp().div_euclid(60) == b.unix_timestamp().div_euclid(60)
    };
    let mut kept = Asking::default();
    let alone = ask(NOON - Duration::seconds(1));
    // Two at the same moment, and one later in that minute.
    let three = [ask(NOON), ask(NOON), ask(NOON + Duration::seconds(59))];
    let next = ask(NOON + Duration::minutes(1));
    for q in [&alone].into_iter().chain(&three).chain([&next]) {
        kept.ask(q, q.asked_at()).unwrap();
    }
    let places = |kept: &Asking, now| {
        let of = |q: &Question| kept.place(q.id(), now, minute);
        (three.each_ref().map(of), of(&alone), of(&next))
    };
    let all = ([Some(1), Some(2), Some(3)], None, None);
    assert_eq!(places(&kept, NOON), all);
    // Whatever became of them: one not sent, one answered and shown, one ended and told.
    assert!(kept.withdraw(three[0].id()));
    assert!(kept.hand(three[1].id(), handing(), NOON));
    assert_eq!(kept.answered(Some(&says(&three[1])), at(1)), Came::Answered);
    assert!(kept.shown(three[1].id(), Stands::Answered));
    let end = three[2].until();
    assert!(kept.tidy(end));
    assert!(kept.shown(three[2].id(), Stands::Over(How::NotSent)));
    let mut kept = again(&kept);
    assert_eq!(places(&kept, end), all);

    // Never another number: before the first of them is forgotten, no number is said any more.
    let forgotten = three[0].until() + KNOWN_AFTER;
    let last = forgotten - Duration::days(1);
    assert_eq!(places(&kept, last - Duration::seconds(1)), all);
    assert_eq!(kept.place(three[0].id(), last, minute), None);
    assert!(kept.tidy(forgotten));
    assert_eq!(places(&kept, forgotten), ([None; 3], None, None));
    assert!(
        kept.asked_on(three[2].id()).is_some(),
        "the last is still known"
    );
    assert_eq!(Asking::default().place(alone.id(), NOON, minute), None);
}
