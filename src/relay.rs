//! The relay as an origin and a trust mode (Decision 004): how a relay address is read,
//! which certificates it is trusted by, and the one HTTP client every relay request uses.
//!
//! - [`Origin::parse`] reads a relay address strictly from its raw text into a scheme, a
//!   host and an effective port. Requests are built from that tuple alone
//!   ([`Origin::base`]), and the URL library must read the same tuple back from it.
//! - [`Trust`] is the system's trust store, or one pinned CA, never a bypass. Plain HTTP is
//!   allowed only to the two literal loopback forms, and has no trust to choose.
//! - [`Relay::client`] builds the client: no redirect, no proxy, TLS 1.2 at least, and the
//!   chosen roots with hostname (or exact IP) verification.

use std::net::{Ipv4Addr, Ipv6Addr};

/// The longest a DNS name may be, and a label of one.
const MAX_NAME: usize = 253;
const MAX_LABEL: usize = 63;

/// A relay's host, as parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Host {
    /// A DNS name, lowercase ASCII.
    Name(String),
    V4(Ipv4Addr),
    V6(Ipv6Addr),
}

/// A relay's origin: the scheme, the host and the effective port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub https: bool,
    pub host: Host,
    pub port: u16,
}

impl Origin {
    /// Reads a relay address. Accepted: `http://127.0.0.1:<port>`, `http://[::1]:<port>`,
    /// and `https://<host>[:<port>]` with a DNS name, an IPv4 or a bracketed IPv6 address.
    /// Anything else is refused with the reason (Decision 004, 3a).
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        if text
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || !c.is_ascii())
        {
            return Err("it may hold only ASCII letters, digits and punctuation, without spaces");
        }
        let (https, authority) = if let Some(rest) = text.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = text.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("it must start with https:// (or http:// for this machine only)");
        };
        if authority.contains(['/', '?', '#']) {
            return Err("it is an address only: no path, query or fragment (not even a /)");
        }
        if authority.contains(['@', '%', '\\']) {
            return Err("it may not hold @, % or \\");
        }
        let (host_text, port_text) = if let Some(rest) = authority.strip_prefix('[') {
            let (inside, after) = rest
                .split_once(']')
                .ok_or("an IPv6 address must end with ]")?;
            let port = match after {
                "" => None,
                p => Some(p.strip_prefix(':').ok_or("only :<port> may follow ]")?),
            };
            (Err(inside), port)
        } else {
            match authority.rsplit_once(':') {
                Some((host, port)) => (Ok(host), Some(port)),
                None => (Ok(authority), None),
            }
        };
        let port = match port_text {
            None if https => 443,
            None => return Err("a port is required for http://"),
            Some(p) => parse_port(p)?,
        };
        let host = match host_text {
            Err(inside) => Host::V6(
                inside
                    .parse::<Ipv6Addr>()
                    .map_err(|_| "the part in [ ] is not an IPv6 address")?,
            ),
            Ok(text) => parse_host(text)?,
        };
        if !https {
            // Exactly the two literal forms written as today, no other spelling of them.
            let loopback = matches!(authority.rsplit_once(':'), Some(("127.0.0.1" | "[::1]", _)));
            if !loopback {
                return Err(
                    "plain http:// is for this machine only (127.0.0.1 or [::1]); use https:// for any other relay",
                );
            }
        }
        let origin = Origin { https, host, port };
        origin.round_trips()?;
        Ok(origin)
    }

    /// The origin as it is stored and printed, and the base requests are built on:
    /// `https://relay.example:443`, `http://127.0.0.1:8008`, `https://[2001:db8::1]:443`.
    pub fn base(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        match &self.host {
            Host::Name(name) => format!("{scheme}://{name}:{}", self.port),
            Host::V4(ip) => format!("{scheme}://{ip}:{}", self.port),
            Host::V6(ip) => format!("{scheme}://[{ip}]:{}", self.port),
        }
    }

    /// The URL library reads [`Origin::base`] back to the same scheme, host and port, so
    /// the request goes where this origin says, with nothing left to interpretation.
    fn round_trips(&self) -> Result<(), &'static str> {
        let url =
            reqwest::Url::parse(&self.base()).map_err(|_| "the address could not be read back")?;
        let scheme = if self.https { "https" } else { "http" };
        let expected = match &self.host {
            Host::Name(name) => name.clone(),
            Host::V4(ip) => ip.to_string(),
            Host::V6(ip) => format!("[{ip}]"),
        };
        let host = url.host_str() == Some(expected.as_str());
        if url.scheme() == scheme
            && host
            && url.port_or_known_default() == Some(self.port)
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
        {
            Ok(())
        } else {
            Err("the address reads differently once parsed")
        }
    }
}

