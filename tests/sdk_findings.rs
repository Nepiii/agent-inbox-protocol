//! What the pinned encryption library itself does, on the points the design relies on
//! (decision 001, section 5). These tests observe the library, not the agent: each one
//! would fail if the library's behaviour changed, whether to looser or to stricter, so
//! a new pin is a new set of facts and not an assumption.
//!
//! Synthetic accounts on the local test relay; devices driven by hand with the library.
//!
//! - F1: the per-event verdict covers cross-signing only. A device that is only marked
//!   as verified locally gives `Unverified(UnsignedDevice)`.
//! - F2: the `CrossSigned` decryption requirement admits a device signed by an identity
//!   nobody verified; the verdict is then not `Verified`. Once the identity is
//!   verified, the same event gives `Verified` (positive control).
//! - F3: a replayed room event, unchanged or under a new event ID, decrypts again.
//! - F4: an update of a device's keys that fails its signature check is not taken: the
//!   library keeps its earlier copy.
//! - F5: `OnlyTrustedDevices` shares a room key with the owner-signed device of a
//!   verified user and not with an unsigned second device; `AllDevices` shares with both.
//! - F6: a direct message from an account whose keys were never asked for does not open;
//!   when they are asked for first, it does, larger than any link message, and names its
//!   account and device.

mod common;

use std::collections::BTreeSet;

use agent_inbox::transport::{Method, Transport, TransportError};
use common::*;
use matrix_sdk_common::deserialized_responses::{VerificationLevel, VerificationState};
use matrix_sdk_crypto::{
    types::events::room::encrypted::EncryptedEvent, CollectStrategy, DecryptionSettings,
    EncryptionSettings, EncryptionSyncChanges, LocalTrust, TrustRequirement,
};
use ruma::{
    api::client::sync::sync_events::DeviceLists, events::AnyToDeviceEvent, serde::Raw,
    OneTimeKeyAlgorithm, RoomId, TransactionId, UInt, UserId,
};
use serde_json::{json, Value};

const ROOM: &str = "!sdk-findings:relay.test";

fn settings(requirement: TrustRequirement) -> DecryptionSettings {
    DecryptionSettings {
        sender_device_trust_requirement: requirement,
    }
}

fn user(device: &RawDevice) -> ruma::OwnedUserId {
    UserId::parse(&device.account.user_id).unwrap()
}

/// One `/sync` for a hand-driven device: to-device messages and key changes go to the
/// library, then whatever the library wants to send is sent.
async fn sync(device: &RawDevice, since: &mut Option<String>) {
    let mut path = "/_matrix/client/v3/sync?timeout=0".to_owned();
    if let Some(since) = since.as_deref() {
        path.push_str(&format!("&since={since}"));
    }
    let v = device.tap.call(Method::Get, &path, None).await.unwrap();
    let to_device: Vec<Raw<AnyToDeviceEvent>> =
        serde_json::from_value(v["to_device"]["events"].clone()).unwrap_or_default();
    let lists: DeviceLists = serde_json::from_value(v["device_lists"].clone()).unwrap_or_default();
    let counts: std::collections::BTreeMap<OneTimeKeyAlgorithm, UInt> =
        serde_json::from_value(v["device_one_time_keys_count"].clone()).unwrap_or_default();
    let next = v["next_batch"].as_str().unwrap().to_owned();
    device
        .machine
        .receive_sync_changes(
            EncryptionSyncChanges {
                to_device_events: to_device,
                changed_devices: &lists,
                one_time_keys_counts: &counts,
                unused_fallback_keys: None,
                next_batch_token: Some(next.clone()),
            },
            &settings(TrustRequirement::Untrusted),
        )
        .await
        .unwrap();
    *since = Some(next);
    device.drive().await;
}

