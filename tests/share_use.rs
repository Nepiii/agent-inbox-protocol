//! Decision 017, "Connecting", on a real relay with the program's own inbox on both sides.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use agent_inbox::pairing::PairingState;
use agent_inbox::share::{
    acts::{Act, Done, LinkNews},
    attempt::{self, Over, State, Unfit},
    connect::{Kind, Question},
    record::{Entered, Look},
    talk::Agreed,
    Choice, Link,
};
use agent_inbox::{owner::Channel, transport::Method};
use common::*;
use time::{Duration, OffsetDateTime};

/// Sam shares a synthetic folder, and has the link for it.
async fn share(sam: &Party, project: &str, whom: &str) -> Link {
    let now = OffsetDateTime::now_utc();
    let inbox = sam.dir.file_name().unwrap().to_str().unwrap();
    let folder = scratch(&format!("use-{project}-{inbox}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
    let until = now + Duration::days(20);
    let invites = vec![format!("synthetic-{project}")];
    let act = Act::AddGuests { invites, until };
    sam.agent.share(act, now).await.unwrap();
    let staged = agent_inbox::share::copy::stage(&folder, &Choice::ReadmeAndDocs, &sam.dir);
    let staged = staged.unwrap();
    let act = Act::Share {
        agreed: Agreed {
            project: project.into(),
            folder: format!("/synthetic/{project}"),
            whom: whom.into(),
            from: "Sam R".into(),
            connected: false,
            digest: staged.snapshot.digest().to_owned(),
            revision: staged.revision,
            until,
        },
        bound: None,
        relay: agent_inbox::relay::Origin::parse(&sam.account.base).unwrap(),
    };
    match sam.agent.share(act, now).await.unwrap() {
        Done::Link { link, .. } => *link,
        other => panic!("{other:?}"),
    }
}

async fn use_link(ana: &mut Party, link: &Link) -> Result<String, Unfit> {
    let now = OffsetDateTime::now_utc();
    let question = Question::ask("Can a refund be partial?", now).unwrap();
    let relay = link.relay().to_owned();
    let used = ana
        .agent
        .use_link(link, &relay, link.project(), Some(&question), now)
        .await;
    used.unwrap()
}

async fn act(of: &mut Party, act: Act) -> Done {
    let now = OffsetDateTime::now_utc();
    Channel::share(&mut of.agent, act, now).await.unwrap()
}

async fn state(ana: &Party, id: &str) -> State {
    let all = ana.agent.attempts().await.unwrap();
    all.get(id).unwrap().state().clone()
}

/// Sam types the digits Ana was shown.
async fn digits(sam: &mut Party, project: &str, ana: &Party, id: &str) -> Entered {
    let now = OffsetDateTime::now_utc();
    let act = Act::Digits {
        project: project.into(),
        whom: None,
    };
    let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, now).await.unwrap() else {
        panic!("no digits to type");
    };
    let typed = ana.agent.attempts().await.unwrap();
    let typed = typed.get(id).unwrap().digits().expect("shown to Ana");
    let act = Act::Enter {
        shown: Box::new(shown),
        typed,
    };
    match Channel::share(&mut sam.agent, act, now).await.unwrap() {
        Done::Entered(_, entered) => entered,
        other => panic!("{other:?}"),
    }
}

fn count(of: &Party, method: Method, part: &str) -> usize {
    let calls = of.tap.calls();
    let fits = |c: &&Call| c.method == method && c.path.contains(part);
    calls.iter().filter(fits).count()
}

async fn restart(of: Party) -> Party {
    let Party {
        account,
        tap,
        agent,
        dir,
    } = of;
    drop(agent);
    let agent = open(&account, &tap, &dir).await;
    Party {
        account,
        tap,
        agent,
        dir,
    }
}

/// The two connect: Ana's request, Sam's four digits, one room, and both say connected only
/// when it is true. Then a second project, a restart between, and Ana's own end of the first.
#[tokio::test(flavor = "multi_thread")]
async fn two_inboxes_connect_and_a_second_project_goes_under_the_same_contact() {
    let mut sam = party("use", "sam").await;
    let mut ana = party("use", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    assert_eq!(
        use_link(&mut sam, &link).await,
        Err(Unfit::Own),
        "nobody uses their own"
    );
    // Her own identity was signed when her inbox was made; the request signs nothing.
    let signed = count(&ana, Method::Post, "/signatures/upload");
    let id = use_link(&mut ana, &link).await.unwrap();
    assert_eq!(state(&ana, &id).await, State::Sent {});
    assert_eq!(count(&ana, Method::Post, "/signatures/upload"), signed);
    assert_eq!(use_link(&mut ana, &link).await, Err(Unfit::Here));

    sam.agent.sync_once(0).await.unwrap();
    let mut ana = restart(ana).await;
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    let Entered::Matched { question, .. } = entered else {
        panic!("{entered:?}");
    };
    assert_eq!(question.unwrap().text(), "Can a refund be partial?");
    ana.agent.sync_once(0).await.unwrap();
    assert!(matches!(state(&ana, &id).await, State::Connected { .. }));
    let news = Channel::link_news(&mut ana.agent);
    let accepted = LinkNews::Accepted {
        project: "payments-api".into(),
        from: "Sam R".into(),
    };
    let joined = |project: &str, known| LinkNews::Joined {
        project: project.into(),
        name: "sam-r".into(),
        known,
    };
    assert_eq!(news, [accepted.clone(), joined("payments-api", false)]);
    sam.agent.sync_once(0).await.unwrap();
    let connected = |n: &LinkNews| matches!(n, LinkNews::Connected { known: false, .. });
    assert!(Channel::link_news(&mut sam.agent).iter().any(connected));
    let room = sam.agent.pairing_room("pairing-0001").unwrap().to_owned();
    assert_eq!(ana.agent.pairing_room("pairing-0001"), Some(&*room));

    let more = share(&sam, "design-notes", "ana-m").await;
    let relay = more.relay();
    let now = OffsetDateTime::now_utc();
    let under = ana.agent.link_fits(&more, relay, now);
    assert_eq!(under, Ok(Some("sam-r".into())));
    let second = use_link(&mut ana, &more).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let entered = digits(&mut sam, "design-notes", &ana, &second).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let mut ana = restart(ana).await;
    ana.agent.sync_once(0).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let news = Channel::link_news(&mut ana.agent);
    assert_eq!(news.last(), Some(&joined("design-notes", true)));

    // Ana ends the first by herself: nothing is sent, and the second stays.
    let Done::List { live, mine, .. } = act(&mut ana, Act::List).await else {
        panic!("no list");
    };
    let named: Vec<_> = mine.iter().map(|l| (&*l.project, &*l.name)).collect();
    assert!(live.is_empty() && mine.iter().all(|l| l.connected));
    assert_eq!(
        named,
        [("payments-api", "sam-r"), ("design-notes", "sam-r")]
    );
    let before = ana.tap.calls().len();
    let stop = |whom: Option<&str>| Act::Stop {
        project: "Payments-API".into(),
        whom: whom.map(str::to_owned),
    };
    assert!(matches!(
        act(&mut ana, stop(Some("bo"))).await,
        Done::Refused(_)
    ));
    let Done::Mine(asked) = act(&mut ana, stop(None)).await else {
        panic!("not asked");
    };
    let attempt::Done::Leaving(line) = *asked else {
        panic!("{asked:?}");
    };
    assert_eq!(line.id, id);
    let leave = || Act::Mine(attempt::Act::Leave(id.clone()));
    let Done::Mine(done) = act(&mut ana, leave()).await else {
        panic!("no answer");
    };
    assert!(matches!(*done, attempt::Done::Left(_)));
    let Done::Mine(done) = act(&mut ana, leave()).await else {
        panic!("no answer");
    };
    assert!(matches!(*done, attempt::Done::None));
    assert_eq!(ana.tap.calls().len(), before);
    let state = |id: &str| ana.agent.pairing_state(id).cloned();
    assert_eq!(state("pairing-0001"), Some(PairingState::Revoked));
    assert_eq!(state("pairing-0002"), Some(PairingState::Active));
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 2);
}

/// The link was used by somebody else first: the one refusal, told until it was seen.
#[tokio::test(flavor = "multi_thread")]
async fn who_comes_second_is_refused_and_told() {
    let mut sam = party("second", "sam").await;
    let mut ana = party("second", "ana").await;
    let mut bo = party("second", "bo").await;
    let link = share(&sam, "payments-api", "ana").await;
    let first = use_link(&mut bo, &link).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let entered = digits(&mut sam, "payments-api", &bo, &first).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let id = use_link(&mut ana, &link).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    ana.agent.sync_once(0).await.unwrap();
    let over = State::Over {
        why: Over::Refused,
        told: false,
    };
    assert_eq!(state(&ana, &id).await, over);
    let mut ana = restart(ana).await;
    let news = Channel::link_news(&mut ana.agent);
    let [LinkNews::NotConnected(row)] = &news[..] else {
        panic!("{news:?}");
    };
    let now = OffsetDateTime::now_utc();
    ana.agent
        .share(Act::Heard(row.id.clone()), now)
        .await
        .unwrap();
    let mut ana = restart(ana).await;
    assert!(Channel::link_news(&mut ana.agent).is_empty());
    assert_eq!(ana.agent.pairing_state("pairing-0001"), None);
}

/// The relay does not take the request at first: no digits until it has, and the same request
/// then. A sending whose answer was lost is only a repeat to Sam.
#[tokio::test(flavor = "multi_thread")]
async fn digits_are_shown_only_when_the_relay_has_the_request() {
    let mut sam = party("late", "sam").await;
    let mut ana = party("late", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    ana.tap.interrupt(Some("/sendToDevice/"));
    let id = use_link(&mut ana, &link).await.unwrap();
    assert_eq!(state(&ana, &id).await, State::Saved {});
    let all = ana.agent.attempts().await.unwrap();
    let saved = all.get(&id).unwrap();
    assert!(saved.digits().is_none());
    let request = saved.request(OffsetDateTime::now_utc()).unwrap();
    ana.tap.interrupt(None);
    let mut ana = restart(ana).await;
    ana.agent.sync_once(0).await.unwrap();
    assert_eq!(state(&ana, &id).await, State::Sent {});
    let news = Channel::link_news(&mut ana.agent);
    assert!(matches!(&news[..], [LinkNews::Sent(line)] if line.digits.is_some()));
    let all = ana.agent.attempts().await.unwrap();
    let again = all.get(&id).unwrap().request(OffsetDateTime::now_utc());
    assert!(again == Some(request));
    // Not again before its pause is over.
    let sent = count(&ana, Method::Put, Kind::Connect.label());
    ana.agent.sync_once(0).await.unwrap();
    assert_eq!(count(&ana, Method::Put, Kind::Connect.label()), sent);
    sam.agent.sync_once(0).await.unwrap();
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
}

/// Sam's digits matched and Sam's inbox made the room. Ana's inbox has not heard of it.
async fn matched(test: &str) -> (Party, Party, String) {
    let mut sam = party(test, "sam").await;
    let mut ana = party(test, "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let id = use_link(&mut ana, &link).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    (sam, ana, id)
}

/// Whatever fails on the way into the room, also with a restart: she says connected only at
/// its end, once, with one pairing, and Sam then too.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_at_any_step_into_the_room_goes_on_with_the_same_one() {
    let (mut sam, mut ana, id) = matched("steps").await;
    for step in ["/join", "/state", "/keys/query", "/signatures/upload"] {
        ana.tap.interrupt(Some(step));
        let _ = ana.agent.sync_once(0).await;
        ana.tap.interrupt(None);
        assert!(
            !matches!(state(&ana, &id).await, State::Connected { .. }),
            "{step}"
        );
        assert_eq!(ana.agent.pairing_state("pairing-0001"), None);
        ana = restart(ana).await;
    }
    ana.agent.sync_once(0).await.unwrap();
    assert!(matches!(state(&ana, &id).await, State::Connected { .. }));
    let ana = restart(ana).await;
    let active = Some(&PairingState::Active);
    assert_eq!(ana.agent.pairing_state("pairing-0001"), active);
    assert_eq!(ana.agent.pairing_state("pairing-0002"), None);
    sam.agent.sync_once(0).await.unwrap();
    assert_eq!(sam.agent.pairing_state("pairing-0001"), active);
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 1);
}

/// A room with somebody else in it, one that is not encrypted, or one that somebody else
/// made, is not Sam's room for the two: she is not connected, and told.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_is_not_for_the_two_connects_nobody() {
    let run = |what: &'static str| async move {
        let (sam, mut ana, id) = matched(what).await;
        if what == "stranger" {
            let bo = party(what, "bo").await;
            let shares = sam.agent.shares().await.unwrap();
            let room = shares.all()[0]
                .setup()
                .unwrap()
                .step()
                .room()
                .unwrap()
                .to_owned();
            let room = room.replace('!', "%21").replace(':', "%3A");
            let path = format!("/_matrix/client/v3/rooms/{room}/invite");
            let who = serde_json::json!({ "user_id": bo.account.user_id });
            sam.tap.raw(Method::Post, &path, Some(who)).await.unwrap();
        } else {
            ana.tap.rewrite(move |path, answer| {
                if !path.ends_with("/state") {
                    return;
                }
                for event in answer.as_array_mut().into_iter().flatten() {
                    if what == "plain" && event["type"] == "m.room.encryption" {
                        event["type"] = "org.example.none".into();
                    }
                    if what == "other" && event["type"] == "m.room.create" {
                        event["sender"] = "@bo:relay.example.org".into();
                    }
                }
            });
        }
        ana.agent.sync_once(0).await.unwrap();
        let over = State::Over {
            why: Over::Changed,
            told: false,
        };
        assert_eq!(state(&ana, &id).await, over, "{what}");
        assert_eq!(ana.agent.pairing_state("pairing-0001"), None, "{what}");
        let news = Channel::link_news(&mut ana.agent);
        assert!(matches!(news.last(), Some(LinkNews::NotConnected(_))));
    };
    tokio::join!(run("stranger"), run("plain"), run("other"));
}