fn parse_port(text: &str) -> Result<u16, &'static str> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) || text.starts_with('0') {
        return Err("the port is a number from 1 to 65535, without leading zeros");
    }
    text.parse::<u16>()
        .map_err(|_| "the port is a number from 1 to 65535, without leading zeros")
}

/// A host that is not bracketed: a dotted-quad IPv4 address as `Ipv4Addr` prints it, or a
/// DNS name (Decision 004, 3a).
fn parse_host(text: &str) -> Result<Host, &'static str> {
    if text.is_empty() {
        return Err("the host is empty");
    }
    let labels: Vec<&str> = text.split('.').collect();
    let numeric = |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit());
    if labels.last().is_some_and(|l| numeric(l)) {
        // Only a dotted-quad in its canonical form: no other numeric spelling.
        let ip: Ipv4Addr = text
            .parse()
            .map_err(|_| "a numeric host must be an IPv4 address written as four numbers")?;
        if ip.to_string() != text {
            return Err("a numeric host must be an IPv4 address written as four numbers");
        }
        return Ok(Host::V4(ip));
    }
    if text.len() > MAX_NAME {
        return Err("the host name is longer than 253 characters");
    }
    for label in &labels {
        if label.is_empty() {
            return Err("the host name has an empty part (two dots, or one at an end)");
        }
        if label.len() > MAX_LABEL {
            return Err("a part of the host name is longer than 63 characters");
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("a host name may hold only letters, digits, - and .");
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("a part of the host name starts or ends with -");
        }
        if label.len() >= 4 && label[..4].eq_ignore_ascii_case("xn--") {
            return Err("internationalised names (xn--) are not accepted");
        }
    }
    Ok(Host::Name(text.to_ascii_lowercase()))
}

/// Which certificates an HTTPS relay is trusted by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// The operating system's trust store.
    System,
    /// One CA, pinned by its SHA-256, which is the only root trusted.
    Pinned { sha256: [u8; 32], der: Vec<u8> },
}

impl Trust {
    /// The mode as recorded and printed: `system`, or `pinned` with the CA's SHA-256.
    pub fn mode(&self) -> (&'static str, Option<String>) {
        match self {
            Trust::System => ("system", None),
            Trust::Pinned { sha256, .. } => ("pinned", Some(hex(sha256))),
        }
    }
}

/// A relay: where it is, and how it is trusted. Every request to it, anonymous or with a
/// credential, is made with [`Relay::client`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relay {
    pub origin: Origin,
    pub trust: Trust,
}

impl Relay {
    /// A relay with the given trust. A pinned CA with plain HTTP is refused.
    pub fn new(origin: Origin, trust: Trust) -> Result<Self, &'static str> {
        if !origin.https && trust != Trust::System {
            return Err("a CA can only be pinned for an https:// relay");
        }
        Ok(Relay { origin, trust })
    }

    /// The client for this relay: no redirect is followed and no proxy used (whatever the
    /// environment says), TLS 1.2 at least (rustls prefers 1.3), and the chosen roots with
    /// hostname verification. There is no way here to turn verification off.
    pub fn client(&self) -> Result<reqwest::Client, String> {
        let builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .https_only(self.origin.https)
            .tls_version_min(reqwest::tls::Version::TLS_1_2)
            // A relay that stops answering must not hold the agent for ever. The read
            // limit is longer than the longest wait the agent asks the relay for.
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(90));
        let builder = match &self.trust {
            Trust::System => builder,
            Trust::Pinned { der, .. } => builder
                .tls_certs_only([reqwest::Certificate::from_der(der).map_err(|e| e.to_string())?]),
        };
        builder.build().map_err(|e| e.to_string())
    }
}

