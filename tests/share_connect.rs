//! Decision 017, "Connecting", on a real relay: the sharer's inbox is the program's own, the
//! other people are devices driven by hand.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::sync::{Arc, Mutex};

use agent_inbox::share::{
    acts::{Act, Done},
    connect::{Claimant, Device, Digits, Envelope, Kind, Question, QUESTION},
    talk::Agreed,
    Choice, Link,
};
use agent_inbox::transport::{Method, Transport};
use common::*;
use serde_json::{json, Value};
use time::{Duration, OffsetDateTime};

const CONNECT: &str = "00112233445566778899aabbccddeeff";

/// Shares a synthetic folder with `whom`, and gives the link.
async fn share(sam: &Party, whom: &str) -> Link {
    share_named(sam, "payments-api", whom).await
}

async fn share_named(sam: &Party, project: &str, whom: &str) -> Link {
    say_yes(sam, agree(sam, project, whom).await).await
}

/// Up to the owner's yes: an invitation, and the copy.
async fn agree(sam: &Party, project: &str, whom: &str) -> Agreed {
    let now = OffsetDateTime::now_utc();
    // Its own for each test: they run at the same time.
    let inbox = sam.dir.file_name().unwrap().to_str().unwrap();
    let folder = scratch(&format!("project-{whom}-{inbox}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
    let until = now + Duration::days(20);
    let invites = vec![format!("synthetic-{whom}")];
    let act = Act::AddGuests { invites, until };
    sam.agent.share(act, now).await.unwrap();
    let staged =
        agent_inbox::share::copy::stage(&folder, &Choice::ReadmeAndDocs, &sam.dir).unwrap();
    Agreed {
        project: project.into(),
        folder: format!("/synthetic/{project}"),
        whom: whom.into(),
        from: "sam".into(),
        connected: false,
        digest: staged.snapshot.digest().to_owned(),
        revision: staged.revision,
        until,
    }
}

/// The yes to exactly this copy.
async fn say_yes(sam: &Party, agreed: Agreed) -> Link {
    let now = OffsetDateTime::now_utc();
    let relay = agent_inbox::relay::Origin::parse(&sam.account.base).unwrap();
    let act = Act::Share {
        agreed,
        bound: None,
        relay,
    };
    match sam.agent.share(act, now).await.unwrap() {
        Done::Link { link, .. } => *link,
        other => panic!("{other:?}"),
    }
}

/// Another person: an account with an identity of its own, driven by hand.
async fn person(test: &str, name: &str) -> RawDevice {
    let id = format!("{}DEVICE", name.to_uppercase());
    let account = register(relay(), &format!("{test}-{name}"), &id).await;
    let device = RawDevice::new(account).await;
    publish_identity(&device).await;
    device
}

/// The account, device and keys of this person, as the relay has them.
async fn who(of: &RawDevice) -> Device {
    let user = of.account.user_id.as_str();
    let keys = keys_of(&of.account.base, &of.account.token, user).await;
    let master = keys["master_keys"][user]["keys"].as_object().unwrap();
    Device {
        user: user.into(),
        device: of.account.device_id.clone(),
        key: of.machine.identity_keys().ed25519.to_base64(),
        master: master.values().next().unwrap().as_str().unwrap().into(),
    }
}

/// The largest request there can be: a question of two thousand four-byte characters.
fn request(link: &Link, who: Device) -> Value {
    let by = Claimant {
        who,
        connect: CONNECT.into(),
    };
    let text = "\u{1d11e}".repeat(2_000);
    let question = Question::ask(&text, OffsetDateTime::now_utc()).unwrap();
    let digits = Digits::read("0482").unwrap();
    let envelope = Envelope::connect(link, &by, &digits, Some(&question)).unwrap();
    serde_json::from_str(&envelope.json()).unwrap()
}

async fn claimed(sam: &Party) -> bool {
    sam.agent.shares().await.unwrap().all()[0].claimed()
}

/// Whether `calls` asked the relay for this person's keys.
fn asked_for(calls: &[Call], of: &RawDevice) -> bool {
    calls.iter().any(|c| {
        let asked = c.request.as_ref().map(|r| &r["device_keys"]);
        c.path.ends_with("/keys/query")
            && asked.is_some_and(|k| k.get(&of.account.user_id).is_some())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_person_who_has_the_link_claims_it_and_nothing_is_sent_or_signed() {
    let test = "claim";
    let mut sam = party(test, "sam").await;
    let to = sam.account.clone();
    let label = Kind::Connect.label();
    let ana = person(test, "ana").await;
    let eve = person(test, "eve").await;

    // Nothing is shared: a stranger's message costs the relay no question.
    send_direct(&eve, &to, label, &json!({ "synthetic": 1 })).await;
    look(&mut sam).await;
    assert!(!asked_for(&sam.tap.calls(), &eve));

    let link = share(&sam, "ana").await;
    let before = sam.tap.calls().len();
    let good = request(&link, who(&ana).await);

    // Eve saw the link, but not whole; or says that Ana's account sent this; or that
    // another key is her account's own.
    let mut unproven = request(&link, who(&eve).await);
    unproven["mac"] = json!("A".repeat(43));
    let mut other_master = who(&eve).await;
    other_master.master = who(&ana).await.master;
    for (what, content) in [
        ("no proof", unproven),
        ("another's name", good.clone()),
        ("another's master key", request(&link, other_master)),
    ] {
        send_direct(&eve, &to, label, &content).await;
        look(&mut sam).await;
        assert!(!claimed(&sam).await, "{what}");
    }
    // Under another type it is no request, whatever it holds.
    send_direct(&ana, &to, Kind::Accept.label(), &good).await;
    look(&mut sam).await;
    assert!(!claimed(&sam).await);
    // An account with two devices: nobody can say whose digits these would be.
    let bo = person(test, "bo").await;
    let second = login_second_device(&bo.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    send_direct(&bo, &to, label, &request(&link, who(&bo).await)).await;
    look(&mut sam).await;
    assert!(!claimed(&sam).await, "two devices");

    // Ana, with a question as long as there can be.
    send_direct(&ana, &to, label, &good).await;
    look(&mut sam).await;
    assert!(claimed(&sam).await);
    let shares = sam.agent.shares().await.unwrap();
    assert_eq!(shares.waiting().len(), 1);

    // All of it by reading only: no message, no signature, no room, no trust.
    let calls = sam.tap.calls().split_off(before);
    assert!(asked_for(&calls, &ana));
    for call in &calls {
        let path = call.path.split('?').next().unwrap();
        assert!(
            path.ends_with("/sync")
                || path.ends_with("/keys/query")
                || path.ends_with("/keys/upload"),
            "{path}"
        );
    }
    let pairings = agent_inbox::agent::read_pairings(&sam.dir).unwrap();
    assert!(pairings.is_empty());
}

/// Types `lines` in Sam's window, one at a time, each command done by the real agent.
/// `before` runs before each command.
async fn window(sam: &Party, lines: &str, mut before: impl FnMut(&Act)) -> String {
    use agent_inbox::{
        cli::Terminal,
        owner::{Command, Console, Outcome},
    };
    let relay = agent_inbox::relay::Origin::parse(&sam.account.base).unwrap();
    let input = tokio::io::BufReader::new(lines.as_bytes());
    let mut screen = Vec::new();
    let user = &sam.account.user_id;
    let mut window = Terminal::new(input, &mut screen).with_sharing(sam.dir.clone(), relay, user);
    while let Some(command) = window.next().await {
        let Command::Share(act) = command else {
            panic!("another command");
        };
        before(&act);
        let done = sam.agent.share(*act, OffsetDateTime::now_utc()).await;
        window.answer(Outcome::Share(Box::new(done.unwrap())));
    }
    drop(window);
    String::from_utf8(screen).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_types_the_digits_and_only_the_right_ones_use_the_link() {
    let test = "digits";
    let mut sam = party(test, "sam").await;
    let to = sam.account.clone();
    let label = Kind::Connect.label();
    let ana = person(test, "ana").await;
    let link = share(&sam, "ana").await;
    let nobody = window(&sam, "digits payments-api\n", |_| {}).await;
    assert!(nobody.contains("No request for that link"), "{nobody}");

    send_direct(&ana, &to, label, &request(&link, who(&ana).await)).await;
    look(&mut sam).await;
    // Later; then a slip, wrong digits, and the relay away for a moment.
    let later = window(&sam, "digits payments-api\n\n", |_| {}).await;
    assert!(later.contains("1 question is waiting."), "{later}");
    assert!(later.contains("  digits payments-api ana"), "{later}");
    let before = sam.tap.calls().len();
    let tap = sam.tap.clone();
    let mut entries = 0;
    let text = window(
        &sam,
        "digits payments-api ana\n482\n1111\n0482\n0482\n",
        |act| {
            if matches!(act, Act::Enter { .. }) {
                entries += 1;
                tap.interrupt((entries == 2).then_some("/keys/query"));
            }
        },
    )
    .await;
    for part in [
        "ana will be a new contact, with payments-api.",
        "Type the 4 digits, for example 0482.",
        "Nobody is connected yet. 2 tries left.",
        "The relay gave no clear answer",
        "The digits match. Connecting ana to payments-api.",
    ] {
        let flat = text.replace('\n', " ");
        assert_eq!(flat.matches(part).count(), 1, "{part}: {text}");
    }
    assert!(!text.contains("\u{1d11e}"), "the question is not shown");
    let shares = sam.agent.shares().await.unwrap();
    let by = shares.all()[0].used_by().unwrap();
    assert_eq!(by.who, who(&ana).await);
    // The check before each comparison reads, and nothing more.
    for call in sam.tap.calls().split_off(before) {
        assert!(call.path.contains("/keys/query"), "{}", call.path);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_with_another_device_by_then_is_not_connected() {
    let test = "gone";
    let mut sam = party(test, "sam").await;
    let to = sam.account.clone();
    let ana = person(test, "ana").await;
    let link = share(&sam, "ana").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &to, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    assert!(claimed(&sam).await);
    let second = login_second_device(&ana.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    let text = window(&sam, "digits payments-api\n0482\nlinks\n", |_| {}).await;
    assert!(
        text.contains("has another device or key now than"),
        "{text}"
    );
    assert!(text.contains("Your files stay ready for ana"), "{text}");
    assert!(text.contains("no working link"), "{text}");
    let shares = sam.agent.shares().await.unwrap();
    let one = &shares.all()[0];
    assert!(one.used_by().is_none() && one.any_link().is_none() && one.ended().is_none());
    assert_eq!(shares.late().count(), 0, "told once");
    // The same request again finds nothing that listens.
    send_direct(&ana, &to, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    assert!(!claimed(&sam).await);
}

/// What the owner's inbox sent to this device since it was last asked: each message's kind
/// and content, opened with the device's own keys.
async fn heard(ana: &RawDevice, sam: &Account, since: &mut Option<String>) -> Vec<(Kind, Value)> {
    use matrix_sdk_common::deserialized_responses::ProcessedToDeviceEvent as Got;
    use matrix_sdk_crypto::{DecryptionSettings, EncryptionSyncChanges, TrustRequirement};
    follow(ana, sam).await;
    let mut path = String::from("/_matrix/client/v3/sync?timeout=0");
    if let Some(since) = since {
        path.push_str(&format!("&since={since}"));
    }
    let v = ana.tap.call(Method::Get, &path, None).await.unwrap();
    let events = v["to_device"]["events"].clone();
    let counts = v["device_one_time_keys_count"].clone();
    let changes = EncryptionSyncChanges {
        to_device_events: serde_json::from_value(events).unwrap_or_default(),
        changed_devices: &Default::default(),
        one_time_keys_counts: &serde_json::from_value(counts).unwrap_or_default(),
        unused_fallback_keys: None,
        next_batch_token: None,
    };
    let settings = DecryptionSettings {
        sender_device_trust_requirement: TrustRequirement::Untrusted,
    };
    let got = ana.machine.receive_sync_changes(changes, &settings).await;
    *since = Some(v["next_batch"].as_str().unwrap().to_owned());
    let mut heard = Vec::new();
    for event in got.unwrap().0 {
        let Got::Decrypted {
            raw,
            encryption_info,
        } = event
        else {
            continue;
        };
        assert_eq!(encryption_info.sender.as_str(), sam.user_id);
        let kind: String = raw.get_field("type").unwrap().unwrap();
        let kind = Kind::ALL.into_iter().find(|k| k.label() == kind).unwrap();
        heard.push((kind, raw.get_field("content").unwrap().unwrap()));
    }
    heard
}

fn kinds(heard: &[(Kind, Value)]) -> Vec<Kind> {
    heard.iter().map(|(kind, _)| *kind).collect()
}

/// Stops Sam's inbox and opens it again.
async fn restart(sam: Party) -> Party {
    let Party {
        account,
        tap,
        agent,
        dir,
    } = sam;
    drop(agent);
    let agent = open(&account, &tap, &dir).await;
    Party {
        account,
        tap,
        agent,
        dir,
    }
}

/// Ana's request, the right digits typed, and nothing sent yet.
async fn matched(test: &str) -> (Party, RawDevice, Link, Value) {
    let mut sam = party(test, "sam").await;
    let ana = person(test, "ana").await;
    let link = share(&sam, "ana").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let text = window(&sam, "digits payments-api\n0482\n", |_| {}).await;
    assert!(text.contains("The digits match."), "{text}");
    (sam, ana, link, content)
}

fn count(sam: &Party, method: Method, part: &str) -> usize {
    let calls = sam.tap.calls();
    let fits = |c: &&Call| c.method == method && c.path.contains(part);
    calls.iter().filter(fits).count()
}

async fn step(sam: &Party) -> agent_inbox::share::setup::Step {
    let shares = sam.agent.shares().await.unwrap();
    shares.all()[0].setup().unwrap().step().clone()
}

/// The room named to Ana, proven by the link's secret; she joins it.
async fn join(ana: &RawDevice, link: &Link, heard: &[(Kind, Value)]) -> String {
    let (_, content) = heard.iter().find(|(k, _)| *k == Kind::Room).unwrap();
    let envelope = Envelope::read(Kind::Room, &content.to_string()).unwrap();
    assert!(envelope.proves(Kind::Room, link));
    let room = content["room"].as_str().unwrap().to_owned();
    let path = format!("/_matrix/client/v3/rooms/{room}/join");
    ana.tap
        .call(Method::Post, &path, Some(json!({})))
        .await
        .unwrap();
    room
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_digits_the_two_get_one_room_and_are_connected_when_ana_is_in_it() {
    use agent_inbox::share::setup::Step;
    let (mut sam, ana, link, content) = matched("room").await;
    let mut since = None;
    assert!(
        heard(&ana, &sam.account, &mut since).await.is_empty(),
        "nothing before the match is committed"
    );
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
    let accept = Envelope::read(Kind::Accept, &got[0].1.to_string()).unwrap();
    assert!(accept.proves(Kind::Accept, &link));
    assert!(matches!(step(&sam).await, Step::Announced { .. }));
    assert_eq!(sam.agent.pairing_room("pairing-0001"), None);
    let list = window(&sam, "links\n", |_| {}).await;
    assert!(list.contains("connecting, waits for ana's inbox"), "{list}");

    // The same request again, before and after a restart: both are said again, and nothing
    // is made again.
    let mut sam = {
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        look(&mut sam).await;
        let again = heard(&ana, &sam.account, &mut since).await;
        assert_eq!(kinds(&again), [Kind::Accept, Kind::Room]);
        assert_eq!(again[1].1["room"], got[1].1["room"]);
        restart(sam).await
    };
    // Somebody else with the link, while the room waits: the one fixed refusal.
    let eve = person("room", "eve").await;
    let late = request(&link, who(&eve).await);
    send_direct(&eve, &sam.account, Kind::Connect.label(), &late).await;
    look(&mut sam).await;
    let told = heard(&eve, &sam.account, &mut None).await;
    assert_eq!(kinds(&told), [Kind::Refuse]);
    let room = join(&ana, &link, &got).await;
    look(&mut sam).await;
    assert_eq!(step(&sam).await, Step::Ready { room: room.clone() });
    assert_eq!(sam.agent.pairing_room("pairing-0001"), Some(&*room));
    assert_eq!(sam.agent.pairing_room("pairing-0002"), None);
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 1);
    assert_eq!(count(&sam, Method::Post, "/invite"), 1);
    let list = window(&sam, "links\n", |_| {}).await;
    assert!(
        list.contains("connected, 1 question waits\n    ends "),
        "{list}"
    );

    // Somebody new with the link, now: nobody is looked at for a room that is ready.
    let bo = person("room", "bo").await;
    let late = request(&link, who(&bo).await);
    send_direct(&bo, &sam.account, Kind::Connect.label(), &late).await;
    look(&mut sam).await;
    assert!(!asked_for(&sam.tap.calls(), &bo));
    assert!(heard(&bo, &sam.account, &mut None).await.is_empty());
    assert!(heard(&ana, &sam.account, &mut since).await.is_empty());
    let shares = sam.agent.shares().await.unwrap();
    assert_eq!(shares.all()[0].used_by().unwrap().who, who(&ana).await);

    // Ana's account has another device from now on: the share ends with the pairing.
    let second = login_second_device(&ana.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    let mut why = None;
    for _ in 0..5 {
        sam.agent.sync_once(200).await.unwrap();
        why = sam.agent.shares().await.unwrap().all()[0].ended();
        if why.is_some() {
            break;
        }
    }
    assert_eq!(why, Some(agent_inbox::share::record::End::Changed));
    // Told once, with the way on, and the contact is ended: its name can be freed.
    let news = agent_inbox::owner::Channel::link_news(&mut sam.agent);
    let ended = agent_inbox::share::acts::LinkNews::Ended {
        name: "ana".into(),
        projects: vec!["payments-api".into()],
        why: agent_inbox::share::record::End::Changed,
        revisions: vec![shares.all()[0].revision().to_owned()],
    };
    assert_eq!(news.last(), Some(&ended));
    // Not told yet: if the window went now, the next one says it whole.
    let list = window(&sam, "links\nlinks\n", |_| {}).await;
    assert_eq!(list.matches("Call ana").count(), 1, "{list}");
    assert!(agent_inbox::owner::Channel::suspended(&mut sam.agent).is_empty());
    sam.agent.retire("pairing-0001").unwrap();
}

/// The owner's loop does not wait for news from the relay: Ana, who is there, is told at once.
#[tokio::test(flavor = "multi_thread")]
async fn the_match_itself_starts_the_connecting() {
    use agent_inbox::{owner::Channel, share::record::Look};
    let mut sam = party("at-once", "sam").await;
    let ana = person("at-once", "ana").await;
    let link = share(&sam, "ana").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let now = OffsetDateTime::now_utc();
    let project = "payments-api".to_owned();
    let act = Act::Digits {
        project,
        whom: None,
    };
    let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, now).await.unwrap() else {
        panic!("no digits to type");
    };
    let act = Act::Enter {
        shown: Box::new(shown),
        typed: Digits::read("0482").unwrap(),
    };
    Channel::share(&mut sam.agent, act, now).await.unwrap();
    let got = heard(&ana, &sam.account, &mut None).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
}

/// Two links for ana, both used by her: one contact, a room for each project. The request
/// waited while Sam's inbox was closed. Ending the contact ends both.
#[tokio::test(flavor = "multi_thread")]
async fn two_projects_are_one_contact_with_two_rooms_and_end_with_it() {
    use agent_inbox::{owner::Channel, share::acts::LinkNews};
    let (mut sam, ana, link, _) = matched("two").await;
    let mut since = None;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    let first = join(&ana, &link, &got).await;
    look(&mut sam).await;
    let news = Channel::link_news(&mut sam.agent);
    assert!(matches!(&news[0], LinkNews::Used { row, opening: false } if row.whom == "ana"));
    let connected = |project: &str, known| LinkNews::Connected {
        project: project.into(),
        name: "ana".into(),
        known,
        waits: None,
    };
    // The question that went along is named with it.
    let asked = |news: &LinkNews, of: &str| {
        let LinkNews::Connected { waits, .. } = news else {
            panic!("{news:?}")
        };
        let waits = waits.as_ref().unwrap();
        assert_eq!((&*waits.project, &*waits.whom), (of, "ana"));
        let mut news = news.clone();
        if let LinkNews::Connected { waits, .. } = &mut news {
            *waits = None;
        }
        news
    };
    assert_eq!(news.len(), 2);
    let first_news = asked(&news[1], "payments-api");
    assert_eq!(first_news, connected("payments-api", false));

    let other = share_named(&sam, "design-notes", "ana-m").await;
    let content = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let mut sam = restart(sam).await;
    let news = Channel::link_news(&mut sam.agent);
    assert!(
        matches!(&news[..], [LinkNews::Used { row, opening: true }] if row.whom == "ana-m"),
        "{news:?}"
    );
    let text = window(&sam, "digits design-notes\n0482\n", |_| {}).await;
    let flat = text.replace('\n', " ");
    assert!(flat.contains("under ana, beside payments-api."), "{text}");
    assert!(
        flat.contains("Connecting design-notes under ana."),
        "{text}"
    );
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    let second = join(&ana, &other, &got).await;
    look(&mut sam).await;
    assert_ne!(first, second);
    let news = Channel::link_news(&mut sam.agent);
    assert_eq!(news.len(), 1);
    let second_news = asked(&news[0], "design-notes");
    assert_eq!(second_news, connected("design-notes", true));
    assert_eq!(sam.agent.pairing_room("pairing-0001"), Some(&*first));
    assert_eq!(sam.agent.pairing_room("pairing-0002"), Some(&*second));

    // The same question through both rooms: each share has its own, and counts it itself.
    let question = later("Synthetic both?", OffsetDateTime::now_utc());
    for room in [&first, &second] {
        ask(&ana, &sam, room, &question).await;
    }
    look(&mut sam).await;
    let shares = sam.agent.shares().await.unwrap();
    assert_eq!(shares.all().len(), 2);
    for share in shares.all() {
        let same = |q: &Question| q.id() == question.id();
        assert_eq!(share.waiting().questions().filter(same).count(), 1);
        assert_eq!(share.waiting().unresolved(), 2);
    }
    // Each is announced once, for its own project.
    let news = Channel::link_news(&mut sam.agent);
    let asked = news.iter().map(|n| match n {
        LinkNews::Asked(waits) if waits.key.question == question.id() => &*waits.project,
        _ => panic!("{n:?}"),
    });
    let mut asked: Vec<_> = asked.collect();
    asked.sort();
    assert_eq!(asked, ["design-notes", "payments-api"]);

    let both = vec!["payments-api".to_owned(), "design-notes".to_owned()];
    assert_eq!(Channel::peers(&sam.agent)[0].projects, Some(both));
    // Another name is the name in both, and in the list of what is shared.
    let named = Channel::name_pairing(&mut sam.agent, "pairing-0002", "anna").await;
    named.unwrap();
    let list = window(&sam, "links\n", |_| {}).await;
    assert!(list.contains("anna\n") && !list.contains("ana\n"), "{list}");

    sam.agent.revoke("pairing-0001").await.unwrap();
    let ended = LinkNews::Ended {
        name: "anna".into(),
        projects: vec!["payments-api".into(), "design-notes".into()],
        why: agent_inbox::share::record::End::Revoked,
        revisions: Vec::new(),
    };
    assert_eq!(Channel::link_news(&mut sam.agent), [ended]);
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    for id in ["pairing-0001", "pairing-0002"] {
        let state = sam.agent.pairing_state(id);
        assert_eq!(state, Some(&agent_inbox::pairing::PairingState::Revoked));
    }
    // Ended by the owner: the name can be had back.
    assert_eq!(
        known(&sam, "anna").await,
        Some(How::Ended { by_owner: true })
    );
    sam.agent.retire("pairing-0002").unwrap();
    assert_eq!(known(&sam, "anna").await, None);
    assert_eq!(sam.agent.pairing_state("pairing-0001"), None);
    assert_eq!(sam.agent.pairing_state("pairing-0003"), None);
}

/// Until questions through a share are built, the room carries nothing: what Ana sends there
/// is not even opened, and nothing ordinary leaves for her, also after a restart. The question
/// that came with her request is kept once, and shown nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_room_carries_no_ordinary_question_and_no_ordinary_answer() {
    use agent_inbox::{envelope, owner::Channel};
    let (mut sam, ana, link, content) = matched("quiet").await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    look(&mut sam).await;
    assert_eq!(Channel::peers(&sam.agent)[0].state, "linked");
    for _ in 0..2 {
        let before = sam.agent.dropped_total();
        let user = &sam.account.user_id;
        let asked = json!({ "msgtype": "m.text", "body": "Synthetic." });
        ana.send_encrypted(&room, user, "m.room.message", &asked)
            .await;
        // The same request once more, with the same question.
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        assert!(sam.agent.sync_once(0).await.unwrap().is_empty());
        assert_eq!(sam.agent.dropped_total(), before, "it was not looked at");
        assert!(Channel::arrived(&mut sam.agent).is_empty());

        let sent = count(&sam, Method::Put, "/send/");
        let message = json!({ "synthetic": true });
        assert!(sam
            .agent
            .send_request("pairing-0001", message.clone())
            .await
            .is_err());
        let any = envelope::Envelope::request(message);
        assert!(sam
            .agent
            .send_unguarded("pairing-0001", &any)
            .await
            .is_err());
        assert_eq!(count(&sam, Method::Put, "/send/"), sent);
        let list = window(&sam, "links\ndigits payments-api\n", |_| {}).await;
        // That one waits is said, and none of its words.
        assert!(!list.contains("\u{1d11e}"), "{list}");
        sam = restart(sam).await;
    }
}

/// A refusal of the room's creation, a 429 too, is no proof that nothing was made.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_creation_is_never_asked_again() {
    use agent_inbox::share::setup::Step;
    let (mut sam, ana, _link, _) = matched("refused").await;
    sam.tap
        .refuse(Some(("/createRoom", 429, "M_LIMIT_EXCEEDED")));
    look(&mut sam).await;
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    sam.tap.refuse(None);
    for _ in 0..2 {
        sam = restart(sam).await;
        look(&mut sam).await;
        assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    }
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 0);
    assert_eq!(sam.tap.cut_off.lock().unwrap().len(), 1, "asked once");
    let got = heard(&ana, &sam.account, &mut None).await;
    assert_eq!(kinds(&got), [Kind::Accept], "one accept, and no room");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_room_whose_answer_was_lost_is_found_and_never_made_twice() {
    use agent_inbox::share::setup::Step;
    let (mut sam, ana, link, _) = matched("lost").await;
    // The relay makes the room; its answer doesn't come through, and at first the room is
    // not in the list.
    sam.tap.rewrite(|path, answer| {
        if path.ends_with("/createRoom") {
            *answer = json!({});
        }
        if path.ends_with("/joined_rooms") {
            answer["joined_rooms"] = json!([]);
        }
    });
    look(&mut sam).await;
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    sam.tap.clear_rewrite();
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    let mut since = None;
    let got = heard(&ana, &sam.account, &mut since).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
    let room = join(&ana, &link, &got).await;
    look(&mut sam).await;
    assert_eq!(step(&sam).await, Step::Ready { room });
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 1);
}

/// Ana's request arrives while Sam is choosing files for somebody else: the copy that waits
/// for the yes is still there when Sam gives it.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_does_not_take_away_a_copy_that_waits_for_the_yes() {
    let mut sam = party("staging", "sam").await;
    let ana = person("staging", "ana").await;
    let link = share(&sam, "ana").await;
    let agreed = agree(&sam, "design-notes", "bo").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    assert!(claimed(&sam).await);
    say_yes(&sam, agreed).await;
}

/// Stopping the only share ends that share. Ana stays a contact, and gets the next project
/// without a new invitation; only then is she ended, and her name free.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_whose_only_share_was_stopped_gets_the_next_project() {
    use agent_inbox::{owner::Channel, share::acts::LinkNews, share::record::Bound};
    let (mut sam, ana, link, _) = matched("next").await;
    let mut since = None;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    join(&ana, &link, &got).await;
    look(&mut sam).await;
    let text = window(&sam, "stop payments-api\n", |_| {}).await;
    assert!(
        text.contains("Your inbox now tries to leave the connection."),
        "{text}"
    );
    look(&mut sam).await;
    let state = sam.agent.pairing_state("pairing-0001");
    assert_eq!(state, Some(&agent_inbox::pairing::PairingState::Revoked));
    let peers = Channel::peers(&sam.agent);
    assert_eq!(peers[0].state, "nothing-shared");
    assert_eq!(peers[0].projects, Some(Vec::new()));
    assert!(sam.agent.retire("pairing-0001").is_err(), "still a contact");
    let _ = Channel::link_news(&mut sam.agent);

    let mut agreed = agree(&sam, "design-notes", "ana").await;
    agreed.connected = true;
    let person = who(&ana).await;
    let relay = agent_inbox::relay::Origin::parse(&sam.account.base).unwrap();
    let bound = Bound {
        relay: link.relay().to_owned(),
        user: person.user.clone(),
        device: person.device.clone(),
        key: person.key.clone(),
        master: person.master.clone(),
    };
    let act = Act::Share {
        agreed,
        bound: Some(Box::new(bound)),
        relay,
    };
    let now = OffsetDateTime::now_utc();
    let Done::Link { link, .. } = sam.agent.share(act, now).await.unwrap() else {
        panic!("not shared");
    };
    let content = request(&link, person);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let text = window(&sam, "digits design-notes\n0482\n", |_| {}).await;
    assert!(text.contains("The digits match."), "{text}");
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    join(&ana, &link, &got).await;
    look(&mut sam).await;
    let news = Channel::link_news(&mut sam.agent);
    let known = |n: &LinkNews| matches!(n, LinkNews::Connected { known: true, .. });
    assert!(news.iter().any(known), "{news:?}");
    let peers = Channel::peers(&sam.agent);
    assert_eq!(peers[0].pairing_id, "pairing-0002", "the live one is meant");
    sam.agent.revoke("pairing-0002").await.unwrap();
    sam.agent.retire("pairing-0002").unwrap();
    assert!(Channel::peers(&sam.agent).is_empty());
}

/// What is said in the room before the owner's inbox calls it connected reaches nobody.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_said_in_the_room_before_it_is_ready_is_taken_in() {
    use agent_inbox::share::setup::Step;
    let (mut sam, ana, link, _) = matched("early").await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    // The relay does not say yet that she joined.
    sam.tap.rewrite(|path, answer| {
        if path.ends_with("/state") {
            for event in answer.as_array_mut().into_iter().flatten() {
                let whose = event["state_key"].as_str().unwrap_or_default();
                if event["type"] == "m.room.member" && whose.contains("ana") {
                    event["content"]["membership"] = json!("invite");
                }
            }
        }
    });
    let path = format!("/_matrix/client/v3/rooms/{room}/send/m.room.message/synthetic");
    let body = json!({ "msgtype": "m.text", "body": "Synthetic." });
    ana.tap.call(Method::Put, &path, Some(body)).await.unwrap();
    assert!(sam.agent.sync_once(0).await.unwrap().is_empty());
    assert!(matches!(step(&sam).await, Step::Announced { .. }));
    assert_eq!(sam.agent.pairing_room("pairing-0001"), None);
    assert_eq!(sam.agent.pairing_state("pairing-0001"), None);
    sam.tap.clear_rewrite();
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    assert_eq!(step(&sam).await, Step::Ready { room });
}

/// Every step's request fails once; after a restart the same operation goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_at_any_step_goes_on_with_the_same_room() {
    use agent_inbox::share::setup::Step;
    let (mut sam, ana, link, _) = matched("stops").await;
    for part in [
        "/signatures/upload",
        "/sendToDevice/",
        "/state",
        "/invite",
        "/sendToDevice/",
    ] {
        sam.tap.interrupt(Some(part));
        // A batch with news of the room fails as a whole, and is asked for again.
        let _ = sam.agent.sync_once(0).await;
        assert_eq!(sam.agent.pairing_room("pairing-0001"), None, "{part}");
        sam.tap.interrupt(None);
        sam = restart(sam).await;
    }
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    look(&mut sam).await;
    assert_eq!(step(&sam).await, Step::Ready { room });
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 1);
}

/// Gives the first share another end, as if it had been agreed so.
async fn ends(sam: &Party, at: OffsetDateTime) {
    let text = at.format(&time::format_description::well_known::Rfc3339);
    let mut record: Value =
        serde_json::from_slice(&sam.agent.shares().await.unwrap().bytes()).unwrap();
    record["shares"][0]["until"] = json!(text.unwrap());
    let bytes = serde_json::to_vec(&record).unwrap();
    let shares = agent_inbox::share::record::Shares::read(Some(&bytes)).unwrap();
    sam.agent.set_shares(&shares).await.unwrap();
}

/// The digits' time passes while the relay is asked about the account: nobody is connected,
/// whether the relay then answers or not.
#[tokio::test(flavor = "multi_thread")]
async fn digits_whose_time_passed_while_the_relay_was_asked_match_nothing() {
    use agent_inbox::share::record::{Entered, Look};
    for (test, answers) in [("slow", true), ("slower", false)] {
        let mut sam = party(test, "sam").await;
        let ana = person(test, "ana").await;
        let link = share(&sam, "ana").await;
        let content = request(&link, who(&ana).await);
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        look(&mut sam).await;
        // The screen was shown a day ago but for two seconds.
        let now = OffsetDateTime::now_utc();
        let act = Act::Digits {
            project: "payments-api".into(),
            whom: None,
        };
        let shown = now - Duration::hours(24) + Duration::seconds(2);
        let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, shown).await.unwrap() else {
            panic!("no digits to type");
        };
        assert!(shown.ends > OffsetDateTime::now_utc());
        let wait = std::time::Duration::from_millis(2_500);
        sam.tap.delay(Some(("/keys/query", wait)));
        if !answers {
            sam.tap.rewrite(|path, answer| {
                if path.ends_with("/keys/query") {
                    *answer = json!({ "failures": { "relay": {} } });
                }
            });
        }
        let act = Act::Enter {
            shown: Box::new(shown),
            typed: Digits::read("0482").unwrap(),
        };
        let done = sam.agent.share(act, OffsetDateTime::now_utc()).await;
        let done = done.unwrap();
        assert!(
            matches!(&done, Done::Entered(_, Entered::Moved(Look::Late))),
            "{done:?}"
        );
        let shares = sam.agent.shares().await.unwrap();
        assert!(shares.all()[0].used_by().is_none());
        assert_eq!(shares.late().count(), 1, "still to be told");
    }
}

/// The share ends while the relay is asked: nothing is signed, sent or made for it, and a
/// room that was all but ready is not connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_ends_while_the_relay_is_asked_goes_no_further() {
    use agent_inbox::{owner::Channel, share::record::Look, share::setup::Step};
    let mut sam = party("ending", "sam").await;
    let ana = person("ending", "ana").await;
    let link = share(&sam, "ana").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let days = sam.agent.shares().await.unwrap().all()[0].until();
    let act = Act::Digits {
        project: "payments-api".into(),
        whom: None,
    };
    let now = OffsetDateTime::now_utc();
    let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, now).await.unwrap() else {
        panic!("no digits to type");
    };
    let wait = std::time::Duration::from_millis(2_500);
    let before = sam.tap.calls().len();
    // The first question is the match's own; the end falls into the one before the signing.
    ends(&sam, OffsetDateTime::now_utc() + Duration::seconds(4)).await;
    sam.tap.delay(Some(("/keys/query", wait)));
    let act = Act::Enter {
        shown: Box::new(shown),
        typed: Digits::read("0482").unwrap(),
    };
    let now = OffsetDateTime::now_utc();
    Channel::share(&mut sam.agent, act, now).await.unwrap();
    sam.tap.delay(None);
    let calls = sam.tap.calls().split_off(before);
    let asked = calls.iter().filter(|c| c.path.ends_with("/keys/query"));
    assert_eq!(asked.count(), 2, "the relay was being asked");
    for part in ["/signatures/upload", "/sendToDevice/", "/createRoom"] {
        assert!(!calls.iter().any(|c| c.path.contains(part)), "{part}");
    }
    assert!(matches!(step(&sam).await, Step::NotSent {}));

    ends(&sam, days).await;
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    join(&ana, &link, &got).await;
    ends(&sam, OffsetDateTime::now_utc() + Duration::seconds(2)).await;
    sam.tap.delay(Some(("/state", wait)));
    let _ = sam.agent.sync_once(0).await;
    sam.tap.delay(None);
    assert!(matches!(step(&sam).await, Step::Announced { .. }));
    assert_eq!(sam.agent.pairing_state("pairing-0001"), None);
}

