//! Pairing and encrypted exchange against a local relay (issue #4, spec sections 3 to 5),
//! including a relay or a second device that misbehaves. Synthetic accounts and content.
//!
//! Each test names the spec rule it demonstrates. "Hostile relay" means the test alters
//! what the agent receives through the transport interface, which is all a relay can do.

mod common;

use std::time::Duration;

use agent_inbox::{
    agent::BindFailure,
    envelope::{Envelope, EnvelopeDrop, EVENT_TYPE},
    transport::Method,
    Agent, AgentError, DropReason, PairingState, Parsed,
};
use common::*;
use serde_json::{json, Value};

fn request() -> Value {
    example("request")["content"]["body"]["message"].clone()
}

fn reply() -> Value {
    example("reply")["content"]["body"]["task"].clone()
}

fn is_suspended(state: Option<&PairingState>) -> bool {
    matches!(state, Some(PairingState::Suspended(_)))
}

fn binding_failure<T: std::fmt::Debug>(result: Result<T, AgentError>) -> BindFailure {
    match result {
        Err(AgentError::BindingFailed(why)) => why,
        other => panic!("expected a binding failure, got {other:?}"),
    }
}

// ---- the path that must work ------------------------------------------------------

/// Issue #4: two agents pair by invite and exchange an authenticated, encrypted request
/// and reply. Also 4.1 B7: room keys were sent to the pinned device and nowhere else.
#[tokio::test(flavor = "multi_thread")]
async fn paired_agents_exchange_request_and_reply() {
    let mut alice = party("exchange", "alice").await;
    let mut bob = party("exchange", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));

    let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
    assert_eq!(got.len(), 1, "dropped: {:?}", bob.agent.dropped());
    assert_eq!(got[0].pairing_id, pb);
    assert_eq!(
        got[0].parsed,
        Parsed::Request {
            request_id: "req-0001".into(),
            message: request()
        }
    );

    let got = deliver(&mut bob, &pb, &mut alice, &Envelope::reply(reply())).await;
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
    assert_eq!(
        got[0].parsed,
        Parsed::Reply {
            in_reply_to: "req-0001".into(),
            task: reply()
        }
    );
    assert!(alice.agent.dropped().is_empty() && bob.agent.dropped().is_empty());

    let only = |p: &Party| {
        [(p.account.user_id.clone(), p.account.device_id.clone())]
            .into_iter()
            .collect()
    };
    assert_eq!(to_device_recipients(&alice.tap.calls()), only(&bob));
    assert_eq!(to_device_recipients(&bob.tap.calls()), only(&alice));
}

/// N6 of decision 001: device and identity keys live in the library's encrypted store.
/// A restarted agent keeps its identity and pairing; the store does not open without
/// the configured passphrase.
#[tokio::test(flavor = "multi_thread")]
async fn restart_keeps_identity_and_pairing_and_the_store_needs_its_key() {
    let mut alice = party("restart", "alice").await;
    let mut bob = party("restart", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let pin_before = bob.agent.pin().await.unwrap();

    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    let wrong = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        "not-the-passphrase",
        None,
    ))
    .await;
    assert!(
        matches!(wrong, Err(AgentError::StorePassphrase)),
        "store opened with the wrong passphrase, or refused it with an unclear error"
    );
    // No password on reopen: the identity already exists, nothing is uploaded again.
    let agent = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        None,
    ))
    .await
    .unwrap();
    let mut bob = Party {
        account,
        tap,
        agent,
        dir,
    };
    assert_eq!(bob.agent.pin().await.unwrap(), pin_before);
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));

    let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
    assert_eq!(got.len(), 1, "dropped: {:?}", bob.agent.dropped());
    let got = deliver(&mut bob, &pb, &mut alice, &Envelope::reply(reply())).await;
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
}

// ---- pairing refuses what does not match the pin (4.1 B1) --------------------------

/// A pin that differs from what the relay reports, in any of its three parts, pairs
/// nobody: no identity is verified, no room is created, no key is sent.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_pin_is_refused() {
    let mut alice = party("wrongpin", "alice").await;
    let mut bob = party("wrongpin", "bob").await;
    let carol = party("wrongpin", "carol").await;
    let carol_pin = carol.agent.pin().await.unwrap();
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();

    let mut forged = invite.clone();
    forged.inviter.master_key = carol_pin.master_key.clone();
    assert_eq!(
        binding_failure(bob.agent.accept_invite(&forged).await),
        BindFailure::MasterKeyMismatch
    );

    let mut forged = invite.clone();
    forged.inviter.device_key = carol_pin.device_key.clone();
    assert_eq!(
        binding_failure(bob.agent.accept_invite(&forged).await),
        BindFailure::DeviceKeyMismatch
    );

    let mut forged = invite.clone();
    forged.inviter.device_id = "OTHERDEVICE".into();
    assert_eq!(
        binding_failure(bob.agent.accept_invite(&forged).await),
        BindFailure::IncompleteKeyQuery
    );

    let calls = bob.tap.calls();
    assert!(
        !calls.iter().any(|c| c.path.contains("/createRoom")),
        "a room was created for a refused pin"
    );
    assert!(
        to_device_recipients(&calls).is_empty(),
        "a key was sent for a refused pin"
    );
    // Nothing was published about Alice either: no verification signature for her
    // identity left this agent, also when only the device part of the pin was wrong.
    let alice_user = alice.account.user_id.clone();
    assert!(
        !calls
            .iter()
            .any(|c| c.path.contains("/keys/signatures/upload")
                && c.request
                    .as_ref()
                    .is_some_and(|r| r.get(&alice_user).is_some())),
        "a verification signature was uploaded for a refused pin"
    );
}

/// Hostile relay: it answers key queries for Alice with another account's identity and
/// device keys. The library does not accept them as Alice's, so pairing fails.
#[tokio::test(flavor = "multi_thread")]
async fn relay_substituting_keys_is_refused() {
    let mut alice = party("substitute", "alice").await;
    let mut bob = party("substitute", "bob").await;
    let mallory = party("substitute", "mallory").await;
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (a, m) = (alice.account.clone(), mallory.account.clone());

    // Ask the relay, as Mallory, for Mallory's real published keys.
    let published = mallory
        .tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { &m.user_id: [] } })),
        )
        .await
        .unwrap();
    bob.tap.rewrite(move |path, response| {
        if !path.contains("/keys/query") {
            return;
        }
        for section in ["master_keys", "self_signing_keys"] {
            if response[section].get(&a.user_id).is_some() {
                response[section][&a.user_id] = published[section][&m.user_id].clone();
            }
        }
        if response["device_keys"].get(&a.user_id).is_some() {
            response["device_keys"][&a.user_id] =
                json!({ &a.device_id: published["device_keys"][&m.user_id][&m.device_id].clone() });
        }
    });
    binding_failure(bob.agent.accept_invite(&invite).await);
    assert!(!bob
        .tap
        .calls()
        .iter()
        .any(|c| c.path.contains("/createRoom")));
    assert!(to_device_recipients(&bob.tap.calls()).is_empty());
}

/// Rewrites a key answer so that `user`'s key in `section` holds the wrong number of
/// public keys: none, or one more, filed so that it sorts before or after the real one.
fn wrong_key_count(response: &mut Value, section: &str, user: &str, variant: &str, extra: &Value) {
    let Some(key) = response[section].get_mut(user) else {
        return;
    };
    let keys = key["keys"].as_object_mut().unwrap();
    match variant {
        "none" => keys.clear(),
        "extra-first" => drop(keys.insert("ed25519:!".into(), extra.clone())),
        "extra-last" => drop(keys.insert("ed25519:~".into(), extra.clone())),
        other => panic!("no such variant: {other}"),
    }
}

/// A master or self-signing key must hold exactly one public key. With none, or with one
/// more than the real one, nobody is paired: no room is created and no key is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_signing_key_without_exactly_one_public_key_pairs_nobody() {
    let mut alice = party("keycount", "alice").await;
    let mut bob = party("keycount", "bob").await;
    let mallory = party("keycount", "mallory").await;
    let extra = json!(mallory.agent.pin().await.unwrap().master_key);
    for section in ["master_keys", "self_signing_keys"] {
        for variant in ["none", "extra-first", "extra-last"] {
            let invite = alice
                .agent
                .create_invite(Duration::from_secs(600))
                .await
                .unwrap();
            let (user, extra) = (alice.account.user_id.clone(), extra.clone());
            bob.tap.rewrite(move |path, response| {
                if path.contains("/keys/query") {
                    wrong_key_count(response, section, user.as_str(), variant, &extra);
                }
            });
            assert_eq!(
                binding_failure(bob.agent.accept_invite(&invite).await),
                BindFailure::RejectedKeyAnswer,
                "{section} {variant}"
            );
            bob.tap.clear_rewrite();
        }
    }
    let calls = bob.tap.calls();
    assert!(!calls.iter().any(|c| c.path.contains("/createRoom")));
    assert!(to_device_recipients(&calls).is_empty());
}

/// An account with a device but no cross-signing identity cannot be paired, whatever
/// the pin claims.
#[tokio::test(flavor = "multi_thread")]
async fn account_without_identity_cannot_be_paired() {
    let mut bob = party("noidentity", "bob").await;
    let plain = RawDevice::new(register(relay(), "noidentity-plain", "PLAINDEVICE").await).await;
    let mut invite = bob
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    invite.inviter.user_id = plain.account.user_id.clone();
    invite.inviter.device_id = plain.account.device_id.clone();
    invite.inviter.device_key = plain.machine.identity_keys().ed25519.to_base64();
    // The relay's answer has no cross-signing identity for that account at all.
    assert_eq!(
        binding_failure(bob.agent.accept_invite(&invite).await),
        BindFailure::IncompleteKeyQuery
    );
}

/// P1: an invite is single use and expires.
#[tokio::test(flavor = "multi_thread")]
async fn invite_is_single_use_and_expires() {
    let mut alice = party("invite", "alice").await;
    let mut bob = party("invite", "bob").await;
    let mut carol = party("invite", "carol").await;

    let expired = alice.agent.create_invite(Duration::ZERO).await.unwrap();
    assert!(matches!(
        bob.agent.accept_invite(&expired).await,
        Err(AgentError::InviteExpired)
    ));

    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (_, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    alice.agent.confirm(&acceptance).await.unwrap();
    // The same invite cannot be confirmed again, by the same or another invitee.
    assert!(matches!(
        alice.agent.confirm(&acceptance).await,
        Err(AgentError::UnknownInvite | AgentError::InvalidPairingInput(_))
    ));
    let (_, second) = carol.agent.accept_invite(&invite).await.unwrap();
    assert!(matches!(
        alice.agent.confirm(&second).await,
        Err(AgentError::UnknownInvite)
    ));

    let mut unknown = second.clone();
    unknown.invite_id = "never-issued".into();
    assert!(matches!(
        alice.agent.confirm(&unknown).await,
        Err(AgentError::UnknownInvite)
    ));
}

// ---- a device that is not the pinned one (4.1 B2 to B4, T2, P5) --------------------

/// Hostile relay plus stolen password: a second device is added to Alice's account and
/// the relay hides it from Bob. It can post into the pairing room and send Bob a room
/// key, but it is not signed by Alice's pinned identity. The library refuses it; Bob
/// receives nothing.
#[tokio::test(flavor = "multi_thread")]
async fn hidden_extra_device_cannot_speak() {
    let mut alice = party("hidden", "alice").await;
    let mut bob = party("hidden", "bob").await;
    let (_pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();

    let alice_user = alice.account.user_id.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            if let Some(changed) = response
                .pointer_mut("/device_lists/changed")
                .and_then(Value::as_array_mut)
            {
                changed.retain(|u| u != &json!(alice_user));
            }
        }
        if path.contains("/keys/query") {
            if let Some(devices) = response
                .pointer_mut("/device_keys")
                .and_then(|d| d.get_mut(&alice_user))
            {
                devices.as_object_mut().unwrap().remove("EVILDEVICE");
            }
        }
    });

    let evil = RawDevice::new(login_second_device(&alice.account, "EVILDEVICE").await).await;
    let content = Envelope::request(request());
    evil.send_encrypted(&room, &bob.account.user_id, EVENT_TYPE, content.content())
        .await;

    let got = bob.agent.sync_once(500).await.unwrap();
    assert!(
        got.is_empty(),
        "accepted a message from an unpinned device: {got:?}"
    );
    assert_eq!(bob.agent.dropped(), [DropReason::UnverifiedSender]);
    // The relay hid the device, so the pairing itself was not halted; the event still was.
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
    assert!(seen_events(&bob.tap.calls(), &room)
        .iter()
        .any(|e| e["type"] == "m.room.encrypted"));
    // Nothing went to the hidden device: no room key, and none of the messages the
    // library queues by itself for a device it cannot place.
    for _ in 0..2 {
        bob.agent.sync_once(0).await.unwrap();
    }
    assert!(!to_device_recipients(&bob.tap.calls())
        .iter()
        .any(|(_, device)| device == "EVILDEVICE"));
}

/// T2: when a second device of the peer becomes visible, the pairing halts. Nothing more
/// is sent, no room key reaches the new device, and nothing more is accepted.
#[tokio::test(flavor = "multi_thread")]
async fn visible_extra_device_halts_pairing() {
    extra_device_halts_pairing("visible", false).await;
}

/// The same when it appears while the inbox is closed.
#[tokio::test(flavor = "multi_thread")]
async fn an_extra_device_halts_the_pairing_after_an_opening_too() {
    extra_device_halts_pairing("visible-later", true).await;
}

async fn extra_device_halts_pairing(test: &str, opened_again: bool) {
    let mut alice = party(test, "alice").await;
    let mut bob = party(test, "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );

    let _evil = RawDevice::new(login_second_device(&alice.account, "EVILDEVICE").await).await;
    if opened_again {
        bob = with_state(bob, |_| {}).await;
    }
    // Bob learns of the change either from sync or from the re-check before sending.
    bob.agent.sync_once(500).await.unwrap();
    let sent = bob
        .agent
        .send_unguarded(&pb, &Envelope::reply(reply()))
        .await;
    assert!(
        matches!(
            sent,
            Err(AgentError::PairingNotActive | AgentError::BindingFailed(BindFailure::ExtraDevice))
        ),
        "{sent:?}"
    );
    assert!(
        is_suspended(bob.agent.pairing_state(&pb)),
        "{:?}",
        bob.agent.pairing_state(&pb)
    );
    assert!(matches!(
        bob.agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await,
        Err(AgentError::PairingNotActive)
    ));
    assert!(
        !to_device_recipients(&bob.tap.calls())
            .iter()
            .any(|(_, device)| device == "EVILDEVICE"),
        "a room key was sent to the new device"
    );

    // Even the genuine device is no longer accepted until the owners pair again.
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .unwrap();
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());
    assert_eq!(
        bob.agent.dropped().last(),
        Some(&DropReason::PairingNotActive)
    );
}

/// P5: if the peer account's cross-signing identity is replaced, the pairing halts.
#[tokio::test(flavor = "multi_thread")]
async fn identity_reset_halts_pairing() {
    let mut alice = party("reset", "alice").await;
    let mut bob = party("reset", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;

    let attacker = RawDevice::new(login_second_device(&alice.account, "EVILDEVICE").await).await;
    attacker.reset_identity().await;

    bob.agent.sync_once(500).await.unwrap();
    let sent = bob
        .agent
        .send_unguarded(&pb, &Envelope::reply(reply()))
        .await;
    assert!(
        sent.is_err(),
        "sent to an account whose identity was replaced"
    );
    match bob.agent.pairing_state(&pb) {
        // The reset needed a second device, so either observation halts the pairing.
        Some(PairingState::Suspended(_)) => {}
        other => panic!("pairing not halted: {other:?}"),
    }
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .ok();
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());
}

// ---- events the relay alters, replays or moves (4.1 B3 to B6, T4) ------------------

/// Tampered ciphertext is discarded.
#[tokio::test(flavor = "multi_thread")]
async fn tampered_ciphertext_is_dropped() {
    let mut alice = party("tamper", "alice").await;
    let mut bob = party("tamper", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();

    bob.tap.rewrite(move |path, response| {
        if !path.contains("/sync") {
            return;
        }
        for event in timeline(response, &room).into_iter().flatten() {
            if let Some(ciphertext) = event["content"]["ciphertext"].as_str() {
                let mut bytes = ciphertext.as_bytes().to_vec();
                let i = bytes.len() / 2;
                bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
                event["content"]["ciphertext"] = json!(String::from_utf8(bytes).unwrap());
            }
        }
    });
    let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
    assert!(got.is_empty());
    assert_eq!(bob.agent.dropped(), [DropReason::Undecryptable]);
    // The library reacts to an undecryptable event by queueing messages of its own (key
    // requests, session repair). None of them leaves the agent: the only to-device
    // traffic Bob ever produced went to Alice's pinned device, or there was none.
    for _ in 0..2 {
        bob.agent.sync_once(0).await.unwrap();
    }
    let pinned = (
        alice.account.user_id.clone(),
        alice.account.device_id.clone(),
    );
    assert!(to_device_recipients(&bob.tap.calls())
        .iter()
        .all(|r| *r == pinned));
    assert!(
        !bob.tap
            .calls()
            .iter()
            .any(|c| c.path.contains("/sendToDevice/")
                && !c.path.contains("/sendToDevice/m.room.encrypted/")),
        "an automatic to-device message was sent"
    );
}

/// T4: a genuine event replayed by the relay, under a new event ID or unchanged, is
/// discarded, also after the agent restarts.
#[tokio::test(flavor = "multi_thread")]
async fn replayed_event_is_dropped() {
    let mut alice = party("replay", "alice").await;
    let mut bob = party("replay", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );

    let genuine = seen_events(&bob.tap.calls(), &room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();
    // Once under a new event ID, once exactly as it was.
    for new_id in [Some("$replayed-by-the-relay"), None] {
        let mut replayed = genuine.clone();
        if let Some(id) = new_id {
            replayed["event_id"] = json!(id);
        }
        let target = room.clone();
        bob.tap.rewrite(move |path, response| {
            if path.contains("/sync") {
                inject(response, &target, replayed.clone());
            }
        });
        let got = bob.agent.sync_once(0).await.unwrap();
        assert!(got.is_empty(), "a replayed request was accepted: {got:?}");
        assert_eq!(bob.agent.dropped().last(), Some(&DropReason::Replayed));
        bob.tap.clear_rewrite();
    }
    assert_eq!(bob.agent.dropped().len(), 2);

    // Replay protection survives a restart, and later genuine messages still arrive.
    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    let agent = open(&account, &tap, &dir).await;
    let mut bob = Party {
        account,
        tap,
        agent,
        dir,
    };
    let target = room.clone();
    let replayed = genuine.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            inject(response, &target, replayed.clone());
        }
    });
    assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
    assert_eq!(bob.agent.dropped(), [DropReason::Replayed]);
    bob.tap.clear_rewrite();
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
}

/// How many messages without their key a pairing keeps, as its state file says.
fn kept_unread(party: &Party, pairing: &str) -> usize {
    let state = std::fs::read(party.dir.join("state.json")).unwrap();
    let state: Value = serde_json::from_slice(&state).unwrap();
    let unread = &state["pairings"][pairing]["unread"];
    unread.as_array().map_or(0, Vec::len)
}

/// B4: an event counts only in the room of its own pairing. The relay moves a genuine
/// event from Carol's pairing room into Alice's, first as it is, then relabelled as
/// sent by Alice. The first is discarded. For the second no key is known in that room, so it is
/// kept unread like any message before its key (B6); Carol's key never opens it there.
#[tokio::test(flavor = "multi_thread")]
async fn event_moved_between_rooms_is_dropped() {
    let mut alice = party("moved", "alice").await;
    let mut bob = party("moved", "bob").await;
    let mut carol = party("moved", "carol").await;
    let (_pa, pb_alice) = pair(&mut alice, &mut bob).await;
    let (pc, pb_carol) = pair(&mut carol, &mut bob).await;
    let alice_room = bob.agent.pairing_room(&pb_alice).unwrap().to_owned();
    let carol_room = bob.agent.pairing_room(&pb_carol).unwrap().to_owned();

    // Bob holds Carol's session after this genuine delivery.
    let got = deliver(&mut carol, &pc, &mut bob, &Envelope::request(request())).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].pairing_id, pb_carol);
    let genuine = seen_events(&bob.tap.calls(), &carol_room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();

    let alice_user = alice.account.user_id.clone();
    for (relabel, expected) in [(false, Some(DropReason::UnpairedSender)), (true, None)] {
        let mut moved = genuine.clone();
        moved["event_id"] = json!(format!("$moved-{relabel}"));
        if relabel {
            moved["sender"] = json!(alice_user);
        }
        let target = alice_room.clone();
        bob.tap.rewrite(move |path, response| {
            if path.contains("/sync") {
                inject(response, &target, moved.clone());
            }
        });
        let got = bob.agent.sync_once(0).await.unwrap();
        assert!(got.is_empty(), "a moved event was accepted: {got:?}");
        let dropped = bob.agent.dropped().len();
        assert_eq!(dropped, 1, "the relabelled one is not judged yet");
        if let Some(expected) = expected {
            assert_eq!(bob.agent.dropped(), [expected]);
        }
        bob.tap.clear_rewrite();
    }
    let kept = [&pb_alice, &pb_carol].map(|id| kept_unread(&bob, id));
    assert_eq!(kept, [1, 0]);
    let got = deliver(&mut carol, &pc, &mut bob, &Envelope::request(request())).await;
    assert!(got.iter().all(|g| g.pairing_id == pb_carol));
    assert_eq!(
        bob.agent.pairing_state(&pb_alice),
        Some(&PairingState::Active)
    );
}

