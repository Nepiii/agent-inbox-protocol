//! Synthetic questions only.

use super::super::decided::Sort;
use super::*;

/// 26 December 2026, 12:00 UTC.
const NOON: OffsetDateTime =
    OffsetDateTime::UNIX_EPOCH.saturating_add(Duration::seconds(1_798_286_400));

fn ask(at: OffsetDateTime) -> Question {
    Question::ask("Can a refund be partial?", at).unwrap()
}

fn at(index: u32) -> Option<Place<'static>> {
    let session = "synthetic-session";
    Some(Place { session, index })
}

/// As the store gives it back.
fn again(kept: &Waiting) -> Waiting {
    serde_json::from_slice(&serde_json::to_vec(kept).unwrap()).unwrap()
}

fn text(kept: &Waiting) -> String {
    serde_json::to_string(kept).unwrap()
}

#[test]
fn a_question_is_kept_once_and_counted_once() {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    assert_eq!(kept.take(Some(&question), at(3), NOON), Took::Waiting);
    let mut kept = again(&kept);
    let one = kept.clone();
    // The same one, also by another message: only its place moves.
    assert_eq!(kept.take(Some(&question), at(3), NOON), Took::Again);
    assert!(kept == one);
    assert_eq!(kept.take(Some(&question), at(7), NOON), Took::Again);
    assert_eq!(kept.marks()["synthetic-session"], 7);
    assert_eq!(kept.take(Some(&question), at(5), NOON), Took::Again);
    assert_eq!(kept.marks()["synthetic-session"], 7, "never lower");
    assert_eq!(kept.questions().count(), 1);
    assert_eq!(kept.questions().next().unwrap().text(), question.text());
    assert_eq!(kept.counts(), (0, 0, 0));
}

#[test]
fn an_ended_question_leaves_no_text_and_does_not_come_back() {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), at(1), NOON);
    let end = question.until();
    assert!(!kept.tidy(end - Duration::nanoseconds(1)));
    assert!(kept.tidy(end) && !kept.tidy(end));
    assert!(!text(&kept).contains("refund"));
    assert_eq!((kept.unresolved(), kept.counts()), (0, (1, 0, 0)));
    assert_eq!(kept.take(Some(&question), at(2), end), Took::Again);
    // One whose end had passed when it arrived: a count, once.
    let late = ask(NOON);
    assert_eq!(kept.take(Some(&late), at(3), end), Took::Ended);
    assert_eq!(kept.take(Some(&late), at(4), end), Took::Again);
    assert_eq!(kept.counts(), (2, 0, 0));
    assert!(!text(&kept).contains("refund"));
    // Known for 30 days more; what repairs the marks stays.
    let known = end + KNOWN_AFTER;
    assert!(!kept.tidy(known - Duration::nanoseconds(1)));
    assert!(kept.tidy(known) && kept.known.is_empty());
    assert_eq!(kept.marks()["synthetic-session"], 4);
}

#[test]
fn twenty_a_day_by_the_day_asked_and_forty_at_once() {
    let mut kept = Waiting::default();
    let mut taken = Vec::new();
    // Three days of twenty, arriving together.
    for back in [2, 1, 0] {
        for _ in 0..A_DAY {
            let question = ask(NOON - Duration::days(back));
            taken.push((kept.take(Some(&question), None, NOON), question));
        }
    }
    let waits = |t: &&(Took, Question)| t.0 == Took::Waiting;
    assert_eq!(taken.iter().filter(waits).count(), AT_ONCE);
    assert_eq!(kept.counts(), (0, 20, 0));
    // There is room again: what came beyond the limit stays out, a new one goes in.
    let first_ends = taken[0].1.until();
    kept.tidy(first_ends);
    assert_eq!(kept.unresolved(), 20);
    let (_, beyond) = taken.last().unwrap();
    assert_eq!(kept.take(Some(beyond), None, first_ends), Took::Again);
    let new = ask(first_ends);
    assert_eq!(kept.take(Some(&new), None, first_ends), Took::Waiting);

    // The day alone: the 21st is beyond it, the next day's first is not.
    let mut kept = Waiting::default();
    let late = NOON + Duration::hours(12) - Duration::seconds(1);
    for _ in 0..A_DAY {
        assert_eq!(kept.take(Some(&ask(late)), None, late), Took::Waiting);
    }
    assert_eq!(kept.take(Some(&ask(late)), None, late), Took::Over);
    let next = late + Duration::seconds(1);
    assert_eq!(kept.take(Some(&ask(next)), None, next), Took::Waiting);
}

