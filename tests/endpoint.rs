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
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("ep-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    base.join("agent")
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
    // Control: a socket left by an earlier run is replaced.
    let d = dir("stale");
    let (first, calls) = Endpoint::serve(&d, me()).unwrap();
    let socket = first.socket().to_owned();
    std::mem::forget(first); // as if the process had stopped without cleaning up
    drop(calls);
    assert!(socket.exists());
    let (second, _calls) = Endpoint::serve(&d, me()).unwrap();
    assert_eq!(second.socket(), socket);
}

#[test]
fn another_harness_account_is_not_served_yet() {
    let d = dir("other-uid");
    let refused = Endpoint::serve(&d, me() + 1).err().unwrap();
    assert!(refused.contains("#48"), "{refused}");
    assert!(!d.exists(), "nothing was created");
}
