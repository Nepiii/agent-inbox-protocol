//! Pairing data (spec section 4). These values are public; none is a credential.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// What an owner receives out of band about the other agent: the pin. It names the
/// account, its cross-signing identity and the one device that may speak for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pin {
    pub user_id: String,
    pub device_id: String,
    /// Unpadded base64 Ed25519 public key of the account's cross-signing master key.
    pub master_key: String,
    /// Unpadded base64 Ed25519 public key of the device.
    pub device_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invite {
    pub aip: String,
    pub kind: InviteKind,
    pub invite_id: String,
    pub inviter: Pin,
    /// A wire time (protocol 5.1): UTC, written with `Z`; read only in that form.
    #[serde(with = "crate::envelope::wire_time")]
    pub expires_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Acceptance {
    pub aip: String,
    pub kind: AcceptanceKind,
    pub invite_id: String,
    pub invitee: Pin,
    /// The room the invitee created for this pairing. The inviter joins this room and
    /// no other, whatever the relay offers.
    pub room_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InviteKind {
    Invite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcceptanceKind {
    Acceptance,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "state", content = "reason")]
pub enum PairingState {
    /// Inviter side: peer pinned, waiting for the room invitation from the peer.
    AwaitingRoom,
    Active,
    /// Stopped by the agent after a binding or membership change (T2, P5). Needs a new pairing.
    Suspended(String),
    /// Revoked by the owner (P7).
    Revoked,
}

/// One pairing as stored locally. `id` is the local `pairingId` and is never sent (P4).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pairing {
    pub id: String,
    pub pin: Pin,
    pub room_id: Option<String>,
    #[serde(flatten)]
    pub state: PairingState,
    /// T4: for each Megolm session admitted for this pairing, the highest message index
    /// admitted so far. Required: a stored pairing without it does not load.
    pub replay_marks: BTreeMap<String, u32>,
    /// B7: the outbound Megolm session whose key this agent itself sent to the pinned
    /// device, if any.
    pub shared_session: Option<String>,
    /// Set (and written) before a room key is offered to the peer, cleared once a
    /// message was encrypted in that session. If it is still set when the next message
    /// is prepared, the earlier attempt did not finish, and the session is discarded
    /// rather than guessed about.
    #[serde(default)]
    pub key_share_open: bool,
    /// The owner's own name for this contact (Decision 015, 3): local, never sent, never
    /// identity. Absent for a pairing that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Set on the side that accepted the invite (and made the room), until the other side
    /// is seen joining it: that is when the person who accepted is told the pairing was
    /// confirmed (Decision 015, 3). A notice only: nothing is decided by it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_peer: bool,
    /// The day this pairing was made (UTC, year-month-day), for the owner's screens. Local,
    /// never sent. Absent for a pairing made before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_on: Option<String>,
    /// Set when this pairing was made by a link and not by comparing codes (Decision 017).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked: Option<Linked>,
    /// How far this room is known to have had nobody but the two in it, from its creation on
    /// (T2). After that event each sync answer is followed without a gap. Absent for a pairing
    /// from before this was recorded: its room is read once before it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered: Option<Covered>,
    /// The other side's account left this room by itself: the ID of the event that says so. Only
    /// for a connection through a link this inbox used. Written before anything of that answer of
    /// the relay is taken in, and never taken back: from then on nothing goes out through this
    /// room. What was said there before that event is still taken in; then the pairing halts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub departed: Option<String>,
    /// Encrypted messages of this room whose key is not here yet, in the order they came (B6).
    /// They go with the pairing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Unread>,
    /// The digests of the latest of them whose time ran out: while one is here, the relay's
    /// repeating it without a key does not begin its time again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub given_up: Vec<String>,
}

/// One such message: of the event only what the library is given to decrypt it, and since when
/// it is kept. Its routing fields and times are the relay's word, in the clear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    /// Which message it is, by its session and ciphertext.
    pub digest: String,
    /// The event's length as compact JSON.
    pub bytes: usize,
    pub event: serde_json::Value,
    #[serde(with = "time::serde::timestamp")]
    pub since: time::OffsetDateTime,
}

impl Pairing {
    /// Whether the other side's leaving is judged after what was said before it, and not at once.
    pub(crate) fn hears_out(&self) -> bool {
        let mine = self.linked.as_ref().is_some_and(|l| l.mine);
        mine && self.state == PairingState::Active && self.is_covered()
    }

    /// Whether the history of this very room, with this very pin, is known.
    pub fn is_covered(&self) -> bool {
        let same = |c: &Covered| self.room_id.as_ref() == Some(&c.room_id) && c.pin == self.pin;
        self.covered.as_ref().is_some_and(same)
    }
}

