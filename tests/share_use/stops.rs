//! A share that ends while its two people are still being connected ("Stop before connected"):
//! the owner's account leaves the one room it had made for them, and no other.

use super::*;
use agent_inbox::share::record::Shares;

const STOP: &str = "/leave";

async fn stopped(sam: &mut Party) -> Done {
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: Some("ana".into()),
    };
    act(sam, stop).await
}

fn leaves(of: &Party) -> usize {
    count(of, Method::Post, STOP)
}

async fn owed(sam: &Party) -> usize {
    sam.agent.shares().await.unwrap().leaves().len()
}

/// The room of Sam's first share.
async fn room(sam: &Party) -> String {
    let shares = sam.agent.shares().await.unwrap();
    let setup = shares.all()[0].setup().unwrap();
    setup.step().room().unwrap().to_owned()
}

/// Who is where, by the relay's own word.
async fn rooms(of: &Party) -> Vec<String> {
    let path = "/_matrix/client/v3/joined_rooms";
    let joined = of.tap.raw(Method::Get, path, None).await.unwrap();
    let rooms = joined["joined_rooms"].as_array().unwrap().iter();
    rooms.map(|r| r.as_str().unwrap().to_owned()).collect()
}

/// What ended at her side since the last look.
fn ends(ana: &mut Party) -> Vec<(String, Over)> {
    let news = Channel::link_news(&mut ana.agent).into_iter();
    news.filter_map(|n| match n {
        LinkNews::NotConnected(row) => Some((row.project, row.why)),
        LinkNews::Ended { .. } => panic!("the contact is over"),
        _ => None,
    })
    .collect()
}

