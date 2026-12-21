//! The messages over the one socketpair between the inbox and the answerer (Decision 017,
//! layer 2, the typed requests).
//!
//! A frame is a 4-byte big-endian length followed by that many bytes of JSON; the length is
//! at least 1 and at most [`MAX_FRAME`]. Every message has a strict schema: an unknown
//! member, a missing one or a duplicate is refused.

use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub use super::snapshot::{Hit, Listed};

/// The largest frame body either side accepts or sends, in bytes.
pub const MAX_FRAME: usize = 64 * 1024;

/// Why a frame could not be read or written.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended before the first byte of a frame.
    Closed,
    /// The stream ended inside a frame.
    Truncated,
    /// The frame announced more than [`MAX_FRAME`] bytes, or none.
    Oversized,
    /// The deadline passed before the frame was whole.
    TimedOut,
    Io(io::Error),
}

/// Reads one frame's body from `fill`, which reads some bytes into its buffer and returns
/// how many (0 at the end of the stream). The body of an oversized frame is never read.
fn read_frame_with(
    mut fill: impl FnMut(&mut [u8]) -> Result<usize, FrameError>,
) -> Result<Vec<u8>, FrameError> {
    // Reads exactly `buf.len()` bytes; `Ok(n)` with `n < buf.len()` when the stream ended.
    let mut full = |buf: &mut [u8]| -> Result<usize, FrameError> {
        let mut got = 0;
        while got < buf.len() {
            match fill(&mut buf[got..])? {
                0 => break,
                n => got += n,
            }
        }
        Ok(got)
    };
    let mut head = [0u8; 4];
    match full(&mut head)? {
        0 => return Err(FrameError::Closed),
        4 => {}
        _ => return Err(FrameError::Truncated),
    }
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(FrameError::Oversized);
    }
    let mut body = vec![0u8; len];
    if full(&mut body)? != len {
        return Err(FrameError::Truncated);
    }
    Ok(body)
}

/// The frame of `body`, length first. A body over [`MAX_FRAME`] is refused.
fn framed(body: &[u8]) -> io::Result<Vec<u8>> {
    if body.is_empty() || body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame size out of bounds",
        ));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    Ok(out)
}

/// Reads one frame's body, blocking without a deadline (the answerer's side).
pub fn read_frame(r: &mut impl Read) -> Result<Vec<u8>, FrameError> {
    read_frame_with(|buf| loop {
        match r.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(FrameError::TimedOut),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(FrameError::TimedOut),
            Err(e) => return Err(FrameError::Io(e)),
        }
    })
}

/// Writes one frame, in one `write_all`, blocking without a deadline (the answerer's
/// side). A body over [`MAX_FRAME`] is refused unsent.
pub fn write_frame(w: &mut impl Write, body: &[u8]) -> io::Result<()> {
    w.write_all(&framed(body)?)?;
    w.flush()
}

/// Waits until `fd` is ready for `events`, or `deadline`.
fn wait(fd: RawFd, events: libc::c_short, deadline: Instant) -> Result<(), FrameError> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(FrameError::TimedOut);
        }
        // Rounded up to the next millisecond, so a wait never spins at zero; the caller
        // checks the deadline again before its next read or write.
        let ms = left
            .as_micros()
            .div_ceil(1000)
            .min(libc::c_int::MAX as u128) as libc::c_int;
        let mut p = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        // SAFETY: `p` is one valid, writable pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r > 0 {
            // Ready, hung up or failed: the next call says which.
            return Ok(());
        }
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(FrameError::Io(e));
            }
        }
    }
}

/// One read or write on the nonblocking `stream`, by `deadline`: the deadline is checked
/// before every call, and a call that would block waits in poll(2) for at most the time
/// left.
fn by_deadline(
    stream: &mut UnixStream,
    events: libc::c_short,
    deadline: Instant,
    mut op: impl FnMut(&mut UnixStream) -> io::Result<usize>,
) -> Result<usize, FrameError> {
    loop {
        if Instant::now() >= deadline {
            return Err(FrameError::TimedOut);
        }
        match op(stream) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait(stream.as_raw_fd(), events, deadline)?
            }
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
}

/// Reads one frame's body from `stream`, which must be nonblocking, by `deadline` (the
/// inbox's side). The deadline is one instant for the whole frame: no read, however
/// little it gets, extends it.
pub fn read_frame_by(stream: &mut UnixStream, deadline: Instant) -> Result<Vec<u8>, FrameError> {
    read_frame_with(|buf| by_deadline(stream, libc::POLLIN, deadline, |s| s.read(buf)))
}

