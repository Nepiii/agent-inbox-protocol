//! Decision 017, "Connecting", on a real relay with the program's own inbox on both sides.
#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "share_use/answers.rs"]
mod answers;
#[path = "share_use/bells.rs"]
mod bells;
mod common;
#[path = "share_use/stop_here.rs"]
mod stop_here;
#[path = "share_use/stops.rs"]
mod stops;
#[path = "share_use/take_back.rs"]
mod take_back;

use std::sync::{Arc, Mutex};

use agent_inbox::pairing::PairingState;
use agent_inbox::share::{
    acts::{Act, Done, LinkNews},
    attempt::{self, Over, State, Unfit},
    connect::{Kind, Question},
    link::Making,
    record::{Entered, Look},
    talk::Agreed,
    Choice, Link,
};
use agent_inbox::{
    owner::{Channel, Line},
    transport::Method,
};
use common::*;
use time::{Duration, OffsetDateTime};

/// Sam shares a synthetic folder, and has the link for it.
async fn share(sam: &Party, project: &str, whom: &str) -> Link {
    share_with(sam, project, whom, None).await
}

/// The same for `contact`, whose link this inbox has used before.
async fn share_with(sam: &Party, project: &str, whom: &str, contact: Option<&Party>) -> Link {
    let bound = match contact {
        Some(contact) => {
            let pin = contact.agent.pin().await.unwrap();
            let relay = agent_inbox::relay::Origin::parse(&sam.account.base).unwrap();
            Some(Box::new(agent_inbox::share::record::Bound {
                relay: relay.base().to_string(),
                user: pin.user_id,
                device: pin.device_id,
                key: pin.device_key,
                master: pin.master_key,
            }))
        }
        None => None,
    };
    let now = OffsetDateTime::now_utc();
    let inbox = sam.dir.file_name().unwrap().to_str().unwrap();
    let folder = scratch(&format!("use-{project}-{inbox}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
    // Characters that take the most room in a message.
    let wide = format!("{}\n", "\u{1}".repeat(100)).repeat(70);
    std::fs::write(folder.join("docs/wide.md"), wide).unwrap();
    // Line n has n bytes: with it an answer can be given any size.
    let steps: String = (0..900).map(|n| format!("{}\n", "a".repeat(n))).collect();
    std::fs::write(folder.join("docs/steps.md"), steps).unwrap();
    let until = now + Duration::days(20);
    let invites = vec![format!("synthetic-{project}-{whom}")];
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
            connected: bound.is_some(),
            digest: staged.snapshot.digest().to_owned(),
            revision: staged.revision,
            until,
        },
        bound,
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
    // Nothing leaves before the first answer of the relay was taken in.
    if Line::waits_to_send(&ana.agent.line()) {
        look(ana).await;
    }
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
    assert_eq!(
        use_link(&mut ana, &link).await,
        Err(Unfit::Here { over: false })
    );

    look(&mut sam).await;
    let mut ana = restart(ana).await;
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    let Entered::Matched { question, .. } = entered else {
        panic!("{entered:?}");
    };
    assert_eq!(question.unwrap().text(), "Can a refund be partial?");
    look(&mut ana).await;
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
        asks: true,
    };
    assert_eq!(news, [accepted.clone(), joined("payments-api", false)]);
    look(&mut sam).await;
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
    look(&mut sam).await;
    let entered = digits(&mut sam, "design-notes", &ana, &second).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    look(&mut sam).await;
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
    look(&mut sam).await;
    let entered = digits(&mut sam, "payments-api", &bo, &first).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let id = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    look(&mut ana).await;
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

async fn listed(ana: &mut Party) -> Vec<attempt::Line> {
    match act(ana, Act::List).await {
        Done::List { mine, .. } => mine,
        other => panic!("{other:?}"),
    }
}

/// An answer that refuses the request leaves it as unclear as before, but the relay is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_refuses_the_request_for_now_is_not_called_away() {
    let sam = party("unclear", "sam").await;
    let mut ana = party("unclear", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    ana.tap
        .refuse(Some(("/sendToDevice/", 429, "M_LIMIT_EXCEEDED")));
    let id = use_link(&mut ana, &link).await.unwrap();
    assert_eq!(state(&ana, &id).await, State::Saved {});
    let line = listed(&mut ana).await.remove(0);
    assert!(line.unsent && !line.unreached);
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
    // No answer came. `links` says that the relay may not have it.
    let line = listed(&mut ana).await.remove(0);
    assert!(line.unsent && line.unreached && line.digits.is_none());
    let all = ana.agent.attempts().await.unwrap();
    let saved = all.get(&id).unwrap();
    assert!(saved.digits().is_none());
    let request = saved.request(OffsetDateTime::now_utc()).unwrap();
    ana.tap.interrupt(None);
    let mut ana = restart(ana).await;
    // Another opening knows only that it is not known.
    let line = listed(&mut ana).await.remove(0);
    assert!(line.unsent && !line.unreached);
    look(&mut ana).await;
    let line = listed(&mut ana).await.remove(0);
    assert!(!line.unsent && !line.unreached && line.until == link.until());
    assert_eq!(state(&ana, &id).await, State::Sent {});
    let news = Channel::link_news(&mut ana.agent);
    assert!(matches!(&news[..], [LinkNews::Sent(line)] if line.digits.is_some()));
    let all = ana.agent.attempts().await.unwrap();
    let again = all.get(&id).unwrap().request(OffsetDateTime::now_utc());
    assert!(again == Some(request));
    // Not again before its pause is over.
    let sent = count(&ana, Method::Put, Kind::Connect.label());
    look(&mut ana).await;
    assert_eq!(count(&ana, Method::Put, Kind::Connect.label()), sent);
    look(&mut sam).await;
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
}

/// Sam's digits matched and Sam's inbox made the room. Ana's inbox has not heard of it.
async fn matched(test: &str) -> (Party, Party, String) {
    let mut sam = party(test, "sam").await;
    let mut ana = party(test, "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let id = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    (sam, ana, id)
}

/// A link used before the first answer of the relay was taken in: the request, with its first
/// question, is saved and leaves right after it, once. Then the inbox loses track in the middle
/// of entering the room, just before it signs: nothing is over, and it goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_the_way_in_wait_until_something_may_leave() {
    let mut sam = party("held", "sam").await;
    let ana = party("held", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let mut ana = restart(ana).await;
    let began = ana.tap.calls().len();
    let now = OffsetDateTime::now_utc();
    let question = Question::ask("Can a refund be partial?", now).unwrap();
    let relay = link.relay().to_owned();
    let used = ana
        .agent
        .use_link(&link, &relay, link.project(), Some(&question), now);
    let id = used.await.unwrap().unwrap();
    assert_eq!(state(&ana, &id).await, State::Saved {});
    assert_eq!(leaving(&ana, began), 0);
    // The relay does not answer: still nothing.
    ana.tap.interrupt(Some("/sync"));
    assert!(ana.agent.sync_once(0).await.is_err());
    ana.tap.interrupt(None);
    assert_eq!(leaving(&ana, began), 0);
    // Held again just before a key of the owner's would be claimed.
    let (hold, held) = (ana.agent.hold(), Mutex::new(false));
    ana.agent.set_link_clock(Some(Arc::new(move |work| {
        let mut held = held.lock().unwrap();
        *held |= work == "the missing sessions";
        if *held {
            hold();
        }
        OffsetDateTime::now_utc()
    })));
    ana.agent.sync_once(0).await.unwrap();
    assert_eq!(leaving(&ana, began), 0);
    assert_eq!(state(&ana, &id).await, State::Saved {});
    ana.agent.set_link_clock(None);
    ana.agent.sync_once(0).await.unwrap();
    assert_eq!(state(&ana, &id).await, State::Sent {});
    let news = Channel::link_news(&mut ana.agent);
    let shown = |n: &LinkNews| matches!(n, LinkNews::Sent(line) if line.id == id);
    assert!(news.iter().any(shown), "{news:?}");
    assert_eq!(count(&ana, Method::Put, "/sendToDevice/"), 1);

    look(&mut sam).await;
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let signed = count(&ana, Method::Post, "/signatures/upload");
    let hold = ana.agent.hold();
    ana.agent.set_link_clock(Some(Arc::new(move |work| {
        if work == "signing" {
            hold();
        }
        OffsetDateTime::now_utc()
    })));
    let _ = ana.agent.sync_once(0).await;
    assert_eq!(count(&ana, Method::Post, "/signatures/upload"), signed);
    assert!(matches!(state(&ana, &id).await, State::Announced { .. }));
    ana.agent.set_link_clock(None);
    look(&mut ana).await;
    look(&mut ana).await;
    assert!(matches!(state(&ana, &id).await, State::Connected { .. }));
}

/// Both inboxes stop right after they wrote that something is being handed over: Sam's answer,
/// and a second question of Ana's. Opened again, neither knows, and neither may be sent again.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_being_handed_over_at_a_stop_may_have_been_sent() {
    use agent_inbox::share::{
        answer::Says,
        asking::Stands,
        decided::{Became, Bound, Handing},
    };
    let (mut sam, mut ana, id) = matched("handed").await;
    look(&mut ana).await;
    look(&mut sam).await;
    let now = OffsetDateTime::now_utc();
    let handing = || Handing {
        room: "!synthetic:relay.example.org".into(),
        transaction: "synthetic".into(),
        event: "0".repeat(64),
    };

    let mut shares = sam.agent.shares().await.unwrap();
    let share = shares.all()[0].clone();
    let question = share.waiting().questions().next().unwrap();
    let bound = Bound {
        to: share.used_by().unwrap().who.clone(),
        room: "!synthetic:relay.test".into(),
        revision: share.revision().into(),
        copy: "0".repeat(64),
    };
    let waiting = shares.waiting_of(share.id()).unwrap();
    let answer = waiting.decide(question.id(), Says::NoAnswer {}, bound, now);
    assert!(waiting.hand(&answer.unwrap(), handing(), now));
    let bytes = serde_json::to_vec(&shares).unwrap();
    sam.agent.set_shares_bytes(&bytes).await;

    let mut attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.asking_of(&id).unwrap();
    let second = Question::ask("Synthetic second?", now).unwrap();
    asking.ask(&second, now).unwrap();
    assert!(asking.hand(second.id(), handing(), now));
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;

    let (sam, ana) = tokio::join!(restart(sam), restart(ana));
    let mut shares = sam.agent.shares().await.unwrap();
    let waiting = shares.waiting_of(share.id()).unwrap();
    assert_eq!(
        waiting.decided().next().unwrap().0.became(),
        Became::Unknown
    );
    assert_eq!(waiting.ready(now).count(), 0);
    let attempts = ana.agent.attempts().await.unwrap();
    let asked = attempts.get(&id).unwrap().asking().questions();
    let stands: Vec<_> = asked.map(|(stands, _)| stands).collect();
    assert_eq!(stands, [Stands::Sent, Stands::Unknown]);
}

/// The end of a question here, with a relay that gives no answer: while the inbox is open, and at
/// an opening. Its text goes; that it may have been sent stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_ends_here_whatever_the_relay_does() {
    use agent_inbox::{
        owner::Channel,
        share::asking::{How, Stands},
    };
    let (mut sam, mut ana, id) = matched("ends-here").await;
    look(&mut ana).await;
    look(&mut sam).await;
    let attempts = ana.agent.attempts().await.unwrap();
    let asking = attempts.get(&id).unwrap().asking();
    let (stands, first) = asking.questions().next().unwrap();
    assert_eq!(stands, Stands::Sent);
    let calls = ana.tap.calls().len();
    let end = first.until();
    assert_eq!(ana.agent.next_end(), Some(end));
    ana.agent.end_due(end - Duration::nanoseconds(1)).await;
    let kept = ana.agent.attempts().await.unwrap();
    assert!(kept == attempts);
    ana.agent.end_due(end).await;
    let kept = ana.agent.attempts().await.unwrap();
    let asking = kept.get(&id).unwrap().asking();
    assert_eq!(asking.questions().count(), 0);
    assert_eq!(asking.untold().next(), Some((first.id(), How::Sent, end)));
    assert!(ana.agent.next_end().is_none() && ana.tap.calls().len() == calls);

    // One that was asked eight days ago, found at an opening.
    let old = OffsetDateTime::now_utc() - Duration::days(8);
    let mut attempts = attempts;
    let second = Question::ask("Synthetic second?", old).unwrap();
    let asking = attempts.asking_of(&id).unwrap();
    asking.ask(&second, old).unwrap();
    ana.agent.set_attempts_bytes(&attempts.bytes()).await;
    let ana = restart(ana).await;
    let kept = ana.agent.attempts().await.unwrap();
    let ended = kept.get(&id).unwrap().asking().untold().next();
    assert_eq!(ended, Some((second.id(), How::NotSent, second.until())));
    assert!(!String::from_utf8(kept.bytes())
        .unwrap()
        .contains("Synthetic second"));
}