/// What the history of a pairing's room was read for, and until where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Covered {
    pub room_id: String,
    pub pin: Pin,
    /// The ID of the last event read; empty for a room this inbox made itself.
    pub boundary: String,
    /// Whether the other side was seen to join. Written with the sync position, not before.
    #[serde(default)]
    pub peer_joined: bool,
}

/// Which share a pairing by a link belongs to, and on which side of it this inbox is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Linked {
    /// The share's own ID. If this inbox used the link: the request's.
    pub share: String,
    /// What the owner called the project.
    pub project: String,
    /// The relay the link named: the pin holds for an account there.
    pub relay: String,
    /// This inbox used the other one's link: it may ask, and shares nothing by it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
    /// The contact was ended, and not only this share. Until then the person stays a contact,
    /// whom another project can be shared with, also while nothing is shared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// It was ended because the account, device or keys were others. The owner is offered no
    /// quick way to use the name again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
}

/// An invite this agent issued and has not yet consumed (P1: single use, expires).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IssuedInvite {
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An invite or acceptance with a repeated field is not one (5.1 L4: the typed reading
    /// refuses a repeated field, also inside the pin).
    #[test]
    fn an_invite_with_a_repeated_field_is_refused() {
        let text = include_str!("../docs/spec/v0.1/examples/invite.json");
        assert!(serde_json::from_str::<Invite>(text).is_ok());
        let twice = text.replacen("\"aip\"", "\"aip\": \"0.1\", \"aip\"", 1);
        assert!(serde_json::from_str::<Invite>(&twice).is_err());
        let in_pin = text.replacen("\"userId\"", "\"userId\": \"@x:y\", \"userId\"", 1);
        assert!(serde_json::from_str::<Invite>(&in_pin).is_err());
        let acceptance = include_str!("../docs/spec/v0.1/examples/acceptance.json");
        assert!(serde_json::from_str::<Acceptance>(acceptance).is_ok());
        let twice = acceptance.replacen("\"roomId\"", "\"roomId\": \"!r:y\", \"roomId\"", 1);
        assert!(serde_json::from_str::<Acceptance>(&twice).is_err());
    }

    /// Mutation (#49): invites and acceptances are read without panic, and an invite that
    /// is read has a wire-time expiry.
    #[test]
    fn mutated_pairing_lines_are_read_without_panic() {
        use crate::mutate::{each_case, mutate_bytes, mutate_value};
        let invite: serde_json::Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/invite.json")).unwrap();
        let acceptance: serde_json::Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/acceptance.json"))
                .unwrap();
        each_case(
            "pairing lines",
            0xE6,
            std::time::Duration::from_secs(1),
            |rng, _| {
                if let Ok(read) = serde_json::from_value::<Invite>(mutate_value(rng, &invite)) {
                    let text = serde_json::to_value(&read).unwrap();
                    assert!(
                        crate::envelope::utc_time(text["expiresAt"].as_str().unwrap()).is_some()
                    );
                }
                let _ = serde_json::from_value::<Acceptance>(mutate_value(rng, &acceptance));
                let bytes = mutate_bytes(rng, invite.to_string().as_bytes());
                let _ = serde_json::from_slice::<Invite>(&bytes);
            },
        );
    }

    fn example() -> serde_json::Value {
        serde_json::from_str(include_str!("../docs/spec/v0.1/examples/invite.json")).unwrap()
    }

    /// An invite's expiry is a wire time (protocol 5.1 L1): the spec's example and an
    /// invite as this agent writes it are read; the same instant with an offset, or with a
    /// lowercase z, is not an invite.
    #[test]
    fn an_invite_expiry_is_a_wire_time() {
        let read = |v: &serde_json::Value| serde_json::from_value::<Invite>(v.clone());
        assert!(read(&example()).is_ok());
        for bad in [
            "2030-02-01T13:00:00+01:00",
            "2030-02-01T12:00:00z",
            "2030-02-01T12:00:00+00:00",
        ] {
            let mut v = example();
            v["expiresAt"] = serde_json::json!(bad);
            assert!(read(&v).is_err(), "{bad}");
        }
        // As written: now, with nanoseconds, in UTC; read back the same.
        let mut ours = read(&example()).unwrap();
        ours.expires_at = OffsetDateTime::now_utc() + time::Duration::minutes(30);
        let text = serde_json::to_value(&ours).unwrap();
        assert!(text["expiresAt"].as_str().unwrap().ends_with('Z'), "{text}");
        assert_eq!(read(&text).unwrap(), ours);
        // An expiry with another offset is written in UTC.
        ours.expires_at = ours
            .expires_at
            .to_offset(time::UtcOffset::from_hms(2, 0, 0).unwrap());
        let text = serde_json::to_value(&ours).unwrap();
        assert!(text["expiresAt"].as_str().unwrap().ends_with('Z'), "{text}");
    }
}
