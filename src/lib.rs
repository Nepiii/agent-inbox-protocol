//! Agent Inbox Protocol, spec v0.1 (`docs/spec/v0.1/protocol.md`).
//!
//! This crate implements pairing and the encrypted exchange of sections 3 to 5. All
//! cryptography is done by `matrix-sdk-crypto`; this crate contains none.
//! Rules, facts and approval (sections 6 to 8) are not implemented here.

pub mod agent;
pub mod envelope;
pub mod pairing;
mod storedir;
pub mod transport;

pub use agent::{Agent, AgentError, DropReason, Received};
pub use envelope::{Envelope, Parsed, AIP_VERSION, EVENT_TYPE};
pub use pairing::{Acceptance, Invite, PairingState, Pin};
pub use transport::{HttpTransport, Transport, TransportError};
