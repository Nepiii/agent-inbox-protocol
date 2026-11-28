//! Pairing and encrypted exchange against a local relay (issue #4, spec sections 3 to 5).
//! Synthetic accounts and content only.

mod common;

use agent_inbox::{envelope::Envelope, AgentError, DropReason, PairingState, Parsed};
use common::*;
use serde_json::json;

fn request() -> serde_json::Value {
    example("request")["content"]["body"]["message"].clone()
}

fn reply() -> serde_json::Value {
    example("reply")["content"]["body"]["task"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_agents_exchange_request_and_reply() {
    let mut alice = party("exchange", "alice").await;
    let mut bob = party("exchange", "bob").await;
    let (pa, pb) = pair(&mut alice, &mut bob).await;
    assert_eq!(alice.agent.pairing_state(&pa), Some(&PairingState::Active));
    assert_eq!(bob.agent.pairing_state(&pb), Some(&PairingState::Active));

    alice.agent.send(&pa, &Envelope::request(request())).await.unwrap();
    let got = bob.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", bob.agent.dropped());
    assert_eq!(got[0].pairing_id, pb);
    assert_eq!(got[0].parsed, Parsed::Request { request_id: "req-0001".into(), message: request() });

    bob.agent.send(&pb, &Envelope::reply(reply())).await.unwrap();
    let got = alice.agent.sync_once(500).await.unwrap();
    assert_eq!(got.len(), 1, "dropped: {:?}", alice.agent.dropped());
    assert_eq!(got[0].parsed, Parsed::Reply { in_reply_to: "req-0001".into(), task: reply() });
    assert!(alice.agent.dropped().is_empty() && bob.agent.dropped().is_empty());
    let _ = (AgentError::PairingNotActive, DropReason::NotEncrypted, json!(null));
}