/// B5: the cleartext `sender_key` and `device_id` carry no trust. Whatever the relay
/// writes there, a genuine event is attributed to the same pairing or discarded, never
/// to another one; and Carol's values on Alice's event do not make it Carol's.
#[tokio::test(flavor = "multi_thread")]
async fn cleartext_device_fields_carry_no_trust() {
    let mut alice = party("fields", "alice").await;
    let mut bob = party("fields", "bob").await;
    let mut carol = party("fields", "carol").await;
    let (pa, pb_alice) = pair(&mut alice, &mut bob).await;
    let (pc, pb_carol) = pair(&mut carol, &mut bob).await;
    let alice_room = bob.agent.pairing_room(&pb_alice).unwrap().to_owned();
    let carol_room = bob.agent.pairing_room(&pb_carol).unwrap().to_owned();
    assert_eq!(
        deliver(&mut carol, &pc, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    let carol_event = seen_events(&bob.tap.calls(), &carol_room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();

    for variant in ["carol", "garbage", "removed"] {
        let room = alice_room.clone();
        let carol_content = carol_event["content"].clone();
        bob.tap.rewrite(move |path, response| {
            if !path.contains("/sync") {
                return;
            }
            for event in timeline(response, &room).into_iter().flatten() {
                if event["type"] != "m.room.encrypted" {
                    continue;
                }
                let content = event["content"].as_object_mut().unwrap();
                for field in ["sender_key", "device_id"] {
                    match variant {
                        "carol" => content.insert(field.into(), carol_content[field].clone()),
                        "garbage" => content.insert(
                            field.into(),
                            json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
                        ),
                        _ => content.remove(field),
                    };
                }
            }
        });
        let dropped_before = bob.agent.dropped_total();
        let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
        let dropped = bob.agent.dropped_total() - dropped_before;
        assert_eq!(
            got.len() as u64 + dropped,
            1,
            "{variant}: event neither accepted nor discarded exactly once"
        );
        assert!(
            got.iter().all(|r| r.pairing_id == pb_alice),
            "{variant}: attributed to another pairing: {got:?}"
        );
        bob.tap.clear_rewrite();
    }
}

/// T2: a third member in the pairing room halts the pairing.
#[tokio::test(flavor = "multi_thread")]
async fn third_member_halts_pairing() {
    let mut alice = party("third", "alice").await;
    let mut bob = party("third", "bob").await;
    let carol = party("third", "carol").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();

    // The relay (or a careless member) brings a third account into the room.
    alice
        .tap
        .raw(
            Method::Post,
            &format!("/_matrix/client/v3/rooms/{room}/invite"),
            Some(json!({ "user_id": carol.account.user_id })),
        )
        .await
        .unwrap();
    bob.agent.sync_once(500).await.unwrap();
    assert!(
        is_suspended(bob.agent.pairing_state(&pb)),
        "{:?}",
        bob.agent.pairing_state(&pb)
    );
    assert!(matches!(
        bob.agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await,
        Err(AgentError::PairingNotActive)
    ));

    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .ok();
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());
}

/// Decision 015, 3: the side that accepted is told once that the other side's account
/// joined the pairing room, after the batch that showed it, if the pairing is active then.
#[tokio::test(flavor = "multi_thread")]
async fn the_accepter_is_told_once_when_the_peer_joins() {
    use agent_inbox::owner::Channel;
    let mut alice = party("joined", "alice").await;
    let mut bob = party("joined", "bob").await;
    // pair(): Alice invites, Bob accepts, Alice confirms and joins, then Bob syncs.
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(Channel::joined(&mut bob.agent), vec![pb.clone()]);
    assert!(Channel::joined(&mut bob.agent).is_empty(), "told twice");
    // The side that confirmed is not told it.
    assert!(Channel::joined(&mut alice.agent).is_empty());
    let _ = pa;
}

/// Decision 015, 3, and T2: the other side's account joining and a third member, in the same
/// batch: the pairing is suspended, and nothing tells the owner it is paired.
#[tokio::test(flavor = "multi_thread")]
async fn a_join_with_a_third_member_in_the_same_batch_tells_nothing() {
    use agent_inbox::owner::Channel;
    let mut alice = party("joinbatch", "alice").await;
    let mut bob = party("joinbatch", "bob").await;
    let carol = party("joinbatch", "carol").await;
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (pb, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    let pa = alice.agent.confirm(&acceptance).await.unwrap();
    // Alice joins the room Bob made; Bob does not sync meanwhile.
    for _ in 0..20 {
        alice.agent.sync_once(200).await.unwrap();
        if alice.agent.pairing_state(&pa) == Some(&PairingState::Active) {
            break;
        }
    }
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    // Then a third account is brought in, still before Bob syncs.
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    alice
        .tap
        .raw(
            Method::Post,
            &format!("/_matrix/client/v3/rooms/{room}/invite"),
            Some(json!({ "user_id": carol.account.user_id })),
        )
        .await
        .unwrap();
    // One batch holds both: Alice's join and Carol's invitation.
    bob.agent.sync_once(500).await.unwrap();
    assert!(
        is_suspended(bob.agent.pairing_state(&pb)),
        "{:?}",
        bob.agent.pairing_state(&pb)
    );
    assert!(
        Channel::joined(&mut bob.agent).is_empty(),
        "a positive notice was queued"
    );
    // Later batches do not tell it either.
    bob.agent.sync_once(200).await.ok();
    assert!(Channel::joined(&mut bob.agent).is_empty());
}

/// P6: an account that is not paired cannot reach the agent. Its room invitation is
/// never joined and nothing it sends is processed or answered.
#[tokio::test(flavor = "multi_thread")]
async fn stranger_cannot_reach_agent() {
    let mut bob = party("stranger", "bob").await;
    let stranger =
        RawDevice::new(register(relay(), "stranger-mallory", "MALLORYDEVICE").await).await;
    let created = stranger
        .tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/createRoom",
            Some(json!({
                "preset": "private_chat",
                "invite": [bob.account.user_id],
                "initial_state": [{ "type": "m.room.encryption", "state_key": "", "content": { "algorithm": "m.megolm.v1.aes-sha2" } }]
            })),
        )
        .await
        .unwrap();
    let room = created["room_id"].as_str().unwrap();
    stranger
        .send_encrypted(
            room,
            &bob.account.user_id,
            EVENT_TYPE,
            Envelope::request(request()).content(),
        )
        .await;

    let before = bob.tap.calls().len();
    for _ in 0..2 {
        assert!(bob.agent.sync_once(300).await.unwrap().is_empty());
    }
    let after = bob.tap.calls();
    assert!(
        !after[before..].iter().any(|c| c.path.contains("/join")),
        "joined a stranger's room"
    );
    assert!(
        !after[before..].iter().any(|c| c.path.contains("/send/")),
        "answered a stranger"
    );
}

/// An event of our type that is not encrypted is discarded.
#[tokio::test(flavor = "multi_thread")]
async fn unencrypted_event_is_dropped() {
    let mut alice = party("clear", "alice").await;
    let mut bob = party("clear", "bob").await;
    let (_pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let content = json!({ "aip": "0.1", "kind": "request", "body": { "message": { "messageId": "clear-0001" } } });
    alice
        .tap
        .raw(
            Method::Put,
            &format!("/_matrix/client/v3/rooms/{room}/send/{EVENT_TYPE}/clear-txn"),
            Some(content),
        )
        .await
        .unwrap();
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());
    assert_eq!(bob.agent.dropped(), [DropReason::NotEncrypted]);
}

/// P7: revocation is local and immediate. A revoked pairing neither sends nor accepts.
#[tokio::test(flavor = "multi_thread")]
async fn revoked_pairing_neither_sends_nor_accepts() {
    let mut alice = party("revoke", "alice").await;
    let mut bob = party("revoke", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    bob.agent.revoke(&pb).await.unwrap();
    assert!(matches!(
        bob.agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await,
        Err(AgentError::PairingNotActive)
    ));
    let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
    assert!(got.is_empty());
    assert_eq!(bob.agent.dropped(), [DropReason::PairingNotActive]);
}

// ---- fail closed on what is not understood (E2, 8.2 response table) ----------------

/// An unsupported version with a usable request ID gets one `unsupported` reply. An
/// unknown kind, and a request without a usable ID, get no response at all.
#[tokio::test(flavor = "multi_thread")]
async fn unknown_version_gets_unsupported_and_unknown_kind_gets_nothing() {
    let mut alice = party("failclosed", "alice").await;
    let mut bob = party("failclosed", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;

    let mut future = Envelope::request(request()).content().clone();
    future["aip"] = json!("9.9");
    assert!(deliver(&mut alice, &pa, &mut bob, &Envelope::raw(future))
        .await
        .is_empty());
    let got = alice.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
    let Parsed::Reply { in_reply_to, task } = &got[0].parsed else {
        panic!("{got:?}")
    };
    assert_eq!(in_reply_to, "req-0001");
    assert_eq!(task["status"]["state"], "TASK_STATE_REJECTED");
    assert_eq!(
        task["metadata"]["urn:agent-inbox:v0:reply"]["outcome"],
        "unsupported"
    );
    assert!(task.get("artifacts").is_none());

    let sends = |p: &Party| {
        p.tap
            .calls()
            .iter()
            .filter(|c| c.path.contains("/send/m.room.encrypted/"))
            .count()
    };
    let before = sends(&bob);
    let mut unknown = Envelope::request(request()).content().clone();
    unknown["kind"] = json!("subscribe");
    assert!(deliver(&mut alice, &pa, &mut bob, &Envelope::raw(unknown))
        .await
        .is_empty());
    let mut no_id = Envelope::request(request()).content().clone();
    no_id["body"]["message"]["messageId"] = json!("not a usable id");
    assert!(deliver(&mut alice, &pa, &mut bob, &Envelope::raw(no_id))
        .await
        .is_empty());
    assert_eq!(
        bob.agent.dropped(),
        [
            DropReason::Envelope(EnvelopeDrop::UnknownKind),
            DropReason::Envelope(EnvelopeDrop::NoUsableRequestId)
        ]
    );
    assert_eq!(
        sends(&bob),
        before,
        "a response was sent for something that must get none"
    );
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
}

// ---- what the relay sees (section 9, issue #4) --------------------------------------

/// The relay stores and logs only ciphertext and the metadata of spec section 9.
///
/// Runs on a relay of its own so that every file it wrote can be searched. The search is
/// proven first: a deliberately unencrypted synthetic message (the canary) is sent
/// through the same relay and must be found in its storage. Only then does "not found"
/// mean anything for the protocol's own content.
#[tokio::test(flavor = "multi_thread")]
async fn relay_sees_only_ciphertext_and_listed_metadata() {
    let private_relay = start_relay("relay-capture");
    let mut alice = party_on(&private_relay, "capture", "alice").await;
    let mut bob = party_on(&private_relay, "capture", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    assert_eq!(
        deliver(&mut bob, &pb, &mut alice, &Envelope::reply(reply()))
            .await
            .len(),
        1
    );
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();

    // Positive control: an unencrypted message in the same room, outside the protocol.
    let canary = format!("CANARY-unencrypted-synthetic-{}", std::process::id());
    alice
        .tap
        .raw(
            Method::Put,
            &format!("/_matrix/client/v3/rooms/{room}/send/m.room.message/canary-txn"),
            Some(json!({ "msgtype": "m.text", "body": canary })),
        )
        .await
        .unwrap();
    // Bob ignores it: it is not this protocol's event.
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());

    // Everything from inside the envelope that must never reach the relay.
    let needles = [
        "example-garden-app",
        "What deadline did we agree for the seed order?",
        "Seed order is due on 2030-03-01.",
        "note:example-001",
        "fact.lookup",
        "req-0001",
        "task-0001",
        "urn:agent-inbox",
        "agent_inbox",
        "TASK_STATE",
        "inReplyTo",
    ];

    // 1. Every request body the agents sent to the relay and every response it returned.
    let calls: Vec<Call> = alice
        .tap
        .calls()
        .into_iter()
        .chain(bob.tap.calls())
        .collect();
    for call in &calls {
        let text = format!(
            "{} {} {}",
            call.path,
            call.request.clone().unwrap_or_default(),
            call.response
        );
        for needle in needles {
            assert!(
                !text.contains(needle),
                "{needle:?} reached the relay in {}",
                call.path
            );
        }
    }
    // Control for (1): the canary did come back to Bob through the same recorded channel.
    assert!(
        bob.tap
            .calls()
            .iter()
            .any(|c| c.response.to_string().contains(&canary)),
        "the recorded traffic does not show an unencrypted message, so it proves nothing"
    );

    // 2. Every file the relay wrote: database, write-ahead log, server log.
    let files = files_under(&private_relay.dir);
    let mut searched = 0;
    let mut canary_files = Vec::new();
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        searched += bytes.len();
        if contains(&bytes, &canary) {
            canary_files.push(path.clone());
        }
        for needle in needles {
            assert!(
                !contains(&bytes, needle),
                "{needle:?} found in the relay's {}",
                path.display()
            );
        }
    }
    assert!(
        !canary_files.is_empty(),
        "the unencrypted canary was not found in {} relay files ({searched} bytes): the search cannot see stored content",
        files.len()
    );
    assert!(
        files.iter().any(|f| f.ends_with("homeserver.log")),
        "the relay's log was not searched"
    );

    // 3. The cleartext fields of a protocol message event are exactly these (B5, section 9).
    let sent: Vec<&Call> = calls.iter().filter(|c| c.path.contains("/send/")).collect();
    assert_eq!(sent.len(), 2);
    for call in sent {
        assert!(
            call.path.contains("/send/m.room.encrypted/"),
            "cleartext event type sent: {}",
            call.path
        );
        let mut fields: Vec<&str> = call
            .request
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "algorithm",
                "ciphertext",
                "device_id",
                "sender_key",
                "session_id"
            ]
        );
    }

    // 4. Only these client-server operations were used: no receipts, typing, key backup,
    //    pushers, profile or relations (M2, T5, 8.6).
    let allowed = [
        "/keys/upload",
        "/keys/query",
        "/keys/claim",
        "/keys/device_signing/upload",
        "/keys/signatures/upload",
        "/sendToDevice/m.room.encrypted/",
        "/createRoom",
        "/join",
        "/sync",
        "/messages?dir=",
        "/send/m.room.encrypted/",
    ];
    for call in &calls {
        assert!(
            allowed.iter().any(|a| call.path.contains(a)),
            "unexpected relay operation: {}",
            call.path
        );
    }

    // 5. Setup and pairing metadata of section 9, as actually uploaded: each agent
    //    published its cross-signing keys once, and signed its peer's master key.
    for (me, peer) in [(&alice, &bob), (&bob, &alice)] {
        let mine = me.tap.calls();
        let identity_uploads = mine
            .iter()
            .filter(|c| c.path.contains("/keys/device_signing/upload"))
            .count();
        assert_eq!(
            identity_uploads, 1,
            "{} identity uploads",
            me.account.user_id
        );
        let verified_peer = mine.iter().any(|c| {
            c.path.contains("/keys/signatures/upload")
                && c.request
                    .as_ref()
                    .is_some_and(|r| r.get(&peer.account.user_id).is_some())
        });
        assert!(
            verified_peer,
            "{} did not publish a signature over its peer's identity",
            me.account.user_id
        );
    }

    // 6. Room state has nothing that names an owner, a peer or a project (M1).
    let state = alice
        .tap
        .raw(
            Method::Get,
            &format!("/_matrix/client/v3/rooms/{room}/state"),
            None,
        )
        .await
        .unwrap();
    let mut types: Vec<&str> = state
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    types.sort();
    types.dedup();
    for forbidden in [
        "m.room.name",
        "m.room.topic",
        "m.room.avatar",
        "m.room.canonical_alias",
    ] {
        assert!(
            !types.contains(&forbidden),
            "room state contains {forbidden}"
        );
    }
    assert!(types.contains(&"m.room.encryption"));
}

// ---- transport replay admission (T4) ------------------------------------------------

fn request_with_id(id: &str) -> Value {
    let mut message = request();
    message["messageId"] = json!(id);
    message
}

fn since_on_disk(party: &Party) -> Value {
    let state: Value =
        serde_json::from_slice(&std::fs::read(party.dir.join("state.json")).unwrap()).unwrap();
    state["since"].clone()
}

/// A hostile relay sends a /sync response with a sync position that is too long, with its
/// to-device section in another structure, or with the pairing room's part in a shape the
/// agent does not read. The response is refused as a whole before any of it is used:
/// nothing is received or dropped, no further call goes to the relay (nothing reached the
/// encryption library that would send), and no new sync position is saved. Here the next
/// honest sync, from the same position, delivers the request exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_malformed_sync_is_refused_whole_and_its_position_not_saved() {
    let spoil_position: fn(&mut Value, &str) = |sync, _| {
        sync["next_batch"] = json!("s".repeat(agent_inbox::agent::MAX_SYNC_TOKEN + 1));
    };
    let spoil_to_device: fn(&mut Value, &str) = |sync, _| {
        sync["to_device"] = json!([{ "events": [] }]);
    };
    let spoil_room: fn(&mut Value, &str) = |sync, room| {
        sync["rooms"]["join"][room]["timeline"] = json!(["not a timeline"]);
    };
    for (case, spoil) in [
        ("position", spoil_position),
        ("to-device", spoil_to_device),
        ("room", spoil_room),
    ] {
        let mut alice = party(&format!("badsync-{case}"), "alice").await;
        let mut bob = party(&format!("badsync-{case}"), "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        let dropped = bob.agent.dropped_total();

        alice
            .agent
            .send_unguarded(&pa, &Envelope::request(request()))
            .await
            .unwrap();
        let spoiled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = spoiled.clone();
        bob.tap.rewrite(move |path, response| {
            // Only a response that carries the request, so that it is the one refused.
            if path.contains("/sync") && timeline(response, &room).is_some_and(|t| !t.is_empty()) {
                spoil(response, &room);
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        // Syncs before the spoiled response carry nothing; the position before the
        // refused one is the one that must stay.
        let mut refused = None;
        for _ in 0..10 {
            let since = since_on_disk(&bob);
            let before = bob.tap.calls().len();
            match bob.agent.sync_once(500).await {
                Err(AgentError::Protocol("sync")) => {
                    refused = Some((since, before));
                    break;
                }
                Ok(got) => assert!(
                    got.is_empty(),
                    "{case}: received before the spoiled response"
                ),
                Err(e) => panic!("{case}: {e:?}"),
            }
        }
        let (since, before) = refused.unwrap_or_else(|| panic!("{case}: never refused"));
        assert!(spoiled.load(std::sync::atomic::Ordering::SeqCst), "{case}");
        let after: Vec<String> = bob.tap.calls()[before..]
            .iter()
            .map(|c| c.path.clone())
            .collect();
        assert!(
            after.iter().all(|p| p.contains("/sync")),
            "{case}: {after:?}"
        );
        assert_eq!(
            since_on_disk(&bob),
            since,
            "{case}: the sync position moved"
        );
        assert_eq!(bob.agent.dropped_total(), dropped, "{case}");

        bob.tap.clear_rewrite();
        let got = bob.agent.sync_once(500).await.unwrap();
        assert_eq!(got.len(), 1, "{case}: dropped {:?}", bob.agent.dropped());
        assert_eq!(
            got[0].parsed,
            Parsed::Request {
                request_id: "req-0001".into(),
                message: request()
            }
        );
        assert_ne!(since_on_disk(&bob), since, "{case}");
    }
}

fn marks_on_disk(party: &Party, pairing: &str) -> Vec<u64> {
    let state: Value =
        serde_json::from_slice(&std::fs::read(party.dir.join("state.json")).unwrap()).unwrap();
    state["pairings"][pairing]["replay_marks"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_u64().unwrap())
        .collect()
}

/// T4 (2), (3): the relay delivers two genuine messages in the wrong order. The later
/// one is admitted; the earlier one, arriving after it, is dropped although it was never
/// seen. A later, higher index is admitted again. After each admission the mark is
/// already in the state file on disk.
#[tokio::test(flavor = "multi_thread")]
async fn reordered_delivery_admits_only_ascending_indices() {
    let mut alice = party("reorder", "alice").await;
    let mut bob = party("reorder", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();

    let got = deliver(
        &mut alice,
        &pa,
        &mut bob,
        &Envelope::request(request_with_id("req-first")),
    )
    .await;
    assert_eq!(got.len(), 1);
    assert_eq!(
        marks_on_disk(&bob, &pb),
        [0],
        "the mark was not on disk when the envelope was handed on"
    );

    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request_with_id("req-second")))
        .await
        .unwrap();
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request_with_id("req-third")))
        .await
        .unwrap();
    let target = room.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            if let Some(events) = timeline(response, &target) {
                events.reverse();
            }
        }
    });
    let got = bob.agent.sync_once(500).await.unwrap();
    bob.tap.clear_rewrite();
    let ids: Vec<&str> = got
        .iter()
        .map(|r| match &r.parsed {
            Parsed::Request { request_id, .. } => request_id.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, ["req-third"], "dropped: {:?}", bob.agent.dropped());
    assert_eq!(bob.agent.dropped(), [DropReason::Replayed]);
    assert_eq!(marks_on_disk(&bob, &pb), [2]);

    let got = deliver(
        &mut alice,
        &pa,
        &mut bob,
        &Envelope::request(request_with_id("req-fourth")),
    )
    .await;
    assert_eq!(
        got.len(),
        1,
        "a later, higher index was not admitted: {:?}",
        bob.agent.dropped()
    );
    assert_eq!(marks_on_disk(&bob, &pb), [3]);
}

/// T4 (6): replay state that is missing or unreadable means nothing is accepted. With
/// the marks removed from a stored pairing, or the state file damaged, the agent does
/// not load that state at all.
#[tokio::test(flavor = "multi_thread")]
async fn unavailable_replay_state_means_nothing_is_accepted() {
    let mut alice = party("nomarks", "alice").await;
    let mut bob = party("nomarks", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );

    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    let path = dir.join("state.json");
    let intact = std::fs::read(&path).unwrap();
    let reopen = || {
        common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            "",
            None,
        ))
    };
    let reopen_ok = |pass: String| {
        let (tap, account, dir) = (tap.clone(), account.clone(), dir.clone());
        async move {
            common::spawn_guard::quietly_async(Agent::open(
                tap,
                &account.user_id,
                &account.device_id,
                &dir,
                &pass,
                None,
            ))
            .await
        }
    };
    let _ = reopen;

    let mut without_marks: Value = serde_json::from_slice(&intact).unwrap();
    without_marks["pairings"][&pb]
        .as_object_mut()
        .unwrap()
        .remove("replay_marks")
        .unwrap();
    std::fs::write(&path, serde_json::to_vec(&without_marks).unwrap()).unwrap();
    assert!(
        matches!(reopen_ok(passphrase()).await, Err(AgentError::State(_))),
        "loaded a pairing without replay marks"
    );

    std::fs::write(&path, &intact[..intact.len() / 2]).unwrap();
    assert!(
        matches!(reopen_ok(passphrase()).await, Err(AgentError::State(_))),
        "loaded a damaged state file"
    );

    // With the intact state back, the agent works again and still refuses the old message.
    std::fs::write(&path, &intact).unwrap();
    let agent = reopen_ok(passphrase()).await.unwrap();
    let mut bob = Party {
        account,
        tap,
        agent,
        dir,
    };
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let old = seen_events(&bob.tap.calls(), &room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();
    let target = room.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            inject(response, &target, old.clone());
        }
    });
    assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
    assert_eq!(bob.agent.dropped(), [DropReason::Replayed]);
}

// ---- room binding in the handshake (section 4, T4) ------------------------------------

/// Paths of the join requests the relay accepted.
fn join_calls(party: &Party) -> Vec<String> {
    party
        .tap
        .calls()
        .into_iter()
        .filter(|c| c.path.ends_with("/join"))
        .map(|c| c.path)
        .collect()
}

/// The inviter joins exactly the room named in the out-of-band acceptance. A relay that
/// hides that room's invitation and shows another room from the same account changes
/// nothing: the decoy is never joined, the named room is.
#[tokio::test(flavor = "multi_thread")]
async fn pairing_joins_only_the_room_named_in_the_acceptance() {
    let mut alice = party("roombind", "alice").await;
    let mut bob = party("roombind", "bob").await;
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (pb, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    let named_room = acceptance.room_id.clone();

    // A second room from Bob's account, inviting Alice: what a hostile relay could offer.
    let decoy = bob
        .tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/createRoom",
            Some(json!({ "preset": "private_chat", "invite": [alice.account.user_id] })),
        )
        .await
        .unwrap();
    let decoy_room = decoy["room_id"].as_str().unwrap().to_owned();
    assert_ne!(decoy_room, named_room);

    // Alice even syncs before her owner hands her the acceptance: nothing is joined.
    alice.agent.sync_once(300).await.unwrap();
    assert_eq!(
        join_calls(&alice).len(),
        0,
        "joined a room before any acceptance"
    );

    let pa = alice.agent.confirm(&acceptance).await.unwrap();
    let hidden = named_room.clone();
    alice.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            if let Some(invites) = response
                .pointer_mut("/rooms/invite")
                .and_then(Value::as_object_mut)
            {
                invites.remove(&hidden);
            }
        }
    });
    for _ in 0..10 {
        alice.agent.sync_once(300).await.unwrap();
        if alice.agent.pairing_state(&pa) == Some(&PairingState::Active) {
            break;
        }
    }
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    assert_eq!(alice.agent.pairing_room(&pa), Some(named_room.as_str()));
    let decoy_key = decoy_room
        .trim_start_matches('!')
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    let joins = join_calls(&alice);
    assert_eq!(joins.len(), 1, "{joins:?}");
    assert!(!joins[0].contains(&decoy_key), "joined the decoy room");
    alice.tap.clear_rewrite();

    bob.agent.sync_once(0).await.unwrap();
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    assert_eq!(bob.agent.pairing_room(&pb), Some(named_room.as_str()));
}

/// A room that belonged to an earlier pairing is never used again, on either side, so
/// its old sessions cannot meet an empty replay history. After a genuine re-pairing in a
/// new room, a message from the old room is not accepted there.
#[tokio::test(flavor = "multi_thread")]
async fn old_room_is_refused_when_pairing_again() {
    let mut alice = party("repair", "alice").await;
    let mut bob = party("repair", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let old_room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    let old_event = seen_events(&bob.tap.calls(), &old_room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();
    alice.agent.revoke(&pa).await.unwrap();
    bob.agent.revoke(&pb).await.unwrap();

    // Invitee side: the relay answers createRoom with the old room.
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let reused = old_room.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/createRoom") {
            response["room_id"] = json!(reused);
        }
    });
    assert!(matches!(
        bob.agent.accept_invite(&invite).await,
        Err(AgentError::InvalidPairingInput(_))
    ));
    bob.tap.clear_rewrite();

    // Inviter side: an acceptance that names the old room.
    let (pb2, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    assert_ne!(acceptance.room_id, old_room);
    let mut forged = acceptance.clone();
    forged.room_id = old_room.clone();
    assert!(matches!(
        alice.agent.confirm(&forged).await,
        Err(AgentError::InvalidPairingInput(_))
    ));

    // The genuine acceptance still works, in the new room.
    let pa2 = alice.agent.confirm(&acceptance).await.unwrap();
    for _ in 0..10 {
        alice.agent.sync_once(300).await.unwrap();
        if alice.agent.pairing_state(&pa2) == Some(&PairingState::Active) {
            break;
        }
    }
    assert_eq!(
        alice.agent.pairing_room(&pa2),
        Some(acceptance.room_id.as_str())
    );
    bob.agent.sync_once(0).await.unwrap();
    assert_eq!(
        deliver(&mut alice, &pa2, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );

    // The relay replays the old room's message into the new room: not accepted. The agent has
    // no key for it there, so it waits unread (B6), and is no more read with the next answer.
    let new_room = acceptance.room_id.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            inject(response, &new_room, old_event.clone());
        }
    });
    let dropped_before = bob.agent.dropped().len();
    for _ in 0..2 {
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
        assert_eq!(kept_unread(&bob, &pb2), 1);
    }
    assert_eq!(bob.agent.dropped().len(), dropped_before);
    assert_eq!(bob.agent.pairing_state(&pb2), Some(&PairingState::Active));
}

// ---- one writer, and failing closed on state (T4) -------------------------------------

/// A store can be open in one agent only.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_cannot_be_opened_twice() {
    let bob = party("onewriter", "bob").await;
    let second = common::spawn_guard::quietly_async(Agent::open(
        bob.tap.clone(),
        &bob.account.user_id,
        &bob.account.device_id,
        &bob.dir,
        &passphrase(),
        None,
    ))
    .await;
    assert!(
        matches!(second, Err(AgentError::StoreBusy)),
        "a second agent opened the same store"
    );
    // Once the first is gone, the store opens again.
    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    common::spawn_guard::quietly_async(Agent::open(
        tap,
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        None,
    ))
    .await
    .unwrap();
}

/// If the state file is gone while the key store survives, pairings and replay marks are
/// lost but old session keys are still usable. The agent refuses to start as if fresh.
#[tokio::test(flavor = "multi_thread")]
async fn missing_state_with_surviving_key_store_is_refused() {
    let mut alice = party("nostate", "alice").await;
    let mut bob = party("nostate", "bob").await;
    let (pa, _pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    std::fs::remove_file(dir.join("state.json")).unwrap();
    let reopened = common::spawn_guard::quietly_async(Agent::open(
        tap,
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        None,
    ))
    .await;
    assert!(
        matches!(reopened, Err(AgentError::State(_))),
        "started without state although keys exist"
    );
}

/// The store directory is for its owner only, and the agent does not open one that is
/// not. A store the agent makes itself is created with mode 0700, also when the
/// process's default would be looser. An existing store whose directory group or
/// others can get into is refused before the store is opened and before the relay is
/// asked anything; with the mode put right it opens again (positive control).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_store_directory_open_to_others_is_not_opened() {
    use std::os::unix::fs::PermissionsExt;
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    let chmod = |path: &std::path::Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };

    // A store the agent creates: the directory does not exist beforehand.
    let account = register(relay(), "storedir-new", "NEWDEVICE").await;
    let parent = scratch("storedir-new");
    let fresh = parent.join("made-by-the-agent");
    let tap = Tap::new(&account);
    let agent = open(&account, &tap, &fresh).await;
    assert_eq!(mode(&fresh), 0o700);
    assert_eq!(mode(&fresh.join("crypto")), 0o700);
    drop(agent);

    // The same store, opened up by something else.
    for loose in [0o770, 0o750, 0o707] {
        chmod(&fresh, loose);
        let asked = tap.calls().len();
        let refused = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &fresh,
            &common::passphrase(),
            Some(&account.password),
        ))
        .await;
        assert!(
            matches!(&refused, Err(AgentError::StoreUnsafe(why)) if why.contains("must be mode 700")),
            "{loose:o}: opened, or refused for another reason"
        );
        assert_eq!(tap.calls().len(), asked, "{loose:o}: the relay was asked");
    }
    chmod(&fresh, 0o700);
    drop(open(&account, &tap, &fresh).await);

    // The same store reached through a link that lies in a directory others can
    // write; and a new store behind that link. Both are refused before the relay is
    // asked anything, and nothing is created behind the link.
    let open_dir = parent.join("open-to-all");
    std::fs::create_dir(&open_dir).unwrap();
    chmod(&open_dir, 0o777);
    std::os::unix::fs::symlink(&parent, open_dir.join("link")).unwrap();
    for alias in [
        open_dir.join("link").join("made-by-the-agent"),
        open_dir.join("link").join("new-store"),
    ] {
        let asked = tap.calls().len();
        let refused = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &alias,
            &common::passphrase(),
            Some(&account.password),
        ))
        .await;
        assert!(
            matches!(&refused, Err(AgentError::StoreUnsafe(why)) if why.contains("link")),
            "{}: opened, or refused for another reason",
            alias.display()
        );
        assert_eq!(tap.calls().len(), asked, "the relay was asked");
    }
    assert!(!parent.join("new-store").exists(), "created behind a link");

    // A file of the store that also has a name outside it: refused before the store
    // or the relay is used; with that name gone, the store opens again.
    let database = std::fs::read_dir(fresh.join("crypto"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "sqlite3"))
        .expect("the store has no database file");
    let elsewhere = open_dir.join("copy-of-the-database");
    std::fs::hard_link(&database, &elsewhere).unwrap();
    let asked = tap.calls().len();
    let refused = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &fresh,
        &common::passphrase(),
        Some(&account.password),
    ))
    .await;
    assert!(
        matches!(&refused, Err(AgentError::StoreUnsafe(why)) if why.contains("another name")),
        "opened, or refused for another reason"
    );
    assert_eq!(tap.calls().len(), asked, "the relay was asked");
    std::fs::remove_file(&elsewhere).unwrap();
    drop(open(&account, &tap, &fresh).await);
}

