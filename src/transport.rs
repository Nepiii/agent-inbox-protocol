//! The relay as the agent sees it: authenticated JSON calls to a Matrix homeserver.
//!
//! Everything the relay can observe passes through [`Transport::call`], so a test can
//! wrap a transport to record or alter traffic and thereby act as a hostile relay.

use std::future::Future;

use serde_json::Value;

#[derive(thiserror::Error)]
pub enum TransportError {
    #[error("relay unreachable: {0}")]
    Unreachable(String),
    /// A status that is not a success, with the answer's JSON body. A 403 whose body is not
    /// JSON is this too, with a null body: see `HttpTransport::call`.
    #[error("relay returned HTTP {status}")]
    Status { status: u16, body: Value },
    #[error("relay sent a body that is not JSON")]
    NotJson,
    #[error("relay sent a response larger than {MAX_RESPONSE_BYTES} bytes")]
    TooLarge,
    #[error("relay address is not approved: {0}")]
    NotApproved(&'static str),
    /// The relay address itself is refused by the origin grammar (Decision 004).
    #[error("the relay address is not accepted: {0}")]
    AddressRefused(&'static str),
}

/// Response bodies can carry session identifiers and other relay data, so they are
/// never printed: `Debug` shows the status only.
impl std::fmt::Debug for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(why) => write!(f, "Unreachable({why:?})"),
            Self::Status { status, .. } => {
                write!(f, "Status {{ status: {status}, body: <withheld> }}")
            }
            Self::NotJson => f.write_str("NotJson"),
            Self::TooLarge => f.write_str("TooLarge"),
            Self::NotApproved(why) => write!(f, "NotApproved({why:?})"),
            Self::AddressRefused(why) => write!(f, "AddressRefused({why:?})"),
        }
    }
}

/// The most bytes of one relay response body the agent buffers for JSON parsing, for
/// success and error statuses alike. A body declared longer is refused at once, and a
/// streamed one as soon as the piece that crosses the limit arrives (that piece has been
/// read by the HTTP client, but is not kept), as [`TransportError::TooLarge`] and before
/// any JSON is parsed. This bounds what is buffered for parsing, not the bytes read from
/// the connection or the HTTP client's own buffers. Normal responses are far smaller:
/// across the test suites
/// (3,338 calls, 2026-12-05) the largest was a `/sync` of about 12 KB, and a Matrix
/// event is at most 64 KiB.
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// How long the HTTP exchange of one relay call (sending the request and receiving the
/// response) may take before it is given up on, if it has not already ended; the
/// existing connect and idle-read timeouts can end it earlier. Preparing the request and
/// parsing the JSON afterwards are not part of it. It is longer than the longest wait the
/// agent asks the relay for (a `/sync` waits at most 60 seconds), so only a relay that
/// stops answering, or answers too slowly, reaches it; the call then fails as
/// [`TransportError::Unreachable`].
pub const REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

/// HTTP method subset the client uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
}

pub trait Transport: Send + Sync {
    /// Performs one client-server API call. `path` starts with `/_matrix/` and includes
    /// any query string. Returns the JSON body of a 2xx response.
    fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> impl Future<Output = Result<Value, TransportError>> + Send;
}

/// Client-server API transport with a bearer access token, to one relay origin.
///
/// The relay is an origin and a trust mode ([`crate::relay`], Decision 004): plain HTTP to
/// a literal loopback address, or HTTPS verified against the system's trust store or a
/// pinned CA. Requests are built from the parsed origin alone. Redirects are not followed
/// and no proxy is used, so a request, which may carry the access token or (once, at
/// login) the account password, cannot be sent anywhere else.
pub struct HttpTransport {
    base: String,
    access_token: String,
    client: reqwest::Client,
    deadline: std::time::Duration,
}

impl HttpTransport {
    /// A transport to the relay at `base`, read by [`crate::relay::Origin::parse`], in the
    /// system trust mode. A relay with a pinned CA is reached with [`HttpTransport::for_relay`].
    pub fn new(
        base: impl Into<String>,
        access_token: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let origin =
            crate::relay::Origin::parse(&base.into()).map_err(TransportError::AddressRefused)?;
        let relay = crate::relay::Relay::new(origin, crate::relay::Trust::System)
            .map_err(TransportError::NotApproved)?;
        Self::for_relay(&relay, access_token)
    }

