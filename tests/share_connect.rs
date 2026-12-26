//! Decision 017, "Connecting", on a real relay: the sharer's inbox is the program's own, the
//! other people are devices driven by hand.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::sync::{Arc, Mutex};

use agent_inbox::share::{
    acts::{Act, Done},
    connect::{Claimant, Device, Digits, Envelope, Kind, Question},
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
    sam.agent.sync_once(0).await.unwrap();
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
        sam.agent.sync_once(0).await.unwrap();
        assert!(!claimed(&sam).await, "{what}");
    }
    // Under another type it is no request, whatever it holds.
    send_direct(&ana, &to, Kind::Accept.label(), &good).await;
    sam.agent.sync_once(0).await.unwrap();
    assert!(!claimed(&sam).await);
    // An account with two devices: nobody can say whose digits these would be.
    let bo = person(test, "bo").await;
    let second = login_second_device(&bo.account, "SECONDDEVICE").await;
    let _second = RawDevice::new(second).await;
    send_direct(&bo, &to, label, &request(&link, who(&bo).await)).await;
    sam.agent.sync_once(0).await.unwrap();
    assert!(!claimed(&sam).await, "two devices");

    // Ana, with a question as long as there can be.
    send_direct(&ana, &to, label, &good).await;
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
        sam.agent.sync_once(0).await.unwrap();
        let again = heard(&ana, &sam.account, &mut since).await;
        assert_eq!(kinds(&again), [Kind::Accept, Kind::Room]);
        assert_eq!(again[1].1["room"], got[1].1["room"]);
        restart(sam).await
    };
    // Somebody else with the link, while the room waits: the one fixed refusal.
    let eve = person("room", "eve").await;
    let late = request(&link, who(&eve).await);
    send_direct(&eve, &sam.account, Kind::Connect.label(), &late).await;
    sam.agent.sync_once(0).await.unwrap();
    let told = heard(&eve, &sam.account, &mut None).await;
    assert_eq!(kinds(&told), [Kind::Refuse]);
    let room = join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    assert_eq!(step(&sam).await, Step::Ready { room: room.clone() });
    assert_eq!(sam.agent.pairing_room("pairing-0001"), Some(&*room));
    assert_eq!(sam.agent.pairing_room("pairing-0002"), None);
    assert_eq!(count(&sam, Method::Post, "/createRoom"), 1);
    assert_eq!(count(&sam, Method::Post, "/invite"), 1);
    let list = window(&sam, "links\n", |_| {}).await;
    assert!(list.contains("connected, until"), "{list}");

    // Somebody new with the link, now: nobody is looked at for a room that is ready.
    let bo = person("room", "bo").await;
    let late = request(&link, who(&bo).await);
    send_direct(&bo, &sam.account, Kind::Connect.label(), &late).await;
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut since).await;
    let first = join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    let news = Channel::link_news(&mut sam.agent);
    assert!(matches!(&news[0], LinkNews::Used { row, opening: false } if row.whom == "ana"));
    let connected = |project: &str, known| LinkNews::Connected {
        project: project.into(),
        name: "ana".into(),
        known,
    };
    assert_eq!(news[1..], [connected("payments-api", false)]);

    let other = share_named(&sam, "design-notes", "ana-m").await;
    let content = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut since).await;
    let second = join(&ana, &other, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    assert_ne!(first, second);
    assert_eq!(
        Channel::link_news(&mut sam.agent),
        [connected("design-notes", true)]
    );
    assert_eq!(sam.agent.pairing_room("pairing-0001"), Some(&*first));
    assert_eq!(sam.agent.pairing_room("pairing-0002"), Some(&*second));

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
    sam.agent.sync_once(0).await.unwrap();
    for id in ["pairing-0001", "pairing-0002"] {
        let state = sam.agent.pairing_state(id);
        assert_eq!(state, Some(&agent_inbox::pairing::PairingState::Revoked));
    }
    sam.agent.retire("pairing-0002").unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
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
        assert!(!list.contains("\u{1d11e}") && !list.contains("question"));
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
    sam.agent.sync_once(0).await.unwrap();
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    sam.tap.refuse(None);
    for _ in 0..2 {
        sam = restart(sam).await;
        sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    let mut sam = restart(sam).await;
    sam.agent.sync_once(0).await.unwrap();
    assert!(matches!(step(&sam).await, Step::InFlight { .. }));
    sam.tap.clear_rewrite();
    let mut sam = restart(sam).await;
    sam.agent.sync_once(0).await.unwrap();
    let mut since = None;
    let got = heard(&ana, &sam.account, &mut since).await;
    assert_eq!(kinds(&got), [Kind::Accept, Kind::Room]);
    let room = join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut since).await;
    join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    let text = window(&sam, "stop payments-api\n", |_| {}).await;
    assert!(
        text.contains("ana can't ask payments-api any more."),
        "{text}"
    );
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let text = window(&sam, "digits design-notes\n0482\n", |_| {}).await;
    assert!(text.contains("The digits match."), "{text}");
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut since).await;
    join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut None).await;
    let room = join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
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
        sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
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
        sam.agent.sync_once(0).await.unwrap();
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
        sam.agent.sync_once(0).await.unwrap();
        let asked = count(&sam, Method::Post, "/createRoom");
        assert_eq!(asked, usize::from(!marked), "after {work}");
    }
}

