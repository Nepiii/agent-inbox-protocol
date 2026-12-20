//! What the recipient does with an authenticated request (spec sections 6 to 8, up to
//! the composed reply). Independent of the transport: it sees a pairing ID and the
//! request's JSON, and it reaches private data only through [`FactSource`].
//!
//! The order of [`Responder::handle`] is the order of spec 8.2. Steps 1 to 3 consult the
//! replay markers and the rule table and nothing else: no fact and no project is read,
//! counted or tested for existence before a rule allows the request.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime, UtcOffset};

use crate::envelope::{
    chars_up_to, usable_id, utc_time, MAX_PARTS, MAX_PROJECT_BYTES, MAX_SOURCE_CHARS,
    MAX_TEXT_CHARS, REPLY_EXT, REQUEST_EXT,
};

/// Request types of contract version 0.1 (spec section 6). An unknown type is refused.
pub const REQUEST_TYPES: [&str; 3] = ["fact.lookup", "billing.question", "activity.query"];
/// R3.
pub const SKEW: Duration = Duration::minutes(5);
pub const MAX_VALIDITY: Duration = Duration::days(7);
/// R7.
pub const MAX_LIVE: usize = 256;

// ---- facts (section 7) -------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provenance {
    pub source: String,
    #[serde(with = "time::serde::rfc3339")]
    pub recorded_at: OffsetDateTime,
}

/// One fact. `answers` is what makes the request type a boundary (F3): the fact is in
/// scope only for its project and for the request types listed here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fact {
    pub id: String,
    pub project: String,
    pub answers: Vec<String>,
    pub statement: String,
    pub provenance: Provenance,
    #[serde(default)]
    pub synonyms: Vec<String>,
    #[serde(default)]
    pub reviewed: bool,
}

impl Fact {
    /// F1, F4: everything a fact must satisfy before it may be indexed, returned by a
    /// source or used in a reply.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.is_empty() || self.project.is_empty() || self.statement.is_empty() {
            return Err("id, project and statement must not be empty");
        }
        if self.provenance.source.is_empty() {
            return Err("provenance source must not be empty");
        }
        // What a reply may carry (5.1), so that a fact used in one fits.
        if chars_up_to(&self.statement, MAX_TEXT_CHARS) > MAX_TEXT_CHARS {
            return Err("statement is longer than 4000 characters");
        }
        if chars_up_to(&self.provenance.source, MAX_SOURCE_CHARS) > MAX_SOURCE_CHARS {
            return Err("provenance source is longer than 128 characters");
        }
        if self.project.len() > MAX_PROJECT_BYTES {
            return Err("project is longer than 128 bytes");
        }
        if self.answers.is_empty() {
            return Err("answers must list at least one request type");
        }
        if !self
            .answers
            .iter()
            .all(|a| REQUEST_TYPES.contains(&a.as_str()))
        {
            return Err("answers names a request type that is not registered");
        }
        Ok(())
    }
}

/// A fact that passed [`Fact::validate`]. This is the only form in which a fact can be
/// indexed, returned by a [`FactSource`] or used in a reply: there is no way to build
/// one from a fact that is missing its provenance, its project or a clean `answers` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidFact {
    fact: Fact,
    /// Which stored version of the fact this is; see [`MemoryFacts`]. Zero until a store
    /// has taken the fact. Local only; never sent.
    generation: u64,
}

impl ValidFact {
    pub fn new(fact: Fact) -> Result<Self, &'static str> {
        fact.validate()?;
        Ok(Self {
            fact,
            generation: 0,
        })
    }

    /// The generation the store gave this fact when it was stored or last replaced.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl std::ops::Deref for ValidFact {
    type Target = Fact;
    fn deref(&self) -> &Fact {
        &self.fact
    }
}

/// A record that was not accepted as a fact when facts were loaded (F4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedFact {
    /// Position in the loaded list.
    pub index: usize,
    pub id: Option<String>,
    pub reason: &'static str,
}

/// F4: validates every record when facts are loaded. A record that is malformed in any
/// way is rejected as a whole and reported; valid records are unaffected.
pub fn load_facts(records: &Value) -> (Vec<ValidFact>, Vec<RejectedFact>) {
    let mut facts: Vec<ValidFact> = Vec::new();
    let mut rejected = Vec::new();
    let Some(records) = records.as_array() else {
        rejected.push(RejectedFact {
            index: 0,
            id: None,
            reason: "facts are not a list",
        });
        return (facts, rejected);
    };
    for (index, record) in records.iter().enumerate() {
        let id = record.get("id").and_then(Value::as_str).map(str::to_owned);
        let outcome = match serde_json::from_value::<Fact>(record.clone()) {
            Err(_) => Err("a required field is missing or malformed"),
            Ok(fact) if facts.iter().any(|f| f.id == fact.id) => Err("duplicate fact id"),
            Ok(fact) => ValidFact::new(fact),
        };
        match outcome {
            Ok(fact) => facts.push(fact),
            Err(reason) => rejected.push(RejectedFact { index, id, reason }),
        }
    }
    (facts, rejected)
}

#[derive(Debug, thiserror::Error)]
#[error("the fact source failed: {0}")]
pub struct SourceError(pub String);

/// The only way to private data. It is asked for one project and one request type and
/// reads only facts that match both (F3); it has no way to list projects or to say
/// whether one exists.
pub trait FactSource {
    fn facts(&self, project: &str, request_type: &str) -> Result<Vec<ValidFact>, SourceError>;
}

/// IDs of facts in the order a source read them. A source that is given one records
/// every fact it takes out of storage, which is how the tests show what was never read.
pub type ReadLog = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// What the release gate may know about a fact: its scope, its review state and which
/// stored version it is. Never its statement or provenance (spec 8.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactScope {
    pub project: String,
    pub answers: Vec<String>,
    pub reviewed: bool,
    /// Changes whenever the fact is replaced or stored again, also with identical
    /// content. Does not change when only scope or the review flag is edited.
    pub generation: u64,
}

