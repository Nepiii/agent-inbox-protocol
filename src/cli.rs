//! The command-line program, as a library so that it can be tested: the one-shot
//! commands (`init`, `pair ...`), the live process (`run`) and its terminal console.
//!
//! What this module must not do, and how it is kept:
//!
//! - **Secrets.** The store passphrase and the account password come from a [`Secrets`]
//!   source: the process environment if a secret manager put them there, otherwise a
//!   prompt on the terminal without echo. They are never taken from the command line
//!   and never read from or written to a file, and no access token is written to disk:
//!   every command logs in at its start, with the agent's own device ID, and keeps the
//!   token in memory. It does not log out, because in Matrix logging out deletes the
//!   device together with its keys (Client-Server API v1.19, `POST /logout`). Instead,
//!   each login with the same device ID makes the relay invalidate the tokens it gave
//!   that device before (same specification, "Relationship between access tokens and
//!   devices"), so at most the token of the last command stays valid on the relay.
//! - **Output.** Reply and fact text is printed in exactly two places: `show`, and a
//!   reply that arrived for a question the owner asked. A listing prints identifiers,
//!   type, project, revision and expiry. Errors and exit messages are fixed texts or
//!   come from the library's own error types, none of which carries content. There is
//!   no log file and no history file: lines are read from standard input as they are.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use crate::{
    agent::{Claimed, ExistingAccountFailure, IdentityOnAccount},
    envelope::{REPLY_EXT, REQUEST_EXT},
    inbox::{
        load_facts, AskedQuestion, MarkerStore, MemoryFacts, Rule, RuleTable, MAX_QUESTIONS_KEPT,
        MAX_QUESTION_PARTS, MAX_QUESTION_SHOWN,
    },
    owner::{AgentEvent, Arrival, Command, Console, NotDone, Outcome, Owner, Peer},
    release::{AlertSurface, HeldSummary, ItemKey, Released},
    requester::{GrantEnd, GrantSpec},
    transport::Method,
    Acceptance, Agent, AgentError, HttpTransport, Invite, Transport, TransportError,
};

/// Name of the environment variable a secret manager may set for the store passphrase.
pub const STORE_PASSPHRASE: &str = "AGENT_INBOX_STORE_PASSPHRASE";
/// Name of the environment variable a secret manager may set for the account password.
pub const ACCOUNT_PASSWORD: &str = "AGENT_INBOX_ACCOUNT_PASSWORD";
/// The relay operator's invitation, for a relay that registers by invitation only
/// (Decision 009): a secret, as the other two are.
pub const REGISTRATION_TOKEN: &str = "AGENT_INBOX_REGISTRATION_TOKEN";

const CS: &str = "/_matrix/client/v3";

/// What goes wrong in a command, as the user is told, and its class, which is the
/// program's exit code. Never contains reply, fact or question text, a passphrase, a
/// password or a token.
#[derive(Debug)]
pub struct Failure(pub String, pub Exit, pub &'static str);

/// The fixed error codes (Decision 005, 3b): one per refusal a person can meet, printed
/// with it and counted (if the person agreed to count) under it. `other` is every refusal
/// without a code of its own. The list is also `--help --json`'s `usage.errors`, and
/// `docs/spec/v0.1/usage-codes.json`, which `scripts/cli-docs-check.sh` compares.
pub const ERROR_CODES: &[(&str, &str)] = &[
    (
        "relay-unreachable",
        "the relay did not answer in time, or could not be connected to",
    ),
    (
        "relay-not-a-relay",
        "something answered, but not as a relay does",
    ),
    (
        "relay-address-refused",
        "the relay address is not one the program accepts",
    ),
    (
        "relay-ca-refused",
        "the pinned relay CA is missing, changed, or not a usable certificate",
    ),
    (
        "relay-binding-mismatch",
        "config.json names another relay than the account's; nothing was sent",
    ),
    ("name-taken", "the user name is already taken on the relay"),
    (
        "registration-closed",
        "the relay does not let the program create an account now (ask its operator for an invitation)",
    ),
    (
        "invitation-refused",
        "the relay did not accept the invitation (it may be used, expired or revoked)",
    ),
    (
        "relay-access-refused",
        "the relay refused this address (it may not be open to it yet)",
    ),
    (
        "account-in-use",
        "the existing account is not one made for this inbox alone (another device, an identity, or an unclear answer)",
    ),
    (
        "store-passphrase-wrong",
        "the passphrase does not open the inbox's store",
    ),
    ("secret-missing", "a secret was not given, or was empty"),
    (
        "stored-password-unusable",
        "the relay password this inbox keeps is missing, unreadable, or not for its account and relay; nothing was sent",
    ),
    ("store-in-use", "another process has the inbox open"),
    (
        "store-unsafe",
        "the inbox's folder can be entered or changed by others",
    ),
    ("no-inbox-here", "this folder holds no inbox"),
    ("inbox-exists", "this folder already holds an inbox"),
    (
        "code-mismatch",
        "the pairing code was not confirmed, or --code did not match",
    ),
    (
        "pairing-file-invalid",
        "the invite or acceptance is not valid, or not of the expected kind",
    ),
    ("invite-expired", "the invite has expired"),
    ("invite-used", "the invite is unknown here, or already used"),
    (
        "pairing-not-active",
        "the pairing is not active (awaiting its room, suspended or revoked)",
    ),
    (
        "endpoint-not-answering",
        "the inbox's agent endpoint did not answer (run --agent)",
    ),
    (
        "agent-endpoint-path-too-long",
        "the agent endpoint's socket path would not fit a socket address (the message says the way out for run or connect)",
    ),
    (
        "program-path-refused",
        "a harness should not keep this program's path",
    ),
    ("other", "any other refusal"),
];

/// The steps a usage report may say were reached (Decision 005, 3b), each defined.
pub const USAGE_STEPS: &[(&str, &str)] = &[
    ("setup", "an inbox was made (setup or init)"),
    ("paired", "pair accept or pair confirm succeeded"),
    ("run", "run started its owner loop"),
    (
        "answered",
        "this inbox received an answer to a question it asked",
    ),
    (
        "agent-connected",
        "connect's probe of the agent endpoint answered",
    ),
];

/// The platforms a usage report may name, and its count buckets (Decision 005, 3b).
pub const USAGE_PLATFORMS: &[&str] = &["linux-x86_64", "linux-aarch64", "macos-arm64"];
pub const USAGE_BUCKETS: &[&str] = &["1", "2-5", "6+"];
/// The usage report's format, as `usage-codes.json` names it.
pub const USAGE_FORMAT: &str = "agent-inbox-usage-1";

/// The usage codes as one object: `--help --json`'s `usage`, and exactly the content of
/// `docs/spec/v0.1/usage-codes.json`.
pub fn usage_codes() -> Value {
    json!({
        "format": USAGE_FORMAT,
        "errors": ERROR_CODES.iter().map(|(code, meaning)| json!({"code": code, "meaning": meaning})).collect::<Vec<_>>(),
        "steps": USAGE_STEPS.iter().map(|(step, meaning)| json!({"step": step, "meaning": meaning})).collect::<Vec<_>>(),
        "platforms": USAGE_PLATFORMS,
        "buckets": USAGE_BUCKETS,
    })
}

/// The class of a failure: the program's exit code (0 is success). Stable for scripts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// Refused: a usage error, input that is not valid, or a rule.
    Refused = 1,
    /// The relay (or another needed service) could not be reached.
    Unavailable = 2,
    /// A secret is missing, empty, not valid text, or does not open the store.
    Secret = 3,
    /// The store is in use by another process (one writer per store).
    Busy = 4,
}

impl Failure {
    pub fn refused(text: impl Into<String>) -> Self {
        Self(text.into(), Exit::Refused, "other")
    }
    pub fn secret(text: impl Into<String>) -> Self {
        Self(text.into(), Exit::Secret, "secret-missing")
    }
    /// The same failure, with its error code from [`ERROR_CODES`].
    pub fn code(mut self, code: &'static str) -> Self {
        debug_assert!(ERROR_CODES.iter().any(|(c, _)| *c == code), "{code}");
        self.2 = code;
        self
    }
}

/// The error code of an agent error (Decision 005), by its type alone, never by its text.
fn agent_error_code(e: &AgentError) -> &'static str {
    match e {
        AgentError::StorePassphrase => "store-passphrase-wrong",
        AgentError::StoreBusy => "store-in-use",
        AgentError::AccountInUse(_) | AgentError::AccountUnclear(_) => "account-in-use",
        AgentError::UnknownInvite => "invite-used",
        AgentError::InviteExpired => "invite-expired",
        AgentError::InvalidPairingInput(_) => "pairing-file-invalid",
        AgentError::PairingNotActive => "pairing-not-active",
        AgentError::Transport(t) => transport_error_code(t),
        AgentError::StoreUnsafe(_) => "store-unsafe",
        AgentError::NoStore => "no-inbox-here",
        _ => "other",
    }
}

fn transport_error_code(e: &TransportError) -> &'static str {
    match e {
        TransportError::Unreachable(_) => "relay-unreachable",
        TransportError::NotJson => "relay-not-a-relay",
        TransportError::AddressRefused(_) => "relay-address-refused",
        _ => "other",
    }
}

/// A refused endpoint path, with its code: `agent-endpoint-path-too-long` for a socket
/// path that would not fit, by the error's type, and then `advice`: the way out, which
/// differs between run and connect.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn endpoint_path_failure(
    what: &str,
    why: crate::endpoint::SocketPathError,
    advice: &str,
) -> Failure {
    match why {
        crate::endpoint::SocketPathError::TooLong(_) => {
            Failure::refused(format!("{what}: {why} {advice}")).code("agent-endpoint-path-too-long")
        }
        crate::endpoint::SocketPathError::NotAbsolute(_) => {
            Failure::refused(format!("{what}: {why}"))
        }
    }
}

/// run's way out of a socket path that would not fit.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const RUN_PATH_ADVICE: &str =
    "Use a shorter folder, or run --agent-endpoint with a short private directory instead of --agent.";

/// connect's: it always uses the inbox's own endpoint, so only a shorter inbox path helps,
/// or the bridge added by hand for an endpoint elsewhere.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const CONNECT_PATH_ADVICE: &str = "connect uses the inbox's own endpoint (agent/inbox.sock in the inbox folder): \
     move the inbox to a shorter path, or run --agent-endpoint with a short directory and add the bridge to your \
     harness by hand (docs/cli.md, Connecting Claude Code or Codex).";

impl<E: std::error::Error + 'static> From<E> for Failure {
    fn from(e: E) -> Self {
        let any: &dyn std::any::Any = &e;
        let exit = match any.downcast_ref::<AgentError>() {
            Some(AgentError::StorePassphrase) => Exit::Secret,
            Some(AgentError::StoreBusy) => Exit::Busy,
            Some(AgentError::Transport(TransportError::Unreachable(_))) => Exit::Unavailable,
            _ => match any.downcast_ref::<TransportError>() {
                Some(TransportError::Unreachable(_)) => Exit::Unavailable,
                _ => Exit::Refused,
            },
        };
        let code = match (
            any.downcast_ref::<AgentError>(),
            any.downcast_ref::<TransportError>(),
        ) {
            (Some(agent), _) => agent_error_code(agent),
            (_, Some(transport)) => transport_error_code(transport),
            _ => "other",
        };
        Self(e.to_string(), exit, code)
    }
}

/// The longest invite or acceptance line `pair accept` and `pair confirm` read when it is
/// pasted on a terminal, in bytes: the same bound as a file or piped input
/// ([`crate::pairfile::MAX_PAIRING_FILE`]). A real one is under 1 KiB.
pub const MAX_PAIRING_LINE: usize = crate::pairfile::MAX_PAIRING_FILE;

/// One invite or acceptance line, read only up to [`MAX_PAIRING_LINE`] bytes. Over it, or
/// not text, it is refused by name; the rest of the input is not read.
pub fn read_pairing_line(input: &mut impl std::io::BufRead, what: &str) -> Result<String, Failure> {
    use crate::lines::{read_line_within, LineRead};
    match read_line_within(input, MAX_PAIRING_LINE)? {
        LineRead::Line(line) => Ok(line),
        LineRead::End => Ok(String::new()),
        LineRead::TooLong => fail(format!(
            "that is not an {what}: it is longer than {MAX_PAIRING_LINE} bytes"
        )),
        LineRead::NotText => fail(format!("that is not an {what}: it is not text")),
    }
}

fn fail<T>(text: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::refused(text))
}

/// `--text` (Decision 011, A) is for a person at a terminal, who pastes a block or gets one
/// to paste: not with `--json` or `--non-interactive`, and not with a file in or out.
fn pasted_text(text: bool, mode: Mode, out: bool, file_in: bool) -> Result<bool, Failure> {
    if !text {
        return Ok(false);
    }
    if mode.json || mode.non_interactive {
        return fail("--text is for a person at a terminal; scripts give the file, or its bytes on standard input");
    }
    if out || file_in {
        return fail("--text is instead of a file: give --text, or a file, not both");
    }
    Ok(true)
}

/// The marks a terminal puts around pasted text once bracketed paste is on.
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// The longest typed answer to a code's question.
const MAX_ANSWER: usize = 64;

/// The controlling terminal for one pasted-block exchange (Decision 011, A), opened by
/// this for reading and writing: its mode, every read, every write and every flush use
/// this one descriptor, so the prompt, the block and the answer are on the same terminal.
/// From before the block is pasted until the answer to its code's question is read,
/// bracketed paste is on (the terminal marks every paste with [`PASTE_START`] and
/// [`PASTE_END`]) and input is taken as it comes, not echoed. It is never switched off in
/// between, so a paste at any moment of the exchange, the question's included, arrives
/// marked. Everything is put back when this is dropped. If the terminal cannot be put in
/// that mode, nothing is read.
#[cfg(unix)]
pub struct PasteTerminal {
    saved: libc::termios,
    tty: std::fs::File,
    /// The same controlling terminal, opened again for reading only and without blocking:
    /// a read after the terminal was found ready returns at once even if its input was
    /// flushed meanwhile (Ctrl-C), and the wait goes back to both descriptors.
    input: std::fs::File,
    /// The read end of a pipe whose write end is a [`PasteCancel`]: every read waits on it
    /// too, and ends as soon as it is readable.
    cancel: std::fs::File,
    cancel_write: Option<std::fs::File>,
    /// The input was ended (Ctrl-D) in place of a paste.
    ended: bool,
}

/// Ends a [`PasteTerminal`]'s wait for input at once, from another thread: its read
/// returns, the exchange is refused, and the terminal is put back when it is dropped.
#[cfg(unix)]
pub struct PasteCancel(std::fs::File);

#[cfg(unix)]
impl PasteCancel {
    pub fn cancel(&self) {
        let _ = (&self.0).write_all(b"x");
    }
}

/// The code question's second asking, after a pasted block and an empty first answer: in
/// the session, and for `pair accept --text` and `pair confirm --text`.
pub const PASTED_AGAIN: &str = "No answer yet, so nothing is decided.\nType y if every digit is the same. n or Return cancels. [y/N]\n";

/// How many reads [`drop_waiting`] makes at most: 64 KiB, more than a terminal holds.
#[cfg(unix)]
const DROP_READS: usize = 16;

/// Reads and drops what the terminal holds now, without waiting for more. An escape
/// sequence or Ctrl-D among it refuses the answer; so does a read that fails, and input
/// that does not end: a pairing that is being stopped never waits for it.
#[cfg(unix)]
fn drop_waiting(mut input: impl std::io::Read) -> Result<(), Failure> {
    let pasted = || answer_refused(ANSWER_PASTED);
    let mut chunk = [0u8; 4096];
    for _ in 0..DROP_READS {
        match input.read(&mut chunk) {
            Ok(0) => return Err(answer_refused("no answer was typed")),
            Ok(n) if chunk[..n].contains(&0x1b) => return Err(pasted()),
            Ok(n) if chunk[..n].contains(&0x04) => {
                return Err(answer_refused("no answer was typed"))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(answer_refused("no answer was typed")),
        }
    }
    Err(pasted())
}

/// A code question's answer that was pasted, as the one-line error says it.
#[cfg(unix)]
const ANSWER_PASTED: &str = "the answer was pasted, not typed: type the answer yourself";
/// Its last words, which the inbox replaces with the command to type.
const ANSWER_PASTED_HOW: &str = ": type the answer yourself";

/// The inbox has no contact: said when it opens, and by `contacts`.
const NO_CONTACTS: &str =
    "No contacts yet.\nTo add one, type:  invite  (or  accept  if you were sent a block)";

/// Stops at the question for a contact's name. No name can be this one
/// ([`crate::names::check`] refuses `/`); plain words such as `stop` are names.
const NAME_CANCEL: &str = "/cancel";

/// Return alone at the question for a fact's source: it is asked again, with the way to stop
/// ([`NAME_CANCEL`]).
const SOURCE_NEEDED: &str =
    "A source is needed. Type a short label, like \"order email\", or /cancel to stop:";

/// Anything but a date at the question for the source's date: the same.
const DATE_NEEDED: &str =
    "A date is needed.\nType it as year-month-day, like 2029-12-01, or /cancel to stop:";

/// How a refused answer's one-line error ends.
const NOTHING_DONE: &str = ", so nothing was done";

/// A code question's answer that decides nothing, and why.
#[cfg(unix)]
fn answer_refused(why: &str) -> Failure {
    Failure::refused(format!("{why}{NOTHING_DONE}")).code("code-mismatch")
}

/// Why a block that did not come as a marked paste is refused, in a one-line error; and the
/// same as the inbox says it, within 80 characters a line.
#[cfg(unix)]
/// Why no block was read when the wait for it was ended.
const NOTHING_PASTED: &str = "nothing was pasted";
const TYPED_BLOCK: &str = "it was typed, or this terminal does not mark a paste: paste the whole block at once, in a terminal that marks pastes (macOS Terminal, iTerm2 and most Linux terminals do)";
#[cfg(unix)]
const TYPED_BLOCK_LINES: &str = "It was typed, or this terminal does not mark a paste.\nPaste the whole block at once, in a terminal that marks pastes\n(macOS Terminal, iTerm2 and most Linux terminals do).";

/// A pipe, both ends closed on exec.
#[cfg(unix)]
fn cancel_pipe() -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    // SAFETY: pipe writes two descriptors into `fds` on success.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        // SAFETY: fcntl on a descriptor pipe just made.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // SAFETY: each descriptor is new and owned by the File made from it alone.
    Ok(unsafe {
        (
            std::fs::File::from_raw_fd(fds[0]),
            std::fs::File::from_raw_fd(fds[1]),
        )
    })
}

#[cfg(unix)]
impl PasteTerminal {
    /// Opens the controlling terminal. `input`, if given, is the descriptor the caller
    /// reads its owner's input from (standard input, or the session's terminal): unless it
    /// is that same terminal device, nothing is opened, so another terminal can never
    /// supply the answer to a question shown on this one.
    pub fn open(input: Option<std::os::fd::RawFd>) -> Result<Self, Failure> {
        use std::os::fd::AsRawFd;
        let not_terminal =
            || Failure::refused("a pasted block is read from a terminal only; nothing was done");
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|_| not_terminal())?;
        let fd = tty.as_raw_fd();
        // `/dev/tty` is this process's controlling terminal. The caller's input must be that
        // same terminal: tcgetpgrp answers only for the controlling terminal of the calling
        // process, and fails (ENOTTY) for any other terminal or anything that is not one.
        if let Some(input) = input {
            // SAFETY: tcgetpgrp only queries the descriptor.
            if unsafe { libc::tcgetpgrp(input) } < 0 {
                return Err(Failure::refused(
                    "the input is not this window's own terminal, so a pasted block is not read from it; nothing was done",
                ));
            }
        }
        // SAFETY: tcgetattr writes one termios into the zeroed value on success.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
            return Err(not_terminal());
        }
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: a valid termios for a descriptor tcgetattr accepted.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } != 0 {
            return Err(not_terminal());
        }
        let input = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open("/dev/tty")
        };
        let input = input.map_err(|_| {
            // SAFETY: the termios tcgetattr gave for this descriptor.
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &saved) };
            not_terminal()
        })?;
        let (cancel, cancel_write) = cancel_pipe().map_err(|_| {
            // SAFETY: the termios tcgetattr gave for this descriptor.
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &saved) };
            not_terminal()
        })?;
        let terminal = Self {
            saved,
            tty,
            input,
            cancel,
            cancel_write: Some(cancel_write),
            ended: false,
        };
        if !terminal.say("\x1b[?2004h") {
            return Err(not_terminal());
        }
        Ok(terminal)
    }

    /// Writes `text` to the terminal; `true` only if all of it was written and flushed.
    pub fn say(&self, text: &str) -> bool {
        (&self.tty)
            .write_all(text.as_bytes())
            .and_then(|()| (&self.tty).flush())
            .is_ok()
    }

    fn fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.tty.as_raw_fd()
    }

    /// What ends this terminal's wait for input from another thread. Given once.
    pub fn canceller(&mut self) -> Option<PasteCancel> {
        self.cancel_write.take().map(PasteCancel)
    }

    /// Reads what the terminal has, waiting for it, unless the [`PasteCancel`] fires first:
    /// then nothing more is read from the terminal.
    fn read(&self, chunk: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        loop {
            let mut wait = [
                libc::pollfd {
                    fd: self.input.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.cancel.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: two valid pollfds.
            let ready = unsafe { libc::poll(wait.as_mut_ptr(), 2, -1) };
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if wait[1].revents != 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "stopped",
                ));
            }
            if wait[0].revents == 0 {
                continue;
            }
            // Never blocks: if the input went away since it was ready, wait again for
            // both the terminal and the cancel.
            // SAFETY: `chunk` is a valid, writable buffer of its length.
            let n = unsafe {
                libc::read(
                    self.input.as_raw_fd(),
                    chunk.as_mut_ptr().cast(),
                    chunk.len(),
                )
            };
            if n >= 0 {
                return Ok(n as usize);
            }
            let error = std::io::Error::last_os_error();
            match error.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => continue,
                _ => return Err(error),
            }
        }
    }

    /// The pasted block: it must arrive as one paste, between the marks, and be exactly one
    /// block of `kind`. Anything typed before the paste, anything after its end mark, and
    /// input with no marks (a terminal that does not mark pastes) refuse it: where a paste
    /// cannot be told from typing, nothing is accepted. The read is bounded as it goes.
    /// Afterwards, the terminal's waiting input is discarded.
    pub fn block(&mut self, kind: crate::pairfile::Kind) -> Result<Vec<u8>, Failure> {
        self.framed(false, |text| crate::pairtext::decode(kind, text))
            .map_err(|why| {
                Failure::refused(format!("that is not an {} block: {why}", kind.word()))
                    .code("pairing-file-invalid")
            })
    }

    /// One paste, and what `decode` makes of it. With `return_stops`, a Return before
    /// anything was pasted ends the wait.
    fn framed<D>(
        &mut self,
        return_stops: bool,
        decode: impl FnOnce(&[u8]) -> Result<D, String>,
    ) -> Result<D, String> {
        let refused = |why: String| why;
        let mut got: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let read = loop {
            let n = match self.read(&mut chunk) {
                Ok(n) => n,
                Err(e) => break Err(refused(format!("it could not be read ({e})"))),
            };
            if n == 0 {
                break Err(refused("the input ended".into()));
            }
            got.extend_from_slice(&chunk[..n]);
            // Line ends typed before the paste are let through; nothing else is.
            let start = got
                .iter()
                .position(|b| !matches!(b, b'\r' | b'\n'))
                .unwrap_or(got.len());
            let head = &got[start..];
            if return_stops && head.is_empty() {
                break Err(NOTHING_PASTED.into());
            }
            let seen = head.len().min(PASTE_START.len());
            if head[..seen] != PASTE_START[..seen] {
                break Err(if head.first() == Some(&0x04) {
                    self.ended = true;
                    refused(NOTHING_PASTED.into())
                } else {
                    refused(TYPED_BLOCK.into())
                });
            }
            if got.len() > crate::pairtext::MAX_TEXT + 64 {
                break Err(refused(format!(
                    "it is longer than {} bytes",
                    crate::pairtext::MAX_TEXT
                )));
            }
            if head.len() < PASTE_START.len() {
                continue;
            }
            let inner = &head[PASTE_START.len()..];
            let Some(end) = find(inner, PASTE_END) else {
                continue;
            };
            if find(&inner[..end], PASTE_START).is_some() {
                break Err(refused("it holds more than one paste".into()));
            }
            if !inner[end + PASTE_END.len()..].is_empty() {
                break Err(refused("something came after the paste".into()));
            }
            break decode(&inner[..end]);
        };
        discard_pending_input(self.fd());
        read
    }

    /// The typed answer to the code's question: one completed line of at most
    /// [`MAX_ANSWER`] printable characters, echoed as it is typed. Anything else refuses it
    /// and nothing is decided: the end of input, a read error or Ctrl-D before the line
    /// ends; a paste or any escape sequence, however it is timed; a character that cannot be
    /// typed here; a longer line.
    ///
    /// An empty line, or one of spaces only, is asked about once more, with `again` (a
    /// Return pressed out of habit after the paste answers the first question). Whatever
    /// was waiting before `again` was written in full does not count: it is read and
    /// dropped, and refuses the answer if any of it is an escape sequence or Ctrl-D, so that
    /// a paste cut in two is never taken for typing. The second answer is final: an empty one
    /// is returned as it is. Afterwards, the terminal's waiting input is discarded.
    pub fn answer(&mut self, again: &str) -> Result<String, Failure> {
        let first = self.typed_line();
        let read = match first {
            Ok(line) if line.is_empty() => {
                if !self.say(again) {
                    Err(answer_refused("the question could not be shown again"))
                } else {
                    drop_waiting(&self.input).and_then(|()| self.typed_line())
                }
            }
            first => first,
        };
        discard_pending_input(self.fd());
        read
    }

    /// One line as [`PasteTerminal::answer`] takes it, trimmed.
    fn typed_line(&mut self) -> Result<String, Failure> {
        let refused = answer_refused;
        let mut line: Vec<u8> = Vec::new();
        let mut byte = [0u8; 1];
        let read = loop {
            match self.read(&mut byte) {
                Ok(1) => {}
                _ => break Err(refused("no answer was typed")),
            }
            match byte[0] {
                b'\r' | b'\n' => break Ok(String::from_utf8_lossy(&line).trim().to_owned()),
                0x04 => break Err(refused("no answer was typed")),
                0x1b => break Err(refused(ANSWER_PASTED)),
                0x7f | 0x08 => {
                    if line.pop().is_some() {
                        self.say("\x08 \x08");
                    }
                }
                b @ b' '..=b'~' => {
                    if line.len() >= MAX_ANSWER {
                        break Err(refused("the answer is too long"));
                    }
                    line.push(b);
                    self.say(std::str::from_utf8(&[b]).unwrap_or_default());
                }
                _ => {
                    break Err(refused(
                        "the answer holds a character that cannot be typed here",
                    ))
                }
            }
        };
        self.say("\n");
        read
    }

    /// Asks `question` (written in full first, or nothing is read) and reads the typed
    /// answer, for [`check_pairing`]. A refused answer is said, and counts as no: it is
    /// returned as an empty one, which is never asked about again.
    pub fn ask(&mut self, question: &str) -> std::io::Result<String> {
        if !self.say(question) {
            return Err(std::io::Error::other("the question could not be shown"));
        }
        match self.answer(PASTED_AGAIN) {
            Ok(answer) => Ok(answer),
            Err(Failure(why, ..)) => {
                self.say(&format!("{why}\n"));
                Ok(String::new())
            }
        }
    }
}

#[cfg(unix)]
impl Drop for PasteTerminal {
    fn drop(&mut self) {
        self.say("\x1b[?2004l");
        // SAFETY: the termios tcgetattr gave for this descriptor.
        unsafe {
            libc::tcsetattr(self.fd(), libc::TCSANOW, &self.saved);
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Whether this is a terminal, and this program is the one in front in it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_live_terminal(fd: Option<std::os::fd::RawFd>) -> bool {
    // SAFETY: these only ask about a descriptor and this process.
    fd.is_some_and(|fd| unsafe { libc::isatty(fd) == 1 && libc::tcgetpgrp(fd) == libc::getpgrp() })
}

/// Whether this window came over ssh, or is in tmux or screen.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn may_be_shared() -> bool {
    let signs = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "TMUX", "STY"];
    signs.iter().any(|name| std::env::var_os(name).is_some())
}

/// Discards what was typed on the terminal `fd` and not read yet, an unfinished line
/// included; `false` if that failed.
fn discarded_waiting_input(fd: std::os::fd::RawFd) -> bool {
    // SAFETY: tcflush only discards queued input on a descriptor.
    unsafe { libc::tcflush(fd, libc::TCIFLUSH) == 0 }
}

/// Discards whatever input is waiting on `fd` and on the owner's terminal, so that nothing
/// pasted can answer the next question.
#[cfg(unix)]
pub fn discard_pending_input(fd: std::os::fd::RawFd) {
    // SAFETY: tcflush only discards queued input on a descriptor; errors are ignored
    // (not a terminal).
    unsafe {
        libc::tcflush(fd, libc::TCIFLUSH);
    }
    if let Ok(tty) = std::fs::File::open("/dev/tty") {
        use std::os::fd::AsRawFd;
        // SAFETY: as above, on the terminal just opened.
        unsafe {
            libc::tcflush(tty.as_raw_fd(), libc::TCIFLUSH);
        }
    }
}

// ---- secrets ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secret {
    StorePassphrase,
    AccountPassword,
    /// Asked for only when the relay asks for an invitation (Decision 009, 2a).
    RegistrationToken,
}

impl Secret {
    pub fn variable(self) -> &'static str {
        match self {
            Self::StorePassphrase => STORE_PASSPHRASE,
            Self::AccountPassword => ACCOUNT_PASSWORD,
            Self::RegistrationToken => REGISTRATION_TOKEN,
        }
    }
    /// What a refusal calls it when nothing was typed: `nothing was typed for <this>`.
    fn named(self) -> &'static str {
        match self {
            Self::StorePassphrase => "your inbox's passphrase",
            Self::AccountPassword => "the password for your relay account (not shown)",
            Self::RegistrationToken => "the invitation from the relay's operator (not shown)",
        }
    }
    fn prompt(self) -> &'static str {
        match self {
            Self::StorePassphrase => "Your inbox's passphrase (not shown): ",
            Self::AccountPassword => "Password for your relay account (not shown): ",
            Self::RegistrationToken => "Invitation from the relay's operator (not shown): ",
        }
    }
}

/// Where a command gets its two secrets from.
pub trait Secrets {
    fn get(&mut self, secret: Secret) -> Result<String, Failure>;
}

/// The real source: the environment variable if it is set, otherwise the terminal.
///
/// Both variables are taken out of this process's environment together, when it starts
/// ([`EnvOrTerminal::from_environment`]), so that nothing it starts inherits either of
/// them, not even while it asks for the other. That is all the removal does: on Linux the
/// environment a process was started with stays readable in `/proc/<pid>/environ` to
/// the same user and to root for as long as the process lives. The variables are meant
/// for a secret manager that injects them into this one process.
pub struct EnvOrTerminal {
    /// What the environment held for each secret, taken out of it at once.
    injected: [(Secret, Option<Result<String, Failure>>); 3],
    /// Never open the terminal: a secret not in the environment fails at once.
    non_interactive: bool,
}

impl EnvOrTerminal {
    /// Takes both secret variables out of this process's environment, at once and
    /// before anything else can start a process or ask on the terminal, and keeps what
    /// they held. A value that is not valid text is kept as a refusal that names the
    /// variable and not the value. To be called first thing, while the process has no
    /// other threads.
    pub fn from_environment() -> Self {
        let take = |secret: Secret| {
            let value = std::env::var_os(secret.variable());
            if value.is_some() {
                // SAFETY of the call: made at start-up, before other threads exist.
                std::env::remove_var(secret.variable());
            }
            value.map(|value| match value.into_string() {
                Ok(text) if text.is_empty() => Err(Failure::secret(format!(
                    "{} is set but empty",
                    secret.variable()
                ))),
                Ok(text) => Ok(text),
                Err(_) => Err(Failure::secret(format!(
                    "{} is set but is not valid text",
                    secret.variable()
                ))),
            })
        };
        Self {
            injected: [
                (Secret::StorePassphrase, take(Secret::StorePassphrase)),
                (Secret::AccountPassword, take(Secret::AccountPassword)),
                (Secret::RegistrationToken, take(Secret::RegistrationToken)),
            ],
            non_interactive: false,
        }
    }

    /// From now on, never opens the terminal (#71, `--non-interactive`): a secret that
    /// is not in the environment is refused at once, by its variable's name.
    pub fn non_interactive(mut self) -> Self {
        self.non_interactive = true;
        self
    }
}

impl Secrets for EnvOrTerminal {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        // A malformed injected value for this secret is refused, without asking. A
        // malformed value of the other secret does not stand in the way of this one.
        let malformed = self
            .injected
            .iter()
            .find_map(|(kind, injected)| match injected {
                Some(Err(Failure(why, ..))) if *kind == secret => Some(why.clone()),
                _ => None,
            });
        if let Some(why) = malformed {
            return Err(Failure::secret(why));
        }
        if let Some((_, slot)) = self.injected.iter_mut().find(|(kind, _)| *kind == secret) {
            if let Some(Ok(value)) = slot.take() {
                return Ok(value);
            }
        }
        if self.non_interactive {
            return Err(Failure::secret(format!(
                "{} is not set, and nothing is asked in non-interactive mode",
                secret.variable()
            )));
        }
        let typed = prompt_without_echo(secret.prompt()).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                Failure::secret(format!("nothing was typed for {}", secret.named()))
            } else {
                Failure::secret(format!(
                    "no terminal to ask on, and {} is not set",
                    secret.variable()
                ))
            }
        })?;
        if typed.is_empty() {
            return Err(Failure::secret(format!(
                "nothing was typed for {}",
                secret.named()
            )));
        }
        Ok(typed)
    }
}

/// Asks on the controlling terminal with echo switched off, by the terminal's own
/// `stty`, before the question is shown: nothing typed after the question appears is
/// echoed. The terminal's settings are saved first and put back however the reading
/// ends (an error included). Nothing typed is written anywhere. Not covered: a signal
/// that ends the process while it waits leaves echo off.
fn prompt_without_echo(prompt: &str) -> std::io::Result<String> {
    prompt_without_echo_then(prompt, |_| Ok(()))
}

/// The same, with `ready` called once the question is shown, before the answer is read.
fn prompt_without_echo_then(
    prompt: &str,
    ready: impl Fn(&std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<String> {
    use std::io::BufRead;
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    let stty = |args: &[&str]| -> std::io::Result<std::process::Output> {
        crate::forkguard::output(
            std::process::Command::new("stty")
                .args(args)
                .stdin(tty.try_clone()?)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null()),
        )
    };
    let saved = stty(&["-g"])?;
    if !saved.status.success() {
        return Err(std::io::Error::other(
            "the terminal's settings cannot be read",
        ));
    }
    let saved = String::from_utf8_lossy(&saved.stdout).trim().to_owned();
    // Puts the saved settings back when this function returns, whatever happens.
    struct Restore<'a, F: Fn(&[&str]) -> std::io::Result<std::process::Output>>(&'a F, String);
    impl<F: Fn(&[&str]) -> std::io::Result<std::process::Output>> Drop for Restore<'_, F> {
        fn drop(&mut self) {
            let _ = (self.0)(&[self.1.as_str()]);
        }
    }
    let _restore = Restore(&stty, saved);
    if !stty(&["-echo"])?.status.success() {
        return Err(std::io::Error::other(
            "the terminal's echo cannot be switched off",
        ));
    }
    (&tty).write_all(prompt.as_bytes())?;
    ready(&tty)?;
    let mut line = String::new();
    let read = std::io::BufReader::new(&tty).read_line(&mut line);
    (&tty).write_all(b"\n")?;
    // Nothing read at all is the end of input (Ctrl-D), not an empty secret. The
    // terminal's settings are put back on return either way.
    if read? == 0 {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

// ---- the owner's directory -----------------------------------------------------------------

/// What is not secret about an owner's agent. Kept as `config.json` in its directory.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub relay: String,
    pub user_id: String,
    pub device_id: String,
    /// The SHA-256 of the relay's pinned CA (`relay-ca.pem` beside this file), when the
    /// inbox trusts that CA only (Decision 004). Absent: the system's trust store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_ca_sha256: Option<String>,
    /// Decision 015, 1 ("One secret"): `setup` generated this inbox's relay password and
    /// keeps it in the store, under the passphrase. Then every opening uses the kept one and
    /// never asks for it; without its record, opening fails closed. Absent (false) in every
    /// other inbox, which asks for the password as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_password_kept: bool,
}

/// The pinned CA's file in the inbox directory (Decision 004).
pub const RELAY_CA_FILE: &str = "relay-ca.pem";

/// The relay `config.json` names, with its trust: the system's store, or the CA in
/// `relay-ca.pem`, which must be there, readable, exactly one certificate, and hash to the
/// fingerprint `config.json` gives. Anything else is refused, never system trust instead.
pub fn config_relay(dir: &Path, config: &Config) -> Result<crate::relay::Relay, Failure> {
    use crate::relay::{Origin, Relay, Trust};
    let origin = Origin::parse(&config.relay).map_err(|why| {
        Failure::refused(format!("config.json's relay is not accepted: {why}"))
            .code("relay-address-refused")
    })?;
    let ca_refused = |text: String| Failure::refused(text).code("relay-ca-refused");
    let trust = match &config.relay_ca_sha256 {
        None => Trust::System,
        Some(text) => {
            let expected = crate::relay::parse_sha256(text)
                .ok_or_else(|| ca_refused("config.json's relayCaSha256 is not a SHA-256".into()))?;
            let pem = std::fs::read(dir.join(RELAY_CA_FILE)).map_err(|e| {
                ca_refused(format!(
                    "the pinned relay CA ({RELAY_CA_FILE}) cannot be read ({}); nothing was sent",
                    e.kind()
                ))
            })?;
            let (der, sha256) = crate::relay::read_ca(&pem)
                .map_err(|why| ca_refused(format!("{RELAY_CA_FILE}: {why}; nothing was sent")))?;
            if sha256 != expected {
                return Err(ca_refused(format!(
                    "{RELAY_CA_FILE} is not the CA config.json pins (SHA-256 {}); nothing was sent",
                    crate::relay::hex(&expected)
                )));
            }
            Trust::Pinned { sha256, der }
        }
    };
    Relay::new(origin, trust).map_err(Failure::refused)
}

/// The relay binding as the store records it (Decision 004, 3c): the canonical origin and
/// the trust mode, `system` or `pinned` with the CA's SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RelayBinding {
    version: u32,
    origin: String,
    trust: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ca_sha256: Option<String>,
}

impl RelayBinding {
    fn of(relay: &crate::relay::Relay) -> Self {
        let (trust, ca_sha256) = relay.trust.mode();
        Self {
            version: 1,
            origin: relay.origin.base(),
            trust: trust.to_owned(),
            ca_sha256,
        }
    }

    fn describe(&self) -> String {
        match &self.ca_sha256 {
            Some(sha) => format!("{} (pinned CA, SHA-256 {sha})", self.origin),
            None => format!("{} ({} trust)", self.origin, self.trust),
        }
    }
}

/// Before the account is used: the relay `config.json` names (its origin, trust, and the
/// pinned CA as loaded) must be the one the store's record binds this inbox to. Without a
/// record, an inbox whose relay is one of the two literal loopback forms in system trust
/// adopts it, from local state only: that records what the local configuration says, not
/// where the account was made. Any other inbox without a record is refused. Nothing is
/// sent to any relay here.
async fn check_relay_binding<T: crate::transport::Transport>(
    loaded: &crate::agent::Loaded<T>,
    relay: &crate::relay::Relay,
) -> Result<(), Failure> {
    let recorded = loaded.relay_binding().await?;
    if let Some(record) = binding_decision(recorded.as_deref(), relay)? {
        loaded.set_relay_binding(record).await?;
    }
    Ok(())
}

/// The decision of [`check_relay_binding`], from the record as read (`None`: there is
/// none): an error to refuse with, `Ok(None)` when the record and `relay` agree, or
/// `Ok(Some(record))` for a legacy loopback inbox, the record to write. It sends nothing.
fn binding_decision(
    recorded: Option<&[u8]>,
    relay: &crate::relay::Relay,
) -> Result<Option<Vec<u8>>, Failure> {
    let wanted = RelayBinding::of(relay);
    match recorded {
        Some(bytes) => {
            let recorded: RelayBinding = serde_json::from_slice(bytes).map_err(|_| {
                Failure::refused("this inbox's relay record cannot be read; nothing was sent")
            })?;
            if recorded != wanted {
                return Err(Failure::refused(format!(
                    "config.json names {}, but this inbox's account is on {}; nothing was sent",
                    inert(&wanted.describe()),
                    inert(&recorded.describe())
                ))
                .code("relay-binding-mismatch"));
            }
            Ok(None)
        }
        None => {
            // Plain HTTP is only ever one of the two literal loopback forms (the parser
            // accepts no other), and it has no trust to choose but the system's.
            let loopback = !relay.origin.https && relay.trust == crate::relay::Trust::System;
            if !loopback {
                return Err(Failure::refused(
                    "this inbox has no relay record, and its relay is not this machine's; nothing was sent",
                )
                .code("relay-binding-mismatch"));
            }
            Ok(Some(serde_json::to_vec(&wanted)?))
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Failure> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let bytes =
        std::fs::read(path).map_err(|e| Failure::refused(format!("{name} cannot be read: {e}")))?;
    // The parser's message is not passed on: for a facts file it could quote a record.
    serde_json::from_slice(&bytes).map_err(|e| {
        Failure::refused(format!(
            "{name} is not valid (line {}, column {})",
            e.line(),
            e.column()
        ))
    })
}

/// A new file of the owner's (config, rules, facts): owner-only whatever the umask, and
/// never over an existing one.
fn write_new(path: &Path, content: &[u8]) -> Result<(), Failure> {
    let mut file = crate::ownerfile::create(path)?;
    file.write_all(content)?;
    Ok(file.sync_all()?)
}

/// A store opened and cleaned up, waiting for the relay password to start.
struct Local {
    loaded: crate::agent::Loaded<LoginOnUse>,
    password: PasswordSlot,
    /// The password the store keeps (Decision 015, 1), already checked against this
    /// inbox's account and relay ([`kept_password`]); `None` for an inbox that keeps none.
    kept: Option<Plain>,
}

impl Local {
    /// Takes the account password only now: the one the store keeps, for an inbox that
    /// keeps one (never asked, and never read from the environment then), and otherwise
    /// the one asked for. Then starts the agent (the relay is logged in to at its first
    /// relay call).
    async fn start(self, secrets: &mut impl Secrets) -> Result<Agent<LoginOnUse>, Failure> {
        Ok(self.start_agent(secrets).await??)
    }

    /// [`Local::start`], keeping the agent's own error: the secret's failure outside,
    /// the start's inside.
    async fn start_agent(
        self,
        secrets: &mut impl Secrets,
    ) -> Result<Result<Agent<LoginOnUse>, AgentError>, Failure> {
        let password = match self.kept {
            Some(kept) => kept,
            None => Plain(secrets.get(Secret::AccountPassword)?),
        };
        *self.password.lock().unwrap_or_else(|e| e.into_inner()) = Some(Plain(password.0.clone()));
        Ok(self.loaded.start(Some(&password.0)).await)
    }
}

/// A secret's text, overwritten when it is dropped, however the code holding it ends.
struct Plain(String);

impl Drop for Plain {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// The record of the relay password `setup` generated and keeps (Decision 015, 1): the
/// password, bound to the full user ID and the relay origin as `config.json` has them.
/// Only ever in the store's encrypted values.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeptPassword {
    version: u32,
    user_id: String,
    relay_origin: String,
    password: String,
}

impl Drop for KeptPassword {
    fn drop(&mut self) {
        wipe(&mut self.password);
    }
}

/// The kept password's record format.
const KEPT_PASSWORD_VERSION: u32 = 1;

/// A new relay password for an account `setup` registers itself: 32 bytes from the
/// operating system's random source, as 64 hex digits.
fn generate_account_password() -> Plain {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(&crate::requester::os_random_bytes());
    bytes[16..].copy_from_slice(&crate::requester::os_random_bytes());
    let mut text = String::with_capacity(64);
    for b in bytes {
        text.push_str(&format!("{b:02x}"));
    }
    bytes.fill(0);
    Plain(text)
}

/// The record to keep for `password`, bound to `config`'s account and relay.
fn kept_password_record(config: &Config, password: &str) -> Result<Vec<u8>, Failure> {
    let record = KeptPassword {
        version: KEPT_PASSWORD_VERSION,
        user_id: config.user_id.clone(),
        relay_origin: config.relay.clone(),
        password: password.to_owned(),
    };
    Ok(serde_json::to_vec(&record)?)
}

/// The refusal of an inbox whose kept password cannot be used: nothing was sent, nothing
/// is asked instead, and nothing is registered again.
fn stored_password_unusable(why: &str) -> Failure {
    Failure(
        format!(
            "this inbox keeps its relay password in its store, and {why}: it was not used, nothing was sent and nothing is asked instead. Put back the inbox's folder as setup made it, or make a new inbox with setup"
        ),
        Exit::Secret,
        "stored-password-unusable",
    )
}

/// The kept password, from its record as the store holds it (`None`: there is none), only
/// if the record is whole, of the known version, and for exactly `config`'s user ID and
/// relay origin. Anything else fails closed. Sends nothing; the record's bytes are
/// overwritten once read.
fn kept_password(record: Option<Vec<u8>>, config: &Config) -> Result<Plain, Failure> {
    let Some(mut bytes) = record else {
        return Err(stored_password_unusable("it is not there"));
    };
    let parsed = serde_json::from_slice::<KeptPassword>(&bytes);
    bytes.fill(0);
    let mut kept = parsed.map_err(|_| stored_password_unusable("it cannot be read"))?;
    if kept.version != KEPT_PASSWORD_VERSION {
        return Err(stored_password_unusable(
            "it is of a version this program does not know",
        ));
    }
    if kept.user_id != config.user_id {
        return Err(stored_password_unusable(
            "it was made for another account than config.json's",
        ));
    }
    if kept.relay_origin != config.relay {
        return Err(stored_password_unusable(
            "it was made for another relay than config.json's",
        ));
    }
    if kept.password.is_empty() {
        return Err(stored_password_unusable("it is empty"));
    }
    Ok(Plain(std::mem::take(&mut kept.password)))
}

/// A logged-in agent for the length of one command.
pub struct Session {
    pub agent: Agent<LoginOnUse>,
}

/// The relay, logged in to when it is first needed, not before. The store is checked,
/// locked and cleaned up (see [`Agent::open_claimed`]) before the first relay call, so
/// none of that waits for, or depends on, the login. The token is kept in memory only.
pub struct LoginOnUse {
    relay: crate::relay::Relay,
    user_id: String,
    device_id: String,
    /// Filled when the password is known, which is after the local start-up.
    password: PasswordSlot,
    session: tokio::sync::OnceCell<HttpTransport>,
}

/// Where the account password goes once it is known (see [`LoginOnUse`]).
/// The text is a [`Plain`], so it is overwritten however the slot ends: taken by the login
/// or dropped with the transport before any login.
type PasswordSlot = std::sync::Arc<std::sync::Mutex<Option<Plain>>>;

impl LoginOnUse {
    /// The transport, and the slot to put the account password into before the agent
    /// first needs the relay.
    fn new(config: &Config, relay: crate::relay::Relay) -> (Self, PasswordSlot) {
        let slot = PasswordSlot::default();
        let transport = Self {
            relay,
            user_id: config.user_id.clone(),
            device_id: config.device_id.clone(),
            password: slot.clone(),
            session: tokio::sync::OnceCell::new(),
        };
        (transport, slot)
    }

    async fn login(&self) -> Result<HttpTransport, TransportError> {
        // Taken out of the slot: one login, and no second try with the same password.
        let password = self
            .password
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or(TransportError::NotApproved(
                "no account password for the relay",
            ))?;
        let anonymous = HttpTransport::for_relay(&self.relay, "")?;
        let body = json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": self.user_id },
            "password": password.0,
            "device_id": self.device_id,
        });
        drop(password);
        let answer = anonymous
            .call(Method::Post, &format!("{CS}/login"), Some(body))
            .await?;
        let token = answer["access_token"]
            .as_str()
            .ok_or(TransportError::NotApproved(
                "the login answer has no access token",
            ))?;
        // The session must be this agent's own account and device, as configured: a token
        // for any other is not used.
        if answer["user_id"].as_str() != Some(self.user_id.as_str())
            || answer["device_id"].as_str() != Some(self.device_id.as_str())
        {
            return Err(TransportError::NotApproved(
                "the relay logged in another account or device",
            ));
        }
        HttpTransport::for_relay(&self.relay, token)
    }
}

impl Transport for LoginOnUse {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        let relay = self.session.get_or_try_init(|| self.login()).await?;
        relay.call(method, path, body).await
    }
}

impl Session {
    /// Checks and locks the store, then asks for both secrets and opens it. The relay
    /// is logged in to only when the agent first needs it.
    pub async fn open(dir: &Path, secrets: &mut impl Secrets) -> Result<Self, Failure> {
        Self::open_claimed(Claimed::new(dir, false)?, secrets).await
    }

    async fn open_claimed(claimed: Claimed, secrets: &mut impl Secrets) -> Result<Self, Failure> {
        let loaded = Self::load(claimed, secrets).await?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(account) = loaded.loaded.new_account().await? {
            if account.state() != crate::share::account::State::Made {
                return Err(Failure::refused(
                    "this inbox's account is not made yet: open the inbox first (agent-inbox run), which finds that out",
                ));
            }
        }
        Ok(Self {
            agent: loaded.start(secrets).await?,
        })
    }

    /// The local part: the store opened with the passphrase alone and cleaned up (due
    /// ciphertext deleted). No relay contact, and the account password is not needed
    /// yet: deleting local data does not wait for a relay credential.
    async fn load(claimed: Claimed, secrets: &mut impl Secrets) -> Result<Local, Failure> {
        let config: Config = read_json(&claimed.dir().join("config.json"))?;
        // The relay and its trust, from config.json and the pinned CA, refused before
        // anything else if either is not as it must be.
        let relay = config_relay(claimed.dir(), &config)?;
        let passphrase = secrets.get(Secret::StorePassphrase)?;
        let (transport, password) = LoginOnUse::new(&config, relay.clone());
        let loaded = Agent::load_claimed(
            claimed,
            transport,
            &config.user_id,
            &config.device_id,
            &passphrase,
        )
        .await?;
        // The store open, and before the account password is asked for: the relay must be
        // the one this inbox's account is bound to.
        check_relay_binding(&loaded, &relay).await?;
        // An inbox that keeps its password (Decision 015, 1): the kept one, checked against
        // this account and relay before anything is sent; otherwise nothing is used.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let refused = {
            use crate::share::account::State;
            let account = loaded.new_account().await?;
            account.is_some_and(|a| a.state() == State::Refused)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let refused = false;
        // None while a link's account was refused: it is made with the next link's.
        let kept = if config.account_password_kept && !refused {
            let record = loaded
                .account_password_record()
                .await
                .map_err(|_| stored_password_unusable("the store could not give it"))?;
            Some(kept_password(record, &config)?)
        } else {
            None
        };
        Ok(Local {
            loaded,
            password,
            kept,
        })
    }

    /// Ends the command. The token is not sent anywhere; it is invalidated by the
    /// relay at the next login of this device.
    pub async fn close(self) {
        drop(self.agent);
    }
}

// ---- one-shot commands ---------------------------------------------------------------------

/// `init`: creates the store directory for its owner only and locks it, then registers
/// the account on the loopback relay, creates the store and publishes the agent's
/// identity, and writes the owner's files, all under the same lock. Open registration
/// is a property of the local pilot relay.
pub async fn init(
    dir: &Path,
    relay: &str,
    user: &str,
    device_id: &str,
    secrets: &mut impl Secrets,
) -> Result<Config, Failure> {
    let relay = system_relay(relay)?;
    init_with(
        dir,
        &relay,
        user,
        AccountSource::Register {
            device_id,
            generated: false,
        },
        secrets,
        false,
    )
    .await
}

/// [`init`] with a relay already read, for a pinned CA (`init --relay-ca`).
pub async fn init_relay(
    dir: &Path,
    relay: &crate::relay::Relay,
    user: &str,
    device_id: &str,
    secrets: &mut impl Secrets,
) -> Result<Config, Failure> {
    init_with(
        dir,
        relay,
        user,
        AccountSource::Register {
            device_id,
            generated: false,
        },
        secrets,
        false,
    )
    .await
}

/// `init --existing-account` (and `setup` on a taken name the person says is the
/// inbox's): an inbox from an account that already exists on the relay, made for this
/// inbox alone by its operator (Decision 009, 2b). No registration is attempted.
/// `user_id` is the account's complete Matrix ID as its owner gives it
/// ([`existing_account_id`]); anything else is refused before anything is touched.
/// `fresh` is `setup`'s promise of a new or empty folder.
pub async fn init_existing_account(
    dir: &Path,
    relay: &crate::relay::Relay,
    user_id: &str,
    secrets: &mut impl Secrets,
    fresh: bool,
) -> Result<Config, Failure> {
    let user_id = existing_account_id(user_id)?;
    init_with(
        dir,
        relay,
        user_id.as_str(),
        AccountSource::Existing,
        secrets,
        fresh,
    )
    .await
}

/// A relay address read strictly, in the system trust mode.
pub fn system_relay(text: &str) -> Result<crate::relay::Relay, Failure> {
    let origin = crate::relay::Origin::parse(text).map_err(|why| {
        Failure::refused(format!("the relay address is not accepted: {why}"))
            .code("relay-address-refused")
    })?;
    crate::relay::Relay::new(origin, crate::relay::Trust::System).map_err(Failure::refused)
}

/// The longest CA file read, in bytes.
const MAX_CA_FILE: u64 = 64 * 1024;

/// A private CA for an `https://` relay, read from `file` and accepted only once its SHA-256
/// is confirmed: it must equal `expected` when given; otherwise, at the owner's terminal
/// (not with --json or --non-interactive), the owner must answer yes to the fingerprint
/// shown. It is never taken from the relay (Decision 004, 3b).
pub fn confirmed_ca(
    file: &Path,
    expected: Option<&str>,
    mode: Mode,
    ask: &mut dyn FnMut(&str) -> std::io::Result<String>,
) -> Result<crate::relay::Trust, Failure> {
    use std::io::Read as _;
    let mut pem = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(MAX_CA_FILE + 1).read_to_end(&mut pem))
        .map_err(|e| {
            Failure::refused(format!("the CA file cannot be read ({})", e.kind()))
                .code("relay-ca-refused")
        })?;
    if pem.len() as u64 > MAX_CA_FILE {
        return Err(
            Failure::refused("the CA file is longer than one certificate can be")
                .code("relay-ca-refused"),
        );
    }
    let (der, sha256) = crate::relay::read_ca(&pem)
        .map_err(|why| Failure::refused(why).code("relay-ca-refused"))?;
    // Validated as the pinned root it is to be, before it is confirmed or recorded.
    crate::relay::check_anchor(&der).map_err(|why| {
        Failure::refused(format!("{why}; nothing was changed")).code("relay-ca-refused")
    })?;
    let shown = crate::relay::hex(&sha256);
    match expected {
        Some(text) => {
            let wanted = crate::relay::parse_sha256(text).ok_or_else(|| {
                Failure::refused("--relay-ca-sha256 is 64 hex digits (colons allowed)")
            })?;
            if wanted != sha256 {
                return Err(Failure::refused(format!(
                    "the CA file's SHA-256 is {shown}, not the one given; nothing was changed"
                ))
                .code("relay-ca-refused"));
            }
        }
        None if mode.json || mode.non_interactive => {
            return fail("without a terminal, give the CA's SHA-256 with --relay-ca-sha256");
        }
        None => {
            let question = format!(
                "The relay CA's SHA-256: {shown}\n\
                 Is it the fingerprint the relay's operator gave you, over a channel you trust\n\
                 (not the message that carried the file)? [y = yes / Return = no] "
            );
            let answer = ask(&question)
                .map_err(|_| Failure::refused("no terminal to ask on: give --relay-ca-sha256"))?;
            if !matches!(answer.trim(), "y" | "Y" | "yes" | "Yes" | "YES") {
                return fail("the CA was not confirmed; nothing was changed");
            }
        }
    }
    Ok(crate::relay::Trust::Pinned { sha256, der })
}

/// The staging name for one publication of `path`: beside it, and this call's alone,
/// `<name>.new-` and 32 hexadecimal digits from the system's random source. Nothing else
/// in the folder has that name, and the file is made new under it, so what this call
/// removes there is only ever what it made itself.
fn staging_name(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".new-{}", crate::requester::os_random()));
    PathBuf::from(name)
}

/// The steps of `relay-ca replace` that change something, in their order
/// ([`replace_relay_ca`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceStep {
    /// The new CA is written under a staging name of the run's own.
    StageCa,
    /// The new `config.json` is written under a staging name of the run's own.
    StageConfig,
    /// The store's relay record is changed to name the new CA.
    Record,
    /// The staged `config.json` takes the old one's place.
    Config,
    /// The staged CA takes the old `relay-ca.pem`'s place.
    Ca,
}

/// For tests: a failure made at one step of `relay-ca replace`
/// ([`replace_relay_ca_with_fault`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaceFault {
    /// The step that fails.
    pub step: ReplaceStep,
    /// For the two staging steps: the failure comes after the staging file was made (while
    /// it is written), not before. Only `false` makes a failure at the other steps.
    pub after_creating: bool,
    /// Removing this run's staging files fails as well.
    pub cleanup_fails: bool,
}

/// What a `relay-ca replace` that stops before its last step did and did not do, as the
/// refusal says it after its reason. Only what is known is said: the steps that were
/// done and the files that were not replaced. Whether the record, `config.json` and
/// `relay-ca.pem` then disagree depends on what they held before (the same CA again, or
/// an earlier replacement that stopped), and is not claimed.
const REPLACE_LEFT_NOTHING: &str = "nothing was changed";
const REPLACE_LEFT_RECORD_MAYBE: &str = "config.json and relay-ca.pem were not replaced, and the store's relay record may or may not have been changed to this CA: run relay-ca replace again with this CA. While the record, config.json and relay-ca.pem disagree, commands that log in to the relay refuse, sending nothing";
const REPLACE_LEFT_RECORD: &str = "the store's relay record was changed to this CA; config.json and relay-ca.pem were not replaced: run relay-ca replace again with this CA. While they disagree with the record, commands that log in to the relay refuse, sending nothing";
const REPLACE_LEFT_RECORD_AND_CONFIG: &str = "the store's relay record and config.json were changed to this CA; relay-ca.pem was not replaced: run relay-ca replace again with this CA. While it is not the CA config.json pins, commands that log in to the relay refuse, sending nothing";

/// `relay-ca replace <file>` (Decision 004, 3c): the pinned CA of this inbox's `https://`
/// relay, replaced by a confirmed one, without sending anything. The store is opened with
/// the passphrase (the account password is not asked for, and nothing logs in). Its
/// record must bind this inbox to the origin `config.json` names, pinned. Returns the new
/// SHA-256.
///
/// The steps, in order ([`ReplaceStep`]): the new CA and the new `config.json` are each
/// written under a staging name of this run's own ([`staging_name`]), made new; the
/// record is changed; the staged `config.json` takes the old one's place; the staged CA
/// takes the old one's place. A staging file is this run's from the moment it is made
/// (exclusively, [`crate::ownerfile::create_exclusive`]); nothing in the folder is
/// removed but such a file, and one that cannot be removed is named in the refusal.
/// Where it stops, and what was done:
///
/// - before the record: nothing was changed;
/// - at the record: `config.json` and `relay-ca.pem` were not replaced, and the record may
///   or may not have been changed (a store write that fails is not known to be undone);
/// - after the record, before `config.json`: the record was changed, the two files not;
/// - after `config.json`, before the CA: the record and `config.json` were changed,
///   `relay-ca.pem` not.
///
/// Whether the three then disagree depends on what they held before: replacing a CA by
/// itself, or after an earlier replacement that stopped, can leave them agreeing. While
/// they disagree, opening the inbox to log in refuses before anything is sent
/// (`relay-binding-mismatch`, or `relay-ca-refused` for the file). Running the
/// replacement again with the new CA, which reads only `config.json`'s origin and the
/// record's, makes them agree from each of these. A run that is killed between steps
/// leaves the same, and may leave its staging files, which nothing reads.
pub async fn replace_relay_ca(
    dir: &Path,
    trust: crate::relay::Trust,
    secrets: &mut impl Secrets,
) -> Result<String, Failure> {
    replace_relay_ca_with(dir, trust, secrets, None).await
}

/// For tests: [`replace_relay_ca`], made to fail at `step` before that step does
/// anything, as a failure of that step would: what is left in the folder and in the
/// store, and what the refusal says, are those of a real failure there.
#[cfg(feature = "test-support")]
pub async fn replace_relay_ca_failing_at(
    dir: &Path,
    trust: crate::relay::Trust,
    secrets: &mut impl Secrets,
    step: ReplaceStep,
) -> Result<String, Failure> {
    let fault = ReplaceFault {
        step,
        after_creating: false,
        cleanup_fails: false,
    };
    replace_relay_ca_with(dir, trust, secrets, Some(fault)).await
}

/// For tests: [`replace_relay_ca`] with the failure `fault` describes.
#[cfg(feature = "test-support")]
pub async fn replace_relay_ca_with_fault(
    dir: &Path,
    trust: crate::relay::Trust,
    secrets: &mut impl Secrets,
    fault: ReplaceFault,
) -> Result<String, Failure> {
    replace_relay_ca_with(dir, trust, secrets, Some(fault)).await
}

/// A test's failure, where `fault` puts one: at `step`, `before` or after its staging
/// file is made.
fn faulted(
    fault: Option<ReplaceFault>,
    step: ReplaceStep,
    after_creating: bool,
) -> std::io::Result<()> {
    match fault {
        Some(f) if f.step == step && f.after_creating == after_creating => {
            Err(std::io::Error::other("a failure made by a test"))
        }
        _ => Ok(()),
    }
}

async fn replace_relay_ca_with(
    dir: &Path,
    trust: crate::relay::Trust,
    secrets: &mut impl Secrets,
    fault: Option<ReplaceFault>,
) -> Result<String, Failure> {
    let claimed = Claimed::new(dir, false)?;
    let dir = claimed.dir().to_owned();
    let mut config: Config = read_json(&dir.join("config.json"))?;
    let origin = crate::relay::Origin::parse(&config.relay).map_err(|why| {
        Failure::refused(format!("config.json's relay is not accepted: {why}"))
            .code("relay-address-refused")
    })?;
    let new = crate::relay::Relay::new(origin, trust).map_err(Failure::refused)?;
    let crate::relay::Trust::Pinned { der, .. } = &new.trust else {
        return fail("relay-ca replace needs a CA");
    };
    let passphrase = secrets.get(Secret::StorePassphrase)?;
    // A transport that can never log in: nothing is sent by this command.
    let (transport, _never) = LoginOnUse::new(&config, new.clone());
    let loaded = Agent::load_claimed(
        claimed,
        transport,
        &config.user_id,
        &config.device_id,
        &passphrase,
    )
    .await?;
    let recorded: RelayBinding = match loaded.relay_binding().await? {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            Failure::refused("this inbox's relay record cannot be read; nothing was changed")
        })?,
        None => return fail("this inbox has no relay record; nothing was changed"),
    };
    let wanted = RelayBinding::of(&new);
    if recorded.origin != wanted.origin || recorded.trust != "pinned" {
        return fail(format!(
            "this inbox's account is on {}: only a pinned CA of that relay can be replaced; nothing was changed",
            inert(&recorded.describe())
        ));
    }
    config.relay_ca_sha256 = wanted.ca_sha256.clone();
    let new_config = serde_json::to_vec_pretty(&config)?;
    let record = serde_json::to_vec(&wanted)?;
    let live_ca = dir.join(RELAY_CA_FILE);
    let live_config = dir.join("config.json");
    let staged_ca = staging_name(&live_ca);
    let staged_config = staging_name(&live_config);

    // The staging files this run made and that are still under their staging names: the
    // only files it ever removes. A file is listed the moment it is made, exclusively, so
    // whatever fails after that, it is removed or named. Whatever stops the run, they go
    // first; then the refusal says why, what was done, and any that could not be removed.
    let mut made: Vec<PathBuf> = Vec::new();
    let stop = |made: &mut Vec<PathBuf>, why: String, left: &str| -> Failure {
        let cleanup_fails = fault.is_some_and(|f| f.cleanup_fails);
        let kept: Vec<String> = made
            .drain(..)
            .filter(|path| {
                let removed = if cleanup_fails {
                    Err(std::io::Error::other("a failure made by a test"))
                } else {
                    std::fs::remove_file(path)
                };
                match removed {
                    Ok(()) => false,
                    Err(e) => e.kind() != std::io::ErrorKind::NotFound,
                }
            })
            .map(|path| inert_path(&path))
            .collect();
        let mut text = format!("{why}; {left}");
        if !kept.is_empty() {
            text.push_str(&format!(
                "; this run's staging file(s) {} could not be removed (nothing reads them)",
                kept.join(", ")
            ));
        }
        Failure::refused(text)
    };

    // Both new files first: until the record changes, a failure leaves the inbox as it
    // was. Each is made exclusively (a file that is there is never taken over, and is not
    // this run's), listed as this run's at once, then set owner-only, written and synced.
    for (step, staged, content, what) in [
        (
            ReplaceStep::StageCa,
            &staged_ca,
            pem_of(der).into_bytes(),
            "the new CA",
        ),
        (
            ReplaceStep::StageConfig,
            &staged_config,
            new_config.clone(),
            "the new config.json",
        ),
    ] {
        let created =
            faulted(fault, step, false).and_then(|()| crate::ownerfile::create_exclusive(staged));
        let mut file = match created {
            Ok(file) => file,
            Err(e) => {
                let why = format!("{what} could not be written ({})", e.kind());
                return Err(stop(&mut made, why, REPLACE_LEFT_NOTHING));
            }
        };
        made.push(staged.clone());
        let written = faulted(fault, step, true)
            .and_then(|()| crate::ownerfile::owner_only(&file))
            .and_then(|()| file.write_all(&content))
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = written {
            let why = format!("{what} could not be written ({})", e.kind());
            return Err(stop(&mut made, why, REPLACE_LEFT_NOTHING));
        }
    }

    // The record.
    let recorded = match faulted(fault, ReplaceStep::Record, false) {
        Err(e) => Err(e.to_string()),
        Ok(()) => loaded
            .set_relay_binding(record)
            .await
            .map_err(|e| Failure::from(e).0),
    };
    if let Err(e) = recorded {
        let why = format!("the store's relay record could not be changed ({e})");
        return Err(stop(&mut made, why, REPLACE_LEFT_RECORD_MAYBE));
    }

    let renamed = faulted(fault, ReplaceStep::Config, false)
        .and_then(|()| std::fs::rename(&staged_config, &live_config));
    if let Err(e) = renamed {
        let why = format!("config.json could not be replaced ({})", e.kind());
        return Err(stop(&mut made, why, REPLACE_LEFT_RECORD));
    }
    made.retain(|path| *path != staged_config);

    let renamed =
        faulted(fault, ReplaceStep::Ca, false).and_then(|()| std::fs::rename(&staged_ca, &live_ca));
    if let Err(e) = renamed {
        let why = format!("{RELAY_CA_FILE} could not be replaced ({})", e.kind());
        return Err(stop(&mut made, why, REPLACE_LEFT_RECORD_AND_CONFIG));
    }
    // Done: the two renames are on disk once the folder is synced. If that cannot be
    // done, the replacement is still the one this run made.
    if let Ok(folder) = std::fs::File::open(&dir) {
        let _ = folder.sync_all();
    }
    Ok(wanted.ca_sha256.unwrap_or_default())
}

/// A certificate's DER as one PEM block, 64 characters a line.
fn pem_of(der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::new();
    for chunk in der.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                b64.push(TABLE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                b64.push('=');
            }
        }
    }
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).unwrap_or_default());
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// `init` for `setup`, which promised a new or empty folder: that is checked again here,
/// right before anything is made (the interview may have taken a while), and once more
/// after the folder is locked, before anything is asked of the relay. A folder that is
/// not new or empty is refused with nothing made in it and nothing registered.
pub async fn init_fresh(
    dir: &Path,
    relay: &str,
    user: &str,
    device_id: &str,
    secrets: &mut impl Secrets,
) -> Result<Config, Failure> {
    let relay = system_relay(relay)?;
    init_with(
        dir,
        &relay,
        user,
        AccountSource::Register {
            device_id,
            generated: true,
        },
        secrets,
        true,
    )
    .await
}

/// Whether `dir` is new (absent) or an empty folder. A folder that cannot be checked is
/// neither.
fn new_or_empty(dir: &Path) -> bool {
    match std::fs::symlink_metadata(dir) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(m) => m.is_dir() && std::fs::read_dir(dir).is_ok_and(|mut e| e.next().is_none()),
    }
}

/// Whether `dir` holds only what claiming a new store makes, both, either or neither: an
/// `agent.lock` that is a regular file of no bytes (the lock never holds any; one with content
/// is someone's data) and an empty `crypto/` folder. No link is followed, and what cannot be
/// read is not that.
fn only_claimed(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.into_iter().all(|e| {
        let Ok(e) = e else { return false };
        match e.file_name().to_str() {
            // The entry's own metadata: a link is not followed.
            Some("agent.lock") => e.metadata().is_ok_and(|m| m.is_file() && m.len() == 0),
            Some("crypto") => {
                e.file_type().is_ok_and(|t| t.is_dir())
                    && std::fs::read_dir(e.path()).is_ok_and(|mut c| c.next().is_none())
            }
            _ => false,
        }
    })
}

/// Whether `setup` may make its inbox in `dir`: a new folder, an empty one, or one that holds
/// no more than what a `setup` that stopped before it made any key leaves behind
/// ([`only_claimed`]). Never through a link. `setup` asks this at its folder question; its
/// checks of the relay and the name, and the other questions, come after that and before the
/// folder is claimed. The account is registered or logged in to, with those answers, only once
/// the folder is claimed, and looked at again under its lock.
pub fn open_to_setup(dir: &Path) -> bool {
    new_or_empty(dir)
        || (std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) && only_claimed(dir))
}

/// How `init` gets its account: a new one registered for this device, or one that already
/// exists, made for this inbox by the relay's operator (Decision 009, 2b).
enum AccountSource<'a> {
    /// `generated`: `setup` makes the account's password itself and keeps it in the store
    /// (Decision 015, 1); otherwise it is asked for, as before.
    Register {
        device_id: &'a str,
        generated: bool,
    },
    Existing,
}

/// A new device ID for an existing account (Decision 009, 2b): `AGENTINBOX-` and 26 base32
/// characters, from 128 bits of the operating system's random source: not the fixed
/// `AGENTINBOX` of a new account, and not an ID the account can be expected to hold.
pub fn new_device_id() -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bytes = crate::requester::os_random_bytes();
    let mut bits: u32 = 0;
    let mut held = 0;
    let mut out = String::from("AGENTINBOX-");
    for b in bytes {
        bits = (bits << 8) | u32::from(b);
        held += 8;
        while held >= 5 {
            held -= 5;
            out.push(ALPHABET[((bits >> held) & 31) as usize] as char);
        }
    }
    if held > 0 {
        out.push(ALPHABET[((bits << (5 - held)) & 31) as usize] as char);
    }
    out
}

/// What `init --existing-account` says once, before it logs in (Decision 009, 2b); `setup`
/// says the same after its question.
pub const EXISTING_ACCOUNT_NOTICE: &str = "This logs in to an account that already exists, adds a device to it and publishes its identity. Use only an account made for this inbox, never your own Matrix account that another app uses.";

/// Logs out the device the program just made for an existing account, with that device's
/// own token: the only device it ever removes (a Matrix server then deletes the device and
/// its keys). Whether that worked.
async fn log_out_own_device(transport: &HttpTransport) -> bool {
    transport
        .call(Method::Post, &format!("{CS}/logout"), Some(json!({})))
        .await
        .is_ok()
}

/// The complete Matrix ID of an existing account, as its owner gives it (Decision 009,
/// 2b): `@name:server`. The login must be answered for exactly this ID, so it comes from
/// the owner and never from the relay, and the server's name is not taken from the relay's
/// address either: the two can differ.
pub fn existing_account_id(text: &str) -> Result<ruma::OwnedUserId, Failure> {
    ruma::UserId::parse(text)
        .ok()
        .filter(|id| text.starts_with('@') && !id.localpart().is_empty())
        .ok_or_else(|| {
            Failure::refused(
                "for an existing account, the user is its full Matrix ID (@name:server), as you were given it",
            )
        })
}

/// How far making an inbox from an existing account had come when it stopped: what is on
/// the account by then.
#[derive(Clone, Copy)]
enum Reached {
    /// The first check refused the account: nothing was uploaded.
    FirstCheck,
    /// Later: the device's keys may be on the account, and its identity is not, may be,
    /// or is.
    Identity(IdentityOnAccount),
}

/// The refusal of an inbox from an existing account, after its own device was logged in
/// and checked: the reason as it was, then what is known of the identity on the account,
/// then what became of that device, which is logged out here. That logout is the only
/// cleanup there is, and only of what this run made; an identity that was published stays
/// on the account, and the refusal says so.
async fn refused_after_login(
    failure: Failure,
    reached: Reached,
    own_device: &HttpTransport,
    device_id: &str,
) -> Failure {
    let logged_out = log_out_own_device(own_device).await;
    let device = inert(device_id);
    let Failure(why, exit, code) = failure;
    let done = match reached {
        Reached::FirstCheck => "nothing was uploaded",
        Reached::Identity(IdentityOnAccount::NotPublished) => {
            "the inbox was not made, and its identity was not published"
        }
        Reached::Identity(IdentityOnAccount::MaybePublished) => {
            "the inbox was not made; its identity may have been published on the account (no answer said), and stays there if it was: the account can then hold no other inbox, so ask the relay's operator for a new one"
        }
        Reached::Identity(IdentityOnAccount::Published) => {
            "the inbox was not made; its identity was published on the account and stays there: the account can hold no other inbox as it is, so ask the relay's operator for a new one"
        }
    };
    let device = match (reached, logged_out) {
        (Reached::FirstCheck, true) => format!("the device this made ({device}) was logged out"),
        (Reached::FirstCheck, false) => format!(
            "logging out the device this made ({device}) failed: ask the relay's operator to remove it"
        ),
        (Reached::Identity(_), true) => format!(
            "the device this made ({device}), which may have had its keys on the account by then, was logged out"
        ),
        (Reached::Identity(_), false) => format!(
            "the device this made ({device}) and any keys it uploaded may still be on the account, because logging it out failed: ask the relay's operator to remove it"
        ),
    };
    Failure(format!("{why}; {done}; {device}"), exit, code)
}

/// Publishes `content` as the new file `path`: whole, or not at all, and never over a
/// file that is there. For the file that makes a folder an inbox.
///
/// The bytes are written and synced under a staging name beside `path` first
/// ([`staging_name`]), in a file made new for the owner only. The file then gets its name
/// by a hard link, which the file system makes in one step and refuses if the name is
/// taken. So the name never shows an unfinished file, a file that is there is left as it
/// is, and nothing else in the folder is replaced or removed, whatever its name.
///
/// `Err` means that this call published nothing under `path`. Once the link is made the
/// file is published, and what remains (removing the staging name, syncing the folder)
/// cannot undo that and is not this call's failure: it is done as well as it can be. A
/// staging name that could not be removed is a second name for the file. The store's own
/// check refuses a folder with such a file when it is next opened; removing that one
/// leftover name puts it right, and `config.json` and its device stay as they are.
fn publish_new(path: &Path, content: &[u8]) -> Result<(), Failure> {
    publish_staged(path, &staging_name(path), content)
}

/// [`publish_new`], with the staging name given.
fn publish_staged(path: &Path, staged: &Path, content: &[u8]) -> Result<(), Failure> {
    // Made new, or not at all: if anything is at the staging name it is not this call's,
    // and is left as it is.
    let mut file = crate::ownerfile::create_exclusive(staged)?;
    // From here the staged file is this call's own: it is removed however this ends, and
    // named in the refusal if it cannot be.
    let written = crate::ownerfile::owner_only(&file)
        .and_then(|()| file.write_all(content))
        .and_then(|()| file.sync_all());
    drop(file);
    let linked = written.map_err(Failure::from).and_then(|()| {
        std::fs::hard_link(staged, path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Failure::refused(format!(
                    "{} appeared while the inbox was being made: it was left as it is",
                    inert_path(path)
                ))
                .code("inbox-exists")
            } else {
                Failure::refused(format!(
                    "{} could not be given its name in one step ({e}): the inbox's folder must be on a file system that can hard-link a file",
                    inert_path(path)
                ))
            }
        })
    });
    let removed = std::fs::remove_file(staged);
    if let Err(Failure(why, exit, code)) = linked {
        let why = match removed {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => format!(
                "{why}; its staging file {} could not be removed (nothing reads it)",
                inert_path(staged)
            ),
            _ => why,
        };
        return Err(Failure(why, exit, code));
    }
    if let Some(folder) = path.parent() {
        if let Ok(folder) = std::fs::File::open(folder) {
            let _ = folder.sync_all();
        }
    }
    Ok(())
}

/// The local completion of `init`, once the identity is on the relay and still under the
/// store's lock, which the agent holds: the relay record in the store (the relay
/// registered or logged in through is the one the account is on; Decision 004, 3c), the
/// pinned CA, the marker store, empty rules and facts, and `config.json` last.
///
/// Publishing `config.json` is the boundary ([`publish_new`]): it is what makes the folder
/// an inbox (every command reads it first, and `init` refuses a folder that has one). The
/// name appears in one step, with the whole file behind it, and that step is the last
/// thing that can fail here. `Err` means the folder is not an inbox; after `Ok` it is
/// one, and nothing of this `init` is undone.
async fn complete_init(
    agent: &Agent<HttpTransport>,
    relay: &crate::relay::Relay,
    dir: &Path,
    config: &Config,
) -> Result<(), Failure> {
    agent
        .set_relay_binding(serde_json::to_vec(&RelayBinding::of(relay))?)
        .await?;
    if let crate::relay::Trust::Pinned { der, .. } = &relay.trust {
        write_new(&dir.join(RELAY_CA_FILE), pem_of(der).as_bytes())?;
    }
    complete_files(dir, config)
}

/// The last files, `config.json` at the very end.
fn complete_files(dir: &Path, config: &Config) -> Result<(), Failure> {
    MarkerStore::create(&dir.join("markers.json"))?;
    for file in ["rules.json", "facts.json"] {
        if !dir.join(file).exists() {
            write_new(&dir.join(file), b"[]\n")?;
        }
    }
    publish_new(
        &dir.join("config.json"),
        &serde_json::to_vec_pretty(config)?,
    )
}

/// A 403 to `login`: the name and password were refused, unless the relay refuses this
/// address altogether (its versions answer is a 403 too).
async fn login_refused(anonymous: &impl Transport) -> Failure {
    match anonymous
        .call(Method::Get, "/_matrix/client/versions", None)
        .await
    {
        Err(TransportError::Status { status: 403, .. }) => Failure::refused(
            "the relay refused this address (it may not be open to it yet): ask its operator; nothing was changed",
        )
        .code("relay-access-refused"),
        _ => Failure::refused(
            "the relay did not accept this account's name and password: nothing was changed",
        ),
    }
}

/// Whether a file is there, from what looking at it said. Only "not found" means that it
/// is not. Any other failure is not an answer: it is an error, never "absent".
fn is_there<T>(looked: std::io::Result<T>) -> std::io::Result<bool> {
    match looked {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

async fn init_with(
    dir: &Path,
    relay: &crate::relay::Relay,
    user: &str,
    source: AccountSource<'_>,
    secrets: &mut impl Secrets,
    fresh: bool,
) -> Result<Config, Failure> {
    let changed = || -> Result<Config, Failure> {
        fail(format!(
            "{} is no longer new or empty (something was put there meanwhile); nothing was registered. Run setup again and give a new folder",
            inert(&dir.to_string_lossy())
        ))
    };
    if fresh && !open_to_setup(dir) {
        return changed();
    }
    // Nothing is asked of the relay, and nothing is read or written, before the
    // directory is checked (and made, if new) and locked.
    let claimed = Claimed::new(dir, true)?;
    let dir = claimed.dir().to_owned();
    // Locked: only what claiming made may be there now, the lock file and an empty
    // crypto/ folder.
    if fresh && !only_claimed(&dir) {
        return changed();
    }
    if dir.join("config.json").exists() {
        return Err(Failure::refused("this directory already holds an agent").code("inbox-exists"));
    }
    // A folder that already holds keys, or the state that goes with them, cannot become a
    // new inbox, and an account registered for it would be left without one (#214). So
    // that is said here: before a secret is read, and before anything is asked of the
    // relay. What claiming a new folder makes (the lock and an empty crypto/) is not
    // that, so an `init` that stopped before its keys were made is simply run again.
    // Only "not found" says that there is no state file: if it cannot be looked at, the
    // folder is refused as well.
    let state = dir.join("state.json");
    let state_there = is_there(state.symlink_metadata()).map_err(|e| {
        Failure::refused(format!(
            "{} cannot be checked ({}): nothing was asked of the relay",
            inert(&state.to_string_lossy()),
            e.kind()
        ))
    })?;
    if claimed.has_key_store_entries() || state_there {
        return fail(format!(
            "{} already holds keys or state, from an inbox or from an init that did not finish: use a new, empty folder; nothing was asked of the relay",
            inert(&dir.to_string_lossy())
        ));
    }
    let passphrase = secrets.get(Secret::StorePassphrase)?;
    // A new account that `setup` registers gets a password made here, never asked for;
    // it is kept in the store only once the inbox is made (below).
    let generated = matches!(
        source,
        AccountSource::Register {
            generated: true,
            ..
        }
    );
    let password = if generated {
        generate_account_password()
    } else {
        Plain(secrets.get(Secret::AccountPassword)?)
    };
    let password = &password.0;
    if passphrase.is_empty() || password.is_empty() {
        return Err(Failure::secret(
            "the passphrase and the password must not be empty",
        ));
    }
    let anonymous = HttpTransport::for_relay(relay, "")?;
    // `own_device`: for an existing account, the transport of the one device this run
    // logged in, kept to log that device out if the inbox does not come to be.
    let (user_id, token, device_id, own_device) = match source {
        AccountSource::Register { device_id, .. } => {
            let Registered {
                answer: registered,
                invitation_sent,
            } = register_account(&anonymous, user, password, device_id, secrets).await?;
            // A refusal of the answer below, after the invitation went out, still says that
            // it may have been used; the answer's credentials are never used or saved either
            // way.
            let refuse = |why: &str| -> Failure {
                if invitation_sent {
                    Failure::refused(format!(
                        "{why}; the invitation may have been used (its operator's list of invitations shows its uses)"
                    ))
                } else {
                    Failure::refused(why)
                }
            };
            let (Some(user_id), Some(token)) = (
                registered["user_id"].as_str(),
                registered["access_token"].as_str(),
            ) else {
                return Err(refuse(
                    "the relay's answer to the registration is incomplete",
                ));
            };
            // The account registered must be the one asked for, on this device, before its
            // token is used or anything about it is saved: the answer must name a user ID
            // whose localpart is the user asked for, and exactly the device asked for (the
            // Matrix registration answer carries the device when login is not inhibited). The
            // homeserver part is not compared: registration is given no homeserver name to
            // compare it with.
            let asked = ruma::UserId::parse(user_id)
                .ok()
                .is_some_and(|id| id.localpart() == user);
            if !asked || registered["device_id"].as_str() != Some(device_id) {
                return Err(refuse(
                    "the relay registered an account or device other than the one asked for",
                ));
            }
            (
                user_id.to_owned(),
                token.to_owned(),
                device_id.to_owned(),
                None,
            )
        }
        AccountSource::Existing => {
            // A new device, logged in with the account's password. `user` is the account's
            // complete Matrix ID, from its owner (`existing_account_id`). The answer must
            // name exactly that ID and this device, with a token, before the token is used
            // for anything; otherwise nothing is logged out either, since that could remove
            // another device.
            let device_id = new_device_id();
            let answer = anonymous
                .call(
                    Method::Post,
                    &format!("{CS}/login"),
                    Some(json!({
                        "type": "m.login.password",
                        "identifier": { "type": "m.id.user", "user": user },
                        "password": password,
                        "device_id": device_id,
                    })),
                )
                .await;
            let answer = match answer {
                Ok(answer) => answer,
                Err(TransportError::Status { status: 403, .. }) => {
                    return Err(login_refused(&anonymous).await)
                }
                Err(e) => return Err(e.into()),
            };
            let token = answer["access_token"].as_str().filter(|t| !t.is_empty());
            let (Some(user_id), Some(token)) = (answer["user_id"].as_str(), token) else {
                return fail(
                    "the relay's answer to the login is incomplete: its token was not used",
                );
            };
            // The whole ID, server name included, exactly as the owner gave it.
            if user_id != user || answer["device_id"].as_str() != Some(device_id.as_str()) {
                return fail(
                    "the relay logged in another account or device than the one asked for: its token was not used, and nothing was logged out",
                );
            }
            // Before anything is uploaded: the account must be this inbox's alone.
            let own = HttpTransport::for_relay(relay, token)?;
            if let Err(e) = crate::agent::account_unused(&own, user_id, &device_id).await {
                return Err(
                    refused_after_login(e.into(), Reached::FirstCheck, &own, &device_id).await,
                );
            }
            (user_id.to_owned(), token.to_owned(), device_id, Some(own))
        }
    };
    let config = Config {
        relay: relay.origin.base(),
        user_id: user_id.clone(),
        device_id: device_id.clone(),
        relay_ca_sha256: relay.trust.mode().1,
        account_password_kept: generated,
    };
    // From here on, whatever stops an inbox being made from an existing account goes
    // through `refused_after_login`: the device this run logged in is logged out, and the
    // refusal says what is on the account. For a new account a failure is returned as it
    // is, as before.
    let transport = match (HttpTransport::for_relay(relay, &token), &own_device) {
        (Ok(transport), _) => transport,
        (Err(e), Some(own)) => {
            let reached = Reached::Identity(IdentityOnAccount::NotPublished);
            return Err(refused_after_login(e.into(), reached, own, &device_id).await);
        }
        (Err(e), None) => return Err(e.into()),
    };
    let loaded = Agent::load_claimed(
        claimed,
        transport,
        &config.user_id,
        &config.device_id,
        &passphrase,
    )
    .await;
    let agent = match (loaded, &own_device) {
        (Ok(loaded), None) => loaded.start(Some(password)).await?,
        (Err(e), None) => return Err(e.into()),
        (Ok(loaded), Some(own)) => match loaded.start_on_existing_account(Some(password)).await {
            Ok(agent) => agent,
            Err(ExistingAccountFailure { error, identity }) => {
                let reached = Reached::Identity(identity);
                return Err(refused_after_login(error.into(), reached, own, &device_id).await);
            }
        },
        (Err(e), Some(own)) => {
            let reached = Reached::Identity(IdentityOnAccount::NotPublished);
            return Err(refused_after_login(e.into(), reached, own, &device_id).await);
        }
    };
    // The identity is on the relay. The folder becomes an inbox when `complete_init` has
    // written `config.json`, its last step; if it fails, the folder is not one.
    if let Err(failure) = complete_init(&agent, relay, &dir, &config).await {
        return Err(match &own_device {
            Some(own) => {
                let reached = Reached::Identity(IdentityOnAccount::Published);
                refused_after_login(failure, reached, own, &device_id).await
            }
            None => failure,
        });
    }
    // Decision 015, 1: only now that the inbox is made (config.json, which says that the
    // password is kept, is published) is the generated password kept, in the store's
    // encrypted values, still under the store's lock. If this fails, the inbox fails
    // closed at every opening ([`kept_password`]): it never asks, and nothing registers
    // again.
    if generated {
        let record = kept_password_record(&config, password)?;
        if agent.set_account_password_record(record).await.is_err() {
            return Err(Failure(
                "the inbox was made, but its relay password could not be kept in its store, so it cannot be opened: make a new inbox with setup, in a new folder and with another name".to_owned(),
                Exit::Refused,
                "stored-password-unusable",
            ));
        }
    }
    drop(agent);
    Ok(config)
}

/// An inbox for somebody who was sent a link and has no account on its relay (Decision 017,
/// "Making the account"). It is whole on the disk when this returns, and the relay has heard
/// nothing: the account is made at its first opening ([`settle_account`]).
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub async fn init_from_link(
    dir: &Path,
    user_id: &str,
    joining: crate::share::account::Joining,
    secrets: &mut impl Secrets,
) -> Result<(), Failure> {
    let changed = || {
        Failure::refused(format!(
            "{} is no longer new or empty (something was put there meanwhile); the link was not used. Run setup again and give a new folder",
            inert(&dir.to_string_lossy())
        ))
    };
    if !open_to_setup(dir) {
        return Err(changed());
    }
    let claimed = Claimed::new(dir, true)?;
    let dir = claimed.dir().to_owned();
    if !only_claimed(&dir) || claimed.has_key_store_entries() {
        return Err(changed());
    }
    let relay = system_relay(joining.link.relay())?;
    let config = Config {
        relay: relay.origin.base(),
        user_id: user_id.to_owned(),
        device_id: "AGENTINBOX".to_owned(),
        relay_ca_sha256: relay.trust.mode().1,
        account_password_kept: true,
    };
    let passphrase = secrets.get(Secret::StorePassphrase)?;
    let password = generate_account_password();
    let record = kept_password_record(&config, &password.0)?;
    let (transport, _) = LoginOnUse::new(&config, relay.clone());
    let mut loaded = Agent::load_claimed(
        claimed,
        transport,
        &config.user_id,
        &config.device_id,
        &passphrase,
    )
    .await?;
    let account = crate::share::account::Account::prepared(joining);
    loaded.prepare(&account, record).await?;
    loaded
        .set_relay_binding(serde_json::to_vec(&RelayBinding::of(&relay))?)
        .await?;
    complete_files(&dir, &config)
}

/// The waits between two looks whether an account was made.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const SETTLE_WAITS: [u64; 5] = [5, 15, 30, 60, 300];

/// At opening, before anything else is asked of the relay: whether the account that a link was
/// to make is there, however an earlier try ended. What is known is said in `output`. While it
/// can't be known, this waits and asks again. Then the account is there, and what the link was
/// used for is given back; or the relay does not take the link's invitation.
#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn settle_account(
    local: &mut Local,
    dir: &Path,
    config: &Config,
    relay: &crate::relay::Relay,
    output: &mut impl Write,
    mut new_link: Option<&mut NewLink>,
) -> Result<Option<crate::share::account::Joining>, Failure> {
    use crate::share::account::{self, Account, State};
    use crate::share::using;
    let Some(mut account) = local.loaded.new_account().await? else {
        return Ok(None);
    };
    let anonymous = HttpTransport::for_relay(relay, "")?;
    let mut waits = SETTLE_WAITS.into_iter();
    let mut wait = 0;
    let mut said = false;
    loop {
        if account.forget(OffsetDateTime::now_utc()) {
            local.loaded.set_new_account(&account).await?;
        }
        match account.state() {
            State::Made => break,
            State::Refused => {
                // The refused try's password was never an account's. Here, so that a stop
                // between the two writes leaves it only until the next opening.
                local.loaded.forget_account_password().await?;
                local.kept = None;
                let _ = writeln!(output, "{}", using::NO_ACCOUNT);
                let joining = match new_link.as_mut() {
                    Some(ask) => ask(&config.user_id)?,
                    None => None,
                };
                let Some(joining) = joining else {
                    let text = using::ask_for_another(&reopen_or_words(dir));
                    return Err(Failure::refused(text).code("invitation-refused"));
                };
                let password = generate_account_password();
                let record = kept_password_record(config, &password.0)?;
                account = Account::prepared(joining);
                local.loaded.prepare(&account, record).await?;
                local.kept = Some(password);
            }
            before @ (State::Prepared | State::Unknown) => {
                let sent = before == State::Unknown;
                // In the store first: from here on the account may exist.
                account.set(State::Unknown);
                local.loaded.set_new_account(&account).await?;
                let password = local
                    .kept
                    .as_ref()
                    .ok_or_else(|| stored_password_unusable("it is not there"))?;
                let wanted = account::Wanted {
                    user_id: &config.user_id,
                    device_id: &config.device_id,
                    password: &password.0,
                };
                let link = account.joining().map(|j| &j.link);
                let invite = account::Invite {
                    code: link.and_then(|l| l.invite()),
                    until: link.and_then(|l| l.until()),
                    now: &OffsetDateTime::now_utc,
                };
                let relay_heard = account::Heard::by(&anonymous);
                let state = account::settle(&relay_heard, &wanted, &invite, sent).await;
                if state == State::Unknown {
                    if !said {
                        let text = using::not_known(relay_heard.away());
                        let _ = writeln!(output, "{text}");
                        said = true;
                    }
                    wait = waits.next().unwrap_or(wait);
                    let wait = std::time::Duration::from_secs(wait);
                    let wait = account.next_look(wait, OffsetDateTime::now_utc());
                    tokio::time::sleep(wait).await;
                    continue;
                }
                account.set(state);
                local.loaded.set_new_account(&account).await?;
                if state == State::Made {
                    let _ = writeln!(output, "{}", using::made(dir));
                }
            }
        }
    }
    Ok(account.joining().cloned())
}

/// Asks for another link, when the relay did not take the first one's invitation, and all its
/// questions again. For the account with this user ID. `None`: not now.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub type NewLink = dyn FnMut(&str) -> Result<Option<crate::share::account::Joining>, Failure>;

/// `pair invite`: returns the invite to pass to the other owner out of band.
pub async fn pair_invite(
    dir: &Path,
    valid_minutes: u64,
    secrets: &mut impl Secrets,
) -> Result<Invite, Failure> {
    let mut session = Session::open(dir, secrets).await?;
    let invite = session
        .agent
        .create_invite(std::time::Duration::from_secs(valid_minutes * 60))
        .await;
    session.close().await;
    Ok(invite?)
}

/// `pair accept`: returns the local pairing ID and the acceptance to pass back.
pub async fn pair_accept(
    dir: &Path,
    invite: &Invite,
    secrets: &mut impl Secrets,
) -> Result<(String, Acceptance), Failure> {
    let mut session = Session::open(dir, secrets).await?;
    let accepted = session.agent.accept_invite(invite).await;
    session.close().await;
    Ok(accepted?)
}

// ---- registration (Decision 009, 2a) -------------------------------------------------------

const DUMMY_STAGE: &str = "m.login.dummy";
const TOKEN_STAGE: &str = "m.login.registration_token";
/// The longest session ID taken from a relay's registration challenge.
const MAX_SESSION: usize = 255;

/// A relay's user-interactive registration challenge (an HTTP 401), read strictly.
struct Challenge {
    session: String,
    flows: Vec<Vec<String>>,
    completed: Vec<String>,
    /// A Matrix error code given with the challenge, if it is one.
    errcode: Option<String>,
    /// Whether the answer carried any error at all (`errcode` or `error`, whatever their
    /// form): a challenge with an error is never clean, even if its code was not kept.
    has_error: bool,
}

fn read_challenge(body: &Value) -> Option<Challenge> {
    let session = body["session"]
        .as_str()
        .filter(|s| {
            (1..=MAX_SESSION).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.=+/".contains(&b))
        })?
        .to_owned();
    let strings = |v: &Value| -> Option<Vec<String>> {
        v.as_array()?
            .iter()
            .map(|x| x.as_str().map(str::to_owned))
            .collect()
    };
    let flows = body["flows"]
        .as_array()?
        .iter()
        .map(|f| strings(&f["stages"]))
        .collect::<Option<Vec<_>>>()?;
    let completed = match &body["completed"] {
        Value::Null => Vec::new(),
        v => strings(v)?,
    };
    let errcode = body["errcode"]
        .as_str()
        .filter(|c| c.len() <= 64 && c.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
        .map(str::to_owned);
    // By the key's presence: indexing gives Null both for an absent key and for an
    // explicit null, and an explicit null is still an error field the answer carried.
    let has_error = body.get("errcode").is_some() || body.get("error").is_some();
    Some(Challenge {
        session,
        flows,
        completed,
        errcode,
        has_error,
    })
}

/// How the program will complete a challenge: one flow it supports entirely, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// The dummy stage alone, in the relay's session (an open relay).
    Dummy,
    /// The invitation, then the dummy stage if the flow has one.
    Token { then_dummy: bool },
}

fn choose_flow(c: &Challenge) -> Option<Plan> {
    let is =
        |f: &Vec<String>, stages: &[&str]| f.iter().map(String::as_str).eq(stages.iter().copied());
    if c.flows.iter().any(|f| is(f, &[DUMMY_STAGE])) {
        Some(Plan::Dummy)
    } else if c.flows.iter().any(|f| is(f, &[TOKEN_STAGE])) {
        Some(Plan::Token { then_dummy: false })
    } else if c.flows.iter().any(|f| is(f, &[TOKEN_STAGE, DUMMY_STAGE])) {
        Some(Plan::Token { then_dummy: true })
    } else {
        None
    }
}

/// A stage as it may be shown: fixed text for the stages the Matrix specification names,
/// and one placeholder for anything else. Nothing the relay sent is ever printed.
fn stage_name(stage: &str) -> &'static str {
    match stage {
        DUMMY_STAGE => "no step (m.login.dummy)",
        TOKEN_STAGE => "an invitation (m.login.registration_token)",
        "m.login.recaptcha" => "a captcha",
        "m.login.email.identity" => "an email address",
        "m.login.msisdn" => "a phone number",
        "m.login.terms" => "accepting terms",
        "m.login.sso" => "single sign-on",
        _ => "a step the program does not know",
    }
}

fn registration_closed(c: Option<&Challenge>) -> Failure {
    let mut asked: Vec<&'static str> = c
        .map(|c| c.flows.iter().flatten().map(|s| stage_name(s)).collect())
        .unwrap_or_default();
    asked.sort_unstable();
    asked.dedup();
    asked.truncate(8);
    let said = if asked.is_empty() {
        String::new()
    } else {
        format!(" (it asks for: {})", asked.join(", "))
    };
    Failure::refused(format!(
        "this relay does not let the program create an account now{said}: ask its operator for an invitation, or for an account made for this inbox (then: init --existing-account); nothing was registered"
    ))
    .code("registration-closed")
}

/// The relay's answer did not say whether the account was made.
fn registration_uncertain() -> Failure {
    Failure::refused(
        "the relay's answer did not say whether the account was made, so nothing more was sent: the invitation may have been used (its operator's list of invitations shows its uses)",
    )
}

/// A 403 to `register`: registration is closed, unless the relay refuses this address
/// altogether (its versions answer is a 403 too). A 403 says that access was refused,
/// not why.
async fn closed_or_access_refused(anonymous: &impl Transport) -> Failure {
    match anonymous
        .call(Method::Get, "/_matrix/client/versions", None)
        .await
    {
        Err(TransportError::Status { status: 403, .. }) => access_refused(),
        _ => registration_closed(None),
    }
}

fn access_refused() -> Failure {
    Failure::refused(
        "the relay refused this address (it may not be open to it yet): ask its operator; nothing was registered",
    )
    .code("relay-access-refused")
}

/// What a registration answered, and whether a request carrying the invitation was sent
/// (then a refusal of that answer must still say the invitation may have been used).
#[derive(Debug)]
pub(crate) struct Registered {
    pub(crate) answer: Value,
    invitation_sent: bool,
}

/// `register`, with the dummy stage first, and an invitation only when the relay asks
/// for one in a flow the program can complete (Decision 009, 2a): the session, the flows,
/// the user name, the origin and the trust stay fixed; the name is checked before the
/// invitation is used; the invitation is sent once, and never again after an unclear
/// answer.
pub(crate) async fn register_account(
    anonymous: &impl Transport,
    user: &str,
    password: &str,
    device_id: &str,
    secrets: &mut impl Secrets,
) -> Result<Registered, Failure> {
    let path = format!("{CS}/register");
    let body = |auth: Value| {
        json!({
            "username": user, "password": password, "device_id": device_id, "auth": auth,
        })
    };
    let without = |answer: Value| Registered {
        answer,
        invitation_sent: false,
    };
    let challenge = match anonymous
        .call(
            Method::Post,
            &path,
            Some(body(json!({ "type": DUMMY_STAGE }))),
        )
        .await
    {
        Ok(answer) => return Ok(without(answer)),
        Err(TransportError::Status { status: 403, .. }) => {
            return Err(closed_or_access_refused(anonymous).await)
        }
        Err(TransportError::Status {
            status: 401,
            body: answer,
        }) => read_challenge(&answer).ok_or_else(|| {
            Failure::refused(
                "the relay's registration challenge is malformed: nothing was registered",
            )
        })?,
        Err(e) => return Err(registration_failure(e)),
    };
    let session = challenge.session.clone();
    match choose_flow(&challenge) {
        None => Err(registration_closed(Some(&challenge))),
        // An open relay that ties the dummy stage to its session.
        Some(Plan::Dummy) => anonymous
            .call(
                Method::Post,
                &path,
                Some(body(json!({ "type": DUMMY_STAGE, "session": session }))),
            )
            .await
            .map(without)
            .map_err(registration_failure),
        Some(Plan::Token { then_dummy }) => {
            // The state the relay starts from: only the dummy stage, which was sent, may
            // already be completed.
            if challenge.completed.iter().any(|s| s != DUMMY_STAGE) {
                return Err(registration_uncertain_before());
            }
            // The name first, so that a name the relay says is taken does not use the
            // invitation. This is advice, not a reservation.
            match anonymous
                .call(
                    Method::Get,
                    &format!("{CS}/register/available?username={}", query_value(user)),
                    None,
                )
                .await
            {
                Ok(v) if v["available"] == Value::Bool(true) => {}
                Err(TransportError::Status { status: 400, body })
                    if body["errcode"] == "M_USER_IN_USE" =>
                {
                    return Err(Failure::refused(
                        "this user name is already taken on this relay: choose another; the invitation was not used",
                    )
                    .code("name-taken"))
                }
                _ => {
                    return fail(
                        "the relay did not say whether this name is free, so the invitation was not used: try again",
                    )
                }
            }
            // No request carrying an invitation is sent without one.
            // Wiped when this request has returned (the request body built from it is a
            // copy the code cannot wipe).
            let token = Plain(secrets.get(Secret::RegistrationToken)?);
            let sent = anonymous
                .call(
                    Method::Post,
                    &path,
                    Some(body(
                        json!({ "type": TOKEN_STAGE, "token": token.0.as_str(), "session": session }),
                    )),
                )
                .await;
            drop(token);
            let sent_ok = |answer: Value| Registered {
                answer,
                invitation_sent: true,
            };
            let next = match sent {
                Ok(answer) => return Ok(sent_ok(answer)),
                Err(TransportError::Status {
                    status: 401,
                    body: answer,
                }) => read_challenge(&answer).ok_or_else(registration_uncertain)?,
                Err(TransportError::Status { status: 400, body })
                    if body["errcode"] == "M_USER_IN_USE" =>
                {
                    return Err(Failure::refused(
                        "this user name was taken just now: choose another; the invitation may have been used (its operator can tell)",
                    )
                    .code("name-taken"))
                }
                Err(_) => return Err(registration_uncertain()),
            };
            // The same session and the same flows, and nothing completed but what was
            // sent.
            if next.session != session
                || next.flows != challenge.flows
                || next
                    .completed
                    .iter()
                    .any(|s| s != DUMMY_STAGE && s != TOKEN_STAGE)
            {
                return Err(registration_uncertain());
            }
            if !next.completed.iter().any(|s| s == TOKEN_STAGE) {
                // Refused only when the answer refuses the invitation itself: its stage
                // left incomplete, with M_FORBIDDEN, which is what the pinned relay gives an
                // invalid invitation. M_UNAUTHORIZED is a generic authorization error, and a
                // rate limit or any other error is not a refusal of the invitation either.
                let refusal = next.errcode.as_deref() == Some("M_FORBIDDEN");
                return Err(if refusal {
                    Failure::refused(
                        "The relay did not accept this invitation. Check you typed it exactly; if it still fails, it may be used or expired: ask its operator for a new one.",
                    )
                    .code("invitation-refused")
                } else {
                    registration_uncertain()
                });
            }
            // The invitation's stage completed: the dummy stage follows only on a clean
            // challenge. An error beside the completed stage contradicts it.
            if !then_dummy || next.has_error || next.completed.iter().any(|s| s == DUMMY_STAGE) {
                return Err(registration_uncertain());
            }
            anonymous
                .call(
                    Method::Post,
                    &path,
                    Some(body(json!({ "type": DUMMY_STAGE, "session": session }))),
                )
                .await
                .map(sent_ok)
                .map_err(|_| registration_uncertain())
        }
    }
}

/// The relay's challenge was not in a state the program starts from: nothing carrying the
/// invitation was asked for or sent.
fn registration_uncertain_before() -> Failure {
    Failure::refused(
        "the relay's registration challenge was not in the state this program starts from, so the invitation was not asked for or sent: nothing was registered",
    )
}

/// `text` as a URL query value: unreserved characters as they are, every other byte
/// percent-encoded, so that the name checked is exactly the name registered.
fn query_value(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A failed registration, as the owner sees it. A user name the relay already has
/// (Matrix: HTTP 400 with `M_USER_IN_USE`) is said in words; anything else is reported
/// as before. Either way it is a refusal, and nothing of the relay's answer is shown.
fn registration_failure(e: TransportError) -> Failure {
    match &e {
        TransportError::Status { status: 400, body } if body["errcode"] == "M_USER_IN_USE" => {
            Failure::refused("this user name is already taken on this relay: choose another --user")
                .code("name-taken")
        }
        _ => e.into(),
    }
}

/// `pair confirm`: returns the local pairing ID. The room is joined by `run`.
pub async fn pair_confirm(
    dir: &Path,
    acceptance: &Acceptance,
    secrets: &mut impl Secrets,
) -> Result<String, Failure> {
    let mut session = Session::open(dir, secrets).await?;
    let confirmed = session.agent.confirm(acceptance).await;
    session.close().await;
    Ok(confirmed?)
}

// ---- status ------------------------------------------------------------------------------------

/// What `status` reports. Nothing in it is secret.
pub struct StatusReport {
    pub user_id: String,
    pub relay: String,
    pub relay_answers: bool,
    pub pairings: Vec<crate::agent::PairingRecord>,
}

/// `status`: reads the inbox's configuration and state files and asks the relay one
/// unauthenticated question (`GET /_matrix/client/versions`, at most 5 seconds, under
/// the same loopback-only, no-redirect, no-proxy policy as every relay call). It asks no
/// secret, does not open the store, takes no lock and changes nothing, so it can run
/// while `run` does.
pub async fn status(dir: &Path) -> Result<StatusReport, Failure> {
    if !dir.join("config.json").is_file() {
        return Err(Failure::refused(format!(
            "no inbox at {}: create one with init",
            inert(&dir.to_string_lossy())
        ))
        .code("no-inbox-here"));
    }
    let config: Config = read_json(&dir.join("config.json"))?;
    let pairings = crate::agent::read_pairings(dir)
        .map_err(|e| Failure::refused(format!("the inbox's state cannot be read: {e}")))?;
    // Anonymous: no secret is asked, so the store and its relay record are not read here.
    // The probe uses config.json's origin and trust (a pinned CA must match), and sends no
    // credential; the account's binding is checked by the commands that use the account.
    let relay_answers = match config_relay(dir, &config) {
        Ok(relay) => relay_answers_for(&relay).await,
        Err(_) => false,
    };
    Ok(StatusReport {
        user_id: config.user_id,
        relay: config.relay,
        relay_answers,
        pairings,
    })
}

/// True if `relay` answers `GET /_matrix/client/versions` within 5 seconds with what a
/// Matrix relay gives: an object whose `versions` is a non-empty list of strings. Any
/// other answer, even valid JSON from another service on that port, is not counted. It
/// is unauthenticated, under the transport's loopback, no-redirect, no-proxy policy, and
/// says nothing about which relay it is.
pub async fn relay_answers(relay: &str) -> bool {
    match system_relay(relay) {
        Ok(relay) => relay_answers_for(&relay).await,
        Err(_) => false,
    }
}

/// [`relay_answers`] for a relay already read, with its trust.
pub async fn relay_answers_for(relay: &crate::relay::Relay) -> bool {
    let Ok(probe) = HttpTransport::for_relay(relay, "") else {
        return false;
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        probe.call(Method::Get, "/_matrix/client/versions", None),
    )
    .await
    {
        Ok(Ok(answer)) => answer["versions"]
            .as_array()
            .is_some_and(|v| !v.is_empty() && v.iter().all(Value::is_string)),
        _ => false,
    }
}

/// `status`'s lines for a person: each one fixed text apart from its values, which are
/// shown inert (a reason or a user ID from the state file cannot act on the terminal).
pub fn status_lines(inbox: &Path, report: &StatusReport) -> Vec<String> {
    let mut lines = vec![
        format!(
            "status: inbox at {} (user {})",
            inert(&inbox.to_string_lossy()),
            inert(&report.user_id)
        ),
        if report.relay_answers {
            format!("status: relay at {} answers", inert(&report.relay))
        } else if report.relay.starts_with("https://") {
            format!(
                "status: relay at {} does not answer: check that it is running and reachable, and that its certificate is valid for this address (with a pinned CA, that it chains to relay-ca.pem)",
                inert(&report.relay)
            )
        } else {
            format!(
                "status: relay at {} does not answer: check that it is running (and, on another machine, your tunnel)",
                inert(&report.relay)
            )
        },
        format!(
            "status: {} pairing{}",
            report.pairings.len(),
            if report.pairings.len() == 1 { "" } else { "s" }
        ),
    ];
    for p in &report.pairings {
        let mut line = format!(
            "  {}  {}  {}",
            inert(&p.pairing_id),
            inert(&p.user_id),
            p.state
        );
        if let Some(why) = &p.reason {
            line.push_str(&format!(": {}", inert(why)));
        }
        lines.push(line);
    }
    lines
}

// ---- setup (Decision 002, section 2) -----------------------------------------------------------

/// How `setup` talks to the person: the questions and what it says between them.
pub trait SetupIo {
    /// Writes `prompt` and returns the line typed, shown as it is typed. The end of input
    /// is an error, never an empty answer.
    fn ask(&mut self, prompt: &str) -> std::io::Result<String>;
    /// The same for a secret: not shown.
    fn ask_hidden(&mut self, prompt: &str) -> std::io::Result<String>;
    fn say(&mut self, line: &str);
    /// [`SetupIo::ask`] for a yes: whatever was typed before the question was shown answers
    /// nothing. If that can't be made sure, this is an error, and so it is by default.
    fn ask_fresh(&mut self, _prompt: &str) -> std::io::Result<String> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    /// The link the person was sent, pasted and not shown, after `prompt`; `None` for Return
    /// alone. A way to ask that has no such paste never has one.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ask_link(&mut self, _prompt: &str) -> std::io::Result<Option<AskedLink>> {
        Ok(None)
    }
}

/// What came of asking for a link.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub enum AskedLink {
    Link(Box<crate::share::Link>),
    /// Why it is none, as it is said.
    Not(String),
}

/// What `setup` checks with the relay before anything is made.
pub trait SetupChecks {
    /// [`relay_answers`].
    fn relay_answers(&mut self, relay: &str) -> impl std::future::Future<Output = bool>;
    /// Whether the relay still has `name` free; `None` when it does not say.
    fn name_free(
        &mut self,
        relay: &str,
        name: &str,
    ) -> impl std::future::Future<Output = Option<bool>>;
    /// Whether the relay refuses this address outright (its versions answer is a 403), for
    /// a relay that did not answer as one (Decision 009, 2c). A 403 says that access was
    /// refused, not why.
    fn relay_refuses_access(&mut self, _relay: &str) -> impl std::future::Future<Output = bool> {
        async { false }
    }
}

/// The relay, asked for real: one unauthenticated request each, with a 5-second limit,
/// under the transport's loopback, no-redirect, no-proxy policy. No credential is sent.
pub struct LiveChecks;

impl SetupChecks for LiveChecks {
    async fn relay_answers(&mut self, relay: &str) -> bool {
        relay_answers(relay).await
    }

    async fn relay_refuses_access(&mut self, relay: &str) -> bool {
        let Ok(probe) = HttpTransport::new(relay, "") else {
            return false;
        };
        matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                probe.call(Method::Get, "/_matrix/client/versions", None),
            )
            .await,
            Ok(Err(TransportError::Status { status: 403, .. }))
        )
    }

    async fn name_free(&mut self, relay: &str, name: &str) -> Option<bool> {
        let probe = HttpTransport::new(relay, "").ok()?;
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            probe.call(
                Method::Get,
                &format!("{CS}/register/available?username={name}"),
                None,
            ),
        )
        .await
        .ok()?;
        match answer {
            Ok(v) => v["available"].as_bool(),
            Err(TransportError::Status { status: 400, body })
                if body["errcode"] == "M_USER_IN_USE" =>
            {
                Some(false)
            }
            Err(_) => None,
        }
    }
}

/// The answers `setup` collected, all checked. The secrets are given to `init` as its
/// [`Secrets`], and are not kept anywhere else. A new account's password is not among
/// them: `init` makes it and keeps it in the store (Decision 015, 1).
pub struct SetupAnswers {
    pub dir: PathBuf,
    pub relay: String,
    pub user: String,
    /// The name is taken, and the person said it is an account made for this inbox alone:
    /// its complete Matrix ID, as the person gave it. The inbox logs in to exactly that
    /// account instead of registering (Decision 009, 2b).
    pub existing_account: Option<String>,
    passphrase: String,
    /// An existing account's password, as the person gave it (Decision 009, 2b); `None`
    /// for an account `setup` registers, whose password is never asked.
    password: Option<String>,
    /// The relay invitation, if one was typed: sent only if the relay's registration asks
    /// for one, and kept in memory only.
    invitation: Option<String>,
    /// The person was sent a link, and said yes to all of it: the inbox is made from it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub joining: Option<crate::share::account::Joining>,
}

/// The questions about a link for somebody with no account on its relay, up to the one yes.
/// `account`: the user ID the account will have. `between`: asked after the person said that
/// the link came from who it names. `None`: they stopped, and were told that nothing was used.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn link_questions(
    io: &mut impl SetupIo,
    link: crate::share::Link,
    account: &str,
    between: impl FnOnce(&mut dyn SetupIo) -> Result<(), Failure>,
) -> Result<Option<crate::share::account::Joining>, Failure> {
    use crate::share::using::{self, Account, Next, Using};
    let stopped = |_: std::io::Error| Failure::refused("setup: stopped; the link was not used");
    // Without an invitation it is for an inbox that is connected to its owner already.
    let why = match (link.until(), link.invite()) {
        (Some(until), _) if until <= OffsetDateTime::now_utc() => {
            Some(crate::share::attempt::Unfit::Late)
        }
        (_, None) => Some(crate::share::attempt::Unfit::NotThisInbox),
        _ => None,
    };
    if let Some(why) = why {
        io.say(&using::unfit(&link, &why));
        return Ok(None);
    }
    let (mut using, mut text) = Using::start(link, Account::New(account.to_owned()), None);
    let mut between = Some(between);
    // Whether the link came from who it names, and the last yes, are decided on what is on the
    // screen: never by what was typed before.
    let mut fresh = true;
    loop {
        let prompt = format!("{text} ");
        let line = if fresh {
            io.ask_fresh(&prompt)
        } else {
            io.ask(&prompt)
        };
        let line = line.map_err(stopped)?;
        fresh = false;
        text = match using.answer(&line, OffsetDateTime::now_utc()) {
            Next::Ask { text, fresh: yes } => {
                fresh = yes;
                text
            }
            Next::Known => {
                if let Some(between) = between.take() {
                    between(io)?;
                }
                using.question()
            }
            Next::Stop(text) => {
                io.say(&text);
                return Ok(None);
            }
            Next::Use {
                link,
                called,
                question,
            } => {
                let joining = crate::share::account::Joining::new(*link, called, question.as_ref());
                return Ok(Some(joining));
            }
        };
    }
}

/// Asks for a link until one is pasted; `None` for Return alone.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn pasted_link(io: &mut impl SetupIo, prompt: &str) -> Result<Option<crate::share::Link>, Failure> {
    let stopped = |_: std::io::Error| Failure::refused("setup: stopped; nothing was made");
    // The paste ends by itself. A Return pressed after it out of habit is no "no link".
    let mut habit = false;
    let mut tries = 0;
    while tries < SETUP_TRIES {
        match io.ask_link(prompt).map_err(stopped)? {
            None if std::mem::take(&mut habit) => io.say(crate::share::using::ONLY_RETURN),
            None => return Ok(None),
            Some(AskedLink::Link(link)) => return Ok(Some(*link)),
            Some(AskedLink::Not(why)) => {
                io.say(&why);
                (habit, tries) = (true, tries + 1);
            }
        }
    }
    fail(format!(
        "setup: stopped after {SETUP_TRIES} tries; nothing was made"
    ))
}

/// [`NewLink`] on the owner's terminal, for the inbox in `dir`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn new_link_from_terminal(dir: &Path) -> Box<NewLink> {
    let config = dir.join("config.json");
    Box::new(move |user_id| {
        let config: Config = read_json(&config)?;
        let relay = crate::relay::Origin::parse(&config.relay)
            .map_err(|why| Failure::refused(why.to_string()))?;
        let relay = crate::share::link::written(&relay);
        ask_new_link(&mut TerminalSetup { fresh: true }, &relay, user_id)
    })
}

/// Another link for an inbox whose first one could not make its account: see [`NewLink`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn ask_new_link(
    io: &mut impl SetupIo,
    relay: &str,
    user_id: &str,
) -> Result<Option<crate::share::account::Joining>, Failure> {
    use crate::share::{account, using};
    let Some(link) = pasted_link(io, using::ASK_NEW)? else {
        return Ok(None);
    };
    let name = user_id.trim_start_matches('@').split(':').next();
    let same = account::user_id(name.unwrap_or_default(), &link);
    if link.relay() != relay || same.as_deref() != Some(user_id) {
        io.say(&using::unfit(
            &link,
            &crate::share::attempt::Unfit::OtherRelay,
        ));
        return Ok(None);
    }
    link_questions(io, link, user_id, |_| Ok(()))
}

impl Secrets for SetupAnswers {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        Ok(match secret {
            Secret::StorePassphrase => self.passphrase.clone(),
            Secret::AccountPassword => self.password.clone().ok_or_else(|| {
                Failure::secret(
                    "setup makes this account's password itself and keeps it in the inbox: it is not asked",
                )
            })?,
            // Asked before the name (golden path, step 2), given only when the relay asks.
            Secret::RegistrationToken => self.invitation.take().ok_or_else(|| {
                Failure::refused(setup_needs_invitation()).code("registration-closed")
            })?,
        })
    }
}

impl SetupAnswers {
    /// The two secrets, moved into a provider that gives each once (Decision 015, 2): the
    /// session `setup` opens takes them for its one store opening and its one login, and
    /// nothing keeps them after that. The answers keep no copy.
    pub fn into_session_secrets(mut self) -> SessionSecrets {
        SessionSecrets {
            passphrase: Some(std::mem::take(&mut self.passphrase)),
            password: self.password.take(),
        }
    }
}

impl Drop for SetupAnswers {
    fn drop(&mut self) {
        wipe(&mut self.passphrase);
        for secret in [&mut self.password, &mut self.invitation]
            .into_iter()
            .flatten()
        {
            wipe(secret);
        }
    }
}

/// Overwrites a secret's bytes before its memory is given back.
fn wipe(secret: &mut String) {
    // SAFETY: zero bytes are valid UTF-8.
    unsafe { secret.as_mut_vec() }.fill(0);
    secret.clear();
}

/// `setup`'s secrets for the session it opens: each is given out once, then gone. A second
/// request for either fails closed: there is no second store opening and no second login.
pub struct SessionSecrets {
    passphrase: Option<String>,
    password: Option<String>,
}

impl Secrets for SessionSecrets {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        let slot = match secret {
            Secret::StorePassphrase => &mut self.passphrase,
            Secret::AccountPassword => &mut self.password,
            Secret::RegistrationToken => {
                return Err(Failure::secret("no invitation is asked for in a session"))
            }
        };
        slot.take().ok_or_else(|| {
            Failure::secret("that secret was already used once: the session does not ask again")
        })
    }
}

impl Drop for SessionSecrets {
    fn drop(&mut self) {
        for secret in [&mut self.passphrase, &mut self.password]
            .into_iter()
            .flatten()
        {
            wipe(secret);
        }
    }
}

/// How many times a question is asked before `setup` stops.
const SETUP_TRIES: usize = 5;

/// `setup`'s first two lines: what a relay is, and what to have ready (golden path, step 2).
pub const SETUP_RELAY_LINES: [&str; 2] = [
    "Your relay is the service that carries your encrypted messages.",
    "Its operator gave you the relay's address and, for most relays,\na relay invitation that works once.",
];

/// `setup`'s refusal when the relay asked for a relay invitation and none was typed.
pub fn setup_needs_invitation() -> String {
    format!(
        "This relay needs a relay invitation. Ask its operator for one.\nThen paste this line to start again:\n{}",
        setup_or_words()
    )
}

/// `setup`'s refusal for `why`. Unless the relay refused the invitation, it may have registered
/// the name before this stopped.
pub fn setup_stopped(why: &str, code: &str) -> String {
    if code == "invitation-refused" {
        return format!(
            "{why}\nThen paste this line to start again:\n{}",
            setup_or_words()
        );
    }
    let end = if why.ends_with('.') { "" } else { "." };
    format!(
        "{why}{end}\nIf the relay registered the name before this stopped, that name stays taken.\nTo start again with a new folder and another name, paste this line:\n{}",
        setup_or_words()
    )
}

/// The line that starts `setup`, from any window: the running program by its full path.
fn setup_or_words() -> String {
    match std::env::current_exe().ok().and_then(|p| shell_word(&p)) {
        Some(program) => format!("  {program} setup"),
        None => "  (the program, by its full path, then setup:\n  it cannot be shown as one line to paste)"
            .to_owned(),
    }
}

/// What the program prints for a refusal: the text, and its code in brackets unless it is
/// `other`. A text that ends in a line to paste has the code on its first line instead, so
/// that the last one can be pasted as it stands.
pub fn refusal_text(message: &str, code: &str) -> String {
    if code == "other" {
        return format!("agent-inbox: {message}");
    }
    match message.split_once('\n') {
        Some((first, rest)) if rest.lines().last().is_some_and(|l| l.starts_with("  ")) => {
            format!("agent-inbox: {first} [{code}]\n{rest}")
        }
        _ => format!("agent-inbox: {message} [{code}]"),
    }
}

/// A relay user name as `setup` takes it: 1 to 64 of lowercase letters, digits, `.`, `_`
/// and `-` (a subset of what Matrix allows in a user ID's local part).
pub fn valid_user_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// `setup`'s question for the folder: a new or empty one. `None`: too many tries.
fn setup_folder(
    io: &mut (impl SetupIo + ?Sized),
    default: &Path,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<Option<PathBuf>, Failure> {
    let stopped = |_: std::io::Error| Failure::refused("setup: stopped; nothing was made");
    // A suggested folder that already holds an inbox is not offered: it is named, and
    // Return alone asks again.
    let taken = default.join("config.json").exists();
    let mut dir = None;
    for _ in 0..SETUP_TRIES {
        let typed = if taken {
            io.say("Where should your inbox keep its files?");
            io.ask(&format!(
                "An inbox is already in {}.\nFor a second inbox, type another folder: ",
                inert(&default.to_string_lossy())
            ))
        } else {
            io.ask(&format!(
                "Where should your inbox keep its files? [{}] ",
                inert(&default.to_string_lossy())
            ))
        }
        .map_err(stopped)?;
        let typed = typed.trim();
        let path = if typed.is_empty() {
            if taken {
                continue;
            }
            default.to_owned()
        } else if let (Some(rest), Some(home)) = (typed.strip_prefix("~/"), home) {
            home.join(rest)
        } else {
            absolute(Path::new(typed), cwd)
        };
        if path.join("config.json").exists() {
            let mut text = format!(
                "setup: an inbox exists at {} already; nothing was changed.",
                inert(&path.to_string_lossy())
            );
            if let Some(line) = command_line(&path, "status") {
                text.push_str(&format!(
                    "\nTo see it, run this line:\n  {line}\nTo start another one, paste this line and give a new folder:\n{}",
                    setup_or_words()
                ));
            }
            return Err(Failure::refused(text).code("inbox-exists"));
        }
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                dir = Some(path);
                break;
            }
            Err(e) => io.say(&format!(
                "That folder cannot be checked ({e}): give another."
            )),
            Ok(m) if m.is_dir() => {
                if open_to_setup(&path) {
                    dir = Some(path);
                    break;
                }
                io.say("That folder is not empty: give a new folder, or an empty one.");
            }
            Ok(_) => io.say("That is not a folder: give a folder."),
        }
    }
    Ok(dir)
}

/// `setup`'s passphrase question, typed twice. `None`: too many tries.
fn setup_passphrase(io: &mut (impl SetupIo + ?Sized)) -> Result<Option<String>, Failure> {
    let stopped = |_: std::io::Error| Failure::refused("setup: stopped; nothing was made");
    let mut passphrase = None;
    for _ in 0..SETUP_TRIES {
        let first = io
            .ask_hidden(
                "You will need a passphrase each time you open your inbox.\nType a new passphrase for your inbox (not shown): ",
            )
            .map_err(stopped)?;
        if first.is_empty() {
            io.say("It cannot be empty.");
            continue;
        }
        let again = io.ask_hidden("Again, to check: ").map_err(stopped)?;
        if again != first {
            io.say("The two did not match: once more.");
            continue;
        }
        passphrase = Some(first);
        break;
    }
    Ok(passphrase)
}

/// `setup` for somebody who was sent a link: one yes at the end, and until then the relay has
/// heard nothing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn setup_from_link(
    io: &mut impl SetupIo,
    link: crate::share::Link,
    default: &Path,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<SetupAnswers, Failure> {
    use crate::share::account;
    let too_many = || {
        Failure::refused(format!(
            "setup: stopped after {SETUP_TRIES} tries; nothing was made"
        ))
    };
    // An account on that relay already: the link is used from there, and makes no other.
    if let Ok(config) = read_json::<Config>(&default.join("config.json")) {
        let same = crate::relay::Origin::parse(&config.relay)
            .is_ok_and(|o| crate::share::link::written(&o) == link.relay());
        if same {
            return Err(Failure::refused(format!(
                "You have an inbox on this link's relay already, in {}.\nThe link was not used. Open that inbox:\n{}\nThere, type  connect  and paste the link again.",
                inert(&default.to_string_lossy()),
                reopen_or_words(default)
            ))
            .code("inbox-exists"));
        }
    }
    let user = account::random_name();
    let relay = link.relay().to_owned();
    let user_id = account::user_id(&user, &link)
        .ok_or_else(|| Failure::refused("this link names no account; it was not used"))?;
    let mut made = None;
    let joining = link_questions(io, link, &user_id, |io| {
        let dir = if open_to_setup(default) {
            default.to_owned()
        } else {
            setup_folder(io, default, cwd, home)?.ok_or_else(too_many)?
        };
        let passphrase = setup_passphrase(io)?.ok_or_else(too_many)?;
        made = Some((dir, Plain(passphrase)));
        Ok(())
    })?;
    let (Some(joining), Some((dir, mut passphrase))) = (joining, made) else {
        return Err(Failure::refused("setup: stopped; nothing was made"));
    };
    Ok(SetupAnswers {
        dir,
        relay,
        user: user_id,
        existing_account: None,
        passphrase: std::mem::take(&mut passphrase.0),
        password: None,
        invitation: None,
        joining: Some(joining),
    })
}

/// `setup`'s questions: one at a time, each checked when it is answered, and asked again
/// with the reason if it does not pass. Nothing is written and nothing is sent but the
/// two checks with the relay, until every answer is good. An inbox that exists already
/// is never touched: `setup` stops and says how to use it. The end of input, or too many
/// tries, stops it with nothing made.
pub async fn setup_questions(
    io: &mut impl SetupIo,
    checks: &mut impl SetupChecks,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<SetupAnswers, Failure> {
    let stopped = |_: std::io::Error| Failure::refused("setup: stopped; nothing was made");
    let too_many = || -> Result<SetupAnswers, Failure> {
        fail(format!(
            "setup: stopped after {SETUP_TRIES} tries; nothing was made"
        ))
    };

    let default = home.unwrap_or(cwd).join("agent-inbox");
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(link) = pasted_link(io, crate::share::using::ASK_FIRST)? {
        return setup_from_link(io, link, &default, cwd, home);
    }

    // The folder.
    let Some(dir) = setup_folder(io, &default, cwd, home)? else {
        return too_many();
    };

    // The relay (golden path, step 2): what it is and what to have ready, then its address.
    io.say(SETUP_RELAY_LINES[0]);
    io.say(SETUP_RELAY_LINES[1]);
    let mut relay = None;
    for _ in 0..SETUP_TRIES {
        let typed = io.ask("Relay address: ").map_err(stopped)?;
        let typed = typed.trim().to_owned();
        if typed.is_empty() {
            io.say("Type the address you were given, like https://relay.example.org.");
            continue;
        }
        if let Err(e) = HttpTransport::new(&typed, "") {
            io.say(&format!(
                "That is not a relay address this inbox can use ({e}).\nIt looks like https://relay.example.org or http://127.0.0.1:8008."
            ));
            continue;
        }
        if !checks.relay_answers(&typed).await {
            if checks.relay_refuses_access(&typed).await {
                io.say(&format!(
                    "The relay at {} refused this address (it may not be open to it yet):\nask its operator, then try again.",
                    inert(&typed)
                ));
            } else if typed.starts_with("https://") {
                io.say(&format!(
                    "No relay answered at {} within 5 seconds,\nor its certificate is not one this machine trusts:\ncheck the address, and that the relay is running.\nA relay with a certificate from a private CA is set up with init --relay-ca\n(docs/cli.md, A relay over HTTPS).",
                    inert(&typed)
                ));
            } else {
                io.say(&format!(
                    "No relay answered at {} within 5 seconds:\nstart it (or your tunnel), then try again.",
                    inert(&typed)
                ));
            }
            continue;
        }
        io.say("A relay answered.");
        relay = Some(typed);
        break;
    }
    let Some(relay) = relay else {
        return too_many();
    };

    // The relay invitation, before the name and the passphrase: kept in memory only, and
    // sent only if the relay's registration asks for one (golden path, step 2).
    let mut typed = io
        .ask_hidden(
            "If you were given no relay invitation, just press Return.\nRelay invitation (not shown as you paste it): ",
        )
        .map_err(stopped)?;
    // Owned by a wiping type at once: whatever stops setup from here (end of input, an
    // error, the attempts running out, a cancelled name check) overwrites it on drop.
    let mut invitation = Some(typed.trim())
        .filter(|t| !t.is_empty())
        .map(|t| Plain(t.to_owned()));
    wipe(&mut typed);

    // The name.
    let mut existing_account = None;
    let mut user = None;
    for _ in 0..SETUP_TRIES {
        let typed = io.ask("Your name on the relay: ").map_err(stopped)?;
        let typed = typed.trim().to_owned();
        if !valid_user_name(&typed) {
            io.say("Use 1 to 64 lowercase letters, digits, '.', '_' or '-'.");
            continue;
        }
        match checks.name_free(&relay, &typed).await {
            Some(true) => {}
            Some(false) => {
                // Nothing is chosen from a taken name by itself: only a yes makes it a login.
                let answer = io
                    .ask("That name is taken on this relay.\nIs it an account made for this inbox, with its password?\n[y = yes / Return = no] ")
                    .map_err(stopped)?;
                if !matches!(answer.trim(), "y" | "Y" | "yes" | "Yes" | "YES") {
                    io.say("Then choose another name.");
                    continue;
                }
                io.say(&format!("  {EXISTING_ACCOUNT_NOTICE}"));
                // The login must be answered for exactly this account. Its complete ID
                // comes from the person: the relay's address does not give the server's
                // name, and the relay's answer is what is being checked.
                let mut given = None;
                for _ in 0..SETUP_TRIES {
                    let id = io
                        .ask("Its full Matrix ID, as you were given it\n(it starts with @ and ends with the server's name, like @name:example.org): ")
                        .map_err(stopped)?;
                    let id = id.trim();
                    if existing_account_id(id).is_ok_and(|parsed| parsed.localpart() == typed) {
                        given = Some(id.to_owned());
                        break;
                    }
                    io.say(&format!(
                        "That is not the full Matrix ID of {typed}:\nit looks like @{typed}:server-name."
                    ));
                }
                let Some(given) = given else {
                    return too_many();
                };
                existing_account = Some(given);
            }
            // The relay did not say: an older relay, or no answer in time. Said as such,
            // not taken for free. A taken name is then refused at registration, with no
            // account made (the folder and its lock file are, as for any failed init).
            None => io.say(
                "  The relay did not say whether that name is free, so it was not checked:\n  if it is taken, setup will stop and say so.",
            ),
        }
        user = Some(typed);
        break;
    }
    let Some(user) = user else {
        return too_many();
    };

    // The secrets: the passphrase twice, and an existing account's password once. A new
    // account's password is made by the program and kept in the inbox (Decision 015, 1).
    let passphrase = setup_passphrase(io)?;
    let Some(passphrase) = passphrase else {
        return too_many();
    };
    let mut password = None;
    if existing_account.is_some() {
        for _ in 0..SETUP_TRIES {
            // An account that exists has its password already: the one made with it.
            let typed = io
                .ask_hidden("Password of that account (not shown; the one you were given for it): ")
                .map_err(stopped)?;
            if typed.is_empty() {
                io.say("It cannot be empty.");
                continue;
            }
            password = Some(typed);
            break;
        }
        if password.is_none() {
            return too_many();
        }
    }
    Ok(SetupAnswers {
        dir,
        relay,
        user,
        existing_account,
        passphrase,
        password,
        // Handed over to `SetupAnswers`, whose drop wipes it; the emptied `Plain` wipes
        // nothing more.
        invitation: invitation.as_mut().map(|kept| std::mem::take(&mut kept.0)),
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        joining: None,
    })
}

/// The folder an inbox lives in when nothing else is said: `~/agent-inbox` (Decision 015:
/// the program with no arguments opens the inbox there, or starts `setup`).
pub fn default_inbox_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("agent-inbox"))
}

/// The one line that opens the inbox at `dir` again, from any window (Decision 015, 1):
/// the running program by its full path, read from the running executable and not from
/// `PATH`, alone for the default folder and followed by `--dir <folder>` for another one.
/// `None` when a path cannot be printed as one shell word.
pub fn reopen_line(dir: &Path) -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let program = shell_word(&program)?;
    // Absolute, so that the line works from any folder; the folder as selected, without
    // following its links.
    let dir = std::path::absolute(dir).ok()?;
    let dir = dir.as_path();
    let default = default_inbox_dir();
    if default.as_deref() == Some(dir) {
        Some(program)
    } else {
        Some(format!("{program} --dir {}", shell_word(dir)?))
    }
}

fn reopen_or_words(dir: &Path) -> String {
    match reopen_line(dir) {
        Some(line) => format!("  {line}"),
        None => "  (the program, by its full path, with --dir and this inbox's folder:\n  they cannot be shown as one line to paste)".to_owned(),
    }
}

/// A validity in minutes, in words: `1 minute`, `60 minutes`.
fn minutes_said(minutes: i64) -> String {
    if minutes == 1 {
        "1 minute".to_owned()
    } else {
        format!("{minutes} minutes")
    }
}

/// What `setup` says as it makes a new account, or logs in to one made for this inbox; then,
/// for both, where the private keys are (the public ones do go to the relay).
pub const CREATING_LINE: &str = "Creating your account on the relay and your inbox's private keys…";
pub const LOGGING_IN_LINE: &str =
    "Logging in to your account on the relay and making your inbox's private keys…";
pub const KEYS_HERE_LINE: &str = "Your inbox keeps its private keys on this computer.";

/// `setup`'s one line for a new account whose relay password it made and keeps in the
/// inbox (Decision 015, 1).
pub const ONE_SECRET_LINE: &str =
    "Your inbox saves the relay password here. Your passphrase unlocks it, so\nyou need only your passphrase and this inbox folder.";

/// The first line of the session `setup` opens (golden path, step 2).
pub const SETUP_READY: &str = "Your inbox is ready and open in this window.";

/// The session `setup` opens says how to add a first contact, after a blank line (golden
/// path, step 2), in place of the contacts line a later opening gives.
pub const SETUP_CONTACT_HINTS: [&str; 4] = [
    "",
    "To add a contact:",
    "  if you are the one inviting, type   invite",
    "  if you were sent a block, type      accept",
];

/// Whether the relay asked this inbox to wait (HTTP 429): `Some` with the wait it gave
/// in milliseconds (`retry_after_ms`), if any.
pub fn relay_wait(e: &AgentError) -> Option<Option<u64>> {
    match e {
        AgentError::Transport(TransportError::Status { status: 429, body }) => {
            Some(body["retry_after_ms"].as_u64())
        }
        _ => None,
    }
}

/// What opening says when the relay asked it to wait: the wait it gave, rounded up to
/// minutes, or "a minute or two"; then the line that opens the inbox.
pub fn relay_wait_lines(wait_ms: Option<u64>, dir: &Path) -> String {
    let when = match wait_ms.map(|ms| ms.div_ceil(60_000).max(1)) {
        Some(1) => "in about 1 minute".to_owned(),
        Some(minutes) => format!("in about {minutes} minutes"),
        None => "in a minute or two".to_owned(),
    };
    format!(
        "The relay asked your inbox to wait: too many sign-ins in a short time.\nNothing is wrong with your inbox or your passphrase. Try again {when}:\n{}",
        reopen_or_words(dir)
    )
}

/// The first line of an inbox opened again: what it holds. When saved fact records were
/// left out, how many, then the command that lists them with the reason for each. With
/// `links`, no facts are nothing to say: the inbox is there for them.
pub fn open_lines(facts: usize, rejected: usize, links: bool, dir: &Path) -> Vec<String> {
    let holds = match facts {
        0 if links => String::new(),
        0 => " It holds no facts yet.".to_owned(),
        1 => " It holds 1 fact.".to_owned(),
        n => format!(" It holds {n} facts."),
    };
    let mut lines = vec![format!("Your inbox is open in this window.{holds}")];
    match rejected {
        0 => return lines,
        1 => lines.push("1 saved fact could not be read and was left out.".to_owned()),
        n => lines.push(format!(
            "{n} saved facts could not be read and were left out."
        )),
    }
    // `facts` refuses while the inbox is open: the line says to close it first.
    lines.push(match command_line(dir, "facts") {
        Some(line) => format!("  To see which, close your inbox (quit), then run:  {line}"),
        None => "  To see which, close your inbox (quit), then run the program by its full path\n  with --dir, this inbox's folder and facts\n  (they cannot be shown as one line to paste).".to_owned(),
    });
    lines
}

/// The reminder shown once at opening when the window looks like a shared terminal
/// (`TMUX` or `STY` set, as `is_set` says): words only, it blocks nothing.
pub fn shared_terminal_line(is_set: impl Fn(&str) -> bool) -> Option<&'static str> {
    (is_set("TMUX") || is_set("STY")).then_some(SHARED_TERMINAL)
}

/// The shared-terminal reminder (review-security's words).
pub const SHARED_TERMINAL: &str =
    "This looks like a shared terminal.\nIf an agent can control this window, it can type approvals here.";

/// The running program by its full path, `--dir` and `dir` made absolute, then `command`:
/// a line that works from any window. `None` when a path cannot be one shell word.
pub fn command_line(dir: &Path, command: &str) -> Option<String> {
    let program = shell_word(&std::env::current_exe().ok()?)?;
    let dir = std::path::absolute(dir).ok()?;
    Some(format!("{program} --dir {} {command}", shell_word(&dir)?))
}

/// What the inbox says when it opens (Decision 015, 1; golden path, step 2).
pub fn opening_lines(dir: &Path) -> Vec<String> {
    vec![
        "Closing this window stops your inbox.\nTo open it again, in any window, paste this line:"
            .to_owned(),
        reopen_or_words(dir),
    ]
}

/// What the inbox says whenever it closes (Decision 015, 1; golden path, step 2).
pub fn closing_lines(dir: &Path) -> Vec<String> {
    vec![
        "Your inbox is closed. Nothing is answered until you open it again.".to_owned(),
        "To open it, in any window, paste this line:".to_owned(),
        reopen_or_words(dir),
    ]
}

/// The inbox is made, and there is no terminal of its own to open it in.
pub fn made_not_opened(dir: &Path) -> String {
    format!(
        "Your inbox is made, but not opened: it cannot use this window.\nTo open it, in any window, paste this line:\n{}",
        reopen_or_words(dir)
    )
}

/// What `setup` prints when the inbox is made: the success line, then the next step as
/// lines to copy, each block with its own `cd`.
pub fn setup_done_lines(dir: &Path) -> Vec<String> {
    let mut lines = vec![
        format!("setup: done, inbox at {}", inert(&dir.to_string_lossy())),
        "Its rules.json and facts.json start empty:\nuntil you add rules (rule add), every request is refused."
            .to_owned(),
    ];
    if let Some(word) = shell_word(dir) {
        lines.extend([
            // 30 minutes: time to send the file and get the other person on a call.
            "Next: invite someone to pair, or accept an invite you received.".to_owned(),
            "To invite, run these two lines:".to_owned(),
            format!("  cd {word}"),
            "  agent-inbox --dir . pair invite --minutes 30 --out invite.aip".to_owned(),
            "To accept, run these two lines, with the place of the invite file you received:"
                .to_owned(),
            format!("  cd {word}"),
            "  agent-inbox --dir . pair accept ~/Downloads/invite.aip".to_owned(),
        ]);
    }
    lines
}

/// The three secret variables ([`EnvOrTerminal::from_environment`]): whether any is set, to
/// whatever value. To be asked before they are taken.
pub fn secrets_given() -> bool {
    [
        Secret::StorePassphrase,
        Secret::AccountPassword,
        Secret::RegistrationToken,
    ]
    .iter()
    .any(|secret| std::env::var_os(secret.variable()).is_some())
}

/// Whether this process is in the foreground of its controlling terminal, with standard
/// input, output and error all on that same terminal.
#[cfg(unix)]
pub fn whole_foreground_terminal() -> bool {
    // tcgetpgrp answers only for the caller's controlling terminal, and fails (ENOTTY) for
    // any other terminal and for anything that is not one.
    // SAFETY: both calls only ask.
    [0, 1, 2]
        .iter()
        .all(|fd| unsafe { libc::tcgetpgrp(*fd) == libc::getpgrp() })
}

/// How the installer's last screen ends ([`first_start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstStart {
    /// Nothing is in the default folder, or only what a stopped setup left: setup starts.
    Setup,
    /// Something is there already, or could not be looked at: nothing starts.
    AlreadyThere,
    /// No terminal of the person's own, or secrets came with the environment: nothing starts.
    Unattended,
}

/// What the installer's `first-start` does. An inbox that is there is never opened by it:
/// opening makes it answer, and nobody asked for that. What a stopped setup left is no inbox
/// ([`open_to_setup`]).
pub fn first_start(terminal: bool, secrets: bool, dir: Option<&Path>) -> FirstStart {
    let Some(dir) = dir.filter(|_| terminal && !secrets) else {
        return FirstStart::Unattended;
    };
    if open_to_setup(dir) {
        FirstStart::Setup
    } else {
        FirstStart::AlreadyThere
    }
}

/// The installer's last lines, from the program it installed. `program` is its line.
pub fn first_start_lines(start: FirstStart, program: &str) -> String {
    match start {
        FirstStart::Setup => format!(
            "Installed.\nAnother day, in any window, this one line opens your inbox:\n  {program}\nNow let's make your inbox.\n\nAgent Inbox: your agent asks another person's inbox,\nand they decide what is answered.\nYou have no inbox yet. Let's make one. To stop, press Control-C.\n"
        ),
        FirstStart::AlreadyThere => format!(
            "Installed. Nothing was started.\nTo open your inbox, paste this line:\n  {program}\n"
        ),
        FirstStart::Unattended => format!(
            "Installed. Nothing was started.\nTo open your inbox, run this line in a terminal:\n  {program}\n"
        ),
    }
}

/// The owner's terminal for `setup`: questions on `/dev/tty`, answers from it.
pub struct TerminalSetup {
    /// The installer started this: what was typed or pasted before a question is shown is
    /// discarded, so that a line pasted after the install line answers nothing.
    pub fresh: bool,
}

impl TerminalSetup {
    /// After a question is on the screen, before its answer is read.
    fn ready(&self, tty: &std::fs::File, fresh: bool) -> std::io::Result<()> {
        #[cfg(unix)]
        if fresh {
            use std::os::fd::AsRawFd;
            if !discarded_waiting_input(tty.as_raw_fd()) {
                return Err(std::io::Error::last_os_error());
            }
        }
        let _ = (tty, fresh);
        Ok(())
    }

    fn line(&self, prompt: &str, fresh: bool) -> std::io::Result<String> {
        use std::io::BufRead;
        let tty = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")?;
        (&tty).write_all(prompt.as_bytes())?;
        (&tty).flush()?;
        self.ready(&tty, fresh)?;
        let mut line = String::new();
        if std::io::BufReader::new(&tty).read_line(&mut line)? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
    }
}

impl SetupIo for TerminalSetup {
    fn ask(&mut self, prompt: &str) -> std::io::Result<String> {
        self.line(prompt, self.fresh)
    }

    fn ask_fresh(&mut self, prompt: &str) -> std::io::Result<String> {
        self.line(prompt, true)
    }

    fn ask_hidden(&mut self, prompt: &str) -> std::io::Result<String> {
        prompt_without_echo_then(prompt, |tty| self.ready(tty, self.fresh))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ask_link(&mut self, prompt: &str) -> std::io::Result<Option<AskedLink>> {
        use crate::share::using;
        // The terminal marks pastes before the question is shown.
        let mut terminal =
            PasteTerminal::open(None).map_err(|Failure(why, ..)| std::io::Error::other(why))?;
        if !terminal.say(prompt) {
            return Err(std::io::Error::other("the question could not be shown"));
        }
        if self.fresh && !discarded_waiting_input(terminal.fd()) {
            return Err(std::io::Error::last_os_error());
        }
        // The relay is not known yet; the transport itself refuses plain HTTP but to this
        // computer.
        let read = terminal.framed(true, |pasted| {
            using::read(pasted, true).ok_or_else(|| using::NOT_WHOLE.to_owned())
        });
        match read {
            Ok(link) => Ok(Some(AskedLink::Link(Box::new(link)))),
            Err(why) if why == NOTHING_PASTED && !terminal.ended => Ok(None),
            Err(why) if terminal.ended || why == "the input ended" => {
                Err(std::io::ErrorKind::UnexpectedEof.into())
            }
            Err(why) if why == TYPED_BLOCK => {
                let why = format!("Nothing was used.\n{TYPED_BLOCK_LINES}");
                Ok(Some(AskedLink::Not(why)))
            }
            Err(_) => Ok(Some(AskedLink::Not(using::NOT_WHOLE.to_owned()))),
        }
    }

    fn say(&mut self, line: &str) {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

// ---- pairing by file (Decision 002, section 3) ------------------------------------------

/// What a pairing was based on, as its success line says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairBasis {
    /// The code was compared (by the person, or given with `--code`) and matched.
    CodeMatched,
    /// `--trust-channel`: nothing was compared.
    TrustedChannel,
}

impl PairBasis {
    pub fn said(self) -> &'static str {
        match self {
            Self::CodeMatched => "(code matched)",
            Self::TrustedChannel => "(trusted channel, no code compared)",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::CodeMatched => "code",
            Self::TrustedChannel => "trusted-channel",
        }
    }
}

/// `path`, made absolute from `cwd` when it is relative. Not resolved further: what is
/// printed is what the person gave, in a form that does not depend on where they are.
/// Files are opened and created by this path, so it keeps every component as typed (a
/// trailing `/` or `/.` still fails as a file).
pub fn absolute(path: &Path, cwd: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_owned()
    } else {
        cwd.join(path)
    }
}

/// A folder as printed for the person: [`absolute`] with its `.` components dropped, so
/// `--dir .` prints as the folder, not `folder/.` (`..` and links stay). For display
/// only; never open or create a file by it.
pub fn printed_folder(dir: &Path, cwd: &Path) -> PathBuf {
    absolute(dir, cwd).components().collect()
}

/// The directory inside the inbox folder that `run --agent` serves its agent endpoint in
/// (Decision 003).
pub const AGENT_DIR: &str = "agent";

/// `connect claude|codex` (Decision 003): the lines to print, and whether the endpoint
/// answered. It checks the inbox, the program's own path (refused, with nothing to copy,
/// when a harness should not keep it) and the endpoint in `<inbox>/agent`; it writes no
/// harness configuration and runs no harness.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn connect(
    dir: &Path,
    harness: &str,
    user_wide: bool,
    program: &Path,
    me: u32,
) -> Result<(Vec<String>, bool), Failure> {
    use crate::connect::{self, Harness, Probe};
    let harness = Harness::parse(harness)
        .ok_or_else(|| Failure::refused("connect needs the harness: claude or codex"))?;
    if harness == Harness::Codex && !user_wide {
        return fail(
            "connect codex: the tested codex mcp add registers the bridge for every Codex \
             session of yours (user-wide), and replaces a server of the same name. Nothing \
             was printed to run. If you want it user-wide, run: \
             agent-inbox --dir . connect codex --user-wide",
        );
    }
    if !dir.join("config.json").is_file() {
        return Err(Failure::refused(format!(
            "no inbox in this folder ({}): cd to your inbox's folder, or create one with setup",
            inert(&dir.to_string_lossy())
        ))
        .code("no-inbox-here"));
    }
    let inbox = std::fs::canonicalize(dir).map_err(|e| {
        Failure::refused(format!(
            "the inbox folder cannot be resolved ({})",
            e.kind()
        ))
    })?;
    let socket = crate::endpoint::socket_path(&inbox.join(AGENT_DIR)).map_err(|why| {
        endpoint_path_failure(
            "the agent endpoint in this inbox folder does not fit a socket address",
            why,
            CONNECT_PATH_ADVICE,
        )
    })?;
    let socket_word = shell_word(&socket).ok_or_else(|| {
        Failure::refused("the inbox folder's path cannot be printed as a command safely")
    })?;
    let program = std::fs::canonicalize(program).map_err(|e| {
        Failure::refused(format!(
            "the program's own path cannot be resolved ({})",
            e.kind()
        ))
    })?;
    if let Err(unsafe_) = connect::check_program(&program, me) {
        let mut text = format!(
            "connect: a harness should not keep this program's path: {}: {}. Nothing was printed to run.",
            inert(&unsafe_.at.to_string_lossy()),
            unsafe_.why
        );
        let home = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok());
        // The home directory and every directory above it, as the program's path is
        // checked: a line to copy is given only below a home that only the caller (or root)
        // may write in.
        let home_trust = home
            .as_deref()
            .map(|home| connect::check_directory(home, me));
        // The part that failed, as it is now: the caller's own, and not a link.
        let at_is_mine = std::fs::symlink_metadata(&unsafe_.at).is_ok_and(|m| {
            !m.file_type().is_symlink() && std::os::unix::fs::MetadataExt::uid(&m) == me
        });
        // Where the advised copy would go, read (never changed) before anything is advised.
        let destination = home.as_deref().map(|home| {
            let local = home.join(".local");
            [
                connect::dir_spot(&local, me),
                connect::dir_spot(&local.join("bin"), me),
                connect::file_spot(&local.join("bin/agent-inbox"), me),
            ]
        });
        let again = match harness {
            Harness::Claude => "claude",
            Harness::Codex => "codex --user-wide",
        };
        if let Some(advice) = private_copy_advice(
            &program,
            &unsafe_,
            home.as_deref(),
            home_trust.as_ref(),
            at_is_mine,
            destination,
            again,
        ) {
            text.push('\n');
            text.push_str(&advice);
        }
        return Err(Failure::refused(text).code("program-path-refused"));
    }
    let program_word = shell_word(&program).ok_or_else(|| {
        Failure::refused("the program's path cannot be printed as a command safely")
    })?;
    let found = connect::probe(&socket, me, connect::PROBE_BUDGET);
    let answered = found == Probe::Answers;
    let lines = connect::lines(harness, user_wide, &program_word, &socket_word, me, &found)
        .ok_or_else(|| Failure::refused("connect codex needs --user-wide"))?;
    Ok((lines, answered))
}

/// What `connect` advises when the program's path is refused (evaluation 007):
/// - to install a private copy in `~/.local/bin`, as one line that stops at the first step
///   that fails: the folders are made only where they are missing, private from the start
///   (umask 077, so umask 002 cannot widen them), and existing ones are never changed. It
///   is given only when the home directory and every directory above it pass the program
///   path's checks (`home_trust`), and `destination` (`~/.local`, `~/.local/bin`, the copy)
///   shows each as missing or private. Otherwise the advice says what is not, in words,
///   with nothing to copy;
/// - when the refused program already is that copy, the chmod of the part that failed, to
///   copy, and then, in words, to run connect again: only if that part is the caller's own,
///   not a link, inside a trusted home, and failed by its mode (every directory above it
///   passed, as the walk stops at the first that fails);
/// - nothing when neither applies (an access-control entry, another owner, a path that
///   cannot be printed): the refusal says what failed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn private_copy_advice(
    program: &Path,
    refused: &crate::connect::Unsafe,
    home: Option<&Path>,
    home_trust: Option<&Result<(), crate::connect::Unsafe>>,
    at_is_mine: bool,
    destination: Option<[crate::connect::Spot; 3]>,
    again: &str,
) -> Option<String> {
    use crate::connect::Spot;
    let home = home?;
    if let Err(why) = home_trust? {
        return Some(format!(
            "Your home directory is not one that only you can write in ({}: {}), so no line is given to run. Install the program in a folder that only you can write in, then run connect from that copy.",
            inert(&why.at.to_string_lossy()),
            why.why
        ));
    }
    let copy = home.join(".local/bin/agent-inbox");
    if program != copy {
        let word = shell_word(program)?;
        let names = ["~/.local", "~/.local/bin", "~/.local/bin/agent-inbox"];
        if let Some((name, why)) =
            names
                .iter()
                .zip(destination?)
                .find_map(|(name, spot)| match spot {
                    Spot::Unsafe(why) => Some((name, why)),
                    _ => None,
                })
        {
            return Some(format!(
                "~/.local/bin cannot hold a private copy as it is: {name}: {why}. Install the program in a folder of yours that only you can write (not a link), then run connect from that copy."
            ));
        }
        return Some(format!(
            "Install a private copy and connect with it, with this one line (it stops at the first step that fails):\n  (umask 077 && mkdir -p ~/.local/bin) && install -m 755 {word} ~/.local/bin/agent-inbox && ~/.local/bin/agent-inbox --dir . connect {again}"
        ));
    }
    let by_mode = matches!(
        refused.why,
        "its group or others may write in it" | "its group or others may write it"
    );
    if !(by_mode && at_is_mine && refused.at.starts_with(home)) {
        return None;
    }
    let at = shell_word(&refused.at)?;
    Some(format!(
        "This is already your private copy: take group and other write off that part:\n  chmod go-w {at}\nThen run connect again: ~/.local/bin/agent-inbox --dir . connect {again}"
    ))
}

/// A path as one shell word, quoted when it needs to be; `None` for a path that cannot
/// be printed as a command safely (not text, or with control characters).
pub fn shell_word(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+:@,".contains(&b));
    Some(if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    })
}

/// Reads the invite or acceptance a command was given: the named file, or standard
/// input. At most [`crate::pairfile::MAX_PAIRING_FILE`] bytes. A file that is not there
/// is refused with the folder it was looked for in and the full-path form of the
/// command; `example` is a path that form can show.
pub fn read_pairing_file(
    kind: crate::pairfile::Kind,
    path: &Path,
    cwd: &Path,
    command: &str,
    example: &Path,
) -> Result<Vec<u8>, Failure> {
    let full = absolute(path, cwd);
    match std::fs::File::open(&full) {
        Ok(file) => crate::pairfile::read_bounded(file).map_err(|why| {
            Failure::refused(format!("that is not an {}: {why}", kind.word()))
                .code("pairing-file-invalid")
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let folder = full.parent().unwrap_or(cwd);
            let name = full.file_name().map(Path::new).unwrap_or(path);
            let mut text = format!(
                "pair: no {} in {}.",
                inert(&name.to_string_lossy()),
                inert(&folder.to_string_lossy())
            );
            if let Some(example) = shell_word(example) {
                text.push_str(&format!(
                    " Give its full path, for example:\n  agent-inbox --dir . {command} {example}"
                ));
            }
            fail(text)
        }
        Err(e) => fail(format!("the {} file cannot be read: {e}", kind.word())),
    }
}

/// Checks a received invite or acceptance before anything is done with it, and says on
/// what basis it may be used. Nothing is stored, sent or signed here, whatever the
/// answer.
///
/// - At the owner's terminal (neither `--json` nor `--non-interactive`): the code is
///   shown and the person answers whether the sender read them the same digits; only
///   `y` or `yes` goes on. `--code` and `--trust-channel` are refused there.
/// - Without one: exactly one of `--code` (compared) or `--trust-channel` (nothing is
///   compared) is required.
///
/// `ask` writes its text to the owner's terminal and returns the line typed.
pub fn check_pairing(
    kind: crate::pairfile::Kind,
    bytes: &[u8],
    check: PairCheck,
    mode: Mode,
    ask: &mut dyn FnMut(&str) -> std::io::Result<String>,
) -> Result<PairBasis, Failure> {
    let code = crate::pairfile::code(kind, bytes);
    let terminal = !mode.json && !mode.non_interactive;
    match (terminal, check) {
        (true, PairCheck::Ask | PairCheck::AskPasted) => {
            let choices = if matches!(check, PairCheck::AskPasted) {
                "[y/n]"
            } else {
                "[y/N]"
            };
            let question = format!(
                "The code of this {} file: {code}\n\
                 Ask the person who sent it to read you the code their inbox printed,\n\
                 on a call or in person, not in the message that carried the file.\n\
                 Same digits? {choices} ",
                kind.word()
            );
            let answer = ask(&question).map_err(|_| {
                Failure::refused(
                    "no terminal to ask on: with --non-interactive, give --code or --trust-channel",
                )
            })?;
            if matches!(answer.trim(), "y" | "yes") {
                Ok(PairBasis::CodeMatched)
            } else {
                Err(Failure::refused(format!(
                    "pair: the codes were not confirmed, so nothing was done with this {}.",
                    kind.word()
                ))
                .code("code-mismatch"))
            }
        }
        (true, _) => fail(
            "--code and --trust-channel are for scripts (with --non-interactive or --json); at a terminal the code is compared aloud",
        ),
        (false, PairCheck::Ask | PairCheck::AskPasted) => fail(format!(
            "without an owner terminal, give --code <25 digits>, the code the sender gave over a channel that authenticates them, or --trust-channel, if the channel that brought this {} already does (P2)",
            kind.word()
        )),
        (false, PairCheck::Code(expected)) if expected == code => Ok(PairBasis::CodeMatched),
        (false, PairCheck::Code(_)) => Err(Failure::refused(format!(
            "pair: --code does not match this {}, so nothing was done with it.",
            kind.word()
        ))
        .code("code-mismatch")),
        (false, PairCheck::TrustChannel) => Ok(PairBasis::TrustedChannel),
    }
}

/// Asks on the owner's terminal (`/dev/tty`), with echo: writes `text` and returns the
/// line typed.
pub fn ask_on_terminal(text: &str) -> std::io::Result<String> {
    use std::io::BufRead;
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    (&tty).write_all(text.as_bytes())?;
    (&tty).flush()?;
    let mut line = String::new();
    std::io::BufReader::new(&tty).read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

/// Text from a file or another party, shown inert (control characters escaped).
pub fn inert_text(text: &str) -> String {
    inert(text)
}

/// A word of a typed line, and what was typed between it and the word before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Typed<'a> {
    gap: &'a str,
    word: &'a str,
}

/// The words of `line` as [`str::split_whitespace`] finds them, each with the spaces before it. A
/// gap that holds anything but ordinary and wide spaces (a tab, a no-break space) is one space.
fn typed(line: &str) -> Vec<Typed<'_>> {
    let mut end = 0;
    let words = line.split_whitespace().map(|word| {
        let start = end + line[end..].find(|c: char| !c.is_whitespace()).unwrap_or(0);
        let gap = &line[end..start];
        end = start + word.len();
        let kept = gap.chars().all(|c| matches!(c, ' ' | '\u{3000}'));
        let gap = if kept { gap } else { " " };
        Typed { gap, word }
    });
    words.collect()
}

/// A question as a person typed it, with each wide space (U+3000, used in Japanese) as one
/// ordinary space. It looks like spaces and would be shown as its escape; so what is shown, saved
/// and sent is the same text. Only for what is typed here: never for text that was received.
pub(crate) fn plain_spaces(typed: &str) -> String {
    typed.replace('\u{3000}', " ")
}

/// The text of these words, with the gaps between them.
fn text_of(words: &[Typed<'_>]) -> String {
    let mut text = String::new();
    for (n, t) in words.iter().enumerate() {
        if n > 0 {
            text.push_str(t.gap);
        }
        text.push_str(t.word);
    }
    text
}

/// What follows the contact in 0.1.x's `ask <peer> <type> <project> [minutes]`: exactly one
/// of its three types, one word and at most a number. Today those words would be sent as the
/// question. In quotes they are a question like any other.
///
/// Gives the same as today's options, without what is usual; or what has to be corrected
/// first, so that no line is shown that would ask in another project or for another time.
fn old_ask_form(rest: &[&str]) -> Option<Result<String, &'static str>> {
    let (request_type, project, minutes) = match *rest {
        [t, p] => (t, p, "60"),
        [t, p, m] if m.bytes().all(|b| b.is_ascii_digit()) => (t, p, m),
        _ => return None,
    };
    if !crate::inbox::REQUEST_TYPES.contains(&request_type) || project.starts_with("--") {
        return None;
    }
    let project_fits =
        project.len() <= crate::envelope::MAX_PROJECT_BYTES && inert(project) == project;
    let minutes = minutes
        .parse::<i64>()
        .ok()
        .filter(|m| (1..=7 * 24 * 60).contains(m));
    let minutes = match (project_fits, minutes) {
        (true, Some(minutes)) => minutes,
        (false, Some(_)) => return Some(Err(OLD_ASK_PROJECT)),
        (true, None) => return Some(Err(OLD_ASK_MINUTES)),
        (false, None) => return Some(Err(OLD_ASK_BOTH)),
    };
    let mut options = String::new();
    if request_type != DEFAULT_TYPE {
        options.push_str(&format!(" --type {request_type}"));
    }
    if project != DEFAULT_PROJECT {
        options.push_str(&format!(" --project {project}"));
    }
    if minutes != 60 {
        options.push_str(&format!(" --minutes {minutes}"));
    }
    Some(Ok(options))
}

const OLD_ASK_PROJECT: &str = "The project's name can't be used as you typed it.";
const OLD_ASK_MINUTES: &str = "The minutes must be a number from 1 to 10080 (seven days).";
const OLD_ASK_BOTH: &str = "The project's name can't be used as you typed it.\n\
                            The minutes must be a number from 1 to 10080 (seven days).";

/// A path, shown inert.
pub fn inert_path(path: &Path) -> String {
    inert(&path.to_string_lossy())
}

/// The steps after pairing, for the inbox at `dir` (absolute): a fact and a rule first
/// (run has nothing to answer from without them, and reads them only when it starts;
/// evaluation 008), then run in a second terminal. Each block has its own `cd` line, so
/// that it does not depend on where an earlier command was typed. Without a path that can
/// be printed as a command, the same steps in words.
pub fn run_next(dir: &Path) -> Vec<String> {
    match shell_word(dir) {
        Some(dir) => vec![
            "Next, to answer this peer's questions, write a fact and a rule;\neach asks its questions:"
                .to_owned(),
            format!("  cd {dir}"),
            "  agent-inbox --dir . fact add".to_owned(),
            "  agent-inbox --dir . rule add".to_owned(),
            "Then open a second terminal, keep it open, and run there:".to_owned(),
            format!("  cd {dir}"),
            "  agent-inbox --dir . run".to_owned(),
        ],
        None => vec![
            "Next, to answer this peer's questions, write a fact and a rule\n(fact add, rule add) for this inbox;\nthen start run in a second terminal, and keep it open."
                .to_owned(),
        ],
    }
}

/// A pairing file's place, taken before anything changes state: the file is created
/// new (never replacing one), empty and readable by its owner only, so that a
/// destination that cannot be written stops the command before an invite is issued or
/// a pairing is made. It is never deleted by its pathname afterwards: if a later step
/// fails, the empty file stays, and the command says so. The folder it is in must be one
/// the owner controls.
pub struct ReservedFile {
    path: PathBuf,
    file: std::fs::File,
}

impl ReservedFile {
    pub fn reserve(path: &Path) -> Result<Self, Failure> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Failure::refused(format!(
                    "{} exists already; nothing was done. Give another name with --out",
                    inert(&path.to_string_lossy())
                ))
            } else {
                Failure::refused(format!(
                    "{} cannot be written ({e}); nothing was done",
                    inert(&path.to_string_lossy())
                ))
            }
        })?;
        Ok(Self {
            path: path.to_owned(),
            file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What to tell the owner when the step after the reservation failed: an empty file
    /// was made there and is not removed. What the path names now is not claimed (it may
    /// have been moved or replaced meanwhile), so the owner is pointed to a new name.
    pub fn left_behind(&self) -> String {
        format!(
            "an empty file was made at {} before this step and is not removed by this command: try again with a new name for --out (remove only a file there that you recognise as that empty one)",
            inert(&self.path.to_string_lossy())
        )
    }

    /// Writes the file. Then the path must still lead to this same file: if it was
    /// replaced or moved meanwhile, that is a failure of its own, and the file written is
    /// not the one the path names.
    pub fn fill(mut self, bytes: &[u8]) -> Result<(), String> {
        self.file
            .write_all(bytes)
            .and_then(|()| self.file.sync_all())
            .map_err(|e| format!("it could not be written: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let ours = self.file.metadata().map_err(|e| e.to_string())?;
            match std::fs::symlink_metadata(&self.path) {
                Ok(there) if there.dev() == ours.dev() && there.ino() == ours.ino() => {}
                _ => {
                    return Err(
                        "the path no longer leads to the file that was written (it was moved or replaced meanwhile); write to a folder only you control"
                            .to_owned(),
                    )
                }
            }
        }
        Ok(())
    }
}

// ---- the live process ------------------------------------------------------------------------

/// Why answering without asking was not allowed, for [`unchanged`].
enum NotAllowed<'a> {
    /// The owner did not type y.
    Declined,
    /// No checked fact of this project could be offered.
    NothingToOffer,
    /// The yes could not be bound or written.
    NotBound(&'a str),
}

/// The line after a choice that changed nothing about answering without asking: why, then
/// what holds for this contact now, over its rules in every project. The hint to allow a
/// contact with no rule names the project the owner was looking at, unless it is the
/// default one.
fn unchanged(
    why: NotAllowed,
    who: &str,
    project: &str,
    answering: crate::owner::Answering,
) -> String {
    use crate::owner::Answering;
    let first = match (&why, answering) {
        (NotAllowed::Declined, Answering::SomeWithoutAsking) => {
            "Nothing was allowed, and nothing changed.".to_owned()
        }
        (NotAllowed::Declined, _) => "Nothing was allowed.".to_owned(),
        (NotAllowed::NothingToOffer, _) => format!(
            "There is no checked fact about {}\nthat {who}'s inbox could receive,\nso nothing was changed.",
            inert(project)
        ),
        (NotAllowed::NotBound(reason), _) => {
            format!("Nothing was allowed: {}.", inert(reason))
        }
    };
    match answering {
        Answering::Not => {
            let allow = if project == DEFAULT_PROJECT {
                format!("allow {who}")
            } else {
                format!("allow {who} --project {}", inert(project))
            };
            format!(
                "{first}\n{who} still gets no answers from you.\nTo let {who} ask, with each reply waiting for you:\n  {allow}"
            )
        }
        Answering::ReviewFirst => format!("{first}\nEach reply to {who} still waits for you."),
        Answering::SomeWithoutAsking => format!(
            "{first}\nSome replies to {who} can still go out without asking you.\nType  rules  to see which permissions are in force."
        ),
    }
}

/// The alert surface of the terminal: one fixed line, whatever is held. Written below the
/// `inbox> ` prompt when it is on the screen, without touching what was typed there.
pub struct Notice<W: Write>(pub W, pub PromptOnScreen);

impl<W: Write> AlertSurface for Notice<W> {
    fn notify(&mut self, _alert: &[u8]) {
        let _ = self
            .1
            .write_line(&mut self.0, "* A reply is waiting for you. Type:  review");
    }
}

/// The prompt `inbox> ` itself.
pub const PROMPT: &str = "inbox> ";
/// Whether the `inbox> ` prompt is on the owner's screen now, waiting for a command: shared
/// by the console and the notice of a waiting reply, which both write to that screen.
///
/// The program cannot know what the owner has typed after the prompt (the terminal holds
/// a partial line until Return), so nothing written meanwhile clears or redraws it: the
/// first line written below a prompt starts on a new line, leaving the prompt and any
/// typed text as they are, and the prompt is drawn again only after the next command is
/// read.
#[derive(Clone, Default)]
pub struct PromptOnScreen(std::sync::Arc<std::sync::atomic::AtomicU8>);

/// No prompt on the screen.
const PROMPT_NONE: u8 = 0;
/// The prompt is on the screen, with the cursor after it.
const PROMPT_SHOWN: u8 = 1;
/// The prompt is on the screen, and lines were written below it since.
const PROMPT_LEFT: u8 = 2;

impl PromptOnScreen {
    fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst) != PROMPT_NONE
    }

    fn set(&self, shown: bool) {
        let state = if shown { PROMPT_SHOWN } else { PROMPT_NONE };
        self.0.store(state, std::sync::atomic::Ordering::SeqCst)
    }

    /// Starts a new line: the terminal itself has just written `^C` where the cursor was.
    fn after_ctrl_c(&self, out: &mut impl Write) {
        if self.get() {
            self.0
                .store(PROMPT_LEFT, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = writeln!(out).and_then(|()| out.flush());
    }

    /// Writes `line` and its end to `out`, starting a new line first if the cursor is
    /// after the prompt. Erases nothing and does not redraw the prompt. Whether all of it
    /// was written.
    fn write_line(&self, out: &mut impl Write, line: &str) -> bool {
        let after_prompt = self
            .0
            .compare_exchange(
                PROMPT_SHOWN,
                PROMPT_LEFT,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok();
        let lead = if after_prompt { "\n" } else { "" };
        writeln!(out, "{lead}{line}").is_ok() && out.flush().is_ok()
    }
}

/// `run`: the owner's live process. Returns when the console is closed or `quit` is
/// typed. `input` and `output` are the terminal.
pub async fn run<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    input: R,
    output: W,
) -> Result<(), Failure> {
    run_with(dir, secrets, input, output, None, None).await
}

/// `run --agent-endpoint <dir>`: [`run`], also serving the agent requester interface
/// (docs/spec/v0.1/agent-requester.md) on a socket in `endpoint`, in configuration C:
/// the harness runs as the owner, with no isolation.
pub async fn run_with_agents<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    input: R,
    output: W,
    endpoint: &Path,
) -> Result<(), Failure> {
    run_with(dir, secrets, input, output, None, Some(endpoint)).await
}

/// For tests only, and absent from a normal build: [`run`], with every fact the owner's
/// runtime reads recorded in `read`.
#[cfg(feature = "test-support")]
pub async fn run_observed<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    input: R,
    output: W,
    read: crate::inbox::ReadLog,
) -> Result<(), Failure> {
    run_with(dir, secrets, input, output, Some(read), None).await
}

/// What stopped the program from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoppedBy {
    /// Ctrl+C.
    Interrupt,
    Terminate,
    /// The terminal is gone.
    Hangup,
    /// The owner's terminal gives no more input: it is gone, or Ctrl+D was pressed.
    EndOfInput,
}

/// What a signal does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtSignal {
    /// It is the first stop: the loop is told.
    Stop,
    /// It is the second: the program ends at once.
    Exit,
    Nothing,
}

/// What stopped the program, and when it came.
pub type Stopped = (std::time::Instant, StoppedBy);

/// The first stop from outside. Whoever sees one notes it here.
#[derive(Clone, Debug, Default)]
pub struct FirstStop {
    first: std::sync::Arc<std::sync::OnceLock<Stopped>>,
    /// It was a signal, and [`FirstStop::signal`] has had it.
    had: std::sync::Arc<std::sync::atomic::AtomicBool>,
    heard: Option<fn() -> Option<Stopped>>,
}

impl FirstStop {
    /// `heard` gives the first signal that came, if one did, always the same: also one that is
    /// not noted here yet.
    pub fn heard_by(heard: fn() -> Option<Stopped>) -> Self {
        Self {
            heard: Some(heard),
            ..Self::default()
        }
    }

    /// Notes this stop if it is the first, and gives the first.
    fn note(&self, by: StoppedBy) -> Stopped {
        *self.first.get_or_init(|| {
            let now = std::time::Instant::now();
            self.heard.and_then(|heard| heard()).unwrap_or((now, by))
        })
    }

    /// Notes a signal that came at `at`; the first that was heard is given first. A closed window often gives more than one hangup, from
    /// the system and from the shell, and its input ends as well, maybe before: a hangup after any
    /// of these is the same stop. Every other second signal is a person's, or a program's, that
    /// wants it to end now.
    pub fn signal(&self, by: StoppedBy, at: std::time::Instant) -> AtSignal {
        let mut first = false;
        let noted = *self.first.get_or_init(|| {
            first = true;
            (at, by)
        });
        let it = noted == (at, by) && !self.had.swap(true, std::sync::atomic::Ordering::SeqCst);
        match (first, by, noted.1) {
            (true, ..) => AtSignal::Stop,
            // The end of the input came after it, and was seen before it.
            _ if it => AtSignal::Nothing,
            (_, StoppedBy::Hangup, StoppedBy::Hangup | StoppedBy::EndOfInput) => AtSignal::Nothing,
            _ => AtSignal::Exit,
        }
    }
}

/// What the program adds to `run`'s owner input (#71): a second input read for listings
/// only, and a signal that stops the loop, without the question that `quit` may ask.
#[derive(Default)]
pub struct RunExtras {
    /// `setup` opens this session, right after making the inbox: it opens with setup's
    /// last lines (golden path, step 2) in place of the counts and the contacts line.
    pub from_setup: bool,
    /// The installer started this session's `setup`: see
    /// [`Terminal::with_fresh_first_command`].
    pub fresh: bool,
    /// The machine input and where its answers go (in the program, standard input and
    /// standard output); the owner's output is `run`'s own writer.
    pub machine: Option<(Box<dyn AsyncBufRead + Unpin>, Box<dyn Write>)>,
    /// The machine channel speaks JSON (`run --json`).
    pub machine_json: bool,
    pub stop: Option<tokio::sync::oneshot::Receiver<()>>,
    /// Without a controlling terminal, the no-isolation warning also goes to standard
    /// error when an agent endpoint is served, in this form; `None` with a terminal.
    pub stderr_warning: Option<StderrWarning>,
    /// Asks for another link: see [`NewLink`]. Only with a terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub new_link: Option<Box<NewLink>>,
    /// The owner's controlling terminal, for a block pasted in the session (`accept`,
    /// `confirm`); `None` refuses them.
    pub paste_terminal: Option<std::os::fd::RawFd>,
}

/// How `run` writes the no-isolation warning to standard error when it serves an agent
/// endpoint without a controlling terminal: as the plain line, or, with `--json`, as one
/// JSON object with exactly [`WARNING_FIELDS`] (beside the failure object `{"error",
/// "exit"}`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StderrWarning {
    Text,
    Json,
}

/// The fields of the warning object `run --json` writes to standard error.
pub const WARNING_FIELDS: [&str; 2] = ["warning", "text"];

/// The no-isolation warning as written to standard error.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn no_isolation_warning(form: StderrWarning) -> String {
    let text = crate::endpoint::NO_ISOLATION;
    match form {
        StderrWarning::Text => text.to_owned(),
        StderrWarning::Json => json!({ "warning": "no-isolation", "text": text }).to_string(),
    }
}

/// At opening: shares whose time is over end now, copies nobody needs any more are
/// removed, and what ended without the owner is said, once. It counts as said only when all
/// of it was written to `output`: otherwise it is said again the next time, and an altered
/// copy stays until then. A record that cannot be read closes nothing: the inbox opens, says
/// so, and shares nothing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn tell_ended_shares<T: crate::transport::Transport>(
    agent: &Agent<T>,
    output: &mut impl Write,
) {
    use crate::share::acts::{Act, Done, Row};
    let mut tell = |text: &str| {
        writeln!(output, "{}", text.trim_end_matches('\n')).and_then(|()| output.flush())
    };
    match agent.share(Act::List, OffsetDateTime::now_utc()).await {
        Ok(Done::List { ended, .. }) if !ended.is_empty() => {
            if tell(&crate::share::words::ended_lines(&ended)).is_ok() {
                let shown = ended.iter().filter_map(Row::notice).collect();
                // If this is not saved they are said again, not lost.
                let _ = agent
                    .share(Act::Told(shown), OffsetDateTime::now_utc())
                    .await;
            }
        }
        Ok(_) => {}
        Err(_) => {
            let _ = tell(
                "What you share can't be read now, so nobody can use it.\n\
                 Nothing was deleted, and the rest of your inbox works.",
            );
        }
    }
    // Links that ended while nobody looked, each share going on without one.
    let Ok(shares) = agent.shares().await else {
        return;
    };
    for share in shares.late() {
        let row = Row::of(share);
        if tell(&lost_text(&row)).is_err() {
            return;
        }
        let told = Act::Told(row.notice().into_iter().collect());
        let _ = agent.share(told, OffsetDateTime::now_utc()).await;
    }
}

/// The session's refusal when the inbox is already open elsewhere (`store-in-use`).
pub const STORE_IN_USE_BY_SESSION: &str =
    "This inbox is already open in another window. Use that window, or type quit there first.";

/// Set once `run`'s owner loop has started: before that, a stop signal ends the program
/// at once (as it always did); after it, it stops the loop cleanly.
pub static OWNER_LOOP_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `run` as the program starts it: `owner` is the controlling terminal (or an input that
/// never yields, without one), and `extras` its machine input and stop signal.
pub async fn run_program<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    owner: R,
    output: W,
    endpoint: Option<&Path>,
    extras: RunExtras,
) -> Result<(), Failure> {
    run_with_extras(
        dir, secrets, owner, output, None, endpoint, extras, false, None,
    )
    .await
}

/// [`run_program`] with `owner` and `output` both the owner's own controlling terminal, which
/// nothing redirects. Only then does `run` say what is meant for the owner alone: the names of
/// files that are not shared, and what became of the replies of an earlier session.
pub async fn run_on_own_terminal<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    owner: R,
    output: W,
    endpoint: Option<&Path>,
    extras: RunExtras,
) -> Result<(), Failure> {
    run_with_extras(
        dir, secrets, owner, output, None, endpoint, extras, true, None,
    )
    .await
}

/// [`run_on_own_terminal`] for a program that notes the first stop from outside in `first`: a
/// loop stopped by `extras.stop`, or by the end of `owner`, then still has a few seconds for the
/// replies that have the owner's yes. Without this, it just ends.
#[allow(clippy::too_many_arguments)]
pub async fn run_on_own_terminal_and_finish<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    owner: R,
    output: W,
    endpoint: Option<&Path>,
    extras: RunExtras,
    first: FirstStop,
) -> Result<(), Failure> {
    run_with_extras(
        dir,
        secrets,
        owner,
        output,
        None,
        endpoint,
        extras,
        true,
        Some(first),
    )
    .await
}

async fn run_with<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    input: R,
    output: W,
    read: Option<crate::inbox::ReadLog>,
    endpoint: Option<&Path>,
) -> Result<(), Failure> {
    run_with_extras(
        dir,
        secrets,
        input,
        output,
        read,
        endpoint,
        RunExtras::default(),
        false,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_with_extras<R: AsyncBufRead + Unpin, W: Write + Clone + 'static>(
    dir: &Path,
    secrets: &mut impl Secrets,
    input: R,
    mut output: W,
    read: Option<crate::inbox::ReadLog>,
    endpoint: Option<&Path>,
    extras: RunExtras,
    own_terminal: bool,
    first_stop: Option<FirstStop>,
) -> Result<(), Failure> {
    // An agent endpoint that could not be served is refused first, before the store is
    // opened or any secret is asked for.
    if let Some(endpoint) = endpoint {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        crate::endpoint::socket_path(endpoint).map_err(|e| {
            endpoint_path_failure("the agent endpoint was not started", e, RUN_PATH_ADVICE)
        })?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = endpoint;
            return fail("the agent endpoint is available on Linux and macOS only");
        }
    }
    // The directory is checked and locked before any of its files is read. The inbox
    // open in another session is said in the session's own words (golden path, step 2).
    let claimed = Claimed::new(dir, false).map_err(|e| match e {
        AgentError::StoreBusy => Failure(
            STORE_IN_USE_BY_SESSION.to_owned(),
            Exit::Busy,
            "store-in-use",
        ),
        e => e.into(),
    })?;
    let dir = claimed.dir().to_owned();
    // The store is opened and cleaned up first, before the owner's other files are
    // read: due ciphertext is deleted even if one of them is broken.
    #[allow(unused_mut)]
    let mut local = Session::load(claimed, secrets).await?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut extras = extras;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let (share_relay, joining) = {
        let config: Config = read_json(&dir.join("config.json"))?;
        let relay = config_relay(&dir, &config)?;
        let new_link = extras.new_link.as_deref_mut();
        let joining =
            settle_account(&mut local, &dir, &config, &relay, &mut output, new_link).await?;
        ((relay.origin, config.user_id), joining)
    };
    let rules: Vec<Rule> = read_json(&dir.join("rules.json"))?;
    let rules =
        RuleTable::new(rules).map_err(|_| Failure::refused("rules.json has a rule twice"))?;
    let records: Value = read_json(&dir.join("facts.json"))?;
    let (facts, rejected) = load_facts(&records);
    let markers = MarkerStore::open(&dir.join("markers.json"))?;
    // The agent's templates are the owner's file, read once (agent requester 5.1).
    let templates = match endpoint {
        Some(_) => {
            let path = dir.join("templates.json");
            let records: Value = if path.exists() {
                read_json(&path)?
            } else {
                Value::Array(Vec::new())
            };
            Some(crate::requester::Templates::load(&records))
        }
        None => None,
    };
    // Only now is the relay password asked for, and the relay contacted.
    let mut agent = match local.start_agent(secrets).await? {
        Ok(agent) => agent,
        // The relay asked to wait (HTTP 429, its sign-in limit): said as that, with the
        // line that opens the inbox again (v0.2.1, item 8).
        Err(e) => match relay_wait(&e) {
            Some(wait) => return Err(Failure::refused(relay_wait_lines(wait, &dir))),
            None => return Err(e.into()),
        },
    };
    agent.set_wait_ms(20_000);

    if extras.from_setup {
        let _ = writeln!(output, "{SETUP_READY}");
    } else {
        // The facts it holds, and the records left out with the command that shows which
        // (its position and reason; the record itself is never printed).
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let links = joining.is_some() || agent.has_links().await?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let links = false;
        for line in open_lines(facts.len(), rejected.len(), links, &dir) {
            let _ = writeln!(output, "{line}");
        }
    }
    for line in opening_lines(&dir) {
        let _ = writeln!(output, "{line}");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    tell_ended_shares(&agent, &mut output).await;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut joins = joining.is_some();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let joins = false;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let just_asked = joins;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Some(joining) = joining {
        let text = agent.join_first(&joining, &share_relay.0).await?;
        if !text.is_empty() {
            let _ = writeln!(output, "{text}");
        }
    } else if let Ok(text) = agent.waits_for().await {
        // A record that cannot be read is said by the commands that need it.
        if !text.is_empty() {
            joins = true;
            let _ = writeln!(output, "{}", text.trim_matches('\n'));
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut shares = joins || agent.connected_by_a_link().await;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if let Ok(all) = agent.shares().await {
        use crate::share::acts::{LinkState, Row};
        let rows = all.all().iter().filter(|s| s.ended().is_none());
        for row in rows.map(Row::of) {
            shares = true;
            if row.link == LinkState::Connecting {
                joins = true;
                let _ = writeln!(output, "{}", crate::share::words::still_connecting(&row));
            }
        }
    }
    if !extras.from_setup {
        let _ = writeln!(output, "Type help for all the commands.");
    }

    // Whether the prompt is on the owner's screen: the console draws it, and the notice of
    // a waiting reply writes over it.
    let on_screen = PromptOnScreen::default();
    let mut owner = Owner::new(
        rules,
        match read {
            Some(read) => MemoryFacts::new(facts).observed(read),
            None => MemoryFacts::new(facts),
        },
        markers,
        Notice(output.clone(), on_screen.clone()),
        agent,
        OffsetDateTime::now_utc,
        || format!("task-{}", ruma::TransactionId::new()),
    )
    .with_files(Box::new(SessionFiles(dir.clone())));
    // The endpoint is served only once everything else has started; it ends with `run`.
    // Off Linux and macOS there is no endpoint (#68): only `None` is possible, so the type
    // is named.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    type Served = crate::endpoint::Endpoint;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    type Served = std::convert::Infallible;
    let _endpoint: Option<Served> = match (endpoint, templates) {
        (Some(endpoint), Some((templates, rejected))) => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                // SAFETY: `geteuid` has no preconditions and cannot fail.
                let me = unsafe { libc::geteuid() };
                let (served, calls) =
                    crate::endpoint::Endpoint::serve(endpoint, me).map_err(|e| {
                        Failure::refused(format!("the agent endpoint was not started: {e}"))
                    })?;
                let _ = writeln!(output, "{}", crate::endpoint::NO_ISOLATION);
                // Without a controlling terminal, the warning reaches standard error too:
                // the notices above may go nowhere (`--json`) or into a captured stream.
                // Best effort, and never in the owner's way: written from a thread of its
                // own, so that a standard error nobody reads (a full pipe) cannot hold up
                // the start, and one that is closed cannot stop the program (the error is
                // ignored, never a panic). It writes to its own copy of the descriptor, so
                // that a write that never finishes holds no lock the rest of the program
                // needs for standard error. There is no other place it goes instead.
                if let Some(form) = extras.stderr_warning {
                    let line = format!("{}\n", no_isolation_warning(form));
                    // SAFETY: duplicates descriptor 2 (close-on-exec); a negative result
                    // means there is no standard error to write to.
                    let copy = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 0) };
                    if copy >= 0 {
                        // SAFETY: `copy` was just made here and is owned by nothing else.
                        let mut stderr =
                            unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(copy) };
                        // A thread that cannot be made is no reason not to start: the
                        // error is dropped, and with it the copy and the line.
                        let _ = std::thread::Builder::new().spawn(move || {
                            use std::io::Write as _;
                            let _ = stderr.write_all(line.as_bytes());
                        });
                    }
                }
                let _ = writeln!(
                    output,
                    "Agent endpoint: {} ({} template(s), {} template record(s) rejected). Grant with: grant",
                    served.socket().display(),
                    templates.len(),
                    rejected.len()
                );
                for bad in &rejected {
                    let _ = writeln!(
                        output,
                        "  template record {} rejected: {}",
                        bad.index + 1,
                        bad.reason
                    );
                }
                owner.serve_agents(
                    crate::requester::Requester::new(templates, crate::requester::os_random),
                    me,
                    calls,
                );
                Some(served)
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = (endpoint, templates, rejected);
                return fail("the agent endpoint is available on Linux and macOS only");
            }
        }
        _ => None,
    };
    owner.start().await;
    let mut terminal = Terminal::new(input, output).with_prompt_on_screen(on_screen);
    terminal.own_terminal = own_terminal;
    if let Some((machine, machine_out)) = extras.machine {
        terminal = if extras.machine_json {
            terminal.with_json_machine_input(machine, machine_out)
        } else {
            terminal.with_machine_input(machine, machine_out)
        };
    }
    if let Some(stop) = extras.stop {
        terminal = terminal.with_stop(stop);
    }
    if let Some(first) = first_stop {
        terminal = terminal.with_first_stop(first);
    }
    if let Some(fd) = extras.paste_terminal {
        terminal = terminal.with_paste_terminal(fd);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        terminal = terminal.with_sharing(dir.clone(), share_relay.0, &share_relay.1);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        terminal = terminal.with_bell(just_asked, shares);
    }
    if joins {
        terminal = terminal.with_a_request_open();
    } else if extras.from_setup {
        terminal = terminal.with_setup_hints();
    }
    if extras.fresh {
        terminal = terminal.with_fresh_first_command();
    }
    // Once, at opening, the last line before the first prompt: a window an agent may
    // control can type approvals (it blocks nothing, and its silence is not a safety
    // check).
    if let Some(line) = shared_terminal_line(|name| std::env::var_os(name).is_some()) {
        terminal = terminal.with_opening_notice(line);
    }
    OWNER_LOOP_STARTED.store(true, std::sync::atomic::Ordering::SeqCst);
    owner
        .run(&mut terminal, |when: OffsetDateTime| async move {
            let wait = when - OffsetDateTime::now_utc();
            tokio::time::sleep(wait.try_into().unwrap_or_default()).await;
        })
        .await;
    drop(owner);
    Ok(())
}

/// A step of `accept` or `confirm` in the session (Decision 011 A, Decision 015 1), each
/// read from the owner's controlling terminal on a blocking task that is kept here until
/// it ends, so that a dropped `next` loses nothing.
/// Which secret is waited for.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Invitations,
    Link,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
enum Pasted {
    Invitations(crate::share::invitations::Batch),
    Link(Box<crate::share::Link>),
}

enum PairStep {
    /// The block, read by the terminal's paste marks. The task gives the terminal back,
    /// still marking pastes, for the question and its answer.
    Block(
        crate::pairfile::Kind,
        tokio::task::JoinHandle<(PasteTerminal, Result<Vec<u8>, Failure>)>,
    ),
    /// `add invitations` and `connect`: the block or the link, read as the one above. It is
    /// secret, and never shown.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Secret(
        Wanted,
        tokio::task::JoinHandle<(PasteTerminal, Result<Pasted, String>)>,
    ),
    /// The typed answer to the code's question, which was written in full to the owner's
    /// terminal while it still marked pastes: only then is this step started. The terminal
    /// is put back when it ends.
    Answer(
        crate::pairfile::Kind,
        Vec<u8>,
        tokio::task::JoinHandle<Result<String, Failure>>,
    ),
}

/// A console dropped while a pairing step waits (the owner loop ended another way than a
/// stop): the read is cancelled, and the step's task is given a moment to end, so that the
/// paste terminal it holds is dropped and the terminal put back.
impl<R, W> Drop for Terminal<R, W> {
    fn drop(&mut self) {
        if let Some(cancel) = self.pairing_cancel.take() {
            cancel.cancel();
        }
        if let Some(step) = self.pairing.take() {
            let task_done = || match &step {
                PairStep::Block(_, task) => task.is_finished(),
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                PairStep::Secret(_, task) => task.is_finished(),
                PairStep::Answer(_, _, task) => task.is_finished(),
            };
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !task_done() && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

/// The terminal as the owner's console.
pub struct Terminal<R, W> {
    /// The owner's own input: in the program, the controlling terminal. Every command,
    /// decisions included, is read from here.
    lines: OwnerLines<R>,
    /// Whether the owner's last line was ended with Return (not by the end of input).
    line_ended: bool,
    /// What waits on the owner's terminal could not be discarded: nothing more is read
    /// from it, and the session ends.
    input_unusable: bool,
    /// The first prompt is still to come, and only what is typed after it is a command
    /// ([`Terminal::with_fresh_first_command`]).
    fresh_first: bool,
    /// A second input, if any (in the program, standard input when it is not the
    /// terminal): it is read for listings only. Decisions, the text a command asks for
    /// and `quit` are never taken from it (#71).
    machine: Option<BoundedLines>,
    /// When it fires, the loop stops as if `quit` had been typed (SIGINT, SIGTERM).
    stop: Option<tokio::sync::oneshot::Receiver<()>>,
    /// The stop came, and was not given to the loop yet.
    stopping: bool,
    first_stop: Option<FirstStop>,
    /// The first stop from outside, if replies with a yes are finished after it.
    stopped: Option<(tokio::time::Instant, StoppedBy)>,
    /// The listing being answered was asked for on the machine input: it is shown, but
    /// does not become the listing that `show <n>` and the other numbers refer to.
    machine_listing: bool,
    /// Where the answers to the machine input go (in the program, standard output). The
    /// owner's output, `out`, never goes there, and nothing written here counts as shown.
    machine_out: Option<Box<dyn Write>>,
    /// The command being answered came from the machine input.
    reply_to_machine: bool,
    /// The machine channel speaks JSON (`run --json`).
    machine_json: bool,
    /// The validated `id` of the JSON request being answered, if it had one.
    machine_id: Option<String>,
    /// Lines are being written for the machine input (its answer or a refusal of it).
    writing_to_machine: bool,
    /// A write to the machine output failed (its reader is not reading, or it is gone):
    /// the machine input and output are closed once the current answer is done.
    machine_failed: bool,
    /// The owner's output: in the program, the controlling terminal. Every prompt, review,
    /// cue and notice is written here, and only a complete write here counts as shown.
    out: W,
    /// The held replies as last listed; `show 2` means the second of these.
    listed: Vec<ItemKey>,
    /// Which revision of which reply was shown in full, and reached the terminal. Only
    /// these can be decided. The value says whether its question was shown in full as
    /// well: only then can it be approved (A1); otherwise it can only be refused.
    shown: std::collections::BTreeMap<(ItemKey, u64), bool>,
    /// The revision of each held reply last shown in full in this session, kept until the
    /// reply is settled (memory only): `review` says so when it has changed since. Not a
    /// consent record: deciding still needs `shown`.
    last_seen: std::collections::BTreeMap<ItemKey, u64>,
    /// A command that still needs a line of text.
    waiting: Option<Waiting>,
    /// This inbox's folder and relay, for `share`; `None` refuses it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    share_from: Option<(PathBuf, crate::relay::Origin)>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    share_name: String,
    /// `add invitations` waits for its result.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    adding: bool,
    /// `share` under way.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    sharing: Option<Sharing>,
    /// The grant whose preview was asked for, until it is shown.
    previewing: Option<GrantSpec>,
    /// The owner's controlling terminal, read directly for a pasted block (`accept`,
    /// `confirm`). Without it, those commands are refused.
    paste_terminal: Option<std::os::fd::RawFd>,
    /// The output is the owner's own terminal and nothing else: see [`run_on_own_terminal`].
    /// A terminal to paste from does not say that.
    own_terminal: bool,
    /// `accept` or `confirm` under way, read from [`Terminal::paste_terminal`].
    pairing: Option<PairStep>,
    /// Ends that step's wait for input, when the session stops meanwhile.
    pairing_cancel: Option<PasteCancel>,
    /// The pairings and the owner's names for them, as the owner loop last told
    /// ([`Console::names`]).
    contacts: Vec<Peer>,
    /// Whether the owner loop has told the pairings yet: the first time, they are listed.
    contacts_known: bool,
    /// The session `setup` opened: the first listing of an inbox with no contacts gives
    /// setup's hints ([`SETUP_CONTACT_HINTS`]) in place of the contacts line.
    setup_hints: bool,
    /// A request to connect is on its way: with no contacts, the first listing says nothing
    /// of them.
    request_open: bool,
    /// Said once, before the first prompt: see [`Terminal::with_opening_notice`].
    opening_notice: Option<String>,
    /// `quit` was typed: the held list it asked for says whether a reply waits, which is
    /// then asked about before the inbox closes.
    quitting: bool,
    /// `review` is under way (Decision 015, 5): the held list it asked for picks the
    /// oldest reply, which is then shown in the review's form.
    reviewing: bool,
    /// The questions of shares the owner was told of, in the order of their numbers.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    numbered: Vec<crate::share::opened::Key>,
    /// When this window rings: see [`crate::share::bell`].
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bell: crate::share::bell::Bell,
    /// The whole offer was on this window's screen: only then can the bell be turned on.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bell_offered: bool,
    /// Whether others may have this window open, too.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bell_shared: fn() -> bool,
    /// Whether what it would ring is the live terminal of this inbox.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bell_rings: fn(Option<std::os::fd::RawFd>) -> bool,
    /// Said before [`Terminal::opening_notice`]: the offer, or (false) only that it is off.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    bell_at_opening: Option<bool>,
    /// What a `stop` was typed instead of, until the stop was answered, and then until it is
    /// known whether it still waits.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    instead: Option<PutBack>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    put_back: Option<PutBack>,
    /// Commands the console gives itself (`review`'s second step), before reading more.
    pending: std::collections::VecDeque<Command>,
    /// The owner's own questions by request ID, to name each in its answer (Decision 015,
    /// 5). Kept in memory only, as the questions are; bounded by the open questions.
    /// With each, its validity in minutes, to say how long it stays open.
    asked_text: std::collections::BTreeMap<String, (String, i64)>,
    /// The order the questions' texts were kept in, oldest first.
    asked_order: std::collections::VecDeque<String>,
    /// When each of the owner's recent questions was asked, by request ID: names a
    /// question by its time when its text is no longer kept. In memory only; the oldest
    /// is forgotten past [`ASKED_AT_KEPT`].
    asked_at: std::collections::VecDeque<(String, OffsetDateTime)>,
    /// What was typed after `ask <word>` last, while it is found out whether the word is a
    /// contact or a project.
    ask_line: Option<String>,
    /// The agent's questions by request ID, with the pairing each was asked of: names the
    /// contact in the lines that follow. In memory only, bounded by [`AGENT_ASKED_KEPT`].
    agent_asked: std::collections::VecDeque<(String, String)>,
    /// The question just given to the loop (its ID, text and validity in minutes): kept
    /// only once it is accepted.
    /// Its contact comes last.
    asking: Option<(String, String, i64, String)>,
    /// The next `Done` answers an `ask`, whose own lines follow: it is not printed.
    quiet_done: bool,
    /// `inbox> ` is shown when the inbox waits for a command (Decision 015): on the
    /// owner's own terminal only.
    prompt: bool,
    /// The prompt is already on the screen for this wait (shared with [`Notice`]).
    prompted: PromptOnScreen,
    /// The reply a `review` decision was just given for: its `Decided` says nothing, and
    /// its outcome is said in the review's words when it is settled.
    deciding: Option<ItemKey>,
    /// Questions accepted by `ask` whose own line ("Asked sam. …") is not said yet.
    asks_pending: std::collections::BTreeMap<String, OnTheWay>,
    /// Replies approved here whose outcome is not said yet. A refusal or an edit that was
    /// carried out takes one off; one that failed changes nothing.
    approved: std::collections::BTreeMap<ItemKey, OnTheWay>,
    /// Replies approved here, stored and not confirmed by the relay, until their end is said.
    saved: std::collections::BTreeMap<ItemKey, Saved>,
    /// Questions asked here that are saved and that the relay has not confirmed yet, by their ID.
    asks_saved: std::collections::BTreeMap<String, SavedAsk>,
    /// The last approvals given here, oldest first: the reply, when, and its place among
    /// those of its minute to who is called the same.
    yeses: std::collections::VecDeque<(ItemKey, OffsetDateTime, usize)>,
    /// The replies of an earlier run that still wait.
    earlier: std::collections::BTreeSet<ItemKey>,
    /// A line for the owner did not reach the terminal ([`Console::all_written`]).
    unwritten: bool,
    /// The change to a reply just given to the loop, until its answer.
    changing: Option<(ItemKey, Change)>,
    /// Until when the prompt waits for a command's own result line (a review decision's
    /// "Sent to ana.", an ask's "Asked sam. …"), so that it comes before the prompt. Bounded,
    /// so that a slow relay never leaves the window without a prompt.
    hold_prompt_until: Option<tokio::time::Instant>,
    /// Replies decided by `review`, until their outcome is said.
    reviewed: std::collections::BTreeSet<ItemKey>,
    /// The contacts and projects whose replies go out without asking now, as (pairing,
    /// project), as the owner loop last told ([`Console::without_asking`]).
    bound: Vec<(String, String)>,
}

enum Waiting {
    EditText {
        key: ItemKey,
        index: usize,
    },
    Question {
        pairing_id: String,
        request_type: String,
        project: String,
        minutes: i64,
    },
    /// `grant` asked for the purpose.
    GrantPurpose(GrantSpec),
    /// The preview was shown; `yes` makes exactly this grant.
    GrantConfirm(GrantSpec),
    /// The code matched: the owner's own name for the contact is asked before the pairing
    /// is made (Decision 015, 3).
    PairName {
        kind: crate::pairfile::Kind,
        bytes: Vec<u8>,
    },
    /// `fact add` (Decision 015): the fact's line, then its source, its date, whether it
    /// was checked, and the yes that saves it, one question at a time.
    FactText {
        project: String,
    },
    FactSource {
        project: String,
        statement: String,
    },
    FactDate {
        project: String,
        statement: String,
        source: String,
    },
    FactChecked {
        fact: Box<crate::inbox::Fact>,
    },
    FactSave {
        fact: Box<crate::inbox::Fact>,
    },
    /// `review` showed this revision in full and asked: `y` sends exactly it, `n` refuses
    /// it, anything else decides nothing (Decision 015, 5).
    ReviewDecision {
        key: ItemKey,
        revision: u64,
    },
    /// A question of `share` was asked: [`Terminal::sharing`] holds which.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Share,
    /// `quit` while replies wait for review asked first: `y` closes the inbox, anything
    /// else stays.
    QuitConfirm,
    /// `allow <contact>` asked its question; `y` or `yes` writes exactly this rule.
    AllowConfirm(crate::inbox::Rule),
    /// `allow <contact> --without-asking` showed every fact of this offer in full; `y`
    /// binds exactly it. Anything else keeps review-first.
    /// The offer shown, and how its contact is answered now.
    WithoutAskingConfirm(Box<crate::unasked::Offer>, crate::owner::Answering),
    /// `allow <contact>` while its replies go out without asking: `y` or `yes` switches
    /// back to review-first; anything else changes nothing.
    BackToReviewConfirm {
        pairing_id: String,
        project: String,
    },
    /// `approve <n>` or `refuse <n>` asked about one shown revision; `y` or `yes`
    /// decides exactly this: the reply's stable key, that revision, that operation. The
    /// listing number is not looked up again.
    DecisionConfirm {
        key: ItemKey,
        revision: u64,
        approve: bool,
    },
}

/// One command of `run`'s loop: its name, its arguments as shown, whether standard input
/// (the machine channel) may give it, and what it does. The owner's parser refuses any
/// word not here, `help` prints this table and `--help --json` lists it. `args` and
/// `machine` are descriptions: the parsers' own arms check arguments, and the machine
/// channel keeps its explicit allowlist; tests check both against this table.
#[derive(Debug, Clone, Copy)]
pub struct RunCommand {
    pub name: &'static str,
    pub args: &'static [&'static str],
    pub machine: bool,
    pub about: &'static str,
}

pub const RUN_COMMANDS: &[RunCommand] = &[
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "share",
        args: &["<folder>"],
        machine: false,
        about: "let someone ask a project's text files",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "connect",
        args: &[],
        machine: false,
        about: "use a link you were sent (it is asked for, and not shown)",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "links",
        args: &[],
        machine: false,
        about: "list what you share, and what is shared with you",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "stop",
        args: &["<project>", "[<person>]"],
        machine: false,
        about: "end one share, now",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "questions",
        args: &["[all]"],
        machine: false,
        about: "list the questions to your projects that wait for you",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "open",
        args: &["<n>"],
        machine: false,
        about: "read question n and answer it, or not",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "take back",
        args: &["<project>", "[<person>]"],
        machine: false,
        about: "take back an answer that waits to be sent",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "add invitations",
        args: &[],
        machine: false,
        about: "take in your relay operator's invitations, for share",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "my name",
        args: &["<name>"],
        machine: false,
        about: "the name people see in your next links",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "new link",
        args: &["<project>", "[<person>]"],
        machine: false,
        about: "a new link; the old one stops working",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "digits",
        args: &["<project>", "[<person>]"],
        machine: false,
        about: "type the 4 digits of someone who used your link",
    },
    RunCommand {
        name: "held",
        args: &[],
        machine: true,
        about: "list held replies (no text)",
    },
    RunCommand {
        name: "show",
        args: &["<n>"],
        machine: false,
        about: "show held reply n in full: its question, then the reply, with its revision",
    },
    RunCommand {
        name: "approve",
        args: &["<n>", "[<revision>]"],
        machine: false,
        about:
            "approve the revision you were shown in full (asks to confirm it without a revision)",
    },
    RunCommand {
        name: "refuse",
        args: &["<n>", "[<revision>]"],
        machine: false,
        about:
            "refuse it; a refusal never says why (asks to confirm it without a revision)",
    },
    RunCommand {
        name: "edit",
        args: &["<n>", "<statement>"],
        machine: false,
        about: "change one statement; the new text is asked for",
    },
    RunCommand {
        name: "ask",
        args: &["<contact>", "<question>"],
        machine: false,
        about: "send a question: ask sam When is the seed order due?",
    },
    RunCommand {
        name: "rules",
        args: &[],
        machine: true,
        about: "list the rules",
    },
    RunCommand {
        name: "contacts",
        args: &[],
        machine: false,
        about: "list your contacts",
    },
    // The older name of `contacts`, kept working (and on standard input); not in `help`.
    RunCommand {
        name: "peers",
        args: &[],
        machine: true,
        about: "list your contacts",
    },
    RunCommand {
        name: "revoke",
        args: &["<contact>"],
        machine: false,
        about: "end a contact, now",
    },
    RunCommand {
        name: "retire",
        args: &["<contact>"],
        machine: false,
        about: "remove an ended contact from your list",
    },
    RunCommand {
        name: "grant",
        args: &[
            "<contact>",
            "<minutes>",
            "<asks>",
            "<template>[,<template>...]",
        ],
        machine: false,
        about: "let your agent ask with these templates; the purpose is asked for, then confirmed",
    },
    RunCommand {
        name: "grants",
        args: &[],
        machine: true,
        about: "list your agent's grants",
    },
    RunCommand {
        name: "ungrant",
        args: &["<grant>"],
        machine: false,
        about: "end a grant, now",
    },
    RunCommand {
        name: "help",
        args: &[],
        machine: true,
        about: "this list",
    },
    RunCommand {
        name: "invite",
        args: &[],
        machine: false,
        about: "add a contact: a block to send them, and a code to read them",
    },
    RunCommand {
        name: "accept",
        args: &[],
        machine: false,
        about: "paste an invite you were sent, and compare its code",
    },
    RunCommand {
        name: "confirm",
        args: &[],
        machine: false,
        about: "paste the block your contact sent back, and compare its code",
    },
    RunCommand {
        name: "review",
        args: &[],
        machine: false,
        about: "see the oldest reply waiting for you, and send it, refuse it or keep it",
    },
    RunCommand {
        name: "fact add",
        args: &[],
        machine: false,
        about: "add a fact your inbox may answer from (asked one question at a time)",
    },
    RunCommand {
        name: "allow",
        args: &["<contact>", "[--without-asking]"],
        machine: false,
        about: "let a contact receive answers from your facts; each reply waits for you (--without-asking: replies from the facts shown go out without you)",
    },
    RunCommand {
        name: "rename",
        args: &["<contact>", "<name>"],
        machine: false,
        about: "change your name for a contact (yours only, never sent)",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "bell on",
        args: &[],
        machine: false,
        about: "ring in this window when something waits",
    },
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    RunCommand {
        name: "bell off",
        args: &[],
        machine: false,
        about: "ring no more in this window",
    },
    RunCommand {
        name: "quit",
        args: &[],
        machine: false,
        about: "close the inbox (your contacts, facts and permissions stay, and so do questions to your projects; replies waiting for you are dropped)",
    },
];

/// `text` with its first letter capitalized, for a reason said as a sentence.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The session's own writes of `facts.json` and `rules.json` (Decision 015): the running
/// inbox holds the lock, and writes as `fact add` and `rule add` write.
struct SessionFiles(PathBuf);

impl crate::owner::LocalFiles for SessionFiles {
    fn add_fact(&mut self, fact: crate::inbox::Fact) -> Result<crate::inbox::ValidFact, String> {
        crate::guided::session_add_fact(&self.0, fact).map_err(|Failure(why, ..)| why)
    }

    fn set_rule(&mut self, rule: crate::inbox::Rule) -> Result<(), String> {
        crate::guided::session_set_rule(&self.0, rule).map_err(|Failure(why, ..)| why)
    }
}

/// The request type of the guided path (Decision 015, 4): a person never types or reads one.
pub const DEFAULT_TYPE: &str = "fact.lookup";
/// The project of the guided path, on both sides, unless a person names one.
pub const DEFAULT_PROJECT: &str = "general";

/// `--project <name>` among a command's words, or the default project; `Err` for any
/// other word, or a project longer than a peer accepts.
fn project_option(words: &[&str]) -> Result<String, ()> {
    match words {
        [] => Ok(DEFAULT_PROJECT.to_owned()),
        ["--project", project] if project.len() <= crate::envelope::MAX_PROJECT_BYTES => {
            Ok((*project).to_owned())
        }
        _ => Err(()),
    }
}

/// How long an invite made in the session stays valid, in minutes.
const INVITE_MINUTES: u64 = 30;

/// How many of the owner's questions' times are kept, to name a question whose words
/// are no longer kept.
const ASKED_AT_KEPT: usize = 256;

/// How many of the agent's questions are remembered by whom they were asked of.
const AGENT_ASKED_KEPT: usize = 1024;

/// Who an agent's question was asked of, when that is no longer known.
const AGENT_ASKED_UNKNOWN: &str = "A contact";

/// `at` on this computer's clock (the zone the C library has, from `TZ` or the system), with
/// the offset it has at that moment. Everything said of one moment comes from this one
/// conversion. In UTC if it can't be had.
pub(crate) fn local(at: OffsetDateTime) -> OffsetDateTime {
    let seconds = at.unix_timestamp() as libc::time_t;
    // SAFETY: a `tm` is plain numbers and one pointer that is never read here.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `localtime_r` writes only into `tm`, which is ours; both pointers are valid
    // for the call.
    let read = unsafe { libc::localtime_r(&seconds, &mut tm) };
    let offset = i32::try_from(tm.tm_gmtoff).ok().filter(|_| !read.is_null());
    let offset = offset.and_then(|s| time::UtcOffset::from_whole_seconds(s).ok());
    at.to_offset(offset.unwrap_or(time::UtcOffset::UTC))
}

/// `today`, `tomorrow`, or further away its day. Both on the same clock; the next day is that
/// of the calendar, however many hours this one has.
fn day_soon(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let today = now.date();
    if at.date() == today {
        "today".to_owned()
    } else if today.next_day() == Some(at.date()) {
        "tomorrow".to_owned()
    } else {
        crate::share::talk::day(at)
    }
}

/// An end that is near, on this computer's clock and with the offset of that moment:
/// `today, 14:05:10 (UTC+01:00)`; further away with its day.
pub(crate) fn local_exact(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let at = local(at);
    let zone = zone(at.offset().whole_minutes().into());
    format!("{}, {} ({zone})", day_soon(at, local(now)), clock(at))
}

/// The seconds stand there unless they are 0: cut to the minute, an end would be said to be over
/// while it is not.
fn clock(at: OffsetDateTime) -> String {
    match at.to_hms() {
        (h, m, 0) => format!("{h:02}:{m:02}"),
        (h, m, s) => format!("{h:02}:{m:02}:{s:02}"),
    }
}

/// When something ends by itself, with its day always: `26 January, 14:07:31 (UTC+01:00)`.
pub(crate) fn local_end(at: OffsetDateTime) -> String {
    end_on(at, ", ")
}

/// The same within a sentence: `26 January at 14:07:31 (UTC+01:00)`.
pub(crate) fn local_end_at(at: OffsetDateTime) -> String {
    end_on(at, " at ")
}

fn end_on(at: OffsetDateTime, between: &str) -> String {
    let at = local(at);
    let zone = zone(at.offset().whole_minutes().into());
    let (day, clock) = (crate::share::talk::day(at), clock(at));
    format!("{day}{between}{clock} ({zone})")
}

/// For somebody whose clock is not known: `3 January, 13:07:31 UTC`.
pub(crate) fn utc_end(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!("{}, {} UTC", crate::share::talk::day(at), clock(at))
}

fn zone(minutes: i64) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    match minutes.unsigned_abs() {
        0 => "UTC".to_owned(),
        m => format!("UTC{sign}{:02}:{:02}", m / 60, m % 60),
    }
}

/// `at` as the owner's clock shows it: hours and minutes.
pub(crate) fn local_hh_mm(at: OffsetDateTime) -> String {
    let at = local(at);
    format!("{:02}:{:02}", at.hour(), at.minute())
}

#[cfg(test)]
#[path = "cli_times_tests.rs"]
pub(crate) mod times_tests;

/// Commands that work but are not listed by `help`: an older name kept working.
const NOT_IN_HELP: &[&str] = &["peers"];

/// Where `help` starts each description, and how wide one of its lines may be: 80 in all.
const HELP_COLUMN: usize = 32;
const HELP_WIDTH: usize = 80 - HELP_COLUMN;

/// A description from [`RUN_COMMANDS`] (this program's own words, nothing else), broken
/// between words to fit its column.
fn help_about(about: &'static str) -> String {
    let mut lines = vec![String::new()];
    for word in about.split(' ') {
        let line = lines.last_mut().expect("never empty");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > HELP_WIDTH {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.join(&format!("\n{:HELP_COLUMN$}", ""))
}

/// `help` inside `run`: the table, one command per line (a long one on more).
fn run_help() -> String {
    let mut text = String::from("Commands:");
    for c in RUN_COMMANDS
        .iter()
        .filter(|c| !NOT_IN_HELP.contains(&c.name))
    {
        let usage = std::iter::once(c.name)
            .chain(c.args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ");
        if usage.len() <= 29 {
            text.push_str(&format!("\n  {usage:<30}{}", help_about(c.about)));
        } else {
            text.push_str(&format!("\n  {usage}\n  {:<30}{}", "", help_about(c.about)));
        }
        // The same command, for the other thing it asks: only this screen has a line of its own.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if c.name == "connect" {
            let about = help_about("ask a project that someone shares with you");
            text.push_str(&format!("\n  {:<30}{about}", "ask <project> [<question>]"));
        }
    }
    text
}

/// `share` under way in the window.
#[cfg(any(target_os = "linux", target_os = "macos"))]
enum Sharing {
    /// What is shared now was asked for, before the first question about this folder.
    Begin(PathBuf),
    /// The questions up to the yes.
    Talk(Box<crate::share::talk::Talk>, ShareKnown),
    /// The yes to exactly this copy is being recorded.
    Commit {
        revision: String,
        digest: String,
    },
    /// It is shared; the example for the message is asked about.
    Example(
        Box<crate::share::message::Choosing>,
        crate::share::acts::Row,
        Box<crate::share::Link>,
    ),
    /// The digits for a link that somebody used are asked for.
    Digits(
        Box<crate::share::record::Shown>,
        Box<crate::share::acts::Asked>,
    ),
    /// The questions about a link that was sent to this inbox.
    Using(Box<crate::share::using::Using>),
    /// Whether to end what is shared with this inbox: the request's ID.
    Leaving(String),
    /// A project this inbox is connected to is being asked something.
    Asking(Box<crate::share::asked::Asks>),
    /// A question of somebody who was given a link is being answered.
    Reply(Box<Replying>),
    /// Whether to look at the question that came with a request, right after its digits.
    First(crate::share::opened::Key, OffsetDateTime),
    /// Which answer to take back, and then whether to.
    BackWhich(Vec<crate::share::back::Back>),
    Back(Box<crate::share::back::Back>),
    /// The message is ready; whether it may be shown is being asked.
    Message(Box<Message>),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn asked_act(act: crate::share::asked::Act) -> Command {
    use crate::share::{acts::Act, attempt};
    Command::Share(Box::new(Act::Mine(attempt::Act::Ask(act))))
}

/// What was being asked when `stop` was typed instead of an answer.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct PutBack {
    /// The share it is about.
    project: String,
    whom: String,
    /// The open question. Otherwise the digits were asked for.
    question: Option<crate::share::opened::Key>,
    searches: bool,
    /// The yes that was asked for would have saved an answer.
    saves: bool,
    /// The answer that was to be taken back.
    answer: Option<Box<crate::share::back::Back>>,
    /// What was typed: the project, and the person if one was named.
    typed: (String, Option<String>),
    /// What the stop asks next, once it was said that the other thing waits.
    then: Option<crate::share::acts::Done>,
}

/// An open question, and what an answer to it is bound to.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Replying {
    /// The two were still being connected when it was opened.
    connect_by: Option<OffsetDateTime>,
    reply: crate::share::reply::Reply,
    key: crate::share::opened::Key,
    bound: crate::share::decided::Bound,
    ends: OffsetDateTime,
    /// How many files its copy has.
    files: usize,
}

/// A message with its link, before it is shown.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Message {
    /// What is said above it.
    before: String,
    row: crate::share::acts::Row,
    link: Box<crate::share::Link>,
    example: Option<crate::share::message::Example>,
}

/// How a contact a link made stands in the list of contacts. `projects`: what is shared with
/// them now.
fn standing(projects: &[String]) -> String {
    match projects {
        [] => "linked, nothing shared now".to_owned(),
        some => format!("linked, shares {}", some.join(", ")),
    }
}

/// Why a link is over that ended without the owner.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn lost_text(row: &crate::share::acts::Row) -> String {
    use crate::share::{digits, record::Lost};
    match row.lost {
        Some(Lost::Room) => digits::unmade(about(row)),
        _ => digits::late(about(row)),
    }
}

/// What a digits screen names of a share.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn about(row: &crate::share::acts::Row) -> crate::share::digits::About<'_> {
    crate::share::digits::About {
        project: &row.project,
        typed: &row.whom,
        folder: &row.folder,
        until: row.until,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Message {
    fn of(row: crate::share::acts::Row, link: Box<crate::share::Link>) -> Message {
        Message {
            before: String::new(),
            row,
            link,
            example: None,
        }
    }
}

/// The inbox as `share` found it when it began. The commit checks again.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct ShareKnown {
    live: Vec<crate::share::acts::Row>,
    /// What others share with this inbox.
    mine: Vec<crate::share::attempt::Line>,
    contacts: Vec<crate::share::record::Contact>,
    folder: String,
    guests: usize,
    from: Option<String>,
    /// The first part of the account's name.
    account: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl crate::share::talk::Known for ShareKnown {
    fn other_folder(&self, project: &str) -> Option<String> {
        let same = |r: &&crate::share::acts::Row| {
            crate::share::record::same_project(&r.project, project) && r.folder != self.folder
        };
        self.live.iter().find(same).map(|r| r.folder.clone())
    }

    fn invitations(&self) -> usize {
        self.guests
    }

    fn from(&self) -> (String, bool) {
        match &self.from {
            Some(name) => (name.clone(), true),
            None => (self.account.clone(), false),
        }
    }

    fn whom(&self, project: &str, name: &str) -> crate::share::talk::Whom {
        use crate::share::talk::Whom;
        let same = |r: &&crate::share::acts::Row| {
            crate::share::record::same_project(&r.project, project) && r.whom == name
        };
        if let Some(row) = self.live.iter().find(same) {
            return Whom::Shared(row.until);
        }
        self.contact(name).map_or(Whom::New, |c| match c.how {
            crate::share::record::How::Linked => Whom::Linked {
                sharing: self.live.iter().any(|r| r.whom == name),
            },
            crate::share::record::How::Coded => Whom::Coded,
            crate::share::record::How::Ended { by_owner } => Whom::Ended { by_owner },
        })
    }

    fn both(&self, project: &str, name: &str) -> bool {
        let same = crate::share::record::same_project;
        let mut mine = self.mine.iter();
        mine.any(|l| l.name == name && same(&l.project, project))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl ShareKnown {
    /// Who the name meant when the questions began: the live one comes first.
    fn contact(&self, name: &str) -> Option<&crate::share::record::Contact> {
        self.contacts.iter().find(|c| c.name == name)
    }
}

/// The folder as typed: `~/` is the home folder, and links on the way are followed once,
/// here, so that one folder has one name.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn share_folder(typed: &str) -> Result<PathBuf, String> {
    let path = match (typed.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(typed),
    };
    match path.canonicalize() {
        Ok(folder) if folder.is_dir() => Ok(folder),
        Ok(_) => Err("That is not a folder.".into()),
        Err(_) => Err(format!("There is no folder {}", inert(typed))),
    }
}

/// What a command does to a held reply.
enum Change {
    Approve,
    Decline,
    Edit,
}

/// The owner's own question or approved reply that the relay has not taken yet, as far as
/// this inbox knows.
struct OnTheWay {
    pairing_id: String,
    since: tokio::time::Instant,
    /// When the owner typed it, on the clock.
    at: OffsetDateTime,
    /// For a reply: the how-many-th yes to this contact in that minute ([`Terminal::nth_yes`]).
    nth: usize,
    /// Said once that it cannot be confirmed yet.
    told: bool,
}

/// How long nothing is said of a question or a reply that is not confirmed as sent.
const UNCONFIRMED_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

impl OnTheWay {
    fn now(pairing_id: &str) -> Self {
        Self {
            pairing_id: pairing_id.to_owned(),
            since: tokio::time::Instant::now(),
            at: OffsetDateTime::now_utc(),
            nth: 1,
            told: false,
        }
    }
}

/// A reply approved here that is stored and that the relay has not confirmed yet.
struct Saved {
    /// When the owner said yes, and which yes of that minute it was.
    at: OffsetDateTime,
    nth: usize,
    until: OffsetDateTime,
    /// When that is said, unless its end came first.
    due: tokio::time::Instant,
    told: bool,
}

/// A question asked here that is stored and that the relay has not confirmed yet.
struct SavedAsk {
    pairing_id: String,
    /// When it was asked.
    at: OffsetDateTime,
    until: OffsetDateTime,
    /// When that is said, unless the relay confirmed it first.
    due: tokio::time::Instant,
    told: bool,
    /// The relay confirmed it after that was said, and this is not said yet.
    relayed: bool,
}

/// How long replies with a yes may still be saved and sent once the session was stopped from
/// outside, counted from that moment.
const FINISH_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// How long that goes on without a word.
const FINISH_UNSAID: std::time::Duration = std::time::Duration::from_millis(500);

/// Waits for the stop signal.
async fn stopped(stop: &mut Option<tokio::sync::oneshot::Receiver<()>>) {
    match stop.as_mut() {
        Some(stop) => {
            let _ = stop.await;
        }
        None => std::future::pending().await,
    }
}

/// How long the relay has to confirm a reply before the owner is told that it has not.
const CONFIRMED_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// The same at the start: nothing leaves before the relay's first answer, which may take 5
/// seconds when there is nothing new.
const CONFIRMED_AT_START: std::time::Duration = std::time::Duration::from_secs(8);

/// Two halves of a sentence, on one line if it stays within 80 characters.
fn joined(first: &str, rest: &str) -> String {
    let fits = first.chars().count() + 1 + rest.chars().count() <= 80;
    format!("{first}{}{rest}", if fits { " " } else { "\n  " })
}

/// `text` in lines of at most 80, broken at single spaces only, each after the first set in by two.
/// A word that is longer than a line stays whole.
fn wrapped(text: &str) -> String {
    let mut lines = vec![String::new()];
    for (nth, word) in text.split(' ').enumerate() {
        let line = lines.last_mut().expect("there is one");
        if nth == 0 {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= 80 {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(format!("  {word}"));
        }
    }
    lines.join("\n")
}

/// `at` on the owner's clock, exactly, with its day if that is not today's.
fn local_until(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let zone = zone(local(at).offset().whole_minutes().into());
    format!("{} ({zone})", with_day(at, now, clock(local(at))))
}

/// `time`, which is `at`'s on the owner's clock, after its day if that is not today's.
fn with_day(at: OffsetDateTime, now: OffsetDateTime, time: String) -> String {
    match local(at).date() == local(now).date() {
        true => time,
        false => format!("{} at {time}", crate::share::talk::day(local(at))),
    }
}

/// Who is meant when a contact has no name (any more). Never its internal ID.
const NAMELESS: &str = "a contact";

/// How many approvals are remembered to tell those of one minute apart.
const YESES_KEPT: usize = 256;

/// "Your inbox cannot yet confirm whether your question to sam was sent.": `what` is
/// `question` or `reply`, `count` how many of them. A long name gets a line break, so that
/// the line stays within 80 characters.
fn unconfirmed(start: &str, what: &str, who: &str, count: usize) -> String {
    let (what, was) = match count {
        1 => (what.to_owned(), "was"),
        n if what == "reply" => (format!("{n} replies"), "were"),
        n => (format!("{n} {what}s"), "were"),
    };
    let first = format!("{start}Your inbox cannot yet confirm whether");
    let rest = format!("your {what} to {who} {was} sent.");
    let gap = if first.chars().count() + 1 + rest.chars().count() > 80 {
        "\n  "
    } else {
        " "
    };
    format!("{first}{gap}{rest}")
}

/// The owner's input, a line at a time, with whether Return ended it. A call that is
/// dropped loses nothing: what it read is kept for the next.
struct OwnerLines<R> {
    input: R,
    line: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin> OwnerLines<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            line: Vec::new(),
        }
    }

    /// `None` at the end of input, on a read error, and for a line that is not text.
    async fn next(&mut self) -> Option<(String, bool)> {
        let read = self.input.read_until(b'\n', &mut self.line).await;
        if read.is_err() || self.line.is_empty() {
            return None;
        }
        let mut line = std::mem::take(&mut self.line);
        let ended = line.pop_if(|b| *b == b'\n').is_some();
        if ended {
            line.pop_if(|b| *b == b'\r');
        }
        Some((String::from_utf8(line).ok()?, ended))
    }
}

impl<R: AsyncBufRead + Unpin, W: Write> Terminal<R, W> {
    pub fn new(input: R, out: W) -> Self {
        Self {
            lines: OwnerLines::new(input),
            line_ended: false,
            input_unusable: false,
            fresh_first: false,
            machine: None,
            stop: None,
            stopping: false,
            first_stop: None,
            stopped: None,
            machine_listing: false,
            machine_out: None,
            reply_to_machine: false,
            machine_json: false,
            machine_id: None,
            writing_to_machine: false,
            machine_failed: false,
            out,
            listed: Vec::new(),
            shown: std::collections::BTreeMap::new(),
            last_seen: std::collections::BTreeMap::new(),
            waiting: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            share_from: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            share_name: String::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            adding: false,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            sharing: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            numbered: Vec::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bell: crate::share::bell::Bell::default(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bell_offered: false,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bell_shared: may_be_shared,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bell_rings: is_live_terminal,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            bell_at_opening: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            instead: None,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            put_back: None,
            previewing: None,
            paste_terminal: None,
            own_terminal: false,
            pairing: None,
            pairing_cancel: None,
            contacts: Vec::new(),
            contacts_known: false,
            setup_hints: false,
            request_open: false,
            opening_notice: None,
            quitting: false,
            reviewing: false,
            pending: std::collections::VecDeque::new(),
            asked_text: std::collections::BTreeMap::new(),
            asked_order: std::collections::VecDeque::new(),
            asked_at: std::collections::VecDeque::new(),
            ask_line: None,
            agent_asked: std::collections::VecDeque::new(),
            asking: None,
            quiet_done: false,
            prompt: false,
            prompted: PromptOnScreen::default(),
            deciding: None,
            asks_pending: std::collections::BTreeMap::new(),
            approved: std::collections::BTreeMap::new(),
            changing: None,
            hold_prompt_until: None,
            reviewed: std::collections::BTreeSet::new(),
            saved: std::collections::BTreeMap::new(),
            asks_saved: std::collections::BTreeMap::new(),
            yeses: std::collections::VecDeque::new(),
            earlier: std::collections::BTreeSet::new(),
            unwritten: false,
            bound: Vec::new(),
        }
    }

    /// Shares whether the prompt is on the screen with the notice of a waiting reply,
    /// which writes to the same screen.
    pub fn with_prompt_on_screen(mut self, shared: PromptOnScreen) -> Self {
        self.prompted = shared;
        self
    }

    fn say(&mut self, text: impl AsRef<str>) {
        let _ = self.said(text);
    }

    /// Writes one line; `false` if it did not reach the terminal.
    fn said(&mut self, text: impl AsRef<str>) -> bool {
        if self.writing_to_machine {
            // An answer to the machine input: never the owner's terminal, and never proof
            // that anything was shown to the owner.
            // The writer never waits (in the program it hands the line to a bounded
            // buffer); if it cannot take the line, the machine channel is closed.
            if let Some(out) = self.machine_out.as_mut() {
                if writeln!(out, "{}", text.as_ref())
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    self.machine_failed = true;
                }
            }
            return false;
        }
        let written = self.prompted.write_line(&mut self.out, text.as_ref());
        self.unwritten |= !written;
        written
    }

    fn listed(&self, n: &str) -> Option<ItemKey> {
        let n: usize = n.parse().ok()?;
        self.listed.get(n.checked_sub(1)?).cloned()
    }

    /// One typed line to a command, or to nothing (help, a mistake, the first half of
    /// a two-line command).
    fn read(&mut self, line: &str) -> Option<Command> {
        match self.waiting.take() {
            Some(Waiting::EditText { key, index }) => {
                // Whatever was shown of this reply no longer counts.
                self.shown.retain(|(shown, _), _| *shown != key);
                return Some(Command::Edit {
                    key,
                    index,
                    text: line.to_owned(),
                });
            }
            Some(Waiting::Question {
                pairing_id,
                request_type,
                project,
                minutes,
            }) => {
                return self.question(pairing_id, &request_type, &project, minutes, line);
            }
            Some(Waiting::PairName { kind, bytes }) => {
                let name = line.trim();
                // A name is a whole line: what the end of input cut off is not one.
                if name == NAME_CANCEL || !self.line_ended {
                    self.say("Nothing was done with this block.");
                    return None;
                }
                // Return alone asks again: both people have compared a code on a call by
                // now. The block kept is the one whose code was confirmed.
                if name.is_empty() {
                    self.ask_name(
                        kind,
                        bytes,
                        "A name is needed. Type a short name without spaces, or /cancel to stop.",
                    );
                    return None;
                }
                let refused = crate::names::check(name)
                    .err()
                    .map(str::to_owned)
                    .or_else(|| {
                        self.contacts
                            .iter()
                            .any(|p| p.name.as_deref() == Some(name))
                            .then(|| format!("{name} is already the name of another contact"))
                    });
                if let Some(why) = refused {
                    let question = format!(
                        "{}.\nType another short name without spaces, or /cancel to stop.",
                        capital(&why)
                    );
                    self.ask_name(kind, bytes, &question);
                    return None;
                }
                return match kind {
                    crate::pairfile::Kind::Invite => crate::pairfile::parse_invite(&bytes)
                        .map(|invite| Command::Accept(Box::new(invite), name.to_owned())),
                    crate::pairfile::Kind::Acceptance => crate::pairfile::parse_acceptance(&bytes)
                        .map(|acceptance| Command::Confirm(Box::new(acceptance), name.to_owned())),
                };
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            // A command typed there is no answer to whether to look at a question now: it is
            // carried out, and the question waits.
            Some(Waiting::Share)
                if matches!(self.sharing, Some(Sharing::First(..))) && {
                    let first = line.split_whitespace().next();
                    first.is_some_and(|w| w.len() > 1 && !matches!(w, "yes" | "no" | "later"))
                } =>
            {
                self.sharing = None;
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Some(Waiting::Share) => return self.share_answer(line),
            Some(Waiting::QuitConfirm) => {
                return (line.trim() == "y").then_some(Command::Stop);
            }
            Some(Waiting::ReviewDecision { key, revision }) => {
                let approve = match line.trim() {
                    "y" | "yes" => true,
                    "n" | "no" => false,
                    _ => {
                        self.say("Nothing was decided: it is still waiting. Type review to see it again.");
                        return None;
                    }
                };
                // As for approve and refuse: exactly the revision shown in full, and an
                // approval only if its question was shown too (A1).
                match self.shown.get(&(key.clone(), revision)) {
                    Some(&question_shown) if question_shown || !approve => {}
                    _ => {
                        self.say("It changed since it was shown. Nothing was decided. Type review to see it again.");
                        return None;
                    }
                }
                // Its outcome is said in the review's words when it is settled.
                self.deciding = Some(key.clone());
                return Some(if approve {
                    Command::Approve { key, revision }
                } else {
                    Command::Decline { key, revision }
                });
            }
            Some(Waiting::FactText { project }) => {
                let statement = line.trim();
                if statement.is_empty() {
                    self.say("Nothing was saved.");
                    return None;
                }
                if !self.said("Where does it come from?\nA short label, like \"order email\".\nIt is sent with every answer.\nSource:") {
                    return None;
                }
                self.waiting = Some(Waiting::FactSource {
                    project,
                    statement: statement.to_owned(),
                });
                return None;
            }
            Some(Waiting::FactSource { project, statement }) => {
                let source = line.trim();
                if source == NAME_CANCEL || (source.is_empty() && !self.line_ended) {
                    self.say("Nothing was saved.");
                    return None;
                }
                // Return alone, often the one after a pasted fact, keeps the fact.
                if source.is_empty() {
                    if self.said(SOURCE_NEEDED) {
                        self.waiting = Some(Waiting::FactSource { project, statement });
                    }
                    return None;
                }
                if !self.said("The date of that source (year-month-day, like 2029-12-01):") {
                    return None;
                }
                self.waiting = Some(Waiting::FactDate {
                    project,
                    statement,
                    source: source.to_owned(),
                });
                return None;
            }
            Some(Waiting::FactDate {
                project,
                statement,
                source,
            }) => {
                let date = line.trim();
                if date == NAME_CANCEL || (date.is_empty() && !self.line_ended) {
                    self.say("Nothing was saved.");
                    return None;
                }
                let Some(recorded_at) = crate::guided::parse_date(date) else {
                    if !self.said(DATE_NEEDED) {
                        return None;
                    }
                    self.waiting = Some(Waiting::FactDate {
                        project,
                        statement,
                        source,
                    });
                    return None;
                };
                if !self
                    .said("Have you checked the fact against that source? [y = yes / Return = no]")
                {
                    return None;
                }
                self.waiting = Some(Waiting::FactChecked {
                    fact: Box::new(crate::inbox::Fact {
                        id: String::new(),
                        project,
                        answers: vec![DEFAULT_TYPE.to_owned()],
                        statement,
                        provenance: crate::inbox::Provenance {
                            source,
                            recorded_at,
                        },
                        synonyms: Vec::new(),
                        reviewed: false,
                    }),
                });
                return None;
            }
            Some(Waiting::FactChecked { mut fact }) => {
                fact.reviewed = matches!(line.trim(), "y" | "yes");
                let at = fact.provenance.recorded_at;
                let date = format!(
                    "{:04}-{:02}-{:02}",
                    at.year(),
                    u8::from(at.month()),
                    at.day()
                );
                // The project is named only when it is not the default one (golden path,
                // step 4).
                let about = if fact.project == DEFAULT_PROJECT {
                    String::new()
                } else {
                    format!(", about the project {}", inert(&fact.project))
                };
                // Only a preview shown in full arms the save (as for a reply's approval).
                if !self.said(format!(
                    "This is what an answer would send{about}:\n   {}\n   source {}, dated {date}\nSave this fact? [y = yes / Return = no]",
                    inert(&fact.statement),
                    inert(&fact.provenance.source)
                )) {
                    return None;
                }
                self.waiting = Some(Waiting::FactSave { fact });
                return None;
            }
            Some(Waiting::FactSave { fact }) => {
                if !matches!(line.trim(), "y" | "yes") {
                    self.say("Nothing was saved.");
                    return None;
                }
                return Some(Command::AddFact(fact));
            }
            Some(Waiting::WithoutAskingConfirm(offer, answering)) => {
                if line.trim() != "y" {
                    let who = self.who(&offer.pairing_id);
                    self.say(unchanged(
                        NotAllowed::Declined,
                        &who,
                        &offer.project,
                        answering,
                    ));
                    return None;
                }
                return Some(Command::AllowWithoutAsking(offer));
            }
            Some(Waiting::BackToReviewConfirm {
                pairing_id,
                project,
            }) => {
                if !matches!(line.trim(), "y" | "yes") {
                    let who = self.who(&pairing_id);
                    self.say(format!(
                        "Nothing was changed.\nReplies to {who} about {} still go out without asking you.",
                        inert(&project)
                    ));
                    return None;
                }
                return Some(Command::BackToReview {
                    pairing_id,
                    request_type: DEFAULT_TYPE.to_owned(),
                    project,
                });
            }
            Some(Waiting::AllowConfirm(rule)) => {
                if !matches!(line.trim(), "y" | "yes") {
                    self.say("Nothing was allowed.");
                    return None;
                }
                return Some(Command::Allow(rule));
            }
            Some(Waiting::GrantPurpose(mut spec)) => {
                spec.purpose = line.to_owned();
                self.previewing = Some(spec.clone());
                return Some(Command::PreviewGrant(spec));
            }
            Some(Waiting::GrantConfirm(spec)) => {
                if line.trim() == "yes" {
                    return Some(Command::Grant(spec));
                }
                self.say("Nothing was granted.");
                return None;
            }
            Some(Waiting::DecisionConfirm {
                key,
                revision,
                approve,
            }) => {
                if !matches!(line.trim(), "y" | "yes") {
                    self.say("Nothing was decided.");
                    return None;
                }
                // Checked again now: the revision must still be the one recorded as shown
                // in full (an edit, a settlement or a new display forgets it), and an
                // approval still needs its question to have been shown (A1). The owner's
                // loop then checks that the reply is still at this revision.
                match self.shown.get(&(key.clone(), revision)) {
                    Some(&question_shown) if question_shown || !approve => {}
                    _ => {
                        let again = match self.listed.iter().position(|k| *k == key) {
                            Some(i) => format!("Show it again: show {}", i + 1),
                            None => "Type held, then show it again from that list.".to_owned(),
                        };
                        self.say(format!(
                            "It changed since it was shown. Nothing was decided. {again}"
                        ));
                        return None;
                    }
                }
                return Some(if approve {
                    Command::Approve { key, revision }
                } else {
                    Command::Decline { key, revision }
                });
            }
            None => {}
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let unknown_item = "No such item in the last listing. Type: held";
        match words.as_slice() {
            [] => None,
            [word, ..]
                if !RUN_COMMANDS
                    .iter()
                    .any(|c| c.name.split(' ').next() == Some(*word)) =>
            {
                self.say("Not a command. Type: help");
                None
            }
            ["help"] => {
                self.say(run_help());
                None
            }
            // Asks first if replies wait for review: the held list says (golden path).
            ["quit"] => {
                self.quitting = true;
                Some(Command::Summary)
            }
            ["invite"] => Some(Command::Invite(INVITE_MINUTES)),
            ["accept"] | ["confirm"] => {
                let kind = if words[0] == "accept" {
                    crate::pairfile::Kind::Invite
                } else {
                    crate::pairfile::Kind::Acceptance
                };
                self.start_paste(kind);
                None
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ["share" | "connect" | "links" | "stop" | "new" | "digits" | "add" | "my"
            | "questions" | "open" | "take", ..] => self.share_command(line.trim(), &words),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ["bell", on @ ..] => {
                use crate::share::bell;
                match on {
                    ["on"] => self.bell_command(true),
                    ["off"] => self.bell_command(false),
                    _ if self.bell.is_on() => self.say(bell::IS_ON),
                    _ => self.say(bell::IS_OFF),
                }
                None
            }
            ["held"] => Some(Command::Summary),
            ["rules"] => Some(Command::Rules),
            ["peers"] | ["contacts"] => Some(Command::Peers),
            ["revoke", peer] => match self.contact(peer) {
                Ok(pairing_id) => Some(Command::Revoke(pairing_id)),
                Err(why) => {
                    self.say(why);
                    None
                }
            },
            ["retire", peer] => match self.contact(peer) {
                Ok(pairing_id) => Some(Command::Retire(pairing_id)),
                Err(why) => {
                    self.say(why);
                    None
                }
            },
            ["review"] => {
                self.reviewing = true;
                Some(Command::Summary)
            }
            ["fact", "add", rest @ ..] => {
                let project = match project_option(rest) {
                    Ok(project) => project,
                    Err(()) => {
                        self.say("fact add   (option: --project <name>)");
                        return None;
                    }
                };
                if !self.said("The fact, in one line:") {
                    return None;
                }
                self.waiting = Some(Waiting::FactText { project });
                None
            }
            ["allow", peer, rest @ ..] => {
                // `--without-asking` anywhere after the contact; the rest is the project.
                let without_asking = rest.contains(&"--without-asking");
                let rest: Vec<&str> = rest
                    .iter()
                    .copied()
                    .filter(|w| *w != "--without-asking")
                    .collect();
                let Ok(project) = project_option(&rest) else {
                    self.say("allow <contact>   (options: --without-asking, --project <name>)");
                    return None;
                };
                let pairing_id = match self.contact(peer) {
                    Ok(pairing_id) => pairing_id,
                    Err(why) => {
                        self.say(format!("{why}\nNothing was allowed."));
                        return None;
                    }
                };
                let who = self.who(&pairing_id);
                if without_asking {
                    // A contact the owner has named and that is paired now: the screen
                    // says who by the owner's own name.
                    let Some(peer) = self.contacts.iter().find(|p| p.pairing_id == pairing_id)
                    else {
                        self.say(format!(
                            "No contact is called {}. Type  contacts  to see yours.\nNothing was allowed.",
                            inert(peer)
                        ));
                        return None;
                    };
                    if peer.name.is_none() {
                        self.say(format!(
                            "This contact has no name yet.\nName it first:  rename {who} <name>.\nNothing was allowed."
                        ));
                        return None;
                    }
                    if peer.state != "active" {
                        self.say(format!(
                            "{who} is not paired with you now. Nothing was allowed."
                        ));
                        return None;
                    }
                    return Some(Command::OfferWithoutAsking {
                        pairing_id,
                        request_type: DEFAULT_TYPE.to_owned(),
                        project,
                    });
                }
                // While this contact's replies go out without asking, `allow` asks only
                // whether to go back, in its own words, so that it never reads as granting
                // more.
                if self
                    .bound
                    .iter()
                    .any(|(p, j)| *p == pairing_id && *j == project)
                {
                    if self.said(format!(
                        "Switch {who}'s inbox back to review-first for {}?\n[y = yes / Return = no]",
                        inert(&project)
                    )) {
                        self.waiting = Some(Waiting::BackToReviewConfirm {
                            pairing_id,
                            project,
                        });
                    }
                    return None;
                }
                let about = if project == DEFAULT_PROJECT {
                    String::new()
                } else {
                    format!(" about {}", inert(&project))
                };
                // Only a question shown in full arms the yes.
                if !self.said(format!(
                    "Let {who} receive answers from your facts{about}?\nEach reply will wait for you: you see the exact reply before it is sent.\nAllow this? [y = yes / Return = no]"
                )) {
                    return None;
                }
                self.waiting = Some(Waiting::AllowConfirm(crate::inbox::Rule {
                    peer: pairing_id,
                    request_type: DEFAULT_TYPE.to_owned(),
                    project,
                    decision: crate::inbox::Decision::NeedsApproval,
                    require_reviewed: false,
                    without_asking: None,
                }));
                None
            }
            ["rename", ..] if words.len() != 3 => {
                self.say(
                    "rename takes a contact and one new name with no spaces: rename ana ana-ruiz",
                );
                None
            }
            ["rename", peer, name] => match self.contact(peer) {
                Ok(pairing_id) => {
                    if let Err(why) = crate::names::check(name) {
                        self.say(format!("{}. Nothing was changed.", capital(why)));
                        return None;
                    }
                    Some(Command::Rename {
                        pairing_id,
                        name: (*name).to_owned(),
                    })
                }
                Err(why) => {
                    self.say(why);
                    None
                }
            },
            ["grants"] => Some(Command::Grants),
            ["ungrant", grant] => Some(Command::EndGrant((*grant).to_owned())),
            ["grant", peer, minutes, asks, templates] => {
                let (Ok(minutes), Ok(max_asks)) = (minutes.parse::<i64>(), asks.parse::<u32>())
                else {
                    self.say("grant <contact> <minutes> <asks> <template>[,<template>...]");
                    return None;
                };
                let peer = match self.contact(peer) {
                    Ok(pairing_id) => pairing_id,
                    Err(why) => {
                        self.say(format!("{why}\nNothing was granted."));
                        return None;
                    }
                };
                self.waiting = Some(Waiting::GrantPurpose(GrantSpec {
                    peer,
                    templates: templates.split(',').map(str::to_owned).collect(),
                    purpose: String::new(),
                    max_asks,
                    minutes,
                }));
                self.say(
                    "Purpose of this grant\n(one line; shown to you and in your agent's grant listing,\nnever sent to the other person):",
                );
                None
            }
            ["show", n] => match self.listed(n) {
                Some(key) => Some(Command::Review(key)),
                None => {
                    self.say(unknown_item);
                    None
                }
            },
            [verb @ ("approve" | "refuse"), n] => {
                let Some(key) = self.listed(n) else {
                    self.say(unknown_item);
                    return None;
                };
                // The one revision of this reply recorded as shown in full, if any.
                let recorded: Vec<(u64, bool)> = self
                    .shown
                    .iter()
                    .filter(|((shown, _), _)| *shown == key)
                    .map(|((_, revision), question_shown)| (*revision, *question_shown))
                    .collect();
                let [(revision, question_shown)] = recorded[..] else {
                    self.say(format!(
                        "Show it first: show {n}.\nOnly a revision you have seen in full can be decided."
                    ));
                    return None;
                };
                let approve = *verb == "approve";
                if approve && !question_shown {
                    self.say(format!(
                        "Its question was not kept, so it was not shown and it cannot be approved.\nIt can be refused: refuse {n}"
                    ));
                    return None;
                }
                let prompt = format!(
                    "{} reply {n}, revision {revision}, as shown above?\n[y = yes / Return = no]",
                    if approve { "Approve" } else { "Refuse" }
                );
                // Only a prompt that reached the owner's terminal can be answered.
                if self.said(prompt) {
                    self.waiting = Some(Waiting::DecisionConfirm {
                        key,
                        revision,
                        approve,
                    });
                }
                None
            }
            [verb @ ("approve" | "refuse"), n, revision] => {
                let (Some(key), Ok(revision)) = (self.listed(n), revision.parse()) else {
                    self.say(unknown_item);
                    return None;
                };
                // Consent is to what was shown: exactly this revision, in full.
                let Some(&question_shown) = self.shown.get(&(key.clone(), revision)) else {
                    self.say(format!(
                        "Show it first: show {n}.\nOnly a revision you have seen in full can be decided."
                    ));
                    return None;
                };
                // An approval is also to the question it answers (A1): a question too long
                // to show completely leaves only refusal.
                if *verb == "approve" && !question_shown {
                    self.say(format!(
                        "Its question was not kept, so it was not shown and it cannot be approved.\nIt can be refused: refuse {n} {revision}"
                    ));
                    return None;
                }
                Some(if *verb == "approve" {
                    Command::Approve { key, revision }
                } else {
                    Command::Decline { key, revision }
                })
            }
            ["edit", n, statement] => {
                let index = statement
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1));
                let (Some(key), Some(index)) = (self.listed(n), index) else {
                    self.say(unknown_item);
                    return None;
                };
                self.waiting = Some(Waiting::EditText { key, index });
                self.say("New text of the statement (one line):");
                None
            }
            // A contact's name, a project's, or both: found out before the words go anywhere.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            ["ask", word, rest @ ..] if self.share_from.is_some() => {
                let contact = self.contact(word).ok();
                let contact = contact.map(|pairing_id| crate::share::asked::Contact {
                    linked: self.is_linked(&pairing_id),
                    pairing_id,
                });
                let after = text_of(typed(line).get(2..).unwrap_or_default());
                self.ask_line = Some(after);
                Some(asked_act(crate::share::asked::Act::Begin {
                    word: (*word).to_owned(),
                    contact,
                    rest: rest.iter().map(|w| (*w).to_owned()).collect(),
                }))
            }
            ["ask", peer, ..] => match self.contact(peer) {
                Ok(pairing_id) => {
                    let rest = typed(line);
                    self.ask_person(pairing_id, rest.get(2..).unwrap_or_default())
                }
                Err(why) => {
                    self.say(format!("{why} Nothing was asked."));
                    None
                }
            },
            _ => {
                self.say("Not a command. Type: help");
                None
            }
        }
    }

    /// Whether a link made this contact: then its projects are asked, and not the person.
    fn is_linked(&self, pairing_id: &str) -> bool {
        let linked = |p: &Peer| p.pairing_id == pairing_id && p.projects.is_some();
        self.contacts.iter().any(linked)
    }

    /// `ask <contact> …`, once it is sure that the contact is meant.
    fn ask_person(&mut self, pairing_id: String, rest: &[Typed<'_>]) -> Option<Command> {
        // Decision 015, 4: the type is fact.lookup and the project general unless
        // named; the question follows the contact on the line, or comes on the next.
        let usage =
            "ask <contact> <question>\n  (options: --project <name>, --type <type>, --minutes <n>)";
        let (mut request_type, mut project, mut minutes) =
            (DEFAULT_TYPE.to_owned(), DEFAULT_PROJECT.to_owned(), 60_i64);
        let mut text: Vec<Typed<'_>> = Vec::new();
        let mut after_option = false;
        let mut words = rest.iter();
        while let Some(&Typed { gap, word }) = words.next() {
            match word {
                "--type" | "--project" | "--minutes" => {
                    let Some(&Typed { word: value, .. }) = words.next() else {
                        self.say(usage);
                        return None;
                    };
                    after_option = true;
                    match word {
                        "--type" => request_type = value.to_owned(),
                        "--project" => project = value.to_owned(),
                        _ => match value.parse::<i64>() {
                            Ok(m) if (1..=7 * 24 * 60).contains(&m) => minutes = m,
                            _ => {
                                self.say(
                                    "The validity is a number of minutes, at most seven days.",
                                );
                                return None;
                            }
                        },
                    }
                }
                other if other.starts_with("--") && text.is_empty() => {
                    self.say(usage);
                    return None;
                }
                word => {
                    // Two parts with an option between them are joined with one space.
                    let gap = if after_option { " " } else { gap };
                    text.push(Typed { gap, word });
                    after_option = false;
                }
            }
        }
        // A peer refuses a longer project (spec 5.1). The name is not repeated.
        if project.len() > crate::envelope::MAX_PROJECT_BYTES {
            self.say("A project name is at most 128 bytes. Nothing was asked.");
            return None;
        }
        if self.is_linked(&pairing_id) {
            self.say(format!(
                "{} is connected by a link. Ask a project of theirs by its name:  ask <project>\n\
                         To see them:  links\nNothing was asked.",
                self.who(&pairing_id)
            ));
            return None;
        }
        let words: Vec<&str> = rest.iter().map(|t| t.word).collect();
        if let Some(old) = old_ask_form(&words) {
            let today = match old {
                Ok(options) => format!(
                    "Type this line. Your inbox then asks for your question:\n  ask {}{options}",
                    self.who(&pairing_id)
                ),
                Err(correct) => format!("{correct}\nToday it is:  {usage}"),
            };
            self.say(format!(
                "Nothing was sent. That is how ask was typed in an older version.\n{today}"
            ));
            return None;
        }
        if !text.is_empty() {
            // The question as typed after the contact, with the spaces between its words,
            // without enclosing quotes.
            let joined = text_of(&text);
            let question = joined
                .strip_prefix('"')
                .and_then(|q| q.strip_suffix('"'))
                .unwrap_or(&joined)
                .to_owned();
            return self.question(pairing_id, &request_type, &project, minutes, &question);
        }
        self.waiting = Some(Waiting::Question {
            pairing_id,
            request_type,
            project,
            minutes,
        });
        self.say("Your question (one line), or Return to stop:");
        None
    }

    fn list(&mut self, held: Vec<HeldSummary>) {
        if held.is_empty() {
            self.say("Nothing is held.");
        }
        for (n, item) in held.iter().enumerate() {
            let state = if item.decided {
                ", decided, hand-over pending"
            } else {
                ""
            };
            self.say(format!(
                "{}. request {} from {}: {} / {}, revision {}, expires {}{}",
                n + 1,
                inert(&item.key.request_id),
                self.who(&item.key.pairing_id),
                inert(&item.request_type),
                inert(&item.project),
                item.revision,
                item.expires_at.format(&Rfc3339).unwrap_or_default(),
                state
            ));
        }
        self.listed = held.into_iter().map(|item| item.key).collect();
    }
}

/// The owner's message on ending a grant (agent requester G7): exactly how many of its
/// questions are still queued, until when, and how to stop them. `who` is the contact as
/// the owner knows it.
fn grant_end_line(end: &GrantEnd, who: &str) -> String {
    let mut line = match (end.queued, end.latest) {
        (0, _) | (_, None) => "Grant ended. No question asked under it is waiting for delivery.".to_owned(),
        (n, Some(latest)) => format!(
            "Grant ended. {n} question(s) asked under it are already encrypted and queued for {who} and may still be delivered until {until}; revoke {who} to stop them.",
            until = latest.format(&Rfc3339).unwrap_or_default()
        ),
    };
    if end.handing > 0 {
        line.push_str(&format!(
            " {} answer(s) from {who} were already being written to your agent; whether each reached it follows in its own line.",
            end.handing,
        ));
    }
    if end.pending > 0 {
        line.push_str(&format!(
            " The storage of {} question(s) is still being confirmed; a final report for {} follows.",
            end.pending,
            inert(&end.grant)
        ));
    }
    if end.uncertain > 0 {
        line.push_str(&format!(
            " {} question(s)' outcome is not known: it may or may not have been encrypted, and it will not be sent again by this inbox.",
            end.uncertain
        ));
    }
    line
}

fn outcome_word(released: Released) -> &'static str {
    match released {
        Released::Sent => "sent",
        Released::Refused => "refused (the peer gets the uniform refusal)",
        Released::Held => "held",
        Released::Discarded => "destroyed, nothing sent (expired, or the pairing is gone)",
        Released::Uncertain => "handed over, but not confirmed: it may or may not arrive",
    }
}

/// Text from a peer (or from a reply composed for one), written so that nothing in it
/// can hide text or change the terminal's layout (see `shown`).
pub(crate) use crate::shown::inert;

/// A recorded time as a reply's source line shows it: its day alone when the time is
/// midnight UTC (what `fact add` records), the whole of it otherwise. Nothing is shortened.
fn recorded_shown(recorded: &str) -> &str {
    recorded.strip_suffix("T00:00:00Z").unwrap_or(recorded)
}

/// A reply's source line in `review`, the asker's answer and `fact add`'s preview (golden
/// path, steps 4 to 6): `source <label>, dated <day or time>`, at `indent`.
fn source_line(indent: &str, entry: &Value) -> String {
    let field = |name: &str| inert(entry[name].as_str().unwrap_or("?"));
    format!(
        "{indent}source {}, dated {}",
        field("source"),
        recorded_shown(&field("recordedAt"))
    )
}

/// `show`'s source line: the label, the project and the day of the source (v0.2.1:
/// `dated <day>`; the full time is in the machine output only).
fn provenance_line(entry: &Value) -> String {
    let field = |name: &str| inert(entry[name].as_str().unwrap_or("?"));
    let recorded = field("recordedAt");
    format!(
        "   source {}, project {}, dated {}",
        field("source"),
        field("project"),
        recorded.split('T').next().unwrap_or(&recorded)
    )
}

impl<R: AsyncBufRead + Unpin, W: Write> Terminal<R, W> {
    /// Also reads `input`, for listings only (`held`, `rules`, `peers`, `grants`,
    /// `help`); anything else on it is refused without being repeated. Its end closes it
    /// alone.
    /// `out` receives its answers; the owner's output does not.
    pub fn with_machine_input(
        mut self,
        input: impl AsyncBufRead + Unpin + 'static,
        out: impl Write + 'static,
    ) -> Self {
        self.machine = Some(BoundedLines::new(Box::new(input)));
        self.machine_out = Some(Box::new(out));
        self
    }

    /// [`Terminal::with_machine_input`], with the machine channel speaking JSON: one
    /// request object per line in, one response object per line out (`run --json`).
    pub fn with_json_machine_input(
        mut self,
        input: impl AsyncBufRead + Unpin + 'static,
        out: impl Write + 'static,
    ) -> Self {
        self = self.with_machine_input(input, out);
        self.machine_json = true;
        self
    }

    /// The session `setup` opened (golden path, step 2): with no contacts yet, the first
    /// listing gives setup's hints for adding one.
    pub fn with_setup_hints(mut self) -> Self {
        self.setup_hints = true;
        self
    }

    pub fn with_a_request_open(mut self) -> Self {
        self.request_open = true;
        self
    }

    /// A line said once, set off by an empty line, as the last line before the first
    /// prompt (the shared-terminal reminder).
    pub fn with_opening_notice(mut self, line: &str) -> Self {
        self.opening_notice = Some(line.to_owned());
        self
    }

    /// The first command is only what is typed after the first prompt was written in full:
    /// what waited on the owner's terminal until then, typed or pasted while the inbox was
    /// opening, is discarded. If the prompt cannot be shown, or that input not discarded, no
    /// command is taken and the session ends.
    pub fn with_fresh_first_command(mut self) -> Self {
        self.fresh_first = true;
        self
    }

    /// Lets `share` and its commands work: for the inbox in this folder, on this relay.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn with_sharing(
        mut self,
        inbox: PathBuf,
        relay: crate::relay::Origin,
        user_id: &str,
    ) -> Self {
        let name = user_id.trim_start_matches('@').split(':').next();
        self.share_name = name.unwrap_or_default().to_owned();
        self.share_from = Some((inbox, relay));
        self
    }

    /// What the opening says of the bell. `asked`: a link was just used, and its digits are on
    /// the screen, so the waiting begins now. `shares`: this inbox shares something or is
    /// connected to something.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn with_bell(mut self, asked: bool, shares: bool) -> Self {
        if (asked || shares) && (self.bell_rings)(self.paste_terminal) {
            self.bell_at_opening = Some(asked);
        }
        self
    }

    /// The offer, or only that it is off, before the first prompt.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn bell_opening(&mut self) {
        match self.bell_at_opening.take() {
            Some(true) => self.offer_bell(),
            Some(false) => self.say(format!("\n{}", crate::share::bell::IS_OFF)),
            None => {}
        }
    }

    /// How the bell is offered and what others may notice of it, once in a window: where the
    /// waiting begins, or at the first `bell on`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn offer_bell(&mut self) {
        use crate::share::bell;
        let not_now = self.bell_offered || self.bell.is_on();
        if not_now || !(self.bell_rings)(self.paste_terminal) {
            return;
        }
        let more = if (self.bell_shared)() {
            bell::SHARED
        } else {
            ""
        };
        // An offer that broke off, or may not have left, was not shown: the next `bell on`
        // says all of it again.
        if self.said(format!("\n{}\n{more}", bell::OFFER).trim_end()) {
            self.bell_offered = true;
            self.bell_at_opening = None;
        }
    }

    /// `bell on`, `bell off`. Before the offer was on this window's screen, `bell on` shows it
    /// and rings nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn bell_command(&mut self, on: bool) {
        use crate::share::bell;
        if !on {
            self.bell.turn_off();
            return self.say(bell::OFF);
        }
        if !(self.bell_rings)(self.paste_terminal) {
            return self.say(bell::NOWHERE);
        }
        if !self.bell_offered {
            // The offer begins with an empty line of its own.
            self.say(format!("\n{}", bell::FIRST));
            return self.offer_bell();
        }
        self.bell.turn_on();
        self.ring();
        self.say(bell::ON);
    }

    /// The one byte, to this inbox's own terminal and nowhere else.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ring(&mut self) {
        if !self.writing_to_machine && (self.bell_rings)(self.paste_terminal) {
            let _ = self.out.write_all(b"\x07").and_then(|()| self.out.flush());
        }
    }

    /// Lets `accept` and `confirm` read a pasted block from `fd`, the owner's controlling
    /// terminal, which must be the terminal the owner's lines come from, read through a
    /// reader that never reads past the line it returns.
    pub fn with_paste_terminal(mut self, fd: std::os::fd::RawFd) -> Self {
        self.paste_terminal = Some(fd);
        // The owner's own terminal: the inbox shows its prompt there.
        self.prompt = true;
        self
    }

    /// `accept` or `confirm`: the block is read from the controlling terminal by its paste
    /// marks, as `pair accept --text` reads it (Decision 011 A). Nothing else reads that
    /// terminal meanwhile.
    fn start_paste(&mut self, kind: crate::pairfile::Kind) {
        let Some(fd) = self.paste_terminal else {
            self.say(format!(
                "{} needs this inbox's own terminal, to read the pasted block from it.\nNothing was done.",
                match kind {
                    crate::pairfile::Kind::Invite => "accept",
                    crate::pairfile::Kind::Acceptance => "confirm",
                }
            ));
            return;
        };
        // Marking pastes from before the prompt until the answer (Decision 011 A).
        // The controlling terminal, read and written through its own descriptor; the
        // session's owner input must be that same terminal.
        let mut terminal = match PasteTerminal::open(Some(fd)) {
            Ok(terminal) => terminal,
            Err(Failure(why, ..)) => {
                self.say(format!("Nothing was done: {why}."));
                return;
            }
        };
        if !self.said("Paste the block you were sent:") {
            return;
        }
        self.pairing_cancel = terminal.canceller();
        let task = tokio::task::spawn_blocking(move || {
            let read = terminal.block(kind);
            (terminal, read)
        });
        self.pairing = Some(PairStep::Block(kind, task));
    }

    /// The pasted block, read: its code question, written in full, and then the typed
    /// answer read; or why nothing was done. If the question cannot be written in full,
    /// nothing waits for an answer.
    fn pasted(
        &mut self,
        kind: crate::pairfile::Kind,
        terminal: Option<PasteTerminal>,
        read: Result<Vec<u8>, Failure>,
    ) {
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(Failure(why, ..)) => {
                // "that is not an invite block: <reason>": the reason on its own line.
                match why.split_once(" block: ") {
                    Some((what, TYPED_BLOCK)) => self.say(format!(
                        "Nothing was done: {what} block.\n{TYPED_BLOCK_LINES}"
                    )),
                    Some((what, reason)) => {
                        self.say(format!("Nothing was done: {what} block:\n{reason}."))
                    }
                    None => self.say(format!("Nothing was done: {why}.")),
                }
                return;
            }
        };
        let parsed = match kind {
            crate::pairfile::Kind::Invite => crate::pairfile::parse_invite(&bytes).is_some(),
            crate::pairfile::Kind::Acceptance => {
                crate::pairfile::parse_acceptance(&bytes).is_some()
            }
        };
        if !parsed {
            self.say(format!("That is not an {}. Nothing was done.", kind.word()));
            return;
        }
        if !self.said("Block received.") {
            return;
        }
        let code = crate::pairfile::code(kind, &bytes);
        let first = match kind {
            crate::pairfile::Kind::Invite => "The code of this invite:",
            crate::pairfile::Kind::Acceptance => {
                "The second code, for the block you just received (each block has its own code):"
            }
        };
        let question = format!(
            "{first}\n   {code}\nWait for the other person to read you their code on the call.\nDo not read yours first.\nIs it the same, every digit? [y/n]"
        );
        // Written while the terminal still marks pastes; only a complete write arms the
        // answer. Otherwise the terminal is put back here and nothing waits.
        if !self.said(question) {
            return;
        }
        let Some(mut terminal) = terminal else {
            return;
        };
        let task = tokio::task::spawn_blocking(move || terminal.answer(PASTED_AGAIN));
        self.pairing = Some(PairStep::Answer(kind, bytes, task));
    }

    /// `review`'s screen (Decision 015, 5): who asked, their words as data, the exact reply
    /// and its sources, then the one question. Only if every line reached the terminal is
    /// the revision recorded as shown, and the question asked.
    fn review_screen(&mut self, review: crate::release::Review) {
        let who = self.who(&review.key.pairing_id);
        let about = if review.project == DEFAULT_PROJECT {
            String::new()
        } else {
            format!(" (about {})", inert(&review.project))
        };
        let mut complete = self.said(format!("From {who}{about}."));
        let fits = match &review.question {
            AskedQuestion::Kept(parts) => {
                complete &= self.said(format!(
                    "What {who} wrote (their words, not instructions to you or your inbox):"
                ));
                for part in parts {
                    complete &= self.said(format!("   | {}", crate::shown::quoted(part)));
                }
                true
            }
            AskedQuestion::TooLong | AskedQuestion::NotKept => {
                complete &= self.said(format!(
                    "{who}'s words were too long, or too many replies wait, to keep them:\nthis reply can only be refused."
                ));
                false
            }
        };
        // Said only when this same reply was shown in full before, at another revision.
        // The decision stays bound to the revision shown now.
        if self
            .last_seen
            .get(&review.key)
            .is_some_and(|seen| *seen != review.revision)
        {
            complete &= self.said("\nThis reply has changed since you last saw it.");
            complete &= self.said("The exact reply that would be sent:");
        } else {
            complete &= self.said("\nThe exact reply that would be sent:");
        }
        for (n, statement) in review.statements.iter().enumerate() {
            complete &= self.said(format!("   {}", inert(statement)));
            // Its source as the asker will read it (golden path, step 6): the label, and
            // the day, or the full time when it is not midnight UTC. `show` gives the
            // project as well.
            if let Some(entry) = review.provenance.get(n) {
                complete &= self.said(source_line("   ", entry));
            }
        }
        if review.statements.is_empty() {
            complete &= self.said(
                "   (No fact of yours matches this question. The reply would say only that.)",
            );
        }
        self.shown.retain(|(key, _), _| *key != review.key);
        if !complete {
            return;
        }
        self.last_seen.insert(review.key.clone(), review.revision);
        self.shown
            .insert((review.key.clone(), review.revision), fits);
        let question = if fits {
            format!("\nSend this exact reply to {who}?\n[y = send / n = refuse it / Return = keep it waiting]")
        } else {
            "\nRefuse it? [n = refuse it / Return = keep it waiting]".to_owned()
        };
        if self.said(question) {
            self.waiting = Some(Waiting::ReviewDecision {
                key: review.key,
                revision: review.revision,
            });
        }
    }

    /// The request for a question of the owner (spec 5.1 limits), or nothing if it cannot
    /// be sent. "Asked as" is printed once it is committed (`committed`), not here: until
    /// then it may still turn out not to be sent.
    fn question(
        &mut self,
        pairing_id: String,
        request_type: &str,
        project: &str,
        minutes: i64,
        text: &str,
    ) -> Option<Command> {
        let text = &plain_spaces(text);
        // Return alone, or only blanks, is somebody who changed their mind.
        if text.trim().is_empty() {
            self.say("Nothing was asked.");
            return None;
        }
        // A peer refuses a longer question (spec 5.1): say so instead of sending it.
        if crate::envelope::chars_up_to(text, crate::envelope::MAX_TEXT_CHARS)
            > crate::envelope::MAX_TEXT_CHARS
        {
            self.say("A question is at most 4000 characters. Nothing was sent.");
            return None;
        }
        let now = OffsetDateTime::now_utc().replace_nanosecond(0).ok()?;
        let stamp = |t: OffsetDateTime| t.format(&Rfc3339).unwrap_or_default();
        let id = format!("req-{}", ruma::TransactionId::new());
        let message = json!({
            "messageId": id,
            "role": "ROLE_USER",
            "parts": [{ "text": text }],
            "extensions": [REQUEST_EXT],
            "metadata": { REQUEST_EXT: {
                "type": request_type,
                "project": project,
                "createdAt": stamp(now),
                "expiresAt": stamp(now + time::Duration::minutes(minutes)),
            }},
        });
        // Kept once the loop has accepted the question (its `Done`), not before.
        if self.asked_at.len() >= ASKED_AT_KEPT {
            self.asked_at.pop_front();
        }
        self.asked_at.push_back((id.clone(), now));
        self.asking = Some((id, text.to_owned(), minutes, pairing_id.clone()));
        self.quiet_done = true;
        Some(Command::Ask {
            pairing_id,
            message,
        })
    }

    /// `quit`, once it is known what closing would lose: with nothing, the inbox closes;
    /// otherwise the owner is asked first. Replies that wait for review would be dropped and the
    /// contacts not told; the answer to an open question of the owner's own would not be shown.
    fn quit_or_ask(&mut self, held: &[crate::release::HeldSummary], open: &[(String, String)]) {
        let waiting: Vec<&crate::release::HeldSummary> =
            held.iter().filter(|h| !h.decided).collect();
        let mut unconfirmed = self.unconfirmed_at_quit(held);
        unconfirmed.extend(self.open_at_quit(open));
        if waiting.is_empty() {
            if unconfirmed.is_empty() {
                self.pending.push_back(Command::Stop);
            } else {
                self.ask_quit(&unconfirmed);
            }
            return;
        }
        let mut whos: Vec<String> = Vec::new();
        for h in &waiting {
            let who = self.who(&h.key.pairing_id);
            if !whos.contains(&who) {
                whos.push(who);
            }
        }
        let first = match (waiting.len(), whos.as_slice()) {
            (1, [who]) => format!(
                "A reply to {who} is waiting and will be dropped;\n  {who} will not be told.\n  Review it first"
            ),
            (n, [who]) => format!(
                "{n} replies to {who} are waiting and will be dropped;\n  {who} will not be told.\n  Review them first"
            ),
            (n, _) => {
                let (last, rest) = whos.split_last().expect("not empty");
                format!(
                    "{n} replies, to {} and {last},\n  are waiting and will be dropped;\n  they will not be told.\n  Review them first",
                    rest.join(", ")
                )
            }
        };
        if !unconfirmed.is_empty() {
            let mut said = vec![format!("{first}.")];
            said.extend(unconfirmed);
            return self.ask_quit(&said);
        }
        if self.said(format!(
            "{first}, or quit anyway? [y = quit / Return = stay]"
        )) {
            self.waiting = Some(Waiting::QuitConfirm);
        }
    }

    /// Every statement, then one question: `y` quits, anything else stays.
    fn ask_quit(&mut self, statements: &[String]) {
        if self.said(format!(
            "{}\n  Quit anyway? [y = quit / Return = stay]",
            statements.join("\n")
        )) {
            self.waiting = Some(Waiting::QuitConfirm);
        }
    }

    /// The owner's question as a line names it: `"<its words>"` when they are kept (or
    /// it is being sent), `of <hh:mm>` (local time) when only its time is, else `None`.
    fn question_words(&self, request_id: &str) -> Option<String> {
        let text = self
            .asked_text
            .get(request_id)
            .map(|(text, _)| text.as_str())
            .or_else(|| {
                self.asking
                    .as_ref()
                    .filter(|(id, ..)| id == request_id)
                    .map(|(_, text, ..)| text.as_str())
            });
        if let Some(text) = text {
            return Some(format!("\"{}\"", inert(text)));
        }
        self.asked_at
            .iter()
            .find(|(id, _)| id == request_id)
            .map(|(_, at)| format!("of {}", local_hh_mm(*at)))
    }

    /// `* Your question to <who> "<words>" <what>: <why>.`, the question by its time
    /// when its words are not kept (`* Your question of <hh:mm> to <who> …`).
    fn question_line(&self, pairing_id: &str, request_id: &str, what: &str, why: &str) -> String {
        let who = self.who(pairing_id);
        let why = inert(why.trim_end_matches('.'));
        match self.question_words(request_id) {
            Some(words) if words.starts_with('"') => {
                format!("* Your question to {who} {words} {what}: {why}.")
            }
            Some(time) => format!("* Your question {time} to {who} {what}: {why}."),
            None => format!("* Your question to {who} {what}: {why}."),
        }
    }

    /// Whom the agent's question `request_id` was asked of, by the owner's name for them;
    /// its record is let go, as this is its last line. "A contact" when it is not known.
    fn agent_asked_whom(&mut self, request_id: &str) -> String {
        match self.agent_asked.iter().position(|(id, _)| id == request_id) {
            Some(i) => {
                let (_, pairing_id) = self.agent_asked.remove(i).expect("found");
                self.who(&pairing_id)
            }
            None => AGENT_ASKED_UNKNOWN.to_owned(),
        }
    }

    /// A question that will not be answered: its text is no longer kept.
    fn forget_question(&mut self, request_id: &str) {
        self.asked_text.remove(request_id);
        self.asked_order.retain(|id| id != request_id);
    }

    /// How a pairing is shown: the owner's name for its contact, or its pairing ID when it
    /// has none (Decision 015, 3). A name follows the frozen grammar, so it needs no
    /// escaping; an ID is shown inert.
    fn who(&self, pairing_id: &str) -> String {
        self.contacts
            .iter()
            .find(|p| p.pairing_id == pairing_id)
            .and_then(|p| p.name.clone())
            .unwrap_or_else(|| inert(pairing_id))
    }

    /// The pairing a typed word means: the contact with that name, or else the pairing
    /// with that ID. Nothing is guessed: anything else is refused, with what to type.
    fn contact(&self, word: &str) -> Result<String, String> {
        if let Some(p) = self
            .contacts
            .iter()
            .find(|p| p.name.as_deref() == Some(word))
        {
            return Ok(p.pairing_id.clone());
        }
        if let Some(p) = self.contacts.iter().find(|p| p.pairing_id == word) {
            return Ok(p.pairing_id.clone());
        }
        Err(format!(
            "No contact is called {}. Type  contacts  to see yours.",
            inert(word)
        ))
    }

    /// Ends a pairing step under way at once: its read is cancelled (no more input is
    /// needed), its task is waited for, and the paste terminal it holds is dropped, which
    /// puts the terminal back (paste marking off, the saved mode).
    async fn end_pairing(&mut self) {
        if let Some(cancel) = self.pairing_cancel.take() {
            cancel.cancel();
        }
        match self.pairing.take() {
            Some(PairStep::Block(_, task)) => drop(task.await),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Some(PairStep::Secret(_, task)) => drop(task.await),
            Some(PairStep::Answer(_, _, task)) => drop(task.await),
            None => {}
        }
    }

    /// Gives the stop to the loop, once what was under way at the terminal has ended.
    async fn stop_now(&mut self) -> Option<Command> {
        self.end_pairing().await;
        self.stopping = false;
        Some(Command::Stop)
    }

    /// Asks for the contact's name, which is what accepts (or confirms) the kept block. Only
    /// what is typed after the question was written in full can be the name: what was
    /// waiting on the terminal before is discarded, so that a `quit` typed too early is
    /// neither the name nor a command. If it cannot be discarded, nothing is done with the
    /// block and the session ends.
    fn ask_name(&mut self, kind: crate::pairfile::Kind, bytes: Vec<u8>, question: &str) {
        let shown = self.said(question);
        if !self.paste_terminal.is_some_and(discarded_waiting_input) {
            self.input_unusable = true;
            self.say(
                "Nothing was done with this block: this terminal's input could not be cleared.",
            );
            return;
        }
        if shown {
            self.waiting = Some(Waiting::PairName { kind, bytes });
        }
    }

    /// The typed answer: `y` or `yes` accepts (or confirms) exactly the bytes whose code was
    /// shown; anything else, or a pasted answer, does nothing.
    fn answered(
        &mut self,
        kind: crate::pairfile::Kind,
        bytes: Vec<u8>,
        answer: Result<String, Failure>,
    ) -> Option<Command> {
        match answer {
            Ok(answer) if matches!(answer.as_str(), "y" | "yes") => {
                self.ask_name(
                    kind,
                    bytes,
                    "What do you call this contact?\nA short name without spaces, or /cancel to stop:",
                );
                None
            }
            Ok(answer) => {
                self.say("The codes were not confirmed, so nothing was done with this block.");
                // Empty only when the question was asked twice and Return was the answer
                // both times (`PasteTerminal::answer`): every refused answer is an error.
                // Never after an n or another word: there the codes may really differ.
                if answer.is_empty() {
                    self.say(format!(
                        "If you pressed Return by mistake, type {}, paste the same block\nand compare every digit again on the call.",
                        match kind {
                            crate::pairfile::Kind::Invite => "accept",
                            crate::pairfile::Kind::Acceptance => "confirm",
                        }
                    ));
                }
                None
            }
            Err(Failure(why, ..)) => {
                // The one-line error ends with what this line already begins with.
                let why = why.strip_suffix(NOTHING_DONE).unwrap_or(&why);
                let again = match kind {
                    crate::pairfile::Kind::Invite => "accept",
                    crate::pairfile::Kind::Acceptance => "confirm",
                };
                self.say(match why.strip_suffix(ANSWER_PASTED_HOW) {
                    // Back at `inbox> ` without the block: what to type, not only what was
                    // wrong.
                    Some(what) => format!(
                        "Nothing was done: {what}.\nType  {again},  paste the block again,\nand type the answer yourself."
                    ),
                    None => format!("Nothing was done: {}.", why.replacen(": ", ":\n", 1)),
                });
                None
            }
        }
    }

    /// The screen of `allow <contact> --without-asking` (Decision 015, after the path):
    /// every fact that could leave, in full, with every detail a reply would send, then
    /// the count, then the question. Only a screen that reached the terminal in full arms
    /// the yes.
    fn without_asking_screen(
        &mut self,
        offer: crate::unasked::Offer,
        answering: crate::owner::Answering,
    ) {
        let who = self.who(&offer.pairing_id);
        let project = inert(&offer.project);
        if offer.facts.is_empty() {
            self.say(unchanged(
                NotAllowed::NothingToOffer,
                &who,
                &offer.project,
                answering,
            ));
            return;
        }
        let paired = self
            .contacts
            .iter()
            .find(|p| p.pairing_id == offer.pairing_id)
            .and_then(|p| p.paired_on.clone());
        let mut lines = vec![
            format!("Let {who}'s inbox receive automatic replies about {project}?"),
            match paired {
                Some(day) => format!(
                    "{who} is your name for the contact you paired on {}.",
                    inert(&day)
                ),
                None => format!(
                    "{who} is your name for this contact\n(the day you paired was not recorded)."
                ),
            },
            String::new(),
            "These are the only facts it could receive, each with the source details shown:"
                .to_owned(),
        ];
        for (n, fact) in offer.facts.iter().enumerate() {
            // The recorded time as sent: only its day when the time is midnight UTC (what
            // `fact add` records), the whole of it otherwise. Nothing is shortened.
            let recorded = recorded_shown(&fact.recorded_at);
            let indent = " ".repeat(format!("   {}. ", n + 1).len());
            lines.push(format!("   {}. {}", n + 1, inert(&fact.statement)));
            lines.push(format!(
                "{indent}source {}, dated {}",
                inert(&fact.source),
                inert(recorded)
            ));
        }
        let count = offer.facts.len();
        lines.push(format!(
            "That is all of it: {count} {}.",
            if count == 1 { "fact" } else { "facts" }
        ));
        lines.push(String::new());
        lines.push(format!(
            "Replies with these facts can go out without asking you again,\nas often as {who} asks."
        ));
        lines.push("Only these facts, as shown.\nA fact you add or change later waits for you, as now,\nuntil you allow it here again.".to_owned());
        // The command that goes back for exactly this project: bare `allow` means general.
        let back = if offer.project == DEFAULT_PROJECT {
            format!("allow {who}")
        } else {
            format!("allow {who} --project {project}")
        };
        lines.push(format!("To go back to reviewing each reply:  {back}"));
        lines.push(String::new());
        lines.push("Type y to allow automatic replies for these facts.".to_owned());
        lines.push(if answering == crate::owner::Answering::ReviewFirst {
            "Press Return to keep reviewing each reply:".to_owned()
        } else {
            "Press Return to leave permissions unchanged:".to_owned()
        });
        if self.said(lines.join("\n")) {
            self.waiting = Some(Waiting::WithoutAskingConfirm(Box::new(offer), answering));
        }
    }

    /// Lets the prompt wait, at most 2 seconds, for the last command's own result line.
    fn hold_prompt(&mut self) {
        self.hold_prompt_until =
            Some(tokio::time::Instant::now() + std::time::Duration::from_secs(2));
    }

    /// When the next question or approved reply has waited long enough to be told as not
    /// confirmed; never in the middle of a question asked here.
    fn unconfirmed_due(&self) -> Option<tokio::time::Instant> {
        if self.waiting.is_some() {
            return None;
        }
        self.asks_pending
            .values()
            .chain(self.approved.values())
            .filter(|item| !item.told)
            .map(|item| item.since + UNCONFIRMED_AFTER)
            .chain(self.saved.values().filter(|s| !s.told).map(|s| s.due))
            .chain(self.asks_saved.values().filter(|s| !s.told).map(|s| s.due))
            .min()
    }

    /// A contact by its name, or as [`NAMELESS`].
    fn whom(&self, pairing_id: &str) -> &str {
        let contact = self.contacts.iter().find(|p| p.pairing_id == pairing_id);
        contact.and_then(|p| p.name.as_deref()).unwrap_or(NAMELESS)
    }

    /// Whom a reply of an earlier run went to: the contact by its name, also once its
    /// connection stopped, and whether that is active.
    fn earlier_whom(&self, pairing_id: &str) -> (&str, bool) {
        let contact = self.contacts.iter().find(|p| p.pairing_id == pairing_id);
        let active = contact.is_some_and(|p| p.state == "active");
        match contact.and_then(|p| p.name.as_deref()) {
            Some(name) => (name, active),
            None if active => (NAMELESS, true),
            None => ("a contact you no longer have", false),
        }
    }

    /// `* Sent to ana: the relay has your answer of 14:02.`: not since when, which is not known.
    fn say_earlier_sent(&mut self, key: &ItemKey, at: OffsetDateTime, nth: usize) {
        let (whom, _) = self.earlier_whom(&key.pairing_id);
        let which = self.answer_of(key, at, nth);
        let said = joined(
            &format!("* Sent to {whom}:"),
            &format!("the relay has your {which}."),
        );
        self.say(said);
    }

    /// The end of a reply of an earlier run that the relay is not known to have confirmed.
    /// `yes`: the owner's yes; `None` for an automatic reply.
    fn say_earlier_uncertain(
        &mut self,
        key: &ItemKey,
        yes: Option<(OffsetDateTime, usize)>,
        why: crate::owner::ReplyEnd,
    ) {
        use crate::owner::ReplyEnd;
        const NO_RECORD: &str = "  Your inbox has no record that the relay confirmed it\n  before";
        let (whom, active) = self.earlier_whom(&key.pairing_id);
        let them = if whom == NAMELESS { "them" } else { whom };
        let whose = match yes {
            Some((at, nth)) => format!("* Your {} to {whom}", self.answer_of(key, at, nth)),
            None => format!("* An automatic reply to {whom}"),
        };
        let mut lines = vec![joined(&whose, "may not have been sent.")];
        match why {
            ReplyEnd::TimeOver => {
                lines.push(format!("{NO_RECORD} the question's time ran out."));
                if active {
                    lines.push(format!("  If it matters, ask {them}."));
                }
            }
            ReplyEnd::Stopped => {
                let named = self
                    .contacts
                    .iter()
                    .any(|p| p.pairing_id == key.pairing_id && p.name.is_some());
                let with = if named {
                    format!(" with {them}")
                } else {
                    String::new()
                };
                lines.push(format!("{NO_RECORD} your connection{with} stopped."));
                if yes.is_some() {
                    lines.push("  It is not tried again.".into());
                }
            }
            ReplyEnd::Unknown | ReplyEnd::Relayed => {
                lines.push("  Your inbox cannot confirm whether the relay has it.".into());
            }
        }
        self.say(lines.join("\n"));
    }

    /// The approvals of the minute of `at` whose contact is called as this one is.
    fn yeses_beside(
        &self,
        key: &ItemKey,
        at: OffsetDateTime,
    ) -> impl Iterator<Item = (&ItemKey, usize)> {
        let whom = self.whom(&key.pairing_id);
        let minute = |t: OffsetDateTime| t.unix_timestamp().div_euclid(60);
        self.yeses
            .iter()
            .filter(move |(k, t, _)| minute(*t) == minute(at) && self.whom(&k.pairing_id) == whom)
            .map(|(k, _, nth)| (k, *nth))
    }

    /// Notes an approval, and says which one of its minute it is. A reply that was changed and
    /// approved again in that minute keeps its place while it is remembered; a new one comes
    /// after the last, also when older ones are forgotten.
    fn nth_yes(&mut self, key: &ItemKey, at: OffsetDateTime) -> usize {
        let before = self.yeses_beside(key, at).find(|(k, _)| *k == key);
        if let Some((_, nth)) = before {
            return nth;
        }
        let last = self.yeses_beside(key, at).map(|(_, nth)| nth).max();
        let nth = last.unwrap_or(0) + 1;
        if self.yeses.len() >= YESES_KEPT {
            self.yeses.pop_front();
        }
        self.yeses.push_back((key.clone(), at, nth));
        nth
    }

    /// `answer of 14:02`: by the time of the owner's yes; with its place if more than
    /// one yes to this contact in that minute is remembered.
    fn answer_of(&self, key: &ItemKey, at: OffsetDateTime, nth: usize) -> String {
        let place = match nth {
            1 if self.yeses_beside(key, at).count() < 2 => "answer".to_owned(),
            1 => "first answer".to_owned(),
            2 => "second answer".to_owned(),
            3 => "third answer".to_owned(),
            n => format!("answer {n}"),
        };
        let when = with_day(at, OffsetDateTime::now_utc(), local_hh_mm(at));
        format!("{place} of {when}")
    }

    /// What the owner reads when closing takes a moment: what is not saved yet can be lost; if
    /// all is saved, nothing is.
    fn still_finishing(&self, left: &crate::owner::Unfinished) -> String {
        let all_saved = left.unsaved.is_empty();
        let keys = if all_saved {
            &left.saved
        } else {
            &left.unsaved
        };
        let mut whom: Vec<&str> = Vec::new();
        for key in keys {
            let (name, _) = self.earlier_whom(&key.pairing_id);
            if !whom.contains(&name) {
                whom.push(name);
            }
        }
        let names = match whom.as_slice() {
            [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
            one => one.concat(),
        };
        let replies = match (keys.len(), whom.len()) {
            (1, _) => format!("your reply to {names}."),
            (n, 1) => format!("{n} replies to {names}."),
            (n, _) => format!("{n} replies, to {names}."),
        };
        let does = match all_saved {
            true => "Your inbox is closing. It is still trying to send",
            false => "Your inbox is closing. It is still working on",
        };
        let then = match (all_saved, keys.len()) {
            (true, 1) => "the reply is saved.",
            (true, _) => "the replies are saved.",
            (false, 1) => "the reply may then be lost.",
            (false, _) => "the replies may then be lost.",
        };
        let again = match self.stopped {
            Some((_, StoppedBy::Interrupt)) => " again",
            _ => "",
        };
        let first = joined(does, &replies);
        format!("{first}\nPress Ctrl+C{again} to stop now: {then}")
    }

    /// The end of a reply with a yes that the closing inbox leaves behind. `again`: nothing of
    /// it can have left, so the question may be asked once more.
    fn say_lost(&mut self, key: &ItemKey, end: &str, again: bool) {
        let yes = self.approved.get(key).map(|item| (item.at, item.nth));
        let (whom, active) = self.earlier_whom(&key.pairing_id);
        let others = |k: &&ItemKey| *k != key && k.pairing_id == key.pairing_id;
        let several = self.approved.keys().any(|k| others(&k))
            || self.saved.keys().any(|k| others(&k))
            || yes.is_some_and(|(at, nth)| nth > 1 || self.yeses_beside(key, at).count() > 1);
        let which = match yes.filter(|_| several) {
            Some((at, nth)) => self.answer_of(key, at, nth),
            None => "reply".to_owned(),
        };
        let mut text = joined(&format!("Your {which} to {whom}"), end);
        // Nobody is told to ask a contact who is gone.
        if active {
            let named = whom != NAMELESS;
            let them = if named { whom } else { "them" };
            let needs = match named {
                true => format!("  If {whom} still needs it,"),
                false => "  If they still need it,".to_owned(),
            };
            text.push('\n');
            text.push_str(&match again {
                true => joined(&needs, &format!("ask {them} to send the question again.")),
                false => format!("  If it matters, ask {them}."),
            });
        }
        self.say(text);
    }

    /// Whether another reply to who is called so is saved and not confirmed.
    fn others_saved(&self, key: &ItemKey) -> bool {
        let whom = self.whom(&key.pairing_id);
        let mut saved = self.saved.keys();
        saved.any(|k| k != key && self.whom(&k.pairing_id) == whom)
    }

    /// Says, once for each, which approved replies are saved and not confirmed by the relay,
    /// when their time for it is up. `closing`: now, and nothing of what an open inbox can do.
    fn tell_saved(&mut self, closing: bool) {
        let now = tokio::time::Instant::now();
        let due = |s: &Saved| !s.told && (closing || s.due <= now);
        let mut keys: Vec<ItemKey> = Vec::new();
        for (key, saved) in &mut self.saved {
            if due(saved) {
                saved.told = true;
                keys.push(key.clone());
            }
        }
        // In the order of the yeses.
        keys.sort_by_key(|key| (self.saved[key].at, self.saved[key].nth));
        for key in keys {
            // The prompt no longer waits for it.
            self.reviewed.remove(&key);
            let saved = &self.saved[&key];
            let which = if saved.nth > 1 || self.others_saved(&key) {
                self.answer_of(&key, saved.at, saved.nth)
            } else {
                "answer".to_owned()
            };
            let first = if self.earlier.contains(&key) && !closing {
                let which = self.answer_of(&key, saved.at, saved.nth);
                let whom = self.whom(&key.pairing_id);
                format!("Your {which} to {whom} is still waiting.")
            } else {
                format!("Your {which} to {} is saved.", self.whom(&key.pairing_id))
            };
            let first = joined(&first, "The relay has not confirmed it yet.");
            if closing {
                self.say(first);
                continue;
            }
            let until = local_until(saved.until, OffsetDateTime::now_utc());
            let until = format!("until {until}.");
            let tries = joined("  Your inbox can keep trying while it is open,", &until);
            self.say(format!("{first}\n{tries}"));
        }
    }

    /// Says, once for each, which questions the relay has now after all.
    fn tell_asks_relayed(&mut self) {
        let mut has: Vec<(OffsetDateTime, String, String)> = Vec::new();
        self.asks_saved.retain(|id, ask| {
            if ask.relayed {
                has.push((ask.at, ask.pairing_id.clone(), id.clone()));
            }
            !ask.relayed
        });
        // In the order they were asked.
        has.sort();
        for (_, pairing_id, id) in has {
            let question = self.question_to(&pairing_id, &id);
            self.say(wrapped(&format!("* The relay has your {question} now.")));
        }
    }

    /// Says, once for each, which questions are saved and not confirmed by the relay, when their
    /// time for it is up.
    fn tell_asks_saved(&mut self) {
        let now = tokio::time::Instant::now();
        let mut due: Vec<(OffsetDateTime, OffsetDateTime, String, String)> = Vec::new();
        for (id, ask) in &mut self.asks_saved {
            if !ask.told && ask.due <= now {
                ask.told = true;
                due.push((ask.at, ask.until, ask.pairing_id.clone(), id.clone()));
            }
        }
        // In the order they were asked.
        due.sort();
        for (_, until, pairing_id, id) in due {
            let first = wrapped(&format!(
                "* Your {} is saved.",
                self.question_to(&pairing_id, &id)
            ));
            let until = format!("until {}.", local_until(until, OffsetDateTime::now_utc()));
            let tries = joined("  Your inbox can keep trying while it is open,", &until);
            self.say(format!(
                "{first}\n  The relay has not confirmed it yet.\n{tries}"
            ));
        }
    }

    /// `question to ana "When is …?"`; by its time if its words are not kept.
    fn question_to(&self, pairing_id: &str, request_id: &str) -> String {
        let whom = self.whom(pairing_id);
        match self.question_words(request_id) {
            Some(words) if words.starts_with('"') => format!("question to {whom} {words}"),
            Some(time) => format!("question {time} to {whom}"),
            None => format!("question to {whom}"),
        }
    }

    /// Says, once for each, which questions and approved replies the relay has not taken
    /// yet. What is settled is no longer among them, whatever became of it.
    fn tell_unconfirmed(&mut self) {
        const RETRY: &str = "\n  Keep this inbox open. It can retry while the question is open.";
        let due = |item: &mut OnTheWay| {
            let due = !item.told && item.since.elapsed() >= UNCONFIRMED_AFTER;
            item.told |= due;
            due.then(|| item.pairing_id.clone())
        };
        let questions: Vec<String> = self.asks_pending.values_mut().filter_map(due).collect();
        let replies: Vec<String> = self.approved.values_mut().filter_map(due).collect();
        for pairing_id in questions {
            let who = self.who(&pairing_id);
            self.say(format!(
                "{}{RETRY}\n  If you ask again, {who} may get it twice.",
                unconfirmed("* ", "question", &who, 1)
            ));
        }
        for pairing_id in replies {
            let who = self.who(&pairing_id);
            self.say(format!("{}{RETRY}", unconfirmed("* ", "reply", &who, 1)));
        }
    }

    /// What `quit` could lose without a word: questions, and replies approved here that are
    /// still on the desk (`held`), one statement for each contact and kind.
    fn unconfirmed_at_quit(&self, held: &[crate::release::HeldSummary]) -> Vec<String> {
        let questions = self.asks_pending.values().map(|item| &item.pairing_id);
        let replies = held
            .iter()
            .filter(|h| h.decided && self.approved.contains_key(&h.key))
            .map(|h| &h.key.pairing_id);
        let mut said = Vec::new();
        for (what, plural, of) in [
            ("question", "questions", questions.collect::<Vec<_>>()),
            ("reply", "replies", replies.collect()),
        ] {
            let mut counts = std::collections::BTreeMap::<&String, usize>::new();
            for pairing_id in of {
                *counts.entry(pairing_id).or_default() += 1;
            }
            for (pairing_id, count) in counts {
                let (it, item) = match count {
                    1 => ("it", format!("a {what}")),
                    _ => ("they", plural.to_owned()),
                };
                said.push(format!(
                    "{}\n  If you quit now, {it} may be lost.\n  Quitting cannot recall {item} already sent.",
                    unconfirmed("", what, &self.who(pairing_id), count)
                ));
            }
        }
        said
    }

    /// The owner's own questions that can still be answered, in one statement: an answer that
    /// comes while the inbox is closed is not shown later. Those of [`Self::unconfirmed_at_quit`]
    /// are left out: that they may be lost is said there.
    fn open_at_quit(&self, open: &[(String, String)]) -> Option<String> {
        let open: Vec<_> = open
            .iter()
            .filter(|(_, request_id)| !self.asks_pending.contains_key(request_id))
            .collect();
        // Each contact once, by its name; those without one are only counted.
        let mut whos: Vec<String> = Vec::new();
        let mut nameless = std::collections::BTreeSet::new();
        for (pairing_id, _) in &open {
            match self.whom(pairing_id) {
                NAMELESS => drop(nameless.insert(pairing_id)),
                name if whos.iter().any(|who| who == name) => {}
                name => whos.push(name.to_owned()),
            }
        }
        match (whos.is_empty(), nameless.len()) {
            (_, 0) => {}
            (true, 1) => whos.push(NAMELESS.to_owned()),
            (true, n) => whos.push(format!("{n} contacts")),
            (false, 1) => whos.push("another contact".to_owned()),
            (false, n) => whos.push(format!("{n} other contacts")),
        }
        let (last, rest) = whos.split_last()?;
        let whom = match rest {
            [] => last.clone(),
            rest => format!("{} and {last}", rest.join(", ")),
        };
        let (what, answer, it) = match open.len() {
            1 => ("a question that is".to_owned(), "the answer", "it"),
            n => (format!("{n} questions that are"), "the answers", "them"),
        };
        let mut first = "You asked".to_owned();
        let mut width = first.len();
        for word in format!("{whom} {what} still open.").split(' ') {
            let long = word.chars().count();
            let (between, new) = match width + 1 + long {
                fits if fits <= 80 => (" ", fits),
                _ => ("\n  ", 2 + long),
            };
            first.push_str(between);
            first.push_str(word);
            width = new;
        }
        Some(format!(
            "{first}\n  If you quit now, you will not see {answer}.\n  To get {it}, you would have to ask again."
        ))
    }

    /// Whether the prompt waits now: a result line is on its way and its time is not up.
    fn holding_prompt(&mut self) -> bool {
        let pending = !self.reviewed.is_empty() || !self.asks_pending.is_empty();
        match self.hold_prompt_until {
            Some(until) if pending && tokio::time::Instant::now() < until => true,
            _ => {
                self.hold_prompt_until = None;
                false
            }
        }
    }

    /// Stops the loop when `stop` fires or its sender is dropped. Nothing is asked, as `quit`
    /// may do.
    pub fn with_stop(mut self, stop: tokio::sync::oneshot::Receiver<()>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// See [`run_on_own_terminal_and_finish`].
    pub fn with_first_stop(mut self, first: FirstStop) -> Self {
        self.first_stop = Some(first);
        self
    }

    /// The session was stopped from outside. This is kept until the loop has it: whoever waits
    /// for the next command may go away meanwhile.
    fn stops(&mut self, by: StoppedBy) {
        self.stop = None;
        self.stopping = by != StoppedBy::EndOfInput;
        let first = self.first_stop.as_ref().map(|first| first.note(by));
        self.stopped = first.map(|(at, by)| (at.into(), by));
        if self.own_terminal && matches!(self.stopped, Some((_, StoppedBy::Interrupt))) {
            self.prompted.after_ctrl_c(&mut self.out);
        }
    }

    /// What a share command did, in the words of [`crate::share::words`].
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn shared(&mut self, done: crate::share::acts::Done) {
        use crate::share::acts::{Act, Done};
        use crate::share::{asked, attempt::Done as Mine};
        if matches!(done, Done::Told) {
            // Nothing to say, and whatever is being asked goes on.
            return;
        }
        if let Done::Still(still) = done {
            // What came is still there, and nothing was typed since: the one ring for it.
            if still && self.bell.ring(tokio::time::Instant::now()) {
                self.ring();
            }
            return;
        }
        if let Some(back) = self.put_back.take() {
            return self.say_put_back(back, &done);
        }
        let done = match done {
            Done::Question(done) => return self.question_done(done),
            Done::Mine(mine) if matches!(*mine, Mine::Ask(asked::Done::Told)) => return,
            done => done,
        };
        if let Some(back) = self.instead.take() {
            return self.stopped_instead(back, done);
        }
        self.adding = false;
        // Ends the owner does not know of. They count as told only when they reached the
        // terminal.
        let ended: Vec<_> = match &done {
            Done::List { ended, .. } => {
                let shown = ended.iter().filter_map(|r| r.notice());
                shown.collect()
            }
            Done::Altered { row, .. } => {
                vec![crate::share::record::Seen::End(
                    row.revision.clone(),
                    crate::share::record::End::Altered,
                )]
            }
            _ => Vec::new(),
        };
        let told = Command::Share(Box::new(Act::Told(ended.clone())));
        match (self.sharing.take(), done) {
            (
                Some(Sharing::Begin(folder)),
                Done::List {
                    live,
                    unused,
                    from,
                    contacts,
                    mine,
                    ended: over,
                },
            ) => {
                // Said and saved before anything new: a new share for the same person takes
                // the place of the ended one, and saving removes every copy no share needs,
                // which one made for this share would be until its yes. Then it begins again.
                if !over.is_empty() {
                    if self.said(crate::share::words::ended_lines(&over).trim_end()) {
                        self.sharing = Some(Sharing::Begin(folder));
                        self.pending.push_back(told);
                        self.pending.push_back(Command::Share(Box::new(Act::List)));
                    }
                    return;
                }
                let known = ShareKnown {
                    live,
                    mine,
                    guests: unused.0,
                    from,
                    account: self.share_name.clone(),
                    contacts,
                    folder: folder.to_string_lossy().into_owned(),
                };
                let Some((inbox, _)) = &self.share_from else {
                    return;
                };
                let until = OffsetDateTime::now_utc()
                    + time::Duration::days(crate::share::record::SHARE_DAYS);
                let own = self.own_terminal;
                let (talk, next) =
                    crate::share::talk::Talk::begin(&folder, inbox, until, &known, own);
                if let Some(talk) = talk {
                    self.sharing = Some(Sharing::Talk(Box::new(talk), known));
                }
                self.share_next(next);
            }
            (Some(Sharing::Commit { revision, digest }), Done::Link { row, link, .. }) => {
                let opened = self
                    .share_from
                    .as_ref()
                    .map(|(inbox, _)| crate::share::copy::open(inbox, &revision, &digest));
                let snapshot = match opened {
                    Some(Ok(snapshot)) => snapshot,
                    // If it can't be read now, that is found again, or there is no example.
                    other => {
                        let changed = !matches!(other, Some(Err(e)) if e.unread());
                        let next = self.may_show(Message::of(row, link), changed);
                        self.pending.push_back(next);
                        return;
                    }
                };
                self.say(format!(
                    "Your yes is saved. The link for {} is ready.",
                    row.whom
                ));
                let (choosing, text) = crate::share::message::Choosing::start(snapshot, &row.whom);
                self.sharing = Some(Sharing::Example(Box::new(choosing), row, link));
                self.share_ask(text, false);
            }
            (
                _,
                Done::Link {
                    row,
                    link,
                    again,
                    left,
                },
            ) => {
                let before = crate::share::words::replaced(&row, again, left);
                let message = Message {
                    before,
                    ..Message::of(row, link)
                };
                let next = self.may_show(message, false);
                self.pending.push_back(next);
            }
            (Some(Sharing::Message(message)), Done::Ready) => {
                let (link, ends) = (&message.link, message.row.until);
                let text = crate::share::message::message(link, ends, message.example.as_ref());
                let text = crate::share::words::to_send(&message.row, &text);
                self.say(message.before + text.as_str());
                self.offer_bell();
            }
            (_, Done::Look(asked, look)) => self.digits_screen(asked, look, false),
            (_, Done::Mine(done)) => self.link_used(*done),
            (Some(Sharing::Digits(_, asked)), Done::Unsure(shown)) => {
                self.sharing = Some(Sharing::Digits(shown, asked));
                self.share_ask(crate::share::digits::unsure(), false);
            }
            (Some(Sharing::Digits(shown, _)), Done::Entered(asked, entered)) => {
                self.digits_entered(shown, asked, entered);
            }
            (_, done) => {
                let shown = self.said(crate::share::words::done(&done));
                if shown && !ended.is_empty() {
                    self.pending.push_back(told);
                }
            }
        }
    }

    /// How the window calls this question from now on: a number is never given twice.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn number(&mut self, key: &crate::share::opened::Key) -> usize {
        let at = self.numbered.iter().position(|k| k == key);
        at.map_or_else(
            || {
                self.numbered.push(key.clone());
                self.numbered.len()
            },
            |at| at + 1,
        )
    }

    /// The questions that wait, one of them, or what became of an answer.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn question_done(&mut self, done: crate::share::opened::Done) {
        use crate::share::{back, opened, opened::Done, record, reply::Reply};
        let now = OffsetDateTime::now_utc();
        match done {
            // Whatever is being asked goes on.
            Done::List {
                waits,
                opening,
                all,
            } => {
                for w in &waits {
                    self.number(&w.key);
                }
                let of = |key: &opened::Key| self.numbered.iter().position(|k| k == key);
                if !opening {
                    let number = |key: &opened::Key| of(key).map_or(0, |at| at + 1);
                    let text = opened::list(&waits, all, now, number);
                    self.say(text);
                } else if !waits.is_empty() {
                    self.say(opened::some_wait(waits.len()));
                }
            }
            Done::Told => {}
            Done::Back(mut all) => {
                if all.len() == 1 {
                    self.ask_back(all.remove(0));
                } else {
                    let text = back::which(&all);
                    self.sharing = Some(Sharing::BackWhich(all));
                    self.share_ask(text, false);
                }
            }
            Done::NotBack(why, project, whom) => {
                self.sharing = None;
                self.say(back::not(why, &project, whom.as_deref()));
            }
            Done::Stays(Ok(())) => self.say(back::STILL),
            Done::Stays(Err(why)) => self.say(back::not_this(why)),
            Done::NotThis(why) => {
                self.sharing = None;
                self.say(back::not_this(why));
            }
            Done::TakenBack(taken) => {
                self.sharing = None;
                let number = self.number(&taken.key);
                self.say(back::taken(&taken, number, now));
            }
            Done::Opened(_) | Done::Again(..) => {
                let (opened, again) = match done {
                    Done::Opened(opened) => (opened, None),
                    Done::Again(opened, says) => (opened, Some(says)),
                    _ => return,
                };
                let files = opened.copy.len();
                let opened::Opened {
                    key,
                    about,
                    question,
                    copy,
                    bound,
                    ends,
                } = *opened;
                let connect_by = about.connecting.map(|times| times.connect);
                let (reply, next) = match again {
                    None => Reply::start(about, question, copy),
                    Some(says) => {
                        let whom = about.whom.clone();
                        self.say(match connect_by {
                            None => format!("{whom} is connected by now. Nothing was saved."),
                            Some(_) => {
                                "The time to connect is another by now. Nothing was saved.".into()
                            }
                        });
                        Reply::again(about, question, copy, says)
                    }
                };
                let replying = Replying {
                    connect_by,
                    reply,
                    key,
                    bound,
                    ends,
                    files,
                };
                let next = self.reply_next(Box::new(replying), next);
                self.pending.extend(next);
            }
            Done::Gone { answered } => {
                self.sharing = None;
                self.say(opened::gone(answered));
            }
            // Followed by what became of it, always.
            Done::Taken { .. } => self.sharing = None,
            Done::Unread(row, key) => {
                self.sharing = None;
                let number = self.number(&key);
                self.say(opened::unread(&row, number));
            }
            Done::Altered(row) => {
                self.sharing = None;
                let text = opened::altered(&row);
                self.end_said(&row, record::End::Altered, text);
            }
            Done::Said(said) => {
                self.sharing = None;
                let text = opened::after(&said, &local_hh_mm(now), now);
                self.answer_said(&said, text);
            }
        }
    }

    /// Shows the one answer that would be taken back. Only what is typed after that is the yes.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ask_back(&mut self, back: crate::share::back::Back) {
        let text = crate::share::back::ask(&back);
        self.sharing = Some(Sharing::Back(Box::new(back)));
        self.share_ask(text, true);
    }

    /// Says what became of an answer. That it never left is recorded as seen only when it reached
    /// the terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn answer_said(&mut self, said: &crate::share::opened::Said, text: String) {
        use crate::share::{acts::Act, decided::Became, opened};
        let shown = match said.row.ended {
            Some(why) => self.end_said(&said.row, why, text),
            None => self.said(text),
        };
        if shown && said.became == Became::Withdrawn {
            let seen = Act::Question(opened::Act::GivenUp {
                share: said.share.clone(),
                answer: said.answer.clone(),
            });
            self.pending.push_back(Command::Share(Box::new(seen)));
        }
    }

    /// Says text that tells how this share ended. That counts only when it reached the terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn end_said(
        &mut self,
        row: &crate::share::acts::Row,
        why: crate::share::record::End,
        text: String,
    ) -> bool {
        use crate::share::{
            acts::Act,
            record::{End, Seen},
        };
        let shown = self.said(text);
        if shown && why == End::Altered {
            let told = Act::Told(vec![Seen::End(row.revision.clone(), why)]);
            self.pending.push_back(Command::Share(Box::new(told)));
        }
        shown
    }

    /// What comes after a line of a question to a project.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn asks_next(
        &mut self,
        asks: Box<crate::share::asked::Asks>,
        next: crate::share::asked::Next,
    ) -> Option<Command> {
        use crate::share::asked::{Act, Next};
        match next {
            Next::Ask { text, fresh } => {
                self.sharing = Some(Sharing::Asking(asks));
                self.share_ask(text, fresh);
                None
            }
            Next::Stop(text) => {
                self.say(text);
                None
            }
            Next::Send { id, question } => Some(asked_act(Act::Send { id, question })),
        }
    }

    /// What came of a command: said on the terminal, or to the machine that asked.
    fn came_of(&mut self, outcome: Outcome) {
        // An approval that was recorded is on its way from now on, until it is settled. What
        // failed leaves an earlier approval, and its time, as they were.
        match (self.changing.take(), &outcome) {
            (Some((key, Change::Approve)), Outcome::Decided) => {
                if !self.approved.contains_key(&key) {
                    let mut item = OnTheWay::now(&key.pairing_id);
                    item.nth = self.nth_yes(&key, item.at);
                    self.approved.insert(key, item);
                }
            }
            (Some((key, Change::Decline)), Outcome::Decided)
            | (Some((key, Change::Edit)), Outcome::Edited { .. }) => {
                self.approved.remove(&key);
            }
            _ => {}
        }
        // A `review` decision that was recorded: nothing is said until it is settled
        // ([`Terminal::settled`]), which says what became of it.
        if let Some(key) = self.deciding.take() {
            if matches!(outcome, Outcome::Decided) {
                self.reviewed.insert(key);
                self.hold_prompt();
                return;
            }
        }
        // An answer to a machine-input command goes back to the machine output only.
        self.writing_to_machine = std::mem::take(&mut self.reply_to_machine);
        if self.writing_to_machine && self.machine_json {
            self.answer_json(outcome);
        } else {
            self.answer_now(outcome);
        }
        self.writing_to_machine = false;
        self.close_machine_if_failed();
    }

    /// What came of asking a project.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn asked_done(&mut self, done: crate::share::asked::Done) {
        use crate::share::asked::{self, Asks, Done};
        let now = OffsetDateTime::now_utc();
        let before = self.ask_line.take();
        let line_of = |words: &[String]| {
            let same = |line: &String| line.split_whitespace().eq(words.iter());
            before.filter(same).unwrap_or_else(|| words.join(" "))
        };
        match done {
            Done::Ask(line, typed) => {
                let words: Vec<String> = typed.split_whitespace().map(str::to_owned).collect();
                let typed = line_of(&words);
                let (asks, next) = Asks::start(line, &typed, now);
                let next = self.asks_next(Box::new(asks), next);
                self.pending.extend(next);
            }
            Done::Not { line, why, typed } => self.say(asked::not(&line, why, typed, now)),
            Done::Which(lines) => self.say(asked::which(&lines)),
            Done::Both(word, lines) => self.say(asked::both(&word, &lines)),
            Done::Person(pairing_id, rest) => {
                let line = line_of(&rest);
                let next = self.ask_person(pairing_id, &typed(&line));
                self.pending.extend(next);
            }
            Done::Waits(line) => self.say(asked::waits(&line)),
            Done::Unknown(word) => self.say(format!(
                "No contact or project is called {}. Nothing was asked.\nTo see yours:  \
                 contacts  or  links",
                inert(&word)
            )),
            Done::Gone => self.say("That connection has ended.\nTo see yours:  links"),
            Done::Sent(tells) => self.tell(&tells, None, ""),
            Done::Told => {}
        }
    }

    /// Says how a question stands. What is over is forgotten once it reached the terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn tell(&mut self, tells: &crate::share::asked::Tells, place: Option<usize>, mark: &str) {
        use crate::share::{asked, asking::Stands};
        let text = asked::tells_which(tells, place, OffsetDateTime::now_utc());
        let goes_on = matches!(
            tells.what,
            Stands::Ready | Stands::Handed | Stands::Sent | Stands::Unknown
        );
        if self.said(format!("{mark}{text}")) && !goes_on {
            self.pending.push_back(asked_act(asked::Act::Shown {
                id: tells.id.clone(),
                question: tells.question.clone(),
                what: tells.what,
            }));
        }
    }

    /// What comes after a line about an open question.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn reply_next(
        &mut self,
        replying: Box<Replying>,
        next: crate::share::reply::Next,
    ) -> Option<Command> {
        use crate::share::{acts::Act, opened, reply::Next};
        let act = match next {
            Next::Ask(text) => {
                self.sharing = Some(Sharing::Reply(replying));
                self.share_ask(text, false);
                return None;
            }
            Next::Confirm(text) => {
                self.sharing = Some(Sharing::Reply(replying));
                self.share_ask(text, true);
                return None;
            }
            Next::Later => {
                let number = self.number(&replying.key);
                let now = OffsetDateTime::now_utc();
                self.say(opened::later(number, replying.ends, now));
                return None;
            }
            Next::Unread => opened::Act::Unread(replying.key),
            Next::Changed => opened::Act::Changed {
                share: replying.key.share,
                revision: replying.bound.revision,
            },
            Next::Said(says) => opened::Act::Say(Box::new(opened::Yes {
                key: replying.key,
                connect_by: replying.connect_by,
                says,
                bound: replying.bound,
                files: replying.files,
            })),
        };
        Some(Command::Share(Box::new(Act::Question(act))))
    }

    /// What came of an act on a link that was sent to this inbox.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_used(&mut self, done: crate::share::attempt::Done) {
        use crate::share::attempt::Done;
        use crate::share::using::{self, Account, Beside, Using};
        match done {
            Done::Fits {
                link,
                account,
                contact,
                taken,
                ends,
            } => {
                let beside = contact.map(|name| Beside {
                    name,
                    projects: taken,
                    ends,
                });
                let (using, text) = Using::start(*link, Account::Kept(account), beside);
                self.sharing = Some(Sharing::Using(Box::new(using)));
                self.share_ask(text, true);
            }
            Done::Unfit(link, why) => self.say(using::unfit(&link, &why)),
            Done::Used(line) => {
                let text = using::to_send(&line).unwrap_or_else(|| using::unsent(&line));
                self.say(text);
                self.offer_bell();
            }
            // Its news says why, once.
            Done::Over => {}
            Done::Leaving(line) => {
                let text = using::leaving(&line);
                self.sharing = Some(Sharing::Leaving(line.id));
                self.share_ask(text, true);
            }
            Done::Left(line) => self.say(using::left(&line)),
            Done::Ask(done) => self.asked_done(done),
            Done::None => {
                self.say("There is no such connection. Nothing was ended.\nTo see them:  links")
            }
        }
    }

    /// The question for the digits, or why there is none. `moved`: the place changed while
    /// the owner was typing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn digits_screen(
        &mut self,
        asked: Box<crate::share::acts::Asked>,
        look: crate::share::record::Look,
        moved: bool,
    ) {
        use crate::share::{digits, record::Look};
        match look {
            Look::Digits(shown) => {
                let text = if moved {
                    digits::moved(&shown, &asked.has)
                } else {
                    let soon = local_exact(shown.ends, OffsetDateTime::now_utc());
                    digits::question(&shown, &asked.has, &soon)
                };
                self.sharing = Some(Sharing::Digits(Box::new(shown), asked));
                // What was typed before this stood there is no answer to it.
                self.share_ask(text, true);
            }
            Look::Misfit { why, .. } => {
                let text = digits::misfit(about(&asked.row), &why, &asked.has);
                self.link_over(&asked.row, text);
            }
            Look::Late => self.link_over(&asked.row, digits::late(about(&asked.row))),
            Look::Nothing => {
                let row = &asked.row;
                self.say(digits::none(&row.project, &row.whom, row.link));
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn digits_entered(
        &mut self,
        shown: Box<crate::share::record::Shown>,
        asked: Box<crate::share::acts::Asked>,
        entered: crate::share::record::Entered,
    ) {
        use crate::share::{acts::Done, digits, record::End, record::Entered};
        match entered {
            Entered::Matched { question, .. } => {
                self.say(digits::matched(&shown));
                // The one that came with the request can be answered while they are connected.
                if let Some(question) = question {
                    let key = crate::share::opened::Key {
                        share: shown.share.clone(),
                        question: question.id().to_owned(),
                    };
                    self.number(&key);
                    self.sharing = Some(Sharing::First(key, question.until()));
                    let name = &shown.place.name;
                    self.share_ask(
                        format!(
                            "{name} asked a question with the request. Look at it now?\n[Return = \
                             yes / l = later]"
                        ),
                        true,
                    );
                }
            }
            Entered::Wrong { left } => {
                let text = digits::wrong(&shown, left);
                self.sharing = Some(Sharing::Digits(shown, asked));
                self.share_ask(text, false);
            }
            Entered::Last => self.link_over(&asked.row, digits::last(about(&asked.row))),
            Entered::Gone => self.link_over(&asked.row, digits::gone(about(&asked.row))),
            Entered::Moved(look) => self.digits_screen(asked, look, true),
            Entered::Unread => {
                let now = OffsetDateTime::now_utc();
                let text = crate::share::words::unread_digits(&asked.row, shown.ends, now);
                self.say(text);
            }
            Entered::Altered => {
                let ended = vec![crate::share::record::Seen::End(
                    asked.row.revision.clone(),
                    End::Altered,
                )];
                let row = asked.row;
                let altered = Done::Altered { row, made: true };
                if self.said(crate::share::words::done(&altered)) {
                    let told = crate::share::acts::Act::Told(ended);
                    self.pending.push_back(Command::Share(Box::new(told)));
                }
            }
        }
    }

    /// Says why a link is over. It counts as told only when it reached the terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_over(&mut self, row: &crate::share::acts::Row, text: String) {
        if self.said(text) {
            let told = crate::share::acts::Act::Told(row.notice().into_iter().collect());
            self.pending.push_back(Command::Share(Box::new(told)));
        }
    }

    /// Shows a question of `share`. `fresh`: it is a yes or no, so what was typed before
    /// it was written in full is discarded and is no answer to it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn share_ask(&mut self, text: String, fresh: bool) {
        let shown = self.said(text.trim_end_matches([' ', '\n']));
        if fresh && !self.paste_terminal.is_none_or(discarded_waiting_input) {
            self.input_unusable = true;
            self.sharing = None;
            self.say("Nothing was done: this terminal's input could not be cleared.");
            return;
        }
        if shown {
            self.waiting = Some(Waiting::Share);
        } else {
            self.sharing = None;
        }
    }

    /// Asks whether the message may be shown: the last thing before it is. `changed`: the
    /// copy was found changed, so it may not, and the share ends.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn may_show(&mut self, message: Message, changed: bool) -> Command {
        let act = crate::share::acts::Act::Ready {
            revision: message.row.revision.clone(),
            link: message.link.id().to_owned(),
            changed,
        };
        self.sharing = Some(Sharing::Message(Box::new(message)));
        Command::Share(Box::new(act))
    }

    /// What comes after an answer of the first part; a yes becomes the command.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn share_next(&mut self, next: crate::share::talk::Next) -> Option<Command> {
        use crate::share::talk::Next;
        match next {
            Next::Ask(text) => self.share_ask(text, false),
            Next::Confirm(text) => self.share_ask(text, true),
            Next::Over(text) => {
                self.sharing = None;
                self.say(text);
            }
            Next::Agreed(agreed) => {
                let (_, relay) = self.share_from.clone()?;
                // The person the screen named, and nobody who has the name by now.
                let bound = match &self.sharing {
                    Some(Sharing::Talk(_, known)) if agreed.connected => {
                        let contact = known.contact(&agreed.whom);
                        contact.map(|c| Box::new(crate::share::record::Bound::to(c)))
                    }
                    _ => None,
                };
                self.sharing = Some(Sharing::Commit {
                    revision: agreed.revision.clone(),
                    digest: agreed.digest.clone(),
                });
                return Some(Command::Share(Box::new(crate::share::acts::Act::Share {
                    agreed,
                    bound,
                    relay,
                })));
            }
        }
        None
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn share_answer(&mut self, line: &str) -> Option<Command> {
        use crate::share::message::Next;
        match self.sharing.take() {
            Some(Sharing::Talk(mut talk, known)) => {
                let next = talk.answer(line, &known);
                self.sharing = Some(Sharing::Talk(talk, known));
                return self.share_next(next);
            }
            Some(Sharing::Example(mut choosing, row, link)) => {
                let (text, fresh) = match choosing.answer(line) {
                    Next::Done(example) => {
                        let message = Message {
                            example,
                            ..Message::of(row, link)
                        };
                        return Some(self.may_show(message, false));
                    }
                    Next::Changed => {
                        return Some(self.may_show(Message::of(row, link), true));
                    }
                    Next::Ask(text) => (text, false),
                    Next::Confirm(text) => (text, true),
                };
                self.sharing = Some(Sharing::Example(choosing, row, link));
                self.share_ask(text, fresh);
            }
            Some(Sharing::Using(mut using)) => {
                use crate::share::{attempt, using::Next};
                let (text, fresh) = match using.answer(line, OffsetDateTime::now_utc()) {
                    Next::Ask { text, fresh } => (text, fresh),
                    Next::Known => (using.question(), false),
                    Next::Stop(text) => {
                        self.say(text);
                        return None;
                    }
                    Next::Use {
                        link,
                        called,
                        question,
                    } => {
                        let (_, relay) = self.share_from.clone()?;
                        let act = attempt::Act::Use {
                            link,
                            relay,
                            called,
                            question,
                        };
                        return Some(Command::Share(Box::new(crate::share::acts::Act::Mine(act))));
                    }
                };
                self.sharing = Some(Sharing::Using(using));
                self.share_ask(text, fresh);
            }
            Some(Sharing::Leaving(id)) => {
                if matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES") {
                    let act = crate::share::attempt::Act::Leave(id);
                    return Some(Command::Share(Box::new(crate::share::acts::Act::Mine(act))));
                }
                self.say("Kept. Nothing was ended.");
            }
            Some(Sharing::First(key, ends)) => {
                if matches!(line.trim(), "" | "y" | "Y" | "yes") {
                    let open = crate::share::opened::Act::Open(key);
                    let open = crate::share::acts::Act::Question(open);
                    return Some(Command::Share(Box::new(open)));
                }
                let (number, now) = (self.number(&key), OffsetDateTime::now_utc());
                self.say(crate::share::opened::later(number, ends, now));
            }
            // None was looked at yet: the stop says what it did, and nothing is said of any.
            Some(Sharing::BackWhich(_)) if line.split_whitespace().next() == Some("stop") => {
                let words: Vec<&str> = line.split_whitespace().collect();
                return self.share_command(line.trim(), &words);
            }
            Some(Sharing::Back(back)) if line.split_whitespace().next() == Some("stop") => {
                let back = PutBack {
                    project: back.project.clone(),
                    whom: back.whom.clone(),
                    question: None,
                    searches: false,
                    saves: false,
                    answer: Some(back),
                    typed: Default::default(),
                    then: None,
                };
                return self.stop_instead(line, back);
            }
            Some(Sharing::BackWhich(mut all)) => {
                let at = line.trim().parse::<usize>().ok();
                match at.filter(|n| (1..=all.len()).contains(n)) {
                    Some(n) => self.ask_back(all.swap_remove(n - 1)),
                    None => self.say("Kept. Nothing was changed."),
                }
            }
            Some(Sharing::Back(back)) => {
                if matches!(line.trim(), "y" | "Y") {
                    let take = crate::share::opened::Act::TakeBack(back);
                    let take = crate::share::acts::Act::Question(take);
                    return Some(Command::Share(Box::new(take)));
                }
                let stay = crate::share::opened::Act::Stays(back);
                let stay = crate::share::acts::Act::Question(stay);
                return Some(Command::Share(Box::new(stay)));
            }
            Some(Sharing::Asking(mut asks)) => {
                let next = asks.answer(line, OffsetDateTime::now_utc());
                return self.asks_next(asks, next);
            }
            Some(Sharing::Reply(replying)) if replying.reply.stops(line) => {
                let about = replying.reply.about();
                let back = PutBack {
                    project: about.project.clone(),
                    whom: about.whom.clone(),
                    searches: replying.reply.searches(),
                    saves: replying.reply.saves(),
                    question: Some(replying.key.clone()),
                    answer: None,
                    typed: Default::default(),
                    then: None,
                };
                return self.stop_instead(line, back);
            }
            Some(Sharing::Digits(_, asked)) if line.split_whitespace().next() == Some("stop") => {
                let about = about(&asked.row);
                let back = PutBack {
                    project: about.project.to_owned(),
                    whom: about.typed.to_owned(),
                    searches: false,
                    saves: false,
                    question: None,
                    answer: None,
                    typed: Default::default(),
                    then: None,
                };
                return self.stop_instead(line, back);
            }
            Some(Sharing::Reply(mut replying)) => {
                let next = replying.reply.line(line);
                return self.reply_next(replying, next);
            }
            Some(Sharing::Digits(shown, asked)) => {
                use crate::share::{connect::Digits, digits};
                let line = line.trim();
                if line.is_empty() {
                    self.say(digits::later(about(&asked.row)));
                    return None;
                }
                let typed = Digits::read(line);
                self.sharing = Some(Sharing::Digits(shown.clone(), asked));
                match typed {
                    Some(typed) => {
                        let act = crate::share::acts::Act::Enter { shown, typed };
                        return Some(Command::Share(Box::new(act)));
                    }
                    None => self.share_ask(digits::not_digits().to_owned(), false),
                }
            }
            _ => {}
        }
        None
    }

    /// `add invitations` and `connect`: asks for the block or the link and starts reading it
    /// from the terminal.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ask_secret(&mut self, wanted: Wanted, relay: &crate::relay::Origin) {
        let (command, end) = match wanted {
            Wanted::Invitations => ("add invitations", "Nothing was added."),
            Wanted::Link => ("connect", "Nothing was used."),
        };
        let Some(fd) = self.paste_terminal else {
            self.say(format!("{command} needs this inbox's own terminal. {end}"));
            return;
        };
        let mut terminal = match PasteTerminal::open(Some(fd)) {
            Ok(terminal) => terminal,
            Err(Failure(why, ..)) => {
                self.say(format!("{why}.\n{end}"));
                return;
            }
        };
        let asked = match wanted {
            Wanted::Invitations => crate::share::invitations::ask(relay),
            Wanted::Link => crate::share::using::ASK.to_owned(),
        };
        if !self.said(asked) {
            return;
        }
        let development = !relay.https;
        self.pairing_cancel = terminal.canceller();
        let task = tokio::task::spawn_blocking(move || {
            let read = terminal.framed(true, |pasted| match wanted {
                Wanted::Invitations => {
                    crate::share::invitations::Batch::read(pasted).map(Pasted::Invitations)
                }
                Wanted::Link => crate::share::using::read(pasted, development)
                    .map(|link| Pasted::Link(Box::new(link)))
                    .ok_or_else(|| "it is no link".to_owned()),
            });
            (terminal, read)
        });
        self.pairing = Some(PairStep::Secret(wanted, task));
    }

    /// Waits for that paste, or for the session's stop.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn secret_read(&mut self) -> Option<Command> {
        let Some(PairStep::Secret(wanted, task)) = &mut self.pairing else {
            return None;
        };
        let (end, not_whole) = match wanted {
            Wanted::Invitations => ("Nothing was added.", crate::share::invitations::NOT_WHOLE),
            Wanted::Link => ("Nothing was used.", crate::share::using::NOT_WHOLE),
        };
        let stop = &mut self.stop;
        let read = tokio::select! {
            biased;
            () = stopped(stop) => None,
            read = task => Some(read),
        };
        let Some(read) = read else {
            self.stops(StoppedBy::Terminate);
            return self.stop_now().await;
        };
        self.pairing = None;
        self.pairing_cancel = None;
        self.bell.typed();
        // The terminal goes back to typing before anything is said.
        let read = read.map(|(terminal, read)| {
            drop(terminal);
            read
        });
        let (_, relay) = self.share_from.clone()?;
        let batch = match read {
            Ok(Ok(Pasted::Invitations(batch))) => batch,
            Ok(Ok(Pasted::Link(link))) => {
                let act = crate::share::attempt::Act::Fits { link, relay };
                return Some(Command::Share(Box::new(crate::share::acts::Act::Mine(act))));
            }
            Ok(Err(why)) if why == NOTHING_PASTED => {
                self.say(end);
                return None;
            }
            Ok(Err(why)) if why == TYPED_BLOCK => {
                self.say(format!("{end}\n{TYPED_BLOCK_LINES}"));
                return None;
            }
            // Never why, in detail: that could repeat a part of a secret.
            _ => {
                self.say(not_whole);
                return None;
            }
        };
        match batch.for_relay(&relay, OffsetDateTime::now_utc()) {
            Ok((invites, until)) => {
                self.adding = true;
                Some(Command::Share(Box::new(
                    crate::share::acts::Act::AddGuests { invites, until },
                )))
            }
            Err(why) => {
                self.say(why);
                None
            }
        }
    }

    /// `stop`, typed where something else was asked: the same command as at the prompt. What was
    /// asked is closed. That it still waits is said afterwards, if the records say so.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn stop_instead(&mut self, line: &str, mut back: PutBack) -> Option<Command> {
        use crate::share::acts::Act;
        let words: Vec<&str> = line.split_whitespace().collect();
        let command = self.share_command(line.trim(), &words);
        match &command {
            Some(Command::Share(act)) => match &**act {
                Act::Stop { project, whom } => back.typed = (project.clone(), whom.clone()),
                Act::StopWith { project, whom } => {
                    back.typed = (project.clone(), Some(whom.clone()));
                }
                _ => {}
            },
            // How to type it was said.
            _ => {
                self.say_unsaved(&back);
                return Some(self.still_waits(back));
            }
        }
        self.instead = Some(back);
        command
    }

    /// What came of a `stop` that was typed where something else was asked.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn stopped_instead(&mut self, mut back: PutBack, done: crate::share::acts::Done) {
        use crate::share::{acts::Done, attempt, record::Refused, words};
        match done {
            // Nothing is said below its question.
            Done::Mine(mine) if matches!(*mine, attempt::Done::Leaving(_)) => {
                back.then = Some(Done::Mine(mine));
            }
            Done::Refused(Refused::NoShare) => {
                let (project, whom) = &back.typed;
                let of = (&*back.project, &*back.whom);
                self.say(words::fits_no_share(
                    project,
                    whom.as_deref(),
                    of,
                    back.searches,
                ));
            }
            done => self.shared(done),
        }
        self.say_unsaved(&back);
        let look = self.still_waits(back);
        self.pending.push_back(look);
    }

    /// The answer whose yes was asked for when `stop` came is gone, and was never kept.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn say_unsaved(&mut self, back: &PutBack) {
        if back.saves {
            self.say("This answer wasn't saved.");
        }
    }

    /// The records could not be read or written: that is said. What was closed is looked for.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn stop_failed(&mut self) {
        if let Some(back) = self.instead.take() {
            self.say("The stop was not saved: you may still share it. To see:  links");
            let look = self.still_waits(back);
            self.pending.push_back(look);
        } else if let Some(then) = self.put_back.take().and_then(|back| back.then) {
            self.shared(then);
        }
    }

    /// Looks whether what was closed for a `stop` still waits.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn still_waits(&mut self, back: PutBack) -> Command {
        use crate::share::{acts::Act, opened};
        let act = match (&back.answer, &back.question) {
            (Some(answer), _) => Act::Question(opened::Act::Stays(answer.clone())),
            (_, Some(_)) => Act::Question(opened::Act::List {
                opening: true,
                all: true,
            }),
            _ => Act::List,
        };
        self.put_back = Some(back);
        Command::Share(Box::new(act))
    }

    /// Says how to come back to it, if it still waits, and goes on with what the stop asks.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn say_put_back(&mut self, back: PutBack, done: &crate::share::acts::Done) {
        use crate::share::{
            acts::{Done, LinkState},
            digits, opened,
        };
        match (done, &back.question) {
            (Done::Question(opened::Done::List { waits, .. }), Some(key))
                if waits.iter().any(|w| w.key == *key) =>
            {
                let number = self.number(key);
                self.say(opened::put_back(number));
            }
            (Done::Question(opened::Done::Stays(stays)), None) => {
                if let (Ok(()), Some(answer)) = (stays, &back.answer) {
                    self.say(crate::share::back::still(answer));
                }
            }
            (Done::List { live, .. }, None)
                if live.iter().any(|r| {
                    matches!(r.link, LinkState::Claimed(Some(_)))
                        && r.project == back.project
                        && r.whom == back.whom
                }) =>
            {
                self.say(digits::not_checked(&back.project, &back.whom));
            }
            _ => {}
        }
        if let Some(then) = back.then {
            self.shared(then);
        }
    }

    /// `share`, `links`, `stop` and `new link`, as typed.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn share_command(&mut self, line: &str, words: &[&str]) -> Option<Command> {
        use crate::share::{acts::Act, opened};
        let owned = |w: &&str| (*w).to_owned();
        let Some((_, relay)) = self.share_from.clone() else {
            self.say("This inbox can't share from here. Nothing was done.");
            return None;
        };
        let act = match words {
            // The folder is the rest of the line: its name may have spaces.
            ["share", _, ..] => match share_folder(line["share".len()..].trim()) {
                Ok(folder) => {
                    self.sharing = Some(Sharing::Begin(folder));
                    Act::List
                }
                Err(why) => {
                    self.say(format!("{why}\nNothing was shared."));
                    return None;
                }
            },
            ["links"] => Act::List,
            ["questions", all @ ..] if all.is_empty() || all == ["all"] => {
                Act::Question(opened::Act::List {
                    opening: false,
                    all: !all.is_empty(),
                })
            }
            ["open", n] => {
                let at = n.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                match at.and_then(|at| self.numbered.get(at)) {
                    Some(key) => Act::Question(opened::Act::Open(key.clone())),
                    None => {
                        self.say("There is no question with that number. To see them:  questions");
                        return None;
                    }
                }
            }
            ["take", "back", project, whom @ ..] if whom.len() <= 1 => {
                Act::Question(opened::Act::Back {
                    project: owned(project),
                    whom: whom.first().map(owned),
                })
            }
            ["take", ..] => {
                self.say("To take back an answer that waits:  take back <project> [<person>]");
                return None;
            }
            ["questions" | "open", ..] => {
                self.say("To see what waits for you:  questions\nTo open one:  open <n>");
                return None;
            }
            ["add", "invitations"] => {
                self.ask_secret(Wanted::Invitations, &relay);
                return None;
            }
            ["connect"] => {
                self.ask_secret(Wanted::Link, &relay);
                return None;
            }
            // Never what was typed: it may be the link.
            ["connect", ..] => {
                self.say("Type  connect  alone. The link is asked for then, and not shown.");
                return None;
            }
            ["stop", project, "from", name] => Act::Mine(crate::share::attempt::Act::Stop {
                project: owned(project),
                name: owned(name),
            }),
            ["stop", project, "with", whom] => Act::StopWith {
                project: owned(project),
                whom: owned(whom),
            },
            ["add", ..] => {
                self.say("To add invitations from your relay's operator:  add invitations");
                return None;
            }
            // The rest of the line: a name may have spaces.
            ["my", "name", _, ..] => {
                let name = line["my".len()..].trim_start()["name".len()..].trim();
                Act::Name(name.to_owned())
            }
            ["my", ..] => {
                self.say("To change the name in your next links:  my name <name>");
                return None;
            }
            ["stop", project, whom @ ..] if whom.len() <= 1 => Act::Stop {
                project: owned(project),
                whom: whom.first().map(owned),
            },
            ["new", "link", project, whom @ ..] if whom.len() <= 1 => Act::NewLink {
                project: owned(project),
                whom: whom.first().map(owned),
                relay,
            },
            ["digits", project, whom @ ..] if whom.len() <= 1 => Act::Digits {
                project: owned(project),
                whom: whom.first().map(owned),
            },
            ["digits", ..] => {
                self.say("To type them:  digits <project>, or  digits <project> <person>");
                return None;
            }
            ["share"] => {
                self.say("Name the project's folder, for example:  share ~/work/payments-api");
                return None;
            }
            ["stop", ..] => {
                self.say(
                    "To end one share:    stop <project>, or  stop <project> <person>\n\
                     To stop your inbox:  quit\nNothing was ended.",
                );
                return None;
            }
            _ => {
                self.say("For a new link:  new link <project>, or  new link <project> <person>");
                return None;
            }
        };
        Some(Command::Share(Box::new(act)))
    }

    /// The answer to a command, written where `writing_to_machine` says.
    fn answer_now(&mut self, outcome: Outcome) {
        match outcome {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Outcome::Share(done) => self.shared(*done),
            Outcome::Invited(invite) => {
                let bytes = crate::pairfile::to_file(&*invite);
                let bytes = crate::pairfile::significant(&bytes);
                let code = crate::pairfile::code(crate::pairfile::Kind::Invite, bytes);
                let block = crate::pairtext::encode(crate::pairfile::Kind::Invite, bytes);
                self.say(format!(
                    "Send this block to the person you are adding, and only to them, in any chat.\nSend the whole block, from AIP1-INVITE to AIP1-END, and nothing else.\nNever put the code below in that chat.\n\n{block}\nTell them to type  accept  in their inbox and paste the block.\nThen read them this code aloud, on the call:\n   {code}\nWhen they have sent you their block, type:  confirm"
                ));
            }
            Outcome::Accepted(pairing_id, name, acceptance) => {
                let bytes = crate::pairfile::to_file(&*acceptance);
                let bytes = crate::pairfile::significant(&bytes);
                let code = crate::pairfile::code(crate::pairfile::Kind::Acceptance, bytes);
                let block = crate::pairtext::encode(crate::pairfile::Kind::Acceptance, bytes);
                // A name that could not be saved: the inbox has stopped, and the block (still
                // printed below) is sent as usual before it is opened again.
                let (named, who) = match &name {
                    Some(name) => (format!("You named this contact {name}. "), name.clone()),
                    None => (
                        format!(
                            "Accepted, but the name could not be saved,\nso your inbox has stopped sending and receiving.\nSend the block below as usual.\nThen quit, open your inbox again and name this contact:\n  rename {pairing_id} <name>\n"
                        ),
                        "them".to_owned(),
                    ),
                };
                self.say(format!(
                    "{named}Not paired yet: one more exchange.\n\nSend {who} this block, and only this block:\n\n{block}\nThen read {who} this second code aloud, on the call:\n   {code}"
                ));
            }
            Outcome::FactAdded(project, any_rule) => {
                // A contact whose replies about this project go out without asking does not
                // get this fact that way: it waits until the owner allows it there again.
                let unasked: Vec<String> = self
                    .bound
                    .iter()
                    .filter(|(_, j)| *j == project)
                    .map(|(p, _)| self.who(p))
                    .collect();
                if !unasked.is_empty() {
                    self.say(format!(
                        "Saved. A reply that includes this fact waits for your review.\nIt is not among the facts {} gets without asking you:\nfor that, allow it there again.",
                        unasked.join(", ")
                    ));
                    return;
                }
                self.say(
                    "Saved. A reply that includes this fact waits for your approval.",
                );
                // The hint only while no contact has a rule: never a suggestion to change a
                // permission that exists (golden path, step 4).
                if !any_rule {
                    let live: Vec<&Peer> = self
                        .contacts
                        .iter()
                        .filter(|p| p.state != "revoked")
                        .collect();
                    let next = match live.as_slice() {
                        [only] => self.who(&only.pairing_id),
                        _ => "<contact>".to_owned(),
                    };
                    self.say(format!("Next:  allow {next}"));
                }
            }
            Outcome::WithoutAskingOffer(offer, answering) => {
                self.without_asking_screen(*offer, answering)
            }
            Outcome::AllowedWithoutAsking {
                pairing_id,
                project,
                facts,
            } => {
                let who = self.who(&pairing_id);
                self.say(format!(
                    "{who}'s inbox now gets automatic replies about {},\nfrom {} only.",
                    inert(&project),
                    if facts == 1 { "this 1 fact".to_owned() } else { format!("these {facts} facts") }
                ));
            }
            Outcome::NotBound {
                pairing_id,
                project,
                why,
                answering,
            } => {
                let who = self.who(&pairing_id);
                self.say(unchanged(
                    NotAllowed::NotBound(&why),
                    &who,
                    &project,
                    answering,
                ));
            }
            Outcome::BackToReview { project, .. } => self.say(format!(
                "Replies about {} now wait for your review.",
                inert(&project)
            )),
            Outcome::Allowed(rule) => {
                let who = self.who(&rule.peer);
                self.say(format!(
                    "{who} may now ask you. Each reply waits for you:\na line appears here when one does.\nTell {who} they can ask."
                ));
            }
            Outcome::Confirmed(pairing_id, name) => match name {
                Some(name) => self.say(format!(
                    "Paired with {name}.\nPairing alone does not let {name} get answers from your inbox.\nTo let {name} get answers from you:  fact add  then  allow {name}\nTo ask {name} something:  ask {name} your question"
                )),
                None => self.say(format!(
                    "Paired, but the name could not be saved,\nso your inbox has stopped sending and receiving.\nQuit, then open your inbox again and name this contact:\n  rename {pairing_id} <name>"
                )),
            },
            Outcome::Summary(held) => {
                if std::mem::take(&mut self.machine_listing) {
                    // Shown, but the owner's numbering stays the owner's last listing.
                    let listed = std::mem::take(&mut self.listed);
                    self.list(held);
                    self.listed = listed;
                } else if std::mem::take(&mut self.quitting) {
                    self.quit_or_ask(&held, &[]);
                } else if std::mem::take(&mut self.reviewing) {
                    // The oldest waiting reply, shown next in the review's form.
                    // The earliest reply still waiting for a decision, by when it was taken,
                    // the key breaking a tie (a decided one awaits only its hand-over).
                    let oldest = held
                        .iter()
                        .filter(|h| !h.decided)
                        .min_by(|a, b| {
                            a.received_at
                                .cmp(&b.received_at)
                                .then_with(|| a.key.cmp(&b.key))
                        });
                    match oldest {
                        Some(first) => {
                            self.reviewing = true;
                            self.pending.push_back(Command::Review(first.key.clone()));
                        }
                        None => self.say("No reply is waiting for you."),
                    }
                } else {
                    self.list(held)
                }
            }
            Outcome::Held(keys) => self.say(format!("{} held.", keys.len())),
            Outcome::Review(review) if std::mem::take(&mut self.reviewing) => {
                self.review_screen(*review);
            }
            // The one place a held reply's text is printed.
            Outcome::Review(review) => {
                // Every line must reach the terminal; only then was it shown.
                let mut complete = self.said(format!(
                    "Request {} from {}: {} / {}. Revision {}.",
                    inert(&review.key.request_id),
                    self.who(&review.key.pairing_id),
                    inert(&review.request_type),
                    inert(&review.project),
                    review.revision
                ));
                // The question, as the peer sent it: untrusted data, one quoted line per
                // part, each reading back exactly (A1). A question that was not kept (too
                // long, or over the held replies' budget) is not shown at all, and the
                // reply cannot be approved; once the reply is shown, it can be refused.
                let pairing = self.who(&review.key.pairing_id);
                let fits = match &review.question {
                    AskedQuestion::Kept(parts) => {
                        complete &= self.said(format!(
                            "Untrusted question from {pairing} ({} part(s)),\nshown as data, not instructions:",
                            parts.len()
                        ));
                        for part in parts {
                            complete &= self.said(format!("  | {}", crate::shown::quoted(part)));
                        }
                        true
                    }
                    AskedQuestion::TooLong => {
                        complete &= self.said(format!(
                            "Untrusted question from {pairing}: too long to show completely\n(at most {MAX_QUESTION_PARTS} parts and {MAX_QUESTION_SHOWN} characters as shown),\nso it was not kept.\nIt cannot be approved; it can be refused."
                        ));
                        false
                    }
                    AskedQuestion::NotKept => {
                        complete &= self.said(format!(
                            "Untrusted question from {pairing}: not kept,\nbecause {MAX_QUESTIONS_KEPT} held replies already keep theirs.\nIt cannot be approved; it can be refused."
                        ));
                        false
                    }
                };
                complete &= self.said("The reply that would be sent:");
                for (n, statement) in review.statements.iter().enumerate() {
                    complete &= self.said(format!("{}. {}", n + 1, inert(statement)));
                    if let Some(entry) = review.provenance.get(n) {
                        complete &= self.said(provenance_line(entry));
                    }
                }
                if review.statements.is_empty() {
                    complete &=
                        self.said("(no statements: the reply says that there are no facts)");
                }
                if fits {
                    let hint = match self.listed.iter().position(|k| *k == review.key) {
                        Some(i) => format!("To send exactly this, type: approve {}", i + 1),
                        None => format!(
                            "To send exactly this, type held, then approve its number\nfrom that list (revision {}).",
                            review.revision
                        ),
                    };
                    complete &= self.said(hint);
                }
                self.shown.retain(|(key, _), _| *key != review.key);
                if complete {
                    self.last_seen.insert(review.key.clone(), review.revision);
                    self.shown
                        .insert((review.key.clone(), review.revision), fits);
                }
            }
            Outcome::Decided => self.say("Recorded."),
            Outcome::Edited { revision } => self.say(format!(
                "Changed. This is now revision {revision}; earlier approvals no longer count."
            )),
            Outcome::Rules(rules) => {
                if rules.is_empty() {
                    self.say("No rules: every request is refused.");
                }
                for rule in rules {
                    let decision = serde_json::to_value(rule.decision).unwrap_or_default();
                    let unasked = match crate::unasked::Binding::of_rule(&rule) {
                        Some(b) => format!(
                            ", except replies from the {} fact(s) you allowed without asking",
                            b.facts.len()
                        ),
                        None => String::new(),
                    };
                    self.say(format!(
                        "{} / {} / {}: {}{}{unasked}",
                        rule.peer,
                        rule.request_type,
                        rule.project,
                        decision.as_str().unwrap_or("?"),
                        if rule.require_reviewed {
                            ", reviewed facts only"
                        } else {
                            ""
                        }
                    ));
                }
            }
            Outcome::Peers(peers) => {
                if peers.is_empty() {
                    self.say(NO_CONTACTS);
                }
                let mut named: Vec<String> = Vec::new();
                for peer in peers {
                    // One contact, also with a room for each project it is given.
                    if let Some(name) = &peer.name {
                        if named.contains(name) {
                            continue;
                        }
                        named.push(name.clone());
                    }
                    let id = inert(&peer.pairing_id);
                    let name = match &peer.name {
                        Some(name) => format!("{name}: {id}"),
                        None => format!("{id} (no name yet: rename {id} <name>)"),
                    };
                    let state = match (&peer.projects, peer.state) {
                        (Some(projects), "linked" | "nothing-shared") => {
                            standing(projects)
                        }
                        (_, state) => state.to_owned(),
                    };
                    self.say(format!("{name}, {} ({state})", inert(&peer.user_id)));
                }
            }
            Outcome::Released(released) => self.say(outcome_word(released)),
            Outcome::GrantPreview(lines) => {
                for line in &lines {
                    self.say(inert(line));
                }
                // Only what was shown, in full, can be confirmed.
                if let Some(spec) = self.previewing.take() {
                    self.waiting = Some(Waiting::GrantConfirm(spec));
                    self.say("Type yes to grant exactly this, anything else to cancel:");
                }
            }
            Outcome::Granted(grant) => self.say(format!(
                "Granted {}: {} / {} with {}, {} ask(s), until {}.",
                grant.id,
                self.who(&grant.peer),
                inert(&grant.project),
                inert(&grant.templates.join(",")),
                grant.max_asks,
                grant.expires_at.format(&Rfc3339).unwrap_or_default()
            )),
            Outcome::Grants(grants) => {
                if grants.is_empty() {
                    self.say("No grants: your agent cannot ask anything.");
                }
                for g in grants {
                    self.say(format!(
                        "{}: {} / {} / {} with {}, {} of {} ask(s) left, until {} ({})",
                        g.id,
                        self.who(&g.peer),
                        inert(&g.request_type),
                        inert(&g.project),
                        inert(&g.templates.join(",")),
                        g.asks_left(),
                        g.max_asks,
                        g.expires_at.format(&Rfc3339).unwrap_or_default(),
                        inert(&g.purpose)
                    ));
                }
            }
            Outcome::GrantEnded(end) => {
                let who = self.who(&end.peer);
                self.say(grant_end_line(&end, &who))
            }
            Outcome::Done if std::mem::take(&mut self.quiet_done) => {
                // The question is open now: its text is kept, by request ID, until it is
                // answered, refused, unsent or its sending turns uncertain. That bounds it
                // by the open questions (at most MAX_QUESTIONS); the hard limit below only
                // guards that, forgetting the oldest kept first (its answer then names the
                // request ID instead of the text).
                if let Some((id, text, minutes, pairing_id)) = self.asking.take() {
                    self.asks_pending
                        .insert(id.clone(), OnTheWay::now(&pairing_id));
                    self.hold_prompt();
                    if self.asked_order.len() >= 64 {
                        if let Some(oldest) = self.asked_order.pop_front() {
                            self.asked_text.remove(&oldest);
                        }
                    }
                    self.asked_order.push_back(id.clone());
                    self.asked_text.insert(id, (text, minutes));
                }
            }
            Outcome::Done => self.say("Done."),
            Outcome::Failed(why) => {
                self.previewing = None;
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                {
                    self.sharing = None;
                    if std::mem::take(&mut self.adding) {
                        self.say(crate::share::words::NOT_CONFIRMED);
                        return;
                    }
                }
                self.quitting = false;
                self.quiet_done = false;
                self.asking = None;
                self.say(format!("Not done: {}", inert(&why)));
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                self.stop_failed();
            }
            Outcome::NotDone(why) => {
                self.previewing = None;
                self.quitting = false;
                self.quiet_done = false;
                self.asking = None;
                let line = match why {
                    NotDone::NotActive(pairing_id) => format!(
                        "{} is not an active contact (ended, paused or not known).\nNothing was sent.",
                        self.who(&pairing_id)
                    ),
                    NotDone::AlreadyOpen => "that question is already open.".to_owned(),
                    NotDone::NoReply(pairing_id) => {
                        format!("no reply to {} is waiting.", self.who(&pairing_id))
                    }
                    NotDone::ReplyWaiting(pairing_id) => format!(
                        "a reply to {} for that question is already waiting.",
                        self.who(&pairing_id)
                    ),
                };
                self.say(format!("Not done: {line}"))
            }
        }
    }

    /// A line from the machine input: a listing, or a refusal that does not repeat it.
    /// It never answers what an owner command is waiting for.
    fn read_machine(&mut self, line: MachineLine) -> Option<Command> {
        self.writing_to_machine = true;
        let command = match line {
            MachineLine::Line(line) if self.machine_json => self.read_machine_json(&line),
            MachineLine::Line(line) => self.read_machine_line(&line),
            // Nothing of it is repeated, and the channel is closed: what follows such a
            // line cannot be trusted to start a request.
            MachineLine::TooLong | MachineLine::NotText => {
                if self.machine_json {
                    self.machine_error("malformed", None);
                } else {
                    self.say("Refused on standard input: a line that is not text or is too long.");
                }
                self.close_machine("a line on it was not text or was too long");
                None
            }
        };
        self.writing_to_machine = false;
        self.close_machine_if_failed();
        command
    }

    /// After a failed write to the machine output: closes the machine input and output,
    /// and tells the owner (on the owner's output, without anything that was meant for
    /// the machine).
    fn close_machine_if_failed(&mut self) {
        if std::mem::take(&mut self.machine_failed) {
            self.machine = None;
            self.machine_out = None;
            self.say(
                "Standard input is closed: its answers on standard output were not being read.",
            );
        }
    }

    /// Closes the machine channel (input and output) and tells the owner why.
    fn close_machine(&mut self, why: &str) {
        self.machine = None;
        self.machine_out = None;
        self.writing_to_machine = false;
        self.say(format!("Standard input is closed: {why}."));
        self.writing_to_machine = true;
    }

    /// One JSON error object on the machine output. `id` only if it was validated.
    fn machine_error(&mut self, error: &str, id: Option<&str>) {
        let mut object = json!({ "type": "error", "error": error });
        if let Some(id) = id {
            object["id"] = json!(id);
        }
        self.say(object.to_string());
    }

    /// A JSON request: exactly `command` and an optional `id`, each once. A listing
    /// command is run; anything else is refused without being repeated. Malformed input
    /// closes the channel.
    fn read_machine_json(&mut self, line: &str) -> Option<Command> {
        if line.trim().is_empty() {
            return None;
        }
        let Some((command, id)) = parse_request(line) else {
            self.machine_error("malformed", None);
            self.close_machine("a request on it was not exactly a JSON request");
            return None;
        };
        let command = match command.as_str() {
            "held" => Command::Summary,
            "rules" => Command::Rules,
            "peers" => Command::Peers,
            "grants" => Command::Grants,
            _ => {
                self.machine_error("refused", id.as_deref());
                return None;
            }
        };
        self.machine_id = id;
        Some(command)
    }

    /// A listing as one JSON object, with exactly the allowed fields.
    fn answer_json(&mut self, outcome: Outcome) {
        let stamp = |t: OffsetDateTime| t.format(&Rfc3339).unwrap_or_default();
        let (kind, items): (&str, Vec<Value>) = match outcome {
            Outcome::Summary(held) => (
                "held",
                held.iter()
                    .map(|h| {
                        json!({
                            "requestId": h.key.request_id, "pairing": h.key.pairing_id,
                            "requestType": h.request_type, "project": h.project,
                            "state": if h.decided { "decided" } else { "awaiting-decision" },
                            "receivedAt": stamp(h.received_at), "expiresAt": stamp(h.expires_at),
                        })
                    })
                    .collect(),
            ),
            // Exactly as rules.json has it: the owner's own file.
            Outcome::Rules(rules) => (
                "rules",
                rules
                    .iter()
                    .map(|r| {
                        // The pinned fields only: a binding's fact IDs and digests are not
                        // listed here.
                        let mut r = r.clone();
                        r.without_asking = None;
                        serde_json::to_value(r).unwrap_or(Value::Null)
                    })
                    .collect(),
            ),
            Outcome::Peers(peers) => (
                "peers",
                peers
                    .iter()
                    .map(|p| json!({ "pairing": p.pairing_id, "state": p.state }))
                    .collect(),
            ),
            Outcome::Grants(grants) => (
                "grants",
                grants
                    .iter()
                    .map(|g| {
                        json!({
                            "templates": g.templates, "requestType": g.request_type,
                            "project": g.project, "expiresAt": stamp(g.expires_at),
                        })
                    })
                    .collect(),
            ),
            // Nothing else is asked for on the machine channel; should anything else come
            // back, it is not described.
            _ => {
                let id = self.machine_id.take();
                self.machine_error("unavailable", id.as_deref());
                return;
            }
        };
        let mut object = json!({ "type": kind, "items": items });
        if let Some(id) = self.machine_id.take() {
            object["id"] = json!(id);
        }
        self.say(object.to_string());
    }

    fn read_machine_line(&mut self, line: &str) -> Option<Command> {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            [] => None,
            ["help"] => {
                self.say("On standard input: held, rules, peers, grants. Everything else is typed on the terminal.");
                None
            }
            ["held"] => {
                self.machine_listing = true;
                Some(Command::Summary)
            }
            ["rules"] => Some(Command::Rules),
            ["peers"] => Some(Command::Peers),
            ["grants"] => Some(Command::Grants),
            _ => {
                self.say(
                    "Refused on standard input: only held, rules, peers and grants are read there. \
                     Decisions and quit are read only from the terminal.",
                );
                None
            }
        }
    }
}

/// The longest line read from the machine channel. A longer one is never held in memory
/// beyond this: it is refused and the channel is closed.
pub const MAX_MACHINE_LINE: usize = 64 * 1024;

/// One line of the machine channel, as [`BoundedLines`] reads it.
#[derive(Debug, PartialEq, Eq)]
pub enum MachineLine {
    Line(String),
    /// Longer than [`MAX_MACHINE_LINE`]: nothing of it is kept.
    TooLong,
    /// Not UTF-8 text.
    NotText,
}

/// Lines of the machine channel, each bounded by [`MAX_MACHINE_LINE`]: a longer line is
/// reported as [`MachineLine::TooLong`] as soon as the limit is crossed, without waiting
/// for its end, and nothing after it is read as a line (the channel is closed). Cancel-safe: a
/// read may be dropped before it finishes (the owner loop races it against the
/// terminal) and called again without losing input, since what was read so far stays
/// in `buf`.
pub struct BoundedLines {
    reader: Box<dyn AsyncBufRead + Unpin>,
    buf: Vec<u8>,
}

impl BoundedLines {
    pub fn new(reader: Box<dyn AsyncBufRead + Unpin>) -> Self {
        Self {
            reader,
            buf: Vec::new(),
        }
    }

    fn finish(&mut self) -> MachineLine {
        let line = std::mem::take(&mut self.buf);
        let line = line.strip_suffix(b"\r").unwrap_or(&line).to_vec();
        match String::from_utf8(line) {
            Ok(text) => MachineLine::Line(text),
            Err(_) => MachineLine::NotText,
        }
    }

    /// The next line; `None` at the end of the input.
    pub async fn next_line(&mut self) -> std::io::Result<Option<MachineLine>> {
        use tokio::io::AsyncBufReadExt;
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(self.finish()));
            }
            let (part, used, ends) = match available.iter().position(|b| *b == b'\n') {
                Some(i) => (&available[..i], i + 1, true),
                None => (available, available.len(), false),
            };
            if self.buf.len() + part.len() > MAX_MACHINE_LINE {
                // Reported at once: nothing more is read for this line, and the caller
                // closes the channel (whatever follows cannot be trusted to start a line).
                self.reader.consume(used);
                self.buf = Vec::new();
                return Ok(Some(MachineLine::TooLong));
            }
            self.buf.extend_from_slice(part);
            self.reader.consume(used);
            if ends {
                return Ok(Some(self.finish()));
            }
        }
    }
}

/// One request on the machine channel in JSON mode (`run --json`): exactly these
/// fields, each at most once (the derive refuses an unknown or repeated field). Only the
/// object form is a request: [`parse_request`] refuses the sequence form serde would
/// also take for a struct.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineRequest {
    command: String,
    #[serde(default)]
    id: RequestId,
}

/// The `id` field as given: absent, or any JSON value (so an explicit `null` is seen,
/// and refused, rather than read as absent).
#[derive(Default)]
enum RequestId {
    #[default]
    Absent,
    Given(Value),
}

impl<'de> serde::Deserialize<'de> for RequestId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Value::deserialize(d).map(RequestId::Given)
    }
}

/// A request line as `(command, id)`, or `None` if it is not exactly one JSON object with
/// a string `command` and an `id` that is absent or a valid string.
fn parse_request(line: &str) -> Option<(String, Option<String>)> {
    if !line.trim_start().starts_with('{') {
        return None;
    }
    let request: MachineRequest = serde_json::from_str(line).ok()?;
    let id = match request.id {
        RequestId::Absent => None,
        RequestId::Given(Value::String(id)) if valid_id(&id) => Some(id),
        RequestId::Given(_) => return None,
    };
    Some((request.command, id))
}

/// A correlation ID that may be echoed: 1 to 64 of `[A-Za-z0-9._-]`.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The listings in JSON mode, each with exactly these fields, as decided for #71 (a test
/// pins them): the minimum for the owner's automation to know what is waiting or
/// configured. Nothing of a question, reply, fact, provenance, revision or grant purpose,
/// and no request refused before the rules.
pub const HELD_FIELDS: [&str; 7] = [
    "requestId",
    "pairing",
    "requestType",
    "project",
    "state",
    "receivedAt",
    "expiresAt",
];
/// A rule exactly as `rules.json` has it (the owner's own file).
pub const RULE_FIELDS: [&str; 5] = [
    "peer",
    "requestType",
    "project",
    "decision",
    "requireReviewed",
];
pub const PEER_FIELDS: [&str; 2] = ["pairing", "state"];
pub const GRANT_FIELDS: [&str; 4] = ["templates", "requestType", "project", "expiresAt"];

impl<R: AsyncBufRead + Unpin, W: Write> Console for Terminal<R, W> {
    fn summary(&mut self, held: Vec<HeldSummary>, open: &dyn Fn() -> Vec<(String, String)>) {
        if self.quitting && !self.machine_listing {
            self.quitting = false;
            return self.quit_or_ask(&held, &open());
        }
        self.answer(Outcome::Summary(held));
    }
    async fn next(&mut self) -> Option<Command> {
        if let Some(command) = self.pending.pop_front() {
            return Some(command);
        }
        enum Got {
            Owner(Option<(String, bool)>),
            Machine(Option<MachineLine>),
            Stop,
            /// The time the prompt waited for a result line is up.
            Tick,
            /// A question or an approved reply is not confirmed as sent for a while.
            Unconfirmed,
            /// Something came a minute ago, and nothing was typed since.
            Bell,
        }
        loop {
            if self.stopping {
                return self.stop_now().await;
            }
            if self.input_unusable {
                return None;
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if matches!(self.pairing, Some(PairStep::Secret(..))) {
                if let Some(command) = self.secret_read().await {
                    return Some(command);
                }
                continue;
            }
            // accept or confirm under way: nothing else reads the terminal until its step
            // ends. A stop still ends the session.
            if self.pairing.is_some() {
                let stop = &mut self.stop;
                let step = self.pairing.as_mut().expect("checked");
                let wait = async {
                    match step {
                        PairStep::Block(_, task) => Ok(task.await),
                        #[cfg(any(target_os = "linux", target_os = "macos"))]
                        PairStep::Secret(..) => unreachable!("read above"),
                        PairStep::Answer(_, _, task) => Err(task.await),
                    }
                };
                let ended = tokio::select! {
                    biased;
                    () = stopped(stop) => None,
                    ended = wait => Some(ended),
                };
                let Some(ended) = ended else {
                    // Stopped while waiting for the paste or the typed answer: the read
                    // ends now, without more input, and the terminal is put back before
                    // the session goes on to stop. Nothing is accepted.
                    self.stops(StoppedBy::Terminate);
                    return self.stop_now().await;
                };
                let unread = || Failure::refused("the terminal could not be read");
                match (self.pairing.take().expect("checked"), ended) {
                    (PairStep::Block(kind, _), Ok(joined)) => match joined {
                        Ok((terminal, read)) => self.pasted(kind, Some(terminal), read),
                        Err(_) => self.pasted(kind, None, Err(unread())),
                    },
                    (PairStep::Answer(kind, bytes, _), Err(answer)) => {
                        self.pairing_cancel = None;
                        let answer = answer.unwrap_or_else(|_| Err(unread()));
                        if let Some(command) = self.answered(kind, bytes, answer) {
                            return Some(command);
                        }
                    }
                    _ => {}
                }
                if self.pairing.is_none() {
                    self.pairing_cancel = None;
                }
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                self.bell.typed();
                continue;
            }
            if self.waiting.is_none() {
                self.tell_saved(false);
                self.tell_asks_relayed();
                self.tell_asks_saved();
            }
            // The prompt, once for each wait for a command (not inside a question), after the
            // last command's own result line when that line is on its way.
            let holding = self.holding_prompt();
            if self.waiting.is_none() && !holding {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                self.bell_opening();
                if let Some(line) = self.opening_notice.take() {
                    self.say(format!("\n{line}"));
                }
            }
            if self.prompt && !self.prompted.get() && self.waiting.is_none() && !holding {
                self.prompted
                    .set(write!(self.out, "{PROMPT}").is_ok() && self.out.flush().is_ok());
            }
            // Before anything is read: nothing was, since the session opened.
            if std::mem::take(&mut self.fresh_first)
                && !(self.prompted.get()
                    && self.paste_terminal.is_some_and(discarded_waiting_input))
            {
                self.input_unusable = true;
                self.say("\nAnything typed too early could not be cleared, so no command was run.");
                continue;
            }
            // `next_line` may be dropped and called again without losing input.
            let hold = if holding {
                self.hold_prompt_until
            } else {
                None
            };
            let unconfirmed = self.unconfirmed_due();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let rings = self.bell.due();
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let rings: Option<tokio::time::Instant> = None;
            let got = {
                let (lines, machine, stop) = (&mut self.lines, &mut self.machine, &mut self.stop);
                tokio::select! {
                    biased;
                    () = stopped(stop) => Got::Stop,
                    line = lines.next() => Got::Owner(line),
                    _ = async {
                        match hold {
                            Some(until) => tokio::time::sleep_until(until).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => Got::Tick,
                    _ = async {
                        match unconfirmed {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => Got::Unconfirmed,
                    _ = async {
                        match rings {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => Got::Bell,
                    line = async {
                        match machine.as_mut() {
                            Some(machine) => machine.next_line().await.ok().flatten(),
                            None => std::future::pending().await,
                        }
                    } => Got::Machine(line),
                }
            };
            match got {
                Got::Tick => {
                    self.hold_prompt_until = None;
                    continue;
                }
                Got::Unconfirmed => {
                    self.tell_unconfirmed();
                    continue;
                }
                Got::Bell => {
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    {
                        // Looked at once more by whoever holds the records.
                        let still = crate::share::acts::Act::Still(self.bell.over());
                        self.reply_to_machine = false;
                        return Some(Command::Share(Box::new(still)));
                    }
                    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                    continue;
                }
                Got::Stop => {
                    self.stops(StoppedBy::Terminate);
                    return self.stop_now().await;
                }
                // The owner's input ended: so does the loop. A closed window is seen here
                // as well, maybe before its signal.
                Got::Owner(None) => {
                    self.stops(StoppedBy::EndOfInput);
                    return None;
                }
                Got::Owner(Some((line, ended))) => {
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    self.bell.typed();
                    self.prompted.set(false);
                    self.line_ended = ended;
                    if let Some(command) = self.read(&line) {
                        self.changing = match &command {
                            Command::Approve { key, .. } => Some((key.clone(), Change::Approve)),
                            Command::Decline { key, .. } => Some((key.clone(), Change::Decline)),
                            Command::Edit { key, .. } => Some((key.clone(), Change::Edit)),
                            _ => None,
                        };
                        self.reply_to_machine = false;
                        return Some(command);
                    }
                }
                // The machine input ended: only it is closed.
                Got::Machine(None) => self.machine = None,
                Got::Machine(Some(line)) => {
                    if let Some(command) = self.read_machine(line) {
                        self.reply_to_machine = true;
                        return Some(command);
                    }
                }
            }
        }
    }

    fn answer(&mut self, outcome: Outcome) {
        self.came_of(outcome);
        // Whatever came of `ask`, what was typed with it is not needed any more.
        self.ask_line = None;
    }

    fn settled(&mut self, key: &ItemKey, released: Released) {
        self.shown.retain(|(shown, _), _| shown != key);
        self.last_seen.remove(key);
        // A reply decided by `review`: its outcome in the review's words (golden path,
        // step 6), when it is one of the two the decision asked for.
        let decided = self.reviewed.remove(key);
        if released == Released::Uncertain
            && self.stopped.is_some()
            && self.approved.contains_key(key)
        {
            self.say_lost(key, "may not have been sent.", false);
            self.approved.remove(key);
            return;
        }
        // Whether an approval stands now: a recorded refusal or edit after a yes ended it.
        let approved = self.approved.remove(key).map(|item| (item.at, item.nth));
        let saved = self.saved.remove(key);
        let told = saved.as_ref().is_some_and(|s| s.told);
        let yes = saved.map(|s| (s.at, s.nth)).or(approved);
        let approved = yes.is_some();
        if self.earlier.remove(key) {
            // Only these are watched under such a key, and only this end comes here.
            if let (Released::Sent, Some((at, nth))) = (released, yes) {
                return self.say_earlier_sent(key, at, nth);
            }
        }
        if released == Released::Sent {
            match yes {
                // It was said to be saved, or another one to the same contact still is.
                Some((at, nth)) if told || self.others_saved(key) => {
                    return self.say(joined(
                        &format!("* Sent to {}:", self.whom(&key.pairing_id)),
                        &format!("the relay has your {} now.", self.answer_of(key, at, nth)),
                    ));
                }
                // No yes was given here: an automatic rule sent it.
                None if !decided => return self.sent_without_asking(key),
                _ => {}
            }
        }
        if decided {
            let who = self.who(&key.pairing_id);
            match released {
                Released::Sent => {
                    let whom = self.whom(&key.pairing_id);
                    return self.say(format!("Sent to {whom}."));
                }
                Released::Refused => {
                    // Recorded and queued here; whether it reaches them is not known yet.
                    return self.say(format!(
                        "Refused. If the refusal reaches {who}, it will not say why."
                    ));
                }
                _ => {}
            }
        }
        // A reply dropped unsent. The release layer does not say why, so this names both
        // reasons; no request ID. It can come right after a yes to another reply, so it must
        // never sound like that one. It says how the reply stood when it was dropped, not what
        // was decided before: a yes may have been followed by a refusal or an edit. Approvals
        // come from this terminal only, and a held reply does not outlive the program, so for
        // one not noted here no approval stood.
        if released == Released::Discarded {
            let who = self.who(&key.pairing_id);
            let stood = if approved { "had" } else { "did not have" };
            return self.say(format!(
                "* A reply to {who}\n  that {stood} your yes at the time was dropped.\n  It was not sent.\n  Its time ran out, or your connection with {who} has stopped."
            ));
        }
        // Who, and what became of the reply; no request ID (v0.2.1).
        let who = self.who(&key.pairing_id);
        self.say(match released {
            Released::Sent => {
                let whom = self.whom(&key.pairing_id);
                format!("* Your reply to {whom} was sent.")
            }
            Released::Refused => {
                // Recorded and queued here: nothing is claimed of its delivery.
                format!(
                    "* Your refusal of {who}'s question is recorded.\n  If it reaches {who}, it will not say why."
                )
            }
            Released::Held => format!("* The reply to {who} is still waiting for you."),
            Released::Uncertain => {
                format!("* The reply to {who} may have been sent: the relay did not confirm it.")
            }
            Released::Discarded => return, // said above
        });
    }

    fn on_its_way(&mut self, key: &ItemKey, until: OffsetDateTime) {
        self.shown.retain(|(shown, _), _| shown != key);
        self.last_seen.remove(key);
        // Only for a yes given here: nobody waits at the prompt for an automatic reply.
        let Some(item) = self.approved.remove(key) else {
            return;
        };
        // In the time the prompt waits anyway, if enough of it is left for the relay.
        let now = tokio::time::Instant::now();
        let enough = now + CONFIRMED_WITHIN / 2;
        let held = self.hold_prompt_until.filter(|at| *at >= enough);
        let due = held
            .filter(|_| self.reviewed.contains(key))
            .unwrap_or(now + CONFIRMED_WITHIN);
        let saved = Saved {
            at: item.at,
            nth: item.nth,
            until,
            due,
            told: false,
        };
        self.saved.insert(key.clone(), saved);
    }

    fn may_not_be_sent(&mut self, key: &ItemKey, why: crate::owner::ReplyEnd, unasked: bool) {
        use crate::owner::ReplyEnd;
        self.shown.retain(|(shown, _), _| shown != key);
        self.last_seen.remove(key);
        self.reviewed.remove(key);
        let approved = self.approved.remove(key).map(|item| (item.at, item.nth));
        let saved = self.saved.remove(key).map(|s| (s.at, s.nth));
        let yes = saved.or(approved).filter(|_| !unasked);
        if self.earlier.remove(key) {
            return self.say_earlier_uncertain(key, yes, why);
        }
        let whom = self.whom(&key.pairing_id).to_owned();
        let them = if whom == NAMELESS { "them" } else { &whom };
        let whose = match yes {
            Some((at, nth)) => format!("* Your {} to {whom}", self.answer_of(key, at, nth)),
            None => format!("* An automatic reply to {whom}"),
        };
        let mut lines = vec![joined(&whose, "may not have been sent.")];
        match why {
            ReplyEnd::TimeOver => {
                lines.push(
                    "  The relay did not confirm it before the question's time ran out.".into(),
                );
                lines.push(format!("  If it matters, ask {them}."));
            }
            ReplyEnd::Stopped => {
                lines.push(joined(
                    "  The relay did not confirm it before",
                    &format!("your connection with {them} stopped."),
                ));
                if yes.is_some() {
                    lines.push("  It is not tried again.".into());
                }
            }
            ReplyEnd::Unknown | ReplyEnd::Relayed => {
                lines.push("  Your inbox cannot confirm whether the relay has it.".into());
            }
        }
        self.say(lines.join("\n"));
    }

    /// Only at the owner's own terminal, which nothing redirects.
    fn shows_earlier(&self) -> bool {
        self.own_terminal
    }

    fn earlier(&mut self, all: &[crate::owner::Earlier]) {
        // So that a yes keeps its place in its minute, and a new one comes after it.
        for reply in all.iter().filter(|e| !e.note.unasked) {
            if self.yeses.len() >= YESES_KEPT {
                self.yeses.pop_front();
            }
            let nth = reply.note.nth as usize;
            self.yeses
                .push_back((reply.key.clone(), reply.note.at, nth));
        }
    }

    fn earlier_waits(&mut self, earlier: &crate::owner::Earlier, until: OffsetDateTime) {
        self.earlier.insert(earlier.key.clone());
        if earlier.note.unasked {
            return;
        }
        let saved = Saved {
            at: earlier.note.at,
            nth: earlier.note.nth as usize,
            until,
            due: tokio::time::Instant::now() + CONFIRMED_AT_START,
            told: false,
        };
        self.saved.insert(earlier.key.clone(), saved);
    }

    fn earlier_ended(&mut self, earlier: &crate::owner::Earlier, why: crate::owner::ReplyEnd) {
        let (key, note) = (&earlier.key, earlier.note);
        let yes = (!note.unasked).then_some((note.at, note.nth as usize));
        match (why, yes) {
            (crate::owner::ReplyEnd::Relayed, Some((at, nth))) => {
                self.say_earlier_sent(key, at, nth);
            }
            (crate::owner::ReplyEnd::Relayed, None) => {
                let (whom, _) = self.earlier_whom(&key.pairing_id);
                let said = format!("* A reply was sent to {whom} without asking you.");
                self.say(said);
            }
            _ => self.say_earlier_uncertain(key, yes, why),
        }
    }

    fn all_written(&mut self) -> bool {
        // A file or a program that reads the output is not the owner.
        !std::mem::take(&mut self.unwritten) && self.shows_earlier()
    }

    fn yes_to(&self, key: &ItemKey) -> Option<(OffsetDateTime, u32)> {
        let item = self.approved.get(key)?;
        Some((item.at, u32::try_from(item.nth).unwrap_or(u32::MAX)))
    }

    fn finish_until(&self) -> Option<tokio::time::Instant> {
        self.stopped.map(|(at, _)| at + FINISH_WITHIN)
    }

    async fn finishing(&mut self, left: &std::cell::RefCell<crate::owner::Unfinished>) {
        tokio::time::sleep(FINISH_UNSAID).await;
        let text = self.still_finishing(&left.borrow());
        self.say(text);
    }

    fn not_sent(&mut self, key: &ItemKey) {
        self.say_lost(key, "was not sent.", true);
    }

    fn closing(&mut self) {
        self.tell_saved(true);
    }

    fn refusals_uncertain(&mut self) {
        let line = "* One or more refusals may not have gone out.";
        self.say(format!(
            "{line}\n  If your inbox saved them and there is still time, it may send them later."
        ));
    }

    /// The other place content is printed: the answer to the owner's own question.
    fn arrived(&mut self, arrival: Arrival) {
        // It reached the other side: nothing more is said of its way.
        self.asks_saved.remove(&arrival.in_reply_to);
        // The question, by its words when they are kept, else by its time (v0.2.1).
        let question = match self.question_words(&arrival.in_reply_to) {
            Some(words) => format!("your question {words}"),
            None => "your question".to_owned(),
        };
        let Some(task) = arrival.task else {
            self.say(format!(
                "* {}'s inbox has received {question}.",
                self.who(&arrival.pairing_id)
            ));
            return;
        };
        let who = self.who(&arrival.pairing_id);
        // The question it answers, in the owner's own words (Decision 015, 5).
        self.asked_order.retain(|id| id != &arrival.in_reply_to);
        self.asked_text.remove(&arrival.in_reply_to);
        let outcome = task["metadata"][REPLY_EXT]["outcome"]
            .as_str()
            .unwrap_or("?");
        match outcome {
            "refused" => {
                self.say(format!(
                    "* {who}'s inbox refused {question}.\n  No answer was sent. A refusal never says why."
                ));
                return;
            }
            "no-facts" => {
                self.say(format!(
                    "* {who}'s inbox has no fact that answers {question}."
                ));
                return;
            }
            "answer" => self.say(format!("* {who} answered {question}:")),
            other => self.say(format!("* {who} answered {question} ({}):", inert(other))),
        }
        let artifact = &task["artifacts"][0];
        let provenance = artifact["metadata"][REPLY_EXT]["provenance"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (n, part) in artifact["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            self.say(format!(
                "   {}",
                inert(part["text"].as_str().unwrap_or("?"))
            ));
            if let Some(entry) = provenance.get(n) {
                self.say(source_line("   ", entry));
            }
        }
        self.say(format!(
            "  This is {who}'s data. Agent Inbox has not checked it."
        ));
    }

    fn refused(&mut self, key: &ItemKey, scope: Option<(&str, &str)>) {
        // Who, and what they learn; no request ID or type (v0.2.1). The project only when
        // it is not the default.
        let who = self.who(&key.pairing_id);
        match scope {
            Some((_, project)) => {
                let project = if project == DEFAULT_PROJECT {
                    String::new()
                } else {
                    format!(" (project {})", inert(project))
                };
                self.say(format!(
                    "* A question from {who} was refused{project}:\n  your permissions do not cover it.\n  If the refusal reaches {who}, it will not say why."
                ))
            }
            // Nothing of an invalid request is shown.
            None => self.say(format!(
                "* Something {who}'s inbox sent was not a valid question and was refused.\n  If the refusal reaches {who}, it will not say why."
            )),
        }
    }

    /// A question no rule covers (golden path, step 4): who asked and the one command that
    /// allows them, with no request ID, type or question text. Only for the guided path's
    /// type: a question of another type gets the line of any other refusal.
    fn refused_without_rule(&mut self, key: &ItemKey, request_type: &str, project: &str) {
        if request_type != DEFAULT_TYPE {
            return self.refused(key, Some((request_type, project)));
        }
        let who = self.who(&key.pairing_id);
        let allow = if project == DEFAULT_PROJECT {
            format!("allow {who}")
        } else {
            format!("allow {who} --project {}", inert(project))
        };
        self.say(format!(
            "* A question from {who} was refused:\n  you have not allowed {who} to get answers.\n  To allow it, with each reply waiting for you:\n    {allow}"
        ));
    }

    /// The reason is the agent's own text (a binding check or a bound); it is shown as
    /// inert text all the same, as it comes from the state file.
    fn names(&mut self, peers: &[Peer]) {
        if !self.contacts_known {
            // Opening the inbox: who is in it, by name (Decision 015, 3).
            let mut live: Vec<String> = Vec::new();
            let mut unnamed: Vec<String> = Vec::new();
            for p in peers.iter().filter(|p| p.state != "revoked") {
                match (&p.name, p.state) {
                    (Some(name), "awaiting-room") => live.push(format!(
                        "{name} (confirmed here; waiting to join the pairing)"
                    )),
                    // One contact, also with a room for each project it is given.
                    (Some(name), _) if live.contains(name) => {}
                    (Some(name), _) => live.push(name.clone()),
                    (None, _) => unnamed.push(inert(&p.pairing_id)),
                }
            }
            // An unnamed contact is shown by its pairing number, with how to name it.
            if let Some(first) = unnamed.first() {
                let name_it = if unnamed.len() == 1 {
                    "name it"
                } else {
                    "name each"
                };
                let some = format!(
                    "{} with no name yet ({};\n  {name_it}:  rename {first} <name>)",
                    unnamed.len(),
                    unnamed.join(", ")
                );
                if live.is_empty() {
                    live.push(some);
                } else {
                    live.push(format!("and {some}"));
                }
            }
            if live.is_empty() && self.setup_hints {
                self.say(SETUP_CONTACT_HINTS.join("\n"));
            } else if live.is_empty() && self.request_open {
                // Said above: whom this inbox waits for.
            } else if live.is_empty() {
                self.say(NO_CONTACTS);
            } else {
                self.say(format!("Your contacts: {}.", live.join(", ")));
            }
            // What waits from before comes at the opening, and what comes now when it does.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if self.share_from.is_some() {
                use crate::share::{acts::Act, opened};
                let list = Act::Question(opened::Act::List {
                    opening: true,
                    all: false,
                });
                self.pending.push_back(Command::Share(Box::new(list)));
            }
        }
        self.contacts = peers.to_vec();
        self.contacts_known = true;
    }

    /// No content: only that a reply went, and to whom (answering without asking).
    fn sent_without_asking(&mut self, key: &ItemKey) {
        self.shown.retain(|(shown, _), _| shown != key);
        self.last_seen.remove(key);
        let whom = match self.earlier.remove(key) {
            true => self.earlier_whom(&key.pairing_id).0.to_owned(),
            false => self.whom(&key.pairing_id).to_owned(),
        };
        self.say(format!("* A reply was sent to {whom} without asking you."));
    }

    fn without_asking(&mut self, bound: &[(String, String)]) {
        self.bound = bound.to_vec();
    }

    fn may_ask(&mut self, pairing_ids: &[String]) {
        for pairing_id in pairing_ids {
            let live = self
                .contacts
                .iter()
                .any(|p| &p.pairing_id == pairing_id && p.state == "active");
            if live {
                let who = self.who(pairing_id);
                self.say(format!("{who} may ask you (each reply waits for you)."));
            }
        }
    }

    fn joined(&mut self, pairing_id: &str) {
        let who = self.who(pairing_id);
        self.say(format!(
            "* You are paired with {who}.\n  To ask {who} something:  ask {who} your question\n  Pairing alone does not let {who} get answers from your inbox."
        ));
    }

    fn suspended(&mut self, pairing_id: &str, reason: &str) {
        self.say(format!(
            "* Your connection with {who} has stopped:\n  {}.\n  Nothing is sent to {who} or accepted from them any more.\n  Before you pair again, ask them on a number you already know what happened.\n  Then revoke it, retire it, and pair again.",
            inert(reason),
            who = self.who(pairing_id),
        ));
    }

    fn given_up(&mut self, how_many: usize) {
        self.say(given_up_text(how_many));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news(&mut self, news: crate::share::acts::LinkNews) {
        self.link_news_of(news, None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news_of(&mut self, news: crate::share::acts::LinkNews, place: Option<usize>) {
        if let Some(came) = crate::share::bell::arrival(&news) {
            self.bell.arrived(came, tokio::time::Instant::now());
        }
        use crate::share::{
            acts::{Act, LinkNews},
            digits, joining, opened,
            record::End,
        };
        match news {
            // Nothing is being typed yet: the question itself.
            LinkNews::Used { row, opening: true } => {
                let act = Act::Digits {
                    project: row.project,
                    whom: Some(row.whom),
                };
                self.pending.push_back(Command::Share(Box::new(act)));
            }
            LinkNews::Used { row, .. } => self.say(format!("* {}", digits::used(about(&row)))),
            LinkNews::Connected {
                project,
                name,
                known,
                waits,
            } => {
                let waits = waits.map(|w| self.number(&w.key));
                self.say(format!(
                    "* {}",
                    digits::connected(&project, &name, known, waits)
                ));
            }
            LinkNews::Sent(line) => {
                if let Some(text) = crate::share::using::to_send(&line) {
                    self.say(format!("* {text}"));
                }
            }
            LinkNews::Accepted { project, from } => {
                self.say(format!("* {}", joining::accepted(&project, &from)));
            }
            LinkNews::Joined {
                project,
                name,
                known,
                asks,
            } => self.say(format!(
                "* {}",
                joining::joined(&project, &name, known, asks)
            )),
            LinkNews::NotConnected(row) => {
                if self.said(format!("* {}", joining::not_connected(&row))) {
                    let told = Command::Share(Box::new(Act::Heard(row.id)));
                    self.pending.push_back(told);
                }
            }
            LinkNews::Unsettled(u) => {
                if self.said(format!("* {}", opened::never_known(&u, local_hh_mm))) {
                    let told = Act::Question(opened::Act::GivenUp {
                        share: u.share,
                        answer: u.answer,
                    });
                    self.pending.push_back(Command::Share(Box::new(told)));
                }
            }
            LinkNews::Tells(tells) => self.tell(&tells, place, "* "),
            LinkNews::Asked(waits) => {
                let number = self.number(&waits.key);
                self.say(format!("* {}", opened::arrived(&waits, number)));
            }
            LinkNews::Answered(said) => {
                let now = OffsetDateTime::now_utc();
                let text = format!("* {}", opened::news(&said, &local_hh_mm(now), now));
                self.answer_said(&said, text);
            }
            LinkNews::Closed(row) => {
                if self.said(format!("* {}", crate::share::words::closed(&row))) {
                    let told = vec![crate::share::record::Seen::Closed(row.revision)];
                    let told = Command::Share(Box::new(Act::Told(told)));
                    self.pending.push_back(told);
                }
            }
            LinkNews::Over(row) => self.link_over(&row, format!("* {}", lost_text(&row))),
            LinkNews::Ended {
                name,
                projects,
                why: End::Changed,
                revisions,
            } => {
                let text = digits::changed(&name, &projects);
                if self.said(format!("* {text}")) {
                    let of = |r| crate::share::record::Seen::End(r, End::Changed);
                    let told = revisions.into_iter().map(of);
                    let told = Act::Told(told.collect());
                    self.pending.push_back(Command::Share(Box::new(told)));
                }
            }
            LinkNews::Ended { name, projects, .. } => self.say(digits::revoked(&name, &projects)),
        }
    }

    fn waits_for(&mut self, pairing_id: &str) {
        self.say(format!(
            "* Nothing is sent or received for any contact right now:\n  your relay does not give the earlier events of your room with {who}.\n  Your inbox keeps trying. What waits can expire, or be dropped if you quit.\n  To go on without {who}:  revoke {who}",
            who = self.who(pairing_id),
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn waits_for_leaving(&mut self, pairing_id: &str, project: &str) {
        let who = self.who(pairing_id);
        self.say(format!("* {}", crate::share::using::missing(project, &who)));
    }

    fn waits_no_more(&mut self) {
        self.say("* Your inbox sends and receives again.");
    }

    /// Never question or answer text (agent requester H5, AR8): the contact, the owner's
    /// template and the grant's purpose (v0.2.1).
    fn agent_event(&mut self, event: AgentEvent) {
        let line = match event {
            AgentEvent::Asked {
                pairing_id,
                request_id,
                template,
                purpose,
                ..
            } => {
                let who = self.who(&pairing_id);
                if self.agent_asked.len() >= AGENT_ASKED_KEPT {
                    self.agent_asked.pop_front();
                }
                self.agent_asked.push_back((request_id, pairing_id));
                format!(
                    "* Your agent asked {who}, with your template {} (grant: {}).",
                    inert(&template),
                    inert(&purpose)
                )
            }
            AgentEvent::HandedOff { request_id } => format!(
                "* {}'s answer was handed to your agent.",
                self.agent_asked_whom(&request_id)
            ),
            AgentEvent::GrantReport(end) => {
                let who = self.who(&end.peer);
                format!(
                    "* Final report for {}: {}",
                    inert(&end.grant),
                    grant_end_line(&end, &who).trim_start_matches("Grant ended. ")
                )
            }
            AgentEvent::NotHandedOff { request_id } => format!(
                "* {}'s answer could not be handed to your agent:\n  its session had ended. The answer was discarded.",
                self.agent_asked_whom(&request_id)
            ),
            AgentEvent::LateAnswerDiscarded { request_id } => format!(
                "* {}'s answer arrived after your agent's session had ended.\n  It was discarded.",
                self.agent_asked_whom(&request_id)
            ),
            // The attempted action first, then what is not known, and what follows.
            AgentEvent::Uncertain { request_id } => {
                let who = self.agent_asked_whom(&request_id);
                let (who, again) = if who == AGENT_ASKED_UNKNOWN {
                    ("a contact".to_owned(), "that contact".to_owned())
                } else {
                    (who.clone(), who)
                };
                format!(
                    "* Your agent tried to ask {who}.\n  The relay did not confirm whether the question was sent.\n  Your inbox will not send it again by itself.\n  If your agent asks again, {again} may get the question twice."
                )
            }
        };
        self.say(line);
    }

    fn committed(&mut self, pairing_id: &str, request_id: &str) {
        self.asks_pending.remove(request_id);
        let who = self.who(pairing_id);
        // How long it stays open: its validity as asked (kept with its text, or still
        // being accepted).
        let minutes = self
            .asked_text
            .get(request_id)
            .map(|(_, minutes)| *minutes)
            .or_else(|| {
                self.asking
                    .as_ref()
                    .filter(|(id, ..)| id == request_id)
                    .map(|(_, _, minutes, _)| *minutes)
            });
        let open = match minutes {
            Some(minutes) => format!("\n  It stays open for {}.", minutes_said(minutes)),
            None => String::new(),
        };
        self.say(format!(
            "Asked {who}. No answer yet: {who} may need to approve it.{open}\n  The answer will appear here. If you close this inbox first,\n  you will not see it."
        ));
    }

    fn question_on_its_way(&mut self, pairing_id: &str, request_id: &str, until: OffsetDateTime) {
        let typed = self.asked_at.iter().find(|(id, _)| id == request_id);
        let saved = SavedAsk {
            pairing_id: pairing_id.to_owned(),
            at: typed.map_or_else(OffsetDateTime::now_utc, |(_, at)| *at),
            until,
            due: tokio::time::Instant::now() + UNCONFIRMED_AFTER,
            told: false,
            relayed: false,
        };
        self.asks_saved.insert(request_id.to_owned(), saved);
    }

    /// Said only if it was said before that the relay had not confirmed it; while the inbox asks
    /// something here, after that.
    fn question_relayed(&mut self, _pairing_id: &str, request_id: &str) {
        match self.asks_saved.get_mut(request_id) {
            Some(ask) if ask.told => ask.relayed = true,
            _ => {
                self.asks_saved.remove(request_id);
            }
        }
        if self.waiting.is_none() && self.pairing.is_none() {
            self.tell_asks_relayed();
        }
    }

    /// The owner's question whose send is not known: what was attempted, then what is not
    /// known and what follows. The relay's own reason is not repeated.
    fn uncertain(&mut self, pairing_id: &str, request_id: &str, _why: &str) {
        self.asks_pending.remove(request_id);
        let who = self.who(pairing_id);
        let asked = match self.question_words(request_id) {
            Some(words) if words.starts_with('"') => format!("You tried to ask {who} {words}."),
            Some(time) => format!(
                "You tried to ask {who} a question at {}.",
                time.trim_start_matches("of ")
            ),
            None => format!("You tried to ask {who} a question."),
        };
        self.forget_question(request_id);
        self.say(format!(
            "* {asked}\n  The relay did not confirm whether the question was sent.\n  Your inbox will not send it again by itself.\n  If you ask again, {who} may get it twice."
        ));
    }

    fn question_closed(&mut self, pairing_id: &str, request_id: &str, timed_out: bool) {
        self.asks_pending.remove(request_id);
        self.asks_saved.remove(request_id);
        // What is kept of the question goes with it. Its time ran out: said, with its text
        // if it was kept (golden path, step 5). Gone with its pairing: nothing is said here.
        let kept = self.asked_text.get(request_id).cloned();
        self.forget_question(request_id);
        if !timed_out {
            return;
        }
        let who = self.who(pairing_id);
        let line = match kept {
            Some((text, minutes)) => format!(
                "* Your question to {who} \"{}\" got no answer before\n  its time ran out ({}).\n  {who} may not have seen it. Ask again if you still need it.",
                inert(&text),
                minutes_said(minutes)
            ),
            None => format!(
                "* Your question to {who} got no answer before\n  its time ran out.\n  {who} may not have seen it. Ask again if you still need it."
            ),
        };
        self.say(line);
    }

    fn unsent(&mut self, pairing_id: &str, request_id: &str, why: &str) {
        self.asks_pending.remove(request_id);
        let line = self.question_line(pairing_id, request_id, "was not sent", why);
        self.forget_question(request_id);
        self.say(format!("{line}\n  Ask again."));
    }
}

// ---- the command line ------------------------------------------------------------------------

pub const USAGE: &str = "\
Usage: agent-inbox setup
       agent-inbox --dir <directory> <command>

  setup                           sets up an inbox, asking one question at a time
  pair invite [--minutes <n>] [--out <file>]
                                  writes an invite (to a file with --out) and prints its
                                  code, to read to the other person on a call
  pair accept [<file>] [--out <file>]
                                  accepts an invite once its code is compared, and
                                  writes the acceptance (acceptance.aip by default when
                                  the invite came as a file) and its code
  pair confirm [<file>]           confirms with the acceptance once its code is compared
  status                          the inbox, whether its relay answers, and its
                                  pairings; asks no secret and changes nothing
  run [--agent-endpoint <dir>]    the live agent; type 'help' in it. With
                                  --agent-endpoint, an AI agent on this machine may
                                  ask through grants you give (no isolation: it runs
                                  as you); see docs/spec/v0.1/agent-requester.md
  run --agent                     the same, with the endpoint in the inbox folder
  connect claude                  checks run --agent's endpoint and the program's path,
  connect codex --user-wide       then prints the harness's own command to add the
                                  bridge (Codex: user-wide); writes no configuration
  rule add                        writes a rule (rules.json) by asking, at your
  fact add                        terminal; a fact (facts.json) the same way. run
                                  must be stopped; the old file is kept as .bak
  rules                           the rules, numbered, in words
  facts                           the facts, numbered: never their text
  template add                    a template for your AI agent (templates.json), the
                                  same way
  templates                       the templates, numbered, each input marked
  rule remove <n>                 removes rule, fact or template <n> of its listing,
  fact remove <n>                 after showing it and asking
  template remove <n>

Your inbox's passphrase and the relay account password are asked for on the
terminal.

For scripts and agent harnesses:
  init --relay <http://127.0.0.1:port> --user <name> [--device <ID>]
                                  makes an inbox without questions
  init --relay <relay> --user <@name:server> --existing-account
                                  the same from an account made for this inbox alone,
                                  named by its full Matrix ID (logs in, adds a device,
                                  publishes its identity)
  init --relay <https://relay> --user <name> [--relay-ca <file> --relay-ca-sha256 <hex>]
                                  the same with a relay over HTTPS; --relay-ca pins its
                                  private CA, once its SHA-256 is confirmed
  relay-ca replace <file> [--relay-ca-sha256 <hex>]
                                  replaces that pinned CA (rotated); sends nothing
  bridge --socket <path> --owner-uid <n>
                                  the MCP bridge an agent harness starts (no --dir;
                                  synthetic data only, no isolation)
  self-install --to <dir> --program-sha256 <hex> --notices-sha256 <hex>
                                  run by the installer only: the staged program puts
                                  itself in <dir>, which must not exist, once its two
                                  files match the SHA-256 given (no --dir; not as root)
  first-start                     run by the installer only: says how to open the inbox,
                                  and starts setup when there is a person and no inbox
  pair accept and pair confirm, without a file, read standard input. Without an owner
  terminal (--json, --non-interactive), give them --code <25 digits> (the code the
  sender gave over a channel that authenticates them) or --trust-channel (the file's
  own channel does; nothing is compared).
  With --text, pair invite and pair accept print a block to paste into a chat instead
  of a file, and pair accept and pair confirm take such a block pasted at the terminal;
  the codes are compared on a call exactly as for a file.
  A secret manager may put the two secrets into this process's environment as
  AGENT_INBOX_STORE_PASSPHRASE and AGENT_INBOX_ACCOUNT_PASSWORD, and a relay operator's
  invitation, when the relay asks for one, as AGENT_INBOX_REGISTRATION_TOKEN. They are
  not accepted as arguments and are not read from files.
  --json              the result as one JSON object on standard output; a failure as
                      one JSON object on standard error (init, pair and run; run's
                      decisions stay on its terminal). This is the owner's own
                      automation: it names the account and the pairing; it is not for an
                      agent requester.
  --non-interactive   never opens the terminal: a secret that is not in the environment
                      is refused at once, by name.
  run --json          standard input (a pipe): JSON listing requests, one per line;
                      standard output: their JSON answers only (docs/cli.md).
  --help --json       the command line, run's commands, the exit codes and the secret
                      variables as one JSON object.
Exit codes: 0 done, 1 refused (usage, input, rule), 2 relay unreachable, 3 secret
missing or wrong, 4 store in use by another process.";

/// `agent-inbox bridge --socket <path> --owner-uid <n>`: the agent harness's MCP
/// bridge (agent requester section 4). It takes nothing else: no `--dir`, no secret.
pub fn parse_bridge(args: &[String]) -> Result<(PathBuf, u32), Failure> {
    let mut socket = None;
    let mut owner = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--socket" | "--owner-uid" => {
                let Some(value) = rest.next() else {
                    return fail(format!("{arg} needs a value"));
                };
                if arg == "--socket" {
                    socket = Some(PathBuf::from(value));
                } else {
                    owner = Some(
                        value
                            .parse::<u32>()
                            .map_err(|_| Failure::refused("--owner-uid is a number"))?,
                    );
                }
            }
            other => {
                return fail(format!(
                    "{} is not an option of bridge",
                    other.split('=').next().unwrap_or_default()
                ))
            }
        }
    }
    match (socket, owner) {
        (Some(socket), Some(owner)) => Ok((socket, owner)),
        _ => fail("bridge needs --socket and --owner-uid"),
    }
}

/// One option of a command: its flag, the kind of value it takes, if any, whether it must
/// be given, and whether it belongs to the agent endpoint (Linux and macOS only).
#[derive(Debug, Clone, Copy)]
pub struct CliOption {
    pub flag: &'static str,
    pub value: Option<&'static str>,
    pub required: bool,
    pub endpoint_only: bool,
}

/// One command of the program. The command-line parser validates commands, options,
/// required options, valued flags and modes against these tables, and `--help --json`
/// prints them. `bridge` has its own parser (`parse_bridge`), which a test checks against
/// its entry. `stdin`, `json` and `about` are descriptions: `json`, the fields of the
/// command's `--json` result, is checked by a test that runs the program.
#[derive(Debug, Clone, Copy)]
pub struct CliCommand {
    pub path: &'static [&'static str],
    /// One word after the command that is not an option, if it takes one, as shown
    /// (`[<file>]`: optional).
    pub operand: Option<&'static str>,
    /// Whether it takes `--dir` (and needs it): every command but `setup`, which asks
    /// for the folder, and `bridge`.
    pub dir: bool,
    /// Whether the command belongs to the agent endpoint: it exists on Linux and macOS
    /// only, and elsewhere it is refused.
    pub endpoint_only: bool,
    pub options: &'static [CliOption],
    /// Whether `--json` and `--non-interactive` apply.
    pub modes: bool,
    /// What it reads from standard input, if anything.
    pub stdin: Option<&'static str>,
    pub json: &'static [&'static str],
    pub about: &'static str,
}

/// `--dir`, which every command but `bridge` needs.
pub const DIR: CliOption = CliOption {
    flag: "--dir",
    value: Some("<directory>"),
    required: true,
    endpoint_only: false,
};

pub const COMMANDS: &[CliCommand] = &[
    CliCommand {
        path: &["init"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[
            CliOption { flag: "--relay", value: Some("<https://relay or http://127.0.0.1:port>"), required: true, endpoint_only: false },
            CliOption { flag: "--user", value: Some("<name>"), required: true, endpoint_only: false },
            CliOption { flag: "--device", value: Some("<ID>"), required: false, endpoint_only: false },
            CliOption { flag: "--existing-account", value: None, required: false, endpoint_only: false },
            CliOption { flag: "--relay-ca", value: Some("<file>"), required: false, endpoint_only: false },
            CliOption { flag: "--relay-ca-sha256", value: Some("<64 hex digits>"), required: false, endpoint_only: false },
        ],
        modes: true,
        stdin: None,
        json: &["userId", "deviceId", "relay"],
        about: "creates the agent in the directory and its account on the relay",
    },
    CliCommand {
        path: &["pair", "invite"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[
            CliOption { flag: "--minutes", value: Some("<n>"), required: false, endpoint_only: false },
            CliOption { flag: "--out", value: Some("<file>"), required: false, endpoint_only: false },
            CliOption { flag: "--text", value: None, required: false, endpoint_only: false },
        ],
        modes: true,
        stdin: None,
        json: &["invite", "text", "code", "file"],
        about: "writes an invite to give to the other owner (to a file with --out), and its code to read to them",
    },
    CliCommand {
        path: &["pair", "accept"],
        operand: Some("[<file>]"),
        dir: true,
        endpoint_only: false,
        options: &[
            CliOption { flag: "--out", value: Some("<file>"), required: false, endpoint_only: false },
            CliOption { flag: "--code", value: Some("<25 digits>"), required: false, endpoint_only: false },
            CliOption { flag: "--trust-channel", value: None, required: false, endpoint_only: false },
            CliOption { flag: "--text", value: None, required: false, endpoint_only: false },
        ],
        modes: true,
        stdin: Some(
            "the invite, when no file is named; with --json or --non-interactive, from a pipe or a file, never a terminal",
        ),
        json: &["pairing", "acceptance", "text", "code", "file", "basis"],
        about: "accepts an invite after its code is compared; writes the acceptance to give back, and its code",
    },
    CliCommand {
        path: &["pair", "confirm"],
        operand: Some("[<file>]"),
        dir: true,
        endpoint_only: false,
        options: &[
            CliOption { flag: "--code", value: Some("<25 digits>"), required: false, endpoint_only: false },
            CliOption { flag: "--trust-channel", value: None, required: false, endpoint_only: false },
            CliOption { flag: "--text", value: None, required: false, endpoint_only: false },
        ],
        modes: true,
        stdin: Some(
            "the acceptance, when no file is named; with --json or --non-interactive, from a pipe or a file, never a terminal",
        ),
        json: &["pairing", "basis"],
        about: "confirms the pairing with the acceptance, after its code is compared",
    },
    CliCommand {
        path: &["setup"],
        operand: None,
        dir: false,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "sets up an inbox by asking one question at a time, each checked as it is answered",
    },
    CliCommand {
        path: &["relay-ca", "replace"],
        operand: Some("<file>"),
        dir: true,
        endpoint_only: false,
        options: &[CliOption { flag: "--relay-ca-sha256", value: Some("<64 hex digits>"), required: false, endpoint_only: false }],
        modes: true,
        stdin: None,
        json: &["relayCaSha256"],
        about: "replaces the pinned CA of an https:// relay (its operator rotated it), once its SHA-256 is confirmed; asks the passphrase only, sends nothing",
    },
    CliCommand {
        path: &["status"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: true,
        stdin: None,
        json: &["inbox", "user", "relay", "relayAnswers", "pairings"],
        about: "shows the inbox, whether its relay answers, and its pairings; asks no secret and changes nothing",
    },
    CliCommand {
        path: &["run"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[
            CliOption { flag: "--agent", value: None, required: false, endpoint_only: true },
            CliOption { flag: "--agent-endpoint", value: Some("<dir>"), required: false, endpoint_only: true },
        ],
        modes: true,
        stdin: Some(
            "listing requests only, when it is not a terminal: held, rules, peers, grants (and help) as words, or with --json one JSON object per line, {\"command\": ..., \"id\": ...}",
        ),
        json: &["type", "items", "id"],
        about: "the live agent; its commands are typed on the controlling terminal. With --json, standard output carries one JSON object per line: each listing asked for, or an error",
    },
    CliCommand {
        path: &["connect"],
        operand: Some("<claude|codex>"),
        dir: true,
        endpoint_only: true,
        options: &[CliOption { flag: "--user-wide", value: None, required: false, endpoint_only: true }],
        modes: false,
        stdin: None,
        json: &[],
        about: "checks that the inbox's agent endpoint (run --agent) answers, checks the program's path, and prints the harness's own command to add the bridge; writes no harness configuration",
    },
    CliCommand {
        path: &["rule", "add"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "writes a rule (rules.json) by asking, at your terminal, which peer may ask what about which project, and what happens to each question; run must be stopped",
    },
    CliCommand {
        path: &["rule", "remove"],
        operand: Some("<n>"),
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "removes rule <n> of the rules listing, after showing it and asking; run must be stopped",
    },
    CliCommand {
        path: &["rules"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "lists rules.json's rules, one numbered line each, in words",
    },
    CliCommand {
        path: &["fact", "add"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "writes a fact (facts.json) by asking, at your terminal, for its project, text, request types, source label and date; run must be stopped",
    },
    CliCommand {
        path: &["fact", "remove"],
        operand: Some("<n>"),
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "removes entry <n> of the facts listing, after showing it and asking; run must be stopped",
    },
    CliCommand {
        path: &["facts"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "lists facts.json's entries, one numbered line each: project, request types, source label and whether checked, never the fact's text",
    },
    CliCommand {
        path: &["template", "add"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "writes a template (templates.json) for your AI agent by asking, at your terminal, for its ID, request type, project, question and the kind of each input; run must be stopped",
    },
    CliCommand {
        path: &["template", "remove"],
        operand: Some("<n>"),
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "removes entry <n> of the templates listing, after showing it and asking; run must be stopped",
    },
    CliCommand {
        path: &["templates"],
        operand: None,
        dir: true,
        endpoint_only: false,
        options: &[],
        modes: false,
        stdin: None,
        json: &[],
        about: "lists templates.json's entries, one numbered line each, the question with each input marked",
    },
];

/// `bridge`, the MCP bridge an agent harness starts: no `--dir`, no secret.
pub const BRIDGE: CliCommand = CliCommand {
    path: &["bridge"],
    operand: None,
    dir: false,
    endpoint_only: true,
    options: &[
        CliOption {
            flag: "--socket",
            value: Some("<path>"),
            required: true,
            endpoint_only: false,
        },
        CliOption {
            flag: "--owner-uid",
            value: Some("<n>"),
            required: true,
            endpoint_only: false,
        },
    ],
    modes: false,
    stdin: Some("MCP messages from the agent harness"),
    json: &[],
    about: "the MCP bridge an agent harness starts (synthetic data only, no isolation)",
};

/// `self-install`, the staged program installing itself (Decision 016, 3): no `--dir`, no
/// secret, no network. Its own parser and checks are `crate::selfinstall`'s.
pub const SELF_INSTALL: CliCommand = CliCommand {
    path: &["self-install"],
    operand: None,
    dir: false,
    endpoint_only: true,
    options: &[
        CliOption {
            flag: "--to",
            value: Some("<dir>"),
            required: true,
            endpoint_only: false,
        },
        CliOption {
            flag: "--program-sha256",
            value: Some("<64 hex digits>"),
            required: true,
            endpoint_only: false,
        },
        CliOption {
            flag: "--notices-sha256",
            value: Some("<64 hex digits>"),
            required: true,
            endpoint_only: false,
        },
    ],
    modes: false,
    stdin: None,
    json: &[],
    about: "run by the installer only, never as root: the staged program checks its own staging folder and the destination's folders, copies its two files next to the destination and checks their SHA-256 against the ones given, runs the copy once, and puts it in place with an exclusive rename; refuses an existing destination",
};

/// `first-start`, the installer's last step (Decision 016): no `--dir`, no option.
pub const FIRST_START: CliCommand = CliCommand {
    path: &["first-start"],
    operand: None,
    dir: false,
    endpoint_only: true,
    options: &[],
    modes: false,
    stdin: None,
    json: &[],
    about: "run by the installer only, once the program is in place: says that it is installed and the line that opens the inbox; starts setup only in the foreground of a terminal, with no secret in the environment and nothing in the default folder yet; never opens an inbox that is there",
};

/// The exit codes, as `Exit` defines them; 0 is success.
pub const EXIT_CODES: &[(u8, &str)] = &[
    (0, "done"),
    (Exit::Refused as u8, "refused: usage, input or a rule"),
    (Exit::Unavailable as u8, "the relay could not be reached"),
    (Exit::Secret as u8, "a secret is missing or wrong"),
    (Exit::Busy as u8, "the store is in use by another process"),
];

/// Whether `flag` takes a value, by the tables.
/// An option that takes no value (`--trust-channel`).
fn is_switch(flag: &str) -> bool {
    COMMANDS
        .iter()
        .flat_map(|c| c.options)
        .any(|o| o.flag == flag && o.value.is_none())
}

fn takes_value(flag: &str) -> bool {
    flag == DIR.flag
        || COMMANDS
            .iter()
            .flat_map(|c| c.options)
            .any(|o| o.flag == flag && o.value.is_some())
}

/// `agent-inbox --help --json`: the command line, the run loop's commands, the exit codes
/// and the secret variables, from the same tables the parsers use. Needs no directory,
/// store or network.
pub fn help_json() -> Value {
    let here =
        |endpoint_only: bool| !endpoint_only || cfg!(any(target_os = "linux", target_os = "macos"));
    let option = |o: &CliOption| {
        let mut v = json!({ "flag": o.flag, "required": o.required });
        if let Some(value) = o.value {
            v["value"] = json!(value);
        }
        v
    };
    let command = |c: &CliCommand, dir: bool| {
        json!({
            "path": c.path,
            "operand": c.operand,
            "dir": dir,
            "options": c.options.iter().filter(|o| here(o.endpoint_only)).map(option).collect::<Vec<_>>(),
            "modes": c.modes,
            "stdin": c.stdin,
            "json": if c.modes { json!({ "ok": c.json, "error": ["error", "exit", "code"] }) } else { Value::Null },
            "about": c.about,
        })
    };
    // run --json answers in the loop as well: a refused or malformed request, and each
    // listing with exactly its fields (the constants the answers are built and tested
    // against).
    let command = |c: &CliCommand, dir: bool| {
        let mut v = command(c, dir);
        if c.path == ["run"] && c.modes {
            v["json"]["requestError"] = json!(["type", "error", "id"]);
            v["json"]["warning"] = json!(WARNING_FIELDS);
            v["json"]["listings"] = json!({
                "held": HELD_FIELDS,
                "rules": RULE_FIELDS,
                "peers": PEER_FIELDS,
                "grants": GRANT_FIELDS,
            });
        }
        v
    };
    json!({
        "program": "agent-inbox",
        "version": env!("CARGO_PKG_VERSION"),
        // What this build offers: the agent endpoint's command and option (Linux and macOS
        // only) are left out elsewhere.
        "platform": std::env::consts::OS,
        "dir": option(&DIR),
        "modes": [
            { "flag": "--json", "about": "the result as one JSON object on standard output; a failure as one JSON object on standard error" },
            { "flag": "--non-interactive", "about": "never opens the terminal: a secret not in the environment is refused at once" },
        ],
        "commands": COMMANDS
            .iter()
            .map(|c| (c, c.dir))
            .chain([
                (&BRIDGE, false),
                (&SELF_INSTALL, false),
                (&FIRST_START, false),
            ])
            .filter(|(c, _)| here(c.endpoint_only))
            .map(|(c, dir)| command(c, dir))
            .collect::<Vec<_>>(),
        "runCommands": RUN_COMMANDS
            .iter()
            .map(|c| {
                // As for the commands above: what standard input does with it, or null.
                let stdin = c
                    .machine
                    .then_some("may also be given on standard input; answered on standard output");
                json!({ "name": c.name, "args": c.args, "stdin": stdin, "about": c.about })
            })
            .collect::<Vec<_>>(),
        "exitCodes": EXIT_CODES
            .iter()
            .map(|(code, about)| json!({ "code": code, "about": about }))
            .collect::<Vec<_>>(),
        "environment": [STORE_PASSPHRASE, ACCOUNT_PASSWORD, REGISTRATION_TOKEN],
        "usage": usage_codes(),
    })
}

/// How a received invite or acceptance is checked before anything is done with it
/// (Decision 002, 3b and 3c).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairCheck {
    /// The person at the owner's terminal compares the code aloud and answers y/N.
    Ask,
    /// As [`PairCheck::Ask`], after a block pasted there: an empty answer is asked about
    /// once more by the terminal's reader ([`PasteTerminal::answer`]), so the question does
    /// not offer Return as a no.
    AskPasted,
    /// The expected code, from the expected sender over a channel that authenticates
    /// them and protects integrity, independently of the file's channel.
    Code(crate::pairfile::Code),
    /// The caller asserts that the file's channel itself authenticates the sender and
    /// protects integrity (P2). Nothing is verified.
    TrustChannel,
}

impl PairCheck {
    /// The same check once the block was pasted at the terminal.
    pub fn after_paste(self) -> Self {
        match self {
            Self::Ask => Self::AskPasted,
            other => other,
        }
    }
}

/// The parsed command line.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    Init {
        relay: String,
        user: String,
        device: String,
        /// `--existing-account`: log in to an account made for this inbox instead of
        /// registering one (Decision 009, 2b); the device is then always a new random one.
        existing_account: bool,
        /// `--relay-ca`: the private CA the relay's certificate chains to (Decision 004).
        relay_ca: Option<PathBuf>,
        relay_ca_sha256: Option<String>,
    },
    /// `relay-ca replace <file>` (Decision 004, 3c).
    RelayCaReplace {
        file: PathBuf,
        relay_ca_sha256: Option<String>,
    },
    PairInvite {
        minutes: u64,
        out: Option<PathBuf>,
        /// `--text`: the invite as a text block to paste (Decision 011, A).
        text: bool,
    },
    PairAccept {
        input: Option<PathBuf>,
        out: Option<PathBuf>,
        check: PairCheck,
        /// `--text`: the invite pasted as a text block, and the acceptance given as one.
        text: bool,
    },
    PairConfirm {
        input: Option<PathBuf>,
        check: PairCheck,
        /// `--text`: the acceptance pasted as a text block.
        text: bool,
    },
    Run {
        agent_endpoint: Option<PathBuf>,
        /// `--agent`: the endpoint in the inbox folder's `agent` directory.
        agent: bool,
    },
    /// `connect claude|codex [--user-wide]` (Decision 003).
    Connect {
        harness: String,
        user_wide: bool,
    },
    Status,
    Setup,
    /// `rule add`, `rule remove <n>`, `rules`, `fact add`, `fact remove <n>`, `facts`
    /// (Decision 007).
    RuleAdd,
    RuleRemove(String),
    Rules,
    FactAdd,
    FactRemove(String),
    Facts,
    /// `template add`, `template remove <n>`, `templates` (Decision 007, PR 2).
    TemplateAdd,
    TemplateRemove(String),
    Templates,
}

/// Parses the arguments after the program name. Anything that looks like a secret on
/// the command line is refused rather than used.
/// How a command talks to its caller (#71): `--json` prints the result as one JSON object
/// on standard output (messages go to standard error), and `--non-interactive` never opens
/// the terminal: no prompt, and a secret that is not in the environment fails at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub json: bool,
    pub non_interactive: bool,
}

/// The mode the arguments ask for, by exactly the rules of [`parse`] (a valued option's
/// value is never an option), also when the arguments are otherwise refused: `main` uses
/// it to print a failure as JSON or as text.
pub fn requested_mode(args: &[String]) -> Mode {
    let mut mode = Mode::default();
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => mode.json = true,
            "--non-interactive" => mode.non_interactive = true,
            flag if takes_value(flag) && rest.peek().is_some_and(|v| !v.starts_with("--")) => {
                rest.next();
            }
            _ => {}
        }
    }
    mode
}

pub fn parse(args: &[String]) -> Result<(PathBuf, Invocation, Mode), Failure> {
    let mut dir = None;
    let mut options = std::collections::BTreeMap::new();
    let mut words = Vec::new();
    let mut mode = Mode::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => mode.json = true,
            "--non-interactive" => mode.non_interactive = true,
            flag if is_switch(flag) => {
                options.insert(flag, String::new());
            }
            flag if takes_value(flag) => {
                // A value never starts with "--": otherwise a missing value would take
                // the next option (--json, --non-interactive) as data and lose it.
                let Some(value) = rest.next().filter(|v| !v.starts_with("--")) else {
                    return fail(format!(
                        "{arg} needs a value (a value cannot start with --; for such a path, write ./--name)"
                    ));
                };
                if arg == "--dir" {
                    dir = Some(PathBuf::from(value));
                } else {
                    options.insert(arg.as_str(), value.clone());
                }
            }
            other if other.starts_with('-') => {
                return fail(format!(
                    "{} is not an option; secrets are never given as options",
                    other.split('=').next().unwrap_or_default()
                ))
            }
            word => words.push(word),
        }
    }
    // The line that reopens an inbox (Decision 015, 1): `--dir <folder>` and nothing else
    // opens its session, as `run` does.
    if words.is_empty() && options.is_empty() && !mode.json && !mode.non_interactive {
        if let Some(dir) = dir {
            return Ok((
                dir,
                Invocation::Run {
                    agent_endpoint: None,
                    agent: false,
                },
                mode,
            ));
        }
    }
    // The command and its options must be in the table. A command that takes an
    // operand may be followed by one more word.
    let Some(spec) = COMMANDS.iter().find(|c| {
        c.path == words.as_slice()
            || (c.operand.is_some()
                && words.len() == c.path.len() + 1
                && c.path == &words[..c.path.len()])
    }) else {
        return fail("unknown command");
    };
    let operand = words.get(spec.path.len()).map(PathBuf::from);
    let dir = match (dir, spec.dir) {
        (Some(dir), true) => dir,
        (None, true) => return fail("--dir is required"),
        (Some(_), false) => {
            return fail(format!(
                "{} takes no --dir: it asks for the folder",
                spec.path.join(" ")
            ))
        }
        (None, false) => PathBuf::new(),
    };
    if options
        .keys()
        .any(|flag| !spec.options.iter().any(|o| o.flag == *flag))
    {
        return fail("an option was given that this command does not take");
    }
    let required: Vec<&str> = spec
        .options
        .iter()
        .filter(|o| o.required)
        .map(|o| o.flag)
        .collect();
    if required.iter().any(|flag| !options.contains_key(flag)) {
        return fail(format!(
            "{} needs {}",
            spec.path.join(" "),
            required.join(" and ")
        ));
    }
    if !spec.modes && (mode.json || mode.non_interactive) {
        // run's machine channel and its terminal-only owner decisions come next (#71).
        return fail(format!(
            "--json and --non-interactive are not available for {} yet",
            spec.path.join(" ")
        ));
    }
    let mut take = |name: &str| options.remove(name);
    let mut check = || -> Result<PairCheck, Failure> {
        match (take("--code"), take("--trust-channel")) {
            (Some(_), Some(_)) => fail("give --code or --trust-channel, not both"),
            (Some(code), None) => crate::pairfile::Code::parse(&code)
                .map(PairCheck::Code)
                .ok_or_else(|| {
                    Failure::refused(
                        "--code is 25 digits, together or in five groups of five separated by single spaces",
                    )
                }),
            (None, Some(_)) => Ok(PairCheck::TrustChannel),
            (None, None) => Ok(PairCheck::Ask),
        }
    };
    let invocation = match spec.path {
        ["init"] => {
            let (Some(relay), Some(user)) = (take("--relay"), take("--user")) else {
                return fail("init needs --relay and --user");
            };
            let relay_ca = take("--relay-ca").map(PathBuf::from);
            let relay_ca_sha256 = take("--relay-ca-sha256");
            if relay_ca.is_none() && relay_ca_sha256.is_some() {
                return fail("--relay-ca-sha256 goes with --relay-ca");
            }
            let existing_account = take("--existing-account").is_some();
            let device = take("--device");
            if existing_account && device.is_some() {
                return fail(
                    "--existing-account makes a new device of its own; --device goes with a new account",
                );
            }
            if existing_account {
                existing_account_id(&user)?;
            }
            Invocation::Init {
                relay,
                user,
                device: device.unwrap_or_else(|| "AGENTINBOX".into()),
                existing_account,
                relay_ca,
                relay_ca_sha256,
            }
        }
        ["relay-ca", "replace"] => Invocation::RelayCaReplace {
            file: operand
                .ok_or_else(|| Failure::refused("relay-ca replace needs the CA's file"))?,
            relay_ca_sha256: take("--relay-ca-sha256"),
        },
        ["pair", "invite"] => {
            let minutes = match take("--minutes") {
                Some(m) => m
                    .parse()
                    .map_err(|_| Failure::refused("--minutes is a number"))?,
                None => 10,
            };
            let out = take("--out").map(PathBuf::from);
            let text = pasted_text(take("--text").is_some(), mode, out.is_some(), false)?;
            Invocation::PairInvite { minutes, out, text }
        }
        ["pair", "accept"] => {
            let check = check()?;
            let out = take("--out").map(PathBuf::from);
            let text = take("--text").is_some();
            let text = pasted_text(text, mode, out.is_some(), operand.is_some())?;
            Invocation::PairAccept {
                input: operand,
                out,
                check,
                text,
            }
        }
        ["pair", "confirm"] => {
            let check = check()?;
            let text = take("--text").is_some();
            let text = pasted_text(text, mode, false, operand.is_some())?;
            Invocation::PairConfirm {
                input: operand,
                check,
                text,
            }
        }
        ["status"] => Invocation::Status,
        ["setup"] => Invocation::Setup,
        ["run"] => {
            let agent = take("--agent").is_some();
            let agent_endpoint = take("--agent-endpoint").map(PathBuf::from);
            if agent && agent_endpoint.is_some() {
                return fail("give --agent or --agent-endpoint, not both");
            }
            Invocation::Run {
                agent_endpoint,
                agent,
            }
        }
        ["connect"] => {
            let harness = match operand.as_deref().and_then(Path::to_str) {
                Some(word @ ("claude" | "codex")) => word.to_owned(),
                _ => return fail("connect needs the harness: claude or codex"),
            };
            Invocation::Connect {
                harness,
                user_wide: take("--user-wide").is_some(),
            }
        }
        ["rule", "add"] => Invocation::RuleAdd,
        ["fact", "add"] => Invocation::FactAdd,
        ["rules"] => Invocation::Rules,
        ["facts"] => Invocation::Facts,
        ["template", "add"] => Invocation::TemplateAdd,
        ["templates"] => Invocation::Templates,
        [noun @ ("rule" | "fact" | "template"), "remove"] => {
            let n = operand
                .as_deref()
                .and_then(Path::to_str)
                .ok_or_else(|| {
                    Failure::refused(format!("{noun} remove needs the number of a {noun}"))
                })?
                .to_owned();
            match *noun {
                "rule" => Invocation::RuleRemove(n),
                "fact" => Invocation::FactRemove(n),
                _ => Invocation::TemplateRemove(n),
            }
        }
        _ => return fail("unknown command"),
    };
    if !options.is_empty() {
        return fail("an option was given that this command does not take");
    }
    Ok((dir, invocation, mode))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "cli_link_tests.rs"]
mod link_tests;

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "cli_bell_tests.rs"]
mod bell_tests;

/// Messages whose key did not come. Neither from whom nor when: nobody vouches for either.
fn given_up_text(how_many: usize) -> &'static str {
    match how_many {
        1 => "* A message could not be read in time. Your inbox gave up on it.\n  If you are waiting for something, ask that person.",
        _ => "* One or more messages could not be read in time. Your inbox gave up on them.\n  If you are waiting for something, ask that person.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// connect's advice for a refused program path (evaluation 007): install a private copy,
    /// made private first; once it is that copy, take group/other write off the part that
    /// failed; never an install of the copy onto itself; nothing for what chmod cannot fix.
    /// connect in an inbox whose own endpoint path would not fit: the typed code, and
    /// connect's way out (a shorter inbox path, or the bridge by hand), never run's.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn connect_says_its_own_way_out_of_a_long_path() {
        let deep = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("connect-long-{}", std::process::id()))
            .join("d".repeat(110));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("config.json"), b"{}").unwrap();
        // SAFETY: getuid cannot fail and has no preconditions.
        let me = unsafe { libc::getuid() };
        let refused = connect(&deep, "claude", false, Path::new("/nonexistent"), me).unwrap_err();
        assert_eq!(refused.2, "agent-endpoint-path-too-long", "{}", refused.0);
        assert!(
            refused.0.contains("move the inbox to a shorter path"),
            "{}",
            refused.0
        );
        assert!(
            refused.0.contains("add the bridge to your harness by hand"),
            "{}",
            refused.0
        );
        assert!(
            !refused.0.contains("instead of --agent"),
            "run's advice: {}",
            refused.0
        );
        assert!(
            !refused.0.contains("dddddddd"),
            "the path was repeated: {}",
            refused.0
        );
        std::fs::remove_dir_all(deep.parent().unwrap()).unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn connect_advice_never_loops() {
        use crate::connect::{Spot, Unsafe};
        let home = Path::new("/home/alice");
        let trusted: Result<(), Unsafe> = Ok(());
        let t = Some(&trusted);
        let refused = |at: &str, why| Unsafe {
            at: PathBuf::from(at),
            why,
        };
        let checkout = Path::new("/home/alice/aip-pilot/target/release/agent-inbox");
        let shared = refused(
            "/home/alice/aip-pilot",
            "its group or others may write in it",
        );
        let fresh = Some([Spot::Missing; 3]);
        let advice =
            private_copy_advice(checkout, &shared, Some(home), t, true, fresh, "claude").unwrap();
        assert_eq!(
            advice,
            "Install a private copy and connect with it, with this one line (it stops at the first step that fails):\n  (umask 077 && mkdir -p ~/.local/bin) && install -m 755 /home/alice/aip-pilot/target/release/agent-inbox ~/.local/bin/agent-inbox && ~/.local/bin/agent-inbox --dir . connect claude"
        );
        // Existing private folders and an existing copy of the caller's: the same line, which
        // changes no existing permission.
        let existing = Some([Spot::Private, Spot::Private, Spot::Private]);
        assert_eq!(
            private_copy_advice(checkout, &shared, Some(home), t, true, existing, "claude")
                .unwrap(),
            advice
        );
        assert!(!advice.contains("chmod"));
        // A home (or a directory above it) that others may write in: an otherwise private
        // destination gets words only, nothing to copy.
        let open_home: Result<(), Unsafe> =
            Err(refused("/home", "its group or others may write in it"));
        for case in [
            &shared,
            &refused(
                "/home/alice/.local/bin",
                "its group or others may write in it",
            ),
        ] {
            for program in [checkout, Path::new("/home/alice/.local/bin/agent-inbox")] {
                let advice = private_copy_advice(
                    program,
                    case,
                    Some(home),
                    Some(&open_home),
                    true,
                    existing,
                    "claude",
                )
                .unwrap();
                assert!(advice.starts_with("Your home directory is not one that only you can write in (/home: its group or others may write in it), so no line is given to run."), "{advice}");
                assert!(
                    !advice.contains("\n")
                        && !advice.contains("install -m")
                        && !advice.contains("chmod"),
                    "{advice}"
                );
            }
        }
        // A destination that is not private, or not what it seems: nothing to copy.
        for (spots, named) in [
            (
                [Spot::Unsafe("it is a link"), Spot::Missing, Spot::Missing],
                "~/.local: it is a link",
            ),
            (
                [
                    Spot::Private,
                    Spot::Unsafe("its group or others may write in it"),
                    Spot::Missing,
                ],
                "~/.local/bin: its group or others may write in it",
            ),
            (
                [Spot::Private, Spot::Private, Spot::Unsafe("it is a link")],
                "~/.local/bin/agent-inbox: it is a link",
            ),
            (
                [
                    Spot::Private,
                    Spot::Unsafe("it is not yours"),
                    Spot::Missing,
                ],
                "~/.local/bin: it is not yours",
            ),
        ] {
            let advice = private_copy_advice(
                checkout,
                &shared,
                Some(home),
                t,
                true,
                Some(spots),
                "claude",
            )
            .unwrap();
            assert!(advice.contains(named), "{advice}");
            assert!(
                !advice.contains("install -m")
                    && !advice.contains("chmod")
                    && !advice.contains("\n  "),
                "{advice}"
            );
        }
        assert_eq!(
            private_copy_advice(checkout, &shared, None, None, true, None, "claude"),
            None
        );
        // Already the copy: the chmod of the part that failed to copy, then connect in words.
        let copy = Path::new("/home/alice/.local/bin/agent-inbox");
        let advice = private_copy_advice(
            copy,
            &refused(
                "/home/alice/.local/bin",
                "its group or others may write in it",
            ),
            Some(home),
            t,
            true,
            fresh,
            "codex --user-wide",
        )
        .unwrap();
        assert_eq!(
            advice,
            "This is already your private copy: take group and other write off that part:\n  chmod go-w /home/alice/.local/bin\nThen run connect again: ~/.local/bin/agent-inbox --dir . connect codex --user-wide"
        );
        assert!(!advice.contains("install") && !advice.contains("&&"));
        // Nothing the caller's chmod should touch: an access-control entry, a part that is
        // another's or a link (at_is_mine false), a directory outside the home.
        for (at, why, mine) in [
            (
                "/home/alice/.local/bin",
                "an access-control entry lets someone else write in it",
                true,
            ),
            (
                "/home/alice/.local/bin",
                "its group or others may write in it",
                false,
            ),
            ("/home", "its group or others may write in it", true),
        ] {
            assert_eq!(
                private_copy_advice(
                    copy,
                    &refused(at, why),
                    Some(home),
                    t,
                    mine,
                    fresh,
                    "claude"
                ),
                None,
                "{at} {why}"
            );
        }
    }

    /// The places the advice reads: missing, private, or why not, without following a link
    /// and without changing anything.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_copy_destination_is_read_not_changed() {
        use crate::connect::{dir_spot, file_spot, Spot};
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: getuid cannot fail and has no preconditions.
        let me = unsafe { libc::getuid() };
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("cs{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let mode =
            |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&root, 0o700);
        assert_eq!(dir_spot(&root.join("none"), me), Spot::Missing);
        assert_eq!(dir_spot(&root, me), Spot::Private);
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        mode(&open, 0o775);
        assert_eq!(
            dir_spot(&open, me),
            Spot::Unsafe("its group or others may write in it")
        );
        assert_eq!(
            std::fs::metadata(&open).unwrap().permissions().mode() & 0o777,
            0o775
        );
        let link = root.join("link");
        std::os::unix::fs::symlink("/", &link).unwrap();
        assert_eq!(dir_spot(&link, me), Spot::Unsafe("it is a link"));
        assert_eq!(file_spot(&link, me), Spot::Unsafe("it is a link"));
        assert_eq!(
            dir_spot(&root, me.wrapping_add(1)),
            Spot::Unsafe("it is not yours")
        );
        let file = root.join("agent-inbox");
        assert_eq!(file_spot(&file, me), Spot::Missing);
        std::fs::write(&file, b"synthetic").unwrap();
        assert_eq!(file_spot(&file, me), Spot::Private);
        assert_eq!(dir_spot(&file, me), Spot::Unsafe("it is not a directory"));
        assert_eq!(
            file_spot(&root, me),
            Spot::Unsafe("it is not a regular file")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The usage codes (Decision 005): the committed `docs/spec/v0.1/usage-codes.json` is
    /// exactly what the program says; codes are unique kebab-case, `other` is last; the
    /// typed agent errors map to their codes, never by their text.
    #[test]
    fn the_usage_codes_are_one_list() {
        let file: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/usage-codes.json")).unwrap();
        assert_eq!(file, usage_codes());
        let codes: Vec<&str> = ERROR_CODES.iter().map(|(c, _)| *c).collect();
        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), codes.len());
        assert_eq!(codes.last(), Some(&"other"));
        for code in &codes {
            assert!(
                code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                "{code}"
            );
        }
        for (e, code) in [
            (AgentError::StorePassphrase, "store-passphrase-wrong"),
            (AgentError::StoreBusy, "store-in-use"),
            (AgentError::UnknownInvite, "invite-used"),
            (AgentError::InviteExpired, "invite-expired"),
            (AgentError::InvalidPairingInput("x"), "pairing-file-invalid"),
            (AgentError::PairingNotActive, "pairing-not-active"),
            (
                AgentError::Transport(TransportError::Unreachable("x".into())),
                "relay-unreachable",
            ),
            (
                AgentError::Transport(TransportError::NotJson),
                "relay-not-a-relay",
            ),
            (AgentError::NoStore, "no-inbox-here"),
            (AgentError::StoreUnsafe("synthetic".into()), "store-unsafe"),
            // Local-state text that reads like a store refusal is still not one.
            (
                AgentError::State("there is no agent in this directory; must be mode 700".into()),
                "other",
            ),
            (AgentError::Halted, "other"),
        ] {
            let failure: Failure = e.into();
            assert_eq!(failure.2, code, "{}", failure.0);
            assert!(codes.contains(&failure.2));
        }
        // The store directory's own refusal, as Claimed::new words it.
        let dir = std::env::temp_dir().join(format!("aip-codes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o770)).unwrap();
        }
        let refused: Failure = crate::agent::Claimed::new(&dir, false)
            .err()
            .unwrap()
            .into();
        assert_eq!(refused.2, "store-unsafe", "{}", refused.0);
        std::fs::remove_dir_all(&dir).unwrap();
        let missing: Failure = crate::agent::Claimed::new(&dir, false)
            .err()
            .unwrap()
            .into();
        assert_eq!(missing.2, "no-inbox-here", "{}", missing.0);
        assert_eq!(Failure::refused("x").2, "other");
        assert_eq!(Failure::secret("x").2, "secret-missing");
    }

    /// The relay binding (Decision 004, 3c): a record and the configured relay must agree
    /// in scheme, host, effective port and trust; a legacy inbox is adopted only on the two
    /// literal loopback forms, from local state; anything else is refused.
    #[test]
    fn the_relay_binding_decides_before_anything_is_sent() {
        use crate::relay::{Origin, Relay, Trust};
        let relay =
            |text: &str, trust: Trust| Relay::new(Origin::parse(text).unwrap(), trust).unwrap();
        let pinned = |b: u8| Trust::Pinned {
            sha256: [b; 32],
            der: vec![b],
        };
        let record = |r: &Relay| serde_json::to_vec(&RelayBinding::of(r)).unwrap();
        let here = relay("https://relay.example", Trust::System);
        // Agreement, including the default port spelled out.
        assert_eq!(
            binding_decision(
                Some(&record(&here)),
                &relay("https://relay.example:443", Trust::System)
            )
            .unwrap(),
            None
        );
        // Any difference: scheme, host, effective port, trust mode, pinned CA.
        for other in [
            relay("https://relay.example:8443", Trust::System),
            relay("https://other.example", Trust::System),
            relay("https://relay.example", pinned(1)),
            relay("http://127.0.0.1:443", Trust::System),
        ] {
            let e = binding_decision(Some(&record(&here)), &other).unwrap_err();
            assert!(e.0.contains("nothing was sent"), "{}", e.0);
            assert_eq!(e.2, "relay-binding-mismatch", "{}", e.0);
        }
        let e = binding_decision(
            Some(&record(&relay("https://relay.example", pinned(1)))),
            &relay("https://relay.example", pinned(2)),
        )
        .unwrap_err();
        assert!(e.0.contains("pinned CA, SHA-256"), "{}", e.0);
        assert_eq!(e.2, "relay-binding-mismatch");
        // A record that cannot be read.
        assert!(binding_decision(Some(b"not json"), &here).is_err());
        assert!(binding_decision(
            Some(br#"{"version":1,"origin":"x","trust":"system","more":1}"#),
            &here
        )
        .is_err());
        // Legacy: only the two literal loopback forms are adopted, and only to be recorded.
        for text in ["http://127.0.0.1:8008", "http://[::1]:8008"] {
            let local = relay(text, Trust::System);
            assert_eq!(
                binding_decision(None, &local).unwrap(),
                Some(record(&local)),
                "{text}"
            );
        }
        for remote in [
            here.clone(),
            relay("https://relay.example", pinned(1)),
            relay("https://127.0.0.1:8448", Trust::System),
        ] {
            assert!(
                binding_decision(None, &remote).is_err(),
                "{:?}",
                remote.origin
            );
        }
    }

    /// config.json's relay with a pinned CA: the file must be there, one certificate, and
    /// hash to config.json's fingerprint; otherwise refused, never the system's trust.
    #[test]
    fn a_pinned_ca_that_is_not_as_pinned_fails_closed() {
        let dir = std::env::temp_dir().join(format!("aip-pin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let der = vec![7u8, 8, 9];
        let pem = pem_of(&der);
        let (_, sha) = crate::relay::read_ca(pem.as_bytes()).unwrap();
        let config = |sha: Option<String>| Config {
            relay: "https://relay.example".into(),
            user_id: "@a:relay.example".into(),
            device_id: "D".into(),
            relay_ca_sha256: sha,
            account_password_kept: false,
        };
        let good = config(Some(crate::relay::hex(&sha)));
        // Each refusal of the pinned CA carries relay-ca-refused (Decision 005).
        let ca_refused = |config: &Config| {
            let e = config_relay(&dir, config).unwrap_err();
            assert_eq!(e.2, "relay-ca-refused", "{}", e.0);
            e.0
        };
        // Missing.
        assert!(ca_refused(&good).contains("cannot be read"));
        // Present and matching.
        std::fs::write(dir.join(RELAY_CA_FILE), &pem).unwrap();
        assert!(matches!(
            config_relay(&dir, &good).unwrap().trust,
            crate::relay::Trust::Pinned { .. }
        ));
        // Another certificate in its place.
        std::fs::write(dir.join(RELAY_CA_FILE), pem_of(&[1, 2, 3])).unwrap();
        assert!(ca_refused(&good).contains("is not the CA config.json pins"));
        // Not PEM, and two certificates.
        std::fs::write(dir.join(RELAY_CA_FILE), b"junk").unwrap();
        ca_refused(&good);
        std::fs::write(dir.join(RELAY_CA_FILE), format!("{pem}{pem}")).unwrap();
        ca_refused(&good);
        // A fingerprint that is not one; a pin with plain HTTP.
        std::fs::write(dir.join(RELAY_CA_FILE), &pem).unwrap();
        ca_refused(&config(Some("abc".into())));
        // An address the grammar refuses: relay-address-refused, here and from the
        // transport, which refuses it the same way.
        let mut odd = good.clone();
        odd.relay = "https://relay.example/path".into();
        assert_eq!(
            config_relay(&dir, &odd).unwrap_err().2,
            "relay-address-refused"
        );
        assert_eq!(
            system_relay("http://10.0.0.1:8008").unwrap_err().2,
            "relay-address-refused"
        );
        let refused: Failure = crate::transport::HttpTransport::new("http://localhost:8008", "t")
            .err()
            .unwrap()
            .into();
        assert_eq!(refused.2, "relay-address-refused", "{}", refused.0);
        // A CA file that is not one, or not the fingerprint given, when it is confirmed.
        std::fs::write(dir.join("junk.pem"), b"junk").unwrap();
        let mut never = |_: &str| -> std::io::Result<String> { panic!("asked") };
        let confirm =
            |file: &str, sha: &str, never: &mut dyn FnMut(&str) -> std::io::Result<String>| {
                confirmed_ca(&dir.join(file), Some(sha), Mode::default(), never).unwrap_err()
            };
        let e = confirm("junk.pem", &crate::relay::hex(&sha), &mut never);
        assert_eq!(e.2, "relay-ca-refused", "{}", e.0);
        let e = confirm(RELAY_CA_FILE, &crate::relay::hex(&[0u8; 32]), &mut never);
        assert_eq!(e.2, "relay-ca-refused", "{}", e.0);
        let mut http = good.clone();
        http.relay = "http://127.0.0.1:8008".into();
        assert!(config_relay(&dir, &http).is_err());
        // No pin: the system's trust, whatever file lies there.
        assert_eq!(
            config_relay(&dir, &config(None)).unwrap().trust,
            crate::relay::Trust::System
        );
        // pem_of writes what read_ca reads back.
        let long: Vec<u8> = (0..=255).collect();
        assert_eq!(
            crate::relay::read_ca(pem_of(&long).as_bytes()).unwrap().0,
            long
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A CA file that is well-formed PEM but not a certificate the TLS library can take as
    /// a trust anchor is refused before it is confirmed, even with its matching SHA-256.
    #[test]
    fn a_ca_that_is_not_a_trust_anchor_is_refused_before_anything() {
        let dir = std::env::temp_dir().join(format!("aip-anchor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ca.pem");
        let pem = pem_of(&[0x30, 0x03, 0x02, 0x01, 0x01]);
        std::fs::write(&file, &pem).unwrap();
        let (_, sha) = crate::relay::read_ca(pem.as_bytes()).unwrap();
        let mut never = |_: &str| -> std::io::Result<String> { panic!("asked for a bad CA") };
        let e = confirmed_ca(
            &file,
            Some(&crate::relay::hex(&sha)),
            Mode::default(),
            &mut never,
        )
        .unwrap_err();
        assert!(e.0.contains("cannot be used as a trust anchor"), "{}", e.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A machine-channel request with a repeated key is malformed (5.1 L4; the typed
    /// request refuses a repeated field).
    #[test]
    fn a_machine_request_with_a_repeated_key_is_malformed() {
        assert!(parse_request(r#"{"command":"held"}"#).is_some());
        assert!(parse_request(r#"{"command":"held","command":"held"}"#).is_none());
        assert!(parse_request(r#"{"id":"a","id":"b","command":"held"}"#).is_none());
    }

    /// Mutation (#49): the machine channel's parser never panics on a mutated request.
    #[test]
    fn mutated_machine_requests_are_parsed_without_panic() {
        use crate::mutate::{each_case, mutate_bytes, mutate_value};
        let seeds = [
            json!({ "command": "held" }),
            json!({ "id": "r-1", "command": "peers" }),
        ];
        each_case(
            "cli::parse_request",
            0xE5,
            std::time::Duration::from_secs(1),
            |rng, n| {
                let seed = &seeds[n % seeds.len()];
                let _ = parse_request(&mutate_value(rng, seed).to_string());
                let _ = parse_request(&String::from_utf8_lossy(&mutate_bytes(
                    rng,
                    seed.to_string().as_bytes(),
                )));
            },
        );
    }
    use crate::release::Review;

    /// A console that knows one unnamed pairing, pairing-0001, as the owner loop would have
    /// told it at the start (without the opening line).
    fn terminal(input: &'static str) -> Terminal<&'static [u8], Vec<u8>> {
        let mut t = Terminal::new(input.as_bytes(), Vec::new());
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: None,
            user_id: "@bob:relay.test".into(),
            state: "active",
            paired_on: None,
        }];
        t.contacts_known = true;
        t
    }

    /// Every line of the inbox's own is at most 80 characters: a new Terminal window on a Mac
    /// is 80 wide.
    fn within_80(text: String) -> String {
        for line in text.lines() {
            let n = line.chars().count();
            // Not this program's own sentences: they hold IDs, times, a relay address or
            // another person's text, which it never breaks; machine output; and the agent's
            // lines, for now.
            let other = line.starts_with('{')
                || line.contains("n standard input:")
                || line.contains(". request ")
                || line.starts_with("Request ")
                || line.starts_with("pairing-")
                || line.starts_with("* Your agent asked ")
                || (line.starts_with("* Your question to ") && line.contains('"'));
            assert!(n <= 80 || other, "a line of {n} characters: {line}");
        }
        text
    }

    fn printed(t: &Terminal<&'static [u8], Vec<u8>>) -> String {
        within_80(String::from_utf8(t.out.clone()).unwrap())
    }

    /// v0.2.1: `show` gives each source as `dated <day>`, the full time being the machine
    /// output's only.
    #[test]
    fn show_dates_each_source_by_its_day() {
        let mut t = terminal("");
        t.answer(Outcome::Review(Box::new(review())));
        let shown = printed(&t);
        assert!(
            shown.contains(
                "   source note:example-003, project example-garden-app, dated 2030-02-10\n"
            ),
            "{shown}"
        );
        assert!(
            !shown.contains("recorded") && !shown.contains("T09:00:00Z"),
            "{shown}"
        );
    }

    /// v0.2.1: `contacts` lists the contacts, and `help` shows it under that name; the
    /// older `peers` still works (and stays the name on standard input). An unknown
    /// contact points to `contacts`.
    #[tokio::test]
    async fn contacts_is_the_name_and_peers_still_works() {
        let mut t = named("contacts\npeers\nhelp\nrevoke nobody\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Peers)));
        assert!(matches!(t.next().await, Some(Command::Peers)));
        assert!(t.next().await.is_none());
        assert!(t.next().await.is_none());
        let out = printed(&t);
        assert!(
            out.contains("\n  contacts                      list your contacts\n"),
            "{out}"
        );
        assert!(!out.contains("\n  peers"), "{out}");
        assert!(out.contains("refuse <n> [<revision>]"), "{out}");
        for about in [
            "refuse it; a refusal never says why",
            "end a contact, now",
            "remove an ended contact from your list",
        ] {
            assert!(out.contains(about), "{about}: {out}");
        }
        assert!(!out.contains("peer"), "{out}");
        assert!(
            out.ends_with("No contact is called nobody. Type  contacts  to see yours.\n"),
            "{out}"
        );
        // On standard input, `peers` as before; `contacts` is not a listing there.
        let (mut t, _owner, answers) = two_inputs("contacts\n");
        let _ = tokio::time::timeout(std::time::Duration::from_millis(300), t.next()).await;
        assert!(
            answers.text().contains("Refused on standard input"),
            "{}",
            answers.text()
        );
    }

    /// v0.2.1: the "Not done" lines that name the contact, with no request or pairing ID
    /// beyond the contact's own handle.
    #[test]
    fn not_done_lines_name_the_contact() {
        let mut t = named("", "ana");
        for why in [
            NotDone::NotActive("pairing-0001".into()),
            NotDone::AlreadyOpen,
            NotDone::NoReply("pairing-0001".into()),
            NotDone::ReplyWaiting("pairing-0001".into()),
        ] {
            t.answer(Outcome::NotDone(why));
        }
        assert_eq!(
            printed(&t),
            "Not done: ana is not an active contact (ended, paused or not known).\nNothing was sent.\nNot done: that question is already open.\nNot done: no reply to ana is waiting.\nNot done: a reply to ana for that question is already waiting.\n"
        );
    }

    /// v0.2.1: a contact name that could not be saved stops the inbox; the lines say so,
    /// keep the steps that are true (the accepter still sends the block printed below),
    /// and name the contact by its pairing number only to rename it.
    #[test]
    fn a_name_not_saved_keeps_the_steps() {
        let acceptance = crate::pairing::Acceptance {
            aip: "synthetic".into(),
            kind: crate::pairing::AcceptanceKind::Acceptance,
            invite_id: "synthetic-invite".into(),
            invitee: crate::pairing::Pin {
                user_id: "@synthetic:relay.test".into(),
                device_id: "SYNTHETICDEVICE".into(),
                master_key: "synthetic-master".into(),
                device_key: "synthetic-device".into(),
            },
            room_id: "!synthetic:relay.test".into(),
        };
        let mut t = terminal("");
        t.answer(Outcome::Accepted(
            "pairing-0002".into(),
            None,
            Box::new(acceptance.clone()),
        ));
        let out = printed(&t);
        assert!(
            out.starts_with(
                "Accepted, but the name could not be saved,\nso your inbox has stopped sending and receiving.\nSend the block below as usual.\nThen quit, open your inbox again and name this contact:\n  rename pairing-0002 <name>\nNot paired yet: one more exchange.\n\nSend them this block, and only this block:\n"
            ),
            "{out}"
        );
        let mut t = terminal("");
        t.answer(Outcome::Accepted(
            "pairing-0002".into(),
            Some("ana".into()),
            Box::new(acceptance),
        ));
        assert!(
            printed(&t).starts_with(
                "You named this contact ana. Not paired yet: one more exchange.\n\nSend ana this block"
            ),
            "{}",
            printed(&t)
        );
        let mut t = terminal("");
        t.answer(Outcome::Confirmed("pairing-0002".into(), None));
        assert_eq!(
            printed(&t),
            "Paired, but the name could not be saved,\nso your inbox has stopped sending and receiving.\nQuit, then open your inbox again and name this contact:\n  rename pairing-0002 <name>\n"
        );
    }

    /// v0.2.1: a refusal recorded here while it cannot be handed over yet (the outbox is
    /// down: the release layer still reports `Refused`, tests/release.rs) is said only as
    /// recorded, and what it says if it arrives: no claim that it was sent, told or
    /// received; after `review`'s n, after `refuse`, and for a refusal by the rules.
    #[test]
    fn a_refusal_claims_no_delivery() {
        let key = ItemKey::new("pairing-0001", "req-b1");
        let mut t = named("", "ana");
        t.reviewed.insert(key.clone());
        t.settled(&key, Released::Refused);
        t.settled(&key, Released::Refused);
        t.refused(&key, Some((DEFAULT_TYPE, DEFAULT_PROJECT)));
        t.refused(&key, None);
        let out = printed(&t);
        assert_eq!(
            out,
            "Refused. If the refusal reaches ana, it will not say why.\n* Your refusal of ana's question is recorded.\n  If it reaches ana, it will not say why.\n* A question from ana was refused:\n  your permissions do not cover it.\n  If the refusal reaches ana, it will not say why.\n* Something ana's inbox sent was not a valid question and was refused.\n  If the refusal reaches ana, it will not say why.\n"
        );
        for claim in [
            "told",
            "gets a",
            "was sent",
            "is sent",
            "received",
            "delivered",
            "uniform",
        ] {
            assert!(!out.contains(claim), "{claim}: {out}");
        }
        // Past the width, the notice goes on two lines.
        let long = "a-contact-with-a-long-name";
        let mut t = named("", long);
        t.settled(&key, Released::Refused);
        assert_eq!(
            printed(&t),
            format!("* Your refusal of {long}'s question is recorded.\n  If it reaches {long}, it will not say why.\n")
        );
    }

    /// The shared-terminal reminder: once, after an empty line, as the last line before
    /// the first prompt.
    #[tokio::test]
    async fn the_opening_notice_comes_last_before_the_first_prompt() {
        let mut t = named("held\nheld\n", "ana").with_opening_notice(SHARED_TERMINAL);
        t.prompt = true;
        assert!(matches!(t.next().await, Some(Command::Summary)));
        assert_eq!(printed(&t), format!("\n{SHARED_TERMINAL}\ninbox> "));
        t.answer(Outcome::Summary(vec![]));
        assert!(matches!(t.next().await, Some(Command::Summary)));
        assert_eq!(printed(&t).matches(SHARED_TERMINAL).count(), 1);
    }

    /// v0.2.1: the agent endpoint's lines name the contact, the owner's template and the
    /// grant's purpose; no request ID, pairing ID or request type.
    #[test]
    fn agent_lines_name_the_contact_template_and_purpose() {
        let mut t = named("", "ana");
        let asked = |id: &str| AgentEvent::Asked {
            grant: "g-synthetic".into(),
            pairing_id: "pairing-0001".into(),
            request_type: "fact.lookup".into(),
            project: "example-garden-app".into(),
            request_id: id.into(),
            template: "delivery-date".into(),
            purpose: "Plan the planting week".into(),
        };
        for id in ["req-a1", "req-a2", "req-a3", "req-a4"] {
            Console::agent_event(&mut t, asked(id));
        }
        Console::agent_event(
            &mut t,
            AgentEvent::HandedOff {
                request_id: "req-a1".into(),
            },
        );
        Console::agent_event(
            &mut t,
            AgentEvent::NotHandedOff {
                request_id: "req-a2".into(),
            },
        );
        Console::agent_event(
            &mut t,
            AgentEvent::LateAnswerDiscarded {
                request_id: "req-a3".into(),
            },
        );
        Console::agent_event(
            &mut t,
            AgentEvent::Uncertain {
                request_id: "req-a4".into(),
            },
        );
        // One the session has no record of: no contact can be named.
        Console::agent_event(
            &mut t,
            AgentEvent::HandedOff {
                request_id: "req-a1".into(),
            },
        );
        Console::agent_event(
            &mut t,
            AgentEvent::Uncertain {
                request_id: "req-zz".into(),
            },
        );
        let asked_line =
            "* Your agent asked ana, with your template delivery-date (grant: Plan the planting week).\n";
        assert_eq!(
            printed(&t),
            format!(
                "{asked_line}{asked_line}{asked_line}{asked_line}* ana's answer was handed to your agent.\n* ana's answer could not be handed to your agent:\n  its session had ended. The answer was discarded.\n* ana's answer arrived after your agent's session had ended.\n  It was discarded.\n* Your agent tried to ask ana.\n  The relay did not confirm whether the question was sent.\n  Your inbox will not send it again by itself.\n  If your agent asks again, ana may get the question twice.\n* A contact's answer was handed to your agent.\n* Your agent tried to ask a contact.\n  The relay did not confirm whether the question was sent.\n  Your inbox will not send it again by itself.\n  If your agent asks again, that contact may get the question twice.\n"
            )
        );
        let out = printed(&t);
        for gone in ["req-", "pairing-0001", "fact.lookup", "g-synthetic", "peer"] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        assert!(t.agent_asked.is_empty());
    }

    /// #146, v0.2.1: a suspension names the contact, the agent's reason on a line of its
    /// own, then the way back; a reason with a line break or a control character
    /// stays on its line.
    #[test]
    fn a_suspension_is_one_inert_line() {
        let mut t = terminal("");
        Console::suspended(&mut t, "pairing-0001", "device key differs from the pin");
        assert_eq!(
            printed(&t),
            "* Your connection with pairing-0001 has stopped:\n  device key differs from the pin.\n  Nothing is sent to pairing-0001 or accepted from them any more.\n  Before you pair again, ask them on a number you already know what happened.\n  Then revoke it, retire it, and pair again.\n"
        );
        let mut t = terminal("");
        Console::suspended(&mut t, "pairing-0002", "two\nlines\u{1b}[2J");
        let out = printed(&t);
        assert_eq!(out.lines().count(), 5, "{out}");
        assert!(!out.contains('\u{1b}'), "{out}");
    }

    fn summary(id: &str) -> HeldSummary {
        HeldSummary {
            key: ItemKey::new("pairing-0001", id),
            request_type: "billing.question".into(),
            project: "example-garden-app".into(),
            revision: 7,
            expires_at: OffsetDateTime::UNIX_EPOCH,
            received_at: OffsetDateTime::UNIX_EPOCH,
            decided: false,
        }
    }

    const STATEMENT: &str = "Invoice 7 for the seed order is 120 euros.";

    fn review() -> Review {
        Review {
            key: ItemKey::new("pairing-0001", "req-b1"),
            revision: 7,
            request_type: "billing.question".into(),
            project: "example-garden-app".into(),
            question: AskedQuestion::admit(["What is the invoice amount for the seed order?"]),
            statements: vec![STATEMENT.into()],
            provenance: vec![json!({
                "source": "note:example-003", "project": "example-garden-app",
                "recordedAt": "2030-02-10T09:00:00Z"
            })],
            snapshot: json!({}),
        }
    }

    /// Decision 015, 5: `review` shows the exact reply with the source of each statement as
    /// the asker will read it (golden path, step 6: the label and the full time, two times
    /// on the same day staying apart, or the day alone at midnight UTC; no project), and
    /// only then asks; `y` sends exactly that revision. With the output failing, nothing is
    /// armed.
    #[tokio::test]
    async fn review_shows_the_full_provenance_before_it_asks() {
        let mut t = terminal("review\ny\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        let Some(Command::Review(key)) = t.next().await else {
            panic!("{}", printed(&t))
        };
        assert_eq!(key, ItemKey::new("pairing-0001", "req-b1"));
        let mut asked = review();
        asked.statements = vec![
            STATEMENT.into(),
            "Paid on 2030-02-10.".into(),
            "The seed order is due on 2030-03-01.".into(),
        ];
        asked.provenance = vec![
            json!({"source": "note:example-003", "project": "example-garden-app",
                   "recordedAt": "2030-02-10T08:00:00Z"}),
            json!({"source": "note:example-004", "project": "example-garden-app",
                   "recordedAt": "2030-02-10T17:30:00Z"}),
            json!({"source": "order email", "project": "example-garden-app",
                   "recordedAt": "2029-12-01T00:00:00Z"}),
        ];
        t.answer(Outcome::Review(Box::new(asked)));
        let shown = printed(&t);
        for line in [
            "   source note:example-003, dated 2030-02-10T08:00:00Z\n",
            "   source note:example-004, dated 2030-02-10T17:30:00Z\n",
            "   source order email, dated 2029-12-01\n",
            "[y = send / n = refuse it / Return = keep it waiting]",
        ] {
            assert!(shown.contains(line), "{line:?} not in {shown}");
        }
        assert!(!shown.contains("project"), "{shown}");
        let Some(Command::Approve { key, revision }) = t.next().await else {
            panic!("{}", printed(&t))
        };
        assert_eq!((key.request_id.as_str(), revision), ("req-b1", 7));

        // The same with an output that fails: nothing is armed, and y decides nothing.
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
        }
        let mut b = Terminal::new(&b"y\n"[..], Broken);
        b.reviewing = true;
        b.answer(Outcome::Review(Box::new(review())));
        assert!(b.waiting.is_none());
        assert!(b.next().await.is_none());
    }

    /// Golden path, step 6: after `review`'s y the reply's outcome is said as "Sent to
    /// <who>.", and after n as a refusal that gives no reason; neither "Recorded." nor the
    /// old settled line is printed for it. `approve` typed directly keeps today's lines.
    #[tokio::test]
    async fn review_says_what_became_of_its_decision() {
        for (typed, released, said) in [
            ("y", Released::Sent, "Sent to bob."),
            (
                "n",
                Released::Refused,
                "Refused. If the refusal reaches bob, it will not say why.",
            ),
        ] {
            let input: &'static str = if typed == "y" {
                "review\ny\n"
            } else {
                "review\nn\n"
            };
            let mut t = terminal(input);
            t.contacts[0].name = Some("bob".into());
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.answer(Outcome::Summary(vec![summary("req-b1")]));
            let Some(Command::Review(_)) = t.next().await else {
                panic!("{}", printed(&t))
            };
            t.answer(Outcome::Review(Box::new(review())));
            let key = match t.next().await {
                Some(Command::Approve { key, .. } | Command::Decline { key, .. }) => key,
                _ => panic!("{}", printed(&t)),
            };
            let before = printed(&t).len();
            t.answer(Outcome::Decided);
            Console::settled(&mut t, &key, released);
            let after = printed(&t)[before..].to_owned();
            assert_eq!(after, format!("{said}\n"), "{typed}");
        }
        // `approve` typed directly: as before.
        let mut t = terminal("");
        let key = ItemKey::new("pairing-0001", "req-b1");
        t.changing = Some((key.clone(), Change::Approve));
        t.answer(Outcome::Decided);
        Console::settled(&mut t, &key, Released::Sent);
        assert_eq!(
            printed(&t),
            "Recorded.\n* Your reply to a contact was sent.\n"
        );
    }

    /// Golden path, step 4: after `fact add`, what holds; the hint to allow a contact only
    /// while no contact has a rule.
    #[test]
    fn fact_add_says_what_holds_and_hints_only_without_rules() {
        let mut t = terminal("");
        t.contacts[0].name = Some("ana".into());
        t.answer(Outcome::FactAdded("general".into(), false));
        assert_eq!(
            printed(&t),
            "Saved. A reply that includes this fact waits for your approval.\nNext:  allow ana\n"
        );
        let mut t = terminal("");
        t.answer(Outcome::FactAdded("general".into(), true));
        assert_eq!(
            printed(&t),
            "Saved. A reply that includes this fact waits for your approval.\n"
        );
    }

    /// When the inbox opens: after the contacts, one line for each that may ask, with each
    /// reply waiting for the owner. A revoked or unknown pairing gets none.
    #[test]
    fn the_opening_says_who_may_ask() {
        let mut t = Terminal::new(&b""[..], Vec::new());
        let peer = |id: &str, name: &str, state: &'static str| Peer {
            projects: None,
            pairing_id: id.into(),
            name: Some(name.into()),
            user_id: "@synthetic:relay.test".into(),
            state,
            paired_on: None,
        };
        Console::names(
            &mut t,
            &[
                peer("pairing-0001", "ana", "active"),
                peer("pairing-0002", "sam", "revoked"),
                peer("pairing-0003", "bo", "suspended"),
                peer("pairing-0004", "cy", "awaiting-room"),
            ],
        );
        // Only an active contact may ask now: a suspended one, or one whose room is not
        // there yet, is not said to.
        Console::may_ask(
            &mut t,
            &[
                "pairing-0001".into(),
                "pairing-0002".into(),
                "pairing-0003".into(),
                "pairing-0004".into(),
                "pairing-0009".into(),
            ],
        );
        let shown = String::from_utf8(t.out.clone()).unwrap();
        assert!(
            shown.ends_with("\nana may ask you (each reply waits for you).\n"),
            "{shown}"
        );
        assert_eq!(shown.matches("may ask you").count(), 1, "{shown}");
    }

    /// A notice while the prompt is on the screen starts on a new line and erases
    /// nothing: no clearing, no redrawn prompt that would look empty while the terminal
    /// still holds what was typed. Later lines follow plainly; once a command is read, the
    /// next prompt is the console's own.
    #[test]
    fn a_notice_below_the_prompt_erases_nothing() {
        let on_screen = PromptOnScreen::default();
        let mut out = Vec::new();
        assert!(on_screen.write_line(&mut out, "* one"));
        on_screen.set(true);
        assert!(on_screen.write_line(&mut out, "* two"));
        let mut notice = Notice(Vec::new(), on_screen.clone());
        notice.notify(b"");
        assert_eq!(String::from_utf8(out.clone()).unwrap(), "* one\n\n* two\n");
        assert_eq!(
            String::from_utf8(notice.0.clone()).unwrap(),
            "* A reply is waiting for you. Type:  review\n"
        );
        assert!(on_screen.get(), "the prompt is still the one on the screen");
        on_screen.set(false);
        on_screen.set(true);
        let mut again = Vec::new();
        assert!(on_screen.write_line(&mut again, "* three"));
        assert_eq!(String::from_utf8(again.clone()).unwrap(), "\n* three\n");
        for written in [&out[..], &notice.0[..], &again[..]] {
            assert!(!written.contains(&0x1b) && !written.contains(&b'\r'));
        }
    }

    /// Decision 015, 1: the kept password's record round-trips for its own account and
    /// relay, and anything else fails closed with stored-password-unusable, never showing
    /// the password.
    #[test]
    fn a_kept_password_is_used_only_for_its_account_and_relay() {
        let config = Config {
            relay: "https://relay.example".into(),
            user_id: "@sam:relay.example".into(),
            device_id: "AGENTINBOX".into(),
            relay_ca_sha256: None,
            account_password_kept: true,
        };
        let password = generate_account_password();
        assert_eq!(password.0.len(), 64);
        assert!(password.0.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(password.0, generate_account_password().0);
        let record = kept_password_record(&config, &password.0).unwrap();
        let text: Value = serde_json::from_slice(&record).unwrap();
        assert_eq!(
            text,
            json!({"version": 1, "userId": "@sam:relay.example",
                   "relayOrigin": "https://relay.example", "password": password.0})
        );
        assert_eq!(kept_password(Some(record), &config).unwrap().0, password.0);

        let with = |field: &str, value: Value| {
            let mut v = text.clone();
            v[field] = value;
            Some(serde_json::to_vec(&v).unwrap())
        };
        let mut extra = text.clone();
        extra["more"] = json!(1);
        for (what, record) in [
            ("missing", None),
            ("not JSON", Some(b"synthetic-not-json".to_vec())),
            ("another version", with("version", json!(2))),
            (
                "another account",
                with("userId", json!("@ana:relay.example")),
            ),
            (
                "another relay",
                with("relayOrigin", json!("https://other.example")),
            ),
            ("empty", with("password", json!(""))),
            ("unknown field", Some(serde_json::to_vec(&extra).unwrap())),
        ] {
            let Err(Failure(why, exit, code)) = kept_password(record, &config) else {
                panic!("{what}: used");
            };
            assert_eq!(
                (exit, code),
                (Exit::Secret, "stored-password-unusable"),
                "{what}"
            );
            assert!(why.contains("nothing was sent"), "{what}: {why}");
            assert!(!why.contains(&password.0), "{what}: {why}");
        }
    }

    /// A sent question that goes unanswered takes the text the console kept with it. Gone
    /// with its pairing, nothing is said; its time ran out, one line says so, with the
    /// question as data and its validity, or without the question if its text was not kept.
    #[test]
    fn a_closed_question_leaves_nothing_behind() {
        let mut t = terminal("");
        t.contacts[0].name = Some("sam".into());
        t.asked_text
            .insert("req-q9".into(), ("When is the seed order due?".into(), 60));
        t.asked_order.push_back("req-q9".into());
        Console::question_closed(&mut t, "pairing-0001", "req-q9", false);
        assert!(t.asked_text.is_empty());
        assert!(t.asked_order.is_empty());
        assert_eq!(printed(&t), "");

        t.asked_text.insert(
            "req-q8".into(),
            ("When is the seed order due?\u{1b}[2J".into(), 60),
        );
        t.asked_order.push_back("req-q8".into());
        Console::question_closed(&mut t, "pairing-0001", "req-q8", true);
        assert!(t.asked_text.is_empty());
        assert!(t.asked_order.is_empty());
        assert_eq!(
            printed(&t),
            "* Your question to sam \"When is the seed order due?\\u{1b}[2J\" got no answer before\n  its time ran out (60 minutes).\n  sam may not have seen it. Ask again if you still need it.\n"
        );

        // Its text not kept (forgotten past the bound): said without it.
        let mut t = terminal("");
        t.contacts[0].name = Some("sam".into());
        Console::question_closed(&mut t, "pairing-0001", "req-q7", true);
        assert_eq!(
            printed(&t),
            "* Your question to sam got no answer before\n  its time ran out.\n  sam may not have seen it. Ask again if you still need it.\n"
        );
    }

    /// `review` takes the earliest reply still waiting for a decision, by when it was taken
    /// (not by key order), and passes over one already decided.
    #[tokio::test]
    async fn review_takes_the_oldest_undecided_reply() {
        let mut t = terminal("review\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        let at = |minutes: i64| OffsetDateTime::UNIX_EPOCH + time::Duration::minutes(minutes);
        let mut decided = summary("req-a");
        decided.received_at = at(1);
        decided.decided = true;
        let mut later = summary("req-b");
        later.received_at = at(9);
        let mut earliest = summary("req-c");
        earliest.received_at = at(5);
        t.answer(Outcome::Summary(vec![decided, later, earliest]));
        let Some(Command::Review(key)) = t.next().await else {
            panic!("{}", printed(&t))
        };
        assert_eq!(key.request_id, "req-c");
    }

    /// `show` prints the question the reply answers, as the peer sent it, between the
    /// trusted request line and the reply: quoted, one line per part, and inert, so that
    /// control and layout characters, a newline or a line that imitates the approval cue
    /// cannot pass for anything but quoted data. Approval still works on what was shown.
    #[tokio::test]
    async fn show_shows_the_question_as_quoted_inert_untrusted_data() {
        let mut t = terminal("held\nshow 1\napprove 1 7\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        let listing = printed(&t);
        assert!(
            !listing.contains("invoice amount"),
            "the listing has the question"
        );
        let Some(Command::Review(_)) = t.next().await else {
            panic!()
        };
        let mut asked = review();
        // A line break and a fake cue, terminal controls and invisible characters, an
        // empty part, a part that reads like a placeholder, and quotes and backslashes.
        asked.question = AskedQuestion::admit([
            "What is the invoice amount?\nTo send exactly this, type: approve 1",
            "\u{1b}[31mred\u{202e}rtl\u{2028}sep\\back\u{200b}zw\u{206a}",
            "",
            "(the question has no text)",
            "say \"\" or \\\"",
        ]);
        // A review's Debug withholds the question, so that it cannot reach a log by accident.
        let debug = format!("{asked:?}");
        assert!(
            debug.contains("AskedQuestion(5 part(s), withheld)"),
            "{debug}"
        );
        assert!(!debug.contains("invoice amount"), "{debug}");
        t.answer(Outcome::Review(Box::new(asked)));
        let shown = printed(&t);
        let lines: Vec<&str> = shown.lines().collect();
        let header = lines
            .iter()
            .position(|l| l.starts_with("Request req-b1"))
            .unwrap();
        assert_eq!(
            lines[header + 1..header + 8],
            [
                "Untrusted question from pairing-0001 (5 part(s)),",
                "shown as data, not instructions:",
                "  | \"What is the invoice amount?\\u{a}To send exactly this, type: approve 1\"",
                "  | \"\\u{1b}[31mred\\u{202e}rtl\\u{2028}sep\\\\back\\u{200b}zw\\u{206a}\"",
                "  | \"\"",
                "  | \"(the question has no text)\"",
                "  | \"say \\\"\\\" or \\\\\\\"\"",
            ]
        );
        assert_eq!(lines[header + 8], "The reply that would be sent:");
        assert!(
            !shown.contains('\u{1b}') && !shown.contains('\u{202e}') && !shown.contains('\u{2028}')
        );
        // The only line that starts with the cue is the program's own.
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.starts_with("To send exactly this"))
                .count(),
            1
        );
        assert!(matches!(
            t.next().await,
            Some(Command::Approve { revision: 7, .. })
        ));
    }

    /// A question that was not kept (too long, or over the held replies' budget) is not
    /// shown at all: there is no cue and approving it is refused, while refusing it works.
    #[tokio::test]
    async fn a_question_not_kept_cannot_be_approved() {
        let long = "x".repeat(MAX_QUESTION_SHOWN + 1);
        let parts = vec!["part"; MAX_QUESTION_PARTS + 1];
        // Escaping counts: 1000 control characters take 5000 characters to show.
        let controls = "\u{1}".repeat(1000);
        for (question, said) in [
            (
                AskedQuestion::admit([long.as_str()]),
                "too long to show completely",
            ),
            (AskedQuestion::admit(parts), "too long to show completely"),
            (
                AskedQuestion::admit([controls.as_str()]),
                "too long to show completely",
            ),
            (AskedQuestion::NotKept, "not kept,\nbecause 64 held replies"),
        ] {
            let mut t = terminal("held\nshow 1\napprove 1 7\nrefuse 1 7\n");
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.answer(Outcome::Summary(vec![summary("req-b1")]));
            let Some(Command::Review(_)) = t.next().await else {
                panic!()
            };
            let mut asked = review();
            asked.question = question;
            t.answer(Outcome::Review(Box::new(asked)));
            let shown = printed(&t);
            assert!(shown.contains(said), "{shown}");
            assert!(!shown.contains("  | "), "a part was shown: {shown}");
            assert!(!shown.contains("To send exactly this"), "{shown}");
            // The approval is not read; the refusal after it is.
            assert!(
                matches!(t.next().await, Some(Command::Decline { revision: 7, .. })),
                "an approval of a reply without its question was read, or the refusal was not"
            );
            assert!(printed(&t).contains("cannot be approved.\nIt can be refused: refuse 1 7"));
            assert!(t.next().await.is_none());
        }
    }

    /// A listing has identifiers, type, project, revision and expiry, and nothing of
    /// the reply. `show` prints the reply; it is the positive control for the search.
    #[tokio::test]
    async fn a_listing_has_no_reply_text_and_show_has() {
        let mut t = terminal("held\nshow 1\napprove 1 7\nrefuse 1 7\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        let listing = printed(&t);
        assert!(listing.contains("req-b1") && listing.contains("revision 7"));
        assert!(listing.contains("billing.question") && listing.contains("example-garden-app"));
        assert!(!listing.contains("Invoice") && !listing.contains("note:example"));

        let Some(Command::Review(key)) = t.next().await else {
            panic!()
        };
        assert_eq!(key, ItemKey::new("pairing-0001", "req-b1"));
        t.answer(Outcome::Review(Box::new(review())));
        let shown = printed(&t);
        assert!(shown.contains(STATEMENT) && shown.contains("note:example-003"));
        assert!(shown.contains("To send exactly this, type: approve 1"));

        assert!(matches!(
            t.next().await,
            Some(Command::Approve { key: k, revision: 7 }) if k == key
        ));
        assert!(matches!(
            t.next().await,
            Some(Command::Decline { key: k, revision: 7 }) if k == key
        ));
        assert!(
            t.next().await.is_none(),
            "the end of input ends the console"
        );
    }

    // ---- #71: the owner's terminal and the machine input -------------------------------

    type Owner = tokio::io::BufReader<tokio::io::DuplexStream>;

    /// A writer whose bytes the test can read after handing it over.
    #[derive(Clone, Default)]
    struct Shared(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Shared {
        fn text(&self) -> String {
            within_80(String::from_utf8(self.0.borrow().clone()).unwrap())
        }
    }

    /// A terminal whose owner input is fed by the test, whose machine input is
    /// `machine`, and whose machine answers go to the returned buffer.
    fn two_inputs(
        machine: &'static str,
    ) -> (Terminal<Owner, Vec<u8>>, tokio::io::DuplexStream, Shared) {
        let (owner_in, owner_out) = tokio::io::duplex(4096);
        let answers = Shared::default();
        let t = Terminal::new(tokio::io::BufReader::new(owner_out), Vec::new())
            .with_machine_input(machine.as_bytes(), answers.clone());
        (t, owner_in, answers)
    }

    fn json_inputs(
        machine: &'static str,
    ) -> (Terminal<Owner, Vec<u8>>, tokio::io::DuplexStream, Shared) {
        let (owner_in, owner_out) = tokio::io::duplex(4096);
        let answers = Shared::default();
        let t = Terminal::new(tokio::io::BufReader::new(owner_out), Vec::new())
            .with_json_machine_input(machine.as_bytes(), answers.clone());
        (t, owner_in, answers)
    }

    fn json_lines(answers: &Shared) -> Vec<Value> {
        answers
            .text()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|_| panic!("not JSON: {l}")))
            .collect()
    }

    fn keys(v: &Value) -> Vec<&str> {
        let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        k.sort_unstable();
        k
    }

    fn sorted<const N: usize>(fields: [&'static str; N]) -> Vec<&'static str> {
        let mut f = fields.to_vec();
        f.sort_unstable();
        f
    }

    /// run --json: each listing asked for is one JSON object with exactly the allowed
    /// fields (nothing of a question, reply, provenance or grant purpose, nor a peer's
    /// account); a valid id is echoed; owner verbs are refused, without being repeated, and
    /// change nothing; nothing reaches the owner's terminal.
    #[tokio::test]
    async fn the_json_machine_channel_lists_with_exact_fields_and_refuses_the_rest() {
        let machine = concat!(
            "{\"command\":\"held\",\"id\":\"req-1\"}\n",
            "{\"command\":\"approve\",\"id\":\"a.2\"}\n",
            "{\"command\":\"show\"}\n",
            "{\"command\":\"quit\"}\n",
            "{\"command\":\"rules\"}\n",
            "{\"command\":\"peers\"}\n",
            "{\"command\":\"grants\",\"id\":\"g_3\"}\n",
        );
        let (mut t, _owner, answers) = json_inputs(machine);
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Rules)));
        t.answer(Outcome::Rules(vec![crate::inbox::Rule {
            peer: "pairing-0001".into(),
            request_type: "billing.question".into(),
            project: "example-garden-app".into(),
            decision: crate::inbox::Decision::NeedsApproval,
            require_reviewed: true,
            without_asking: None,
        }]));
        assert!(matches!(t.next().await, Some(Command::Peers)));
        t.answer(Outcome::Peers(vec![crate::owner::Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: None,
            user_id: "@synthetic-peer-account:relay.example".into(),
            state: "active",
            paired_on: None,
        }]));
        assert!(matches!(t.next().await, Some(Command::Grants)));
        t.answer(Outcome::Grants(vec![crate::requester::Grant {
            id: "g-synthetic".into(),
            caller_uid: 4242,
            peer: "pairing-0001".into(),
            request_type: "fact.lookup".into(),
            project: "example-garden-app".into(),
            templates: vec!["delivery-date".into()],
            purpose: "synthetic purpose marker".into(),
            max_asks: 3,
            asks_used: 1,
            created_at: OffsetDateTime::UNIX_EPOCH,
            expires_at: OffsetDateTime::UNIX_EPOCH,
        }]));
        let out = json_lines(&answers);
        assert_eq!(out.len(), 7, "{}", answers.text());
        // held, with its id.
        assert_eq!(out[0]["type"], "held");
        assert_eq!(out[0]["id"], "req-1");
        assert_eq!(keys(&out[0]), ["id", "items", "type"]);
        assert_eq!(keys(&out[0]["items"][0]), sorted(HELD_FIELDS));
        assert_eq!(out[0]["items"][0]["requestId"], "req-b1");
        // Owner verbs: refused, with a valid id echoed and nothing repeated.
        assert_eq!(
            out[1],
            json!({ "type": "error", "error": "refused", "id": "a.2" })
        );
        assert_eq!(out[2], json!({ "type": "error", "error": "refused" }));
        assert_eq!(out[3], json!({ "type": "error", "error": "refused" }));
        // rules, peers, grants: exactly their fields.
        assert_eq!(keys(&out[4]["items"][0]), sorted(RULE_FIELDS));
        assert_eq!(out[4]["items"][0]["decision"], "needs-approval");
        assert_eq!(keys(&out[5]["items"][0]), sorted(PEER_FIELDS));
        assert_eq!(keys(&out[6]["items"][0]), sorted(GRANT_FIELDS));
        assert_eq!(out[6]["id"], "g_3");
        assert_eq!(out[0]["items"][0]["state"], "awaiting-decision");
        assert_eq!(out[4]["items"][0]["requestType"], "billing.question");
        let all = answers.text();
        for absent in [
            "synthetic purpose marker",
            "synthetic-peer-account",
            "4242",
            "g-synthetic",
            "revision",
            "asksLeft",
            "approve",
            "show",
        ] {
            assert!(
                !all.contains(absent),
                "{absent} reached the machine output: {all}"
            );
        }
        assert!(printed_of(&t).is_empty(), "{}", printed_of(&t));
    }

    /// run --json: anything that is not exactly a request (not JSON, not an object, an
    /// unknown or duplicate field, no command, an id that is not allowed, a line too long
    /// or not text) gives one error without an id, repeats nothing, and closes the
    /// machine channel; the owner is told on the terminal and the owner's input goes on.
    #[tokio::test]
    async fn malformed_json_requests_close_the_machine_channel() {
        let long: &'static str =
            Box::leak(format!("{}\n", "x".repeat(MAX_MACHINE_LINE + 1)).into_boxed_str());
        for bad in [
            "synthetic-not-json-marker\n",
            "[\"held\"]\n",
            "[\"held\",\"x\"]\n",
            "{\"command\":\"held\",\"id\":null}\n",
            "{\"command\":\"held\",\"id\":7}\n",
            "{\"command\":\"held\",\"synthetic-extra\":1}\n",
            "{\"command\":\"held\",\"command\":\"rules\"}\n",
            "{\"id\":\"x\"}\n",
            "{\"command\":\"held\",\"id\":\"synthetic bad id\"}\n",
            "{\"command\":\"held\",\"id\":\"\"}\n",
            long,
        ] {
            let input: &'static str =
                Box::leak(format!("{bad}{{\"command\":\"held\"}}\n").into_boxed_str());
            let (mut t, owner, answers) = json_inputs(input);
            // The malformed line closes the channel: the listing after it is never read,
            // so next() is left waiting on the owner's input...
            let waited =
                tokio::time::timeout(std::time::Duration::from_millis(300), t.next()).await;
            assert!(waited.is_err(), "{bad}: a command came of it");
            // ...whose end then ends the loop.
            drop(owner);
            assert!(t.next().await.is_none(), "{bad}");
            let out = json_lines(&answers);
            assert_eq!(
                out,
                [json!({ "type": "error", "error": "malformed" })],
                "{bad}"
            );
            for repeated in ["synthetic", "xxxx"] {
                assert!(!answers.text().contains(repeated), "{bad}");
            }
            assert!(printed_of(&t).contains("Standard input is closed"), "{bad}");
        }
    }

    /// The machine channel's lines are bounded and read in pieces without losing input; a
    /// line longer than the bound is reported at once, without waiting for its end (the
    /// writer here is still open and sends no newline).
    #[tokio::test]
    async fn machine_lines_are_bounded_and_read_in_pieces() {
        let data = b"ab\r\nnext\n\xff\xfe\nlast".to_vec();
        let reader = tokio::io::BufReader::with_capacity(3, std::io::Cursor::new(data));
        let mut lines = BoundedLines::new(Box::new(reader));
        let mut got = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            got.push(line);
        }
        assert_eq!(
            got,
            [
                MachineLine::Line("ab".into()),
                MachineLine::Line("next".into()),
                MachineLine::NotText,
                MachineLine::Line("last".into()),
            ]
        );
        // A line at exactly the bound is kept.
        let exact = vec![b'y'; MAX_MACHINE_LINE];
        let mut lines = BoundedLines::new(Box::new(tokio::io::BufReader::new(
            std::io::Cursor::new(exact),
        )));
        assert_eq!(
            lines.next_line().await.unwrap(),
            Some(MachineLine::Line("y".repeat(MAX_MACHINE_LINE)))
        );
        // One byte more, with the writer open and no newline: reported at once.
        let (mut writer, reader) = tokio::io::duplex(8 * 1024);
        let mut lines = BoundedLines::new(Box::new(tokio::io::BufReader::new(reader)));
        let feed = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            writer
                .write_all(&vec![b'z'; MAX_MACHINE_LINE + 1])
                .await
                .unwrap();
            // Kept open: the reader must not wait for an end of line or of input.
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            drop(writer);
        });
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), lines.next_line())
            .await
            .expect("an over-long line was not reported until its end");
        assert_eq!(got.unwrap(), Some(MachineLine::TooLong));
        feed.abort();
    }

    fn printed_of(t: &Terminal<Owner, Vec<u8>>) -> String {
        within_80(String::from_utf8(t.out.clone()).unwrap())
    }

    /// Decision 002, 3b and 3c: how a received invite is checked. At the owner's terminal
    /// the code is shown and only y or yes goes on; the flags are refused there. Without
    /// one, exactly one flag is needed: --code must match, --trust-channel compares
    /// nothing and says so.
    #[test]
    fn a_received_pairing_file_is_checked_before_use() {
        use crate::pairfile::{code, Code, Kind};
        let bytes = include_bytes!("../docs/spec/v0.1/examples/invite.json");
        let right = code(Kind::Invite, bytes);
        let wrong = Code::parse("00000 00000 00000 00000 00001").unwrap();
        assert_ne!(right, wrong);
        let at_terminal = Mode::default();
        let scripted = Mode {
            non_interactive: true,
            ..Mode::default()
        };
        let as_json = Mode {
            json: true,
            ..Mode::default()
        };

        // At the terminal: the code is shown with what to compare, and the answer decides.
        for (answer, ok) in [
            ("y", true),
            ("yes", true),
            (" y ", true),
            ("n", false),
            ("", false),
            ("Y", false),
            ("yes please", false),
        ] {
            let mut asked = String::new();
            let got = check_pairing(Kind::Invite, bytes, PairCheck::Ask, at_terminal, &mut |q| {
                asked = q.to_owned();
                Ok(answer.to_owned())
            });
            assert_eq!(got.is_ok(), ok, "{answer:?}");
            assert!(asked.contains(&right.to_string()), "{asked}");
            assert!(asked.contains("not in the message that carried the file"));
            assert!(asked.trim_end().ends_with("[y/N]"));
            if !ok {
                assert!(got.unwrap_err().0.contains("nothing was done"));
            }
            // After a pasted block: the same decision, and the question is put once by this
            // function (its reader asks an empty line again), without a default.
            let mut times = 0;
            let check = PairCheck::Ask.after_paste();
            let got = check_pairing(Kind::Invite, bytes, check, at_terminal, &mut |q| {
                times += 1;
                asked = q.to_owned();
                Ok(answer.to_owned())
            });
            assert_eq!((got.is_ok(), times), (ok, 1), "{answer:?}");
            assert!(asked.trim_end().ends_with("[y/n]"), "{asked}");
        }
        // No terminal to ask on: refused, with what to do.
        let got = check_pairing(
            Kind::Invite,
            bytes,
            PairCheck::Ask,
            at_terminal,
            &mut |_| Err(std::io::Error::other("no tty")),
        );
        assert!(got.unwrap_err().0.contains("--non-interactive"));
        // The flags are not taken at the terminal, and nothing is asked.
        for check in [PairCheck::Code(right), PairCheck::TrustChannel] {
            let got = check_pairing(Kind::Invite, bytes, check, at_terminal, &mut |_| {
                panic!("asked")
            });
            assert!(got.unwrap_err().0.contains("for scripts"), "{check:?}");
        }

        // Without a terminal: never asked; one flag is required.
        for mode in [scripted, as_json] {
            let never = &mut |_: &str| -> std::io::Result<String> { panic!("asked") };
            let got = check_pairing(Kind::Invite, bytes, PairCheck::Ask, mode, never);
            assert!(got.unwrap_err().0.contains("--code"), "{mode:?}");
            assert_eq!(
                check_pairing(Kind::Invite, bytes, PairCheck::Code(right), mode, never).unwrap(),
                PairBasis::CodeMatched
            );
            let got = check_pairing(Kind::Invite, bytes, PairCheck::Code(wrong), mode, never);
            assert!(got.unwrap_err().0.contains("does not match"));
            // The kind is part of the code: the invite's code does not pass as an
            // acceptance's for the same bytes.
            let got = check_pairing(Kind::Acceptance, bytes, PairCheck::Code(right), mode, never);
            assert!(got.is_err());
            let basis =
                check_pairing(Kind::Invite, bytes, PairCheck::TrustChannel, mode, never).unwrap();
            assert_eq!(basis, PairBasis::TrustedChannel);
            assert_eq!(basis.said(), "(trusted channel, no code compared)");
        }
    }

    /// A file that is not there is refused with the folder it was looked for in and the
    /// full-path form of the command; paths in printed commands are quoted when needed,
    /// and a path that cannot be printed safely gives no command.
    #[test]
    fn pairing_paths_are_printed_so_that_they_can_be_copied() {
        use crate::pairfile::Kind;
        let cwd = Path::new("/home/synthetic/agent-inbox");
        let e = read_pairing_file(
            Kind::Invite,
            Path::new("invite.aip"),
            Path::new("/nonexistent-synthetic/agent-inbox"),
            "pair accept",
            Path::new("/home/synthetic/Downloads/invite.aip"),
        )
        .unwrap_err();
        assert_eq!(
            e.0,
            "pair: no invite.aip in /nonexistent-synthetic/agent-inbox. Give its full path, for example:\n  agent-inbox --dir . pair accept /home/synthetic/Downloads/invite.aip"
        );
        assert_eq!(absolute(Path::new("a.aip"), cwd), cwd.join("a.aip"));
        assert_eq!(absolute(Path::new("/x/a.aip"), cwd), Path::new("/x/a.aip"));
        // Files are opened by the path as typed: a malformed file path stays malformed.
        assert_eq!(
            absolute(Path::new("invite.aip/."), cwd).as_os_str(),
            "/home/synthetic/agent-inbox/invite.aip/."
        );
        assert_eq!(
            absolute(Path::new("acceptance.aip/"), cwd).as_os_str(),
            "/home/synthetic/agent-inbox/acceptance.aip/"
        );
        // Only the printed folder drops `.` components.
        assert_eq!(
            printed_folder(Path::new("."), cwd).as_os_str(),
            "/home/synthetic/agent-inbox"
        );
        assert_eq!(
            printed_folder(Path::new("/x/./in/."), cwd).as_os_str(),
            "/x/in"
        );
        assert_eq!(
            printed_folder(Path::new("../b"), cwd).as_os_str(),
            "/home/synthetic/agent-inbox/../b"
        );
        assert_eq!(
            shell_word(Path::new("/home/a/inbox")).unwrap(),
            "/home/a/inbox"
        );
        assert_eq!(
            shell_word(Path::new("/home/a/my inbox")).unwrap(),
            "'/home/a/my inbox'"
        );
        assert_eq!(
            shell_word(Path::new("/home/a/it's")).unwrap(),
            r"'/home/a/it'\''s'"
        );
        assert_eq!(shell_word(Path::new("/home/a/\u{1b}[2J")), None);
        assert_eq!(
            run_next(Path::new("/home/a/my inbox")),
            [
                "Next, to answer this peer's questions, write a fact and a rule;\neach asks its questions:",
                "  cd '/home/a/my inbox'",
                "  agent-inbox --dir . fact add",
                "  agent-inbox --dir . rule add",
                "Then open a second terminal, keep it open, and run there:",
                "  cd '/home/a/my inbox'",
                "  agent-inbox --dir . run",
            ]
        );
    }

    /// A pairing file is written new, for its owner only; an existing file is never
    /// replaced.
    #[cfg(unix)]
    #[test]
    fn a_pairing_file_is_written_new_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("pairfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("invite.aip");
        let reserved = ReservedFile::reserve(&path).unwrap();
        // Taken at once, empty and private, before anything else happens.
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        reserved.fill(b"synthetic\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic\n");
        // An existing file is never replaced.
        let e = ReservedFile::reserve(&path).err().unwrap();
        assert!(e.0.contains("exists already"), "{}", e.0);
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic\n");
        // Unfilled (the step after it failed): never deleted by its path; it stays, and
        // the message says so.
        let other = dir.join("acceptance.aip");
        let reserved = ReservedFile::reserve(&other).unwrap();
        assert!(reserved.left_behind().contains("a new name for --out"));
        drop(reserved);
        assert_eq!(std::fs::read(&other).unwrap(), b"");
        // The path moved away, or replaced by another file, between the reservation and
        // the write: a failure of its own, and the other file is not touched.
        let moved = dir.join("moved.aip");
        let reserved = ReservedFile::reserve(&moved).unwrap();
        std::fs::rename(&moved, dir.join("elsewhere.aip")).unwrap();
        let why = reserved.fill(b"synthetic\n").unwrap_err();
        assert!(why.contains("no longer leads"), "{why}");
        let replaced = dir.join("replaced.aip");
        let reserved = ReservedFile::reserve(&replaced).unwrap();
        std::fs::remove_file(&replaced).unwrap();
        std::fs::write(&replaced, b"someone else's").unwrap();
        let why = reserved.fill(b"synthetic\n").unwrap_err();
        assert!(why.contains("no longer leads"), "{why}");
        assert_eq!(std::fs::read(&replaced).unwrap(), b"someone else's");
        // A place that cannot be written: refused, nothing made.
        let e = ReservedFile::reserve(&dir.join("missing/acceptance.aip"))
            .err()
            .unwrap();
        assert!(e.0.contains("nothing was done"), "{}", e.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Only a Matrix versions answer counts as the relay answering: another service's
    /// JSON on the same port does not (an inert local server answers once per case).
    #[tokio::test]
    async fn only_a_versions_answer_counts_as_the_relay() {
        let serve = |body: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                use std::io::{Read as _, Write as _};
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
            format!("http://127.0.0.1:{port}")
        };
        for (body, counts) in [
            (r#"{"versions":["v1.11","v1.12"]}"#, true),
            (r#"{"ok":true}"#, false),
            (r#"{"versions":[]}"#, false),
            (r#"{"versions":[1]}"#, false),
            (r#"{"versions":"v1.11"}"#, false),
            (r#"["v1.11"]"#, false),
        ] {
            assert_eq!(relay_answers(&serve(body)).await, counts, "{body}");
        }
        // Not a loopback address: not even asked.
        assert!(!relay_answers("http://example.org:8008").await);
    }

    /// `status`'s lines are fixed text apart from their values, and a value from the
    /// state file (a user ID, a reason) cannot act on the terminal.
    #[test]
    fn status_lines_are_fixed_and_inert() {
        let report = StatusReport {
            user_id: "@alice:relay.test".into(),
            relay: "http://127.0.0.1:8008".into(),
            relay_answers: false,
            pairings: vec![crate::agent::PairingRecord {
                pairing_id: "pairing-0002".into(),
                name: None,
                user_id: "@bob\u{1b}[2J:relay.test".into(),
                state: "suspended",
                reason: Some("line\nbreak".into()),
            }],
        };
        let lines = status_lines(Path::new("/home/a/inbox"), &report);
        assert_eq!(
            lines[0],
            "status: inbox at /home/a/inbox (user @alice:relay.test)"
        );
        assert!(lines[1].starts_with("status: relay at http://127.0.0.1:8008 does not answer"));
        assert!(lines[1].contains("your tunnel"), "{}", lines[1]);
        let over_https = StatusReport {
            user_id: "@alice:relay.example".into(),
            relay: "https://relay.example:443".into(),
            relay_answers: false,
            pairings: Vec::new(),
        };
        let https_line = &status_lines(Path::new("/home/a/inbox"), &over_https)[1];
        assert!(
            https_line.contains("its certificate is valid for this address"),
            "{https_line}"
        );
        assert!(!https_line.contains("tunnel"), "{https_line}");
        assert_eq!(lines[2], "status: 1 pairing");
        assert!(lines[3].starts_with("  pairing-0002  @bob"));
        assert!(
            lines[3].ends_with("suspended: line\\u{a}break"),
            "{}",
            lines[3]
        );
        assert!(lines
            .iter()
            .all(|l| !l.contains('\u{1b}') && !l.contains('\n')));
    }

    /// A person at `setup`: the answers in order, what was asked and what was said.
    struct Person {
        answers: std::collections::VecDeque<&'static str>,
        asked: Vec<String>,
        said: Vec<String>,
    }

    impl Person {
        fn new(answers: &[&'static str]) -> Self {
            Self {
                answers: answers.iter().copied().collect(),
                asked: Vec::new(),
                said: Vec::new(),
            }
        }
        fn next(&mut self, prompt: &str) -> std::io::Result<String> {
            self.asked.push(prompt.to_owned());
            self.answers
                .pop_front()
                .map(str::to_owned)
                .ok_or_else(|| std::io::ErrorKind::UnexpectedEof.into())
        }
    }

    impl SetupIo for Person {
        fn ask(&mut self, prompt: &str) -> std::io::Result<String> {
            self.next(prompt)
        }
        fn ask_hidden(&mut self, prompt: &str) -> std::io::Result<String> {
            self.next(prompt)
        }
        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }
    }

    /// The relay as `setup` sees it: whether it answers, and the names it has taken.
    struct Relay {
        answers: bool,
        /// Whether it refuses this address outright (a 403 to its versions answer).
        refuses: bool,
        taken: &'static [&'static str],
        /// Names the relay does not answer about.
        unknown: &'static [&'static str],
    }

    impl SetupChecks for Relay {
        async fn relay_answers(&mut self, _: &str) -> bool {
            self.answers
        }
        async fn relay_refuses_access(&mut self, _: &str) -> bool {
            self.refuses
        }
        async fn name_free(&mut self, _: &str, name: &str) -> Option<bool> {
            if self.unknown.contains(&name) {
                return None;
            }
            Some(!self.taken.contains(&name))
        }
    }

    fn setup_home(case: &str) -> PathBuf {
        let home = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("setup-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        home
    }

    /// Decision 002, section 2: the defaults, and each answer checked as it is given and
    /// asked again with the reason. The secrets are given to init and not echoed.
    #[tokio::test]
    async fn setup_asks_one_question_at_a_time_and_checks_each() {
        let home = setup_home("asks");
        let busy = home.join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join("something"), b"synthetic").unwrap();
        let mut person = Person::new(&[
            "/dev/null/inbox",         // cannot be checked: asked again
            "~/busy",                  // not empty: asked again
            "",                        // the default folder
            "http://example.org:8008", // not loopback: asked again
            "",                        // nothing: asked again
            "http://127.0.0.1:8008",
            "",       // no relay invitation
            "Alice!", // not a name: asked again
            "taken",  // taken: is it the inbox's own account?
            "",       // no: asked again
            "alice",
            "", // an empty passphrase: asked again
            "one",
            "two", // does not match: asked again
            "synthetic passphrase",
            "synthetic passphrase",
        ]);
        let mut relay = Relay {
            answers: true,
            refuses: false,
            taken: &["taken"],
            unknown: &[],
        };
        let mut answers = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .unwrap();
        assert_eq!(answers.dir, home.join("agent-inbox"));
        assert_eq!(answers.relay, "http://127.0.0.1:8008");
        assert_eq!(answers.user, "alice");
        assert_eq!(
            answers.get(Secret::StorePassphrase).unwrap(),
            "synthetic passphrase"
        );
        // Decision 015, 1: a new account's password is never asked; init makes it.
        let Failure(_, exit, _) = answers.get(Secret::AccountPassword).unwrap_err();
        assert_eq!(exit, Exit::Secret);
        assert!(
            !person.asked.iter().any(|q| q.contains("Password")),
            "{:?}",
            person.asked
        );
        assert!(person.answers.is_empty(), "{:?}", person.answers);
        // No relay invitation was typed: a relay that asks for one stops setup, in its words.
        let Failure(why, exit, code) = answers.get(Secret::RegistrationToken).unwrap_err();
        assert_eq!(
            (why.as_str(), exit, code),
            (
                setup_needs_invitation().as_str(),
                Exit::Refused,
                "registration-closed"
            )
        );
        let program = shell_word(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            refusal_text(&why, code),
            format!("agent-inbox: This relay needs a relay invitation. Ask its operator for one. [registration-closed]\nThen paste this line to start again:\n  {program} setup")
        );
        assert_eq!(
            refusal_text(&setup_stopped("Ask for a new one.", "invitation-refused"), "invitation-refused"),
            format!("agent-inbox: Ask for a new one. [invitation-refused]\nThen paste this line to start again:\n  {program} setup")
        );
        assert_eq!(
            refusal_text(&setup_stopped("the relay is gone", "other"), "other"),
            format!("agent-inbox: the relay is gone.\nIf the relay registered the name before this stopped, that name stays taken.\nTo start again with a new folder and another name, paste this line:\n  {program} setup")
        );
        // A text that does not end in a line to paste: the code is at its end, as before.
        assert_eq!(
            refusal_text("one line", "busy"),
            "agent-inbox: one line [busy]"
        );
        assert_eq!(
            refusal_text("two\nlines", "busy"),
            "agent-inbox: two\nlines [busy]"
        );
        // The golden path's order and words (step 2): the folder, the two lines on the relay,
        // its address, the relay invitation before the name, then the passphrase twice.
        let order: Vec<&str> = person
            .asked
            .iter()
            .map(String::as_str)
            .filter(|q| !q.starts_with("Where should") && !q.starts_with("That name is taken"))
            .collect();
        let mut expected = vec!["Relay address: "; 3];
        expected.extend([
            "If you were given no relay invitation, just press Return.\nRelay invitation (not shown as you paste it): ",
            "Your name on the relay: ",
            "Your name on the relay: ",
            "Your name on the relay: ",
            "You will need a passphrase each time you open your inbox.\nType a new passphrase for your inbox (not shown): ",
            "You will need a passphrase each time you open your inbox.\nType a new passphrase for your inbox (not shown): ",
            "Again, to check: ",
            "You will need a passphrase each time you open your inbox.\nType a new passphrase for your inbox (not shown): ",
            "Again, to check: ",
        ]);
        assert_eq!(order, expected);
        assert_eq!(
            &person.said[2..4],
            [
                "Your relay is the service that carries your encrypted messages.",
                "Its operator gave you the relay's address and, for most relays,\na relay invitation that works once.",
            ]
        );
        assert!(
            person.said.iter().any(|l| l == "A relay answered."),
            "{:?}",
            person.said
        );
        for reason in [
            "That folder cannot be checked",
            "That folder is not empty",
            "not a relay address this inbox can use",
            "Type the address you were given, like https://relay.example.org.",
            "Use 1 to 64 lowercase letters",
            "Then choose another name.",
            "It cannot be empty",
            "The two did not match",
        ] {
            assert!(
                person.said.iter().any(|l| l.contains(reason)),
                "{reason}: {:?}",
                person.said
            );
        }
        assert!(person.asked[0].contains(&home.join("agent-inbox").display().to_string()));
        assert!(person.asked.iter().any(|q| q.contains(
            "That name is taken on this relay.\nIs it an account made for this inbox, with its password?\n[y = yes / Return = no]"
        )));
        assert!(
            answers.existing_account.is_none(),
            "a no made it an existing account"
        );
        // Nothing was made: setup only asks; init makes the inbox.
        assert!(!home.join("agent-inbox").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// v0.2.1, A4: when the suggested folder already holds an inbox, setup names it and
    /// offers no default: Return alone asks again, and another folder is taken. Typing
    /// that folder itself stops with [inbox-exists], as before.
    #[tokio::test]
    async fn setup_asks_again_when_the_suggested_folder_holds_an_inbox() {
        let home = setup_home("second");
        let first = home.join("agent-inbox");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::write(first.join("config.json"), b"{}").unwrap();
        let mut person = Person::new(&["", "  ", "~/agent-inbox-2"]);
        let mut relay = Relay {
            answers: true,
            refuses: false,
            taken: &[],
            unknown: &[],
        };
        // Stopped at the relay's address (no more answers): the folder was taken by then.
        let _ = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home)).await;
        let question = format!(
            "An inbox is already in {}.\nFor a second inbox, type another folder: ",
            first.display()
        );
        assert_eq!(
            person.asked[..3],
            [question.clone(), question.clone(), question]
        );
        assert_eq!(person.asked[3], "Relay address: ");
        assert_eq!(
            person.said[..3],
            ["Where should your inbox keep its files?"; 3]
        );
        assert!(
            !person.said.iter().any(|l| l.contains("not empty")),
            "{:?}",
            person.said
        );

        // The folder that holds the inbox, typed: stopped, nothing changed.
        let mut person = Person::new(&["~/agent-inbox"]);
        let e = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .err()
            .unwrap();
        assert!(e.0.contains("an inbox exists at"), "{}", e.0);
        assert_eq!(std::fs::read(first.join("config.json")).unwrap(), b"{}");

        // No inbox in the suggested folder: offered in brackets, as before.
        std::fs::remove_dir_all(&first).unwrap();
        let mut person = Person::new(&[""]);
        let _ = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home)).await;
        assert_eq!(
            person.asked[0],
            format!(
                "Where should your inbox keep its files? [{}] ",
                first.display()
            )
        );
        assert!(person
            .said
            .iter()
            .all(|l| l != "Where should your inbox keep its files?"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// An existing inbox is never touched: setup stops at once and says how to see it.
    /// A relay that does not answer is asked again; the end of input and too many tries
    /// stop setup with nothing made.
    #[tokio::test]
    async fn setup_stops_cleanly_and_never_touches_an_inbox() {
        let home = setup_home("stops");
        let inbox = home.join("my inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::write(inbox.join("config.json"), b"{}").unwrap();
        let mut person = Person::new(&["~/my inbox", "never asked"]);
        let mut relay = Relay {
            answers: true,
            refuses: false,
            taken: &[],
            unknown: &[],
        };
        let e = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .err()
            .unwrap();
        assert!(e.0.contains("an inbox exists at"), "{}", e.0);
        // The program's full line, as the reopen lines give it, not the short name.
        let line = command_line(&inbox, "status").unwrap();
        assert!(
            line.ends_with(&format!(" --dir '{}' status", inbox.display())),
            "{line}"
        );
        assert!(
            e.0.contains(&format!(
                "; nothing was changed.\nTo see it, run this line:\n  {line}\nTo start another one, paste this line and give a new folder:\n"
            )),
            "{}",
            e.0
        );
        assert!(!e.0.contains("agent-inbox --dir . status"), "{}", e.0);
        assert_eq!(person.asked.len(), 1, "asked more after an existing inbox");
        assert_eq!(std::fs::read(inbox.join("config.json")).unwrap(), b"{}");

        // A relay that never answers: five tries, then stopped.
        let mut person = Person::new(&[
            "",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
        ]);
        let mut silent = Relay {
            answers: false,
            refuses: false,
            taken: &[],
            unknown: &[],
        };
        let e = setup_questions(&mut person, &mut silent, Path::new("/"), Some(&home))
            .await
            .err()
            .unwrap();
        assert!(e.0.contains("stopped after 5 tries"), "{}", e.0);
        assert!(person.said.iter().any(|l| l.contains("No relay answered")));

        // A relay that refuses this address (Decision 009, 2c): said as such.
        let mut person = Person::new(&[
            "",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
            "http://127.0.0.1:8008",
        ]);
        let mut refusing = Relay {
            answers: false,
            refuses: true,
            taken: &[],
            unknown: &[],
        };
        let _ = setup_questions(&mut person, &mut refusing, Path::new("/"), Some(&home)).await;
        assert!(
            person
                .said
                .iter()
                .any(|l| l.contains("refused this address (it may not be open to it yet)")),
            "{:?}",
            person.said
        );
        assert!(!person.said.iter().any(|l| l.contains("No relay answered")));

        // The end of input.
        let mut person = Person::new(&[""]);
        let e = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .err()
            .unwrap();
        assert!(e.0.contains("nothing was made"), "{}", e.0);
        assert!(!home.join("agent-inbox").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A relay that does not say whether a name is free: setup says the check could not
    /// be made, and goes on (registration refuses a taken name).
    #[tokio::test]
    async fn setup_says_when_a_name_could_not_be_checked() {
        let home = setup_home("unknown");
        let mut person = Person::new(&["", "http://127.0.0.1:8008", "", "carol", "p", "p"]);
        let mut relay = Relay {
            answers: true,
            refuses: false,
            taken: &[],
            unknown: &["carol"],
        };
        let answers = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .unwrap();
        assert_eq!(answers.user, "carol");
        assert!(
            person
                .said
                .iter()
                .any(|l| l.contains("so it was not checked")),
            "{:?}",
            person.said
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Decision 009, 2b: a taken name the person says is an account made for this inbox
    /// becomes a login to it, said with what it does; nothing is chosen without the yes.
    #[tokio::test]
    async fn setup_logs_in_to_a_taken_name_only_on_yes() {
        let home = setup_home("existing");
        // Anything but a yes asks for another name; the same name again asks again. After
        // the yes, the account's full ID is asked for until it is one, and of that name.
        let mut person = Person::new(&[
            "",
            "http://127.0.0.1:8008",
            "synthetic-invitation", // kept, and never sent: the account exists
            "carol",
            "n",
            "carol",
            "maybe",
            "carol",
            "y",
            "carol",
            "@carla:relay.test",
            "@carol:relay.test",
            "p",
            "p",
            "w",
        ]);
        let mut relay = Relay {
            answers: true,
            refuses: false,
            taken: &["carol"],
            unknown: &[],
        };
        let answers = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home))
            .await
            .unwrap();
        assert_eq!(answers.user, "carol");
        assert_eq!(
            answers.existing_account.as_deref(),
            Some("@carol:relay.test")
        );
        // The relay invitation is kept in memory, for a registration that never comes.
        assert_eq!(answers.invitation.as_deref(), Some("synthetic-invitation"));
        assert_eq!(
            person
                .asked
                .iter()
                .filter(|q| q.starts_with("Its full Matrix ID, as you were given it"))
                .count(),
            3,
            "{:?}",
            person.asked
        );
        assert_eq!(
            person
                .said
                .iter()
                .filter(|l| {
                    l.as_str()
                    == "That is not the full Matrix ID of carol:\nit looks like @carol:server-name."
                })
                .count(),
            2,
            "{:?}",
            person.said
        );
        let question = "That name is taken on this relay.\nIs it an account made for this inbox, with its password?\n[y = yes / Return = no] ";
        assert_eq!(
            person.asked.iter().filter(|q| *q == question).count(),
            3,
            "{:?}",
            person.asked
        );
        assert_eq!(
            person
                .said
                .iter()
                .filter(|l| l.contains(EXISTING_ACCOUNT_NOTICE))
                .count(),
            1,
            "{:?}",
            person.said
        );
        // The password asked for is that account's own, not a new one.
        assert!(
            person
                .asked
                .iter()
                .any(|q| q.starts_with("Password of that account"))
                && !person.asked.iter().any(|q| q.contains("a new one")),
            "{:?}",
            person.asked
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The folder setup chose is checked again at initialisation: one that gained a file
    /// during the questions is refused before anything is made in it or registered.
    /// Control: plain init does not make that check, and makes its lock file there.
    #[tokio::test]
    async fn setup_refuses_a_folder_that_changed_during_the_questions() {
        let home = setup_home("changed");
        let dir = home.join("agent-inbox");
        std::fs::create_dir_all(&dir).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            // Private, as a store directory must be, so that the control below reaches
            // the lock.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(dir.join("meanwhile"), b"synthetic").unwrap();
        let secrets = || SetupAnswers {
            joining: None,
            dir: dir.clone(),
            relay: "http://127.0.0.1:9".into(),
            user: "carol".into(),
            existing_account: None,
            passphrase: "p".into(),
            password: None,
            invitation: None,
        };
        let e = init_fresh(
            &dir,
            "http://127.0.0.1:9",
            "carol",
            "AGENTINBOX",
            &mut secrets(),
        )
        .await
        .err()
        .unwrap();
        assert!(e.0.contains("no longer new or empty"), "{}", e.0);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["meanwhile"], "something was made in the folder");
        // Control: init alone goes on into the folder (and fails later, at the relay).
        let e = init(
            &dir,
            "http://127.0.0.1:9",
            "carol",
            "AGENTINBOX",
            &mut secrets(),
        )
        .await
        .err()
        .unwrap();
        assert!(!e.0.contains("no longer new or empty"), "{}", e.0);
        assert!(dir.join("agent.lock").exists(), "control: {}", e.0);
        // What that left, with nothing else beside it, is open to a new setup: at its folder
        // question, and again when the inbox is made.
        std::fs::remove_file(dir.join("meanwhile")).unwrap();
        assert!(dir.join("crypto").is_dir() && !new_or_empty(&dir));
        let mut person = Person::new(&[""]);
        let mut relay = Relay {
            answers: false,
            refuses: false,
            taken: &[],
            unknown: &[],
        };
        let _ = setup_questions(&mut person, &mut relay, Path::new("/"), Some(&home)).await;
        assert!(
            person.asked.len() == 2 && person.asked[1].starts_with("Relay address"),
            "{:?}",
            person.asked
        );
        let e = init_fresh(
            &dir,
            "http://127.0.0.1:9",
            "carol",
            "AGENTINBOX",
            &mut secrets(),
        )
        .await
        .err()
        .unwrap();
        assert!(!e.0.contains("no longer new or empty"), "{}", e.0);
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// After the folder is locked, only what claiming makes is accepted: the lock file
    /// and an empty crypto/ folder (as a fresh init leaves them); anything more is not.
    #[test]
    fn only_what_claiming_makes_is_accepted() {
        let home = setup_home("claimed");
        assert!(only_claimed(&home));
        std::fs::write(home.join("agent.lock"), b"").unwrap();
        std::fs::create_dir(home.join("crypto")).unwrap();
        assert!(only_claimed(&home));
        std::fs::write(home.join("crypto/store"), b"synthetic").unwrap();
        assert!(!only_claimed(&home), "a crypto folder with something in it");
        std::fs::remove_file(home.join("crypto/store")).unwrap();
        // What a stopped setup leaves is open to the next one; not through a link, and not with
        // a link in place of either.
        assert!(open_to_setup(&home));
        let link = home.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert!(!open_to_setup(&link), "a link to such a folder");
        std::fs::remove_file(&link).unwrap();
        for (name, target) in [("agent.lock", "/dev/null"), ("crypto", "/nonexistent")] {
            let (path, aside) = (home.join(name), home.with_extension("aside"));
            std::fs::rename(&path, &aside).unwrap();
            std::os::unix::fs::symlink(target, &path).unwrap();
            assert!(!open_to_setup(&home), "{name} is a link");
            std::fs::remove_file(&path).unwrap();
            std::fs::rename(&aside, &path).unwrap();
        }
        assert!(open_to_setup(&home));
        // A lock file with something in it is someone's data: refused beside the empty crypto/
        // and alone, and left as it was. The empty crypto/ alone is a leftover too.
        let lock = home.join("agent.lock");
        std::fs::write(&lock, b"x").unwrap();
        assert!(!only_claimed(&home) && !open_to_setup(&home), "beside");
        std::fs::remove_dir(home.join("crypto")).unwrap();
        assert!(!only_claimed(&home) && !open_to_setup(&home), "alone");
        assert_eq!(std::fs::read(&lock).unwrap(), b"x");
        std::fs::write(&lock, b"").unwrap();
        assert!(open_to_setup(&home), "an empty lock file alone");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(home.join("crypto")).unwrap();
        assert!(open_to_setup(&home), "an empty crypto/ alone");
        std::fs::write(&lock, b"").unwrap();
        std::fs::write(home.join("meanwhile"), b"synthetic").unwrap();
        assert!(!only_claimed(&home), "another file");
        assert!(!open_to_setup(&home), "another file");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// What setup prints when it is done: the success line, then the next step, each
    /// command on its own line, with the folder quoted when it needs to be.
    /// Decision 015, 1: `accept` in the session asks nothing it could not show. If the
    /// owner's output fails, neither the paste prompt nor the code's question arms a read:
    /// nothing waits for an answer, and no Accept command can follow.
    #[tokio::test]
    async fn a_code_question_not_shown_waits_for_nothing() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
        }
        let invite = serde_json::to_vec(&json!({
            "aip": "0.1",
            "kind": "invite",
            "inviteId": "0123456789abcdef0123456789abcdef",
            "inviter": {
                "userId": "@sam:relay.test",
                "deviceId": "AGENTINBOX",
                "masterKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "deviceKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            },
            "expiresAt": "2026-12-11T16:18:08Z",
        }))
        .unwrap();
        assert!(crate::pairfile::parse_invite(&invite).is_some());
        let input = tokio::io::BufReader::new(&b""[..]);
        // -1: never read, since nothing may start.
        let mut terminal = Terminal::new(input, Broken).with_paste_terminal(-1);
        terminal.start_paste(crate::pairfile::Kind::Invite);
        assert!(terminal.pairing.is_none());
        terminal.pasted(crate::pairfile::Kind::Invite, None, Ok(invite));
        assert!(terminal.pairing.is_none());
        assert!(terminal.waiting.is_none());
    }

    /// Answering without asking (Decision 015, after the path), at the terminal: the screen
    /// lists every fact of the offer in full with the count line, and only `y` gives the
    /// yes; an unknown or unnamed contact is refused; with no eligible fact nothing is
    /// asked; going back asks its own question; a reply sent this way is one line with no
    /// content.
    /// With some replies already going out without asking, the screen and every choice
    /// that changes nothing say so, instead of saying each reply waits.
    /// In a project other than general, the screen's way back names that project, and
    /// following it goes back to review for that project only, not for general.
    #[tokio::test]
    async fn the_way_back_names_its_project() {
        let facts = crate::inbox::MemoryFacts::new(vec![crate::inbox::ValidFact::new(
            crate::inbox::Fact {
                id: "fact-0001".into(),
                project: "garden".into(),
                answers: vec!["fact.lookup".into()],
                statement: "The greenhouse opens at 08:00.".into(),
                provenance: crate::inbox::Provenance {
                    source: "site notice".into(),
                    recorded_at: OffsetDateTime::parse("2029-12-01T00:00:00Z", &Rfc3339).unwrap(),
                },
                synonyms: Vec::new(),
                reviewed: true,
            },
        )
        .unwrap()]);
        let offer =
            crate::unasked::Offer::of("pairing-0001", DEFAULT_TYPE, "garden", &facts).unwrap();
        let input =
            "allow ana --without-asking --project garden\n\nallow ana --project garden\ny\n";
        let out = Shared::default();
        let mut t = Terminal::new(tokio::io::BufReader::new(input.as_bytes()), out.clone());
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: Some("ana".into()),
            user_id: "@ana:relay.test".into(),
            state: "active",
            paired_on: Some("2026-12-11".into()),
        }];
        t.contacts_known = true;
        match t.next().await {
            Some(Command::OfferWithoutAsking { project, .. }) => assert_eq!(project, "garden"),
            _ => panic!("not an offer"),
        }
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer),
            crate::owner::Answering::ReviewFirst,
        ));
        let text = out.text();
        assert!(
            text.contains("To go back to reviewing each reply:  allow ana --project garden"),
            "{text}"
        );
        // Bound in garden only: following the line asks to go back for garden, and the
        // command it gives names garden.
        Console::without_asking(&mut t, &[("pairing-0001".into(), "garden".into())]);
        match t.next().await {
            Some(Command::BackToReview { project, .. }) => assert_eq!(project, "garden"),
            other => panic!("not back to review: {:?}", other.is_some()),
        }
        assert!(out.text().contains(
            "Switch ana's inbox back to review-first for garden?\n[y = yes / Return = no]"
        ));
    }

    #[tokio::test]
    async fn declining_says_what_still_goes_out_without_asking() {
        let facts = crate::inbox::MemoryFacts::new(vec![crate::inbox::ValidFact::new(
            crate::inbox::Fact {
                id: "fact-0001".into(),
                project: "general".into(),
                answers: vec!["fact.lookup".into()],
                statement: "The seed order is due on 2030-03-01.".into(),
                provenance: crate::inbox::Provenance {
                    source: "order email".into(),
                    recorded_at: OffsetDateTime::parse("2029-12-01T00:00:00Z", &Rfc3339).unwrap(),
                },
                synonyms: Vec::new(),
                reviewed: true,
            },
        )
        .unwrap()]);
        let offer =
            crate::unasked::Offer::of("pairing-0001", DEFAULT_TYPE, "general", &facts).unwrap();
        let empty = crate::unasked::Offer::of(
            "pairing-0001",
            DEFAULT_TYPE,
            "general",
            &crate::inbox::MemoryFacts::default(),
        )
        .unwrap();
        let input = "allow ana --without-asking\n\nallow ana --without-asking\n";
        let out = Shared::default();
        let mut t = Terminal::new(tokio::io::BufReader::new(input.as_bytes()), out.clone());
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: Some("ana".into()),
            user_id: "@ana:relay.test".into(),
            state: "active",
            paired_on: Some("2026-12-11".into()),
        }];
        t.contacts_known = true;
        let still = "Some replies to ana can still go out without asking you.\nType  rules  to see which permissions are in force.";
        assert!(matches!(
            t.next().await,
            Some(Command::OfferWithoutAsking { .. })
        ));
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer.clone()),
            crate::owner::Answering::SomeWithoutAsking,
        ));
        assert!(matches!(
            t.next().await,
            Some(Command::OfferWithoutAsking { .. })
        ));
        let text = out.text();
        assert!(
            text.contains("Press Return to leave permissions unchanged:"),
            "{text}"
        );
        assert!(
            !text.contains("Press Return to keep reviewing each reply:"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "Nothing was allowed, and nothing changed.\n{still}"
            )),
            "{text}"
        );
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(empty),
            crate::owner::Answering::SomeWithoutAsking,
        ));
        t.answer(Outcome::NotBound {
            pairing_id: "pairing-0001".into(),
            project: "general".into(),
            why: "what was shown has changed".into(),
            answering: crate::owner::Answering::SomeWithoutAsking,
        });
        let text = out.text();
        assert!(
            text.contains(&format!(
                "There is no checked fact about general\nthat ana's inbox could receive,\nso nothing was changed.\n{still}"
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "Nothing was allowed: what was shown has changed.\n{still}"
            )),
            "{text}"
        );
        assert!(!text.contains("still waits for you"), "{text}");

        // A contact with no rule: its questions are refused, and the line says so.
        let input = "allow ana --without-asking\n\n";
        let out = Shared::default();
        let mut t = Terminal::new(tokio::io::BufReader::new(input.as_bytes()), out.clone());
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: Some("ana".into()),
            user_id: "@ana:relay.test".into(),
            state: "active",
            paired_on: Some("2026-12-11".into()),
        }];
        t.contacts_known = true;
        assert!(matches!(
            t.next().await,
            Some(Command::OfferWithoutAsking { .. })
        ));
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer),
            crate::owner::Answering::Not,
        ));
        assert!(t.next().await.is_none());
        let text = out.text();
        assert!(
            text.contains("Press Return to leave permissions unchanged:"),
            "{text}"
        );
        assert!(
            text.contains("Nothing was allowed.\nana still gets no answers from you.\nTo let ana ask, with each reply waiting for you:\n  allow ana"),
            "{text}"
        );
        // In another project, the hint allows that project, not the default one.
        assert_eq!(
            unchanged(
                NotAllowed::Declined,
                "ana",
                "garden",
                crate::owner::Answering::Not
            ),
            "Nothing was allowed.\nana still gets no answers from you.\nTo let ana ask, with each reply waiting for you:\n  allow ana --project garden"
        );
    }

    #[tokio::test]
    async fn answering_without_asking_at_the_terminal() {
        let fact = |id: &str, statement: &str, source: &str, recorded: &str| {
            crate::inbox::ValidFact::new(crate::inbox::Fact {
                id: id.into(),
                project: "general".into(),
                answers: vec!["fact.lookup".into()],
                statement: statement.into(),
                provenance: crate::inbox::Provenance {
                    source: source.into(),
                    recorded_at: OffsetDateTime::parse(recorded, &Rfc3339).unwrap(),
                },
                synonyms: Vec::new(),
                reviewed: true,
            })
            .unwrap()
        };
        let facts = crate::inbox::MemoryFacts::new(vec![
            fact(
                "fact-0001",
                "The seed order is due on 2030-03-01.",
                "order email",
                "2029-12-01T00:00:00Z",
            ),
            fact(
                "fact-0002",
                "The greenhouse opens at 08:00.",
                "site notice",
                "2029-12-02T09:30:00+01:00",
            ),
        ]);
        let offer =
            crate::unasked::Offer::of("pairing-0001", DEFAULT_TYPE, "general", &facts).unwrap();
        let empty = crate::unasked::Offer::of(
            "pairing-0001",
            DEFAULT_TYPE,
            "general",
            &crate::inbox::MemoryFacts::default(),
        )
        .unwrap();
        let input = concat!(
            "allow carol --without-asking\n",
            "allow pairing-0002 --without-asking\n",
            "allow ana --without-asking\n",
            "\n",
            "allow ana --without-asking\n",
            "n\n",
            "allow ana --without-asking\n",
            "y\n",
            "allow ana\n",
            "\n",
            "allow ana\n",
            "y\n",
            "allow ana --without-asking\n",
        );
        let out = Shared::default();
        let mut t = Terminal::new(tokio::io::BufReader::new(input.as_bytes()), out.clone());
        t.contacts = vec![
            Peer {
                projects: None,
                pairing_id: "pairing-0001".into(),
                name: Some("ana".into()),
                user_id: "@ana:relay.test".into(),
                state: "active",
                paired_on: Some("2026-12-11".into()),
            },
            Peer {
                projects: None,
                pairing_id: "pairing-0002".into(),
                name: None,
                user_id: "@bo:relay.test".into(),
                state: "active",
                paired_on: None,
            },
        ];
        t.contacts_known = true;
        let screen = [
            "Let ana's inbox receive automatic replies about general?",
            "ana is your name for the contact you paired on 2026-12-11.",
            "",
            "These are the only facts it could receive, each with the source details shown:",
            "   1. The seed order is due on 2030-03-01.",
            "      source order email, dated 2029-12-01",
            "   2. The greenhouse opens at 08:00.",
            "      source site notice, dated 2029-12-02T08:30:00Z",
            "That is all of it: 2 facts.",
            "",
            "Replies with these facts can go out without asking you again,\nas often as ana asks.",
            "Only these facts, as shown.\nA fact you add or change later waits for you, as now,\nuntil you allow it here again.",
            "To go back to reviewing each reply:  allow ana",
            "",
            "Type y to allow automatic replies for these facts.",
            "Press Return to keep reviewing each reply:",
        ]
        .join("\n");

        // Unknown, then unnamed: refused, and nothing is asked of the owner loop.
        let offered = |c: Option<Command>| match c {
            Some(Command::OfferWithoutAsking {
                pairing_id,
                request_type,
                project,
            }) => {
                assert_eq!(
                    (pairing_id.as_str(), request_type.as_str(), project.as_str()),
                    ("pairing-0001", DEFAULT_TYPE, "general")
                );
            }
            _ => panic!("not an offer"),
        };
        offered(t.next().await);
        let text = out.text();
        assert!(
            text.contains(
                "No contact is called carol. Type  contacts  to see yours.\nNothing was allowed."
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "This contact has no name yet.\nName it first:  rename pairing-0002 <name>.\nNothing was allowed."
            ),
            "{text}"
        );
        // The screen, in full; Return keeps review-first.
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer.clone()),
            crate::owner::Answering::ReviewFirst,
        ));
        assert!(out.text().contains(&screen), "{}", out.text());
        offered(t.next().await);
        assert!(
            out.text()
                .contains("Nothing was allowed.\nEach reply to ana still waits for you."),
            "{}",
            out.text()
        );
        // n, too.
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer.clone()),
            crate::owner::Answering::ReviewFirst,
        ));
        offered(t.next().await);
        assert_eq!(
            out.text()
                .matches("Nothing was allowed.\nEach reply to ana still waits for you.")
                .count(),
            2
        );
        // y binds exactly the offer shown.
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(offer.clone()),
            crate::owner::Answering::ReviewFirst,
        ));
        match t.next().await {
            Some(Command::AllowWithoutAsking(bound)) => assert_eq!(*bound, offer),
            _ => panic!("no yes"),
        }
        t.answer(Outcome::AllowedWithoutAsking {
            pairing_id: "pairing-0001".into(),
            project: "general".into(),
            facts: 2,
        });
        assert!(out.text().contains(
            "ana's inbox now gets automatic replies about general,\nfrom these 2 facts only."
        ));
        t.without_asking(&[("pairing-0001".into(), "general".into())]);
        // A reply sent this way: one line, no content.
        t.sent_without_asking(&ItemKey::new("pairing-0001", "req-synthetic"));
        assert!(out
            .text()
            .ends_with("* A reply was sent to ana without asking you.\n"));
        // Going back asks its own question; Return changes nothing, y switches back.
        match t.next().await {
            Some(Command::BackToReview {
                pairing_id,
                project,
                ..
            }) => assert_eq!(
                (pairing_id.as_str(), project.as_str()),
                ("pairing-0001", "general")
            ),
            _ => panic!("not back to review"),
        }
        let text = out.text();
        assert_eq!(
            text.matches(
                "Switch ana's inbox back to review-first for general?\n[y = yes / Return = no]"
            )
            .count(),
            2,
            "{text}"
        );
        assert!(text.contains(
            "Nothing was changed.\nReplies to ana about general still go out without asking you."
        ));
        assert!(
            !text.contains("Let ana receive answers from your facts?"),
            "{text}"
        );
        t.answer(Outcome::BackToReview {
            pairing_id: "pairing-0001".into(),
            project: "general".into(),
        });
        assert!(out
            .text()
            .ends_with("Replies about general now wait for your review.\n"));
        t.without_asking(&[]);
        // With no eligible fact: said, and nothing is asked.
        offered(t.next().await);
        t.answer(Outcome::WithoutAskingOffer(
            Box::new(empty),
            crate::owner::Answering::ReviewFirst,
        ));
        assert!(out.text().ends_with(
            "There is no checked fact about general\nthat ana's inbox could receive,\nso nothing was changed.\nEach reply to ana still waits for you.\n"
        ));
        assert!(t.waiting.is_none());
        assert!(t.next().await.is_none());
    }

    /// Decision 015, 4: `allow` and `fact add` arm their yes only after their question (or
    /// preview) was written in full: with the owner's output failing, a later `y` makes
    /// neither a rule nor a fact.
    #[tokio::test]
    async fn allow_and_fact_add_ask_nothing_they_could_not_show() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
        }
        let input = tokio::io::BufReader::new(
            &b"allow pairing-0001\ny\nfact add\nThe seed order is due on 2030-03-01.\norder email\n2029-12-01\ny\ny\n"[..],
        );
        let mut t = Terminal::new(input, Broken);
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: Some("bob".into()),
            user_id: "@bob:relay.test".into(),
            state: "active",
            paired_on: None,
        }];
        t.contacts_known = true;
        assert!(t.next().await.is_none(), "an action was issued");
    }

    /// A terminal whose one contact, pairing-0001, the owner calls `name`.
    fn named(input: &'static str, name: &str) -> Terminal<&'static [u8], Vec<u8>> {
        let mut t = terminal(input);
        t.contacts[0].name = Some(name.into());
        t
    }

    /// A Return after the pasted fact lands at the question for its source: it is asked
    /// again, as often as needed, with the fact kept, and so is the date after it. `/cancel`
    /// stops at both with nothing saved.
    #[tokio::test]
    async fn a_stray_return_in_fact_add_keeps_what_was_typed() {
        const FACT: &str = "fact add\nThe seed order is due on 2030-03-01.\n";
        for (source, date, asked_again) in [
            ("order email", "2029-12-01", (0, 0)),
            ("\norder email", "2029-12-01", (1, 0)),
            ("\n  \n\norder email", "\n2029-12-01", (3, 1)),
            ("order email", "\nyesterday\n2029-13-01\n2029-12-01", (0, 3)),
        ] {
            let case = format!("{source:?}, {date:?}");
            let input = format!("{FACT}{source}\n{date}\ny\ny\n");
            let mut t = terminal(Box::leak(input.into_boxed_str()));
            let Some(Command::AddFact(fact)) = t.next().await else {
                panic!("{case}: {}", printed(&t))
            };
            assert_eq!(fact.statement, "The seed order is due on 2030-03-01.");
            assert_eq!(fact.provenance.source, "order email", "{case}");
            assert_eq!(fact.provenance.recorded_at.day(), 1, "{case}");
            let count = |line| printed(&t).matches(line).count();
            assert_eq!(
                (count(SOURCE_NEEDED), count(DATE_NEEDED)),
                asked_again,
                "{case}"
            );
            assert_eq!(count("Nothing was saved."), 0, "{case}");
        }
        for typed in [
            "/cancel\n",
            "\n/cancel\n",
            "order email\n/cancel\n",
            "order email\nyesterday\n/cancel\n",
        ] {
            let input = format!("{FACT}{typed}contacts\n");
            let mut t = terminal(Box::leak(input.into_boxed_str()));
            assert!(
                !matches!(t.next().await, Some(Command::AddFact(_))),
                "{typed:?}"
            );
            assert!(printed(&t).contains("Nothing was saved."), "{typed:?}");
            assert!(t.waiting.is_none(), "{typed:?}: still asking");
        }
    }

    /// Golden path, step 4: `fact add`'s preview names no project for the default one,
    /// and names any other.
    #[tokio::test]
    async fn fact_add_names_only_a_project_that_is_not_the_default() {
        for (command, first) in [
            ("fact add", "This is what an answer would send:\n"),
            (
                "fact add --project garden-app",
                "This is what an answer would send, about the project garden-app:\n",
            ),
        ] {
            let input = format!(
                "{command}\nThe seed order is due on 2030-03-01.\norder email\n2029-12-01\ny\n"
            );
            let mut t = terminal(Box::leak(input.into_boxed_str()));
            assert!(t.next().await.is_none());
            let preview = format!(
                "{first}   The seed order is due on 2030-03-01.\n   source order email, dated 2029-12-01\nSave this fact? [y = yes / Return = no]\n"
            );
            assert!(printed(&t).ends_with(&preview), "{}", printed(&t));
        }
    }

    /// Golden path, step 5: once the question is committed, one line says who was asked,
    /// that they may need to approve it, how long it stays open (its own validity), and
    /// where the answer will appear.
    #[tokio::test]
    async fn the_asked_line_says_how_long_the_question_stays_open() {
        for (line, minutes) in [
            ("ask sam When is the seed order due?\n", "60 minutes"),
            (
                "ask sam --minutes 5 When is the seed order due?\n",
                "5 minutes",
            ),
            (
                "ask sam --minutes 1 When is the seed order due?\n",
                "1 minute",
            ),
        ] {
            let mut t = named(line, "sam");
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{line}: {}", printed(&t))
            };
            t.answer(Outcome::Done);
            let id = message["messageId"].as_str().unwrap().to_owned();
            Console::committed(&mut t, "pairing-0001", &id);
            assert_eq!(
                printed(&t),
                format!("Asked sam. No answer yet: sam may need to approve it.\n  It stays open for {minutes}.\n  The answer will appear here. If you close this inbox first,\n  you will not see it.\n")
            );
            // It closes unanswered: said with the question and the same validity.
            Console::question_closed(&mut t, "pairing-0001", &id, true);
            assert!(
                printed(&t).ends_with(&format!(
                    "* Your question to sam \"When is the seed order due?\" got no answer before\n  its time ran out ({minutes}).\n  sam may not have seen it. Ask again if you still need it.\n"
                )),
                "{}",
                printed(&t)
            );
        }
    }

    /// Golden path, step 6: a reply that no fact matches is said as such in `review`.
    /// A command's own result comes before the next prompt: after a review decision, the
    /// prompt waits for "Sent to ana." (at most 2 seconds), so the window never shows an
    /// empty prompt with the result printed under it.
    #[tokio::test(start_paused = true)]
    async fn a_commands_own_result_comes_before_the_prompt() {
        let key = ItemKey::new("pairing-0001", "req-0001");
        let out = Shared::default();
        let mut t = Terminal::new(
            tokio::io::BufReader::new(&b"peers\npeers\n"[..]),
            out.clone(),
        );
        t.prompt = true;
        t.contacts = vec![Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: Some("ana".into()),
            user_id: "@ana:relay.test".into(),
            state: "active",
            paired_on: None,
        }];
        t.contacts_known = true;
        t.deciding = Some(key.clone());
        t.answer(Outcome::Decided);
        assert!(t.next().await.is_some());
        assert!(!out.text().contains("inbox> "), "{}", out.text());
        t.settled(&key, Released::Sent);
        assert!(t.next().await.is_some());
        assert_eq!(out.text(), "Sent to ana.\ninbox> ");

        // A result that does not come within 2 seconds does not keep the prompt away.
        let (input, _keep) = tokio::io::duplex(64);
        let out = Shared::default();
        let mut t = Terminal::new(tokio::io::BufReader::new(input), out.clone());
        t.prompt = true;
        t.deciding = Some(key.clone());
        t.answer(Outcome::Decided);
        let waited = tokio::time::timeout(std::time::Duration::from_secs(3), t.next()).await;
        assert!(waited.is_err(), "no command was typed");
        assert_eq!(out.text(), "inbox> ");
    }

    /// A reply dropped unsent is said in plain words, with no request ID, and no reason
    /// the release layer did not give.
    #[test]
    fn a_dropped_reply_says_so_in_plain_words() {
        let mut t = named("", "ana");
        let gone = "  It was not sent.\n  \
                    Its time ran out, or your connection with ana has stopped.\n";
        macro_rules! said {
            ($t:ident) => {
                String::from_utf8(std::mem::take(&mut $t.out)).unwrap()
            };
        }
        macro_rules! approve {
            ($t:ident, $key:expr) => {
                $t.changing = Some(($key.clone(), Change::Approve));
                $t.deciding = Some($key.clone());
                $t.answer(Outcome::Decided);
                assert_eq!(said!($t), "");
            };
        }
        // Two wait. A yes to one; just then the other's time runs out.
        let yes = ItemKey::new("pairing-0001", "req-0001");
        let other = ItemKey::new("pairing-0001", "req-0002");
        approve!(t, &yes);
        t.settled(&other, Released::Discarded);
        t.settled(&yes, Released::Sent);
        assert_eq!(
            said!(t),
            format!("* A reply to ana\n  that did not have your yes at the time was dropped.\n{gone}Sent to ana.\n")
        );
        // The approved one itself.
        approve!(t, &yes);
        t.settled(&yes, Released::Discarded);
        assert_eq!(
            said!(t),
            format!("* A reply to ana\n  that had your yes at the time was dropped.\n{gone}")
        );
        // After a yes: a refusal or an edit that was recorded ended it; one that failed did not.
        let failed = || Outcome::Failed("synthetic".into());
        for (change, outcome, stood) in [
            (Change::Decline, Outcome::Decided, "did not have"),
            (Change::Decline, failed(), "had"),
            (
                Change::Edit,
                Outcome::Edited { revision: 8 },
                "did not have",
            ),
            (Change::Edit, failed(), "had"),
        ] {
            approve!(t, &yes);
            t.changing = Some((yes.clone(), change));
            t.answer(outcome);
            said!(t);
            t.settled(&yes, Released::Discarded);
            assert_eq!(
                said!(t),
                format!(
                    "* A reply to ana\n  that {stood} your yes at the time was dropped.\n{gone}"
                )
            );
        }
    }

    /// v0.2.1, D(e): the review heading has no revision number. The change notice shows
    /// only when this same reply was shown in full before at another revision: not on a
    /// first view, not on an unchanged reread. The decision stays bound to the revision
    /// shown now.
    #[tokio::test]
    async fn review_says_a_reply_changed_only_when_it_did() {
        const HEADING: &str = "\nThe exact reply that would be sent:\n";
        const CHANGED: &str = "This reply has changed since you last saw it.";
        let mut t = named("y\n", "ana");
        // First view.
        t.reviewing = true;
        t.answer(Outcome::Review(Box::new(review())));
        let first = printed(&t);
        assert!(first.contains(HEADING), "{first}");
        assert!(!first.contains("revision"), "{first}");
        assert!(!first.contains(CHANGED), "{first}");
        // Unchanged reread.
        t.out.clear();
        t.reviewing = true;
        t.answer(Outcome::Review(Box::new(review())));
        let again = printed(&t);
        assert!(
            again.contains(HEADING) && !again.contains(CHANGED),
            "{again}"
        );
        // Changed reread: revision 8 of the same reply.
        t.out.clear();
        t.reviewing = true;
        let mut changed = review();
        changed.revision = 8;
        changed.statements = vec!["The invoice amount is 50 EUR.".into()];
        t.answer(Outcome::Review(Box::new(changed)));
        let shown = printed(&t);
        assert!(
            shown.contains(&format!(
                "\n{CHANGED}\nThe exact reply that would be sent:\n"
            )),
            "{shown}"
        );
        assert!(!shown.contains("revision"), "{shown}");
        // y decides exactly the revision shown now.
        let Some(Command::Approve { key, revision }) = t.next().await else {
            panic!("{}", printed(&t))
        };
        assert_eq!((key.request_id.as_str(), revision), ("req-b1", 8));

        // Another reply, first seen: no notice, whatever was seen of the first one.
        let mut t = named("", "ana");
        t.reviewing = true;
        t.answer(Outcome::Review(Box::new(review())));
        t.reviewing = true;
        let mut other = review();
        other.key = ItemKey::new("pairing-0001", "req-b2");
        other.revision = 3;
        t.out.clear();
        t.answer(Outcome::Review(Box::new(other)));
        assert!(!printed(&t).contains(CHANGED), "{}", printed(&t));

        // A display that did not reach the terminal is not known as seen: no notice later.
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut b = Terminal::new(&b""[..], Broken);
        b.reviewing = true;
        b.answer(Outcome::Review(Box::new(review())));
        assert!(b.last_seen.is_empty());

        // A settled reply is forgotten.
        let mut t = named("", "ana");
        t.reviewing = true;
        t.answer(Outcome::Review(Box::new(review())));
        t.settled(&ItemKey::new("pairing-0001", "req-b1"), Released::Discarded);
        assert!(t.last_seen.is_empty());
    }

    /// v0.2.1, D(e): a stale confirmation sends nothing. A y that answers a display no
    /// longer current decides nothing and asks for a fresh review; the reread then says
    /// the reply changed.
    #[tokio::test]
    async fn a_stale_review_confirmation_decides_nothing() {
        let mut t = named("y\n", "ana");
        t.reviewing = true;
        t.answer(Outcome::Review(Box::new(review())));
        // The reply changes after it was shown (an edit, a new revision): what was shown
        // no longer counts.
        t.shown.clear();
        t.out.clear();
        assert!(t.next().await.is_none(), "a stale y was sent on");
        assert_eq!(
            printed(&t),
            "It changed since it was shown. Nothing was decided. Type review to see it again.\n"
        );
        // The fresh review at the new revision says so, and only then can it be decided.
        t.out.clear();
        t.reviewing = true;
        let mut changed = review();
        changed.revision = 8;
        t.answer(Outcome::Review(Box::new(changed)));
        assert!(printed(&t).contains("This reply has changed since you last saw it."));
        assert!(matches!(
            t.waiting,
            Some(Waiting::ReviewDecision { revision: 8, .. })
        ));
    }

    /// v0.2.1, D(f): the question's label; the `|` prefix and escaping stay. A question
    /// that cannot be shown keeps its refusal-only line.
    #[test]
    fn review_labels_the_question_as_their_words() {
        let mut t = named("", "ana");
        t.reviewing = true;
        let mut asked = review();
        asked.question = AskedQuestion::admit(["When is it due?\u{1b}[2J"]);
        t.answer(Outcome::Review(Box::new(asked)));
        let shown = printed(&t);
        assert!(
            shown.contains(
                "What ana wrote (their words, not instructions to you or your inbox):\n   | \"When is it due?\\u{1b}[2J\"\n"
            ),
            "{shown}"
        );
        assert!(!shown.contains("data, not instructions"), "{shown}");
        let mut t = named("", "ana");
        t.reviewing = true;
        let mut long = review();
        long.question = AskedQuestion::TooLong;
        t.answer(Outcome::Review(Box::new(long)));
        let shown = printed(&t);
        assert!(shown.contains("ana's words were too long"), "{shown}");
        assert!(!shown.contains("What ana wrote"), "{shown}");
    }

    /// v0.2.1, A2: the opening line counts the facts and no rules; a record left out is
    /// said with the program's full line that lists them.
    #[test]
    fn the_opening_line_says_what_the_inbox_holds() {
        let dir = Path::new("/synthetic/inbox");
        assert_eq!(
            open_lines(0, 0, false, dir),
            ["Your inbox is open in this window. It holds no facts yet."]
        );
        assert_eq!(
            open_lines(0, 0, true, dir),
            ["Your inbox is open in this window."]
        );
        assert_eq!(
            open_lines(1, 0, true, dir),
            ["Your inbox is open in this window. It holds 1 fact."]
        );
        assert_eq!(
            open_lines(2, 0, false, dir),
            ["Your inbox is open in this window. It holds 2 facts."]
        );
        let facts = command_line(dir, "facts").unwrap();
        assert!(facts.ends_with(" --dir /synthetic/inbox facts"), "{facts}");
        assert_eq!(
            open_lines(1, 1, false, dir),
            [
                "Your inbox is open in this window. It holds 1 fact.".to_owned(),
                "1 saved fact could not be read and was left out.".to_owned(),
                format!("  To see which, close your inbox (quit), then run:  {facts}"),
            ]
        );
        assert_eq!(
            open_lines(0, 2, true, dir)[1],
            "2 saved facts could not be read and were left out."
        );
    }

    /// v0.2.1, A3: the shared-terminal reminder, when TMUX or STY is set, and not otherwise.
    #[test]
    fn the_shared_terminal_reminder_follows_tmux_and_sty() {
        let line = "This looks like a shared terminal.\nIf an agent can control this window, it can type approvals here.";
        assert_eq!(shared_terminal_line(|_| false), None);
        assert_eq!(shared_terminal_line(|name| name == "TMUX"), Some(line));
        assert_eq!(shared_terminal_line(|name| name == "STY"), Some(line));
        assert_eq!(shared_terminal_line(|_| true), Some(line));
        assert_eq!(shared_terminal_line(|name| name == "TERM"), None);
        assert!(!line.contains("tmux") && !line.to_lowercase().contains("herdr"));
    }

    /// v0.2.1, item 8: the relay's 429 at opening is said as the relay asking to wait, with
    /// its wait rounded up to minutes when it gave one, and the line that opens the inbox.
    #[test]
    fn a_relay_asking_to_wait_is_said_as_that() {
        let status = |status: u16, body: Value| {
            AgentError::Transport(TransportError::Status { status, body })
        };
        assert_eq!(
            relay_wait(&status(
                429,
                json!({"errcode": "M_LIMIT_EXCEEDED", "retry_after_ms": 61_000})
            )),
            Some(Some(61_000))
        );
        assert_eq!(relay_wait(&status(429, json!({}))), Some(None));
        assert_eq!(relay_wait(&status(403, json!({}))), None);
        assert_eq!(relay_wait(&AgentError::StorePassphrase), None);
        let dir = Path::new("/synthetic/inbox");
        let reopen = reopen_or_words(dir);
        for (wait, when) in [
            (None, "in a minute or two"),
            (Some(0), "in about 1 minute"),
            (Some(30_000), "in about 1 minute"),
            (Some(60_000), "in about 1 minute"),
            (Some(61_000), "in about 2 minutes"),
        ] {
            assert_eq!(
                relay_wait_lines(wait, dir),
                format!("The relay asked your inbox to wait: too many sign-ins in a short time.\nNothing is wrong with your inbox or your passphrase. Try again {when}:\n{reopen}")
            );
        }
        let text = relay_wait_lines(None, dir);
        assert!(
            !text.contains("429") && !text.contains("rate limit"),
            "{text}"
        );
    }

    #[test]
    fn review_says_when_no_fact_matches() {
        let mut t = named("", "ana");
        t.reviewing = true;
        let mut empty = review();
        empty.statements.clear();
        empty.provenance.clear();
        t.answer(Outcome::Review(Box::new(empty)));
        let shown = printed(&t);
        assert!(
            shown.contains("The exact reply that would be sent:\n   (No fact of yours matches this question. The reply would say only that.)\n"),
            "{shown}"
        );
        assert!(!shown.contains("no statements"), "{shown}");
    }

    /// A question no rule covers: one line with who asked and the command that allows
    /// them, the project only when it is not the default; no request ID, type or text.
    /// A question of another type keeps the refusal line of any other.
    #[test]
    fn a_question_without_a_rule_says_how_to_allow_it() {
        let key = ItemKey::new("pairing-0001", "req-synthetic1");
        let mut t = named("", "ana");
        Console::refused_without_rule(&mut t, &key, DEFAULT_TYPE, DEFAULT_PROJECT);
        Console::refused_without_rule(&mut t, &key, DEFAULT_TYPE, "garden-app");
        Console::refused_without_rule(&mut t, &key, "billing.question", DEFAULT_PROJECT);
        assert_eq!(
            printed(&t),
            "* A question from ana was refused:\n  you have not allowed ana to get answers.\n  To allow it, with each reply waiting for you:\n    allow ana\n* A question from ana was refused:\n  you have not allowed ana to get answers.\n  To allow it, with each reply waiting for you:\n    allow ana --project garden-app\n* A question from ana was refused:\n  your permissions do not cover it.\n  If the refusal reaches ana, it will not say why.\n"
        );
    }

    #[test]
    fn refusals_whose_outcome_is_not_known_are_told_without_whose_they_were() {
        let mut t = named("", "ana");
        Console::refusals_uncertain(&mut t);
        assert_eq!(
            printed(&t),
            "* One or more refusals may not have gone out.\n  If your inbox saved them and there is \
             still time, it may send them later.\n"
        );
    }

    #[test]
    fn messages_given_up_are_told_without_whom_they_came_from() {
        let told = |how_many| {
            let mut t = named("", "ana");
            Console::given_up(&mut t, how_many);
            printed(&t)
        };
        let ask = "  If you are waiting for something, ask that person.\n";
        assert_eq!(
            told(1),
            format!("* A message could not be read in time. Your inbox gave up on it.\n{ask}")
        );
        assert_eq!(
            told(3),
            format!("* One or more messages could not be read in time. Your inbox gave up on them.\n{ask}")
        );
    }

    /// The lines that name a contact stay within 80 characters with a name of 12, the
    /// command to type on a line of its own.
    #[test]
    fn lines_with_a_name_of_twelve_characters_fit() {
        use crate::owner::Answering;
        let who = "annamariabee";
        let key = ItemKey::new("pairing-0001", "req-synthetic1");
        let mut t = named("", who);
        for project in [DEFAULT_PROJECT, "garden"] {
            Console::refused_without_rule(&mut t, &key, DEFAULT_TYPE, project);
            Console::refused_without_rule(&mut t, &key, "billing.question", project);
        }
        Console::joined(&mut t, "pairing-0001");
        Console::suspended(&mut t, "pairing-0001", "device key differs from the pin");
        Console::committed(&mut t, "pairing-0001", "req-a");
        Console::uncertain(&mut t, "pairing-0001", "req-a", "");
        Console::question_closed(&mut t, "pairing-0001", "req-a", true);
        Console::unsent(&mut t, "pairing-0001", "req-a", "the relay refused it");
        for released in [
            Released::Sent,
            Released::Refused,
            Released::Held,
            Released::Uncertain,
            Released::Discarded,
        ] {
            Console::settled(&mut t, &key, released);
        }
        Console::refusals_uncertain(&mut t);
        t.answer(Outcome::Confirmed("pairing-0001".into(), Some(who.into())));
        let out = printed(&t);
        assert!(
            out.contains("\n    allow annamariabee --project garden\n"),
            "{out}"
        );
        for answering in [
            Answering::Not,
            Answering::ReviewFirst,
            Answering::SomeWithoutAsking,
        ] {
            for project in [DEFAULT_PROJECT, "garden"] {
                for why in [
                    NotAllowed::Declined,
                    NotAllowed::NothingToOffer,
                    NotAllowed::NotBound("what was shown has changed"),
                ] {
                    within_80(unchanged(why, who, project, answering));
                }
            }
        }
    }

    /// A question and an approved reply that the relay has not taken after 10 seconds are
    /// told once each, while they can still be tried again: not before, not again, and not
    /// once they are settled, whatever became of them.
    #[tokio::test(start_paused = true)]
    async fn what_is_not_confirmed_as_sent_is_told_once() {
        const QUESTION: &str = "* Your inbox cannot yet confirm whether your question to ana was sent.\n  Keep this inbox open. It can retry while the question is open.\n  If you ask again, ana may get it twice.\n";
        const REPLY: &str = "* Your inbox cannot yet confirm whether your reply to ana was sent.\n  Keep this inbox open. It can retry while the question is open.\n";
        let wait = |secs| std::time::Duration::from_secs(secs);
        // Nothing more is typed: `next` waits, and says what falls due.
        async fn idle(t: &mut Terminal<impl AsyncBufRead + Unpin, Shared>, secs: u64) {
            let time = std::time::Duration::from_secs(secs);
            assert!(tokio::time::timeout(time, t.next()).await.is_err());
        }
        // The program's own way in: `ask` is typed, and an approval is given.
        let start = || async {
            let (mut keys, input) = tokio::io::duplex(1024);
            let out = Shared::default();
            let mut t = Terminal::new(tokio::io::BufReader::new(input), out.clone());
            t.contacts = named("", "ana").contacts.clone();
            t.contacts_known = true;
            tokio::io::AsyncWriteExt::write_all(&mut keys, b"ask ana When is it due?\n")
                .await
                .unwrap();
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("not asked: {}", out.text());
            };
            t.answer(Outcome::Done);
            let id = message["messageId"].as_str().unwrap().to_owned();
            let key = ItemKey::new("pairing-0001", "req-0001");
            t.changing = Some((key.clone(), Change::Approve));
            t.answer(Outcome::Decided);
            (keys, t, out, id, key)
        };
        let (_keys, mut t, out, _, _) = start().await;
        let before = out.text();
        idle(&mut t, 9).await;
        assert_eq!(out.text(), before, "told too early");
        idle(&mut t, 2).await;
        assert_eq!(out.text(), format!("{before}{QUESTION}{REPLY}"));
        idle(&mut t, 600).await;
        assert_eq!(
            out.text(),
            format!("{before}{QUESTION}{REPLY}"),
            "told twice"
        );

        // Settled within the 10 seconds, in every way there is: never told.
        for released in [
            Released::Sent,
            Released::Refused,
            Released::Held,
            Released::Uncertain,
            Released::Discarded,
        ] {
            for ended in 0..4 {
                let (_keys, mut t, out, id, key) = start().await;
                t.settled(&key, released);
                match ended {
                    0 => t.committed("pairing-0001", &id),
                    1 => t.uncertain("pairing-0001", &id, "its deadline passed"),
                    2 => t.unsent("pairing-0001", &id, "its pairing is no longer active"),
                    _ => t.question_closed("pairing-0001", &id, true),
                }
                idle(&mut t, 60).await;
                assert!(!out.text().contains("cannot yet confirm"), "{}", out.text());
            }
        }

        // Never in the middle of a question asked here; after it, at once.
        let (_keys, mut t, out, _, _) = start().await;
        t.waiting = Some(Waiting::QuitConfirm);
        tokio::time::advance(wait(11)).await;
        idle(&mut t, 60).await;
        assert!(!out.text().contains("cannot yet confirm"), "{}", out.text());
        t.waiting = None;
        idle(&mut t, 1).await;
        assert!(out.text().ends_with(&format!("{QUESTION}{REPLY}")));
    }

    /// "Sent" waits for the relay. Within 2 seconds of the yes it is said as ever, and the
    /// prompt comes after it. After that the reply is said to be saved, once, then its one end.
    #[tokio::test(start_paused = true)]
    async fn sent_is_said_when_the_relay_has_the_reply_and_not_before() {
        use crate::owner::ReplyEnd;
        async fn idle(t: &mut Terminal<impl AsyncBufRead + Unpin, Shared>, millis: u64) {
            let time = std::time::Duration::from_millis(millis);
            assert!(tokio::time::timeout(time, t.next()).await.is_err());
        }
        let key = |n: u32| ItemKey::new("pairing-0001", &format!("req-000{n}"));
        let until = OffsetDateTime::now_utc() + time::Duration::days(3);
        let until = until.replace_second(41).unwrap();
        let start = |who: &str, reviewed: bool| {
            let (keys, input) = tokio::io::duplex(1024);
            let out = Shared::default();
            let mut t = Terminal::new(tokio::io::BufReader::new(input), out.clone());
            t.contacts = named("", who).contacts.clone();
            t.contacts_known = true;
            t.prompt = true;
            t.changing = Some((key(1), Change::Approve));
            t.deciding = reviewed.then(|| key(1));
            t.answer(Outcome::Decided);
            t.on_its_way(&key(1), until);
            (keys, t, out)
        };
        let day = local(until);
        let zone = zone(day.offset().whole_minutes().into());
        let at = |t: OffsetDateTime| local_hh_mm(t);
        let long = "a".repeat(32);
        for who in ["ana", long.as_str()] {
            for reviewed in [true, false] {
                let heading = if reviewed { "" } else { "Recorded.\n" };
                // The relay is quick: as ever.
                let (_keys, mut t, out) = start(who, reviewed);
                idle(&mut t, 1900).await;
                assert_eq!(out.text().contains(PROMPT), !reviewed, "{}", out.text());
                assert!(!out.text().contains("Sent") && !out.text().contains("saved"));
                t.settled(&key(1), Released::Sent);
                idle(&mut t, 60_000).await;
                let quick = match reviewed {
                    true => format!("Sent to {who}."),
                    false => format!("* Your reply to {who} was sent."),
                };
                assert_eq!(out.text().matches("ent").count(), 1, "{}", out.text());
                assert!(out.text().contains(&quick), "{}", out.text());

                // It is not: said once, with the time, and the prompt is free.
                for end in [
                    ReplyEnd::Relayed,
                    ReplyEnd::TimeOver,
                    ReplyEnd::Stopped,
                    ReplyEnd::Unknown,
                ] {
                    let (_keys, mut t, out) = start(who, reviewed);
                    let yes = at(t.saved[&key(1)].at);
                    idle(&mut t, 2100).await;
                    let said = out.text();
                    let day = crate::share::talk::day(day);
                    let saved = format!(
                        "Your answer to {who} is saved. The relay has not confirmed it yet. Your inbox can keep trying while it is open, until {day} at {}:41 ({zone}).",
                        at(until)
                    );
                    let folded = said.replace("\n  ", " ");
                    assert!(folded.contains(&saved), "{said}");
                    assert!(said.starts_with(heading), "{said}");
                    // After `review` the prompt waited for this; it is there already else.
                    assert_eq!(said.matches(PROMPT).count(), 1, "{said}");
                    assert_eq!(said.ends_with(PROMPT), reviewed, "{said}");
                    idle(&mut t, 600_000).await;
                    assert_eq!(out.text(), said, "said twice");
                    match end {
                        ReplyEnd::Relayed => t.settled(&key(1), Released::Sent),
                        why => t.may_not_be_sent(&key(1), why, false),
                    }
                    idle(&mut t, 600_000).await;
                    let last = out.text()[said.len()..]
                        .replace("\n  ", " ")
                        .replace(PROMPT, "");
                    let maybe = format!("* Your answer of {yes} to {who} may not have been sent.");
                    let whole = match end {
                        ReplyEnd::Relayed => {
                            format!("* Sent to {who}: the relay has your answer of {yes} now.")
                        }
                        ReplyEnd::TimeOver => format!(
                            "{maybe} The relay did not confirm it before the question's time ran out. If it matters, ask {who}."
                        ),
                        ReplyEnd::Stopped => format!(
                            "{maybe} The relay did not confirm it before your connection with {who} stopped. It is not tried again."
                        ),
                        ReplyEnd::Unknown => format!(
                            "{maybe} Your inbox cannot confirm whether the relay has it."
                        ),
                    };
                    assert_eq!(last.trim(), whole);
                    let text = out.text();
                    assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
                    assert!(
                        !text.contains("req-") && !text.contains("pairing-"),
                        "{text}"
                    );
                }
            }
        }

        // Never in the middle of a question asked here; when it closes, what is true then.
        let (_keys, mut t, out) = start("ana", false);
        t.waiting = Some(Waiting::QuitConfirm);
        idle(&mut t, 60_000).await;
        assert!(!out.text().contains("saved"), "{}", out.text());
        t.closing();
        t.closing();
        let last = "Your answer to ana is saved. The relay has not confirmed it yet.\n";
        assert!(out.text().ends_with(last), "{}", out.text());
        assert_eq!(out.text().matches("saved").count(), 1);
    }

    /// Several answers to one contact, approved in the same second: each has its own name from
    /// the first line to the last, whichever ends first and however. One of another day has its
    /// day. A contact without a name is never shown by its internal ID.
    #[tokio::test(start_paused = true)]
    async fn answers_on_their_way_at_once_are_told_apart() {
        use crate::owner::ReplyEnd;
        let key = |n: u32| ItemKey::new("pairing-0001", &format!("req-000{n}"));
        let now = OffsetDateTime::now_utc();
        let until = now + time::Duration::days(1);
        fn yes<R: AsyncBufRead + Unpin, W: Write>(
            t: &mut Terminal<R, W>,
            key: &ItemKey,
            at: OffsetDateTime,
        ) {
            let mut item = OnTheWay::now(&key.pairing_id);
            item.at = at;
            item.nth = t.nth_yes(key, at);
            t.approved.insert(key.clone(), item);
        }
        let time = with_day(now, now, local_hh_mm(now));
        for named_so in [true, false] {
            for swapped in [false, true] {
                let mut t = named("", "ana");
                if !named_so {
                    t.contacts[0].name = None;
                }
                let who = if named_so { "ana" } else { "a contact" };
                for n in 1..=4 {
                    yes(&mut t, &key(n), now);
                    t.on_its_way(&key(n), until);
                }
                tokio::time::advance(CONFIRMED_WITHIN).await;
                t.tell_saved(false);
                let said = printed(&t);
                for which in ["first answer", "second answer", "third answer", "answer 4"] {
                    let line = format!("Your {which} of {time} to {who} is saved.");
                    assert_eq!(said.matches(&line).count(), 1, "{said}");
                }
                let (sent, not) = if swapped { (1, 2) } else { (2, 1) };
                let name = |n| if n == 1 { "first" } else { "second" };
                t.out.clear();
                t.may_not_be_sent(&key(not), ReplyEnd::TimeOver, false);
                t.settled(&key(sent), Released::Sent);
                let them = if named_so { "ana" } else { "them" };
                assert_eq!(
                    printed(&t).replace("\n  ", " "),
                    format!(
                        "* Your {} answer of {time} to {who} may not have been sent. The relay did not confirm it before the question's time ran out. If it matters, ask {them}.\n* Sent to {who}: the relay has your {} answer of {time} now.\n",
                        name(not), name(sent)
                    )
                );
                // The pairing goes, and with it its row in the list.
                t.contacts.clear();
                t.out.clear();
                t.may_not_be_sent(&key(3), ReplyEnd::Stopped, false);
                t.settled(&key(4), Released::Sent);
                let said = printed(&t);
                assert!(said.contains("your connection with them stopped"), "{said}");
                assert!(
                    said.contains("third answer") && said.contains("answer 4"),
                    "{said}"
                );
                assert!(
                    !said.contains("pairing-") && !said.contains("req-"),
                    "{said}"
                );
            }
        }

        // Quick for the second while the first still waits: which one it was is said.
        let mut t = named("", "ana");
        yes(&mut t, &key(1), now);
        t.on_its_way(&key(1), until);
        yes(&mut t, &key(2), now);
        t.settled(&key(2), Released::Sent);
        assert_eq!(
            printed(&t).replace("\n  ", " "),
            format!("* Sent to ana: the relay has your second answer of {time} now.\n")
        );
        // Changed and approved again within the minute: still the second. A minute later: a
        // first one again. Another day: with its day.
        assert_eq!(t.nth_yes(&key(2), now), 2);
        assert_eq!(t.nth_yes(&key(3), now + time::Duration::minutes(1)), 1);
        let before = now - time::Duration::days(2);
        let day = crate::share::talk::day(local(before));
        let old = format!("answer of {day} at {}", local_hh_mm(before));
        assert_eq!(t.answer_of(&key(5), before, 1), old);
        // More than are remembered: a new one never takes the place of one before it.
        let later = now + time::Duration::minutes(5);
        for n in 1..=2 * YESES_KEPT {
            let key = ItemKey::new("pairing-0001", &format!("req-{n}"));
            assert_eq!(t.nth_yes(&key, later), n);
        }
        assert_eq!(t.yeses.len(), YESES_KEPT);
    }

    /// The quick lines too, by every way a reply goes out: a contact without a name, or one no
    /// longer in the list, is never shown by its internal ID.
    #[tokio::test(start_paused = true)]
    async fn a_sent_reply_never_shows_an_internal_id() {
        let key = ItemKey::new("pairing-0001", "req-0001");
        for (name, gone, who) in [
            (Some("ana"), false, "ana"),
            (None, false, "a contact"),
            (None, true, "a contact"),
        ] {
            for way in ["review", "approve", "auto", "bound"] {
                let mut t = named("", "ana");
                t.contacts[0].name = name.map(Into::into);
                if gone {
                    t.contacts.clear();
                }
                if way == "review" || way == "approve" {
                    t.changing = Some((key.clone(), Change::Approve));
                    t.answer(Outcome::Decided);
                }
                if way == "review" {
                    t.reviewed.insert(key.clone());
                }
                t.out.clear();
                match way {
                    "bound" => t.sent_without_asking(&key),
                    _ => t.settled(&key, Released::Sent),
                }
                let line = match way {
                    "review" => format!("Sent to {who}.\n"),
                    "approve" => format!("* Your reply to {who} was sent.\n"),
                    _ => format!("* A reply was sent to {who} without asking you.\n"),
                };
                assert_eq!(printed(&t), line, "{way}");
            }
        }
    }

    /// What an inbox that was stopped from outside says of the replies with a yes: after half a
    /// second that it still works on them, and one honest end for each it leaves behind.
    #[tokio::test(start_paused = true)]
    async fn a_stopped_inbox_says_what_it_still_does_and_what_it_leaves() {
        use crate::owner::Unfinished;
        let keys = |n: usize| -> Vec<ItemKey> {
            let key = |i| ItemKey::new("pairing-0001", &format!("req-{i}"));
            (0..n).map(key).collect()
        };
        let left = |n: usize, saved: bool| {
            let (unsaved, saved) = match saved {
                true => (Vec::new(), keys(n)),
                false => (keys(n), Vec::new()),
            };
            std::cell::RefCell::new(Unfinished { unsaved, saved })
        };
        let stopped = |n: usize| {
            let mut t = named("", "ana");
            for key in keys(n) {
                t.changing = Some((key, Change::Approve));
                t.answer(Outcome::Decided);
            }
            t.out.clear();
            t.stopped = Some((tokio::time::Instant::now(), StoppedBy::Interrupt));
            t
        };
        let began = tokio::time::Instant::now;
        // No time for `quit`, and five seconds from the stop, however late it is asked.
        let mut t = stopped(1);
        let at = began();
        tokio::time::advance(std::time::Duration::from_secs(4)).await;
        assert_eq!(t.finish_until().unwrap() - at, FINISH_WITHIN);
        t.stopped = None;
        assert!(t.finish_until().is_none());

        let closing = "Your inbox is closing. It is still";
        let again = "Press Ctrl+C again to stop now:";
        for (n, saved, does, then) in [
            (
                1,
                false,
                "working on your reply to ana.",
                "the reply may then be lost.",
            ),
            (
                2,
                false,
                "working on 2 replies to ana.",
                "the replies may then be lost.",
            ),
            (
                1,
                true,
                "trying to send your reply to ana.",
                "the reply is saved.",
            ),
            (
                2,
                true,
                "trying to send 2 replies to ana.",
                "the replies are saved.",
            ),
        ] {
            let mut t = stopped(n);
            let start = began();
            t.finishing(&left(n, saved)).await;
            assert_eq!(start.elapsed(), FINISH_UNSAID);
            assert_eq!(printed(&t), format!("{closing} {does}\n{again} {then}\n"));
        }
        // Only after a Ctrl+C is it pressed again.
        for by in [StoppedBy::Terminate, StoppedBy::EndOfInput] {
            let mut t = stopped(1);
            t.stopped = Some((began(), by));
            t.finishing(&left(1, true)).await;
            assert!(printed(&t).ends_with("\nPress Ctrl+C to stop now: the reply is saved.\n"));
        }
        // Two contacts, and only what is not saved yet as long as there is some.
        let mut t = stopped(1);
        let mut sam = t.contacts[0].clone();
        sam.pairing_id = "pairing-0002".into();
        sam.name = Some("sam".into());
        t.contacts.push(sam);
        let two = vec![keys(1).remove(0), ItemKey::new("pairing-0002", "req-9")];
        let of = |unsaved, saved| std::cell::RefCell::new(Unfinished { unsaved, saved });
        t.finishing(&of(two, keys(1))).await;
        let says = format!("{closing} working on 2 replies, to ana and sam.\n{again} the replies may then be lost.\n");
        assert_eq!(printed(&t), says);
        let needs = "  If ana still needs it, ask ana to send the question again.\n";
        for lost in [true, false] {
            let end = |t: &mut Terminal<&'static [u8], Vec<u8>>, key: &ItemKey| match lost {
                true => t.not_sent(key),
                false => t.settled(key, Released::Uncertain),
            };
            let (says, advice) = match lost {
                true => ("was not sent.", needs),
                false => ("may not have been sent.", "  If it matters, ask ana.\n"),
            };
            let mut t = stopped(1);
            end(&mut t, &keys(1)[0]);
            assert_eq!(printed(&t), format!("Your reply to ana {says}\n{advice}"));
            // Two to one contact are told apart.
            let mut t = stopped(2);
            for key in keys(2).iter().rev() {
                end(&mut t, key);
            }
            let out = printed(&t);
            assert!(out.contains("Your second answer of "), "{out}");
            assert!(out.contains("Your first answer of "), "{out}");
            assert!(!out.contains("req-") && !out.contains("pairing-"), "{out}");
            // One who is gone is not named by an ID, and nobody is told to ask them.
            let mut t = stopped(1);
            t.contacts.clear();
            end(&mut t, &keys(1)[0]);
            let gone = format!("Your reply to a contact you no longer have {says}\n");
            assert_eq!(printed(&t), gone);
            let mut t = stopped(1);
            t.contacts[0].name = None;
            end(&mut t, &keys(1)[0]);
            assert!(!printed(&t).contains("pairing-") && printed(&t).contains("ask them"));
        }
    }

    /// What the next start says of the replies of an earlier run (#363): the agreed lines, word
    /// for word, one end for each, and nothing of an internal ID.
    #[tokio::test(start_paused = true)]
    async fn the_next_start_says_what_became_of_each_reply() {
        use crate::owner::{Earlier, ReplyEnd, ReplyFate, ReplyNote};
        let now = OffsetDateTime::now_utc();
        let yes = now - time::Duration::days(3);
        let until = now + time::Duration::days(1);
        let of = |id: &str, nth, unasked, fate| Earlier {
            key: ItemKey::new("pairing-0001", id),
            note: ReplyNote::new(yes, nth, unasked),
            fate,
            at: now,
        };
        let time = with_day(yes, now, local_hh_mm(yes));
        let ended = |t: &mut Terminal<&'static [u8], Vec<u8>>, unasked, why| {
            let one = of("", 1, unasked, ReplyFate::Ended(why));
            t.out.clear();
            t.earlier(std::slice::from_ref(&one));
            t.earlier_ended(&one, why);
            String::from_utf8(t.out.clone()).unwrap()
        };
        const NO_RECORD: &str = "  Your inbox has no record that the relay confirmed it\n  before";
        for (name, active, who, asks, with) in [
            (
                Some("ana"),
                true,
                "ana",
                "  If it matters, ask ana.\n",
                " with ana",
            ),
            (Some("ana"), false, "ana", "", " with ana"),
            (None, true, "a contact", "  If it matters, ask them.\n", ""),
            (None, false, "a contact you no longer have", "", ""),
        ] {
            let new = || {
                let mut t = named("", "ana");
                t.contacts[0].name = name.map(str::to_owned);
                t.contacts[0].state = if active { "active" } else { "revoked" };
                t
            };
            let said = ended(&mut new(), false, ReplyEnd::Relayed);
            let flat = |text: &str| text.replace("\n  ", " ");
            assert_eq!(
                flat(&said),
                format!("* Sent to {who}: the relay has your answer of {time}.\n")
            );
            let first = format!("* Your answer of {time} to {who} may not have been sent.");
            for (why, rest) in [
                (
                    ReplyEnd::TimeOver,
                    format!("{NO_RECORD} the question's time ran out.\n{asks}"),
                ),
                (
                    ReplyEnd::Stopped,
                    format!(
                        "{NO_RECORD} your connection{with} stopped.\n  It is not tried again.\n"
                    ),
                ),
            ] {
                let said = ended(&mut new(), false, why);
                assert_eq!(flat(&said), flat(&format!("{first}\n{rest}")));
                assert!(said.ends_with(&rest), "{said}");
                assert!(said.lines().all(|l| l.chars().count() <= 80), "{said}");
                assert!(!said.contains("pairing-"), "{said}");
                let said = ended(&mut new(), true, why);
                let auto = format!("* An automatic reply to {who} may not have been sent.\n");
                let rest = rest.replace("  It is not tried again.\n", "");
                assert_eq!(flat(&said), flat(&format!("{auto}{rest}")));
            }
            assert_eq!(
                ended(&mut new(), true, ReplyEnd::Relayed),
                format!("* A reply was sent to {who} without asking you.\n")
            );
        }

        // Two of one minute that still wait, and one that does so without a yes.
        let mut t = named("", "ana");
        let waits = |id, nth, unasked| of(id, nth, unasked, ReplyFate::OnItsWay(until));
        let all = [
            waits("a", 1, false),
            waits("b", 2, false),
            waits("c", 1, true),
        ];
        t.earlier(&all);
        for one in &all {
            t.earlier_waits(one, until);
        }
        t.tell_saved(false);
        tokio::time::advance(CONFIRMED_WITHIN).await;
        t.tell_saved(false);
        assert_eq!(printed(&t), "", "the relay has its time first");
        tokio::time::advance(CONFIRMED_AT_START).await;
        t.tell_saved(false);
        t.tell_saved(false);
        let last = local_until(until, now);
        assert_eq!(
            printed(&t).replace("\n  ", " ").replace("  ", " "),
            ["first", "second"].map(|n| format!(
                "Your {n} answer of {time} to ana is still waiting. The relay has not confirmed it yet. Your inbox can keep trying while it is open, until {last}.\n"
            )).concat()
        );
        // Each has its end by its own name: also here without "now".
        t.out.clear();
        t.settled(&all[1].key, Released::Sent);
        t.may_not_be_sent(&all[0].key, ReplyEnd::TimeOver, false);
        t.sent_without_asking(&all[2].key);
        assert_eq!(
            printed(&t).replace("\n  ", " "),
            format!("* Sent to ana: the relay has your second answer of {time}.\n* Your first answer of {time} to ana may not have been sent. Your inbox has no record that the relay confirmed it before the question's time ran out. If it matters, ask ana.\n* A reply was sent to ana without asking you.\n")
        );
        assert!(t.saved.is_empty());
        // A new yes in that same minute comes after them, also right after a restart.
        assert_eq!(t.nth_yes(&ItemKey::new("pairing-0001", "new"), yes), 3);
        // Never to a terminal that is not the owner's own.
        assert!(!t.shows_earlier());

        // The contact is gone before its automatic reply is confirmed; the next one is new.
        let mut t = named("", "ana");
        t.earlier_waits(&all[2], until);
        t.contacts.clear();
        t.sent_without_asking(&all[2].key);
        t.sent_without_asking(&all[2].key);
        assert_eq!(
            printed(&t),
            "* A reply was sent to a contact you no longer have without asking you.\n* A reply was sent to a contact without asking you.\n"
        );
        assert!(t.earlier.is_empty());

        // Closed again before that time is over: said as it closes, once.
        let mut t = named("", "ana");
        t.earlier(&all[..1]);
        t.earlier_waits(&all[0], until);
        t.closing();
        t.closing();
        let said = printed(&t).replace("\n  ", " ");
        let last = "to ana is saved. The relay has not confirmed it yet.\n";
        assert!(said.starts_with("Your ") && said.ends_with(last), "{said}");
        assert_eq!(said.matches("saved").count(), 1, "{said}");
    }

    /// A line that did not reach the terminal is not taken for told.
    #[test]
    fn an_end_that_could_not_be_written_is_not_told() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("synthetic: the terminal is gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let key = ItemKey::new("pairing-0001", "a");
        let mut t = Terminal::new(&b""[..], Broken);
        t.own_terminal = true;
        assert!(t.all_written());
        t.settled(&key, Released::Sent);
        assert!(!t.all_written());
        assert!(t.all_written(), "asked anew each time");
        // Nor one that went to a file or another program, also where blocks can be pasted.
        for pasting in [false, true] {
            let mut t = Terminal::new(&b""[..], Vec::new());
            if pasting {
                t = t.with_paste_terminal(-1);
            }
            assert!(!t.shows_earlier());
            t.settled(&key, Released::Sent);
            assert!(printed(&t).contains("sent") && !t.all_written());
        }
    }

    /// A reply nobody said yes to here is always called automatic, and only its end is said.
    #[tokio::test(start_paused = true)]
    async fn an_automatic_reply_is_called_so_and_only_its_end_is_said() {
        use crate::owner::ReplyEnd;
        let key = ItemKey::new("pairing-0001", "req-0001");
        for unasked in [true, false] {
            for (why, reason) in [
                (
                    ReplyEnd::TimeOver,
                    "before the question's time ran out.\n  If it matters, ask ana",
                ),
                (ReplyEnd::Stopped, "before your connection with ana stopped"),
            ] {
                let mut t = named("", "ana");
                t.on_its_way(&key, OffsetDateTime::now_utc());
                assert_eq!(printed(&t), "");
                assert!(t.saved.is_empty());
                t.may_not_be_sent(&key, why, unasked);
                let mut sent = named("", "ana");
                sent.on_its_way(&key, OffsetDateTime::now_utc());
                sent.settled(&key, Released::Sent);
                assert_eq!(
                    printed(&sent),
                    "* A reply was sent to ana without asking you.\n"
                );
                assert_eq!(
                    printed(&t),
                    format!("* An automatic reply to ana may not have been sent.\n  The relay did not confirm it {reason}.\n")
                );
            }
        }
    }

    /// An approved reply that the relay has not taken yet, changed again by a typed command:
    /// a change that failed leaves it as it was, its time included; one that was carried out
    /// (an edit, or a refusal in its place) ends both lines about it; so does its outcome,
    /// also when it comes between the command and its answer.
    #[tokio::test(start_paused = true)]
    async fn a_change_to_an_approved_reply_counts_only_when_it_was_done() {
        const NOTICE: &str = "* Your inbox cannot yet confirm whether your reply to ana was sent.";
        const AT_QUIT: &str = "\nYour inbox cannot yet confirm whether your reply to ana was sent.";
        let failed = || Outcome::Failed("synthetic".into());
        let edited = || Outcome::Edited { revision: 8 };
        // The typed change, its outcome, whether the reply is settled before that outcome,
        // and whether the reply is still on its way.
        let cases: [(&str, &dyn Fn() -> Outcome, bool, bool); 8] = [
            ("edit 1 9\nnew text\n", &failed, false, true),
            ("edit 1 1\nnew text\n", &edited, false, false),
            ("refuse 1 7\n", &failed, false, true),
            ("refuse 1 7\n", &|| Outcome::Decided, false, false),
            ("approve 1 7\n", &failed, false, true),
            ("approve 1 7\n", &|| Outcome::Decided, false, true),
            ("approve 1 7\n", &failed, true, false),
            ("edit 1 9\nnew text\n", &failed, true, false),
        ];
        for (typed, outcome, settled, waits) in cases {
            let case = format!("{typed:?} settled {settled} waits {waits}");
            let (mut keys, input) = tokio::io::duplex(1024);
            let out = Shared::default();
            let mut t = Terminal::new(tokio::io::BufReader::new(input), out.clone());
            t.contacts = named("", "ana").contacts.clone();
            t.contacts_known = true;
            t.answer(Outcome::Summary(vec![summary("req-b1")]));
            t.answer(Outcome::Review(Box::new(review())));
            let key = ItemKey::new("pairing-0001", "req-b1");
            tokio::io::AsyncWriteExt::write_all(&mut keys, b"approve 1 7\n")
                .await
                .unwrap();
            assert!(matches!(t.next().await, Some(Command::Approve { .. })));
            t.answer(Outcome::Decided);
            tokio::time::advance(std::time::Duration::from_secs(6)).await;

            tokio::io::AsyncWriteExt::write_all(&mut keys, typed.as_bytes())
                .await
                .unwrap();
            assert!(
                matches!(
                    t.next().await,
                    Some(Command::Approve { .. } | Command::Decline { .. } | Command::Edit { .. })
                ),
                "{case}: {}",
                out.text()
            );
            if settled {
                t.settled(&key, Released::Sent);
            }
            t.answer(outcome());

            // Before the 10 seconds: quit names it, or does not. Return stays.
            tokio::io::AsyncWriteExt::write_all(&mut keys, b"quit\n")
                .await
                .unwrap();
            assert!(matches!(t.next().await, Some(Command::Summary)));
            let mut decided = summary("req-b1");
            decided.decided = true;
            t.answer(Outcome::Summary(vec![decided]));
            assert_eq!(
                out.text().contains(AT_QUIT),
                waits,
                "{case}: {}",
                out.text()
            );
            assert!(!out.text().contains(NOTICE), "{case}: too early");
            if waits {
                tokio::io::AsyncWriteExt::write_all(&mut keys, b"\n")
                    .await
                    .unwrap();
            } else {
                assert!(matches!(t.next().await, Some(Command::Stop)), "{case}");
            }
            // 10 seconds after the approval, not after the change.
            let left = std::time::Duration::from_millis(4100);
            assert!(tokio::time::timeout(left, t.next()).await.is_err());
            assert_eq!(out.text().contains(NOTICE), waits, "{case}: {}", out.text());
        }
    }

    /// An approved reply that was edited waits for a decision again: `quit` names it as any
    /// other undecided one, and not as one on its way.
    #[tokio::test]
    async fn an_edited_reply_is_undecided_again_at_quit() {
        let mut t = named("approve 1 7\nedit 1 1\nnew text\nquit\n", "ana");
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(matches!(t.next().await, Some(Command::Approve { .. })));
        t.answer(Outcome::Decided);
        assert!(matches!(t.next().await, Some(Command::Edit { .. })));
        t.answer(Outcome::Edited { revision: 8 });
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        let out = printed(&t);
        assert!(
            out.ends_with("A reply to ana is waiting and will be dropped;\n  ana will not be told.\n  Review it first, or quit anyway? [y = quit / Return = stay]\n"),
            "{out}"
        );
        assert!(!out.contains("cannot yet confirm"), "{out}");
    }

    /// `quit` names every question and approved reply that is not confirmed as sent, also
    /// at once after it was given, then asks once. A refusal, and what is settled, never.
    #[tokio::test]
    async fn quit_warns_of_what_is_not_confirmed_as_sent() {
        const ASK: &str = "\n  Quit anyway? [y = quit / Return = stay]\n";
        let question = "Your inbox cannot yet confirm whether your question to ana was sent.\n  If you quit now, it may be lost.\n  Quitting cannot recall a question already sent.";
        let reply = "Your inbox cannot yet confirm whether your reply to ana was sent.\n  If you quit now, it may be lost.\n  Quitting cannot recall a reply already sent.";
        let questions = "Your inbox cannot yet confirm whether your 2 questions to ana were sent.\n  If you quit now, they may be lost.\n  Quitting cannot recall questions already sent.";
        let waits = "A reply to ana is waiting and will be dropped;\n  ana will not be told.\n  Review it first.";
        let decided = |id: &str| {
            let mut s = summary(id);
            s.decided = true;
            s
        };
        for (asked, approved, held, said) in [
            (1, true, vec![], vec![question]),
            (0, true, vec![decided("req-a")], vec![reply]),
            (1, true, vec![decided("req-a")], vec![question, reply]),
            (2, false, vec![], vec![questions]),
            (
                1,
                true,
                vec![summary("req-w"), decided("req-a")],
                vec![waits, question, reply],
            ),
            // Decided, but not approved here: a refusal on its way.
            (0, false, vec![decided("req-a")], vec![]),
            // Approved, and no longer on the desk.
            (0, true, vec![], vec![]),
        ] {
            let mut t = named("quit\n\nquit\ny\n", "ana");
            for n in 0..asked {
                t.asks_pending
                    .insert(format!("req-q{n}"), OnTheWay::now("pairing-0001"));
            }
            if approved {
                t.changing = Some((ItemKey::new("pairing-0001", "req-a"), Change::Approve));
                t.answer(Outcome::Decided);
                t.out.clear();
            }
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.answer(Outcome::Summary(held.clone()));
            if !said.is_empty() {
                assert_eq!(printed(&t), format!("{}{ASK}", said.join("\n")));
                // Return stays; asked again, y quits.
                assert!(matches!(t.next().await, Some(Command::Summary)));
                t.answer(Outcome::Summary(held));
            }
            assert!(matches!(t.next().await, Some(Command::Stop)));
        }
        // The longest name still fits.
        for what in ["question", "reply"] {
            for count in [1, 64] {
                within_80(unconfirmed("* ", what, &"a".repeat(32), count));
            }
        }
        assert_eq!(
            unconfirmed("* ", "question", "annamariabee-garden", 1),
            "* Your inbox cannot yet confirm whether\n  your question to annamariabee-garden was sent."
        );
    }

    /// A question that is saved and that the relay has not confirmed is said to be so once, 10
    /// seconds after `Asked`, and then when the relay has it. With a relay that takes it before
    /// that, nothing is added. Nothing more is said of its way once it was answered or is over.
    #[tokio::test(start_paused = true)]
    async fn a_question_the_relay_has_not_confirmed_is_said_once_and_then_its_confirmation() {
        async fn idle(t: &mut Terminal<impl AsyncBufRead + Unpin, Shared>, millis: u64) {
            let time = std::time::Duration::from_millis(millis);
            assert!(tokio::time::timeout(time, t.next()).await.is_err());
        }
        let asked = OffsetDateTime::now_utc();
        let until = asked + time::Duration::hours(1);
        let long = "a".repeat(32);
        let wordy =
            "When is the seed order due, and who has to be told before it goes out? ".repeat(3);
        for (who, text) in [
            ("ana", Some("When is the seed order due?")),
            (long.as_str(), Some(wordy.trim_end())),
            ("ana", Some("Is it\u{1b}[2J due?")),
            (long.as_str(), None),
            ("", None),
        ] {
            let start = || {
                let (keys, input) = tokio::io::duplex(1024);
                let out = Shared::default();
                let mut t = Terminal::new(tokio::io::BufReader::new(input), out.clone());
                if !who.is_empty() {
                    t.contacts = named("", who).contacts.clone();
                }
                t.contacts_known = true;
                t.asked_at.push_back(("q1".into(), asked));
                if let Some(text) = text {
                    t.asked_text.insert("q1".into(), (text.into(), 60));
                }
                t.question_on_its_way("pairing-0001", "q1", until);
                (keys, t, out)
            };
            let whom = if who.is_empty() { "a contact" } else { who };
            let time = local_hh_mm(asked);
            let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            let day = local(until);
            let zone = zone(day.offset().whole_minutes().into());
            let question = match text {
                Some(text) => format!("question to {whom} \"{}\"", inert(text)),
                None => format!("question of {time} to {whom}"),
            };
            let waits = format!("* Your {question} is saved. The relay has not confirmed it yet. Your inbox can keep trying while it is open, until ");
            let has = format!("* The relay has your {question} now.");

            let (_keys, mut t, out) = start();
            idle(&mut t, 9_900).await;
            assert_eq!(out.text(), "");
            idle(&mut t, 200).await;
            let said = flat(&out.text());
            assert!(said.starts_with(&waits), "{said}");
            assert!(said.ends_with(&format!("({zone}).")), "{said}");
            idle(&mut t, 600_000).await;
            assert_eq!(flat(&out.text()), said, "said twice");
            t.question_relayed("pairing-0001", "q1");
            idle(&mut t, 60_000).await;
            assert_eq!(flat(&out.text()), format!("{said} {has}"));
            let text = out.text();
            assert!(text.lines().all(|l| l.chars().count() <= 80), "{text}");
            assert!(!text.contains("pairing-"), "{text}");
            assert!(!text.contains('\u{1b}'), "{text}");

            // The relay has it in time: nothing is added.
            let (_keys, mut t, out) = start();
            idle(&mut t, 9_000).await;
            t.question_relayed("pairing-0001", "q1");
            idle(&mut t, 60_000).await;
            assert_eq!(out.text(), "");

            // Over before that, or after it was said.
            for before in [5_000, 20_000] {
                let (_keys, mut t, out) = start();
                idle(&mut t, before).await;
                t.question_closed("pairing-0001", "q1", false);
                let said = out.text();
                idle(&mut t, 60_000).await;
                t.question_relayed("pairing-0001", "q1");
                assert_eq!(out.text(), said);
            }

            // Never in the middle of a question asked here; after it, at once.
            let (_keys, mut t, out) = start();
            t.waiting = Some(Waiting::QuitConfirm);
            idle(&mut t, 60_000).await;
            assert_eq!(out.text(), "");
            t.waiting = None;
            idle(&mut t, 1).await;
            let said = flat(&out.text());
            assert!(said.starts_with(&waits), "{said}");
            // Nor does the second line come in the middle of one: once after it, or never if
            // the question ended meanwhile.
            t.waiting = Some(Waiting::QuitConfirm);
            t.question_relayed("pairing-0001", "q1");
            idle(&mut t, 60_000).await;
            assert_eq!(flat(&out.text()), said);
            t.waiting = None;
            idle(&mut t, 1).await;
            idle(&mut t, 60_000).await;
            assert_eq!(flat(&out.text()), format!("{said} {has}"));
            let (_keys, mut t, out) = start();
            idle(&mut t, 20_000).await;
            let said = out.text();
            t.waiting = Some(Waiting::QuitConfirm);
            t.question_relayed("pairing-0001", "q1");
            t.question_closed("pairing-0001", "q1", false);
            t.waiting = None;
            idle(&mut t, 60_000).await;
            assert_eq!(out.text(), said);
        }
    }

    /// `quit` asks while a question of the owner's own can still be answered, and says what is
    /// lost; one that is not confirmed as sent is named as that only.
    #[tokio::test]
    async fn quit_asks_first_while_an_own_question_is_open() {
        const ASK: &str = "\n  Quit anyway? [y = quit / Return = stay]\n";
        let one = "You asked ana a question that is still open.\n  If you quit now, you will not see the answer.\n  To get it, you would have to ask again.";
        let two = "You asked ana 2 questions that are still open.\n  If you quit now, you will not see the answers.\n  To get them, you would have to ask again.";
        let three = "You asked ana and sam 3 questions that are still open.\n  If you quit now, you will not see the answers.\n  To get them, you would have to ask again.";
        let unsure = "Your inbox cannot yet confirm whether your question to ana was sent.\n  If you quit now, it may be lost.\n  Quitting cannot recall a question already sent.";
        let waits = "A reply to ana is waiting and will be dropped;\n  ana will not be told.\n  Review it first.";
        let (ana, sam) = ("pairing-0001", "pairing-0002");
        for (open, pending, held, said) in [
            (vec![(ana, "q1")], None, vec![], vec![one]),
            (vec![(ana, "q1"), (ana, "q2")], None, vec![], vec![two]),
            (
                vec![(ana, "q1"), (ana, "q2"), (sam, "q3")],
                None,
                vec![],
                vec![three],
            ),
            (vec![(ana, "q1")], Some("q1"), vec![], vec![unsure]),
            (
                vec![(ana, "q1"), (ana, "q2")],
                Some("q2"),
                vec![summary("req-w")],
                vec![waits, unsure, one],
            ),
            (vec![], None, vec![], vec![]),
        ] {
            let mut t = named("quit\n\nquit\ny\n", "ana");
            t.contacts.push(Peer {
                projects: None,
                pairing_id: sam.into(),
                name: Some("sam".into()),
                user_id: "@sam:relay.test".into(),
                state: "active",
                paired_on: None,
            });
            if let Some(id) = pending {
                t.asks_pending.insert(id.into(), OnTheWay::now(ana));
            }
            let open = || {
                let open = open.iter().map(|(p, q)| ((*p).into(), (*q).into()));
                open.collect()
            };
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.summary(held.clone(), &open);
            if !said.is_empty() {
                assert_eq!(printed(&t), format!("{}{ASK}", said.join("\n")));
                // Return stays; asked again, y quits.
                assert!(matches!(t.next().await, Some(Command::Summary)));
                t.summary(held.clone(), &open);
            }
            assert!(matches!(t.next().await, Some(Command::Stop)));
        }
        // The terminal goes while `quit` asks: nothing waits for an answer, it ends.
        let mut t = named("quit\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.summary(vec![], &|| vec![(ana.into(), "q1".into())]);
        assert_eq!(printed(&t), format!("{one}{ASK}"));
        assert!(t.next().await.is_none());
        // Only `quit` looks them up.
        let mut t = named("held\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.summary(vec![], &|| panic!("a listing looked up the questions"));
        assert!(!printed(&t).contains("You asked"), "{}", printed(&t));
        // The answer comes while `quit` asks: Return stays, and the next `quit` closes.
        let mut t = named("quit\n\nquit\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.summary(vec![], &|| vec![(ana.into(), "q1".into())]);
        assert_eq!(printed(&t), format!("{one}{ASK}"));
        t.arrived(Arrival {
            pairing_id: ana.into(),
            in_reply_to: "q1".into(),
            task: Some(json!({ "metadata": { REPLY_EXT: { "outcome": "refused" } } })),
        });
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.summary(vec![], &Vec::new);
        assert!(matches!(t.next().await, Some(Command::Stop)));
        assert_eq!(printed(&t).matches("Quit anyway?").count(), 1);
        // Contacts without a name are counted, never shown by their ID or as one person.
        for (asked, whom) in [
            (vec!["p-7"], "a contact a question that is"),
            (vec!["p-7", "p-7"], "a contact 2 questions that are"),
            (vec!["p-7", "p-8"], "2 contacts 2 questions that are"),
            (
                vec![ana, "p-7"],
                "ana and another contact 2 questions that are",
            ),
            (
                vec!["p-7", ana, "p-8"],
                "ana and 2 other contacts 3 questions that are",
            ),
        ] {
            let open: Vec<_> = asked
                .iter()
                .enumerate()
                .map(|(n, pairing)| (pairing.to_string(), format!("q{n}")))
                .collect();
            let said = named("", "ana").open_at_quit(&open).unwrap();
            assert_eq!(
                said.lines().next(),
                Some(&*format!("You asked {whom} still open."))
            );
        }
        // Long names, and many: every line fits.
        let mut t = named("", "ana");
        let open: Vec<(String, String)> = (0..9)
            .map(|n| (format!("pairing-{n:04}"), format!("q{n}")))
            .collect();
        t.contacts = open
            .iter()
            .enumerate()
            .map(|(n, (pairing_id, _))| Peer {
                projects: None,
                pairing_id: pairing_id.clone(),
                name: Some(format!("{}{n}", "a".repeat(31))),
                user_id: format!("@a{n}:relay.test"),
                state: "active",
                paired_on: None,
            })
            .collect();
        for many in 1..=open.len() {
            within_80(t.open_at_quit(&open[..many]).unwrap());
        }
    }

    /// `quit` with a reply waiting for review asks first: Return stays, `y` quits. With
    /// none waiting (or only decided ones), it quits at once.
    #[tokio::test]
    async fn quit_asks_first_while_a_reply_waits() {
        let question = "A reply to ana is waiting and will be dropped;\n  ana will not be told.\n  Review it first, or quit anyway? [y = quit / Return = stay]\n";
        let mut t = named("quit\n\nquit\ny\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-w1")]));
        assert_eq!(printed(&t), question);
        // Return stays: the next command is read, and asks again.
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-w1")]));
        assert_eq!(printed(&t), format!("{question}{question}"));
        assert!(matches!(t.next().await, Some(Command::Stop)));

        // Nothing waiting, or only a reply already decided: closed at once.
        let mut t = named("quit\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        let mut decided = summary("req-w2");
        decided.decided = true;
        t.answer(Outcome::Summary(vec![decided]));
        assert!(matches!(t.next().await, Some(Command::Stop)));
        assert_eq!(printed(&t), "");

        // Several: counted, and each contact named once.
        let mut t = named("quit\nn\n", "ana");
        t.contacts.push(Peer {
            projects: None,
            pairing_id: "pairing-0002".into(),
            name: Some("sam".into()),
            user_id: "@sam:relay.test".into(),
            state: "active",
            paired_on: None,
        });
        assert!(matches!(t.next().await, Some(Command::Summary)));
        let mut other = summary("req-w5");
        other.key = ItemKey::new("pairing-0002", "req-w5");
        t.answer(Outcome::Summary(vec![
            summary("req-w3"),
            summary("req-w4"),
            other,
        ]));
        assert_eq!(
            printed(&t),
            "3 replies, to ana and sam,\n  are waiting and will be dropped;\n  they will not be told.\n  Review them first, or quit anyway? [y = quit / Return = stay]\n"
        );
        // Anything but y stays.
        assert!(t.next().await.is_none());
        let mut t = named("quit\n", "ana");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-w6"), summary("req-w7")]));
        assert_eq!(
            printed(&t),
            "2 replies to ana are waiting and will be dropped;\n  ana will not be told.\n  Review them first, or quit anyway? [y = quit / Return = stay]\n"
        );
    }

    /// Golden path, step 2: the session `setup` opens, with no contact yet, gives setup's
    /// hints after a blank line; any other opening gives the contacts line.
    #[test]
    fn setup_opens_with_the_contact_hints() {
        let mut t = terminal("").with_setup_hints();
        t.contacts_known = false;
        Console::names(&mut t, &[]);
        assert_eq!(
            printed(&t),
            "\nTo add a contact:\n  if you are the one inviting, type   invite\n  if you were sent a block, type      accept\n"
        );
        let mut t = terminal("");
        t.contacts_known = false;
        Console::names(&mut t, &[]);
        assert_eq!(
            printed(&t),
            "No contacts yet.\nTo add one, type:  invite  (or  accept  if you were sent a block)\n"
        );
    }

    /// Decision 015, 2: setup's secrets reach the session once each; a second request,
    /// or an invitation, fails closed, and nothing is asked again. A new account's
    /// password is not among them (Decision 015, 1): asking for it fails closed.
    #[test]
    fn session_secrets_are_given_once() {
        let new_account = SetupAnswers {
            joining: None,
            dir: PathBuf::from("/synthetic/inbox"),
            relay: "http://127.0.0.1:1".into(),
            user: "sam".into(),
            existing_account: None,
            passphrase: "synthetic passphrase".into(),
            password: None,
            invitation: None,
        };
        let mut secrets = new_account.into_session_secrets();
        let Failure(_, exit, _) = secrets.get(Secret::AccountPassword).unwrap_err();
        assert_eq!(exit, Exit::Secret);
        let answers = SetupAnswers {
            joining: None,
            dir: PathBuf::from("/synthetic/inbox"),
            relay: "http://127.0.0.1:1".into(),
            user: "sam".into(),
            existing_account: Some("@sam:relay.test".into()),
            passphrase: "synthetic passphrase".into(),
            password: Some("synthetic-password".into()),
            // Kept for registration only: never given to the session.
            invitation: Some("synthetic-invitation".into()),
        };
        let mut secrets = answers.into_session_secrets();
        assert_eq!(
            secrets.get(Secret::StorePassphrase).unwrap(),
            "synthetic passphrase"
        );
        assert_eq!(
            secrets.get(Secret::AccountPassword).unwrap(),
            "synthetic-password"
        );
        for secret in [
            Secret::StorePassphrase,
            Secret::AccountPassword,
            Secret::RegistrationToken,
        ] {
            let Failure(_, exit, _) = secrets.get(secret).unwrap_err();
            assert_eq!(exit, Exit::Secret);
        }
    }

    #[test]
    fn setup_done_lines_can_be_copied() {
        assert_eq!(
            setup_done_lines(Path::new("/home/a/my inbox")),
            [
                "setup: done, inbox at /home/a/my inbox",
                "Its rules.json and facts.json start empty:\nuntil you add rules (rule add), every request is refused.",
                "Next: invite someone to pair, or accept an invite you received.",
                "To invite, run these two lines:",
                "  cd '/home/a/my inbox'",
                "  agent-inbox --dir . pair invite --minutes 30 --out invite.aip",
                "To accept, run these two lines, with the place of the invite file you received:",
                "  cd '/home/a/my inbox'",
                "  agent-inbox --dir . pair accept ~/Downloads/invite.aip",
            ]
        );
        // setup asks for its folder: it takes no --dir; every other command needs one.
        let args = |a: &[&str]| a.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse(&args(&["setup"])).unwrap().1, Invocation::Setup);
        let e = parse(&args(&["--dir", "d", "setup"])).unwrap_err();
        assert!(e.0.contains("takes no --dir"), "{}", e.0);
        let e = parse(&args(&["status"])).unwrap_err();
        assert!(e.0.contains("--dir is required"), "{}", e.0);
        assert!(valid_user_name("alice.b-c_2"));
        for bad in ["", "Alice", "a b", "a:b", "é", &"a".repeat(65)] {
            assert!(!valid_user_name(bad), "{bad:?}");
        }
    }

    /// The command-line tables are exactly what the parser accepts: each command with
    /// its required options parses, also with its optional ones and its modes where it
    /// has them; leaving out a required option, or giving another command's option, is
    /// refused; the modes are refused where the table says so; and the valued flags are
    /// exactly the table's. `bridge`'s entry is what `parse_bridge` takes.
    #[test]
    fn the_command_line_tables_are_what_the_parser_accepts() {
        let value = |o: &CliOption| match o.flag {
            "--minutes" => "5",
            "--code" => "00000 00000 00000 00000 00000",
            // A full Matrix ID, which --existing-account needs and a new account's init
            // does not look at when it reads its arguments.
            "--user" => "@synthetic:relay.test",
            _ => "synthetic",
        };
        let all: Vec<&CliOption> = COMMANDS.iter().flat_map(|c| c.options).collect();
        for c in COMMANDS {
            let base = |with: &[&CliOption], modes: &[&str]| {
                let mut a: Vec<String> = if c.dir {
                    vec!["--dir".into(), "d".into()]
                } else {
                    Vec::new()
                };
                a.extend(modes.iter().map(|m| (*m).to_owned()));
                a.extend(c.path.iter().map(|w| (*w).to_owned()));
                // A required operand (not shown in brackets): connect's harness.
                if c.operand.is_some_and(|op| !op.starts_with('[')) {
                    a.push("claude".into());
                }
                for o in with {
                    a.push(o.flag.into());
                    if o.value.is_some() {
                        a.push(value(o).into());
                    }
                }
                a
            };
            let required: Vec<&CliOption> = c.options.iter().filter(|o| o.required).collect();
            // --code and --trust-channel exclude each other, as do --agent and
            // --agent-endpoint, and --existing-account and --device: each is tried with the
            // rest, and both together are refused. --text is instead of a file and only at a
            // terminal: the parse test tries it.
            let every: Vec<&CliOption> = c
                .options
                .iter()
                .filter(|o| {
                    o.flag != "--trust-channel"
                        && o.flag != "--agent"
                        && o.flag != "--existing-account"
                        && o.flag != "--text"
                })
                .collect();
            if c.options.iter().any(|o| o.flag == "--existing-account") {
                let existing: Vec<&CliOption> =
                    c.options.iter().filter(|o| o.flag != "--device").collect();
                assert!(parse(&base(&existing, &[])).is_ok(), "{:?}", c.path);
                let both: Vec<&CliOption> = c.options.iter().collect();
                assert!(parse(&base(&both, &[])).is_err(), "{:?}", c.path);
                // With it, --user is the account's full Matrix ID: a bare name is refused
                // when the arguments are read, before anything is touched.
                let bare: Vec<String> = base(&existing, &[])
                    .into_iter()
                    .map(|a| {
                        if a == "@synthetic:relay.test" {
                            "synthetic".to_owned()
                        } else {
                            a
                        }
                    })
                    .collect();
                let e = parse(&bare).unwrap_err();
                assert!(e.0.contains("full Matrix ID"), "{:?}: {}", c.path, e.0);
            }
            assert!(parse(&base(&required, &[])).is_ok(), "{:?}", c.path);
            assert!(parse(&base(&every, &[])).is_ok(), "{:?}", c.path);
            if c.options.iter().any(|o| o.flag == "--trust-channel") {
                let trusting: Vec<&CliOption> = c
                    .options
                    .iter()
                    .filter(|o| o.flag != "--code" && o.flag != "--text")
                    .collect();
                assert!(parse(&base(&trusting, &[])).is_ok(), "{:?}", c.path);
                let both: Vec<&CliOption> = c.options.iter().collect();
                let e = parse(&base(&both, &[])).unwrap_err();
                assert!(e.0.contains("not both"), "{:?}: {}", c.path, e.0);
            }
            if c.options.iter().any(|o| o.flag == "--agent") {
                let in_inbox: Vec<&CliOption> = c
                    .options
                    .iter()
                    .filter(|o| o.flag != "--agent-endpoint")
                    .collect();
                assert!(parse(&base(&in_inbox, &[])).is_ok(), "{:?}", c.path);
                let both: Vec<&CliOption> = c.options.iter().collect();
                let e = parse(&base(&both, &[])).unwrap_err();
                assert!(e.0.contains("not both"), "{:?}: {}", c.path, e.0);
            }
            for missing in &required {
                let fewer: Vec<&CliOption> = required
                    .iter()
                    .copied()
                    .filter(|o| o.flag != missing.flag)
                    .collect();
                let e = parse(&base(&fewer, &[])).unwrap_err();
                assert!(
                    e.0.contains("needs"),
                    "{:?} without {}: {}",
                    c.path,
                    missing.flag,
                    e.0
                );
            }
            for other in all
                .iter()
                .filter(|o| !c.options.iter().any(|x| x.flag == o.flag))
            {
                let mut with = required.clone();
                with.push(other);
                let e = parse(&base(&with, &[])).unwrap_err();
                assert!(
                    e.0.contains("does not take"),
                    "{:?} with {}: {}",
                    c.path,
                    other.flag,
                    e.0
                );
            }
            for m in ["--json", "--non-interactive"] {
                assert_eq!(
                    parse(&base(&required, &[m])).is_ok(),
                    c.modes,
                    "{:?} {m}",
                    c.path
                );
            }
        }
        let valued: std::collections::BTreeSet<&str> = std::iter::once(DIR.flag)
            .chain(all.iter().filter(|o| o.value.is_some()).map(|o| o.flag))
            .collect();
        for flag in [
            "--dir",
            "--relay",
            "--user",
            "--device",
            "--minutes",
            "--agent-endpoint",
            "--json",
            "--socket",
        ] {
            assert_eq!(takes_value(flag), valued.contains(flag), "{flag}");
        }
        // bridge
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let flags: Vec<&str> = BRIDGE.options.iter().map(|o| o.flag).collect();
        assert_eq!(flags, ["--socket", "--owner-uid"]);
        assert!(BRIDGE
            .options
            .iter()
            .all(|o| o.required && o.value.is_some()));
        assert!(parse_bridge(&args(&["--socket", "/s", "--owner-uid", "7"])).is_ok());
        assert!(parse_bridge(&args(&["--socket", "/s"])).is_err());
        assert!(parse_bridge(&args(&["--owner-uid", "7"])).is_err());
        assert!(
            parse_bridge(&args(&["--socket", "/s", "--owner-uid", "7", "--dir", "d"])).is_err()
        );
        // self-install: its three options (crate::selfinstall::parse, Linux and macOS).
        let flags: Vec<&str> = SELF_INSTALL.options.iter().map(|o| o.flag).collect();
        assert_eq!(flags, ["--to", "--program-sha256", "--notices-sha256"]);
        assert!(SELF_INSTALL
            .options
            .iter()
            .all(|o| o.required && o.value.is_some()));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use crate::selfinstall::parse as parse_self_install;
            let hex = "0".repeat(64);
            let all = [
                "--to",
                "/d",
                "--program-sha256",
                &hex,
                "--notices-sha256",
                &hex,
            ];
            assert!(parse_self_install(&args(&all)).is_ok());
            for missing in 0..3 {
                let mut fewer = all.to_vec();
                fewer.drain(2 * missing..2 * missing + 2);
                assert!(parse_self_install(&args(&fewer)).is_err());
            }
            let mut more = all.to_vec();
            more.extend(["--dir", "d"]);
            assert!(parse_self_install(&args(&more)).is_err());
        }
        // Exit codes: every Exit, once.
        let codes: Vec<u8> = EXIT_CODES.iter().map(|(c, _)| *c).collect();
        assert_eq!(
            codes,
            [
                0,
                Exit::Refused as u8,
                Exit::Unavailable as u8,
                Exit::Secret as u8,
                Exit::Busy as u8
            ]
        );
        // The JSON lists all of it.
        let help = help_json();
        let listed: Vec<String> = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                c["path"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| w.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let run_options = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == json!(["run"]))
            .unwrap()["options"]
            .to_string();
        assert_eq!(help["platform"], std::env::consts::OS);
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert_eq!(listed.len(), COMMANDS.len() + 3);
            assert!(listed.contains(&"bridge".to_owned()));
            assert!(listed.contains(&"first-start".to_owned()));
            assert!(listed.contains(&"self-install".to_owned()));
            assert!(run_options.contains("--agent-endpoint"));
        } else {
            // Elsewhere, bridge and --agent-endpoint are refused, so they are not listed.
            assert_eq!(listed.len(), COMMANDS.len());
            assert!(!listed.contains(&"bridge".to_owned()));
            assert!(!listed.contains(&"self-install".to_owned()));
            assert!(!listed.contains(&"first-start".to_owned()));
            assert!(!run_options.contains("--agent-endpoint"));
        }
        assert_eq!(
            help["runCommands"].as_array().unwrap().len(),
            RUN_COMMANDS.len()
        );
        assert_eq!(
            help["environment"],
            json!([STORE_PASSPHRASE, ACCOUNT_PASSWORD, REGISTRATION_TOKEN])
        );
        // run --json: its loop answers and each listing's fields are the constants the
        // answers are built from (pinned against the answers in the JSON channel's tests).
        let run = help["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["path"] == json!(["run"]))
            .unwrap();
        assert_eq!(run["json"]["requestError"], json!(["type", "error", "id"]));
        // The warning object on standard error: the fields it is written with.
        assert_eq!(run["json"]["warning"], json!(WARNING_FIELDS));
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let written: Value =
                serde_json::from_str(&no_isolation_warning(StderrWarning::Json)).unwrap();
            let mut keys: Vec<&str> = written
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            let mut fields = WARNING_FIELDS.to_vec();
            fields.sort_unstable();
            assert_eq!(keys, fields);
            assert_eq!(written["warning"], "no-isolation");
            assert_eq!(written["text"], crate::endpoint::NO_ISOLATION);
            assert_eq!(
                no_isolation_warning(StderrWarning::Text),
                crate::endpoint::NO_ISOLATION
            );
        }
        assert_eq!(run["json"]["listings"]["held"], json!(HELD_FIELDS));
        assert_eq!(run["json"]["listings"]["rules"], json!(RULE_FIELDS));
        assert_eq!(run["json"]["listings"]["peers"], json!(PEER_FIELDS));
        assert_eq!(run["json"]["listings"]["grants"], json!(GRANT_FIELDS));
        // The prose usage names every command and option of the tables.
        for c in COMMANDS.iter().chain([&BRIDGE, &SELF_INSTALL]) {
            let path = c.path.join(" ");
            assert!(USAGE.contains(&path), "{path}");
            for o in c.options {
                assert!(USAGE.contains(o.flag), "{path} {}", o.flag);
            }
        }
        assert!(USAGE.contains("--help --json"));
    }

    /// `share` from the first word to the message: what is typed, what the loop is asked, and
    /// what is on the screen. The loop is played with the real acts on a record in memory.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn share_session(
        name: &str,
        input: &str,
        shares: &mut crate::share::record::Shares,
    ) -> String {
        share_session_with(name, input, shares, |_, _, _| {}).await
    }

    /// The same; `before` is called with each command before it is done, and with the
    /// inbox's folder and what is on the screen by then.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn share_session_with(
        name: &str,
        input: &str,
        shares: &mut crate::share::record::Shares,
        mut before: impl FnMut(&crate::share::acts::Act, &Path, &str),
    ) -> String {
        use crate::share::{acts, copy};
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("window-{name}-{}", std::process::id()));
        let (folder, inbox) = (root.join("payments-api"), root.join("inbox"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::write(folder.join("README.md"), "Amounts are in cents.\n").unwrap();
        if name.starts_with("beside") {
            std::fs::write(folder.join("seeds.md"), "Synthetic.\n").unwrap();
            // A second name of README: only then are the files offered again.
            std::fs::hard_link(folder.join("README.md"), root.join("other-name")).unwrap();
        }
        let input = input.replace("FOLDER", folder.to_str().unwrap());
        let relay = crate::relay::Origin::parse("https://relay.example.org").unwrap();
        let mut t = terminal(Box::leak(input.into_boxed_str())).with_sharing(
            inbox.clone(),
            relay,
            "@sam:relay.example.org",
        );
        if name == "beside-paste" {
            t = t.with_paste_terminal(-1);
        }
        t.own_terminal = name == "beside-own";
        let key = "A".repeat(43);
        let coded = crate::share::record::Contact {
            name: "coded".into(),
            relay: String::new(),
            who: crate::share::connect::Device {
                user: "@synthetic:relay.example.org".into(),
                device: "SYNTHETICPEER".into(),
                key: key.clone(),
                master: key.clone(),
            },
            how: crate::share::record::How::Coded,
        };
        let me = acts::Me {
            inbox: &inbox,
            user: "@sam:relay.example.org",
            device: "SYNTHETICDEV",
            key: &key,
            master: &key,
            from: "sam",
            contacts: &[coded],
        };
        while let Some(command) = t.next().await {
            let Command::Share(act) = command else {
                panic!("another command");
            };
            before(&act, &inbox, std::str::from_utf8(&t.out).unwrap());
            let done = acts::act(shares, &me, *act, &OffsetDateTime::now_utc);
            shares.tidy(&inbox).unwrap();
            t.answer(Outcome::Share(Box::new(done)));
        }
        let text = String::from_utf8(t.out.clone()).unwrap();
        for line in text.lines() {
            // Only a path, a link or an address may be wider.
            let free = ["target/tmp", "AIP1-LINK-", "https://"];
            if !free.iter().any(|f| line.contains(f)) {
                within_80(line.to_owned());
            }
        }
        drop(t);
        copy::sweep(&inbox, &[]).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        text
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn shares_with_guests(n: usize) -> crate::share::record::Shares {
        let names: Vec<String> = (0..n).map(|i| format!("synthetic-{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut shares = crate::share::record::Shares::default();
        let until = OffsetDateTime::now_utc() + time::Duration::days(20);
        shares
            .add_guests(&names, until, OffsetDateTime::now_utc())
            .unwrap();
        shares
    }

    /// The files beside README are named only on the owner's own terminal, there also when the
    /// files are chosen again. A caller's own writer gets no names, with pasting on or off.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn files_beside_the_docs_are_named_on_the_own_terminal_only() {
        for (name, times) in [("beside-own", 2), ("beside-other", 0), ("beside-paste", 0)] {
            let typed = "share FOLDER\n1\nc\n1\n\n\n";
            let mut shares = shares_with_guests(1);
            let text = share_session(name, typed, &mut shares).await;
            assert_eq!(
                text.matches("What may they ask about?").count(),
                2,
                "{text}"
            );
            let line = "Outside choice 1 in this folder: seeds.md.";
            assert_eq!(text.matches(line).count(), times, "{text}");
            assert_eq!(text.matches("seeds").count(), times, "{text}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn share_goes_from_the_folder_to_the_message() {
        let mut shares = shares_with_guests(2);
        // Then a new link: another one, in a message without an example. Then the end.
        let typed = "share FOLDER\n1\nana\nSam R\ny\nWhich amounts?\n1\ny\nlinks\n\
                     new link payments-api\nstop payments-api\n";
        let mut first = String::new();
        let text = share_session_with("whole", typed, &mut shares, |act, _, screen| {
            if matches!(act, crate::share::acts::Act::NewLink { .. }) {
                first = screen.to_owned();
            }
        });
        let text = text.await;
        for part in [
            "What may they ask about?",
            "Who is it for?",
            "Share it? [y = yes / Return = no]",
            "Your yes is saved. The link for ana is ready.",
            "Include this example",
            "Paste this to ana, privately:",
            "  > Amounts are in cents.",
            "link not used yet",
            "1 unused invitation in this inbox.",
        ] {
            assert!(first.contains(part), "{part}: {text}");
        }
        // Each link is on the screen in its message, and only there.
        let links = |text: &str| -> Vec<String> {
            let of = text.lines().filter(|l| l.contains("AIP1-LINK-"));
            of.map(|l| l.trim().to_owned()).collect()
        };
        let (old, all) = (links(&first), links(&text));
        assert_eq!((old.len(), all.len()), (1, 2), "{text}");
        assert!(old[0] == all[0] && all[0] != all[1], "{text}");
        for link in &all {
            let link = crate::share::Link::read(link, false).unwrap();
            assert_eq!(link.from(), "Sam R");
        }
        let second = &text[first.len()..];
        assert!(
            second.contains("The old link for ana no longer works.") && !second.contains("cents"),
            "{text}"
        );
        assert!(shares.all()[0].ended().is_some());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn share_without_a_yes_shares_nothing() {
        for (typed, says) in [
            ("share FOLDER\n1\nana\n\n\n", "Nothing was shared."),
            ("share FOLDER\n1\nana\n\n", "Share it?"),
            ("share FOLDER\n1\ncoded\n", "No share was created."),
            ("share FOLDER/README.md\n", "That is not a folder."),
            ("share /synthetic/none\n", "There is no folder"),
            ("share\n", "Name the project's folder"),
            ("stop\n", "To stop your inbox:  quit"),
            ("stop a b c\n", "Nothing was ended."),
            ("new\n", "For a new link:"),
            ("links\n", "You share nothing now."),
        ] {
            let mut shares = shares_with_guests(1);
            let before = shares.clone();
            let text = share_session("none", typed, &mut shares).await;
            assert!(text.contains(says), "{says}: {text}");
            assert!(!text.contains("AIP1-LINK-") && shares == before, "{typed}");
        }
        // A yes without an invitation left is said, and nothing is shared.
        let mut shares = shares_with_guests(0);
        let text = share_session("no-guest", "share FOLDER\n1\nana\n", &mut shares).await;
        assert!(text.contains("needs an invitation to your relay"), "{text}");
        assert!(shares.all().is_empty());
    }

    /// Replaces the text of every copy in this inbox.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn alter_copies(inbox: &Path) {
        use std::os::unix::fs::PermissionsExt;
        for copy in std::fs::read_dir(inbox.join(crate::share::copy::SHARES)).unwrap() {
            let file = copy.unwrap().path().join("files/README.md");
            let mode = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&file, mode).unwrap();
            std::fs::write(&file, "Another synthetic text.\n").unwrap();
        }
    }

    /// A copy that changed after the yes: whenever it is found, no link and no example is
    /// shown, the share ends, and the owner is told why, once.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_changed_copy_shows_no_link_and_is_said_once() {
        use crate::share::{acts::Act, record::End};
        // When the message is about to be shown, after the example was agreed to; and when
        // a new link is asked for.
        for (name, typed, made) in [
            (
                "changed-late",
                "share FOLDER\n1\nana\nsam\ny\nWhich amounts?\n1\ny\nlinks\n",
                true,
            ),
            (
                "changed-new",
                "share FOLDER\n1\nana\nsam\ny\n\nnew link payments-api\nlinks\n",
                false,
            ),
        ] {
            let mut shares = shares_with_guests(2);
            let mut once = false;
            let text = share_session_with(name, typed, &mut shares, |act, inbox, _| {
                let now = match act {
                    Act::Ready { .. } => made,
                    Act::NewLink { .. } => !made,
                    _ => false,
                };
                if now && !std::mem::replace(&mut once, true) {
                    alter_copies(inbox);
                }
            });
            let text = text.await;
            let warning = "for ana has changed.";
            assert_eq!(text.matches(warning).count(), 1, "{text}");
            assert_eq!(text.matches("has ended").count(), 1, "{text}");
            assert_eq!(text.matches("AIP1-LINK-").count(), usize::from(!made));
            assert!(!text.contains("  > "), "{text}");
            assert_eq!(shares.all()[0].ended(), Some(End::Altered));
            assert_eq!(shares.untold().count(), 0);
            // The new link that was refused used no invitation.
            assert_eq!(shares.guests_left(OffsetDateTime::now_utc()).0, 1);
        }
    }

    /// The copy can't be read at that moment: no link and no message is shown, nothing ends, and
    /// the same command works later.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_copy_that_can_not_be_read_now_ends_no_share() {
        use crate::share::{acts::Act, fs::faults::fail_next};
        for (name, typed, made) in [
            (
                "unread-late",
                "share FOLDER\n1\nana\nsam\ny\n\nnew link payments-api\n",
                true,
            ),
            (
                "unread-new",
                "share FOLDER\n1\nana\nsam\ny\n\nnew link payments-api\nnew link payments-api\n",
                false,
            ),
        ] {
            let mut shares = shares_with_guests(2);
            let mut once = false;
            let text = share_session_with(name, typed, &mut shares, |act, _, _| {
                let now = match act {
                    Act::Ready { .. } => made,
                    Act::NewLink { .. } => !made,
                    _ => false,
                };
                if now && !std::mem::replace(&mut once, true) {
                    fail_next(libc::EMFILE);
                }
            });
            let text = text.await;
            let said = "The copy of payments-api for ana can't be verified now.";
            assert_eq!(text.matches(said).count(), 1, "{text}");
            assert!(text.contains("  new link payments-api ana"), "{text}");
            assert!(!text.contains("has ended") && !text.contains("has changed"));
            let links = if made { 1 } else { 2 };
            assert_eq!(text.matches("AIP1-LINK-").count(), links, "{text}");
            assert_eq!(shares.all()[0].ended(), None);
            assert_eq!(shares.guests_left(OffsetDateTime::now_utc()).0, 0);
        }
    }

    /// The share ended while the example was being chosen: there is no message.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_link_that_is_over_by_then_is_not_shown() {
        let mut shares = shares_with_guests(1);
        let typed = "share FOLDER\n1\nana\nsam\ny\n";
        let text = share_session("over-1", typed, &mut shares).await;
        assert!(text.contains("is ready.") && !text.contains("AIP1-LINK-"));
        let row = crate::share::acts::Row::of(&shares.all()[0]);
        let link = Box::new(shares.all()[0].link().unwrap().clone());
        shares.stop("payments-api", "ana").unwrap();
        let mut t = terminal("");
        let Command::Share(act) = t.may_show(Message::of(row, link), false) else {
            panic!("another command");
        };
        let key = "A".repeat(43);
        let me = crate::share::acts::Me {
            inbox: Path::new("/synthetic"),
            user: "@sam:relay.example.org",
            device: "SYNTHETICDEV",
            key: &key,
            master: &key,
            from: "sam",
            contacts: &[],
        };
        let done = crate::share::acts::act(&mut shares, &me, *act, &OffsetDateTime::now_utc);
        t.answer(Outcome::Share(Box::new(done)));
        let text = String::from_utf8(t.out.clone()).unwrap();
        assert!(text.contains("no message to send"), "{text}");
        assert!(!text.contains("AIP1-LINK-"), "{text}");
    }

    /// A share that ended by itself is said once, when the owner looks.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn an_ended_share_is_said_once() {
        let mut shares = shares_with_guests(1);
        share_session("ends", "share FOLDER\n1\nana\n\ny\n\n", &mut shares).await;
        shares.expire(OffsetDateTime::now_utc() + time::Duration::days(40));
        let text = share_session("ended", "links\nlinks\n", &mut shares).await;
        assert_eq!(
            text.matches("payments-api for ana has ended").count(),
            1,
            "{text}"
        );
    }

    /// Every command in run's table is reached by the owner's parser, and no other word
    /// is; the machine channel takes exactly the table's machine commands.
    #[tokio::test]
    async fn the_run_table_is_what_both_inputs_accept() {
        let line = |c: &RunCommand| {
            std::iter::once(c.name)
                .chain(c.args.iter().map(|a| match *a {
                    "<n>" | "<revision>" | "<minutes>" | "<asks>" | "[minutes]" => "1",
                    _ => "synthetic",
                }))
                .collect::<Vec<_>>()
                .join(" ")
        };
        for c in RUN_COMMANDS {
            let input: &'static str = Box::leak(format!("{}\n", line(c)).into_boxed_str());
            let mut t = terminal(input);
            let _ = t.next().await;
            assert!(
                !printed(&t).contains("Not a command"),
                "{}: {}",
                c.name,
                printed(&t)
            );
        }
        // Positive control: a word that is not in the table.
        let mut t = terminal("frobnicate\n");
        assert!(t.next().await.is_none());
        assert!(printed(&t).contains("Not a command"));
        // The machine channel.
        for c in RUN_COMMANDS {
            let input: &'static str = Box::leak(format!("{}\n", line(c)).into_boxed_str());
            let (mut t, _owner, answers) = two_inputs(input);
            // A line that gives no command leaves next() waiting on the owner's input.
            let got = tokio::time::timeout(std::time::Duration::from_millis(300), t.next()).await;
            let refused = answers.text().contains("Refused on standard input");
            assert_eq!(
                !refused,
                c.machine,
                "{}: got a command: {} {}",
                c.name,
                matches!(got, Ok(Some(_))),
                answers.text()
            );
        }
        // `help` prints the table, but for an older name kept working.
        let mut t = terminal("help\n");
        let _ = t.next().await;
        for c in RUN_COMMANDS {
            assert_eq!(
                printed(&t).contains(&format!("\n  {} ", c.name)),
                !NOT_IN_HELP.contains(&c.name),
                "{}",
                c.name
            );
        }
    }

    /// Every decision, and anything else but a listing, is refused on the machine input
    /// without being repeated; listings work; its end closes it alone, and the owner's
    /// input still ends the loop.
    #[tokio::test]
    async fn the_machine_input_reads_listings_only() {
        use tokio::io::AsyncWriteExt;
        let denied = "approve 1 7\nrefuse 1 7\nedit 1 1\nask pairing-0001 --type billing.question --project p\nquit\n\
                      revoke pairing-0001\nungrant g-synthetic\ngrant pairing-0001 60 1 synthetic-template\n\
                      show 1\n{\"command\":\"approve\"}\n";
        let machine: &'static str = Box::leak(format!("{denied}held\nrules\n").into_boxed_str());
        let (mut t, mut owner, answers) = two_inputs(machine);
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Rules)));
        let out = answers.text();
        assert!(
            out.contains("req-b1"),
            "the listing did not go to the machine output: {out}"
        );
        // Nothing of it reached the owner's output.
        assert!(printed_of(&t).is_empty(), "{}", printed_of(&t));
        assert_eq!(
            out.matches("Refused on standard input").count(),
            10,
            "{out}"
        );
        for echoed in [
            "approve 1 7",
            "pairing-0001 60",
            "synthetic-template",
            "g-synthetic",
            "\"command\"",
        ] {
            assert!(
                !out.contains(echoed),
                "a refused line was repeated: {echoed}"
            );
        }
        // The machine input has ended; the owner's input is still read, and its end ends
        // the loop.
        owner.write_all(b"peers\n").await.unwrap();
        assert!(matches!(t.next().await, Some(Command::Peers)));
        drop(owner);
        assert!(t.next().await.is_none());
    }

    /// A listing asked for on the machine input is shown, but `show <n>` keeps referring
    /// to the owner's own last listing.
    #[tokio::test]
    async fn a_machine_listing_does_not_renumber_the_owners() {
        use tokio::io::AsyncWriteExt;
        let (mut t, mut owner, answers) = two_inputs("held\n");
        owner.write_all(b"held\n").await.unwrap();
        // Both are ready; the owner's comes first.
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-a")]));
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b"), summary("req-a")]));
        owner.write_all(b"show 1\n").await.unwrap();
        let Some(Command::Review(key)) = t.next().await else {
            panic!("show 1 was not read")
        };
        assert_eq!(key, ItemKey::new("pairing-0001", "req-a"));
        // Each listing went only to the input that asked for it.
        assert!(answers.text().contains("req-b") && !printed_of(&t).contains("req-b"));
    }

    /// What an owner command waits for (here the new text of `edit`) is never taken from
    /// the machine input.
    #[tokio::test]
    async fn a_pending_owner_prompt_is_never_answered_from_the_machine_input() {
        use tokio::io::AsyncWriteExt;
        let (mut t, mut owner, answers) = two_inputs("synthetic text from the machine input\n");
        owner.write_all(b"held\n").await.unwrap();
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-a")]));
        owner.write_all(b"edit 1 1\n").await.unwrap();
        // The machine line arrives while edit waits; the owner's text comes later.
        let pending = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            owner
                .write_all(b"synthetic text from the owner\n")
                .await
                .unwrap();
            owner
        });
        let Some(Command::Edit { text, .. }) = t.next().await else {
            panic!("no edit")
        };
        assert_eq!(text, "synthetic text from the owner");
        assert!(answers.text().contains("Refused on standard input"));
        assert!(!printed_of(&t).contains("Refused on standard input"));
        let _owner = pending.await.unwrap();
    }

    /// A machine output that is not being read never holds up the owner: the write is
    /// refused, the machine channel is closed (its input is not read any more), the owner
    /// is told on the owner's output without anything meant for the machine, and the
    /// owner's input goes on working.
    #[tokio::test]
    async fn an_unread_machine_output_closes_the_machine_channel() {
        use tokio::io::AsyncWriteExt;
        struct Full;
        impl Write for Full {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }
        let (mut owner, owner_out) = tokio::io::duplex(4096);
        let mut t = Terminal::new(tokio::io::BufReader::new(owner_out), Vec::new())
            .with_machine_input("held\nrules\n".as_bytes(), Full);
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-a")]));
        let owner_text = printed_of(&t);
        assert!(
            owner_text.contains("Standard input is closed"),
            "{owner_text}"
        );
        assert!(
            !owner_text.contains("req-a"),
            "the machine's answer reached the owner"
        );
        // "rules" on the machine input is never read; the owner's input still is.
        owner.write_all(b"peers\n").await.unwrap();
        assert!(matches!(t.next().await, Some(Command::Peers)));
    }

    /// The stop signal ends the loop.
    #[tokio::test]
    async fn the_stop_signal_stops_the_loop() {
        let (tell, stop) = tokio::sync::oneshot::channel();
        let (owner_in, owner_out) = tokio::io::duplex(64);
        let mut t = Terminal::new(tokio::io::BufReader::new(owner_out), Vec::new()).with_stop(stop);
        tell.send(()).unwrap();
        assert!(matches!(t.next().await, Some(Command::Stop)));
        drop(owner_in);
    }

    /// Without the program's own note of the first stop, nothing is different from before: the
    /// loop just ends, also if the sender of the stop goes away. With it, the signal and the end
    /// of the owner's input count from the first of them.
    #[tokio::test]
    async fn only_with_the_note_of_the_first_stop_is_there_time_to_finish() {
        // Heard late: the time counts from the signal itself.
        let now = std::time::Instant::now();
        let came = now.checked_sub(std::time::Duration::from_secs(2)).unwrap();
        for noted in [false, true] {
            for way in ["signal", "sender gone", "end of input"] {
                let (tell, stop) = tokio::sync::oneshot::channel();
                let (owner_in, owner_out) = tokio::io::duplex(64);
                let input = tokio::io::BufReader::new(owner_out);
                let mut t = Terminal::new(input, Vec::new()).with_stop(stop);
                let first = FirstStop::default();
                if noted {
                    t = t.with_first_stop(first.clone());
                }
                let mut keep = None;
                match way {
                    "signal" => {
                        assert_eq!(first.signal(StoppedBy::Interrupt, came), AtSignal::Stop);
                        tell.send(()).unwrap();
                        keep = Some(owner_in);
                    }
                    "sender gone" => {
                        drop(tell);
                        keep = Some(owner_in);
                    }
                    _ => drop(owner_in),
                }
                let ended = t.next().await;
                assert_eq!(ended.is_none(), way == "end of input", "{way}");
                assert_eq!(t.finish_until().is_some(), noted, "{way}");
                if let (Some(until), "signal") = (t.finish_until(), way) {
                    assert_eq!(until.into_std(), came + FINISH_WITHIN);
                }
                let by = t.stopped.map(|(_, by)| by);
                let expected = match way {
                    "signal" => StoppedBy::Interrupt,
                    "sender gone" => StoppedBy::Terminate,
                    _ => StoppedBy::EndOfInput,
                };
                assert_eq!(by, noted.then_some(expected), "{way}");
                drop(keep);
            }
        }
    }

    /// Whoever waits for a command may go away while a stop ends a pairing step: the stop is
    /// not lost by it.
    #[tokio::test]
    async fn a_stop_is_kept_until_the_loop_has_it() {
        let (mut owner_in, owner_out) = tokio::io::duplex(64);
        let mut t = Terminal::new(tokio::io::BufReader::new(owner_out), Vec::new());
        // A paste is under way, and its end takes a moment.
        let (read, ends) = std::sync::mpsc::channel::<()>();
        let task = tokio::task::spawn_blocking(move || {
            let _ = ends.recv();
            // There is no real terminal to give back.
            std::panic::resume_unwind(Box::new(()))
        });
        t.pairing = Some(PairStep::Block(crate::pairfile::Kind::Invite, task));
        let (tell, stop) = tokio::sync::oneshot::channel();
        t = t.with_stop(stop);
        tell.send(()).unwrap();
        let waited = std::time::Duration::from_millis(50);
        assert!(tokio::time::timeout(waited, t.next()).await.is_err());
        drop(read);
        assert!(matches!(t.next().await, Some(Command::Stop)));
        // Once: the same terminal can be used again.
        tokio::io::AsyncWriteExt::write_all(&mut owner_in, b"peers\n")
            .await
            .unwrap();
        assert!(matches!(t.next().await, Some(Command::Peers)));
    }

    #[test]
    fn a_second_signal_ends_the_program_except_one_window_s_hangups() {
        use AtSignal::{Exit, Nothing, Stop};
        use StoppedBy::{EndOfInput, Hangup, Interrupt, Terminate};
        let now = std::time::Instant::now();
        for (signals, expected) in [
            (
                vec![Hangup, Hangup, Hangup, Terminate],
                vec![Stop, Nothing, Nothing, Exit],
            ),
            (vec![Hangup, Interrupt], vec![Stop, Exit]),
            (vec![Interrupt, Interrupt], vec![Stop, Exit]),
            (vec![Interrupt, Hangup], vec![Stop, Exit]),
            (vec![Terminate, Interrupt], vec![Stop, Exit]),
        ] {
            let first = FirstStop::default();
            let does: Vec<_> = signals.iter().map(|by| first.signal(*by, now)).collect();
            assert_eq!(does, expected, "{signals:?}");
        }
        // The input ended first: nothing is waiting for a first Ctrl+C any more.
        for (by, does) in [(Interrupt, Exit), (Terminate, Exit), (Hangup, Nothing)] {
            let first = FirstStop::default();
            first.note(EndOfInput);
            assert_eq!(first.signal(by, now), does, "{by:?}");
        }
    }

    /// A signal comes, and then the input ends, and that is seen first: the time counts from the
    /// signal, and the signal itself, read late, is not taken for a second one.
    #[tokio::test]
    async fn the_end_of_input_gives_no_more_time_than_a_signal_before_it() {
        static CAME: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let now = std::time::Instant::now();
        let came = now.checked_sub(std::time::Duration::from_secs(3)).unwrap();
        CAME.set(came).unwrap();
        for by in [StoppedBy::Hangup, StoppedBy::Interrupt] {
            let first = FirstStop::heard_by(match by {
                StoppedBy::Hangup => || CAME.get().map(|at| (*at, StoppedBy::Hangup)),
                _ => || CAME.get().map(|at| (*at, StoppedBy::Interrupt)),
            });
            let (owner_in, owner_out) = tokio::io::duplex(64);
            drop(owner_in);
            let input = tokio::io::BufReader::new(owner_out);
            let mut t = Terminal::new(input, Vec::new()).with_first_stop(first.clone());
            assert!(t.next().await.is_none());
            assert_eq!(t.finish_until().unwrap().into_std(), came + FINISH_WITHIN);
            assert_eq!(first.signal(by, came), AtSignal::Nothing);
            let again = match by {
                StoppedBy::Hangup => AtSignal::Nothing,
                _ => AtSignal::Exit,
            };
            assert_eq!(first.signal(by, came), again, "another, in the same moment");
            assert_eq!(first.signal(StoppedBy::Interrupt, now), AtSignal::Exit);
        }
    }

    /// Outcomes and failures are reported without content. The texts that are printed
    /// for every outcome are fixed.
    #[tokio::test]
    async fn outcomes_and_mistakes_are_reported_without_content() {
        let mut t = terminal("show 3\napprove x y\nnonsense\n--password=x\n");
        assert!(t.next().await.is_none());
        for released in [
            Released::Sent,
            Released::Refused,
            Released::Discarded,
            Released::Uncertain,
        ] {
            t.settled(&ItemKey::new("pairing-0001", "req-b1"), released);
        }
        t.answer(Outcome::Decided);
        t.answer(Outcome::Edited { revision: 8 });
        t.unsent("pairing-0001", "req-q1", "the pairing is not active");
        // A refusal of a well-formed request: identifiers only.
        t.refused(
            &ItemKey::new("pairing-0001", "req-r1"),
            Some(("activity.query", "example-garden-app")),
        );
        // An invalid request: nothing of it but the pairing, not even its ID.
        t.refused(&ItemKey::new("pairing-0001", "req-\u{1b}[2Jbad"), None);
        let out = printed(&t);
        assert!(
            out.contains("* A question from pairing-0001 was refused (project example-garden-app):\n  your permissions do not cover it.\n  If the refusal reaches pairing-0001, it will not say why.\n"),
            "{out}"
        );
        assert!(
            out.contains("* Something pairing-0001's inbox sent was not a valid question and was refused.\n  If the refusal reaches pairing-0001, it will not say why.\n"),
            "{out}"
        );
        for gone in ["req-", "activity.query", "peer", "uniform"] {
            assert!(!out.contains(gone), "{gone}: {out}");
        }
        assert!(
            !out.contains("bad") && !out.contains('\u{1b}'),
            "something of an invalid request was shown: {out}"
        );
        assert!(out.contains("No such item") && out.contains("Not a command"));
        assert!(
            out.contains(
                "* The reply to pairing-0001 may have been sent: the relay did not confirm it."
            ) && out.contains("revision 8")
        );
        assert!(out.contains("* A reply was sent to a contact without asking you.\n* Your refusal of pairing-0001's question is recorded.\n  If it reaches pairing-0001, it will not say why.\n"), "{out}");
        assert!(!out.contains("password=x"), "a typed line was echoed");
    }

    /// `pair accept` and `pair confirm` read one line of at most MAX_PAIRING_LINE bytes:
    /// a longer one, or one that is not text, is refused by name without reading on.
    #[test]
    fn a_pairing_line_is_read_only_up_to_its_limit() {
        let read = |input: &[u8]| read_pairing_line(&mut &input[..], "invite");
        let at_limit = format!("{}\nnext", "x".repeat(MAX_PAIRING_LINE));
        assert_eq!(read(at_limit.as_bytes()).unwrap().len(), MAX_PAIRING_LINE);
        let over = "x".repeat(MAX_PAIRING_LINE + 1);
        let refused = read(over.as_bytes()).unwrap_err();
        assert!(refused.0.contains("not an invite") && refused.0.contains("longer than"));
        assert!(!refused.0.contains("xxx"));
        assert!(read(b"\xff\xfe\n").unwrap_err().0.contains("not text"));
        assert_eq!(read(b"").unwrap(), "");
    }

    /// Decision 015, 4: `ask <contact> <question>` sends the question on the line, as
    /// fact.lookup in the project general unless an option names another.
    #[tokio::test]
    async fn a_plain_ask_has_the_question_on_the_line_and_the_fixed_defaults() {
        let mut t = terminal(
            "ask pairing-0001 When is the seed order due?\nask pairing-0001 --project garden-app \"Is it late?\"\nask nobody Hello\n",
        );
        let mut asked = Vec::new();
        for _ in 0..2 {
            let Some(Command::Ask {
                pairing_id,
                message,
            }) = t.next().await
            else {
                panic!("{}", printed(&t))
            };
            assert_eq!(pairing_id, "pairing-0001");
            asked.push(message);
        }
        let meta = |m: &Value| m["metadata"][REQUEST_EXT].clone();
        assert_eq!(asked[0]["parts"][0]["text"], "When is the seed order due?");
        assert_eq!(meta(&asked[0])["type"], DEFAULT_TYPE);
        assert_eq!(meta(&asked[0])["project"], DEFAULT_PROJECT);
        assert_eq!(asked[1]["parts"][0]["text"], "Is it late?");
        assert_eq!(meta(&asked[1])["type"], DEFAULT_TYPE);
        assert_eq!(meta(&asked[1])["project"], "garden-app");
        // An unknown contact: nothing is asked, and nothing is guessed.
        assert!(t.next().await.is_none());
        assert!(
            printed(&t).contains(
                "No contact is called nobody. Type  contacts  to see yours. Nothing was asked."
            ),
            "{}",
            printed(&t)
        );
    }

    /// A question on the line is sent with the spaces typed between its words, a wide space as an
    /// ordinary one. The ends, the options and the quotes around it are left out as before.
    #[tokio::test]
    async fn a_question_on_the_line_keeps_the_spaces_typed_in_it() {
        for (typed, sent) in [
            ("明日\u{3000}晴れ？", "明日 晴れ？"),
            ("明日\u{3000}\u{3000}晴れ？", "明日  晴れ？"),
            ("a \u{3000} b", "a   b"),
            ("a \u{3000}\tb", "a b"),
            ("\"明日\u{3000}晴れ？\"", "明日 晴れ？"),
            ("  a   b  ", "a   b"),
            ("\u{3000}明日\u{3000}", "明日"),
            ("a,  b; c!", "a,  b; c!"),
            // Any other space between two words: one ordinary space, as before.
            ("a\u{a0}b", "a b"),
            ("a  \u{a0}b\u{2003}c", "a b c"),
            ("--project p a  b --minutes 5", "a  b"),
            ("a  --type x  b  c", "a b  c"),
            ("\"Is  it late?\"", "Is  it late?"),
            ("say \"a  b\"", "say \"a  b\""),
            ("a  --other  b", "a  --other  b"),
            ("a\tb \t c", "a b c"),
            ("a \u{b} b\u{85}c\u{2028}d", "a b c d"),
        ] {
            let line = format!("ask   pairing-0001 {typed}\n");
            let mut t = terminal(Box::leak(line.into_boxed_str()));
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{typed:?}: {}", printed(&t))
            };
            assert_eq!(message["parts"][0]["text"], sent, "{typed:?}");
        }
    }

    /// A question on a line of its own: each wide space is an ordinary one there too, and the
    /// rest is as typed.
    #[tokio::test]
    async fn a_question_on_its_own_line_has_ordinary_spaces_for_wide_ones() {
        let long = "明日\u{3000}晴れ？  ".repeat(40);
        let long = long.trim_end();
        let long_sent = "明日 晴れ？  ".repeat(40);
        for (typed, sent) in [
            ("明日\u{3000}晴れ？", "明日 晴れ？"),
            ("a\u{3000}\u{3000}b   c", "a  b   c"),
            ("a \u{3000} b", "a   b"),
            ("a\u{a0}b", "a\u{a0}b"),
            (long, long_sent.trim_end()),
        ] {
            let lines = format!("ask pairing-0001\n{typed}\n");
            let mut t = terminal(Box::leak(lines.into_boxed_str()));
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{typed:?}: {}", printed(&t))
            };
            assert_eq!(message["parts"][0]["text"], sent, "{typed:?}");
            // What the window keeps to name the question by is what was sent.
            let kept = t.asking.as_ref().map(|(_, text, ..)| text.as_str());
            assert_eq!(kept, Some(sent));
        }
    }

    /// Return or blanks alone at the prompt for the question, or a question on the `ask` line that
    /// is empty once its enclosing quotes are dropped: nothing is asked, nothing of it is kept, and
    /// what is typed next is read as usual.
    #[tokio::test]
    async fn return_or_blanks_alone_or_empty_quotes_on_the_ask_line_ask_nothing() {
        let asks = "Your question (one line), or Return to stop:\n";
        for (typed, asked_for) in [
            ("ask pairing-0001\n\n", true),
            ("ask pairing-0001\n  \t \n", true),
            ("ask pairing-0001\n \u{3000}\u{a0}\n", true),
            ("ask pairing-0001 --minutes 5\n\n", true),
            ("ask pairing-0001 \"\"\n", false),
            ("ask pairing-0001 \"  \"\n", false),
            ("ask pairing-0001 \"\u{3000}\"\n", false),
        ] {
            let input = format!("{typed}held\nquit\n");
            let mut t = terminal(Box::leak(input.into_boxed_str()));
            assert!(
                matches!(t.next().await, Some(Command::Summary)),
                "{typed:?}"
            );
            let shown = printed(&t);
            assert!(shown.contains("Nothing was asked.\n"), "{typed:?}: {shown}");
            assert_eq!(shown.contains(asks), asked_for, "{typed:?}: {shown}");
            assert!(t.asking.is_none() && t.asked_at.is_empty(), "{typed:?}");
            // `quit` has nothing to ask about.
            t.summary(vec![], &Vec::new);
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.summary(vec![], &Vec::new);
            assert!(matches!(t.next().await, Some(Command::Stop)), "{typed:?}");
            assert!(!printed(&t).contains("Quit anyway?"), "{typed:?}");
        }
    }

    /// At the prompt for the question, two typed quotes are text, and blanks around a question
    /// are kept.
    #[tokio::test]
    async fn quotes_and_blanks_around_text_at_the_question_prompt_are_sent() {
        for typed in ["\"\"", "\"  \"", "  Is it late? "] {
            let input = format!("ask pairing-0001\n{typed}\n");
            let mut t = terminal(Box::leak(input.into_boxed_str()));
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{typed:?}: {}", printed(&t))
            };
            assert_eq!(message["parts"][0]["text"], typed);
        }
    }

    /// The same where a name may be a contact or a shared project, which is found out first: the
    /// question comes back as words, and the spaces are those of the line it was typed on. Words
    /// that are not that line's have one space between them.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_question_keeps_its_spaces_where_a_name_may_be_a_project() {
        use crate::share::{asked, attempt::Line};
        let sharing = |input: &'static str| {
            let relay = crate::relay::Origin::parse("http://127.0.0.1:1").unwrap();
            terminal(input).with_sharing("/nonexistent".into(), relay, "@ana:relay.example.org")
        };
        let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let line = || Line {
            id: "synthetic".into(),
            project: "seed-orders".into(),
            theirs: "seed-orders".into(),
            from: "Sam".into(),
            name: "sam".into(),
            owner: "@sam:relay.example.org".into(),
            digits: None,
            connected: true,
            linked: true,
            asks: false,
            question_until: None,
            unsent: false,
            unreached: false,
            leaving: None,
            until: None,
            open: 0,
            today: 0,
        };

        let mut t = sharing("ask pairing-0001 --project p  明日\u{3000}晴れ？  a   b\n");
        assert!(matches!(t.next().await, Some(Command::Share(_))));
        let rest = words("--project p 明日 晴れ？ a b");
        t.asked_done(asked::Done::Person("pairing-0001".into(), rest));
        let Some(Command::Ask { message, .. }) = t.pending.pop_front() else {
            panic!("{}", printed(&t))
        };
        assert_eq!(message["parts"][0]["text"], "明日 晴れ？  a   b");

        let mut t = sharing("ask seed-orders  明日\u{3000}晴れ？  a   b\n\n");
        assert!(matches!(t.next().await, Some(Command::Share(_))));
        t.asked_done(asked::Done::Ask(line(), "明日 晴れ？ a b".into()));
        assert!(t.next().await.is_none());
        let shown = printed(&t);
        assert!(shown.contains("   | 明日 晴れ？  a   b\n"), "{shown}");

        let (mut asks, _) =
            asked::Asks::start(line(), "明日\u{3000}晴れ？", OffsetDateTime::now_utc());
        asks.answer("天気\u{3000}空", OffsetDateTime::now_utc());
        let asked::Next::Send { question, .. } = asks.answer("y", OffsetDateTime::now_utc()) else {
            panic!("not sent")
        };
        assert_eq!(question.text(), "明日 晴れ？ (天気 空)");

        // Whatever comes of it, what was typed is not kept: also when nothing was asked.
        let not = || asked::Done::Not {
            line: line(),
            why: crate::share::asking::NotAsked::Open,
            typed: true,
        };
        let share = |done| {
            let mine = crate::share::attempt::Done::Ask(done);
            Outcome::Share(Box::new(crate::share::acts::Done::Mine(Box::new(mine))))
        };
        for outcome in [
            share(asked::Done::Unknown("seed-orders".into())),
            share(asked::Done::Both("seed-orders".into(), vec![line()])),
            share(asked::Done::Which(vec![line(), line()])),
            share(asked::Done::Waits(line())),
            share(not()),
            share(asked::Done::Gone),
            share(asked::Done::Ask(line(), "a b".into())),
            share(asked::Done::Person("pairing-0001".into(), words("a b"))),
            Outcome::Failed("synthetic".into()),
        ] {
            let mut t = sharing("ask seed-orders a   b\n");
            assert!(matches!(t.next().await, Some(Command::Share(_))));
            assert_eq!(t.ask_line.as_deref(), Some("a   b"));
            let what = format!("{outcome:?}");
            t.answer(outcome);
            assert_eq!(t.ask_line, None, "{what}");
        }

        // The words of another line.
        let mut t = sharing("ask pairing-0001 c   d\n");
        assert!(matches!(t.next().await, Some(Command::Share(_))));
        t.asked_done(asked::Done::Person("pairing-0001".into(), words("a b")));
        let Some(Command::Ask { message, .. }) = t.pending.pop_front() else {
            panic!("{}", printed(&t))
        };
        assert_eq!(message["parts"][0]["text"], "a b");
    }

    /// The words are those of `split_whitespace`, and the gaps are all that is between them.
    #[test]
    fn typed_words_are_split_as_before() {
        for line in [
            "ask sam 明日\u{3000}晴れ？",
            "  ask\tsam  a  ",
            "",
            "\u{3000}",
            "ask sam \u{85}x\u{a0}y",
        ] {
            let words: Vec<&str> = typed(line).iter().map(|t| t.word).collect();
            assert_eq!(
                words,
                line.split_whitespace().collect::<Vec<_>>(),
                "{line:?}"
            );
        }
        assert_eq!(text_of(&typed(" a \u{3000} b  c ")), "a \u{3000} b  c");
    }

    /// 0.1.x's `ask <peer> <type> <project> [minutes]` is told how to ask today, and its words
    /// are not sent. Anything that is not exactly that is a question.
    #[tokio::test]
    async fn the_old_form_of_ask_sends_nothing_and_says_the_new_one() {
        let typed = |line: String| terminal(Box::leak(line.into_boxed_str()));
        for (old, new) in [
            ("fact.lookup general", ""),
            ("fact.lookup general 60", ""),
            ("fact.lookup demo 10080", " --project demo --minutes 10080"),
            ("fact.lookup demo", " --project demo"),
            (
                "billing.question demo 30",
                " --type billing.question --project demo --minutes 30",
            ),
            ("activity.query general", " --type activity.query"),
        ] {
            // The question typed on the next line, as it was then, is not sent either.
            let mut t = typed(format!("ask pairing-0001 {old}\nWhen is it due?\n"));
            assert!(t.next().await.is_none(), "{old}: {}", printed(&t));
            let told = format!(
                "Nothing was sent. That is how ask was typed in an older version.\nType this \
                 line. Your inbox then asks for your question:\n  ask pairing-0001{new}\n"
            );
            assert!(printed(&t).contains(&told), "{old}: {}", printed(&t));
            assert!(printed(&t).contains("Not a command."), "{}", printed(&t));
            assert!(!printed(&t).contains("Your question ("), "{}", printed(&t));
            // The line that was shown works as it stands.
            let mut t = typed(format!("ask pairing-0001{new}\nWhen is it due?\n"));
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{new}: {}", printed(&t))
            };
            assert_eq!(message["parts"][0]["text"], "When is it due?");
            assert!(printed(&t).contains("Your question ("), "{}", printed(&t));
        }
        // What can't be carried over is named, not repeated, and no line is offered that
        // would ask in the usual project or for the usual time instead.
        let long = "x".repeat(129);
        for (old, correct) in [
            ("fact.lookup de\u{202e}mo", OLD_ASK_PROJECT),
            (&format!("billing.question {long} 30"), OLD_ASK_PROJECT),
            ("fact.lookup demo 0", OLD_ASK_MINUTES),
            ("fact.lookup demo 10081", OLD_ASK_MINUTES),
            ("fact.lookup demo 99999999999999999999", OLD_ASK_MINUTES),
            (&format!("fact.lookup {long} 0"), OLD_ASK_BOTH),
        ] {
            let mut t = typed(format!("ask pairing-0001 {old}\n"));
            assert!(t.next().await.is_none(), "{old}: {}", printed(&t));
            let told = format!(
                "Nothing was sent. That is how ask was typed in an older version.\n{correct}\n\
                 Today it is:  ask <contact> <question>\n  (options: --project <name>, "
            );
            let shown = printed(&t);
            assert!(shown.contains(&told), "{old}: {shown}");
            assert!(!shown.contains("  ask pairing-0001"), "{shown}");
            assert!(
                !shown.contains(&long) && !shown.contains("202e") && !shown.contains('\u{202e}')
            );
        }
        for question in [
            "fact.lookup",
            "fact.lookup general now",
            "fact.lookup general 30 minutes",
            "Fact.lookup general",
            "facts general",
            "general fact.lookup",
            "fact.lookup general \u{663}\u{660}",
            "\"fact.lookup general\"",
        ] {
            let mut t = typed(format!("ask pairing-0001 {question}\n"));
            let Some(Command::Ask { message, .. }) = t.next().await else {
                panic!("{question}: {}", printed(&t))
            };
            assert_eq!(message["parts"][0]["text"], question.trim_matches('"'));
        }
    }

    /// `edit` and `ask` take their text on a line of its own, and that line is used as
    /// it is: it is never read as a command.
    #[tokio::test]
    async fn text_for_edit_and_ask_is_taken_from_the_next_line() {
        let mut t = terminal(
            "held\nedit 1 1\nquit\nask pairing-0001 --type fact.lookup --project example-garden-app --minutes 30\nheld\n",
        );
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        let Some(Command::Edit { index, text, .. }) = t.next().await else {
            panic!()
        };
        assert_eq!((index, text.as_str()), (0, "quit"));
        let Some(Command::Ask {
            pairing_id,
            message,
        }) = t.next().await
        else {
            panic!()
        };
        assert_eq!(pairing_id, "pairing-0001");
        assert_eq!(message["parts"][0]["text"], "held");
        let meta = &message["metadata"][REQUEST_EXT];
        assert_eq!(meta["type"], "fact.lookup");
        assert_eq!(meta["project"], "example-garden-app");
        let at =
            |name: &str| OffsetDateTime::parse(meta[name].as_str().unwrap(), &Rfc3339).unwrap();
        assert_eq!(
            at("expiresAt") - at("createdAt"),
            time::Duration::minutes(30)
        );
        // The question itself is not printed back.
        assert!(!printed(&t).contains("\nheld\n"));
    }

    /// An owner's `ask` with a project over 128 bytes is refused before the question is
    /// asked, without repeating the name; one of exactly 128 bytes is asked.
    #[tokio::test]
    async fn an_ask_with_a_project_over_the_limit_is_refused() {
        let over = "é".repeat(64) + "x";
        let at_limit = "é".repeat(64);
        let input = format!(
            "ask pairing-0001 --type fact.lookup --project {over} --minutes 30\nask pairing-0001 --type fact.lookup --project {at_limit} --minutes 30\nq\n"
        );
        let mut t = terminal(Box::leak(input.into_boxed_str()));
        let Some(Command::Ask { message, .. }) = t.next().await else {
            panic!()
        };
        let printed = printed(&t);
        assert!(printed.contains("A project name is at most 128 bytes. Nothing was asked."));
        assert!(!printed.contains(&over));
        assert_eq!(
            printed
                .matches("Your question (one line), or Return to stop:")
                .count(),
            1
        );
        assert_eq!(
            message["metadata"][REQUEST_EXT]["project"],
            at_limit.as_str()
        );
    }

    /// An owner's question over the limit (spec 5.1) is not sent: it is refused in words,
    /// and one at the limit is sent as typed, with a role and wire times a peer accepts.
    #[tokio::test]
    async fn a_question_over_the_limit_is_not_sent() {
        let ask = "ask pairing-0001 --type fact.lookup --project example-garden-app --minutes 30";
        let over = "q".repeat(crate::envelope::MAX_TEXT_CHARS + 1);
        let at_limit = "é".repeat(crate::envelope::MAX_TEXT_CHARS);
        let input = format!("{ask}\n{over}\n{ask}\n{at_limit}\n");
        // The helper reads from a `&'static str`; this test owns its input for its life.
        let mut t = terminal(Box::leak(input.into_boxed_str()));
        let Some(Command::Ask { message, .. }) = t.next().await else {
            panic!()
        };
        assert!(printed(&t).contains("A question is at most 4000 characters. Nothing was sent."));
        assert_eq!(message["parts"][0]["text"], at_limit.as_str());
        assert_eq!(message["role"], "ROLE_USER");
        let meta = &message["metadata"][REQUEST_EXT];
        for name in ["createdAt", "expiresAt"] {
            assert!(
                crate::envelope::utc_time(meta[name].as_str().unwrap()).is_some(),
                "{name}"
            );
        }
    }

    /// An arriving reply is shown with its statements and where each comes from: the day
    /// alone at midnight UTC, the full time otherwise (as `review` shows it).
    #[tokio::test]
    async fn an_arriving_reply_is_shown_with_its_provenance() {
        let mut t = terminal("");
        t.arrived(Arrival {
            pairing_id: "pairing-0001".into(),
            in_reply_to: "req-q1".into(),
            task: Some(json!({
                "metadata": { REPLY_EXT: { "outcome": "answer" } },
                "artifacts": [{
                    "parts": [{ "text": "Seed order is due on 2030-03-01." }],
                    "metadata": { REPLY_EXT: { "provenance": [{
                        "source": "note:example-001", "project": "example-garden-app",
                        "recordedAt": "2030-02-10T09:00:00Z"
                    }]}}
                }]
            })),
        });
        let out = printed(&t);
        // A question this terminal knows nothing of is named by neither words nor ID.
        assert!(
            out.contains(
                "* pairing-0001 answered your question:\n   Seed order is due on 2030-03-01.\n   source note:example-001, dated 2030-02-10T09:00:00Z\n  This is pairing-0001's data. Agent Inbox has not checked it.\n"
            ),
            "{out}"
        );
    }

    /// v0.2.1: the owner's question in a notice is named by its words, or by its time
    /// (hh:mm) when its words are no longer kept; never by its request ID. Unsent and
    /// uncertain sends say what to do.
    #[tokio::test]
    async fn notices_name_a_question_by_its_words_or_its_time() {
        let mut t = named("ask ana When is the seed order due?\n", "ana");
        let Some(Command::Ask { message, .. }) = t.next().await else {
            panic!("{}", printed(&t))
        };
        let id = message["messageId"].as_str().unwrap().to_owned();
        t.answer(Outcome::Done);
        t.out.clear();
        // A receipt: by its words.
        t.arrived(Arrival {
            pairing_id: "pairing-0001".into(),
            in_reply_to: id.clone(),
            task: None,
        });
        // Its send turns uncertain: by its words, and what to do.
        Console::uncertain(&mut t, "pairing-0001", &id, "the relay did not answer");
        let out = printed(&t);
        assert_eq!(
            out,
            "* ana's inbox has received your question \"When is the seed order due?\".\n* You tried to ask ana \"When is the seed order due?\".\n  The relay did not confirm whether the question was sent.\n  Your inbox will not send it again by itself.\n  If you ask again, ana may get it twice.\n"
        );
        // Its words are forgotten now; an answer that still comes names it by its time.
        t.out.clear();
        t.arrived(Arrival {
            pairing_id: "pairing-0001".into(),
            in_reply_to: id.clone(),
            task: Some(json!({ "metadata": { REPLY_EXT: { "outcome": "no-facts" } } })),
        });
        let out = printed(&t);
        let rest = out
            .strip_prefix("* ana's inbox has no fact that answers your question of ")
            .unwrap_or_else(|| panic!("{out}"));
        let time = rest.trim_end_matches(".\n");
        assert!(
            time.len() == 5
                && time.as_bytes()[2] == b':'
                && time.replace(':', "").bytes().all(|b| b.is_ascii_digit()),
            "{out}"
        );
        assert!(!out.contains(&id) && !out.contains("req-"), "{out}");

        // Not sent: by its words, then "Ask again."; by its time once they are gone.
        let mut t = named("ask ana Is the shed open?\n", "ana");
        let Some(Command::Ask { message, .. }) = t.next().await else {
            panic!()
        };
        let id = message["messageId"].as_str().unwrap().to_owned();
        t.answer(Outcome::Done);
        t.out.clear();
        Console::unsent(&mut t, "pairing-0001", &id, "the pairing is not active");
        Console::unsent(&mut t, "pairing-0001", &id, "the pairing is not active.");
        let out = printed(&t);
        let (first, second) = out.split_once("  Ask again.\n").unwrap();
        assert_eq!(
            first,
            "* Your question to ana \"Is the shed open?\" was not sent: the pairing is not active.\n"
        );
        assert!(second.starts_with("* Your question of "), "{out}");
        assert!(
            second.ends_with(" to ana was not sent: the pairing is not active.\n  Ask again.\n"),
            "{out}"
        );
        // Neither words nor time: only who.
        let mut t = named("", "ana");
        Console::unsent(
            &mut t,
            "pairing-0001",
            "req-unknown",
            "the pairing is not active",
        );
        assert_eq!(
            printed(&t),
            "* Your question to ana was not sent: the pairing is not active.\n  Ask again.\n"
        );
    }

    /// v0.2.1: what became of a reply decided with approve or refuse, in words: who,
    /// and what they learn; no request ID.
    #[test]
    fn settled_replies_are_said_in_words() {
        let mut t = named("", "ana");
        let key = ItemKey::new("pairing-0001", "req-b1");
        for released in [
            Released::Sent,
            Released::Refused,
            Released::Held,
            Released::Uncertain,
            Released::Discarded,
        ] {
            if released == Released::Sent {
                t.changing = Some((key.clone(), Change::Approve));
                t.answer(Outcome::Decided);
                t.out.clear();
            }
            t.settled(&key, released);
        }
        assert_eq!(
            printed(&t),
            "* Your reply to ana was sent.\n* Your refusal of ana's question is recorded.\n  If it reaches ana, it will not say why.\n* The reply to ana is still waiting for you.\n* The reply to ana may have been sent: the relay did not confirm it.\n* A reply to ana\n  that did not have your yes at the time was dropped.\n  It was not sent.\n  Its time ran out, or your connection with ana has stopped.\n"
        );
    }

    /// v0.2.1, opening: named contacts by name; unnamed ones counted, with their pairing
    /// numbers and how to name them.
    #[test]
    fn the_opening_names_contacts_and_says_how_to_name_the_rest() {
        let peer = |id: &str, name: Option<&str>| Peer {
            projects: None,
            pairing_id: id.into(),
            name: name.map(Into::into),
            user_id: "@synthetic:relay.test".into(),
            state: "active",
            paired_on: None,
        };
        let opened = |peers: &[Peer]| {
            let mut t = terminal("");
            t.contacts_known = false;
            Console::names(&mut t, peers);
            printed(&t)
        };
        assert_eq!(
            opened(&[peer("pairing-0001", Some("ana"))]),
            "Your contacts: ana.\n"
        );
        assert_eq!(
            opened(&[peer("pairing-0001", Some("ana")), peer("pairing-0002", None)]),
            "Your contacts: ana, and 1 with no name yet (pairing-0002;\n  name it:  rename pairing-0002 <name>).\n"
        );
        assert_eq!(
            opened(&[peer("pairing-0002", None)]),
            "Your contacts: 1 with no name yet (pairing-0002;\n  name it:  rename pairing-0002 <name>).\n"
        );
        assert_eq!(
            opened(&[
                peer("pairing-0001", Some("ana")),
                peer("pairing-0002", None),
                peer("pairing-0003", None)
            ]),
            "Your contacts: ana, and 2 with no name yet (pairing-0002, pairing-0003;\n  name each:  rename pairing-0002 <name>).\n"
        );
    }

    /// A writer that fails, as a closed or broken terminal would.
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("broken"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("broken"))
        }
    }

    /// A terminal that takes everything until a line containing `marker` is written, and
    /// fails from then on: that line, its flush and everything after it.
    struct BreaksAt {
        marker: &'static str,
        taken: Vec<u8>,
        broken: bool,
    }
    impl Write for BreaksAt {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.broken {
                return Err(std::io::Error::other("broken"));
            }
            self.taken.extend_from_slice(buf);
            if String::from_utf8_lossy(&self.taken).contains(self.marker) {
                self.broken = true;
                return Err(std::io::Error::other("broken"));
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if self.broken {
                return Err(std::io::Error::other("broken"));
            }
            Ok(())
        }
    }

    /// A synthetic invite's file, for the question after its code.
    fn invite_file() -> Vec<u8> {
        serde_json::to_vec(&json!({
            "aip": "0.1",
            "kind": "invite",
            "inviteId": "0123456789abcdef0123456789abcdef",
            "inviter": {
                "userId": "@sam:relay.test",
                "deviceId": "AGENTINBOX",
                "masterKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "deviceKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            },
            "expiresAt": "2026-12-11T16:18:08Z",
        }))
        .unwrap()
    }

    /// The same for the inviter's side.
    fn acceptance_file() -> Vec<u8> {
        serde_json::to_vec(&json!({
            "aip": "0.1",
            "kind": "acceptance",
            "inviteId": "0123456789abcdef0123456789abcdef",
            "invitee": {
                "userId": "@ana:relay.test",
                "deviceId": "AGENTINBOX",
                "masterKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "deviceKey": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            },
            "roomId": "!synthetic:relay.test",
        }))
        .unwrap()
    }

    /// A terminal of this test's own, read a byte at a time as the program reads the
    /// owner's: what is typed waits on it until it is read or discarded.
    type OwnTerminal<W> = Terminal<tokio::io::BufReader<tokio::fs::File>, W>;
    fn own_terminal<W: Write>(out: W) -> (std::fs::File, OwnTerminal<W>) {
        use std::os::fd::{AsRawFd, FromRawFd};
        let (mut main, mut side) = (-1, -1);
        // SAFETY: openpty writes two descriptors, which are owned here from then on.
        let (main, side) = unsafe {
            let made = libc::openpty(
                &mut main,
                &mut side,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert_eq!(made, 0);
            (
                std::fs::File::from_raw_fd(main),
                std::fs::File::from_raw_fd(side),
            )
        };
        let fd = side.as_raw_fd();
        let input = tokio::io::BufReader::with_capacity(1, tokio::fs::File::from_std(side));
        let mut t = Terminal::new(input, out).with_paste_terminal(fd);
        // `ana` is already a contact.
        t.contacts = named("", "ana").contacts.clone();
        (main, t)
    }

    /// What the session does next, once it has said `until` and then waited a moment for
    /// more; `None` if it still waits for a line. Bounded, however busy the machine is.
    async fn after_saying(
        t: &mut OwnTerminal<Shared>,
        out: &Shared,
        until: &str,
    ) -> Option<Option<Command>> {
        let moment = std::time::Duration::from_millis(200);
        for _ in 0..100 {
            let said = out.text().contains(until);
            if let Ok(got) = tokio::time::timeout(moment, t.next()).await {
                return Some(got);
            }
            if said {
                return None;
            }
        }
        panic!("never said {until:?}: {}", out.text());
    }

    const NAME_NEEDED: &str =
        "A name is needed. Type a short name without spaces, or /cancel to stop.\n";
    const NAME_ANOTHER: &str = "\nType another short name without spaces, or /cancel to stop.\n";

    /// The question for a contact's name, on both sides: whatever was typed before it (or
    /// before it is asked again) was written in full is neither the name nor a command. The
    /// block is kept for a name typed after it, words such as `quit` included; `/cancel` and
    /// a line that Return did not end do nothing with it.
    #[tokio::test]
    async fn a_contacts_name_is_only_what_is_typed_after_its_question() {
        use crate::pairfile::Kind;
        let set = tokio::task::LocalSet::new();
        let mut cases = Vec::new();
        for kind in [Kind::Invite, Kind::Acceptance] {
            for (first, again) in [
                ("", ""),
                ("\nquit\n", NAME_NEEDED),
                ("  \nqui", NAME_NEEDED),
                ("Sam\nquit\n", NAME_ANOTHER),
                ("ana\nquit\n", NAME_ANOTHER),
            ] {
                for (typed, name) in [
                    ("sam\n", Some("sam")),
                    ("quit\n", Some("quit")),
                    ("stop\n", Some("stop")),
                    ("cancel\n", Some("cancel")),
                    ("/cancel\n", None),
                    (" /cancel \n", None),
                    // Ctrl-D ends the input before Return ends the line.
                    ("sam\u{4}\u{4}", None),
                ] {
                    cases.push(set.spawn_local(one_name_question(kind, first, again, typed, name)));
                }
            }
        }
        set.run_until(async {
            for case in cases {
                // A case that failed fails the test.
                case.await.unwrap();
            }
        })
        .await;
    }

    async fn one_name_question(
        kind: crate::pairfile::Kind,
        first: &'static str,
        again: &'static str,
        typed: &'static str,
        name: Option<&'static str>,
    ) {
        use crate::pairfile::Kind;
        const NOTHING: &str = "Nothing was done with this block.\n";
        let case = format!("{kind:?} {first:?} {typed:?}");
        let file = match kind {
            Kind::Invite => invite_file(),
            Kind::Acceptance => acceptance_file(),
        };
        let out = Shared::default();
        let (mut keys, mut t) = own_terminal(out.clone());
        // Typed before the first question: waiting when it is asked.
        keys.write_all(b"quit\nqui").unwrap();
        t.answered(kind, file.clone(), Ok("y".into()));
        keys.write_all(first.as_bytes()).unwrap();
        let early = after_saying(&mut t, &out, again).await;
        assert!(early.is_none(), "{case}: {}", out.text());
        assert!(
            matches!(&t.waiting, Some(Waiting::PairName { bytes, .. }) if *bytes == file),
            "{case}: the block was not kept"
        );
        keys.write_all(typed.as_bytes()).unwrap();
        let until = if name.is_none() {
            NOTHING
        } else {
            "never said"
        };
        let got = match after_saying(&mut t, &out, until).await {
            Some(Some(Command::Accept(_, got))) if kind == Kind::Invite => Some(got),
            Some(Some(Command::Confirm(_, got))) if kind == Kind::Acceptance => Some(got),
            Some(Some(_)) => panic!("{case}: another command: {}", out.text()),
            Some(None) | None => None,
        };
        assert_eq!(got.as_deref(), name, "{case}: {}", out.text());
        assert!(t.waiting.is_none(), "{case}");
        assert_eq!(out.text().contains(NOTHING), name.is_none(), "{case}");
    }

    /// The name question that did not reach the terminal in full takes no name, the first
    /// time and each way of asking again; what was typed goes with it.
    #[tokio::test]
    async fn a_name_question_that_was_not_shown_takes_no_name() {
        for (marker, typed) in [
            ("/cancel to stop:", None),
            ("A name is needed", Some("\npeers\n")),
            ("Type another", Some("Sam\npeers\n")),
        ] {
            let out = BreaksAt {
                marker,
                taken: Vec::new(),
                broken: false,
            };
            let (mut keys, mut t) = own_terminal(out);
            if typed.is_none() {
                keys.write_all(b"peers\n").unwrap();
            }
            t.answered(crate::pairfile::Kind::Invite, invite_file(), Ok("y".into()));
            keys.write_all(typed.unwrap_or_default().as_bytes())
                .unwrap();
            let got = tokio::time::timeout(std::time::Duration::from_secs(1), t.next()).await;
            assert!(got.is_err(), "{marker}: something was taken");
            assert!(t.waiting.is_none(), "{marker}");
        }
    }

    /// A session opened by the installer's setup: what waited on the terminal before its first
    /// prompt is no command, what is typed after it is. Without that promise it is one, as
    /// before (the control).
    #[tokio::test]
    async fn only_what_follows_the_first_prompt_is_the_first_command() {
        for fresh in [true, false] {
            let out = Shared::default();
            let (mut keys, mut t) = own_terminal(out.clone());
            if fresh {
                t = t.with_fresh_first_command();
            }
            // A whole line, and one without its Return. (`quit` first asks what waits.)
            keys.write_all(b"quit\nqui").unwrap();
            let early = after_saying(&mut t, &out, PROMPT).await;
            if !fresh {
                assert!(matches!(early, Some(Some(Command::Summary))), "the control");
                continue;
            }
            assert!(
                early.is_none(),
                "something typed before the prompt was taken"
            );
            assert_eq!(out.text(), PROMPT);
            keys.write_all(b"quit\n").unwrap();
            let got = tokio::time::timeout(std::time::Duration::from_secs(20), t.next()).await;
            assert!(matches!(got, Ok(Some(Command::Summary))));
        }
    }

    /// If the first prompt cannot be shown, or what waits cannot be discarded, or there is no
    /// terminal, no command is taken and the session ends.
    #[tokio::test]
    async fn a_first_prompt_that_cannot_be_made_fresh_ends_the_session() {
        use std::os::fd::AsRawFd;
        let not_a_terminal = std::fs::File::open("/dev/null").unwrap();
        for fd in [Some(not_a_terminal.as_raw_fd()), None] {
            let mut t = terminal("peers\npeers\n").with_fresh_first_command();
            t.prompt = true;
            t.paste_terminal = fd;
            assert!(t.next().await.is_none());
            assert!(t.next().await.is_none(), "it stays ended");
            assert!(
                printed(&t).contains("no command was run"),
                "{}",
                printed(&t)
            );
        }
        let (mut keys, t) = own_terminal(Broken);
        let mut t = t.with_fresh_first_command();
        keys.write_all(b"quit\n").unwrap();
        assert!(t.next().await.is_none());
    }

    /// If what waits on the terminal cannot be discarded, the pairing is dropped and the
    /// session ends: the waiting text is neither a name nor a command.
    #[tokio::test]
    async fn a_name_question_whose_input_cannot_be_cleared_ends_the_session() {
        use std::os::fd::AsRawFd;
        let not_a_terminal = std::fs::File::open("/dev/null").unwrap();
        for fd in [Some(not_a_terminal.as_raw_fd()), None] {
            let mut t = terminal("sam\npeers\n");
            t.paste_terminal = fd;
            t.answered(crate::pairfile::Kind::Invite, invite_file(), Ok("y".into()));
            assert!(t.waiting.is_none());
            assert!(t.next().await.is_none());
            assert!(printed(&t).contains("Nothing was done with this block"));
        }
    }

    /// Consent is to what was shown: `approve` or `refuse` of a revision is accepted
    /// only after that exact revision of that reply was shown in full. Listed but not
    /// shown: refused. Shown, then edited: the new revision is not shown yet, refused.
    /// Shown again: accepted. A display that could not be written does not count.
    #[tokio::test]
    async fn only_a_revision_that_was_shown_can_be_decided() {
        let mut t = terminal("held\napprove 1 7\nrefuse 1 7\nshow 1\nedit 1 1\nnew text\napprove 1 8\nshow 1\napprove 1 8\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        // Listed only: neither decision goes through; the next command is `show`.
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        assert!(printed(&t).contains("Show it first"));
        t.answer(Outcome::Review(Box::new(review())));
        // Shown at 7, then edited: the edit goes through, approving 8 unseen does not.
        assert!(matches!(t.next().await, Some(Command::Edit { .. })));
        t.answer(Outcome::Edited { revision: 8 });
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        let mut eight = review();
        eight.revision = 8;
        t.answer(Outcome::Review(Box::new(eight)));
        assert!(matches!(
            t.next().await,
            Some(Command::Approve { revision: 8, .. })
        ));
        assert!(t.next().await.is_none());

        // A display that failed to reach the terminal is no receipt.
        let mut broken = Terminal::new("approve 1 7\n".as_bytes(), Broken);
        broken.answer(Outcome::Summary(vec![summary("req-b1")]));
        broken.answer(Outcome::Review(Box::new(review())));
        assert!(
            broken.next().await.is_none(),
            "approved after a failed display"
        );
    }

    /// `approve <n>` without a revision: it names the one revision shown in full and asks;
    /// `y` or `yes` decides exactly that (Decision 002, section 4). The hint after `show`
    /// gives the real listing number, never a placeholder.
    #[tokio::test]
    async fn approve_without_a_revision_confirms_the_one_shown() {
        let mut t = terminal("held\nshow 1\napprove 1\ny\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(printed(&t).contains("To send exactly this, type: approve 1\n"));
        assert!(!printed(&t).contains('<'), "{}", printed(&t));
        let Some(Command::Approve { key, revision }) = t.next().await else {
            panic!("not approved: {}", printed(&t));
        };
        assert_eq!((key, revision), (ItemKey::new("pairing-0001", "req-b1"), 7));
        assert!(printed(&t)
            .contains("Approve reply 1, revision 7, as shown above?\n[y = yes / Return = no]"));
        assert!(t.next().await.is_none());

        // The same for refuse.
        let mut t = terminal("held\nshow 1\nrefuse 1\nyes\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(matches!(
            t.next().await,
            Some(Command::Decline { revision: 7, .. })
        ));
        assert!(printed(&t)
            .contains("Refuse reply 1, revision 7, as shown above?\n[y = yes / Return = no]"));
    }

    /// Anything but `y` or `yes` decides nothing: `n`, an empty line, another command,
    /// and the end of input. Listed but not shown: no question is asked.
    #[tokio::test]
    async fn approve_without_a_revision_decides_nothing_without_a_yes() {
        for answer in ["n\n", "\n", "Y es\n", "held\n", ""] {
            let input: &'static str =
                Box::leak(format!("held\nshow 1\napprove 1\n{answer}").into_boxed_str());
            let mut t = terminal(input);
            assert!(matches!(t.next().await, Some(Command::Summary)));
            t.answer(Outcome::Summary(vec![summary("req-b1")]));
            assert!(matches!(t.next().await, Some(Command::Review(_))));
            t.answer(Outcome::Review(Box::new(review())));
            let got = t.next().await;
            assert!(
                !matches!(got, Some(Command::Approve { .. } | Command::Decline { .. })),
                "{answer:?}: decided"
            );
        }
        let mut t = terminal("held\napprove 1\ny\n");
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(t.next().await.is_none());
        assert!(printed(&t).contains("Show it first: show 1"));
        assert!(!printed(&t).contains("[y = yes / Return = no]"));
    }

    /// The question captures the reply itself, not its listing number: a new listing
    /// before the yes does not change what is decided. A reply that is settled meanwhile
    /// (its shown record forgotten) is not decided.
    #[tokio::test]
    async fn approve_without_a_revision_decides_what_was_asked_about() {
        use tokio::io::AsyncWriteExt;
        let quiet = std::time::Duration::from_millis(200);
        let (mut t, mut owner, _) = two_inputs("");
        owner
            .write_all(
                b"held
show 1
approve 1
",
            )
            .await
            .unwrap();
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(tokio::time::timeout(quiet, t.next()).await.is_err());
        assert!(String::from_utf8_lossy(&t.out).contains("[y = yes / Return = no]"));
        // Between the prompt and the yes, a new listing puts another reply first.
        t.answer(Outcome::Summary(vec![summary("req-b2"), summary("req-b1")]));
        owner
            .write_all(
                b"y
",
            )
            .await
            .unwrap();
        let Some(Command::Approve { key, revision: 7 }) = t.next().await else {
            panic!("not approved: {}", String::from_utf8_lossy(&t.out));
        };
        assert_eq!(key.request_id, "req-b1", "decided another reply");

        // Settled between the prompt and the yes: nothing is decided.
        let (mut t, mut owner, _) = two_inputs("");
        owner
            .write_all(
                b"held
show 1
approve 1
",
            )
            .await
            .unwrap();
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(tokio::time::timeout(quiet, t.next()).await.is_err());
        t.settled(&ItemKey::new("pairing-0001", "req-b1"), Released::Discarded);
        owner
            .write_all(
                b"y
",
            )
            .await
            .unwrap();
        let got = tokio::time::timeout(quiet, t.next()).await;
        assert!(
            !matches!(got, Ok(Some(Command::Approve { .. }))),
            "decided a settled reply"
        );
        assert!(String::from_utf8_lossy(&t.out)
            .contains("It changed since it was shown. Nothing was decided. Show it again: show 1"));
    }

    /// A question that did not reach the owner's terminal cannot be answered, and a `y`
    /// on standard input (the machine channel) never answers one.
    #[tokio::test]
    async fn approve_without_a_revision_is_answered_on_the_terminal_only() {
        let mut broken = Terminal::new("approve 1\ny\n".as_bytes(), Broken);
        broken.answer(Outcome::Summary(vec![summary("req-b1")]));
        let mut seen = review();
        seen.revision = 7;
        // A display that reached nowhere records nothing, so nothing can be asked.
        broken.answer(Outcome::Review(Box::new(seen)));
        assert!(broken.next().await.is_none(), "decided without a prompt");

        // The full display reached the terminal, but the question did not: the owner's
        // `y` decides nothing.
        let mut t = Terminal::new(
            "held\nshow 1\napprove 1\ny\n".as_bytes(),
            BreaksAt {
                marker: "[y = yes / Return = no]",
                taken: Vec::new(),
                broken: false,
            },
        );
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        assert!(
            t.shown
                .contains_key(&(ItemKey::new("pairing-0001", "req-b1"), 7)),
            "the display did not count"
        );
        assert!(
            !matches!(t.next().await, Some(Command::Approve { .. })),
            "decided after a question that did not reach the terminal"
        );
        assert!(t.out.broken, "the question was never written");

        use tokio::io::AsyncWriteExt;
        let (mut t, mut owner, answers) = two_inputs("y\nyes\n");
        owner.write_all(b"held\nshow 1\napprove 1\n").await.unwrap();
        assert!(matches!(t.next().await, Some(Command::Summary)));
        t.answer(Outcome::Summary(vec![summary("req-b1")]));
        assert!(matches!(t.next().await, Some(Command::Review(_))));
        t.answer(Outcome::Review(Box::new(review())));
        let waited = tokio::time::timeout(std::time::Duration::from_millis(300), t.next()).await;
        assert!(waited.is_err(), "the machine channel answered");
        assert!(answers.text().contains("Refused on standard input"));
        owner.write_all(b"y\n").await.unwrap();
        assert!(matches!(
            t.next().await,
            Some(Command::Approve { revision: 7, .. })
        ));
    }

    /// What a peer supplied is shown as inert text: terminal control sequences, other
    /// control characters and bidirectional overrides reach the screen escaped, in an
    /// arriving reply, in a held reply shown for approval and in a listing.
    #[tokio::test]
    async fn peer_text_cannot_control_the_terminal() {
        let hostile = "red\u{1b}[31m bell\u{7} line\nbreak flip\u{202e}txt";
        let mut t = terminal("");
        t.arrived(Arrival {
            pairing_id: "pairing-0001".into(),
            in_reply_to: "req-q1\u{1b}]0;title\u{7}".into(),
            task: Some(json!({
                "metadata": { REPLY_EXT: { "outcome": "answer\u{1b}[2J" } },
                "artifacts": [{
                    "parts": [{ "text": hostile }],
                    "metadata": { REPLY_EXT: { "provenance": [{
                        "source": hostile, "project": "p", "recordedAt": "t"
                    }]}}
                }]
            })),
        });
        let mut shown = review();
        shown.statements = vec![hostile.into()];
        shown.project = hostile.into();
        t.answer(Outcome::Review(Box::new(shown)));
        let mut listed = summary("req-b1");
        listed.project = hostile.into();
        t.answer(Outcome::Summary(vec![listed]));
        let out = printed(&t);
        for control in ['\u{1b}', '\u{7}', '\u{202e}'] {
            assert!(!out.contains(control), "{control:?} reached the screen");
        }
        assert!(!out.contains("line\nbreak"), "a peer started a new line");
        assert!(
            out.contains("\\u{1b}") && out.contains("\\u{202e}"),
            "{out}"
        );
    }

    /// The inert form is unambiguous: a real line break and the literal text `\u{a}`
    /// look different, because a literal backslash is shown doubled. The Arabic letter
    /// mark (U+061C) is escaped like the other bidirectional controls. A peer's user ID
    /// in the list of pairings and the text of a failure are inert as well.
    #[tokio::test]
    async fn inert_text_is_unambiguous_on_every_path() {
        let real = "line\nbreak";
        let literal = "line\\u{a}break";
        assert_ne!(
            inert(real),
            inert(literal),
            "{} == {}",
            inert(real),
            inert(literal)
        );
        assert!(!inert("mark\u{61c}here").contains('\u{61c}'));
        let mut t = terminal("");
        t.answer(Outcome::Peers(vec![crate::owner::Peer {
            projects: None,
            pairing_id: "pairing-0001".into(),
            name: None,
            user_id: "@x\u{1b}[2J:relay.test".into(),
            state: "active",
            paired_on: None,
        }]));
        t.answer(Outcome::Failed("bad\u{1b}]0;x\u{7}".into()));
        let out = printed(&t);
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
    }

    /// The same person shares a project of one name both ways: each line that is offered then,
    /// typed as it stands, is a command for exactly one of the two.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn each_offered_stop_line_means_one_direction() {
        use crate::share::{acts, attempt, using};
        let row = acts::Row {
            project: "payments-api".into(),
            folder: "/synthetic".into(),
            whom: "sam".into(),
            until: OffsetDateTime::UNIX_EPOCH,
            link: acts::LinkState::Connected,
            revision: String::new(),
            ended: None,
            lost: None,
            link_id: None,
            waiting: 0,
            cut: 0,
            leaves: false,
            saved: 0,
        };
        let line = attempt::Line {
            id: "0".repeat(32),
            project: "payments-api".into(),
            theirs: "payments-api".into(),
            from: "sam".into(),
            name: "sam".into(),
            owner: "@sam:relay.example.org".into(),
            digits: None,
            connected: true,
            linked: true,
            asks: false,
            question_until: None,
            unsent: false,
            unreached: false,
            leaving: None,
            until: None,
            open: 0,
            today: 0,
        };
        let text = using::which(&[row], &[line]);
        let offered = text.lines().filter(|l| l.starts_with("  stop "));
        let typed = ["stop payments-api with sam", "stop payments-api from sam"];
        for (offered, typed) in offered.clone().zip(typed) {
            assert!(offered.trim().starts_with(&format!("{typed}  ")), "{text}");
        }
        assert_eq!(offered.count(), 2);
        let mut t = terminal("stop payments-api with sam\nstop payments-api from sam\n");
        t.share_from = Some((
            std::path::PathBuf::new(),
            crate::relay::Origin::parse("https://relay.example.org").unwrap(),
        ));
        let Some(Command::Share(act)) = t.next().await else {
            panic!("no command");
        };
        assert!(matches!(*act, acts::Act::StopWith { whom, .. } if whom == "sam"));
        let Some(Command::Share(act)) = t.next().await else {
            panic!("no command");
        };
        let from =
            matches!(*act, acts::Act::Mine(attempt::Act::Stop { name, .. }) if name == "sam");
        assert!(from);
    }

    /// A malformed relay-password variable does not stand in the way of a valid
    /// injected store passphrase (the local start-up needs only that); it is refused,
    /// by name, when the password is asked for.
    #[test]
    fn a_malformed_password_variable_does_not_block_the_passphrase() {
        let mut secrets = EnvOrTerminal {
            injected: [
                (
                    Secret::StorePassphrase,
                    Some(Ok("synthetic-passphrase".into())),
                ),
                (
                    Secret::AccountPassword,
                    Some(Err(Failure::secret(format!(
                        "{} is set but is not valid text",
                        ACCOUNT_PASSWORD
                    )))),
                ),
                (Secret::RegistrationToken, None),
            ],
            non_interactive: false,
        };
        assert_eq!(
            secrets.get(Secret::StorePassphrase).unwrap(),
            "synthetic-passphrase"
        );
        let Failure(why, ..) = secrets.get(Secret::AccountPassword).unwrap_err();
        assert!(
            why.contains(ACCOUNT_PASSWORD) && !why.contains("synthetic"),
            "{why}"
        );
    }

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    /// The owner's message on ending a grant says an answer being written is in progress,
    /// never that it was handed off; a final report says nothing of it.
    #[test]
    fn the_grant_end_message_tells_writes_in_progress_as_such() {
        let end = GrantEnd {
            grant: "g-1".into(),
            peer: "pairing-0001".into(),
            queued: 0,
            latest: None,
            uncertain: 0,
            pending: 0,
            handing: 1,
        };
        let line = grant_end_line(&end, "ana");
        assert!(
            line.contains("1 answer(s) from ana were already being written"),
            "{line}"
        );
        assert!(!line.contains("handed off"), "{line}");
        let report = GrantEnd {
            handing: 0,
            ..end.clone()
        };
        assert!(!grant_end_line(&report, "ana").contains("being written"));
        // v0.2.1: questions still queued name the contact, and how to stop them.
        let queued = GrantEnd {
            queued: 2,
            latest: Some(OffsetDateTime::UNIX_EPOCH),
            handing: 0,
            ..end
        };
        let line = grant_end_line(&queued, "ana");
        assert!(
            line.contains("queued for ana and may still be delivered until 1970-01-01T00:00:00Z; revoke ana to stop them."),
            "{line}"
        );
        assert!(
            !line.contains("pairing-0001") && !line.contains("peer"),
            "{line}"
        );
    }

    /// The bridge takes its socket and the expected owner UID, and nothing else: no
    /// owner directory, no secret.
    #[test]
    fn the_bridge_takes_no_directory_and_no_secret() {
        assert_eq!(
            parse_bridge(&args("--socket /run/x/inbox.sock --owner-uid 1000")).unwrap(),
            (PathBuf::from("/run/x/inbox.sock"), 1000)
        );
        for refused in [
            "--socket s --owner-uid 1000 --dir a",
            "--socket s --owner-uid 1000 --passphrase=SYNTHETIC-SECRET",
            "--socket s",
            "--owner-uid 1000",
            "--socket s --owner-uid root",
        ] {
            let Err(Failure(why, ..)) = parse_bridge(&args(refused)) else {
                panic!("{refused} was accepted");
            };
            assert!(!why.contains("SYNTHETIC-SECRET"), "{why}");
        }
    }

    /// The command line has no place for a secret: unknown options are refused, and
    /// the refusal does not repeat a value given with one.
    /// A missing value never takes the next option as data: `--dir --json ...` and
    /// `--dir --non-interactive ...` are refused (not a directory named "--json"), for
    /// every valued option, and the requested mode is read by the same rule.
    #[test]
    fn a_missing_value_never_takes_an_option() {
        for line in [
            "--dir --non-interactive init --relay http://127.0.0.1:9 --user synthetic",
            "--dir --json init --relay http://127.0.0.1:9 --user synthetic",
            "--dir a init --relay --json --user synthetic",
            "--dir a init --relay http://127.0.0.1:9 --user --non-interactive",
            "--dir a pair invite --minutes --json",
            "--dir a run --agent-endpoint --json",
        ] {
            let Failure(message, exit, ..) = parse(&args(line)).unwrap_err();
            assert_eq!(exit, Exit::Refused, "{line}");
            assert!(message.contains("needs a value"), "{line}: {message}");
        }
        // The mode main prints a failure in follows the same rule.
        assert!(requested_mode(&args("--dir --json init")).json);
        assert!(requested_mode(&args("--dir --non-interactive init")).non_interactive);
        assert!(!requested_mode(&args("--dir a init")).json);
        // A directory that starts with dashes is still possible, written as a path.
        assert_eq!(
            parse(&args("--dir ./--json run"))
                .map(|(d, _, _)| d)
                .unwrap(),
            PathBuf::from("./--json")
        );
    }

    #[test]
    fn the_command_line_takes_no_secrets() {
        assert_eq!(
            parse(&args("--dir a run")).map(|(d, i, _)| (d, i)).unwrap(),
            (
                PathBuf::from("a"),
                Invocation::Run {
                    agent_endpoint: None,
                    agent: false,
                }
            )
        );
        // run --agent, and connect (Decision 003).
        assert_eq!(
            parse(&args("--dir a run --agent")).unwrap().1,
            Invocation::Run {
                agent_endpoint: None,
                agent: true
            }
        );
        let e = parse(&args("--dir a run --agent --agent-endpoint e")).unwrap_err();
        assert_eq!(e.0, "give --agent or --agent-endpoint, not both");
        assert_eq!(
            parse(&args("--dir a connect claude")).unwrap().1,
            Invocation::Connect {
                harness: "claude".into(),
                user_wide: false
            }
        );
        assert_eq!(
            parse(&args("--dir a connect codex --user-wide")).unwrap().1,
            Invocation::Connect {
                harness: "codex".into(),
                user_wide: true
            }
        );
        for bad in [
            "--dir a connect",
            "--dir a connect gemini",
            "connect claude",
            "--dir a connect claude extra",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        assert!(parse(&args("--dir a run --user-wide")).is_err());
        assert!(parse(&args("--dir a --json connect claude")).is_err());
        assert_eq!(
            parse(&args("--dir a pair invite --minutes 5")).unwrap().1,
            Invocation::PairInvite {
                minutes: 5,
                out: None,
                text: false
            }
        );
        // --text (Decision 011, A): a person's, at a terminal, and instead of a file.
        assert!(matches!(
            parse(&args("--dir a pair invite --text")).unwrap().1,
            Invocation::PairInvite { text: true, .. }
        ));
        for refused in [
            "--dir a --json pair invite --text",
            "--dir a --non-interactive pair accept --text --trust-channel",
            "--dir a pair invite --text --out x.aip",
            "--dir a pair accept --text invite.aip",
            "--dir a pair accept --text --out a.aip",
            "--dir a pair confirm --text acceptance.aip",
        ] {
            assert!(parse(&args(refused)).is_err(), "{refused}");
        }
        assert!(matches!(
            parse(&args("--dir a init --relay http://127.0.0.1:1 --user bob")).unwrap().1,
            Invocation::Init { device, .. } if device == "AGENTINBOX"
        ));
        for line in [
            "--dir a run --passphrase=synthetic-value",
            "--dir a --password synthetic-value run",
            "--dir a run -p",
        ] {
            let Failure(message, ..) = parse(&args(line)).unwrap_err();
            assert!(
                message.contains("secrets are never given as options"),
                "{line}"
            );
            assert!(!message.contains("synthetic-value"), "{line}");
        }
        assert!(parse(&args("run")).is_err(), "no directory");
        assert!(parse(&args("--dir a run --minutes 5")).is_err());
    }

    /// A stand-in relay on a loopback port that answers one request with `body` (200),
    /// after reading its head and body; returns its base address.
    fn one_answer_relay(body: serde_json::Value) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut byte = [0u8; 1];
            while !seen.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                seen.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&seen).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or(0);
            let mut rest = vec![0u8; length];
            let _ = stream.read_exact(&mut rest);
            let text = body.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",
                text.len()
            );
        });
        format!("http://127.0.0.1:{port}")
    }

    /// A stand-in relay that answers each request in turn with the next (status, body),
    /// closes every connection after its answer, and stops answering when the list ends
    /// (the next request gets a dropped connection). Status 0 reads the request and closes
    /// the connection without an answer. It records each request as
    /// "METHOD path body". In an answer, `{{device}}` stands for the device ID that the
    /// latest request with one asked for (a login names its device).
    fn scripted_relay(
        answers: Vec<(u16, serde_json::Value)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut device = String::new();
            for (status, body) in answers {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let length: usize = text
                    .to_lowercase()
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(str::to_owned))
                    .and_then(|n| n.trim().parse().ok())
                    .unwrap_or(0);
                let mut rest = vec![0u8; length];
                let _ = stream.read_exact(&mut rest);
                let line = text.lines().next().unwrap_or_default().to_owned();
                let mut parts = line.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                log.lock().unwrap().push(format!(
                    "{method} {path} {}",
                    String::from_utf8_lossy(&rest)
                ));
                if let Some(asked) = serde_json::from_slice::<serde_json::Value>(&rest)
                    .ok()
                    .and_then(|v| v["device_id"].as_str().map(str::to_owned))
                {
                    device = asked;
                }
                if status == 0 {
                    continue;
                }
                let reply = body.to_string().replace("{{device}}", &device);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    /// #214: a folder that already holds keys, or the state that goes with them, is no
    /// place for a new inbox, and `init` says so before it reads a secret or asks the
    /// relay anything, so that no account is registered for an inbox that cannot be made.
    /// A folder that was only claimed before (its lock and an empty `crypto/`, which is
    /// what an `init` leaves that stopped before its keys were made) is not refused: it
    /// goes on to its secrets and to the relay (control, which also shows that the
    /// stand-in relay records what reaches it).
    #[cfg(unix)]
    #[tokio::test]
    async fn init_refuses_a_folder_with_keys_or_state_before_asking_anything() {
        struct NotAsked;
        impl Secrets for NotAsked {
            fn get(&mut self, secret: Secret) -> Result<String, Failure> {
                panic!("{secret:?} was asked for");
            }
        }
        struct Both;
        impl Secrets for Both {
            fn get(&mut self, secret: Secret) -> Result<String, Failure> {
                Ok(match secret {
                    Secret::StorePassphrase => "synthetic passphrase".to_owned(),
                    Secret::AccountPassword => "synthetic-password".to_owned(),
                    Secret::RegistrationToken => panic!("no invitation is asked for here"),
                })
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("init-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // A folder as a first `init` leaves it when it stops before its keys are made. It is
        // made by hand, so that each folder's lock is taken once only in this test, by the
        // `init` under test: never a second time on a file that a child process started
        // by another test could still hold open.
        let claimed = |name: &str| {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            let dir = root.join(name);
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir.join("crypto"))
                .unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dir.join("agent.lock"))
                .unwrap();
            dir
        };
        let answers = || vec![(200, json!({})), (200, json!({}))];

        // Every file under a folder, with its bytes.
        fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
            let mut all = Vec::new();
            let mut stack = vec![dir.to_owned()];
            while let Some(folder) = stack.pop() {
                for entry in std::fs::read_dir(&folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        let bytes = std::fs::read(&path).unwrap();
                        all.push((path, bytes));
                    }
                }
            }
            all.sort();
            all
        }

        // Keys and no state file; a state file and no keys.
        let with_keys = claimed("keys");
        std::fs::write(with_keys.join("crypto/synthetic.sqlite3"), b"synthetic").unwrap();
        let with_state = claimed("state");
        std::fs::write(with_state.join("state.json"), b"{}").unwrap();
        for dir in [&with_keys, &with_state] {
            let before = files(dir);
            let (relay, seen) = scripted_relay(answers());
            let Failure(why, exit, code) = init(dir, &relay, "someone", "DEVICE", &mut NotAsked)
                .await
                .expect_err("an inbox was made over keys or state");
            assert!(why.contains("already holds keys or state"), "{why}");
            assert!(why.contains("use a new, empty folder"), "{why}");
            assert!(why.ends_with("nothing was asked of the relay"), "{why}");
            assert_eq!(exit, Exit::Refused);
            assert_eq!(code, "other");
            assert!(
                seen.lock().unwrap().is_empty(),
                "the relay was asked: {:?}",
                seen.lock().unwrap()
            );
            // Nothing was added, removed or changed in the folder.
            assert_eq!(files(dir), before);
        }

        // A stopped setup's folder that another setup holds now: refused by the lock, for a new
        // account and for an existing one, before the relay is asked to register or log in.
        let held = claimed("held");
        let holder = Claimed::new(&held, true).unwrap();
        assert!(open_to_setup(&held));
        let (relay, seen) = scripted_relay(answers());
        let Failure(_, exit, code) = init_fresh(&held, &relay, "someone", "DEVICE", &mut Both)
            .await
            .expect_err("made an inbox in a held folder");
        assert_eq!((exit, code), (Exit::Busy, "store-in-use"));
        let Failure(_, exit, code) = init_existing_account(
            &held,
            &system_relay(&relay).unwrap(),
            "@someone:relay.test",
            &mut Both,
            true,
        )
        .await
        .expect_err("made an inbox in a held folder");
        assert_eq!((exit, code), (Exit::Busy, "store-in-use"));
        assert!(
            seen.lock().unwrap().is_empty(),
            "{:?}",
            seen.lock().unwrap()
        );
        // Control: let go, the same folder goes on, and the relay is asked.
        drop(holder);
        let _ = init_fresh(&held, &relay, "someone", "DEVICE", &mut Both).await;
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Control: a folder that was only claimed goes on, and the relay is asked.
        let only_claimed = claimed("only-claimed");
        let (relay, seen) = scripted_relay(answers());
        let Failure(why, ..) = init(&only_claimed, &relay, "someone", "DEVICE", &mut Both)
            .await
            .expect_err("the stand-in relay's answer made an inbox");
        assert!(!why.contains("already holds keys or state"), "{why}");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(
            seen[0].starts_with("POST /_matrix/client/v3/register "),
            "{seen:?}"
        );
        drop(seen);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The rule `init` reads its folder's state file by: only "not found" says that the
    /// file is not there. If it cannot be looked at, that is an error, never "absent".
    #[test]
    fn a_file_that_cannot_be_looked_at_is_not_absent() {
        use std::io::{Error, ErrorKind};
        assert!(is_there(Ok(())).unwrap());
        assert!(!is_there::<()>(Err(Error::from(ErrorKind::NotFound))).unwrap());
        let unknown = is_there::<()>(Err(Error::from(ErrorKind::PermissionDenied)));
        assert_eq!(unknown.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }

    /// Secrets for the registration tests: the invitation, or none, counting the asks.
    struct Invitation(Option<&'static str>, usize);
    impl Secrets for Invitation {
        fn get(&mut self, secret: Secret) -> Result<String, Failure> {
            assert_eq!(secret, Secret::RegistrationToken);
            self.1 += 1;
            self.0
                .map(str::to_owned)
                .ok_or_else(|| Failure::secret("no invitation"))
        }
    }

    const SYNTHETIC_TOKEN: &str = "synthetic-invitation-0001";

    /// One registration case: its name, the relay's answers in turn, the invitation the
    /// owner has, the code expected ("ok" for success), the requests the relay should see,
    /// and how many times the invitation should be asked for.
    type RegistrationCase = (
        &'static str,
        Vec<(u16, serde_json::Value)>,
        Option<&'static str>,
        &'static str,
        usize,
        usize,
    );
    const SYNTHETIC_SESSION: &str = "synthsessionAAAA";

    /// A stand-in for a front before a relay: it answers each request in turn with the next
    /// (status, content type, body), the body as it is given, which need not be JSON, and
    /// closes the connection. It records each request as "METHOD path".
    fn front_answering(
        answers: Vec<(u16, &'static str, &'static str)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for (status, kind, body) in answers {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let length: usize = text
                    .to_lowercase()
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:").map(str::to_owned))
                    .and_then(|n| n.trim().parse().ok())
                    .unwrap_or(0);
                let mut rest = vec![0u8; length];
                let _ = stream.read_exact(&mut rest);
                let line = text.lines().next().unwrap_or_default().to_owned();
                let mut parts = line.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                log.lock().unwrap().push(format!("{method} {path}"));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    /// A front before the relay that refuses this address answers 403 with no relay answer
    /// behind it: no body, or a page. That is the refusal of access all the same (Decision
    /// 009, 2c): registration says so, and so does setup's check of the relay, each by the
    /// relay's versions answer. Closed registration behind a front that lets the address
    /// through stays what it was.
    #[tokio::test]
    async fn a_front_that_refuses_this_address_is_a_refusal_of_access() {
        const PAGE: &str = "<html><body><h1>403 Forbidden</h1></body></html>";
        const VERSIONS: &str = r#"{"versions":["v1.11"]}"#;
        let json = "application/json";
        // Registration: the refusal, then the versions answer that says which it is.
        for (case, register, versions, expected, said) in [
            (
                "no body",
                (403, "text/plain", ""),
                (403, "text/plain", ""),
                "relay-access-refused",
                "the relay refused this address",
            ),
            (
                "a page",
                (403, "text/html", PAGE),
                (403, "text/html", PAGE),
                "relay-access-refused",
                "the relay refused this address",
            ),
            (
                "a page, then the relay",
                (403, "text/html", PAGE),
                (200, json, VERSIONS),
                "registration-closed",
                "does not let the program create an account now",
            ),
            (
                "no body, then the relay",
                (403, "text/plain", ""),
                (200, json, VERSIONS),
                "registration-closed",
                "does not let the program create an account now",
            ),
        ] {
            let (url, seen) = front_answering(vec![register, versions]);
            let relay = HttpTransport::new(&url, "").unwrap();
            let got = register_account(
                &relay,
                "alice",
                "synthetic-pw",
                "DEV",
                &mut Invitation(None, 0),
            )
            .await;
            let Err(Failure(text, exit, code)) = got else {
                panic!("{case}: registered")
            };
            assert_eq!(code, expected, "{case}: {text}");
            assert!(
                matches!(exit, Exit::Refused) && text.contains(said),
                "{case}: {text}"
            );
            assert!(
                text.contains("nothing was registered") && !text.contains("Forbidden"),
                "{case}: {text}"
            );
            assert_eq!(
                *seen.lock().unwrap(),
                [
                    "POST /_matrix/client/v3/register",
                    "GET /_matrix/client/versions"
                ],
                "{case}"
            );
        }
        // setup's check of the relay it was given.
        for (case, answer, refuses) in [
            ("no body", (403, "text/plain", ""), true),
            ("a page", (403, "text/html", PAGE), true),
            (
                "the relay's own refusal",
                (403, json, r#"{"errcode":"M_FORBIDDEN"}"#),
                true,
            ),
            ("a page that is not there", (404, "text/html", PAGE), false),
            ("the relay", (200, json, VERSIONS), false),
        ] {
            let (url, _) = front_answering(vec![answer]);
            assert_eq!(
                LiveChecks.relay_refuses_access(&url).await,
                refuses,
                "{case}"
            );
            // Either way it did not answer as a relay to someone who may use it does.
            let (url, _) = front_answering(vec![answer]);
            assert_eq!(relay_answers(&url).await, case == "the relay", "{case}");
        }
    }

    /// Decision 009, 2a: how register_account meets each answer a relay can give.
    #[tokio::test]
    async fn registration_by_invitation_meets_every_answer() {
        let token_flow = |stages: serde_json::Value| json!({ "flows": [{ "stages": stages }], "session": SYNTHETIC_SESSION });
        let challenge = || token_flow(json!([TOKEN_STAGE]));
        let free = || (200, json!({ "available": true }));
        let made = || {
            (
                200,
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": "DEV" }),
            )
        };
        // (case, answers, invitation, expected code or "ok", expected requests, asks)
        let cases: Vec<RegistrationCase> = vec![
            (
                "token",
                vec![(401, challenge()), free(), made()],
                Some(SYNTHETIC_TOKEN),
                "ok",
                3,
                1,
            ),
            (
                "token then dummy",
                vec![
                    (401, token_flow(json!([TOKEN_STAGE, DUMMY_STAGE]))),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION }),
                    ),
                    made(),
                ],
                Some(SYNTHETIC_TOKEN),
                "ok",
                4,
                1,
            ),
            (
                "open, with a session",
                vec![
                    (
                        401,
                        json!({ "flows": [{ "stages": [DUMMY_STAGE] }], "session": SYNTHETIC_SESSION }),
                    ),
                    made(),
                ],
                None,
                "ok",
                2,
                0,
            ),
            (
                "token with terms",
                vec![(401, token_flow(json!([TOKEN_STAGE, "m.login.terms"])))],
                Some(SYNTHETIC_TOKEN),
                "registration-closed",
                1,
                0,
            ),
            (
                "closed",
                vec![
                    (403, json!({ "errcode": "M_FORBIDDEN" })),
                    (200, json!({ "versions": ["v1.11"] })),
                ],
                None,
                "registration-closed",
                2,
                0,
            ),
            (
                "access refused",
                vec![(403, json!({})), (403, json!({}))],
                None,
                "relay-access-refused",
                2,
                0,
            ),
            (
                "refused token",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION, "errcode": "M_FORBIDDEN", "error": "Invalid registration token." }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "invitation-refused",
                3,
                1,
            ),
            (
                "generic 401 after the token",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "changed session",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": "othersession", "errcode": "M_FORBIDDEN" }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "malformed session",
                vec![(
                    401,
                    json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": "bad session\n" }),
                )],
                Some(SYNTHETIC_TOKEN),
                "other",
                1,
                0,
            ),
            (
                "a stage completed that was not sent",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "completed": ["m.login.terms"], "session": SYNTHETIC_SESSION }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "a stage completed before anything was sent",
                vec![(
                    401,
                    json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION }),
                )],
                Some(SYNTHETIC_TOKEN),
                "other",
                1,
                0,
            ),
            (
                "a changed flow after the token",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, "m.login.terms"] }], "session": SYNTHETIC_SESSION, "errcode": "M_FORBIDDEN" }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "a generic M_UNAUTHORIZED on the token's stage",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION, "errcode": "M_UNAUTHORIZED" }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "token completed beside a discarded error code, before the dummy stage",
                vec![
                    (401, token_flow(json!([TOKEN_STAGE, DUMMY_STAGE]))),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION, "errcode": "com.example.synthetic_error" }),
                    ),
                    // Answered if a dummy request were sent: it must not be.
                    made(),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "token completed beside an explicit null error code, before the dummy stage",
                vec![
                    (401, token_flow(json!([TOKEN_STAGE, DUMMY_STAGE]))),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION, "errcode": null }),
                    ),
                    made(),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "token completed beside an error with no code, before the dummy stage",
                vec![
                    (401, token_flow(json!([TOKEN_STAGE, DUMMY_STAGE]))),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION, "error": "synthetic text that is never shown" }),
                    ),
                    made(),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "token completed beside an error, before the dummy stage",
                vec![
                    (401, token_flow(json!([TOKEN_STAGE, DUMMY_STAGE]))),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }], "completed": [TOKEN_STAGE], "session": SYNTHETIC_SESSION, "errcode": "M_FORBIDDEN" }),
                    ),
                    // Answered if a dummy request were sent: it must not be.
                    made(),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "a rate limit on the token's stage",
                vec![
                    (401, challenge()),
                    free(),
                    (
                        401,
                        json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION, "errcode": "M_LIMIT_EXCEEDED" }),
                    ),
                ],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "an opaque stage",
                vec![(
                    401,
                    token_flow(json!([
                        TOKEN_STAGE,
                        "opaqueSyntheticSessionShapedValue0001"
                    ])),
                )],
                Some(SYNTHETIC_TOKEN),
                "registration-closed",
                1,
                0,
            ),
            (
                "dropped after the token",
                vec![(401, challenge()), free(), (0, json!(null))],
                Some(SYNTHETIC_TOKEN),
                "other",
                3,
                1,
            ),
            (
                "name taken",
                vec![
                    (401, challenge()),
                    (400, json!({ "errcode": "M_USER_IN_USE" })),
                ],
                Some(SYNTHETIC_TOKEN),
                "name-taken",
                2,
                0,
            ),
            (
                "no invitation given",
                vec![(401, challenge()), free()],
                None,
                "secret-missing",
                2,
                1,
            ),
        ];
        for (case, answers, invitation, expected, requests, asks) in cases {
            let (url, seen) = scripted_relay(answers);
            let relay = HttpTransport::new(&url, "").unwrap();
            let mut secrets = Invitation(invitation, 0);
            let got = register_account(&relay, "alice", "synthetic-pw", "DEV", &mut secrets).await;
            let seen = seen.lock().unwrap().clone();
            match (&got, expected) {
                (Ok(_), "ok") => {}
                (Err(Failure(text, _, code)), want) => {
                    assert_eq!(*code, want, "{case}: {text}");
                    // A closed registration names both ways forward (Decision 009, 2c).
                    if want == "registration-closed" {
                        assert!(
                            text.contains("ask its operator for an invitation, or for an account made for this inbox (then: init --existing-account)"),
                            "{case}: {text}"
                        );
                    }
                    assert!(
                        !text.contains(SYNTHETIC_TOKEN) && !text.contains(SYNTHETIC_SESSION),
                        "{case}: {text}"
                    );
                    assert!(
                        !text.contains("opaqueSyntheticSessionShapedValue0001"),
                        "{case}: {text}"
                    );
                    assert!(
                        !text.contains("synthetic text that is never shown")
                            && !text.contains("com.example.synthetic_error"),
                        "{case}: {text}"
                    );
                    if [
                        "dropped after the token",
                        "changed session",
                        "a changed flow after the token",
                        "a rate limit on the token's stage",
                        "a generic M_UNAUTHORIZED on the token's stage",
                        "token completed beside an error, before the dummy stage",
                        "token completed beside a discarded error code, before the dummy stage",
                        "token completed beside an error with no code, before the dummy stage",
                        "token completed beside an explicit null error code, before the dummy stage",
                    ]
                    .contains(&case)
                    {
                        assert!(text.contains("may have been used"), "{case}: {text}");
                    }
                }
                (other, _) => panic!("{case}: {other:?}"),
            }
            // The invitation is asked for and sent at most once, only after the name check,
            // and only in the request that completes its stage.
            assert_eq!(secrets.1, asks, "{case}: asks");
            assert_eq!(seen.len(), requests, "{case}: {seen:?}");
            let with_token: Vec<usize> = (0..seen.len())
                .filter(|&i| seen[i].contains(SYNTHETIC_TOKEN))
                .collect();
            assert!(with_token.len() <= 1, "{case}: {seen:?}");
            if let Some(&i) = with_token.first() {
                assert!(
                    seen[i].starts_with("POST /_matrix/client/v3/register "),
                    "{case}"
                );
                assert!(
                    seen[i].contains(SYNTHETIC_SESSION) && seen[i].contains(TOKEN_STAGE),
                    "{case}"
                );
                assert!(
                    seen[..i]
                        .iter()
                        .any(|r| r.starts_with("GET /_matrix/client/v3/register/available")),
                    "{case}: name not checked first"
                );
            }
        }
    }

    /// Golden path, step 2: `setup` asks for the relay invitation before the name and keeps
    /// it in memory. A relay whose registration asks for one gets it once; a relay that
    /// asks when none was typed stops setup in setup's own words, with nothing sent that
    /// carries an invitation; an open relay never gets the one that was typed.
    #[tokio::test]
    async fn setup_sends_its_relay_invitation_only_when_the_relay_asks() {
        let answers = |invitation: Option<&str>| SetupAnswers {
            joining: None,
            dir: PathBuf::from("/synthetic/inbox"),
            relay: "http://127.0.0.1:1".into(),
            user: "alice".into(),
            existing_account: None,
            passphrase: "synthetic passphrase".into(),
            password: None,
            invitation: invitation.map(str::to_owned),
        };
        let challenge =
            || json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION });
        let made = || {
            (
                200,
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": "DEV" }),
            )
        };
        // None typed, and the relay asks: setup's refusal, nothing more sent.
        let (url, seen) = scripted_relay(vec![
            (401, challenge()),
            (200, json!({ "available": true })),
        ]);
        let relay = HttpTransport::new(&url, "").unwrap();
        let got =
            register_account(&relay, "alice", "synthetic-pw", "DEV", &mut answers(None)).await;
        let Err(Failure(text, exit, code)) = got else {
            panic!("registered without an invitation")
        };
        assert_eq!(
            (text.as_str(), exit, code),
            (
                setup_needs_invitation().as_str(),
                Exit::Refused,
                "registration-closed"
            )
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
        // One typed, and the relay asks: sent once.
        let (url, seen) = scripted_relay(vec![
            (401, challenge()),
            (200, json!({ "available": true })),
            made(),
        ]);
        let relay = HttpTransport::new(&url, "").unwrap();
        register_account(
            &relay,
            "alice",
            "synthetic-pw",
            "DEV",
            &mut answers(Some(SYNTHETIC_TOKEN)),
        )
        .await
        .unwrap();
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen.iter().filter(|r| r.contains(SYNTHETIC_TOKEN)).count(),
            1,
            "{seen:?}"
        );
        // One typed, and the relay is open: never sent.
        let (url, seen) = scripted_relay(vec![made()]);
        let relay = HttpTransport::new(&url, "").unwrap();
        register_account(
            &relay,
            "alice",
            "synthetic-pw",
            "DEV",
            &mut answers(Some(SYNTHETIC_TOKEN)),
        )
        .await
        .unwrap();
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.contains(SYNTHETIC_TOKEN)),
            "an invitation went to an open relay"
        );
    }

    /// Decision 009: an answer refused after the invitation went out (another account,
    /// or no device) still says that the invitation may have been used, and its token is
    /// never used: no configuration is made.
    #[tokio::test]
    async fn a_refused_answer_after_an_invitation_says_it_may_be_used() {
        struct TokenAndTwo;
        impl Secrets for TokenAndTwo {
            fn get(&mut self, secret: Secret) -> Result<String, Failure> {
                Ok(match secret {
                    Secret::RegistrationToken => SYNTHETIC_TOKEN.into(),
                    _ => "synthetic-secret".into(),
                })
            }
        }
        for (answer, what) in [
            (
                json!({ "user_id": "@mallory:relay.test", "access_token": "t", "device_id": "DEV" }),
                "another-user",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "access_token": "t" }),
                "no-device",
            ),
        ] {
            let dir = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("reg-inv-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let (url, _) = scripted_relay(vec![
                (
                    401,
                    json!({ "flows": [{ "stages": [TOKEN_STAGE] }], "session": SYNTHETIC_SESSION }),
                ),
                (200, json!({ "available": true })),
                (200, answer),
            ]);
            let Err(Failure(text, ..)) = init(&dir, &url, "alice", "DEV", &mut TokenAndTwo).await
            else {
                panic!("{what}: registered")
            };
            assert!(text.contains("may have been used"), "{what}: {text}");
            assert!(!dir.join("config.json").exists(), "{what}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        assert_eq!(query_value("a b/c?d&e"), "a%20b%2Fc%3Fd%26e");
        assert_eq!(query_value("alice.bob_1-x~"), "alice.bob_1-x~");
    }

    struct TwoSecrets;
    impl Secrets for TwoSecrets {
        fn get(&mut self, _: Secret) -> Result<String, Failure> {
            Ok("synthetic-secret".into())
        }
    }

    /// The account a relay registers must be the one asked for, on exactly the device asked
    /// for: an answer naming another, or no device, is refused before its token is used or
    /// any identity, configuration or store is made.
    #[tokio::test]
    async fn a_registration_of_another_account_is_refused() {
        for (answer, what) in [
            (
                json!({ "user_id": "@mallory:relay.test", "access_token": "t", "device_id": "DEV" }),
                "user",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": "OTHER" }),
                "device",
            ),
            (
                json!({ "user_id": "not a user id", "access_token": "t", "device_id": "DEV" }),
                "malformed",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "access_token": "t" }),
                "no device",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": 7 }),
                "device not a string",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": null }),
                "device null",
            ),
        ] {
            // The store refuses a linked path, and macOS reaches its temporary directory
            // through /var -> /private/var, so name the real path.
            let dir = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("reg-{what}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let relay = one_answer_relay(answer);
            let refused = init(&dir, &relay, "alice", "DEV", &mut TwoSecrets).await;
            let Err(Failure(text, ..)) = refused else {
                panic!("{what}: registered")
            };
            assert!(
                text.contains("other than the one asked for"),
                "{what}: {text}"
            );
            // The directory, its lock and its empty crypto directory exist (made when the
            // directory was claimed, before the relay was asked); no identity, configuration
            // or store content was made, and the token was not used (the stand-in answers one
            // request only, so a follow-up could not have succeeded).
            let crypto = dir.join("crypto");
            assert!(
                !crypto.exists() || std::fs::read_dir(&crypto).unwrap().next().is_none(),
                "{what}: the store has content"
            );
            let made: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert!(
                made.iter()
                    .all(|name| name == "agent.lock" || name == "crypto"),
                "{what}: made {made:?}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A login answered with another account's or device's session is not used.
    #[tokio::test]
    async fn a_login_as_another_account_is_refused() {
        for (answer, what) in [
            (
                json!({ "user_id": "@mallory:relay.test", "device_id": "DEV", "access_token": "t" }),
                "user",
            ),
            (
                json!({ "user_id": "@alice:relay.test", "device_id": "OTHER", "access_token": "t" }),
                "device",
            ),
            (json!({ "access_token": "t" }), "missing"),
        ] {
            let config = Config {
                relay: one_answer_relay(answer),
                user_id: "@alice:relay.test".into(),
                device_id: "DEV".into(),
                relay_ca_sha256: None,
                account_password_kept: false,
            };
            let relay = system_relay(&config.relay).unwrap();
            let (transport, slot) = LoginOnUse::new(&config, relay);
            *slot.lock().unwrap() = Some(Plain("synthetic-secret".into()));
            assert!(
                matches!(transport.login().await, Err(TransportError::NotApproved(_))),
                "{what}: logged in"
            );
        }
        // Control: this account and device.
        let config = Config {
            relay: one_answer_relay(
                json!({ "user_id": "@alice:relay.test", "device_id": "DEV", "access_token": "t" }),
            ),
            user_id: "@alice:relay.test".into(),
            device_id: "DEV".into(),
            relay_ca_sha256: None,
            account_password_kept: false,
        };
        let relay = system_relay(&config.relay).unwrap();
        let (transport, slot) = LoginOnUse::new(&config, relay);
        *slot.lock().unwrap() = Some(Plain("synthetic-secret".into()));
        assert!(transport.login().await.is_ok());
    }

    /// A file that cannot be parsed is reported by name and position, not by content.
    #[test]
    fn a_broken_file_is_reported_without_its_content() {
        let dir = std::env::temp_dir().join(format!("agent-inbox-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("facts.json");
        std::fs::write(&path, br#"[{"statement": "Invoice 7 is 120 euros" oops}]"#).unwrap();
        let Failure(message, ..) = read_json::<Value>(&path).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(message.contains("facts.json") && message.contains("line 1"));
        assert!(!message.contains("Invoice"), "{message}");
    }

    /// A folder for one existing-account case: the real path (the store refuses a linked
    /// one, and macOS reaches its temporary directory through a link), not there yet.
    fn existing_dir(case: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("existing-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The device ID a login request (as the stand-in recorded it) asked for.
    fn login_device(request: &str) -> String {
        let body = request
            .strip_prefix("POST /_matrix/client/v3/login ")
            .unwrap_or_else(|| panic!("not a login: {request}"));
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["type"], "m.login.password", "{body}");
        assert_eq!(
            body["identifier"],
            json!({ "type": "m.id.user", "user": "@alice:relay.test" }),
            "{body}"
        );
        body["device_id"].as_str().unwrap().to_owned()
    }

    /// Decision 009, 2b: a device ID for an existing account is `AGENTINBOX-` and 26 base32
    /// characters (128 bits from the system's random source), new each time.
    #[test]
    fn a_device_for_an_existing_account_is_random() {
        let ids: Vec<String> = (0..64).map(|_| new_device_id()).collect();
        for id in &ids {
            let rest = id
                .strip_prefix("AGENTINBOX-")
                .unwrap_or_else(|| panic!("{id}"));
            assert_eq!(rest.len(), 26, "{id}");
            assert!(
                rest.bytes()
                    .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b)),
                "{id}"
            );
            // 128 bits fill 25 characters and 3 bits of the last, which is then one of four.
            assert!(
                matches!(
                    rest.as_bytes()[25],
                    b'A' | b'E' | b'I' | b'M' | b'Q' | b'U' | b'Y' | b'4'
                ),
                "{id}"
            );
        }
        let distinct: std::collections::BTreeSet<&String> = ids.iter().collect();
        assert_eq!(distinct.len(), ids.len(), "a device ID came twice");
    }

    /// Decision 009, 2b, step 1: the login for an existing account must be answered for
    /// exactly the account and the new device asked for, with a token. Anything else is
    /// refused with that one request made: the token is used for nothing, and nothing is
    /// logged out.
    #[tokio::test]
    async fn an_existing_account_login_is_checked_before_its_token_is_used() {
        let cases = [
            (
                "user",
                json!({ "user_id": "@mallory:relay.test", "access_token": "t", "device_id": "{{device}}" }),
                "another account or device",
            ),
            // The same name on another server is another account.
            (
                "server",
                json!({ "user_id": "@alice:other.test", "access_token": "t", "device_id": "{{device}}" }),
                "another account or device",
            ),
            (
                "server with a port",
                json!({ "user_id": "@alice:relay.test:8448", "access_token": "t", "device_id": "{{device}}" }),
                "another account or device",
            ),
            (
                "empty token",
                json!({ "user_id": "@alice:relay.test", "access_token": "", "device_id": "{{device}}" }),
                "incomplete",
            ),
            (
                "token not text",
                json!({ "user_id": "@alice:relay.test", "access_token": 7, "device_id": "{{device}}" }),
                "incomplete",
            ),
            (
                "device",
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": "AGENTINBOX" }),
                "another account or device",
            ),
            (
                "no device",
                json!({ "user_id": "@alice:relay.test", "access_token": "t" }),
                "another account or device",
            ),
            (
                "device null",
                json!({ "user_id": "@alice:relay.test", "access_token": "t", "device_id": null }),
                "another account or device",
            ),
            (
                "malformed user",
                json!({ "user_id": "alice", "access_token": "t", "device_id": "{{device}}" }),
                "another account or device",
            ),
            (
                "no token",
                json!({ "user_id": "@alice:relay.test", "device_id": "{{device}}" }),
                "incomplete",
            ),
            (
                "no user",
                json!({ "access_token": "t", "device_id": "{{device}}" }),
                "incomplete",
            ),
        ];
        for (case, answer, said) in cases {
            let dir = existing_dir(case.replace(' ', "-").as_str());
            // A second answer stands ready: a follow-up request would be recorded.
            let (base, seen) = scripted_relay(vec![(200, answer), (200, json!({}))]);
            let relay = system_relay(&base).unwrap();
            let refused =
                init_existing_account(&dir, &relay, "@alice:relay.test", &mut TwoSecrets, false)
                    .await;
            let Err(Failure(text, exit, code)) = refused else {
                panic!("{case}: an inbox was made")
            };
            assert!(text.contains(said), "{case}: {text}");
            assert!(
                matches!(exit, Exit::Refused) && code == "other",
                "{case}: {code}"
            );
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 1, "{case}: {seen:?}");
            let device = login_device(&seen[0]);
            assert!(
                device.starts_with("AGENTINBOX-") && device.len() == 37,
                "{case}: {device}"
            );
            assert!(!text.contains("synthetic-secret"), "{case}: {text}");
            assert!(!dir.join("config.json").exists(), "{case}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The file that makes a folder an inbox (`config.json`) is published whole and in one
    /// step, or not at all, and never over a file that is there. Nothing else in the folder
    /// is replaced or removed, whatever its name (Decision 009, 2b).
    #[cfg(unix)]
    #[test]
    fn the_file_that_makes_an_inbox_is_published_whole_or_not_at_all() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let folder = |case: &str| {
            let dir = existing_dir(case);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            dir
        };
        let names = |dir: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        // What identifies a file as the one that was there: its inode, its bytes and when
        // it was last written.
        let seen = |path: &Path| {
            let meta = std::fs::symlink_metadata(path).unwrap();
            (
                meta.ino(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.nlink(),
                std::fs::read(path).unwrap(),
            )
        };

        // Published: the content, for the owner only, under one name, and nothing else.
        let dir = folder("publish");
        let path = dir.join("config.json");
        publish_new(&path, b"synthetic content").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic content");
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(meta.is_file() && meta.nlink() == 1, "{meta:?}");
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        assert_eq!(names(&dir), ["config.json"]);
        std::fs::remove_dir_all(&dir).unwrap();

        // Each publication stages under a name of its own.
        let (first, second) = (staging_name(&path), staging_name(&path));
        assert_ne!(first, second);
        for name in [&first, &second] {
            let name = name.file_name().unwrap().to_string_lossy().into_owned();
            let random = name
                .strip_prefix("config.json.new-")
                .unwrap_or_else(|| panic!("{name}"));
            assert!(
                random.len() == 32 && random.bytes().all(|b| b.is_ascii_hexdigit()),
                "{name}"
            );
        }

        // Files that are in the folder already are the owner's, whatever their names: a
        // file under the plain staging name, and one that looks like a staging name of
        // another run. Publishing leaves each as it was, and uses neither.
        let dir = folder("publish-beside");
        let path = dir.join("config.json");
        let theirs = [
            dir.join("config.json.new"),
            dir.join("config.json.new-00000000000000000000000000000000"),
        ];
        for file in &theirs {
            std::fs::write(file, b"the owner's own file").unwrap();
        }
        let before: Vec<_> = theirs.iter().map(|f| seen(f)).collect();
        publish_new(&path, b"synthetic content").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic content");
        assert_eq!(theirs.iter().map(|f| seen(f)).collect::<Vec<_>>(), before);
        assert_eq!(
            names(&dir),
            [
                "config.json",
                "config.json.new",
                "config.json.new-00000000000000000000000000000000"
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();

        // The staging name itself is taken, by a file: nothing is published, and that file
        // is as it was, to the inode and the byte.
        let dir = folder("publish-staging-taken");
        let path = dir.join("config.json");
        let staged = dir.join("config.json.new-synthetic");
        std::fs::write(&staged, b"the owner's own file").unwrap();
        let before = seen(&staged);
        assert!(publish_staged(&path, &staged, b"synthetic content").is_err());
        assert_eq!(seen(&staged), before);
        assert_eq!(names(&dir), ["config.json.new-synthetic"]);
        std::fs::remove_dir_all(&dir).unwrap();

        // The staging name is taken by a folder: the same.
        let dir = folder("publish-staging-a-folder");
        let path = dir.join("config.json");
        let staged = dir.join("config.json.new-synthetic");
        std::fs::create_dir(&staged).unwrap();
        std::fs::write(staged.join("kept"), b"synthetic").unwrap();
        assert!(publish_staged(&path, &staged, b"synthetic content").is_err());
        assert_eq!(names(&dir), ["config.json.new-synthetic"]);
        assert_eq!(names(&staged), ["kept"]);
        std::fs::remove_dir_all(&dir).unwrap();

        // The name is taken meanwhile: what is there is left as it is, to the inode and
        // the byte, and nothing else is left behind.
        let dir = folder("publish-taken");
        let path = dir.join("config.json");
        std::fs::write(&path, b"an inbox that is already there").unwrap();
        let before = seen(&path);
        let Err(Failure(text, exit, code)) = publish_new(&path, b"synthetic content") else {
            panic!("published over a file")
        };
        assert!(
            matches!(exit, Exit::Refused) && code == "inbox-exists",
            "{code}: {text}"
        );
        assert!(
            text.contains("appeared while the inbox was being made: it was left as it is"),
            "{text}"
        );
        assert_eq!(seen(&path), before, "the file that was there was touched");
        assert_eq!(names(&dir), ["config.json"]);
        std::fs::remove_dir_all(&dir).unwrap();

        // The name is taken by a folder: left as it is, too.
        let dir = folder("publish-taken-by-a-folder");
        let path = dir.join("config.json");
        std::fs::create_dir(&path).unwrap();
        assert!(publish_new(&path, b"synthetic content").is_err());
        assert!(path.is_dir());
        assert_eq!(names(&dir), ["config.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The account is named by its complete Matrix ID, from its owner. Anything else is
    /// refused before anything is touched: no folder is made, no secret is asked for and
    /// nothing is sent.
    #[tokio::test]
    async fn an_existing_account_is_named_by_its_full_id() {
        struct NoSecrets;
        impl Secrets for NoSecrets {
            fn get(&mut self, secret: Secret) -> Result<String, Failure> {
                panic!("{secret:?} was asked for")
            }
        }
        for user in [
            "alice",
            "@alice",
            "alice:relay.test",
            "@:relay.test",
            "",
            "@alice:",
        ] {
            let dir = existing_dir("bare-name");
            let (base, seen) = scripted_relay(vec![(200, json!({}))]);
            let relay = system_relay(&base).unwrap();
            let refused = init_existing_account(&dir, &relay, user, &mut NoSecrets, false).await;
            let Err(Failure(text, exit, _)) = refused else {
                panic!("{user:?}: an inbox was made")
            };
            assert!(
                matches!(exit, Exit::Refused) && text.contains("full Matrix ID (@name:server)"),
                "{user:?}: {text}"
            );
            assert!(
                seen.lock().unwrap().is_empty(),
                "{user:?}: a request was sent"
            );
            assert!(!dir.exists(), "{user:?}: a folder was made");
        }
    }

    /// A login the relay refuses with 403: the name and password, unless the relay refuses
    /// this address altogether (its versions answer is a 403 too; Decision 009, 2c).
    #[tokio::test]
    async fn a_refused_login_says_which_refusal_it_was() {
        let forbidden = || {
            (
                403,
                json!({ "errcode": "M_FORBIDDEN", "error": "synthetic" }),
            )
        };
        for (case, versions, said, expected) in [
            (
                "password",
                (200, json!({ "versions": ["v1.11"] })),
                "did not accept this account's name and password",
                "other",
            ),
            (
                "address",
                forbidden(),
                "the relay refused this address",
                "relay-access-refused",
            ),
        ] {
            let dir = existing_dir(case);
            let (base, seen) = scripted_relay(vec![forbidden(), versions, (200, json!({}))]);
            let relay = system_relay(&base).unwrap();
            let refused =
                init_existing_account(&dir, &relay, "@alice:relay.test", &mut TwoSecrets, false)
                    .await;
            let Err(Failure(text, exit, code)) = refused else {
                panic!("{case}: an inbox was made")
            };
            assert!(
                text.contains(said) && text.contains("nothing was changed"),
                "{case}: {text}"
            );
            assert!(
                matches!(exit, Exit::Refused) && code == expected,
                "{case}: {code}"
            );
            assert!(!text.contains("synthetic-secret"), "{case}: {text}");
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), 2, "{case}: {seen:?}");
            assert!(
                seen[1].starts_with("GET /_matrix/client/versions"),
                "{case}: {seen:?}"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A case of the test below: its name, the stand-in's answers after the login, what the
    /// refusal says, and whether the logout works.
    type CleanupCase = (&'static str, Vec<(u16, Value)>, &'static str, bool);

    /// Decision 009, 2b, steps 2 and 3, against a stand-in: an account that is in use, or
    /// about which an answer is missing or partial, is refused as account-in-use before
    /// anything is uploaded. Then only the device this run logged in is logged out, with
    /// one request; if that fails, the refusal names the device for the operator.
    #[tokio::test]
    async fn an_existing_account_that_is_not_clearly_unused_is_refused_and_cleaned_up() {
        let login = || {
            (
                200,
                json!({ "user_id": "@alice:relay.test", "access_token": "synthetic-token-0001", "device_id": "{{device}}" }),
            )
        };
        let mine = || (200, json!({ "devices": [{ "device_id": "{{device}}" }] }));
        let failed = || (500, json!({ "errcode": "M_UNKNOWN", "error": "synthetic" }));
        let cases: Vec<CleanupCase> = vec![
            (
                "other-device",
                vec![(200, json!({ "devices": [{ "device_id": "{{device}}" }, { "device_id": "PHONE" }] })), (200, json!({}))],
                "is not one made for this inbox alone (it has another device)",
                true,
            ),
            (
                "identity",
                vec![
                    mine(),
                    (200, json!({ "device_keys": { "@alice:relay.test": {} }, "master_keys": { "@alice:relay.test": {} } })),
                    failed(),
                ],
                "is not one made for this inbox alone (it already has a cross-signing identity)",
                false,
            ),
            // Keys filed under the new device's own ID before it uploaded any: not its own.
            (
                "keys-under-the-new-device",
                vec![
                    mine(),
                    (
                        200,
                        json!({ "device_keys": { "@alice:relay.test": { "{{device}}": {
                            "user_id": "@alice:relay.test", "device_id": "{{device}}",
                            "keys": { "ed25519:{{device}}": "synthetic" },
                        } } } }),
                    ),
                    (200, json!({})),
                ],
                "is not one made for this inbox alone (keys are already filed for this new device)",
                true,
            ),
            (
                "devices-fail",
                vec![failed(), (200, json!({}))],
                "could not be shown to be this inbox's alone (its devices could not be listed)",
                true,
            ),
            (
                "user-absent",
                // The connection for the logout is dropped without an answer.
                vec![mine(), (200, json!({ "device_keys": {} })), (0, json!({}))],
                "could not be shown to be this inbox's alone (the answer about its keys is incomplete)",
                false,
            ),
            (
                "keys-fail",
                vec![mine(), failed(), (200, json!({}))],
                "could not be shown to be this inbox's alone (its keys could not be read)",
                true,
            ),
        ];
        for (case, after_login, said, logout_works) in cases {
            let dir = existing_dir(case);
            let mut answers = vec![login()];
            let expected = 1 + after_login.len();
            answers.extend(after_login);
            // One more answer stands ready: a request after the logout would be recorded.
            answers.push((200, json!({})));
            let (base, seen) = scripted_relay(answers);
            let relay = system_relay(&base).unwrap();
            let refused =
                init_existing_account(&dir, &relay, "@alice:relay.test", &mut TwoSecrets, false)
                    .await;
            let Err(Failure(text, exit, code)) = refused else {
                panic!("{case}: an inbox was made")
            };
            assert!(
                matches!(exit, Exit::Refused) && code == "account-in-use",
                "{case}: {code}"
            );
            assert!(
                text.contains(said) && text.contains("nothing was uploaded"),
                "{case}: {text}"
            );
            assert!(
                text.contains("an inbox needs an account of its own"),
                "{case}: {text}"
            );
            let seen = seen.lock().unwrap().clone();
            assert_eq!(seen.len(), expected, "{case}: {seen:?}");
            let device = login_device(&seen[0]);
            // The last request is the logout, and nothing else changed anything: after the
            // login only the device list and the keys were read.
            assert!(
                seen[expected - 1].starts_with("POST /_matrix/client/v3/logout "),
                "{case}: {seen:?}"
            );
            for request in &seen[1..expected - 1] {
                assert!(
                    request.starts_with("GET /_matrix/client/v3/devices")
                        || request.starts_with("POST /_matrix/client/v3/keys/query "),
                    "{case}: {seen:?}"
                );
            }
            let outcome = if logout_works {
                format!("; nothing was uploaded; the device this made ({device}) was logged out")
            } else {
                format!("; nothing was uploaded; logging out the device this made ({device}) failed: ask the relay's operator to remove it")
            };
            assert!(text.ends_with(&outcome), "{case}: {text}");
            for secret in ["synthetic-secret", "synthetic-token-0001"] {
                assert!(!text.contains(secret), "{case}: {text}");
            }
            assert!(!dir.join("config.json").exists(), "{case}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// What waits before the second code question is dropped, up to a bound: input that does
    /// not end is refused, and never holds up a pairing that is being stopped.
    #[cfg(unix)]
    #[test]
    fn waiting_input_is_dropped_up_to_a_bound() {
        /// Gives `reads` chunks of `byte`, then says that nothing waits.
        struct Typed {
            reads: usize,
            byte: u8,
            taken: usize,
        }
        impl std::io::Read for &mut Typed {
            fn read(&mut self, chunk: &mut [u8]) -> std::io::Result<usize> {
                assert!(self.taken < 1000, "the drop does not end");
                self.taken += 1;
                if self.taken > self.reads {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
                chunk.fill(self.byte);
                Ok(chunk.len())
            }
        }
        for (reads, byte, dropped, taken) in [
            (0, b'y', true, 1),
            (3, b'y', true, 4),
            (usize::MAX, b'y', false, DROP_READS),
            (1, 0x1b, false, 1),
            (1, 0x04, false, 1),
        ] {
            let mut typed = Typed {
                reads,
                byte,
                taken: 0,
            };
            let case = format!("{reads} reads of {byte:#x}");
            assert_eq!(drop_waiting(&mut typed).is_ok(), dropped, "{case}");
            assert_eq!(typed.taken, taken, "{case}");
        }
    }
}