/// If the replay mark cannot be written, the message is not handed on and the agent
/// stops: nothing more is admitted or sent until it is reopened. After that, the same
/// message is admitted exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn failed_state_write_halts_the_agent() {
    let mut alice = party("writefail", "alice").await;
    let mut bob = party("writefail", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;

    // Make the next state write fail: its temporary file name is taken by a directory.
    let obstacle = bob.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .unwrap();
    assert!(
        matches!(bob.agent.sync_once(500).await, Err(AgentError::State(_))),
        "handed a message on without its mark"
    );
    assert!(matches!(
        bob.agent.sync_once(0).await,
        Err(AgentError::Halted)
    ));
    assert!(matches!(
        bob.agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await,
        Err(AgentError::Halted)
    ));

    std::fs::remove_dir(&obstacle).unwrap();
    let Party {
        account,
        tap,
        agent,
        dir,
    } = bob;
    drop(agent);
    let agent = open(&account, &tap, &dir).await;
    let mut bob = Party {
        account,
        tap,
        agent,
        dir,
    };
    let got = bob.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", bob.agent.dropped());
    assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
}

/// For a paired account, a key answer from the relay that lacks the expected entries is
/// not papered over with cached data: the pairing halts.
#[tokio::test(flavor = "multi_thread")]
async fn incomplete_key_answer_halts_pairing() {
    let mut alice = party("incomplete", "alice").await;
    let mut bob = party("incomplete", "bob").await;
    let (_pa, pb) = pair(&mut alice, &mut bob).await;
    for section in ["device_keys", "master_keys", "self_signing_keys"] {
        let (mut alice2, mut bob2);
        // The first round uses the pairing above; later rounds need a fresh, active one.
        let (bob_ref, pairing) = if section == "device_keys" {
            (&mut bob, pb.clone())
        } else {
            alice2 = party(&format!("incomplete-{section}"), "alice").await;
            bob2 = party(&format!("incomplete-{section}"), "bob").await;
            let (_, p) = pair(&mut alice2, &mut bob2).await;
            (&mut bob2, p)
        };
        bob_ref.tap.rewrite(move |path, response| {
            if path.contains("/keys/query") {
                response[section] = json!({});
            }
        });
        let sent = bob_ref
            .agent
            .send_unguarded(&pairing, &Envelope::reply(reply()))
            .await;
        assert_eq!(
            binding_failure(sent),
            BindFailure::IncompleteKeyQuery,
            "{section}"
        );
        assert!(
            is_suspended(bob_ref.agent.pairing_state(&pairing)),
            "{section}"
        );
        assert!(
            !bob_ref
                .tap
                .calls()
                .iter()
                .any(|c| c.path.contains("/send/")),
            "{section}: sent anyway"
        );
    }
}

// ---- automatic library traffic stays inside the approved path (B7) -------------------

/// The relay corrupts the Olm message that carries a room key. The room message that
/// depends on it is not accepted, and no to-device message leaves the agent in response.
/// (In this scenario the pinned library version queues no message of its own, so the
/// refusal itself is shown by the unit test `automatic_to_device_requests_are_refused`.)
#[tokio::test(flavor = "multi_thread")]
async fn corrupted_key_delivery_gains_nothing_and_triggers_no_traffic() {
    let mut alice = party("autotodevice", "alice").await;
    let mut bob = party("autotodevice", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;

    bob.tap.rewrite(|path, response| {
        if !path.contains("/sync") {
            return;
        }
        let Some(events) = response
            .pointer_mut("/to_device/events")
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        for event in events {
            let Some(by_key) = event
                .pointer_mut("/content/ciphertext")
                .and_then(Value::as_object_mut)
            else {
                continue;
            };
            for message in by_key.values_mut() {
                if let Some(body) = message["body"].as_str() {
                    let mut bytes = body.as_bytes().to_vec();
                    let i = bytes.len() / 2;
                    bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
                    message["body"] = json!(String::from_utf8(bytes).unwrap());
                }
            }
        }
    });
    let got = deliver(&mut alice, &pa, &mut bob, &Envelope::request(request())).await;
    assert!(
        got.is_empty(),
        "accepted a message whose key delivery was corrupted: {got:?}"
    );
    bob.tap.clear_rewrite();
    for _ in 0..3 {
        bob.agent.sync_once(0).await.unwrap();
    }
    assert!(
        !bob.tap
            .calls()
            .iter()
            .any(|c| c.path.contains("/sendToDevice/")),
        "a to-device message left the agent outside the key-sharing path"
    );
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
}

// ---- the relay's current key answer, and resumable setup ------------------------------

/// After a valid pairing, the relay answers a key query for the peer with something the
/// library rejects. The library keeps its earlier, valid copy, so its cache still looks
/// fine; the agent must judge the current answer. Each variant halts the pairing, and no
/// room key or message leaves.
#[tokio::test(flavor = "multi_thread")]
async fn rejected_current_key_answer_halts_pairing() {
    for variant in [
        "broken-device-signature",
        "foreign-self-signing-key",
        "foreign-device-keys",
        "bad-master-signature",
        "master-key-none",
        "master-key-extra-first",
        "master-key-extra-last",
    ] {
        let test = format!("rejected-{variant}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let mallory = party(&test, "mallory").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        // A first exchange, so that Bob's library holds a valid copy of Alice's keys.
        assert_eq!(
            deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
                .await
                .len(),
            1
        );
        assert_eq!(
            deliver(&mut bob, &pb, &mut alice, &Envelope::reply(reply()))
                .await
                .len(),
            1
        );

        let published = mallory
            .tap
            .raw(
                Method::Post,
                "/_matrix/client/v3/keys/query",
                Some(json!({ "device_keys": { &mallory.account.user_id: [] } })),
            )
            .await
            .unwrap();
        let (a, m) = (alice.account.clone(), mallory.account.clone());
        bob.tap.rewrite(move |path, response| {
            if !path.contains("/keys/query") || response["device_keys"].get(&a.user_id).is_none() {
                return;
            }
            match variant {
                // Alice's own device keys with one key altered: the self-signature fails.
                "broken-device-signature" => {
                    let keys = response["device_keys"][&a.user_id][&a.device_id]["keys"]
                        .as_object_mut()
                        .unwrap();
                    let curve = keys
                        .keys()
                        .find(|k| k.starts_with("curve25519:"))
                        .unwrap()
                        .clone();
                    let mallory_curve = published["device_keys"][&m.user_id][&m.device_id]["keys"]
                        [format!("curve25519:{}", m.device_id)]
                    .clone();
                    keys.insert(curve, mallory_curve);
                }
                // Alice's genuine self-signing key, same key material, but the master
                // key's signature over it is not valid. The library rejects the update and
                // keeps its earlier, valid copy, whose key material is identical.
                "bad-master-signature" => {
                    let signatures = response["self_signing_keys"][&a.user_id]["signatures"]
                        [&a.user_id]
                        .as_object_mut()
                        .unwrap();
                    for signature in signatures.values_mut() {
                        let mut bytes = signature.as_str().unwrap().as_bytes().to_vec();
                        let i = bytes.len() / 2;
                        bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
                        *signature = json!(String::from_utf8(bytes).unwrap());
                    }
                }
                // A genuine self-signing key, but another account's.
                "foreign-self-signing-key" => {
                    response["self_signing_keys"][&a.user_id] =
                        published["self_signing_keys"][&m.user_id].clone();
                }
                // Not exactly one public key in Alice's master key.
                v if v.starts_with("master-key-") => {
                    let extra = published["master_keys"][&m.user_id]["keys"]
                        .as_object()
                        .and_then(|k| k.values().next())
                        .unwrap();
                    let count = v.trim_start_matches("master-key-");
                    wrong_key_count(response, "master_keys", a.user_id.as_str(), count, extra);
                }
                // Another account's genuine device keys filed under Alice's device ID.
                _ => {
                    response["device_keys"][&a.user_id][&a.device_id] =
                        published["device_keys"][&m.user_id][&m.device_id].clone();
                }
            }
        });
        let sends_before = bob
            .tap
            .calls()
            .iter()
            .filter(|c| c.path.contains("/send/"))
            .count();
        let keys_before = bob
            .tap
            .calls()
            .iter()
            .filter(|c| c.path.contains("/sendToDevice/"))
            .count();
        let sent = bob
            .agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await;
        let why = binding_failure(sent);
        assert!(
            matches!(
                why,
                BindFailure::RejectedKeyAnswer | BindFailure::DeviceKeyMismatch
            ),
            "{variant}: {why:?}"
        );
        assert!(is_suspended(bob.agent.pairing_state(&pb)), "{variant}");
        // The owner is told once, with the agent's own reason (#146).
        assert_eq!(
            agent_inbox::owner::Channel::suspended(&mut bob.agent),
            [(pb.clone(), why.to_string())],
            "{variant}"
        );
        assert!(agent_inbox::owner::Channel::suspended(&mut bob.agent).is_empty());
        let calls = bob.tap.calls();
        assert_eq!(
            calls.iter().filter(|c| c.path.contains("/send/")).count(),
            sends_before,
            "{variant}"
        );
        assert_eq!(
            calls
                .iter()
                .filter(|c| c.path.contains("/sendToDevice/"))
                .count(),
            keys_before,
            "{variant}"
        );

        // The halt is durable: it is still there after a restart with an honest relay.
        bob.tap.clear_rewrite();
        let Party {
            account,
            tap,
            agent,
            dir,
        } = bob;
        drop(agent);
        let mut agent = open(&account, &tap, &dir).await;
        assert!(
            is_suspended(agent.pairing_state(&pb)),
            "{variant}: halt was not kept"
        );
        // At each start, the owner is told again while it stays suspended.
        assert_eq!(
            agent_inbox::owner::Channel::suspended(&mut agent),
            [(pb.clone(), why.to_string())],
            "{variant}"
        );
    }
}

/// First-time setup is cut off after the library saved the new identity locally but
/// before it was published (first case), or after the identity was published but before
/// this device's signature was (second case). Reopening the same store finishes the same
/// setup: the identity is not rotated, and a peer can then bind the agent.
#[tokio::test(flavor = "multi_thread")]
async fn interrupted_first_setup_is_resumed_on_reopen() {
    for (n, cut) in ["/keys/device_signing/upload", "/keys/signatures/upload"]
        .into_iter()
        .enumerate()
    {
        let test = format!("setup-{n}");
        let account = register(relay(), &format!("{test}-alice"), "ALICEDEVICE").await;
        let dir = scratch(&format!("{test}-alice"));
        let tap = Tap::new(&account);
        let open_once = || {
            common::spawn_guard::quietly_async(Agent::open(
                tap.clone(),
                &account.user_id,
                &account.device_id,
                &dir,
                "synthetic-store",
                Some(&account.password),
            ))
        };

        tap.interrupt(Some(cut));
        let first = open_once().await;
        assert!(
            first.is_err(),
            "{cut}: setup reported success although it was cut off"
        );
        drop(first);
        let uploads = |fragment: &str| {
            tap.calls()
                .iter()
                .filter(|c| c.path.contains(fragment))
                .count()
        };
        let identity_uploads_before = uploads("/keys/device_signing/upload");
        // What the store recorded as its identity before anything was published.
        let recorded: Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        let fingerprint_before = recorded["identity"]["masterKey"]
            .as_str()
            .unwrap()
            .to_owned();

        tap.interrupt(None);
        let agent = open_once().await.unwrap();
        let pin = agent.pin().await.unwrap();
        assert_eq!(
            pin.master_key, fingerprint_before,
            "{cut}: the identity changed across the interruption"
        );
        // The relay shows the identity the store already held: published now if it was
        // not, and never replaced by a second one.
        let published = tap
            .raw(
                Method::Post,
                "/_matrix/client/v3/keys/query",
                Some(json!({ "device_keys": { &account.user_id: [] } })),
            )
            .await
            .unwrap();
        let master = published["master_keys"][&account.user_id]["keys"]
            .as_object()
            .unwrap();
        assert_eq!(
            master.values().next().unwrap(),
            &json!(pin.master_key),
            "{cut}"
        );
        assert!(
            uploads("/keys/device_signing/upload") <= identity_uploads_before + 1,
            "{cut}"
        );

        // A third open finds everything in place and uploads nothing.
        drop(agent);
        let before = (
            uploads("/keys/device_signing/upload"),
            uploads("/keys/signatures/upload"),
        );
        let agent = open_once().await.unwrap();
        assert_eq!(
            (
                uploads("/keys/device_signing/upload"),
                uploads("/keys/signatures/upload")
            ),
            before,
            "{cut}"
        );
        assert_eq!(agent.pin().await.unwrap(), pin);

        // And a peer can bind it: its device is signed by the published identity.
        let mut alice = Party {
            account: account.clone(),
            tap: tap.clone(),
            agent,
            dir: dir.clone(),
        };
        let mut bob = party(&test, "bob").await;
        let (pa, _pb) = pair(&mut alice, &mut bob).await;
        assert_eq!(
            deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
                .await
                .len(),
            1
        );
    }
}

/// The agent's own identity is protected from the relay. If the relay shows a different
/// identity for the agent's account, the agent stops before that answer reaches the
/// encryption library: nothing is uploaded, the local keys and their recorded
/// fingerprint are untouched, and with an honest relay the agent starts again as itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_different_own_identity_on_the_relay_is_refused() {
    let alice = party("ownidentity", "alice").await;
    let mallory = party("ownidentity", "mallory").await;
    let pin = alice.agent.pin().await.unwrap();
    let state_before = std::fs::read(alice.dir.join("state.json")).unwrap();
    let published = mallory
        .tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { &mallory.account.user_id: [] } })),
        )
        .await
        .unwrap();

    let Party {
        account,
        tap,
        agent,
        dir,
    } = alice;
    drop(agent);
    let (me, other) = (account.user_id.clone(), mallory.account.user_id.clone());
    tap.rewrite(move |path, response| {
        if path.contains("/keys/query") && response["master_keys"].get(&me).is_some() {
            for section in ["master_keys", "self_signing_keys"] {
                let mut foreign = published[section][&other].clone();
                foreign["user_id"] = json!(me);
                response[section][&me] = foreign;
            }
        }
    });
    let uploads = |tap: &Tap| {
        tap.calls()
            .iter()
            .filter(|c| {
                c.path.contains("/keys/device_signing/upload")
                    || c.path.contains("/keys/signatures/upload")
            })
            .count()
    };
    let uploads_before = uploads(&tap);
    let reopened = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        Some(&account.password),
    ))
    .await;
    assert!(
        matches!(reopened, Err(AgentError::State(_))),
        "started although the relay shows another identity"
    );
    drop(reopened);
    assert_eq!(
        uploads(&tap),
        uploads_before,
        "something was uploaded in response to a foreign identity"
    );
    assert_eq!(
        std::fs::read(dir.join("state.json")).unwrap(),
        state_before,
        "the recorded identity changed"
    );

    // Honest relay again: same agent, same identity, and it still has its private keys
    // (it can produce its pin and a peer can pair with it).
    tap.clear_rewrite();
    let agent = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        None,
    ))
    .await
    .unwrap();
    assert_eq!(agent.pin().await.unwrap(), pin);
    assert_eq!(
        uploads(&tap),
        uploads_before,
        "the identity was published again although nothing was missing"
    );
    let mut alice = Party {
        account,
        tap,
        agent,
        dir,
    };
    let mut bob = party("ownidentity", "bob").await;
    let (pa, _pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
}

/// A store that never had an identity does not create one for an account that already
/// has one on the relay, and a store that had one does not create another when its keys
/// are gone. Neither uploads anything.
#[tokio::test(flavor = "multi_thread")]
async fn an_existing_identity_is_never_replaced() {
    let alice = party("noreplace", "alice").await;
    let pin = alice.agent.pin().await.unwrap();
    let uploads = |tap: &Tap| {
        tap.calls()
            .iter()
            .filter(|c| c.path.contains("/keys/device_signing/upload"))
            .count()
    };

    // A second device of the same account with a brand-new store.
    let second = login_second_device(&alice.account, "SECONDDEVICE").await;
    let second_tap = Tap::new(&second);
    let fresh = scratch("noreplace-second");
    let opened = common::spawn_guard::quietly_async(Agent::open(
        second_tap.clone(),
        &second.user_id,
        &second.device_id,
        &fresh,
        &passphrase(),
        Some(&second.password),
    ))
    .await;
    assert!(
        matches!(opened, Err(AgentError::State(_))),
        "a new store took over an account that has an identity"
    );
    assert_eq!(uploads(&second_tap), 0);

    // The original store with its record intact but its key store emptied.
    let Party {
        account,
        tap,
        agent,
        dir,
    } = alice;
    drop(agent);
    std::fs::remove_dir_all(dir.join("crypto")).unwrap();
    let before = uploads(&tap);
    let opened = common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase(),
        Some(&account.password),
    ))
    .await;
    assert!(
        opened.is_err(),
        "created a new identity after the keys of the recorded one were lost"
    );
    assert_eq!(uploads(&tap), before);

    // The relay still shows the original identity.
    let published = tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { &account.user_id: [] } })),
        )
        .await
        .unwrap();
    let master = published["master_keys"][&account.user_id]["keys"]
        .as_object()
        .unwrap();
    assert_eq!(master.values().next().unwrap(), &json!(pin.master_key));
}

// ---- request, local decision and reply over the relay (issues #5 and #6) ---------------

type RelayOwner = agent_inbox::owner::Owner<RelayAlerts, Agent<Tap>>;

/// Bob as an owner: the runtime holds his agent, and nothing else can send on it.
struct Desked {
    owner: RelayOwner,
    tap: Tap,
    account: common::Account,
    dir: std::path::PathBuf,
}

fn desked(bob: Party, pairing: &str, read: agent_inbox::inbox::ReadLog) -> Desked {
    let now = time::OffsetDateTime::parse(
        "2030-02-12T10:01:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    desked_at(bob, pairing, read, move || now)
}

/// The same with the machine's clock, for tests in which real time has to pass.
fn desked_live(bob: Party, pairing: &str) -> Desked {
    desked_at(
        bob,
        pairing,
        Default::default(),
        time::OffsetDateTime::now_utc,
    )
}

fn desked_at(
    bob: Party,
    pairing: &str,
    read: agent_inbox::inbox::ReadLog,
    clock: impl Fn() -> time::OffsetDateTime + 'static,
) -> Desked {
    let Party {
        account,
        tap,
        mut agent,
        dir,
    } = bob;
    agent.set_wait_ms(500);
    Desked {
        owner: owner_for(pairing, &dir, read, agent, clock),
        tap,
        account,
        dir,
    }
}

/// Bob's owner runtime with the example rules for one pairing and synthetic facts.
fn owner_for(
    pairing: &str,
    dir: &std::path::Path,
    read: agent_inbox::inbox::ReadLog,
    agent: Agent<Tap>,
    clock: impl Fn() -> time::OffsetDateTime + 'static,
) -> RelayOwner {
    use agent_inbox::inbox::{load_facts, MarkerStore, MemoryFacts, Rule, RuleTable};
    let (facts, rejected) = load_facts(&json!([
        example("fact"),
        {
            "id": "fact-activity", "project": "example-garden-app", "answers": ["activity.query"],
            "statement": "The owner worked on the seed order on Tuesday evening.",
            "provenance": { "source": "note:example-002", "recordedAt": "2030-02-11T20:00:00Z" },
            "synonyms": ["seed order"], "reviewed": true
        },
        {
            "id": "fact-billing", "project": "example-garden-app", "answers": ["billing.question"],
            "statement": "Invoice 7 for the seed order is 120 euros.",
            "provenance": { "source": "note:example-003", "recordedAt": "2030-02-11T12:00:00Z" },
            "synonyms": ["invoice"], "reviewed": true
        }
    ]));
    assert!(rejected.is_empty());
    let mut rules: Vec<Rule> = serde_json::from_value(example("rules")).unwrap();
    for rule in &mut rules {
        rule.peer = pairing.to_owned();
    }
    let mut n = 0;
    // An inbox that is opened again has its marks already.
    let marks = dir.join("markers.json");
    let markers = common::spawn_guard::quietly(|| match marks.exists() {
        true => MarkerStore::open(&marks),
        false => MarkerStore::create(&marks),
    });
    agent_inbox::owner::Owner::new(
        RuleTable::new(rules).unwrap(),
        MemoryFacts::new(facts).observed(read),
        markers.unwrap(),
        RelayAlerts::default(),
        agent,
        clock,
        move || {
            n += 1;
            format!("task-{n:04}")
        },
    )
}

#[derive(Default)]
struct RelayAlerts(Vec<Vec<u8>>);

impl agent_inbox::release::AlertSurface for RelayAlerts {
    fn notify(&mut self, alert: &[u8]) {
        self.0.push(alert.to_vec());
    }
}

fn typed_request(id: &str, request_type: &str, question: &str) -> Value {
    let mut message = request();
    message["messageId"] = json!(id);
    message["parts"] = json!([{ "text": question }]);
    message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!(request_type);
    message
}

/// Alice sends one request; Bob's owner runtime takes one round with the relay. Returns
/// what the runtime made of the request.
async fn ask(
    alice: &mut Party,
    pa: &str,
    owner: &mut RelayOwner,
    message: Value,
) -> agent_inbox::owner::Answer {
    alice
        .agent
        .send_unguarded(pa, &Envelope::request(message))
        .await
        .unwrap();
    // The request may take more than one round with the relay to arrive.
    let mut answers = Vec::new();
    for _ in 0..10 {
        answers = owner.sync().await.unwrap();
        if !answers.is_empty() {
            break;
        }
    }
    assert_eq!(answers.len(), 1, "dropped: {:?}", owner.channel().dropped());
    // What was committed for it is offered to the relay.
    let _ = owner.deliver().await;
    answers.remove(0)
}

async fn one_reply(alice: &mut Party) -> (String, Value) {
    let got = alice.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
    let Parsed::Reply { in_reply_to, task } = got[0].parsed.clone() else {
        panic!("{got:?}")
    };
    (in_reply_to, task)
}

/// End to end with synthetic records, through the real application path: Alice's
/// question travels encrypted to Bob; Bob's owner runtime decides (rules, facts,
/// markers), and whatever goes back leaves through the release gate into Bob's agent.
/// Nothing in this test sends a reply itself. An authorised project question comes back
/// as a reply whose statement carries provenance in that project. A denied activity
/// query comes back as the uniform refusal, and no fact was read for it.
#[tokio::test(flavor = "multi_thread")]
async fn question_is_answered_from_scoped_facts_or_refused_uniformly() {
    use agent_inbox::{owner::Answer, release::Released};
    let mut alice = party("answer", "alice").await;
    let mut bob = party("answer", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let read: agent_inbox::inbox::ReadLog = Default::default();
    let mut owner = desked(bob, &pb, read.clone()).owner;

    // The authorised question: a sourced reply, every statement with provenance in the project.
    let answer = ask(&mut alice, &pa, &mut owner, request()).await;
    assert_eq!(answer, Answer::Composed(Released::Sent));
    let ext = "urn:agent-inbox:v0:reply";
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!(in_reply_to, "req-0001");
    assert_eq!(task["metadata"][ext]["outcome"], "answer");
    assert_eq!(
        task["artifacts"][0]["parts"],
        json!([{ "text": "Seed order is due on 2030-03-01." }])
    );
    let provenance = task["artifacts"][0]["metadata"][ext]["provenance"]
        .as_array()
        .unwrap();
    assert_eq!(
        provenance,
        &[
            json!({ "source": "note:example-001", "project": "example-garden-app", "recordedAt": "2030-02-10T09:00:00Z" })
        ]
    );
    assert_eq!(*read.lock().unwrap(), ["fact-0001"]);

    // The denied activity query: exactly the uniform refusal, and no further fact was read.
    let activity = typed_request(
        "req-0002",
        "activity.query",
        "What did the owner work on for the seed order?",
    );
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, activity).await,
        Answer::Refused
    );
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!(in_reply_to, "req-0002");
    let mut expected = Envelope::refusal("any", "req-0002").content()["body"]["task"].clone();
    expected["id"] = task["id"].clone();
    assert_eq!(task, expected, "the refusal is not the uniform one");
    assert_eq!(
        *read.lock().unwrap(),
        ["fact-0001"],
        "the activity fact was read for a denied query"
    );
    assert!(owner.alerts().0.is_empty());
}

/// A billing question is held: nothing goes back and the only alert is the generic one.
/// When Bob's owner approves the revision shown, the gate commits exactly that reply into
/// Bob's agent and Alice receives it. A second held reply is approved after the pairing
/// was revoked: nothing is sent for it, not even a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn held_reply_is_released_exactly_as_approved_and_not_after_revocation() {
    use agent_inbox::{
        owner::Answer,
        release::{reply_digest, ItemKey, Released},
    };
    let mut alice = party("approve", "alice").await;
    let mut bob = party("approve", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let mut owner = desked(bob, &pb, Default::default()).owner;
    let question = "What is the invoice amount for the seed order?";

    for id in ["req-b1", "req-b2"] {
        let answer = ask(
            &mut alice,
            &pa,
            &mut owner,
            typed_request(id, "billing.question", question),
        )
        .await;
        assert_eq!(answer, Answer::Composed(Released::Held));
    }
    assert!(
        alice.agent.sync_once(300).await.unwrap().is_empty(),
        "something was sent for a held reply"
    );
    assert_eq!(owner.alerts().0.len(), 2);
    for alert in &owner.alerts().0 {
        assert_eq!(
            serde_json::from_slice::<Value>(alert).unwrap(),
            example("alert")
        );
    }

    let first = ItemKey::new(&pb, "req-b1");
    let shown = owner.review(&first).unwrap();
    assert_eq!(
        owner.approve(&first, shown.revision).await.unwrap(),
        Released::Sent
    );
    // Committed is not delivered: delivery is a step of its own.
    owner.deliver().await.unwrap();
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!(in_reply_to, "req-b1");
    assert_eq!(
        task, shown.snapshot,
        "Alice received something other than the reply the owner was shown"
    );
    assert_eq!(
        reply_digest(&task).unwrap(),
        reply_digest(&shown.snapshot).unwrap()
    );

    // The pairing is revoked through the owner, in one call: when it returns the held
    // reply is destroyed and nothing was sent. Approving it afterwards finds nothing.
    let second = ItemKey::new(&pb, "req-b2");
    let shown = owner.review(&second).unwrap();
    assert_eq!(owner.revoke(&pb).await.unwrap().len(), 1);
    assert_eq!(owner.held().count(), 0);
    assert!(owner.approve(&second, shown.revision).await.is_err());
    let _ = owner.sync().await;
    assert!(
        alice.agent.sync_once(300).await.unwrap().is_empty(),
        "something was sent after revocation"
    );
}