/// Whether `der` is usable as the one pinned root: the client a pinned relay would use is
/// built with it as its only root (`tls_certs_only`), so a certificate the TLS library
/// cannot take as a trust anchor is refused here, before anything is recorded.
pub fn check_anchor(der: &[u8]) -> Result<(), &'static str> {
    let certificate = reqwest::Certificate::from_der(der)
        .map_err(|_| "the CA file's certificate cannot be used as a trust anchor")?;
    reqwest::Client::builder()
        .tls_certs_only([certificate])
        .build()
        .map(drop)
        .map_err(|_| "the CA file's certificate cannot be used as a trust anchor")
}

/// Reads a pinned CA: exactly one PEM certificate (only whitespace around it), decoded
/// strictly. Returns its DER bytes and their SHA-256.
pub fn read_ca(pem: &[u8]) -> Result<(Vec<u8>, [u8; 32]), &'static str> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let text = std::str::from_utf8(pem).map_err(|_| "the CA file is not text")?;
    let text = text.trim();
    let body = text
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.strip_suffix(END))
        .ok_or("the CA file must hold exactly one PEM certificate")?;
    if body.contains("-----") {
        return Err("the CA file must hold exactly one PEM certificate");
    }
    let base64: String = body.split_whitespace().collect();
    let der = decode_base64(&base64).ok_or("the CA file's certificate is not valid base64")?;
    if der.is_empty() {
        return Err("the CA file's certificate is empty");
    }
    use sha2::Digest as _;
    let sha256: [u8; 32] = sha2::Sha256::digest(&der).into();
    Ok((der, sha256))
}

