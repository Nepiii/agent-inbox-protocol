//! The program's own bridge as an agent's harness starts it, for tests on Linux and
//! macOS. Every exchange is bounded in wall-clock time, and the process is killed and
//! reaped when the value is dropped, so a bridge that exits early, says nothing or
//! answers with something that is not JSON fails the test within [`BOUND`] instead of
//! holding it up. Also bounded helpers for a passive listener playing the endpoint.
#![allow(dead_code)]

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

/// How long any one step may take, in wall-clock time.
pub const BOUND: Duration = Duration::from_secs(20);

/// Held for the whole of each test that starts child processes, and of each test that
/// needs a file lock released the moment it drops it, so that the two never run at the
/// same time. A child starts with copies of every open file of this test process, and
/// its `exec` closes them; that close can finish shortly after `Command::spawn` has
/// returned. A lock (`flock`) dropped by another test meanwhile stays held by the copy
/// for that moment, and a test that serves the same directory again at once would see
/// it in use (seen in about one run in eight of the endpoint suite, never with the
/// spawning tests left out). Tests run in parallel threads, so they are kept apart.
pub static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// [`SPAWNING`], also when a test that held it failed.
pub fn spawning() -> std::sync::MutexGuard<'static, ()> {
    SPAWNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The program: `AGENT_INBOX_BIN` (the release program, in scripts/rust-check.sh and
/// scripts/macos-check.sh), or else this build's.
pub fn program() -> PathBuf {
    match std::env::var_os("AGENT_INBOX_BIN") {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(env!("CARGO_BIN_EXE_agent-inbox")),
    }
}

/// Waits for `child` to exit, at most `bound`; `None` if it is still running.
pub fn wait_within(child: &mut Child, bound: Duration) -> Option<ExitStatus> {
    let until = Instant::now() + bound;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `agent-inbox bridge`, started with an empty environment (no secret, no owner setup),
/// speaking MCP on its standard input and output.
pub struct Bridge {
    child: Child,
    input: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
}

impl Bridge {
    pub fn start(socket: &Path, owner_uid: u32) -> Bridge {
        // The calling test holds `SPAWNING` (tests/endpoint.rs), or runs in a suite with
        // no lock-release test (tests/owner.rs).
        let mut child = Command::new(program())
            .arg("bridge")
            .arg("--socket")
            .arg(socket)
            .args(["--owner-uid", &owner_uid.to_string()])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let (lines_tx, lines) = mpsc::channel();
        // Reads the bridge's output line by line; ends (and so disconnects the channel)
        // when the bridge closes its output.
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if lines_tx.send(line).is_err() {
                    break;
                }
            }
        });
        Bridge {
            input: child.stdin.take(),
            child,
            lines,
        }
    }

    /// Sends one modern (2026-07-28) request and returns its answer, within [`BOUND`].
    /// Panics, saying why, if the bridge has exited, closes its output, says nothing in
    /// time, or answers with something that is not a JSON object with this `id`.
    pub fn call(&mut self, id: u32, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": agent_inbox::bridge::MODERN,
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let input = self.input.as_mut().expect("the session was ended");
        if let Err(e) = input
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|()| input.flush())
        {
            panic!("the bridge took no request ({e}): it has exited");
        }
        let reply = match self.lines.recv_timeout(BOUND) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("the bridge answered nothing within {BOUND:?}")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("the bridge closed its output before answering")
            }
        };
        let reply: Value = serde_json::from_str(&reply)
            .unwrap_or_else(|e| panic!("the bridge's answer is not JSON ({e}): {reply:?}"));
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    /// One `tools/call`.
    pub fn tool(&mut self, id: u32, name: &str, arguments: Value) -> Value {
        self.call(
            id,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    }

    /// Ends the session as a harness does, by closing the bridge's input, and returns
    /// how the bridge exited, within [`BOUND`].
    pub fn finish(mut self) -> ExitStatus {
        drop(self.input.take());
        wait_within(&mut self.child, BOUND).expect("the bridge did not exit when its input ended")
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.input.take());
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// The next connection to `listener`, within `bound`; `None` if none came.
pub fn accept_within(listener: &UnixListener, bound: Duration) -> Option<UnixStream> {
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + bound;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(true).unwrap();
                return Some(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= until {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("accept: {e}"),
        }
    }
}

/// What a non-blocking `stream` sends up to its first newline or its end, within
/// `bound`: every byte that came, the newline included, so that an empty result means
/// that nothing at all crossed (a bare newline is `"\n"`, not `""`). Panics
/// if neither a newline nor the end came in time. Bounded by `poll`, not by a socket
/// option, which macOS refuses on a socket whose peer has gone.
pub fn read_line_within(stream: &mut UnixStream, bound: Duration) -> String {
    use std::os::fd::AsRawFd;
    let until = Instant::now() + bound;
    let mut got = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "no line and no end within {bound:?}: {got:?}"
        );
        let mut fd = libc::pollfd {
            fd: stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid `pollfd`, for the duration of the call.
        let n = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as libc::c_int) };
        if n <= 0 {
            continue;
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(k) => {
                got.extend_from_slice(&chunk[..k]);
                if let Some(end) = got.iter().position(|&b| b == b'\n') {
                    got.truncate(end + 1);
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("read: {e}"),
        }
    }
    String::from_utf8(got).unwrap()
}