/// Commitment is not delivery, and a commit does not wait for delivery. The relay does
/// not take room events: approval still hands the reply over at once (no delivery was
/// even attempted inside the hand-over), the reply and its approval are gone from the
/// desk, and what waits is one encrypted event in the encrypted store, not in the state
/// file and nowhere in clear. It is delivered later with no decision made again, and
/// Alice receives the approved reply exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_committed_but_not_delivered_waits_as_ciphertext() {
    use agent_inbox::{
        owner::Answer,
        release::{ItemKey, Released},
    };
    let mut alice = party("late", "alice").await;
    let mut bob = party("late", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked {
        mut owner,
        tap,
        dir,
        ..
    } = desked(bob, &pb, Default::default());
    let message = typed_request(
        "req-b1",
        "billing.question",
        "What is the invoice amount for the seed order?",
    );
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, message).await,
        Answer::Composed(Released::Held)
    );
    let held = ItemKey::new(&pb, "req-b1");
    let shown = owner.review(&held).unwrap();
    // While the reply is held, it is in memory only: no file of the agent has its text.
    // (Positive control for the search: the same text is found in what the owner is
    // shown.)
    assert!(shown.statements.iter().any(|t| t.contains("Invoice 7")));
    for file in common::files_under(&dir) {
        let bytes = std::fs::read(&file).unwrap();
        for text in ["Invoice 7", "120 euros"] {
            assert!(
                !common::contains(&bytes, text),
                "held reply text {text:?} is readable in {file:?}"
            );
        }
    }

    // The room event cannot be delivered; everything before encryption still works.
    tap.interrupt(Some("/send/m.room.encrypted/"));
    assert_eq!(
        owner.approve(&held, shown.revision).await.unwrap(),
        Released::Sent
    );
    assert!(
        tap.cut_off.lock().unwrap().is_empty(),
        "the hand-over tried to deliver"
    );
    assert_eq!(
        owner.held().count(),
        0,
        "plaintext was kept after the commit"
    );
    assert_eq!(owner.channel().pending_outgoing(), 1);
    // The state file holds no event at all, and no file holds the reply's text.
    let state = std::fs::read_to_string(dir.join("state.json")).unwrap();
    assert!(!state.contains("outgoing") && !state.contains("m.megolm.v1.aes-sha2"));
    for file in common::files_under(&dir) {
        let bytes = std::fs::read(&file).unwrap();
        for text in ["Invoice 7", "120 euros", "m.megolm.v1.aes-sha2"] {
            assert!(
                !common::contains(&bytes, text),
                "{text:?} is readable in {file:?}"
            );
        }
    }

    // The owner changes their mind too late: the rule is withdrawn, but nothing is held.
    assert!(owner
        .remove_rule(&pb, "billing.question", "example-garden-app")
        .await
        .is_empty());

    // A round with the relay while it still refuses room events: the attempt is made
    // and fails, and the owner goes on listening all the same.
    owner.sync().await.unwrap();
    assert_eq!(tap.cut_off.lock().unwrap().len(), 1);
    assert!(alice.agent.sync_once(300).await.unwrap().is_empty());

    // The connection is back; the next round delivers the ciphertext.
    tap.interrupt(None);
    owner.sync().await.unwrap();
    assert_eq!(owner.channel().pending_outgoing(), 0);
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!((in_reply_to.as_str(), &task), ("req-b1", &shown.snapshot));
    assert!(
        alice.agent.sync_once(300).await.unwrap().is_empty(),
        "the reply was delivered twice"
    );
}

/// The reply is encrypted and its ciphertext reaches the store, but the agent's state
/// file cannot be written afterwards. The owner is told the outcome is uncertain; the
/// reply and its approval are destroyed all the same, the agent stops, and nothing makes
/// the desk send the reply again. After a restart there is still exactly one encrypted
/// copy, and Alice receives the reply at most once (here: once).
#[tokio::test(flavor = "multi_thread")]
async fn a_storage_failure_after_encryption_is_uncertain_and_never_repeated() {
    use agent_inbox::{
        owner::Answer,
        release::{ItemKey, Released},
    };
    let mut alice = party("unsure", "alice").await;
    let mut bob = party("unsure", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked {
        mut owner,
        tap,
        account,
        dir,
    } = desked(bob, &pb, Default::default());
    let message = typed_request(
        "req-b1",
        "billing.question",
        "What is the invoice amount for the seed order?",
    );
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, message).await,
        Answer::Composed(Released::Held)
    );
    let held = ItemKey::new(&pb, "req-b1");
    let shown = owner.review(&held).unwrap();

    // The state file becomes unwritable while the room key is on its way to Alice:
    // after the agent's last write before encryption, before its first write after.
    let obstacle = dir.join("state.json.tmp");
    let (place, placed) = (
        obstacle.clone(),
        std::sync::Arc::new(std::sync::Mutex::new(false)),
    );
    let seen = placed.clone();
    tap.rewrite(move |path, _| {
        if path.contains("/sendToDevice/") && !std::mem::replace(&mut *seen.lock().unwrap(), true) {
            std::fs::create_dir(&place).unwrap();
        }
    });
    tap.interrupt(Some("/send/m.room.encrypted/"));
    assert_eq!(
        owner.approve(&held, shown.revision).await.unwrap(),
        Released::Uncertain
    );
    assert!(*placed.lock().unwrap(), "the failure was never injected");
    assert_eq!(owner.held().count(), 0, "plaintext kept after encryption");
    assert!(owner.review(&held).is_err());
    assert_eq!(owner.channel().pending_outgoing(), 1);
    // Settling again sends nothing more, and the agent has stopped.
    assert!(owner.start().await.is_empty());
    assert!(owner.sync().await.is_err());
    assert_eq!(owner.channel().pending_outgoing(), 1);

    // Restart. One encrypted copy is in the store; it is delivered once.
    tap.clear_rewrite();
    tap.interrupt(None);
    std::fs::remove_dir(&obstacle).unwrap();
    drop(owner);
    let mut agent = open(&account, &tap, &dir).await;
    assert_eq!(agent.pending_outgoing(), 1);
    // Not before the first look at what happened meanwhile (T2).
    assert!(agent.flush_outgoing().await.is_err());
    assert_eq!(agent.pending_outgoing(), 1);
    assert!(agent.sync_once(0).await.unwrap().is_empty());
    assert_eq!(agent.pending_outgoing(), 0);
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!((in_reply_to.as_str(), &task), ("req-b1", &shown.snapshot));
    assert!(alice.agent.sync_once(300).await.unwrap().is_empty());
    // The interrupted key share is not guessed about: the next message works.
    agent
        .send_unguarded(&pb, &Envelope::reply(reply()))
        .await
        .unwrap();
    assert_eq!(alice.agent.sync_once(500).await.unwrap().len(), 1);
}

/// A request with the machine's time: created now, valid for `valid_for`.
fn request_now(id: &str, request_type: &str, valid_for: time::Duration) -> Value {
    let rfc3339 = &time::format_description::well_known::Rfc3339;
    let now = time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap();
    let mut message = typed_request(
        id,
        request_type,
        "What did the owner work on for the seed order?",
    );
    let meta = &mut message["metadata"]["urn:agent-inbox:v0:request"];
    meta["createdAt"] = json!(now.format(rfc3339).unwrap());
    meta["expiresAt"] = json!((now + valid_for).format(rfc3339).unwrap());
    message
}

/// Ciphertext that the relay does not take is kept in the encrypted store only until
/// its deadline, and not beyond the pairing. It survives a restart before its deadline
/// (positive control) and does not stop the agent from listening. A request keeps its
/// own `expiresAt` as that deadline; an event without one gets five minutes. An agent
/// that starts after the deadline deletes the entry before it asks the relay anything,
/// here with the relay not answering at all. Revocation deletes what waits for the
/// pairing. What was deleted is never delivered.
#[tokio::test(flavor = "multi_thread")]
async fn undelivered_ciphertext_is_bounded_by_its_deadline_and_its_pairing() {
    use agent_inbox::release::Handoff;
    let mut alice = party("queue", "alice").await;
    let mut bob = party("queue", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Party {
        account,
        tap,
        mut agent,
        dir,
    } = bob;
    let now = time::OffsetDateTime::now_utc;
    // Far enough off that the positive controls below (a sync, a restart with a login)
    // finish before it on a slow runner; the test then waits for the deadline itself.
    let soon = now() + time::Duration::seconds(30);

    tap.interrupt(Some("/send/m.room.encrypted/"));
    assert_eq!(
        refuse(&mut agent, &pb, "req-soon", soon).await.unwrap(),
        Handoff::Committed
    );
    assert_eq!(agent.pending_outgoing(), 1);
    assert_eq!(agent.next_outgoing_deadline(), Some(soon));

    // Listening is not held up by the event that cannot be delivered.
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .unwrap();
    assert_eq!(agent.sync_once(500).await.unwrap().len(), 1);
    assert_eq!(
        agent.pending_outgoing(),
        1,
        "positive control: still queued"
    );

    // The queue is in the store: it is there again after a restart.
    drop(agent);
    let agent = open(&account, &tap, &dir).await;
    assert!(
        now() < soon,
        "the controls ran past the deadline: the runner is too slow for them"
    );
    assert_eq!(agent.pending_outgoing(), 1);
    drop(agent);
    assert_eq!(in_store(&dir).await, 1, "positive control for the reader");

    // The agent is not running when the deadline passes. The next start deletes the
    // entry before it asks the relay anything. To show the order, the relay answers
    // nothing: the start gets as far as its first relay call and stays there. At that
    // point the entry is already gone from the store, read from the store itself.
    let past = (soon - now() + time::Duration::seconds(1)).max(time::Duration::ZERO);
    tokio::time::sleep(Duration::from_secs_f64(past.as_seconds_f64())).await;
    assert!(now() > soon);
    tap.hang(Some("/_matrix/"));
    let passphrase = common::passphrase();
    let mut starting = Box::pin(common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase,
        Some(&account.password),
    )));
    // The lock is taken under the guard.
    assert!(common::spawn_guard::first_step(starting.as_mut())
        .await
        .is_pending());
    tokio::select! {
        _ = starting => panic!("the start finished without the relay"),
        () = tap.until_hung(0) => {}
    }
    assert_eq!(
        tap.hung.lock().unwrap().len(),
        1,
        "the start did not stop at its first relay call"
    );
    assert_eq!(
        in_store(&dir).await,
        0,
        "not deleted before the relay was asked"
    );
    tap.hang(None);
    tap.interrupt(Some("/send/m.room.encrypted/"));
    let mut agent = open(&account, &tap, &dir).await;
    assert_eq!(agent.pending_outgoing(), 0);
    // Nothing is prepared before the first look at what happened meanwhile (T2).
    assert!(agent.sync_once(0).await.unwrap().is_empty());

    // A request waits until its own `expiresAt`, not for a fixed time; an event that
    // has no deadline of its own waits five minutes; an expired request is not
    // encrypted at all.
    let valid_for = time::Duration::minutes(30);
    let asked = request_now("req-own", "fact.lookup", valid_for);
    let own_deadline = agent_inbox::inbox::expiry_of(&asked).unwrap();
    assert!(agent
        .send_unguarded(&pb, &Envelope::request(asked))
        .await
        .is_err());
    assert_eq!(agent.pending_outgoing(), 1);
    assert_eq!(agent.next_outgoing_deadline(), Some(own_deadline));
    let stale = request_now("req-stale", "fact.lookup", -time::Duration::seconds(1));
    assert!(agent
        .send_unguarded(&pb, &Envelope::request(stale))
        .await
        .is_err());
    assert_eq!(
        agent.pending_outgoing(),
        1,
        "an expired request was encrypted"
    );
    assert!(agent
        .send_unguarded(&pb, &Envelope::reply(reply()))
        .await
        .is_err());
    assert_eq!(agent.pending_outgoing(), 2);
    let short = agent.next_outgoing_deadline().unwrap() - now();
    assert!(
        short > time::Duration::minutes(4) && short <= time::Duration::minutes(5),
        "{short}"
    );

    // Revocation deletes what waits for that pairing, in the store as well.
    agent.revoke(&pb).await.unwrap();
    assert_eq!(agent.pending_outgoing(), 0);
    drop(agent);
    let mut agent = open(&account, &tap, &dir).await;
    assert_eq!(agent.pending_outgoing(), 0);

    // Nothing of it is ever delivered.
    tap.interrupt(None);
    agent.flush_outgoing().await.unwrap();
    assert!(alice.agent.sync_once(500).await.unwrap().is_empty());
}

/// How many undelivered events the encrypted store holds, read without an agent.
async fn in_store(dir: &std::path::Path) -> usize {
    agent_inbox::agent::stored_ciphertext_in(dir, &common::passphrase())
        .await
        .unwrap()
}

/// Commits one uniform refusal through the agent, as the release gate would.
async fn refuse(
    agent: &mut Agent<Tap>,
    pairing: &str,
    request: &str,
    not_after: time::OffsetDateTime,
) -> Result<agent_inbox::release::Handoff, agent_inbox::release::NotCommitted> {
    use agent_inbox::release::{Outbox, Refusal};
    let taken = std::sync::atomic::AtomicBool::new(false);
    agent
        .commit_refusal(Refusal::new(pairing, request, not_after, &taken))
        .await
}

/// A stored entry that is not due, but belongs to no active pairing of this agent (the
/// store names a pairing the agent does not know), is not something a starting agent
/// may deliver. It is deleted before the agent asks the relay anything: the relay
/// answers nothing here, the start stops at its first relay call, and the store, read
/// directly, is already empty.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_discards_stored_ciphertext_that_has_no_active_pairing() {
    let Party {
        account,
        tap,
        agent,
        dir,
    } = party("orphan", "bob").await;
    drop(agent);
    let in_an_hour = time::OffsetDateTime::now_utc() + time::Duration::hours(1);
    agent_inbox::agent::plant_stored_ciphertext(
        &dir,
        &common::passphrase(),
        "pairing-9999",
        in_an_hour,
    )
    .await
    .unwrap();
    assert_eq!(in_store(&dir).await, 1, "positive control: it is stored");

    tap.hang(Some("/_matrix/"));
    let passphrase = common::passphrase();
    let mut starting = Box::pin(common::spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        &dir,
        &passphrase,
        Some(&account.password),
    )));
    // The lock is taken under the guard.
    assert!(common::spawn_guard::first_step(starting.as_mut())
        .await
        .is_pending());
    tokio::select! {
        _ = starting => panic!("the start finished without the relay"),
        () = tap.until_hung(0) => {}
    }
    let attempted = tap.hung.lock().unwrap().clone();
    assert_eq!(attempted.len(), 1, "{attempted:?}");
    assert!(
        !attempted[0].contains("/send/"),
        "a delivery was begun: {attempted:?}"
    );
    assert_eq!(
        in_store(&dir).await,
        0,
        "still stored at the first relay call"
    );
}

/// An owner whose console says nothing.
struct Quiet;

impl agent_inbox::owner::Console for Quiet {
    async fn next(&mut self) -> Option<agent_inbox::owner::Command> {
        std::future::pending().await
    }
    fn answer(&mut self, _: agent_inbox::owner::Outcome) {}
}

/// Until the relay has taken a message, of the calls after the first `from`; and a moment more,
/// for the owner to take that in.
async fn until_sent(tap: &common::Tap, from: usize) {
    let sent = |c: &common::Call| c.path.contains("/send/m.room.encrypted/");
    common::until("a message at the relay", || {
        tap.calls().iter().skip(from).any(sent)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
}

async fn real_sleep(when: time::OffsetDateTime) {
    let wait = when - time::OffsetDateTime::now_utc();
    tokio::time::sleep(wait.try_into().unwrap_or_default()).await;
}

/// The queue is empty when the owner's loop starts, and the relay never answers a
/// delivery, while everything else works. A request comes in and is refused: its
/// refusal is stored and its delivery hangs. The loop still deletes the entry from the
/// encrypted store at its deadline, and goes on listening meanwhile: a second request,
/// sent while the delivery is stuck, is received and held. Run with the machine's clock
/// and the real agent; the store is read directly, without an agent.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_owner_deletes_ciphertext_stored_mid_step_and_keeps_listening() {
    let mut alice = party("timer", "alice").await;
    let mut bob = party("timer", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked {
        mut owner,
        tap,
        account,
        dir,
    } = desked_live(bob, &pb);
    assert_eq!(
        owner.channel().pending_outgoing(),
        0,
        "the queue starts empty"
    );
    tap.hang(Some("/send/m.room.encrypted/"));

    // Waiting at the relay when the loop starts: a request that will be refused, valid
    // for six seconds.
    let refused = request_now("req-r1", "activity.query", time::Duration::seconds(6));
    let deadline = agent_inbox::inbox::expiry_of(&refused).unwrap();
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(refused))
        .await
        .unwrap();

    let until = (deadline - time::OffsetDateTime::now_utc()) + time::Duration::seconds(2);
    let mut quiet = Quiet;
    let running =
        tokio::time::timeout(until.try_into().unwrap(), owner.run(&mut quiet, real_sleep));
    // Two seconds in, with the delivery stuck, a second request, valid for an hour.
    let asking = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let held = request_now("req-b1", "billing.question", time::Duration::hours(1));
        let mut held = held;
        held["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
        alice
            .agent
            .send_unguarded(&pa, &Envelope::request(held))
            .await
            .unwrap();
    };
    let (stopped, ()) = tokio::join!(running, asking);
    assert!(stopped.is_err(), "the loop ended by itself");
    assert!(
        tap.hung
            .lock()
            .unwrap()
            .iter()
            .any(|path| path.contains("/send/m.room.encrypted/")),
        "no delivery was attempted: nothing was stored, or the stall was not exercised"
    );
    assert_eq!(
        owner.held().count(),
        1,
        "the second request was not received while the delivery was stuck"
    );
    assert_eq!(
        owner.channel().pending_outgoing(),
        0,
        "stored ciphertext outlived its deadline in a running owner"
    );
    drop(owner);
    assert_eq!(in_store(&dir).await, 0, "deleted in memory only");

    // Nothing of it is delivered later.
    tap.hang(None);
    let mut agent = open(&account, &tap, &dir).await;
    agent.flush_outgoing().await.unwrap();
    assert!(alice.agent.sync_once(500).await.unwrap().is_empty());
}

/// Without an owner, `sync_once` answers `unsupported` under the deadline each answer
/// got when its request was seen. Two are staged: one with six seconds to go, one with
/// an hour. Taking in is quick, so both are taken before their deadlines; then the
/// relay is slow to take the room key that the first hand-over must send, and the
/// first deadline passes during that ten-second preparation. The first is not sent, the
/// second is, and what `sync_once` took in is returned all the same. Positive control:
/// with a relay that is not slow, and a deadline that no loaded machine can miss, both
/// are sent.
#[tokio::test(flavor = "multi_thread")]
async fn sync_once_keeps_the_staged_deadline_through_the_hand_over() {
    for slow in [false, true] {
        let test = if slow {
            "unsup-cut"
        } else {
            "unsup-cut-control"
        };
        let mut alice = party(test, "alice").await;
        let mut bob = party(test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        alice
            .agent
            .send_unguarded(&pa, &Envelope::request(request()))
            .await
            .unwrap();
        let now = time::OffsetDateTime::now_utc;
        let soon = if slow {
            time::Duration::seconds(6)
        } else {
            time::Duration::seconds(60)
        };
        bob.agent.stage_unsupported(&pb, "req-soon", now() + soon);
        bob.agent
            .stage_unsupported(&pb, "req-later", now() + time::Duration::hours(1));
        // Only a hand-over sends a room key; taking in does not.
        if slow {
            bob.tap
                .delay(Some(("/sendToDevice/", Duration::from_secs(10))));
        }
        let got = bob.agent.sync_once(0).await.unwrap();
        bob.tap.delay(None);
        assert_eq!(
            got.len(),
            1,
            "the intake result was lost: {:?}",
            bob.agent.dropped()
        );
        bob.agent.flush_outgoing().await.unwrap();

        let mut answered = Vec::new();
        for _ in 0..3 {
            for r in alice.agent.sync_once(500).await.unwrap() {
                if let Parsed::Reply { in_reply_to, task } = &r.parsed {
                    assert_eq!(
                        task["metadata"]["urn:agent-inbox:v0:reply"]["outcome"],
                        "unsupported"
                    );
                    answered.push(in_reply_to.clone());
                }
            }
        }
        answered.sort();
        let expected: &[&str] = if slow {
            &["req-later"]
        } else {
            &["req-later", "req-soon"]
        };
        assert_eq!(answered, expected, "slow relay: {slow}");
    }
}

/// The running owner answers a request in an unsupported version with exactly the
/// content-free `unsupported` answer for that request, not with the uniform refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_owner_answers_an_unsupported_request_with_unsupported() {
    let mut alice = party("unsup-ok", "alice").await;
    let mut bob = party("unsup-ok", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
    let from = tap.calls().len();
    let mut future = Envelope::request(request_now(
        "req-v1",
        "fact.lookup",
        time::Duration::hours(1),
    ))
    .content()
    .clone();
    future["aip"] = json!("9.9");
    alice
        .agent
        .send_unguarded(&pa, &Envelope::raw(future))
        .await
        .unwrap();
    let mut quiet = Quiet;
    tokio::select! {
        _ = owner.run(&mut quiet, real_sleep) => panic!("the loop ended by itself"),
        () = until_sent(&tap, from) => {}
    }
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!(in_reply_to, "req-v1");
    let mut expected = Envelope::unsupported("any", "req-v1").content()["body"]["task"].clone();
    expected["id"] = task["id"].clone();
    assert_eq!(task, expected, "not exactly the unsupported answer");
    assert!(
        alice.agent.sync_once(300).await.unwrap().is_empty(),
        "answered twice"
    );
}

/// Carol's request is in a version Bob does not support, so it is owed an `unsupported`
/// answer; preparing that answer waits for the relay to take the room key for Carol's
/// device, which it never does. (Receiving Carol's request is not stalled: the agent
/// asks the relay about the sender of every event it takes in, and a stall there is the
/// documented limit of taking in.) Alice's ordinary request, sent while that is stuck, is still received,
/// answered and delivered by the same running owner. The stuck answer is not sent
/// (positive control that the stall was real).
#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_unsupported_answer_does_not_stop_receiving() {
    let mut alice = party("unsup", "alice").await;
    let mut carol = party("unsup", "carol").await;
    let mut bob = party("unsup", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let (pc, _) = pair(&mut carol, &mut bob).await;
    let carol_id = carol.account.user_id.clone();
    let Desked { mut owner, tap, .. } = desked_live(bob, &pb);

    let mut future = Envelope::request(request_now(
        "req-c1",
        "fact.lookup",
        time::Duration::hours(1),
    ))
    .content()
    .clone();
    future["aip"] = json!("9.9");
    carol
        .agent
        .send_unguarded(&pc, &Envelope::raw(future))
        .await
        .unwrap();
    tap.hang_when(move |path, body| {
        path.contains("/sendToDevice/")
            && body.is_some_and(|b| b["messages"].get(&carol_id).is_some())
    });

    let mut quiet = Quiet;
    let asking = async {
        // Once Carol's answer is stuck, Alice asks.
        tap.until_hung(0).await;
        let from = tap.calls().len();
        let mut question = request_now("req-a1", "fact.lookup", time::Duration::hours(1));
        question["parts"] = json!([{ "text": "What deadline did we agree for the seed order?" }]);
        alice
            .agent
            .send_unguarded(&pa, &Envelope::request(question))
            .await
            .unwrap();
        until_sent(&tap, from).await;
    };
    tokio::select! {
        _ = owner.run(&mut quiet, real_sleep) => panic!("the loop ended by itself"),
        () = asking => {}
    }
    let (in_reply_to, task) = one_reply(&mut alice).await;
    assert_eq!(in_reply_to, "req-a1");
    assert_eq!(
        task["metadata"]["urn:agent-inbox:v0:reply"]["outcome"],
        "answer"
    );
    assert!(
        carol.agent.sync_once(300).await.unwrap().is_empty(),
        "the stuck answer was sent"
    );
}

/// A pairing is halted by what the relay reports while news is being taken in, and the
/// same taking-in then waits for a relay call that is never answered. Bob holds a
/// reply for that pairing and has ciphertext stored for it, both valid for another
/// hour. Both are gone while the call still hangs: the reply from the desk, the
/// ciphertext from the encrypted store.
#[tokio::test(flavor = "multi_thread")]
async fn a_halt_during_taking_in_clears_desk_and_store_while_the_relay_hangs() {
    use agent_inbox::{owner::Answer, release::Released};
    let mut alice = party("halt", "alice").await;
    let mut carol = party("halt", "carol").await;
    let mut bob = party("halt", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let (pc, _) = pair(&mut carol, &mut bob).await;
    let carol_id = carol.account.user_id.clone();
    let Desked {
        mut owner,
        tap,
        dir,
        ..
    } = desked_live(bob, &pb);

    // Stored ciphertext (a refusal the relay does not take) and a held reply, both for
    // Alice's pairing and both valid for an hour.
    tap.interrupt(Some("/send/m.room.encrypted/"));
    let hour = time::Duration::hours(1);
    let refused = request_now("req-r1", "activity.query", hour);
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, refused).await,
        Answer::Refused
    );
    let mut billing = request_now("req-b1", "billing.question", hour);
    billing["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, billing).await,
        Answer::Composed(Released::Held)
    );
    assert_eq!(
        (owner.held().count(), owner.channel().pending_outgoing()),
        (1, 1),
        "positive control"
    );

    // Waiting at the relay: a request from Carol in a version Bob does not support.
    // Answering it needs a relay call about Carol, after Alice's pairing was looked at.
    let mut future = Envelope::request(request_now("req-c1", "fact.lookup", hour))
        .content()
        .clone();
    future["aip"] = json!("9.9");
    carol
        .agent
        .send_unguarded(&pc, &Envelope::raw(future))
        .await
        .unwrap();
    // The relay now reports Alice's devices as changed and answers key queries about
    // her with a device key that her own signature does not cover; and it never
    // answers a key query about Carol.
    let carols = carol
        .tap
        .raw(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { &carol_id: [] } })),
        )
        .await
        .unwrap();
    let (a, c) = (alice.account.clone(), carol.account.clone());
    tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            response["device_lists"]["changed"] = json!([a.user_id]);
        }
        if path.contains("/keys/query") && response["device_keys"].get(&a.user_id).is_some() {
            let foreign = carols["device_keys"][&c.user_id][&c.device_id]["keys"]
                [format!("curve25519:{}", c.device_id)]
            .clone();
            response["device_keys"][&a.user_id][&a.device_id]["keys"]
                [format!("curve25519:{}", a.device_id)] = foreign;
        }
    });
    tap.hang_when(move |path, body| {
        path.contains("/keys/query")
            && body.is_some_and(|b| b["device_keys"].get(&carol_id).is_some())
    });

    let mut quiet = Quiet;
    tokio::select! {
        _ = owner.run(&mut quiet, real_sleep) => panic!("the loop ended by itself"),
        // A relay call that hangs after the halt.
        () = tap.until_hung(0) => {}
    }
    assert!(
        matches!(
            owner.channel().pairing_state(&pb),
            Some(PairingState::Suspended(_))
        ),
        "the pairing was not halted: {:?}",
        owner.channel().pairing_state(&pb)
    );
    assert_eq!(owner.held().count(), 0, "the held reply outlived the halt");
    assert_eq!(owner.channel().pending_outgoing(), 0);
    drop(owner);
    assert_eq!(in_store(&dir).await, 0, "the ciphertext outlived the halt");
}

