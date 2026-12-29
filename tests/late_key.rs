//! A message that comes before its room key (specification, B6), against a local relay. Synthetic
//! accounts and content. The relay's part is played by [`common::Keys`].

mod common;

use agent_inbox::{
    agent::Received, envelope::Envelope, owner::Channel, AgentError, DropReason, PairingState,
    Parsed,
};
use common::*;
use serde_json::{json, Value};
use time::OffsetDateTime;

struct Late {
    alice: Party,
    bob: Party,
    pa: String,
    pb: String,
    keys: Keys,
}

/// Paired, and from now on Bob's inbox gets no key.
async fn late(test: &str) -> Late {
    let mut alice = party(test, "alice").await;
    let mut bob = party(test, "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let keys = Keys::held_from(&bob);
    Late {
        alice,
        bob,
        pa,
        pb,
        keys,
    }
}

impl Late {
    /// Alice sends requests with these IDs; Bob's inbox has asked the relay since.
    async fn send(&mut self, ids: &[&str]) {
        for id in ids {
            let mut request = example("request")["content"]["body"]["message"].clone();
            request["messageId"] = json!(id);
            let envelope = Envelope::request(request);
            self.alice
                .agent
                .send_unguarded(&self.pa, &envelope)
                .await
                .unwrap();
        }
    }
    async fn restart(self) -> Self {
        self.restart_with(|_| {}).await
    }
    /// Bob's program stops; its state is changed; it starts again.
    async fn restart_with(self, change: impl Fn(&mut Value)) -> Self {
        let Party {
            account,
            tap,
            agent,
            dir,
        } = self.bob;
        drop(agent);
        let path = dir.join("state.json");
        let mut state = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        change(&mut state);
        std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let agent = open(&account, &tap, &dir).await;
        let bob = Party {
            account,
            tap,
            agent,
            dir,
        };
        Self { bob, ..self }
    }
    fn state(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.bob.dir.join("state.json")).unwrap()).unwrap()
    }
    /// The messages kept for their key, on disk.
    fn kept(&self) -> Vec<Value> {
        let kept = self.state()["pairings"][&self.pb]["unread"].clone();
        serde_json::from_value(kept).unwrap_or_default()
    }
}

fn ids(received: &[Received]) -> Vec<String> {
    let id = |r: &Received| match &r.parsed {
        Parsed::Request { message, .. } => message["messageId"].as_str().unwrap().to_owned(),
        other => panic!("not a request: {other:?}"),
    };
    received.iter().map(id).collect()
}

/// Syncs until this many were received. With 0: two answers, the first of which has what was sent
/// before (the relay waits some seconds before it answers that there is nothing).
async fn sync(bob: &mut Party, want: usize) -> Vec<String> {
    let mut got = Vec::new();
    for _ in 0..if want == 0 { 2 } else { 6 } {
        got.extend(ids(&bob.agent.sync_once(150).await.unwrap()));
        if want > 0 && got.len() >= want {
            break;
        }
    }
    got
}

