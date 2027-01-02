//! The owner's runtime: the one place that holds the rules, the facts, the replay markers,
//! the desk and the channel to the relay together, and the only way to change any of them
//! (spec 8.5, G12).
//!
//! Every change that can affect a held reply goes through a method here, and every such
//! method ends by putting all held replies through the release gate again, on a fresh
//! reading of the clock. So a rule that is withdrawn, a fact that is replaced, a pairing
//! that is revoked or halted, or an approval that is given takes effect on what is held
//! in the same call, with no further step by the caller.
//!
//! [`Owner::run`] is the owner's live process: one loop over the next deadline, the
//! owner's commands and news from the relay. It holds nothing while it waits, so a command
//! is served at once, and a held reply is destroyed at its deadline whatever the relay is
//! doing. When no such loop is running nothing can happen at a deadline; the first thing
//! a new loop (or [`Owner::start`]) does is destroy what is due, before anything is shown.

use std::{future::Future, pin::pin, task::Poll};

use serde_json::Value;
use time::OffsetDateTime;

use crate::{
    inbox::{Handled, InboxError, MarkerStore, MemoryFacts, Responder, Rule, RuleTable, ValidFact},
    release::{
        AlertSurface, Desk, HeldSummary, ItemKey, Outbox, OwnerDecision, ReleaseError, Released,
        Review, World,
    },
    requester::{
        AgentError, AnswerStatus, ArrivalFate, Grant, GrantEnd, GrantSpec, Requester, Templates,
    },
};

/// What became of each held reply when the desk was settled.
pub type Settled = Vec<(ItemKey, Result<Released, ReleaseError>)>;

/// An authenticated request, as the channel hands it to the owner.
pub struct Incoming {
    pub pairing_id: String,
    pub message: Value,
}

/// The owner's connection to the relay: an [`Outbox`] that can also take in what the
/// relay sent, with a [`Line`] beside it for everything that must go on while the
/// channel is busy. The two commit calls of [`Outbox`] may be dropped before they
/// finish; `take_in` and `revoke` are always run to their end.
pub trait Channel: Outbox {
    type Line: Line;
    fn line(&self) -> Self::Line;
    /// Takes in what [`Line::wait`] returned and gives back the authenticated requests.
    /// A pairing that is halted by what is found is reported by [`Line::gone`] from
    /// that moment, before anything further is asked of the relay.
    fn take_in(
        &mut self,
        news: <Self::Line as Line>::News,
    ) -> impl Future<Output = Result<Vec<Incoming>, String>>;
    /// Asked right after news that [`Channel::take_in`] did not take in: whether nothing failed,
    /// and the relay is asked again without a pause. Only of that very news.
    fn asks_again_now(&mut self) -> bool {
        false
    }
    /// Revokes a pairing locally, at once.
    fn revoke(&mut self, pairing_id: &str) -> impl Future<Output = Result<(), String>>;
    /// Retires a revoked pairing (T4.5): its record and replay marks go, its room stays
    /// refused. Local.
    fn retire(&mut self, pairing_id: &str) -> Result<(), String>;
    /// Commits a request of this owner to a paired agent. Delivery is the line's. May
    /// be dropped before it finishes; a request committed twice is one request to the
    /// peer (same request ID).
    fn request(
        &mut self,
        pairing_id: &str,
        message: &Value,
    ) -> impl Future<Output = Result<(), Unsent>>;
    /// Commits an agent's request (agent requester G5, G6). `take` is called once, at
    /// the take, immediately before encryption and after every relay round-trip of the
    /// commit, with the queue identifier the stored event will have; if it returns
    /// `false`, nothing is encrypted. After a take that was allowed, nothing is retried,
    /// whatever happens.
    fn request_once(
        &mut self,
        pairing_id: &str,
        message: &Value,
        take: impl FnOnce(&str) -> bool,
    ) -> impl Future<Output = TakeResult>;
    /// Replies and acknowledgements that were taken in since this was last called.
    fn arrived(&mut self) -> Vec<Arrival>;
    /// Pairings that are suspended and that the owner has not been told of yet, each
    /// with the reason the agent gave: at the first call, every suspended pairing; then
    /// each newly suspended one, once. The reason is the agent's own text, never the
    /// peer's.
    fn suspended(&mut self) -> Vec<(String, String)> {
        Vec::new()
    }
    /// How many messages were given up because their key did not come, since the owner was last
    /// told. Not each time at once: nobody can make the inbox write line after line.
    fn given_up(&mut self) -> usize {
        0
    }
    /// The pairings of this channel and the state of each, for a listing.
    fn peers(&self) -> Vec<Peer>;
    /// Makes an invite with this session's login (Decision 015, 1). Not every channel can.
    fn invite(
        &mut self,
        _valid_for: std::time::Duration,
    ) -> impl Future<Output = Result<crate::pairing::Invite, String>> {
        async { Err("this inbox cannot make invites".to_owned()) }
    }
    /// Accepts an invite whose code the owner confirmed: the local pairing ID and the
    /// acceptance to pass back (Decision 015, 1).
    fn accept(
        &mut self,
        _invite: &crate::pairing::Invite,
    ) -> impl Future<Output = Result<(String, crate::pairing::Acceptance), String>> {
        async { Err("this inbox cannot accept invites".to_owned()) }
    }
    /// Confirms an acceptance whose code the owner confirmed: the local pairing ID.
    fn confirm(
        &mut self,
        _acceptance: &crate::pairing::Acceptance,
    ) -> impl Future<Output = Result<String, String>> {
        async { Err("this inbox cannot confirm acceptances".to_owned()) }
    }
    /// Pairings whose peer joined their room since this was last called: the other side
    /// confirmed (Decision 015, 3). A notice; nothing is decided by it.
    fn joined(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// Shares, ends or lists (Decision 017). Local: nothing is sent.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn share(
        &mut self,
        _act: crate::share::acts::Act,
        _now: OffsetDateTime,
    ) -> impl Future<Output = Result<crate::share::acts::Done, String>> {
        async { Err("this inbox cannot share".to_owned()) }
    }
    /// Gives a pairing the owner's own name for its contact (Decision 015, 3): local, never
    /// sent.
    fn name_pairing(
        &mut self,
        _pairing_id: &str,
        _name: &str,
    ) -> impl Future<Output = Result<(), String>> {
        async { Err("this inbox cannot name contacts".to_owned()) }
    }
    /// When something that is kept from others ends next (Decision 017).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn next_end(&self) -> Option<OffsetDateTime> {
        None
    }
    /// Ends what is due by `now`. Local: the relay is not asked. Afterwards
    /// [`Channel::next_end`] is later than `now`.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn end_due(&mut self, _now: OffsetDateTime) -> impl Future<Output = ()> {
        async {}
    }
    /// What happened to the links since this was last called (Decision 017).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news(&mut self) -> Vec<crate::share::acts::LinkNews> {
        Vec::new()
    }
    /// For one of this owner's own questions to a share that [`Channel::link_news`] just gave as
    /// ended: the how-many-th it is of those asked in the same minute, if there are several.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn ended_place(&self, _share: &str, _question: &str) -> Option<usize> {
        None
    }
}

/// Why a request of this owner was not committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsent {
    /// It can be tried again (the relay could not be reached).
    NotNow(String),
    /// It will not be sent: the pairing is not active, or the request has expired.
    Never(String),
    /// It may have been committed: the commit got past the queue, but its outcome is
    /// not known. It can be tried again; the peer treats a repeat as one.
    Uncertain(String),
}

/// What became of an agent's request at its take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TakeResult {
    /// The check at the take refused it; nothing was encrypted.
    Declined,
    /// It was not taken: nothing was encrypted.
    NotTaken(Unsent),
    /// Taken and stored as undelivered ciphertext, under this queue identifier.
    Stored(Option<String>),
    /// Taken, then encryption or storage failed, or was not confirmed: the outcome is not
    /// known. Carries the queue identifier, which the line can still be asked about.
    Failed(String),
}

/// What became of a stored event, as far as the running process knows (agent requester
/// G6, G7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    /// Stored, confirmed, and still waiting for delivery.
    Queued,
    /// Its write has not been confirmed or refused yet.
    Pending,
    /// Its write failed: it is not stored and is never delivered.
    Failed,
    /// Not in the queue (delivered, deleted, or never stored).
    Gone,
}

/// How a reply that was stored for the relay ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyEnd {
    /// The relay confirmed that it has this very reply. Not that the other side has it.
    Relayed,
    /// Its question's time ran out before the relay confirmed it.
    TimeOver,
    /// The pairing ended (revoked, halted, left) before the relay confirmed it.
    Stopped,
    /// Not confirmed, and why is not known (the store failed).
    Unknown,
}

/// By what a released reply is called when its end is told, also after a restart: kept with
/// it in the encrypted store. No name, no content, no request ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReplyNote {
    /// The minute of the owner's yes; without one, of the release.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The how-many-th yes to this contact in that minute, from 1.
    pub nth: u32,
    /// It went without asking the owner.
    pub unasked: bool,
}

impl ReplyNote {
    /// To the minute: more is not stored.
    pub fn new(at: OffsetDateTime, nth: u32, unasked: bool) -> Self {
        let past = at.unix_timestamp().rem_euclid(60);
        let whole = at.unix_timestamp() - past;
        let at = OffsetDateTime::from_unix_timestamp(whole).unwrap_or(OffsetDateTime::UNIX_EPOCH);
        Self { at, nth, unasked }
    }
}

/// A reply that was stored before the inbox was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    /// Its pairing, and a name for it that is not its request's: that one is not stored.
    pub key: ItemKey,
    pub note: ReplyNote,
    pub fate: ReplyFate,
    /// When it ended; for one that waits, the time until which it can be tried.
    pub at: OffsetDateTime,
}

/// What is known of a stored reply. Unless the relay confirmed it, it may still have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyFate {
    /// Stored, not confirmed by the relay; it can be tried until this time.
    OnItsWay(OffsetDateTime),
    Ended(ReplyEnd),
}

/// An authenticated answer to a request this owner sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    pub pairing_id: String,
    pub in_reply_to: String,
    /// The reply task, or `None` for a bare acknowledgement of receipt.
    pub task: Option<Value>,
}

/// Where the session writes what the owner adds to the inbox (Decision 015): the running
/// inbox holds its lock, so it writes `facts.json` and `rules.json` itself.
pub trait LocalFiles {
    /// Writes `fact` (its ID chosen here) and returns it as it is to be used.
    fn add_fact(&mut self, fact: crate::inbox::Fact) -> Result<ValidFact, String>;
    /// Writes `rule` in place of any for the same pairing, type and project.
    fn set_rule(&mut self, rule: Rule) -> Result<(), String>;
}

/// One pairing in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub pairing_id: String,
    /// The owner's own name for the contact (Decision 015, 3); local, never identity.
    pub name: Option<String>,
    pub user_id: String,
    /// `active`, `awaiting-room`, `suspended` or `revoked`. For a contact a link made
    /// `linked`, or `nothing-shared` when the shares are all over: never `active`, so nothing
    /// ordinary is asked, answered or allowed there.
    pub state: &'static str,
    /// The day the pairing was made (UTC, year-month-day), if it was recorded.
    pub paired_on: Option<String>,
    /// For a contact a link made: the projects shared with them now.
    pub projects: Option<Vec<String>>,
}

/// What can be done with the relay and with the ciphertext stored for it (G10b) while
/// the channel itself is in use: listening, delivering, and deleting what is due. A
/// line borrows nothing from its channel. `wait` and `deliver` may be dropped before
/// they finish.
pub trait Line: Clone {
    type News;
    /// Waits until the relay has something. Changes nothing.
    fn wait(&self) -> impl Future<Output = Result<Self::News, String>>;
    /// Deletes stored ciphertext that is due, then offers the rest to the relay. No
    /// delivery is begun for an entry that is due or whose pairing is gone.
    fn deliver(&self) -> impl Future<Output = Result<(), String>>;
    /// One try for the stored reply to this request, if it is the next to go. What is due is
    /// deleted first, as by [`Line::deliver`]; nothing else is delivered. It is not begun at
    /// `until` or later. May be dropped.
    fn deliver_reply(
        &self,
        _key: &ItemKey,
        _until: tokio::time::Instant,
    ) -> impl Future<Output = Result<(), String>> {
        std::future::ready(Ok(()))
    }
    /// Whether nothing is delivered yet, because what happened in the rooms while this inbox
    /// did not look is not known.
    fn waits_to_send(&self) -> bool {
        false
    }
    /// The pairing whose room's history could not be read yet: everything waits for it.
    fn waits_for(&self) -> Option<String> {
        None
    }
    /// If it waits because the relay showed that the other side left, and does not show it in its
    /// place now: the project that connection is for.
    fn waits_left(&self) -> Option<String> {
        None
    }
    /// The earliest time at which something stored is due for deletion (at once, if
    /// its pairing is gone), or at which a staged `unsupported` answer expires.
    fn next_deadline(&self) -> Option<OffsetDateTime>;
    /// The count behind [`crate::release::MAX_OWED`] that the line's staging draws on.
    /// The owner gives the same count to its desk, so that staged and owed answers
    /// together stay within the bound.
    fn owed_count(&self) -> std::sync::Arc<crate::release::OwedCount>;
    /// Requests seen while taking in that have a usable ID but a version or extension
    /// this agent does not support, as (pairing, request ID, deadline). Each is owed an
    /// `unsupported` answer until its deadline, which was fixed when the request was
    /// seen. Only those not yet expired are returned; each is returned once. Works
    /// while the channel is taking in.
    fn take_unsupported(&self) -> Vec<(String, String, OffsetDateTime)>;
    /// Deletes what is due: overdue, or for a pairing that is revoked or halted. Local:
    /// it does not wait for the relay. When it returns, the deletion is on stable
    /// storage; if it is dropped before, what it had not deleted is still reported by
    /// [`Line::next_deadline`].
    fn prune(&self) -> impl Future<Output = ()>;
    /// [`Line::prune`] without waiting for the storage: from the return on nothing that is due
    /// is delivered or reported by [`Line::next_deadline`], and its deletion goes on by itself.
    /// The loop uses this, so that a disk that does not answer holds up neither what the owner
    /// has to be told nor a command.
    fn begin_prune(&self);
    /// A number that changes whenever what is stored changes or a pairing is halted or
    /// revoked.
    fn version(&self) -> u64;
    /// Returns once [`Line::version`] is no longer `seen`.
    fn changed_since(&self, seen: u64) -> impl Future<Output = ()>;
    /// True from the moment a pairing is revoked or halted.
    fn gone(&self, pairing_id: &str) -> bool;
    /// True while the stored entry with this identifier may still be delivered. A line
    /// that cannot tell says `true`, so that an owner is never told a question is no
    /// longer waiting when it might be.
    fn holds(&self, _queue_id: &str) -> bool {
        true
    }
    /// What became of the stored event with this identifier. A line that cannot tell
    /// says `Gone`, which an owner is told as "outcome not known", never as waiting.
    fn settlement(&self, _queue_id: &str) -> Settlement {
        Settlement::Gone
    }
    /// What is known of the reply to this request, which the channel said is committed. For a
    /// line whose channel commits by handing over to the relay, that is the end of it.
    fn reply_fate(&self, _key: &ItemKey) -> ReplyFate {
        ReplyFate::Ended(ReplyEnd::Relayed)
    }
    /// The same of a question of this owner, which the channel said is committed.
    fn question_fate(&self, _pairing_id: &str, _request_id: &str) -> ReplyFate {
        ReplyFate::Ended(ReplyEnd::Relayed)
    }
    /// Nothing more is asked about the way of this question.
    fn forget_question(&self, _pairing_id: &str, _request_id: &str) {}
    /// Nothing more is asked about the reply to this request.
    fn forget_reply(&self, _key: &ItemKey) {}
    /// The owner was told what became of the reply to this request: its end is not kept for
    /// the next start. Asked before [`Line::forget_reply`].
    fn told_reply(&self, _key: &ItemKey) {}
    /// Replies of an earlier run whose end was not told yet, or that still wait, in the order
    /// of the yeses. From here on the ends of those that wait are known by [`Earlier::key`].
    fn earlier(&self) -> Vec<Earlier> {
        Vec::new()
    }
    /// The owner was told this end of an earlier run.
    fn told_earlier(&self, _told: &Earlier) {}
    /// For the end of the loop: waits a moment until what was told is not kept any longer.
    fn told_is_stored(&self) -> impl Future<Output = ()> {
        std::future::ready(())
    }
}

