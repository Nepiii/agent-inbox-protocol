//! Sharing a project (Decision 017, layer 1): a copy of the files an owner chose, what it
//! holds, and finding the passages in it that may answer a question.
//!
//! - [`choose`]: which files are offered, and which names never are.
//! - [`copy`]: the copy, made once from the owner's folder and never written again.
//! - [`snapshot`]: that copy, read only, every byte checked against its manifest.
//! - [`search`]: plain words over the copy. No model, no network, no other program.
//!
//! Nothing here sends anything or takes the owner's yes, and no command uses it yet.

pub mod choose;
pub mod copy;
mod fs;
pub mod search;
pub mod snapshot;

pub use choose::{Choice, Why};
pub use copy::{LeftOut, StageError, Staged};
pub use search::{Index, Passage};
pub use snapshot::{Snapshot, SnapshotError};