/// Both records of one inbox are due and one can't be read: the other is done at once, and this
/// one a minute later, whatever is saved of the other in between, and with no relay.
#[tokio::test(flavor = "multi_thread")]
async fn each_record_is_tidied_at_its_own_time() {
    use agent_inbox::share::record::Shares;
    let (mut sam, mut ana, id) = matched("two-ends").await;
    look(&mut ana).await;
    look(&mut sam).await;
    let asked = ana.agent.attempts().await.unwrap();
    let end = asked.get(&id).unwrap().asking().first_until().unwrap();
    let minute = end + Duration::minutes(1);
    let before = minute - Duration::nanoseconds(1);
    let has = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap().contains("refund");
    // The same inbox shares something too, with a question that ends at the same moment.
    let shares = sam.agent.shares().await.unwrap();
    ana.agent.set_shares(&shares).await.unwrap();
    assert!(has(asked.bytes()) && has(shares.bytes()));

    ana.agent.set_attempts_bytes(b"{}").await;
    ana.agent.end_due(end).await;
    assert!(!has(ana.agent.shares().await.unwrap().bytes()));
    ana.agent.set_shares(&Shares::default()).await.unwrap();
    assert_eq!(ana.agent.next_end(), Some(minute));
    ana.agent.set_attempts_bytes(&asked.bytes()).await;
    ana.agent.end_due(before).await;
    assert!(has(ana.agent.attempts().await.unwrap().bytes()));
    ana.agent.end_due(minute).await;
    assert!(!has(ana.agent.attempts().await.unwrap().bytes()));
    assert_eq!(ana.agent.next_end(), None);

    // The other way round.
    ana.agent.set_attempts_bytes(&asked.bytes()).await;
    ana.agent.set_shares(&shares).await.unwrap();
    let mut ana = restart(ana).await;
    let calls = ana.tap.calls().len();
    ana.agent.set_shares_bytes(b"{}").await;
    ana.agent.end_due(end).await;
    assert!(!has(ana.agent.attempts().await.unwrap().bytes()));
    ana.agent.set_shares_bytes(&shares.bytes()).await;
    let leave = Act::Mine(attempt::Act::Leave(id.clone()));
    assert!(matches!(act(&mut ana, leave).await, Done::Mine(_)));
    assert_eq!(ana.agent.next_end(), Some(minute));
    ana.agent.end_due(before).await;
    assert!(has(ana.agent.shares().await.unwrap().bytes()));
    ana.agent.end_due(minute).await;
    assert!(!has(ana.agent.shares().await.unwrap().bytes()));
    assert_eq!(ana.tap.calls().len(), calls);
}

