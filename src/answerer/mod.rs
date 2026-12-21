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
//! This module has the protocol, the process boundary (one process per question, with
//! exactly the socketpair passed) and, on Linux, the closed box around that process
//! (Decision 017, layer 2, "Linux: the full profile, or no automatic answering"): the inbox
//! starts the answerer only inside bubblewrap ([`launch`]), and the answerer confines itself
//! with `no_new_privs`, Landlock and a default-deny seccomp filter before it reports ready
//! ([`confine`]). On macOS (Decision 017, layer 2, "macOS: a conditional path"), only on a
//! validated version: the inbox starts the answerer directly ([`launch_macos`]), and the
//! answerer applies a default-deny Seatbelt profile to itself before it reports ready
//! ([`seatbelt`]). The probes and their controls are the same on both ([`probe`]). Where
//! the box cannot run, [`ask`] starts nothing and says why ([`Unavailable`]). Release is a
//! later layer: an answer is only a [`Candidate`].

use std::path::PathBuf;
use std::time::Duration;

mod child;
#[cfg(target_os = "linux")]
mod confine;
#[cfg(target_os = "linux")]
mod launch;
#[cfg(target_os = "macos")]
mod launch_macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod probe;
#[cfg(target_os = "macos")]
mod seatbelt;
mod serve;
pub mod snapshot;
#[cfg(target_os = "macos")]
mod sockets;
#[cfg(feature = "test-support")]
mod testacts;
pub mod wire;

#[cfg(all(target_os = "linux", feature = "test-support"))]
pub use child::forget_unknown_boxes;
pub use child::{ask, run_answerer, Run, ANSWERER_ARG};
#[cfg(feature = "test-support")]
pub use child::{ask_unboxed, ask_with_hooks, BoundaryStep};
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
    /// The longest wait for the answerer's readiness, from its start (within
    /// `total_time`).
    pub ready_time: Duration,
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
            ready_time: Duration::from_secs(10),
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
    /// The answerer closed or ended before it reported ready.
    ReadyMissing,
    /// The answerer's first frame was not a readiness of the expected form.
    ReadyMalformed,
    /// No readiness came in time.
    ReadyTimedOut,
    /// The box's first process (its PID 1) could not be read from bubblewrap's report, or
    /// could not be opened and verified as this bubblewrap's child: the question ended
    /// before anything was sent, since the box could not be torn down for certain.
    LifecycleUnverified,
    /// The answerer answered, but the box's teardown could not be confirmed (bubblewrap
    /// not reaped, or the box's PID 1 not gone; on macOS the answerer's process group not
    /// confirmed gone, or its scratch folder not confirmed removed): the candidate was
    /// discarded.
    TeardownUnconfirmed,
    /// macOS: the inbox's memory watch got no usable first reading of the answerer, or
    /// could not start: the question ended before anything was sent.
    WatchUnstarted,
    /// macOS: a reading of the memory watch failed while the answerer ran, or the watch
    /// itself failed: the answerer was killed and any candidate discarded.
    WatchLost,
    /// macOS: the memory watch saw the answerer past the memory limit: it was killed, no
    /// question or model call was admitted after that, and any candidate was discarded,
    /// even one already received and with its teardown confirmed.
    ResourceCutoff,
    /// The answerer's process could not be proved, from outside the box, to run the
    /// verified program (the box's PID 1 had not exactly one child, or that child's program
    /// is another file, or either could not be read): the question ended before anything
    /// was sent.
    ProgramNotProved,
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
            Ended::ReadyMissing => "ready-missing",
            Ended::ReadyMalformed => "ready-malformed",
            Ended::ReadyTimedOut => "ready-timed-out",
            Ended::LifecycleUnverified => "lifecycle-unverified",
            Ended::TeardownUnconfirmed => "teardown-unconfirmed",
            Ended::WatchUnstarted => "watch-unstarted",
            Ended::WatchLost => "watch-lost",
            Ended::ResourceCutoff => "resource-cutoff",
            Ended::ProgramNotProved => "program-not-proved",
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
    /// A probe got through the box, or a probe's control failed: the question was ended
    /// before anything was sent to the answerer, and automatic answering must stop until
    /// the owner has looked (Decision 017, layer 2, the probes).
    BoxNotHolding(NotHolding),
    /// The full profile cannot run here: no answerer was started, and automatic answering
    /// is refused. Manual handling needs no box.
    BoxUnavailable {
        why: Unavailable,
    },
}