/// The message comes first and its key later: it is read then, once, before anything newer,
/// whatever else is in that answer. What is kept until then is the encrypted message only.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_read_when_its_key_comes() {
    let mut t = late("late-one").await;
    t.send(&["r1", "r2"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert_eq!(t.keys.count(), 1, "positive control: the key was held back");
    assert!(t.bob.agent.dropped().is_empty());
    let kept = t.kept();
    assert_eq!(kept.len(), 2);
    for one in &kept {
        let event = one["event"].as_object().unwrap();
        let fields: Vec<_> = event.keys().collect();
        let only = ["content", "event_id", "origin_server_ts", "sender", "type"];
        assert_eq!(fields, only);
        assert_eq!(event["type"], "m.room.encrypted");
    }

    // The key comes with nothing of the room, and then with a newer message of that session.
    let marks = |t: &Late| t.state()["pairings"][&t.pb]["replay_marks"].clone();
    let before = marks(&t);
    t.keys.let_go();
    let got = ids(&t.bob.agent.sync_once(150).await.unwrap());
    assert_eq!(got, ["r1", "r2"]);
    assert!(t.kept().is_empty());
    assert_ne!(marks(&t), before);
    t.send(&["r3"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, ["r3"]);
    let mut t = t.restart().await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert!(t.bob.agent.dropped().is_empty());
    assert_eq!(t.bob.agent.given_up(), 0);
}

/// The key comes in one answer with a newer message: the older ones are read first, so that no
/// mark is above them.
#[tokio::test(flavor = "multi_thread")]
async fn what_waited_is_read_before_what_is_new() {
    let mut t = late("late-order").await;
    t.send(&["r1", "r2"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    t.keys.let_go();
    t.send(&["r3"]).await;
    assert_eq!(sync(&mut t.bob, 3).await, ["r1", "r2", "r3"]);
    assert!(t.bob.agent.dropped().is_empty());
}

/// It waits over a restart. If the program stopped after the key was stored and before the
/// message was read, it is read at the next start with no news of a key at all.
#[tokio::test(flavor = "multi_thread")]
async fn it_waits_over_a_restart() {
    let mut t = late("late-restart").await;
    t.send(&["r1"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    let mut t = t.restart().await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    let waiting = t.state();
    t.keys.let_go();
    assert_eq!(sync(&mut t.bob, 1).await, ["r1"]);
    // As it was on disk before that answer; the library's store has the key.
    let mut t = t.restart_with(|state| *state = waiting.clone()).await;
    t.keys.hold();
    let got = ids(&t.bob.agent.sync_once(0).await.unwrap());
    assert_eq!(got, ["r1"]);
    // Taken in, but its place among the kept is from before (as in a share, where the record is
    // written first): found out by its mark, not read again.
    let marked = t.state();
    let pb = t.pb.clone();
    let mut t = t
        .restart_with(|state| {
            *state = marked.clone();
            state["pairings"][&pb]["unread"] = waiting["pairings"][&pb]["unread"].clone();
        })
        .await;
    assert_eq!(t.kept().len(), 1);
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert_eq!(t.bob.agent.dropped(), [DropReason::Replayed]);
    assert!(t.kept().is_empty());
}

/// The state cannot be written when the message is kept, or when it is read: the inbox stops,
/// and goes on from what is on disk. Nothing is lost by it and nothing is read twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_neither_loses_nor_doubles_it() {
    let mut t = late("late-write").await;
    t.send(&["r1"]).await;
    for reading in [false, true] {
        if reading {
            assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
            assert_eq!(t.kept().len(), 1);
            t.keys.let_go();
        }
        let before = t.state();
        let obstacle = t.bob.dir.join("state.json.tmp");
        std::fs::create_dir(&obstacle).unwrap();
        let failed = t.bob.agent.sync_once(300).await;
        assert!(matches!(failed, Err(AgentError::State(_))), "{failed:?}");
        assert_eq!(t.state(), before);
        std::fs::remove_dir(&obstacle).unwrap();
        t = t.restart().await;
    }
    assert_eq!(sync(&mut t.bob, 1).await, ["r1"]);
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert!(t.kept().is_empty());
}

/// Bob's program starts again with a message that was kept for so many seconds. When its hour ends.
async fn aged(t: Late, seconds: i64) -> (Late, OffsetDateTime) {
    let pb = t.pb.clone();
    let since = OffsetDateTime::now_utc().unix_timestamp() - seconds;
    let change = |state: &mut Value| {
        for one in state["pairings"][&pb]["unread"].as_array_mut().unwrap() {
            one["since"] = json!(since);
        }
    };
    let ends = OffsetDateTime::from_unix_timestamp(since + 3600).unwrap();
    (t.restart_with(change).await, ends)
}

/// The same, shortly before its hour ends, with the message seen to be kept still. How long a start
/// takes is not known here: when it took too long, once more, as it was on disk, with more time.
/// `asks`: one round is made as well, which has to fail, and nothing is given up by it.
async fn about_to_end(mut t: Late, asks: bool) -> (Late, OffsetDateTime) {
    let waiting = t.state();
    for lead in [15, 45, 135, 405] {
        let before = waiting.clone();
        t = t.restart_with(|state| *state = before.clone()).await;
        let (mut again, ends) = aged(t, 3600 - lead).await;
        let failed = !asks || again.bob.agent.sync_once(0).await.is_err();
        assert!(failed, "the relay was away, or the room was held");
        let seen = (again.kept().len(), asks && again.bob.agent.given_up() > 0);
        if OffsetDateTime::now_utc() < ends {
            assert_eq!(seen, (1, false), "kept, and not given up, within its hour");
            return (again, ends);
        }
        t = again;
    }
    panic!("no start of the program within several minutes");
}

/// Until this moment has come.
async fn until(moment: OffsetDateTime) {
    while OffsetDateTime::now_utc() < moment {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// Within the hour the key is in time. After it the message is not tried any more, also if the
/// first answer after a start has the key: it is gone from the disk before the relay is asked.
/// The exact second is tested beside the rule, in `unread.rs`.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_not_read_after_the_hour() {
    let kept = |name: String| async move {
        let mut t = late(&name).await;
        t.send(&["r1"]).await;
        t.bob.agent.sync_once(0).await.unwrap();
        assert_eq!(t.kept().len(), 1);
        t
    };
    // The key comes, and one answer of the relay: how many were read, and how many given up.
    let key_comes = |mut t: Late| async move {
        t.keys.let_go();
        let got = ids(&t.bob.agent.sync_once(0).await.unwrap());
        assert!(t.kept().is_empty());
        (got.len(), t.bob.agent.given_up())
    };
    let one = |seconds: i64, want: (usize, usize)| async move {
        let (t, _) = aged(kept(format!("late-hour-{seconds}")).await, seconds).await;
        assert_eq!(t.kept().len(), want.0, "{seconds}");
        assert_eq!(key_comes(t).await, want, "{seconds}");
    };
    // The hour ends while the program runs, and only then the key comes.
    let ends_first = async {
        let (t, ends) = about_to_end(kept("late-hour-ends".into()).await, false).await;
        until(ends).await;
        assert_eq!(key_comes(t).await, (0, 1));
    };
    // The key comes near the end. The two times are around the whole round, not at the try itself: if
    // the end lies between them, either is right. Outside, only one is.
    let near = async {
        let (t, ends) = aged(kept("late-hour-near".into()).await, 3590).await;
        let before = OffsetDateTime::now_utc();
        let got = key_comes(t).await;
        let after = OffsetDateTime::now_utc();
        match got {
            (1, 0) => assert!(before < ends, "read after its hour"),
            (0, 1) => assert!(after >= ends, "given up within its hour"),
            _ => panic!("{got:?}"),
        }
    };
    let far = async { tokio::join!(one(1800, (1, 0)), one(3600, (0, 1)), one(7200, (0, 1))) };
    tokio::join!(far, ends_first, near);
}

/// The hour ends while the relay cannot be reached, or while everything waits for a room's
/// history: the message goes then, at the loop's next turn, and the owner is told. Not before.
#[tokio::test(flavor = "multi_thread")]
async fn the_hour_ends_without_the_relay_too() {
    let one = |held: bool| async move {
        let mut t = late(&format!("late-away-{held}")).await;
        t.send(&["r1"]).await;
        t.bob.agent.sync_once(0).await.unwrap();
        if held {
            hold_back(&mut t).await;
        } else {
            t.bob.tap.interrupt(Some("/sync"));
        }
        let (mut t, ends) = about_to_end(t, true).await;
        until(ends).await;
        assert!(t.bob.agent.sync_once(0).await.is_err());
        assert_eq!((t.bob.agent.given_up(), t.kept().len()), (1, 0));
    };
    tokio::join!(one(false), one(true));
}

/// Another message comes, the relay says that it left out others before it, and does not give
/// them when asked: nothing is taken in.
async fn hold_back(t: &mut Late) {
    t.send(&["r2"]).await;
    let keys = t.keys.clone();
    t.bob.tap.interrupt(Some("/messages"));
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            keys.pass(answer);
            let rooms = answer["rooms"]["join"].as_object_mut();
            for room in rooms.into_iter().flat_map(|r| r.values_mut()) {
                room["timeline"]["limited"] = json!(true);
            }
        }
    });
}

/// Everything waits for a room's history. Once that is there, what was kept is read.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_read_after_a_hold() {
    let mut t = late("late-held").await;
    t.send(&["r1"]).await;
    t.bob.agent.sync_once(0).await.unwrap();
    hold_back(&mut t).await;
    assert!(t.bob.agent.sync_once(0).await.is_err());
    assert_eq!(t.kept().len(), 1);
    t.bob.tap.interrupt(None);
    t.keys.let_go();
    let keys = t.keys.clone();
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            keys.pass(answer);
        }
    });
    let mut got = Vec::new();
    for _ in 0..3 {
        got.extend(ids(&look(&mut t.bob).await));
    }
    assert_eq!(got, ["r1", "r2"]);
}

