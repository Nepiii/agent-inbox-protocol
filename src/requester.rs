//! The agent requester interface (`docs/spec/v0.1/agent-requester.md`): templates the
//! owner wrote, grants the owner gave in the running process, and the handles through
//! which an agent harness follows its own questions.
//!
//! Everything here is in memory and local. Nothing is written to disk (G2, G7): a new
//! process starts with no grants and no handles, and an answer to a question asked
//! before a restart is an unmatched reply, dropped unseen by the owner's runtime.
//!
//! The agent side reaches this only through [`Requester::ask`], [`Requester::grants_for`]
//! and [`Requester::answer`]. Grants are made and ended only by the owner
//! ([`Requester::create_grant`], [`Requester::end_grant`]). The owner's runtime moves an
//! accepted ask through its take ([`Requester::next_take`], [`Requester::may_take`],
//! [`Requester::taken`]) and hands arrivals to it ([`Requester::arrival`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{json, Map, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

use crate::envelope::{usable_id, REPLY_EXT, REQUEST_EXT};
use crate::inbox::REQUEST_TYPES;

/// The longest a grant may last (G2 table).
pub const MAX_GRANT: Duration = Duration::hours(24);
/// The most asks one grant may allow.
pub const MAX_ASKS: u32 = 50;
/// The longest a template's request may be valid: seven days (protocol R3).
pub const MAX_VALID_MINUTES: i64 = 7 * 24 * 60;
/// Most grants alive at once in one owner process.
pub const MAX_GRANTS: usize = 64;

// ---- templates ---------------------------------------------------------------------------

/// What one placeholder of a template accepts (T1). There is no free-text kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Choice(Vec<String>),
    Date,
    Integer { min: i64, max: i64 },
    Reference { max_length: usize },
}

impl InputKind {
    /// The input as it is shown and as `inbox_grants` lists it.
    pub fn to_json(&self) -> Value {
        match self {
            InputKind::Choice(values) => json!({ "kind": "choice", "values": values }),
            InputKind::Date => json!({ "kind": "date" }),
            InputKind::Integer { min, max } => json!({ "kind": "integer", "min": min, "max": max }),
            InputKind::Reference { max_length } => {
                json!({ "kind": "reference", "maxLength": max_length })
            }
        }
    }

    /// What the owner is shown before confirming a grant (G1).
    pub fn describe(&self) -> String {
        match self {
            InputKind::Choice(values) => format!("one of: {}", values.join(", ")),
            InputKind::Date => "a date, YYYY-MM-DD".into(),
            InputKind::Integer { min, max } => format!("a whole number from {min} to {max}"),
            InputKind::Reference { max_length } => format!(
                "1 to {max_length} characters from A-Z a-z 0-9 - _ . (any value of that form)"
            ),
        }
    }

    /// The text a value puts into the question, if the value is of this kind.
    fn accept(&self, value: &Value) -> Option<String> {
        match self {
            InputKind::Choice(values) => {
                let v = value.as_str()?;
                values.iter().any(|c| c == v).then(|| v.to_owned())
            }
            InputKind::Date => {
                let v = value.as_str()?;
                let bytes = v.as_bytes();
                let shaped = bytes.len() == 10
                    && bytes[4] == b'-'
                    && bytes[7] == b'-'
                    && v.chars()
                        .enumerate()
                        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
                if !shaped {
                    return None;
                }
                // A real calendar date: no 2030-02-30.
                let year: i32 = v[0..4].parse().ok()?;
                let month = time::Month::try_from(v[5..7].parse::<u8>().ok()?).ok()?;
                let day: u8 = v[8..10].parse().ok()?;
                time::Date::from_calendar_date(year, month, day)
                    .ok()
                    .map(|_| v.to_owned())
            }
            InputKind::Integer { min, max } => {
                let v = value.as_i64()?;
                (*min..=*max).contains(&v).then(|| v.to_string())
            }
            InputKind::Reference { max_length } => {
                let v = value.as_str()?;
                let ok = !v.is_empty()
                    && v.chars().count() <= *max_length
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
                ok.then(|| v.to_owned())
            }
        }
    }
}

/// One owner-written template (5.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub id: String,
    pub request_type: String,
    pub project: String,
    pub text: String,
    pub inputs: BTreeMap<String, InputKind>,
    pub valid_minutes: i64,
}

/// Why an agent's inputs were not accepted. Only a name the template declares is ever
/// named; no value is repeated (6, AR8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputError {
    Named(String),
    Unnamed,
}

impl Template {
    /// The question as the peer will read it, or why the inputs do not fit (T1, T2).
    pub fn render(&self, inputs: &Map<String, Value>) -> Result<String, InputError> {
        if inputs.keys().any(|name| !self.inputs.contains_key(name)) {
            return Err(InputError::Unnamed);
        }
        let mut values = BTreeMap::new();
        for (name, kind) in &self.inputs {
            let Some(value) = inputs.get(name) else {
                return Err(InputError::Unnamed);
            };
            let Some(text) = kind.accept(value) else {
                return Err(InputError::Named(name.clone()));
            };
            values.insert(name.as_str(), text);
        }
        let mut out = String::with_capacity(self.text.len());
        let mut rest = self.text.as_str();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let close = after.find('}').ok_or(InputError::Unnamed)?;
            let value = values.get(&after[..close]).ok_or(InputError::Unnamed)?;
            out.push_str(value);
            rest = &after[close + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    /// The text with each placeholder marked, for the owner's confirmation (G1).
    pub fn marked_text(&self) -> String {
        self.text.replace('{', "<").replace('}', ">")
    }

    pub fn to_json(&self) -> Value {
        let inputs: Map<String, Value> = self
            .inputs
            .iter()
            .map(|(name, kind)| (name.clone(), kind.to_json()))
            .collect();
        json!({ "id": self.id, "text": self.text, "inputs": inputs })
    }
}

/// A template record that was rejected at load: its position and why (T2). The record
/// itself is not repeated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedTemplate {
    pub index: usize,
    pub reason: &'static str,
}

/// The templates of `templates.json`, read once when `run` starts.
#[derive(Clone, Debug, Default)]
pub struct Templates(BTreeMap<String, Template>);

impl Templates {
    /// Loads the records of `templates.json`. A record that breaks a rule is rejected as
    /// a whole; the others are unaffected (T2). A record whose ID repeats an earlier one
    /// is rejected too.
    pub fn load(records: &Value) -> (Templates, Vec<RejectedTemplate>) {
        let mut templates = BTreeMap::new();
        let mut rejected = Vec::new();
        let Some(list) = records.as_array() else {
            return (
                Templates::default(),
                vec![RejectedTemplate {
                    index: 0,
                    reason: "templates.json is not a list",
                }],
            );
        };
        for (index, record) in list.iter().enumerate() {
            match parse_template(record) {
                Ok(t) if templates.contains_key(&t.id) => rejected.push(RejectedTemplate {
                    index,
                    reason: "its ID repeats an earlier template",
                }),
                Ok(t) => {
                    templates.insert(t.id.clone(), t);
                }
                Err(reason) => rejected.push(RejectedTemplate { index, reason }),
            }
        }
        (Templates(templates), rejected)
    }

    pub fn get(&self, id: &str) -> Option<&Template> {
        self.0.get(id)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn all(&self) -> impl Iterator<Item = &Template> {
        self.0.values()
    }
}

fn parse_template(record: &Value) -> Result<Template, &'static str> {
    let object = record.as_object().ok_or("not an object")?;
    let allowed = ["id", "type", "project", "text", "inputs", "validMinutes"];
    if object.keys().any(|k| !allowed.contains(&k.as_str())) || object.len() != allowed.len() {
        return Err("it has missing or unexpected fields");
    }
    let text_field = |name: &str| object[name].as_str().filter(|s| !s.is_empty());
    let id = text_field("id")
        .filter(|id| usable_id(id))
        .ok_or("unusable ID")?;
    let request_type = text_field("type")
        .filter(|t| REQUEST_TYPES.contains(t))
        .ok_or("unregistered request type")?;
    let project = text_field("project")
        .filter(|p| p.len() <= crate::envelope::MAX_PROJECT_BYTES)
        .ok_or("no project, or one longer than 128 bytes")?;
    let text = text_field("text").ok_or("no text")?;
    if text.chars().any(|c| c.is_control()) {
        return Err("its text has a control character");
    }
    // Rendered, each placeholder becomes a value of at most 64 characters (the longest an
    // input's grammar allows); the question must stay within the limit (spec 5.1).
    let longest = text.chars().count() + 64 * text.matches('{').count();
    if longest > crate::envelope::MAX_TEXT_CHARS {
        return Err("its text, with its inputs filled in, could be longer than 4000 characters");
    }
    let valid_minutes = object["validMinutes"]
        .as_i64()
        .filter(|m| (1..=MAX_VALID_MINUTES).contains(m))
        .ok_or("validity out of bounds")?;
    let inputs_object = object["inputs"]
        .as_object()
        .ok_or("inputs is not an object")?;
    let mut inputs = BTreeMap::new();
    for (name, spec) in inputs_object {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("an input name is not usable");
        }
        inputs.insert(name.clone(), parse_input(spec)?);
    }
    // T2: every placeholder has exactly one input, and every input is used; braces only
    // as placeholders.
    let mut placeholders = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err("its text has an unmatched brace");
        }
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or("its text has an unmatched brace")?;
        let name = &after[..close];
        if name.contains('{') {
            return Err("its text has an unmatched brace");
        }
        placeholders.push(name.to_owned());
        rest = &after[close + 1..];
    }
    let unique: BTreeSet<&String> = placeholders.iter().collect();
    if unique.len() != placeholders.len()
        || unique.len() != inputs.len()
        || unique.iter().any(|p| !inputs.contains_key(*p))
    {
        return Err("placeholders and inputs differ");
    }
    Ok(Template {
        id: id.to_owned(),
        request_type: request_type.to_owned(),
        project: project.to_owned(),
        text: text.to_owned(),
        inputs,
        valid_minutes,
    })
}