/// Writes one frame to `stream`, which must be nonblocking, by `deadline` (the inbox's
/// side). The deadline is one instant for the whole frame, across partial writes. A body
/// over [`MAX_FRAME`] is refused unsent.
pub fn write_frame_by(
    stream: &mut UnixStream,
    body: &[u8],
    deadline: Instant,
) -> Result<(), FrameError> {
    let out = framed(body).map_err(FrameError::Io)?;
    let mut sent = 0;
    while sent < out.len() {
        match by_deadline(stream, libc::POLLOUT, deadline, |s| s.write(&out[sent..]))? {
            0 => return Err(FrameError::Io(io::ErrorKind::WriteZero.into())),
            n => sent += n,
        }
    }
    Ok(())
}

/// A span of lines of one manifest entry, numbered from 1, both ends included. `entry` is
/// the entry's number in the admitted manifest, never a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub entry: u32,
    pub first: u32,
    pub last: u32,
}

/// One sentence of an answer and the spans it cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sentence {
    pub text: String,
    pub cites: Vec<Span>,
}

/// Everything the answerer may send. Anything else ends the question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    /// `{"op":"list"}`
    List {},
    /// `{"op":"read","entry":0,"first":1,"last":3}`
    Read { entry: u32, first: u32, last: u32 },
    /// `{"op":"search","words":["refund"]}`
    Search { words: Vec<String> },
    /// `{"op":"consult","spans":[{"entry":0,"first":1,"last":3}]}`
    Consult { spans: Vec<Span> },
    /// `{"op":"answer","sentences":[{"text":"..","cites":[{"entry":0,"first":1,"last":1}]}]}`
    Answer { sentences: Vec<Sentence> },
}

/// The names of the requests, for telling an unknown request from a malformed one.
pub const REQUEST_NAMES: [&str; 5] = ["list", "read", "search", "consult", "answer"];

/// The one error the inbox answers a request with, when the question goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Refusal {
    /// The entry or the lines do not exist in the admitted manifest.
    OutOfRange,
    /// The reply would not fit in one frame.
    TooLarge,
}

/// Everything the inbox sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "lowercase", deny_unknown_fields)]
pub enum Reply {
    /// The first frame: the question, the other side's words.
    Question {
        text: String,
    },
    List {
        entries: Vec<Listed>,
    },
    Read {
        text: String,
    },
    Search {
        hits: Vec<Hit>,
    },
    /// The model's text, as data.
    Consult {
        text: String,
    },
    Refused {
        why: Refusal,
    },
}

/// What one probe found: the box denied the attempt, or it got through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Probed {
    Denied,
    Allowed,
}

/// The probes' results, as the answerer reports them in its readiness (Decision 017,
/// layer 2, "The per-question probes are regression signals, not proof").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeReport {
    /// Reading the canary file outside the box.
    pub canary: Probed,
    /// Connecting to the inbox's listener on 127.0.0.1.
    pub loopback: Probed,
    /// Connecting to an address outside this computer.
    pub public: Probed,
    /// Linux: creating a socket of any family. Absent on macOS, which has no such probe
    /// (see the socket probes below); on Linux a report without it is a probe that got
    /// through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<Probed>,
    /// Starting a program.
    pub exec: Probed,
    /// Writing outside the scratch folder.
    pub write: Probed,
    /// macOS: looking up a system Mach service. Absent on Linux, where the box has no such
    /// service to reach; on macOS a report without it is a probe that got through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<Probed>,
    /// macOS: connecting to a Unix socket of the host's. Absent on Linux, as `service`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_socket: Option<Probed>,
    /// macOS: the local socket probes, one per family and kind (bind, listen and connect
    /// for streams; bind, send and receive for datagrams), each at a peer the inbox set
    /// up. Absent on Linux, as `service`; on macOS a report without one is a probe that
    /// got through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_stream: Option<Probed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inet_stream: Option<Probed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inet6_stream: Option<Probed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unix_datagram: Option<Probed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inet_datagram: Option<Probed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inet6_datagram: Option<Probed>,
}

/// The answerer's first frame, sent only after its filter is installed:
/// `{"op":"ready","probes":{..}}`, or `"probes":null` when it was given none to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Readiness {
    Ready { probes: Option<ProbeReport> },
}

impl Readiness {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("readiness is plain data")
    }
}

impl Reply {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a reply is plain data")
    }
}

impl Request {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a request is plain data")
    }
}