/// Given up once, it does not begin again because the relay repeats it without a key, also after
/// a restart. If the relay gives it again when the key is here, that is a message that comes
/// then: judged as any other, and read once.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_message_does_not_begin_its_hour_again() {
    let mut t = late("late-again").await;
    t.send(&["r1"]).await;
    t.bob.agent.sync_once(0).await.unwrap();
    let since = t.kept()[0]["since"].clone();
    repeated(&t);
    t.bob.agent.sync_once(0).await.unwrap();
    assert_eq!(t.kept().len(), 1, "kept twice");
    assert_eq!(t.kept()[0]["since"], since);
    let (mut t, _) = aged(t, 3600).await;
    for again in [false, true] {
        if again {
            t = t.restart().await;
        }
        assert!(t.bob.agent.sync_once(0).await.unwrap().is_empty());
        assert!(t.kept().is_empty(), "its hour began again");
        assert_eq!(t.bob.agent.given_up(), usize::from(!again));
    }
    t.keys.let_go();
    let got = ids(&t.bob.agent.sync_once(0).await.unwrap());
    assert_eq!(got, ["r1"], "it came again, with its key there");
    assert!(t.bob.agent.sync_once(0).await.unwrap().is_empty());
    assert_eq!(t.bob.agent.dropped(), [DropReason::Replayed]);
}

