//! Synthetic questions only.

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
