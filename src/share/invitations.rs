//! The block of relay invitations that a relay's operator gives to an owner (Decision 017,
//! "Who may make guests"). Each lets one new person make one account on that relay, so the
//! block is a secret: it is read from a paste that is not shown, and never repeated.
//!
//! ```text
//! AIP1-INVITATIONS
//! eyJ2IjoxLCJyZWxheSI6Imh0dHBzOi8vcmVsYXkuZXhh...
//! AIP1-END
//! ```
//!
//! Inside is canonical JSON: `v`, `relay`, `until` (UTC, whole seconds) and `invites`.

use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use super::link::{invitation_fits, written};
use super::record::MOST;
use crate::relay::Origin;

const HEADER: &str = "AIP1-INVITATIONS";
/// [`MOST`] invitations of the longest form fit.
const MOST_BYTES: usize = 8 * 1024;

pub const NOT_WHOLE: &str = "This is not a whole block of invitations. Nothing was added.\n\
                             Copy it again, from its first character to its last.";

pub const EXPIRED: &str = "These invitations have expired. Nothing was added.\n\
                           Ask your relay's operator for new ones.";

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    v: u8,
    relay: String,
    until: String,
    invites: Vec<String>,
}

impl std::fmt::Debug for Batch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Batch(not shown)")
    }
}

/// What the owner is asked before the paste.
pub fn ask(relay: &Origin) -> String {
    format!(
        "Paste the block of invitations your relay's operator gave you, all of it.\n\
         It is not shown. Each one lets one new person make an account on\n  {}\n\
         Whoever has the block can use it: never give it to an agent.\n\
         Paste it, then press Return (only Return = stop):",
        address(&written(relay))
    )
}

fn address(origin: &str) -> &str {
    origin.split_once("://").map_or(origin, |(_, rest)| rest)
}

impl Batch {
    /// Reads a pasted block, strictly. Why it is none says nothing of what is in it.
    pub fn read(text: &[u8]) -> Result<Batch, String> {
        let none = || "it is no block of invitations".to_owned();
        let bytes = crate::pairtext::decode_frame(HEADER, MOST_BYTES, text).map_err(|_| none())?;
        let batch: Batch = serde_json::from_slice(&bytes).map_err(|_| none())?;
        let whole = batch.v == 1
            && serde_json::to_vec(&batch).is_ok_and(|b| b == bytes)
            && Origin::parse(&batch.relay).is_ok_and(|o| written(&o) == batch.relay)
            && batch.end().is_some()
            && (1..=MOST).contains(&batch.invites.len())
            && batch.invites.iter().all(|i| invitation_fits(i));
        whole.then_some(batch).ok_or_else(none)
    }

    fn end(&self) -> Option<OffsetDateTime> {
        let end = OffsetDateTime::parse(&self.until, &Rfc3339).ok()?;
        let same = end.offset().is_utc() && end.format(&Rfc3339).ok()? == self.until;
        (same && end.nanosecond() == 0).then_some(end)
    }

    /// Its invitations and their end, for the relay this inbox is on; or what to say.
    pub fn for_relay(
        self,
        relay: &Origin,
        now: OffsetDateTime,
    ) -> Result<(Vec<String>, OffsetDateTime), String> {
        if self.relay != written(relay) {
            // Not which: no part of a pasted secret block is ever shown.
            return Err("These invitations are for another relay. Nothing was added.".into());
        }
        match self.end() {
            Some(end) if end > now => Ok((self.invites, end)),
            Some(_) => Err(EXPIRED.into()),
            None => Err(NOT_WHOLE.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"v":1,"relay":"https://relay.example.org","until":"2030-03-17T17:46:40Z","invites":["synthetic-1","synthetic-2"]}"#;

    fn block(json: &str) -> String {
        let body = crate::pairtext::encode_base64url(json.as_bytes());
        format!("{HEADER}\n{body}\nAIP1-END\n")
    }

    fn at(seconds: i64) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(seconds).unwrap()
    }

    #[test]
    fn a_block_is_taken_for_its_own_relay_and_before_its_end() {
        let here = Origin::parse("https://relay.example.org").unwrap();
        let other = Origin::parse("https://relay.other.example").unwrap();
        let read = || Batch::read(block(GOOD).as_bytes()).unwrap();
        let (invites, end) = read().for_relay(&here, at(1_899_999_999)).unwrap();
        assert_eq!((invites.len(), end), (2, at(1_900_000_000)));
        let why = read().for_relay(&here, at(1_900_000_000)).unwrap_err();
        assert!(why.starts_with("These invitations have expired."), "{why}");
        let why = read().for_relay(&other, at(0)).unwrap_err();
        assert!(why.contains("for another relay") && !why.contains("example"));
        assert!(!why.contains("synthetic") && !format!("{:?}", read()).contains("synthetic"));
        assert!(ask(&here).lines().all(|l| l.chars().count() <= 80));
    }

    #[test]
    fn anything_but_a_whole_block_is_refused_without_repeating_it() {
        let good = block(GOOD);
        let many = format!("\"synthetic\"{}", ",\"synthetic\"".repeat(MOST));
        for bad in [
            String::new(),
            GOOD.into(),
            good[..good.len() - 12].into(),
            good.replace(HEADER, "AIP1-INVITE"),
            good.repeat(2),
            block(&GOOD.replace("\"v\":1", "\"v\":2")),
            block(&GOOD.replace("\"v\":1,", "")),
            block(&GOOD.replace("{\"v\"", "{ \"v\"")),
            block(&GOOD.replace("{\"v\":1", "{\"v\":1,\"v\":1")),
            block(&GOOD.replace("]}", "],\"more\":1}")),
            block(&GOOD.replace("https://relay", "http://relay")),
            block(&GOOD.replace("example.org", "example.org:443")),
            block(&GOOD.replace("40Z", "40+00:00")),
            block(&GOOD.replace("40Z", "40.5Z")),
            block(&GOOD.replace("synthetic-1", "synthetic 1")),
            block(&GOOD.replace("synthetic-1", "")),
            block(&GOOD.replace("\"synthetic-1\",\"synthetic-2\"", "")),
            block(&GOOD.replace("\"synthetic-1\",\"synthetic-2\"", &many)),
        ] {
            let why = Batch::read(bad.as_bytes()).unwrap_err();
            assert_eq!(why, "it is no block of invitations", "{bad}");
        }
    }
}