/// The record of requests says what may have been sent. If it can't be read, the inbox does not
/// open, asks the relay nothing, and leaves it as it was.
#[tokio::test(flavor = "multi_thread")]
async fn an_inbox_whose_requests_can_not_be_read_does_not_open() {
    let ana = party("requests", "ana").await;
    let bytes = br#"{"v":2,"attempts":[]}"#;
    ana.agent.set_attempts_bytes(bytes).await;
    let Party {
        account,
        tap,
        agent,
        dir,
    } = ana;
    drop(agent);
    let asked = tap.calls().len();
    for _ in 0..2 {
        let (user, device) = (&account.user_id, &account.device_id);
        let words = passphrase();
        let opened = agent_inbox::Agent::open(tap.clone(), user, device, &dir, &words, None);
        let Err(why) = opened.await else {
            panic!("opened")
        };
        let why = why.to_string();
        let end = "The inbox did not open. The record of those links was left as it was.";
        assert!(why.contains("links you used") && why.contains(end), "{why}");
    }
    assert_eq!(tap.calls().len(), asked, "the relay was asked");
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
    look(&mut ana).await;
    assert!(matches!(state(&ana, &id).await, State::Connected { .. }));
    let ana = restart(ana).await;
    let active = Some(&PairingState::Active);
    assert_eq!(ana.agent.pairing_state("pairing-0001"), active);
    assert_eq!(ana.agent.pairing_state("pairing-0002"), None);
    look(&mut sam).await;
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
        look(&mut ana).await;
        let over = State::Over {
            why: Over::Room,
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
        look(&mut ana).await;
        let link = share(&sam, "payments-api", "ana").await;
        let second = login_second_device(&sam.account, "SECONDDEVICE").await;
        let _second = RawDevice::new(second).await;
        // As the window does it: the one thing said is why it came to nothing.
        let act_of = attempt::Act::Use {
            relay: agent_inbox::relay::Origin::parse(link.relay()).unwrap(),
            called: link.project().into(),
            link: Box::new(link),
            question: None,
        };
        let Done::Mine(done) = act(&mut ana, Act::Mine(act_of)).await else {
            panic!("no answer");
        };
        assert!(matches!(*done, attempt::Done::Over), "{done:?}");
        let news = Channel::link_news(&mut ana.agent);
        assert!(
            matches!(&news[..], [LinkNews::NotConnected(row)] if row.why == Over::Changed),
            "{news:?}"
        );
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
    look(&mut ana).await;
    look(&mut sam).await;
    let mut bo = party("first", "bo").await;
    let link = share(&sam, "design-notes", "ana-m").await;
    let taken = use_link(&mut bo, &link).await.unwrap();
    look(&mut sam).await;
    let entered = digits(&mut sam, "design-notes", &bo, &taken).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    let second = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    look(&mut ana).await;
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
    look(&mut ana).await;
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

/// The relay's answer must show both in the room. Without a word about Ana herself she is not
/// connected and nothing is signed, though the join was answered; with it she is.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_state_without_this_account_connects_nobody() {
    let (_sam, mut ana, id) = matched("partial").await;
    let me = ana.account.user_id.clone();
    ana.tap.rewrite(move |path, answer| {
        if path.ends_with("/state") {
            let events = answer.as_array_mut().unwrap();
            events.retain(|e| e["type"] != "m.room.member" || e["state_key"] != *me);
        }
    });
    let signed = count(&ana, Method::Post, "/signatures/upload");
    look(&mut ana).await;
    assert!(count(&ana, Method::Get, "/state") > 0);
    assert!(matches!(state(&ana, &id).await, State::Announced { .. }));
    assert_eq!(count(&ana, Method::Post, "/signatures/upload"), signed);
    assert_eq!(ana.agent.pairing_state("pairing-0001"), None);
    ana.tap.rewrite(|_, _| {});
    let mut ana = restart(ana).await;
    look(&mut ana).await;
    assert!(matches!(state(&ana, &id).await, State::Connected { .. }));
}

/// The clock of the connecting: right until this piece of work is done, and `then` from there
/// on. And the number of requests the relay had got by that moment.
fn late_after(
    of: &mut Party,
    work: &'static str,
    then: OffsetDateTime,
) -> Arc<Mutex<Option<usize>>> {
    let reached = Arc::new(Mutex::new(None));
    let (seen, tap) = (reached.clone(), of.tap.clone());
    of.agent.set_link_clock(Some(Arc::new(move |after| {
        let mut seen = seen.lock().unwrap();
        if after == work {
            seen.get_or_insert_with(|| tap.calls().len());
        }
        match *seen {
            Some(_) => then,
            None => OffsetDateTime::now_utc(),
        }
    })));
    reached
}

/// The connecting has 24 hours of its own. Whatever Ana's inbox was doing when they ended, it
/// joins, signs and connects nothing more, says so once, and is not revived.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_is_not_done_in_its_time_ends_for_good() {
    let run = |work: &'static str, test: &'static str| async move {
        let (_sam, mut ana, id) = matched(test).await;
        ana.tap.interrupt(Some("/join"));
        let _ = ana.agent.sync_once(0).await;
        ana.tap.interrupt(None);
        let mut ana = restart(ana).await;
        let all = ana.agent.attempts().await.unwrap();
        let finish = all.get(&id).unwrap().finish().unwrap();
        let reached = late_after(&mut ana, work, finish);
        look(&mut ana).await;
        let at = reached.lock().unwrap().expect(work);
        let later = ana.tap.calls().split_off(at);
        let gave = later.iter().filter(|c| {
            let paths = ["/join", "/signatures/upload", "/sendToDevice/"];
            paths.iter().any(|p| c.path.contains(p))
        });
        assert_eq!(gave.count(), 0, "after {work}");
        let over = |told| State::Over {
            why: Over::Unfinished,
            told,
        };
        assert_eq!(state(&ana, &id).await, over(false), "{work}");
        let mut ana = restart(ana).await;
        look(&mut ana).await;
        assert_eq!(state(&ana, &id).await, over(false), "{work}");
        assert_eq!(ana.agent.pairing_state("pairing-0001"), None, "{work}");
        let news = Channel::link_news(&mut ana.agent);
        assert!(matches!(&news[..], [LinkNews::NotConnected(row)] if row.id == id));
    };
    tokio::join!(
        run("the record", "time-join"),
        run("the peer's keys", "time-keys"),
        run("signing", "time-sign"),
        run("the last reading", "time-last"),
    );
}