/// The clock of the connecting: right until this piece of work is done, and `then` from there
/// on. And the number of requests the relay had got by that moment.
fn late_after(
    sam: &mut Party,
    work: &'static str,
    then: OffsetDateTime,
) -> Arc<Mutex<Option<usize>>> {
    let reached = Arc::new(Mutex::new(None));
    let (seen, tap) = (reached.clone(), sam.tap.clone());
    sam.agent.set_link_clock(Some(Arc::new(move |after| {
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

/// The share's last moment comes while this inbox itself works: signing, sealing, or writing
/// that a room is asked for. At exactly that moment nothing more is asked of the relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_ends_during_our_own_work_hands_nothing_over() {
    use agent_inbox::{owner::Channel, share::record::Look, share::setup::Step};
    for (work, name) in [
        ("signing", "late-signing"),
        ("the sealing", "late-sealing"),
        ("the in-flight mark", "late-mark"),
    ] {
        let mut sam = party(name, "sam").await;
        let ana = person(name, "ana").await;
        let link = share(&sam, "ana").await;
        let content = request(&link, who(&ana).await);
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        look(&mut sam).await;
        let until = sam.agent.shares().await.unwrap().all()[0].until();
        let act = Act::Digits {
            project: "payments-api".into(),
            whom: None,
        };
        let now = OffsetDateTime::now_utc();
        let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, now).await.unwrap() else {
            panic!("no digits to type");
        };
        let reached = late_after(&mut sam, work, until);
        let act = Act::Enter {
            shown: Box::new(shown),
            typed: Digits::read("0482").unwrap(),
        };
        Channel::share(&mut sam.agent, act, now).await.unwrap();
        let at = reached.lock().unwrap().expect(work);
        let later = sam.tap.calls().split_off(at);
        assert!(later.is_empty(), "after {work}: {} requests", later.len());
        let marked = work == "the in-flight mark";
        match step(&sam).await {
            Step::NotSent {} => assert!(!marked),
            Step::InFlight { .. } => assert!(marked),
            other => panic!("after {work}: {other:?}"),
        }

        // With time again it goes on; a room marked as asked for is only looked for.
        let mut sam = restart(sam).await;
        look(&mut sam).await;
        let asked = count(&sam, Method::Post, "/createRoom");
        assert_eq!(asked, usize::from(!marked), "after {work}");
    }
}

/// The digits are typed right after an opening, before the relay has answered: they match, and
/// nothing leaves until the first answer of the relay is taken in; then all of it, in that same pass.
#[tokio::test(flavor = "multi_thread")]
async fn after_an_opening_nothing_leaves_for_a_link_before_the_first_answer() {
    use agent_inbox::{
        owner::Channel,
        share::record::{Entered, Look},
        share::setup::Step,
    };
    let mut sam = party("held", "sam").await;
    let ana = person("held", "ana").await;
    let link = share(&sam, "ana").await;
    let content = request(&link, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    look(&mut sam).await;
    let mut sam = restart(sam).await;
    let began = sam.tap.calls().len();
    sam.tap.interrupt(Some("/sync"));
    assert!(sam.agent.sync_once(0).await.is_err());
    let act = Act::Digits {
        project: "payments-api".into(),
        whom: None,
    };
    let now = OffsetDateTime::now_utc();
    let Done::Look(_, Look::Digits(shown)) = sam.agent.share(act, now).await.unwrap() else {
        panic!("no digits to type");
    };
    let act = Act::Enter {
        shown: Box::new(shown),
        typed: Digits::read("0482").unwrap(),
    };
    let done = Channel::share(&mut sam.agent, act, now).await.unwrap();
    assert!(matches!(done, Done::Entered(_, Entered::Matched { .. })));
    assert_eq!(leaving(&sam, began), 0);
    assert_eq!(step(&sam).await, Step::NotSent {});
    sam.tap.interrupt(None);
    sam.agent.sync_once(0).await.unwrap();
    let mut since = None;
    let got = heard(&ana, &sam.account, &mut since).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
    join(&ana, &link, &got).await;

    // The same request again, which comes with the first answer after an opening: it is
    // answered after that answer is taken in, and once.
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    let mut sam = restart(sam).await;
    look(&mut sam).await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut since).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
}

/// The inbox loses track of the rooms in the middle of connecting: whatever it was at, nothing
/// more leaves; and later it goes on, with one room.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_in_the_middle_of_connecting_stops_it_and_it_goes_on_later() {
    use agent_inbox::{owner::Channel, share::setup::Step};
    for (i, work) in [
        "the peer's keys",
        "signing",
        "the binding",
        "the claim",
        "the sealing",
        "the in-flight mark",
        "the room's members",
    ]
    .into_iter()
    .enumerate()
    {
        let (mut sam, ana, link, _) = matched(&format!("hold-{i}")).await;
        let (hold, tap) = (sam.agent.hold(), sam.tap.clone());
        let reached = Arc::new(Mutex::new(None));
        let seen = reached.clone();
        sam.agent.set_link_clock(Some(Arc::new(move |after| {
            let mut seen = seen.lock().unwrap();
            if after == work {
                seen.get_or_insert_with(|| tap.calls().len());
            }
            // From there on it stays so, whatever is taken in.
            if seen.is_some() {
                hold();
            }
            OffsetDateTime::now_utc()
        })));
        let _ = sam.agent.sync_once(0).await;
        let at = reached.lock().unwrap().expect(work);
        assert_eq!(leaving(&sam, at), 0, "after {work}");
        let asked = work == "the room's members";
        let made = count(&sam, Method::Post, "/createRoom");
        assert_eq!(made, usize::from(asked), "{work}");
        if !asked {
            assert_eq!(step(&sam).await, Step::NotSent {}, "{work}");
        }
        sam.agent.set_link_clock(None);
        for _ in 0..2 {
            look(&mut sam).await;
        }
        assert_eq!(count(&sam, Method::Post, "/createRoom"), 1, "{work}");
        let got = heard(&ana, &sam.account, &mut None).await;
        let last = kinds(&got).last().copied();
        assert_eq!(last, Some(Kind::Room), "{work}");
        join(&ana, &link, &got).await;
        look(&mut sam).await;
        assert!(matches!(step(&sam).await, Step::Ready { .. }), "{work}");
        assert_eq!(Channel::peers(&sam.agent).len(), 1);
    }
}

/// Somebody else's request comes too late, and its refusal is held in the middle of its sending.
/// The share is stopped before it can go on, or its time passes: nothing is claimed for it or
/// sent. If nothing changed, it is said, once, and the request is not counted again.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_that_was_put_off_is_judged_again_before_it_leaves() {
    use agent_inbox::owner::Channel;
    let run = |what: &'static str| async move {
        let name = format!("late-{what}");
        let (mut sam, _ana, link, _) = matched(&name).await;
        look(&mut sam).await;
        let eve = person(&name, "eve").await;
        let late = request(&link, who(&eve).await);
        send_direct(&eve, &sam.account, Kind::Connect.label(), &late).await;
        let (hold, tap) = (sam.agent.hold(), sam.tap.clone());
        let reached = Arc::new(Mutex::new(None));
        let seen = reached.clone();
        sam.agent.set_link_clock(Some(Arc::new(move |after| {
            if after == "the refusal" {
                hold();
                seen.lock()
                    .unwrap()
                    .get_or_insert_with(|| tap.calls().len());
            }
            OffsetDateTime::now_utc()
        })));
        let _ = sam.agent.sync_once(0).await;
        let at = reached.lock().unwrap().expect("a refusal was due");
        sam.agent.hold()();
        let share = sam.agent.shares().await.unwrap().all()[0].clone();
        assert_eq!(share.others(), 1, "{what}");
        let now = OffsetDateTime::now_utc();
        match what {
            "stopped" => {
                let act = Act::Stop {
                    project: "payments-api".into(),
                    whom: None,
                };
                Channel::share(&mut sam.agent, act, now).await.unwrap();
            }
            "ended" => {
                let end = link.until().unwrap().min(share.until());
                sam.agent.set_link_clock(Some(Arc::new(move |_| end)));
            }
            _ => {}
        }
        if what != "ended" {
            sam.agent.set_link_clock(None);
        }
        for _ in 0..2 {
            look(&mut sam).await;
        }
        let since = sam.tap.calls().split_off(at);
        let asked = |part: &str| since.iter().filter(|c| c.path.contains(part)).count();
        let sent = usize::from(what == "standing");
        assert_eq!(asked("/sendToDevice/"), sent, "{what}");
        assert!(sent == 1 || asked("/keys/claim") == 0, "{what}");
        let told = heard(&eve, &sam.account, &mut None).await;
        assert_eq!(kinds(&told), vec![Kind::Refuse; sent], "{what}");
        let shares = sam.agent.shares().await.unwrap();
        assert_eq!(shares.all()[0].others(), share.others(), "{what}");
    };
    tokio::join!(run("standing"), run("stopped"), run("ended"));
}