/// What [`Owner::admit`] made of a request, before anything is handed over.
#[derive(Debug, PartialEq, Eq)]
pub enum Admitted {
    /// A repeat of a recorded request, or a request for a pairing that is no longer
    /// active: nothing was looked up and nothing will be sent.
    NoResponse,
    /// Refused before any retrieval; the uniform refusal is owed.
    Refused,
    /// A reply was composed and is on the desk.
    Composed(ItemKey),
}

/// What became of a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// A repeat of a recorded request, or a request for a pairing that is no longer
    /// active: nothing was looked up and nothing was sent.
    NoResponse,
    /// Refused before any retrieval; the uniform refusal was committed.
    Refused,
    /// A reply was composed and went through the gate with this result.
    Composed(Released),
}

#[derive(Debug, thiserror::Error)]
pub enum OwnerError {
    #[error(transparent)]
    Inbox(#[from] InboxError),
    #[error(transparent)]
    Release(#[from] ReleaseError),
    #[error("the fact could not be changed: {0}")]
    Fact(&'static str),
    #[error("the channel failed: {0}")]
    Channel(String),
}

/// What the owner can ask of a running [`Owner`].
pub enum Command {
    /// List what is held: keys only.
    Held,
    /// List what is held with type, project, revision and expiry; no text.
    Summary,
    /// Send a request to a paired agent. It is committed by the loop; if that turns
    /// out to be impossible the console is told through [`Console::unsent`].
    Ask {
        pairing_id: String,
        message: Value,
    },
    /// List the rules.
    Rules,
    /// List the pairings.
    Peers,
    Review(ItemKey),
    Approve {
        key: ItemKey,
        revision: u64,
    },
    Decline {
        key: ItemKey,
        revision: u64,
    },
    Edit {
        key: ItemKey,
        index: usize,
        text: String,
    },
    SetRule(Rule),
    RemoveRule {
        peer: String,
        request_type: String,
        project: String,
    },
    PutFact(Box<ValidFact>),
    RemoveFact(String),
    Revoke(String),
    /// Retires a revoked pairing (T4.5).
    Retire(String),
    /// What a grant would allow, to show the owner before confirming it (agent requester
    /// G1). Nothing is granted.
    PreviewGrant(GrantSpec),
    /// Makes the grant, after the owner confirmed what [`Command::PreviewGrant`] showed.
    Grant(GrantSpec),
    /// Lists the live grants.
    Grants,
    /// Ends a grant at once.
    EndGrant(String),
    /// Makes an invite valid for this many minutes (Decision 015, 1).
    Invite(u64),
    /// Accepts an invite; the owner compared its code first, and gave the contact this
    /// name (Decision 015, 3).
    Accept(Box<crate::pairing::Invite>, String),
    /// Confirms an acceptance; the owner compared its code first, and gave the contact
    /// this name.
    Confirm(Box<crate::pairing::Acceptance>, String),
    /// Gives a pairing the owner's own name for its contact, or changes it.
    Rename {
        pairing_id: String,
        name: String,
    },
    /// Shares, ends or lists shares (Decision 017).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Share(Box<crate::share::acts::Act>),
    /// Adds a fact (its ID is chosen when it is written), written first, then used.
    AddFact(Box<crate::inbox::Fact>),
    /// Writes a rule in place of any for the same pairing, type and project, then uses it.
    Allow(Rule),
    /// What answering without asking would allow for this contact, type and project: every
    /// fact that could leave, in full (Decision 015, after the path). Nothing is allowed.
    OfferWithoutAsking {
        pairing_id: String,
        request_type: String,
        project: String,
    },
    /// The owner said yes to exactly this offer, shown in full: the binding is written
    /// with the rule, then used. If the offer is no longer what the facts give, or cannot
    /// be bound or written, nothing changes.
    AllowWithoutAsking(Box<crate::unasked::Offer>),
    /// Back to review-first for this contact, type and project: the binding goes.
    BackToReview {
        pairing_id: String,
        request_type: String,
        project: String,
    },
    /// Ends [`Owner::run`].
    Stop,
}

/// How a contact is answered now, over all its rules in every project: what a choice
/// that changes nothing can truthfully say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answering {
    /// No rule lets it ask: its questions are refused.
    Not,
    /// Every reply to it waits for the owner.
    ReviewFirst,
    /// Some replies to it go out without asking (an automatic rule, or a binding).
    SomeWithoutAsking,
}

/// Why a command did nothing, for the session to say with the contact's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotDone {
    /// A question to a pairing that is not active (unknown, revoked or halted).
    NotActive(String),
    /// A question under an ID that is still open.
    AlreadyOpen,
    /// No held reply for this pairing and request.
    NoReply(String),
    /// A reply for this pairing and request is already held.
    ReplyWaiting(String),
}

impl NotDone {
    /// The release layer's refusal for `key`, when it is one of these.
    fn of_release(error: &ReleaseError, key: &ItemKey) -> Option<Self> {
        match error {
            ReleaseError::NotHeld => Some(Self::NoReply(key.pairing_id.clone())),
            ReleaseError::AlreadyHeld => Some(Self::ReplyWaiting(key.pairing_id.clone())),
            _ => None,
        }
    }
}

/// The answer to a [`Command`]. `Review` is the only one that carries reply text.
#[derive(Debug)]
pub enum Outcome {
    Held(Vec<ItemKey>),
    Summary(Vec<HeldSummary>),
    Rules(Vec<Rule>),
    Peers(Vec<Peer>),
    Review(Box<Review>),
    Released(Released),
    Edited {
        revision: u64,
    },
    Done,
    Failed(String),
    /// Nothing was done, for a reason the session says in its own words (v0.2.1).
    NotDone(NotDone),
    /// The owner's decision on the revision shown was recorded. The hand-over (of the
    /// reply, or of the refusal after a decline) is made by the loop; what becomes of
    /// it is reported through [`Console::settled`].
    Decided,
    /// What a grant would allow, line by line (agent requester G1).
    GrantPreview(Vec<String>),
    Granted(Grant),
    Grants(Vec<Grant>),
    /// A grant ended: what of it may still be delivered (G7).
    GrantEnded(GrantEnd),
    Invited(Box<crate::pairing::Invite>),
    /// The pairing ID, the name it was given (`None` if naming it failed after the
    /// pairing was made) and the acceptance to pass back.
    Accepted(String, Option<String>, Box<crate::pairing::Acceptance>),
    /// What a share command did; if it is not [`crate::share::acts::Done::Refused`], it is
    /// committed.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Share(Box<crate::share::acts::Done>),
    /// The pairing ID and the name it was given.
    Confirmed(String, Option<String>),
    /// A fact was written and is used from now on: its project, and whether any contact
    /// that is not revoked has a rule (golden path, step 4: the hint to allow one is given
    /// only while none has).
    FactAdded(String, bool),
    /// A rule was written and is used from now on.
    Allowed(Rule),
    /// What answering without asking would allow (the screen's list). Nothing is allowed.
    /// The offer to show, and how this contact is answered now, so that what the screen
    /// says about the other choices is true.
    WithoutAskingOffer(Box<crate::unasked::Offer>, Answering),
    /// Replies to this contact about this project now go out without asking, from these
    /// many facts only.
    AllowedWithoutAsking {
        pairing_id: String,
        project: String,
        facts: usize,
    },
    /// The yes could not be bound to what was shown, or not written: nothing changed, and
    /// replies stay review-first.
    NotBound {
        pairing_id: String,
        project: String,
        why: String,
        /// How this contact is answered now, unchanged.
        answering: Answering,
    },
    /// Replies to this contact about this project wait for the owner again.
    BackToReview {
        pairing_id: String,
        project: String,
    },
}

/// One call of the agent harness, from the endpoint (agent requester section 6). It is
/// its own type: nothing here can name an owner [`Command`].
pub struct AgentCall {
    /// The session: one verified connection of the bridge (AR6).
    pub session: u64,
    /// The caller's UID, as the kernel reported it for the connection (AR3).
    pub caller_uid: u32,
    pub request: AgentRequest,
    /// Where the result goes. `None` for the session's opening and end.
    pub reply: Option<tokio::sync::oneshot::Sender<AgentReply>>,
}

pub enum AgentRequest {
    /// A session began. The flag is cleared by the endpoint the moment its connection
    /// breaks, so that a take sees it at once (G5).
    Opened(std::sync::Arc<std::sync::atomic::AtomicBool>),
    Grants,
    Ask {
        grant: String,
        template: String,
        inputs: serde_json::Map<String, Value>,
    },
    Answer {
        handle: String,
    },
    /// The endpoint wrote this handle's whole final status to the agent (H3): only now
    /// is it handed off. Sent with no reply.
    Delivered {
        handle: String,
    },
    /// The endpoint did not write it, or not completely: not handed off.
    Undelivered {
        handle: String,
    },
    /// The session ended (AR6).
    Ended,
}

#[derive(Debug, PartialEq)]
pub enum AgentReply {
    Grants(Vec<Value>),
    Asked {
        handle: String,
        expires_at: OffsetDateTime,
    },
    /// `pending` (a final status comes as [`AgentReply::Final`]).
    Answer(AnswerStatus),
    /// A final status, which the endpoint may write only through the gate.
    Final {
        status: AnswerStatus,
        gate: crate::requester::WriteGate,
    },
    Error(AgentError),
}

/// What the owner is told about the agent's use of its grants: identifiers only, never
/// question or answer text (H5, AR8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    Asked {
        grant: String,
        pairing_id: String,
        request_type: String,
        project: String,
        request_id: String,
        /// The owner's own words for it: the template's ID and the grant's purpose
        /// (both local, never sent).
        template: String,
        purpose: String,
    },
    /// The answer to this request was handed to the agent.
    HandedOff { request_id: String },
    /// The answer to this request was given to the endpoint, but its session ended
    /// before it was written to the agent: it is discarded.
    NotHandedOff { request_id: String },
    /// An answer arrived for an agent question whose handle had ended: discarded.
    LateAnswerDiscarded { request_id: String },
    /// Encryption or storage failed after the take: the outcome is not known (G6).
    Uncertain { request_id: String },
    /// The final report of a grant that ended while a write of one of its questions was
    /// still unconfirmed (G7).
    GrantReport(GrantEnd),
}

/// Tells the console what became of the owner's own questions since it was last told:
/// committed, not sent, or not known. On the fields it uses, so that it can also run
/// while the channel is taking in news.
#[allow(clippy::too_many_arguments)]
fn tell_asks_of(
    console: &mut impl Console,
    line: &impl Line,
    asked: &std::collections::BTreeMap<(String, String), OffsetDateTime>,
    on_way: &mut Vec<(String, String)>,
    committed: &mut Vec<(String, String)>,
    unsent: &mut Vec<(String, String, String)>,
    uncertain: &mut Vec<(String, String, String)>,
    closed: &mut Vec<(String, String, bool)>,
    reported: &std::sync::atomic::AtomicBool,
) {
    reported.store(false, std::sync::atomic::Ordering::SeqCst);
    for (pairing_id, request_id) in std::mem::take(committed) {
        console.committed(&pairing_id, &request_id);
        if let ReplyFate::OnItsWay(until) = line.question_fate(&pairing_id, &request_id) {
            console.question_on_its_way(&pairing_id, &request_id, until);
            on_way.push((pairing_id, request_id));
        } else {
            line.forget_question(&pairing_id, &request_id);
        }
    }
    // One that is no longer open was answered, or its end is told below.
    on_way.retain(|key| {
        let fate = line.question_fate(&key.0, &key.1);
        let waits = asked.contains_key(key) && matches!(fate, ReplyFate::OnItsWay(_));
        if !waits {
            if asked.contains_key(key) && fate == ReplyFate::Ended(ReplyEnd::Relayed) {
                console.question_relayed(&key.0, &key.1);
            }
            line.forget_question(&key.0, &key.1);
        }
        waits
    });
    for (pairing_id, request_id, why) in std::mem::take(unsent) {
        console.unsent(&pairing_id, &request_id, &why);
        line.forget_question(&pairing_id, &request_id);
    }
    for (pairing_id, request_id, why) in std::mem::take(uncertain) {
        console.uncertain(&pairing_id, &request_id, &why);
        line.forget_question(&pairing_id, &request_id);
    }
    for (pairing_id, request_id, timed_out) in std::mem::take(closed) {
        console.question_closed(&pairing_id, &request_id, timed_out);
    }
}

/// The requester side's part of `expire`, on the fields it uses, so that it can also run
/// while the channel is taking in news: grants of a pairing that is gone end with it,
/// what is due ends, final statuses not handed off become owner lines (H5), and grants
/// that ended while a write of theirs was unconfirmed get their final report once every
/// such write has settled.
fn expire_agents_of<L: Line>(
    requester: &mut Requester,
    line: &L,
    events: &mut Vec<AgentEvent>,
    now: OffsetDateTime,
) {
    let gone: Vec<String> = requester
        .grants(now)
        .into_iter()
        .map(|g| g.peer)
        .filter(|p| line.gone(p))
        .collect();
    for pairing in gone {
        requester.pairing_gone(&pairing);
    }
    requester.expire(now);
    for request_id in requester.take_notices() {
        events.push(AgentEvent::NotHandedOff { request_id });
    }
    for end in requester.settled_reports(|q| line.settlement(q), now) {
        events.push(AgentEvent::GrantReport(end));
    }
}

