//! A scripted relay that keeps one room and can misbehave; synthetic names only.

use super::*;
use serde_json::json;

const ROOM: &str = "!synthetic:relay.example";
const OWN: &str = "@bob:relay.example";
const PEER: &str = "@alice:relay.example";

fn pin() -> Pin {
    Pin {
        user_id: PEER.into(),
        device_id: "SYNTHETICDEV".into(),
        master_key: "M".repeat(43),
        device_key: "D".repeat(43),
    }
}

fn member(n: usize, who: &str, membership: &str) -> Value {
    json!({ "event_id": format!("$e{n}"), "type": "m.room.member", "state_key": who,
        "room_id": ROOM, "content": { "membership": membership } })
}

/// A room from its creation: `events` after its two members came in.
fn room(events: usize) -> Vec<Value> {
    let mut all = vec![
        json!({ "event_id": "$e0", "type": "m.room.create", "state_key": "", "content": {} }),
        member(1, OWN, "join"),
        member(2, PEER, "invite"),
        member(3, PEER, "join"),
    ];
    for n in 4..4 + events {
        all.push(
            json!({ "event_id": format!("$e{n}"), "type": "m.room.encrypted",
            "room_id": ROOM, "content": {} }),
        );
    }
    all
}

type Bend = Box<dyn Fn(usize, &str, &mut Value) -> Option<TransportError> + Send + Sync>;

struct Relay {
    room: Vec<Value>,
    asked: Mutex<Vec<String>>,
    /// Changes the answer to the nth question, or fails it.
    bend: Bend,
    slow: Duration,
}

impl Relay {
    fn new(room: Vec<Value>) -> Relay {
        Relay::bent(room, |_, _, _| None)
    }

    fn bent(
        room: Vec<Value>,
        bend: impl Fn(usize, &str, &mut Value) -> Option<TransportError> + Send + Sync + 'static,
    ) -> Relay {
        Relay {
            room,
            asked: Mutex::default(),
            bend: Box::new(bend),
            slow: Duration::ZERO,
        }
    }
}

impl Transport for Relay {
    async fn call(
        &self,
        method: Method,
        path: &str,
        _body: Option<Value>,
    ) -> Result<Value, TransportError> {
        assert!(matches!(method, Method::Get), "it only reads");
        let nth = {
            let mut asked = self.asked.lock().unwrap();
            asked.push(path.to_owned());
            asked.len() - 1
        };
        tokio::time::sleep(self.slow).await;
        let given = |name: &str| {
            let (_, query) = path.split_once('?')?;
            query
                .split('&')
                .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        };
        let limit: usize = given("limit").unwrap().parse().unwrap();
        let mut answer = if given("dir") == Some("b") {
            json!({ "chunk": [self.room.last().unwrap()], "end": "t0" })
        } else {
            let from: usize = given("from").map_or(0, |t| t[1..].parse().unwrap());
            let to = (from + limit).min(self.room.len());
            let mut answer = json!({ "chunk": self.room[from..to] });
            if from < to {
                answer["end"] = json!(format!("t{to}"));
            }
            answer
        };
        match (self.bend)(nth, path, &mut answer) {
            Some(e) => Err(e),
            None => Ok(answer),
        }
    }
}

/// A sync answer with the last ten events of the room, as cut off.
fn cut(room: &[Value]) -> Value {
    let live = &room[room.len() - 10..];
    json!({ "next_batch": "t", "rooms": { "join": { ROOM: { "timeline": {
        "events": live, "limited": true, "prev_batch": "t" } } } } })
}

fn watching(unchecked: bool) -> History {
    let history = History::default();
    let watched = Watched {
        pairing_id: "pairing-0001".into(),
        pin: pin(),
        unchecked,
    };
    history.watch([(ROOM.to_owned(), watched)].into());
    history.settle();
    history
}