/// Two links of one person, both used before either connects: the second project needs a name
/// of its own, so that `stop` means exactly one, also after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn two_waiting_links_never_have_one_name() {
    let sam = party("twins", "sam").await;
    let other = party("twins", "other").await;
    let mut ana = party("twins", "ana").await;
    let first = share(&sam, "payments-api", "ana").await;
    // The same project for somebody else: another link of the same account.
    let again = share(&sam, "payments-api", "ana-b").await;
    let someone = share(&other, "payments-api", "ana").await;
    let fits = |link: &Link| {
        Act::Mine(attempt::Act::Fits {
            relay: agent_inbox::relay::Origin::parse(link.relay()).unwrap(),
            link: Box::new(link.clone()),
        })
    };
    let one = use_link(&mut ana, &first).await.unwrap();
    // Used here before: said before anything is asked.
    let Done::Mine(done) = act(&mut ana, fits(&first)).await else {
        panic!("no answer");
    };
    assert!(matches!(
        *done,
        attempt::Done::Unfit(_, Unfit::Here { over: false })
    ));
    let Done::Mine(done) = act(&mut ana, fits(&again)).await else {
        panic!("no answer");
    };
    let attempt::Done::Fits {
        contact,
        taken,
        ends,
        ..
    } = *done
    else {
        panic!("{done:?}");
    };
    // `stop payments-api` would mean that one, and only that one.
    let stop = |project: &str, line: &str| (project.to_owned(), line.to_owned());
    assert_eq!(ends, [stop("payments-api", "stop payments-api")]);
    // While the first one waits, a link that names the same account with another device or key is
    // not known to be the same person's: no name for them, and no way to end the one that waits.
    let other = "I".repeat(43);
    let made = |device: &str, key: &str, master: &str| {
        let making = Making {
            relay: &agent_inbox::relay::Origin::parse(again.relay()).unwrap(),
            owner: again.owner(),
            device,
            key,
            master,
            invite: Some("synthetic"),
            until: again.until().unwrap(),
            project: again.project(),
            from: again.from(),
        };
        Link::make(making, true).unwrap()
    };
    let (device, key, master) = (again.device(), again.key(), again.master());
    for (link, known) in [
        (made(device, key, master), true),
        (made("OTHERDEVICE", key, master), false),
        (made(device, &other, master), false),
        (made(device, key, &other), false),
    ] {
        let Done::Mine(done) = act(&mut ana, fits(&link)).await else {
            panic!("no answer");
        };
        let attempt::Done::Fits {
            contact,
            taken,
            ends,
            ..
        } = *done
        else {
            panic!("{done:?}");
        };
        let all = [contact.is_some(), !taken.is_empty(), !ends.is_empty()];
        assert_eq!(all, [known; 3], "{contact:?} {taken:?} {ends:?}");
    }
    assert_eq!(
        (contact.as_deref(), &taken[..]),
        (Some("sam-r"), &["payments-api".to_owned()][..])
    );
    assert!(matches!(
        use_link(&mut ana, &again).await,
        Err(Unfit::Taken(..))
    ));
    let now = OffsetDateTime::now_utc();
    let relay = again.relay().to_owned();
    let used = ana.agent.use_link(&again, &relay, "second", None, now);
    let two = used.await.unwrap().unwrap();
    // Somebody else's project may have the name: the person tells them apart.
    let three = use_link(&mut ana, &someone).await.unwrap();
    // Now it would not say which, and the person has to be named.
    let more = share(&sam, "payments-api", "ana-c").await;
    let Done::Mine(done) = act(&mut ana, fits(&more)).await else {
        panic!("no answer");
    };
    let attempt::Done::Fits { taken, ends, .. } = *done else {
        panic!("{done:?}");
    };
    assert!(taken.contains(&"payments-api".to_owned()));
    let from = stop("payments-api", "stop payments-api from sam-r");
    assert_eq!(ends, [from, stop("second", "stop second")]);

    let mut ana = restart(ana).await;
    let Done::List { mine, .. } = act(&mut ana, Act::List).await else {
        panic!("no list");
    };
    let mut seen: Vec<_> = mine.iter().map(|l| (&*l.name, &*l.project)).collect();
    seen.dedup();
    assert_eq!(seen.len(), 3);
    assert!(mine.iter().all(|l| !l.linked && !l.connected));
    let theirs = mine.iter().find(|l| l.id == two).unwrap();
    assert_eq!(
        (&*theirs.project, &*theirs.theirs),
        ("second", "payments-api")
    );
    for line in &mine {
        let stop = attempt::Act::Stop {
            project: line.project.clone(),
            name: line.name.clone(),
        };
        let Done::Mine(done) = act(&mut ana, Act::Mine(stop)).await else {
            panic!("no answer");
        };
        assert!(matches!(&*done, attempt::Done::Leaving(l) if l.id == line.id));
    }
    let leave = Act::Mine(attempt::Act::Leave(two.clone()));
    act(&mut ana, leave).await;
    for (id, open) in [(&one, true), (&two, false), (&three, true)] {
        assert_eq!(!matches!(state(&ana, id).await, State::Over { .. }), open);
    }
}