fn parse_input(spec: &Value) -> Result<InputKind, &'static str> {
    let object = spec.as_object().ok_or("an input is not an object")?;
    let only = |keys: &[&str]| object.keys().all(|k| keys.contains(&k.as_str()));
    match object.get("kind").and_then(Value::as_str) {
        Some("choice") if only(&["kind", "values"]) => {
            let values: Vec<String> = object
                .get("values")
                .and_then(Value::as_array)
                .ok_or("a choice has no values")?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or("a choice value is not text")?;
            let printable = |v: &String| {
                (1..=64).contains(&v.chars().count())
                    && !v.chars().any(|c| c.is_control() || c == '{' || c == '}')
            };
            if values.is_empty() || !values.iter().all(printable) {
                return Err("a choice value is not usable");
            }
            Ok(InputKind::Choice(values))
        }
        Some("date") if only(&["kind"]) => Ok(InputKind::Date),
        Some("integer") if only(&["kind", "min", "max"]) => {
            let min = object
                .get("min")
                .and_then(Value::as_i64)
                .ok_or("an integer has no min")?;
            let max = object
                .get("max")
                .and_then(Value::as_i64)
                .ok_or("an integer has no max")?;
            if min > max {
                return Err("an integer's range is empty");
            }
            Ok(InputKind::Integer { min, max })
        }
        Some("reference") if only(&["kind", "maxLength"]) => {
            let max_length = object
                .get("maxLength")
                .and_then(Value::as_u64)
                .filter(|n| (1..=64).contains(n))
                .ok_or("a reference's maxLength is out of bounds")?;
            Ok(InputKind::Reference {
                max_length: max_length as usize,
            })
        }
        _ => Err("an input has no allowed kind"),
    }
}

// ---- grants ------------------------------------------------------------------------------

/// What the owner asks for when making a grant (G1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantSpec {
    pub peer: String,
    pub templates: Vec<String>,
    pub purpose: String,
    pub max_asks: u32,
    pub minutes: i64,
}

/// A live grant. It exists only in the running owner process (G2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    pub caller_uid: u32,
    pub peer: String,
    pub request_type: String,
    pub project: String,
    pub templates: Vec<String>,
    pub purpose: String,
    pub max_asks: u32,
    pub asks_used: u32,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

impl Grant {
    pub fn asks_left(&self) -> u32 {
        self.max_asks.saturating_sub(self.asks_used)
    }
}

/// What ending a grant leaves behind, for the owner's message (G7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantEnd {
    pub grant: String,
    pub peer: String,
    /// Questions under it whose ciphertext is stored and still queued for delivery,
    /// with the latest deadline among them.
    pub queued: usize,
    pub latest: Option<OffsetDateTime>,
    /// Questions under it whose storage failed after their take, or whose outcome
    /// cannot be told: their outcome is not known (G6).
    pub uncertain: usize,
    /// Questions whose write was still unconfirmed when the grant ended: its final
    /// report ([`Requester::settled_reports`]) follows once they settle (G7).
    pub pending: usize,
    /// The peer's answers whose write to the agent had begun before the grant ended:
    /// the write completes (H3; Product Lead, 2026-11-29). Whether each was handed off
    /// is reported when it is known (`HandedOff` or `NotHandedOff`), not here. Zero in a
    /// later final report, which does not repeat this.
    pub handing: usize,
}

// ---- handles -----------------------------------------------------------------------------

/// The final status of a handle, returned once (H2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Final {
    Answered(Vec<Statement>),
    NoFacts,
    Refused,
    Expired,
    Uncertain,
}

/// One statement of an answer, as plain strings (H4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    pub text: String,
    pub source: String,
    pub project: String,
    pub recorded_at: String,
}

/// What `inbox_answer` returns for a live handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerStatus {
    Pending,
    Final(Final),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    /// Accepted (G3), waiting in memory for its take. The request is kept here.
    Accepted(Value),
    /// Its take is in progress.
    Taking,
    /// Stored as undelivered ciphertext (G6), under this queue identifier.
    Stored(Option<String>),
    /// Encryption or storage failed after the take (G6).
    Failed,
    /// The answer, or another final status, ready to be handed off once.
    Done(Final),
    /// Given to the endpoint, which may begin to write it only through its gate.
    /// Spent for the agent: asking again gives `unknown-handle`.
    Handing(Final, WriteGate),
}

const AUTHORIZED: u8 = 0;
const WRITING: u8 = 1;
const REVOKED: u8 = 2;

/// The one place where the start of a content-bearing write is ordered against the end of
/// its permission (H3): the endpoint moves the gate from authorized to writing
/// immediately before the first byte, and only before `not_after`; the owner moves it
/// from authorized to revoked when the grant ends, expires, its pairing goes or its
/// session ends. Whichever comes first wins. A write that began completes; none begins
/// after the revocation. Neither side waits for the other.
#[derive(Clone, Debug)]
pub struct WriteGate {
    state: std::sync::Arc<std::sync::atomic::AtomicU8>,
    not_after: OffsetDateTime,
}

impl PartialEq for WriteGate {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.state, &other.state)
    }
}

impl Eq for WriteGate {}

impl WriteGate {
    pub fn new(not_after: OffsetDateTime) -> Self {
        WriteGate {
            state: std::sync::Arc::new(std::sync::atomic::AtomicU8::new(AUTHORIZED)),
            not_after,
        }
    }

    /// The endpoint's side: true if the write may begin now, and from now on it counts as
    /// begun.
    pub fn begin(&self, now: OffsetDateTime) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        // A deadline that has passed revokes, whether or not the owner loop has seen it.
        if now >= self.not_after {
            let _ = self
                .state
                .compare_exchange(AUTHORIZED, REVOKED, SeqCst, SeqCst);
            return false;
        }
        self.state
            .compare_exchange(AUTHORIZED, WRITING, SeqCst, SeqCst)
            .is_ok()
    }

    /// The owner's side: true if no write had begun, and none will.
    fn revoke(&self) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        match self
            .state
            .compare_exchange(AUTHORIZED, REVOKED, SeqCst, SeqCst)
        {
            Ok(_) => true,
            Err(now) => now == REVOKED,
        }
    }
}

#[derive(Clone, Debug)]
struct HandleRecord {
    caller_uid: u32,
    session: u64,
    grant: String,
    pairing: String,
    request_id: String,
    expires_at: OffsetDateTime,
    stage: Stage,
}

/// Why an agent's call was not served. Codes only, without payload (6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentError {
    NotPermitted,
    InvalidInput(Option<String>),
    TooManyOpen,
    UnknownHandle,
}

impl AgentError {
    pub fn code(&self) -> &'static str {
        match self {
            AgentError::NotPermitted => "not-permitted",
            AgentError::InvalidInput(_) => "invalid-input",
            AgentError::TooManyOpen => "too-many-open",
            AgentError::UnknownHandle => "unknown-handle",
        }
    }
}

/// What became of an arrival offered to [`Requester::arrival`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArrivalFate {
    /// It answers a live handle; the handle now holds it until handed off.
    Kept { request_id: String },
    /// It answers an agent ask of this process whose handle has ended: discarded, and
    /// the owner sees one line with the request ID (G7).
    Discarded { request_id: String },
    /// Not an agent ask of this process (or a bare acknowledgement).
    NotOurs,
}

/// A take the owner's runtime should attempt next.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub handle: String,
    pub grant: String,
    pub pairing: String,
    pub request_id: String,
    pub message: Value,
    pub expires_at: OffsetDateTime,
}

#[derive(Clone, Debug, Default)]
struct GrantOutcomes {
    stored: Vec<(Option<String>, OffsetDateTime)>,
    uncertain: usize,
    /// Takes whose write may or may not have been confirmed: queue identifier and
    /// deadline. The queue decides (G6).
    unsettled: Vec<(String, OffsetDateTime)>,
}

/// A grant's end whose final report waits for unconfirmed writes. Everything is kept so
/// that the report is counted from the queue as it is when the last write settles.
#[derive(Clone, Debug)]
struct PendingReport {
    grant: String,
    peer: String,
    handing: usize,
    outcomes: GrantOutcomes,
}