#[test]
fn what_is_no_question_leaves_a_count_and_its_place() {
    let mut kept = Waiting::default();
    assert_eq!(kept.take(None, at(4), NOON), Took::Rejected);
    // From the future, beyond what clocks may differ.
    let ahead = ask(NOON + SKEW + Duration::seconds(1));
    assert_eq!(kept.take(Some(&ahead), at(5), NOON), Took::Rejected);
    assert!(kept.known.is_empty(), "no quota and no ID");
    assert_eq!(kept.counts(), (0, 0, 2));
    assert_eq!(kept.marks()["synthetic-session"], 5);
    let near = ask(NOON + SKEW);
    assert_eq!(kept.take(Some(&near), at(6), NOON), Took::Waiting);
}

#[test]
fn a_full_record_takes_nothing_new_and_forgets_nothing() {
    let mut kept = Waiting::default();
    let first = ask(NOON);
    kept.take(Some(&first), None, NOON);
    while kept.known.len() < MOST_KNOWN {
        kept.take(Some(&ask(NOON)), None, NOON);
    }
    kept.tidy(first.until());
    let new = ask(first.until());
    assert_eq!(kept.take(Some(&new), None, first.until()), Took::Over);
    assert_eq!(kept.known.len(), MOST_KNOWN);
    assert_eq!(kept.take(Some(&first), None, first.until()), Took::Again);
}

/// The first ID without a place closes the share for new ones for good, also when there is room
/// again: it could come back then as if it were new. What waits is not touched.
#[test]
fn a_question_that_can_not_be_kept_apart_closes_the_share() {
    let mut kept = Waiting::default();
    let old = NOON - Duration::days(6);
    while kept.known.len() < MOST_KNOWN - 1 {
        kept.take(Some(&ask(old)), None, old);
    }
    let waits = ask(NOON);
    assert_eq!(kept.take(Some(&waits), None, NOON), Took::Waiting);
    assert!(!kept.closing(), "each ID has its place");
    let unknown = ask(NOON);
    assert_eq!(kept.take(Some(&unknown), None, NOON), Took::Over);
    let mut kept = again(&kept);
    assert!(kept.closing() && kept.unresolved() == A_DAY + 1);
    kept.told();
    let mut kept = again(&kept);
    assert!(!kept.closing(), "said once");
    // The old ones are forgotten, and the unknown one is still in its time.
    let later = old + Duration::days(7) + KNOWN_AFTER;
    kept.tidy(later);
    assert!(kept.known.len() < 2);
    for question in [&unknown, &ask(later)] {
        assert_eq!(kept.take(Some(question), None, later), Took::Over);
    }
    assert!(!kept.closing());
}

/// Forty wait and all end at the very moment the next one comes: it finds room, with nothing
/// else done in between.
#[test]
fn what_ends_as_a_question_comes_takes_no_place() {
    let mut kept = Waiting::default();
    let asked = [NOON - Duration::days(1), NOON];
    for i in 0..AT_ONCE {
        let one = ask(asked[i % 2]);
        assert_eq!(kept.take(Some(&one), None, NOON), Took::Waiting);
    }
    let end = NOON + Duration::days(7);
    assert_eq!(kept.next_end(), Some(end - Duration::days(1)));
    let new = ask(end);
    assert_eq!(kept.take(Some(&new), None, end), Took::Waiting);
    let forty = u32::try_from(AT_ONCE).unwrap();
    assert_eq!((kept.unresolved(), kept.counts()), (1, (forty, 0, 0)));
    assert!(kept.next_end() == Some(new.until()));
}

