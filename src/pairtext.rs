//! An invite or an acceptance as text to paste into a chat or a mail (Decision 011, A).
//!
//! The text carries exactly the bytes a pairing file would, so the transaction code people
//! compare, and everything done before and after it, are as for a file (protocol P2a). Only
//! characters that chat apps leave alone are used:
//!
//! ```text
//! AIP1-INVITE
//! eyJ2ZXJzaW9uIjoiYWlwLzAuMSIsImludml0ZUlkIjoi...
//! AIP1-END
//! ```
//!
//! The opening line names the kind; then base64url (letters, digits, `-` and `_`, no
//! padding), in lines of at most 64 characters; then `AIP1-END`. A block is read strictly:
//! one frame of the kind expected, blank lines only around it, and within it nothing but
//! the encoding's characters, spaces and line breaks (a chat app may wrap long lines).
//! Anything else is refused, never searched or repaired.

use crate::pairfile::{Kind, MAX_PAIRING_FILE};

/// The most text read for one block, before anything is done with it.
pub const MAX_TEXT: usize = 32 * 1024;

const END: &str = "AIP1-END";
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn header(kind: Kind) -> &'static str {
    match kind {
        Kind::Invite => "AIP1-INVITE",
        Kind::Acceptance => "AIP1-ACCEPTANCE",
    }
}

/// The block for `bytes` (an invite's or acceptance's significant bytes), ending with a
/// line break.
pub fn encode(kind: Kind, bytes: &[u8]) -> String {
    let body = encode_base64url(bytes);
    let mut text = format!("{}\n", header(kind));
    for line in body.as_bytes().chunks(64) {
        text.push_str(std::str::from_utf8(line).unwrap_or_default());
        text.push('\n');
    }
    text.push_str(END);
    text.push('\n');
    text
}

/// Whether `line` is the end of a block: what a terminal reader stops at.
pub fn is_end(line: &str) -> bool {
    line.trim_matches([' ', '\r', '\n']) == END
}

/// The bytes of the one block of kind `kind` that `text` is. `Err` says why it is not one.
pub fn decode(kind: Kind, text: &[u8]) -> Result<Vec<u8>, String> {
    let bytes = decode_frame(header(kind), MAX_PAIRING_FILE, text);
    bytes.map_err(|why| {
        let other = match kind {
            Kind::Invite => Kind::Acceptance,
            Kind::Acceptance => Kind::Invite,
        };
        let opening = text.trim_ascii_start();
        if opening.starts_with(header(other).as_bytes()) {
            format!("it is an {}, not an {}", other.word(), kind.word())
        } else {
            why
        }
    })
}

/// The bytes of the one block that opens with `header`, at most `most` of them.
pub(crate) fn decode_frame(header: &str, most: usize, text: &[u8]) -> Result<Vec<u8>, String> {
    if text.len() > MAX_TEXT {
        return Err(format!("it is longer than {MAX_TEXT} bytes"));
    }
    let text = std::str::from_utf8(text).map_err(|_| "it is not text".to_owned())?;
    // Lines, whatever their ends; spaces at either end of a line are a chat app's.
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .flat_map(|l| l.split('\r'))
        .map(|l| l.trim_matches(' '))
        .collect();
    let first = lines
        .iter()
        .position(|l| !l.is_empty())
        .ok_or_else(|| "it is empty".to_owned())?;
    let last = lines.iter().rposition(|l| !l.is_empty()).unwrap_or(first);
    let opening = lines[first];
    if opening != header {
        return Err(format!("it does not start with the line {header}"));
    }
    if last == first || lines[last] != END {
        return Err(format!("it does not end with the line {END}"));
    }
    let inner = &lines[first + 1..last];
    if inner.iter().any(|l| *l == END || l.starts_with("AIP1-")) {
        return Err("it holds more than one block".to_owned());
    }
    let mut body = Vec::new();
    for line in inner {
        for b in line.bytes() {
            match b {
                b' ' => {}
                b if ALPHABET.contains(&b) => body.push(b),
                _ => return Err("it holds a character that is not part of a block".to_owned()),
            }
        }
    }
    let bytes = decode_base64url(&body).ok_or_else(|| "its encoding is not valid".to_owned())?;
    if bytes.is_empty() || bytes.len() > most {
        return Err(format!(
            "what it holds is empty or longer than {most} bytes"
        ));
    }
    Ok(bytes)
}

/// base64url without padding.
pub(crate) fn encode_base64url(bytes: &[u8]) -> String {
    let mut body = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            body.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    body
}