    /// A transport to `relay`, with its origin and its trust.
    pub fn for_relay(
        relay: &crate::relay::Relay,
        access_token: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let client = relay.client().map_err(TransportError::Unreachable)?;
        Ok(Self {
            base: relay.origin.base(),
            access_token: access_token.into(),
            client,
            deadline: REQUEST_DEADLINE,
        })
    }
}

impl Transport for HttpTransport {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        // Only client-server API paths, and nothing that could re-target the request.
        if !path.starts_with("/_matrix/client/")
            || path.contains("://")
            || path.contains('@')
            || path.contains("..")
        {
            return Err(TransportError::NotApproved("not a client-server API path"));
        }
        let url = format!("{}{}", self.base, path);
        let mut req = match method {
            Method::Get => self.client.get(url),
            Method::Post => self.client.post(url),
            Method::Put => self.client.put(url),
        };
        if !self.access_token.is_empty() {
            req = req.bearer_auth(&self.access_token);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let unreachable =
            |e: reqwest::Error| TransportError::Unreachable(e.without_url().to_string());
        // The HTTP exchange, response body included, within the deadline; the body is
        // buffered piece by piece and refused as soon as a piece would pass the limit.
        let exchange = async {
            let mut resp = req.send().await.map_err(unreachable)?;
            let status = resp.status().as_u16();
            if resp
                .content_length()
                .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
            {
                return Err(TransportError::TooLarge);
            }
            let mut bytes = Vec::new();
            while let Some(piece) = resp.chunk().await.map_err(unreachable)? {
                if piece.len() > MAX_RESPONSE_BYTES - bytes.len() {
                    return Err(TransportError::TooLarge);
                }
                bytes.extend_from_slice(&piece);
            }
            Ok((status, bytes))
        };
        let (status, bytes) = tokio::time::timeout(self.deadline, exchange)
            .await
            .map_err(|_| {
                TransportError::Unreachable("the relay did not answer in time".to_owned())
            })??;
        // Not JSON, or JSON with a repeated key (protocol 5.1 L4).
        let Some(body) = crate::envelope::strict_json(&bytes) else {
            // A refusal of access is that refusal whatever its body. A front before the
            // relay answers an address it does not serve with a 403 of its own, with no body
            // or with a page (Decision 009, 2c: a 403 says that access was refused, not
            // why). Nothing of such a body is kept. Any other answer that is not JSON is
            // not a relay's.
            return Err(if status == 403 {
                TransportError::Status {
                    status,
                    body: Value::Null,
                }
            } else {
                TransportError::NotJson
            });
        };
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(TransportError::Status { status, body })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    /// A relay on a loopback port that answers one request with `answer`, run on its own
    /// thread after the request's head has been read. Returns the transport to it, with
    /// `deadline` as its per-call limit, and the thread (which returns how many bytes it
    /// wrote before the connection ended or `answer` returned).
    fn relay(
        deadline: std::time::Duration,
        answer: impl FnOnce(&mut std::net::TcpStream) -> u64 + Send + 'static,
    ) -> (HttpTransport, std::thread::JoinHandle<u64>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                if stream.read(&mut byte).unwrap_or(0) == 0 {
                    return 0;
                }
                head.push(byte[0]);
            }
            answer(&mut stream)
        });
        let mut transport = HttpTransport::new(format!("http://127.0.0.1:{port}"), "t").unwrap();
        transport.deadline = deadline;
        (transport, thread)
    }

    const SYNC: &str = "/_matrix/client/v3/sync";
    const LONG: std::time::Duration = std::time::Duration::from_secs(60);

    /// Writes a chunked response head, then pieces of `piece` until the reader goes away
    /// (or `limit` bytes of body are written); returns the body bytes written.
    fn chunked(stream: &mut std::net::TcpStream, status: &str, piece: &[u8], limit: u64) -> u64 {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"
        );
        if stream.write_all(head.as_bytes()).is_err() {
            return 0;
        }
        let mut written = 0;
        while written < limit {
            let chunk = [format!("{:x}\r\n", piece.len()).as_bytes(), piece, b"\r\n"].concat();
            if stream.write_all(&chunk).is_err() {
                break;
            }
            written += piece.len() as u64;
        }
        written
    }

    /// At most MAX_RESPONSE_BYTES of one response body are buffered for parsing, for any
    /// status: a larger body is refused once the piece that crosses the limit arrives (or
    /// at once, when its declared length is larger), before any JSON is parsed. A body of
    /// exactly the limit is buffered and parsed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_response_body_is_read_only_up_to_the_limit() {
        let max = MAX_RESPONSE_BYTES as u64;
        // Declared too long, and then nothing sent: refused on the declaration.
        let (transport, relay_thread) = relay(LONG, move |s| {
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", max + 1);
            let _ = s.write_all(head.as_bytes());
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
            0
        });
        let started = std::time::Instant::now();
        assert!(matches!(
            transport.call(Method::Get, SYNC, None).await,
            Err(TransportError::TooLarge)
        ));
        assert!(started.elapsed() < LONG / 2);
        drop(transport);
        relay_thread.join().unwrap();

        // A body without end, as a success and as an error: refused once past the limit.
        // The relay can write no more than the limit plus what the connection buffers (a
        // few MiB on loopback; the bound here is loose, as buffer sizes vary by system).
        for status in ["200 OK", "500 Internal Server Error"] {
            let (transport, relay_thread) = relay(LONG, move |s| {
                chunked(s, status, &[b' '; 64 * 1024], u64::MAX)
            });
            assert!(
                matches!(
                    transport.call(Method::Get, SYNC, None).await,
                    Err(TransportError::TooLarge)
                ),
                "{status}"
            );
            drop(transport);
            let written = relay_thread.join().unwrap();
            assert!(
                written > max && written < 8 * max,
                "{status}: {written} bytes written"
            );
        }

        // Exactly the limit, in pieces: read and parsed.
        let (transport, relay_thread) = relay(LONG, move |s| {
            let mut body = vec![b' '; MAX_RESPONSE_BYTES];
            body[..2].copy_from_slice(b"{}");
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
            if s.write_all(head.as_bytes()).is_err() {
                return 0;
            }
            let mut written = 0;
            for piece in body.chunks(64 * 1024) {
                written += chunked_piece(s, piece);
            }
            let _ = s.write_all(b"0\r\n\r\n");
            written
        });
        assert_eq!(
            transport.call(Method::Get, SYNC, None).await.unwrap(),
            serde_json::json!({})
        );
        assert_eq!(relay_thread.join().unwrap(), max);
    }

    fn chunked_piece(stream: &mut std::net::TcpStream, piece: &[u8]) -> u64 {
        let chunk = [format!("{:x}\r\n", piece.len()).as_bytes(), piece, b"\r\n"].concat();
        if stream.write_all(&chunk).is_err() {
            return 0;
        }
        piece.len() as u64
    }

    /// A relay that stops answering, or answers too slowly to finish within the deadline,
    /// is given up on at the deadline, whatever it still sends: as unreachable. The
    /// trickling body stays far under the size limit, so this is the deadline, not the
    /// size refusal.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_ends_at_its_deadline() {
        let deadline = std::time::Duration::from_secs(1);
        // No answer at all.
        let (transport, relay_thread) = relay(deadline, |s| {
            let mut rest = Vec::new();
            let _ = s.read_to_end(&mut rest);
            0
        });
        let started = std::time::Instant::now();
        assert!(matches!(
            transport.call(Method::Get, SYNC, None).await,
            Err(TransportError::Unreachable(_))
        ));
        assert!(started.elapsed() >= deadline && started.elapsed() < LONG / 2);
        drop(transport);
        relay_thread.join().unwrap();

        // A byte at a time, each well within the read timeout, for ever.
        let (transport, relay_thread) = relay(deadline, |s| {
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
            if s.write_all(head.as_bytes()).is_err() {
                return 0;
            }
            let mut written = 0;
            while s.write_all(b"1\r\n \r\n").is_ok() {
                written += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            written
        });
        let started = std::time::Instant::now();
        assert!(matches!(
            transport.call(Method::Get, SYNC, None).await,
            Err(TransportError::Unreachable(_))
        ));
        assert!(started.elapsed() >= deadline && started.elapsed() < LONG / 2);
        drop(transport);
        relay_thread.join().unwrap();
    }

    /// A refusal of access (HTTP 403) is that refusal whatever its body: a front before the
    /// relay answers an address it does not serve with no body, or with a page, and that is
    /// still `Status` 403, with nothing kept of the body. A relay's own 403 keeps its JSON
    /// body, as before. Every other status with a body that is not JSON stays `NotJson`:
    /// that is not a relay's answer.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refusal_of_access_is_that_whatever_its_body() {
        const PAGE: &str = "<html><body><h1>403 Forbidden</h1></body></html>";
        for (head, kind, body, expect) in [
            ("403 Forbidden", "text/plain", "", "refused"),
            ("403 Forbidden", "text/html", PAGE, "refused"),
            ("403 Forbidden", "application/json", "not json", "refused"),
            // JSON with a repeated key is not JSON here (protocol 5.1 L4): nothing of it is kept.
            (
                "403 Forbidden",
                "application/json",
                r#"{"errcode":"M_FORBIDDEN","errcode":"M_UNKNOWN"}"#,
                "refused",
            ),
            (
                "403 Forbidden",
                "application/json",
                r#"{"errcode":"M_FORBIDDEN"}"#,
                "relay's own",
            ),
            ("404 Not Found", "text/html", PAGE, "notjson"),
            ("401 Unauthorized", "text/plain", "", "notjson"),
            (
                "429 Too Many Requests",
                "text/plain",
                "slow down",
                "notjson",
            ),
            ("500 Internal Server Error", "text/plain", "", "notjson"),
            ("502 Bad Gateway", "text/html", PAGE, "notjson"),
            ("200 OK", "text/plain", "", "notjson"),
            ("200 OK", "text/html", PAGE, "notjson"),
        ] {
            let (transport, relay_thread) = relay(LONG, move |s| {
                let answer = format!(
                    "HTTP/1.1 {head}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(answer.as_bytes());
                body.len() as u64
            });
            let result = transport.call(Method::Get, SYNC, None).await;
            let case = format!("{head}, {kind}, {} bytes", body.len());
            match expect {
                "refused" => assert!(
                    matches!(
                        result,
                        Err(TransportError::Status { status: 403, ref body }) if body.is_null()
                    ),
                    "{case}: {result:?}"
                ),
                "relay's own" => assert!(
                    matches!(
                        result,
                        Err(TransportError::Status { status: 403, ref body }) if body["errcode"] == "M_FORBIDDEN"
                    ),
                    "{case}: {result:?}"
                ),
                _ => assert!(
                    matches!(result, Err(TransportError::NotJson)),
                    "{case}: {result:?}"
                ),
            }
            relay_thread.join().unwrap();
        }
    }

    /// Within the limits nothing changes: a 2xx JSON body is the result, another status is
    /// `Status` with its JSON body, and a body that is not JSON is `NotJson`.
    #[tokio::test(flavor = "multi_thread")]
    async fn answers_within_the_limits_are_as_before() {
        for (head, body, expect) in [
            ("200 OK", r#"{"next_batch":"s1"}"#, "ok"),
            ("404 Not Found", r#"{"errcode":"M_NOT_FOUND"}"#, "status"),
            ("200 OK", "not json", "notjson"),
            (
                "200 OK",
                r#"{"next_batch":"s1","next_batch":"s2"}"#,
                "notjson",
            ),
        ] {
            let (transport, relay_thread) = relay(LONG, move |s| {
                let answer = format!(
                    "HTTP/1.1 {head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(answer.as_bytes());
                body.len() as u64
            });
            let result = transport.call(Method::Get, SYNC, None).await;
            match expect {
                "ok" => assert_eq!(result.unwrap(), serde_json::json!({ "next_batch": "s1" })),
                "status" => assert!(matches!(
                    result,
                    Err(TransportError::Status { status: 404, ref body }) if body["errcode"] == "M_NOT_FOUND"
                )),
                _ => assert!(matches!(result, Err(TransportError::NotJson))),
            }
            relay_thread.join().unwrap();
        }
    }

    /// Plain HTTP only to the two literal loopback forms; HTTPS to a parsed origin
    /// (Decision 004; the full grammar is tested in `relay`).
    #[test]
    fn plain_http_only_to_loopback_and_https_to_an_origin() {
        for ok in [
            "http://127.0.0.1:8008",
            "http://[::1]:8008",
            "https://127.0.0.1:8008",
            "https://relay.example",
        ] {
            assert!(HttpTransport::new(ok, "t").is_ok(), "{ok}");
        }
        for bad in [
            "http://relay.example:8008",
            "http://127.0.0.1",
            "http://127.0.0.1:8008/",
            "http://127.0.0.1:8008/x",
            "http://127.0.0.1:8008@relay.example:80",
            "http://user@127.0.0.1:8008",
            "http://127.0.0.1.relay.example:8008",
            "http://10.0.0.1:8008",
            "http://0.0.0.0:8008",
            "http://127.0.0.1:99999",
            "ftp://127.0.0.1:21",
            "",
            // Names, even ones that usually mean this machine: a name is resolved by the
            // system when connecting, so the address would not be fixed by this check.
            "http://localhost:8008",
            "http://LOCALHOST:8008",
            "http://localhost.:8008",
            "http://ip6-localhost:8008",
            "http://127.0.0.1.nip.io:8008",
            // Other spellings of a loopback address, which some parsers resolve or widen.
            "http://127.1:8008",
            "http://127.0.0.2:8008",
            "http://2130706433:8008",
            "http://0x7f.0.0.1:8008",
            "http://[::ffff:127.0.0.1]:8008",
            "http://[0:0:0:0:0:0:0:1]:8008",
            "http://[::1%lo]:8008",
        ] {
            assert!(
                matches!(
                    HttpTransport::new(bad, "t"),
                    Err(TransportError::AddressRefused(_))
                ),
                "{bad}"
            );
        }
    }

    /// Every host that is approved is a literal loopback address, so the HTTP connector
    /// (hyper-util, as locked) connects to it as written and resolves no name: it only
    /// asks the system's resolver for a host that does not parse as an IP address.
    #[test]
    fn every_approved_host_is_a_literal_loopback_address() {
        for ok in ["http://127.0.0.1:8008", "http://[::1]:8008"] {
            assert!(HttpTransport::new(ok, "t").is_ok(), "{ok}");
            let authority = ok.strip_prefix("http://").unwrap();
            let (host, _) = authority.rsplit_once(':').unwrap();
            let literal = host.trim_start_matches('[').trim_end_matches(']');
            let ip: std::net::IpAddr = literal
                .parse()
                .unwrap_or_else(|_| panic!("{host} is not an IP literal"));
            assert!(ip.is_loopback(), "{ip}");
        }
    }

    #[tokio::test]
    async fn paths_outside_the_client_api_are_refused_before_any_request() {
        let transport = HttpTransport::new("http://127.0.0.1:9", "t").unwrap();
        for bad in [
            "/other",
            "//relay.example/_matrix/client/v3/sync",
            "/_matrix/client/../admin",
            "/_matrix/client/v3/x?u=http://a",
        ] {
            assert!(
                matches!(
                    transport.call(Method::Get, bad, None).await,
                    Err(TransportError::NotApproved(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn debug_output_withholds_response_bodies() {
        let e = TransportError::Status {
            status: 401,
            body: serde_json::json!({ "session": "synthetic-session-value" }),
        };
        let shown = format!("{e:?} {e}");
        assert!(!shown.contains("synthetic-session-value"), "{shown}");
        assert!(shown.contains("401"));
    }
}