#[test]
fn the_end_of_the_share_leaves_no_text() {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), at(1), NOON);
    kept.end();
    assert_eq!((kept.unresolved(), kept.counts()), (0, (1, 0, 0)));
    assert!(!text(&kept).contains("refund"));
    assert_eq!(kept.take(Some(&question), at(2), NOON), Took::Again);
}

fn bound() -> Bound {
    Bound {
        to: super::super::connect::Device {
            user: "@ana:relay.example.org".into(),
            device: "DEV1".into(),
            key: "synthetic-key".into(),
            master: "synthetic-master".into(),
        },
        room: "!synthetic:relay.example.org".into(),
        revision: "synthetic-revision".into(),
        copy: "0".repeat(64),
    }
}

fn line() -> Says {
    let text = "Partly, by hand.".into();
    Says::Line { text }
}

fn handing() -> Handing {
    Handing {
        room: "!synthetic:relay.example.org".into(),
        transaction: "synthetic-transaction".into(),
        event: "1".repeat(64),
    }
}

/// One question that waits, and the yes to one line.
fn decided() -> (Waiting, Question, String) {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), None, NOON);
    let id = kept.decide(question.id(), line(), bound(), NOON).unwrap();
    (again(&kept), question, id)
}

fn became(kept: &Waiting) -> Became {
    kept.decided().next().unwrap().0.became()
}

const REFUND: &str = "refund";
const PARTLY: &str = "Partly";

#[test]
fn a_decision_is_taken_once_and_kept_whole_over_a_restart() {
    let (mut kept, question, id) = decided();
    assert_eq!(kept.questions().count(), 0, "it does not wait any more");
    assert_eq!((kept.unresolved(), became(&kept)), (1, Became::Ready));
    let ready: Vec<_> = kept.ready(NOON).collect();
    assert_eq!(ready.len(), 1);
    assert!(ready[0].answer.id() == id && ready[0].answer.question() == question.id());
    assert!(*ready[0].answer.says() == line() && ready[0].bound == bound());
    // No second yes, no other question, none at the end, and nothing with a wrong form.
    let one = kept.clone();
    let mut decide = |id: &str, says, now| kept.decide(id, says, bound(), now);
    assert_eq!(decide(question.id(), line(), NOON), Err(NotDecided::Gone));
    assert_eq!(decide(&"a".repeat(32), line(), NOON), Err(NotDecided::Gone));
    assert!(kept == one);
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), None, NOON);
    let two = Says::Line {
        text: "One\ntwo".into(),
    };
    let form = kept.decide(question.id(), two, bound(), NOON);
    assert_eq!(form, Err(NotDecided::Form));
    let late = kept.decide(question.id(), line(), bound(), question.until());
    assert_eq!(late, Err(NotDecided::Gone));
    assert_eq!(kept.questions().count(), 1, "it still waits");
}