/// Scope metadata of facts by ID, for the release gate. `None` means the fact no longer
/// exists. An implementation answers from metadata alone and does not read the fact.
pub trait FactScopes {
    fn scope(&self, fact_id: &str) -> Option<FactScope>;
}

/// Facts held in memory. Content and metadata are kept apart:
///
/// - `content` holds the facts; it is read only by [`FactSource::facts`], through an
///   index by (project, request type), so a lookup touches the matching facts only.
/// - `meta` holds scope, review flag and generation per fact ID; the release gate reads
///   only this.
///
/// Every stored fact has a generation from a counter that only increases. Storing or
/// replacing a fact gives it a new generation, even if nothing in it changed and even if
/// it restores earlier content. Editing only its scope or review flag keeps the
/// generation. A reply composed from one generation is therefore never released against
/// another.
#[derive(Default)]
pub struct MemoryFacts {
    content: BTreeMap<String, ValidFact>,
    by_scope: BTreeMap<(String, String), Vec<String>>,
    meta: BTreeMap<String, FactScope>,
    last_generation: u64,
    read_log: Option<ReadLog>,
}

impl MemoryFacts {
    /// Records every fact read from this source in `log`.
    pub fn observed(mut self, log: ReadLog) -> Self {
        self.read_log = Some(log);
        self
    }

    pub fn new(facts: Vec<ValidFact>) -> Self {
        let mut store = Self::default();
        for fact in facts {
            store.put(fact);
        }
        store
    }

    fn index(&mut self, id: &str, project: &str, answers: &[String]) {
        for request_type in answers {
            self.by_scope
                .entry((project.to_owned(), request_type.clone()))
                .or_default()
                .push(id.to_owned());
        }
    }

    fn unindex(&mut self, id: &str) {
        for ids in self.by_scope.values_mut() {
            ids.retain(|i| i != id);
        }
        self.by_scope.retain(|_, ids| !ids.is_empty());
    }

    /// The owner stores a fact, replacing any fact with the same ID. It gets a new
    /// generation in every case.
    pub fn put(&mut self, mut fact: ValidFact) {
        self.last_generation += 1;
        fact.generation = self.last_generation;
        let id = fact.id.clone();
        self.unindex(&id);
        self.index(&id, &fact.project.clone(), &fact.answers.clone());
        self.meta.insert(
            id.clone(),
            FactScope {
                project: fact.project.clone(),
                answers: fact.answers.clone(),
                reviewed: fact.reviewed,
                generation: fact.generation,
            },
        );
        self.content.insert(id, fact);
    }

    /// The owner deletes a fact.
    pub fn remove(&mut self, fact_id: &str) {
        self.unindex(fact_id);
        self.meta.remove(fact_id);
        self.content.remove(fact_id);
    }

    /// The owner changes where a fact may be used, without touching what it says. The
    /// generation stays. Fails, changing nothing, if the fact is unknown or the new scope
    /// is not valid (F4).
    pub fn set_scope(
        &mut self,
        fact_id: &str,
        project: &str,
        answers: &[&str],
    ) -> Result<(), &'static str> {
        let current = self.content.get(fact_id).ok_or("no such fact")?;
        let mut edited = current.fact.clone();
        edited.project = project.to_owned();
        edited.answers = answers.iter().map(|a| (*a).to_owned()).collect();
        edited.validate()?;
        let generation = current.generation;
        self.unindex(fact_id);
        self.index(fact_id, &edited.project.clone(), &edited.answers.clone());
        if let Some(meta) = self.meta.get_mut(fact_id) {
            meta.project = edited.project.clone();
            meta.answers = edited.answers.clone();
        }
        self.content.insert(
            fact_id.to_owned(),
            ValidFact {
                fact: edited,
                generation,
            },
        );
        Ok(())
    }

    /// The owner marks a fact as reviewed or not. The generation stays.
    pub fn set_reviewed(&mut self, fact_id: &str, reviewed: bool) -> Result<(), &'static str> {
        let fact = self.content.get_mut(fact_id).ok_or("no such fact")?;
        fact.fact.reviewed = reviewed;
        if let Some(meta) = self.meta.get_mut(fact_id) {
            meta.reviewed = reviewed;
        }
        Ok(())
    }
}

impl FactScopes for MemoryFacts {
    fn scope(&self, fact_id: &str) -> Option<FactScope> {
        self.meta.get(fact_id).cloned()
    }
}

impl FactSource for MemoryFacts {
    fn facts(&self, project: &str, request_type: &str) -> Result<Vec<ValidFact>, SourceError> {
        let Some(ids) = self
            .by_scope
            .get(&(project.to_owned(), request_type.to_owned()))
        else {
            return Ok(Vec::new());
        };
        let mut in_scope = Vec::with_capacity(ids.len());
        for id in ids {
            // The one place fact content is read.
            let fact = self
                .content
                .get(id)
                .ok_or_else(|| SourceError("the fact index is inconsistent".into()))?;
            if let Some(log) = &self.read_log {
                log.lock()
                    .map_err(|_| SourceError("read log unavailable".into()))?
                    .push(id.clone());
            }
            in_scope.push(fact.clone());
        }
        Ok(in_scope)
    }
}

// ---- rules (8.1) -------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    Auto,
    NeedsApproval,
    Refuse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    /// Local pairing ID.
    pub peer: String,
    pub request_type: String,
    pub project: String,
    pub decision: Decision,
    #[serde(default)]
    pub require_reviewed: bool,
    /// Answering without asking (Decision 015, after the path): the owner's yes, bound to
    /// exactly the fact versions shown on its screen. Kept as the JSON read, and checked
    /// only at the release gate ([`crate::unasked::Binding::parse`]): a record that does
    /// not check out there sends nothing without asking, and nothing else. Only a
    /// `needs-approval` rule carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without_asking: Option<Value>,
}

/// Exact match on (peer, request type, project); no wildcards. No rule means refuse.
pub trait Rules {
    fn lookup(&self, pairing_id: &str, request_type: &str, project: &str) -> Option<Rule>;
}