/// Sam stops before she joined, or after, when she already reads "connected". He is out of the
/// room at once. She is told once that he left, asks nothing, and keeps the account and the
/// other project of his.
async fn leaves_that_room(unclear: Option<&'static str>) {
    let joined = unclear.is_some();
    let (mut sam, mut ana, first) =
        matched(&format!("stop-leaves-{}", unclear.unwrap_or("not"))).await;
    let of_first = room(&sam).await;
    let other = share(&sam, "design-notes", "ana-m").await;
    let second = use_link(&mut ana, &other).await.unwrap();
    look(&mut sam).await;
    digits(&mut sam, "design-notes", &ana, &second).await;
    if joined {
        look(&mut ana).await;
        assert!(matches!(state(&ana, &first).await, State::Connected { .. }));
    }
    let Done::Stopped { row, .. } = stopped(&mut sam).await else {
        panic!()
    };
    assert!(row.leaves);
    assert_eq!((leaves(&sam), owed(&sam).await), (1, 0));
    assert!(!rooms(&sam).await.contains(&of_first));

    if let Some(unclear) = unclear {
        // She hears that somebody left, and gets no clear word who is there: nothing is over
        // yet, nothing goes through it, and nobody is taken for somebody else. Also after a
        // restart.
        let (own, peer) = (ana.account.user_id.clone(), sam.account.user_id.clone());
        match unclear {
            "away" => ana.tap.interrupt(Some("/state")),
            "forbidden" => ana.tap.refuse(Some(("/state", 403, "M_FORBIDDEN"))),
            "unknown" => ana.tap.refuse(Some(("/state", 404, "M_NOT_FOUND"))),
            _ => {
                let missing = if unclear == "without-her" { own } else { peer };
                ana.tap.rewrite(move |path, answer| {
                    if let Some(events) = answer.as_array_mut().filter(|_| path.ends_with("/state"))
                    {
                        events.retain(|e| e["state_key"] != missing.as_str());
                    }
                });
            }
        }
        for _ in 0..2 {
            for _ in 0..2 {
                let _ = ana.agent.sync_once(0).await;
            }
            assert!(ends(&mut ana).is_empty(), "{unclear}");
            for id in [&first, &second] {
                let is = state(&ana, id).await;
                assert!(!matches!(is, State::Over { .. }), "{unclear}: {is:?}");
            }
            ana = restart(ana).await;
        }
        ana.tap.interrupt(None);
        ana.tap.refuse(None);
        ana.tap.clear_rewrite();
    }
    let mut told = Vec::new();
    for _ in 0..3 {
        look(&mut ana).await;
        told.extend(ends(&mut ana));
        look(&mut sam).await;
    }
    let is = state(&ana, &first).await;
    if joined {
        assert_eq!(told, [("payments-api".to_owned(), Over::Left)]);
        assert!(matches!(
            is,
            State::Over {
                why: Over::Left,
                ..
            }
        ));
    } else {
        // She can't join a room she never saw, or finds nobody in it: never connected.
        assert!(!matches!(is, State::Connected { .. }), "{is:?}");
        assert!(told.iter().all(|t| t.1 == Over::Left), "{told:?}");
    }
    // The other project of the two goes on, on both sides.
    assert!(matches!(
        state(&ana, &second).await,
        State::Connected { .. }
    ));
    let shares = sam.agent.shares().await.unwrap();
    let live = shares.all().iter().find(|s| s.ended().is_none()).unwrap();
    assert!(live.setup().unwrap().ready());
    assert_eq!(
        rooms(&sam).await,
        [live.setup().unwrap().step().room().unwrap()]
    );
    assert_eq!(leaves(&sam), 1);
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 2);
    // Written down for a room that the other share has: forgotten, and not left.
    let its = live.setup().unwrap().step().room().unwrap().to_owned();
    let leave = serde_json::json!([{
        "user": sam.account.user_id, "share": "one", "operation": "one", "room": its,
        "until": "2099-01-01T00:00:00Z",
    }]);
    let mut record: serde_json::Value = serde_json::from_slice(&shares.bytes()).unwrap();
    assert!(record.get("leaves").is_none());
    record["leaves"] = leave;
    let record = Shares::read(Some(&serde_json::to_vec(&record).unwrap())).unwrap();
    sam.agent.set_shares(&record).await.unwrap();
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (1, 0));
    assert_eq!(rooms(&sam).await, [its]);
    // Nothing of an answer or a question left Sam's inbox for it.
    assert_eq!(count(&sam, Method::Put, "/send/m.room.encrypted"), 0);
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    // Until a window has shown it, it is said again.
    assert!(ends(&mut ana).iter().all(|t| t.1 == Over::Left));
    assert!(!matches!(
        state(&ana, &first).await,
        State::Connected { .. }
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_before_she_joined_leaves_that_room_only() {
    leaves_that_room(None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_she_joined_ends_that_one_connection_relay_away() {
    leaves_that_room(Some("away")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_she_joined_ends_that_one_connection_state_forbidden() {
    leaves_that_room(Some("forbidden")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_she_joined_ends_that_one_connection_state_unknown() {
    leaves_that_room(Some("unknown")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_she_joined_ends_that_one_connection_without_her() {
    leaves_that_room(Some("without-her")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_she_joined_ends_that_one_connection_without_him() {
    leaves_that_room(Some("without-him")).await;
}

/// The relay can't be reached, or refuses, or answers nothing: the end stands at once and is
/// said, the leaving stays written down, through a restart, and holds up no other share: not
/// even a new one for the same project and person.
async fn left_later(how: &str) {
    let (mut sam, mut ana, first) = matched(&format!("stop-later-{how}")).await;
    let old = room(&sam).await;
    match how {
        "cut" => sam.tap.interrupt(Some(STOP)),
        "refused" => sam.tap.refuse(Some((STOP, 403, "M_FORBIDDEN"))),
        _ => sam.tap.hang(Some(STOP)),
    }
    let began = std::time::Instant::now();
    let Done::Stopped { row, .. } = stopped(&mut sam).await else {
        panic!()
    };
    assert!(row.leaves && began.elapsed().as_secs() < 10, "{how}");
    assert_eq!((leaves(&sam), owed(&sam).await), (0, 1), "{how}");
    assert!(rooms(&sam).await.contains(&old));

    // Meanwhile the next share for her is connected, in a room of its own.
    let now = OffsetDateTime::now_utc();
    let more = Act::AddGuests {
        invites: vec!["synthetic-one-more".into()],
        until: now + Duration::days(20),
    };
    sam.agent.share(more, now).await.unwrap();
    let link = share(&sam, "payments-api", "ana").await;
    // Her inbox still waits for the first one: she gives that up.
    assert!(ana.agent.leave_link(&first).await.unwrap());
    let next = use_link(&mut ana, &link).await.unwrap();
    for _ in 0..2 {
        look(&mut sam).await;
    }
    digits(&mut sam, "payments-api", &ana, &next).await;
    for _ in 0..2 {
        look(&mut ana).await;
        look(&mut sam).await;
    }
    assert!(matches!(state(&ana, &next).await, State::Connected { .. }));
    assert_eq!((leaves(&sam), owed(&sam).await), (0, 1), "{how}");

    sam.tap.interrupt(None);
    sam.tap.refuse(None);
    sam.tap.hang(None);
    let mut sam = restart(sam).await;
    assert_eq!(leaves(&sam), 0, "not before the first answer");
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (1, 0), "{how}");
    let now = rooms(&sam).await;
    assert!(!now.contains(&old) && now.len() == 1, "{how}: {now:?}");
    look(&mut ana).await;
    look(&mut ana).await;
    assert!(matches!(state(&ana, &next).await, State::Connected { .. }));
    assert_eq!(
        sam.agent.pairing_state("pairing-0001"),
        Some(&PairingState::Active)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_is_left_later_when_the_relay_is_away() {
    left_later("cut").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_is_left_later_when_the_relay_refuses() {
    left_later("refused").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_is_left_later_when_the_relay_is_silent() {
    left_later("silent").await;
}

/// Out of the room already, as when the program stopped between the relay's answer and the
/// record: done. A relay that refuses and still lists the room is asked again. At the share's
/// end it is given up, and a room that another share has is never left.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_left_already_is_done_and_no_other_room_is_left() {
    let (mut sam, _ana, _) = matched("stop-twice").await;
    let old = room(&sam).await;
    sam.tap.interrupt(Some(STOP));
    stopped(&mut sam).await;
    sam.tap.interrupt(None);
    let pending = sam.agent.shares().await.unwrap();
    let path = |r: &str| {
        let r = r.replace('!', "%21").replace(':', "%3A");
        format!("/_matrix/client/v3/rooms/{r}/leave")
    };
    let gone = Some(serde_json::json!({}));
    sam.tap.raw(Method::Post, &path(&old), gone).await.unwrap();
    sam.tap.refuse(Some((STOP, 403, "M_FORBIDDEN")));
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert_eq!(owed(&sam).await, 0);
    sam.tap.refuse(None);

    // Another account's, and one whose day has come: forgotten, and not asked for.
    let text = String::from_utf8(pending.bytes()).unwrap();
    let user = format!("\"user\":\"{}\",\"share\"", sam.account.user_id);
    assert_eq!(text.matches(&user).count(), 1);
    let other = text.replace(&user, "\"user\":\"@bo:relay.example.org\",\"share\"");
    let until = pending.leaves()[0].until;
    for (record, at) in [(other, OffsetDateTime::now_utc()), (text, until)] {
        let shares = Shares::read(Some(record.as_bytes())).unwrap();
        sam.agent.set_shares(&shares).await.unwrap();
        let mut again = restart(sam).await;
        again
            .agent
            .set_link_clock(Some(Arc::new(move |_: &str| at)));
        look(&mut again).await;
        assert_eq!((leaves(&again), owed(&again).await), (0, 0));
        sam = again;
    }
}

/// The relay's answer to the making of the room is unknown, or it was never asked: no room is
/// written down, so none is left, looked for or made.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_room_nothing_is_left_or_looked_for() {
    let mut sam = party("stop-no-room", "sam").await;
    let mut ana = party("stop-no-room", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let id = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    sam.tap.interrupt(Some("/createRoom"));
    digits(&mut sam, "payments-api", &ana, &id).await;
    sam.tap.interrupt(None);
    let Done::Stopped { row, .. } = stopped(&mut sam).await else {
        panic!()
    };
    assert!(!row.leaves);
    let looked = count(&sam, Method::Get, "/joined_rooms");
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (0, 0));
    assert_eq!(count(&sam, Method::Get, "/joined_rooms"), looked);
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 0);
}

/// Two rooms that the relay is silent about: a stop, and each turn after it, waits for them no
/// longer than for one, takes the other one next, and the third project of the two connects
/// meanwhile. Both are left once the relay answers.
#[tokio::test(flavor = "multi_thread")]
async fn many_rooms_to_leave_hold_up_no_other_share() {
    let (mut sam, mut ana, _) = matched("stop-many").await;
    let mut last = String::new();
    for project in ["design-notes", "third"] {
        let link = share(&sam, project, &format!("ana-{}", &project[..1])).await;
        last = use_link(&mut ana, &link).await.unwrap();
        look(&mut sam).await;
        digits(&mut sam, project, &ana, &last).await;
    }
    sam.tap.hang(Some(STOP));
    for project in ["payments-api", "design-notes"] {
        let began = std::time::Instant::now();
        let act_ = Act::Stop {
            project: project.into(),
            whom: None,
        };
        act(&mut sam, act_).await;
        assert!(began.elapsed().as_millis() < 4500, "{:?}", began.elapsed());
    }
    let asked = |sam: &Party| {
        let all = sam.tap.hung.lock().unwrap().clone();
        let rooms: std::collections::BTreeSet<String> = all.iter().cloned().collect();
        (all.len(), rooms.len())
    };
    assert_eq!((asked(&sam), owed(&sam).await), ((2, 2), 2));
    look(&mut ana).await;
    look(&mut sam).await;
    look(&mut ana).await;
    let is = state(&ana, &last).await;
    assert!(matches!(is, State::Connected { .. }), "{is:?}");
    let shares = sam.agent.shares().await.unwrap();
    let live = shares.all().iter().find(|s| s.ended().is_none()).unwrap();
    assert!(live.setup().unwrap().ready());

    // After a start both are due at once: one in each turn, and not the same one.
    let mut sam = restart(sam).await;
    sam.tap.hung.lock().unwrap().clear();
    look(&mut sam).await;
    assert_eq!(asked(&sam), (1, 1));
    let began = std::time::Instant::now();
    look(&mut sam).await;
    assert_eq!(asked(&sam), (2, 2), "{:?}", began.elapsed());
    sam.tap.hang(None);
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (2, 0));
}

/// A pass that spent its time on a silent relay still forgets what is over, wherever it stands.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_over_is_forgotten_behind_a_silent_room() {
    let (mut sam, _ana, _) = matched("stop-backlog").await;
    sam.tap.hang(Some(STOP));
    stopped(&mut sam).await;
    let shares = sam.agent.shares().await.unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&shares.bytes()).unwrap();
    let owes = record["leaves"].as_array_mut().unwrap();
    let mut over = owes[0].clone();
    over["until"] = "2026-01-01T00:00:00Z".into();
    for n in 0..4 {
        over["operation"] = format!("over-{n}").into();
        owes.push(over.clone());
    }
    let record = Shares::read(Some(&serde_json::to_vec(&record).unwrap())).unwrap();
    sam.agent.set_shares(&record).await.unwrap();
    assert_eq!(owed(&sam).await, 5);
    let mut sam = restart(sam).await;
    sam.tap.hung.lock().unwrap().clear();
    look(&mut sam).await;
    assert_eq!(owed(&sam).await, 1);
    assert_eq!(sam.tap.hung.lock().unwrap().len(), 1);
}

/// Sam left two connections that Ana had joined, and the relay is silent about both. Each pass
/// of hers looks at one, not at the same one again, and the third project goes on. Both end
/// once the relay answers.
#[tokio::test(flavor = "multi_thread")]
async fn many_halted_rooms_are_looked_at_in_turn() {
    let (mut sam, mut ana, first) = matched("stop-halted").await;
    let mut ids = vec![first];
    for project in ["design-notes", "third"] {
        let link = share(&sam, project, &format!("ana-{}", &project[..1])).await;
        let id = use_link(&mut ana, &link).await.unwrap();
        look(&mut sam).await;
        digits(&mut sam, project, &ana, &id).await;
        ids.push(id);
    }
    look(&mut ana).await;
    let shares = sam.agent.shares().await.unwrap();
    let mut gone = Vec::new();
    for share in shares.all().iter().take(2) {
        let room = share.setup().unwrap().step().room().unwrap();
        let name = room.trim_start_matches('!').split(':').next().unwrap();
        gone.push(name.to_owned());
    }
    for project in ["payments-api", "design-notes"] {
        let act_ = Act::Stop {
            project: project.into(),
            whom: None,
        };
        act(&mut sam, act_).await;
    }
    assert_eq!(owed(&sam).await, 0);
    let silent = gone.clone();
    ana.tap.hang_when(move |path, _| {
        path.ends_with("/state") && silent.iter().any(|room| path.contains(room.as_str()))
    });
    look(&mut ana).await;
    // After a start both are due at once: one in each pass, and not the same one.
    let mut ana = restart(ana).await;
    ana.tap.hung.lock().unwrap().clear();
    for passes in [1, 2] {
        // One pass each, also where the first one goes to read the history.
        let _ = ana.agent.sync_once(0).await;
        let hung = ana.tap.hung.lock().unwrap().clone();
        let asked = |room: &&String| hung.iter().any(|p| p.contains(room.as_str()));
        assert_eq!(hung.len(), passes, "{hung:?}");
        assert_eq!(gone.iter().filter(asked).count(), passes, "{hung:?}");
    }
    assert!(ends(&mut ana).is_empty());
    look(&mut sam).await;
    let is = state(&ana, &ids[2]).await;
    assert!(matches!(is, State::Connected { .. }), "{is:?}");
    let shares = sam.agent.shares().await.unwrap();
    let live = shares.all().iter().find(|s| s.ended().is_none()).unwrap();
    assert!(live.setup().unwrap().ready());

    ana.tap.hang_when(|_, _| false);
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    for id in &ids[..2] {
        let is = state(&ana, id).await;
        let left = matches!(
            is,
            State::Over {
                why: Over::Left,
                ..
            }
        );
        assert!(left, "{is:?}");
    }
}

/// The end comes while the relay refuses: its list of rooms is not asked for any more. And one
/// tick before the end it still is.
#[tokio::test(flavor = "multi_thread")]
async fn at_the_end_nothing_is_asked_about_a_room_to_leave() {
    let (mut sam, _ana, _) = matched("stop-end").await;
    sam.tap.refuse(Some((STOP, 403, "M_FORBIDDEN")));
    stopped(&mut sam).await;
    let until = sam.agent.shares().await.unwrap().leaves()[0].until;
    for (at, asks) in [(until, 0), (until - Duration::nanoseconds(1), 1)] {
        sam = restart(sam).await;
        sam.agent
            .set_link_clock(Some(Arc::new(move |work: &str| match work {
                "the leaving" => at,
                _ => OffsetDateTime::now_utc(),
            })));
        let before = count(&sam, Method::Get, "/joined_rooms");
        look(&mut sam).await;
        let asked = count(&sam, Method::Get, "/joined_rooms") - before;
        assert_eq!((asked, owed(&sam).await), (asks, 1));
    }
    // At the end itself the room isn't asked to be left either: that is given up.
    sam = restart(sam).await;
    sam.agent
        .set_link_clock(Some(Arc::new(move |work: &str| match work {
            "the leaves" => until,
            _ => OffsetDateTime::now_utc(),
        })));
    let before = leaves(&sam);
    look(&mut sam).await;
    assert_eq!((leaves(&sam) - before, owed(&sam).await), (0, 0));
}

/// Two who are connected. Without a word of the relay the end stands at once, on Sam's side the
/// connection is over before anything is asked, and the leaving goes on after a restart: once,
/// from that room, with his other project for her left as it is. Then she is told.
async fn connected_leaves_later(how: &str) {
    let (mut sam, mut ana, first) = matched(&format!("stop-connected-{how}")).await;
    let other = share(&sam, "design-notes", "ana-m").await;
    let second = use_link(&mut ana, &other).await.unwrap();
    look(&mut sam).await;
    digits(&mut sam, "design-notes", &ana, &second).await;
    for _ in 0..2 {
        look(&mut ana).await;
        look(&mut sam).await;
    }
    let old = room(&sam).await;
    assert!(sam.agent.shares().await.unwrap().all()[0]
        .setup()
        .unwrap()
        .ready());
    match how {
        "cut" => sam.tap.interrupt(Some(STOP)),
        _ => sam.tap.refuse(Some((STOP, 403, "M_FORBIDDEN"))),
    }
    let Done::Stopped { row, .. } = stopped(&mut sam).await else {
        panic!()
    };
    assert!(row.leaves, "{how}");
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (0, 1), "{how}");
    look(&mut ana).await;
    assert!(ends(&mut ana).is_empty(), "{how}");
    sam.tap.interrupt(None);
    sam.tap.refuse(None);

    let mut sam = restart(sam).await;
    assert_eq!(leaves(&sam), 0, "not before the first answer");
    for _ in 0..3 {
        look(&mut sam).await;
    }
    assert_eq!((leaves(&sam), owed(&sam).await), (1, 0), "{how}");
    let now = rooms(&sam).await;
    assert!(!now.contains(&old) && now.len() == 1, "{how}: {now:?}");
    // With the very news of it, not with the next.
    look(&mut ana).await;
    let mut told = ends(&mut ana);
    assert_eq!(told, [("payments-api".to_owned(), Over::Left)], "{how}");
    for _ in 0..2 {
        look(&mut ana).await;
        told.extend(ends(&mut ana));
    }
    assert_eq!(told.len(), 1, "{how}");
    let is = state(&ana, &first).await;
    assert!(matches!(is, State::Over { .. }), "{how}: {is:?}");
    let is = state(&ana, &second).await;
    assert!(matches!(is, State::Connected { .. }), "{how}: {is:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_room_is_left_later_when_the_relay_is_away() {
    connected_leaves_later("cut").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_room_is_left_later_when_the_relay_refuses() {
    connected_leaves_later("refused").await;
}

/// At its own end a share of two who are connected leaves no room, and she is told nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_share_of_two_who_are_connected_leaves_no_room() {
    let (mut sam, mut ana, first) = matched("stop-expired").await;
    look(&mut ana).await;
    look(&mut sam).await;
    let until = sam.agent.shares().await.unwrap().all()[0].until();
    let mut shares = sam.agent.shares().await.unwrap();
    assert!(shares.expire(until));
    sam.agent.set_shares(&shares).await.unwrap();
    for _ in 0..2 {
        look(&mut sam).await;
    }
    assert_eq!((leaves(&sam), owed(&sam).await), (0, 0));
    assert_eq!(rooms(&sam).await.len(), 1);
    look(&mut ana).await;
    assert!(ends(&mut ana).is_empty());
    let is = state(&ana, &first).await;
    assert!(matches!(is, State::Connected { .. }), "{is:?}");
}

/// Sam's inbox with a stop of two who are connected, at the moment the leaving would be handed to
/// the relay: `held`, or the time it is then, by the share's end. Its room is asked to be left
/// `asks` times. Whatever it is, the stop stands on his side, also after a restart.
async fn at_the_handoff(test: &str, held: bool, at: Option<Duration>, asks: usize) -> Party {
    let (mut sam, mut ana, _) = matched(&format!("stop-handoff-{test}")).await;
    look(&mut ana).await;
    look(&mut sam).await;
    let until = sam.agent.shares().await.unwrap().all()[0].until();
    let hold = sam.agent.hold();
    sam.agent
        .set_link_clock(Some(Arc::new(move |work: &str| match (work, at) {
            ("the handoff", _) if held => {
                hold();
                OffsetDateTime::now_utc()
            }
            ("the handoff", Some(at)) => until + at,
            _ => OffsetDateTime::now_utc(),
        })));
    stopped(&mut sam).await;
    look(&mut sam).await;
    assert_eq!((leaves(&sam), owed(&sam).await), (asks, 1 - asks), "{test}");
    let sam = restart(sam).await;
    let shares = sam.agent.shares().await.unwrap();
    assert!(shares.all()[0].ended().is_some(), "{test}");
    let over = Some(&PairingState::Revoked);
    assert_eq!(sam.agent.pairing_state("pairing-0001"), over, "{test}");
    sam
}

/// A hold that comes during the work before the handoff: not asked then, and once when it is over.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_during_the_local_end_keeps_the_leaving_for_later() {
    let mut sam = at_the_handoff("held", true, None, 0).await;
    let before = leaves(&sam);
    for _ in 0..2 {
        look(&mut sam).await;
    }
    assert_eq!((leaves(&sam) - before, owed(&sam).await), (1, 0));
}

/// The same, but the share's own end has come when the hold is over: given up, and never asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_leaving_is_given_up_at_the_end_of_its_share() {
    let mut sam = at_the_handoff("held-end", true, None, 0).await;
    let until = sam.agent.shares().await.unwrap().leaves()[0].until;
    sam.agent
        .set_link_clock(Some(Arc::new(move |work: &str| match work {
            "the leaves" => until,
            _ => OffsetDateTime::now_utc(),
        })));
    let before = leaves(&sam);
    for _ in 0..2 {
        look(&mut sam).await;
    }
    assert_eq!((leaves(&sam) - before, owed(&sam).await), (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn at_the_end_of_the_share_the_leaving_is_not_handed_over() {
    at_the_handoff("end", false, Some(Duration::ZERO), 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn just_before_the_end_of_the_share_the_leaving_is_handed_over() {
    let before = Duration::nanoseconds(-1);
    at_the_handoff("before-end", false, Some(before), 1).await;
}