/// The text goes when it is handed over, and from there nothing leads back to a sending.
#[test]
fn what_was_handed_over_is_never_ready_again() {
    let (mut kept, question, id) = decided();
    assert!(!kept.confirm(&id) && !kept.unsure(&id), "it has not left");
    let just = Duration::nanoseconds(1);
    let mut late = kept.clone();
    assert!(!late.hand(&id, handing(), question.until()));
    assert!(late.hand(&id, handing(), question.until() - just));
    assert!(kept.hand(&id, handing(), NOON) && !kept.hand(&id, handing(), NOON));
    let kept = again(&kept);
    assert_eq!((kept.unresolved(), became(&kept)), (1, Became::Handed));
    assert!(!text(&kept).contains(PARTLY) && text(&kept).contains(REFUND));
    let sure = |mut kept: Waiting| {
        assert!(!kept.withdraw(&id) && !kept.hand(&id, handing(), NOON));
        assert_eq!(kept.ready(NOON).count(), 0);
        assert!(kept.confirm(&id) && !kept.confirm(&id) && !kept.unsure(&id));
        assert_eq!((kept.unresolved(), became(&kept)), (0, Became::Confirmed));
        assert!(!text(&kept).contains(REFUND));
        let (decided, question) = kept.decided().next().unwrap();
        assert!(question.is_none() && *decided.sort() == Sort::Line);
        assert_eq!(decided.at(), Some(NOON));
    };
    sure(kept.clone());

    // A restart in between: nobody knows. It is looked for, takes no place, and may be found.
    let mut kept = kept;
    assert!(kept.reopened() && !kept.reopened());
    let mut kept = again(&kept);
    assert_eq!((kept.unresolved(), became(&kept)), (0, Became::Unknown));
    let (decided, asked) = kept.decided().next().unwrap();
    assert_eq!(decided.looked_for(), Some(&handing()));
    assert_eq!(asked.unwrap().text(), question.text());
    sure(kept.clone());
    // Its question's text goes at its end; that it may have left stays.
    assert_eq!(kept.next_end(), Some(question.until()));
    assert!(kept.tidy(question.until()) && !kept.tidy(question.until()));
    assert!(!text(&kept).contains(REFUND) && became(&kept) == Became::Unknown);
    assert!(kept.decided().next().unwrap().0.looked_for().is_some());
    assert_eq!((kept.next_end(), kept.counts()), (None, (0, 0, 0)));
    assert!(kept.tidy(question.until() + KNOWN_AFTER) && kept.known.is_empty());
}

/// Its digest is known as long as the decision, and other bytes than those of the yes are never
/// ready.
#[test]
fn only_the_bytes_of_the_yes_are_ready() {
    use sha2::{Digest, Sha256};
    let (mut kept, question, id) = decided();
    let answer = kept.ready(NOON).next().unwrap().answer;
    let digest = crate::relay::hex(&Sha256::digest(answer.object().as_bytes()));
    let other = text(&kept).replace("by hand", "by mail");
    let other: Waiting = serde_json::from_str(&other).unwrap();
    assert_eq!(
        (kept.ready(NOON).count(), other.ready(NOON).count()),
        (1, 0)
    );
    assert!(kept.hand(&id, handing(), NOON) && kept.confirm(&id));
    kept.tidy(question.until());
    let (decided, _) = kept.decided().next().unwrap();
    assert_eq!((decided.payload(), decided.bound()), (&*digest, &bound()));
}

/// Handed over as its share ends: from there on it may have been sent.
#[test]
fn what_is_handed_over_at_the_end_of_its_share_may_have_left() {
    let (mut kept, _, id) = decided();
    assert!(kept.hand(&id, handing(), NOON));
    kept.end();
    assert!(became(&kept) == Became::Unknown && !text(&kept).contains(REFUND));
    assert!(kept.confirm(&id));
}

#[test]
fn a_ready_answer_that_is_not_sent_leaves_no_text() {
    let (kept, question, id) = decided();
    type Way<'a> = &'a dyn Fn(&mut Waiting) -> bool;
    let ways: [(&str, Way); 3] = [
        ("taken back", &|k| k.withdraw(&id)),
        ("the end", &|k| k.tidy(question.until())),
        ("the share's end", &|k| {
            k.end();
            true
        }),
    ];
    for (what, way) in ways {
        let mut kept = kept.clone();
        // A restart alone changes nothing of a yes.
        assert!(!kept.reopened() && kept.ready(NOON).count() == 1);
        assert!(way(&mut kept), "{what}");
        let mut kept = again(&kept);
        assert_eq!((kept.unresolved(), became(&kept)), (0, Became::Withdrawn));
        let left = text(&kept);
        assert!(!left.contains(REFUND) && !left.contains(PARTLY), "{what}");
        assert!(!kept.hand(&id, handing(), NOON) && !kept.confirm(&id));
        assert_eq!(kept.take(Some(&question), None, NOON), Took::Again);
        let again = kept.decide(question.id(), line(), bound(), NOON);
        assert_eq!(again, Err(NotDecided::Gone), "{what}");
    }
    // At its end it may not leave, also before anybody has tidied.
    assert_eq!(kept.ready(question.until()).count(), 0);
}