/// The owner's rules. Two rules for the same (peer, request type, project) are refused
/// when the table is built, so the order of the rules can never decide between, say, a
/// refusal and `auto`.
#[derive(Debug, Default)]
pub struct RuleTable(Vec<Rule>);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "two rules for the same peer, request type and project: {peer} / {request_type} / {project}"
)]
pub struct DuplicateRule {
    pub peer: String,
    pub request_type: String,
    pub project: String,
}

impl RuleTable {
    pub fn new(rules: Vec<Rule>) -> Result<Self, DuplicateRule> {
        for (n, rule) in rules.iter().enumerate() {
            let same = |other: &Rule| {
                other.peer == rule.peer
                    && other.request_type == rule.request_type
                    && other.project == rule.project
            };
            if rules[..n].iter().any(same) {
                return Err(DuplicateRule {
                    peer: rule.peer.clone(),
                    request_type: rule.request_type.clone(),
                    project: rule.project.clone(),
                });
            }
        }
        Ok(Self(rules))
    }
}

impl RuleTable {
    /// All rules, in no particular order.
    pub fn rules(&self) -> &[Rule] {
        &self.0
    }

    /// The owner sets the rule for one (peer, request type, project), replacing any
    /// existing one.
    pub fn set(&mut self, rule: Rule) {
        self.remove(&rule.peer, &rule.request_type, &rule.project);
        self.0.push(rule);
    }

    /// The owner removes a rule; without one the answer is refusal.
    pub fn remove(&mut self, peer: &str, request_type: &str, project: &str) {
        self.0.retain(|r| {
            !(r.peer == peer && r.request_type == request_type && r.project == project)
        });
    }
}

impl Rules for RuleTable {
    fn lookup(&self, pairing_id: &str, request_type: &str, project: &str) -> Option<Rule> {
        self.0
            .iter()
            .find(|r| {
                r.peer == pairing_id && r.request_type == request_type && r.project == project
            })
            .cloned()
    }
}

// ---- replay markers (R6 to R9) ------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum MarkerError {
    #[error("the marker store is missing or unreadable: {0}")]
    Unavailable(String),
    #[error("the marker store could not be written: {0}")]
    Write(String),
    #[error("the marker store is already open elsewhere")]
    InUse,
    #[error("the marker store is readable and must not be recovered")]
    NotLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The marker was inserted durably; this delivery may continue.
    Claimed,
    /// A marker for this request ID exists: drop, no response.
    Repeat,
    /// The pairing holds `MAX_LIVE` markers: refuse; nothing is evicted.
    LimitReached,
}

#[derive(Default, Serialize, Deserialize)]
struct MarkerData {
    /// R8: requests created at or before this time are refused.
    #[serde(default, with = "time::serde::rfc3339::option")]
    barrier: Option<OffsetDateTime>,
    /// pairing -> request ID -> `expiresAt`.
    markers: BTreeMap<String, BTreeMap<String, String>>,
}

/// The agent's clock reading that the caller vouches for (R8): it is not earlier than
/// the clock was at any time before the markers were lost. Recovery is only possible
/// with such a reading. A caller that cannot vouch for its clock must not recover; the
/// pairing then stays suspended until the owners pair again.
#[derive(Clone, Copy, Debug)]
pub struct TrustedNow(pub OffsetDateTime);

/// Request-level replay markers of one agent, kept in one file with one owner. Whoever
/// creates, opens or recovers the store holds an exclusive lock on it until the value is
/// dropped; a second holder is refused, so two writers can never admit from stale copies.
/// A claim is one transaction: look up, check the limit, insert, and write to stable
/// storage before returning.
pub struct MarkerStore {
    path: PathBuf,
    data: MarkerData,
    /// Exclusive for the lifetime of this value. The data file is replaced atomically on
    /// every write, so the lock lives on a separate file.
    _lock: crate::forkguard::LockFile,
}

impl MarkerStore {
    fn lock(path: &Path) -> Result<crate::forkguard::LockFile, MarkerError> {
        let lock = crate::ownerfile::lock(&path.with_extension("lock"))
            .map_err(|e| MarkerError::Unavailable(e.to_string()))?;
        lock.try_lock().map_err(|_| MarkerError::InUse)?;
        Ok(lock)
    }

