//! Pairing by file, and the transaction code the people compare (Decision 002, section 3).
//!
//! An invite or an acceptance travels as a file (or a line) over any channel, which is not
//! trusted to protect integrity. Its integrity comes from a code that the sender's agent
//! prints for the bytes it wrote, and that the receiver's agent computes over the bytes it
//! received, before it acts on them. The people compare the two codes over a channel on
//! which they recognise each other. The code covers everything the receiver acts on: the
//! pin, the invite ID and expiry, the room ID.

use std::io::Read;

use sha2::{Digest, Sha256};

use crate::pairing::{Acceptance, Invite};

/// The most bytes read for one invite or acceptance. A real one is under 1 KiB.
pub const MAX_PAIRING_FILE: usize = 16 * 1024;

/// What a pairing file is. The kind separates the digest inputs of the two; the receiver
/// also enforces the kind it expects when it parses, and never takes a matching code as
/// proof of kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Invite,
    Acceptance,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Invite => "invite",
            Self::Acceptance => "acceptance",
        }
    }
}

/// An 80-bit transaction code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code(u128);

/// The bytes a code is taken over, and that are parsed: the file's bytes without trailing
/// ASCII whitespace (a line ending added or dropped on the way changes nothing).
pub fn significant(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    &bytes[..end]
}

/// The code of a pairing file: the first 80 bits of
/// SHA-256("aip-0.1 pairing code\0" ‖ kind ‖ "\0" ‖ significant bytes), read big-endian.
pub fn code(kind: Kind, bytes: &[u8]) -> Code {
    let mut hash = Sha256::new();
    hash.update(b"aip-0.1 pairing code\0");
    hash.update(kind.word().as_bytes());
    hash.update(b"\0");
    hash.update(significant(bytes));
    let digest = hash.finalize();
    let mut value = 0u128;
    for byte in &digest[..10] {
        value = (value << 8) | u128::from(*byte);
    }
    Code(value)
}

impl std::fmt::Display for Code {
    /// 25 decimal digits (2^80 − 1 has 25), with leading zeros, in five groups of five.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let digits = format!("{:025}", self.0);
        let groups: Vec<&str> = (0..5).map(|i| &digits[i * 5..i * 5 + 5]).collect();
        f.write_str(&groups.join(" "))
    }
}

impl Code {
    /// A code as a person or a script gives it: exactly 25 ASCII digits, either all
    /// together or in five groups of five separated by single spaces. Anything else is
    /// not a code (and is not compared).
    pub fn parse(text: &str) -> Option<Code> {
        let digits: String = if text.len() == 25 {
            text.to_owned()
        } else if text.len() == 29 && text.char_indices().all(|(i, c)| (i % 6 == 5) == (c == ' ')) {
            text.split(' ').collect()
        } else {
            return None;
        };
        if digits.len() != 25 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u128 = digits.parse().ok()?;
        (value < 1 << 80).then_some(Code(value))
    }
}

/// Reads one pairing file, at most [`MAX_PAIRING_FILE`] bytes; more is refused.
pub fn read_bounded(input: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    input
        .take(MAX_PAIRING_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("it cannot be read: {e}"))?;
    if bytes.len() > MAX_PAIRING_FILE {
        return Err(format!("it is longer than {MAX_PAIRING_FILE} bytes"));
    }
    Ok(bytes)
}

/// One JSON object of the expected kind, from exactly the significant bytes the code is
/// taken over. Repeated keys (5.1 L4), anything but one object, unknown fields and the
/// other kind are refused.
fn parse_strict<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let value = crate::envelope::strict_json(significant(bytes))?;
    if !value.is_object() {
        return None;
    }
    serde_json::from_value(value).ok()
}

pub fn parse_invite(bytes: &[u8]) -> Option<Invite> {
    parse_strict(bytes)
}

pub fn parse_acceptance(bytes: &[u8]) -> Option<Acceptance> {
    parse_strict(bytes)
}

