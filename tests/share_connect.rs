//! Decision 017, "Connecting", on a real relay: the sharer's inbox is the program's own, the
//! other people are devices driven by hand.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use agent_inbox::share::{
    acts::{Act, Done},
    connect::{Claimant, Device, Digits, Envelope, Kind, Question},
    talk::Agreed,
    Choice, Link,
};
use common::*;
use serde_json::{json, Value};
use time::{Duration, OffsetDateTime};

const CONNECT: &str = "00112233445566778899aabbccddeeff";

/// Shares a synthetic folder with `whom`, and gives the link.
async fn share(sam: &Party, whom: &str) -> Link {
    let now = OffsetDateTime::now_utc();
    let folder = scratch(&format!("project-{whom}-{}", sam.account.device_id));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("README.md"), "Synthetic.\n").unwrap();
    let until = now + Duration::days(20);
    let invites = vec![format!("synthetic-{whom}")];
    let act = Act::AddGuests { invites, until };
    sam.agent.share(act, now).await.unwrap();
    let staged =
        agent_inbox::share::copy::stage(&folder, &Choice::ReadmeAndDocs, &sam.dir).unwrap();
    let agreed = Agreed {
        project: "payments-api".into(),
        folder: "/synthetic".into(),
        whom: whom.into(),
        from: "sam".into(),
        connected: false,
        digest: staged.snapshot.digest().to_owned(),
        revision: staged.revision,
        until,
    };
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
        "The digits match. ana is connected to payments-api: linked, not verified.",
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