/// Creates and publishes a cross-signing identity on this device, with its signature
/// over this device.
async fn publish_identity(device: &RawDevice) {
    let b = device.machine.bootstrap_cross_signing(false).await.unwrap();
    let k = &b.upload_signing_keys_req;
    let mut body = json!({ "master_key": k.master_key, "self_signing_key": k.self_signing_key, "user_signing_key": k.user_signing_key });
    let path = "/_matrix/client/v3/keys/device_signing/upload";
    if let Err(TransportError::Status {
        status: 401,
        body: challenge,
    }) = device
        .tap
        .call(Method::Post, path, Some(body.clone()))
        .await
    {
        body["auth"] = json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": device.account.user_id },
            "password": device.account.password,
            "session": challenge["session"],
        });
        device
            .tap
            .call(Method::Post, path, Some(body))
            .await
            .unwrap();
    }
    let signatures = serde_json::to_value(&b.upload_signatures_req.signed_keys).unwrap();
    device
        .tap
        .call(
            Method::Post,
            "/_matrix/client/v3/keys/signatures/upload",
            Some(signatures),
        )
        .await
        .unwrap();
}

/// `observer` asks the relay for `of`'s keys now.
async fn refresh(observer: &RawDevice, of: &RawDevice) {
    let them = user(of);
    observer
        .machine
        .update_tracked_users([them.as_ref()])
        .await
        .unwrap();
    observer
        .machine
        .mark_all_tracked_users_as_dirty()
        .await
        .unwrap();
    observer.drive().await;
}

/// `verifier` verifies `of`'s identity with its own user-signing key and publishes it.
async fn verify_identity(verifier: &RawDevice, of: &RawDevice) {
    refresh(verifier, of).await;
    let identity = verifier
        .machine
        .get_identity(&user(of), None)
        .await
        .unwrap()
        .expect("no identity for the other user");
    let request = identity
        .other()
        .expect("the other user's identity is our own")
        .verify()
        .await
        .unwrap();
    let answer = verifier
        .tap
        .call(
            Method::Post,
            "/_matrix/client/v3/keys/signatures/upload",
            Some(serde_json::to_value(&request.signed_keys).unwrap()),
        )
        .await
        .unwrap();
    assert!(
        answer["failures"].as_object().is_none_or(|f| f.is_empty()),
        "the relay refused the signature: {answer}"
    );
    refresh(verifier, of).await;
    let theirs = verifier
        .machine
        .get_identity(&user(of), None)
        .await
        .unwrap()
        .unwrap();
    assert!(theirs.is_verified(), "the verification did not take");
}