/// The bytes a sender writes: the compact JSON object and one line ending.
pub fn to_file<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Golden vectors: the digest input, the big-endian reading of 80 bits and the
    /// fixed-width display, also with leading zeros.
    #[test]
    fn codes_match_their_golden_vectors() {
        for (kind, bytes, shown) in GOLDEN {
            let got = code(*kind, bytes.as_bytes());
            assert_eq!(got.to_string(), *shown, "{kind:?} {bytes:?}");
            assert_eq!(Code::parse(shown), Some(got));
            assert_eq!(Code::parse(&shown.replace(' ', "")), Some(got));
        }
        assert_eq!(Code(0).to_string(), "00000 00000 00000 00000 00000");
        assert_eq!(
            Code((1 << 80) - 1).to_string(),
            "12089 25819 61462 91747 06175"
        );
    }

    /// The kind separates the inputs; a line ending added or dropped does not change the
    /// code; any other byte does.
    #[test]
    fn a_code_covers_the_kind_and_every_significant_byte() {
        let text = br#"{"aip":"0.1","kind":"invite"}"#;
        let base = code(Kind::Invite, text);
        assert_ne!(base, code(Kind::Acceptance, text));
        let mut ended = text.to_vec();
        ended.extend_from_slice(b"\r\n");
        assert_eq!(base, code(Kind::Invite, &ended));
        for i in 0..text.len() {
            let mut changed = text.to_vec();
            changed[i] ^= 1;
            assert_ne!(base, code(Kind::Invite, &changed), "byte {i}");
        }
    }

    /// Only exactly 25 digits, together or in five groups of five with single spaces.
    #[test]
    fn only_a_well_formed_code_is_read() {
        let good = "03141 59265 35897 93238 46264";
        assert!(Code::parse(good).is_some());
        assert!(Code::parse("0314159265358979323846264").is_some());
        for bad in [
            "",
            "03141 59265 35897 93238 4626",
            "03141 59265 35897 93238 462644",
            "03141  59265 35897 93238 46264",
            " 03141 59265 35897 93238 46264",
            "03141-59265-35897-93238-46264",
            "0314 159265 35897 93238 46264",
            "03141 59265 35897 93238 4626x",
            "０3141 59265 35897 93238 46264",
            "99999 99999 99999 99999 99999",
        ] {
            assert_eq!(Code::parse(bad), None, "{bad:?}");
        }
    }

    /// A file is read only up to the bound, parsed strictly and only as the expected kind.
    #[test]
    fn a_pairing_file_is_bounded_strict_and_of_its_kind() {
        let invite = include_str!("../docs/spec/v0.1/examples/invite.json");
        let acceptance = include_str!("../docs/spec/v0.1/examples/acceptance.json");
        assert!(parse_invite(invite.as_bytes()).is_some());
        assert!(parse_acceptance(acceptance.as_bytes()).is_some());
        assert!(parse_invite(acceptance.as_bytes()).is_none());
        assert!(parse_acceptance(invite.as_bytes()).is_none());
        let twice = invite.replacen("\"aip\"", "\"aip\": \"0.1\", \"aip\"", 1);
        assert!(parse_invite(twice.as_bytes()).is_none());
        assert!(parse_invite(format!("[{invite}]").as_bytes()).is_none());
        assert!(parse_invite(format!("{invite} {invite}").as_bytes()).is_none());
        assert!(read_bounded(vec![b' '; MAX_PAIRING_FILE].as_slice()).is_ok());
        assert!(read_bounded(vec![b' '; MAX_PAIRING_FILE + 1].as_slice()).is_err());
        // What a sender writes reads back, with the same code.
        let parsed = parse_invite(invite.as_bytes()).unwrap();
        let file = to_file(&parsed);
        assert_eq!(parse_invite(&file), Some(parsed));
        assert_eq!(
            code(Kind::Invite, &file),
            code(Kind::Invite, significant(&file))
        );
    }

    /// Computed independently (Python hashlib) from the definition in [`code`].
    const GOLDEN: &[(Kind, &str, &str)] = &[
        (Kind::Invite, "", "03634 62193 90994 60996 33305"),
        (Kind::Invite, "{}", "11113 50385 25111 46614 70950"),
        (Kind::Acceptance, "{}", "04605 12109 44219 00639 83144"),
        (
            Kind::Invite,
            r#"{"aip":"0.1","kind":"invite"}"#,
            "07934 19018 45751 86507 21960",
        ),
        (Kind::Invite, "x23", "00436 25351 14813 13872 65931"),
    ];
}