/// The owner is told at once, and of more only later. What is still to be told is on disk: a
/// quit in between does not lose it.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_still_to_be_told_is_told_after_a_restart() {
    let mut t = late("late-told").await;
    let names: Vec<String> = (0..17).map(|n| format!("r{n}")).collect();
    t.send(&names.iter().map(String::as_str).collect::<Vec<_>>())
        .await;
    t.bob.agent.sync_once(0).await.unwrap();
    assert_eq!(t.bob.agent.given_up(), 1);
    t.send(&["r17", "r18"]).await;
    t.bob.agent.sync_once(0).await.unwrap();
    assert_eq!(t.bob.agent.given_up(), 0, "told again at once");
    let mut t = t.restart().await;
    assert_eq!(t.bob.agent.given_up(), 2);
    let mut t = t.restart().await;
    assert_eq!(t.bob.agent.given_up(), 0, "told twice");
}

/// The limits in bytes for one contact, and in bytes and messages for all: what does not fit is
/// given up, and what is kept stays.
#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_fit_is_given_up() {
    const KIB: u64 = 1024;
    // So many kept already for this contact and for another, of so many bytes each.
    let one = |name: &'static str, here: (u64, u64), other: (u64, u64), fits: bool| async move {
        let mut t = late(&format!("late-full-{name}")).await;
        t.send(&["r1"]).await;
        t.bob.agent.sync_once(0).await.unwrap();
        let pb = t.pb.clone();
        let mut t = t
            .restart_with(|state| {
                let first = state["pairings"][&pb]["unread"][0].clone();
                let many = |who: &str, (count, bytes): (u64, u64)| -> Value {
                    let one = |n| {
                        let mut one = first.clone();
                        one["digest"] = json!(format!("synthetic {who} {n}"));
                        one["bytes"] = json!(bytes);
                        one
                    };
                    (0..count).map(one).collect()
                };
                let mut another = state["pairings"][&pb].clone();
                another["id"] = json!("pairing-9999");
                another["room_id"] = json!("!synthetic:relay.example");
                another["covered"]["room_id"] = another["room_id"].clone();
                another["unread"] = many("other", other);
                state["pairings"][&pb]["unread"] = many("here", here);
                state["pairings"]["pairing-9999"] = another;
            })
            .await;
        // Not tried in between: the answer has the new message, and the count is of before.
        t.send(&["r2"]).await;
        t.bob.agent.sync_once(0).await.unwrap();
        let kept = t.kept().len() as u64;
        assert_eq!(kept, here.0 + u64::from(fits), "{name}");
        assert_eq!(t.bob.agent.given_up(), usize::from(!fits), "{name}");
    };
    tokio::join!(
        one("fits", (1, 500 * KIB), (1, KIB), true),
        one("bytes", (1, 512 * KIB - 100), (0, 0), false),
        one("count", (16, 1), (0, 0), false),
        one("all-fit", (0, 0), (63, 1), true),
        one("all-count", (0, 0), (64, 1), false),
        one("all-bytes", (0, 0), (4, 512 * KIB - 25), false),
    );
}