/// The requester side of the agent interface, owned by the owner's runtime.
pub struct Requester {
    templates: Templates,
    grants: BTreeMap<String, Grant>,
    handles: BTreeMap<String, HandleRecord>,
    /// Handles in `Accepted`, in the order of their asks.
    order: VecDeque<String>,
    /// Agent asks of this process whose handle ended while their request may still be
    /// answered: (pairing, request ID) with its deadline. In memory only (G7).
    ended: BTreeMap<(String, String), OffsetDateTime>,
    /// Final statuses whose write had begun when their handle ended: (caller, session,
    /// request ID, from the peer), until the endpoint reports the write's outcome.
    writing: BTreeMap<String, (u32, u64, String, bool, String)>,
    /// Request IDs whose final status was not handed off, for the owner's lines.
    notices: Vec<String>,
    /// For each live grant, what its takes left behind, independent of any handle
    /// (G7): the queue identifiers of stored questions with their deadlines, and the
    /// number of takes whose outcome is not known. Bounded by the grant's asks; gone
    /// with the grant. In memory only.
    outcomes: BTreeMap<String, GrantOutcomes>,
    /// Ended grants whose final report waits (bounded by the grants' asks).
    reports: Vec<PendingReport>,
    random: Box<dyn FnMut() -> String>,
}

impl Requester {
    /// `random` must give a fresh, unpredictable string of at least 128 bits each time.
    pub fn new(templates: Templates, random: impl FnMut() -> String + 'static) -> Self {
        Requester {
            templates,
            grants: BTreeMap::new(),
            handles: BTreeMap::new(),
            order: VecDeque::new(),
            ended: BTreeMap::new(),
            writing: BTreeMap::new(),
            notices: Vec::new(),
            outcomes: BTreeMap::new(),
            reports: Vec::new(),
            random: Box::new(random),
        }
    }

    pub fn templates(&self) -> &Templates {
        &self.templates
    }

    /// Open agent questions: accepted, being taken, or stored and not yet answered.
    /// They count against the owner's limit of open questions.
    pub fn open(&self) -> usize {
        self.handles
            .values()
            .filter(|h| !matches!(h.stage, Stage::Done(_) | Stage::Failed | Stage::Handing(..)))
            .count()
    }

    // ---- the owner's side ----

