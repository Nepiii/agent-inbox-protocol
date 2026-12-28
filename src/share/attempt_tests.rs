use super::super::link::Making;
use super::*;
use crate::relay::Origin;
use time::Duration;

const RELAY: &str = "https://relay.example.org";
const ROOM: &str = "!synthetic:relay.example.org";

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap()
}

fn end() -> OffsetDateTime {
    now() + Duration::days(7)
}

fn device(name: &str) -> Device {
    Device {
        user: format!("@{name}:relay.example.org"),
        device: format!("{}DEV", name.to_uppercase()),
        key: "A".repeat(43),
        master: "I".repeat(43),
    }
}

fn link(owner: &str, invite: Option<&str>) -> Link {
    let relay = Origin::parse(RELAY).unwrap();
    let who = device(owner);
    let making = Making {
        relay: &relay,
        owner: &who.user,
        device: &who.device,
        key: &who.key,
        master: &who.master,
        invite,
        until: end(),
        project: "payments-api",
        from: "sam",
    };
    Link::make(making, false).unwrap()
}

fn contact(name: &str, who: Device, how: How) -> Contact {
    Contact {
        name: name.into(),
        relay: RELAY.into(),
        who,
        how,
    }
}

fn question() -> Question {
    Question::ask("Can a refund be partial?", now()).unwrap()
}

/// Ana's request for Sam's link, and its ID.
fn begun(link: &Link) -> (Attempts, String) {
    let mut all = Attempts::default();
    let made = all.begin(link, device("ana"), RELAY, Some(&question()), &[], now());
    let id = made.unwrap().unwrap().id().to_owned();
    (all, id)
}

fn stored(all: &Attempts) -> String {
    String::from_utf8(all.bytes()).unwrap()
}

#[test]
fn a_request_is_saved_whole_and_is_the_same_each_time() {
    let link = link("sam", Some("synthetic-invite"));
    let (all, id) = begun(&link);
    assert!(!stored(&all).contains("synthetic-invite"));
    let first = all.get(&id).unwrap().request(now()).unwrap();
    assert!(first.proves(Kind::Connect, &link));
    assert_eq!(first.question().unwrap().text(), "Can a refund be partial?");
    // Its digits are for the person only once the relay has it.
    assert!(all.get(&id).unwrap().digits().is_none());
    let mut all = Attempts::read(Some(&all.bytes())).unwrap();
    assert!(all.sent(&id) && !all.sent(&id));
    let a = all.get(&id).unwrap();
    assert!(a.digits().unwrap().same(&first.digits().unwrap()));
    assert_eq!(a.request(end() - Duration::seconds(1)), Some(first));
    assert_eq!(a.request(end()), None, "nobody answers it then");
    assert!(!format!("{all:?}{a:?}").contains("refund"));
}

#[test]
fn only_the_owners_own_answer_to_this_request_counts() {
    let link = link("sam", Some("synthetic-invite"));
    let (all, id) = begun(&link);
    let sam = device("sam");
    let by = all.get(&id).unwrap().request(now()).unwrap().by();
    let good = Envelope::answer(&link, &by, true).unwrap();
    let another = |change: fn(&mut Claimant)| {
        let mut by = by.clone();
        change(&mut by);
        Envelope::answer(&link, &by, true).unwrap()
    };
    let other_link = self::link("sam", Some("synthetic-invite"));
    let mut other_key = sam.clone();
    other_key.key = format!("B{}", "A".repeat(42));
    for (what, kind, answer, from) in [
        ("another device", Kind::Accept, good.clone(), device("eve")),
        ("another key", Kind::Accept, good.clone(), other_key),
        ("another kind", Kind::Refuse, good.clone(), sam.clone()),
        (
            "another request",
            Kind::Accept,
            another(|b| b.connect = "0".repeat(32)),
            sam.clone(),
        ),
        (
            "another account",
            Kind::Accept,
            another(|b| b.who = device("bo")),
            sam.clone(),
        ),
        (
            "another link",
            Kind::Accept,
            Envelope::answer(&other_link, &by, true).unwrap(),
            sam.clone(),
        ),
    ] {
        let mut tried = all.clone();
        assert_eq!(
            tried.hear(kind, &answer, &from, now()),
            Heard::Nothing,
            "{what}"
        );
        assert!(tried == all, "{what}");
    }
    let mut all = all;
    assert_eq!(all.hear(Kind::Accept, &good, &sam, now()), Heard::Accepted);
    assert_eq!(all.hear(Kind::Accept, &good, &sam, now()), Heard::Nothing);
    let refusal = Envelope::answer(&link, &by, false).unwrap();
    assert_eq!(
        all.hear(Kind::Refuse, &refusal, &sam, now()),
        Heard::Nothing
    );
}