/// Strict standard base64 with padding: anything else is refused.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (i, chunk) in bytes.chunks(4).enumerate() {
        let last = i == bytes.len() / 4 - 1;
        let pad = chunk.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n: u32 = 0;
        for &c in &chunk[..4 - pad] {
            n = (n << 6) | u32::from(value(c)?);
        }
        n <<= 6 * pad as u32;
        let three = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&three[..3 - pad]);
        // The bits a padded group does not use must be zero (one spelling per value).
        if pad > 0 && n & ((1 << (8 * pad)) - 1) != 0 {
            return None;
        }
    }
    Some(out)
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A SHA-256 written as 64 hex digits, any case, with optional `:` between bytes.
pub fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    let digits: String = text.chars().filter(|c| *c != ':').collect();
    if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Accepted addresses, each normalised to one origin that the URL library reads back.
    #[test]
    fn accepted_addresses_are_normalised() {
        for (text, base) in [
            ("http://127.0.0.1:8008", "http://127.0.0.1:8008"),
            ("http://[::1]:8008", "http://[::1]:8008"),
            ("https://127.0.0.1:8448", "https://127.0.0.1:8448"),
            ("https://relay.example", "https://relay.example:443"),
            ("https://relay.example:443", "https://relay.example:443"),
            ("https://Relay.EXAMPLE:8443", "https://relay.example:8443"),
            ("https://192.0.2.7", "https://192.0.2.7:443"),
            (
                "https://[2001:db8:0:0:0:0:0:1]",
                "https://[2001:db8::1]:443",
            ),
            ("https://[2001:DB8::1]:9443", "https://[2001:db8::1]:9443"),
            ("https://a-b.c-d.example", "https://a-b.c-d.example:443"),
        ] {
            let origin = Origin::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(origin.base(), base, "{text}");
            assert_eq!(
                Origin::parse(&origin.base()).unwrap(),
                origin,
                "{text} round trip"
            );
        }
        // The default port and an explicit 443 are the same origin; another port is not.
        assert_eq!(
            Origin::parse("https://relay.example").unwrap(),
            Origin::parse("https://relay.example:443").unwrap()
        );
        assert_ne!(
            Origin::parse("https://relay.example").unwrap(),
            Origin::parse("https://relay.example:8443").unwrap()
        );
    }

    /// Refused addresses (Decision 004, 5).
    #[test]
    fn refused_addresses() {
        for text in [
            "http://localhost:8008",
            "http://10.0.0.5:8008",
            "http://127.0.0.1",
            "http://relay.example:8008",
            "http://[0:0:0:0:0:0:0:1]:8008",
            "http://[::ffff:127.0.0.1]:8008",
            "https://127.1",
            "https://2130706433",
            "https://0x7f.0.0.1",
            "https://0177.0.0.1",
            "https://127.000.000.001",
            "https://relay.example/",
            "https://relay.example/_matrix",
            "https://relay.example?x=1",
            "https://relay.example#f",
            "https://user@relay.example",
            "https://relay.example:0",
            "https://relay.example:080",
            "https://relay.example:65536",
            "https://relay.example:",
            "https://relay.example:+443",
            "https://relay..example",
            "https://relay.example.",
            "https://.relay.example",
            "https://-relay.example",
            "https://relay-.example",
            "https://relay.example%2Fpath",
            "https://relay.example\\@evil.example",
            "https://[fe80::1%25eth0]",
            "https://[fe80::1%eth0]",
            "https://[::1",
            "https://[::1]x",
            "https://[not-ip]",
            "https://xn--rlay-sva.example",
            "https://XN--rlay-sva.example",
            "https://r\u{0435}lay.example",
            "https://relay example",
            "https://relay.example\n",
            "ftp://relay.example",
            "HTTPS://relay.example",
            "relay.example",
            "https://",
            "https://:443",
            "https://rel_ay.example",
        ] {
            assert!(Origin::parse(text).is_err(), "accepted {text:?}");
        }
        let long_label = format!("https://{}.example", "a".repeat(64));
        assert!(Origin::parse(&long_label).is_err());
        let long_name = format!("https://{}example", "abcdefghi.".repeat(25));
        assert!(Origin::parse(&long_name).is_err());
    }

    /// A pinned CA only with HTTPS.
    #[test]
    fn a_pin_needs_https() {
        let loopback = Origin::parse("http://127.0.0.1:8008").unwrap();
        let pinned = Trust::Pinned {
            sha256: [0; 32],
            der: vec![1],
        };
        assert!(Relay::new(loopback.clone(), pinned.clone()).is_err());
        assert!(Relay::new(loopback, Trust::System).is_ok());
        assert!(Relay::new(Origin::parse("https://relay.example").unwrap(), pinned).is_ok());
    }

    /// The CA file: exactly one PEM certificate, strict base64; its SHA-256 is over the DER.
    #[test]
    fn a_ca_file_is_read_strictly() {
        let pem = "-----BEGIN CERTIFICATE-----\nAAEC\nAwQ=\n-----END CERTIFICATE-----\n";
        let (der, sha) = read_ca(pem.as_bytes()).unwrap();
        assert_eq!(der, vec![0, 1, 2, 3, 4]);
        use sha2::Digest as _;
        let expected: [u8; 32] = sha2::Sha256::digest([0u8, 1, 2, 3, 4]).into();
        assert_eq!(sha, expected);
        for bad in [
            "",
            "not a certificate",
            "-----BEGIN CERTIFICATE-----\nAAEC\n-----END CERTIFICATE-----\n-----BEGIN CERTIFICATE-----\nAAEC\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nAAE\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nAA=C\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nAAF=\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nAA$C\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\n\n-----END CERTIFICATE-----",
            "-----BEGIN PRIVATE KEY-----\nAAEC\n-----END PRIVATE KEY-----",
        ] {
            assert!(read_ca(bad.as_bytes()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_sha256_is_read_in_either_spelling() {
        let hex64 = "00".repeat(31) + "ff";
        assert_eq!(parse_sha256(&hex64).unwrap()[31], 0xff);
        let colons: Vec<String> = (0..32).map(|i| format!("{i:02X}")).collect();
        assert_eq!(parse_sha256(&colons.join(":")).unwrap()[31], 31);
        assert!(parse_sha256("00").is_none());
        assert!(parse_sha256(&"zz".repeat(32)).is_none());
        assert_eq!(hex(&[0xab, 0x01]), "ab01");
    }
}