/// Strict base64url without padding: every character in the alphabet, no length that no
/// encoding gives, and unused bits zero, so that one text has one meaning.
pub(crate) fn decode_base64url(text: &[u8]) -> Option<Vec<u8>> {
    if text.len() % 4 == 1 {
        return None;
    }
    let value = |b: u8| ALPHABET.iter().position(|&a| a == b).map(|v| v as u32);
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for chunk in text.chunks(4) {
        let mut n = 0u32;
        for (i, &b) in chunk.iter().enumerate() {
            n |= value(b)? << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        let keep = chunk.len() - 1;
        let unused = match keep {
            1 => n & 0xFFFF,
            2 => n & 0xFF,
            _ => 0,
        };
        if unused != 0 {
            return None;
        }
        out.extend_from_slice(&bytes[..keep]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &[u8] =
        br#"{"version":"aip/0.1","inviteId":"synthetic-0001","expiresAt":"2030-01-01T00:00:00Z"}"#;

    #[test]
    fn a_block_gives_back_exactly_its_bytes_and_their_code() {
        for len in 1..=70 {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
            let text = encode(Kind::Invite, &bytes);
            assert_eq!(
                decode(Kind::Invite, text.as_bytes()).unwrap(),
                bytes,
                "{len}"
            );
        }
        let text = encode(Kind::Invite, INVITE);
        let back = decode(Kind::Invite, text.as_bytes()).unwrap();
        assert_eq!(
            crate::pairfile::code(Kind::Invite, &back),
            crate::pairfile::code(Kind::Invite, INVITE)
        );
        assert!(text.lines().all(|l| l.len() <= 64), "{text}");
        assert!(text
            .bytes()
            .all(|b| b == b'\n' || ALPHABET.contains(&b) || b"AIP1-NVTEDC".contains(&b)));
    }

    #[test]
    fn what_a_chat_app_does_to_line_ends_wrapping_and_edges_is_undone() {
        let text = encode(Kind::Invite, INVITE);
        let body: String = text.lines().skip(1).take_while(|l| *l != END).collect();
        for width in [5, 13, 40, 1000] {
            let wrapped: Vec<String> = body
                .as_bytes()
                .chunks(width)
                .map(|c| String::from_utf8(c.to_vec()).unwrap())
                .collect();
            for end in ["\n", "\r\n", "\r"] {
                let block = format!(
                    "\n  AIP1-INVITE {end}{}{end} AIP1-END{end}{end}",
                    wrapped.join(&format!(" {end}"))
                );
                assert_eq!(
                    decode(Kind::Invite, block.as_bytes()).unwrap(),
                    INVITE,
                    "{width}"
                );
            }
        }
    }

    #[test]
    fn anything_else_is_refused() {
        let good = encode(Kind::Invite, INVITE);
        let refused = |text: &str, why: &str| {
            let e = decode(Kind::Invite, text.as_bytes()).unwrap_err();
            assert!(e.contains(why), "{e} / {text:?}");
        };
        refused(
            &good.replacen("AIP1-INVITE", "AIP1-ACCEPTANCE", 1),
            "it is an acceptance",
        );
        refused(
            &good.replacen("AIP1-INVITE", "AIP1-invite", 1),
            "does not start",
        );
        refused(&good.replacen("AIP1-END\n", "", 1), "does not end");
        refused(&format!("Hello Bob, here it is:\n{good}"), "does not start");
        refused(&format!("{good}thanks!\n"), "does not end");
        refused(&format!("{good}{good}"), "more than one block");
        // A character a chat app may put in: refused, not removed.
        for odd in [
            '\u{a0}', '\u{200b}', '\u{feff}', '\u{2019}', '"', '=', '+', '/', '\t',
        ] {
            let line = good.lines().nth(1).unwrap();
            let mut changed = line.to_owned();
            changed.insert(3, odd);
            refused(&good.replacen(line, &changed, 1), "");
        }
        // One character changed: either refused here, or other bytes with another code.
        let line = good.lines().nth(1).unwrap();
        let flipped: String = line
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i == 7 {
                    if c == 'A' {
                        'B'
                    } else {
                        'A'
                    }
                } else {
                    c
                }
            })
            .collect();
        let changed = decode(Kind::Invite, good.replacen(line, &flipped, 1).as_bytes());
        if let Ok(bytes) = changed {
            assert_ne!(
                crate::pairfile::code(Kind::Invite, &bytes),
                crate::pairfile::code(Kind::Invite, INVITE)
            );
        }
        refused("", "empty");
        refused(&"A".repeat(MAX_TEXT + 1), "longer than");
        refused("AIP1-INVITE\nA\nAIP1-END\n", "encoding");
        refused("AIP1-INVITE\nQR\nAIP1-END\n", "encoding"); // unused bits set
        refused("AIP1-INVITE\n\nAIP1-END\n", "empty");
    }
}