    fn read(path: &Path) -> Result<MarkerData, MarkerError> {
        let bytes = std::fs::read(path).map_err(|e| MarkerError::Unavailable(e.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|e| MarkerError::Unavailable(e.to_string()))
    }

    /// For a new agent: creates an empty store. Fails if one exists.
    pub fn create(path: &Path) -> Result<Self, MarkerError> {
        let lock = Self::lock(path)?;
        if path.exists() {
            return Err(MarkerError::Unavailable(
                "a marker store already exists".into(),
            ));
        }
        let store = Self {
            path: path.to_owned(),
            data: MarkerData::default(),
            _lock: lock,
        };
        store.write()?;
        Ok(store)
    }

    /// Opens an existing store. A missing or unreadable store is an error, never an
    /// empty store: the caller must decide whether it can [`MarkerStore::recover`].
    pub fn open(path: &Path) -> Result<Self, MarkerError> {
        let lock = Self::lock(path)?;
        Ok(Self {
            path: path.to_owned(),
            data: Self::read(path)?,
            _lock: lock,
        })
    }

    /// R8: after loss of the markers, and only then. A store that can still be read is
    /// never recovered: that would clear live markers. With a clock reading the caller
    /// vouches for, records the recovery barrier (that time + `SKEW`) durably before
    /// anything can be claimed; every request created at or before the barrier is
    /// refused from then on.
    pub fn recover(path: &Path, now: TrustedNow) -> Result<Self, MarkerError> {
        let lock = Self::lock(path)?;
        if Self::read(path).is_ok() {
            return Err(MarkerError::NotLost);
        }
        let data = MarkerData {
            barrier: Some(now.0 + SKEW),
            markers: BTreeMap::new(),
        };
        let store = Self {
            path: path.to_owned(),
            data,
            _lock: lock,
        };
        store.write()?;
        Ok(store)
    }

    pub fn barrier(&self) -> Option<OffsetDateTime> {
        self.data.barrier
    }

    /// R6, R7. Markers whose `expiresAt` + `SKEW` has passed are removed first; a live
    /// marker is never removed.
    pub fn claim(
        &mut self,
        pairing_id: &str,
        request_id: &str,
        expires_at: OffsetDateTime,
        now: OffsetDateTime,
    ) -> Result<Claim, MarkerError> {
        let markers = self.data.markers.entry(pairing_id.to_owned()).or_default();
        markers.retain(|_, expiry| {
            OffsetDateTime::parse(expiry, &Rfc3339)
                .map(|e| now <= e + SKEW)
                .unwrap_or(true)
        });
        if markers.contains_key(request_id) {
            return Ok(Claim::Repeat);
        }
        if markers.len() >= MAX_LIVE {
            return Ok(Claim::LimitReached);
        }
        let expiry = expires_at
            .format(&Rfc3339)
            .map_err(|e| MarkerError::Write(e.to_string()))?;
        markers.insert(request_id.to_owned(), expiry);
        if let Err(e) = self.write() {
            // Not durable, so not claimed.
            if let Some(markers) = self.data.markers.get_mut(pairing_id) {
                markers.remove(request_id);
            }
            return Err(e);
        }
        Ok(Claim::Claimed)
    }

    fn write(&self) -> Result<(), MarkerError> {
        use std::io::Write;
        let err = |e: std::io::Error| MarkerError::Write(e.to_string());
        let tmp = self.path.with_extension("tmp");
        // A new owner-only file each time, never a leftover reused.
        let mut file = crate::ownerfile::staging(&tmp).map_err(err)?;
        let bytes =
            serde_json::to_vec(&self.data).map_err(|e| MarkerError::Write(e.to_string()))?;
        file.write_all(&bytes).map_err(err)?;
        file.sync_all().map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)?;
        if let Some(dir) = self.path.parent() {
            std::fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(err)?;
        }
        Ok(())
    }
}

// ---- the decision (8.2) ------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Answer,
    NoFacts,
}

/// One fact behind one statement of a composed reply: which fact, and which stored
/// generation of it. Local only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactUse {
    pub(crate) fact_id: String,
    pub(crate) generation: u64,
}

/// A composed reply before release (8.5). It can only be made by [`Responder::handle`],
/// from facts the source returned for the request's scope: the snapshot and the list of
/// facts behind it are produced together, one entry per statement, and neither can be
/// changed from outside this crate. Only the snapshot is ever sent; the rest stays local.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseItem {
    pub(crate) pairing_id: String,
    pub(crate) request_id: String,
    pub(crate) request_type: String,
    pub(crate) project: String,
    pub(crate) expires_at: OffsetDateTime,
    /// The fact behind each statement of the snapshot, in order (G3a, G9). Never sent.
    pub(crate) uses: Vec<FactUse>,
    pub(crate) outcome: Outcome,
    /// The reply `task` exactly as it would be sent.
    pub(crate) snapshot: Value,
    /// The effective decision (8.1) at composition: `Auto` or `NeedsApproval`.
    pub(crate) decision: Decision,
    /// The question this reply answers, as admitted, for the owner's review only (A1).
    /// Kept in memory with the held item and discarded with it; never sent, stored or
    /// written anywhere else.
    pub(crate) question: AskedQuestion,
}

/// The most parts of a question that are kept and shown with its held reply (A1).
pub const MAX_QUESTION_PARTS: usize = 16;
/// The most characters of a question that are kept and shown, counted as `show` writes
/// them (escapes included, quotes excluded).
pub const MAX_QUESTION_SHOWN: usize = 4000;
/// The most questions kept across all held replies at once, whatever their size: each
/// is within [`MAX_QUESTION_PARTS`] and [`MAX_QUESTION_SHOWN`], an empty one included, so
/// this bounds both the parts and the text kept.
pub const MAX_QUESTIONS_KEPT: usize = 64;

/// The question a held reply answers, as far as it is kept. Untrusted data. Its `Debug`
/// shows no text, so that it cannot reach a log or an error by accident.
#[derive(Clone, PartialEq)]
pub enum AskedQuestion {
    /// The request's text parts exactly as admitted, within the bounds.
    Kept(Vec<String>),
    /// Over [`MAX_QUESTION_PARTS`] or [`MAX_QUESTION_SHOWN`]: nothing of it is kept.
    TooLong,
    /// Within the bounds, but [`MAX_QUESTIONS_KEPT`] held replies already keep theirs:
    /// nothing of it is kept.
    NotKept,
}

impl AskedQuestion {
    /// Keeps `parts` if they are within the bounds. The bounds are checked as the parts
    /// are read, so nothing over them is copied.
    pub(crate) fn admit<'a>(parts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut kept = Vec::new();
        let mut shown = 0;
        for part in parts {
            if kept.len() == MAX_QUESTION_PARTS {
                return Self::TooLong;
            }
            for c in part.chars() {
                shown += crate::shown::quoted_len(c);
                if shown > MAX_QUESTION_SHOWN {
                    return Self::TooLong;
                }
            }
            kept.push(part.to_owned());
        }
        Self::Kept(kept)
    }

    /// The parts, if they were kept.
    pub fn parts(&self) -> Option<&[String]> {
        match self {
            Self::Kept(parts) => Some(parts),
            _ => None,
        }
    }

    /// Whether the question was kept: it then counts towards [`MAX_QUESTIONS_KEPT`].
    pub(crate) fn is_kept(&self) -> bool {
        matches!(self, Self::Kept(_))
    }

    /// Its length as `show` writes it (at most [`MAX_QUESTION_SHOWN`]).
    #[cfg(test)]
    pub(crate) fn kept_len(&self) -> usize {
        self.parts()
            .unwrap_or_default()
            .iter()
            .flat_map(|part| part.chars())
            .map(crate::shown::quoted_len)
            .sum()
    }
}