/// The same request again, answered up to the link's last moment and not at it, although the
/// share itself goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_request_is_answered_only_before_the_link_ends() {
    let (mut sam, ana, link, content) = matched("late-repeat").await;
    look(&mut sam).await;
    let ends = link.until().unwrap();
    assert!(ends < sam.agent.shares().await.unwrap().all()[0].until());
    for (then, answers) in [(ends, false), (ends - Duration::nanoseconds(1), true)] {
        let reached = late_after(&mut sam, "the sealing", then);
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        look(&mut sam).await;
        let at = reached.lock().unwrap().expect("a message was sealed");
        let later = sam.tap.calls().split_off(at);
        let sent = later.iter().any(|c| c.path.contains("/sendToDevice/"));
        assert_eq!(sent, answers);
    }
}

/// What is over the hourly number is not taken at all: no claim nobody is told of.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_over_the_limit_leaves_no_silent_claim() {
    use agent_inbox::owner::Channel;
    let (mut sam, ana, link, content) = matched("limit").await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    join(&ana, &link, &got).await;
    look(&mut sam).await;
    let _ = Channel::link_news(&mut sam.agent);
    let other = share_named(&sam, "design-notes", "ana-m").await;
    let label = Kind::Connect.label();
    for _ in 1..10 {
        send_direct(&ana, &sam.account, label, &content).await;
    }
    let eleventh = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, label, &eleventh).await;
    look(&mut sam).await;
    assert!(sam.agent.shares().await.unwrap().waiting().is_empty());
    assert!(Channel::link_news(&mut sam.agent).is_empty());
}

