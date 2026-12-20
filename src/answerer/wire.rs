//! The messages over the one socketpair between the inbox and the answerer (Decision 017,
//! layer 2, the typed requests).
//!
//! A frame is a 4-byte big-endian length followed by that many bytes of JSON; the length is
//! at least 1 and at most [`MAX_FRAME`]. Every message has a strict schema: an unknown
//! member, a missing one or a duplicate is refused.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

pub use super::snapshot::{Hit, Listed};

/// The largest frame body either side accepts or sends, in bytes.
pub const MAX_FRAME: usize = 64 * 1024;

/// Why a frame could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// The stream ended before the first byte of a frame.
    Closed,
    /// The stream ended inside a frame.
    Truncated,
    /// The frame announced more than [`MAX_FRAME`] bytes, or none.
    Oversized,
    /// No frame came before the read timeout.
    TimedOut,
    Io(io::Error),
}

fn classify(e: io::Error) -> FrameError {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => FrameError::TimedOut,
        _ => FrameError::Io(e),
    }
}

/// Reads exactly `buf.len()` bytes; `Ok(n)` with `n < buf.len()` when the stream ended.
fn read_full(r: &mut impl Read, buf: &mut [u8]) -> Result<usize, FrameError> {
    let mut got = 0;
    while got < buf.len() {
        match r.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(classify(e)),
        }
    }
    Ok(got)
}

/// Reads one frame's body. The body of an oversized frame is never read.
pub fn read_frame(r: &mut impl Read) -> Result<Vec<u8>, FrameError> {
    let mut head = [0u8; 4];
    match read_full(r, &mut head)? {
        0 => return Err(FrameError::Closed),
        4 => {}
        _ => return Err(FrameError::Truncated),
    }
    let len = u32::from_be_bytes(head) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(FrameError::Oversized);
    }
    let mut body = vec![0u8; len];
    if read_full(r, &mut body)? != len {
        return Err(FrameError::Truncated);
    }
    Ok(body)
}

/// Writes one frame, in one `write_all`. A body over [`MAX_FRAME`] is refused unsent.
pub fn write_frame(w: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if body.is_empty() || body.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame size out of bounds",
        ));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    w.write_all(&out)?;
    w.flush()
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
    /// Creating a socket of any family.
    pub socket: Probed,
    /// Starting a program.
    pub exec: Probed,
    /// Writing outside the scratch folder.
    pub write: Probed,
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