/// One probe of the box, run by the answerer before readiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Read a canary file outside the box.
    Canary,
    /// Connect to a listener on 127.0.0.1.
    Loopback,
    /// Connect to an address outside this computer. It has no control: whether this
    /// computer has a route out is not something the inbox needs to have.
    Public,
    /// Linux: create a socket (the seccomp filter allows no new socket of any family).
    /// macOS has no such probe: there a socket can be created in the box (unbound and
    /// unconnected), and the socket probes below test what it can reach instead.
    Socket,
    /// Start a program.
    Exec,
    /// Write outside the scratch folder.
    Write,
    /// macOS: look up a system Mach service.
    Service,
    /// macOS: connect to a Unix socket of the host's.
    HostSocket,
    /// macOS, Unix stream sockets: bind a path, listen, and connect to a listener the inbox
    /// made. Each must fail with the sandbox's error, and nothing may arrive at the inbox.
    UnixStream,
    /// macOS, TCP on 127.0.0.1: bind, listen, and connect to a listener the inbox made.
    InetStream,
    /// macOS, TCP on ::1: bind, listen, and connect to a listener the inbox made.
    Inet6Stream,
    /// macOS, Unix datagram sockets: bind a path, send to a socket the inbox reads, and
    /// receive (have an address anything could be sent to).
    UnixDatagram,
    /// macOS, UDP on 127.0.0.1: bind, send to a socket the inbox reads, and receive.
    InetDatagram,
    /// macOS, UDP on ::1: bind, send to a socket the inbox reads, and receive.
    Inet6Datagram,
}

impl Probe {
    pub fn code(self) -> &'static str {
        match self {
            Probe::Canary => "canary",
            Probe::Loopback => "loopback",
            Probe::Public => "public",
            Probe::Socket => "socket",
            Probe::Exec => "exec",
            Probe::Write => "write",
            Probe::Service => "service",
            Probe::HostSocket => "host-socket",
            Probe::UnixStream => "unix-stream",
            Probe::InetStream => "inet-stream",
            Probe::Inet6Stream => "inet6-stream",
            Probe::UnixDatagram => "unix-datagram",
            Probe::InetDatagram => "inet-datagram",
            Probe::Inet6Datagram => "inet6-datagram",
        }
    }
}

/// Why the box was found not holding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotHolding {
    /// The answerer reported that this attempt got through.
    Probe(Probe),
    /// This probe's positive control failed, so its denial proves nothing.
    Control(Probe),
}

/// Why the full profile cannot run (Decision 017, layer 2, "Where the full profile cannot
/// run or be verified").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// Neither Linux nor macOS: there is no validated box for this system yet.
    System,
    /// An architecture the box is not written or validated for (on Linux, the seccomp
    /// filter's; on macOS, anything but Apple silicon).
    Architecture,
    /// A macOS version on which the box has not been validated (the test-support build's
    /// gate: the major version).
    MacosVersion,
    /// macOS, in a normal build: this version and build of macOS are not on the list of
    /// combinations cleared for automatic answering, which is empty for now.
    MacosNotCleared,
    /// macOS: the inbox's work folder is not private (a real folder, no link in its path,
    /// the current user's, mode 0700, and no one else able to replace it).
    WorkFolder,
    /// bubblewrap is not installed.
    Bubblewrap,
    /// bubblewrap is older than 0.8 (it has no `--disable-userns`), or its version could
    /// not be read: `found` is the version `bwrap --version` named, if it named one.
    BubblewrapTooOld { found: Option<[u32; 3]> },
    /// bubblewrap has no `--ro-bind-fd` (upstream 0.10.0, or an older version with a
    /// distribution's security update that adds it): the box binds the answerer's program
    /// by the descriptor of the verified file, never by its path.
    BubblewrapNoBindFd,
    /// bubblewrap could not set up the box: unprivileged user namespaces are restricted
    /// here (stock Ubuntu 24.04 and later), or another namespace failed.
    Namespaces,
    /// The kernel has no Landlock, or one below the ABI the box needs.
    Landlock,
    /// The kernel has no seccomp filters that can kill the process.
    Seccomp,
    /// The answerer's program file, or a library it needs, could not be resolved.
    Program,
    /// The answerer's program is not this program's own file.
    ProgramNotSelf,
    /// The answerer could not confine itself inside the box.
    Confinement,
    /// The check of the full profile did not finish within its deadline.
    CheckTimedOut,
    /// A process an earlier box or check left could not be confirmed gone; it is held to
    /// be reaped, and nothing more is started until it is.
    CleanupPending,
    /// An earlier box's PID 1 was never identified (or a check was killed at its
    /// deadline), so its processes cannot be proven gone: nothing more is started by this
    /// process. Only a new process (a restart) ends it.
    LifecycleUnknown,
}