/// Somebody whose contact was ended is a stranger again, and each request counts once: the
/// tenth in the hour is still taken, and the owner is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_an_ended_contact_counts_once_and_is_told() {
    use agent_inbox::{owner::Channel, share::acts::LinkNews};
    let (mut sam, ana, link, content) = matched("ended").await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    join(&ana, &link, &got).await;
    look(&mut sam).await;
    sam.agent.revoke("pairing-0001").await.unwrap();
    let _ = Channel::link_news(&mut sam.agent);
    let other = share_named(&sam, "design-notes", "ana-m").await;
    let label = Kind::Connect.label();
    for _ in 2..10 {
        send_direct(&ana, &sam.account, label, &content).await;
    }
    let tenth = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, label, &tenth).await;
    look(&mut sam).await;
    assert_eq!(sam.agent.shares().await.unwrap().waiting().len(), 1);
    let news = Channel::link_news(&mut sam.agent);
    assert!(matches!(&news[..], [LinkNews::Used { .. }]), "{news:?}");
}

// ---- the questions of a share are kept (Decision 017) ---------------------------------

/// Connected as far as Ana can do it: she is in the room, and Sam's inbox has not looked
/// since.
async fn joined_unseen(test: &str) -> (Party, RawDevice, String) {
    let (mut sam, ana, link, _) = matched(test).await;
    look(&mut sam).await;
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    (sam, ana, room)
}

