//! The agent endpoint over a real Unix socket (agent requester section 4): the directory
//! checks of AR2, the credential check of AR3 on both sides, one session per connection
//! (AR6), and failing closed when the owner loop is gone (AR5). The owner loop is played
//! by a thread that answers calls. Synthetic values only. Runs on Linux and macOS.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
    sync::atomic::Ordering,
};

use agent_inbox::{
    endpoint::{peer_uid, Endpoint, MAX_SOCKET_PATH, SOCKET_NAME},
    owner::{AgentCall, AgentReply, AgentRequest},
    requester::AnswerStatus,
};
use serde_json::{json, Value};

#[path = "support/bridge.rs"]
mod bridge_support;
#[path = "support/spawn_guard.rs"]
mod spawn_guard;

fn me() -> u32 {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The next call to the owner loop, waiting at most `within`.
fn recv_within(
    calls: &mut tokio::sync::mpsc::UnboundedReceiver<AgentCall>,
    within: std::time::Duration,
) -> Option<AgentCall> {
    let until = std::time::Instant::now() + within;
    loop {
        match calls.try_recv() {
            Ok(call) => return Some(call),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return None,
            Err(_) if std::time::Instant::now() >= until => return None,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    }
}

const BOUND: std::time::Duration = std::time::Duration::from_secs(10);
const QUIET: std::time::Duration = std::time::Duration::from_millis(300);

fn dir(name: &str) -> PathBuf {
    // Short: a socket path has at most 107 bytes (103 on macOS), and CI checkouts are deep. The name
    // only labels the directory for whoever looks at it.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let label: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(4)
        .collect();
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("e{n}{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    base.join("a")
}

struct Client {
    out: UnixStream,
    lines: BufReader<UnixStream>,
}

impl Client {
    fn connect(endpoint: &Endpoint) -> Client {
        let stream = UnixStream::connect(endpoint.socket()).unwrap();
        // The bridge's half of AR3: the process it reached runs as the expected owner.
        assert_eq!(peer_uid(&stream).unwrap(), me());
        Client {
            out: stream.try_clone().unwrap(),
            lines: BufReader::new(stream),
        }
    }
    fn send(&mut self, line: &str) -> Value {
        self.out.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        self.lines.read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }
}

/// Plays the owner loop: answers every call with a fixed reply, and records what came.
fn owner_thread(
    mut calls: tokio::sync::mpsc::UnboundedReceiver<AgentCall>,
) -> std::thread::JoinHandle<Vec<String>> {
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        while let Some(call) = calls.blocking_recv() {
            let what = match &call.request {
                AgentRequest::Opened(flag) => {
                    assert!(flag.load(Ordering::SeqCst));
                    "opened"
                }
                AgentRequest::Ended => "ended",
                AgentRequest::Grants => "grants",
                AgentRequest::Ask { .. } => "ask",
                AgentRequest::Answer { .. } => "answer",
                AgentRequest::Delivered { .. } => "delivered",
                AgentRequest::Undelivered { .. } => "undelivered",
            };
            seen.push(format!("{what}:{}:{}", call.session, call.caller_uid));
            if let Some(reply) = call.reply {
                let _ = reply.send(match what {
                    "grants" => AgentReply::Grants(vec![]),
                    _ => AgentReply::Answer(AnswerStatus::Pending),
                });
            }
            if seen.iter().filter(|s| s.starts_with("ended")).count() == 2 {
                break;
            }
        }
        seen
    })
}

#[test]
fn one_session_per_connection_and_results_carry_isolation() {
    let dir = dir("sessions");
    let (endpoint, calls) = spawn_guard::quietly(|| Endpoint::serve(&dir, me())).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&dir), 0o700, "made for the owner only");
    assert_eq!(mode(endpoint.socket()) & 0o077, 0);
    let owner = owner_thread(calls);
    let mut a = Client::connect(&endpoint);
    let grants = a.send(r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#);
    assert_eq!(
        grants,
        json!({ "id": 1, "result": { "isolation": "none", "grants": [] } })
    );
    let invalid = a.send(r#"{"id":2,"tool":"approve","arguments":{}}"#);
    assert_eq!(invalid["result"]["error"], "invalid-call");
    assert_eq!(invalid["result"]["isolation"], "none");
    // A second connection is a second session; each ends when its connection does.
    let mut b = Client::connect(&endpoint);
    let pending = b.send(r#"{"id":"x","tool":"inbox_answer","arguments":{"handle":"h-1"}}"#);
    assert_eq!(pending["result"]["status"], "pending");
    drop(a);
    drop(b);
    let seen = owner.join().unwrap();
    let uid = me();
    for expected in [
        format!("opened:1:{uid}"),
        format!("grants:1:{uid}"),
        format!("opened:2:{uid}"),
        format!("answer:2:{uid}"),
        format!("ended:1:{uid}"),
        format!("ended:2:{uid}"),
    ] {
        assert!(seen.contains(&expected), "{expected} missing from {seen:?}");
    }
    assert!(
        !seen.iter().any(|s| s.starts_with("approve")),
        "no other call reached the owner"
    );
    let socket = endpoint.socket().to_owned();
    drop(endpoint);
    assert!(
        !socket.exists(),
        "the socket is removed when the endpoint ends"
    );
}

#[test]
fn with_the_owner_loop_gone_every_call_fails_closed() {
    let dir = dir("gone");
    let (endpoint, calls) = spawn_guard::quietly(|| Endpoint::serve(&dir, me())).unwrap();
    // The owner loop takes the opening, then exits.
    let owner = std::thread::spawn(move || {
        let mut calls = calls;
        let _opened = calls.blocking_recv();
        drop(calls);
    });
    let mut c = Client::connect(&endpoint);
    owner.join().unwrap();
    for line in [
        r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#,
        r#"{"id":2,"tool":"inbox_ask","arguments":{"grant":"g","template":"t","inputs":{}}}"#,
        r#"{"id":3,"tool":"inbox_answer","arguments":{"handle":"h"}}"#,
    ] {
        let r = c.send(line);
        assert_eq!(r["result"]["error"], "inbox-unavailable", "{line}");
        assert_eq!(r["result"]["isolation"], "none");
    }
}

#[test]
fn an_unsafe_directory_is_refused_and_a_stale_socket_replaced() {
    // Group-writable endpoint directory.
    let d = dir("group");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(spawn_guard::quietly(|| Endpoint::serve(&d, me())).is_err());
    // Something other than its own socket inside.
    let d = dir("foreign");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(d.join("notes.txt"), "synthetic").unwrap();
    assert!(spawn_guard::quietly(|| Endpoint::serve(&d, me())).is_err());
    assert!(
        d.join("notes.txt").exists(),
        "nothing is deleted but its own socket"
    );
    // A file named like the socket that is not a socket.
    let d = dir("fake-socket");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(d.join(SOCKET_NAME), "synthetic").unwrap();
    assert!(spawn_guard::quietly(|| Endpoint::serve(&d, me())).is_err());
    // Reached through a link.
    let d = dir("link");
    let real = d.with_file_name("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&real, &d).unwrap();
    assert!(spawn_guard::quietly(|| Endpoint::serve(&d, me())).is_err());
    // A parent others can write to is refused by the same rule as a store's parents
    // (`check_above`, unit-tested in src/storedir.rs). It is not rebuilt here: every
    // directory of this checkout lies below a private home directory, which shields it.
    // Control: a socket left by a run that stopped without cleaning up is replaced.
    let d = dir("stale");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = d.join(SOCKET_NAME);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    let (second, _calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    assert_eq!(second.socket(), socket);
}

/// A second endpoint on the same directory is refused while the first is live, and
/// the first keeps working: a live socket is never replaced.
#[test]
fn a_live_endpoint_is_never_replaced() {
    // No child process may start while this runs (bridge_support::SPAWNING).
    let _serial = bridge_support::spawning();
    let d = dir("collision");
    let (first, calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let second = spawn_guard::quietly(|| Endpoint::serve(&d, me()))
        .err()
        .unwrap();
    assert!(second.contains("in use"), "{second}");
    let owner = owner_thread(calls);
    let mut c = Client::connect(&first);
    assert_eq!(
        c.send(r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#)["result"]["grants"],
        json!([])
    );
    drop(c);
    // Once it has ended, the directory can be served again.
    drop(first);
    let (_again, _calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    drop(owner);
}

/// Sessions are bounded: a connection beyond the limit is closed with nothing sent,
/// and is never announced to the owner loop.
#[test]
fn sessions_are_bounded() {
    use agent_inbox::endpoint::MAX_SESSIONS;
    let d = dir("bounded");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let mut held = Vec::new();
    for _ in 0..MAX_SESSIONS {
        held.push(UnixStream::connect(endpoint.socket()).unwrap());
    }
    for _ in 0..MAX_SESSIONS {
        assert!(matches!(
            calls.blocking_recv().unwrap().request,
            AgentRequest::Opened(_)
        ));
    }
    let extra = UnixStream::connect(endpoint.socket()).unwrap();
    let mut reply = String::new();
    BufReader::new(extra).read_line(&mut reply).unwrap();
    assert!(reply.is_empty(), "closed with nothing sent");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(
        calls.try_recv().is_err(),
        "the extra connection was never announced"
    );
}

/// The bridge closes while its call waits for the owner loop: the close is seen at once
/// (the session's flag is cleared and the owner told, before the call is answered), the
/// answer is not written, and nothing is reported as handed off.
#[test]
fn a_close_while_a_call_waits_is_seen_and_nothing_is_handed_off() {
    let d = dir("close-race");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let mut c = Client::connect(&endpoint);
    let AgentRequest::Opened(flag) = calls.blocking_recv().unwrap().request else {
        panic!("no opening");
    };
    c.out
        .write_all(b"{\"id\":1,\"tool\":\"inbox_answer\",\"arguments\":{\"handle\":\"h-1\"}}\n")
        .unwrap();
    let waiting = calls.blocking_recv().unwrap();
    assert!(matches!(waiting.request, AgentRequest::Answer { .. }));
    // The call is held by the owner loop; the bridge goes away.
    drop(c);
    let ended = calls.blocking_recv().unwrap();
    assert!(
        matches!(ended.request, AgentRequest::Ended),
        "the close was seen while the call waited"
    );
    assert!(!flag.load(Ordering::SeqCst));
    // Now the owner loop answers with a final status: it is not written, not handed off.
    let _ = waiting.reply.unwrap().send(final_status(
        agent_inbox::requester::Final::Refused,
        &gate(),
    ));
    std::thread::sleep(std::time::Duration::from_millis(200));
    while let Ok(after) = calls.try_recv() {
        assert!(
            !matches!(after.request, AgentRequest::Delivered { .. }),
            "reported as handed off"
        );
    }
    drop(endpoint);
}

/// A final status that was written is confirmed to the owner loop as handed off.
#[test]
fn a_written_final_status_is_confirmed() {
    let d = dir("delivered");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let mut c = Client::connect(&endpoint);
    let _opened = calls.blocking_recv().unwrap();
    let answering = std::thread::spawn(move || {
        let call = calls.blocking_recv().unwrap();
        let _ = call.reply.unwrap().send(final_status(
            agent_inbox::requester::Final::NoFacts,
            &gate(),
        ));
        let next = calls.blocking_recv().unwrap();
        matches!(next.request, AgentRequest::Delivered { ref handle } if handle == "h-7")
    });
    let r = c.send(r#"{"id":1,"tool":"inbox_answer","arguments":{"handle":"h-7"}}"#);
    assert_eq!(r["result"]["status"], "no-facts");
    assert!(answering.join().unwrap(), "the write was confirmed");
}

#[test]
fn another_harness_account_is_not_served_yet() {
    let d = dir("other-uid");
    let refused = spawn_guard::quietly(|| Endpoint::serve(&d, me() + 1))
        .err()
        .unwrap();
    assert!(refused.contains("#48"), "{refused}");
    assert!(!d.exists(), "nothing was created");
}

fn gate() -> agent_inbox::requester::WriteGate {
    agent_inbox::requester::WriteGate::new(
        time::OffsetDateTime::now_utc() + time::Duration::hours(1),
    )
}

fn final_status(
    done: agent_inbox::requester::Final,
    gate: &agent_inbox::requester::WriteGate,
) -> AgentReply {
    AgentReply::Final {
        status: AnswerStatus::Final(done),
        gate: gate.clone(),
    }
}

/// After a final status is authorized and before its write begins (a barrier): the
/// owner ends its permission (the gate is revoked, as ending, expiring or revoking does),
/// or the bridge closes. No content is written and nothing is reported as handed off.
/// Control: with the permission kept, the content is written and confirmed.
///
/// The close is a real one (every descriptor of the bridge's end gone, as when it
/// exits), and the barrier is released only once the endpoint has seen it (`Ended`).
/// With no owner loop here, nothing revokes the gate at the session's end, so the
/// write begins and fails on the closed connection: this case pins H3's "a write that
/// began and failed is not handed off" (`Undelivered`), the same on every platform. The
/// owner loop's revocation at a session's end, and its other ends, are tested in
/// `tests/owner.rs` (`an_end_before_the_write_begins_sends_no_content`).
#[test]
fn nothing_is_written_once_the_permission_ends_before_the_write() {
    use std::sync::{Arc, Barrier};
    for case in ["kept", "revoked", "closed"] {
        let d = dir(&format!("barrier-{case}"));
        let (reached, release) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (r1, r2) = (reached.clone(), release.clone());
        let (endpoint, mut calls) = Endpoint::serve_with_write_barrier(
            &d,
            me(),
            Arc::new(move |stage: &'static str| {
                if stage == "before-gate" {
                    r1.wait();
                    r2.wait();
                }
            }),
        )
        .unwrap();
        let mut c = Some(Client::connect(&endpoint));
        let _opened = calls.blocking_recv().unwrap();
        c.as_mut()
            .unwrap()
            .out
            .write_all(b"{\"id\":1,\"tool\":\"inbox_answer\",\"arguments\":{\"handle\":\"h-9\"}}\n")
            .unwrap();
        let waiting = calls.blocking_recv().unwrap();
        let g = gate();
        let _ = waiting.reply.unwrap().send(final_status(
            agent_inbox::requester::Final::Answered(vec![agent_inbox::requester::Statement {
                text: "SYNTHETIC-ANSWER-MARKER".into(),
                source: "s".into(),
                project: "p".into(),
                recorded_at: "2030-02-10T09:30:00Z".into(),
            }]),
            &g,
        ));
        reached.wait(); // authorized, not yet begun
        match case {
            "revoked" => {
                // The owner's side of the gate, as a grant end does it.
                let owner_side = agent_inbox::requester::WriteGate::clone(&g);
                assert!(
                    !owner_side.begin(time::OffsetDateTime::now_utc() + time::Duration::hours(2))
                );
            }
            "closed" => {
                drop(c.take());
                let ended = recv_within(&mut calls, BOUND).expect("the close was not seen");
                assert!(matches!(ended.request, AgentRequest::Ended));
            }
            _ => {}
        }
        release.wait();
        let mut reply = String::new();
        if let Some(c) = c.as_mut() {
            let _ = c.lines.read_line(&mut reply);
        }
        let later: Vec<AgentRequest> = std::iter::from_fn(|| {
            calls
                .blocking_recv()
                .filter(|c| !matches!(c.request, AgentRequest::Ended))
                .map(|c| c.request)
        })
        .take(1)
        .collect();
        match case {
            "kept" => {
                assert!(
                    reply.contains("SYNTHETIC-ANSWER-MARKER"),
                    "control: {reply}"
                );
                assert!(matches!(
                    later.first(),
                    Some(AgentRequest::Delivered { .. })
                ));
            }
            "revoked" => {
                assert!(
                    !reply.contains("SYNTHETIC-ANSWER-MARKER"),
                    "content after the end: {reply}"
                );
                assert!(reply.contains("unknown-handle"), "{reply}");
                assert!(matches!(
                    later.first(),
                    Some(AgentRequest::Undelivered { .. })
                ));
            }
            _ => {
                assert!(reply.is_empty(), "read after the close: {reply}");
                assert!(
                    matches!(later.first(), Some(AgentRequest::Undelivered { .. })),
                    "a closed bridge's answer was not reported as not handed off: {:?}",
                    later.first().map(std::mem::discriminant)
                );
            }
        }
        drop(endpoint);
    }
}

/// Data waiting to be read is not a close (the watcher must not take read readiness for
/// one), and a close behind waiting data is still seen. A call is held by the owner loop
/// while a second one waits unread on the socket: the session stays live (control), and
/// both are then served in order. Then a call is held again with bytes queued behind it
/// and the bridge closes: the close is seen while the call waits, the queued call never
/// reaches the owner loop, and the held answer is neither written nor handed off.
/// Bounded: every wait has a limit.
#[test]
fn queued_data_is_not_a_close_and_a_close_behind_it_is_seen() {
    let d = dir("queued");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let mut c = Client::connect(&endpoint);
    let Some(AgentRequest::Opened(flag)) = recv_within(&mut calls, BOUND).map(|c| c.request) else {
        panic!("no opening");
    };
    let line = |id: u32, tool: &str, arguments: &str| {
        format!("{{\"id\":{id},\"tool\":\"{tool}\",\"arguments\":{arguments}}}\n")
    };
    c.out
        .write_all(line(1, "inbox_answer", r#"{"handle":"h-1"}"#).as_bytes())
        .unwrap();
    let held = recv_within(&mut calls, BOUND).expect("the call reached the owner loop");
    assert!(matches!(held.request, AgentRequest::Answer { .. }));
    c.out
        .write_all(line(2, "inbox_grants", "{}").as_bytes())
        .unwrap();
    std::thread::sleep(QUIET);
    assert!(
        flag.load(Ordering::SeqCst),
        "queued data was taken for a close"
    );
    assert!(
        recv_within(&mut calls, QUIET).is_none(),
        "the queued call was read while the first was held"
    );
    // Live control: the held call is answered, then the queued one is served.
    let _ = held
        .reply
        .unwrap()
        .send(AgentReply::Answer(AnswerStatus::Pending));
    let mut reply = String::new();
    c.lines.read_line(&mut reply).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&reply).unwrap()["id"], 1);
    let grants = recv_within(&mut calls, BOUND).expect("the queued call was served");
    assert!(matches!(grants.request, AgentRequest::Grants));
    let _ = grants.reply.unwrap().send(AgentReply::Grants(vec![]));
    reply.clear();
    c.lines.read_line(&mut reply).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&reply).unwrap()["id"], 2);
    assert!(flag.load(Ordering::SeqCst));

    // Held again, with a call queued behind it; then the bridge closes.
    c.out
        .write_all(line(3, "inbox_answer", r#"{"handle":"h-3"}"#).as_bytes())
        .unwrap();
    let held = recv_within(&mut calls, BOUND).expect("the call reached the owner loop");
    assert!(matches!(held.request, AgentRequest::Answer { .. }));
    c.out
        .write_all(line(4, "inbox_grants", "{}").as_bytes())
        .unwrap();
    drop(c);
    let ended = recv_within(&mut calls, BOUND).expect("the close was not seen");
    assert!(
        matches!(ended.request, AgentRequest::Ended),
        "the close was seen while the call was held"
    );
    assert!(!flag.load(Ordering::SeqCst));
    let _ = held.reply.unwrap().send(final_status(
        agent_inbox::requester::Final::Refused,
        &gate(),
    ));
    while let Some(after) = recv_within(&mut calls, QUIET) {
        assert!(
            !matches!(
                after.request,
                AgentRequest::Delivered { .. } | AgentRequest::Grants
            ),
            "served or handed off after the close"
        );
    }
    drop(endpoint);
}

/// AR3 on the endpoint's side, over a real socket: a connection whose peer UID, as the
/// kernel reports it, is not the expected one gets nothing: no opening reaches the owner
/// loop and nothing is written back. Played with one account through a test-only seam
/// that sets the expected UID; the peer's UID still comes from the kernel and the
/// refusal is the production one. Control: expecting the real UID, it is served. This
/// is a seam control, not evidence for a second account (#48).
#[test]
fn the_endpoint_refuses_a_peer_of_another_account() {
    let d = dir("peer-other");
    let (endpoint, mut calls) = Endpoint::serve_with_expected_peer(&d, me() + 1).unwrap();
    let mut stream = UnixStream::connect(endpoint.socket()).unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let _ = stream.write_all(b"{\"id\":1,\"tool\":\"inbox_grants\",\"arguments\":{}}\n");
    // Closed with nothing written: an end of stream, or a reset, since the request's
    // bytes were never read. A timeout would mean it was kept open.
    let mut got = Vec::new();
    if let Err(e) = std::io::Read::read_to_end(&mut stream, &mut got) {
        assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}");
    }
    assert!(got.is_empty(), "something was written back");
    assert!(
        recv_within(&mut calls, QUIET).is_none(),
        "the owner loop heard of it"
    );
    drop(endpoint);

    let d = dir("peer-same");
    let (endpoint, mut calls) = Endpoint::serve_with_expected_peer(&d, me()).unwrap();
    let _c = Client::connect(&endpoint);
    assert!(matches!(
        recv_within(&mut calls, BOUND).map(|c| c.request),
        Some(AgentRequest::Opened(_))
    ));
}

/// AR3 on the bridge's side, over a real socket: when the process at the endpoint's
/// path does not run as the expected owner, the bridge sends no byte and accepts no
/// result. The endpoint is played by a passive listener of the test, so that what
/// reaches it is exactly what the bridge sent. Control: expecting the real UID, the call
/// is sent and its result accepted.
#[test]
fn the_bridge_sends_nothing_to_an_endpoint_of_another_account() {
    use agent_inbox::bridge::{Socket, Upstream};
    for (owner_uid, expect_sent) in [(me() + 1, false), (me(), true)] {
        let d = dir("bridge-peer");
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = d.join(SOCKET_NAME);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let passive = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // Bounded by poll, not by a socket option: macOS refuses socket options
            // (EINVAL) on a socket that can neither receive nor send any more, which is
            // what the bridge's close leaves when it refuses the owner at once.
            {
                use std::os::fd::AsRawFd;
                let mut fd = libc::pollfd {
                    fd: stream.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid `pollfd`, for the duration of the call.
                let n = unsafe { libc::poll(&mut fd, 1, BOUND.as_millis() as libc::c_int) };
                assert_eq!(n, 1, "nothing came and the bridge did not close");
            }
            let mut lines = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            lines
                .read_line(&mut line)
                .expect("readable: a line or the end");
            if !line.is_empty() {
                let mut out = stream;
                let _ = out
                    .write_all(b"{\"id\":1,\"result\":{\"isolation\":\"none\",\"grants\":[]}}\n");
            }
            line
        });
        let mut bridge = Socket::new(path, owner_uid);
        let result = bridge.call("inbox_grants", &serde_json::Map::new());
        let received = passive.join().unwrap();
        if expect_sent {
            assert!(received.contains("inbox_grants"), "control: {received:?}");
            assert_eq!(result.unwrap()["isolation"], "none");
        } else {
            assert!(received.is_empty(), "the bridge sent {received:?}");
            assert!(result.is_none(), "a result was accepted");
        }
    }
}

/// A directory with room for exactly `room` more bytes before the socket path reaches
/// the platform's bound. The directories above it are private to the test.
fn boundary_base() -> (PathBuf, usize) {
    let fixed = 1 + SOCKET_NAME.len() + 1; // "/<name>/inbox.sock"
    let mut candidates = vec![PathBuf::from(env!("CARGO_TARGET_TMPDIR"))];
    candidates.push(std::env::temp_dir().canonicalize().unwrap());
    for base in candidates {
        let private = base.join(format!("b{}", std::process::id()));
        if private.as_os_str().len() + fixed + 2 > MAX_SOCKET_PATH {
            continue;
        }
        let _ = std::fs::remove_dir_all(&private);
        std::fs::create_dir_all(&private).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        let room = MAX_SOCKET_PATH - private.as_os_str().len() - fixed;
        return (private, room);
    }
    panic!("no base directory short enough for the boundary test");
}

/// The socket path's bound, byte-exact for the platform (107 bytes on Linux, 103 on
/// macOS): at the bound the endpoint is served and a bridge connects and is opened; one
/// byte more is refused by the length check that `run` makes before the store or any
/// secret, and the refusal does not repeat the path.
#[test]
fn the_socket_path_bound_is_exact() {
    #[cfg(target_os = "linux")]
    assert_eq!(MAX_SOCKET_PATH, 107);
    #[cfg(target_os = "macos")]
    assert_eq!(MAX_SOCKET_PATH, 103);
    let (base, room) = boundary_base();
    let at = base.join("a".repeat(room));
    assert_eq!(
        agent_inbox::endpoint::socket_path(&at)
            .unwrap()
            .as_os_str()
            .len(),
        MAX_SOCKET_PATH
    );
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&at, me())).unwrap();
    assert_eq!(endpoint.socket().as_os_str().len(), MAX_SOCKET_PATH);
    let _c = Client::connect(&endpoint);
    assert!(matches!(
        recv_within(&mut calls, BOUND).map(|c| c.request),
        Some(AgentRequest::Opened(_))
    ));
    drop(endpoint);
    let over = base.join("a".repeat(room + 1));
    let refused = agent_inbox::endpoint::socket_path(&over)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains(&format!("{} bytes", MAX_SOCKET_PATH + 1)),
        "{refused}"
    );
    assert!(
        !refused.contains(base.to_str().unwrap()),
        "the path was repeated: {refused}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// macOS: the temporary directory as the system names it lies under `/var`, a link to
/// `/private/var`, and is refused; its real path is served (positive control). The
/// program never resolves the link for the user.
#[cfg(target_os = "macos")]
#[test]
fn the_temporary_directory_through_its_link_is_refused_and_its_real_path_served() {
    let real = std::env::temp_dir().canonicalize().unwrap();
    let real = real.join(format!("t{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&real);
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    let rest = real
        .strip_prefix("/private")
        .expect("the real temporary directory is under /private");
    let linked = PathBuf::from("/").join(rest);
    assert!(
        std::fs::symlink_metadata(linked.ancestors().find(|p| p.ends_with("var")).unwrap())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let refused = spawn_guard::quietly(|| Endpoint::serve(&linked.join("a"), me()))
        .err()
        .unwrap();
    assert!(refused.contains("link"), "{refused}");
    assert!(!real.join("a").exists(), "made behind the link");
    let (endpoint, _calls) =
        spawn_guard::quietly(|| Endpoint::serve(&real.join("a"), me())).unwrap();
    assert!(endpoint.socket().starts_with("/private/"));
    drop(endpoint);
    let _ = std::fs::remove_dir_all(&real);
}

/// macOS: extended access-control lists, which the mode does not show. Each case sets
/// real entries with `chmod +a` on directories of the test and checks they are there.
/// - No list, and a list of deny entries only (two of them), are served.
/// - A deny entry followed by an allow entry is refused, so a scan that stops at the
///   first entry cannot pass.
/// - An allow entry on a directory above, granting `add_subdirectory` and
///   `delete_child`, is refused, and nothing is made below it.
#[cfg(target_os = "macos")]
#[test]
fn access_control_entries_that_allow_are_refused() {
    let _serial = bridge_support::spawning();
    let chmod = |args: &[&str], path: &std::path::Path| {
        let done = spawn_guard::status(
            std::process::Command::new("/bin/chmod")
                .args(args)
                .arg(path),
        )
        .unwrap();
        assert!(done.success(), "chmod {args:?} failed");
    };
    let listed = |path: &std::path::Path| {
        let out = spawn_guard::output(std::process::Command::new("/bin/ls").arg("-lde").arg(path))
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let private = |name: &str| {
        let d = dir(name);
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        d
    };

    // No list.
    let d = private("acl-none");
    assert!(!listed(&d).contains(" allow ") && !listed(&d).contains(" deny "));
    drop(spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap());

    // Deny entries only: two, for two principals (`chmod +a` merges entries of the same
    // principal and kind into one).
    let d = private("acl-deny");
    chmod(&["+a", "everyone deny delete"], &d);
    chmod(&["+a", "group:staff deny delete"], &d);
    assert_eq!(listed(&d).matches(" deny ").count(), 2, "{}", listed(&d));
    let served = spawn_guard::quietly(|| Endpoint::serve(&d, me()));
    chmod(&["-N"], &d);
    drop(served.unwrap());

    // A deny entry, then an allow entry.
    let d = private("acl-allow");
    chmod(&["+a", "everyone deny delete"], &d);
    chmod(&["+a#", "1", "everyone allow list,search"], &d);
    let shown = listed(&d);
    let (deny, allow) = (
        shown.find(" deny ").unwrap(),
        shown.find(" allow ").unwrap(),
    );
    assert!(deny < allow, "{shown}");
    let refused = spawn_guard::quietly(|| Endpoint::serve(&d, me())).err();
    chmod(&["-N"], &d);
    let refused = refused.expect("an allow entry after a deny entry was accepted");
    assert!(refused.contains("not deny-only"), "{refused}");

    // An allow entry on a directory above.
    let above = private("acl-above");
    chmod(
        &["+a", "everyone allow add_subdirectory,delete_child"],
        &above,
    );
    assert!(listed(&above).contains(" allow "));
    let refused = spawn_guard::quietly(|| Endpoint::serve(&above.join("a"), me())).err();
    let made = above.join("a").exists();
    chmod(&["-N"], &above);
    let refused = refused.expect("an allow entry above was accepted");
    assert!(refused.contains("not deny-only"), "{refused}");
    assert!(!made, "made below a directory that lets others in");
    // Control: the same directory without the entry is served.
    drop(spawn_guard::quietly(|| Endpoint::serve(&above.join("a"), me())).unwrap());
}

/// AR6: the close watcher is set up before a session is admitted. When its setup fails
/// (on macOS, the kernel refuses the registration), the connection is refused: no
/// opening reaches the owner loop, no request is forwarded, and nothing is written
/// back. Control: with a working watcher (every other test here), sessions open.
#[test]
fn a_connection_whose_watcher_cannot_be_set_up_is_refused() {
    let d = dir("watch-fail");
    let (endpoint, mut calls) = Endpoint::serve_with_failing_watcher(&d).unwrap();
    let mut stream = UnixStream::connect(endpoint.socket()).unwrap();
    stream.set_read_timeout(Some(BOUND)).unwrap();
    let _ = stream.write_all(b"{\"id\":1,\"tool\":\"inbox_grants\",\"arguments\":{}}\n");
    let mut got = Vec::new();
    if let Err(e) = std::io::Read::read_to_end(&mut stream, &mut got) {
        assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}");
    }
    assert!(got.is_empty(), "something was written back");
    assert!(
        recv_within(&mut calls, QUIET).is_none(),
        "the owner loop heard of it"
    );
    drop(endpoint);

    let d = dir("watch-ok");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&d, me())).unwrap();
    let _c = Client::connect(&endpoint);
    assert!(matches!(
        recv_within(&mut calls, BOUND).map(|c| c.request),
        Some(AgentRequest::Opened(_))
    ));
}

/// AR3 on the bridge's side, through the program itself: started by an agent's harness
/// with an `--owner-uid` that is not the UID of the process at the socket, the bridge
/// sends that process no byte, and the agent gets `inbox-unavailable` as an error
/// result, nothing else. The endpoint is a passive listener of the test, so that what
/// reaches it is exactly what the bridge sent. Control: with the right UID, the call is
/// sent. Every step is bounded in wall-clock time (tests/support/bridge.rs). A seam
/// control on one account (the peer is the test's own process), not evidence for a
/// second account (#48).
#[test]
fn the_bridge_program_sends_nothing_to_an_endpoint_of_another_account() {
    use bridge_support::{accept_within, read_line_within, Bridge, BOUND};
    let _serial = bridge_support::spawning();
    for (owner_uid, expect_sent) in [(me() + 1, false), (me(), true)] {
        let d = dir("bridge-program");
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = d.join(SOCKET_NAME);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let passive = std::thread::spawn(move || {
            let mut stream = accept_within(&listener, BOUND).expect("the bridge never connected");
            let line = read_line_within(&mut stream, BOUND);
            if !line.is_empty() {
                stream.set_nonblocking(false).unwrap();
                let _ = stream
                    .write_all(b"{\"id\":1,\"result\":{\"isolation\":\"none\",\"grants\":[]}}\n");
            }
            line
        });
        let mut bridge = Bridge::start(&path, owner_uid);
        let reply = bridge.tool(1, "inbox_grants", json!({}));
        let status = bridge.finish();
        let received = passive.join().unwrap();
        assert!(status.success(), "the bridge exited with {status}");
        let content = &reply["result"]["structuredContent"];
        if expect_sent {
            assert!(received.contains("inbox_grants"), "control: {received:?}");
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            assert_eq!(content["grants"], json!([]), "{reply}");
        } else {
            assert!(received.is_empty(), "the bridge sent {received:?}");
            assert_eq!(reply["result"]["isError"], true, "{reply}");
            assert_eq!(
                content,
                &json!({ "error": "inbox-unavailable", "isolation": "none" })
            );
        }
    }
}

/// The passive listener's oracle (`read_line_within`) tells a bare newline from the
/// end: a peer that sends only `\n` gives `"\n"`, a peer that closes having sent nothing
/// gives `""`, and a line keeps its newline. So "nothing was received" in the AR3 tests
/// means no byte at all crossed, not merely no text.
#[test]
fn the_passive_oracle_counts_every_byte() {
    use bridge_support::{read_line_within, BOUND};
    let read = |send: Option<&[u8]>| {
        let (mut mine, mut theirs) = UnixStream::pair().unwrap();
        mine.set_nonblocking(true).unwrap();
        if let Some(bytes) = send {
            theirs.write_all(bytes).unwrap();
        }
        drop(theirs);
        read_line_within(&mut mine, BOUND)
    };
    assert_eq!(read(Some(b"\n")), "\n", "a bare newline");
    assert_eq!(read(None), "", "the end with nothing sent");
    assert_eq!(read(Some(b"{}\nmore")), "{}\n", "a line keeps its newline");
}

/// The program's own `run --agent-endpoint`, as shipped for this platform (the release
/// program in scripts/rust-check.sh and scripts/macos-check.sh): an endpoint whose
/// socket path would be one byte over the platform's bound (107 on Linux, 103 on macOS)
/// is refused at once, with exit 1 and the exact numbers, without repeating the path,
/// with nothing on standard output (no prompt, under `--non-interactive` and with no
/// secret in the environment), and with nothing created: neither the owner directory
/// nor the endpoint directory. At exactly the bound the length check passes, and `run`
/// goes on to the owner directory, which does not exist, and is refused for that.
/// Without a relay, `run` cannot reach the point where it serves the endpoint; that is
/// covered with the real owner loop in tests/owner.rs and, with the relay, on Linux in
/// tests/cli_binary.rs.
#[test]
fn run_refuses_an_endpoint_path_over_the_bound_before_anything() {
    use bridge_support::{program, wait_within, BOUND};
    let _serial = bridge_support::spawning();
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("r{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = base.join("owner");
    let fixed = 1 + SOCKET_NAME.len();
    let room = MAX_SOCKET_PATH - base.as_os_str().len() - 1 - fixed;
    let run = |endpoint: &std::path::Path| {
        let mut child = spawn_guard::spawn(
            std::process::Command::new(program())
                .arg("--dir")
                .arg(&owner)
                .args(["run", "--non-interactive", "--agent-endpoint"])
                .arg(endpoint)
                .env_clear()
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped()),
        )
        .unwrap();
        let status = wait_within(&mut child, BOUND);
        if status.is_none() {
            let _ = child.kill();
        }
        let out = child.wait_with_output().unwrap();
        let status = status.expect("run did not exit at once");
        (
            status,
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let over = base.join("e".repeat(room + 1));
    assert_eq!(
        over.join(SOCKET_NAME).as_os_str().len(),
        MAX_SOCKET_PATH + 1
    );
    let (status, out, err) = run(&over);
    assert_eq!(status.code(), Some(1), "{err}");
    assert!(
        err.contains(&format!(
            "its socket path would be {} bytes, and at most {MAX_SOCKET_PATH} fit",
            MAX_SOCKET_PATH + 1
        )),
        "{err}"
    );
    assert!(
        !err.contains(base.to_str().unwrap()),
        "the path was repeated: {err}"
    );
    assert!(out.is_empty(), "standard output: {out}");
    assert!(!owner.exists(), "the owner directory was made");
    assert!(!over.exists(), "the endpoint directory was made");

    // At exactly the bound, the length check passes; the missing owner directory is what
    // refuses it.
    let at = base.join("e".repeat(room));
    assert_eq!(at.join(SOCKET_NAME).as_os_str().len(), MAX_SOCKET_PATH);
    let (status, out, err) = run(&at);
    assert_ne!(status.code(), Some(0), "{err}");
    assert!(!err.contains("socket path would be"), "{err}");
    assert!(out.is_empty(), "standard output: {out}");
    assert!(!at.exists(), "the endpoint directory was made");
    let _ = std::fs::remove_dir_all(&base);
}

/// A grants listing exactly at the endpoint's result limit reaches the bridge whole; one
/// byte more is not written: the agent gets `result-too-large`, nothing of the listing,
/// and the session stays open for the next call. Real endpoint, real bridge connection;
/// the owner loop is a thread that answers with a synthetic listing of the size wanted.
#[test]
fn a_result_over_the_limit_is_refused_and_the_session_stays_open() {
    use agent_inbox::bridge::{Socket, Upstream};
    use agent_inbox::endpoint::MAX_RESULT;
    let listing = |pad: usize| {
        vec![json!({
            "grant": "g-1", "peer": "pairing-0001", "type": "fact.lookup",
            "project": "example-garden-app", "purpose": "p".repeat(pad), "templates": [],
            "asksLeft": 1, "expiresAt": "2030-02-12T10:00:00Z",
        })]
    };
    // The size of the result line the endpoint writes for call `id`, without newline.
    let framed = |id: u64, pad: usize| {
        json!({ "id": id, "result": { "isolation": "none", "grants": listing(pad) } })
            .to_string()
            .len()
    };
    let exact = MAX_RESULT - framed(1, 0);
    assert_eq!(framed(1, exact), MAX_RESULT);
    let pads = [exact, exact + 1, 0];

    let dir = dir("result-limit");
    let (endpoint, mut calls) = spawn_guard::quietly(|| Endpoint::serve(&dir, me())).unwrap();
    let owner = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut next = pads.iter();
        while let Some(call) = calls.blocking_recv() {
            match call.request {
                AgentRequest::Grants => {
                    let pad = *next.next().unwrap();
                    let _ = call.reply.unwrap().send(AgentReply::Grants(listing(pad)));
                    seen.push("grants");
                }
                AgentRequest::Opened(_) => seen.push("opened"),
                AgentRequest::Ended => {
                    seen.push("ended");
                    break;
                }
                _ => seen.push("other"),
            }
        }
        seen
    });
    let mut bridge = Socket::new(endpoint.socket().to_owned(), me());
    let args = serde_json::Map::new();
    let at_limit = bridge
        .call("inbox_grants", &args)
        .expect("a result at the limit");
    assert_eq!(
        at_limit["grants"][0]["purpose"].as_str().unwrap().len(),
        exact
    );
    let over = bridge
        .call("inbox_grants", &args)
        .expect("an error, not a dropped session");
    assert_eq!(
        over,
        json!({ "isolation": "none", "error": "result-too-large" })
    );
    let after = bridge
        .call("inbox_grants", &args)
        .expect("the session is still open");
    assert_eq!(after["grants"][0]["purpose"], "");
    drop(bridge);
    let seen = owner.join().unwrap();
    assert_eq!(
        seen,
        ["opened", "grants", "grants", "grants", "ended"],
        "one session"
    );
    drop(endpoint);
}