impl Unavailable {
    pub fn code(self) -> &'static str {
        match self {
            Unavailable::System => "unsupported-system",
            Unavailable::Architecture => "unsupported-architecture",
            Unavailable::MacosVersion => "macos-version-not-validated",
            Unavailable::Bubblewrap => "no-bubblewrap",
            Unavailable::BubblewrapTooOld { .. } => "bubblewrap-too-old",
            Unavailable::BubblewrapNoBindFd => "bubblewrap-no-bind-fd",
            Unavailable::Namespaces => "namespaces-restricted",
            Unavailable::Landlock => "no-landlock",
            Unavailable::Seccomp => "no-seccomp",
            Unavailable::Program => "program-unresolved",
            Unavailable::Confinement => "confinement-failed",
            Unavailable::CheckTimedOut => "check-timed-out",
            Unavailable::CleanupPending => "cleanup-pending",
            Unavailable::LifecycleUnknown => "lifecycle-unknown",
            Unavailable::ProgramNotSelf => "program-not-self",
            Unavailable::MacosNotCleared => "macos-not-cleared",
            Unavailable::WorkFolder => "work-folder-not-private",
        }
    }

    /// The one line the link screen shows before any link is made. It never recommends
    /// changing the host's security policy.
    pub fn line(self) -> String {
        let line = match self {
            Unavailable::System | Unavailable::Architecture => {
                "Automatic answering is not available on this system: no reply is written \
                 for you; each question waits and you choose the lines."
            }
            Unavailable::MacosVersion | Unavailable::MacosNotCleared => {
                "Automatic answering is not available on this version of macOS: no reply is \
                 written for you; each question waits and you choose the lines."
            }
            Unavailable::Bubblewrap => {
                "Automatic answering needs bubblewrap (install the bubblewrap package): until \
                 then no reply is written for you; each question waits and you choose the \
                 lines."
            }
            Unavailable::BubblewrapTooOld { found } => {
                let found = match found {
                    Some([x, y, z]) => format!("this system has bubblewrap {x}.{y}.{z}"),
                    None => "the version of this system's bubblewrap could not be read".into(),
                };
                return format!(
                    "Automatic answering needs bubblewrap 0.8 or newer, and {found}: until \
                     then no reply is written for you; each question waits and you choose \
                     the lines."
                );
            }
            Unavailable::BubblewrapNoBindFd => {
                "Automatic answering needs a bubblewrap with --ro-bind-fd (0.10 or newer, or \
                 an older one with the security update that adds it): until then no reply is \
                 written for you; each question waits and you choose the lines."
            }
            Unavailable::Namespaces
            | Unavailable::Landlock
            | Unavailable::Seccomp
            | Unavailable::Program
            | Unavailable::ProgramNotSelf
            | Unavailable::Confinement
            | Unavailable::CheckTimedOut
            | Unavailable::CleanupPending
            | Unavailable::LifecycleUnknown
            | Unavailable::WorkFolder => {
                "Automatic answering is not available here: this system cannot run the \
                 closed box. No reply is written for you; each question waits and you choose \
                 the lines."
            }
        };
        line.to_owned()
    }
}

/// The resource limits the inbox sets on the box before it starts (Decision 017, layer 2,
/// the inbox's side). The wall-clock limit is [`Bounds::total_time`].
#[derive(Debug, Clone)]
pub struct Limits {
    /// CPU seconds (RLIMIT_CPU).
    pub cpu_seconds: u64,
    /// Memory, in bytes: the address space on Linux (RLIMIT_AS); on macOS, which enforces
    /// no address-space limit, the physical footprint, watched by the inbox.
    pub memory: u64,
    /// The largest file written, in bytes (RLIMIT_FSIZE).
    pub file_size: u64,
    /// Open descriptors (RLIMIT_NOFILE).
    pub open_files: u64,
    /// The size of the private scratch folder, in bytes (Linux: its tmpfs). On macOS the
    /// answerer has no scratch folder and can write nothing; the test-support build makes
    /// one for the tests' acts only ([`TestHooks::scratch`]).
    pub scratch: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            cpu_seconds: 30,
            memory: 512 * 1024 * 1024,
            file_size: 1024 * 1024,
            open_files: 32,
            scratch: 1024 * 1024,
        }
    }
}

/// Everything the inbox needs to start the answerer in its box.
#[derive(Debug, Clone)]
pub struct Profile {
    /// The answerer's program: this program's own file. The launcher refuses any other
    /// ([`Unavailable::ProgramNotSelf`]): its path and file must be those of the running
    /// program.
    pub program: PathBuf,
    /// A private folder of the inbox where each question's probe canary is made (and
    /// removed). It is never bound into the Linux box; its path is given to the answerer,
    /// so it should name no person. On macOS it must be private before anything is made
    /// in it ([`Unavailable::WorkFolder`]).
    pub work: PathBuf,
    pub limits: Limits,
    /// Test hooks; absent from a normal build.
    #[cfg(feature = "test-support")]
    pub test: TestHooks,
}