/// A deadline that passes while the agent is still preparing (after the room key went
/// to the peer, before anything was encrypted) commits nothing, and leaves the pairing
/// usable: the next message is encrypted in a fresh session and arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_passing_during_preparation_leaves_the_pairing_usable() {
    use agent_inbox::release::NotCommitted;
    let mut alice = party("prep", "alice").await;
    let mut bob = party("prep", "bob").await;
    let (_pa, pb) = pair(&mut alice, &mut bob).await;
    let past = time::OffsetDateTime::now_utc() - time::Duration::seconds(1);
    let before = common::to_device_recipients(&bob.tap.calls()).len();
    assert_eq!(
        refuse(&mut bob.agent, &pb, "req-late", past).await,
        Err(NotCommitted::Expired)
    );
    assert!(
        common::to_device_recipients(&bob.tap.calls()).len() > before
            || bob
                .tap
                .calls()
                .iter()
                .any(|c| c.path.contains("/sendToDevice/")),
        "no room key was offered: the case was not exercised"
    );
    assert_eq!(bob.agent.pending_outgoing(), 0);

    bob.agent
        .send_unguarded(&pb, &Envelope::reply(reply()))
        .await
        .unwrap();
    assert_eq!(
        bob.agent.pairing_state(&pb),
        Some(&PairingState::Active),
        "the pairing was halted"
    );
    let got = alice.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
}

/// Own-account answers that differ from the agent's identity in ways a comparison of the
/// master and self-signing fingerprints would not notice, or that are malformed or
/// partial. Each is refused before the encryption library sees it: nothing is uploaded
/// and the recorded identity is untouched. With an honest relay the agent then starts
/// with its original pin, and its private keys still work: it verifies a peer (which
/// needs the user-signing key) and exchanges messages (which needs the others).
#[tokio::test(flavor = "multi_thread")]
async fn subtle_or_malformed_own_identity_answers_are_refused() {
    let variants = [
        "foreign-user-signing-key",
        "second-key-in-master-map",
        "second-key-in-user-signing-map",
        "self-signing-key-missing",
        "user-signing-key-missing",
        "master-key-not-an-object",
        "self-signing-signature-stripped",
    ];
    for variant in variants {
        let test = format!("ownsubtle-{variant}");
        let alice = party(&test, "alice").await;
        let mallory = party(&test, "mallory").await;
        let pin = alice.agent.pin().await.unwrap();
        // Mallory's own answer includes her user-signing key, which only she is shown.
        let published = mallory
            .tap
            .raw(
                Method::Post,
                "/_matrix/client/v3/keys/query",
                Some(json!({ "device_keys": { &mallory.account.user_id: [] } })),
            )
            .await
            .unwrap();
        assert!(published["user_signing_keys"][&mallory.account.user_id].is_object());

        let Party {
            account,
            tap,
            agent,
            dir,
        } = alice;
        drop(agent);
        let state_before = std::fs::read(dir.join("state.json")).unwrap();
        let (me, other) = (account.user_id.clone(), mallory.account.user_id.clone());
        tap.rewrite(move |path, response| {
            if !path.contains("/keys/query") || response["master_keys"].get(&me).is_none() {
                return;
            }
            let foreign = |section: &str| {
                let mut key = published[section][&other].clone();
                key["user_id"] = json!(me);
                key
            };
            match variant {
                "foreign-user-signing-key" => {
                    response["user_signing_keys"][&me] = foreign("user_signing_keys")
                }
                "second-key-in-master-map" => {
                    response["master_keys"][&me]["keys"]["ed25519:extra"] =
                        json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
                }
                "second-key-in-user-signing-map" => {
                    let extra = foreign("user_signing_keys")["keys"]
                        .as_object()
                        .unwrap()
                        .clone();
                    for (id, key) in extra {
                        response["user_signing_keys"][&me]["keys"][id] = key;
                    }
                }
                "self-signing-key-missing" => {
                    response["self_signing_keys"]
                        .as_object_mut()
                        .unwrap()
                        .remove(&me);
                }
                "user-signing-key-missing" => {
                    response["user_signing_keys"]
                        .as_object_mut()
                        .unwrap()
                        .remove(&me);
                }
                "master-key-not-an-object" => response["master_keys"][&me] = json!("not a key"),
                _ => {
                    response["self_signing_keys"][&me]
                        .as_object_mut()
                        .unwrap()
                        .remove("signatures");
                }
            }
        });
        let uploads = |tap: &Tap| {
            tap.calls()
                .iter()
                .filter(|c| {
                    c.path.contains("/keys/device_signing/upload")
                        || c.path.contains("/keys/signatures/upload")
                })
                .count()
        };
        let uploads_before = uploads(&tap);
        let reopened = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            Some(&account.password),
        ))
        .await;
        // Which guard refused matters: the first two kinds are decided before the answer
        // reaches the encryption library; only the stripped signature, whose key material
        // is the agent's own, is necessarily judged after the library processed it.
        let error = match reopened {
            Ok(_) => panic!("{variant}: the agent started"),
            Err(e) => e,
        };
        let shown = error.to_string();
        match variant {
            "foreign-user-signing-key" => {
                assert!(
                    matches!(error, AgentError::State(_))
                        && shown.contains("not the one in this agent's store"),
                    "{variant}: {shown}"
                )
            }
            "self-signing-signature-stripped" => {
                assert!(
                    shown.contains("do not carry the signatures"),
                    "{variant}: {shown}"
                )
            }
            _ => assert!(shown.contains("malformed or partial"), "{variant}: {shown}"),
        }
        assert_eq!(
            uploads(&tap),
            uploads_before,
            "{variant}: something was uploaded"
        );
        assert_eq!(
            std::fs::read(dir.join("state.json")).unwrap(),
            state_before,
            "{variant}: the record changed"
        );

        tap.clear_rewrite();
        let agent = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            None,
        ))
        .await
        .unwrap();
        assert_eq!(
            agent.pin().await.unwrap(),
            pin,
            "{variant}: the pin changed"
        );
        assert_eq!(
            uploads(&tap),
            uploads_before,
            "{variant}: the identity was published again"
        );
        let mut alice = Party {
            account,
            tap,
            agent,
            dir,
        };
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        assert_eq!(
            deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
                .await
                .len(),
            1,
            "{variant}"
        );
        assert_eq!(
            deliver(&mut bob, &pb, &mut alice, &Envelope::reply(reply()))
                .await
                .len(),
            1,
            "{variant}"
        );
    }
}

/// "No identity published" is concluded only from a well-formed, successful answer to
/// the agent's own key query. A malformed wrapper, a reported query failure, a malformed
/// section, or an answer that does not even contain the agent's device is unknown, not
/// absent: nothing is published, on first setup and on a later start alike. Honest
/// first setup and honest restart still work afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_bad_answer_to_the_own_key_query_never_leads_to_publication() {
    let variants = [
        "not-an-object",
        "failure-reported",
        "section-not-an-object",
        "device-keys-missing",
        "own-device-missing",
        "own-device-empty-object",
        "own-device-bad-signature",
        "own-device-other-key",
    ];
    let bad_answers = |tap: &Tap, me: String, variant: &'static str| {
        tap.rewrite(move |path, response| {
            if !path.contains("/keys/query") {
                return;
            }
            match variant {
                "not-an-object" => *response = json!([]),
                // A failure with no keys at all: what a lookup that did not happen looks like.
                "failure-reported" => {
                    *response = json!({ "failures": { "relay.test": { "status": 503 } } })
                }
                "section-not-an-object" => response["master_keys"] = json!("unavailable"),
                "device-keys-missing" => {
                    response.as_object_mut().unwrap().remove("device_keys");
                }
                "own-device-missing" => response["device_keys"][&me] = json!({}),
                // An object under the device's name that is not device keys at all.
                "own-device-empty-object" => {
                    for device in response["device_keys"][&me]
                        .as_object_mut()
                        .unwrap()
                        .values_mut()
                    {
                        *device = json!({});
                    }
                }
                // The device's keys with a signature that does not verify.
                "own-device-bad-signature" => {
                    for device in response["device_keys"][&me]
                        .as_object_mut()
                        .unwrap()
                        .values_mut()
                    {
                        for signature in device["signatures"][&me]
                            .as_object_mut()
                            .unwrap()
                            .values_mut()
                        {
                            let mut bytes = signature.as_str().unwrap().as_bytes().to_vec();
                            let i = bytes.len() / 2;
                            bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
                            *signature = json!(String::from_utf8(bytes).unwrap());
                        }
                    }
                }
                // The device's record with a different public key in it.
                _ => {
                    for device in response["device_keys"][&me]
                        .as_object_mut()
                        .unwrap()
                        .values_mut()
                    {
                        for key in device["keys"].as_object_mut().unwrap().values_mut() {
                            *key = json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
                        }
                    }
                }
            }
        });
    };
    let uploads = |tap: &Tap| {
        tap.calls()
            .iter()
            .filter(|c| {
                c.path.contains("/keys/device_signing/upload")
                    || c.path.contains("/keys/signatures/upload")
            })
            .count()
    };

    for variant in variants {
        // First setup: a store that never had an identity.
        let test = format!("badquery-{variant}");
        let account = register(relay(), &format!("{test}-new"), "NEWDEVICE").await;
        let dir = scratch(&format!("{test}-new"));
        let tap = Tap::new(&account);
        bad_answers(&tap, account.user_id.clone(), variant);
        let opened = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            Some(&account.password),
        ))
        .await;
        assert!(
            opened.is_err(),
            "{variant}: first setup went ahead on a bad answer"
        );
        drop(opened);
        assert_eq!(
            uploads(&tap),
            0,
            "{variant}: an identity was published on a bad answer"
        );
        tap.clear_rewrite();
        let agent = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            Some(&account.password),
        ))
        .await
        .unwrap();
        assert!(
            agent.pin().await.is_ok(),
            "{variant}: honest first setup did not complete"
        );
        drop(agent);

        // A later start of an established agent.
        let alice = party(&test, "alice").await;
        let pin = alice.agent.pin().await.unwrap();
        let Party {
            account,
            tap,
            agent,
            dir,
        } = alice;
        drop(agent);
        let state_before = std::fs::read(dir.join("state.json")).unwrap();
        let uploads_before = uploads(&tap);
        bad_answers(&tap, account.user_id.clone(), variant);
        let reopened = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            Some(&account.password),
        ))
        .await;
        assert!(
            reopened.is_err(),
            "{variant}: an established agent started on a bad answer"
        );
        drop(reopened);
        assert_eq!(
            uploads(&tap),
            uploads_before,
            "{variant}: the identity was re-published on a bad answer"
        );
        assert_eq!(
            std::fs::read(dir.join("state.json")).unwrap(),
            state_before,
            "{variant}"
        );
        tap.clear_rewrite();
        let agent = common::spawn_guard::quietly_async(Agent::open(
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &dir,
            &passphrase(),
            None,
        ))
        .await
        .unwrap();
        assert_eq!(agent.pin().await.unwrap(), pin, "{variant}");
        assert_eq!(uploads(&tap), uploads_before, "{variant}");
    }
}

/// #111: after `pair confirm`, the inviter's pairing waits for the invitee's room until a
/// sync joins it. A request asked in that window is "not now" (tried again by the owner
/// loop until its deadline), not "never": nothing is sent while the pairing is not
/// active, and once the room is joined the same request is committed and reaches the
/// peer. Control: on a revoked pairing, a request is "never".
#[tokio::test(flavor = "multi_thread")]
async fn a_request_while_the_room_is_joined_is_not_now_and_goes_once_joined() {
    use agent_inbox::owner::{Channel, Unsent};
    let mut alice = party("awaiting-room", "alice").await;
    let mut bob = party("awaiting-room", "bob").await;
    let invite = alice
        .agent
        .create_invite(std::time::Duration::from_secs(600))
        .await
        .unwrap();
    let (pb, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    let pa = alice.agent.confirm(&acceptance).await.unwrap();
    assert_eq!(
        alice.agent.pairing_state(&pa),
        Some(&PairingState::AwaitingRoom)
    );

    let message = request_with_id("req-awaiting-1");
    match alice.agent.request(&pa, &message).await {
        Err(Unsent::NotNow(_)) => {}
        other => panic!("expected not now while the room is joined, got {other:?}"),
    }

    // The room is joined on a sync; then the same request goes, and bob gets it.
    for _ in 0..20 {
        alice.agent.sync_once(200).await.unwrap();
        if alice.agent.pairing_state(&pa) == Some(&PairingState::Active) {
            break;
        }
    }
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    alice.agent.request(&pa, &message).await.unwrap();
    // Committed (stored encrypted); the owner loop delivers it, as here.
    alice.agent.flush_outgoing().await.unwrap();
    let got = bob.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", bob.agent.dropped());
    assert_eq!(got[0].pairing_id, pb);
    assert!(
        matches!(&got[0].parsed, Parsed::Request { request_id, .. } if request_id == "req-awaiting-1"),
        "{:?}",
        got[0].parsed
    );

    // Control: a revoked pairing never becomes active again.
    alice.agent.revoke(&pa).await.unwrap();
    match alice
        .agent
        .request(&pa, &request_with_id("req-awaiting-2"))
        .await
    {
        Err(Unsent::Never(_)) => {}
        other => panic!("expected never on a revoked pairing, got {other:?}"),
    }
}

// ---- bounded replay state and retiring (T4.5, T4.7) ----------------------------------

/// Closes the party's agent, changes its stored state with `change`, and opens it again.
async fn with_state(party: Party, change: impl FnOnce(&mut Value)) -> Party {
    let Party {
        account,
        tap,
        agent,
        dir,
    } = party;
    drop(agent);
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    change(&mut state);
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let agent = open(&account, &tap, &dir).await;
    Party {
        account,
        tap,
        agent,
        dir,
    }
}

/// The stored state of a party, as written.
fn stored(party: &Party) -> Value {
    serde_json::from_slice(&std::fs::read(party.dir.join("state.json")).unwrap()).unwrap()
}

/// Adds synthetic replay marks to a stored pairing until it holds `total`.
fn fill_marks(state: &mut Value, pairing: &str, total: usize) {
    let marks = state["pairings"][pairing]["replay_marks"]
        .as_object_mut()
        .unwrap();
    let mut i = 0;
    while marks.len() < total {
        marks.insert(format!("synthetic-session-{pairing}-{i}"), json!(0));
        i += 1;
    }
}

/// Makes the sender's next message open a new Megolm session, as after an interrupted
/// key share (the agent discards the session it cannot vouch for).
async fn next_message_in_a_new_session(party: Party, pairing: &str) -> Party {
    let pairing = pairing.to_owned();
    let mut party = with_state(party, move |state| {
        state["pairings"][&pairing]["key_share_open"] = json!(true);
    })
    .await;
    common::look(&mut party).await;
    party
}

fn marks_of(party: &Party, pairing: &str) -> usize {
    stored(party)["pairings"][pairing]["replay_marks"]
        .as_object()
        .unwrap()
        .len()
}

/// A pairing at its bound of replay marks still admits a later message of a session it
/// knows. A message that opens a new session suspends the pairing, durably, before any
/// of it is admitted: no mark is added, nothing is handed on, what was queued for the
/// pairing is gone, and the suspension holds after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_past_a_pairings_bound_suspends_it_first() {
    use agent_inbox::agent::{MAX_MARKS_PER_PAIRING, PAIRING_REPLAY_STATE_FULL};
    use agent_inbox::owner::Line;
    let mut alice = party("pairbound", "alice").await;
    let bob = party("pairbound", "bob").await;
    let mut bob = bob;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    let pb2 = pb.clone();
    let mut bob = with_state(bob, move |state| {
        fill_marks(state, &pb2, MAX_MARKS_PER_PAIRING)
    })
    .await;
    // The session already known: still admitted at the bound.
    assert_eq!(
        deliver(
            &mut alice,
            &pa,
            &mut bob,
            &Envelope::request(request_with_id("known"))
        )
        .await
        .len(),
        1
    );
    assert_eq!(marks_of(&bob, &pb), MAX_MARKS_PER_PAIRING);

    // A new session: refused, and the pairing suspended.
    let mut alice = next_message_in_a_new_session(alice, &pa).await;
    let dropped_before = bob.agent.dropped_total();
    assert!(
        deliver(
            &mut alice,
            &pa,
            &mut bob,
            &Envelope::request(request_with_id("new"))
        )
        .await
        .is_empty(),
        "admitted a message of a new session past the bound"
    );
    assert_eq!(bob.agent.dropped_total(), dropped_before + 1);
    assert_eq!(
        bob.agent.dropped().last(),
        Some(&DropReason::ReplayStateFull)
    );
    let suspended = PairingState::Suspended(PAIRING_REPLAY_STATE_FULL.into());
    assert_eq!(bob.agent.pairing_state(&pb), Some(&suspended));
    // The owner is told once, with the agent's reason (#146).
    assert_eq!(
        agent_inbox::owner::Channel::suspended(&mut bob.agent),
        [(pb.clone(), PAIRING_REPLAY_STATE_FULL.to_owned())]
    );
    assert!(agent_inbox::owner::Channel::suspended(&mut bob.agent).is_empty());
    assert!(
        bob.agent.line().gone(&pb),
        "the pairing's line is still open"
    );
    assert_eq!(
        marks_of(&bob, &pb),
        MAX_MARKS_PER_PAIRING,
        "a mark was added"
    );
    assert_eq!(stored(&bob)["pairings"][&pb]["state"], json!("suspended"));
    assert!(matches!(
        bob.agent
            .send_unguarded(&pb, &Envelope::reply(reply()))
            .await,
        Err(AgentError::PairingNotActive)
    ));

    // After a restart: still suspended, and nothing of the pairing is admitted.
    let mut bob = with_state(bob, |_| {}).await;
    assert_eq!(bob.agent.pairing_state(&pb), Some(&suspended));
    assert!(deliver(
        &mut alice,
        &pa,
        &mut bob,
        &Envelope::request(request_with_id("again"))
    )
    .await
    .is_empty());
    assert_eq!(marks_of(&bob, &pb), MAX_MARKS_PER_PAIRING);
}

/// If the suspension at the bound cannot be written, the agent halts as for any failed
/// write: nothing is handed on. Here the write fails before the state file is replaced,
/// so reopened, the pairing is as it was on disk, and the same new session suspends it
/// then.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_of_the_suspension_halts_the_agent() {
    use agent_inbox::agent::MAX_MARKS_PER_PAIRING;
    let mut alice = party("boundwrite", "alice").await;
    let mut bob = party("boundwrite", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let pb2 = pb.clone();
    let mut bob = with_state(bob, move |state| {
        fill_marks(state, &pb2, MAX_MARKS_PER_PAIRING)
    })
    .await;
    let obstacle = bob.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    alice
        .agent
        .send_unguarded(&pa, &Envelope::request(request()))
        .await
        .unwrap();
    assert!(
        matches!(bob.agent.sync_once(500).await, Err(AgentError::State(_))),
        "the suspension was not written, yet the sync went on"
    );
    assert!(matches!(
        bob.agent.sync_once(0).await,
        Err(AgentError::Halted)
    ));
    std::fs::remove_dir(&obstacle).unwrap();
    let mut bob = with_state(bob, |_| {}).await;
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
    assert_eq!(marks_of(&bob, &pb), MAX_MARKS_PER_PAIRING);
    assert!(bob.agent.sync_once(500).await.unwrap().is_empty());
    assert!(matches!(
        bob.agent.pairing_state(&pb),
        Some(PairingState::Suspended(_))
    ));
    assert_eq!(marks_of(&bob, &pb), MAX_MARKS_PER_PAIRING);
}