/// Both share with each other, one name both ways: each offered `stop` means one. Then Sam's
/// account shows another device just when Ana uses one more link of Sam's: all ends, both ways,
/// and stays so.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_device_found_by_another_link_ends_both_directions() {
    let (mut sam, mut ana, first) = matched("both").await;
    look(&mut ana).await;
    look(&mut sam).await;
    share_with(&ana, "payments-api", "sam-r", Some(&sam)).await;
    share_with(&ana, "notes", "sam-r", Some(&sam)).await;
    let stop = |whom: Option<&str>| Act::Stop {
        project: "payments-api".into(),
        whom: whom.map(str::to_owned),
    };
    for whom in [None, Some("sam-r")] {
        let Done::WhichWay { rows, mine } = act(&mut ana, stop(whom)).await else {
            panic!("not asked which");
        };
        assert_eq!((rows.len(), mine.len()), (1, 1));
    }
    let only = Act::StopWith {
        project: "payments-api".into(),
        whom: "sam-r".into(),
    };
    assert!(matches!(act(&mut ana, only).await, Done::Stopped { .. }));
    assert!(matches!(state(&ana, &first).await, State::Connected { .. }));
    let live = |all: &agent_inbox::share::record::Shares| {
        all.all().iter().filter(|s| s.ended().is_none()).count()
    };
    assert_eq!(live(&ana.agent.shares().await.unwrap()), 1);

    // As somebody new, by a name nobody has.
    let more = share(&sam, "third", "ana-m").await;
    let second = login_second_device(&sam.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    let more = use_link(&mut ana, &more).await.unwrap();
    for reopened in [false, true] {
        if reopened {
            ana = restart(ana).await;
        }
        for id in [&first, &more] {
            let state = state(&ana, id).await;
            let changed = matches!(
                state,
                State::Over {
                    why: Over::Changed,
                    ..
                }
            );
            assert!(changed, "{state:?}");
        }
        assert_eq!(live(&ana.agent.shares().await.unwrap()), 0);
        let state = ana.agent.pairing_state("pairing-0001").cloned();
        assert_ne!(state, Some(PairingState::Active));
        // No quick way to the same name again.
        let ended = Some(How::Ended { by_owner: false });
        assert_eq!(known(&ana, "sam-r").await, ended);
    }
}

