//! The link: one line of text that lets one person connect (Decision 017, layer 1, "The
//! link's form", and amendment 1).
//!
//! `AIP1-LINK-` and then base64url, without padding, of one JSON object in its canonical form
//! (RFC 8785). It is a secret. So nothing here prints one: [`Link`] has no field in its
//! `Debug`, and a text that is refused is never repeated in the refusal.
//!
//! Reading is strict and says only [`NotALink`]: one link has one text, and a text that is
//! not exactly one is not repaired.

use ruma::UserId;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::pairtext::{decode_base64url, encode_base64url};
use crate::relay::{Host, Origin};

/// What every link begins with.
pub const PREFIX: &str = "AIP1-LINK-";
/// The most bytes the object may have.
pub const MAX_BYTES: usize = 1024;
/// The most characters in the two names.
pub const MAX_NAME: usize = 64;

/// A link's contents. Every value has been checked, whichever way it was made.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    v: u8,
    relay: String,
    owner: String,
    device: String,
    key: String,
    master: String,
    link: String,
    secret: String,
    invite: String,
    until: String,
    project: String,
    from: String,
}

/// The one answer to a text that is not a link this inbox can use. It never says which part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("This is not a link this inbox can use.")]
pub struct NotALink;

/// What a new link is made from; the link ID and the secret are drawn here, not given.
pub struct Making<'a> {
    pub relay: &'a Origin,
    pub owner: &'a str,
    pub device: &'a str,
    /// The device's full Ed25519 key, unpadded base64 as the relay publishes it.
    pub key: &'a str,
    /// The key of the account's own identity (its cross-signing master key), in the same form.
    /// It has to have signed the device, so the relay is asked for no key it could invent.
    pub master: &'a str,
    /// One of the relay's one-use invitations.
    /// None for a contact who is already connected: that link makes no account.
    pub invite: Option<&'a str>,
    pub until: OffsetDateTime,
    pub project: &'a str,
    pub from: &'a str,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Link(not shown)")
    }
}

impl Link {
    /// A new link with an ID and a secret from the operating system's random source.
    /// `development` also allows a relay on this machine.
    pub fn make(from: Making<'_>, development: bool) -> std::io::Result<Link> {
        use std::io::Read;
        let mut random = [0u8; 48];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let link = Link {
            v: 1,
            relay: written(from.relay),
            owner: from.owner.to_owned(),
            device: from.device.to_owned(),
            key: from.key.to_owned(),
            master: from.master.to_owned(),
            link: crate::relay::hex(&random[..16]),
            secret: encode_base64url(&random[16..]),
            invite: from.invite.unwrap_or_default().to_owned(),
            until: moment(from.until).ok_or(std::io::ErrorKind::InvalidInput)?,
            project: from.project.to_owned(),
            from: from.from.to_owned(),
        };
        // What is made here is read back by the rules for a link that arrives.
        if Link::read(&link.text(), development) != Ok(link.clone()) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        Ok(link)
    }

    /// The link as the text to paste, without a line break. A secret.
    pub fn text(&self) -> String {
        format!("{PREFIX}{}", encode_base64url(&self.bytes()))
    }

    fn bytes(&self) -> Vec<u8> {
        serde_json_canonicalizer::to_vec(self).expect("a link is plain data")
    }

    /// Reads a pasted link. Spaces and line breaks around it are a chat app's; within it
    /// there are none.
    pub fn read(text: &str, development: bool) -> Result<Link, NotALink> {
        let body = text.trim_matches([' ', '\t', '\r', '\n']);
        let body = body.strip_prefix(PREFIX).ok_or(NotALink)?;
        if body.len() > MAX_BYTES * 4 / 3 + 3 {
            return Err(NotALink);
        }
        let bytes = decode_base64url(body.as_bytes()).ok_or(NotALink)?;
        if bytes.len() > MAX_BYTES {
            return Err(NotALink);
        }
        let link: Link = serde_json::from_slice(&bytes).map_err(|_| NotALink)?;
        if link.bytes() == bytes && link.holds(development) {
            Ok(link)
        } else {
            Err(NotALink)
        }
    }