/// Sam's account shows another device by the time Ana uses the link, or before she is in the
/// room: nothing is sent, or nothing is signed; the request is over, and told.
#[tokio::test(flavor = "multi_thread")]
async fn an_owner_with_another_device_by_then_is_not_connected() {
    let early = async {
        let sam = party("device", "sam").await;
        let mut ana = party("device", "ana").await;
        let link = share(&sam, "payments-api", "ana").await;
        let second = login_second_device(&sam.account, "SECONDDEVICE").await;
        let _second = RawDevice::new(second).await;
        let id = use_link(&mut ana, &link).await.unwrap();
        assert!(matches!(
            state(&ana, &id).await,
            State::Over {
                why: Over::Changed,
                ..
            }
        ));
        assert_eq!(count(&ana, Method::Put, "/sendToDevice/"), 0);
    };
    let late = async {
        let (sam, mut ana, id) = matched("devlate").await;
        let second = login_second_device(&sam.account, "SECONDDEVICE").await;
        let _second = RawDevice::new(second).await;
        let signed = count(&ana, Method::Post, "/signatures/upload");
        let _ = ana.agent.sync_once(0).await;
        assert!(!matches!(state(&ana, &id).await, State::Connected { .. }));
        assert_eq!(count(&ana, Method::Post, "/signatures/upload"), signed);
        assert_eq!(ana.agent.pairing_state("pairing-0001"), None);
    };
    tokio::join!(early, late);
}