/// What came of completing an answer that was asked from the room's 5th event.
async fn completed(relay: &Relay) -> (Result<(), TransportError>, Value, Vec<Verdict>, bool) {
    let history = watching(false);
    let mut answer = cut(&relay.room);
    let done = history.complete(relay, Some("t5"), &mut answer).await;
    let found = history
        .take_found()
        .into_iter()
        .map(|f| f.verdict)
        .collect();
    (done, answer, found, history.settled())
}

fn ids(answer: &Value) -> Vec<String> {
    let timeline = &answer["rooms"]["join"][ROOM]["timeline"];
    let events = timeline["events"].as_array().unwrap();
    events.iter().map(|e| id(e).to_owned()).collect()
}

fn from(n: usize, to: usize) -> Vec<String> {
    (n..to).map(|n| format!("$e{n}")).collect()
}

#[tokio::test]
async fn what_was_left_out_is_put_in_its_place_once_and_in_order() {
    for events in [11, 60, 137] {
        let relay = Relay::new(room(events));
        let (done, answer, found, settled) = completed(&relay).await;
        done.unwrap();
        assert_eq!(ids(&answer), from(5, events + 4), "{events}");
        let limited = &answer["rooms"]["join"][ROOM]["timeline"]["limited"];
        assert_eq!((limited, found.len()), (&json!(false), 0));
        assert!(!settled, "nothing leaves before it is taken in");
    }
    // Pages that overlap give nothing twice.
    let whole = room(120);
    let again = whole[50].clone();
    let relay = Relay::bent(whole, move |nth, _, answer| {
        if nth == 1 {
            answer["chunk"]
                .as_array_mut()
                .unwrap()
                .insert(0, again.clone());
        }
        None
    });
    let (done, answer, ..) = completed(&relay).await;
    done.unwrap();
    assert_eq!(ids(&answer), from(5, 124));
}

#[tokio::test]
async fn an_answer_that_is_whole_and_a_room_of_nobody_are_left_alone() {
    let relay = Relay::new(room(30));
    let history = watching(false);
    let mut answer = cut(&relay.room);
    answer["rooms"]["join"][ROOM]["timeline"]["limited"] = json!(false);
    let before = answer.clone();
    history
        .complete(&relay, Some("t5"), &mut answer)
        .await
        .unwrap();
    assert!(answer == before && history.settled());
    let mut other = cut(&relay.room);
    history.watch(BTreeMap::new());
    history
        .complete(&relay, Some("t5"), &mut other)
        .await
        .unwrap();
    assert!(relay.asked.lock().unwrap().is_empty());
}

