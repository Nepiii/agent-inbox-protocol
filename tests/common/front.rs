//! A rewriting front for the tests (Decision 009, 2b): a loopback HTTP listener that
//! forwards every request to the test relay, and can alter one kind of answer on the way
//! back or answer in the relay's place. It stands in for a relay whose account changes
//! between two of the program's checks, which the real relay cannot be made to do at an
//! exact moment. It runs on threads of the test process: nothing outlives the test binary.
//! Synthetic accounts only.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{json, Value};

/// What the front changes. The default changes nothing: every answer is the relay's.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rule {
    /// From the n-th answer to `GET .../devices` on (counting from 1), one more device is
    /// listed: a device that appears on the account.
    pub device_appears_from: Option<usize>,
    /// From the n-th answer to `POST .../keys/query` on, well-formed cross-signing keys are
    /// shown for the account asked about: an identity that appears on the account.
    pub identity_appears_from: Option<usize>,
    /// The login answer names another user; its device and token are the relay's.
    pub login_names_another_user: bool,
    /// The login answer names the same user name on another server.
    pub login_names_another_server: bool,
    /// After the n-th answer to `GET .../devices`, the next answer to `POST .../keys/query`
    /// files another encryption key under each device of the account asked about: keys
    /// that are not the device's own. (The program's account check asks for the device
    /// list and then the keys; nothing else asks for the device list.)
    pub own_keys_replaced_after_device_list: Option<usize>,
    /// The upload of the identity reaches the relay, which takes it, and the answer is
    /// lost: the program gets HTTP 500 instead.
    pub identity_upload_answer_lost: bool,
    /// Requests whose path contains this get HTTP 500, and never reach the relay.
    pub fail: Option<&'static str>,
    /// The first upload of the identity is answered with a request for the account's
    /// password (HTTP 401 with a session), as some servers do, and does not reach the
    /// relay; the retry does.
    pub asks_password_for_identity: bool,
    /// How long the front waits before it passes a login on: a slow opening.
    pub login_takes: Option<Duration>,
}

/// The front: its address, and what it saw.
pub struct Front {
    pub base: String,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Front {
    /// Starts a front for the relay at `upstream` (`http://127.0.0.1:<port>`).
    pub fn start(upstream: &str, rule: Rule) -> Self {
        let upstream = upstream
            .strip_prefix("http://")
            .expect("the test relay is plain HTTP on loopback")
            .trim_end_matches('/')
            .to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let counts = Arc::new(Mutex::new(Counts::default()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let (upstream, log, counts) = (upstream.clone(), log.clone(), counts.clone());
                std::thread::spawn(move || {
                    // A connection that breaks is the client's to report.
                    let _ = serve(stream, &upstream, rule, &log, &counts);
                });
            }
        });
        Front {
            base: format!("http://127.0.0.1:{port}"),
            seen,
        }
    }

    /// Every request so far, as `METHOD path -> status`, in the order answered.
    pub fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    /// How many requests so far had a path containing `fragment`.
    pub fn count(&self, fragment: &str) -> usize {
        self.seen()
            .iter()
            .filter(|line| line.contains(fragment))
            .count()
    }
}

/// How many of each kind of request the front has answered.
#[derive(Default)]
struct Counts {
    devices: usize,
    keys_queries: usize,
    identity_uploads: usize,
    /// The next keys answer is the one after the device list that the rule names.
    replace_keys_next: bool,
}

/// One request: its method, path, the headers the relay needs, and its body.
struct Request {
    method: String,
    path: String,
    content_type: Option<String>,
    authorization: Option<String>,
    body: Vec<u8>,
}

fn read_head(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

fn read_request(stream: &mut TcpStream) -> std::io::Result<Request> {
    let head = read_head(stream)?;
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let (method, path) = (
        line.next().unwrap_or_default().to_owned(),
        line.next().unwrap_or_default().to_owned(),
    );
    let length: usize = header(&head, "content-length")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body)?;
    Ok(Request {
        method,
        path,
        content_type: header(&head, "content-type"),
        authorization: header(&head, "authorization"),
        body,
    })
}

/// Sends the request to the relay on a connection of its own, and reads the whole answer.
fn forward(upstream: &str, request: &Request) -> std::io::Result<(u16, Vec<u8>)> {
    let mut relay = TcpStream::connect(upstream)?;
    relay.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: {upstream}\r\nConnection: close\r\nContent-Length: {}\r\n",
        request.method,
        request.path,
        request.body.len()
    );
    for (name, value) in [
        ("Content-Type", &request.content_type),
        ("Authorization", &request.authorization),
    ] {
        if let Some(value) = value {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    relay.write_all(head.as_bytes())?;
    relay.write_all(&request.body)?;
    let mut answer = Vec::new();
    relay.read_to_end(&mut answer)?;
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(std::io::ErrorKind::InvalidData)?;
    let head = String::from_utf8_lossy(&answer[..split]).into_owned();
    let status: u16 = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or(std::io::ErrorKind::InvalidData)?;
    let body = answer[split + 4..].to_vec();
    let chunked = header(&format!("{head}\r\n"), "transfer-encoding")
        .is_some_and(|v| v.eq_ignore_ascii_case("chunked"));
    Ok((status, if chunked { unchunk(&body) } else { body }))
}

/// A chunked body, joined.
fn unchunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&rest[..end])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok())
            .unwrap_or(0);
        rest = &rest[end + 2..];
        if size == 0 || rest.len() < size {
            break;
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..).unwrap_or_default();
    }
    out
}