fn later(text: &str, at: OffsetDateTime) -> Question {
    Question::ask(text, at).unwrap()
}

async fn put(ana: &RawDevice, sam: &Party, room: &str, kind: &str, content: &Value) {
    let user = &sam.account.user_id;
    ana.send_encrypted(room, user, kind, content).await;
}

async fn ask(ana: &RawDevice, sam: &Party, room: &str, question: &Question) {
    let content = serde_json::from_str(&question.object()).unwrap();
    put(ana, sam, room, QUESTION, &content).await;
}

/// The texts that wait, without the first one from the connecting, and the three counts.
async fn waits(sam: &Party) -> (Vec<String>, (u32, u32, u32)) {
    let shares = sam.agent.shares().await.unwrap();
    let waiting = shares.all()[0].waiting();
    let texts = waiting.questions().skip(1).map(|q| q.text().to_owned());
    (texts.collect(), waiting.counts())
}

/// She joined and asked while his inbox was closed, more than one answer of the relay holds:
/// all of it is there when he opens it, once, and still after another start.
#[tokio::test(flavor = "multi_thread")]
async fn questions_asked_before_the_owner_looks_are_all_kept() {
    for n in [3usize, 14] {
        let (mut sam, ana, room) = joined_unseen(&format!("unseen-{n}")).await;
        let now = OffsetDateTime::now_utc();
        let texts: Vec<String> = (0..n).map(|i| format!("Synthetic question {i}?")).collect();
        for text in &texts {
            ask(&ana, &sam, &room, &later(text, now)).await;
        }
        look(&mut sam).await;
        assert_eq!(waits(&sam).await, (texts.clone(), (0, 0, 0)), "{n}");
        let mut sam = restart(sam).await;
        look(&mut sam).await;
        assert_eq!(waits(&sam).await, (texts, (0, 0, 0)), "{n}");
        assert_eq!(sam.agent.dropped_total(), 0);
    }
}