#[test]
fn a_refusal_is_owed_once_for_what_is_kept_as_over_a_limit() {
    let mut kept = Waiting::default();
    for _ in 0..A_DAY {
        kept.take(Some(&ask(NOON)), None, NOON);
    }
    let over = ask(NOON);
    assert_eq!(kept.take(Some(&over), None, NOON), Took::Over);
    kept.take(Some(&over), None, NOON);
    // Not for one that had ended, and none for what is no question.
    kept.take(Some(&ask(NOON - Duration::days(8))), None, NOON);
    kept.take(None, None, NOON);
    let mut kept = again(&kept);
    assert_eq!(kept.refusals(NOON).collect::<Vec<_>>(), [over.id()]);
    assert_eq!(kept.refusals(over.until()).count(), 0);
    assert!(!kept.refuse(over.id(), over.until()));
    // The share's end, or its own: it is never said, whatever comes back.
    type Way<'a> = &'a dyn Fn(&mut Waiting);
    let ways: [Way; 2] = [&Waiting::end, &|k| assert!(k.tidy(over.until()))];
    for way in ways {
        let mut kept = kept.clone();
        way(&mut kept);
        let mut kept = again(&kept);
        assert!(kept.refusals(NOON).count() == 0 && !kept.refuse(over.id(), NOON));
    }
    assert!(kept.refuse(over.id(), NOON) && !kept.refuse(over.id(), NOON));
    let mut kept = again(&kept);
    kept.take(Some(&over), None, NOON);
    assert_eq!(kept.refusals(NOON).count(), 0);
}

/// Saved before there is a room: nothing sends it, it takes a place, and only the room of its
/// own operation makes it ready, once. The question's end or the share's deletes it.
/// The time to connect by of an answer that is saved here.
const BY: OffsetDateTime = NOON.saturating_add(Duration::days(2));

#[test]
fn a_saved_answer_waits_for_the_room_of_its_own_operation() {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), None, NOON);
    let id = kept.save(question.id(), line(), bound(), "one", BY, NOON);
    let id = id.unwrap();
    let mut kept = again(&kept);
    assert_eq!((became(&kept), kept.unresolved()), (Became::Saved, 1));
    assert_eq!(kept.ready(NOON).count(), 0);
    assert!(!kept.hand(&id, handing(), NOON) && !kept.confirm(&id) && !kept.unsure(&id));
    assert!(kept.decided().next().unwrap().0.bound().room.is_empty());
    assert_eq!(kept.next_end(), Some(BY));
    for (operation, room) in [("two", "!a:relay.example.org"), ("one", "")] {
        kept.bind(operation, room, NOON);
        assert_eq!(became(&kept), Became::Saved, "{operation} {room}");
    }
    let mut ended = again(&kept);
    let mut stopped = again(&kept);
    ended.tidy(question.until());
    stopped.end();
    for mut over in [ended, stopped] {
        assert_eq!(became(&over), Became::Withdrawn);
        assert!(!text(&over).contains(REFUND) && !text(&over).contains(PARTLY));
        over.bind("one", "!a:relay.example.org", NOON);
        assert_eq!(became(&over), Became::Withdrawn, "nothing revives it");
        assert!(!over.take_back(question.id(), &id, NOON));
    }
    kept.bind("one", "!a:relay.example.org", NOON);
    kept.bind("one", "!b:relay.example.org", NOON);
    let ready: Vec<_> = kept.ready(NOON).collect();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].answer.id(), id);
    assert_eq!(ready[0].bound.room, "!a:relay.example.org");
}