/// Whatever keeps the two parts from being shown to meet: the pairing is not used on.
#[tokio::test]
async fn without_the_proof_the_history_is_not_whole() {
    let refused = |status, errcode: &str| TransportError::Status {
        status,
        body: json!({ "errcode": errcode }),
    };
    let last = room(120)[121].clone();
    let bends: Vec<(&str, Bend)> = vec![
        (
            "an end too early",
            Box::new(|n, _, a| {
                if n == 1 {
                    a["end"] = Value::Null;
                }
                None
            }),
        ),
        (
            "an empty page without an end",
            Box::new(|n, _, a| {
                if n == 1 {
                    *a = json!({ "chunk": [] });
                }
                None
            }),
        ),
        (
            "the same cursor",
            Box::new(|n, _, a| {
                if n == 1 {
                    a["end"] = json!("t55");
                }
                None
            }),
        ),
        (
            "a cursor that is no text",
            Box::new(|n, _, a| {
                if n == 0 {
                    a["end"] = json!(7);
                }
                None
            }),
        ),
        (
            "no events member",
            Box::new(|n, _, a| {
                if n == 1 {
                    a.as_object_mut().unwrap().remove("chunk");
                }
                None
            }),
        ),
        (
            "an event without an ID",
            Box::new(|n, _, a| {
                if n == 1 {
                    a["chunk"][3].as_object_mut().unwrap().remove("event_id");
                }
                None
            }),
        ),
        (
            "an event of another room",
            Box::new(|n, _, a| {
                if n == 1 {
                    a["chunk"][3]["room_id"] = json!("!other:relay.example");
                }
                None
            }),
        ),
        (
            "another order",
            Box::new(move |n, _, a| {
                if n == 1 {
                    a["chunk"][3] = last.clone();
                }
                None
            }),
        ),
        (
            "an unreadable member",
            Box::new(|n, _, a| {
                if n == 1 {
                    a["chunk"][3]["type"] = json!("m.room.member");
                }
                None
            }),
        ),
        (
            "a refusal",
            Box::new(move |n, _, _| (n == 1).then(|| refused(403, "M_FORBIDDEN"))),
        ),
        (
            "too large a page",
            Box::new(|n, _, _| (n == 1).then_some(TransportError::TooLarge)),
        ),
    ];
    for (what, bend) in bends {
        let relay = Relay {
            room: room(120),
            asked: Mutex::default(),
            bend,
            slow: Duration::ZERO,
        };
        let (done, answer, found, settled) = completed(&relay).await;
        assert!(done.is_ok(), "{what}");
        assert!(
            matches!(found[..], [Verdict::NotWhole(_)]),
            "{what}: {found:?}"
        );
        assert!(
            cut_off(&mut answer.clone(), ROOM).is_some() && !settled,
            "{what}"
        );
        assert_eq!(ids(&answer).len(), 10, "{what}: nothing of it is used");
    }
    // Nothing to meet.
    let relay = Relay::new(room(30));
    let history = watching(false);
    let mut answer = cut(&relay.room);
    answer["rooms"]["join"][ROOM]["timeline"]["events"] = json!([]);
    history
        .complete(&relay, Some("t5"), &mut answer)
        .await
        .unwrap();
    assert!(matches!(
        history.take_found()[0].verdict,
        Verdict::NotWhole(_)
    ));
    // More than is read at one time.
    let relay = Relay::new(room(MOST_EVENTS + 200));
    let (_, _, found, _) = completed(&relay).await;
    assert!(matches!(found[..], [Verdict::NotWhole(_)]));
}

/// A relay that can't answer now decides nothing: it is asked again later.
#[tokio::test]
async fn a_relay_that_cannot_answer_now_decides_nothing() {
    let failures: [fn() -> TransportError; 7] = [
        || TransportError::Unreachable("synthetic".into()),
        || TransportError::Status {
            status: 429,
            body: json!({ "errcode": "M_LIMIT_EXCEEDED" }),
        },
        || TransportError::Status {
            status: 500,
            body: Value::Null,
        },
        || TransportError::Status {
            status: 503,
            body: json!({ "errcode": "M_UNKNOWN" }),
        },
        || TransportError::Status {
            status: 401,
            body: json!({ "errcode": "M_UNKNOWN_TOKEN" }),
        },
        // Not the relay's own answer, but something's in front of it.
        || TransportError::Status {
            status: 403,
            body: Value::Null,
        },
        || TransportError::NotJson,
    ];
    for fail in failures {
        for nth in [0, 1] {
            let bend = move |n, _: &str, _: &mut Value| (n == nth).then(fail);
            let relay = Relay::bent(room(120), bend);
            let (done, _, found, settled) = completed(&relay).await;
            assert!(
                done.is_err() && found.is_empty() && !settled,
                "{:?}",
                fail()
            );

            let relay = Relay::bent(room(120), bend);
            let history = watching(true);
            assert!(history.check(&relay, OWN).await.is_err(), "{:?}", fail());
            assert!(history.take_found().is_empty() && !history.settled());
            assert_eq!(history.waits().as_deref(), Some("pairing-0001"));
        }
    }
}