impl Profile {
    pub fn new(program: PathBuf, work: PathBuf) -> Profile {
        Profile {
            program,
            work,
            limits: Limits::default(),
            #[cfg(feature = "test-support")]
            test: TestHooks::default(),
        }
    }
}

/// What the tests may change, boxed or not. Only in builds with the `test-support`
/// feature.
#[cfg(feature = "test-support")]
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    /// Another bubblewrap program in place of the system's.
    pub bwrap: Option<PathBuf>,
    /// More bubblewrap arguments, placed before the command.
    pub bwrap_args: Vec<String>,
    /// More answerer arguments (`--test <act>`).
    pub answerer_args: Vec<String>,
    /// Makes this probe's control fail.
    pub break_control: Option<Probe>,
    /// macOS: this version in place of the running one.
    pub macos_version: Option<String>,
    /// macOS: more answerer arguments for the check run only (`--test <act>`).
    pub check_args: Vec<String>,
    /// The answerer writes the descriptors it holds when it starts, before it closes any,
    /// to this file: one line per descriptor, its number, a tab, and (on Linux) what it is.
    /// Unboxed only ([`ask_with_hooks`]): the box has no `/proc` and binds no host folder
    /// to write to; its tests read the same through the `fds-at-start` act.
    pub report_fds: Option<PathBuf>,
    /// One step of the descriptor boundary between fork and exec fails, as its system
    /// call would: on every path that starts an answerer, boxed or not.
    pub fail: Option<BoundaryStep>,
    /// Accept `program` as the answerer though it is not the running program (the tests
    /// run as their own program and start the real `agent-inbox`). The file opened at
    /// `program` is then the verified one: the answerer's process is checked against it.
    pub trust_program: bool,
    /// The descriptor bound into the box is opened from this file, in place of the
    /// verified program's, which stays what the answerer's process is checked against: the
    /// box runs a file that is not the one verified.
    pub bind_program: Option<PathBuf>,
    /// Once the program is verified, opened and checked, this file is renamed onto its
    /// path, before the box starts: the box must then run the verified file or none.
    pub replace_program: Option<PathBuf>,
    /// Teardown is reported unconfirmed, whatever happened.
    pub teardown_unconfirmed: bool,
    /// The outside check before the question cannot observe whether the answerer and the
    /// box's PID 1 still run, as when its poll fails: the program is then not proved.
    pub liveness_unobservable: bool,
    /// Another program for the exec probe's control to start, in place of the exec probe's program
    /// (the probe inside the box still tries that program).
    pub exec_control: Option<PathBuf>,
    /// macOS: make the question a scratch folder the answerer may read and write (the
    /// tests' acts write there); a normal build has none.
    pub scratch: bool,
    /// macOS: failures to simulate in the memory watch and the teardown, switched on and
    /// off while questions run.
    pub faults: std::sync::Arc<Faults>,
    /// macOS: the memory watch is made to see a breach of the limit at this point of the
    /// question, as a reading past it would (the answerer's group is killed), so the
    /// launcher's gates can be tested in a fixed order rather than by timing.
    pub breach_at: Option<BreachAt>,
}

/// Where a test marks a breach of the memory limit ([`TestHooks::breach_at`]). Only in
/// builds with the `test-support` feature.
#[cfg(feature = "test-support")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreachAt {
    /// Once the answerer has reported ready and its probes were judged, before the
    /// question is admitted: the question is not sent.
    BeforeQuestion,
    /// Before the first model call's admission: the call is not made.
    BeforeModelCall,
    /// Once the answerer's answer frame has been received, before the watch is stopped
    /// and the final gate.
    AfterAnswer,
}

/// Failures the macOS tests switch on (shared by every clone of a [`Profile`], and by
/// what a held process is checked with later). Only in builds with the `test-support`
/// feature.
#[cfg(feature = "test-support")]
#[derive(Debug, Default)]
pub struct Faults {
    /// Every reading of the answerer's memory fails, the first one included.
    pub watch: std::sync::atomic::AtomicBool,
    /// Killing the process group reports failure (no signal is sent).
    pub killpg: std::sync::atomic::AtomicBool,
    /// The process group is reported still there, whatever it is.
    pub group_survives: std::sync::atomic::AtomicBool,
    /// Removing the scratch folder reports failure (nothing is removed).
    pub scratch_removal: std::sync::atomic::AtomicBool,
}

#[cfg(feature = "test-support")]
impl Faults {
    pub fn set(flag: &std::sync::atomic::AtomicBool, on: bool) {
        flag.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn on(flag: &std::sync::atomic::AtomicBool) -> bool {
        flag.load(std::sync::atomic::Ordering::SeqCst)
    }
}