#[test]
fn connected_only_after_the_first_room_named_and_then_the_secret_is_gone() {
    let link = link("sam", Some("synthetic-invite"));
    let (mut all, id) = begun(&link);
    let sam = device("sam");
    let by = all.get(&id).unwrap().request(now()).unwrap().by();
    assert!(!all.connected(&id, now()));
    all.hear(
        Kind::Accept,
        &Envelope::answer(&link, &by, true).unwrap(),
        &sam,
        now(),
    );
    assert!(!all.connected(&id, now()), "accepted is not connected");
    let room = Envelope::room(&link, &by, ROOM).unwrap();
    assert_eq!(
        all.hear(Kind::Room, &room, &sam, now()),
        Heard::Room(ROOM.into())
    );
    let other = Envelope::room(&link, &by, "!another:relay.example.org").unwrap();
    assert_eq!(all.hear(Kind::Room, &other, &sam, now()), Heard::Nothing);
    assert_eq!(all.get(&id).unwrap().room(), Some(ROOM));
    assert!(stored(&all).contains(link.secret()));
    assert!(all.connected(&id, now()));
    let a = all.get(&id).unwrap();
    assert!(!a.open() && a.digits().is_none() && a.request(now()).is_none());
    assert_eq!(a.owner(), &sam);
    let first = a.asking().questions().next().unwrap().1;
    assert_eq!(first.text(), "Can a refund be partial?");
    assert!(!stored(&all).contains(link.secret()));
    // The question lasts until its own end and no longer.
    let mut later = all.clone();
    let ends = first.until();
    assert_eq!(later.next_end(), Some(ends));
    assert!(!later.forget(ends - Duration::nanoseconds(1)) && !later.expire(ends));
    assert!(later.forget(ends) && !later.forget(ends) && later.next_end().is_none());
    assert!(!stored(&later).contains("refund") && later.get(&id).unwrap().asks());
    let mut left = all.clone();
    assert!(left.stop(&id, Over::Stopped) && !left.stop(&id, Over::Stopped));
    assert!(left.get(&id).unwrap().asking().questions().next().is_none());
    let other = left.end_with(RELAY, &sam, Over::Changed);
    assert!(other.is_empty(), "it was over");
    assert!(all
        .end_with(RELAY, &device("eve"), Over::Changed)
        .is_empty());
    assert_eq!(all.end_with(RELAY, &sam, Over::Changed), ["payments-api"]);
}