/// Two rooms, of which the second one fails again and again: the first is read once, each has
/// one result, and what stops a pairing is not undone by a later try.
#[tokio::test]
async fn repeated_tries_go_on_where_they_stopped_and_keep_one_result() {
    const OTHER: &str = "!zother:relay.example";
    let fails = std::sync::Arc::new(Mutex::new(true));
    let failing = fails.clone();
    let relay = Relay::bent(room(60), move |_, path, a| {
        if !path.contains("zother") {
            return None;
        }
        for event in a["chunk"].as_array_mut().unwrap() {
            event["room_id"] = json!(OTHER);
        }
        let fails = *failing.lock().unwrap() && path.contains("from=");
        fails.then(|| TransportError::Unreachable("synthetic".into()))
    });
    let watched = |n: usize| Watched {
        pairing_id: format!("pairing-000{n}"),
        pin: pin(),
        unchecked: true,
    };
    let history = History::default();
    history.watch(
        [
            (ROOM.to_owned(), watched(1)),
            (OTHER.to_owned(), watched(2)),
        ]
        .into(),
    );
    for _ in 0..4 {
        assert!(history.check(&relay, OWN).await.is_err());
        assert_eq!(history.waits().as_deref(), Some("pairing-0002"));
    }
    let of_first = |a: &&String| !a.contains("zother");
    let first = relay.asked.lock().unwrap().iter().filter(of_first).count();
    assert_eq!(first, 3, "the newest event and two pages, once");
    *fails.lock().unwrap() = false;
    history.check(&relay, OWN).await.unwrap();
    history.check(&relay, OWN).await.unwrap();
    let found = history.take_found();
    let ids: Vec<&str> = found.iter().map(|f| f.pairing_id.as_str()).collect();
    assert_eq!(ids, ["pairing-0001", "pairing-0002"]);

    // The same for an answer that is cut off: one stop each, however often it is tried.
    let history = watching(false);
    let bad = Relay::bent(room(70), |_, _, a| {
        a["end"] = Value::Null;
        None
    });
    let good = Relay::new(room(70));
    for relay in [&bad, &bad, &good, &bad] {
        let mut answer = cut(&relay.room);
        history
            .complete(relay, Some("t5"), &mut answer)
            .await
            .unwrap();
    }
    history.found(
        ROOM,
        &watched(1),
        Verdict::Clean(Covered {
            room_id: ROOM.into(),
            pin: pin(),
            boundary: "$e1".into(),
            peer_joined: true,
        }),
    );
    let found = history.take_found();
    assert!(
        matches!(&found[..], [f] if matches!(f.verdict, Verdict::NotWhole(_))),
        "{found:?}"
    );
}

/// Rooms that each need most of the time are all read in one try.
#[tokio::test(start_paused = true)]
async fn each_room_has_its_own_time() {
    let mut relay = Relay::new(room(120));
    // Four calls for a whole room, three for a gap.
    relay.slow = MOST_TIME / 5;
    let rooms = ["!a:relay.example", "!b:relay.example", "!c:relay.example"];
    relay
        .room
        .iter_mut()
        .for_each(|e| drop(e.as_object_mut().unwrap().remove("room_id")));
    let watch = |unchecked| {
        let history = History::default();
        let watched = |n: usize| Watched {
            pairing_id: format!("pairing-000{n}"),
            pin: pin(),
            unchecked,
        };
        let rooms = rooms
            .iter()
            .enumerate()
            .map(|(n, r)| (r.to_string(), watched(n)));
        history.watch(rooms.collect());
        history
    };
    let history = watch(true);
    history.check(&relay, OWN).await.unwrap();
    assert_eq!(history.take_found().len(), 3);
    let mut answer = json!({ "rooms": { "join": {} } });
    let one = cut(&relay.room)["rooms"]["join"][ROOM].clone();
    for r in rooms {
        answer["rooms"]["join"][r] = one.clone();
    }
    watch(false)
        .complete(&relay, Some("t5"), &mut answer)
        .await
        .unwrap();
    assert!(rooms.iter().all(|r| cut_off(&mut answer, r).is_none()));
    // One that needs more is left, and named.
    relay.slow = MOST_TIME / 3;
    let history = watch(true);
    assert!(history.check(&relay, OWN).await.is_err());
    assert_eq!(history.waits().as_deref(), Some("pairing-0000"));
}