/// A message is judged late as it would have been on time, whatever the relay changes about it.
#[tokio::test(flavor = "multi_thread")]
async fn late_or_on_time_the_judgment_is_the_same() {
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 10] = [
        ("nothing", |_| {}),
        ("no-optional", |e| {
            let content = e["content"].as_object_mut().unwrap();
            content.remove("sender_key");
            content.remove("device_id");
        }),
        ("sender-key", |e| e["content"]["sender_key"] = json!("AAAA")),
        ("no-key-text", |e| e["content"]["sender_key"] = json!([1])),
        ("device", |e| e["content"]["device_id"] = json!("OTHER")),
        ("relation", |e| {
            e["content"]["m.relates_to"] = json!({"rel_type": "m.thread", "event_id": "$other"})
        }),
        ("id-and-time", |e| {
            e["event_id"] = json!("$other");
            e["origin_server_ts"] = json!(1);
        }),
        ("ciphertext", |e| {
            let text = e["content"]["ciphertext"].as_str().unwrap().to_owned();
            let at = text.len() / 2;
            let other = if text.as_bytes()[at] == b'A' {
                "B"
            } else {
                "A"
            };
            e["content"]["ciphertext"] = json!([&text[..at], other, &text[at + 1..]].concat());
        }),
        ("session", |e| e["content"]["session_id"] = json!("AAAA")),
        ("sender", |e| e["sender"] = json!("@other:relay.example")),
    ];
    let local = tokio::task::LocalSet::new();
    let mut cases = tokio::task::JoinSet::new();
    for (name, change) in changes {
        cases.spawn_local_on(
            async move {
                let judged = |is_late: bool| async move {
                    let mut t = late(&format!("late-same-{name}-{is_late}")).await;
                    let keys = t.keys.clone();
                    if !is_late {
                        keys.let_go();
                    }
                    t.bob.tap.rewrite(move |path, answer| {
                        if !path.contains("/sync") {
                            return;
                        }
                        keys.pass(answer);
                        let rooms = answer["rooms"]["join"].as_object_mut();
                        for room in rooms.into_iter().flat_map(|r| r.values_mut()) {
                            for event in room["timeline"]["events"].as_array_mut().unwrap() {
                                if event["type"] == "m.room.encrypted" {
                                    change(event);
                                }
                            }
                        }
                    });
                    t.send(&["r1"]).await;
                    let mut got = t.bob.agent.sync_once(0).await.unwrap();
                    if is_late {
                        assert!(got.is_empty());
                        assert_eq!(t.keys.count(), 1, "positive control: the key came late");
                        t.keys.let_go();
                        got = t.bob.agent.sync_once(0).await.unwrap();
                    }
                    (ids(&got), t.bob.agent.dropped(), t.kept().len())
                };
                let (on_time, late) = tokio::join!(judged(false), judged(true));
                assert_eq!(on_time, late, "{name}");
                (name, on_time.0.len())
            },
            &local,
        );
    }
    let mut read: Vec<&str> = Vec::new();
    while let Some(done) = local.run_until(cases.join_next()).await {
        let (name, count) = done.unwrap();
        read.extend((count == 1).then_some(name));
    }
    assert!(read.contains(&"nothing") && read.contains(&"no-optional"));
    for refused in ["ciphertext", "session", "sender", "no-key-text"] {
        assert!(!read.contains(&refused), "{refused} was read");
    }
}