/// At the store's bound, a new session suspends the pairing it came for. The owner
/// recovers by retiring revoked pairings: their marks go and their rooms stay refused,
/// in one write. Pairing again then works in a new room, while the retired rooms are
/// refused on both paths (as invitee and as inviter), also after a restart, and the old
/// room's ciphertext is not admitted in the new one.
#[tokio::test(flavor = "multi_thread")]
async fn at_the_stores_bound_retiring_old_pairings_recovers() {
    use agent_inbox::agent::{MAX_MARKS_IN_STORE, STORE_REPLAY_STATE_FULL};
    let mut alice = party("storebound", "alice").await;
    let mut bob = party("storebound", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let first_room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    let old_event = seen_events(&bob.tap.calls(), &first_room)
        .into_iter()
        .rfind(|e| e["type"] == "m.room.encrypted")
        .unwrap();

    // An old, revoked pairing holds the rest of the store's capacity.
    let old = "pairing-0900";
    let old_room = "!synthetic-retired-room:relay.test";
    let pb2 = pb.clone();
    let mut bob = with_state(bob, move |state| {
        let mut record = state["pairings"][&pb2].clone();
        record["id"] = json!(old);
        record["room_id"] = json!(old_room);
        record["state"] = json!("revoked");
        record["replay_marks"] = json!({});
        record["shared_session"] = Value::Null;
        state["pairings"][old] = record;
        fill_marks(state, old, MAX_MARKS_IN_STORE - 1);
    })
    .await;

    let mut alice = next_message_in_a_new_session(alice, &pa).await;
    assert!(deliver(
        &mut alice,
        &pa,
        &mut bob,
        &Envelope::request(request_with_id("full"))
    )
    .await
    .is_empty());
    assert_eq!(
        bob.agent.dropped().last(),
        Some(&DropReason::ReplayStateFull)
    );
    assert_eq!(
        bob.agent.pairing_state(&pb),
        Some(&PairingState::Suspended(STORE_REPLAY_STATE_FULL.into()))
    );

    // Only a revoked pairing can be retired.
    assert!(matches!(
        bob.agent.retire(&pb),
        Err(AgentError::PairingNotRevoked)
    ));
    assert!(matches!(
        bob.agent.retire("pairing-0404"),
        Err(AgentError::PairingNotActive)
    ));
    // Retire the old pairing, and this one after revoking it: one write each.
    bob.agent.retire(old).unwrap();
    bob.agent.revoke(&pb).await.unwrap();
    bob.agent.retire(&pb).unwrap();
    let state = stored(&bob);
    assert!(state["pairings"].get(old).is_none() && state["pairings"].get(&pb).is_none());
    let used: Vec<&str> = state["used_rooms"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    assert!(used.contains(&old_room) && used.contains(&first_room.as_str()));
    assert!(matches!(
        bob.agent.retire(&pb),
        Err(AgentError::PairingNotActive)
    ));
    alice.agent.revoke(&pa).await.unwrap();

    // After a restart, both retired rooms are refused on both paths.
    let mut bob = with_state(bob, |_| {}).await;
    for retired in [first_room.clone(), old_room.to_owned()] {
        // Bob as invitee: the relay answers createRoom with the retired room.
        let invite = alice
            .agent
            .create_invite(Duration::from_secs(600))
            .await
            .unwrap();
        let reused = retired.clone();
        bob.tap.rewrite(move |path, response| {
            if path.contains("/createRoom") {
                response["room_id"] = json!(reused);
            }
        });
        assert!(
            matches!(
                bob.agent.accept_invite(&invite).await,
                Err(AgentError::InvalidPairingInput(_))
            ),
            "accepted into retired room {retired}"
        );
        bob.tap.clear_rewrite();
    }
    // Bob as inviter: an acceptance that names a retired room.
    let invite = bob
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (pa2, acceptance) = alice.agent.accept_invite(&invite).await.unwrap();
    for retired in [first_room.clone(), old_room.to_owned()] {
        let mut forged = acceptance.clone();
        forged.room_id = retired.clone();
        assert!(
            matches!(
                bob.agent.confirm(&forged).await,
                Err(AgentError::InvalidPairingInput(_))
            ),
            "confirmed into retired room {retired}"
        );
    }

    // The genuine acceptance works, in a new room, with capacity again.
    let pb3 = bob.agent.confirm(&acceptance).await.unwrap();
    for _ in 0..10 {
        bob.agent.sync_once(300).await.unwrap();
        if bob.agent.pairing_state(&pb3) == Some(&PairingState::Active) {
            break;
        }
    }
    assert_eq!(bob.agent.pairing_state(&pb3), Some(&PairingState::Active));
    alice.agent.sync_once(0).await.unwrap();
    assert_eq!(
        deliver(
            &mut alice,
            &pa2,
            &mut bob,
            &Envelope::request(request_with_id("after"))
        )
        .await
        .len(),
        1
    );

    // The first room's ciphertext, replayed into the new room: not admitted, kept unread (B6).
    let new_room = acceptance.room_id.clone();
    bob.tap.rewrite(move |path, response| {
        if path.contains("/sync") {
            inject(response, &new_room, old_event.clone());
        }
    });
    let dropped_before = bob.agent.dropped_total();
    for _ in 0..2 {
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
        assert_eq!(kept_unread(&bob, &pb3), 1);
    }
    assert_eq!(bob.agent.dropped_total(), dropped_before);
    assert_eq!(bob.agent.pairing_state(&pb3), Some(&PairingState::Active));
}

/// If the retiring write fails before the state file is replaced (its temporary file
/// cannot be made), the agent halts; reopened, the pairing is still revoked, with its
/// marks, and its room is not yet in the record of used rooms. (A failure after the
/// replacement, syncing the directory, may leave the retirement applied; T4.5.)
#[tokio::test(flavor = "multi_thread")]
async fn a_retire_failing_before_its_write_leaves_the_revoked_pairing() {
    let mut alice = party("retirewrite", "alice").await;
    let mut bob = party("retirewrite", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(
        deliver(&mut alice, &pa, &mut bob, &Envelope::request(request()))
            .await
            .len(),
        1
    );
    bob.agent.revoke(&pb).await.unwrap();
    let before = stored(&bob);
    let obstacle = bob.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    assert!(matches!(bob.agent.retire(&pb), Err(AgentError::State(_))));
    assert!(matches!(bob.agent.retire(&pb), Err(AgentError::Halted)));
    std::fs::remove_dir(&obstacle).unwrap();
    let bob = with_state(bob, |_| {}).await;
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Revoked));
    assert_eq!(stored(&bob), before);
}

/// Decision 009, 2b: a store being made on an account that existed before publishes its
/// first identity only while the account is still the inbox's alone. Ways it stops being
/// so after the store was loaded, each played by the relay's answers:
/// - another device appears (only the device list shows it): refused by the check that is
///   asked again right before the upload;
/// - an identity appears (keys/query shows it): refused as soon as an answer shows it;
/// - what is filed under this device's own ID is not its own keys (another encryption key,
///   or an empty entry): refused by that same check.
///
/// Each is a refusal of the account, the identity is not uploaded, and the failure says
/// that it was not published. Controls: a store started the usual way, on a newly
/// registered account, never asks for the device list and publishes its identity against
/// the same device answers; and an identity it does not hold is the refusal it always was.
#[tokio::test]
async fn on_an_existing_account_a_first_identity_waits_for_an_unused_account() {
    use agent_inbox::agent::IdentityOnAccount;
    fn late_device(path: &str, answer: &mut Value) {
        if path.ends_with("/devices") {
            if let Some(list) = answer["devices"].as_array_mut() {
                list.push(json!({ "device_id": "APPEARED" }));
            }
        }
    }
    fn late_identity(user: String) -> impl FnMut(&str, &mut Value) + Send + 'static {
        // A well-formed key that is nobody's (the curve's base point).
        const KEY: &str = "WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
        move |path, answer| {
            if path.ends_with("/keys/query") {
                for (section, usage) in [
                    ("master_keys", "master"),
                    ("self_signing_keys", "self_signing"),
                    ("user_signing_keys", "user_signing"),
                ] {
                    answer[section] = json!({ user.as_str(): {
                        "user_id": user, "usage": [usage],
                        "keys": { format!("ed25519:{KEY}"): KEY },
                    } });
                }
            }
        }
    }
    // In the keys answer that follows a device list (the account check asks the two in
    // that order, and nothing else asks for the device list), what is filed under this
    // device's ID is changed: its encryption key replaced by another valid one, or the
    // entry emptied.
    fn own_keys_changed(
        user: String,
        device: &'static str,
        emptied: bool,
    ) -> impl FnMut(&str, &mut Value) + Send + 'static {
        const OTHER_KEY: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI";
        let mut after_device_list = false;
        move |path, answer| {
            if path.ends_with("/devices") {
                after_device_list = true;
            } else if path.ends_with("/keys/query") && after_device_list {
                after_device_list = false;
                let entry = &mut answer["device_keys"][user.as_str()][device];
                assert!(
                    entry.is_object(),
                    "the relay does not file this device's keys"
                );
                if emptied {
                    *entry = json!({});
                } else {
                    entry["keys"][format!("curve25519:{device}")] = json!(OTHER_KEY);
                }
            }
        }
    }
    // A store for `account`, started as for an inbox being made from an existing account
    // or the usual way. With a failure of the first: what was known of the identity.
    async fn start(
        tap: &Tap,
        account: &Account,
        name: &str,
        existing: bool,
    ) -> Result<Agent<Tap>, (AgentError, Option<IdentityOnAccount>)> {
        let claimed = agent_inbox::agent::Claimed::new(&scratch(name), true).unwrap();
        let loaded = Agent::load_claimed(
            claimed,
            tap.clone(),
            &account.user_id,
            &account.device_id,
            &common::passphrase(),
        )
        .await
        .map_err(|e| (e, None))?;
        if existing {
            loaded
                .start_on_existing_account(Some(&account.password))
                .await
                .map_err(|failure| (failure.error, Some(failure.identity)))
        } else {
            loaded
                .start(Some(&account.password))
                .await
                .map_err(|e| (e, None))
        }
    }
    let uploaded = |tap: &Tap| {
        tap.calls()
            .iter()
            .any(|c| c.path.contains("device_signing/upload"))
    };
    let listed = |tap: &Tap| tap.calls().iter().any(|c| c.path.ends_with("/devices"));
    let not_published = Some(IdentityOnAccount::NotPublished);

    // Another device appears.
    let account = register(relay(), "late-device", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(late_device);
    let opened =
        common::spawn_guard::quietly_async(start(&tap, &account, "late-device", true)).await;
    assert!(
        matches!(&opened, Err((AgentError::AccountInUse(why), reached))
            if why.contains("another device") && *reached == not_published),
        "published, or refused for another reason"
    );
    assert!(listed(&tap), "the device list was not asked for");
    assert!(!uploaded(&tap), "the identity was uploaded");

    // An identity appears.
    let account = register(relay(), "late-identity", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(late_identity(account.user_id.clone()));
    let opened =
        common::spawn_guard::quietly_async(start(&tap, &account, "late-identity", true)).await;
    assert!(
        matches!(&opened, Err((AgentError::AccountInUse(why), reached))
            if why.contains("identity") && *reached == not_published),
        "published, or refused for another reason"
    );
    assert!(!uploaded(&tap), "the identity was uploaded");

    // Under this device's ID, another encryption key than its own.
    let account = register(relay(), "late-keys", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(own_keys_changed(
        account.user_id.clone(),
        "FIRSTDEVICE",
        false,
    ));
    let opened = common::spawn_guard::quietly_async(start(&tap, &account, "late-keys", true)).await;
    assert!(
        matches!(&opened, Err((AgentError::AccountInUse(why), reached))
            if why.contains("not its own") && *reached == not_published),
        "published, or refused for another reason"
    );
    assert!(!uploaded(&tap), "the identity was uploaded");

    // Under this device's ID, an empty entry.
    let account = register(relay(), "late-empty", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(own_keys_changed(
        account.user_id.clone(),
        "FIRSTDEVICE",
        true,
    ));
    let opened =
        common::spawn_guard::quietly_async(start(&tap, &account, "late-empty", true)).await;
    assert!(
        matches!(&opened, Err((AgentError::AccountUnclear(why), reached))
            if why.contains("malformed") && *reached == not_published),
        "published, or refused for another reason"
    );
    assert!(!uploaded(&tap), "the identity was uploaded");

    // Control: the usual start does not ask for the device list, and publishes.
    let account = register(relay(), "late-device-control", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(late_device);
    let opened =
        common::spawn_guard::quietly_async(start(&tap, &account, "late-device-control", false))
            .await;
    assert!(opened.is_ok(), "the usual start was refused");
    assert!(!listed(&tap), "the usual start asked for the device list");
    assert!(uploaded(&tap), "the usual start did not publish");

    // Control: in the usual start, an identity the store does not hold is refused as it
    // always was, and nothing is uploaded either.
    let account = register(relay(), "late-identity-control", "FIRSTDEVICE").await;
    let tap = Tap::new(&account);
    tap.rewrite(late_identity(account.user_id.clone()));
    let opened =
        common::spawn_guard::quietly_async(start(&tap, &account, "late-identity-control", false))
            .await;
    assert!(
        matches!(&opened, Err((AgentError::State(_), None))),
        "the usual start changed its refusal"
    );
    assert!(!uploaded(&tap), "the identity was uploaded");
}

// ---- what happened while this inbox did not look (T2, T4) ---------------------------

async fn send_requests(from: &mut Party, pairing: &str, tag: &str, n: usize) -> Vec<String> {
    let mut sent = Vec::new();
    for i in 0..n {
        let id = format!("req-{tag}-{i}");
        let request = Envelope::request(request_with_id(&id));
        from.agent.send_unguarded(pairing, &request).await.unwrap();
        sent.push(id);
    }
    sent
}

fn request_ids(received: &[agent_inbox::Received]) -> Vec<String> {
    let id = |r: &agent_inbox::Received| match &r.parsed {
        Parsed::Request { message, .. } => message["messageId"].as_str().unwrap().to_owned(),
        other => panic!("not a request: {other:?}"),
    };
    received.iter().map(id).collect()
}

/// `who` is brought into the room by `by`, comes in, and leaves again.
async fn passes_through(by: &Party, who: &Party, room: &str) {
    let path = |what: &str| format!("/_matrix/client/v3/rooms/{room}/{what}");
    let invite = json!({ "user_id": who.account.user_id });
    let post = |p: &Party, what: &str, body: Value| {
        let (tap, path) = (p.tap.clone(), path(what));
        async move { tap.raw(Method::Post, &path, Some(body)).await.unwrap() }
    };
    post(by, "invite", invite).await;
    post(who, "join", json!({})).await;
    post(who, "leave", json!({})).await;
}

/// As a version before this one left it: nothing is known of the room's past.
async fn from_before(party: Party, pairing: &str) -> Party {
    let pairing = pairing.to_owned();
    with_state(party, move |state| {
        let record = state["pairings"][&pairing].as_object_mut().unwrap();
        assert!(record.remove("covered").is_some());
    })
    .await
}

fn reads_of_history(party: &Party) -> usize {
    let calls = party.tap.calls();
    calls
        .iter()
        .filter(|c| c.path.contains("/messages?"))
        .count()
}

/// More than the relay puts into one answer: all of it arrives, in order and once.
#[tokio::test(flavor = "multi_thread")]
async fn everything_sent_during_a_long_absence_arrives_once() {
    let mut alice = party("absence", "alice").await;
    let mut bob = party("absence", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    for n in [9usize, 10, 11, 65] {
        let sent = send_requests(&mut alice, &pa, &format!("n{n}"), n).await;
        let got = bob.agent.sync_once(0).await.unwrap();
        assert_eq!(request_ids(&got), sent);
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
    }
    assert_eq!(bob.agent.dropped_total(), 0);
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
}

/// A third account that came and went is found however much was said after it, as in an
/// answer that is whole; nothing of that room is taken in, and it stays so.
#[tokio::test(flavor = "multi_thread")]
async fn a_third_member_who_left_is_found_behind_any_number_of_messages() {
    for n in [2usize, 14, 70] {
        let test = format!("passed-{n}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let carol = party(&test, "carol").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        passes_through(&alice, &carol, &room).await;
        send_requests(&mut alice, &pa, "after", n).await;
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty(), "{n}");
        assert!(is_suspended(bob.agent.pairing_state(&pb)), "{n}");
        let bob = with_state(bob, |_| {}).await;
        assert!(is_suspended(bob.agent.pairing_state(&pb)), "{n}");
    }
}

/// One of the two is away for a while and comes back, seen by either side, in an answer that
/// is whole and in one that is cut off: both ends are right, and the pairing still stops.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_who_was_away_in_between_stops_the_pairing() {
    for (case, more) in [("whole", 0usize), ("cut", 14)] {
        let test = format!("away-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        let path = |what: &str| format!("/_matrix/client/v3/rooms/{room}/{what}");
        let member = json!({ "user_id": alice.account.user_id });
        // Bob made the room, so his account can remove hers and ask it in again.
        for (who, what, body) in [
            (&bob, "kick", member.clone()),
            (&bob, "invite", member),
            (&alice, "join", json!({})),
        ] {
            let done = who.tap.raw(Method::Post, &path(what), Some(body)).await;
            done.unwrap();
        }
        send_requests(&mut alice, &pa, "after", more).await;
        for (party, pairing) in [(&mut bob, &pb), (&mut alice, &pa)] {
            assert!(party.agent.sync_once(0).await.unwrap().is_empty());
            let Some(PairingState::Suspended(why)) = party.agent.pairing_state(pairing) else {
                panic!("{case}: not suspended")
            };
            assert_eq!(
                why,
                "one of you left the pairing room or was removed from it"
            );
        }
    }
}

/// What was asked of the relay's news since then: whether each time with the whole state.
fn whole_state_asked(party: &Party, from: usize) -> Vec<bool> {
    let calls = party.tap.calls().split_off(from);
    let syncs = calls.iter().filter(|c| c.path.contains("/sync?"));
    syncs.map(|c| c.path.contains("full_state=true")).collect()
}

/// After an opening the whole state is asked for once, the same whether or not something waits to
/// be sent; and not when everything is held anew later.
#[tokio::test(flavor = "multi_thread")]
async fn the_whole_state_is_asked_for_once_after_an_opening() {
    for waits in [false, true] {
        let test = format!("once-{waits}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        // A new inbox has no position: its first answer is whole anyway.
        assert!(!whole_state_asked(&bob, 0).contains(&true));
        if waits {
            bob.tap.interrupt(Some("/send/m.room.encrypted/"));
            let queued = Envelope::request(request_with_id("queued"));
            assert!(bob.agent.send_unguarded(&pb, &queued).await.is_err());
            bob.tap.interrupt(None);
        }
        let from = bob.tap.calls().len();
        let mut bob = with_state(bob, |_| {}).await;
        for _ in 0..3 {
            bob.agent.sync_once(0).await.unwrap();
        }
        assert_eq!(whole_state_asked(&bob, from), [true, false, false]);
        let got = alice.agent.sync_once(300).await.unwrap();
        assert_eq!(got.len(), usize::from(waits));

        // A gap whose pages do not come holds everything anew: the ordinary answer has news.
        let sent = send_requests(&mut alice, &pa, "gap", 14).await;
        bob.tap.interrupt(Some("/messages?"));
        let from = bob.tap.calls().len();
        for _ in 0..3 {
            assert!(bob.agent.sync_once(0).await.is_err());
        }
        bob.tap.interrupt(None);
        assert_eq!(request_ids(&bob.agent.sync_once(0).await.unwrap()), sent);
        assert_eq!(whole_state_asked(&bob, from), [false; 4]);
    }
}

/// The answer with the whole state does not come, is refused, or is no answer: nothing is sent,
/// the position stays, and the next question is the ordinary one, which is enough.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_whole_state_the_ordinary_answer_is_enough() {
    for case in ["cut", "unknown", "refused-large", "too-large", "no-answer"] {
        let test = format!("ordinary-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        bob.tap.interrupt(Some("/send/m.room.encrypted/"));
        let queued = Envelope::request(request_with_id("queued"));
        assert!(bob.agent.send_unguarded(&pb, &queued).await.is_err());
        bob.tap.interrupt(None);
        let sent = send_requests(&mut alice, &pa, "away", 3).await;
        let position = stored(&bob)["since"].clone();
        let from = bob.tap.calls().len();
        let mut bob = with_state(bob, |_| {}).await;
        match case {
            "cut" => bob.tap.interrupt(Some("full_state")),
            "unknown" => bob.tap.refuse(Some(("full_state", 400, "M_INVALID_PARAM"))),
            "refused-large" => bob.tap.refuse(Some(("full_state", 413, "M_TOO_LARGE"))),
            "too-large" => bob.tap.too_large(Some("full_state")),
            _ => bob.tap.rewrite(|path, answer| {
                if path.contains("full_state") {
                    *answer = json!({});
                }
            }),
        }
        assert!(bob.agent.sync_once(0).await.is_err(), "{case}");
        assert!(bob.agent.flush_outgoing().await.is_err(), "{case}");
        assert_eq!(bob.agent.pending_outgoing(), 1, "{case}");
        assert_eq!(stored(&bob)["since"], position, "{case}");
        // What fails goes on failing: it is not asked for again.
        let got = bob.agent.sync_once(0).await.unwrap();
        assert_eq!(request_ids(&got), sent, "{case}");
        assert_eq!(bob.agent.pending_outgoing(), 0, "{case}");
        let mut asked = whole_state_asked(&bob, from);
        if asked.len() == 2 {
            assert!(asked.remove(0), "{case}");
        }
        assert_eq!(asked, [false], "{case}");
        let arrived = alice.agent.sync_once(300).await.unwrap();
        assert_eq!(request_ids(&arrived), ["queued"], "{case}");
    }
}

/// The answer with the whole state and the ordinary one, after the same absence: the same
/// messages, once and in order, as many keys claimed and given, and a room of nobody is left
/// alone. The whole state names each account of a room, so its keys are looked at once more.
#[tokio::test(flavor = "multi_thread")]
async fn the_whole_state_takes_in_the_same_as_the_ordinary_answer() {
    for n in [0usize, 3, 14] {
        let (mut both, mut looks) = (Vec::new(), Vec::new());
        for whole in [true, false] {
            let test = format!("same-{n}-{whole}");
            let mut alice = party(&test, "alice").await;
            let mut bob = party(&test, "bob").await;
            let (pa, pb) = pair(&mut alice, &mut bob).await;
            let path = "/_matrix/client/v3/createRoom";
            let made = bob.tap.raw(Method::Post, path, Some(json!({}))).await;
            let nobodys = made.unwrap()["room_id"].as_str().unwrap().to_owned();
            bob.agent.sync_once(0).await.unwrap();
            let sent = send_requests(&mut alice, &pa, "away", n).await;
            let mut bob = with_state(bob, |_| {}).await;
            if !whole {
                bob.tap.interrupt(Some("full_state"));
                assert!(bob.agent.sync_once(0).await.is_err());
                bob.tap.interrupt(None);
            }
            let from = bob.tap.calls().len();
            let got = look(&mut bob).await;
            assert_eq!(request_ids(&got), sent, "{n} {whole}");
            let calls = bob.tap.calls().split_off(from);
            let named = calls.iter().any(|c| {
                let joined = c.response.pointer("/rooms/join");
                c.path.contains("/sync?") && joined.is_some_and(|j| j.get(&nobodys).is_some())
            });
            assert_eq!(named, whole, "positive control");
            let of_nobody = |c: &&common::Call| c.path.contains(&nobodys[1..]);
            assert_eq!(calls.iter().filter(of_nobody).count(), 0);
            let reply = Envelope::request(request_with_id("after"));
            bob.agent.send_unguarded(&pb, &reply).await.unwrap();
            assert_eq!(alice.agent.sync_once(300).await.unwrap().len(), 1);
            // Opened again: nothing comes a second time.
            let mut bob = with_state(bob, |_| {}).await;
            assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
            assert_eq!(bob.agent.dropped_total(), 0);
            assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
            let calls = bob.tap.calls().split_off(from);
            let count = |what: &str| calls.iter().filter(|c| c.path.contains(what)).count();
            both.push(
                [
                    "/keys/upload",
                    "/keys/claim",
                    "/sendToDevice/",
                    "/messages?",
                    "/send/m.room",
                ]
                .map(count),
            );
            looks.push(count("/keys/query"));
        }
        assert_eq!(both[0], both[1], "{n}");
        assert!((looks[1]..=looks[1] + 2).contains(&looks[0]), "{looks:?}");
    }
}

/// A third account in the room while this inbox was closed: there still, or gone again, before
/// any number of messages, and also if only the unordered state names it. The contact stops at
/// the first answer, nothing is sent, and the next openings change nothing of it; also if the
/// pages of what was left out do not come.
#[tokio::test(flavor = "multi_thread")]
async fn a_third_member_is_found_in_the_first_answer_after_an_opening() {
    for (gone, n, case) in [
        (true, 0usize, "whole"),
        (true, 14, "whole"),
        (false, 0, "whole"),
        (false, 14, "whole"),
        (false, 2, "state"),
        (true, 2, "state"),
        (true, 14, "pages"),
        (false, 14, "pages"),
    ] {
        let test = format!("opened-{gone}-{n}-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let carol = party(&test, "carol").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        bob.tap.interrupt(Some("/send/m.room.encrypted/"));
        let queued = Envelope::request(request_with_id("queued"));
        assert!(bob.agent.send_unguarded(&pb, &queued).await.is_err());
        bob.tap.interrupt(None);
        if gone {
            passes_through(&alice, &carol, &room).await;
        } else {
            let path = |what: &str| format!("/_matrix/client/v3/rooms/{room}/{what}");
            let carols = json!({ "user_id": carol.account.user_id });
            for (who, what, body) in [(&alice, "invite", carols), (&carol, "join", json!({}))] {
                let done = who.tap.raw(Method::Post, &path(what), Some(body)).await;
                done.unwrap();
            }
        }
        send_requests(&mut alice, &pa, "after", n).await;
        if case == "state" {
            let (of, who) = (room.clone(), carol.account.user_id.clone());
            let membership = if gone { "leave" } else { "join" };
            bob.tap.rewrite(move |path, answer| {
                let place = answer.pointer_mut("/rooms/join");
                let Some(room) = place.and_then(|j| j.get_mut(&of)) else {
                    return;
                };
                assert!(path.contains("full_state"));
                let events = room["timeline"]["events"].as_array_mut().unwrap();
                events.retain(|e| e["type"] != "m.room.member");
                room["state"] = json!({ "events": [{ "type": "m.room.member",
                    "event_id": "$synthetic", "sender": who, "state_key": who,
                    "content": { "membership": membership } }] });
            });
        }
        let read = reads_of_history(&bob);
        let from = bob.tap.calls().len();
        let mut bob = with_state(bob, |_| {}).await;
        if n == 14 {
            // Looked through only, and no page is asked for; the ordinary answer reads them.
            assert!(bob.agent.sync_once(0).await.is_err());
            assert_eq!(whole_state_asked(&bob, from), [true]);
            assert_eq!(reads_of_history(&bob), read);
        }
        if case == "pages" {
            bob.tap.interrupt(Some("/messages?"));
            let _ = bob.agent.sync_once(0).await;
            bob.tap.interrupt(None);
        }
        for _ in 0..2 {
            assert!(look(&mut bob).await.is_empty(), "{test}");
            let Some(PairingState::Suspended(why)) = bob.agent.pairing_state(&pb) else {
                panic!("{test}: not suspended")
            };
            assert_eq!(why, "a third member appeared in the pairing room");
            bob.tap.clear_rewrite();
            bob = with_state(bob, |_| {}).await;
        }
        let calls = bob.tap.calls().split_off(from);
        assert!(calls[..].iter().any(|c| c.path.contains("full_state")));
        for never in ["/sendToDevice/", "/send/m.room", "/keys/claim"] {
            let sent = calls.iter().filter(|c| c.path.contains(never)).count();
            assert_eq!(sent, 0, "{test}: {never}");
        }
    }
}

/// What only the state of the first answer says, while something was left out of it, is written
/// at once, also of a room where nothing was left out. The ordinary answer does not say it again:
/// that changes nothing, and neither does another opening. The other contact goes on, and
/// everything it sent arrives once and in order.
#[tokio::test(flavor = "multi_thread")]
async fn what_only_the_first_answer_says_is_kept() {
    const THIRD: &str = "a third member appeared in the pairing room";
    const LEFT: &str = "one of you left the pairing room or was removed from it";
    for (i, (who, membership, why, in_the_gap)) in [
        ("carol", json!("join"), THIRD, false),
        ("carol", json!("leave"), THIRD, false),
        ("carol", json!("invite"), THIRD, true),
        ("carol", json!(7), "unreadably", false),
        ("dave", json!("leave"), LEFT, false),
        ("bob", json!("leave"), LEFT, false),
    ]
    .into_iter()
    .enumerate()
    {
        let test = format!("observed-{i}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let mut dave = party(&test, "dave").await;
        let (pa, pb_alice) = pair(&mut alice, &mut bob).await;
        let (_, pb_dave) = pair(&mut dave, &mut bob).await;
        for pairing in [&pb_alice, &pb_dave] {
            bob.tap.interrupt(Some("/send/m.room.encrypted/"));
            let queued = Envelope::request(request_with_id("queued"));
            assert!(bob.agent.send_unguarded(pairing, &queued).await.is_err());
            bob.tap.interrupt(None);
        }
        let sent = send_requests(&mut alice, &pa, "gap", 14).await;
        // The one it is said of, and the other one.
        let (of, other) = match in_the_gap {
            true => (&pb_alice, &pb_dave),
            false => (&pb_dave, &pb_alice),
        };
        let room = bob.agent.pairing_room(of).unwrap().to_owned();
        let member = match who {
            "dave" => dave.account.user_id.clone(),
            "bob" => bob.account.user_id.clone(),
            _ => "@carol:relay.test".to_owned(),
        };
        bob.tap.rewrite(move |path, answer| {
            if path.contains("full_state") {
                answer["rooms"]["join"][&room]["state"]["events"] = json!([{
                    "type": "m.room.member", "event_id": "$synthetic", "sender": member,
                    "state_key": member, "content": { "membership": membership } }]);
            }
        });
        let position = stored(&bob)["since"].clone();
        let read = reads_of_history(&bob);
        let from = bob.tap.calls().len();
        let mut bob = with_state(bob, |_| {}).await;
        let first = bob.agent.sync_once(0).await;
        assert!(matches!(first, Err(AgentError::HistoryOpen)), "{i}");
        let judged = |bob: &Party| {
            let Some(PairingState::Suspended(is)) = bob.agent.pairing_state(of) else {
                panic!("{i}: not suspended")
            };
            assert!(is.contains(why), "{i}: {is}");
            assert_eq!(bob.agent.pairing_state(other), Some(&PairingState::Active));
        };
        judged(&bob);
        assert_eq!(stored(&bob)["since"], position);
        assert_eq!(reads_of_history(&bob), read, "judged before any page");
        assert!(bob.agent.flush_outgoing().await.is_err(), "still held");
        bob.tap.clear_rewrite();
        // What waited for that contact is deleted before the store can be opened again.
        bob.agent.prune_outgoing().await.unwrap();
        // The next opening does not even get the whole state.
        let mut bob = with_state(bob, |_| {}).await;
        judged(&bob);
        bob.tap.interrupt(Some("full_state"));
        assert!(bob.agent.sync_once(0).await.is_err());
        bob.tap.interrupt(None);
        assert_eq!(whole_state_asked(&bob, from), [true]);
        let calls = bob.tap.calls().split_off(from);
        assert!(!calls.iter().any(|c| c.path.contains("/send")), "{i}");
        let got = bob.agent.sync_once(0).await.unwrap();
        let there = if in_the_gap { Vec::new() } else { sent };
        assert_eq!(request_ids(&got), there, "{i}");
        judged(&bob);
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
        for (party, pairing) in [(&mut alice, &pb_alice), (&mut dave, &pb_dave)] {
            let got = party.agent.sync_once(300).await.unwrap();
            assert_eq!(got.len(), usize::from(pairing == other), "{i}");
        }
    }
}

/// The same handed over directly: for a pairing that still waits for its room or for the other
/// side, and with a join, which is neither told nor remembered from an answer that is not whole.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_whole_judges_every_room_and_tells_no_join() {
    use agent_inbox::owner::Channel;
    let mut alice = party("direct", "alice").await;
    let mut bob = party("direct", "bob").await;
    let mut dave = party("direct", "dave").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let life = Duration::from_secs(600);
    // Alice waits for Dave to come in; Bob waits for the room of his second pairing.
    let invite = dave.agent.create_invite(life).await.unwrap();
    let (pa_dave, acceptance) = alice.agent.accept_invite(&invite).await.unwrap();
    dave.agent.confirm(&acceptance).await.unwrap();
    let invite = bob.agent.create_invite(life).await.unwrap();
    let (_, acceptance) = dave.agent.accept_invite(&invite).await.unwrap();
    let pb_dave = bob.agent.confirm(&acceptance).await.unwrap();
    assert_eq!(
        bob.agent.pairing_state(&pb_dave),
        Some(&PairingState::AwaitingRoom)
    );
    let member = |who: &str, membership: &str| {
        json!({ "state": { "events": [{ "type": "m.room.member", "event_id": "$synthetic",
            "sender": who, "state_key": who, "content": { "membership": membership } }] } })
    };
    let not_whole = |gap: &str, room: &str, said: Value| {
        let limited = json!({ "timeline": { "limited": true, "events": [] } });
        json!({ "next_batch": "synthetic", "rooms": { "join": { gap: limited, room: said } } })
    };

    let position = stored(&alice)["since"].clone();
    let gap = alice.agent.pairing_room(&pa).unwrap().to_owned();
    let room = alice.agent.pairing_room(&pa_dave).unwrap().to_owned();
    let before = stored(&alice);
    let joins = member(&dave.account.user_id, "join");
    let news = not_whole(&gap, &room, joins);
    assert!(alice.agent.sync_apply(news.clone()).await.is_err());
    assert!(Channel::take_in(&mut alice.agent, news).await.is_err());
    assert_eq!(stored(&alice), before, "nothing is written of a join");
    assert_eq!(Channel::joined(&mut alice.agent), Vec::<String>::new());
    // Then the answer that is whole tells it, once.
    dave.agent.sync_once(0).await.unwrap();
    alice.agent.sync_once(0).await.unwrap();
    assert_eq!(Channel::joined(&mut alice.agent), [pa_dave]);
    assert_ne!(stored(&alice)["since"], position);

    // Malformed anywhere: nothing of it is judged.
    let room = bob.agent.pairing_room(&pb_dave).unwrap().to_owned();
    let gap = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let third = not_whole(&gap, &room, member("@carol:relay.test", "join"));
    let mut malformed = third.clone();
    malformed["to_device"] = json!("synthetic");
    let before = stored(&bob);
    assert!(bob.agent.sync_apply(malformed).await.is_err());
    assert_eq!(stored(&bob), before);
    assert!(bob.agent.sync_apply(third).await.is_err());
    assert!(is_suspended(bob.agent.pairing_state(&pb_dave)));
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
}

/// The same through the open inbox, with a timer that never comes: more than one answer holds was
/// sent while it was closed. All of it is answered, once, after one question more and no pause. If
/// a page fails then, or the first answer is too large, the inbox pauses as ever.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_inbox_takes_in_a_long_absence_with_one_question_more() {
    use agent_inbox::owner::Command;
    for case in ["whole", "pages", "too-large"] {
        let test = format!("open-gap-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        for i in 0..14 {
            let id = format!("req-m{i}");
            let more = request_now(&id, "activity.query", time::Duration::hours(1));
            let more = Envelope::request(more);
            alice.agent.send_unguarded(&pa, &more).await.unwrap();
        }
        let from = bob.tap.calls().len();
        let bob = with_state(bob, |_| {}).await;
        match case {
            "pages" => bob.tap.interrupt(Some("/messages?")),
            "too-large" => bob.tap.too_large(Some("full_state")),
            _ => {}
        }
        let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
        let seconds = if case == "whole" { 15 } else { 7 };
        let mut console = Typing::new(vec![(seconds, Command::Stop)]);
        let _ = owner.run(&mut console, |_| std::future::pending()).await;
        let calls = tap.calls().split_off(from);
        let syncs: Vec<_> = calls.iter().filter(|c| c.path.contains("/sync?")).collect();
        let cut_off = tap.cut_off.lock().unwrap().len();
        let sent = calls.iter().filter(|c| c.path.contains("/send/m.room"));
        let sent = sent.count();
        if case == "too-large" {
            assert_eq!((syncs.len(), cut_off, sent), (0, 1, 0));
            continue;
        }
        let whole = |c: &common::Call| c.path.contains("full_state");
        assert!(whole(syncs[0]) && !syncs[1..].iter().any(|c| whole(c)));
        // Both from the same position.
        let since = |c: &common::Call| {
            let at = c.path.split("since=").nth(1).unwrap().to_owned();
            at.split('&').next().unwrap().to_owned()
        };
        assert_eq!(since(syncs[0]), since(syncs[1]));
        if case == "pages" {
            assert_eq!((syncs.len(), cut_off, sent), (2, 1, 0));
            continue;
        }
        assert_eq!(sent, 14);
        let mut back = 0;
        for _ in 0..3 {
            back += alice.agent.sync_once(300).await.unwrap().len();
        }
        assert_eq!(back, 14);
    }
}

/// Asking again at once belongs to the turn that looked through the first answer after an
/// opening: not to calls beside the open inbox, not to another answer, and not to a failure.
#[tokio::test(flavor = "multi_thread")]
async fn asking_again_at_once_belongs_to_that_answer_alone() {
    use agent_inbox::owner::Channel;
    let mut alice = party("again", "alice").await;
    let mut bob = party("again", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let sent = send_requests(&mut alice, &pa, "gap", 14).await;
    let gap = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let limited = json!({ "timeline": { "limited": true, "events": [] } });
    let limited = json!({ "next_batch": "synthetic", "rooms": { "join": { gap: limited } } });

    // Taken in beside the open inbox: nothing is left for a later failure.
    let mut bob = with_state(bob, |_| {}).await;
    let first = bob.agent.sync_once(0).await;
    assert!(matches!(first, Err(AgentError::HistoryOpen)));
    assert!(bob.agent.take_in(limited.clone()).await.is_err());
    assert!(!bob.agent.asks_again_now());
    // The same if it was asked for and taken in by two calls.
    let mut bob = with_state(bob, |_| {}).await;
    let news = bob.agent.sync_wait(0).await.unwrap();
    let first = bob.agent.sync_apply(news).await;
    assert!(matches!(first, Err(AgentError::HistoryOpen)));
    assert!(bob.agent.take_in(limited.clone()).await.is_err());
    assert!(!bob.agent.asks_again_now());

    // The first answer in its turn: once.
    let mut bob = with_state(bob, |_| {}).await;
    let news = bob.agent.sync_wait(0).await.unwrap();
    assert!(bob.agent.take_in(news.clone()).await.is_err());
    assert!(bob.agent.asks_again_now());
    assert!(!bob.agent.asks_again_now());
    // The same news once more, and others that are not whole, are not that answer.
    for news in [news, limited] {
        assert!(bob.agent.take_in(news).await.is_err());
        assert!(!bob.agent.asks_again_now());
    }
    assert_eq!(request_ids(&bob.agent.sync_once(0).await.unwrap()), sent);

    // What it says cannot be written: that is a failure.
    send_requests(&mut alice, &pa, "more", 14).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let mut bob = with_state(bob, |_| {}).await;
    let mut news = bob.agent.sync_wait(0).await.unwrap();
    assert_eq!(news["rooms"]["join"][&room]["timeline"]["limited"], true);
    news["rooms"]["join"][&room]["state"]["events"] = json!([{ "type": "m.room.member",
        "event_id": "$synthetic", "sender": "@carol:relay.test",
        "state_key": "@carol:relay.test", "content": { "membership": "join" } }]);
    std::fs::create_dir(bob.dir.join("state.json.tmp")).unwrap();
    assert!(bob.agent.take_in(news).await.is_err());
    assert!(!bob.agent.asks_again_now());
}

/// One of the two was away and is back while this inbox was closed. The whole state says only
/// that both are there now: the contact stops all the same, and a state that shows both does
/// not bring it back.
#[tokio::test(flavor = "multi_thread")]
async fn both_there_now_does_not_hide_that_one_was_away() {
    for more in [0usize, 14] {
        let test = format!("opened-away-{more}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        let path = |what: &str| format!("/_matrix/client/v3/rooms/{room}/{what}");
        let member = json!({ "user_id": alice.account.user_id });
        for (who, what, body) in [
            (&bob, "kick", member.clone()),
            (&bob, "invite", member),
            (&alice, "join", json!({})),
        ] {
            let done = who.tap.raw(Method::Post, &path(what), Some(body)).await;
            done.unwrap();
        }
        send_requests(&mut alice, &pa, "after", more).await;
        for (mut party, pairing) in [(bob, &pb), (alice, &pa)] {
            for _ in 0..2 {
                party = with_state(party, |_| {}).await;
                assert!(look(&mut party).await.is_empty());
                assert!(is_suspended(party.agent.pairing_state(pairing)), "{test}");
            }
        }
    }
}

/// While the answer with the whole state does not come, a reply that waits to be sent is still
/// deleted at its deadline, and the inbox stops at once. Then it goes on with the ordinary
/// question.
#[tokio::test(flavor = "multi_thread")]
async fn deadlines_and_quit_are_served_while_the_whole_state_does_not_come() {
    use agent_inbox::owner::Command;
    let mut alice = party("first-hangs", "alice").await;
    let mut bob = party("first-hangs", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let desk = desked_live(bob, &pb);
    let (mut owner, tap, account, dir) = (desk.owner, desk.tap, desk.account, desk.dir);
    let yes = held_for_a_yes(&mut alice, &pa, &pb, &mut owner, 12).await;
    let asked = std::time::Instant::now();
    tap.interrupt(Some("/send/m.room.encrypted/"));
    let mut console = Typing::new(vec![(0, yes), (2, Command::Stop)]);
    let _ = owner.run(&mut console, real_sleep).await;
    drop(owner);
    tap.interrupt(None);
    let agent = open(&account, &tap, &dir).await;
    assert_eq!(agent.pending_outgoing(), 1);
    let bob = Party {
        account,
        tap,
        agent,
        dir,
    };
    let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
    tap.hang(Some("full_state"));
    let from = tap.calls().len();
    let left = Duration::from_secs(14).saturating_sub(asked.elapsed());
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let mut console = Waiting {
        stop: Some(stopped),
        ..Default::default()
    };
    let stopping = async {
        tokio::time::sleep(left).await;
        stop.send(()).unwrap();
        std::time::Instant::now()
    };
    let (_, stopped) = tokio::join!(owner.run(&mut console, real_sleep), stopping);
    assert!(stopped.elapsed() < Duration::from_secs(1));
    assert_eq!(owner.channel().pending_outgoing(), 0, "past its deadline");
    assert_eq!(tap.hung.lock().unwrap().len(), 1, "positive control");
    let sent = |calls: &[common::Call]| calls.iter().any(|c| c.path.contains("/send/m.room"));
    assert!(!sent(&tap.calls()[from..]));

    // It would still not come, and is not asked for again.
    let next = Envelope::request(request_now(
        "req-next",
        "activity.query",
        time::Duration::hours(1),
    ));
    alice.agent.send_unguarded(&pa, &next).await.unwrap();
    let mut console = Typing::new(vec![(5, Command::Stop)]);
    let _ = owner.run(&mut console, real_sleep).await;
    assert_eq!(tap.hung.lock().unwrap().len(), 1);
    assert!(sent(&tap.calls()[from..]), "the answer to it has left");
}

/// This account is out of the room, and stays out: the relay names it among the rooms left.
#[tokio::test(flavor = "multi_thread")]
async fn being_out_of_the_room_stops_the_pairing() {
    let mut alice = party("out", "alice").await;
    let mut bob = party("out", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    let path = format!("/_matrix/client/v3/rooms/{room}/leave");
    let left = bob.tap.raw(Method::Post, &path, Some(json!({}))).await;
    left.unwrap();
    for (party, pairing) in [(&mut bob, &pb), (&mut alice, &pa)] {
        assert!(party.agent.sync_once(0).await.unwrap().is_empty());
        assert!(is_suspended(party.agent.pairing_state(pairing)));
    }
    let named = |c: &common::Call| {
        c.response
            .pointer("/rooms/leave")
            .is_some_and(|r| r.get(&room).is_some())
    };
    assert!(bob.tap.calls().iter().any(named), "positive control");
}

/// Listening goes on beside a commit. When it finds an answer cut off while the commit waits
/// for the relay, the commit ends before anything more leaves: no one-time key is claimed, no
/// room key is sent, nothing is encrypted; also when no key would have been needed.
#[tokio::test(flavor = "multi_thread")]
async fn a_gap_found_during_a_commit_stops_the_commit() {
    use agent_inbox::owner::Line;
    for (case, waits_at, key_known) in [
        ("query", "/keys/query", false),
        ("claim", "/keys/claim", false),
        ("known", "/keys/query", true),
    ] {
        let test = format!("midway-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        if key_known {
            let first = Envelope::request(request_with_id("first"));
            bob.agent.send_unguarded(&pb, &first).await.unwrap();
        }
        send_requests(&mut alice, &pa, "gap", 14).await;
        let before = bob.tap.calls().len();
        bob.tap.interrupt(Some("/messages?"));
        bob.tap.delay(Some((waits_at, Duration::from_secs(3))));
        let line = bob.agent.line();
        let listening = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(line.wait().await.is_err());
        };
        let midway = Envelope::request(request_with_id("midway"));
        let (sent, ()) = tokio::join!(bob.agent.send_unguarded(&pb, &midway), listening);
        assert!(sent.is_err(), "{case}");
        assert_eq!(bob.agent.pending_outgoing(), 0, "{case}: it was encrypted");
        let calls = bob.tap.calls().split_off(before);
        let count = |what: &str| calls.iter().filter(|c| c.path.contains(what)).count();
        assert_eq!(count(waits_at), 1, "{case}: positive control");
        assert_eq!(count("/keys/claim"), usize::from(case == "claim"), "{case}");
        assert_eq!(count("/sendToDevice/") + count("/send/m.room"), 0, "{case}");
        // The same message goes once the gap is read.
        bob.tap.interrupt(None);
        bob.tap.delay(None);
        assert_eq!(bob.agent.sync_once(0).await.unwrap().len(), 14, "{case}");
        bob.agent.send_unguarded(&pb, &midway).await.unwrap();
        let arrived = request_ids(&alice.agent.sync_once(300).await.unwrap());
        assert_eq!(arrived.last().map(String::as_str), Some("midway"), "{case}");
    }
}

/// An event about a member that can't be read stops the pairing wherever the answer has it:
/// among the state, in the timeline, and as the event at which a gap is closed.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_member_event_stops_the_pairing_wherever_it_is() {
    for (case, more) in [("state", 1usize), ("timeline", 1), ("meeting", 14)] {
        let test = format!("unreadable-{case}");
        let mut alice = party(&test, "alice").await;
        let mut bob = party(&test, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
        send_requests(&mut alice, &pa, "more", more).await;
        bob.tap.rewrite(move |path, answer| {
            let Some(room) = answer
                .pointer_mut("/rooms/join")
                .and_then(|j| j.get_mut(&room))
            else {
                return;
            };
            assert!(path.contains("/sync"));
            let bad = json!({ "type": "m.room.member", "event_id": "$synthetic",
                "state_key": "@carol:relay.test", "content": { "membership": 7 } });
            if case == "state" {
                room["state"] = json!({ "events": [bad] });
            } else {
                let first = &mut room["timeline"]["events"][0];
                let id = first["event_id"].clone();
                *first = bad;
                first["event_id"] = id;
            }
        });
        assert!(bob.agent.sync_once(0).await.unwrap().is_empty(), "{case}");
        let Some(PairingState::Suspended(why)) = bob.agent.pairing_state(&pb) else {
            panic!("{case}: not suspended")
        };
        assert!(
            why.ends_with("it names a member unreadably"),
            "{case}: {why}"
        );
    }
}

/// The reading of what was left out fails at each of its steps: nothing is taken in, nothing
/// is sent, the position stays, also over a restart; then everything arrives once.
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_reading_loses_nothing_and_takes_nothing_in() {
    let mut alice = party("broken", "alice").await;
    let mut bob = party("broken", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let sent = send_requests(&mut alice, &pa, "gap", 120).await;
    let position = stored(&bob)["since"].clone();
    // One message was already prepared when the gap is found.
    bob.tap.interrupt(Some("/send/m.room.encrypted/"));
    let before = Envelope::request(request_with_id("before"));
    assert!(bob.agent.send_unguarded(&pb, &before).await.is_err());
    let prepared = bob.tap.calls().len();
    for page in 0..3 {
        // The page is there but the connection breaks: from this one on, none.
        let tap = bob.tap.clone();
        let seen = std::sync::Mutex::new(0);
        bob.tap.rewrite(move |path, _| {
            let mut seen = seen.lock().unwrap();
            *seen += usize::from(path.contains("/messages?"));
            if *seen >= page {
                tap.interrupt(Some("/messages?"));
            }
        });
        assert!(bob.agent.sync_once(0).await.is_err(), "page {page}");
        assert_eq!(bob.agent.waits_for_history().as_deref(), Some(&*pb));
        let held = Envelope::request(request_with_id("held"));
        assert!(bob.agent.send_unguarded(&pb, &held).await.is_err());
        assert_eq!(bob.agent.pending_outgoing(), 1, "nothing is even prepared");
        assert_eq!(stored(&bob)["since"], position);
        bob.tap.clear_rewrite();
        if page == 1 {
            bob = with_state(bob, |_| {}).await;
            // The first answer after an opening asks for no page, and is not taken in either.
            let first = bob.agent.sync_once(0).await;
            assert!(matches!(first, Err(AgentError::HistoryOpen)));
            assert_eq!(stored(&bob)["since"], position);
        }
    }
    let left = bob.tap.calls().split_off(prepared);
    assert!(!left.iter().any(|c| c.path.contains("/sendToDevice/")));
    assert!(!left
        .iter()
        .any(|c| c.path.contains("/send/m.room.encrypted/")));
    bob.tap.interrupt(None);
    let got = bob.agent.sync_once(0).await.unwrap();
    assert_eq!(request_ids(&got), sent);
    assert_eq!(bob.agent.waits_for_history(), None);
    assert_eq!(bob.agent.pending_outgoing(), 0, "what waited has left");
    assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
    let arrived = alice.agent.sync_once(300).await.unwrap();
    assert_eq!(request_ids(&arrived), ["before"]);
}

/// The state cannot be written after the answer was read: the inbox stops, and after a
/// restart everything that was not handed on before arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_write_after_the_reading_does_not_move_the_position() {
    let mut alice = party("unwritten", "alice").await;
    let mut bob = party("unwritten", "bob").await;
    let (pa, _) = pair(&mut alice, &mut bob).await;
    let sent = send_requests(&mut alice, &pa, "gap", 14).await;
    let position = stored(&bob)["since"].clone();
    let obstacle = bob.dir.join("state.json.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    assert!(bob.agent.sync_once(0).await.is_err());
    assert_eq!(stored(&bob)["since"], position);
    std::fs::remove_dir(&obstacle).unwrap();
    let mut bob = with_state(bob, |_| {}).await;
    assert_eq!(request_ids(&common::look(&mut bob).await), sent);
}

/// An inbox from an older version: its room is read once from the creation before anything
/// is sent or taken in. Clean: it goes on, and is not read again.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_inbox_with_a_clean_past_goes_on() {
    let mut alice = party("older", "alice").await;
    let mut bob = party("older", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    // Both sides of a pairing: the one that made the room and the one that joined it.
    for (party_is_bob, pairing) in [(true, pb.clone()), (false, pa.clone())] {
        let old = if party_is_bob { &mut bob } else { &mut alice };
        old.tap.interrupt(Some("/send/m.room.encrypted/"));
        let queued = Envelope::request(request_with_id("queued"));
        assert!(old.agent.send_unguarded(&pairing, &queued).await.is_err());
        old.tap.interrupt(None);
    }
    let sent = send_requests(&mut alice, &pa, "old", 0).await;
    assert!(sent.is_empty());
    let mut bob = from_before(bob, &pb).await;
    let mut alice = from_before(alice, &pa).await;
    for (party, pairing) in [(&mut bob, &pb), (&mut alice, &pa)] {
        assert_eq!(party.agent.pending_outgoing(), 1);
        assert!(party.agent.flush_outgoing().await.is_err());
        let early = Envelope::request(request_with_id("early"));
        assert!(party.agent.send_unguarded(pairing, &early).await.is_err());
        assert_eq!(
            party.agent.pending_outgoing(),
            1,
            "nothing is even prepared"
        );
        common::look(party).await;
        assert_eq!(party.agent.pending_outgoing(), 0);
        let covered = &stored(party)["pairings"][pairing]["covered"];
        assert!(covered["boundary"].as_str().unwrap().starts_with('$'));
        let reads = reads_of_history(party);
        party.agent.sync_once(0).await.unwrap();
        assert_eq!(reads_of_history(party), reads, "read once");
    }
    // Each has the other's queued message; the older messages do not come again.
    assert!(bob.agent.sync_once(300).await.unwrap().len() <= 1);
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
}

/// An older version went past a third account and saved its position behind it: found at the
/// first start, before anything is sent. What it skipped does not come back.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_inbox_that_missed_a_third_member_is_suspended_and_sends_nothing() {
    let mut alice = party("missed", "alice").await;
    let mut bob = party("missed", "bob").await;
    let carol = party("missed", "carol").await;
    let dave = party("missed", "dave").await;
    let mut dave = dave;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let (pd, pb_dave) = pair(&mut dave, &mut bob).await;
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    passes_through(&alice, &carol, &room).await;
    send_requests(&mut alice, &pa, "skipped", 14).await;
    // The position the older version would have saved: after all of it.
    let news = bob
        .tap
        .raw(Method::Get, "/_matrix/client/v3/sync?timeout=0", None);
    let position = news.await.unwrap()["next_batch"].clone();
    for pairing in [&pb, &pb_dave] {
        bob.tap.interrupt(Some("/send/m.room.encrypted/"));
        let queued = Envelope::request(request_with_id("queued"));
        assert!(bob.agent.send_unguarded(pairing, &queued).await.is_err());
        bob.tap.interrupt(None);
    }
    let mut bob = with_state(from_before(bob, &pb).await, move |state| {
        state["since"] = position;
    })
    .await;
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
    assert_eq!(bob.agent.pending_outgoing(), 2);

    // The relay can't be reached at first: nothing is decided, and nobody is suspended.
    bob.tap.interrupt(Some("/messages?"));
    assert!(bob.agent.sync_once(0).await.is_err());
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));
    assert_eq!(bob.agent.pending_outgoing(), 2);
    bob.tap.interrupt(None);
    let mut bob = with_state(bob, |_| {}).await;

    assert!(bob.agent.sync_once(0).await.unwrap().is_empty());
    let Some(PairingState::Suspended(why)) = bob.agent.pairing_state(&pb) else {
        panic!("not suspended")
    };
    assert_eq!(why, "a third member appeared in the pairing room");
    // The other contact goes on: only its message has left.
    assert_eq!(
        bob.agent.pairing_state(&pb_dave),
        Some(&PairingState::Active)
    );
    assert_eq!(bob.agent.pending_outgoing(), 0);
    assert_eq!(dave.agent.sync_once(300).await.unwrap().len(), 1);
    let sends = bob.tap.calls();
    let to_alice = |c: &&common::Call| {
        c.path.contains("/send/m.room.encrypted/") && c.path.contains(&room[1..])
    };
    assert_eq!(sends.iter().filter(to_alice).count(), 0);
    let _ = pd;
}

/// The history of a contact's room can't be had: that contact is suspended with that reason,
/// and the others go on. A pairing that was revoked or suspended before is not read.
#[tokio::test(flavor = "multi_thread")]
async fn a_history_that_cannot_be_had_suspends_that_contact_alone() {
    let mut alice = party("unread", "alice").await;
    let mut bob = party("unread", "bob").await;
    let mut dave = party("unread", "dave").await;
    let mut erin = party("unread", "erin").await;
    let (_, pb) = pair(&mut alice, &mut bob).await;
    let (pd, pb_dave) = pair(&mut dave, &mut bob).await;
    let (_, pb_erin) = pair(&mut erin, &mut bob).await;
    bob.agent.revoke(&pb_erin).await.unwrap();
    let revoked_at = bob.tap.calls().len();
    let mut old = from_before(bob, &pb).await;
    for pairing in [&pb_dave, &pb_erin] {
        old = from_before(old, pairing).await;
    }
    let mut bob = old;
    let room = bob.agent.pairing_room(&pb).unwrap()[1..].to_owned();
    bob.tap.rewrite(move |path, answer| {
        if path.contains("/messages?dir=f") && path.contains(&room) {
            answer["chunk"].as_array_mut().unwrap().remove(0);
        }
    });
    let sent = send_requests(&mut dave, &pd, "after", 3).await;
    assert_eq!(request_ids(&bob.agent.sync_once(0).await.unwrap()), sent);
    let Some(PairingState::Suspended(why)) = bob.agent.pairing_state(&pb) else {
        panic!("not suspended")
    };
    assert!(
        why.starts_with("earlier events in the pairing room can't be read"),
        "{why}"
    );
    assert_eq!(
        bob.agent.pairing_state(&pb_dave),
        Some(&PairingState::Active)
    );
    assert_eq!(
        bob.agent.pairing_state(&pb_erin),
        Some(&PairingState::Revoked)
    );
    let calls = bob.tap.calls().split_off(revoked_at);
    let room = bob.agent.pairing_room(&pb_erin).unwrap()[1..].to_owned();
    assert!(!calls
        .iter()
        .any(|c| c.path.contains("/messages?") && c.path.contains(&room)));
}

/// The side that joins reads who was in the room before it: a third account there keeps the
/// pairing from ever becoming active.
#[tokio::test(flavor = "multi_thread")]
async fn a_third_member_before_the_join_keeps_the_pairing_from_starting() {
    let mut alice = party("before", "alice").await;
    let mut bob = party("before", "bob").await;
    let carol = party("before", "carol").await;
    let invite = alice
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (pb, acceptance) = bob.agent.accept_invite(&invite).await.unwrap();
    let room = bob.agent.pairing_room(&pb).unwrap().to_owned();
    passes_through(&bob, &carol, &room).await;
    let pa = alice.agent.confirm(&acceptance).await.unwrap();
    for _ in 0..5 {
        alice.agent.sync_once(200).await.unwrap();
        assert_ne!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    }
    assert!(is_suspended(alice.agent.pairing_state(&pa)));
}

/// Stops the loop when told to, and keeps what it was told.
#[derive(Default)]
struct Waiting {
    told: Vec<String>,
    stop: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl agent_inbox::owner::Console for Waiting {
    async fn next(&mut self) -> Option<agent_inbox::owner::Command> {
        match self.stop.as_mut() {
            Some(stop) => {
                let _ = stop.await;
                Some(agent_inbox::owner::Command::Stop)
            }
            None => std::future::pending().await,
        }
    }
    fn answer(&mut self, _: agent_inbox::owner::Outcome) {}
    fn suspended(&mut self, pairing_id: &str, _: &str) {
        self.told.push(format!("suspended {pairing_id}"));
    }
    fn waits_for(&mut self, pairing_id: &str) {
        self.told.push(format!("waits for {pairing_id}"));
    }
    fn waits_no_more(&mut self) {
        self.told.push("goes on".into());
    }
}

/// While the history can't be read, the running inbox says once for whom everything waits,
/// still destroys what is due, and still stops at once. When the relay gives it again, what
/// was sent meanwhile is received, without a new start.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_inbox_says_what_it_waits_for_and_still_expires_and_stops() {
    use agent_inbox::{owner::Answer, release::Released};
    let mut alice = party("waits", "alice").await;
    let mut bob = party("waits", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
    let mut billing = request_now("req-due", "billing.question", time::Duration::seconds(8));
    billing["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    assert_eq!(
        ask(&mut alice, &pa, &mut owner, billing).await,
        Answer::Composed(Released::Held)
    );
    for i in 0..14 {
        let more = request_now(
            &format!("req-m{i}"),
            "activity.query",
            time::Duration::hours(1),
        );
        alice
            .agent
            .send_unguarded(&pa, &Envelope::request(more))
            .await
            .unwrap();
    }
    // The reading never gets an answer: what is due is destroyed, and the inbox stops.
    tap.hang(Some("/messages?"));
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let mut console = Waiting {
        stop: Some(stopped),
        ..Default::default()
    };
    let stopping = async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        stop.send(()).unwrap();
        std::time::Instant::now()
    };
    let (_, asked) = tokio::join!(owner.run(&mut console, real_sleep), stopping);
    assert!(
        asked.elapsed() < Duration::from_secs(1),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(
        owner.held().count(),
        0,
        "the reply was kept past its deadline"
    );
    assert!(!tap.hung.lock().unwrap().is_empty(), "positive control");

    // It fails instead: told once, though it is tried several times; then it goes on.
    tap.hang(None);
    tap.interrupt(Some("/messages?"));
    let tries = tap.cut_off.lock().unwrap().len();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let mut console = Waiting {
        stop: Some(stopped),
        ..Default::default()
    };
    // Each of the fourteen gets an event back. How long that takes depends on the computer, so
    // the inbox runs until the fourteenth is here.
    let over = std::sync::atomic::AtomicBool::new(false);
    let back = async {
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(tap.cut_off.lock().unwrap().len() >= tries + 2);
        tap.interrupt(None);
        let mut answers = 0;
        let all = async {
            while answers < 14 {
                answers += alice.agent.sync_once(300).await.unwrap().len();
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(90), all).await;
        let over = over.load(std::sync::atomic::Ordering::SeqCst);
        assert!(!over, "the loop ended by itself");
        stop.send(()).unwrap();
        in_time.is_ok().then_some(answers)
    };
    let running = async {
        let ended = owner.run(&mut console, real_sleep).await;
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        ended
    };
    // 8 seconds, at most 90 for the events, and time to stop in.
    let both = async { tokio::join!(running, back) };
    let (_, answers) = tokio::time::timeout(Duration::from_secs(120), both)
        .await
        .expect("the loop did not stop when told to");
    assert_eq!(answers, Some(14), "events that came back within 90 seconds");
    assert_eq!(console.told, [format!("waits for {pb}"), "goes on".into()]);
    assert_eq!(alice.agent.sync_once(300).await.unwrap().len(), 0);
}

/// An owner that types commands, each so long after the loop began, and notes what is told.
struct Typing {
    began: std::time::Instant,
    todo: std::collections::VecDeque<(Duration, agent_inbox::owner::Command)>,
    settled: Vec<(String, agent_inbox::release::Released)>,
    /// What was told of replies that were stored and not confirmed by the relay.
    saved: Vec<String>,
    /// Whether what it writes reaches the owner's own terminal.
    at_terminal: bool,
}

impl Typing {
    fn new(todo: Vec<(u64, agent_inbox::owner::Command)>) -> Self {
        let todo = todo.into_iter().map(|(s, c)| (Duration::from_secs(s), c));
        Self {
            began: std::time::Instant::now(),
            todo: todo.collect(),
            settled: Vec::new(),
            saved: Vec::new(),
            at_terminal: false,
        }
    }
    fn at_a_terminal(mut self) -> Self {
        self.at_terminal = true;
        self
    }
}

/// When the owner of these tests says yes, as its console names it.
fn synthetic_yes() -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000)
}

impl agent_inbox::owner::Console for Typing {
    fn on_its_way(&mut self, key: &agent_inbox::release::ItemKey, _: time::OffsetDateTime) {
        self.saved.push(format!("{} waits", key.request_id));
    }
    fn may_not_be_sent(
        &mut self,
        key: &agent_inbox::release::ItemKey,
        why: agent_inbox::owner::ReplyEnd,
        _: bool,
    ) {
        self.saved.push(format!("{} {why:?}", key.request_id));
    }
    fn shows_earlier(&self) -> bool {
        self.at_terminal
    }
    fn all_written(&mut self) -> bool {
        self.at_terminal
    }
    fn yes_to(&self, _: &agent_inbox::release::ItemKey) -> Option<(time::OffsetDateTime, u32)> {
        Some((synthetic_yes(), 2))
    }
    fn earlier_waits(&mut self, earlier: &agent_inbox::owner::Earlier, _: time::OffsetDateTime) {
        assert_eq!((earlier.note.at, earlier.note.nth), (synthetic_yes(), 2));
        assert_ne!(earlier.key.request_id, "req-b1");
        self.saved.push("earlier waits".into());
    }
    fn earlier_ended(
        &mut self,
        earlier: &agent_inbox::owner::Earlier,
        why: agent_inbox::owner::ReplyEnd,
    ) {
        assert_eq!((earlier.note.at, earlier.note.nth), (synthetic_yes(), 2));
        self.saved.push(format!("earlier {why:?}"));
    }
    async fn next(&mut self) -> Option<agent_inbox::owner::Command> {
        let Some((after, _)) = self.todo.front() else {
            return std::future::pending().await;
        };
        tokio::time::sleep(after.saturating_sub(self.began.elapsed())).await;
        self.todo.pop_front().map(|(_, command)| command)
    }
    fn answer(&mut self, _: agent_inbox::owner::Outcome) {}
    fn settled(
        &mut self,
        key: &agent_inbox::release::ItemKey,
        released: agent_inbox::release::Released,
    ) {
        self.settled.push((key.request_id.clone(), released));
    }
}

/// Alice asks what waits for Bob's yes, valid for so long, and Bob's inbox holds the answer.
/// Returns the command that approves it.
async fn held_for_a_yes(
    alice: &mut Party,
    pa: &str,
    pb: &str,
    owner: &mut RelayOwner,
    seconds: i64,
) -> agent_inbox::owner::Command {
    use agent_inbox::{owner::Answer, release::Released};
    let mut billing = request_now(
        "req-b1",
        "billing.question",
        time::Duration::seconds(seconds),
    );
    billing["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    let held = ask(alice, pa, owner, billing).await;
    assert_eq!(held, Answer::Composed(Released::Held));
    let key = agent_inbox::release::ItemKey {
        pairing_id: pb.into(),
        request_id: "req-b1".into(),
    };
    let revision = owner.review(&key).unwrap().revision;
    agent_inbox::owner::Command::Approve { key, revision }
}

/// The disk under the queue stops answering (or then fails). One entry of the queue falls due,
/// and an approved reply is taken. Both writes wait behind the same task. The reply is given up
/// ten seconds after the entry's deadline, the owner is told, and the `quit` typed meanwhile is
/// served, although neither write is confirmed. The queue forgets nothing that the disk still
/// has. A program that starts from that disk deletes what is due before it asks the relay. And
/// when the disk answers again, what was due is not delivered; the reply's stored copy is.
///
/// The two are tests of their own, not two futures of one: what one of them does after its
/// measurement (it copies the disk and opens the store) must not hold up the other's owner.
async fn quit_while_the_disk_does_not_answer(fails: bool) {
    use agent_inbox::{owner::Command, release::Released};
    let name = format!("disk-{fails}");
    let mut alice = party(&name, "alice").await;
    let mut bob = party(&name, "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked {
        mut owner,
        tap,
        account,
        dir,
    } = desked_live(bob, &pb);
    let approve = held_for_a_yes(&mut alice, &pa, &pb, &mut owner, 3600).await;
    // A refusal that the relay does not take: in the store, due in a few seconds.
    tap.interrupt(Some("/send/m.room.encrypted/"));
    let refused = request_now("req-r1", "activity.query", time::Duration::seconds(6));
    let due = agent_inbox::inbox::expiry_of(&refused).unwrap();
    ask(&mut alice, &pa, &mut owner, refused).await;
    assert_eq!(owner.channel().pending_outgoing(), 1);

    let gate = owner.channel().store_gate();
    gate.hold(true);
    let mut typing = Typing::new(vec![(0, approve), (1, Command::Stop)]);
    let running = owner.run(&mut typing, real_sleep);
    let limit = due + time::Duration::seconds(10);
    let ended = tokio::time::timeout(Duration::from_secs(25), running).await;
    assert!(ended.is_ok(), "{name}: quit waited for the disk");
    let late = time::OffsetDateTime::now_utc() - limit;
    assert!(late >= time::Duration::ZERO, "{name}: {late}");
    assert!(late < time::Duration::seconds(3), "{name}: {late}");
    let uncertain = ("req-b1".to_owned(), Released::Uncertain);
    assert_eq!(typing.settled, [uncertain], "{name}: told before the end");
    assert_eq!(owner.held().count(), 0);
    assert_eq!(
        owner.channel().pending_outgoing(),
        2,
        "{name}: forgotten before the disk confirmed it"
    );

    // A program that starts from the disk as it is now.
    let copy = dir.with_extension("copy");
    std::fs::create_dir(&copy).unwrap();
    let copied = spawn_guard::status(
        std::process::Command::new("cp")
            .arg("-a")
            .arg(dir.join("."))
            .arg(&copy),
    );
    assert!(copied.unwrap().success());
    assert_eq!(in_store(&copy).await, 1, "positive control: still there");
    tap.interrupt(None);
    let mut again = open(&account, &tap, &copy).await;
    assert_eq!(
        again.pending_outgoing(),
        0,
        "{name}: due, kept at the start"
    );
    again.flush_outgoing().await.unwrap();
    drop(again);
    assert_eq!(in_store(&copy).await, 0);

    // The disk answers, or fails.
    if fails {
        gate.fail();
    }
    gate.hold(false);
    let left = usize::from(!fails) + 2 * usize::from(fails);
    for _ in 0..100 {
        if owner.channel().pending_outgoing() == left {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(owner.channel().pending_outgoing(), left, "{name}");
    let delivered = owner.deliver().await;
    assert_eq!(delivered.is_err(), fails, "{name}");
    drop(owner);
    let got = alice.agent.sync_once(500).await.unwrap();
    let got: Vec<_> = got.iter().map(|m| format!("{:?}", m.parsed)).collect();
    assert_eq!(got.len(), usize::from(!fails), "{name}: {got:?}");
    assert!(got.iter().all(|m| m.contains("req-b1")), "{name}: {got:?}");
    if fails {
        // The failed queue is still on the disk; the next start deletes what is due.
        assert_eq!(in_store(&dir).await, 1);
        let agent = open(&account, &tap, &dir).await;
        assert_eq!(agent.pending_outgoing(), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_does_not_answer_holds_up_neither_the_owner_nor_quit() {
    quit_while_the_disk_does_not_answer(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_does_not_answer_and_then_fails_holds_up_neither_the_owner_nor_quit() {
    quit_while_the_disk_does_not_answer(true).await;
}

/// The disk is slow, and the reply's own deadline passes while its ciphertext is written. It is
/// deleted, not delivered, and the owner is not told that it was sent. In time it is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_stored_after_its_own_deadline_is_not_called_sent() {
    use agent_inbox::{owner::Command, release::Released};
    let one = |in_time: bool| async move {
        let name = format!("late-store-{in_time}");
        let mut alice = party(&name, "alice").await;
        let mut bob = party(&name, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let Desked { mut owner, .. } = desked_live(bob, &pb);
        let valid_for = if in_time { 3600 } else { 12 };
        let asked = time::OffsetDateTime::now_utc();
        let approve = held_for_a_yes(&mut alice, &pa, &pb, &mut owner, valid_for).await;
        let gate = owner.channel().store_gate();
        gate.hold(true);
        let mut typing = Typing::new(vec![(0, approve), (20, Command::Stop)]);
        let answers = async {
            real_sleep(asked + time::Duration::seconds(15)).await;
            gate.hold(false);
        };
        tokio::join!(owner.run(&mut typing, real_sleep), answers);
        let outcome = match in_time {
            true => Released::Sent,
            false => Released::Uncertain,
        };
        assert_eq!(typing.settled, [("req-b1".to_owned(), outcome)], "{name}");
        assert_eq!(owner.channel().pending_outgoing(), 0, "{name}");
        let got = alice.agent.sync_once(500).await.unwrap();
        assert_eq!(got.len(), usize::from(in_time), "{name}");
    };
    tokio::join!(one(true), one(false));
}

/// "Sent" is told only when the relay confirmed the reply. The relay takes no message (503)
/// while everything else works: the owner is told once that it is on its way, and then its one
/// end: its time ran out, and Alice has nothing; the contact was revoked first, and nothing of
/// that reply reaches the relay any more, as the tap in front of it sees; or the relay takes it
/// after all, and she has it once. The four run beside each other.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_is_told_as_sent_only_when_the_relay_has_it() {
    use agent_inbox::{owner::Command, release::Released};
    let one = |name: &'static str, valid: i64, refuses: bool, recovers: bool, revoke: bool| async move {
        let mut alice = party(name, "alice").await;
        let mut bob = party(name, "bob").await;
        let (pa, pb) = pair(&mut alice, &mut bob).await;
        let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
        let approve = held_for_a_yes(&mut alice, &pa, &pb, &mut owner, valid).await;
        if refuses {
            tap.refuse(Some(("/send/m.room.encrypted/", 503, "M_UNKNOWN")));
        }
        let mut todo = vec![(0, approve)];
        if revoke {
            todo.push((6, Command::Revoke(pb.clone())));
        }
        let mut typing = Typing::new(todo);
        let later = async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            if recovers {
                tap.refuse(None);
            }
            // After the revocation the relay would take it: nothing may be offered to it.
            if revoke {
                tokio::time::sleep(Duration::from_secs(2)).await;
                tap.refuse(None);
            }
        };
        let running =
            tokio::time::timeout(Duration::from_secs(24), owner.run(&mut typing, real_sleep));
        let (ended, ()) = tokio::join!(running, later);
        assert!(ended.is_err(), "{name}: the loop ended");
        let refused = tap.cut_off.lock().unwrap().len();
        assert_eq!(refused > 0, refuses, "{name}: {refused} tries refused");
        assert_eq!(owner.channel().pending_outgoing(), 0, "{name}");
        tap.refuse(None);
        let _ = owner.sync().await;
        // Which of the tries reached the relay, by the reply's own path at the relay.
        let tried = tap.cut_off.lock().unwrap().first().cloned();
        let taken = |path: &String| tap.calls().iter().filter(|c| c.path == *path).count();
        if let Some(path) = &tried {
            assert_eq!(taken(path), usize::from(recovers), "{name}: {path}");
        }
        let got = match revoke {
            true => None, // she is not asked: nothing was offered after it, as just seen
            false => Some(alice.agent.sync_once(300).await.unwrap().len()),
        };
        (typing.settled, typing.saved, got)
    };
    let (over, back, stopped, calm) = tokio::join!(
        one("told-over", 18, true, false, false),
        one("told-back", 3600, true, true, false),
        one("told-stopped", 3600, true, false, true),
        one("told-calm", 3600, false, false, false),
    );
    let sent = || vec![("req-b1".to_owned(), Released::Sent)];
    let waits = "req-b1 waits".to_owned();
    assert_eq!(
        over,
        (
            vec![],
            vec![waits.clone(), "req-b1 TimeOver".into()],
            Some(0)
        )
    );
    assert_eq!(back, (sent(), vec![waits.clone()], Some(1)));
    assert_eq!(
        stopped,
        (vec![], vec![waits.clone(), "req-b1 Stopped".into()], None)
    );
    // The relay may be so quick that nothing is on its way when the owner is told.
    assert_eq!((calm.0, calm.2), (sent(), Some(1)));
    assert!(calm.1.iter().all(|said| *said == waits), "{:?}", calm.1);
}

/// What became of an approved reply is told once, also if the inbox was closed meanwhile (#363):
/// Bob says yes, closes the inbox, and opens it again, three times. `refuses`: the relay takes no
/// message while the first is open. `away`: the next start is a caller's own, see
/// [`at_a_callers_writer`]. Returns what each start told, and how many Alice got.
async fn told_after_reopening(
    name: &str,
    valid: i64,
    refuses: bool,
    between: impl AsyncFnOnce(&Tap),
    away: bool,
    revokes: bool,
) -> (Vec<Vec<String>>, usize) {
    use agent_inbox::owner::Command;
    let mut alice = party(name, "alice").await;
    let mut bob = party(name, "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked {
        mut owner,
        tap,
        account,
        dir,
    } = desked_live(bob, &pb);
    let approve = held_for_a_yes(&mut alice, &pa, &pb, &mut owner, valid).await;
    if refuses {
        tap.refuse(Some(("/send/m.room.encrypted/", 503, "M_UNKNOWN")));
    }
    // What this one is told does not reach a terminal: it counts as not told.
    let mut todo = vec![(0, approve), (4, Command::Stop)];
    if revokes {
        todo.insert(1, (3, Command::Revoke(pb.clone())));
    }
    let mut typing = Typing::new(todo);
    owner.run(&mut typing, real_sleep).await;
    drop(owner);
    between(&tap).await;
    let mut starts = Vec::new();
    for start in 0..3 {
        let agent = open(&account, &tap, &dir).await;
        let mut owner = owner_for(
            &pb,
            &dir,
            Default::default(),
            agent,
            time::OffsetDateTime::now_utc,
        );
        if away && start == 0 {
            starts.push(at_a_callers_writer(&mut owner).await);
            continue;
        }
        // The relay may take 5 seconds for its first answer; nothing leaves before.
        let mut typing = Typing::new(vec![(9, Command::Stop)]).at_a_terminal();
        owner.run(&mut typing, real_sleep).await;
        let mut told = typing.saved;
        told.extend(typing.settled.iter().map(|(_, end)| format!("{end:?}")));
        starts.push(told);
    }
    assert_eq!(in_store(&dir).await, 0, "{name}: {starts:?}");
    tap.refuse(None);
    let got = alice.agent.sync_once(500).await.unwrap().len();
    (starts, got)
}

/// Runs the owner for 9 seconds with the library's own terminal as any caller can make it: blocks
/// can be pasted, and what is said goes to a writer of the caller's. Returns the lines it said
/// after the ones about the contacts, which show that the writer is used.
async fn at_a_callers_writer(owner: &mut RelayOwner) -> Vec<String> {
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let (_typed, input) = tokio::io::duplex(64);
    let said = Said::default();
    let mut terminal =
        agent_inbox::cli::Terminal::new(tokio::io::BufReader::new(input), said.clone())
            .with_paste_terminal(-1)
            .with_stop(stopped);
    let stopping = async {
        tokio::time::sleep(Duration::from_secs(9)).await;
        stop.send(()).unwrap();
    };
    tokio::join!(owner.run(&mut terminal, real_sleep), stopping);
    let said = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
    let lines = said.lines().map(|l| l.replace("inbox> ", ""));
    let mut lines: Vec<String> = lines.filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 2, "{lines:?}");
    let contacts: String = lines.drain(..2).collect();
    assert!(contacts.starts_with("Your contacts: 1 "), "{contacts}");
    lines
}

/// A caller's own writer.
#[derive(Clone, Default)]
struct Said(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Said {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The relay had confirmed it, and the line never reached the owner. A start that writes
/// elsewhere than to the owner's own terminal says nothing of it and leaves it for the next.
#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_reply_nobody_was_told_of_is_told_at_the_next_start() {
    let calm = async |_: &Tap| {};
    let (starts, got) = told_after_reopening("again-sent", 3600, false, calm, true, false).await;
    let told = vec!["earlier Relayed".to_owned()];
    assert_eq!((starts, got), (vec![vec![], told, vec![]], 1));
}

/// Asks one question, notes what is told of its way, and stops half a second after the relay has it.
struct Asking {
    ask: Option<(Duration, agent_inbox::owner::Command)>,
    told: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

const HALF_A_SECOND: Duration = Duration::from_millis(500);

impl agent_inbox::owner::Console for Asking {
    fn question_on_its_way(&mut self, _: &str, id: &str, _: time::OffsetDateTime) {
        self.told.lock().unwrap().push(format!("{id} waits"));
    }
    fn question_relayed(&mut self, _: &str, id: &str) {
        self.told.lock().unwrap().push(format!("{id} relayed"));
        self.ask = Some((HALF_A_SECOND, agent_inbox::owner::Command::Stop));
    }
    async fn next(&mut self) -> Option<agent_inbox::owner::Command> {
        let Some((after, _)) = self.ask else {
            return std::future::pending().await;
        };
        tokio::time::sleep(after).await;
        self.ask.take().map(|(_, command)| command)
    }
    fn answer(&mut self, _: agent_inbox::owner::Outcome) {}
}

/// A question of the owner's own that the relay refuses at first is told as waiting, and as
/// relayed once the relay took it. The relay takes it only after it was seen to refuse it, and
/// after that was told. What she decrypts is this question, and her inbox takes it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_the_relay_refuses_at_first_is_told_when_the_relay_has_it() {
    use agent_inbox::owner::{Admitted, Command};
    let mut alice = party("question-way", "alice").await;
    let mut bob = party("question-way", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    let Desked { mut owner, tap, .. } = desked_live(bob, &pb);
    tap.refuse(Some(("/send/m.room.encrypted/", 503, "M_UNKNOWN")));
    let mut message = request_now("req-w1", "billing.question", time::Duration::hours(1));
    message["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    let ask = Command::Ask {
        pairing_id: pb.clone(),
        message,
    };
    let told = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
    let mut asking = Asking {
        ask: Some((Duration::ZERO, ask)),
        told: told.clone(),
    };
    // The sends of an encrypted message: nothing but this question is sent in this room now.
    let sends = |paths: Vec<String>| -> Vec<String> {
        let sent = |path: &String| path.contains("/send/m.room.encrypted/");
        paths.into_iter().filter(sent).collect()
    };
    let refused = || sends(tap.cut_off.lock().unwrap().clone());
    let before = tap.calls().len();
    let taken = || {
        sends(
            tap.calls()[before..]
                .iter()
                .map(|c| c.path.clone())
                .collect(),
        )
    };
    let recovers = async {
        common::until("a refused send, and the word of it", || {
            !refused().is_empty() && !told.lock().unwrap().is_empty()
        })
        .await;
        assert_eq!(*told.lock().unwrap(), ["req-w1 waits"]);
        assert_eq!(taken(), [""; 0]);
        tap.refuse(None);
    };
    let both = async { tokio::join!(owner.run(&mut asking, real_sleep), recovers) };
    let ended = tokio::time::timeout(Duration::from_secs(120), both).await;
    assert!(ended.is_ok(), "told so far: {:?}", told.lock().unwrap());
    // What was stored of it goes while the inbox runs on, and nothing more is told.
    for _ in 0..60 {
        if owner.channel().pending_outgoing() == 0 {
            break;
        }
        asking.ask = Some((HALF_A_SECOND, Command::Stop));
        owner.run(&mut asking, real_sleep).await;
    }
    assert_eq!(owner.channel().pending_outgoing(), 0);
    assert_eq!(*told.lock().unwrap(), ["req-w1 waits", "req-w1 relayed"]);
    // What the relay had refused, it took under the same path.
    let (refused, taken) = (refused(), taken());
    let recovered = taken.iter().any(|path| refused.contains(path));
    assert!(recovered, "{refused:?} {taken:?}");
    // What she decrypts is the question, by its ID.
    let mut decrypted = Vec::new();
    for _ in 0..3 {
        for item in alice.agent.sync_once(1000).await.unwrap() {
            assert_eq!(item.pairing_id, pa);
            match item.parsed {
                Parsed::Request {
                    request_id,
                    message,
                } if request_id == "req-w1" => decrypted.push(message),
                other => panic!("{other:?}"),
            }
        }
    }
    // Her inbox takes it once, and one reply waits for her yes.
    let mut hers = desked_live(alice, &pa).owner;
    let mut admitted = 0;
    for message in &decrypted {
        match hers.admit(&pa, message).unwrap() {
            Admitted::Composed(_) => admitted += 1,
            Admitted::NoResponse => {}
            Admitted::Refused => panic!("refused"),
        }
    }
    assert_eq!((admitted, hers.held().count()), (1, 1));
}

/// It still waited, and went out while a caller's own writer was all there was: nothing is said
/// there, and the next start at the owner's own terminal tells it.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_that_ends_at_a_callers_writer_is_told_at_the_owners_terminal() {
    let recovers = async |tap: &Tap| tap.refuse(None);
    let (starts, got) =
        told_after_reopening("again-caller", 3600, true, recovers, true, false).await;
    let told = vec!["earlier Relayed".to_owned()];
    assert_eq!((starts, got), (vec![vec![], told, vec![]], 1));
}

/// It still waited: its end is told in the session in which it comes, and she has it once.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_that_still_waits_is_told_at_the_next_start_and_so_is_its_end() {
    let recovers = async |tap: &Tap| tap.refuse(None);
    let (starts, got) =
        told_after_reopening("again-waits", 3600, true, recovers, false, false).await;
    let told = vec!["earlier waits".to_owned(), "Sent".to_owned()];
    assert_eq!((starts, got), (vec![told, vec![], vec![]], 1));
}

/// Its time ran out while the inbox was closed: she has nothing, and the owner knows why.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_that_ran_out_while_closed_is_told_at_the_next_start() {
    let later = async |tap: &Tap| {
        tokio::time::sleep(Duration::from_secs(12)).await;
        tap.refuse(None);
    };
    let (starts, got) = told_after_reopening("again-over", 14, true, later, false, false).await;
    let told = vec!["earlier TimeOver".to_owned()];
    assert_eq!((starts, got), (vec![told, vec![], vec![]], 0));
}

/// The contact was revoked, and the line about it never reached the owner. Nothing of that reply
/// goes out later, although the relay would take it.
#[tokio::test(flavor = "multi_thread")]
async fn a_reply_stopped_by_a_revocation_is_told_at_the_next_start() {
    let recovers = async |tap: &Tap| tap.refuse(None);
    let (starts, _) =
        told_after_reopening("again-stopped", 3600, true, recovers, false, true).await;
    let told = vec!["earlier Stopped".to_owned()];
    assert_eq!(starts, [told, vec![], vec![]]);
}