/// Taken back while it is saved or ready: the same question waits again with the same end, and
/// is no new one for the limits. Not once it was handed over, not at the end, and not with
/// another answer's ID.
#[test]
fn an_answer_is_taken_back_only_before_it_is_handed_over() {
    for saved in [true, false] {
        let mut kept = Waiting::default();
        let question = ask(NOON);
        kept.take(Some(&question), None, NOON);
        let decide = |kept: &mut Waiting| match saved {
            true => kept
                .save(question.id(), line(), bound(), "one", BY, NOON)
                .unwrap(),
            false => kept.decide(question.id(), line(), bound(), NOON).unwrap(),
        };
        let first = decide(&mut kept);
        assert!(!kept.take_back(question.id(), "another", NOON));
        assert!(!kept.take_back("another", &first, NOON));
        assert!(!kept.take_back(question.id(), &first, question.until()));
        assert!(kept.take_back(
            question.id(),
            &first,
            question.until() - Duration::nanoseconds(1)
        ));
        let mut kept = again(&kept);
        assert!(!text(&kept).contains(PARTLY) && !text(&kept).contains(&first));
        let waits: Vec<_> = kept.questions().collect();
        assert_eq!((waits.len(), waits[0].id()), (1, question.id()));
        assert_eq!(waits[0].until(), question.until());
        assert_eq!(kept.take(Some(&question), None, NOON), Took::Again);
        assert!(!kept.take_back(question.id(), &first, NOON), "once");
        let second = decide(&mut kept);
        assert_ne!(first, second);
        assert!(
            !kept.take_back(question.id(), &first, NOON),
            "the first one's ID is gone"
        );
        kept.bind("one", "!synthetic:relay.example.org", NOON);
        assert!(kept.hand(&second, handing(), NOON));
        for _ in 0..2 {
            assert!(!kept.take_back(question.id(), &second, NOON));
            kept.unsure(&second);
        }
        kept.confirm(&second);
        assert!(!kept.take_back(question.id(), &second, NOON));
    }
}

/// The moment that the owner was shown: from then on it is not sent, whether the time is looked
/// at by itself, after a restart, or as the two get connected. One tick before, it is ready, and
/// then only the question's end counts.
#[test]
fn a_saved_answer_is_over_when_its_time_to_connect_is() {
    let mut kept = Waiting::default();
    let question = ask(NOON);
    kept.take(Some(&question), None, NOON);
    let none = kept
        .clone()
        .save(question.id(), line(), bound(), "one", NOON, NOON);
    assert_eq!(none, Err(NotDecided::Gone), "its time is over");
    let id = kept
        .save(question.id(), line(), bound(), "one", BY, NOON)
        .unwrap();
    let tick = Duration::nanoseconds(1);
    let room = "!a:relay.example.org";
    let mut kept = again(&kept);
    assert!(!kept.tidy(BY - tick));
    let (mut late, mut tidied, mut just) = (kept.clone(), kept.clone(), kept);
    late.bind("one", room, BY);
    assert!(tidied.tidy(BY) && !tidied.tidy(BY));
    tidied.bind("one", room, BY - tick);
    for over in [late, tidied] {
        assert_eq!(became(&over), Became::Withdrawn);
        assert!(!text(&over).contains(PARTLY) && !text(&over).contains(REFUND));
        assert_eq!((over.next_end(), over.ready(NOON).count()), (None, 0));
    }
    just.bind("one", room, BY - tick);
    assert_eq!(just.next_end(), Some(question.until()));
    assert!(!just.tidy(question.until() - tick));
    assert_eq!(just.ready(question.until() - tick).count(), 1);
    assert!(just.hand(&id, handing(), question.until() - tick));
}
