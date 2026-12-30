//! The answerer of a shared link (Decision 017, layer 2, "The shape: the inbox owns
//! everything that leaves; the answerer only chooses passages").
//!
//! The answerer is a separate process with one inherited socketpair to the inbox and
//! nothing else. Over it, it may only ask to list, read and search the admitted snapshot,
//! consult the model about spans of it, and answer with cited sentences. The inbox
//! ([`serve`]) checks each request, reads every span itself from the verified snapshot,
//! builds every model request itself, enforces the question's bounds, and ends the question
//! on anything else.
//!
//! This module has the protocol and the process boundary (one process per question, with
//! exactly the socketpair passed). The operating-system box around the process is a later
//! layer, and so is release: an answer is only a [`Candidate`].

use std::time::Duration;

mod child;
mod serve;
pub mod snapshot;
pub mod wire;

pub use child::{ask, run_answerer, Run, ANSWERER_ARG};
#[cfg(feature = "test-support")]
pub use child::{ask_with_hooks, BoundaryStep, TestHooks};
pub use serve::{serve, ModelFailure, ModelRequest, ModelRoute, Passage, INSTRUCTIONS};
pub use snapshot::{Snapshot, SnapshotError};

/// The longest question, in characters (Decision 017, layer 1).
pub const MAX_QUESTION_CHARS: usize = 2000;

/// The bounds of one question. Exceeding any of them ends the question.
#[derive(Debug, Clone)]
pub struct Bounds {
    /// Model calls (`consult`) per question.
    pub consults: u32,
    /// Bytes of model requests per question, in all.
    pub model_bytes: usize,
    /// Spans in one `consult`.
    pub spans_per_consult: usize,
    /// Lines in one span, for `read` and `consult`.
    pub span_lines: u32,
    /// Words in one `search`.
    pub search_words: usize,
    /// Characters in one search word.
    pub word_chars: usize,
    /// Hits one `search` returns (a cap on the reply, not an error).
    pub search_hits: usize,
    /// Sentences in the answer.
    pub sentences: usize,
    /// Characters in one sentence.
    pub sentence_chars: usize,
    /// Citations of one sentence.
    pub cites_per_sentence: usize,
    /// Requests of any kind per question.
    pub requests: u32,
    /// The question's whole time, from the start of the answerer to its answer.
    pub total_time: Duration,
}

impl Default for Bounds {
    fn default() -> Self {
        Bounds {
            consults: 4,
            model_bytes: 64 * 1024,
            spans_per_consult: 8,
            span_lines: 200,
            search_words: 8,
            word_chars: 64,
            search_hits: 20,
            sentences: 16,
            sentence_chars: 2000,
            cites_per_sentence: 4,
            requests: 64,
            total_time: Duration::from_secs(60),
        }
    }
}

/// Why a question ended without an answer. Each is a fixed reason, with no text from
/// either side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The question was longer than [`MAX_QUESTION_CHARS`].
    QuestionTooLong,
    /// The answerer could not be started.
    StartFailed,
    /// A frame was not JSON.
    NotJson,
    /// A frame was JSON, but not a request of the schema (an extra or missing member, a
    /// value of the wrong form).
    Malformed,
    /// A frame named a request that does not exist.
    UnknownRequest,
    /// A frame announced more than the frame limit, or nothing.
    Oversized,
    /// The stream ended inside a frame.
    Truncated,
    /// The answerer closed the socket without answering.
    Closed,
    /// The question's total time ran out.
    TimedOut,
    /// The socket failed.
    Io,
    /// Too many requests.
    RequestLimit,
    /// Too many search words, or a word too long.
    SearchLimit,
    /// Too many spans in one consult, or too many lines in one span.
    SpanLimit,
    /// No model call left.
    ConsultLimit,
    /// The next model request would pass the byte budget.
    ModelBytesLimit,
    /// Too many sentences in the answer.
    SentenceLimit,
    /// A sentence empty, too long, or with no or too many citations.
    BadSentence,
    /// A citation names an entry or lines that do not exist.
    BadCitation,
    /// The link, the revision or the budget is no longer admitted.
    NotAdmitted,
    /// The snapshot's bytes no longer match the manifest.
    SnapshotChanged,
    /// The model route failed.
    ModelFailed,
}

impl Ended {
    /// The reason as a fixed code, for the record.
    pub fn code(self) -> &'static str {
        match self {
            Ended::QuestionTooLong => "question-too-long",
            Ended::StartFailed => "start-failed",
            Ended::NotJson => "not-json",
            Ended::Malformed => "malformed",
            Ended::UnknownRequest => "unknown-request",
            Ended::Oversized => "oversized",
            Ended::Truncated => "truncated",
            Ended::Closed => "closed",
            Ended::TimedOut => "timed-out",
            Ended::Io => "io",
            Ended::RequestLimit => "request-limit",
            Ended::SearchLimit => "search-limit",
            Ended::SpanLimit => "span-limit",
            Ended::ConsultLimit => "consult-limit",
            Ended::ModelBytesLimit => "model-bytes-limit",
            Ended::SentenceLimit => "sentence-limit",
            Ended::BadSentence => "bad-sentence",
            Ended::BadCitation => "bad-citation",
            Ended::NotAdmitted => "not-admitted",
            Ended::SnapshotChanged => "snapshot-changed",
            Ended::ModelFailed => "model-failed",
        }
    }
}

/// A validated citation, with its provenance written by the inbox from the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cited {
    pub entry: u32,
    pub path: String,
    pub first: u32,
    pub last: u32,
    /// The cited lines, from the verified snapshot.
    pub text: String,
}

/// One sentence of a candidate answer, as the answerer wrote it, with its citations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateSentence {
    pub text: String,
    pub cites: Vec<Cited>,
}

/// An answer whose citations all exist in the admitted manifest. Only a candidate: nothing
/// has been sent anywhere, and release is a later layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The manifest digest the citations refer to.
    pub manifest: String,
    pub sentences: Vec<CandidateSentence>,
}

/// How one question ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Answer(Candidate),
    Ended(Ended),
}