impl std::fmt::Debug for AskedQuestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Kept(parts) => {
                write!(f, "AskedQuestion({} part(s), withheld)", parts.len())
            }
            Self::TooLong => write!(f, "AskedQuestion(too long, not kept)"),
            Self::NotKept => write!(f, "AskedQuestion(not kept)"),
        }
    }
}

impl ReleaseItem {
    pub fn pairing_id(&self) -> &str {
        &self.pairing_id
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }
    pub fn request_type(&self) -> &str {
        &self.request_type
    }
    pub fn project(&self) -> &str {
        &self.project
    }
    pub fn expires_at(&self) -> OffsetDateTime {
        self.expires_at
    }
    pub fn outcome(&self) -> Outcome {
        self.outcome
    }
    pub fn decision(&self) -> Decision {
        self.decision
    }
    /// IDs of the facts used, in the order of the statements.
    pub fn fact_ids(&self) -> Vec<&str> {
        self.uses.iter().map(|u| u.fact_id.as_str()).collect()
    }
    /// The composed reply. Not a permission to send it: only the release gate sends.
    pub fn snapshot(&self) -> &Value {
        &self.snapshot
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Handled {
    /// A repeat of a recorded request: no processing, no response.
    NoResponse,
    /// The uniform refusal is owed for this request ID (D1). Nothing was retrieved.
    Refuse,
    /// A reply was composed from in-scope facts and awaits release.
    Release(ReleaseItem),
}

#[derive(Debug, thiserror::Error)]
pub enum InboxError {
    #[error(transparent)]
    Markers(#[from] MarkerError),
    #[error(transparent)]
    Source(#[from] SourceError),
}

pub struct Responder<'a, F: FactSource, R: Rules> {
    pub facts: &'a F,
    pub rules: &'a R,
    pub markers: &'a mut MarkerStore,
}

/// The type and project of a request that reached the rule table, or `None`.
pub type Reached = Option<(String, String)>;

impl<F: FactSource, R: Rules> Responder<'_, F, R> {
    /// Steps 2 to 5 of spec 8.2 for a request that the transport authenticated and whose
    /// ID, version and extension the envelope layer already accepted. `message` is the
    /// A2A message of the request; `task_id` is the ID to give a composed reply.
    pub fn handle(
        &mut self,
        pairing_id: &str,
        message: &Value,
        now: OffsetDateTime,
        task_id: &str,
    ) -> Result<Handled, InboxError> {
        self.handle_admitted(pairing_id, message, now, task_id)
            .map(|(handled, ..)| handled)
    }

    /// [`Responder::handle`], and also the type and project of the request if it
    /// passed step 2 (format, validity, the replay barrier and the claim) and so
    /// reached the rule table. `None` for a request refused before that: nothing of it
    /// is to be shown to the owner. The last value says whether it was refused because no
    /// rule covers it (not a refusing rule, nor any later step).
    pub fn handle_admitted(
        &mut self,
        pairing_id: &str,
        message: &Value,
        now: OffsetDateTime,
        task_id: &str,
    ) -> Result<(Handled, Reached, bool), InboxError> {
        let mut admitted = None;
        let mut no_rule = false;
        let handled = self.handle_steps(
            pairing_id,
            message,
            now,
            task_id,
            &mut admitted,
            &mut no_rule,
        )?;
        Ok((handled, admitted, no_rule))
    }

    fn handle_steps(
        &mut self,
        pairing_id: &str,
        message: &Value,
        now: OffsetDateTime,
        task_id: &str,
        admitted: &mut Option<(String, String)>,
        no_rule: &mut bool,
    ) -> Result<Handled, InboxError> {
        // Step 2: required metadata and format, validity, then the claim.
        let Some(request) = Request::parse(message) else {
            return Ok(Handled::Refuse);
        };
        if !request.valid_at(now)
            || self
                .markers
                .barrier()
                .is_some_and(|barrier| request.created_at <= barrier)
        {
            return Ok(Handled::Refuse);
        }
        match self
            .markers
            .claim(pairing_id, &request.id, request.expires_at, now)?
        {
            Claim::Repeat => return Ok(Handled::NoResponse),
            Claim::LimitReached => return Ok(Handled::Refuse),
            Claim::Claimed => {}
        }
        *admitted = Some((request.request_type.clone(), request.project.clone()));

        // Step 3: the rule table, and nothing else.
        let Some(rule) = self
            .rules
            .lookup(pairing_id, &request.request_type, &request.project)
        else {
            *no_rule = true;
            return Ok(Handled::Refuse);
        };
        if rule.decision == Decision::Refuse {
            return Ok(Handled::Refuse);
        }

        // Step 4: the first and only access to private data, for this project and type.
        let in_scope = self.facts.facts(&request.project, &request.request_type)?;
        // F1, F3: a source that returns anything out of scope is not trusted at all.
        if in_scope
            .iter()
            .any(|f| f.project != request.project || !f.answers.contains(&request.request_type))
        {
            return Ok(Handled::Refuse);
        }

        // Step 5: compose from matching in-scope facts only. The text of the question
        // selects among them; it cannot widen the scope (R4, F2). A reply stays within
        // the limits (5.1): the matching facts are taken in order while the parts and
        // their text fit.
        let mut used: Vec<&ValidFact> = Vec::new();
        let mut chars = 0;
        for fact in in_scope
            .iter()
            .filter(|f| matches_question(f, &request.question))
        {
            let n = fact.statement.chars().count();
            if used.len() == MAX_PARTS || chars + n > MAX_TEXT_CHARS {
                break;
            }
            chars += n;
            used.push(fact);
        }
        let outcome = if used.is_empty() {
            Outcome::NoFacts
        } else {
            Outcome::Answer
        };
        let mut task = json!({
            "id": task_id,
            "status": { "state": "TASK_STATE_COMPLETED" },
            "metadata": { REPLY_EXT: {
                "inReplyTo": request.id,
                "outcome": if used.is_empty() { "no-facts" } else { "answer" },
            } },
        });
        if !used.is_empty() {
            // A fact whose provenance cannot be written out is not used: no reply is
            // ever composed with a blank in place of a source or a time.
            // The time is sent in UTC (section 7), whatever offset the record was
            // written with: the owner's clock offset is not something a reply discloses.
            let mut provenance = Vec::new();
            for fact in &used {
                let Some(entry) = sent_provenance(fact) else {
                    return Ok(Handled::Refuse);
                };
                provenance.push(entry);
            }
            task["artifacts"] = json!([{
                "artifactId": format!("{task_id}-a1"),
                "parts": used.iter().map(|f| json!({ "text": f.statement })).collect::<Vec<_>>(),
                "metadata": { REPLY_EXT: { "provenance": provenance } },
            }]);
        }
        let needs_review = rule.require_reviewed && used.iter().any(|f| !f.reviewed);
        let decision = if rule.decision == Decision::Auto && !needs_review {
            Decision::Auto
        } else {
            Decision::NeedsApproval
        };
        Ok(Handled::Release(ReleaseItem {
            pairing_id: pairing_id.to_owned(),
            request_id: request.id,
            request_type: request.request_type,
            project: request.project,
            expires_at: request.expires_at,
            uses: used
                .iter()
                .map(|f| FactUse {
                    fact_id: f.id.clone(),
                    generation: f.generation(),
                })
                .collect(),
            outcome,
            snapshot: task,
            decision,
            question: request.asked,
        }))
    }
}

/// The provenance entry a reply carries for `fact`, exactly as it is sent, or `None` if it
/// cannot be written out (then the fact is never used). The time is sent in UTC (section
/// 7), whatever offset the record was written with: the owner's clock offset is not
/// something a reply discloses.
pub fn sent_provenance(fact: &Fact) -> Option<Value> {
    // `checked_to_offset`: a time so close to the end of the representable range that its
    // UTC form does not exist is refused like any other provenance that cannot be written
    // out. The unchecked conversion would panic.
    let utc = fact
        .provenance
        .recorded_at
        .checked_to_offset(UtcOffset::UTC)?;
    let recorded_at = utc.format(&Rfc3339).ok()?;
    Some(json!({
        "source": fact.provenance.source,
        "project": fact.project,
        "recordedAt": recorded_at,
    }))
}

/// How long a refusal or an `unsupported` answer is kept for the transport when the
/// request has no usable deadline of its own (spec G10b).
pub const NO_DEADLINE_GRACE: Duration = Duration::minutes(5);

/// Until when an answer to this request (a refusal, or `unsupported`) may be kept and
/// handed over: the request's own `expiresAt` if the request is well formed and valid
/// under R3 at `now`; otherwise [`NO_DEADLINE_GRACE`] from `now`. A deadline the
/// request states but R3 refused is never used.
pub fn answer_deadline(message: &Value, now: OffsetDateTime) -> OffsetDateTime {
    match Request::parse(message) {
        Some(request) if request.valid_at(now) => request.expires_at,
        _ => now + NO_DEADLINE_GRACE,
    }
}

/// The `expiresAt` a request states, if it states one that can be read.
pub fn expiry_of(message: &Value) -> Option<OffsetDateTime> {
    let stated = message
        .get("metadata")?
        .get(REQUEST_EXT)?
        .get("expiresAt")?
        .as_str()?;
    OffsetDateTime::parse(stated, &Rfc3339).ok()
}

/// The fields of a request this module acts on (section 6).
struct Request {
    id: String,
    request_type: String,
    project: String,
    created_at: OffsetDateTime,
    expires_at: OffsetDateTime,
    /// The question's text parts joined, for matching facts only (F3).
    question: String,
    /// The question's text parts as kept for the owner's review (A1), within the bounds.
    asked: AskedQuestion,
}

impl Request {
    /// Every required field must be present and well formed, the role exactly
    /// `ROLE_USER`, the type registered (R1), the times wire times and the question within
    /// the limits (5.1). Anything else is refused before the claim; the question is
    /// measured before any of it is copied.
    fn parse(message: &Value) -> Option<Self> {
        let id = message
            .get("messageId")?
            .as_str()
            .filter(|id| usable_id(id))?;
        if message.get("role")?.as_str()? != "ROLE_USER" {
            return None;
        }
        let ext = message.get("metadata")?.get(REQUEST_EXT)?.as_object()?;
        let known = ["type", "project", "createdAt", "expiresAt"];
        if ext.len() != known.len() || !known.iter().all(|k| ext.contains_key(*k)) {
            return None;
        }
        let request_type = ext["type"].as_str().filter(|t| REQUEST_TYPES.contains(t))?;
        let project = ext["project"]
            .as_str()
            .filter(|p| !p.is_empty() && p.len() <= MAX_PROJECT_BYTES)?;
        let created_at = utc_time(ext["createdAt"].as_str()?)?;
        let expires_at = utc_time(ext["expiresAt"].as_str()?)?;
        let parts = message.get("parts")?.as_array()?;
        if parts.len() > MAX_PARTS {
            return None;
        }
        let mut chars = 0;
        for part in parts {
            chars += chars_up_to(part.get("text")?.as_str()?, MAX_TEXT_CHARS);
            if chars > MAX_TEXT_CHARS {
                return None;
            }
        }
        let mut question = String::new();
        let mut texts = Vec::with_capacity(parts.len());
        for part in parts {
            let text = part.get("text")?.as_str()?;
            texts.push(text);
            question.push_str(text);
            question.push(' ');
        }
        Some(Self {
            id: id.to_owned(),
            request_type: request_type.to_owned(),
            project: project.to_owned(),
            created_at,
            expires_at,
            question,
            asked: AskedQuestion::admit(texts),
        })
    }

    /// R3.
    fn valid_at(&self, now: OffsetDateTime) -> bool {
        self.created_at <= now + SKEW
            && now < self.expires_at
            && self.expires_at - self.created_at <= MAX_VALIDITY
    }
}

/// The pilot's matcher: a fact matches a question that contains one of its synonyms, or
/// shares at least two words of four or more letters with its statement, two words
/// counting as the same when their stems are ([`stem`]: `open`, `opens`, `opened` and
/// `opening` are one). Deliberately simple and deterministic; it only ever selects among
/// facts already in scope.
fn matches_question(fact: &Fact, question: &str) -> bool {
    let question = question.to_lowercase();
    if fact
        .synonyms
        .iter()
        .any(|s| !s.trim().is_empty() && question.contains(&s.to_lowercase()))
    {
        return true;
    }
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 4)
            .map(stem)
            .collect()
    };
    let asked = words(&question);
    let mut shared: Vec<String> = words(&fact.statement.to_lowercase())
        .into_iter()
        .filter(|w| asked.contains(w))
        .collect();
    shared.sort();
    shared.dedup();
    shared.len() >= 2
}