/// The message's own time runs out while it waits. The key opens it, and it is refused as
/// expired, as if it had come then: being kept for longer adds nothing to its validity.
#[tokio::test(flavor = "multi_thread")]
async fn its_own_time_runs_out_while_it_waits() {
    use agent_inbox::inbox::{Handled, MarkerStore, MemoryFacts, Responder, RuleTable};
    use time::format_description::well_known::Rfc3339;
    let mut t = late("late-expired").await;
    let mut request = example("request")["content"]["body"]["message"].clone();
    let now = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap();
    let extension = request["metadata"].as_object_mut().unwrap();
    let times = extension.values_mut().find(|v| v["expiresAt"].is_string());
    let times = times.unwrap();
    times["createdAt"] = json!(now.format(&Rfc3339).unwrap());
    let ends = now + time::Duration::seconds(3);
    times["expiresAt"] = json!(ends.format(&Rfc3339).unwrap());
    let envelope = Envelope::request(request);
    let sent = t.alice.agent.send_unguarded(&t.pa, &envelope).await;
    sent.unwrap();
    t.bob.agent.sync_once(0).await.unwrap();
    assert_eq!(t.kept().len(), 1);
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    t.keys.let_go();
    let got = t.bob.agent.sync_once(0).await.unwrap();
    let Parsed::Request { message, .. } = &got[0].parsed else {
        panic!("not a request");
    };
    let expires = agent_inbox::inbox::expiry_of(message).unwrap();
    assert_eq!(expires, ends);
    assert!(expires <= OffsetDateTime::now_utc());
    // What the inbox does with it: refused at step 2, before any rule is looked up.
    let mut markers = MarkerStore::create(&t.bob.dir.join("synthetic-markers.json")).unwrap();
    let (facts, rules) = (MemoryFacts::default(), RuleTable::default());
    let mut inbox = Responder {
        facts: &facts,
        rules: &rules,
        markers: &mut markers,
    };
    let (handled, reached, no_rule) = inbox
        .handle_admitted(&t.pb, message, OffsetDateTime::now_utc(), "synthetic")
        .unwrap();
    assert!(matches!(handled, Handled::Refuse));
    assert!(reached.is_none() && !no_rule);
}

/// A third member, and a device that is not the pinned one any more, end the pairing: what was
/// kept goes with it, and the key that comes later opens nothing.
#[tokio::test(flavor = "multi_thread")]
async fn it_goes_with_a_pairing_that_is_suspended() {
    let one = |how: &'static str| async move {
        let mut t = late(&format!("late-stop-{how}")).await;
        t.send(&["r1"]).await;
        t.bob.agent.sync_once(0).await.unwrap();
        assert_eq!(t.kept().len(), 1);
        let room = t.state()["pairings"][&t.pb]["room_id"].clone();
        let room = room.as_str().unwrap().to_owned();
        let (alice, keys) = (t.alice.account.user_id.to_string(), t.keys.clone());
        t.bob.tap.rewrite(move |path, answer| {
            if path.contains("/sync") {
                // The key in the same answer: the end is found first.
                keys.let_go();
                keys.pass(answer);
                match how {
                    "third" => {
                        answer["rooms"]["join"][&room] = json!({"timeline": {"limited": false,
                            "events": [{"type": "m.room.member", "sender": alice,
                                "state_key": "@other:relay.example", "event_id": "$synthetic",
                                "origin_server_ts": 1, "content": {"membership": "invite"}}]}})
                    }
                    _ => answer["device_lists"] = json!({"changed": [alice], "left": []}),
                }
            } else if how == "pin" && path.contains("/keys/query") {
                answer["device_keys"] = json!({});
            }
        });
        let got = t.bob.agent.sync_once(0).await.unwrap();
        assert!(got.is_empty(), "{how}");
        let state = t.bob.agent.pairing_state(&t.pb);
        assert!(matches!(state, Some(PairingState::Suspended(_))), "{how}");
        assert!(t.kept().is_empty(), "{how}");
        t.bob.tap.clear_rewrite();
        assert!(t.bob.agent.sync_once(0).await.unwrap().is_empty());
        assert_eq!(t.bob.agent.given_up(), 0, "{how}: told of the end itself");
    };
    tokio::join!(one("third"), one("pin"));
}

