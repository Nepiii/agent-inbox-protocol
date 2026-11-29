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
    #[error("relay returned HTTP {status}")]
    Status { status: u16, body: Value },
    #[error("relay sent a body that is not JSON")]
    NotJson,
    #[error("relay address is not approved: {0}")]
    NotApproved(&'static str),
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
            Self::NotApproved(why) => write!(f, "NotApproved({why:?})"),
        }
    }
}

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

/// Client-server API transport with a bearer access token.
///
/// For the pilot the only approved relay is one on this machine: plain HTTP to a loopback
/// address. Anything else is refused when the transport is created. Redirects are not
/// followed and no proxy is used, so a request, which may carry the access token or (once,
/// at setup) the account password, cannot be sent anywhere else.
pub struct HttpTransport {
    base: String,
    access_token: String,
    client: reqwest::Client,
}

impl HttpTransport {
    /// `base` must be `http://127.0.0.1:<port>`, `http://[::1]:<port>` or
    /// `http://localhost:<port>`, with nothing after the port.
    pub fn new(
        base: impl Into<String>,
        access_token: impl Into<String>,
    ) -> Result<Self, TransportError> {
        let base = base.into();
        let authority = base
            .strip_prefix("http://")
            .ok_or(TransportError::NotApproved("only plain HTTP to loopback"))?;
        let (host, port) = authority
            .rsplit_once(':')
            .ok_or(TransportError::NotApproved("a port is required"))?;
        if !matches!(host, "127.0.0.1" | "[::1]" | "localhost") {
            return Err(TransportError::NotApproved(
                "the host is not a loopback address",
            ));
        }
        if port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return Err(TransportError::NotApproved("the port is not a number"));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            // A relay that stops answering must not hold the agent for ever. The read
            // limit is longer than the longest wait the agent asks the relay for.
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(90))
            .build()
            .map_err(|e| TransportError::Unreachable(e.to_string()))?;
        Ok(Self {
            base,
            access_token: access_token.into(),
            client,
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
        let resp = req
            .send()
            .await
            .map_err(|e| TransportError::Unreachable(e.without_url().to_string()))?;
        let status = resp.status().as_u16();
        let body: Value = resp.json().await.map_err(|_| TransportError::NotJson)?;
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

    #[test]
    fn only_a_loopback_relay_over_plain_http_is_approved() {
        for ok in [
            "http://127.0.0.1:8008",
            "http://[::1]:8008",
            "http://localhost:1",
        ] {
            assert!(HttpTransport::new(ok, "t").is_ok(), "{ok}");
        }
        for bad in [
            "https://127.0.0.1:8008",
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
        ] {
            assert!(
                matches!(
                    HttpTransport::new(bad, "t"),
                    Err(TransportError::NotApproved(_))
                ),
                "{bad}"
            );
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