/// Good ones, wrong ones, a repeat and one that ended on its way, in one answer: each has its
/// place, nothing is counted twice, also when a write in between fails and all comes again.
#[tokio::test(flavor = "multi_thread")]
async fn each_message_gets_its_place_whichever_write_fails() {
    let (mut sam, ana, room) = joined_unseen("writes").await;
    look(&mut sam).await;
    let now = OffsetDateTime::now_utc();
    let good = [later("Synthetic one?", now), later("Synthetic two?", now)];
    ask(&ana, &sam, &room, &good[0]).await;
    let other = json!({ "msgtype": "m.text", "body": "Synthetic." });
    put(&ana, &sam, &room, "m.room.message", &other).await;
    ask(&ana, &sam, &room, &good[0]).await;
    let mut wrong: Value = serde_json::from_str(&good[1].object()).unwrap();
    wrong["more"] = json!(1);
    put(&ana, &sam, &room, QUESTION, &wrong).await;
    let old = later("Synthetic old?", now - Duration::days(8));
    ask(&ana, &sam, &room, &old).await;
    ask(&ana, &sam, &room, &good[1]).await;
    let position = stored_since(&sam);

    // The store refuses its n-th write, for every n there is.
    let mut refused = 0;
    for nth in 1.. {
        fail_at(&sam, Some(nth));
        let failed = sam.agent.sync_once(0).await.is_err();
        fail_at(&sam, None);
        if !failed {
            break;
        }
        assert_eq!(stored_since(&sam), position, "write {nth}");
        refused += 1;
        sam = restart(sam).await;
        // The other file refuses a write: a mark behind the record, then the position.
        if nth % 2 == 0 {
            let obstacle = sam.dir.join("state.json.tmp");
            std::fs::create_dir(&obstacle).unwrap();
            assert!(sam.agent.sync_once(0).await.is_err());
            std::fs::remove_dir(&obstacle).unwrap();
            assert_eq!(stored_since(&sam), position, "mark {nth}");
            sam = restart(sam).await;
        }
    }
    assert!(refused >= 3, "only {refused} writes were refused");
    let all = ["Synthetic one?", "Synthetic two?"]
        .map(String::from)
        .to_vec();
    assert_eq!(waits(&sam).await, (all.clone(), (1, 0, 2)));
    assert_ne!(stored_since(&sam), position);
    let sam = restart(sam).await;
    assert_eq!(waits(&sam).await, (all, (1, 0, 2)));
}