/// `sender` shares a room key for `ROOM` with `to` under `strategy`, sends it, and
/// encrypts one event. Returns the event as the relay would deliver it, and the devices
/// the library chose to send the room key to.
async fn encrypt_for(
    sender: &RawDevice,
    to: &RawDevice,
    strategy: CollectStrategy,
) -> (Value, BTreeSet<String>) {
    use ruma::api::client::keys::claim_keys;
    let room = RoomId::parse(ROOM).unwrap();
    let them = user(to);
    refresh(sender, to).await;
    if let Some((txn, r)) = sender
        .machine
        .get_missing_sessions([them.as_ref()].into_iter())
        .await
        .unwrap()
    {
        let v = sender
            .tap
            .call(
                Method::Post,
                "/_matrix/client/v3/keys/claim",
                Some(json!({ "one_time_keys": r.one_time_keys })),
            )
            .await
            .unwrap();
        let bytes = serde_json::to_vec(&v).unwrap();
        let response = http::Response::builder()
            .status(200)
            .body(bytes.as_slice())
            .unwrap();
        use ruma::api::IncomingResponseExt;
        let resp = claim_keys::v3::Response::try_from_http_response(response).unwrap();
        sender
            .machine
            .mark_request_as_sent(&txn, &resp)
            .await
            .unwrap();
    }
    let requests = sender
        .machine
        .share_room_key(
            &room,
            [them.as_ref()].into_iter(),
            EncryptionSettings {
                sharing_strategy: strategy,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut chosen = BTreeSet::new();
    for request in &requests {
        // Room keys travel as Olm-encrypted to-device messages. A device that is left
        // out gets an `m.room_key.withheld` notice instead, which is not a key.
        if request.event_type.to_string() == "m.room.encrypted" {
            for (recipient, devices) in &request.messages {
                for device in devices.keys() {
                    chosen.insert(format!("{recipient}/{device}"));
                }
            }
        }
        let path = format!(
            "/_matrix/client/v3/sendToDevice/{}/{}",
            request.event_type, request.txn_id
        );
        sender
            .tap
            .call(
                Method::Put,
                &path,
                Some(json!({ "messages": request.messages })),
            )
            .await
            .unwrap();
    }
    let content = Raw::new(&json!({ "body": "synthetic" }))
        .unwrap()
        .cast_unchecked();
    let encrypted = sender
        .machine
        .encrypt_room_event_raw(&room, "io.github.nepiii.agent_inbox.v0.message", &content)
        .await
        .unwrap();
    let event = json!({
        "type": "m.room.encrypted",
        "content": encrypted.content.deserialize_as_unchecked::<Value>().unwrap(),
        "sender": sender.account.user_id,
        "event_id": format!("${}", TransactionId::new()),
        "origin_server_ts": 1_900_000_000_000u64,
        "room_id": ROOM,
    });
    (event, chosen)
}

async fn decrypt(
    receiver: &RawDevice,
    event: &Value,
    requirement: TrustRequirement,
) -> Result<VerificationState, String> {
    let raw: Raw<EncryptedEvent> = serde_json::from_value(event.clone()).unwrap();
    receiver
        .machine
        .decrypt_room_event(&raw, &RoomId::parse(ROOM).unwrap(), &settings(requirement))
        .await
        .map(|d| d.encryption_info.verification_state.clone())
        .map_err(|e| e.to_string())
}

async fn device(test: &str, name: &str) -> RawDevice {
    let id = format!("{}DEVICE", name.to_uppercase());
    RawDevice::new(register(relay(), &format!("{test}-{name}"), &id).await).await
}

/// F1, and F3.
#[tokio::test(flavor = "multi_thread")]
async fn f1_a_locally_verified_device_is_not_verified_by_the_event_verdict() {
    let alice = device("sdk-f1", "alice").await;
    let bob = device("sdk-f1", "bob").await;
    refresh(&bob, &alice).await;
    let alices = bob
        .machine
        .get_device(&user(&alice), alice.account.device_id.as_str().into(), None)
        .await
        .unwrap()
        .expect("Bob does not know Alice's device");
    alices.set_local_trust(LocalTrust::Verified).await.unwrap();

    let (event, _) = encrypt_for(&alice, &bob, CollectStrategy::AllDevices).await;
    sync(&bob, &mut None).await;
    let verdict = decrypt(&bob, &event, TrustRequirement::Untrusted).await;
    assert_eq!(
        verdict,
        Ok(VerificationState::Unverified(
            VerificationLevel::UnsignedDevice
        )),
        "F1 changed: the verdict for a locally verified, unsigned device"
    );
    // Positive control: the device is the one Bob marked.
    assert!(bob
        .machine
        .get_device(&user(&alice), alice.account.device_id.as_str().into(), None)
        .await
        .unwrap()
        .unwrap()
        .is_locally_trusted());

    // F3: the same event again, and under a new event ID: decrypted both times.
    let mut replayed = event.clone();
    replayed["event_id"] = json!("$replayed-by-the-relay");
    for again in [&event, &replayed] {
        assert!(
            decrypt(&bob, again, TrustRequirement::Untrusted)
                .await
                .is_ok(),
            "F3 changed: the library now rejects a replayed room event"
        );
    }
}

/// F2.
#[tokio::test(flavor = "multi_thread")]
async fn f2_the_cross_signed_requirement_admits_an_identity_nobody_verified() {
    let alice = device("sdk-f2", "alice").await;
    let bob = device("sdk-f2", "bob").await;
    publish_identity(&alice).await;
    publish_identity(&bob).await;

    let (event, _) = encrypt_for(&alice, &bob, CollectStrategy::AllDevices).await;
    sync(&bob, &mut None).await;
    refresh(&bob, &alice).await;
    assert_eq!(
        decrypt(&bob, &event, TrustRequirement::CrossSigned).await,
        Ok(VerificationState::Unverified(
            VerificationLevel::UnverifiedIdentity
        )),
        "F2 changed: CrossSigned and an identity nobody verified"
    );

    // Positive control, in the agent's order: Bob verifies Alice's identity first,
    // then Alice starts a new session. Its events are `Verified`.
    verify_identity(&bob, &alice).await;
    alice
        .machine
        .discard_room_key(&RoomId::parse(ROOM).unwrap())
        .await
        .unwrap();
    let (later, _) = encrypt_for(&alice, &bob, CollectStrategy::AllDevices).await;
    sync(&bob, &mut None).await;
    assert_eq!(
        decrypt(&bob, &later, TrustRequirement::CrossSigned).await,
        Ok(VerificationState::Verified)
    );
}

/// F4.
#[tokio::test(flavor = "multi_thread")]
async fn f4_a_device_update_that_fails_its_signature_is_not_taken() {
    let alice = device("sdk-f4", "alice").await;
    let mallory = device("sdk-f4", "mallory").await;
    let bob = device("sdk-f4", "bob").await;
    refresh(&bob, &alice).await;
    let (them, id) = (user(&alice), alice.account.device_id.clone());
    let key_of = |device: Option<matrix_sdk_crypto::Device>| {
        device
            .and_then(|d| d.curve25519_key())
            .map(|k| k.to_base64())
    };
    let before = key_of(
        bob.machine
            .get_device(&them, id.as_str().into(), None)
            .await
            .unwrap(),
    )
    .expect("Bob does not know Alice's device");

    // The relay answers with Alice's device and another device's key in it: Alice's
    // own signature over her device keys no longer holds.
    let published = mallory
        .tap
        .call(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { &mallory.account.user_id: [] } })),
        )
        .await
        .unwrap();
    let foreign = published["device_keys"][&mallory.account.user_id][&mallory.account.device_id]
        ["keys"][format!("curve25519:{}", mallory.account.device_id)]
    .clone();
    assert_ne!(foreign, json!(before), "positive control: the keys differ");
    let (a, d) = (alice.account.user_id.clone(), id.clone());
    bob.tap.rewrite(move |path, response| {
        if path.contains("/keys/query") && response["device_keys"].get(&a).is_some() {
            response["device_keys"][&a][&d]["keys"][format!("curve25519:{d}")] = foreign.clone();
        }
    });
    refresh(&bob, &alice).await;
    bob.tap.clear_rewrite();
    let after = key_of(
        bob.machine
            .get_device(&them, id.as_str().into(), None)
            .await
            .unwrap(),
    );
    assert_eq!(
        after.as_deref(),
        Some(before.as_str()),
        "F4 changed: the library took, or dropped, the device on a forged update"
    );
}