async fn checked(relay: &Relay) -> Verdict {
    let history = watching(true);
    history.check(relay, OWN).await.unwrap();
    let mut found = history.take_found();
    assert_eq!(found.len(), 1);
    found.remove(0).verdict
}

#[tokio::test]
async fn a_room_is_read_from_its_creation_to_its_newest_event() {
    for events in [0, 1, 46, 47, 130] {
        let relay = Relay::new(room(events));
        let Verdict::Clean(covered) = checked(&relay).await else {
            panic!("{events}")
        };
        assert_eq!(covered.boundary, format!("$e{}", events + 3));
        assert_eq!((covered.room_id.as_str(), covered.pin), (ROOM, pin()));
        let asked = relay.asked.lock().unwrap();
        assert!(
            !asked[1].contains("from="),
            "from its first event: {}",
            asked[1]
        );
        assert!(asked.iter().all(|a| !a.contains("filter")));
    }
    // Known to be whole: not read again.
    let relay = Relay::new(room(3));
    watching(false).check(&relay, OWN).await.unwrap();
    assert!(relay.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn somebody_else_at_any_time_is_found() {
    for at in [4, 60, 133] {
        for membership in ["invite", "join", "knock"] {
            let mut all = room(130);
            all[at] = member(at, "@carol:relay.example", membership);
            let relay = Relay::new(all);
            assert_eq!(checked(&relay).await, Verdict::Third, "{at} {membership}");
        }
    }
    // Their leaving alone shows that they were there; their being shut out does not.
    let mut all = room(20);
    all[10] = member(10, "@carol:relay.example", "leave");
    assert_eq!(checked(&Relay::new(all.clone())).await, Verdict::Third);
    all[10] = member(10, "@carol:relay.example", "ban");
    assert!(matches!(checked(&Relay::new(all)).await, Verdict::Clean(_)));
}

/// Both are there at the end, but not all the time between: that is not cleared.
#[tokio::test]
async fn one_of_the_two_being_away_in_between_is_found() {
    for who in [OWN, PEER] {
        for away in ["leave", "ban", "knock", "invite"] {
            let mut all = room(130);
            all[60] = member(60, who, away);
            all[61] = member(61, who, "join");
            assert_eq!(
                checked(&Relay::new(all)).await,
                Verdict::Left,
                "{who} {away}"
            );
        }
        // Said again, as with a new name: they are still there.
        let mut all = room(20);
        all[9] = member(9, who, "join");
        assert!(matches!(checked(&Relay::new(all)).await, Verdict::Clean(_)));
    }
    // The other side has not come in yet; and this side is not in it at all.
    let Verdict::Clean(covered) = checked(&Relay::new(room(0)[..3].to_vec())).await else {
        panic!()
    };
    assert!(!covered.peer_joined);
    let mut all = room(4);
    all[1]["type"] = json!("m.room.name");
    assert!(matches!(
        checked(&Relay::new(all)).await,
        Verdict::NotWhole(_)
    ));
}

/// The bound holds on the very page that would have given the proof.
#[tokio::test]
async fn the_bound_counts_the_last_page_too() {
    // The first page has one event less, so the last one begins at the bound.
    let short = |nth: usize, _: &str, a: &mut Value| {
        if nth == 0 {
            a["chunk"].as_array_mut().unwrap().pop();
            a["end"] = json!("t54");
        }
        None
    };
    for (over, events) in [(0, MOST_EVENTS + 1), (1, MOST_EVENTS + 2)] {
        // From the 5th event on: exactly the bound, with the meeting as its last; or one more.
        let relay = Relay::bent(room(events), short);
        let history = watching(false);
        let mut answer = cut(&relay.room);
        let events = &mut answer["rooms"]["join"][ROOM]["timeline"]["events"];
        *events = json!([relay.room.last().unwrap()]);
        history
            .complete(&relay, Some("t5"), &mut answer)
            .await
            .unwrap();
        let read = relay.asked.lock().unwrap().len();
        assert_eq!(read, MOST_EVENTS / PAGE + 1);
        let found = history.take_found();
        assert_eq!(found.len(), over, "{found:?}");
        assert_eq!(cut_off(&mut answer, ROOM).is_some(), over == 1);
    }
    // The newest event is asked for first, and counts.
    let relay = Relay::new(room(MOST_EVENTS - 1 - 4));
    assert!(matches!(checked(&relay).await, Verdict::Clean(_)));
    let relay = Relay::new(room(MOST_EVENTS - 4));
    assert_eq!(
        checked(&relay).await,
        Verdict::NotWhole("there is too much of it")
    );
}

/// The same for the bytes, to the byte.
#[tokio::test]
async fn the_bound_on_bytes_counts_the_last_page_too() {
    let given = std::sync::Arc::new(Mutex::new(0));
    for over in [0, 1] {
        *given.lock().unwrap() = 0;
        let sum = given.clone();
        let relay = Relay::bent(room(70), move |nth, _, a| {
            let mut sum = sum.lock().unwrap();
            if nth == 1 {
                a["pad"] = json!("");
                let left = MOST_BYTES - *sum - a.to_string().len() + over;
                a["pad"] = json!("x".repeat(left));
            }
            *sum += a.to_string().len();
            None
        });
        let (_, _, found, _) = completed(&relay).await;
        assert_eq!(*given.lock().unwrap(), MOST_BYTES + over);
        assert_eq!(found.len(), over, "{found:?}");
    }
}

#[tokio::test]
async fn a_history_without_its_start_or_with_an_unreadable_member_is_not_whole() {
    let without = room(20)[1..].to_vec();
    let mut unreadable = room(20);
    unreadable[7] = json!({ "event_id": "$e7", "type": "m.room.member",
        "state_key": "@carol:relay.example", "content": {} });
    let mut last = room(20);
    last[23] = json!({ "event_id": "$e23", "type": "m.room.member", "state_key": PEER,
        "content": { "membership": "synthetic" } });
    for all in [without, unreadable, last] {
        let verdict = checked(&Relay::new(all)).await;
        assert!(matches!(verdict, Verdict::NotWhole(_)), "{verdict:?}");
    }
    let empty = Relay::bent(room(3), |_, _, a| {
        *a = json!({ "chunk": [], "end": "t9" });
        None
    });
    assert!(matches!(checked(&empty).await, Verdict::NotWhole(_)));
}

/// Among the newest 500 events a message is found, and beyond them it is not, though the relay
/// puts more on a page than it was asked for.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_look_for_a_sent_message_ends_after_500_events() {
    for a_page in [50, 70] {
        for (at, found) in [(0, true), (499, true), (500, false)] {
            let relay = Relay::bent(room(1), move |nth, _, answer| {
                let events = nth * a_page..(nth + 1) * a_page;
                let event = |n| json!({ "event_id": format!("$n{n}"), "type": "m.room.encrypted", "sender": OWN, "room_id": ROOM, "content": {} });
                let events: Vec<Value> = events.map(event).collect();
                *answer = json!({ "chunk": events, "end": format!("p{nth}") });
                None
            });
            let id = format!("$n{at}");
            let is = |e: &Value| e["event_id"] == *id;
            assert_eq!(
                has_own(&relay, OWN, ROOM, is).await,
                Some(found),
                "{a_page} {at}"
            );
            assert!(relay.asked.lock().unwrap().len() <= 500usize.div_ceil(a_page));
        }
    }
}