/// The earliest deadline of the owner's own questions (waiting or asked) and of the
/// agent requester's. A free function, so that it can be read while the channel is in
/// use.
fn questions_due(
    asks: &[(String, Value)],
    asked: &std::collections::BTreeMap<(String, String), OffsetDateTime>,
    requester: &Requester,
) -> Option<OffsetDateTime> {
    asks.iter()
        .filter_map(|(_, message)| crate::inbox::expiry_of(message))
        .chain(asked.values().copied())
        .chain(requester.next_deadline())
        .min()
}

/// The owner's own questions, as `prune_questions` changes them.
struct Questions<'a> {
    asks: &'a mut Vec<(String, Value)>,
    asked: &'a mut std::collections::BTreeMap<(String, String), OffsetDateTime>,
    in_commit: &'a mut std::collections::BTreeSet<(String, String)>,
    maybe_sent: &'a mut std::collections::BTreeSet<(String, String)>,
    unsent: &'a mut Vec<(String, String, String)>,
    uncertain: &'a mut Vec<(String, String, String)>,
    /// Sent questions that went with their deadline or their pairing, unanswered, and
    /// whether it was the deadline (the pairing is still there).
    closed: &'a mut Vec<(String, String, bool)>,
    reported: &'a std::sync::atomic::AtomicBool,
}