    fn holds(&self, development: bool) -> bool {
        let Ok(origin) = Origin::parse(&self.relay) else {
            return false;
        };
        let usable = match &origin.host {
            // Of this machine there are only the numbers, and those only in development.
            Host::Name(name) => {
                origin.https && name != "localhost" && !name.ends_with(".localhost")
            }
            Host::V4(_) => development && !origin.https,
            Host::V6(_) => false,
        };
        let server = UserId::parse(self.owner.as_str())
            .ok()
            .map(|u| u.server_name().as_str().to_owned());
        self.v == 1
            && usable
            && self.relay == written(&origin)
            && (server.as_deref() == Some(authority(&origin).as_str())
                // A test relay's user IDs do not name its address on this machine.
                || (server.is_some() && !origin.https))
            && invitation_fits(&self.device)
            && key(&self.key)
            && key(&self.master)
            && self.link.len() == 32
            && self
                .link
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && decode_base64url(self.secret.as_bytes()).is_some_and(|s| s.len() == 32)
            && (self.invite.is_empty() || invitation_fits(&self.invite))
            && self.until().is_some()
            && name_fits(&self.project)
            && name_fits(&self.from)
    }

    /// The relay's origin in the link's form, for example `https://relay.example.org`.
    pub fn relay(&self) -> &str {
        &self.relay
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// The account's master key, whole.
    pub fn master(&self) -> &str {
        &self.master
    }

    pub fn id(&self) -> &str {
        &self.link
    }

    /// The secret's text. For the encrypted store and the MAC only.
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The relay's one-use invitation. For making the account only.
    /// The relay invitation; `None` in a link that only an inbox that is connected to this
    /// owner already may use.
    pub fn invite(&self) -> Option<&str> {
        Some(self.invite.as_str()).filter(|i| !i.is_empty())
    }

    /// The link as it is kept once its invitation was used, or was not needed.
    pub(super) fn without_invite(&self) -> Link {
        Link {
            invite: String::new(),
            ..self.clone()
        }
    }

    /// The last moment to connect.
    pub fn until(&self) -> Option<OffsetDateTime> {
        read_moment(&self.until)
    }

    /// What the owner called the project: their words, to be shown inert.
    pub fn project(&self) -> &str {
        &self.project
    }

    /// What the owner called themself: their words, to be shown inert. It proves nothing.
    pub fn from(&self) -> &str {
        &self.from
    }
}

/// UTC, whole seconds: `2026-12-26T08:00:00Z`.
pub(super) fn moment(t: OffsetDateTime) -> Option<String> {
    let t = t
        .to_offset(time::UtcOffset::UTC)
        .replace_nanosecond(0)
        .ok()?;
    (0..=9999).contains(&t.year()).then_some(())?;
    t.format(&time::format_description::well_known::Rfc3339)
        .ok()
}

/// The moment a text names, only if it is written exactly as [`moment`] writes it.
pub(super) fn read_moment(text: &str) -> Option<OffsetDateTime> {
    let t = OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()?;
    (moment(t).as_deref() == Some(text)).then_some(t)
}

/// Host, and the port only when it is not 443: also what the owner's user ID must name.
fn authority(origin: &Origin) -> String {
    let base = origin.base();
    let rest = base.split_once("://").map_or("", |(_, rest)| rest);
    if origin.https {
        rest.strip_suffix(":443").unwrap_or(rest).to_owned()
    } else {
        rest.to_owned()
    }
}

pub(crate) fn written(origin: &Origin) -> String {
    let scheme = if origin.https { "https" } else { "http" };
    format!("{scheme}://{}", authority(origin))
}

/// A full Ed25519 key in unpadded base64: 43 characters, the unused bits zero.
pub(super) fn key(text: &str) -> bool {
    if text.bytes().any(|b| b == b'-' || b == b'_') {
        return false;
    }
    let url: String = text
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    decode_base64url(url.as_bytes()).is_some_and(|k| k.len() == 32)
}

/// One word that a web address could carry: an invitation, or a device ID.
pub(super) fn invitation_fits(t: &str) -> bool {
    (1..=MAX_NAME).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

/// A name in a link: 1 to 64 characters, each of them shown as it is. It is read on somebody
/// else's screen, so nothing that would be shown escaped, as a direction mark, is in it.
pub fn name_fits(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.chars().count()) && crate::cli::inert_text(name) == name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> Link {
        made("https://relay.example.org", "@sam:relay.example.org", false).unwrap()
    }

    fn made(relay: &str, owner: &str, development: bool) -> std::io::Result<Link> {
        let relay = Origin::parse(relay).unwrap();
        let from = Making {
            relay: &relay,
            owner,
            device: "SYNTHETICDEV",
            key: &"A".repeat(43),
            master: &"I".repeat(43),
            invite: Some("synthetic-invitation-0001"),
            until: OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap(),
            project: "payments día",
            from: "sam",
        };
        Link::make(from, development)
    }

    /// The text of a link whose JSON was changed.
    fn altered(from: &str, to: &str) -> String {
        let json = String::from_utf8(link().bytes()).unwrap();
        assert_eq!(json.matches(from).count(), 1, "{from}");
        packed(&json.replace(from, to))
    }

    fn packed(json: &str) -> String {
        format!("{PREFIX}{}", encode_base64url(json.as_bytes()))
    }

    #[test]
    fn a_link_reads_back_exactly_and_no_two_are_alike() {
        let (one, two) = (link(), link());
        assert_eq!(Link::read(&one.text(), false), Ok(one.clone()));
        assert_eq!(
            Link::read(&format!("  {}\r\n", one.text()), false),
            Ok(one.clone())
        );
        assert_ne!(one.id(), two.id());
        assert_ne!(one.secret(), two.secret());
        assert_eq!(one.relay(), "https://relay.example.org");
        assert_eq!(one.until().unwrap().unix_timestamp(), 1_900_000_000);
        assert_eq!((one.project(), one.from()), ("payments día", "sam"));
        assert_eq!(format!("{one:?}"), "Link(not shown)");
        assert!(!one.text()[PREFIX.len()..]
            .contains(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_'));
    }

    /// Any one character changed, left out or doubled: refused, or a link whose own text is
    /// exactly that one. Never a text read as something else than it says.
    #[test]
    fn a_damaged_text_is_never_repaired() {
        let good = link().text();
        for i in 0..good.len() {
            let (a, b) = (&good[..i], &good[i + 1..]);
            let c = &good[i..=i];
            for text in [
                format!("{a}{b}"),
                format!("{a}{c}{c}{b}"),
                format!("{a}{}{b}", if c == "Q" { "R" } else { "Q" }),
                format!("{a} {c}{b}").trim_start().to_owned() + "x",
                a.to_owned(),
            ] {
                if let Ok(read) = Link::read(&text, false) {
                    assert_eq!(read.text(), text);
                }
            }
        }
        for text in [
            "",
            PREFIX,
            "AIP1-INVITE",
            &good.to_lowercase(),
            &format!("{good}="),
            &format!("{good}\n{good}"),
        ] {
            assert_eq!(Link::read(text, false), Err(NotALink));
        }
    }

    #[test]
    fn a_link_can_be_without_an_invitation() {
        assert_eq!(link().invite(), Some("synthetic-invitation-0001"));
        let text = altered("synthetic-invitation-0001", "");
        let read = Link::read(&text, false).unwrap();
        assert_eq!((read.invite(), read.text()), (None, text));
        // Left out is another form, and not this one.
        let text = altered("\"invite\":\"synthetic-invitation-0001\",", "");
        assert_eq!(Link::read(&text, false), Err(NotALink));
    }

    #[test]
    fn every_rule_of_the_form_is_kept() {
        let relay = "\"relay\":\"https://relay.example.org\"";
        let master = format!("\"master\":\"{}\",", link().master);
        let id = format!("\"link\":\"{}\"", link().link);
        let json = |l: &Link| String::from_utf8(l.bytes()).unwrap();
        for (from, to) in [
            ("\"v\":1", "\"v\":2"),
            ("\"v\":1", "\"v\":\"1\""),
            ("\"v\":1", "\"v\":1,\"v\":1"),
            ("\"v\":1", "\"v\":1,\"x\":1"),
            ("\"v\":1", "\"v\": 1"),
            (",\"v\":1", ""),
            // The form before the account's key was in it.
            (master.as_str(), ""),
            (relay, "\"relay\":\"https://relay.example.org:443\""),
            (relay, "\"relay\":\"https://relay.example.org/\""),
            (relay, "\"relay\":\"https://Relay.example.org\""),
            (relay, "\"relay\":\"https://relay.example.org.\""),
            (relay, "\"relay\":\"https://other.example.org\""),
            (relay, "\"relay\":\"https://relay.example.org:8448\""),
            (relay, "\"relay\":\"http://relay.example.org\""),
            (relay, "\"relay\":\"http://127.0.0.1:8008\""),
            (relay, "\"relay\":\"https://192.0.2.1\""),
            (relay, "\"relay\":\"https://sam@relay.example.org\""),
            ("@sam:relay.example.org", "sam:relay.example.org"),
            ("@sam:relay.example.org", "@sam:other.example.org"),
            ("SYNTHETICDEV", ""),
            ("SYNTHETICDEV", "A B"),
            ("\"from\":\"sam\"", "\"from\":\"\""),
            ("\"from\":\"sam\"", "\"from\":\"s\\nm\""),
            ("synthetic-invitation-0001", "a/b"),
            ("2030-03-17T17:46:40Z", "2030-03-17T17:46:40+00:00"),
            ("2030-03-17T17:46:40Z", "2030-03-17T17:46:40.5Z"),
            ("2030-03-17T17:46:40Z", "2030-02-30T17:46:40Z"),
        ] {
            assert_eq!(Link::read(&altered(from, to), false), Err(NotALink), "{to}");
        }
        let l = link();
        let of = |what: &str, to: String| packed(&json(&l).replace(what, &to));
        for (what, to) in [
            (l.key.clone(), "A".repeat(42)),
            (l.key.clone(), format!("{}B", "A".repeat(42))),
            (l.key.clone(), format!("-{}", "A".repeat(42))),
            (l.master.clone(), "I".repeat(42)),
            (l.master.clone(), format!("{}J", "I".repeat(42))),
            (l.master.clone(), format!("_{}", "I".repeat(42))),
            (l.master.clone(), String::new()),
            (l.secret.clone(), l.secret[1..].to_owned()),
            (l.link.clone(), l.link.to_uppercase() + "A"),
            (l.project.clone(), "é".repeat(MAX_NAME + 1)),
        ] {
            assert_eq!(
                Link::read(&of(&what, to.clone()), false),
                Err(NotALink),
                "{to}"
            );
        }
        assert!(json(&l).contains(l.link.as_str()) && id.len() == 41);
        // As long as it may be, and one character more.
        assert!(Link::read(&of(&l.project, "é".repeat(MAX_NAME)), false).is_ok());
        assert_eq!(
            Link::read(&of(&l.project, "é".repeat(MAX_BYTES)), false),
            Err(NotALink)
        );
    }

    /// Long names, a long account and a long relay, in a link that is read back. They are not
    /// the longest the forms allow: those together do not fit, and are refused.
    #[test]
    fn everything_long_still_fits() {
        let host = format!("{}.example.org", "r".repeat(60));
        let relay = Origin::parse(&format!("https://{host}:8448")).unwrap();
        let from = Making {
            relay: &relay,
            owner: &format!("@{}:{host}:8448", "s".repeat(40)),
            device: &"D".repeat(20),
            key: &"A".repeat(43),
            master: &"I".repeat(43),
            invite: Some(&"i".repeat(MAX_NAME)),
            until: OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap(),
            project: &"é".repeat(MAX_NAME),
            from: &"é".repeat(MAX_NAME),
        };
        let link = Link::make(from, false).unwrap();
        assert!(link.bytes().len() <= MAX_BYTES, "{}", link.bytes().len());
        assert_eq!(Link::read(&link.text(), false), Ok(link));
    }

    #[test]
    fn a_name_of_this_machine_is_never_a_relay() {
        for host in ["localhost", "LOCALHOST", "relay.localhost"] {
            for (scheme, development) in [
                ("https", false),
                ("https", true),
                ("http", false),
                ("http", true),
            ] {
                let relay = format!("{scheme}://{host}");
                let low = host.to_lowercase();
                let Ok(origin) = Origin::parse(&relay) else {
                    continue;
                };
                let from = Making {
                    relay: &origin,
                    owner: &format!("@sam:{low}"),
                    device: "SYNTHETICDEV",
                    key: &"A".repeat(43),
                    master: &"I".repeat(43),
                    invite: None,
                    until: OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap(),
                    project: "payments-api",
                    from: "sam",
                };
                assert!(Link::make(from, development).is_err(), "{relay}");
            }
        }
    }

    #[test]
    fn a_port_is_part_of_the_relay_and_this_machine_is_for_development() {
        let odd = made(
            "https://relay.example.org:8448",
            "@sam:relay.example.org:8448",
            false,
        );
        assert_eq!(odd.unwrap().relay(), "https://relay.example.org:8448");
        assert!(made(
            "https://relay.example.org:8448",
            "@sam:relay.example.org",
            false
        )
        .is_err());
        assert!(made("http://127.0.0.1:8008", "@sam:relay.test", false).is_err());
        let here = made("http://127.0.0.1:8008", "@sam:relay.test", true).unwrap();
        assert_eq!(Link::read(&here.text(), true), Ok(here.clone()));
        assert_eq!(Link::read(&here.text(), false), Err(NotALink));
        assert!(made("http://[::1]:8008", "@sam:relay.test", true).is_err());
    }
}