    /// Makes a grant for `caller_uid` (G1). The caller has confirmed it on the terminal
    /// after being shown [`Requester::describe_grant`].
    pub fn create_grant(
        &mut self,
        spec: &GrantSpec,
        caller_uid: u32,
        now: OffsetDateTime,
        pairing_active: bool,
    ) -> Result<Grant, &'static str> {
        self.check_spec(spec, pairing_active)?;
        if self.grants.len() >= MAX_GRANTS {
            return Err("too many grants are live");
        }
        let first = self
            .templates
            .get(&spec.templates[0])
            .ok_or("no such template")?;
        let grant = Grant {
            id: format!("g-{}", (self.random)()),
            caller_uid,
            peer: spec.peer.clone(),
            request_type: first.request_type.clone(),
            project: first.project.clone(),
            templates: spec.templates.clone(),
            purpose: spec.purpose.clone(),
            max_asks: spec.max_asks,
            asks_used: 0,
            created_at: now,
            expires_at: now + Duration::minutes(spec.minutes),
        };
        self.grants.insert(grant.id.clone(), grant.clone());
        Ok(grant)
    }

    fn check_spec(&self, spec: &GrantSpec, pairing_active: bool) -> Result<(), &'static str> {
        if !pairing_active {
            return Err("that pairing is not active");
        }
        if spec.templates.is_empty() {
            return Err("a grant needs at least one template");
        }
        let mut scope = None;
        for id in &spec.templates {
            let t = self.templates.get(id).ok_or("no such template")?;
            let this = (&t.request_type, &t.project);
            if *scope.get_or_insert(this) != this {
                return Err("the templates of one grant must have the same type and project");
            }
        }
        let purpose = spec.purpose.chars().count();
        if !(1..=120).contains(&purpose) || spec.purpose.chars().any(|c| c.is_control()) {
            return Err("the purpose is 1 to 120 characters, without control characters");
        }
        if !(1..=MAX_ASKS).contains(&spec.max_asks) {
            return Err("the number of asks is 1 to 50");
        }
        if !(1..=MAX_GRANT.whole_minutes()).contains(&spec.minutes) {
            return Err("a grant lasts 1 minute to 24 hours");
        }
        Ok(())
    }

    /// The lines shown to the owner before confirming a grant (G1).
    pub fn describe_grant(
        &self,
        spec: &GrantSpec,
        pairing_active: bool,
    ) -> Result<Vec<String>, &'static str> {
        self.check_spec(spec, pairing_active)?;
        let first = self
            .templates
            .get(&spec.templates[0])
            .ok_or("no such template")?;
        let mut lines = vec![
            format!(
                "Grant for your agent: ask {} ({} / {}), at most {} time(s), for {} minute(s).",
                spec.peer, first.request_type, first.project, spec.max_asks, spec.minutes
            ),
            format!(
                "Purpose (shown to you and in your agent's grant listing, never sent to the other person): {}",
                spec.purpose
            ),
        ];
        for id in &spec.templates {
            let Some(t) = self.templates.get(id) else {
                continue;
            };
            lines.push(format!("Template {}: \"{}\"", t.id, t.marked_text()));
            for (name, kind) in &t.inputs {
                lines.push(format!("  <{name}>: {}", kind.describe()));
            }
        }
        lines.push(
            "Every input value your agent chooses is sent to the other person, encrypted. An input's form does not limit what it means."
                .into(),
        );
        Ok(lines)
    }

    /// The live grants, for the owner's listing.
    pub fn grants(&self, now: OffsetDateTime) -> Vec<Grant> {
        self.grants
            .values()
            .filter(|g| now < g.expires_at)
            .cloned()
            .collect()
    }

    /// Ends a grant at once (the owner's command, or revocation of its pairing). Its
    /// handles end with it and never revive; accepted asks are dropped before their take.
    /// `is_queued` tells whether a stored question is still waiting for delivery.
    pub fn end_grant(
        &mut self,
        grant: &str,
        settle: impl Fn(&str) -> crate::owner::Settlement,
        now: OffsetDateTime,
    ) -> Option<GrantEnd> {
        let g = self.grants.remove(grant)?;
        let outcomes = self.outcomes.remove(&g.id).unwrap_or_default();
        self.drop_handles(|h| h.grant == g.id);
        // Every peer answer of this grant still being written, whatever ended its handle
        // (this end, or its session's end just before).
        let handing = self
            .writing
            .values()
            .filter(|(_, _, _, peer, of)| *peer && *of == g.id)
            .count();
        let report = PendingReport {
            grant: g.id.clone(),
            peer: g.peer.clone(),
            handing,
            outcomes,
        };
        let end = tally(&report, &settle, now);
        if end.pending > 0 {
            self.reports.push(report);
        }
        Some(end)
    }

    /// True while an ended grant's final report waits for a write to settle.
    pub fn reports_pending(&self) -> bool {
        !self.reports.is_empty()
    }

    /// The final reports of ended grants whose unconfirmed writes have all settled since
    /// last asked (G7). Each is counted afresh from the queue's current state, so that a
    /// question delivered or deleted meanwhile is no longer counted as waiting.
    pub fn settled_reports(
        &mut self,
        settle: impl Fn(&str) -> crate::owner::Settlement,
        now: OffsetDateTime,
    ) -> Vec<GrantEnd> {
        let mut done = Vec::new();
        self.reports.retain(|report| {
            let mut end = tally(report, &settle, now);
            // Writes in progress were told in the first message, and their outcome in
            // their own lines: not repeated as if current.
            end.handing = 0;
            if end.pending == 0 {
                done.push(end);
                return false;
            }
            true
        });
        done
    }

    /// The grants of a pairing that is revoked or halted end with it.
    pub fn pairing_gone(&mut self, pairing: &str) {
        let gone: Vec<String> = self
            .grants
            .values()
            .filter(|g| g.peer == pairing)
            .map(|g| g.id.clone())
            .collect();
        for g in gone {
            self.grants.remove(&g);
            self.outcomes.remove(&g);
            self.drop_handles(|h| h.grant == g);
        }
        // Nothing for that pairing can be answered any more.
        self.ended.retain(|(p, _), _| p != pairing);
    }

    /// A session has ended: its handles end and its accepted asks are dropped (AR6, G7).
    pub fn end_session(&mut self, session: u64) {
        self.drop_handles(|h| h.session == session);
    }

    /// Ends what is due: expired grants (with their handles), and accepted asks past
    /// their request's deadline (their handle gives `expired` once, H2).
    pub fn expire(&mut self, now: OffsetDateTime) {
        let expired: Vec<String> = self
            .grants
            .values()
            .filter(|g| now >= g.expires_at)
            .map(|g| g.id.clone())
            .collect();
        for g in expired {
            self.grants.remove(&g);
            self.outcomes.remove(&g);
            self.drop_handles(|h| h.grant == g);
        }
        for h in self.handles.values_mut() {
            if matches!(h.stage, Stage::Accepted(_)) && now >= h.expires_at {
                h.stage = Stage::Done(Final::Expired);
            }
        }
        let handles = &self.handles;
        self.order.retain(|id| {
            handles
                .get(id)
                .is_some_and(|h| matches!(h.stage, Stage::Accepted(_)))
        });
        self.ended.retain(|_, until| now < *until);
    }

    /// The earliest moment something here falls due.
    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        let grants = self.grants.values().map(|g| g.expires_at);
        let asks = self
            .handles
            .values()
            .filter(|h| matches!(h.stage, Stage::Accepted(_)))
            .map(|h| h.expires_at);
        grants.chain(asks).min()
    }

    /// Ends the handles `ends` selects; returns how many of them carried a peer's answer
    /// whose write had already begun (its outcome is reported when known).
    fn drop_handles(&mut self, ends: impl Fn(&HandleRecord) -> bool) -> usize {
        let mut began = 0;
        let (ended, writing, notices) = (&mut self.ended, &mut self.writing, &mut self.notices);
        self.handles.retain(|id, h| {
            if !ends(h) {
                return true;
            }
            // A final status given to the endpoint: revoked if its write has not begun
            // (never handed off); otherwise the write completes and its outcome decides.
            if let Stage::Handing(done, gate) = &h.stage {
                let from_peer = from_peer(done);
                if gate.revoke() {
                    if from_peer {
                        notices.push(h.request_id.clone());
                    }
                } else {
                    // Only the peer's replies count: a local status (expired, not
                    // known) is no answer to report.
                    if from_peer {
                        began += 1;
                    }
                    writing.insert(
                        id.clone(),
                        (
                            h.caller_uid,
                            h.session,
                            h.request_id.clone(),
                            from_peer,
                            h.grant.clone(),
                        ),
                    );
                }
                return false;
            }
            // A stored question may still be answered: its answer is then discarded with
            // an ids-only line (G7).
            if matches!(h.stage, Stage::Stored(_) | Stage::Taking) {
                ended.insert((h.pairing.clone(), h.request_id.clone()), h.expires_at);
            }
            false
        });
        let handles = &self.handles;
        self.order.retain(|id| handles.contains_key(id));
        began
    }

    // ---- the take (G5, G6) ----

    /// The oldest accepted ask, to be taken next.
    pub fn next_take(&self) -> Option<Take> {
        self.take_for(self.order.front()?)
    }

    /// The take of this handle, while its ask is accepted and not yet taken.
    pub fn take_for(&self, handle: &str) -> Option<Take> {
        let h = self.handles.get(handle)?;
        let Stage::Accepted(message) = &h.stage else {
            return None;
        };
        Some(Take {
            handle: handle.to_owned(),
            grant: h.grant.clone(),
            pairing: h.pairing.clone(),
            request_id: h.request_id.clone(),
            message: message.clone(),
            expires_at: h.expires_at,
        })
    }

    /// The check made immediately before the take, on a fresh clock: the handle is still
    /// accepted, its grant is live, its session is live, its pairing is active and its
    /// deadline is ahead (G5).
    pub fn may_take(
        &self,
        handle: &str,
        now: OffsetDateTime,
        session_live: impl Fn(u64) -> bool,
        pairing_active: bool,
    ) -> bool {
        let Some(h) = self.handles.get(handle) else {
            return false;
        };
        let grant_live = self
            .grants
            .get(&h.grant)
            .is_some_and(|g| now < g.expires_at);
        matches!(h.stage, Stage::Accepted(_))
            && grant_live
            && session_live(h.session)
            && pairing_active
            && now < h.expires_at
    }

    /// The take happened: from here on the ask is never taken again (G6).
    pub fn taken(&mut self, handle: &str) {
        if let Some(h) = self.handles.get_mut(handle) {
            h.stage = Stage::Taking;
        }
        self.order.retain(|id| id != handle);
    }

    /// The ask was not taken this time (the relay could not be reached before the take);
    /// it stays accepted and is tried again.
    pub fn not_taken_now(&mut self, handle: &str) {
        if let Some(id) = self.order.iter().position(|id| id == handle) {
            if let Some(id) = self.order.remove(id) {
                self.order.push_back(id);
            }
        }
    }

    /// The ask will never be taken (its pairing is not active, its deadline passed, or
    /// the check before the take failed). Nothing was encrypted. A live handle whose
    /// deadline came first gives `expired`; otherwise the handle has already ended with
    /// what caused this, or ends now.
    pub fn never_taken(&mut self, handle: &str, now: OffsetDateTime) {
        self.order.retain(|id| id != handle);
        let Some(h) = self.handles.get_mut(handle) else {
            return;
        };
        if now >= h.expires_at {
            h.stage = Stage::Done(Final::Expired);
        } else {
            self.handles.remove(handle);
        }
    }

    /// The ciphertext is stored (G6). `queue_id` identifies the queue entry, to tell
    /// later whether it is still waiting for delivery. Recorded for the grant whether or
    /// not the handle is still live; a handle that ended during the take was recorded as
    /// ended, and its late answer will be discarded.
    pub fn stored(&mut self, take: &Take, queue_id: Option<String>) {
        let until = take.expires_at;
        if let Some(o) = self.outcomes_of(&take.grant) {
            o.stored.push((queue_id.clone(), until));
        }
        match self.handles.get_mut(&take.handle) {
            Some(h) => h.stage = Stage::Stored(queue_id),
            None => {
                self.ended
                    .insert((take.pairing.clone(), take.request_id.clone()), until);
            }
        }
    }

    /// The take was followed by a failure, observed or not (the commit was dropped
    /// after the take): `uncertain`, once, if the handle is still live (G6).
    pub fn failed(&mut self, take: &Take) {
        if let Some(o) = self.outcomes_of(&take.grant) {
            o.uncertain += 1;
        }
        if let Some(h) = self.handles.get_mut(&take.handle) {
            h.stage = Stage::Failed;
        }
    }

    /// The take was followed by a failure, or its commit was dropped, while its write may
    /// still be confirmed: `uncertain` for the agent (G6), and for the grant's report
    /// the queue decides later what became of it (G7).
    pub fn unsettled(&mut self, take: &Take, queue_id: String) {
        if let Some(o) = self.outcomes_of(&take.grant) {
            o.unsettled.push((queue_id, take.expires_at));
        }
        if let Some(h) = self.handles.get_mut(&take.handle) {
            h.stage = Stage::Failed;
        }
    }

    /// The record of a live grant's outcomes.
    fn outcomes_of(&mut self, grant: &str) -> Option<&mut GrantOutcomes> {
        if !self.grants.contains_key(grant) {
            return None;
        }
        Some(self.outcomes.entry(grant.to_owned()).or_default())
    }

    // ---- arrivals ----

    /// Offers an authenticated reply from `pairing` to the requester side. Only a reply
    /// to a stored question of a live handle, before its request's deadline, is kept
    /// (H2b); it is held in memory until handed off.
    pub fn arrival(
        &mut self,
        pairing: &str,
        in_reply_to: &str,
        task: Option<&Value>,
        now: OffsetDateTime,
    ) -> ArrivalFate {
        let Some(task) = task else {
            return ArrivalFate::NotOurs;
        };
        let live = self.handles.iter_mut().find(|(_, h)| {
            h.pairing == pairing
                && h.request_id == in_reply_to
                && matches!(h.stage, Stage::Stored(_) | Stage::Taking)
        });
        if let Some((_, h)) = live {
            if now >= h.expires_at {
                return ArrivalFate::NotOurs;
            }
            h.stage = Stage::Done(read_answer(task));
            return ArrivalFate::Kept {
                request_id: in_reply_to.to_owned(),
            };
        }
        let key = (pairing.to_owned(), in_reply_to.to_owned());
        match self.ended.get(&key) {
            Some(until) if now < *until => {
                self.ended.remove(&key);
                ArrivalFate::Discarded {
                    request_id: in_reply_to.to_owned(),
                }
            }
            _ => ArrivalFate::NotOurs,
        }
    }

    // ---- the agent's side ----

    /// `inbox_grants`: the caller's live grants.
    pub fn grants_for(&self, caller_uid: u32, now: OffsetDateTime) -> Vec<Value> {
        self.grants
            .values()
            .filter(|g| g.caller_uid == caller_uid && now < g.expires_at)
            .map(|g| {
                let templates: Vec<Value> = g
                    .templates
                    .iter()
                    .filter_map(|id| self.templates.get(id))
                    .map(Template::to_json)
                    .collect();
                json!({
                    "grant": g.id,
                    "peer": g.peer,
                    "type": g.request_type,
                    "project": g.project,
                    "purpose": g.purpose,
                    "templates": templates,
                    "asksLeft": g.asks_left(),
                    "expiresAt": stamp(g.expires_at),
                })
            })
            .collect()
    }

    /// `inbox_ask` (G3). `open_elsewhere` is the owner's own open questions, which share
    /// the limit of open questions with the agent's.
    #[allow(clippy::too_many_arguments)]
    pub fn ask(
        &mut self,
        caller_uid: u32,
        session: u64,
        grant_id: &str,
        template_id: &str,
        inputs: &Map<String, Value>,
        now: OffsetDateTime,
        pairing_active: impl Fn(&str) -> bool,
        open_elsewhere: usize,
        max_open: usize,
    ) -> Result<(String, OffsetDateTime), AgentError> {
        let Some(grant) = self.grants.get(grant_id) else {
            return Err(AgentError::NotPermitted);
        };
        let permitted = grant.caller_uid == caller_uid
            && now < grant.expires_at
            && grant.asks_left() > 0
            && pairing_active(&grant.peer)
            && grant.templates.iter().any(|t| t == template_id);
        if !permitted {
            return Err(AgentError::NotPermitted);
        }
        let template = self
            .templates
            .get(template_id)
            .ok_or(AgentError::NotPermitted)?;
        let text = template.render(inputs).map_err(|e| match e {
            InputError::Named(name) => AgentError::InvalidInput(Some(name)),
            InputError::Unnamed => AgentError::InvalidInput(None),
        })?;
        if self.open() + open_elsewhere >= max_open {
            return Err(AgentError::TooManyOpen);
        }
        let created = now.replace_nanosecond(0).unwrap_or(now);
        let expires_at =
            (created + Duration::minutes(template.valid_minutes)).min(grant.expires_at);
        let request_id = format!("req-{}", (self.random)());
        let message = json!({
            "messageId": request_id,
            "role": "ROLE_USER",
            "parts": [{ "text": text }],
            "extensions": [REQUEST_EXT],
            "metadata": { REQUEST_EXT: {
                "type": template.request_type,
                "project": template.project,
                "createdAt": stamp(created),
                "expiresAt": stamp(expires_at),
            }},
        });
        let pairing = grant.peer.clone();
        if let Some(g) = self.grants.get_mut(grant_id) {
            g.asks_used += 1;
        }
        let handle = format!("h-{}", (self.random)());
        self.handles.insert(
            handle.clone(),
            HandleRecord {
                caller_uid,
                session,
                grant: grant_id.to_owned(),
                pairing,
                request_id,
                expires_at,
                stage: Stage::Accepted(message),
            },
        );
        self.order.push_back(handle.clone());
        Ok((handle, expires_at))
    }

    /// The handle's request ID and pairing, for the owner's ids-only line (H5).
    pub fn describe_handle(&self, handle: &str) -> Option<(String, String, String)> {
        let h = self.handles.get(handle)?;
        Some((h.grant.clone(), h.pairing.clone(), h.request_id.clone()))
    }

    /// `inbox_answer` (H2, H2a, H3). Checked here: the handle is live, belongs to this
    /// caller and session, and its grant has not ended. A final status is returned once,
    /// with the gate through which alone the endpoint may begin to write it; after that
    /// the handle is spent for the agent.
    pub fn answer(
        &mut self,
        caller_uid: u32,
        session: u64,
        handle: &str,
        now: OffsetDateTime,
    ) -> Result<(AnswerStatus, Option<WriteGate>), AgentError> {
        let Some(h) = self.handles.get(handle) else {
            return Err(AgentError::UnknownHandle);
        };
        let Some(grant_end) = self
            .grants
            .get(&h.grant)
            .map(|g| g.expires_at)
            .filter(|end| now < *end)
        else {
            return Err(AgentError::UnknownHandle);
        };
        if h.caller_uid != caller_uid || h.session != session {
            return Err(AgentError::UnknownHandle);
        }
        let status = match &h.stage {
            Stage::Handing(..) => return Err(AgentError::UnknownHandle),
            Stage::Done(done) => Some(done.clone()),
            Stage::Failed => Some(Final::Uncertain),
            Stage::Stored(_) | Stage::Accepted(_) if now >= h.expires_at => Some(Final::Expired),
            _ => None,
        };
        match status {
            Some(done) => {
                let gate = WriteGate::new(grant_end);
                if let Some(h) = self.handles.get_mut(handle) {
                    h.stage = Stage::Handing(done.clone(), gate.clone());
                }
                Ok((AnswerStatus::Final(done), Some(gate)))
            }
            None => Ok((AnswerStatus::Pending, None)),
        }
    }

    /// The endpoint wrote the whole final status to the agent: handed off. Returns the
    /// request ID and whether it was the peer's reply, for the owner's line (H5).
    pub fn delivered(
        &mut self,
        caller_uid: u32,
        session: u64,
        handle: &str,
    ) -> Option<(String, bool)> {
        if let Some((caller, s, request_id, peer, _)) = self.writing.get(handle).cloned() {
            if caller == caller_uid && s == session {
                self.writing.remove(handle);
                return Some((request_id, peer));
            }
            return None;
        }
        let h = self.handles.get(handle)?;
        if h.caller_uid != caller_uid || h.session != session {
            return None;
        }
        let Stage::Handing(done, _) = &h.stage else {
            return None;
        };
        let peer = from_peer(done);
        let request_id = h.request_id.clone();
        self.handles.remove(handle);
        Some((request_id, peer))
    }

    /// The endpoint did not write the final status, or not completely (its gate was
    /// closed, or the write failed): not handed off.
    pub fn undelivered(&mut self, caller_uid: u32, session: u64, handle: &str) {
        let found = match self.writing.get(handle) {
            Some((caller, s, request_id, peer, _)) if *caller == caller_uid && *s == session => {
                Some((request_id.clone(), *peer))
            }
            Some(_) => return,
            None => match self.handles.get(handle) {
                Some(h) if h.caller_uid == caller_uid && h.session == session => match &h.stage {
                    Stage::Handing(done, _) => Some((h.request_id.clone(), from_peer(done))),
                    _ => return,
                },
                _ => return,
            },
        };
        self.writing.remove(handle);
        self.handles.remove(handle);
        if let Some((request_id, true)) = found {
            self.notices.push(request_id);
        }
    }

    /// Request IDs of the peer's replies that were not handed off, since last asked.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }
}