/// A second project that comes to nothing leaves the first and the account as they were; and
/// ending the contact ends all that came by links from that person, waiting or connected.
#[tokio::test(flavor = "multi_thread")]
async fn what_fails_later_leaves_the_first_project_and_revoke_ends_them_all() {
    let (mut sam, mut ana, first) = matched("first").await;
    ana.agent.sync_once(0).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let mut bo = party("first", "bo").await;
    let link = share(&sam, "design-notes", "ana-m").await;
    let taken = use_link(&mut bo, &link).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    let entered = digits(&mut sam, "design-notes", &bo, &taken).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let second = use_link(&mut ana, &link).await.unwrap();
    sam.agent.sync_once(0).await.unwrap();
    ana.agent.sync_once(0).await.unwrap();
    assert!(matches!(
        state(&ana, &second).await,
        State::Over {
            why: Over::Refused,
            ..
        }
    ));
    let mut ana = restart(ana).await;
    let active = Some(&PairingState::Active);
    assert_eq!(ana.agent.pairing_state("pairing-0001"), active);
    assert!(matches!(state(&ana, &first).await, State::Connected { .. }));
    assert_eq!(count(&ana, Method::Post, "/register"), 0);

    let waiting = share(&sam, "third", "ana-x").await;
    let waiting = use_link(&mut ana, &waiting).await.unwrap();
    ana.agent.revoke("pairing-0001").await.unwrap();
    for id in [&first, &waiting] {
        assert!(matches!(
            state(&ana, id).await,
            State::Over {
                why: Over::Stopped,
                ..
            }
        ));
    }
    let mut ana = restart(ana).await;
    ana.agent.sync_once(0).await.unwrap();
    let revoked = Some(&PairingState::Revoked);
    assert_eq!(ana.agent.pairing_state("pairing-0001"), revoked);
    assert_eq!(ana.agent.pairing_state("pairing-0002"), None);
}

/// A link of somebody who is a contact by codes is not used: nothing is saved, asked of the
/// relay or sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_of_a_contact_by_codes_is_not_used() {
    let mut sam = party("coded", "sam").await;
    let mut ana = party("coded", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let (_, with_sam) = pair(&mut sam, &mut ana).await;
    let before = ana.tap.calls().len();
    let why = use_link(&mut ana, &link).await.unwrap_err();
    assert!(matches!(why, Unfit::Coded(_)));
    assert!(ana.agent.attempts().await.unwrap().all().is_empty());
    assert_eq!(ana.tap.calls().len(), before);
    let active = Some(&PairingState::Active);
    assert_eq!(ana.agent.pairing_state(&with_sam), active);
}