/// Accepted, and no room named: the request is repeated within its 24 hours and not at their
/// end, though the link lasts longer. Another link used then ends it, and that is said once.
#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_request_is_not_repeated_past_its_own_time() {
    let mut sam = party("norooms", "sam").await;
    let other = party("norooms", "other").await;
    let mut ana = party("norooms", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let id = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    sam.tap.interrupt(Some("/createRoom"));
    let entered = digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    look(&mut ana).await;
    assert_eq!(state(&ana, &id).await, State::Accepted {});
    let all = ana.agent.attempts().await.unwrap();
    let finish = all.get(&id).unwrap().finish().unwrap();
    assert!(finish < link.until().unwrap());
    for (then, sent) in [(finish, 0), (finish - Duration::nanoseconds(1), 1)] {
        // A new window waits for no pause.
        ana = restart(ana).await;
        let before = count(&ana, Method::Put, Kind::Connect.label())
            + count(&ana, Method::Put, "/sendToDevice/");
        let reached = late_after(&mut ana, "the sealing", then);
        look(&mut ana).await;
        assert!(reached.lock().unwrap().is_some(), "it was sealed");
        let after = count(&ana, Method::Put, Kind::Connect.label())
            + count(&ana, Method::Put, "/sendToDevice/");
        assert_eq!(after - before, sent);
        assert_eq!(state(&ana, &id).await, State::Accepted {});
    }

    let mut ana = restart(ana).await;
    let _ = Channel::link_news(&mut ana.agent);
    late_after(&mut ana, "the requests", finish);
    let another = share(&other, "notes", "ana").await;
    let before = count(&ana, Method::Put, "/sendToDevice/");
    let new = use_link(&mut ana, &another).await.unwrap();
    assert_eq!(state(&ana, &new).await, State::Sent {});
    assert_eq!(count(&ana, Method::Put, "/sendToDevice/") - before, 1);
    let over = State::Over {
        why: Over::Unfinished,
        told: false,
    };
    assert_eq!(state(&ana, &id).await, over);
    look(&mut ana).await;
    let news = Channel::link_news(&mut ana.agent);
    assert!(
        matches!(&news[..], [LinkNews::NotConnected(row)] if row.id == id),
        "{news:?}"
    );
}