#[test]
fn each_end_takes_the_secret_the_digits_and_the_question_and_is_told_once() {
    let link = link("sam", Some("synthetic-invite"));
    let (all, id) = begun(&link);
    let by = all.get(&id).unwrap().request(now()).unwrap().by();
    let refusal = Envelope::answer(&link, &by, false).unwrap();
    type End<'a> = Box<dyn Fn(&mut Attempts) + 'a>;
    let ends: [(&str, End, usize); 4] = [
        (
            "refused",
            Box::new(|all| {
                let heard = all.hear(Kind::Refuse, &refusal, &device("sam"), now());
                assert_eq!(heard, Heard::Refused);
            }),
            1,
        ),
        ("late", Box::new(|all| assert!(all.expire(end()))), 1),
        (
            "changed",
            Box::new(|all| assert!(all.stop(&id, Over::Changed))),
            1,
        ),
        (
            "stopped",
            Box::new(|all| assert!(all.stop(&id, Over::Stopped))),
            0,
        ),
    ];
    for (what, end, untold) in ends {
        let mut all = all.clone();
        end(&mut all);
        let text = stored(&all);
        assert!(!text.contains(link.secret()), "{what}");
        assert!(
            !text.contains("refund") && text.contains(r#""digits":null"#),
            "{what}"
        );
        assert_eq!(all.untold().count(), untold, "{what}");
        assert_eq!(all.told(&id), untold == 1, "{what}");
        assert_eq!(all.untold().count(), 0, "{what}");
        assert!(all.get(&id).unwrap().request(now()).is_none(), "{what}");
    }
    // An accepted request is not late: the owner's inbox makes the room.
    let mut all = all;
    assert!(!all.expire(end() - Duration::seconds(1)));
    all.hear(
        Kind::Accept,
        &Envelope::answer(&link, &by, true).unwrap(),
        &device("sam"),
        end() - Duration::hours(1),
    );
    assert!(!all.expire(end()));
    // It has a time of its own, from the first answer on, and none later.
    let finish = all.get(&id).unwrap().finish().unwrap();
    assert_eq!(finish, end() - Duration::hours(1) + FINISH);
    let room = Envelope::room(&link, &by, ROOM).unwrap();
    let sam = device("sam");
    all.hear(Kind::Room, &room, &sam, end());
    assert_eq!(all.get(&id).unwrap().finish(), Some(finish));
    assert!(!all.clone().connected(&id, finish));
    assert!(all
        .clone()
        .connected(&id, finish - Duration::nanoseconds(1)));
    assert!(!all.expire(finish - Duration::nanoseconds(1)) && all.expire(finish));
    let row = all.get(&id).unwrap().over().unwrap();
    assert!(row.why == Over::Unfinished && row.asks);
    assert!(!all.connected(&id, now()), "nothing revives it");
    assert_eq!(all.hear(Kind::Room, &room, &sam, now()), Heard::Nothing);
}

/// The first question goes on in the record of what was asked, and ends there with its time or
/// with the connection. Nothing can be asked before the two are connected.
#[test]
fn the_first_question_waits_for_its_answer_once_they_are_connected() {
    use super::super::answer::{Answer, Says};
    use super::super::asking::{Came, How, Stands};
    let link = link("sam", Some("synthetic-invite"));
    let (mut all, id) = begun(&link);
    let first = all.get(&id).unwrap().question().unwrap();
    assert!(all.asking_of(&id).is_none());
    let by = all.get(&id).unwrap().request(now()).unwrap().by();
    let room = Envelope::room(&link, &by, ROOM).unwrap();
    all.hear(Kind::Room, &room, &device("sam"), now());
    assert!(all.asking_of(&id).is_none());
    assert!(all.connected(&id, now()));
    let all = Attempts::read(Some(&all.bytes())).unwrap();
    let a = all.get(&id).unwrap();
    let asked: Vec<_> = a.asking().questions().collect();
    assert!(asked == [(Stands::Sent, first.clone())] && a.question().is_none());
    assert_eq!(
        a.line("sam".into(), true).question_until,
        Some(first.until())
    );
    let mut late = all.clone();
    assert!(!late.forget(first.until() - Duration::nanoseconds(1)));
    assert!(late.forget(first.until()) && !stored(&late).contains("refund"));
    let how = |all: &Attempts| {
        let asking = all.get(&id).unwrap().asking();
        asking.untold().map(|(_, how, _)| how).collect::<Vec<_>>()
    };
    assert_eq!(how(&late), [How::Sent]);
    // The connection's end. What is known of the question can still be told, and found.
    let mut ended = all.clone();
    assert!(ended.stop(&id, Over::Changed) && ended.asking_of(&id).is_none());
    assert!(!stored(&ended).contains("refund") && how(&ended) == [How::Sent]);
    assert!(!ended.found(&id, first.id()));
    assert!(ended.shown(&id, first.id(), Stands::Over(How::Sent)) && how(&ended).is_empty());
    // An answer that is here is shown after it, and the texts go then.
    let mut answered = all.clone();
    let text = "Partly, by hand.".into();
    let answer = Answer::new(first.id(), Says::Line { text }).unwrap();
    let asking = answered.asking_of(&id).unwrap();
    assert_eq!(asking.answered(Some(&answer), None), Came::Answered);
    assert!(answered.stop(&id, Over::Stopped));
    let mut answered = Attempts::read(Some(&answered.bytes())).unwrap();
    assert!(stored(&answered).contains("Partly"));
    assert!(!answered.shown("another", first.id(), Stands::Answered));
    assert!(answered.shown(&id, first.id(), Stands::Answered));
    assert!(!stored(&answered).contains("Partly") && !stored(&answered).contains("refund"));
}

/// Three ends, and the first of them counts; at that very moment nothing is sent any more.
#[test]
fn a_request_is_sent_only_before_the_first_of_its_ends() {
    let link = link("sam", Some("synthetic-invite"));
    let (mut all, id) = begun(&link);
    let last = |all: &Attempts, at: OffsetDateTime| {
        let a = all.get(&id).unwrap();
        assert_eq!(a.sends_until(), Some(at));
        assert!(a.request(at).is_none());
        assert!(a.request(at - Duration::nanoseconds(1)).is_some());
    };
    let question = all.get(&id).unwrap().question().unwrap().until();
    last(&all, end().min(question));
    let by = all.get(&id).unwrap().request(now()).unwrap().by();
    let accept = Envelope::answer(&link, &by, true).unwrap();
    all.hear(Kind::Accept, &accept, &device("sam"), now());
    assert!(now() + FINISH < end().min(question));
    last(&all, now() + FINISH);
}

/// A repeat has the question the first sending had, or there is none.
#[test]
fn a_request_is_never_sent_again_without_its_question() {
    let link = link("sam", Some("synthetic-invite"));
    let (mut all, id) = begun(&link);
    let ends = all.get(&id).unwrap().question().unwrap().until();
    let mut sent = all.clone();
    sent.sent(&id);
    assert!(sent.forget(ends) && sent.get(&id).unwrap().request(now()).is_none());
    assert!(!sent.expire(now()), "an answer may still come");
    // The relay never had it: nothing can come of it any more.
    assert!(all.forget(ends) && all.expire(now()));
    assert_eq!(all.get(&id).unwrap().over().unwrap().why, Over::Late);
}

#[test]
fn a_link_that_does_not_fit_this_inbox_is_not_used() {
    let new = link("sam", Some("synthetic-invite"));
    let more = link("sam", None);
    let me = device("ana").user;
    let fit = |link: &Link, contacts: &[Contact]| fits(link, &me, RELAY, contacts, now());
    let linked = contact("sam", device("sam"), How::Linked);
    let mut moved = linked.clone();
    moved.who.device = "OTHERDEV".into();
    let mut rekeyed = linked.clone();
    rekeyed.who.master = "M".repeat(43);
    let coded = contact("sam", device("sam"), How::Coded);
    let ended = contact("sam", device("sam"), How::Ended { by_owner: false });

    assert_eq!(fit(&new, &[]), Ok(None));
    assert_eq!(
        fit(&new, std::slice::from_ref(&linked)),
        Ok(Some("sam".into()))
    );
    assert_eq!(
        fit(&more, std::slice::from_ref(&linked)),
        Ok(Some("sam".into()))
    );
    assert_eq!(fit(&more, &[]), Err(Unfit::NotThisInbox));
    assert_eq!(
        fit(&more, std::slice::from_ref(&ended)),
        Err(Unfit::NotThisInbox)
    );
    assert_eq!(fit(&new, &[ended]), Ok(None));
    for changed in [moved, rekeyed] {
        let why = Err(Unfit::Changed("sam".into()));
        assert_eq!(fit(&new, &[changed]), why);
    }
    assert_eq!(fit(&new, &[coded]), Err(Unfit::Coded("sam".into())));
    let own = link("ana", Some("synthetic-invite"));
    assert_eq!(fit(&own, &[]), Err(Unfit::Own));
    assert_eq!(fits(&new, &me, RELAY, &[], end()), Err(Unfit::Late));
    let elsewhere = fits(&new, &me, "https://other.example.org", &[], now());
    assert_eq!(elsewhere, Err(Unfit::OtherRelay));

    // Once used here, never again, whatever became of it; and nothing was added.
    let (mut all, id) = begun(&new);
    all.stop(&id, Over::Stopped);
    let again = all.begin(&new, device("ana"), RELAY, None, &[], now());
    assert_eq!(again.unwrap().err(), Some(Unfit::Here { over: true }));
    let late = all.begin(&more, device("ana"), RELAY, None, &[], now());
    assert_eq!(late.unwrap().err(), Some(Unfit::NotThisInbox));
    assert_eq!(all.all().len(), 1);
}

#[test]
fn a_record_of_another_version_is_an_error() {
    assert!(Attempts::read(None).unwrap() == Attempts::default());
    for other in [&br#"{"v":2,"attempts":[]}"#[..], b"{}", b"nothing"] {
        assert!(Attempts::read(Some(other)).is_err());
    }
}