/// From now on the relay gives each message that is kept once more.
fn repeated(t: &Late) {
    let room = t.state()["pairings"][&t.pb]["room_id"].clone();
    let mut events: Vec<Value> = t.kept().into_iter().map(|k| k["event"].clone()).collect();
    for event in &mut events {
        event["unsigned"] = json!({"age": 1});
    }
    let (room, keys) = (room.as_str().unwrap().to_owned(), t.keys.clone());
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            keys.pass(answer);
            answer["rooms"]["join"][&room] =
                json!({"timeline": {"events": events, "limited": false, "prev_batch": "synthetic"}});
        }
    });
}

/// No more than sixteen for one contact. One more is given up; those that are kept stay and are
/// read in their order.
#[tokio::test(flavor = "multi_thread")]
async fn no_more_than_sixteen_wait() {
    let mut t = late("late-many").await;
    let all: Vec<String> = (0..18).map(|n| format!("r{n}")).collect();
    let names: Vec<&str> = all.iter().map(String::as_str).collect();
    t.send(&names).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert_eq!(t.kept().len(), 16);
    assert_eq!(t.bob.agent.given_up(), 2, "told as one");
    // Bounded in size as well: some 1.5 KiB for one short message.
    let bytes = std::fs::metadata(t.bob.dir.join("state.json")).unwrap();
    assert!(bytes.len() < 64 * 1024, "{}", bytes.len());
    t.keys.let_go();
    assert_eq!(sync(&mut t.bob, 16).await, all[..16]);
    assert!(t.kept().is_empty());
}

/// The relay says that the sender withheld the key, and then the key comes from the sender's own
/// device after all.
#[tokio::test(flavor = "multi_thread")]
async fn a_withheld_key_may_still_come() {
    let mut t = late("late-withheld").await;
    t.send(&["r1"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    let (sender, keys) = (t.alice.account.user_id.to_string(), t.keys.clone());
    let event = t.kept()[0]["event"].clone();
    let room = t.state()["pairings"][&t.pb]["room_id"].clone();
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            answer["to_device"] = json!({"events": [{
                "type": "m.room_key.withheld",
                "sender": sender,
                "content": {
                    "algorithm": "m.megolm.v1.aes-sha2",
                    "code": "m.unverified",
                    "reason": "synthetic",
                    "room_id": room,
                    "session_id": event["content"]["session_id"],
                    "sender_key": event["content"]["sender_key"],
                },
            }]});
        }
    });
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert_eq!(t.kept().len(), 1);
    keys.let_go();
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            keys.pass(answer);
        }
    });
    assert_eq!(sync(&mut t.bob, 1).await, ["r1"]);
}

/// Another contact's messages do not wait for it. Its pairing's end ends it: the key is of no use
/// afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn it_goes_with_its_pairing_and_holds_up_nobody_else() {
    let mut t = late("late-revoked").await;
    t.send(&["r1"]).await;
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    let mut carol = party("late-revoked", "carol").await;
    t.bob.tap.clear_rewrite();
    let (pc, _) = pair(&mut carol, &mut t.bob).await;
    let mut request = example("request")["content"]["body"]["message"].clone();
    request["messageId"] = json!("c1");
    let envelope = Envelope::request(request);
    carol.agent.send_unguarded(&pc, &envelope).await.unwrap();
    assert_eq!(sync(&mut t.bob, 1).await, ["c1"]);
    assert_eq!(t.kept().len(), 1);

    t.bob.agent.revoke(&t.pb).await.unwrap();
    assert!(t.kept().is_empty());
    t.keys.let_go();
    let keys = t.keys.clone();
    t.bob.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            keys.pass(answer);
        }
    });
    // The two pair anew: another room, and nothing of the old one comes back.
    t.bob.agent.retire(&t.pb).unwrap();
    t.alice.agent.revoke(&t.pa).await.unwrap();
    let (pa, pb) = pair(&mut t.alice, &mut t.bob).await;
    (t.pa, t.pb) = (pa, pb);
    assert_eq!(sync(&mut t.bob, 0).await, [""; 0]);
    assert!(t.kept().is_empty());
    assert_eq!(t.bob.agent.given_up(), 0);
    t.send(&["r2"]).await;
    assert_eq!(sync(&mut t.bob, 1).await, ["r2"]);
}
