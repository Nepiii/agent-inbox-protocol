//! Agent Inbox Protocol, spec v0.1 (`docs/spec/v0.1/protocol.md`).
//!
//! This crate implements pairing and the encrypted exchange of sections 3 to 5. All
//! cryptography is done by `matrix-sdk-crypto`; this crate contains none.
//! [`inbox`] decides what to do with an authenticated request (sections 6 to 8, up to the
//! composed reply), and [`release`] holds replies for the owner, binds approval to the exact
//! reply and decides at the release gate (8.4 to 8.6). Both are independent of the transport.

pub mod agent;
pub mod digest;
pub mod envelope;
pub mod inbox;
pub mod pairing;
pub mod release;
pub mod transport;

pub use agent::{Agent, AgentError, DropReason, Received};
pub use envelope::{Envelope, Parsed, AIP_VERSION, EVENT_TYPE};
pub use pairing::{Acceptance, Invite, PairingState, Pin};
pub use transport::{HttpTransport, Transport, TransportError};
