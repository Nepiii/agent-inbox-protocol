//! The relay as the agent sees it: authenticated JSON calls to a Matrix homeserver.
//!
//! Everything the relay can observe passes through [`Transport::call`], so a test can
//! wrap a transport to record or alter traffic and thereby act as a hostile relay.

use std::future::Future;

use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("relay unreachable: {0}")]
    Unreachable(String),
    #[error("relay returned HTTP {status}")]
    Status { status: u16, body: Value },
    #[error("relay sent a body that is not JSON")]
    NotJson,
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

/// Plain client-server API transport with a bearer access token.
pub struct HttpTransport {
    base: String,
    access_token: String,
    client: reqwest::Client,
}

impl HttpTransport {
    /// `base` is the homeserver URL without a trailing slash.
    pub fn new(base: impl Into<String>, access_token: impl Into<String>) -> Self {
        Self {
            base: base.into(),
            access_token: access_token.into(),
            client: reqwest::Client::new(),
        }
    }
}

impl Transport for HttpTransport {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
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