/// A word's stem for [`matches_question`]: the word without one ending, `-ing`, `-ed` or
/// `-s` (not `-ss`), when at least three letters remain; otherwise the word itself. No
/// dictionary and no other rule.
fn stem(word: &str) -> String {
    let letters = |s: &str| s.chars().count();
    for ending in ["ing", "ed"] {
        if let Some(rest) = word.strip_suffix(ending) {
            if letters(rest) >= 3 {
                return rest.to_owned();
            }
        }
    }
    if let Some(rest) = word.strip_suffix('s') {
        if !rest.ends_with('s') && letters(rest) >= 3 {
            return rest.to_owned();
        }
    }
    word.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact_saying(statement: &str) -> Fact {
        Fact {
            id: "fact-0001".into(),
            project: "general".into(),
            answers: vec!["fact.lookup".into()],
            statement: statement.into(),
            provenance: Provenance {
                source: "site notice".into(),
                recorded_at: OffsetDateTime::UNIX_EPOCH,
            },
            synonyms: Vec::new(),
            reviewed: true,
        }
    }

    /// Word forms meet at their stem: a question with "open" finds a fact with "opens",
    /// and so for "-ed", "-ing" and a plural "-s". The threshold is unchanged: two shared
    /// stems of words of four or more letters.
    #[test]
    fn word_forms_meet_at_their_stem() {
        let fact = fact_saying("The greenhouse opens at 08:00.");
        assert!(matches_question(&fact, "When does the greenhouse open?"));
        assert!(matches_question(&fact, "Is the greenhouse opened yet?"));
        assert!(matches_question(&fact, "Greenhouse opening hours?"));
        let fact = fact_saying("Seed orders are due on 2030-03-01.");
        assert!(matches_question(&fact, "When is the seed order due?"));
        for (word, stemmed) in [
            ("opens", "open"),
            ("opened", "open"),
            ("opening", "open"),
            ("orders", "order"),
            ("class", "class"),
            ("used", "used"),
            ("bus", "bus"),
        ] {
            assert_eq!(stem(word), stemmed, "{word}");
        }
    }

    /// No match without two shared stems: one shared word is not enough, and words that
    /// only look alike after stripping more than one ending do not meet.
    #[test]
    fn one_shared_stem_is_no_match() {
        let fact = fact_saying("The greenhouse opens at 08:00.");
        assert!(!matches_question(&fact, "When does the shop open?"));
        assert!(!matches_question(&fact, "Is the greenhouse heated?"));
        assert!(!matches_question(&fact, "What about the garden?"));
    }

    /// Mutation (#49, invariant (c)): a mutated request that is not a request (rejected by
    /// Request::parse) reaches no rule and no fact, records no marker, and gets the uniform
    /// refusal.
    #[test]
    fn a_mutated_request_that_is_not_one_reaches_no_rule_and_no_fact() {
        use crate::mutate::{each_case, mutate_value};
        use std::cell::Cell;
        struct CountedRules(Cell<usize>);
        impl Rules for CountedRules {
            fn lookup(&self, _: &str, _: &str, _: &str) -> Option<Rule> {
                self.0.set(self.0.get() + 1);
                None
            }
        }
        struct CountedFacts(Cell<usize>);
        impl FactSource for CountedFacts {
            fn facts(&self, _: &str, _: &str) -> Result<Vec<ValidFact>, SourceError> {
                self.0.set(self.0.get() + 1);
                Ok(Vec::new())
            }
        }
        let dir = std::env::temp_dir().join(format!("inbox-mut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut markers = MarkerStore::create(&dir.join("markers.json")).unwrap();
        let example: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/request.json")).unwrap();
        let seed = example["content"]["body"]["message"].clone();
        let now = OffsetDateTime::parse("2030-02-12T10:01:00Z", &Rfc3339).unwrap();
        let mut checked = 0;
        each_case(
            "inbox::Responder (invalid requests)",
            0xED,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let mutant = mutate_value(rng, &seed);
                if Request::parse(&mutant).is_some() {
                    return;
                }
                checked += 1;
                let (rules, facts) = (CountedRules(Cell::new(0)), CountedFacts(Cell::new(0)));
                let live =
                    |m: &MarkerStore| m.data.markers.values().map(BTreeMap::len).sum::<usize>();
                let before = live(&markers);
                let mut responder = Responder {
                    facts: &facts,
                    rules: &rules,
                    markers: &mut markers,
                };
                let handled = responder
                    .handle("pairing-0001", &mutant, now, "task-mut")
                    .unwrap();
                assert!(matches!(handled, Handled::Refuse), "{handled:?}");
                assert_eq!(
                    (rules.0.get(), facts.0.get()),
                    (0, 0),
                    "a rule or fact was consulted"
                );
                assert_eq!(live(&markers), before, "a marker was recorded");
            },
        );
        assert!(checked > 0, "no mutant was an invalid request");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mutation (#49): Request::parse never panics, and a request it accepts is within the
    /// wire rules: role, wire times, project, parts and characters (5.1).
    #[test]
    fn mutated_requests_are_parsed_within_the_rules() {
        use crate::envelope::{chars_up_to, utc_time};
        use crate::mutate::{each_case, mutate_value};
        let example: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/request.json")).unwrap();
        let seed = example["content"]["body"]["message"].clone();
        each_case(
            "inbox::Request::parse",
            0xE8,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let mutant = mutate_value(rng, &seed);
                if let Some(request) = Request::parse(&mutant) {
                    assert_eq!(mutant["role"], "ROLE_USER");
                    let ext = &mutant["metadata"][REQUEST_EXT];
                    assert!(utc_time(ext["createdAt"].as_str().unwrap()).is_some());
                    assert!(utc_time(ext["expiresAt"].as_str().unwrap()).is_some());
                    assert!(request.project.len() <= MAX_PROJECT_BYTES);
                    let parts = mutant["parts"].as_array().unwrap();
                    assert!(parts.len() <= MAX_PARTS);
                    let chars: usize = parts
                        .iter()
                        .map(|p| chars_up_to(p["text"].as_str().unwrap(), MAX_TEXT_CHARS))
                        .sum();
                    assert!(chars <= MAX_TEXT_CHARS);
                }
            },
        );
    }

    /// Mutation (#49): facts are loaded without panic, and every fact loaded is within
    /// what a reply may carry.
    #[test]
    fn mutated_facts_are_loaded_within_the_rules() {
        use crate::mutate::{each_case, mutate_value};
        let seed: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/fact.json")).unwrap();
        each_case(
            "inbox::load_facts",
            0xE9,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let (facts, _rejected) = load_facts(&Value::Array(vec![mutate_value(rng, &seed)]));
                for fact in &facts {
                    assert!(fact.statement.chars().count() <= MAX_TEXT_CHARS);
                    assert!(fact.provenance.source.chars().count() <= MAX_SOURCE_CHARS);
                    assert!(fact.project.len() <= MAX_PROJECT_BYTES);
                }
            },
        );
    }

    /// The parts of an admitted question are kept exactly, with their boundaries, for the
    /// owner's review (A1); matching still uses them joined. Their `Debug` withholds them.
    #[test]
    fn a_request_keeps_its_question_parts_exactly() {
        let example: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/request.json")).unwrap();
        let mut message = example["content"]["body"]["message"].clone();
        let parts = ["synthetic first\u{202e} part", "", "line\nthree"];
        message["parts"] = Value::Array(
            parts
                .iter()
                .map(|text| serde_json::json!({ "text": text }))
                .collect(),
        );
        let request = Request::parse(&message).expect("a valid request");
        assert_eq!(request.asked.parts(), Some(&parts.map(String::from)[..]));
        assert_eq!(
            request.question,
            "synthetic first\u{202e} part  line\nthree "
        );
        let debug = format!("{:?}", request.asked);
        assert_eq!(debug, "AskedQuestion(3 part(s), withheld)");
        assert!(!debug.contains("synthetic"));

        // Over the kept bounds, nothing of the question is kept; matching is unchanged.
        // Within the wire limits (4000 characters) a question can still be over them, as
        // `show` writes it: each line break is written as two characters.
        let breaks = "\n".repeat(MAX_TEXT_CHARS);
        message["parts"] = serde_json::json!([{ "text": breaks }]);
        let request = Request::parse(&message).expect("a valid request");
        assert_eq!(request.asked, AskedQuestion::TooLong);
        assert_eq!(request.question, format!("{breaks} "));
        // Over the wire limits, the request is not a request at all.
        message["parts"] = Value::Array(vec![serde_json::json!({ "text": "x" }); 17]);
        assert!(Request::parse(&message).is_none());
        assert_eq!(
            format!("{:?}", request.asked),
            "AskedQuestion(too long, not kept)"
        );
    }

    /// The bounds are on the question as `show` writes it: 16 parts, and 4000 characters
    /// with escapes counted (quotes excluded). One more of either, and nothing is kept.
    #[test]
    fn a_question_is_kept_only_within_its_bounds() {
        let part = "p".repeat(10);
        let sixteen = vec![part.as_str(); MAX_QUESTION_PARTS];
        assert!(AskedQuestion::admit(sixteen.clone()).parts().is_some());
        let mut seventeen = sixteen;
        seventeen.push("");
        assert_eq!(AskedQuestion::admit(seventeen), AskedQuestion::TooLong);

        let full = "x".repeat(MAX_QUESTION_SHOWN);
        let kept = AskedQuestion::admit([full.as_str()]);
        assert_eq!(kept.kept_len(), MAX_QUESTION_SHOWN);
        let over = "x".repeat(MAX_QUESTION_SHOWN + 1);
        assert_eq!(
            AskedQuestion::admit([over.as_str()]),
            AskedQuestion::TooLong
        );
        // Across parts.
        let half = "x".repeat(MAX_QUESTION_SHOWN / 2);
        assert!(AskedQuestion::admit([half.as_str(), half.as_str()])
            .parts()
            .is_some());
        assert_eq!(
            AskedQuestion::admit([half.as_str(), half.as_str(), "x"]),
            AskedQuestion::TooLong
        );
        // Escapes count: 800 controls show as 4000 characters, 801 as 4005. A quote or a
        // backslash shows as two.
        let controls = "\u{1}".repeat(800);
        assert_eq!(
            AskedQuestion::admit([controls.as_str()]).kept_len(),
            MAX_QUESTION_SHOWN
        );
        let more = "\u{1}".repeat(801);
        assert_eq!(
            AskedQuestion::admit([more.as_str()]),
            AskedQuestion::TooLong
        );
        let quotes = "\"".repeat(MAX_QUESTION_SHOWN / 2 + 1);
        assert_eq!(
            AskedQuestion::admit([quotes.as_str()]),
            AskedQuestion::TooLong
        );
        // Nothing at all is a question of no parts, kept.
        let none: [&str; 0] = [];
        assert_eq!(AskedQuestion::admit(none).parts(), Some(&[][..]));
    }
}