/// The mark of each message can't be written, one start after the other: the record is one
/// message ahead each time, and is what the next start goes by.
#[tokio::test(flavor = "multi_thread")]
async fn a_mark_that_could_not_be_written_is_made_good_at_the_next_start() {
    let (mut sam, ana, room) = joined_unseen("marks").await;
    look(&mut sam).await;
    let now = OffsetDateTime::now_utc();
    let texts: Vec<String> = (0..4).map(|i| format!("Synthetic question {i}?")).collect();
    for text in &texts {
        ask(&ana, &sam, &room, &later(text, now)).await;
    }
    for done in 1..=texts.len() {
        let obstacle = sam.dir.join("state.json.tmp");
        std::fs::create_dir(&obstacle).unwrap();
        assert!(sam.agent.sync_once(0).await.is_err());
        std::fs::remove_dir(&obstacle).unwrap();
        assert_eq!(waits(&sam).await.0, texts[..done]);
        sam = restart(sam).await;
        assert_eq!(waits(&sam).await.0, texts[..done]);
    }
    look(&mut sam).await;
    assert_eq!(waits(&sam).await, (texts, (0, 0, 0)));
}

/// Its mark could not be written, and its time runs out while the inbox is closed. At the
/// opening the mark is made good and the text goes, counted once; the relay, which still has
/// the message, brings nothing back.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_whose_time_ran_out_while_closed_leaves_a_count() {
    let (mut sam, ana, room) = joined_unseen("ran-out").await;
    look(&mut sam).await;
    let lasts = Duration::seconds(20);
    let asked = OffsetDateTime::now_utc() - Duration::days(7) + lasts;
    let question = later("Synthetic late?", asked);
    ask(&ana, &sam, &room, &question).await;
    let obstacle = sam.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    assert!(sam.agent.sync_once(0).await.is_err());
    std::fs::remove_dir(&obstacle).unwrap();
    let kept = vec!["Synthetic late?".to_owned()];
    assert_eq!(waits(&sam).await, (kept, (0, 0, 0)));
    let left = question.until() - OffsetDateTime::now_utc();
    tokio::time::sleep(left.max(Duration::ZERO).unsigned_abs()).await;

    let mut sam = restart(sam).await;
    assert_eq!(waits(&sam).await, (vec![], (1, 0, 0)));
    let dropped = sam.agent.dropped_total();
    look(&mut sam).await;
    assert_eq!(waits(&sam).await, (vec![], (1, 0, 0)));
    // By its mark, which came from the record: it was not looked into again.
    assert_eq!(sam.agent.dropped_total(), dropped + 1);
}