/// The owner's own questions go at their deadline and with their pairing, like
/// everything else, and are not kept in memory beyond that. One still waiting to be
/// committed is told when it goes: as not sent, or, if a commit of it may have got past
/// the queue (interrupted, or with an uncertain outcome), as not known.
fn prune_questions(q: Questions<'_>, now: OffsetDateTime, gone: impl Fn(&str) -> bool) {
    let live = |pairing: &str, until: Option<OffsetDateTime>| {
        !gone(pairing) && until.is_some_and(|t| now < t)
    };
    let mut told = false;
    q.asks.retain(|(pairing, message)| {
        if live(pairing, crate::inbox::expiry_of(message)) {
            return true;
        }
        let key = (
            pairing.clone(),
            message["messageId"].as_str().unwrap_or_default().to_owned(),
        );
        let gone = gone(pairing);
        let maybe = q.in_commit.remove(&key) | q.maybe_sent.remove(&key);
        let (pairing_id, request_id) = key;
        if maybe {
            let why = if gone {
                "its pairing is no longer active"
            } else {
                "its deadline passed"
            };
            q.uncertain.push((pairing_id, request_id, why.to_owned()));
        } else {
            let why = if gone {
                "its pairing is no longer active"
            } else {
                "its deadline passed before it could be sent"
            };
            q.unsent.push((pairing_id, request_id, why.to_owned()));
        }
        told = true;
        false
    });
    // A question already sent that goes now (its deadline, or its pairing) is no longer
    // open: the console is told, so that it lets go of what it kept of it. Nothing is said
    // of whether it was sent: that was told when it was committed.
    let pending: std::collections::BTreeSet<(String, String)> = q
        .unsent
        .iter()
        .chain(q.uncertain.iter())
        .map(|(p, r, _)| (p.clone(), r.clone()))
        .collect();
    q.asked.retain(|(pairing, request), until| {
        if live(pairing, Some(*until)) {
            return true;
        }
        let key = (pairing.clone(), request.clone());
        if !pending.contains(&key) {
            q.closed.push((key.0, key.1, !gone(pairing)));
            told = true;
        }
        false
    });
    if told {
        q.reported.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Tells the console of one refusal, in the form its cause calls for.
fn tell_refused(
    console: &mut impl Console,
    key: &ItemKey,
    scope: Option<(String, String)>,
    no_rule: bool,
) {
    match scope {
        Some((request_type, project)) if no_rule => {
            console.refused_without_rule(key, &request_type, &project)
        }
        scope => console.refused(key, scope.as_ref().map(|(t, p)| (t.as_str(), p.as_str()))),
    }
}

/// The pairing everything waits for, and the project if its other side's leaving is missing.
type Waits = (String, Option<String>);

/// Tells once for which pairing everything waits, and once when that is over.
fn tell_waits(line: &impl Line, told: &mut Option<Waits>, console: &mut impl Console) {
    let now = line.waits_for().map(|id| (id, line.waits_left()));
    if now == *told {
        return;
    }
    match &now {
        Some((pairing_id, None)) => console.waits_for(pairing_id),
        Some((pairing_id, Some(project))) => console.waits_for_leaving(pairing_id, project),
        None => console.waits_no_more(),
    }
    *told = now;
}

/// One more time in a row that a leaving is missing, or none.
fn missed_again(line: &impl Line, missed: u32) -> u32 {
    match line.waits_left() {
        Some(_) => missed.saturating_add(1),
        None => 0,
    }
}

/// The replies with the owner's yes that a stopped loop still works on.
#[derive(Default)]
pub struct Unfinished {
    /// Not saved yet: one that is never saved is lost.
    pub unsaved: Vec<ItemKey>,
    /// Saved, and not confirmed by the relay.
    pub saved: Vec<ItemKey>,
}

/// Where the owner's commands come from and where the answers go.
pub trait Console {
    /// The next command; `None` when there will be no more. May be dropped before it
    /// finishes, and must not lose a command when that happens.
    fn next(&mut self) -> impl Future<Output = Option<Command>>;
    fn answer(&mut self, outcome: Outcome);
    /// The answer to [`Command::Summary`]. `open` gives, as (pairing, question ID), the questions
    /// this owner asked that can still be answered now: what closing the inbox would lose. It is
    /// looked up only by a console that calls it.
    fn summary(&mut self, held: Vec<HeldSummary>, _open: &dyn Fn() -> Vec<(String, String)>) {
        self.answer(Outcome::Summary(held));
    }
    /// What became of a reply: sent, refused, discarded (expired, or its pairing is
    /// gone), or uncertain (handed over, outcome not confirmed). Called once for each.
    fn settled(&mut self, _key: &ItemKey, _released: Released) {}
    /// An answer to a request this owner sent has arrived.
    fn arrived(&mut self, _arrival: Arrival) {}
    /// A request this owner asked to send was committed: it is stored encrypted and will
    /// be delivered (or deleted, undelivered, at its deadline). Called once for each, and
    /// only for a request that was committed.
    fn committed(&mut self, _pairing_id: &str, _request_id: &str) {}
    /// Told right after [`Console::committed`] if the relay has not confirmed the question yet;
    /// it can be tried until `until`.
    fn question_on_its_way(
        &mut self,
        _pairing_id: &str,
        _request_id: &str,
        _until: OffsetDateTime,
    ) {
    }
    /// The relay confirmed a question of which [`Console::question_on_its_way`] was told. It says
    /// nothing about the other side. Not called for one that ends without that.
    fn question_relayed(&mut self, _pairing_id: &str, _request_id: &str) {}
    /// A request this owner asked to send will not be sent.
    fn unsent(&mut self, _pairing_id: &str, _request_id: &str, _why: &str) {}
    /// A request this owner asked to send is no longer tried, and whether it was sent
    /// is not known: a commit of it may have got past the queue (it was interrupted, or
    /// its outcome was uncertain) before it expired or its pairing went.
    fn uncertain(&mut self, _pairing_id: &str, _request_id: &str, _why: &str) {}
    /// A question this owner sent is no longer open, unanswered: its deadline passed or its
    /// pairing went. Nothing more will come for it; what was kept of it can go.
    /// `timed_out`: its deadline passed while its pairing was still there.
    fn question_closed(&mut self, _pairing_id: &str, _request_id: &str, _timed_out: bool) {}
    /// A request was refused without anything being composed: the uniform refusal is
    /// owed to the peer. `scope` is the type and project of a well-formed request (for
    /// example one the rules refuse), and `None` for an invalid one, of which nothing is
    /// to be shown but the pairing.
    fn refused(&mut self, _key: &ItemKey, _scope: Option<(&str, &str)>) {}
    /// As [`Console::refused`], for a well-formed request that no rule covers: the owner
    /// has not allowed this contact this type and project.
    fn refused_without_rule(&mut self, key: &ItemKey, request_type: &str, project: &str) {
        self.refused(key, Some((request_type, project)));
    }
    /// Something the owner is told about the agent's use of its grants.
    fn agent_event(&mut self, _event: AgentEvent) {}
    /// The pairings and the owner's names for them, at the start and after every command,
    /// so that names are shown and resolved as they are now (Decision 015, 3).
    fn names(&mut self, _peers: &[Peer]) {}
    /// When the inbox opens, after the pairings: those that may ask for facts with each
    /// reply waiting for the owner (a needs-approval `fact.lookup` rule), once each, in
    /// the rules' order.
    fn may_ask(&mut self, _pairing_ids: &[String]) {}
    /// The hand-over of one or more refusals (or `unsupported` answers) was cut off after the
    /// take, or its outcome is not known. None is encrypted a second time. The same stored
    /// copy may still be sent to the relay, subject to expiry and revocation. Told once for all
    /// of them, without whose they were.
    fn refusals_uncertain(&mut self) {}
    /// The other side of a pairing confirmed it: its peer joined the pairing's room.
    fn joined(&mut self, _pairing_id: &str) {}
    /// A pairing is suspended: nothing is sent to it or accepted from it any more.
    /// `reason` is the agent's own text.
    fn suspended(&mut self, _pairing_id: &str, _reason: &str) {}
    /// So many messages were given up: their key did not come in time.
    fn given_up(&mut self, _how_many: usize) {}
    /// Something happened to a link the owner made (Decision 017).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news(&mut self, _news: crate::share::acts::LinkNews) {}
    /// [`Console::link_news`], with [`Channel::ended_place`] of a question that ended.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn link_news_of(&mut self, news: crate::share::acts::LinkNews, _place: Option<usize>) {
        self.link_news(news);
    }
    /// Nothing is sent to anybody or taken in, because the relay does not give the history of
    /// this pairing's room now. Told once; it is tried again by itself.
    fn waits_for(&mut self, _pairing_id: &str) {}
    /// The same, because the relay showed that the other side of this connection left, and does
    /// not show it in its place now.
    fn waits_for_leaving(&mut self, pairing_id: &str, _project: &str) {
        self.waits_for(pairing_id);
    }
    /// What [`Console::waits_for`] told is over.
    fn waits_no_more(&mut self) {}
    /// A reply was sent without asking the owner, under a binding of the facts it carries
    /// (answering without asking). Called in place of [`Console::settled`] for it.
    fn sent_without_asking(&mut self, key: &ItemKey) {
        self.settled(key, Released::Sent);
    }
    /// A reply is stored, and the relay has not confirmed it yet; it can be tried until `until`. Its end
    /// is told later: [`Console::settled`] if the relay confirms it, else
    /// [`Console::may_not_be_sent`]. Not called for one sent without asking.
    fn on_its_way(&mut self, _key: &ItemKey, _until: OffsetDateTime) {}
    /// A stored reply ended and the relay had not confirmed it, for this reason (never
    /// [`ReplyEnd::Relayed`]). The relay may have it all the same. `unasked`: it was to go out
    /// without asking the owner.
    fn may_not_be_sent(&mut self, key: &ItemKey, _why: ReplyEnd, _unasked: bool) {
        self.settled(key, Released::Uncertain);
    }
    /// Whether this console shows the owner, and nobody else, what became of the replies of an
    /// earlier run. Without it they are kept untold.
    fn shows_earlier(&self) -> bool {
        false
    }
    /// The replies of an earlier run, all at once, before each is told.
    fn earlier(&mut self, _all: &[Earlier]) {}
    /// A reply of an earlier run that still waits. Its end is told as for any other.
    fn earlier_waits(&mut self, _earlier: &Earlier, _until: OffsetDateTime) {}
    /// A reply of an earlier run that ended before this one began.
    fn earlier_ended(&mut self, _earlier: &Earlier, _why: ReplyEnd) {}
    /// Whether every line since this was last asked was written to the owner's own terminal. Only
    /// a console that knows says so: for any other, what became of a reply is kept as not told.
    fn all_written(&mut self) -> bool {
        false
    }
    /// The time of the owner's yes that stands for this reply, and which yes to this contact
    /// in that minute it was.
    fn yes_to(&self, _key: &ItemKey) -> Option<(OffsetDateTime, u32)> {
        None
    }
    /// Asked when the loop was told to stop: until when replies with the owner's yes may still
    /// be finished, counted from the moment the loop was stopped from outside. `None` for a
    /// stop that the owner typed: then nothing is finished, and nothing is given up.
    fn finish_until(&self) -> Option<tokio::time::Instant> {
        None
    }
    /// Polled while those replies are finished, for what the owner is told meanwhile; `left` is
    /// kept current. It decides nothing, and is dropped when that is over.
    fn finishing(&mut self, _left: &std::cell::RefCell<Unfinished>) -> impl Future<Output = ()> {
        std::future::ready(())
    }
    /// The loop was stopped from outside, and this reply, which had the owner's yes, was given
    /// up before any of it was taken: nothing of it was saved or sent, and it is destroyed.
    fn not_sent(&mut self, _key: &ItemKey) {}
    /// The loop ends now; nothing more is told after this.
    fn closing(&mut self) {}
    /// The contacts and projects whose replies go out without asking now, as (pairing,
    /// project): at the start and after every command.
    fn without_asking(&mut self, _bound: &[(String, String)]) {}
}

/// Tells the console what became of replies since it was last told. A committed reply is
/// told as sent only once the relay confirmed it, and as such if it went without asking.
fn tell_settled(
    desk: &mut Desk,
    on_way: &mut Vec<(ItemKey, bool)>,
    line: &impl Line,
    console: &mut impl Console,
) {
    tell_ended(on_way, line, console);
    for (key, released, unasked) in desk.take_finished_marked() {
        if released != Released::Sent {
            let _ = console.all_written();
            console.settled(&key, released);
            // Also where it is not known whether the relay has it: that was the one end told.
            if console.all_written() {
                line.told_reply(&key);
            }
            line.forget_reply(&key);
            continue;
        }
        match line.reply_fate(&key) {
            ReplyFate::OnItsWay(until) => {
                if !unasked {
                    console.on_its_way(&key, until);
                }
                on_way.push((key, unasked));
            }
            ReplyFate::Ended(end) => tell_end(&key, end, unasked, line, console),
        }
    }
    if desk.take_refusals_uncertain() {
        console.refusals_uncertain();
    }
}

/// Tells the end of every reply on its way that has one now.
fn tell_ended(on_way: &mut Vec<(ItemKey, bool)>, line: &impl Line, console: &mut impl Console) {
    on_way.retain(|(key, unasked)| match line.reply_fate(key) {
        ReplyFate::OnItsWay(_) => true,
        ReplyFate::Ended(end) => {
            tell_end(key, end, *unasked, line, console);
            false
        }
    });
}

/// The one last thing said of a committed reply.
fn tell_end(
    key: &ItemKey,
    end: ReplyEnd,
    unasked: bool,
    line: &impl Line,
    console: &mut impl Console,
) {
    let _ = console.all_written();
    match end {
        ReplyEnd::Relayed if unasked => console.sent_without_asking(key),
        ReplyEnd::Relayed => console.settled(key, Released::Sent),
        why => console.may_not_be_sent(key, why, unasked),
    }
    // Kept for the next start until the line is out: told twice rather than never.
    if console.all_written() {
        line.told_reply(key);
    }
    line.forget_reply(key);
}

/// Tells, at the start, what became of the replies of an earlier run.
fn tell_earlier(on_way: &mut Vec<(ItemKey, bool)>, line: &impl Line, console: &mut impl Console) {
    if !console.shows_earlier() {
        return;
    }
    let all = line.earlier();
    console.earlier(&all);
    for earlier in all {
        match earlier.fate {
            ReplyFate::OnItsWay(until) => {
                console.earlier_waits(&earlier, until);
                on_way.push((earlier.key, earlier.note.unasked));
            }
            ReplyFate::Ended(why) => {
                let _ = console.all_written();
                console.earlier_ended(&earlier, why);
                if console.all_written() {
                    line.told_earlier(&earlier);
                }
            }
        }
    }
}

/// The most refusals kept for [`Console::refused`] between two turns of the loop.
const MAX_REFUSALS_KEPT: usize = 64;

/// The most of the owner's own questions that may be open at one time, waiting to be
/// committed or waiting for an answer.
pub const MAX_QUESTIONS: usize = 64;

/// How long after a deadline a hand-over that the transport has taken may still go on (G12a).
const HAND_OVER_LIMIT: time::Duration = time::Duration::seconds(10);

/// How long the loop leaves the relay alone after it failed to answer.
const RELAY_PAUSE: time::Duration = time::Duration::seconds(5);

/// The longest it is left alone while a leaving that it showed is missing from its history.
const LEAVING_PAUSE: time::Duration = time::Duration::minutes(5);

/// How long the loop leaves the relay alone now. `missed`: how often in a row a leaving was
/// missing. It may stay so for good, so these tries grow ever rarer.
fn relay_pause(missed: u32) -> time::Duration {
    let doubled = 2_i32.saturating_pow(missed.saturating_sub(1).min(16));
    (RELAY_PAUSE * doubled).min(LEAVING_PAUSE)
}

pub struct Owner<A: AlertSurface, C: Channel> {
    rules: RuleTable,
    facts: MemoryFacts,
    /// Where a fact or a rule added in the session is written (Decision 015): without it,
    /// those commands are refused.
    files: Option<Box<dyn LocalFiles>>,
    markers: MarkerStore,
    desk: Desk,
    alerts: A,
    channel: C,
    line: C::Line,
    /// Committed replies whose end the console was not told yet, each with whether it goes
    /// without asking. At most as many as the line watches: every other one has an end.
    on_way: Vec<(ItemKey, bool)>,
    /// Questions of this owner that are committed and that the relay had not confirmed when
    /// that was last looked at. Each is in `asked`, so there are never more.
    asks_on_way: Vec<(String, String)>,
    /// Requests of this owner that are not committed yet.
    asks: Vec<(String, Value)>,
    /// Requests of this owner that were committed and may still be answered, as
    /// (pairing, request ID) with the request's deadline. Only an answer that matches
    /// one of these is passed to the console.
    asked: std::collections::BTreeMap<(String, String), OffsetDateTime>,
    /// Requests that will not be sent, until the console is told.
    unsent: Vec<(String, String, String)>,
    /// The owner's own requests committed since the console was last told.
    committed: Vec<(String, String)>,
    /// Requests no longer tried whose sending is not known, until the console is told.
    uncertain: Vec<(String, String, String)>,
    /// Sent questions that went unanswered, until the console is told.
    closed_asks: Vec<(String, String, bool)>,
    /// Requests whose commit is under way, as (pairing, request ID). One still here when
    /// the next attempt starts was dropped mid-commit and may have got past the queue.
    in_commit: std::collections::BTreeSet<(String, String)>,
    /// Requests a commit of which may have got past the queue (interrupted, or with an
    /// uncertain outcome) and that have not been committed since.
    maybe_sent: std::collections::BTreeSet<(String, String)>,
    /// Set when a report about the owner's own requests is waiting for the console, so
    /// that the loop takes a turn and tells it at once.
    asks_reported: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// With each, whether it was refused because no rule covers it.
    refused: Vec<(ItemKey, crate::inbox::Reached, bool)>,
    clock: std::rc::Rc<dyn Fn() -> OffsetDateTime>,
    task_ids: Box<dyn FnMut() -> String>,
    /// The agent requester interface: templates, grants, handles (in memory only).
    requester: Requester,
    /// The UID grants are made for: the configured harness account. `None` when no
    /// endpoint is served; then no grant can be made.
    harness_uid: Option<u32>,
    /// Live sessions of the endpoint, each with the flag its connection clears.
    sessions: std::collections::BTreeMap<u64, std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Set from the moment an agent's take was allowed until its commit returns: the
    /// loop does not drop that commit for anything but a deadline.
    agent_taking: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The take whose commit has not returned yet. Set inside the take itself, so that
    /// if the commit is dropped after the take (a deadline won), the next turn knows the
    /// ask was taken and must never be taken again (G6).
    in_take: std::cell::RefCell<Option<(crate::requester::Take, String)>>,
    agent_events: Vec<AgentEvent>,
    /// The endpoint's calls, until the loop takes them.
    agent_calls: Option<tokio::sync::mpsc::UnboundedReceiver<AgentCall>>,
}

impl<A: AlertSurface, C: Channel> Owner<A, C> {
    /// `clock` is read afresh for every decision. `task_ids` supplies the ID of each
    /// composed reply; it should be random, since it is sent. The owner takes the
    /// channel: from here on nothing else sends on it or revokes on it.
    pub fn new(
        rules: RuleTable,
        facts: MemoryFacts,
        markers: MarkerStore,
        alerts: A,
        channel: C,
        clock: impl Fn() -> OffsetDateTime + 'static,
        task_ids: impl FnMut() -> String + 'static,
    ) -> Self {
        let line = channel.line();
        let mut desk = Desk::default();
        desk.share_owed_count(line.owed_count());
        Self {
            rules,
            facts,
            markers,
            desk,
            alerts,
            line,
            on_way: Vec::new(),
            asks_on_way: Vec::new(),
            asks: Vec::new(),
            asked: std::collections::BTreeMap::new(),
            unsent: Vec::new(),
            committed: Vec::new(),
            uncertain: Vec::new(),
            closed_asks: Vec::new(),
            in_commit: Default::default(),
            maybe_sent: Default::default(),
            asks_reported: Default::default(),
            refused: Vec::new(),
            channel,
            clock: std::rc::Rc::new(clock),
            task_ids: Box::new(task_ids),
            requester: Requester::new(Templates::default(), crate::requester::os_random),
            harness_uid: None,
            sessions: std::collections::BTreeMap::new(),
            agent_taking: std::sync::Arc::default(),
            in_take: std::cell::RefCell::new(None),
            agent_events: Vec::new(),
            agent_calls: None,
            files: None,
        }
    }

    /// Lets the session add facts and rules: each is written with `files` first, and only
    /// then used (Decision 015).
    pub fn with_files(mut self, files: Box<dyn LocalFiles>) -> Self {
        self.files = Some(files);
        self
    }

    /// Serves the agent requester interface for `harness_uid`, with these templates,
    /// taking calls from `calls` (the endpoint). Must be called before the loop runs;
    /// grants and handles start empty. The calls are served by the loop, one at a time,
    /// beside the owner's commands.
    pub fn serve_agents(
        &mut self,
        requester: Requester,
        harness_uid: u32,
        calls: tokio::sync::mpsc::UnboundedReceiver<AgentCall>,
    ) {
        self.requester = requester;
        self.harness_uid = Some(harness_uid);
        self.agent_calls = Some(calls);
    }

    /// Serves one agent call outside the loop (for programs that do not run
    /// [`Owner::run`], and for tests).
    pub fn agent(&mut self, call: AgentCall) {
        self.serve_agent(call);
    }

    pub fn requester(&self) -> &Requester {
        &self.requester
    }

    pub fn alerts(&self) -> &A {
        &self.alerts
    }

    /// The channel, to look at. It cannot be changed from outside the owner.
    pub fn channel(&self) -> &C {
        &self.channel
    }

    pub fn held(&self) -> impl Iterator<Item = &ItemKey> {
        self.desk.held()
    }

    pub fn review(&self, key: &ItemKey) -> Result<Review, ReleaseError> {
        self.desk.review(key)
    }

    /// See [`Desk::owed`].
    pub fn owed(&self) -> Vec<(ItemKey, crate::release::Answer, OffsetDateTime)> {
        self.desk.owed()
    }

    /// See [`Desk::answer_in_hand`].
    pub fn answer_in_hand(&self) -> bool {
        self.desk.answer_in_hand()
    }

    pub fn next_expiry(&self) -> Option<OffsetDateTime> {
        self.desk.next_expiry()
    }

    /// Tells the console what became of the owner's own questions since it was last told:
    /// committed, not sent, or not known.
    fn tell_asks(&mut self, console: &mut impl Console) {
        tell_asks_of(
            console,
            &self.line,
            &self.asked,
            &mut self.asks_on_way,
            &mut self.committed,
            &mut self.unsent,
            &mut self.uncertain,
            &mut self.closed_asks,
            &self.asks_reported,
        );
    }

    /// Destroys every held reply whose deadline is reached or whose pairing is revoked
    /// or halted. Local: nothing is sent and the channel is not used.
    pub fn expire(&mut self) -> Vec<ItemKey> {
        let now = (self.clock)();
        let mut destroyed = self.desk.expire(now);
        destroyed.extend(self.desk.discard(|pairing| self.line.gone(pairing)));
        // The owner's own questions, waiting or asked, go at their deadline and with
        // their pairing, like everything else.
        let line = &self.line;
        prune_questions(
            Questions {
                asks: &mut self.asks,
                asked: &mut self.asked,
                in_commit: &mut self.in_commit,
                maybe_sent: &mut self.maybe_sent,
                unsent: &mut self.unsent,
                uncertain: &mut self.uncertain,
                closed: &mut self.closed_asks,
                reported: &self.asks_reported,
            },
            now,
            |pairing| line.gone(pairing),
        );
        self.expire_agents(now);
        destroyed
    }

    /// The requester side's part of `expire`: grants of a pairing that is gone end with
    /// it, and what is due ends.
    fn expire_agents(&mut self, now: OffsetDateTime) {
        expire_agents_of(&mut self.requester, &self.line, &mut self.agent_events, now);
    }

    /// Final statuses that were not handed off become owner lines (H5).
    fn agent_notices(&mut self) {
        for request_id in self.requester.take_notices() {
            self.agent_events
                .push(AgentEvent::NotHandedOff { request_id });
        }
    }

    /// The owner's questions not yet committed (their text is held in memory).
    pub fn pending_questions(&self) -> usize {
        self.asks.len()
    }

    /// The earliest deadline of the owner's own questions, waiting or asked.
    fn asks_due(&self) -> Option<OffsetDateTime> {
        questions_due(&self.asks, &self.asked, &self.requester)
    }

    /// Passes on only an answer to a question this owner asked that peer and that has
    /// not expired; the reply ends the question. Anything else is dropped unseen.
    ///
    /// A reply proves that its question reached the peer. A question still waiting to
    /// be committed (its commit uncertain or interrupted) is settled by it: it is no
    /// longer tried, and it is told as committed, before the reply is shown.
    fn solicited(&mut self, arrival: &Arrival) -> bool {
        let key = (arrival.pairing_id.clone(), arrival.in_reply_to.clone());
        let now = (self.clock)();
        match self.asked.get(&key) {
            Some(until) if now < *until => {
                if arrival.task.is_some() {
                    self.asked.remove(&key);
                }
                let waiting = self.asks.len();
                self.asks.retain(|(pairing, message)| {
                    !(*pairing == key.0 && message["messageId"].as_str() == Some(&key.1))
                });
                self.in_commit.remove(&key);
                self.maybe_sent.remove(&key);
                if self.asks.len() < waiting {
                    self.committed.push(key);
                }
                true
            }
            _ => false,
        }
    }

    /// Puts every held reply through the gate on current state and a fresh clock reading.
    /// Each reply is settled on its own; a failure for one does not stop the others.
    pub async fn settle(&mut self) -> Settled {
        self.expire();
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        let settled = self.desk.reevaluate(&world, &mut self.channel).await;
        self.send_asks().await;
        self.send_agent_asks().await;
        settled
    }

    /// Takes the agent's accepted asks, oldest first (agent requester G5, G6). Each is
    /// checked again at its take, on a fresh clock; a take that was allowed is never
    /// repeated. Stops at the first ask the relay could not take now.
    async fn send_agent_asks(&mut self) {
        self.recover_dropped_take();
        loop {
            // As in `send_asks`: before each take.
            crate::release::GiveWay::default().await;
            let Some(take) = self.requester.next_take() else {
                return;
            };
            let live = |sessions: &std::collections::BTreeMap<
                u64,
                std::sync::Arc<std::sync::atomic::AtomicBool>,
            >,
                        s: u64| {
                sessions
                    .get(&s)
                    .is_some_and(|f| f.load(std::sync::atomic::Ordering::SeqCst))
            };
            let now = (self.clock)();
            let active = !self.line.gone(&take.pairing);
            if !self
                .requester
                .may_take(&take.handle, now, |s| live(&self.sessions, s), active)
            {
                self.requester.never_taken(&take.handle, now);
                continue;
            }
            let result = {
                let (requester, sessions, clock, line, in_take) = (
                    &self.requester,
                    &self.sessions,
                    &self.clock,
                    &self.line,
                    &self.in_take,
                );
                let taking = self.agent_taking.clone();
                let check = |queue_id: &str| {
                    let ok = requester.may_take(
                        &take.handle,
                        clock(),
                        |s| live(sessions, s),
                        !line.gone(&take.pairing),
                    );
                    if ok {
                        // From this moment the ask is taken, whatever becomes of the
                        // commit: recorded before any of its later work can be dropped,
                        // with the queue identifier its event will have.
                        *in_take.borrow_mut() = Some((take.clone(), queue_id.to_owned()));
                        taking.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    ok
                };
                self.channel
                    .request_once(&take.pairing, &take.message, check)
                    .await
            };
            // The commit returned: its result is known, nothing is left to recover.
            let was_taken = self.in_take.borrow_mut().take().is_some();
            self.agent_taking
                .store(false, std::sync::atomic::Ordering::SeqCst);
            let now = (self.clock)();
            if was_taken {
                self.requester.taken(&take.handle);
            }
            match result {
                TakeResult::Stored(queue_id) => self.requester.stored(&take, queue_id),
                TakeResult::Failed(queue_id) => {
                    // The write may still be confirmed: the queue decides, not this.
                    self.requester.unsettled(&take, queue_id);
                    self.agent_events.push(AgentEvent::Uncertain {
                        request_id: take.request_id.clone(),
                    });
                }
                TakeResult::Declined | TakeResult::NotTaken(Unsent::Never(_)) => {
                    self.requester.never_taken(&take.handle, now);
                }
                TakeResult::NotTaken(Unsent::NotNow(_) | Unsent::Uncertain(_)) => {
                    self.requester.not_taken_now(&take.handle);
                    return;
                }
            }
        }
    }

    /// A commit that was dropped after its take (the loop gives way to a deadline even
    /// then) left its take behind. The ask is never taken again: its outcome is not
    /// known, and the owner is told (G6).
    fn recover_dropped_take(&mut self) {
        let Some((take, queue_id)) = self.in_take.borrow_mut().take() else {
            return;
        };
        self.agent_taking
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.requester.taken(&take.handle);
        // Its write may have been sent to the store before the commit was dropped, and
        // may yet be confirmed: the queue identifier is kept for the grant's report.
        self.requester.unsettled(&take, queue_id);
        self.agent_events.push(AgentEvent::Uncertain {
            request_id: take.request_id,
        });
    }

    fn session_live(&self, session: u64) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|f| f.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Serves one call of the agent harness. Nothing here waits for the relay.
    fn serve_agent(&mut self, call: AgentCall) {
        self.expire();
        let now = (self.clock)();
        let AgentCall {
            session,
            caller_uid,
            request,
            reply,
        } = call;
        // Only the configured harness account is ever served (AR3).
        let permitted_caller = self.harness_uid == Some(caller_uid);
        let answer = match request {
            AgentRequest::Opened(flag) => {
                if permitted_caller {
                    self.sessions.insert(session, flag);
                }
                return;
            }
            AgentRequest::Ended => {
                self.sessions.remove(&session);
                self.requester.end_session(session);
                self.agent_notices();
                return;
            }
            AgentRequest::Undelivered { handle } => {
                self.requester.undelivered(caller_uid, session, &handle);
                self.agent_notices();
                return;
            }
            AgentRequest::Delivered { handle } => {
                if let Some((request_id, true)) =
                    self.requester.delivered(caller_uid, session, &handle)
                {
                    self.agent_events.push(AgentEvent::HandedOff { request_id });
                }
                return;
            }
            _ if !permitted_caller || !self.session_live(session) => {
                AgentReply::Error(AgentError::NotPermitted)
            }
            AgentRequest::Grants => AgentReply::Grants(self.requester.grants_for(caller_uid, now)),
            AgentRequest::Ask {
                grant,
                template,
                inputs,
            } => {
                let line = &self.line;
                let peers = self.channel.peers();
                let active = |p: &str| {
                    !line.gone(p)
                        && peers
                            .iter()
                            .any(|peer| peer.pairing_id == p && peer.state == "active")
                };
                let open_elsewhere = self.asks.len() + self.asked.len();
                match self.requester.ask(
                    caller_uid,
                    session,
                    &grant,
                    &template,
                    &inputs,
                    now,
                    active,
                    open_elsewhere,
                    MAX_QUESTIONS,
                ) {
                    Ok((handle, expires_at)) => {
                        if let Some((grant, pairing_id, request_id)) =
                            self.requester.describe_handle(&handle)
                        {
                            let t = self.requester.templates().get(&template);
                            let purpose = self
                                .requester
                                .grants(now)
                                .into_iter()
                                .find(|g| g.id == grant)
                                .map(|g| g.purpose)
                                .unwrap_or_default();
                            self.agent_events.push(AgentEvent::Asked {
                                grant,
                                pairing_id,
                                request_type: t.map(|t| t.request_type.clone()).unwrap_or_default(),
                                project: t.map(|t| t.project.clone()).unwrap_or_default(),
                                request_id,
                                template: template.clone(),
                                purpose,
                            });
                        }
                        AgentReply::Asked { handle, expires_at }
                    }
                    Err(e) => AgentReply::Error(e),
                }
            }
            // Handed off only when the endpoint confirms the write (Delivered).
            AgentRequest::Answer { handle } => {
                match self.requester.answer(caller_uid, session, &handle, now) {
                    Ok((status, Some(gate))) => AgentReply::Final { status, gate },
                    Ok((status, None)) => AgentReply::Answer(status),
                    Err(e) => AgentReply::Error(e),
                }
            }
        };
        if let Some(reply) = reply {
            let _ = reply.send(answer);
        }
    }

    /// Commits the owner's own requests that are waiting. One that cannot be committed
    /// now stays and is tried again; one that never can be is reported.
    async fn send_asks(&mut self) {
        for _ in 0..self.asks.len() {
            // The caller looks at what fell due before anything else is handed over.
            crate::release::GiveWay::default().await;
            let Some((pairing_id, message)) = self.asks.first().cloned() else {
                return;
            };
            let key = (
                pairing_id.clone(),
                message["messageId"].as_str().unwrap_or_default().to_owned(),
            );
            // A commit of this request still marked as under way was dropped before its
            // outcome was seen: it may have got past the queue.
            if !self.in_commit.insert(key.clone()) {
                self.maybe_sent.insert(key.clone());
            }
            let committed = self.channel.request(&pairing_id, &message).await;
            self.in_commit.remove(&key);
            // Only now is it taken off the list: if this was dropped half-way, the
            // request is committed again, and the peer treats the two as one.
            let asked = self.asks.remove(0);
            match committed {
                Ok(()) => {
                    self.maybe_sent.remove(&key);
                    self.committed.push(key);
                    self.asks_reported
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                Err(Unsent::NotNow(_)) => self.asks.push(asked),
                Err(Unsent::Uncertain(_)) => {
                    self.maybe_sent.insert(key);
                    self.asks.push(asked);
                }
                Err(Unsent::Never(why)) => {
                    // It will never be sent now, so it will never be answered.
                    self.asked.remove(&key);
                    let (pairing_id, request_id) = key;
                    if self
                        .maybe_sent
                        .remove(&(pairing_id.clone(), request_id.clone()))
                    {
                        self.uncertain.push((pairing_id, request_id, why));
                    } else {
                        self.unsent.push((pairing_id, request_id, why));
                    }
                    self.asks_reported
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
    }

    /// To be called when the owner's program starts. Stored ciphertext that fell due
    /// while nothing was running is deleted; that needs no relay. (Held replies are in
    /// memory only: a program that starts has none.)
    pub async fn start(&mut self) -> Settled {
        self.expire();
        self.line.prune().await;
        self.settle().await
    }

    /// P7 and G1 in one call: the pairing is revoked, and what was held or stored for it
    /// is gone when this returns. Returns the held replies that were destroyed.
    pub async fn revoke(&mut self, pairing_id: &str) -> Result<Vec<ItemKey>, OwnerError> {
        let revoked = self.channel.revoke(pairing_id).await;
        self.requester.pairing_gone(pairing_id);
        // Whatever the channel reported: what is held for a pairing that is gone is
        // destroyed, its stored ciphertext is deleted, and the rest is settled.
        let destroyed = self.expire();
        self.line.prune().await;
        self.settle().await;
        revoked.map_err(OwnerError::Channel)?;
        Ok(destroyed)
    }

    /// Offers stored ciphertext to the relay, after deleting what is due. The loop does
    /// this by itself.
    pub async fn deliver(&mut self) -> Result<(), OwnerError> {
        self.line.deliver().await.map_err(OwnerError::Channel)
    }

    /// One round with the relay: offers stored ciphertext, waits for news, takes it in,
    /// answers the requests in it, and settles what is held. A pairing that the news
    /// halted has lost its held replies when this returns. For programs that do not
    /// run [`Owner::run`]; nothing here keeps a deadline while it waits.
    pub async fn sync(&mut self) -> Result<Vec<Answer>, OwnerError> {
        let held = self.line.waits_to_send();
        let _ = self.line.deliver().await;
        let news = self.line.wait().await.map_err(OwnerError::Channel)?;
        let taken = self.channel.take_in(news).await;
        self.line.prune().await;
        self.owe_unsupported();
        let answers = self.answer_all(taken.as_deref().unwrap_or_default()).await;
        self.settle().await;
        taken.map_err(OwnerError::Channel)?;
        if held {
            // What waited for the first news after opening.
            let _ = self.line.deliver().await;
        }
        Ok(answers)
    }

    async fn answer_all(&mut self, requests: &[Incoming]) -> Vec<Answer> {
        let mut answers = Vec::new();
        for request in requests {
            // A request that cannot be handled gets no response (8.2).
            if let Ok(answer) = self.on_request(&request.pairing_id, &request.message).await {
                answers.push(answer);
            }
        }
        answers
    }

    // ---- the live process -----------------------------------------------------------------

    /// The owner's live process. Until the console closes or sends [`Command::Stop`]:
    ///
    /// - a held reply is destroyed when its deadline is reached, and stored ciphertext
    ///   is deleted at its deadline, without any action and whatever the relay does;
    /// - when a pairing is halted or revoked, its held replies and its stored
    ///   ciphertext go at that moment, also in the middle of other work;
    /// - a command is served as soon as it is given;
    /// - listening to the relay, delivering stored ciphertext and handing over held
    ///   replies go on side by side: none of them waits for another;
    /// - the timer follows every change of what is held and what is stored.
    ///
    /// `sleep_until` is the caller's timer. It must not return before its time.
    pub async fn run<K: Console, S: Future<Output = ()>>(
        &mut self,
        console: &mut K,
        sleep_until: impl Fn(OffsetDateTime) -> S,
    ) {
        enum Woke<N> {
            Command(Option<Command>),
            Agent(Option<AgentCall>),
            News(Result<N, String>),
            Due,
            Pause,
            NotDelivered,
            Settled,
        }
        console.names(&self.channel.peers());
        console.without_asking(&self.bound_without_asking());
        console.may_ask(&self.askers());
        let line = self.line.clone();
        tell_earlier(&mut self.on_way, &line, console);
        let mut held = self.desk.deadlines();
        let mut outcomes = self.desk.outcomes();
        let committing = self.desk.committing();
        let agent_taking = self.agent_taking.clone();
        // The endpoint's calls. When it closes, no more are awaited.
        let mut calls = self.agent_calls.take();
        // The relay is left alone until these times after it failed to answer.
        let mut listen_after: Option<OffsetDateTime> = None;
        // The pairing the owner was told that everything waits for.
        let mut waits: Option<Waits> = None;
        // How often in a row it waited because a leaving is missing.
        let mut missed: u32 = 0;
        let mut deliver_after: Option<OffsetDateTime> = None;
        loop {
            // The queue's version is read before anything below asks the queue about a
            // grant's report, so that a change in between still ends the wait.
            let stored_seen = line.version();
            // A take whose commit was dropped last turn is settled first: never again.
            self.recover_dropped_take();
            // What is due is destroyed first: held replies, then stored ciphertext.
            // Neither needs the relay.
            self.owe_unsupported();
            self.expire();
            line.begin_prune();
            outcomes.borrow_and_update();
            tell_settled(&mut self.desk, &mut self.on_way, &line, console);
            // Suspended pairings: at the first turn every one, then each new one, once.
            for (pairing_id, reason) in self.channel.suspended() {
                console.suspended(&pairing_id, &reason);
            }
            match self.channel.given_up() {
                0 => {}
                some => console.given_up(some),
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            self.channel.end_due((self.clock)()).await;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            for news in self.channel.link_news() {
                let place = match &news {
                    crate::share::acts::LinkNews::Tells(t)
                        if matches!(t.what, crate::share::asking::Stands::Over(_)) =>
                    {
                        self.channel.ended_place(&t.id, &t.question)
                    }
                    _ => None,
                };
                console.link_news_of(news, place);
            }
            self.tell_asks(console);
            for (key, scope, no_rule) in std::mem::take(&mut self.refused) {
                tell_refused(console, &key, scope, no_rule);
            }
            for event in std::mem::take(&mut self.agent_events) {
                console.agent_event(event);
            }
            let now = (self.clock)();
            listen_after = listen_after.filter(|t| now < *t);
            deliver_after = deliver_after.filter(|t| now < *t);
            let asks_due = self.others_due();
            let reporting = self.requester.reports_pending();
            let on_way: Vec<ItemKey> = self.on_way.iter().map(|(key, _)| key.clone()).collect();
            let asks_on_way = self.asks_on_way.clone();
            let woke = {
                // Once the transport has taken a reply's or an answer's bytes, what remains of
                // that hand-over is local work.
                let taken = || {
                    committing.load(std::sync::atomic::Ordering::SeqCst)
                        || agent_taking.load(std::sync::atomic::Ordering::SeqCst)
                };
                let held_now = held.clone();
                let due = wake_at_deadlines(&mut held, &line, asks_due, &sleep_until);
                let pause = async {
                    match [listen_after, deliver_after].into_iter().flatten().min() {
                        Some(t) => sleep_until(t).await,
                        None => std::future::pending().await,
                    }
                };
                let news = async {
                    if listen_after.is_some() {
                        std::future::pending::<()>().await;
                    }
                    line.wait().await
                };
                // Delivers, and delivers again whenever something new is stored.
                let delivering = async {
                    if deliver_after.is_some() {
                        std::future::pending::<()>().await;
                    }
                    loop {
                        let seen = line.version();
                        if line.deliver().await.is_err() {
                            return;
                        }
                        line.changed_since(seen).await;
                    }
                };
                // A report about the owner's own questions (committed, or not sent) is
                // a reason for a turn, so that the console is told at once.
                let asks_reported = self.asks_reported.clone();
                let clock = self.clock.clone();
                // What is held goes through the gate on every turn: an approved reply
                // that could not be handed over before is handed over now.
                let settling = self.settle();
                let reported = outcomes.changed();
                // While a grant's final report waits for a write, a change of what is
                // stored is a reason for a turn (G7). So is the end of a reply or a question on its way, but
                // no other change: a turn drops the delivery that is under way.
                let stored_changed = async {
                    let ended = |key: &ItemKey| matches!(line.reply_fate(key), ReplyFate::Ended(_));
                    let arrived = |key: &(String, String)| {
                        matches!(line.question_fate(&key.0, &key.1), ReplyFate::Ended(_))
                    };
                    let mut seen = stored_seen;
                    loop {
                        line.changed_since(seen).await;
                        seen = line.version();
                        if reporting || on_way.iter().any(ended) || asks_on_way.iter().any(arrived)
                        {
                            return;
                        }
                    }
                };
                // `recv` may be dropped and called again without losing a call.
                let call = async {
                    match calls.as_mut() {
                        Some(calls) => calls.recv().await,
                        None => std::future::pending().await,
                    }
                };
                let (mut due, mut pause, mut command, mut call, mut stored_changed) = (
                    pin!(due),
                    pin!(pause),
                    pin!(console.next()),
                    pin!(call),
                    pin!(stored_changed),
                );
                let (mut news, mut delivering, mut settling, mut reported) =
                    (pin!(news), pin!(delivering), pin!(settling), pin!(reported));
                let mut settled = false;
                // The earliest deadline that is reached now, if any: the actual one, however
                // late this looks at it. A pairing that is gone counts as due at once.
                let overdue = || {
                    [*held_now.borrow(), line.next_deadline(), asks_due]
                        .into_iter()
                        .flatten()
                        .min()
                        .filter(|due| clock() >= *due)
                };
                // While a hand-over is taken and something is due: its limit, and the timer.
                let mut limit: Option<(OffsetDateTime, std::pin::Pin<Box<S>>)> = None;
                std::future::poll_fn(|cx| {
                    // The timer wakes this. What counts is the clock, read at each step: a timer
                    // that fires late moves no deadline.
                    let _: Poll<()> = due.as_mut().poll(cx);
                    let over = overdue();
                    // From the take until the hand-over ends nothing stops it: not a command,
                    // news, a pause, an outcome reported earlier in the same pass, nor a
                    // deadline of anything else. A reply dropped then would be lost as
                    // uncertain. What is left of it is local work. It is given up only if it
                    // has not ended at the limit, counted from the earliest deadline that was
                    // reached (G12a); that is looked at before the work goes on.
                    if !settled && taken() {
                        if let Some(until) = over.map(|due| due + HAND_OVER_LIMIT) {
                            if clock() >= until {
                                return Poll::Ready(Woke::Due);
                            }
                            if limit.as_ref().is_none_or(|(at, _)| until < *at) {
                                limit = Some((until, Box::pin(sleep_until(until))));
                            }
                            if let Some((_, timer)) = limit.as_mut() {
                                // Ready only at the limit, which the next step finds.
                                if timer.as_mut().poll(cx).is_ready() {
                                    limit = None;
                                    cx.waker().wake_by_ref();
                                }
                            }
                        }
                        if settling.as_mut().poll(cx).is_ready() {
                            settled = true;
                        } else if taken() {
                            return Poll::Pending;
                        }
                    }
                    // What fell due, also during that work, is destroyed before anything else
                    // is taken or delivered.
                    if overdue().is_some() {
                        return Poll::Ready(Woke::Due);
                    }
                    if pause.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(Woke::Pause);
                    }
                    // A command that is ready (a revocation, say) comes before any new
                    // hand-over is started.
                    if let Poll::Ready(c) = command.as_mut().poll(cx) {
                        return Poll::Ready(Woke::Command(c));
                    }
                    if let Poll::Ready(c) = call.as_mut().poll(cx) {
                        return Poll::Ready(Woke::Agent(c));
                    }
                    if stored_changed.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(Woke::Settled);
                    }
                    if !settled && settling.as_mut().poll(cx).is_ready() {
                        settled = true;
                    }
                    // A hand-over taken in this very poll is not given up either.
                    if !settled && taken() {
                        return Poll::Pending;
                    }
                    // Something was sent, refused or destroyed, perhaps while the rest
                    // of the pass is still waiting: the console is told at the start
                    // of the next turn, which begins now.
                    if reported.as_mut().poll(cx).is_ready()
                        || asks_reported.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        return Poll::Ready(Woke::Settled);
                    }
                    if overdue().is_some() {
                        return Poll::Ready(Woke::Due);
                    }
                    if delivering.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(Woke::NotDelivered);
                    }
                    if let Poll::Ready(n) = news.as_mut().poll(cx) {
                        return Poll::Ready(Woke::News(n));
                    }
                    Poll::Pending
                })
                .await
            };
            match woke {
                Woke::Due | Woke::Pause | Woke::Settled => {}
                Woke::NotDelivered => deliver_after = Some((self.clock)() + RELAY_PAUSE),
                Woke::Command(None | Some(Command::Stop)) => {
                    let unsaved = self.finish_approved(console, &sleep_until).await;
                    tell_settled(&mut self.desk, &mut self.on_way, &line, console);
                    self.tell_asks(console);
                    for (key, scope, no_rule) in std::mem::take(&mut self.refused) {
                        tell_refused(console, &key, scope, no_rule);
                    }
                    for event in std::mem::take(&mut self.agent_events) {
                        console.agent_event(event);
                    }
                    for key in &unsaved {
                        console.not_sent(key);
                    }
                    console.closing();
                    line.told_is_stored().await;
                    // The endpoint's calls stay with the owner, for a later loop.
                    self.agent_calls = calls;
                    return;
                }
                Woke::Agent(None) => calls = None,
                Woke::Agent(Some(call)) => self.serve_agent(call),
                Woke::Command(Some(command)) => {
                    // No command waits for the relay: it changes local state, and the
                    // hand-overs that follow from it are made by `settle`, beside
                    // listening, on the next turn. What was settled in the meantime is told
                    // first: a command's answer (quit's warning) may speak of what is not.
                    tell_settled(&mut self.desk, &mut self.on_way, &line, console);
                    self.tell_asks(console);
                    let approved = match &command {
                        Command::Approve { key, .. } => Some(key.clone()),
                        _ => None,
                    };
                    let outcome = self.execute(command).await;
                    // It may have ended just what everything waits for.
                    if missed > 0 {
                        missed = 0;
                        let soon = (self.clock)() + RELAY_PAUSE;
                        listen_after = listen_after.map(|at| at.min(soon));
                    }
                    console.names(&self.channel.peers());
                    console.without_asking(&self.bound_without_asking());
                    let approved = approved.filter(|_| matches!(outcome, Outcome::Decided));
                    match outcome {
                        Outcome::Summary(held) => {
                            console.summary(held, &|| {
                                let now = (self.clock)();
                                let open = self.asked.iter().filter(|((pairing, _), until)| {
                                    now < **until && !self.line.gone(pairing)
                                });
                                open.map(|(key, _)| key.clone()).collect()
                            });
                        }
                        outcome => console.answer(outcome),
                    }
                    if let Some(key) = approved {
                        if let Some((at, nth)) = console.yes_to(&key) {
                            self.desk.note_yes(&key, at, nth);
                        }
                    }
                }
                Woke::News(Err(_)) => {
                    missed = missed_again(&line, missed);
                    listen_after = Some((self.clock)() + relay_pause(missed));
                    tell_waits(&line, &mut waits, console);
                }
                Woke::News(Ok(news)) => {
                    // Taking in is not interrupted. It uses only the channel, so the
                    // desk and the line stay free. Whenever a deadline is reached, or
                    // the line reports a change (a pairing halted by this very news,
                    // ciphertext stored by it), held replies and stored ciphertext that
                    // are due are destroyed while the taking-in goes on.
                    let taken = {
                        let mut taking = pin!(self.channel.take_in(news));
                        loop {
                            let seen = line.version();
                            // Read again on each pass: a deadline that was reached and
                            // acted on must not wake this loop again at once.
                            let asks_due = questions_due(&self.asks, &self.asked, &self.requester);
                            let woken = {
                                let due = reached(&mut held, &line, asks_due, &sleep_until);
                                let changed = line.changed_since(seen);
                                let (mut due, mut changed) = (pin!(due), pin!(changed));
                                std::future::poll_fn(|cx| {
                                    if let Poll::Ready(taken) = taking.as_mut().poll(cx) {
                                        return Poll::Ready(Some(taken));
                                    }
                                    if due.as_mut().poll(cx).is_ready()
                                        || changed.as_mut().poll(cx).is_ready()
                                    {
                                        return Poll::Ready(None);
                                    }
                                    Poll::Pending
                                })
                                .await
                            };
                            if let Some(taken) = woken {
                                break taken;
                            }
                            let now = (self.clock)();
                            owe_staged(&mut self.desk, &line, now);
                            self.desk.expire(now);
                            self.desk.discard(|pairing| line.gone(pairing));
                            // The owner's own questions, too (their text is in memory), with
                            // the same reports as `expire`.
                            prune_questions(
                                Questions {
                                    asks: &mut self.asks,
                                    asked: &mut self.asked,
                                    in_commit: &mut self.in_commit,
                                    maybe_sent: &mut self.maybe_sent,
                                    unsent: &mut self.unsent,
                                    uncertain: &mut self.uncertain,
                                    closed: &mut self.closed_asks,
                                    reported: &self.asks_reported,
                                },
                                now,
                                |pairing| line.gone(pairing),
                            );
                            // The agent requester's deadlines too, which the timer
                            // above includes; then what was decided is told at once.
                            expire_agents_of(
                                &mut self.requester,
                                &line,
                                &mut self.agent_events,
                                now,
                            );
                            tell_asks_of(
                                console,
                                &line,
                                &self.asked,
                                &mut self.asks_on_way,
                                &mut self.committed,
                                &mut self.unsent,
                                &mut self.uncertain,
                                &mut self.closed_asks,
                                &self.asks_reported,
                            );
                            for event in std::mem::take(&mut self.agent_events) {
                                console.agent_event(event);
                            }
                            line.begin_prune();
                            tell_ended(&mut self.on_way, &line, console);
                        }
                    };
                    // A pairing suspended by this news is told first: what follows
                    // for it will not be sent.
                    for (pairing_id, reason) in self.channel.suspended() {
                        console.suspended(&pairing_id, &reason);
                    }
                    // The pairings as they are now, then any whose other side has just
                    // confirmed (Decision 015, 3: the person who accepted is told).
                    console.names(&self.channel.peers());
                    for pairing_id in self.channel.joined() {
                        console.joined(&pairing_id);
                    }
                    // What became of the owner's own questions is told before any
                    // answer to them: "Asked as" before the reply.
                    self.tell_asks(console);
                    for arrival in self.channel.arrived() {
                        if self.solicited(&arrival) {
                            // A question this reply settled is told first.
                            self.tell_asks(console);
                            console.arrived(arrival);
                            continue;
                        }
                        // Otherwise it may answer an agent's question (H2b). Anything
                        // else is dropped unseen, as before.
                        let now = (self.clock)();
                        if let ArrivalFate::Discarded { request_id } = self.requester.arrival(
                            &arrival.pairing_id,
                            &arrival.in_reply_to,
                            arrival.task.as_ref(),
                            now,
                        ) {
                            console.agent_event(AgentEvent::LateAnswerDiscarded { request_id });
                        }
                    }
                    // Whatever became of the taking-in, `unsupported` answers it staged
                    // are owed now, with the deadline fixed when they were seen.
                    self.owe_unsupported();
                    tell_waits(&line, &mut waits, console);
                    missed = missed_again(&line, missed);
                    let Ok(requests) = taken else {
                        if !self.channel.asks_again_now() {
                            listen_after = Some((self.clock)() + relay_pause(missed));
                        }
                        continue;
                    };
                    // Admitting is local: rules, facts, the desk. What has to be sent
                    // for these requests is handed over by `settle`, beside listening.
                    for request in &requests {
                        let _ = self.admit(&request.pairing_id, &request.message);
                    }
                    self.owe_unsupported();
                }
            }
        }
    }

    /// What every turn of the loop does first: what is due is ended or destroyed. Local.
    async fn end_what_is_due(&mut self) {
        self.owe_unsupported();
        self.expire();
        self.line.begin_prune();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.channel.end_due((self.clock)()).await;
    }

    /// The next deadline of anything but held replies and stored ciphertext.
    fn others_due(&self) -> Option<OffsetDateTime> {
        let asks_due = self.asks_due();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let asks_due = [asks_due, self.channel.next_end()]
            .into_iter()
            .flatten()
            .min();
        asks_due
    }

    /// The loop was stopped from outside: what the owner said yes to before that, and only that,
    /// is still saved, in the order of the yeses, until [`Console::finish_until`]. Then each
    /// reply saved here is tried once at the relay, if nothing waits before it. Nothing else is
    /// taken in, asked, refused or delivered. What had a yes and was never taken is given up:
    /// it is destroyed, and returned.
    ///
    /// Every check of a hand-over is made as always, and deadlines are kept as in the loop. A
    /// hand-over that is taken goes on, but not longer than [`HAND_OVER_LIMIT`] after the end of
    /// that time or after the earliest deadline that was reached, whichever is first (G12a).
    async fn finish_approved<K: Console, S: Future<Output = ()>>(
        &mut self,
        console: &mut K,
        sleep_until: &impl Fn(OffsetDateTime) -> S,
    ) -> Vec<ItemKey> {
        let Some(until) = console.finish_until() else {
            return Vec::new();
        };
        let keys = self.desk.approved();
        // What was taken when the stop came is saved by now. The loop takes the outcome of each
        // reply before it goes on delivering, so nothing of these was tried yet.
        let saved = self.desk.just_committed();
        if keys.is_empty() && saved.is_empty() {
            return keys;
        }
        let over = || tokio::time::Instant::now() >= until;
        let last = until + HAND_OVER_LIMIT.unsigned_abs();
        let line = self.line.clone();
        let committing = self.desk.committing();
        let left = std::cell::RefCell::new(Unfinished {
            unsaved: keys.clone(),
            saved,
        });
        {
            let mut says = pin!(console.finishing(&left));
            let mut said = false;
            'replies: for key in &keys {
                loop {
                    self.end_what_is_due().await;
                    if over() {
                        break 'replies;
                    }
                    let world = World {
                        time: (self.clock)(),
                        rules: &self.rules,
                        facts: &self.facts,
                    };
                    if !self.desk.goes_by_a_yes(key, &world) {
                        break;
                    }
                    let others_due = self.others_due();
                    let mut held = self.desk.deadlines();
                    let held_now = held.clone();
                    let clock = &self.clock;
                    let due = || {
                        [*held_now.borrow(), line.next_deadline(), others_due]
                            .into_iter()
                            .flatten()
                            .min()
                            .filter(|due| clock() >= *due)
                    };
                    let mut timers = pin!(async {
                        tokio::join!(
                            wake_at_deadlines(&mut held, &line, others_due, sleep_until),
                            wake_at(until),
                            wake_at(last),
                        )
                    });
                    let mut cut: Option<(OffsetDateTime, std::pin::Pin<Box<S>>)> = None;
                    let mut release = pin!(self.desk.release(key, &world, &mut self.channel));
                    let released = std::future::poll_fn(|cx| {
                        if !said {
                            said = says.as_mut().poll(cx).is_ready();
                        }
                        // The timers only wake this. What counts is read at each step, before
                        // any work goes on: one that fires late moves nothing.
                        let _ = timers.as_mut().poll(cx);
                        let reached = due();
                        if committing.load(std::sync::atomic::Ordering::SeqCst) {
                            if tokio::time::Instant::now() >= last {
                                return Poll::Ready(None);
                            }
                            if let Some(at) = reached.map(|due| due + HAND_OVER_LIMIT) {
                                if clock() >= at {
                                    return Poll::Ready(None);
                                }
                                if cut.as_ref().is_none_or(|(armed, _)| at < *armed) {
                                    cut = Some((at, Box::pin(sleep_until(at))));
                                }
                                if let Some((_, timer)) = cut.as_mut() {
                                    if timer.as_mut().poll(cx).is_ready() {
                                        cut = None;
                                        cx.waker().wake_by_ref();
                                    }
                                }
                            }
                        } else if reached.is_some() || over() {
                            return Poll::Ready(None);
                        }
                        release.as_mut().poll(cx).map(Some)
                    })
                    .await;
                    match released {
                        Some(Ok(Released::Sent)) => left.borrow_mut().saved.push(key.clone()),
                        Some(_) => {}
                        // What fell due goes now; the reply is looked at again.
                        None => continue,
                    }
                    break;
                }
                left.borrow_mut().unsaved.retain(|k| k != key);
            }
            left.borrow_mut().unsaved.clear();
            let saved = left.borrow().saved.clone();
            'tries: for key in &saved {
                let mut sending = pin!(line.deliver_reply(key, until));
                loop {
                    // Also while the relay does not answer. The try itself goes on.
                    self.end_what_is_due().await;
                    if over() {
                        break 'tries;
                    }
                    let ended = ReplyFate::Ended;
                    let fate = line.reply_fate(key);
                    if line.gone(&key.pairing_id) || fate == ended(ReplyEnd::TimeOver) {
                        break;
                    }
                    let others_due = self.others_due();
                    let mut held = self.desk.deadlines();
                    let held_now = held.clone();
                    let clock = &self.clock;
                    let mut timers = pin!(async {
                        tokio::join!(
                            wake_at_deadlines(&mut held, &line, others_due, sleep_until),
                            wake_at(until),
                        )
                    });
                    let sent = std::future::poll_fn(|cx| {
                        if !said {
                            said = says.as_mut().poll(cx).is_ready();
                        }
                        let _ = timers.as_mut().poll(cx);
                        let due = [*held_now.borrow(), line.next_deadline(), others_due];
                        if over() || due.into_iter().flatten().any(|due| clock() >= due) {
                            return Poll::Ready(None);
                        }
                        sending.as_mut().poll(cx).map(|sent| Some(sent.is_ok()))
                    })
                    .await;
                    match sent {
                        Some(true) => break,
                        Some(false) => break 'tries,
                        None => {}
                    }
                }
                left.borrow_mut().saved.retain(|k| k != key);
            }
        }
        let lost = self.desk.approved();
        for key in &lost {
            self.desk.give_up(key);
        }
        lost
    }

    /// How this contact is answered now, over all its rules in every project.
    fn answering(&self, pairing_id: &str) -> Answering {
        answering_of(self.rules.rules(), pairing_id)
    }

    /// The pairings for which "each reply waits for you" is true: a needs-approval
    /// `fact.lookup` rule, and nothing, in any project, that can send without asking (an
    /// automatic rule, or a binding of `--without-asking`). Once each, in the rules' order
    /// ([`Console::may_ask`], which also names only active contacts).
    fn askers(&self) -> Vec<String> {
        askers(self.rules.rules())
    }

    /// Carries out a command. Nothing here waits for the relay.
    /// Why `name` cannot be given to a new pairing, checked before the pairing is made:
    /// its grammar, or another contact has it. Nothing is done when it cannot.
    fn name_refused(&self, name: &str) -> Option<String> {
        if let Err(why) = crate::names::check(name) {
            return Some(format!("{why}; nothing was done"));
        }
        self.channel
            .peers()
            .iter()
            .any(|p| p.name.as_deref() == Some(name))
            .then(|| format!("{name} is already the name of another contact; nothing was done"))
    }

    async fn execute(&mut self, command: Command) -> Outcome {
        self.expire();
        let now = (self.clock)();
        let failed = |e: ReleaseError, key: &ItemKey| match NotDone::of_release(&e, key) {
            Some(not_done) => Outcome::NotDone(not_done),
            None => Outcome::Failed(e.to_string()),
        };
        let decided = |result: Result<(), ReleaseError>, key: &ItemKey| match result {
            Ok(()) => Outcome::Decided,
            Err(e) => failed(e, key),
        };
        match command {
            Command::Held => Outcome::Held(self.held().cloned().collect()),
            Command::Summary => Outcome::Summary(self.desk.summaries()),
            Command::Rules => Outcome::Rules(self.rules.rules().to_vec()),
            Command::Peers => Outcome::Peers(self.channel.peers()),
            Command::Ask {
                pairing_id,
                message,
            } => {
                // Bounded: every open question counts, waiting to be committed or
                // waiting for an answer (each is in `asked` from the start).
                if self.asked.len() + self.requester.open() >= MAX_QUESTIONS {
                    return Outcome::Failed("too many questions are open".into());
                }
                let until = crate::inbox::expiry_of(&message).filter(|t| now < *t);
                let request_id = message["messageId"].as_str().unwrap_or_default().to_owned();
                // One open question per pairing and ID, and only a usable ID: repeated
                // input cannot grow what waits in memory.
                if !crate::envelope::usable_id(&request_id) {
                    return Outcome::Failed("the question has no usable ID".into());
                }
                if self
                    .asked
                    .contains_key(&(pairing_id.clone(), request_id.clone()))
                {
                    return Outcome::NotDone(NotDone::AlreadyOpen);
                }
                if self.line.gone(&pairing_id) {
                    return Outcome::NotDone(NotDone::NotActive(pairing_id));
                }
                let Some(until) = until else {
                    return Outcome::Failed(
                        "the question has no valid deadline; nothing was sent".into(),
                    );
                };
                // Asked from this moment: an answer can come as soon as a commit has
                // gone through, also before this loop has noted that it did.
                self.asked.insert((pairing_id.clone(), request_id), until);
                self.asks.push((pairing_id, message));
                Outcome::Done
            }
            Command::Review(key) => match self.review(&key) {
                Ok(review) => Outcome::Review(Box::new(review)),
                Err(e) => failed(e, &key),
            },
            Command::Approve { key, revision } => decided(
                self.desk
                    .decide(&key, revision, OwnerDecision::Approved, now),
                &key,
            ),
            Command::Decline { key, revision } => decided(
                self.desk
                    .decide(&key, revision, OwnerDecision::Declined, now),
                &key,
            ),
            Command::Edit { key, index, text } => match self.edit_statement(&key, index, &text) {
                Ok(revision) => Outcome::Edited { revision },
                Err(e) => failed(e, &key),
            },
            Command::SetRule(rule) => {
                self.rules.set(rule);
                Outcome::Done
            }
            Command::RemoveRule {
                peer,
                request_type,
                project,
            } => {
                self.rules.remove(&peer, &request_type, &project);
                Outcome::Done
            }
            Command::PutFact(fact) => {
                self.facts.put(*fact);
                Outcome::Done
            }
            Command::RemoveFact(fact_id) => {
                self.facts.remove(&fact_id);
                Outcome::Done
            }
            // Local: the pairing is revoked in the agent's own state, what is held for
            // it is destroyed, and its stored ciphertext is due at once.
            Command::Revoke(pairing_id) => {
                let revoked = self.channel.revoke(&pairing_id).await;
                self.requester.pairing_gone(&pairing_id);
                self.expire();
                match revoked {
                    Ok(()) => Outcome::Done,
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::Invite(minutes) => {
                match self
                    .channel
                    .invite(std::time::Duration::from_secs(minutes.saturating_mul(60)))
                    .await
                {
                    Ok(invite) => Outcome::Invited(Box::new(invite)),
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::Accept(invite, name) => {
                if let Some(why) = self.name_refused(&name) {
                    return Outcome::Failed(why);
                }
                match self.channel.accept(&invite).await {
                    Ok((pairing_id, acceptance)) => {
                        let named = self.channel.name_pairing(&pairing_id, &name).await.is_ok();
                        Outcome::Accepted(pairing_id, named.then_some(name), Box::new(acceptance))
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::Confirm(acceptance, name) => {
                if let Some(why) = self.name_refused(&name) {
                    return Outcome::Failed(why);
                }
                match self.channel.confirm(&acceptance).await {
                    Ok(pairing_id) => {
                        let named = self.channel.name_pairing(&pairing_id, &name).await.is_ok();
                        Outcome::Confirmed(pairing_id, named.then_some(name))
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::AddFact(fact) => {
                // A fact added here must never go out without the owner because of a rule
                // made before it (the consent of an automatic rule is bound to the facts
                // it was given for): with an automatic rule that would reach it, nothing
                // is written (Decision 015, 2b; the automatic step is 2c's).
                if self.rules.rules().iter().any(|r| {
                    r.decision == crate::inbox::Decision::Auto
                        && r.project == fact.project
                        && fact.answers.contains(&r.request_type)
                }) {
                    return Outcome::Failed(format!(
                        "a rule answers questions about the project {} automatically, so this fact could be sent without asking you; nothing was saved",
                        fact.project
                    ));
                }
                let Some(files) = self.files.as_mut() else {
                    return Outcome::Failed("this inbox cannot add facts here".into());
                };
                match files.add_fact(*fact) {
                    Ok(valid) => {
                        let project = valid.project.clone();
                        self.facts.put(valid);
                        let live: Vec<String> = self
                            .channel
                            .peers()
                            .into_iter()
                            .filter(|p| p.state != "revoked")
                            .map(|p| p.pairing_id)
                            .collect();
                        let any_rule = self.rules.rules().iter().any(|r| live.contains(&r.peer));
                        Outcome::FactAdded(project, any_rule)
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::Allow(rule) => {
                let Some(files) = self.files.as_mut() else {
                    return Outcome::Failed("this inbox cannot add rules here".into());
                };
                match files.set_rule(rule.clone()) {
                    Ok(()) => {
                        self.rules.set(rule.clone());
                        Outcome::Allowed(rule)
                    }
                    Err(e) => Outcome::Failed(e),
                }
            }
            Command::OfferWithoutAsking {
                pairing_id,
                request_type,
                project,
            } => {
                if !self.pairing_is_active(&pairing_id) {
                    return Outcome::Failed(
                        "that contact is not paired now; nothing was allowed".into(),
                    );
                }
                let answering = self.answering(&pairing_id);
                match crate::unasked::Offer::of(&pairing_id, &request_type, &project, &self.facts) {
                    Ok(offer) => Outcome::WithoutAskingOffer(Box::new(offer), answering),
                    Err(why) => Outcome::NotBound {
                        pairing_id,
                        project,
                        why,
                        answering,
                    },
                }
            }
            Command::AllowWithoutAsking(offer) => match self.allow_without_asking(&offer) {
                Ok(facts) => Outcome::AllowedWithoutAsking {
                    pairing_id: offer.pairing_id,
                    project: offer.project,
                    facts,
                },
                Err(why) => Outcome::NotBound {
                    answering: self.answering(&offer.pairing_id),
                    pairing_id: offer.pairing_id,
                    project: offer.project,
                    why,
                },
            },
            Command::BackToReview {
                pairing_id,
                request_type,
                project,
            } => {
                let rule = Rule {
                    peer: pairing_id.clone(),
                    request_type,
                    project: project.clone(),
                    decision: crate::inbox::Decision::NeedsApproval,
                    require_reviewed: false,
                    without_asking: None,
                };
                match self.write_rule(rule) {
                    Ok(()) => Outcome::BackToReview {
                        pairing_id,
                        project,
                    },
                    Err(why) => Outcome::Failed(why),
                }
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Command::Share(act) => match self.channel.share(*act, now).await {
                Ok(done) => Outcome::Share(Box::new(done)),
                Err(e) => Outcome::Failed(e),
            },
            Command::Rename { pairing_id, name } => {
                match self.channel.name_pairing(&pairing_id, &name).await {
                    Ok(()) => Outcome::Done,
                    Err(e) => Outcome::Failed(e),
                }
            }
            // Local: only a revoked pairing can be retired, so nothing is held for it.
            Command::Retire(pairing_id) => match self.channel.retire(&pairing_id) {
                Ok(()) => Outcome::Done,
                Err(e) => Outcome::Failed(e),
            },
            Command::PreviewGrant(spec) => {
                let active = self.pairing_is_active(&spec.peer);
                match (
                    self.harness_uid,
                    self.requester.describe_grant(&spec, active),
                ) {
                    (None, _) => Outcome::Failed("no agent endpoint is being served".into()),
                    (_, Ok(lines)) => Outcome::GrantPreview(lines),
                    (_, Err(why)) => Outcome::Failed(why.into()),
                }
            }
            Command::Grant(spec) => {
                let active = self.pairing_is_active(&spec.peer);
                let Some(uid) = self.harness_uid else {
                    return Outcome::Failed("no agent endpoint is being served".into());
                };
                match self.requester.create_grant(&spec, uid, now, active) {
                    Ok(grant) => Outcome::Granted(grant),
                    Err(why) => Outcome::Failed(why.into()),
                }
            }
            Command::Grants => Outcome::Grants(self.requester.grants(now)),
            Command::EndGrant(id) => {
                let line = &self.line;
                let ended = self.requester.end_grant(&id, |q| line.settlement(q), now);
                self.agent_notices();
                match ended {
                    Some(end) => Outcome::GrantEnded(end),
                    None => Outcome::Failed("no such grant".into()),
                }
            }
            Command::Stop => Outcome::Done,
        }
    }

    /// The contacts and projects whose rule carries a binding that checks out, as
    /// (pairing, project).
    fn bound_without_asking(&self) -> Vec<(String, String)> {
        self.rules
            .rules()
            .iter()
            .filter(|r| crate::unasked::Binding::of_rule(r).is_some())
            .map(|r| (r.peer.clone(), r.project.clone()))
            .collect()
    }

    /// Writes `rule` with the session's files, then uses it.
    fn write_rule(&mut self, rule: Rule) -> Result<(), String> {
        let files = self
            .files
            .as_mut()
            .ok_or_else(|| "this inbox cannot add rules here".to_owned())?;
        files.set_rule(rule.clone())?;
        self.rules.set(rule);
        Ok(())
    }

    /// The yes of answering without asking: bound to exactly `offer`, as shown, or nothing.
    fn allow_without_asking(&mut self, offer: &crate::unasked::Offer) -> Result<usize, String> {
        if !self.pairing_is_active(&offer.pairing_id) {
            return Err("that contact is not paired now".into());
        }
        let now = crate::unasked::Offer::of(
            &offer.pairing_id,
            &offer.request_type,
            &offer.project,
            &self.facts,
        )?;
        if now != *offer {
            return Err("your facts changed after they were shown".into());
        }
        let Some(record) = offer.binding() else {
            return Err("what was shown could not be bound to your yes".into());
        };
        let rule = Rule {
            peer: offer.pairing_id.clone(),
            request_type: offer.request_type.clone(),
            project: offer.project.clone(),
            decision: crate::inbox::Decision::NeedsApproval,
            require_reviewed: false,
            without_asking: Some(record),
        };
        if crate::unasked::Binding::of_rule(&rule).is_none() {
            return Err("what was shown could not be bound to your yes".into());
        }
        self.write_rule(rule)?;
        Ok(offer.facts.len())
    }

    fn pairing_is_active(&self, pairing_id: &str) -> bool {
        !self.line.gone(pairing_id)
            && self
                .channel
                .peers()
                .iter()
                .any(|p| p.pairing_id == pairing_id && p.state == "active")
    }

    // ---- requests -----------------------------------------------------------------------

    /// An authenticated request from a pairing (spec 8.2), from the rule check to the
    /// gate. Other held replies are settled as well. For programs that do not run
    /// [`Owner::run`]: this waits for the transport.
    pub async fn on_request(
        &mut self,
        pairing_id: &str,
        message: &Value,
    ) -> Result<Answer, OwnerError> {
        let admitted = self.admit(pairing_id, message)?;
        self.settle().await;
        Ok(match admitted {
            Admitted::NoResponse => Answer::NoResponse,
            Admitted::Refused => Answer::Refused,
            Admitted::Composed(key) => match self.desk.finished(&key) {
                Some(released) => Answer::Composed(released),
                None if self.desk.waits_for_owner(&key) => Answer::Composed(Released::Held),
                None => {
                    return Err(ReleaseError::Unavailable(
                        "the reply is composed and could not be handed over yet".into(),
                    )
                    .into())
                }
            },
        })
    }

    /// Takes in one authenticated request without waiting for anything: replay marker,
    /// rule, facts and composition (spec 8.2 steps 2 to 6), all local. A reply that
    /// was composed is put on the desk; a refusal is noted as owed. Neither is handed
    /// over here: that is [`Owner::settle`].
    pub fn admit(&mut self, pairing_id: &str, message: &Value) -> Result<Admitted, OwnerError> {
        // A request that was waiting to be handled while its pairing was revoked or
        // halted is dropped here: before the rules are consulted and before any fact is
        // looked at (G1 for what would be composed; 8.2 for the retrieval).
        if !self.channel.pairing_active(pairing_id) || self.line.gone(pairing_id) {
            return Ok(Admitted::NoResponse);
        }
        let now = (self.clock)();
        let task_id = (self.task_ids)();
        let (handled, admitted, no_rule) = {
            let mut responder = Responder {
                facts: &self.facts,
                rules: &self.rules,
                markers: &mut self.markers,
            };
            responder.handle_admitted(pairing_id, message, now, &task_id)?
        };
        Ok(match handled {
            Handled::NoResponse => Admitted::NoResponse,
            Handled::Refuse => {
                // A refusal for a request the step-2 checks accepted far enough to have an
                // ID. Its deadline is unknown here if the request was malformed; a short
                // one is then the only safe choice.
                let request_id = message
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                // The request's own deadline only if R3 accepted it; otherwise short.
                let not_after = crate::inbox::answer_deadline(message, now);
                if self.desk.refuse(pairing_id, request_id, not_after) {
                    // For the owner's screen: type and project only of a request that
                    // passed step 2 and reached the rule table; nothing of one refused
                    // before that (malformed, outside its validity, behind the barrier).
                    if self.refused.len() >= MAX_REFUSALS_KEPT {
                        self.refused.remove(0);
                    }
                    self.refused
                        .push((ItemKey::new(pairing_id, request_id), admitted, no_rule));
                }
                Admitted::Refused
            }
            Handled::Release(item) => {
                let world = World {
                    time: now,
                    rules: &self.rules,
                    facts: &self.facts,
                };
                Admitted::Composed(self.desk.place(item, &world, &mut self.alerts)?)
            }
        })
    }

    /// Notes an `unsupported` answer as owed for each such request the line staged.
    /// Local; handed over by [`Owner::settle`] like a refusal, within the same bound.
    fn owe_unsupported(&mut self) {
        let now = (self.clock)();
        owe_staged(&mut self.desk, &self.line, now);
    }

    /// What became of replies since this was last asked (see [`Console::settled`]).
    /// [`Owner::run`] reports these to the console by itself.
    pub fn take_finished(&mut self) -> Vec<(ItemKey, Released)> {
        self.desk.take_finished()
    }

    // ---- the owner's decisions -----------------------------------------------------------

    pub async fn approve(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
    ) -> Result<Released, ReleaseError> {
        self.expire();
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .approve(key, shown_revision, &world, &mut self.channel)
            .await
    }

    pub async fn decline(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
    ) -> Result<Released, ReleaseError> {
        self.expire();
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk
            .decline(key, shown_revision, &world, &mut self.channel)
            .await
    }

    /// Changes the text of one statement of a held reply; returns its new revision.
    pub fn edit_statement(
        &mut self,
        key: &ItemKey,
        index: usize,
        text: &str,
    ) -> Result<u64, ReleaseError> {
        self.expire();
        self.desk.edit_statement(key, index, text)
    }

    // ---- rules and facts -----------------------------------------------------------------

    pub async fn set_rule(&mut self, rule: Rule) -> Settled {
        self.rules.set(rule);
        self.settle().await
    }

    pub async fn remove_rule(&mut self, peer: &str, request_type: &str, project: &str) -> Settled {
        self.rules.remove(peer, request_type, project);
        self.settle().await
    }

    /// Stores a fact, replacing any with the same ID. Replies composed from the earlier
    /// one are refused when the desk is settled.
    pub async fn put_fact(&mut self, fact: ValidFact) -> Settled {
        self.facts.put(fact);
        self.settle().await
    }

    pub async fn remove_fact(&mut self, fact_id: &str) -> Settled {
        self.facts.remove(fact_id);
        self.settle().await
    }

    pub async fn set_fact_scope(
        &mut self,
        fact_id: &str,
        project: &str,
        answers: &[&str],
    ) -> Result<Settled, OwnerError> {
        self.facts
            .set_scope(fact_id, project, answers)
            .map_err(OwnerError::Fact)?;
        Ok(self.settle().await)
    }

    pub async fn set_fact_reviewed(
        &mut self,
        fact_id: &str,
        reviewed: bool,
    ) -> Result<Settled, OwnerError> {
        self.facts
            .set_reviewed(fact_id, reviewed)
            .map_err(OwnerError::Fact)?;
        Ok(self.settle().await)
    }
}

/// Moves the `unsupported` answers the line staged onto the desk, each with the
/// deadline it was given when its request was seen. One whose deadline has passed, or
/// whose pairing is gone, is not owed. Needs only the desk and the line, so it can be
/// done while the channel is taking in.
fn owe_staged<L: Line>(desk: &mut Desk, line: &L, now: OffsetDateTime) {
    for (pairing_id, request_id, until) in line.take_unsupported() {
        if now < until && !line.gone(&pairing_id) {
            desk.unsupported(&pairing_id, &request_id, until);
        }
    }
}

/// Wakes whoever polls this at the next deadline, and after that at every change. It never ends.
async fn wake_at_deadlines<L: Line, S: Future<Output = ()>>(
    held: &mut tokio::sync::watch::Receiver<Option<OffsetDateTime>>,
    line: &L,
    asks: Option<OffsetDateTime>,
    sleep_until: &impl Fn(OffsetDateTime) -> S,
) {
    loop {
        reached(held, line, asks, sleep_until).await;
        let seen = line.version();
        let (mut desk, mut stored) = (pin!(held.changed()), pin!(line.changed_since(seen)));
        std::future::poll_fn(|cx| {
            match desk.as_mut().poll(cx).is_ready() || stored.as_mut().poll(cx).is_ready() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
        .await;
    }
}

/// Wakes whoever polls this then, once. It never ends.
async fn wake_at(when: tokio::time::Instant) {
    tokio::time::sleep_until(when).await;
    std::future::pending().await
}

/// Returns when the earliest deadline among held replies and stored ciphertext is
/// reached. The deadline is not read once: whenever what is held or what is stored
/// changes while this waits, the timer is armed again for the deadline as it then is.
/// So something that was not there when the wait began (the first ciphertext in an
/// empty queue, a reply with an earlier deadline) is still destroyed on time.
async fn reached<L: Line, S: Future<Output = ()>>(
    held: &mut tokio::sync::watch::Receiver<Option<OffsetDateTime>>,
    line: &L,
    asks: Option<OffsetDateTime>,
    sleep_until: &impl Fn(OffsetDateTime) -> S,
) {
    loop {
        let seen = line.version();
        let due = [*held.borrow_and_update(), line.next_deadline(), asks]
            .into_iter()
            .flatten()
            .min();
        let timer = async {
            match due {
                Some(t) => sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        let (mut timer, mut desk, mut stored) = (
            pin!(timer),
            pin!(held.changed()),
            pin!(line.changed_since(seen)),
        );
        let fired = std::future::poll_fn(|cx| {
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            if desk.as_mut().poll(cx).is_ready() || stored.as_mut().poll(cx).is_ready() {
                return Poll::Ready(false);
            }
            Poll::Pending
        })
        .await;
        if fired {
            return;
        }
    }
}

/// [`Owner::answering`], from the rules alone.
fn answering_of(rules: &[crate::inbox::Rule], pairing_id: &str) -> Answering {
    use crate::inbox::Decision;
    let mine: Vec<_> = rules
        .iter()
        .filter(|rule| rule.peer == pairing_id)
        .collect();
    if mine.iter().any(|rule| {
        rule.decision == Decision::Auto || crate::unasked::Binding::of_rule(rule).is_some()
    }) {
        Answering::SomeWithoutAsking
    } else if mine
        .iter()
        .any(|rule| rule.decision == Decision::NeedsApproval)
    {
        Answering::ReviewFirst
    } else {
        Answering::Not
    }
}

/// [`Owner::askers`], from the rules alone: the contacts answered review-first only
/// ([`answering_of`]) with a needs-approval `fact.lookup` rule.
fn askers(rules: &[crate::inbox::Rule]) -> Vec<String> {
    use crate::inbox::Decision;
    let mut askers: Vec<String> = Vec::new();
    for rule in rules {
        if rule.decision == Decision::NeedsApproval
            && rule.request_type == "fact.lookup"
            && !askers.contains(&rule.peer)
            && answering_of(rules, &rule.peer) == Answering::ReviewFirst
        {
            askers.push(rule.peer.clone());
        }
    }
    askers
}

#[cfg(test)]
mod tests {
    use super::{answering_of, askers, relay_pause, Answering};
    use crate::inbox::{Decision, Rule};

    #[test]
    fn a_missing_leaving_is_asked_for_ever_more_rarely() {
        let pauses = [0, 1, 2, 3, 6, 7, u32::MAX].map(|n| relay_pause(n).whole_seconds());
        assert_eq!(pauses, [5, 5, 10, 20, 160, 300, 300]);
    }

    fn rule(peer: &str, project: &str, decision: Decision) -> Rule {
        Rule {
            peer: peer.into(),
            request_type: "fact.lookup".into(),
            project: project.into(),
            decision,
            require_reviewed: false,
            without_asking: None,
        }
    }

    /// The state a choice that changes nothing reports, over every project's rules: none
    /// (or only refusals) is Not; a waiting rule is ReviewFirst; any automatic rule, in
    /// any project, is SomeWithoutAsking.
    #[test]
    fn how_a_contact_is_answered_counts_every_project() {
        let rules = [
            rule("pairing-ana", "general", Decision::NeedsApproval),
            rule("pairing-bo", "general", Decision::NeedsApproval),
            rule("pairing-bo", "garden", Decision::Auto),
            rule("pairing-cy", "general", Decision::Refuse),
        ];
        assert_eq!(answering_of(&rules, "pairing-ana"), Answering::ReviewFirst);
        assert_eq!(
            answering_of(&rules, "pairing-bo"),
            Answering::SomeWithoutAsking
        );
        assert_eq!(answering_of(&rules, "pairing-cy"), Answering::Not);
        assert_eq!(answering_of(&rules, "pairing-di"), Answering::Not);
    }

    /// "each reply waits for you" is said only of a contact for whom it is true: a
    /// contact with an automatic rule in another project is not named, nor is one with
    /// only automatic or refusing rules, nor one with a binding of `--without-asking`
    /// (which lives on a needs-approval rule), in any project.
    #[test]
    fn only_contacts_whose_replies_all_wait_may_ask() {
        // A real binding, made as `allow ed --without-asking` makes one.
        let fact = crate::inbox::ValidFact::new(crate::inbox::Fact {
            id: "fact-0001".into(),
            project: "garden".into(),
            answers: vec!["fact.lookup".into()],
            statement: "The greenhouse opens at 08:00.".into(),
            provenance: crate::inbox::Provenance {
                source: "site notice".into(),
                recorded_at: time::OffsetDateTime::UNIX_EPOCH,
            },
            synonyms: Vec::new(),
            reviewed: true,
        })
        .unwrap();
        let offer = crate::unasked::Offer::of(
            "pairing-ed",
            "fact.lookup",
            "garden",
            &crate::inbox::MemoryFacts::new(vec![fact]),
        )
        .unwrap();
        let mut bound = rule("pairing-ed", "garden", Decision::NeedsApproval);
        bound.without_asking = offer.binding();
        assert!(crate::unasked::Binding::of_rule(&bound).is_some());
        let rules = [
            rule("pairing-ana", "general", Decision::NeedsApproval),
            rule("pairing-ana", "garden", Decision::NeedsApproval),
            rule("pairing-bo", "general", Decision::NeedsApproval),
            rule("pairing-bo", "garden", Decision::Auto),
            rule("pairing-cy", "general", Decision::Auto),
            rule("pairing-di", "general", Decision::Refuse),
            rule("pairing-ed", "general", Decision::NeedsApproval),
            bound,
        ];
        assert_eq!(askers(&rules), vec!["pairing-ana".to_owned()]);
    }
}
