//! Agent Inbox Protocol, spec v0.1 (`docs/spec/v0.1/protocol.md`).
//!
//! This crate implements pairing and the encrypted exchange of sections 3 to 5. All
//! cryptography is done by `matrix-sdk-crypto`; this crate contains none.
//! [`inbox`] decides what to do with an authenticated request (sections 6 to 8, up to the
//! composed reply), and [`release`] holds replies for the owner, binds approval to the exact
//! reply and decides at the release gate (8.4 to 8.6). Both are independent of the transport.

//!
//! # A reply leaves only through the release gate
//!
//! In a normal build the agent offers `send_request` and nothing that sends an arbitrary
//! envelope. This compiles:
//!
//! ```no_run
//! async fn ask<T: agent_inbox::Transport>(agent: &mut agent_inbox::Agent<T>, message: serde_json::Value) {
//!     let _ = agent.send_request("pairing-0001", message).await;
//! }
//! ```
//!
//! This does not, because the general send exists only for the transport tests
//! (feature `test-support`):
//!
//! ```compile_fail
//! async fn reply_outside_the_gate<T: agent_inbox::Transport>(agent: &mut agent_inbox::Agent<T>, e: &agent_inbox::Envelope) {
//!     let _ = agent.send_unguarded("pairing-0001", e).await;
//! }
//! ```
//!
//! And a reply permit cannot be made outside the gate, so nothing else can call
//! `Outbox::commit_reply`:
//!
//! ```compile_fail
//! let permit = agent_inbox::release::Approved {
//!     pairing_id: "pairing-0001",
//!     request_id: "req-0001",
//!     not_after: time::OffsetDateTime::UNIX_EPOCH,
//! };
//! ```

pub mod agent;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod answerer;
pub mod bridge;
pub mod cli;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod connect;
pub mod digest;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod endpoint;
pub mod envelope;
mod forkguard;
pub mod guided;
mod history;
pub mod inbox;
pub mod lines;
/// The seeded mutation generator of the parser tests (#49), shared with tests/.
#[cfg(test)]
#[path = "../tests/support/mutate.rs"]
pub(crate) mod mutate;
pub mod names;
pub mod owner;
pub(crate) mod ownerfile;
pub mod pairfile;
pub mod pairing;
pub mod pairtext;
mod queue;
pub mod relay;
pub mod release;
pub mod requester;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod selfinstall;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod share;
mod shown;
mod storedir;
pub mod transport;
pub mod unasked;

pub use agent::{Agent, AgentError, DropReason, Received};
pub use envelope::{Envelope, Parsed, AIP_VERSION, EVENT_TYPE};
pub use pairing::{Acceptance, Invite, PairingState, Pin};
pub use transport::{HttpTransport, Transport, TransportError};

/// The isolation every tool result states. Only configuration C is served (agent
/// requester section 3): the harness runs as the owner, with no isolation.
pub(crate) fn endpoint_isolation() -> &'static str {
    "none"
}