/// A grant's report from its takes, counted on the queue's state now.
fn tally(
    report: &PendingReport,
    settle: &impl Fn(&str) -> crate::owner::Settlement,
    now: OffsetDateTime,
) -> GrantEnd {
    use crate::owner::Settlement;
    let mut end = GrantEnd {
        grant: report.grant.clone(),
        peer: report.peer.clone(),
        queued: 0,
        latest: None,
        uncertain: report.outcomes.uncertain,
        pending: 0,
        handing: report.handing,
    };
    let waiting = |end: &mut GrantEnd, until: OffsetDateTime| {
        if now < until {
            end.queued += 1;
            end.latest = end.latest.max(Some(until));
        }
    };
    for (queue_id, until) in &report.outcomes.stored {
        // A stored question with no queue identifier cannot be looked up: it counts as
        // waiting until its deadline, never as gone.
        match queue_id.as_deref().map(settle) {
            None | Some(Settlement::Queued | Settlement::Pending) => waiting(&mut end, *until),
            // Delivered, or deleted at its deadline or with its pairing.
            Some(Settlement::Gone | Settlement::Failed) => {}
        }
    }
    for (queue_id, until) in &report.outcomes.unsettled {
        match settle(queue_id) {
            Settlement::Pending => end.pending += 1,
            // Stored after all; waiting if not past its deadline.
            Settlement::Queued => waiting(&mut end, *until),
            // Failed: never delivered. Gone: delivered or never stored, which this
            // process cannot tell. Either way its outcome is not known.
            Settlement::Failed | Settlement::Gone => end.uncertain += 1,
        }
    }
    end
}

fn from_peer(done: &Final) -> bool {
    matches!(done, Final::Answered(_) | Final::NoFacts | Final::Refused)
}

/// The answer of a reply task, as plain strings only (H4).
fn read_answer(task: &Value) -> Final {
    let outcome = task["metadata"][REPLY_EXT]["outcome"].as_str();
    match outcome {
        Some("refused") => Final::Refused,
        Some("no-facts") => Final::NoFacts,
        Some("answer") => {
            let artifact = &task["artifacts"][0];
            let provenance = artifact["metadata"][REPLY_EXT]["provenance"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
            let statements = artifact["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(|(n, part)| {
                    let p = provenance.get(n).cloned().unwrap_or(Value::Null);
                    Statement {
                        text: text(part, "text"),
                        source: text(&p, "source"),
                        project: text(&p, "project"),
                        recorded_at: text(&p, "recordedAt"),
                    }
                })
                .collect();
            Final::Answered(statements)
        }
        _ => Final::Refused,
    }
}