/// F5.
#[tokio::test(flavor = "multi_thread")]
async fn f5_only_trusted_devices_leaves_out_an_unsigned_second_device() {
    let alice = device("sdk-f5", "alice").await;
    let bob = device("sdk-f5", "bob").await;
    publish_identity(&alice).await;
    publish_identity(&bob).await;
    // A second device of Alice's account, never signed by her identity.
    let second = RawDevice::new(login_second_device(&alice.account, "SECONDDEVICE").await).await;
    verify_identity(&bob, &alice).await;

    let signed = format!("{}/{}", alice.account.user_id, alice.account.device_id);
    let unsigned = format!("{}/{}", alice.account.user_id, second.account.device_id);
    let (_, chosen) = encrypt_for(&bob, &alice, CollectStrategy::OnlyTrustedDevices).await;
    assert_eq!(
        chosen,
        BTreeSet::from([signed.clone()]),
        "F5 changed: recipients under OnlyTrustedDevices"
    );
    // Positive control: the unsigned device exists and gets the key without the rule.
    bob.machine
        .discard_room_key(&RoomId::parse(ROOM).unwrap())
        .await
        .unwrap();
    let (_, chosen) = encrypt_for(&bob, &alice, CollectStrategy::AllDevices).await;
    assert_eq!(chosen, BTreeSet::from([signed, unsigned]));
}