/// The same while the inbox is open and the relay is silent: nothing has to come for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_ends_on_time_while_the_relay_is_silent() {
    use agent_inbox::owner::Channel;
    let (mut sam, ana, room) = joined_unseen("silent").await;
    look(&mut sam).await;
    let asked = OffsetDateTime::now_utc() - Duration::days(7) + Duration::seconds(15);
    let question = later("Synthetic late?", asked);
    ask(&ana, &sam, &room, &question).await;
    look(&mut sam).await;
    assert_eq!(waits(&sam).await.0.len(), 1);
    assert_eq!(Channel::next_end(&sam.agent), Some(question.until()));
    sam.tap.interrupt(Some("/"));
    let just = Duration::nanoseconds(1);
    Channel::end_due(&mut sam.agent, question.until() - just).await;
    assert_eq!(waits(&sam).await.0.len(), 1);
    Channel::end_due(&mut sam.agent, question.until()).await;
    assert_eq!(waits(&sam).await, (vec![], (1, 0, 0)));
    assert!(Channel::next_end(&sam.agent).unwrap() > question.until());
}

/// The record can't be read at an opening, while a mark is still behind it: the inbox does not
/// open, the relay is asked nothing, and nothing is changed. When it can be read again, the mark
/// is made good.
#[tokio::test(flavor = "multi_thread")]
async fn an_inbox_whose_record_can_not_be_read_does_not_open() {
    let (mut sam, ana, room) = joined_unseen("unreadable").await;
    look(&mut sam).await;
    let question = later("Synthetic kept?", OffsetDateTime::now_utc());
    ask(&ana, &sam, &room, &question).await;
    let obstacle = sam.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    assert!(sam.agent.sync_once(0).await.is_err());
    std::fs::remove_dir(&obstacle).unwrap();
    // As a test version before this one wrote it, with a member that is no more.
    let good = values(&sam);
    let mut old = serde_json::to_value(sam.agent.shares().await.unwrap()).unwrap();
    old["shares"][0]["question"] = json!("Synthetic.");
    let old = serde_json::to_vec(&old).unwrap();
    sam.agent.set_shares_bytes(&old).await;
    let state = std::fs::read(sam.dir.join("state.json")).unwrap();
    let Party {
        account,
        tap,
        agent,
        dir,
    } = sam;
    drop(agent);
    let asked = tap.calls().len();
    let words = passphrase();
    let (user, device) = (&account.user_id, &account.device_id);
    let opened = agent_inbox::Agent::open(tap.clone(), user, device, &dir, &words, None);
    let Err(why) = opened.await else {
        panic!("opened")
    };
    let why = why.to_string();
    assert!(why.contains("the record of what is shared"), "{why}");
    let end = "The inbox did not open. The record of shares was left as it was.";
    assert!(why.contains(end), "{why}");
    assert_eq!(tap.calls().len(), asked, "the relay was asked");
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), state);

    put_values(&dir, &good);
    let agent = open(&account, &tap, &dir).await;
    let mut sam = Party {
        account,
        tap,
        agent,
        dir,
    };
    let dropped = sam.agent.dropped_total();
    look(&mut sam).await;
    let kept = vec!["Synthetic kept?".to_owned()];
    assert_eq!(waits(&sam).await, (kept, (0, 0, 0)));
    assert_eq!(sam.agent.dropped_total(), dropped + 1, "by its mark");
}

/// What the order rests on (T4): of two messages of one session, the later one given first is
/// taken in, and the earlier one is then no longer. Nothing is counted for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_changes_the_order_makes_the_earlier_question_drop() {
    let (mut sam, ana, room) = joined_unseen("order").await;
    look(&mut sam).await;
    let now = OffsetDateTime::now_utc();
    for text in ["Synthetic first?", "Synthetic second?"] {
        ask(&ana, &sam, &room, &later(text, now)).await;
    }
    let its = room.clone();
    sam.tap.rewrite(move |path, answer| {
        if path.contains("/sync") {
            if let Some(events) = common::timeline(answer, &its) {
                events.reverse();
            }
        }
    });
    let dropped = sam.agent.dropped_total();
    look(&mut sam).await;
    assert_eq!(
        waits(&sam).await,
        (vec!["Synthetic second?".into()], (0, 0, 0))
    );
    assert_eq!(sam.agent.dropped_total(), dropped + 1);
}

fn key_store(dir: &std::path::Path) -> rusqlite::Connection {
    let mut found = common::files_under(dir);
    found.retain(|f| f.extension().is_some_and(|e| e == "sqlite3"));
    let store = rusqlite::Connection::open(&found[0]).unwrap();
    store
        .busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    store
}

/// The encrypted store's single values, as they lie on the disk.
fn values(sam: &Party) -> Vec<(rusqlite::types::Value, Vec<u8>)> {
    let store = key_store(&sam.dir);
    let mut rows = store.prepare("SELECT key, value FROM kv").unwrap();
    let rows = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

fn put_values(dir: &std::path::Path, values: &[(rusqlite::types::Value, Vec<u8>)]) {
    let store = key_store(dir);
    for (key, value) in values {
        let set = "UPDATE kv SET value = ?2 WHERE key = ?1";
        store.execute(set, rusqlite::params![key, value]).unwrap();
    }
}

fn stored_since(sam: &Party) -> Value {
    let state = std::fs::read(sam.dir.join("state.json")).unwrap();
    serde_json::from_slice::<Value>(&state).unwrap()["since"].clone()
}

/// The encrypted store refuses its n-th value from now on; `None`: it takes all again.
fn fail_at(sam: &Party, nth: Option<u32>) {
    let store = key_store(&sam.dir);
    let clean = "DROP TRIGGER IF EXISTS refuse; DROP TRIGGER IF EXISTS refuse2; DROP TABLE IF EXISTS refusals;";
    store.execute_batch(clean).unwrap();
    let Some(nth) = nth else { return };
    let body = |name: &str, on: &str| {
        format!(
            "CREATE TRIGGER {name} BEFORE {on} ON kv BEGIN
               UPDATE refusals SET seen = seen + 1;
               SELECT RAISE(ABORT, 'refused') FROM refusals WHERE seen >= {nth};
             END;"
        )
    };
    let made = format!(
        "CREATE TABLE refusals (seen INTEGER); INSERT INTO refusals VALUES (0); {}",
        body("refuse", "INSERT")
    );
    store.execute_batch(&made).unwrap();
}