/// The same request again, answered up to the link's last moment and not at it, although the
/// share itself goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_request_is_answered_only_before_the_link_ends() {
    let (mut sam, ana, link, content) = matched("late-repeat").await;
    sam.agent.sync_once(0).await.unwrap();
    let ends = link.until().unwrap();
    assert!(ends < sam.agent.shares().await.unwrap().all()[0].until());
    for (then, answers) in [(ends, false), (ends - Duration::nanoseconds(1), true)] {
        let reached = late_after(&mut sam, "the sealing", then);
        send_direct(&ana, &sam.account, Kind::Connect.label(), &content).await;
        sam.agent.sync_once(0).await.unwrap();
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
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut None).await;
    join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    let _ = Channel::link_news(&mut sam.agent);
    let other = share_named(&sam, "design-notes", "ana-m").await;
    let label = Kind::Connect.label();
    for _ in 1..10 {
        send_direct(&ana, &sam.account, label, &content).await;
    }
    let eleventh = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, label, &eleventh).await;
    sam.agent.sync_once(0).await.unwrap();
    assert!(sam.agent.shares().await.unwrap().waiting().is_empty());
    assert!(Channel::link_news(&mut sam.agent).is_empty());
}

/// Somebody whose contact was ended is a stranger again, and each request counts once: the
/// tenth in the hour is still taken, and the owner is told.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_an_ended_contact_counts_once_and_is_told() {
    use agent_inbox::{owner::Channel, share::acts::LinkNews};
    let (mut sam, ana, link, content) = matched("ended").await;
    sam.agent.sync_once(0).await.unwrap();
    let got = heard(&ana, &sam.account, &mut None).await;
    join(&ana, &link, &got).await;
    sam.agent.sync_once(0).await.unwrap();
    sam.agent.revoke("pairing-0001").await.unwrap();
    let _ = Channel::link_news(&mut sam.agent);
    let other = share_named(&sam, "design-notes", "ana-m").await;
    let label = Kind::Connect.label();
    for _ in 2..10 {
        send_direct(&ana, &sam.account, label, &content).await;
    }
    let tenth = request(&other, who(&ana).await);
    send_direct(&ana, &sam.account, label, &tenth).await;
    sam.agent.sync_once(0).await.unwrap();
    assert_eq!(sam.agent.shares().await.unwrap().waiting().len(), 1);
    let news = Channel::link_news(&mut sam.agent);
    assert!(matches!(&news[..], [LinkNews::Used { .. }]), "{news:?}");
}