/// Two requests wait with a contact, one of them with its room named. The first finds another
/// device: both end, and nothing more is joined or sent for the second, then or later.
#[tokio::test(flavor = "multi_thread")]
async fn what_one_request_ends_no_other_goes_on_with() {
    let (mut sam, mut ana, first) = matched("stale").await;
    look(&mut ana).await;
    look(&mut sam).await;
    let waiting = share(&sam, "design-notes", "ana-n").await;
    let waiting = use_link(&mut ana, &waiting).await.unwrap();
    let named = share(&sam, "third", "ana-t").await;
    let named = use_link(&mut ana, &named).await.unwrap();
    look(&mut sam).await;
    let entered = digits(&mut sam, "third", &ana, &named).await;
    assert!(matches!(entered, Entered::Matched { .. }));
    ana.tap.interrupt(Some("/join"));
    let _ = ana.agent.sync_once(0).await;
    ana.tap.interrupt(None);
    assert!(matches!(state(&ana, &named).await, State::Announced { .. }));
    let last = share(&sam, "fourth", "ana-f").await;
    let mut ana = restart(ana).await;

    let second = login_second_device(&sam.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    let gave = |ana: &Party| {
        count(ana, Method::Post, "/join")
            + count(ana, Method::Put, "/sendToDevice/")
            + count(ana, Method::Post, "/signatures/upload")
    };
    let before = gave(&ana);
    let last = use_link(&mut ana, &last).await.unwrap();
    for reopened in [false, true] {
        if reopened {
            ana = restart(ana).await;
            look(&mut ana).await;
        }
        for id in [&first, &waiting, &named, &last] {
            let state = state(&ana, id).await;
            let changed = matches!(
                state,
                State::Over {
                    why: Over::Changed,
                    ..
                }
            );
            assert!(changed, "{state:?}");
        }
        assert_eq!(gave(&ana), before);
    }
}