/// A well-formed cross-signing key of `user`, with a public key that is a valid one (the
/// curve's base point) and belongs to nobody.
fn cross_signing_key(user: &str, usage: &str) -> Value {
    const KEY: &str = "WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    json!({ "user_id": user, "usage": [usage], "keys": { format!("ed25519:{KEY}"): KEY } })
}

fn serve(
    mut stream: TcpStream,
    upstream: &str,
    rule: Rule,
    log: &Mutex<Vec<String>>,
    counts: &Mutex<Counts>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    let request = read_request(&mut stream)?;
    let is = |method: &str, end: &str| request.method == method && request.path.ends_with(end);
    let synthetic = |status: u16, body: Value| (status, body.to_string().into_bytes());
    let first_identity_upload = is("POST", "/keys/device_signing/upload") && {
        let mut counts = counts.lock().unwrap();
        counts.identity_uploads += 1;
        counts.identity_uploads == 1
    };
    if let Some(wait) = rule
        .login_takes
        .filter(|_| request.path.ends_with("/login"))
    {
        std::thread::sleep(wait);
    }
    let (status, body) = if rule.fail.is_some_and(|f| request.path.contains(f)) {
        synthetic(
            500,
            json!({ "errcode": "M_UNKNOWN", "error": "synthetic failure" }),
        )
    } else if rule.asks_password_for_identity && first_identity_upload {
        synthetic(
            401,
            json!({ "flows": [{ "stages": ["m.login.password"] }], "params": {}, "session": "synthetic-session" }),
        )
    } else {
        let (status, body) = forward(upstream, &request)?;
        let mut answer: Option<Value> = serde_json::from_slice(&body).ok();
        if let (200, Some(answer)) = (status, answer.as_mut()) {
            let mut counts = counts.lock().unwrap();
            if is("GET", "/_matrix/client/v3/devices") {
                counts.devices += 1;
                if rule
                    .device_appears_from
                    .is_some_and(|from| counts.devices >= from)
                {
                    if let Some(list) = answer["devices"].as_array_mut() {
                        list.push(json!({ "device_id": "APPEARED" }));
                    }
                }
                counts.replace_keys_next =
                    rule.own_keys_replaced_after_device_list == Some(counts.devices);
            }
            if is("POST", "/keys/query") {
                counts.keys_queries += 1;
                let asked: Option<Value> = serde_json::from_slice(&request.body).ok();
                let user = asked
                    .as_ref()
                    .and_then(|a| a["device_keys"].as_object())
                    .and_then(|users| users.keys().next().cloned());
                let appears = rule
                    .identity_appears_from
                    .is_some_and(|from| counts.keys_queries >= from);
                if let (true, Some(user)) = (appears, &user) {
                    for (section, usage) in [
                        ("master_keys", "master"),
                        ("self_signing_keys", "self_signing"),
                        ("user_signing_keys", "user_signing"),
                    ] {
                        answer[section] = json!({ user.as_str(): cross_signing_key(user, usage) });
                    }
                }
                if let (true, Some(user)) = (std::mem::take(&mut counts.replace_keys_next), &user) {
                    // Any 32 bytes are a valid key of this kind; these are nobody's.
                    const OTHER_KEY: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI";
                    if let Some(devices) = answer["device_keys"][user.as_str()].as_object_mut() {
                        for (device, entry) in devices {
                            entry["keys"][format!("curve25519:{device}")] = json!(OTHER_KEY);
                        }
                    }
                }
            }
            if rule.login_names_another_user && is("POST", "/login") {
                let server = answer["user_id"]
                    .as_str()
                    .and_then(|id| id.split_once(':'))
                    .map(|(_, server)| server.to_owned())
                    .unwrap_or_default();
                answer["user_id"] = json!(format!("@someone-else:{server}"));
            }
            if rule.login_names_another_server && is("POST", "/login") {
                let name = answer["user_id"]
                    .as_str()
                    .and_then(|id| id.split_once(':'))
                    .map(|(name, _)| name.to_owned())
                    .unwrap_or_default();
                answer["user_id"] = json!(format!("{name}:another-server.test"));
            }
        }
        let body = match answer {
            Some(answer) => answer.to_string().into_bytes(),
            None => body,
        };
        if rule.identity_upload_answer_lost && is("POST", "/keys/device_signing/upload") {
            synthetic(
                500,
                json!({ "errcode": "M_UNKNOWN", "error": "synthetic lost answer" }),
            )
        } else {
            (status, body)
        }
    };
    log.lock()
        .unwrap()
        .push(format!("{} {} -> {status}", request.method, request.path));
    stream.write_all(
        format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    )?;
    stream.write_all(&body)
}