/// Encrypts one message to `to`'s device outside any room and sends it.
async fn send_direct(from: &RawDevice, to: &RawDevice, content: &Value) {
    use ruma::api::client::keys::claim_keys;
    refresh(from, to).await;
    let them = user(to);
    let missing = from
        .machine
        .get_missing_sessions([them.as_ref()].into_iter());
    if let Some((id, request)) = missing.await.unwrap() {
        let body = json!({ "one_time_keys": request.one_time_keys });
        let path = "/_matrix/client/v3/keys/claim";
        let v = from.tap.call(Method::Post, path, Some(body)).await.unwrap();
        let response: claim_keys::v3::Response = RawDevice::typed(&v).await;
        from.machine
            .mark_request_as_sent(&id, &response)
            .await
            .unwrap();
    }
    let device_id = to.account.device_id.as_str();
    let device = from.machine.get_device(&them, device_id.into(), None);
    let device = device.await.unwrap().unwrap();
    let sealed = device
        .encrypt_event_raw("aip1.synthetic", content, CollectStrategy::AllDevices)
        .await
        .unwrap();
    let path = format!(
        "/_matrix/client/v3/sendToDevice/m.room.encrypted/{}",
        TransactionId::new()
    );
    let body = json!({ "messages": { them.as_str(): { device_id: sealed } } });
    from.tap.call(Method::Put, &path, Some(body)).await.unwrap();
}

/// What the library makes of the direct messages waiting for `device`.
async fn direct_messages(
    device: &RawDevice,
    before: impl AsyncFnOnce(),
) -> Vec<matrix_sdk_common::deserialized_responses::ProcessedToDeviceEvent> {
    let v = device
        .tap
        .call(Method::Get, "/_matrix/client/v3/sync?timeout=0", None)
        .await
        .unwrap();
    before().await;
    let events = serde_json::from_value(v["to_device"]["events"].clone()).unwrap();
    let changes = EncryptionSyncChanges {
        to_device_events: events,
        changed_devices: &DeviceLists::default(),
        one_time_keys_counts: &Default::default(),
        unused_fallback_keys: None,
        next_batch_token: None,
    };
    let requirement = settings(TrustRequirement::CrossSigned);
    let taken = device.machine.receive_sync_changes(changes, &requirement);
    taken.await.unwrap().0
}

/// F6: with the agent's setting, a direct message from an account whose keys were never
/// asked for does not open; when they are asked for first, it does, at the largest size a
/// link's question can have, and it names the sender's account and device.
#[tokio::test]
async fn f6_a_stranger_s_direct_message_opens_only_after_their_keys_were_asked_for() {
    use matrix_sdk_common::deserialized_responses::ProcessedToDeviceEvent as Got;
    let content = json!({ "text": "s".repeat(12_000) });
    for asks in [false, true] {
        let test = format!("f6-{asks}");
        let (sam, ana) = (device(&test, "sam").await, device(&test, "ana").await);
        publish_identity(&sam).await;
        publish_identity(&ana).await;
        send_direct(&ana, &sam, &content).await;
        let got = direct_messages(&sam, async || {
            if asks {
                refresh(&sam, &ana).await;
            }
        });
        let got = got.await;
        assert_eq!(got.len(), 1);
        match &got[0] {
            Got::Decrypted {
                raw,
                encryption_info,
            } if asks => {
                let v: Value = serde_json::from_str(raw.json().get()).unwrap();
                assert_eq!(
                    (&v["type"], &v["content"]),
                    (&json!("aip1.synthetic"), &content)
                );
                assert_eq!(encryption_info.sender, user(&ana));
                let of = encryption_info.sender_device.as_ref().unwrap();
                assert_eq!(of.as_str(), ana.account.device_id);
            }
            Got::UnableToDecrypt { .. } if !asks => {}
            other => panic!("asks={asks}: {other:?}"),
        }
    }
}
