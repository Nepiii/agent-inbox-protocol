//! Sharing a project (Decision 017, layer 1): a copy of the files an owner chose, what it
//! holds, and finding the passages in it that may answer a question.
//!
//! - [`account`]: the account a link makes for somebody new.
//! - [`acts`]: what an owner can do with shares, each as one commit.
//! - [`attempt`]: a request to connect, on the side of the person who was sent a link.
//! - [`bell`]: when an open window rings its terminal's bell.
//! - [`choose`]: which files are offered, and which names never are.
//! - [`connect`]: the messages that connect one person through a link, and their proof.
//! - [`copy`]: the copy, made once from the owner's folder and never written again.
//! - [`digits`]: the screens when somebody has used a link.
//! - [`setup`]: the steps of making the room for the two.
//! - [`invitations`]: the block of relay invitations its operator gives an owner.
//! - [`joining`]: what the window says to the person who used a link.
//! - [`link`]: the line of text that carries a share to one person.
//! - [`message`]: the text the owner sends to that person, with an example if they want one.
//! - [`record`]: what is shared, with whom and until when, and the unused invitations.
//! - [`snapshot`]: reading that copy, every byte checked against its manifest.
//! - [`talk`]: the questions before a share, up to the yes.
//! - [`using`]: the questions to the person who was sent a link, up to the yes.
//! - [`asked`]: asking a project this inbox is connected to, and what comes of it.
//! - [`opened`]: a question the owner opened, and what their yes becomes.
//! - [`reply`]: the owner's answer to one question, up to the yes.
//! - [`words`]: what the window says after each act.
//! - [`search`]: plain words over the copy. No model, no network, no other program.
//!
//! - [`arrivals`]: how many messages from strangers are looked at.
//!
//! Nothing here sends anything. The questions that come through a share are a later part.

pub mod account;
pub mod acts;
pub mod answer;
pub mod arrivals;
pub mod asked;
pub mod asking;
pub mod attempt;
pub mod back;
pub mod bell;
pub mod choose;
pub mod connect;
pub mod copy;
pub mod decided;
pub mod digits;
pub(crate) mod fs;
pub mod invitations;
pub mod joining;
pub mod link;
pub mod message;
pub mod opened;
pub mod record;
pub mod reply;
pub mod search;
pub mod setup;
pub mod snapshot;
pub mod talk;
pub mod using;
pub mod waiting;
pub mod words;

pub use choose::{Choice, Why};
pub use copy::{LeftOut, StageError, Staged};
pub use link::{Link, NotALink};
pub use search::{Index, Passage};
pub use snapshot::{Snapshot, SnapshotError};

#[cfg(test)]
mod screens_tests;
