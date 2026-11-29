//! The agent endpoint over a real Unix socket (agent requester section 4): the directory
//! checks of AR2, the credential check of AR3 on both sides, one session per connection
//! (AR6), and failing closed when the owner loop is gone (AR5). The owner loop is played
//! by a thread that answers calls. Synthetic values only.
#![cfg(target_os = "linux")]

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
    sync::atomic::Ordering,
};

use agent_inbox::{
    endpoint::{peer_uid, Endpoint, SOCKET_NAME},
    owner::{AgentCall, AgentReply, AgentRequest},
    requester::AnswerStatus,
};
use serde_json::{json, Value};

fn me() -> u32 {
    std::fs::metadata("/proc/self")
        .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
        .unwrap()
}

fn dir(name: &str) -> PathBuf {
    // Short: a socket path has at most 107 bytes, and CI checkouts are deep. The name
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
    let (endpoint, calls) = Endpoint::serve(&dir, me()).unwrap();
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
    let (endpoint, calls) = Endpoint::serve(&dir, me()).unwrap();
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
    assert!(Endpoint::serve(&d, me()).is_err());
    // Something other than its own socket inside.
    let d = dir("foreign");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(d.join("notes.txt"), "synthetic").unwrap();
    assert!(Endpoint::serve(&d, me()).is_err());
    assert!(
        d.join("notes.txt").exists(),
        "nothing is deleted but its own socket"
    );
    // A file named like the socket that is not a socket.
    let d = dir("fake-socket");
    std::fs::create_dir(&d).unwrap();
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(d.join(SOCKET_NAME), "synthetic").unwrap();
    assert!(Endpoint::serve(&d, me()).is_err());
    // Reached through a link.
    let d = dir("link");
    let real = d.with_file_name("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&real, &d).unwrap();
    assert!(Endpoint::serve(&d, me()).is_err());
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
    let (second, _calls) = Endpoint::serve(&d, me()).unwrap();
    assert_eq!(second.socket(), socket);
}

/// A second endpoint on the same directory is refused while the first is live, and
/// the first keeps working: a live socket is never replaced.
#[test]
fn a_live_endpoint_is_never_replaced() {
    let d = dir("collision");
    let (first, calls) = Endpoint::serve(&d, me()).unwrap();
    let second = Endpoint::serve(&d, me()).err().unwrap();
    assert!(second.contains("in use"), "{second}");
    let owner = owner_thread(calls);
    let mut c = Client::connect(&first);
    assert_eq!(
        c.send(r#"{"id":1,"tool":"inbox_grants","arguments":{}}"#)["result"]["grants"],
        json!([])
    );
    drop(c);
    drop(first);
    // Once it has ended, the directory can be served again.
    let (_again, _calls) = Endpoint::serve(&d, me()).unwrap();
    drop(owner);
}

/// Sessions are bounded: a connection beyond the limit is closed with nothing sent,
/// and is never announced to the owner loop.
#[test]
fn sessions_are_bounded() {
    use agent_inbox::endpoint::MAX_SESSIONS;
    let d = dir("bounded");
    let (endpoint, mut calls) = Endpoint::serve(&d, me()).unwrap();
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
    let (endpoint, mut calls) = Endpoint::serve(&d, me()).unwrap();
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
    let (endpoint, mut calls) = Endpoint::serve(&d, me()).unwrap();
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
    let refused = Endpoint::serve(&d, me() + 1).err().unwrap();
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
        let mut c = Client::connect(&endpoint);
        let _opened = calls.blocking_recv().unwrap();
        c.out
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
            "closed" => drop(
                c.out
                    .try_clone()
                    .map(|s| s.shutdown(std::net::Shutdown::Both)),
            ),
            _ => {}
        }
        release.wait();
        let mut reply = String::new();
        let _ = c.lines.read_line(&mut reply);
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
                assert!(!reply.contains("SYNTHETIC-ANSWER-MARKER"));
                assert!(
                    !matches!(later.first(), Some(AgentRequest::Delivered { .. })),
                    "a closed bridge was reported as handed off"
                );
            }
        }
        drop(endpoint);
    }
}