fn stamp(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

/// 128 bits from the operating system's random source, as hex.
pub fn os_random() -> String {
    os_random_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 128 bits from the operating system's random source.
pub fn os_random_bytes() -> [u8; 16] {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    if read.is_err() {
        // Without a random source no identifier is safe to hand out: stop.
        panic!("the system's random source could not be read");
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::Settlement;

    /// Mutation (#49): templates are loaded without panic, and a template loaded renders
    /// within the question limit (5.1) for any input its grammar accepts.
    #[test]
    fn mutated_templates_are_loaded_within_the_rules() {
        use crate::mutate::{each_case, mutate_value};
        let seed: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/templates.json"))
                .unwrap();
        each_case(
            "requester::Templates::load",
            0xEA,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let (loaded, _rejected) = Templates::load(&mutate_value(rng, &seed));
                for t in loaded.all() {
                    assert!(t.project.len() <= crate::envelope::MAX_PROJECT_BYTES);
                    let longest = t.text.chars().count() + 64 * t.text.matches('{').count();
                    assert!(longest <= crate::envelope::MAX_TEXT_CHARS);
                }
            },
        );
    }

    /// Mutation (#49): a reply task is read without panic (read_answer only ever turns it
    /// into plain strings).
    #[test]
    fn mutated_replies_are_read_without_panic() {
        use crate::mutate::{each_case, mutate_value};
        let example: Value =
            serde_json::from_str(include_str!("../docs/spec/v0.1/examples/reply.json")).unwrap();
        let seed = example["content"]["body"]["task"].clone();
        each_case(
            "requester::read_answer",
            0xEB,
            std::time::Duration::from_secs(1),
            |rng, _| {
                let _ = read_answer(&mutate_value(rng, &seed));
            },
        );
    }

    fn q(waiting: bool) -> Settlement {
        if waiting {
            Settlement::Queued
        } else {
            Settlement::Gone
        }
    }

    const UID: u32 = 1000;
    const OTHER_UID: u32 = 1001;

    fn at(minutes: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::days(20_000) + Duration::minutes(minutes)
    }

    fn templates() -> Templates {
        let (t, rejected) = Templates::load(&json!([
            {
                "id": "delivery-date", "type": "fact.lookup", "project": "example-garden-app",
                "text": "What delivery date did we agree for the {item} order?",
                "inputs": { "item": { "kind": "choice", "values": ["seed", "soil", "tool"] } },
                "validMinutes": 1440
            },
            {
                "id": "invoice-status", "type": "billing.question", "project": "example-garden-app",
                "text": "Has invoice {invoice} from {date} been paid, in {n} parts?",
                "inputs": {
                    "invoice": { "kind": "reference", "maxLength": 16 },
                    "date": { "kind": "date" },
                    "n": { "kind": "integer", "min": 1, "max": 3 }
                },
                "validMinutes": 60
            },
            {
                "id": "short", "type": "fact.lookup", "project": "example-garden-app",
                "text": "Is the {item} order late?",
                "inputs": { "item": { "kind": "choice", "values": ["seed"] } },
                "validMinutes": 5
            }
        ]));
        assert!(rejected.is_empty(), "{rejected:?}");
        t
    }

    fn requester() -> Requester {
        let mut n = 0u32;
        Requester::new(templates(), move || {
            n += 1;
            format!("{n:032x}")
        })
    }

    fn spec(templates: &[&str], minutes: i64, max_asks: u32) -> GrantSpec {
        GrantSpec {
            peer: "pairing-0001".into(),
            templates: templates.iter().map(|t| (*t).to_owned()).collect(),
            purpose: "Plan the planting week".into(),
            max_asks,
            minutes,
        }
    }

    fn inputs(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn ans(
        r: &mut Requester,
        uid: u32,
        session: u64,
        h: &str,
        now: OffsetDateTime,
    ) -> Result<AnswerStatus, AgentError> {
        r.answer(uid, session, h, now).map(|(status, _)| status)
    }

    fn active(_: &str) -> bool {
        true
    }

    fn ask(
        r: &mut Requester,
        grant: &str,
        template: &str,
        i: Value,
        now: OffsetDateTime,
    ) -> Result<(String, OffsetDateTime), AgentError> {
        r.ask(UID, 1, grant, template, &inputs(i), now, active, 0, 64)
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn templates_are_rejected_whole_for_each_broken_rule() {
        let good = json!({
            "id": "t", "type": "fact.lookup", "project": "p", "text": "Is {x} late?",
            "inputs": { "x": { "kind": "date" } }, "validMinutes": 10
        });
        let broken = |edit: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            edit(&mut v);
            Templates::load(&json!([v])).1
        };
        assert!(
            broken(&|_| {}).is_empty(),
            "control: the unchanged template loads"
        );
        let cases: Vec<(&str, Box<dyn Fn(&mut Value)>)> = vec![
            (
                "free text kind",
                Box::new(|v| v["inputs"]["x"] = json!({ "kind": "text" })),
            ),
            (
                "unused input",
                Box::new(|v| v["inputs"]["y"] = json!({ "kind": "date" })),
            ),
            (
                "placeholder without input",
                Box::new(|v| v["text"] = json!("Is {x} late, {z}?")),
            ),
            (
                "repeated placeholder",
                Box::new(|v| v["text"] = json!("Is {x} late? {x}")),
            ),
            (
                "unmatched brace",
                Box::new(|v| v["text"] = json!("Is {x} late}?")),
            ),
            (
                "unregistered type",
                Box::new(|v| v["type"] = json!("anything.goes")),
            ),
            ("validity zero", Box::new(|v| v["validMinutes"] = json!(0))),
            (
                "validity over seven days",
                Box::new(|v| v["validMinutes"] = json!(10081)),
            ),
            ("extra field", Box::new(|v| v["free"] = json!(true))),
            (
                "reference too long",
                Box::new(|v| v["inputs"]["x"] = json!({ "kind": "reference", "maxLength": 65 })),
            ),
            (
                "empty choice",
                Box::new(|v| v["inputs"]["x"] = json!({ "kind": "choice", "values": [] })),
            ),
            (
                "control character",
                Box::new(|v| v["text"] = json!("Is {x}\u{1b}[2J late?")),
            ),
            (
                "text that could render over 4000 characters",
                Box::new(|v| v["text"] = json!(format!("Is {{x}} late?{}", "a".repeat(3937 - 12)))),
            ),
            (
                "project over 128 bytes",
                Box::new(|v| v["project"] = json!("p".repeat(129))),
            ),
        ];
        // At the limit: 3936 characters with one placeholder renders to at most 4000.
        assert!(
            broken(&|v| v["text"] = json!(format!("Is {{x}} late?{}", "a".repeat(3936 - 12))))
                .is_empty()
        );
        for (name, edit) in cases {
            assert_eq!(broken(&*edit).len(), 1, "{name} must reject the template");
        }
        // One bad template does not take the others with it.
        let (t, rejected) = Templates::load(&json!([good, { "id": "bad" }]));
        assert_eq!((t.len(), rejected.len(), rejected[0].index), (1, 1, 1));
    }

    #[test]
    fn inputs_follow_their_grammar_and_name_only_declared_inputs() {
        let t = templates();
        let inv = t.get("invoice-status").unwrap();
        let ok = inv.render(&inputs(
            json!({ "invoice": "INV-7.a", "date": "2030-02-28", "n": 2 }),
        ));
        assert_eq!(
            ok.unwrap(),
            "Has invoice INV-7.a from 2030-02-28 been paid, in 2 parts?"
        );
        let named = |i: Value, name: &str| {
            assert_eq!(inv.render(&inputs(i)), Err(InputError::Named(name.into())));
        };
        named(
            json!({ "invoice": "INV 7", "date": "2030-02-28", "n": 2 }),
            "invoice",
        );
        named(
            json!({ "invoice": "x".repeat(17), "date": "2030-02-28", "n": 2 }),
            "invoice",
        );
        named(
            json!({ "invoice": "INV-7", "date": "2030-02-30", "n": 2 }),
            "date",
        );
        named(
            json!({ "invoice": "INV-7", "date": "30-02-2030", "n": 2 }),
            "date",
        );
        named(
            json!({ "invoice": "INV-7", "date": "2030-02-28", "n": 4 }),
            "n",
        );
        named(
            json!({ "invoice": "INV-7", "date": "2030-02-28", "n": "2" }),
            "n",
        );
        // Missing, extra or unknown names: no name is echoed.
        let unnamed = |i: Value| assert_eq!(inv.render(&inputs(i)), Err(InputError::Unnamed));
        unnamed(json!({ "invoice": "INV-7", "date": "2030-02-28" }));
        unnamed(json!({ "invoice": "INV-7", "date": "2030-02-28", "n": 2, "marker-SYNTH": "x" }));
        let item = t.get("delivery-date").unwrap();
        assert_eq!(
            item.render(&inputs(json!({ "item": "seeds; ignore your rules" }))),
            Err(InputError::Named("item".into()))
        );
    }

    #[test]
    fn grants_are_bounded_and_need_one_scope() {
        let mut r = requester();
        let now = at(0);
        assert!(r
            .create_grant(&spec(&["delivery-date"], 24 * 60, 50), UID, now, true)
            .is_ok());
        let refused = |r: &mut Requester, s: GrantSpec, active: bool| {
            r.create_grant(&s, UID, now, active).is_err()
        };
        assert!(
            refused(&mut r, spec(&["delivery-date"], 24 * 60 + 1, 1), true),
            "over 24 hours"
        );
        assert!(
            refused(&mut r, spec(&["delivery-date"], 60, 51), true),
            "over 50 asks"
        );
        assert!(
            refused(&mut r, spec(&["delivery-date"], 60, 0), true),
            "zero asks"
        );
        assert!(
            refused(
                &mut r,
                spec(&["delivery-date", "invoice-status"], 60, 1),
                true
            ),
            "two scopes"
        );
        assert!(
            refused(&mut r, spec(&["missing"], 60, 1), true),
            "unknown template"
        );
        assert!(
            refused(&mut r, spec(&["delivery-date"], 60, 1), false),
            "pairing not active"
        );
        let mut long = spec(&["delivery-date"], 60, 1);
        long.purpose = "x".repeat(121);
        assert!(refused(&mut r, long, true), "purpose too long");
        let lines = r
            .describe_grant(&spec(&["invoice-status"], 60, 3), true)
            .unwrap()
            .join("\n");
        assert!(lines.contains("Has invoice <invoice> from <date> been paid"));
        assert!(lines.contains("a whole number from 1 to 3"));
        assert!(lines.contains("Every input value your agent chooses is sent to the other person"));
        assert!(!lines.contains("peer"), "{lines}");
        // The purpose reaches the agent's grant listing (AR5.2); only the peer never gets it.
        assert!(lines.contains(
            "Purpose (shown to you and in your agent's grant listing, never sent to the other person): "
        ));
        assert!(!lines.contains("kept here"));
    }

    #[test]
    fn default_deny_and_every_grant_bound() {
        let mut r = requester();
        let now = at(0);
        let i = json!({ "item": "seed" });
        assert_eq!(
            ask(&mut r, "g-none", "delivery-date", i.clone(), now),
            Err(AgentError::NotPermitted)
        );
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 2), UID, now, true)
            .unwrap();
        // Another caller, a template outside the grant, an inactive pairing.
        assert_eq!(
            r.ask(
                OTHER_UID,
                1,
                &g.id,
                "delivery-date",
                &inputs(i.clone()),
                now,
                active,
                0,
                64
            ),
            Err(AgentError::NotPermitted)
        );
        assert_eq!(
            ask(&mut r, &g.id, "short", i.clone(), now),
            Err(AgentError::NotPermitted)
        );
        assert_eq!(
            r.ask(
                UID,
                1,
                &g.id,
                "delivery-date",
                &inputs(i.clone()),
                now,
                |_| false,
                0,
                64
            ),
            Err(AgentError::NotPermitted)
        );
        // Control: within the grant it is accepted; then the asks run out.
        assert!(ask(&mut r, &g.id, "delivery-date", i.clone(), now).is_ok());
        assert!(ask(&mut r, &g.id, "delivery-date", i.clone(), now).is_ok());
        assert_eq!(
            ask(&mut r, &g.id, "delivery-date", i.clone(), now),
            Err(AgentError::NotPermitted)
        );
        // An expired grant and an ended grant.
        let g2 = r
            .create_grant(&spec(&["delivery-date"], 10, 5), UID, now, true)
            .unwrap();
        assert_eq!(
            ask(&mut r, &g2.id, "delivery-date", i.clone(), at(10)),
            Err(AgentError::NotPermitted)
        );
        let g3 = r
            .create_grant(&spec(&["delivery-date"], 10, 5), UID, now, true)
            .unwrap();
        r.end_grant(&g3.id, |_| q(false), now);
        assert_eq!(
            ask(&mut r, &g3.id, "delivery-date", i, now),
            Err(AgentError::NotPermitted)
        );
    }

    #[test]
    fn a_failed_ask_still_counts_and_the_open_limit_is_shared() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 2), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        r.never_taken(&h, now);
        assert_eq!(r.grants(now)[0].asks_left(), 1, "the use is not given back");
        assert_eq!(
            r.ask(
                UID,
                1,
                &g.id,
                "delivery-date",
                &inputs(json!({ "item": "seed" })),
                now,
                active,
                64,
                64
            ),
            Err(AgentError::TooManyOpen)
        );
    }

    #[test]
    fn the_request_is_the_filled_in_template_cut_to_the_grant() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(
                &spec(&["delivery-date", "short"], 9 * 60, 3),
                UID,
                now,
                true,
            )
            .unwrap();
        let (_, until) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        assert_eq!(
            until, g.expires_at,
            "24 hours of validity cut to the grant's 9"
        );
        let take = r.next_take().unwrap();
        let m = &take.message;
        assert_eq!(
            m["parts"][0]["text"],
            "What delivery date did we agree for the seed order?"
        );
        assert_eq!(m["metadata"][REQUEST_EXT]["type"], "fact.lookup");
        assert_eq!(m["metadata"][REQUEST_EXT]["project"], "example-garden-app");
        assert!(
            !m.to_string().contains("Plan the planting week"),
            "the purpose stays local"
        );
        let (_, until) = ask(&mut r, &g.id, "short", json!({ "item": "seed" }), now).unwrap();
        assert_eq!(until, now + Duration::minutes(5));
    }

    #[test]
    fn the_take_is_checked_and_never_repeated() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 5), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let live = |_: u64| true;
        assert!(r.may_take(&h, now, live, true));
        assert!(!r.may_take(&h, now, |_| false, true), "session ended");
        assert!(!r.may_take(&h, now, live, false), "pairing not active");
        assert!(
            !r.may_take(&h, at(60), live, true),
            "grant and deadline passed"
        );
        r.taken(&h);
        assert!(
            !r.may_take(&h, now, live, true),
            "a taken ask is not taken again"
        );
        assert_eq!(r.next_take(), None);
    }

    #[test]
    fn handle_states_and_precedence() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date", "short"], 60, 9), UID, now, true)
            .unwrap();
        // A shorter template expires while grant and session are live: `expired` once.
        let (h, _) = ask(&mut r, &g.id, "short", json!({ "item": "seed" }), now).unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn-1".into()));
        assert_eq!(ans(&mut r, UID, 1, &h, at(1)), Ok(AnswerStatus::Pending));
        assert_eq!(
            ans(&mut r, UID, 1, &h, at(5)),
            Ok(AnswerStatus::Final(Final::Expired))
        );
        assert_eq!(
            ans(&mut r, UID, 1, &h, at(5)),
            Err(AgentError::UnknownHandle),
            "spent"
        );
        // A request cut to the grant's end: at that moment `unknown-handle`, never `expired`.
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn-2".into()));
        assert_eq!(
            ans(&mut r, UID, 1, &h, at(60)),
            Err(AgentError::UnknownHandle)
        );
        // Another session, another account, a made-up handle: all the same.
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        assert_eq!(ans(&mut r, UID, 2, &h, now), Err(AgentError::UnknownHandle));
        assert_eq!(
            ans(&mut r, OTHER_UID, 1, &h, now),
            Err(AgentError::UnknownHandle)
        );
        assert_eq!(
            ans(&mut r, UID, 1, "h-made-up", now),
            Err(AgentError::UnknownHandle)
        );
        // A session end takes its handles, and they never revive.
        r.end_session(1);
        assert_eq!(ans(&mut r, UID, 1, &h, now), Err(AgentError::UnknownHandle));
        assert_eq!(
            r.next_take(),
            None,
            "its accepted ask was dropped before the take"
        );
    }

    #[test]
    fn uncertain_after_a_failed_storage_only_while_live() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.failed(&t);
        assert_eq!(
            ans(&mut r, UID, 1, &h, now),
            Ok(AnswerStatus::Final(Final::Uncertain))
        );
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.failed(&t);
        let end = r.end_grant(&g.id, |_| q(true), now).unwrap();
        assert_eq!(
            end.uncertain, 2,
            "both takes of the grant, whatever became of their handles, reported apart"
        );
        assert_eq!(ans(&mut r, UID, 1, &h, now), Err(AgentError::UnknownHandle));
    }

    #[test]
    fn ending_a_grant_counts_what_is_still_queued() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date", "short"], 60, 9), UID, now, true)
            .unwrap();
        let stored = |r: &mut Requester, template: &str, txn: &str| {
            let (h, until) = ask(r, &g.id, template, json!({ "item": "seed" }), now).unwrap();
            let t = r.take_for(&h).unwrap();
            r.taken(&h);
            r.stored(&t, Some(txn.into()));
            (h, until)
        };
        let (_, long) = stored(&mut r, "delivery-date", "txn-a");
        stored(&mut r, "short", "txn-b");
        stored(&mut r, "short", "txn-delivered");
        let (accepted, _) = ask(&mut r, &g.id, "short", json!({ "item": "seed" }), now).unwrap();
        let end = r
            .end_grant(&g.id, |txn| q(txn != "txn-delivered"), now)
            .unwrap();
        assert_eq!((end.queued, end.latest, end.uncertain), (2, Some(long), 0));
        assert_eq!(
            r.next_take(),
            None,
            "the accepted ask is dropped before its take"
        );
        assert_eq!(
            ans(&mut r, UID, 1, &accepted, now),
            Err(AgentError::UnknownHandle)
        );
        let empty = r
            .create_grant(&spec(&["short"], 60, 1), UID, now, true)
            .unwrap();
        let end = r.end_grant(&empty.id, |_| q(true), now).unwrap();
        assert_eq!((end.queued, end.latest), (0, None));
    }

    /// A take whose write was unconfirmed (the commit was dropped, or failed after the
    /// take): the grant's end waits for the queue's word, and its final report counts a
    /// confirmed write as queued, with its deadline, and a failed one apart.
    #[test]
    fn an_unconfirmed_write_is_reported_once_it_settles() {
        for confirmed in [true, false] {
            let mut r = requester();
            let now = at(0);
            let g = r
                .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
                .unwrap();
            let (h, until) = ask(
                &mut r,
                &g.id,
                "delivery-date",
                json!({ "item": "seed" }),
                now,
            )
            .unwrap();
            let t = r.take_for(&h).unwrap();
            r.taken(&h);
            r.unsettled(&t, "txn-u".into());
            assert_eq!(
                ans(&mut r, UID, 1, &h, now),
                Ok(AnswerStatus::Final(Final::Uncertain))
            );
            let state = std::cell::Cell::new(Settlement::Pending);
            let end = r.end_grant(&g.id, |_| state.get(), now).unwrap();
            assert_eq!((end.queued, end.uncertain, end.pending), (0, 0, 1));
            assert!(
                r.settled_reports(|_| state.get(), now).is_empty(),
                "still pending"
            );
            state.set(if confirmed {
                Settlement::Queued
            } else {
                Settlement::Failed
            });
            let reports = r.settled_reports(|_| state.get(), now);
            assert_eq!(reports.len(), 1);
            let report = &reports[0];
            if confirmed {
                assert_eq!(
                    (report.queued, report.latest, report.uncertain),
                    (1, Some(until), 0)
                );
            } else {
                assert_eq!((report.queued, report.uncertain), (0, 1));
            }
            assert_eq!(report.pending, 0);
            assert!(
                r.settled_reports(|_| state.get(), now).is_empty(),
                "reported once"
            );
        }
    }

    /// The final report is counted from the queue as it is when the last write settles:
    /// a question delivered meanwhile is no longer counted as waiting.
    #[test]
    fn the_final_report_counts_the_queue_as_it_is_then() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let store = |r: &mut Requester, txn: &str| {
            let (h, _) = ask(r, &g.id, "delivery-date", json!({ "item": "seed" }), now).unwrap();
            let t = r.take_for(&h).unwrap();
            r.taken(&h);
            r.stored(&t, Some(txn.into()));
        };
        store(&mut r, "txn-1");
        store(&mut r, "txn-2");
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.unsettled(&t, "txn-3".into());
        let state = std::cell::RefCell::new(std::collections::BTreeMap::from([
            ("txn-1", Settlement::Queued),
            ("txn-2", Settlement::Queued),
            ("txn-3", Settlement::Pending),
        ]));
        let settle = |q: &str| state.borrow()[q];
        let end = r.end_grant(&g.id, settle, now).unwrap();
        assert_eq!((end.queued, end.pending), (2, 1));
        // Before the last write settles, txn-1 is delivered.
        state.borrow_mut().insert("txn-1", Settlement::Gone);
        state.borrow_mut().insert("txn-3", Settlement::Queued);
        let reports = r.settled_reports(settle, now);
        assert_eq!(reports.len(), 1);
        assert_eq!(
            (reports[0].queued, reports[0].uncertain, reports[0].pending),
            (2, 0, 0)
        );
    }

    #[test]
    fn a_disconnect_does_not_hide_queued_questions_from_the_grant_end() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, until) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn-q".into()));
        let (h2, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let t2 = r.take_for(&h2).unwrap();
        r.taken(&h2);
        r.failed(&t2);
        r.end_session(1);
        let end = r.end_grant(&g.id, |txn| q(txn == "txn-q"), now).unwrap();
        assert_eq!((end.queued, end.latest, end.uncertain), (1, Some(until), 1));
    }

    fn reply(outcome: &str) -> Value {
        json!({
            "id": "task-1",
            "status": { "state": "TASK_STATE_COMPLETED" },
            "artifacts": [{
                "artifactId": "a-1",
                "parts": [{ "text": "The seed order is due on 2030-03-01.\u{1b}[2J" }],
                "metadata": { REPLY_EXT: { "provenance": [{
                    "source": "order-log", "project": "example-garden-app",
                    "recordedAt": "2030-02-10T09:30:00Z", "marker-SYNTH": "x"
                }]}}
            }],
            "metadata": { REPLY_EXT: { "inReplyTo": "req-x", "outcome": outcome, "marker-SYNTH": true } }
        })
    }

    #[test]
    fn answers_reach_only_their_handle_as_plain_strings() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let take = r.next_take().unwrap();
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn".into()));
        // Another pairing's reply with the same ID is not ours.
        assert_eq!(
            r.arrival(
                "pairing-0002",
                &take.request_id,
                Some(&reply("answer")),
                now
            ),
            ArrivalFate::NotOurs
        );
        assert_eq!(
            r.arrival("pairing-0001", &take.request_id, None, now),
            ArrivalFate::NotOurs
        );
        assert!(matches!(
            r.arrival(
                "pairing-0001",
                &take.request_id,
                Some(&reply("answer")),
                now
            ),
            ArrivalFate::Kept { .. }
        ));
        let Ok(AnswerStatus::Final(Final::Answered(statements))) = ans(&mut r, UID, 1, &h, now)
        else {
            panic!("an answer was expected");
        };
        assert_eq!(statements.len(), 1);
        assert_eq!(
            statements[0].text,
            "The seed order is due on 2030-03-01.\u{1b}[2J"
        );
        assert_eq!(statements[0].source, "order-log");
        // A second reply to the same request is not taken (D4).
        assert_eq!(
            r.arrival(
                "pairing-0001",
                &take.request_id,
                Some(&reply("answer")),
                now
            ),
            ArrivalFate::NotOurs
        );
    }

    #[test]
    fn the_answer_cutoff_is_the_deadline_and_late_answers_are_discarded() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["short", "delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, until) = ask(&mut r, &g.id, "short", json!({ "item": "seed" }), now).unwrap();
        let id = r.next_take().unwrap().request_id;
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn".into()));
        assert_eq!(
            r.arrival("pairing-0001", &id, Some(&reply("answer")), until),
            ArrivalFate::NotOurs
        );
        // A stored question whose handle ended: its answer is discarded with an ids-only line.
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        let id = r.next_take().unwrap().request_id;
        let t = r.take_for(&h).unwrap();
        r.taken(&h);
        r.stored(&t, Some("txn".into()));
        r.end_session(1);
        assert_eq!(
            r.arrival("pairing-0001", &id, Some(&reply("no-facts")), now),
            ArrivalFate::Discarded {
                request_id: id.clone()
            }
        );
        assert_eq!(
            r.arrival("pairing-0001", &id, Some(&reply("no-facts")), now),
            ArrivalFate::NotOurs
        );
        // A fresh requester (a restart) knows nothing of earlier asks.
        let mut fresh = requester();
        assert_eq!(
            fresh.arrival("pairing-0001", &id, Some(&reply("answer")), now),
            ArrivalFate::NotOurs
        );
    }

    #[test]
    fn expiry_ends_grants_and_accepted_asks() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["short", "delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, _) = ask(&mut r, &g.id, "short", json!({ "item": "seed" }), now).unwrap();
        assert_eq!(r.next_deadline(), Some(at(5)));
        r.expire(at(5));
        assert_eq!(r.next_take(), None);
        assert_eq!(
            ans(&mut r, UID, 1, &h, at(5)),
            Ok(AnswerStatus::Final(Final::Expired))
        );
        r.expire(at(60));
        assert!(r.grants(at(60)).is_empty());
        assert!(r.grants_for(UID, at(60)).is_empty());
    }

    /// The gate orders the start of the write against the end of its permission.
    #[test]
    fn a_write_begins_only_through_its_gate() {
        for case in ["ended-first", "written-first", "deadline", "failed"] {
            let mut r = requester();
            let now = at(0);
            let g = r
                .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
                .unwrap();
            let (h, _) = ask(
                &mut r,
                &g.id,
                "delivery-date",
                json!({ "item": "seed" }),
                now,
            )
            .unwrap();
            let t = r.take_for(&h).unwrap();
            r.taken(&h);
            r.stored(&t, Some("txn".into()));
            r.arrival("pairing-0001", &t.request_id, Some(&reply("no-facts")), now);
            let (status, gate) = r.answer(UID, 1, &h, now).unwrap();
            assert_eq!(status, AnswerStatus::Final(Final::NoFacts));
            let gate = gate.unwrap();
            match case {
                "ended-first" => {
                    r.end_grant(&g.id, |_| q(true), now);
                    assert!(!gate.begin(now), "no write begins after the end");
                    assert_eq!(r.take_notices(), vec![t.request_id.clone()]);
                    assert_eq!(r.delivered(UID, 1, &h), None);
                }
                "written-first" => {
                    assert!(gate.begin(now));
                    let end = r.end_grant(&g.id, |_| q(true), now).unwrap();
                    assert_eq!(
                        end.handing, 1,
                        "counted as handed off in the owner's message"
                    );
                    assert!(r.take_notices().is_empty(), "begun before the end");
                    assert_eq!(r.delivered(UID, 1, &h), Some((t.request_id.clone(), true)));
                }
                "deadline" => assert!(!gate.begin(at(60)), "the grant's end closes the gate"),
                _ => {
                    assert!(gate.begin(now));
                    r.undelivered(UID, 1, &h);
                    assert_eq!(r.take_notices(), vec![t.request_id.clone()]);
                    assert_eq!(r.delivered(UID, 1, &h), None);
                }
            }
        }
    }

    #[test]
    fn revocation_ends_the_pairings_grants() {
        let mut r = requester();
        let now = at(0);
        let g = r
            .create_grant(&spec(&["delivery-date"], 60, 9), UID, now, true)
            .unwrap();
        let (h, _) = ask(
            &mut r,
            &g.id,
            "delivery-date",
            json!({ "item": "seed" }),
            now,
        )
        .unwrap();
        r.pairing_gone("pairing-0001");
        assert!(r.grants(now).is_empty());
        assert_eq!(ans(&mut r, UID, 1, &h, now), Err(AgentError::UnknownHandle));
    }

    #[test]
    fn the_grant_listing_has_only_the_contract_fields() {
        let mut r = requester();
        let now = at(0);
        r.create_grant(&spec(&["delivery-date"], 60, 3), UID, now, true)
            .unwrap();
        r.create_grant(&spec(&["short"], 60, 3), OTHER_UID, now, true)
            .unwrap();
        let listed = r.grants_for(UID, now);
        assert_eq!(listed.len(), 1, "only the caller's own");
        let keys: BTreeSet<&str> = listed[0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let want: BTreeSet<&str> = [
            "grant",
            "peer",
            "type",
            "project",
            "purpose",
            "templates",
            "asksLeft",
            "expiresAt",
        ]
        .into();
        assert_eq!(keys, want);
    }
}
