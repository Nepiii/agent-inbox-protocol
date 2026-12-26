//! Decision 007: rules, facts and templates written by answering questions at the
//! owner's terminal, instead of by editing `rules.json`, `facts.json` and
//! `templates.json`: `rule add`, `fact add`, `template add`, the listings `rules`,
//! `facts` and `templates`, and `remove` for each.
//!
//! The file formats and `run`'s loaders do not change. What these commands add is a
//! guided path to them, with the owner's consent made explicit:
//!
//! - **The owner's terminal only.** Questions are asked and answered on `/dev/tty`;
//!   standard input is never read, and there is no `--json` or `--non-interactive`. The
//!   terminal is a gate for the person, not isolation: any process running as the owner
//!   can still write the files directly.
//! - **`run` stopped.** The inbox is opened as every command opens it ([`Claimed`]: the
//!   checked private store directory and its lock), and the lock is held from the first
//!   read to the end of the write. While `run` holds it, the command refuses.
//! - **What was shown is what is written.** Every input of the preview (the file being
//!   changed, the other file and the pairings) is read again under the lock just before
//!   the write; if any changed, nothing is written.
//! - **No loss.** A file is read without following a link, and refused if it is not JSON
//!   or repeats a key in one object (checked on the bytes, before a round trip could keep
//!   only one). Entries are carried as the JSON values read; the new file must load with
//!   `run`'s own loaders, with every entry accepted before still accepted and nothing
//!   newly accepted but the entry added. The previous file's exact bytes are kept as
//!   `<name>.bak`, written first; then the new file. Both are private (0600), made new
//!   under a name only this command uses, synced, and renamed into place.
//! - **Automatic disclosure has its own consent**, after the exact disclosure is shown:
//!   for a new `auto` rule, and for a new fact an existing `auto` rule would answer.
//!
//! Stored text (labels, projects, statements, IDs) is printed inert.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use time::{format_description::well_known::Rfc3339, Date, Month, OffsetDateTime};

use crate::agent::{AgentError, Claimed, PairingRecord};
use crate::cli::{inert_text, Failure, SetupIo};
use crate::envelope::{MAX_PROJECT_BYTES, MAX_SOURCE_CHARS, MAX_TEXT_CHARS};
use crate::inbox::{
    load_facts, Decision, Fact, Provenance, Rule, RuleTable, ValidFact, REQUEST_TYPES,
};

pub const RULES: &str = "rules.json";
pub const FACTS: &str = "facts.json";
pub const TEMPLATES: &str = "templates.json";

/// The registered request types, with their meaning (protocol 6).
pub const TYPE_MEANINGS: [(&str, &str); 3] = [
    (
        "fact.lookup",
        "a question answered from the project's recorded facts",
    ),
    (
        "billing.question",
        "a question about amounts, invoices or payment for the project",
    ),
    (
        "activity.query",
        "a question about what the owner or their agent has been doing",
    ),
];

/// The longest file read or written, in bytes.
const MAX_FILE: u64 = 16 * 1024 * 1024;

#[cfg(not(test))]
fn max_file() -> u64 {
    MAX_FILE
}

#[cfg(test)]
thread_local! {
    /// A smaller bound for one test (an oversized result).
    static LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_FILE) };
}

#[cfg(test)]
fn max_file() -> u64 {
    LIMIT.with(std::cell::Cell::get)
}

/// The line every change ends with: `run` reads the files only when it starts.
pub const RESTART: &str =
    "run reads this when it starts: start run again (agent-inbox --dir . run) to use it.";

/// Where the pairings come from: the inbox's `state.json`, as `status` reads it. A
/// parameter so that tests can change them while a question is open.
pub type Pairings<'a> = &'a dyn Fn(&Path) -> Result<Vec<PairingRecord>, Failure>;

/// The pairings of the inbox at `dir`, read from its state file.
pub fn state_pairings(dir: &Path) -> Result<Vec<PairingRecord>, Failure> {
    crate::agent::read_pairings(dir)
        .map_err(|e| Failure::refused(format!("the inbox's state cannot be read: {e}")))
}

fn refused<T>(text: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::refused(text))
}

/// Refused unless the process has a controlling terminal to ask on.
pub fn require_terminal(command: &str) -> Result<(), Failure> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map(drop)
        .map_err(|_| {
            Failure::refused(format!(
                "{command} asks its questions at your terminal: run it there (it reads no answers from standard input)"
            ))
        })
}

// ---- the files --------------------------------------------------------------------------

/// A file's exact bytes as read, or `None` when it does not exist.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot(Option<Vec<u8>>);

/// Reads `name` in `dir` without following a link, as a regular file of at most
/// [`MAX_FILE`] bytes.
fn read_snapshot(dir: &Path, name: &str) -> Result<Snapshot, Failure> {
    let path = dir.join(name);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Snapshot(None)),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return refused(format!(
                "{name} is a link: nothing was read or written (keep the file itself in the inbox)"
            ))
        }
        Err(e) => return refused(format!("{name} cannot be read ({})", e.kind())),
    };
    let meta = file
        .metadata()
        .map_err(|e| Failure::refused(format!("{name} cannot be read ({})", e.kind())))?;
    if !meta.is_file() {
        return refused(format!("{name} is not a regular file: nothing was written"));
    }
    let mut bytes = Vec::new();
    file.take(max_file() + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure::refused(format!("{name} cannot be read ({})", e.kind())))?;
    if bytes.len() as u64 > max_file() {
        return refused(format!("{name} is longer than {} bytes", max_file()));
    }
    Ok(Snapshot(Some(bytes)))
}

/// A JSON value read strictly: a key repeated in one object is an error, where a plain
/// parse would keep one of the two silently.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

/// The error a repeated key gives; matched to word the refusal.
const REPEATED_KEY: &str = "a key is repeated in one object";

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("a number is not finite"))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom(REPEATED_KEY));
            }
            let Strict(value) = map.next_value()?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }
}

/// The list in a file: an absent file is an empty list. A file that is not JSON, repeats
/// a key, or is not a list is refused: it is never "fixed". The reason names a line, never
/// the file's content.
fn read_list(name: &str, snapshot: &Snapshot) -> Result<Vec<Value>, Failure> {
    let Some(bytes) = &snapshot.0 else {
        return Ok(Vec::new());
    };
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let parsed = Strict::deserialize(&mut parser).and_then(|Strict(v)| {
        parser.end()?;
        Ok(v)
    });
    match parsed {
        Ok(Value::Array(items)) => Ok(items),
        Ok(_) => refused(format!("{name} is not a list: nothing was written")),
        Err(e) => {
            let what = if e.to_string().starts_with(REPEATED_KEY) {
                REPEATED_KEY
            } else {
                "it is not valid JSON"
            };
            refused(format!(
                "{name} cannot be used: {what} (line {}); nothing was written, and the file is never changed to fix it",
                e.line()
            ))
        }
    }
}

/// `rules.json`'s entries, as `run` reads them: every entry a rule, no rule twice.
fn load_rules(snapshot: &Snapshot) -> Result<(Vec<Value>, Vec<Rule>), Failure> {
    let items = read_list(RULES, snapshot)?;
    let rules = check_rules(&items)?;
    Ok((items, rules))
}

fn check_rules(items: &[Value]) -> Result<Vec<Rule>, Failure> {
    let mut rules = Vec::with_capacity(items.len());
    for (n, item) in items.iter().enumerate() {
        let rule: Rule = serde_json::from_value(item.clone()).map_err(|_| {
            Failure::refused(format!(
                "{RULES} is not a file run accepts: rule {} is malformed; nothing was written",
                n + 1
            ))
        })?;
        rules.push(rule);
    }
    RuleTable::new(rules.clone()).map_err(|_| {
        Failure::refused(format!(
            "{RULES} is not a file run accepts: it has a rule twice; nothing was written"
        ))
    })?;
    Ok(rules)
}

/// Decision 015 (the session): adds `fact` to `facts.json` in `dir`, whose lock the caller
/// (the running inbox) already holds, and returns it as the session will use it. Its ID is
/// chosen here. The checks are `fact add`'s: the fact must be valid, the file must still
/// load as it does now with only this fact added, and it is written as `fact add` writes
/// it (staged, then replacing the file, the previous one kept as the backup). On any
/// refusal nothing is written.
pub fn session_add_fact(dir: &Path, mut fact: Fact) -> Result<ValidFact, Failure> {
    let before = read_snapshot(dir, FACTS)?;
    let facts = load_fact_file(&before)?;
    fact.id = next_fact_id(&facts.items);
    let valid = ValidFact::new(fact.clone())
        .map_err(|why| Failure::refused(format!("this fact cannot be used: {why}")))?;
    let mut items = facts.items.clone();
    items.push(serde_json::to_value(&fact)?);
    let after = classify_facts(items);
    let mut wanted = facts.accepted_ids();
    wanted.insert(fact.id.clone());
    if after.accepted_ids() != wanted || after.rejected != facts.rejected {
        return refused(format!(
            "{FACTS} would not load as it does now with this fact added; nothing was written"
        ));
    }
    commit(dir, FACTS, &before, &after.items)?;
    Ok(valid)
}

/// Decision 015 (the session): writes `rule` to `rules.json` in `dir`, whose lock the
/// caller already holds, in place of any rule for the same contact, type and project. The
/// file must load as it does now, and still load after; it is written as `rule add` writes
/// it. On any refusal nothing is written.
pub fn session_set_rule(dir: &Path, rule: Rule) -> Result<(), Failure> {
    let before = read_snapshot(dir, RULES)?;
    let (items, rules) = load_rules(&before)?;
    let mut kept: Vec<Value> = items
        .into_iter()
        .zip(rules)
        .filter(|(_, r)| {
            !(r.peer == rule.peer
                && r.request_type == rule.request_type
                && r.project == rule.project)
        })
        .map(|(item, _)| item)
        .collect();
    kept.push(serde_json::to_value(&rule)?);
    check_rules(&kept)?;
    commit(dir, RULES, &before, &kept)?;
    Ok(())
}

/// A file `run` needs beside the one being changed: it must be there, or `run` would not
/// start after the change.
fn companion(dir: &Path, name: &str) -> Result<Snapshot, Failure> {
    let snapshot = read_snapshot(dir, name)?;
    if snapshot.0.is_none() {
        return refused(format!(
            "{name} is missing, and run needs it to start: create it (an empty list, []) first; nothing was written"
        ));
    }
    Ok(snapshot)
}

/// `facts.json`'s entries, and which `run` accepts (by position) and with which ID.
struct FactFile {
    items: Vec<Value>,
    /// The accepted facts, with their position in `items`.
    accepted: Vec<(usize, ValidFact)>,
    /// The rejected entries: position and reason.
    rejected: Vec<(usize, &'static str)>,
}

fn load_fact_file(snapshot: &Snapshot) -> Result<FactFile, Failure> {
    let items = read_list(FACTS, snapshot)?;
    Ok(classify_facts(items))
}

fn classify_facts(items: Vec<Value>) -> FactFile {
    let (valid, rejected) = load_facts(&Value::Array(items.clone()));
    // load_facts keeps the accepted facts in file order; their positions are the ones
    // not rejected.
    let rejected_at: BTreeSet<usize> = rejected.iter().map(|r| r.index).collect();
    let positions = (0..items.len()).filter(|i| !rejected_at.contains(i));
    let accepted = positions.zip(valid).collect();
    FactFile {
        items,
        accepted,
        rejected: rejected.iter().map(|r| (r.index, r.reason)).collect(),
    }
}

impl FactFile {
    fn accepted_ids(&self) -> BTreeSet<String> {
        self.accepted.iter().map(|(_, f)| f.id.clone()).collect()
    }

    fn accepted_at(&self, index: usize) -> Option<&ValidFact> {
        self.accepted
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, f)| f)
    }
}

/// The names this command alone writes, for a file and its backup's staging.
fn staging_name(name: &str) -> String {
    format!(".{name}.guided-staging")
}

fn backup_name(name: &str) -> String {
    format!("{name}.bak")
}

/// Writes `bytes` to a new private file at the staging name for `name`, synced, and renames
/// it over `name`.
fn put(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Failure> {
    let staging = dir.join(staging_name(name));
    let failed =
        |e: std::io::Error| Failure::refused(format!("{name} cannot be written ({})", e.kind()));
    let mut file = crate::ownerfile::staging(&staging).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    std::fs::rename(&staging, dir.join(name)).map_err(failed)?;
    Ok(())
}

/// The write: the previous file's exact bytes to `<name>.bak` first (if there was one),
/// then the new file; then the directory is synced. If the backup cannot be written,
/// nothing else is. Returns whether a backup was kept.
fn commit(dir: &Path, name: &str, before: &Snapshot, items: &[Value]) -> Result<bool, Failure> {
    let mut bytes = serde_json::to_vec_pretty(&Value::Array(items.to_vec()))?;
    bytes.push(b'\n');
    // The file written must be one these commands can read again.
    if bytes.len() as u64 > max_file() {
        return refused(format!(
            "{name} would be longer than {} bytes once written; nothing was written",
            max_file()
        ));
    }
    let backed_up = match &before.0 {
        Some(old) => {
            put(dir, &backup_name(name), old).map_err(|Failure(why, exit, code)| {
                Failure(
                    format!("{why}: the backup was not made, so nothing was written"),
                    exit,
                    code,
                )
            })?;
            true
        }
        None => false,
    };
    put(dir, name, &bytes)?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(backed_up)
}

/// The inbox, opened for a change: its checked directory, locked against `run` and every
/// other command until this is dropped. A staging file an interrupted change left behind
/// is removed (only those names, and only regular files).
struct Locked {
    _claimed: Claimed,
    dir: PathBuf,
}

fn open_locked(dir: &Path) -> Result<Locked, Failure> {
    let locked = open_checked(dir)?;
    for name in [RULES, FACTS, TEMPLATES] {
        for leftover in [staging_name(name), staging_name(&backup_name(name))] {
            let path = locked.dir.join(leftover);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Ok(locked)
}

/// The inbox opened as [`open_locked`] opens it, without clearing anything: for the
/// listings, which only read.
fn open_checked(dir: &Path) -> Result<Locked, Failure> {
    let claimed = match Claimed::new(dir, false) {
        Ok(claimed) => claimed,
        Err(AgentError::StoreBusy) => {
            return Err(Failure::refused(
                "run is using this inbox (or another command is): quit it first, then run this command again",
            )
            .code("store-in-use"))
        }
        Err(e) => return Err(e.into()),
    };
    let dir = claimed.dir().to_owned();
    Ok(Locked {
        _claimed: claimed,
        dir,
    })
}

/// The pairings a rule can be written for: every one but a revoked one, in a fixed order.
fn offered(dir: &Path, pairings: Pairings) -> Result<Vec<PairingRecord>, Failure> {
    let mut list: Vec<PairingRecord> = pairings(dir)?
        .into_iter()
        .filter(|p| p.state != "revoked")
        .collect();
    list.sort_by(|a, b| a.pairing_id.cmp(&b.pairing_id));
    Ok(list)
}

const CHANGED: &str =
    "changed while you were answering, so nothing was written: run the command again to see it as it is now";

// ---- asking -----------------------------------------------------------------------------

fn ask(io: &mut dyn SetupIo, prompt: &str) -> Result<String, Failure> {
    io.ask(prompt)
        .map_err(|_| Failure::refused("no answer: nothing was written"))
}

fn yes(io: &mut dyn SetupIo, prompt: &str) -> Result<bool, Failure> {
    Ok(matches!(
        ask(io, prompt)?.trim(),
        "y" | "Y" | "yes" | "Yes" | "YES"
    ))
}

/// One of `lines` by its number; an empty answer is `default`, when there is one.
fn choose(
    io: &mut dyn SetupIo,
    lines: &[String],
    prompt: &str,
    default: Option<usize>,
) -> Result<usize, Failure> {
    for (n, line) in lines.iter().enumerate() {
        io.say(&format!("  {}. {line}", n + 1));
    }
    loop {
        let answer = ask(io, prompt)?;
        let answer = answer.trim();
        if answer.is_empty() {
            if let Some(d) = default {
                return Ok(d);
            }
        }
        match answer.parse::<usize>() {
            Ok(n) if (1..=lines.len()).contains(&n) => return Ok(n - 1),
            _ => io.say(&format!("Answer with a number from 1 to {}.", lines.len())),
        }
    }
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

fn check_project(project: &str) -> Result<(), &'static str> {
    if project.is_empty() {
        Err("a project name is needed")
    } else if project.len() > MAX_PROJECT_BYTES {
        Err("a project is at most 128 bytes")
    } else if has_control(project) {
        Err("a project has no control characters")
    } else {
        Ok(())
    }
}

/// A project: typed, or one of `known` by its number.
fn ask_project(io: &mut dyn SetupIo, known: &[String]) -> Result<String, Failure> {
    if !known.is_empty() {
        io.say("Projects already named in your rules and facts:");
        for (n, p) in known.iter().enumerate() {
            io.say(&format!("  {}. {}", n + 1, inert_text(p)));
        }
    }
    let prompt = if known.is_empty() {
        "Which project? Its name: "
    } else {
        "Which project? Its name, or the number of one above: "
    };
    loop {
        let answer = ask(io, prompt)?;
        let answer = answer.trim();
        if let Ok(n) = answer.parse::<usize>() {
            if (1..=known.len()).contains(&n) {
                return Ok(known[n - 1].clone());
            }
        }
        match check_project(answer) {
            Ok(()) => return Ok(answer.to_owned()),
            Err(why) => io.say(&format!("{why}.")),
        }
    }
}

fn type_lines() -> Vec<String> {
    TYPE_MEANINGS
        .iter()
        .map(|(t, meaning)| format!("{t}: {meaning}"))
        .collect()
}

fn known_projects(facts: &FactFile, rules: &[Rule]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for (_, f) in &facts.accepted {
        set.insert(f.project.clone());
    }
    for r in rules {
        set.insert(r.project.clone());
    }
    set.into_iter().collect()
}

fn peer_name(peer: &str, pairings: &[PairingRecord]) -> String {
    match pairings.iter().find(|p| p.pairing_id == peer) {
        Some(p) => format!(
            "{} (pairing {})",
            inert_text(&p.user_id),
            inert_text(&p.pairing_id)
        ),
        None => format!("pairing {} (not a pairing of this inbox)", inert_text(peer)),
    }
}

fn decision_words(rule: &Rule) -> &'static str {
    match (rule.decision, rule.require_reviewed) {
        (Decision::Auto, true) => "auto, from checked facts only",
        (Decision::Auto, false) => "auto, from any fact, checked or not",
        (Decision::NeedsApproval, _) if crate::unasked::Binding::of_rule(rule).is_some() => {
            "needs-approval, except replies from the facts allowed without asking"
        }
        (Decision::NeedsApproval, _) => "needs-approval",
        (Decision::Refuse, _) => "refuse",
    }
}

fn describe_rule(rule: &Rule, pairings: &[PairingRecord]) -> String {
    format!(
        "{} may ask {} about project \"{}\": {}",
        peer_name(&rule.peer, pairings),
        inert_text(&rule.request_type),
        inert_text(&rule.project),
        decision_words(rule)
    )
}

fn recorded(fact: &Fact) -> String {
    fact.provenance
        .recorded_at
        .format(&Rfc3339)
        .unwrap_or_else(|_| "(a time that cannot be shown)".into())
}

/// The day of a fact's source, in UTC, as the `facts` listing shows it (v0.2.1).
fn dated(fact: &Fact) -> String {
    fact.provenance
        .recorded_at
        .to_offset(time::UtcOffset::UTC)
        .date()
        .to_string()
}

/// A fact's metadata, never its statement.
fn describe_fact(n: usize, fact: &Fact) -> String {
    format!(
        "fact {n}: project \"{}\", answers {}, source \"{}\", dated {}, {}",
        inert_text(&fact.project),
        inert_text(&fact.answers.join(", ")),
        inert_text(&fact.provenance.source),
        dated(fact),
        if fact.reviewed {
            "checked"
        } else {
            "not checked"
        }
    )
}

fn done(io: &mut dyn SetupIo, name: &str, backed_up: bool) {
    if backed_up {
        io.say(&format!(
            "The previous {name} is kept as {}.",
            backup_name(name)
        ));
    }
    io.say(RESTART);
}

fn nothing(io: &mut dyn SetupIo) -> Result<(), Failure> {
    io.say("Nothing was written.");
    Ok(())
}

// ---- rule add ---------------------------------------------------------------------------

/// `rule add` (Decision 007, 2b).
pub fn rule_add(dir: &Path, io: &mut dyn SetupIo, pairings: Pairings) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let rules_before = read_snapshot(dir, RULES)?;
    let (mut items, rules) = load_rules(&rules_before)?;
    let facts_before = companion(dir, FACTS)?;
    let facts = load_fact_file(&facts_before)?;
    let peers = offered(dir, pairings)?;
    if peers.is_empty() {
        return refused(
            "this inbox has no pairing to write a rule for: pair with someone first (pair invite or pair accept)",
        );
    }

    io.say("A rule says what one paired peer may ask about one project, and what happens to each question.");
    io.say("Which peer?");
    let lines: Vec<String> = peers
        .iter()
        .map(|p| {
            format!(
                "{} (pairing {}, {})",
                inert_text(&p.user_id),
                inert_text(&p.pairing_id),
                p.state
            )
        })
        .collect();
    let peer = &peers[choose(io, &lines, "Number: ", None)?];
    io.say("Which request type?");
    let request_type = REQUEST_TYPES[choose(io, &type_lines(), "Number: ", None)?];
    let project = ask_project(io, &known_projects(&facts, &rules))?;
    io.say("What happens to each question?");
    let decisions = [
        "needs-approval: each answer waits for you to approve it in run".to_owned(),
        "auto: answers go out without you, from your facts".to_owned(),
        "refuse: every question is refused (the same as no rule; useful to state it)".to_owned(),
    ];
    let decision = [Decision::NeedsApproval, Decision::Auto, Decision::Refuse]
        [choose(io, &decisions, "Number [1]: ", Some(0))?];
    let mut rule = Rule {
        peer: peer.pairing_id.clone(),
        request_type: request_type.to_owned(),
        project,
        decision,
        require_reviewed: false,
        without_asking: None,
    };

    let same = |r: &Rule| {
        r.peer == rule.peer && r.request_type == rule.request_type && r.project == rule.project
    };
    let existing = rules.iter().position(same);
    if let Some(n) = existing {
        io.say(&format!(
            "Rule {} already covers this peer, type and project: {}",
            n + 1,
            describe_rule(&rules[n], &peers)
        ));
        if !yes(io, "Replace it? [y = yes / Return = no] ")? {
            return nothing(io);
        }
    }

    if decision == Decision::Auto {
        rule.require_reviewed = true;
        if yes(
            io,
            "Also answer automatically from facts you have NOT checked against their source? [y = yes / Return = no] ",
        )? {
            rule.require_reviewed = false;
        }
        show_disclosure(io, &rule, &peers, &facts);
        if !yes(
            io,
            "Let answers to this peer leave without you? [y = yes / Return = no] ",
        )? {
            if !yes(
                io,
                "Write it as needs-approval instead? [y = yes / Return = no] ",
            )? {
                return nothing(io);
            }
            rule.decision = Decision::NeedsApproval;
            rule.require_reviewed = false;
        }
    }

    io.say(&format!("The rule: {}.", describe_rule(&rule, &peers)));
    if !yes(io, "Write this rule? [y = yes / Return = no] ")? {
        return nothing(io);
    }

    // Every input of what was shown, again, under the lock.
    if read_snapshot(dir, RULES)? != rules_before
        || read_snapshot(dir, FACTS)? != facts_before
        || offered(dir, pairings)? != peers
    {
        return refused(format!(
            "{RULES}, {FACTS} or this inbox's pairings {CHANGED}"
        ));
    }
    let value = serde_json::to_value(&rule)?;
    match existing {
        Some(n) => items[n] = value,
        None => items.push(value),
    }
    check_rules(&items)?;
    let backed_up = commit(dir, RULES, &rules_before, &items)?;
    io.say(&format!(
        "Rule {} written.",
        existing.unwrap_or(items.len() - 1) + 1
    ));
    done(io, RULES, backed_up);
    Ok(())
}

/// What an `auto` rule discloses, shown before its own consent.
fn show_disclosure(io: &mut dyn SetupIo, rule: &Rule, peers: &[PairingRecord], facts: &FactFile) {
    io.say(&format!(
        "With this rule, {} asking {} about project \"{}\" is answered without you:",
        peer_name(&rule.peer, peers),
        inert_text(&rule.request_type),
        inert_text(&rule.project)
    ));
    let in_scope: Vec<(usize, &ValidFact)> = facts
        .accepted
        .iter()
        .filter(|(_, f)| f.project == rule.project && f.answers.contains(&rule.request_type))
        .map(|(i, f)| (*i + 1, f))
        .collect();
    let (eligible, not): (Vec<_>, Vec<_>) = in_scope
        .iter()
        .partition(|(_, f)| f.reviewed || !rule.require_reviewed);
    if eligible.is_empty() {
        io.say("  Answered automatically today: no fact yet.");
    } else {
        io.say("  Answered automatically today, from:");
        for (n, f) in &eligible {
            io.say(&format!("    {}", describe_fact(*n, f)));
        }
    }
    if !not.is_empty() {
        io.say("  In scope, but not answered automatically (not checked against their source):");
        for (n, f) in &not {
            io.say(&format!("    {}", describe_fact(*n, f)));
        }
    }
    io.say("  Each answer also tells the peer the project, the fact's source label and when the source recorded it.");
    if rule.require_reviewed {
        io.say("  Any fact you add later for this project and type, once marked checked, is answered automatically too.");
    } else {
        io.say("  Any fact you add later for this project and type is answered automatically too, checked or not.");
    }
}

// ---- fact add ---------------------------------------------------------------------------

/// `fact add` (Decision 007, 2c).
pub fn fact_add(dir: &Path, io: &mut dyn SetupIo, pairings: Pairings) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let facts_before = read_snapshot(dir, FACTS)?;
    let facts = load_fact_file(&facts_before)?;
    let rules_before = companion(dir, RULES)?;
    let (_, rules) = load_rules(&rules_before)?;
    let peers = offered(dir, pairings)?;

    io.say("A fact is something a peer's question can be answered from, for one project.");
    let project = ask_project(io, &known_projects(&facts, &rules))?;
    let statement = loop {
        let answer = ask(
            io,
            "The fact, in one line (it is sent as an answer's text): ",
        )?;
        let answer = answer.trim();
        if answer.is_empty() {
            io.say("The fact is needed.");
        } else if answer.chars().count() > MAX_TEXT_CHARS {
            io.say("A fact is at most 4000 characters.");
        } else if has_control(answer) {
            io.say("A fact has no control characters.");
        } else {
            break answer.to_owned();
        }
    };
    io.say("Which request types may it answer?");
    for (n, line) in type_lines().iter().enumerate() {
        io.say(&format!("  {}. {line}", n + 1));
    }
    let answers: Vec<String> = loop {
        let answer = ask(io, "Numbers, separated by commas: ")?;
        let picked: Option<BTreeSet<usize>> = answer
            .split(',')
            .map(|n| {
                n.trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=REQUEST_TYPES.len()).contains(n))
            })
            .collect();
        match picked {
            Some(set) if !set.is_empty() => {
                break set
                    .into_iter()
                    .map(|n| REQUEST_TYPES[n - 1].to_owned())
                    .collect()
            }
            _ => io.say(&format!(
                "Answer with numbers from 1 to {}, separated by commas.",
                REQUEST_TYPES.len()
            )),
        }
    };
    if answers.len() > 1 {
        io.say("A peer can reach this fact through whichever of these types has your most permissive rule.");
    }
    io.say("Its source label is sent with every answer: a label, never content; choose one you are happy to disclose.");
    let source = loop {
        let answer = ask(io, "Source label: ")?;
        let answer = answer.trim();
        if answer.is_empty() {
            io.say("A source label is needed.");
        } else if answer.chars().count() > MAX_SOURCE_CHARS {
            io.say("A source label is at most 128 characters.");
        } else if has_control(answer) {
            io.say("A source label has no control characters.");
        } else {
            break answer.to_owned();
        }
    };
    io.say("When did the source record it? The source's own date, not today's; it is sent with every answer.");
    let recorded_at = loop {
        let answer = ask(io, "Date (YYYY-MM-DD): ")?;
        match parse_date(answer.trim()) {
            Some(at) => break at,
            None => io.say("Answer with a date such as 2026-03-01."),
        }
    };
    let reviewed = yes(
        io,
        "Have you checked this statement against its source? [y = yes / Return = no] ",
    )?;
    let synonyms: Vec<String> = loop {
        let answer = ask(
            io,
            "Other wordings a question may use for it (optional, separated by commas; never sent): ",
        )?;
        let words: Vec<String> = answer
            .split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        if words.iter().any(|w| has_control(w)) {
            io.say("Wordings have no control characters.");
        } else {
            break words;
        }
    };

    let fact = Fact {
        id: next_fact_id(&facts.items),
        project,
        answers,
        statement,
        provenance: Provenance {
            source,
            recorded_at,
        },
        synonyms,
        reviewed,
    };
    ValidFact::new(fact.clone())
        .map_err(|why| Failure::refused(format!("this fact cannot be used: {why}")))?;

    io.say(&format!(
        "The fact, for project \"{}\": {}",
        inert_text(&fact.project),
        inert_text(&fact.statement)
    ));
    io.say(&format!(
        "  It may answer: {}. Checked against its source: {}.",
        fact.answers.join(", "),
        if fact.reviewed { "yes" } else { "no" }
    ));
    io.say(&format!(
        "  Sent with each answer from it: the fact as the text, the project, the source label \"{}\" and the time {}.",
        inert_text(&fact.provenance.source),
        recorded(&fact)
    ));
    if !fact.synonyms.is_empty() {
        io.say(&format!(
            "  Other wordings (never sent): {}.",
            inert_text(&fact.synonyms.join(", "))
        ));
    }
    let reaching: Vec<(usize, &Rule)> = rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.project == fact.project && fact.answers.contains(&r.request_type))
        .map(|(n, r)| (n + 1, r))
        .collect();
    if reaching.is_empty() {
        io.say("  No rule reaches it yet: every question about it is refused until one does.");
    } else {
        io.say("  Your rules for this project and these types:");
        for (n, r) in &reaching {
            io.say(&format!("    rule {n}: {}", describe_rule(r, &peers)));
        }
    }
    let automatic: Vec<&(usize, &Rule)> = reaching
        .iter()
        .filter(|(_, r)| r.decision == Decision::Auto && (fact.reviewed || !r.require_reviewed))
        .collect();
    for (n, r) in &automatic {
        io.say(&format!(
            "After run next starts, this fact is answered to {} without you (rule {n}).",
            peer_name(&r.peer, &peers)
        ));
    }
    if !automatic.is_empty() && !yes(io, "Continue? [y = yes / Return = no] ")? {
        return nothing(io);
    }
    if !yes(io, "Write this fact? [y = yes / Return = no] ")? {
        return nothing(io);
    }

    if read_snapshot(dir, FACTS)? != facts_before
        || read_snapshot(dir, RULES)? != rules_before
        || offered(dir, pairings)? != peers
    {
        return refused(format!(
            "{FACTS}, {RULES} or this inbox's pairings {CHANGED}"
        ));
    }
    let mut items = facts.items.clone();
    items.push(serde_json::to_value(&fact)?);
    let after = classify_facts(items);
    let mut wanted = facts.accepted_ids();
    wanted.insert(fact.id.clone());
    if after.accepted_ids() != wanted || after.rejected != facts.rejected {
        return refused(format!(
            "{FACTS} would not load as it does now with this fact added; nothing was written"
        ));
    }
    let backed_up = commit(dir, FACTS, &facts_before, &after.items)?;
    io.say(&format!("Fact {} written.", after.items.len()));
    done(io, FACTS, backed_up);
    Ok(())
}

/// `YYYY-MM-DD`, as midnight UTC.
pub fn parse_date(text: &str) -> Option<OffsetDateTime> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let month = Month::try_from(m.parse::<u8>().ok()?).ok()?;
    let date = Date::from_calendar_date(y.parse().ok()?, month, d.parse().ok()?).ok()?;
    Some(date.midnight().assume_utc())
}

/// The first `fact-<n>` no entry uses as its `id` (local, never sent: protocol 7).
fn next_fact_id(items: &[Value]) -> String {
    let used: BTreeSet<&str> = items
        .iter()
        .filter_map(|i| i.get("id").and_then(Value::as_str))
        .collect();
    (1..)
        .map(|n| format!("fact-{n}"))
        .find(|id| !used.contains(id.as_str()))
        .unwrap_or_default()
}

// ---- template add -----------------------------------------------------------------------

/// The longest a question may stay valid, in minutes (seven days, protocol R3).
const MAX_VALID: i64 = crate::requester::MAX_VALID_MINUTES;

/// `templates.json`'s entries, which `run` accepts (by position) and with which ID.
struct TemplateFile {
    items: Vec<Value>,
    accepted: BTreeSet<String>,
    rejected: Vec<(usize, &'static str)>,
}

fn classify_templates(items: Vec<Value>) -> TemplateFile {
    let (templates, rejected) = crate::requester::Templates::load(&Value::Array(items.clone()));
    TemplateFile {
        items,
        accepted: templates.all().map(|t| t.id.clone()).collect(),
        rejected: rejected.iter().map(|r| (r.index, r.reason)).collect(),
    }
}

impl TemplateFile {
    /// The template at `index`, if `run` accepts that entry.
    fn accepted_at(&self, index: usize) -> Option<crate::requester::Template> {
        if self.rejected.iter().any(|(i, _)| *i == index) {
            return None;
        }
        one_template(&self.items[index]).ok()
    }

    fn rejected_at(&self, index: usize) -> Option<&'static str> {
        self.rejected
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, r)| *r)
    }
}

/// A template as the owner is shown it before a replace or a remove: its scope and its
/// question, every stored value inert.
fn describe_template(n: usize, t: &crate::requester::Template) -> Vec<String> {
    let mut lines = vec![
        format!(
            "Template {n}: {}, {} about project \"{}\", valid {} minutes.",
            inert_text(&t.id),
            t.request_type,
            inert_text(&t.project),
            t.valid_minutes
        ),
        format!("  Its question: {}", inert_text(&t.marked_text())),
    ];
    for (name, kind) in &t.inputs {
        lines.push(format!(
            "  <{}>: {}",
            inert_text(name),
            inert_text(&kind.describe())
        ));
    }
    lines
}

/// One template record, as `run`'s loader reads it, or why it rejects it.
fn one_template(record: &Value) -> Result<crate::requester::Template, &'static str> {
    let (templates, rejected) =
        crate::requester::Templates::load(&Value::Array(vec![record.clone()]));
    let first = templates.all().next().cloned();
    match (first, rejected.first()) {
        (Some(t), None) => Ok(t),
        (_, Some(r)) => Err(r.reason),
        (None, None) => Err("it was not read"),
    }
}

/// The placeholders of `text`, in order, or why the text cannot be a template's (T2, T4).
fn placeholders(text: &str) -> Result<Vec<String>, &'static str> {
    if text.is_empty() {
        return Err("the question is needed");
    }
    if has_control(text) {
        return Err("the question has no control characters");
    }
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err("a } has no { before it");
        }
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or("a { has no } after it")?;
        let name = &after[..close];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("a placeholder's name is letters, digits and _ only, as in {order_ref}");
        }
        if names.iter().any(|n| n == name) {
            return Err("each placeholder is named once");
        }
        names.push(name.to_owned());
        rest = &after[close + 1..];
    }
    if text.chars().count() + 64 * names.len() > MAX_TEXT_CHARS {
        return Err(
            "the question, with its inputs filled in, could be longer than 4000 characters",
        );
    }
    Ok(names)
}

/// What one placeholder accepts, asked for (T1: there is no free text).
fn ask_input(io: &mut dyn SetupIo, name: &str) -> Result<Value, Failure> {
    io.say(&format!("What may {{{name}}} be?"));
    let kinds = [
        "a choice: one of values you list".to_owned(),
        "a date (YYYY-MM-DD)".to_owned(),
        "a whole number between a minimum and a maximum".to_owned(),
        "a reference: letters, digits, - _ . up to a length you set".to_owned(),
    ];
    match choose(io, &kinds, "Number: ", None)? {
        0 => loop {
            let answer = ask(io, "Its values, separated by commas: ")?;
            let values: Vec<String> = answer
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect();
            let usable = |v: &String| {
                v.chars().count() <= 64
                    && !v.chars().any(|c| c.is_control() || c == '{' || c == '}')
            };
            if values.is_empty() {
                io.say("At least one value is needed.");
            } else if !values.iter().all(usable) {
                io.say("A value is at most 64 characters, with no braces or control characters.");
            } else {
                break Ok(serde_json::json!({"kind": "choice", "values": values}));
            }
        },
        1 => Ok(serde_json::json!({"kind": "date"})),
        2 => loop {
            let min = ask(io, "Minimum: ")?.trim().parse::<i64>();
            let max = ask(io, "Maximum: ")?.trim().parse::<i64>();
            match (min, max) {
                (Ok(min), Ok(max)) if min <= max => {
                    break Ok(serde_json::json!({"kind": "integer", "min": min, "max": max}))
                }
                _ => io.say("Answer with two whole numbers, the minimum not above the maximum."),
            }
        },
        _ => loop {
            match ask(io, "Its longest length, 1 to 64 characters: ")?
                .trim()
                .parse::<u64>()
            {
                Ok(n) if (1..=64).contains(&n) => {
                    break Ok(serde_json::json!({"kind": "reference", "maxLength": n}))
                }
                _ => io.say("Answer with a number from 1 to 64."),
            }
        },
    }
}

/// An example value of each input, to show the question as the peer will read it.
fn example(kind: &crate::requester::InputKind) -> Value {
    use crate::requester::InputKind;
    match kind {
        InputKind::Choice(values) => Value::String(values[0].clone()),
        InputKind::Date => Value::String("2026-03-01".into()),
        InputKind::Integer { min, .. } => Value::from(*min),
        InputKind::Reference { max_length } => {
            Value::String("REF-0042".chars().take(*max_length).collect())
        }
    }
}

/// `template add` (Decision 007, 2d).
pub fn template_add(dir: &Path, io: &mut dyn SetupIo) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let before = read_snapshot(dir, TEMPLATES)?;
    let file = classify_templates(read_list(TEMPLATES, &before)?);

    io.say("A template is a question your AI agent may send in your words, filling in only its inputs.");
    let id = loop {
        let answer = ask(io, "Its ID (letters, digits, - and _, up to 64): ")?;
        let answer = answer.trim();
        if crate::envelope::usable_id(answer) {
            break answer.to_owned();
        }
        io.say("An ID is 1 to 64 of A-Z a-z 0-9 - _.");
    };
    // Only a template run accepts is replaced. An entry run rejects is never repaired
    // by an add (Decision 007, 2a): an ID held only by rejected entries is refused.
    let same_id = |i: &Value| i.get("id").and_then(Value::as_str) == Some(id.as_str());
    let existing =
        (0..file.items.len()).find(|&n| same_id(&file.items[n]) && file.accepted_at(n).is_some());
    let held_by_rejected: Vec<String> = (0..file.items.len())
        .filter(|&n| same_id(&file.items[n]))
        .filter_map(|n| {
            file.rejected_at(n)
                .map(|r| format!("entry {} ({r})", n + 1))
        })
        .collect();
    if existing.is_none() && !held_by_rejected.is_empty() {
        return refused(format!(
            "this ID is held by an entry run rejects: {}; nothing was written (fix or remove that entry first)",
            held_by_rejected.join(", ")
        ));
    }
    if let Some(n) = existing {
        let current = file.accepted_at(n).expect("accepted");
        io.say("A template with this ID exists:");
        for line in describe_template(n + 1, &current) {
            io.say(&line);
        }
        if !yes(io, "Replace it? [y = yes / Return = no] ")? {
            return nothing(io);
        }
    }
    io.say("Which request type?");
    let request_type = REQUEST_TYPES[choose(io, &type_lines(), "Number: ", None)?];
    // The projects named in any of the three files, offered to save typing: only a
    // suggestion (the summary shows the project written), so the other two files are read
    // leniently and are not part of what is checked again before the write.
    let mut named: BTreeSet<String> = BTreeSet::new();
    for name in [TEMPLATES, RULES, FACTS] {
        let items = read_snapshot(dir, name)
            .and_then(|snapshot| read_list(name, &snapshot))
            .unwrap_or_default();
        named.extend(
            items
                .iter()
                .filter_map(|i| i.get("project").and_then(Value::as_str))
                .map(str::to_owned),
        );
    }
    let known: Vec<String> = named
        .into_iter()
        .filter(|p| check_project(p).is_ok())
        .collect();
    let project = ask_project(io, &known)?;
    io.say("The question, in your words. Put each part your agent fills in as a {name}, for example: When is order {order_ref} due?");
    let (text, names) = loop {
        let answer = ask(io, "Question: ")?;
        let answer = answer.trim();
        match placeholders(answer) {
            Ok(names) => break (answer.to_owned(), names),
            Err(why) => io.say(&format!("{why}.")),
        }
    };
    let mut inputs = Map::new();
    for name in &names {
        inputs.insert(name.clone(), ask_input(io, name)?);
    }
    let valid_minutes = loop {
        let answer = ask(
            io,
            &format!("How many minutes does a question stay valid? 1 to {MAX_VALID} [60]: "),
        )?;
        let answer = answer.trim();
        if answer.is_empty() {
            break 60;
        }
        match answer.parse::<i64>() {
            Ok(m) if (1..=MAX_VALID).contains(&m) => break m,
            _ => io.say(&format!("Answer with a number from 1 to {MAX_VALID}.")),
        }
    };
    let record = serde_json::json!({
        "id": id, "type": request_type, "project": project, "text": text,
        "inputs": inputs, "validMinutes": valid_minutes,
    });
    let template = one_template(&record)
        .map_err(|why| Failure::refused(format!("this template cannot be used: {why}")))?;

    let examples: Map<String, Value> = template
        .inputs
        .iter()
        .map(|(name, kind)| (name.clone(), example(kind)))
        .collect();
    io.say(&format!(
        "Template {}: {} about project \"{}\", valid {valid_minutes} minutes.",
        inert_text(&template.id),
        template.request_type,
        inert_text(&template.project)
    ));
    for (name, kind) in &template.inputs {
        io.say(&format!("  {{{name}}}: {}", inert_text(&kind.describe())));
    }
    if let Ok(shown) = template.render(&examples) {
        io.say(&format!(
            "  The peer reads, for example: {}",
            inert_text(&shown)
        ));
    }
    io.say("This text is sent to the peer in your words; inputs limit the format, not the meaning: a choice, a reference or a number can still carry something sensitive.");
    if !yes(io, "Write this template? [y = yes / Return = no] ")? {
        return nothing(io);
    }

    if read_snapshot(dir, TEMPLATES)? != before {
        return refused(format!("{TEMPLATES} {CHANGED}"));
    }
    let mut items = file.items.clone();
    match existing {
        Some(n) => items[n] = record,
        None => items.push(record),
    }
    let after = classify_templates(items);
    let mut wanted = file.accepted.clone();
    wanted.insert(id.clone());
    // Every rejected entry stays exactly as it was: same place, same reason.
    if after.accepted != wanted || after.rejected != file.rejected {
        return refused(format!(
            "{TEMPLATES} would not load as it does now with this template; nothing was written"
        ));
    }
    let backed_up = commit(dir, TEMPLATES, &before, &after.items)?;
    io.say(&format!(
        "Template {} written.",
        existing.unwrap_or(after.items.len() - 1) + 1
    ));
    if backed_up {
        io.say(&format!(
            "The previous {TEMPLATES} is kept as {}.",
            backup_name(TEMPLATES)
        ));
    }
    io.say("It sends nothing and grants nothing. run reads it when it starts (agent-inbox --dir . run --agent): then give your agent a grant with it (grant, in run).");
    Ok(())
}

// ---- listings ---------------------------------------------------------------------------

/// Refused unless standard output is a terminal: a listing is for the owner to read, not
/// for redirected output (a gate for the person, not isolation).
pub fn require_terminal_output(command: &str) -> Result<(), Failure> {
    use std::io::IsTerminal;
    let controlling = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .is_ok();
    if controlling && std::io::stdout().is_terminal() {
        Ok(())
    } else {
        refused(format!(
            "{command} prints only to your terminal, not to a file or a pipe"
        ))
    }
}

/// `rules`: one numbered line per rule, in words. Read from the checked store, under its
/// lock, so not while `run` runs.
pub fn list_rules(dir: &Path, pairings: Pairings) -> Result<Vec<String>, Failure> {
    let locked = open_checked(dir)?;
    let dir = &locked.dir;
    let (_, rules) = load_rules(&read_snapshot(dir, RULES)?)?;
    let peers = pairings(dir).unwrap_or_default();
    let mut lines = vec![format!(
        "{RULES}: {} rule{}",
        rules.len(),
        if rules.len() == 1 { "" } else { "s" }
    )];
    for (n, rule) in rules.iter().enumerate() {
        lines.push(format!("  {}. {}", n + 1, describe_rule(rule, &peers)));
    }
    Ok(lines)
}

/// `facts`: one numbered line per entry, metadata only: never a statement. Read as
/// [`list_rules`] reads.
pub fn list_facts(dir: &Path) -> Result<Vec<String>, Failure> {
    let locked = open_checked(dir)?;
    let facts = load_fact_file(&read_snapshot(&locked.dir, FACTS)?)?;
    let mut lines = vec![format!(
        "{FACTS}: {} entr{}, {} rejected by run",
        facts.items.len(),
        if facts.items.len() == 1 { "y" } else { "ies" },
        facts.rejected.len()
    )];
    for index in 0..facts.items.len() {
        let line = match facts.accepted_at(index) {
            Some(f) => describe_fact(index + 1, f),
            None => {
                let reason = facts
                    .rejected
                    .iter()
                    .find(|(i, _)| *i == index)
                    .map_or("rejected", |(_, r)| r);
                format!("entry {}: rejected by run: {reason}", index + 1)
            }
        };
        lines.push(format!("  {line}"));
    }
    Ok(lines)
}

/// `templates`: one numbered line per entry, its question with each input marked. Read
/// as [`list_rules`] reads.
pub fn list_templates(dir: &Path) -> Result<Vec<String>, Failure> {
    let locked = open_checked(dir)?;
    let file = classify_templates(read_list(
        TEMPLATES,
        &read_snapshot(&locked.dir, TEMPLATES)?,
    )?);
    let mut lines = vec![format!(
        "{TEMPLATES}: {} entr{}, {} rejected by run",
        file.items.len(),
        if file.items.len() == 1 { "y" } else { "ies" },
        file.rejected.len()
    )];
    for (index, item) in file.items.iter().enumerate() {
        let line = match file.rejected.iter().find(|(i, _)| *i == index) {
            Some((_, reason)) => format!("entry {}: rejected by run: {reason}", index + 1),
            None => match one_template(item) {
                Ok(t) => format!(
                    "template {}: {}, {} about project \"{}\": {}",
                    index + 1,
                    inert_text(&t.id),
                    t.request_type,
                    inert_text(&t.project),
                    inert_text(&t.marked_text())
                ),
                Err(reason) => format!("entry {}: rejected by run: {reason}", index + 1),
            },
        };
        lines.push(format!("  {line}"));
    }
    Ok(lines)
}

// ---- remove -----------------------------------------------------------------------------

fn entry_number(n: &str, count: usize, what: &str) -> Result<usize, Failure> {
    match n.parse::<usize>() {
        Ok(n) if (1..=count).contains(&n) => Ok(n - 1),
        _ if count == 0 => refused(format!("there is no {what} to remove")),
        _ => refused(format!(
            "give the number of a {what}, from 1 to {count} (see the listing)"
        )),
    }
}

/// `rule remove <n>`.
pub fn rule_remove(
    dir: &Path,
    n: &str,
    io: &mut dyn SetupIo,
    pairings: Pairings,
) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let before = read_snapshot(dir, RULES)?;
    let (mut items, rules) = load_rules(&before)?;
    let index = entry_number(n, rules.len(), "rule")?;
    let peers = pairings(dir).unwrap_or_default();
    io.say(&format!(
        "Rule {}: {}.",
        index + 1,
        describe_rule(&rules[index], &peers)
    ));
    if !yes(
        io,
        &format!("Remove rule {}? [y = yes / Return = no] ", index + 1),
    )? {
        return nothing(io);
    }
    if read_snapshot(dir, RULES)? != before {
        return refused(format!("{RULES} {CHANGED}"));
    }
    items.remove(index);
    check_rules(&items)?;
    let backed_up = commit(dir, RULES, &before, &items)?;
    io.say(&format!("Rule {} removed.", index + 1));
    done(io, RULES, backed_up);
    Ok(())
}

/// `fact remove <n>`: the one entry is shown, its statement included, for this
/// confirmation only.
pub fn fact_remove(dir: &Path, n: &str, io: &mut dyn SetupIo) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let before = read_snapshot(dir, FACTS)?;
    let facts = load_fact_file(&before)?;
    let index = entry_number(n, facts.items.len(), "fact")?;
    match facts.accepted_at(index) {
        Some(f) => {
            io.say(&format!("{}.", describe_fact(index + 1, f)));
            io.say(&format!("  The fact: {}", inert_text(&f.statement)));
        }
        None => io.say(&format!(
            "Entry {} is one run rejects; removing it changes no answer.",
            index + 1
        )),
    }
    if !yes(
        io,
        &format!("Remove entry {}? [y = yes / Return = no] ", index + 1),
    )? {
        return nothing(io);
    }
    if read_snapshot(dir, FACTS)? != before {
        return refused(format!("{FACTS} {CHANGED}"));
    }
    let mut items = facts.items.clone();
    items.remove(index);
    let after = classify_facts(items);
    let mut wanted = facts.accepted_ids();
    if let Some(f) = facts.accepted_at(index) {
        wanted.remove(&f.id);
    }
    // Nothing else may change: in particular, removing an entry must not make a rejected
    // one (a repeated ID) accepted.
    if after.accepted_ids() != wanted {
        return refused(format!(
            "removing entry {} would change which other facts run accepts; nothing was written (edit {FACTS} to settle the repeated ID)",
            index + 1
        ));
    }
    let backed_up = commit(dir, FACTS, &before, &after.items)?;
    io.say(&format!("Entry {} removed.", index + 1));
    done(io, FACTS, backed_up);
    Ok(())
}

/// `template remove <n>`.
pub fn template_remove(dir: &Path, n: &str, io: &mut dyn SetupIo) -> Result<(), Failure> {
    let locked = open_locked(dir)?;
    let dir = &locked.dir;
    let before = read_snapshot(dir, TEMPLATES)?;
    let file = classify_templates(read_list(TEMPLATES, &before)?);
    let index = entry_number(n, file.items.len(), "template")?;
    let removed = match file.accepted_at(index) {
        Some(t) => {
            for line in describe_template(index + 1, &t) {
                io.say(&line);
            }
            Some(t.id)
        }
        None => {
            io.say(&format!(
                "Entry {} is one run rejects: {}.",
                index + 1,
                file.rejected_at(index).unwrap_or("it cannot be read")
            ));
            None
        }
    };
    if !yes(
        io,
        &format!("Remove entry {}? [y = yes / Return = no] ", index + 1),
    )? {
        return nothing(io);
    }
    if read_snapshot(dir, TEMPLATES)? != before {
        return refused(format!("{TEMPLATES} {CHANGED}"));
    }
    let mut items = file.items.clone();
    items.remove(index);
    let after = classify_templates(items);
    let mut wanted = file.accepted.clone();
    if let Some(id) = &removed {
        wanted.remove(id);
    }
    if after.accepted != wanted {
        return refused(format!(
            "removing entry {} would change which other templates run accepts; nothing was written (edit {TEMPLATES} to settle the repeated ID)",
            index + 1
        ));
    }
    let backed_up = commit(dir, TEMPLATES, &before, &after.items)?;
    io.say(&format!("Entry {} removed.", index + 1));
    done(io, TEMPLATES, backed_up);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Something done when a prompt containing the text is asked.
    type Hook = Option<(&'static str, Box<dyn FnMut()>)>;

    /// Answers given in order; `hook` runs when a prompt containing its text is asked.
    struct Scripted {
        answers: VecDeque<&'static str>,
        said: Vec<String>,
        asked: Vec<String>,
        hook: Hook,
    }

    impl Scripted {
        fn new(answers: &[&'static str]) -> Self {
            Self {
                answers: answers.iter().copied().collect(),
                said: Vec::new(),
                asked: Vec::new(),
                hook: None,
            }
        }
        fn text(&self) -> String {
            self.said.join("\n")
        }
    }

    impl SetupIo for Scripted {
        fn ask(&mut self, prompt: &str) -> std::io::Result<String> {
            self.asked.push(prompt.to_owned());
            if let Some((at, hook)) = &mut self.hook {
                if prompt.contains(*at) {
                    hook();
                }
            }
            self.answers
                .pop_front()
                .map(str::to_owned)
                .ok_or_else(|| std::io::ErrorKind::UnexpectedEof.into())
        }
        fn ask_hidden(&mut self, prompt: &str) -> std::io::Result<String> {
            self.ask(prompt)
        }
        fn say(&mut self, line: &str) {
            self.said.push(line.to_owned());
        }
    }

    fn inbox(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("guided-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        // As init leaves them.
        std::fs::write(dir.join(RULES), b"[]\n").unwrap();
        std::fs::write(dir.join(FACTS), b"[]\n").unwrap();
        dir
    }

    fn pairing(id: &str, user: &str, state: &'static str) -> PairingRecord {
        PairingRecord {
            pairing_id: id.into(),
            name: None,
            user_id: user.into(),
            state,
            reason: None,
        }
    }

    fn two_peers(_: &Path) -> Result<Vec<PairingRecord>, Failure> {
        Ok(vec![
            pairing("pairing-0002", "@carol:relay.example", "active"),
            pairing("pairing-0001", "@bob:relay.example", "active"),
            pairing("pairing-0003", "@dan:relay.example", "revoked"),
        ])
    }

    fn fact_json(id: &str, project: &str, answers: &[&str], reviewed: bool) -> Value {
        serde_json::json!({
            "id": id, "project": project, "answers": answers,
            "statement": format!("synthetic statement {id}"),
            "provenance": {"source": format!("label-{id}"), "recordedAt": "2026-01-02T00:00:00Z"},
            "reviewed": reviewed,
        })
    }

    fn write(dir: &Path, name: &str, value: &Value) -> Vec<u8> {
        let bytes = serde_json::to_vec(value).unwrap();
        std::fs::write(dir.join(name), &bytes).unwrap();
        bytes
    }

    fn read(dir: &Path, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(dir.join(name)).unwrap()).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A needs-approval rule, written for the peer chosen by number (revoked ones are not
    /// offered), with the old file's exact bytes kept as rules.json.bak, both 0600.
    #[test]
    fn rule_add_writes_one_rule_and_keeps_the_old_file() {
        let dir = inbox("rule-add");
        let old = b"[\n\n]\n".to_vec();
        std::fs::write(dir.join(RULES), &old).unwrap();
        let mut io = Scripted::new(&["1", "1", "garden", "", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert!(!io.text().contains("@dan"), "a revoked pairing was offered");
        let rules = read(&dir, RULES);
        assert_eq!(
            rules,
            serde_json::json!([{"peer": "pairing-0001", "requestType": "fact.lookup",
                "project": "garden", "decision": "needs-approval", "requireReviewed": false}])
        );
        check_rules(rules.as_array().unwrap()).unwrap();
        assert_eq!(std::fs::read(dir.join("rules.json.bak")).unwrap(), old);
        assert_eq!(mode(&dir.join(RULES)), 0o600);
        assert_eq!(mode(&dir.join("rules.json.bak")), 0o600);
        assert!(io.text().contains(RESTART));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `auto` shows the exact disclosure (facts by number and label, never their text),
    /// needs its own consent, and requireReviewed is on unless unchecked facts are asked
    /// for separately. Declined, it is written as needs-approval only when asked to be.
    #[test]
    fn auto_has_its_own_consent() {
        let dir = inbox("auto");
        write(&dir, RULES, &serde_json::json!([]));
        write(
            &dir,
            FACTS,
            &serde_json::json!([
                fact_json("a", "garden", &["fact.lookup"], true),
                fact_json("b", "garden", &["fact.lookup"], false),
                fact_json("c", "other", &["fact.lookup"], true),
            ]),
        );
        // Consent given: auto, checked facts only.
        let mut io = Scripted::new(&["1", "1", "garden", "2", "n", "y", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        let text = io.text();
        assert!(
            text.contains("Answered automatically today, from:"),
            "{text}"
        );
        assert!(text.contains("fact 1: project \"garden\""), "{text}");
        assert!(
            text.contains("In scope, but not answered automatically"),
            "{text}"
        );
        assert!(text.contains("fact 2: project \"garden\""), "{text}");
        assert!(
            !text.contains("fact 3:"),
            "another project's fact was listed: {text}"
        );
        assert!(
            !text.contains("synthetic statement"),
            "a statement was shown: {text}"
        );
        assert!(text.contains("once marked checked"), "{text}");
        assert_eq!(read(&dir, RULES)[0]["decision"], "auto");
        assert_eq!(read(&dir, RULES)[0]["requireReviewed"], true);

        // Unchecked facts asked for: both are eligible, and the future line says so.
        let mut io = Scripted::new(&["2", "1", "garden", "2", "y", "y", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert!(io.text().contains("checked or not"), "{}", io.text());
        assert_eq!(read(&dir, RULES)[1]["requireReviewed"], false);

        // Consent declined, then needs-approval declined: nothing written.
        let before = std::fs::read(dir.join(RULES)).unwrap();
        let mut io = Scripted::new(&["1", "2", "garden", "2", "n", "n", "n"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), before);
        // Declined, then needs-approval accepted.
        let mut io = Scripted::new(&["1", "2", "garden", "2", "n", "n", "y", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert_eq!(read(&dir, RULES)[2]["decision"], "needs-approval");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A rule for the same peer, type and project is replaced only when the owner says so,
    /// and only that entry changes.
    #[test]
    fn a_duplicate_is_replaced_only_on_yes() {
        let dir = inbox("duplicate");
        let first = serde_json::json!({"peer": "pairing-0001", "requestType": "fact.lookup",
            "project": "garden", "decision": "refuse"});
        let second = serde_json::json!({"peer": "pairing-0002", "requestType": "fact.lookup",
            "project": "garden", "decision": "refuse"});
        write(&dir, RULES, &serde_json::json!([first, second]));
        let mut io = Scripted::new(&["1", "1", "garden", "", "n"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert_eq!(read(&dir, RULES), serde_json::json!([first, second]));
        let mut io = Scripted::new(&["1", "1", "garden", "", "y", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        let rules = read(&dir, RULES);
        assert_eq!(rules[0]["decision"], "needs-approval");
        assert_eq!(rules[1], second);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Consent covers every input of what was shown: the file changed, the other file
    /// changed, or the pairings changed while a question was open, and nothing is written.
    #[test]
    fn a_changed_input_while_asking_writes_nothing() {
        for changed in [RULES, FACTS, "pairings"] {
            let dir = inbox(&format!("stale-{}", changed.replace('.', "-")));
            let rules = write(&dir, RULES, &serde_json::json!([]));
            write(&dir, FACTS, &serde_json::json!([]));
            let calls = Cell::new(0);
            let pairings = |d: &Path| {
                calls.set(calls.get() + 1);
                let mut list = two_peers(d)?;
                if changed == "pairings" && calls.get() > 1 {
                    list[0].state = "suspended";
                }
                Ok(list)
            };
            let mut io = Scripted::new(&["1", "1", "garden", "", "y"]);
            if changed != "pairings" {
                let path = dir.join(changed);
                io.hook = Some((
                    "Write this rule?",
                    Box::new(move || std::fs::write(&path, b"[ ]").unwrap()),
                ));
            }
            let Failure(why, ..) = rule_add(&dir, &mut io, &pairings).unwrap_err();
            assert!(
                why.contains("changed while you were answering"),
                "{changed}: {why}"
            );
            if changed != RULES {
                assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), rules, "{changed}");
            }
            assert!(!dir.join("rules.json.bak").exists(), "{changed}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// A file is never fixed: not JSON, a repeated key, not a list, a link, or not a file
    /// run accepts are each refused with nothing written, and the reason quotes no content.
    #[test]
    fn a_file_run_would_not_read_is_refused() {
        let cases: [(&str, &[u8], &str); 4] = [
            ("broken", b"[{\"peer\": \"secret-ish\" oops}]", "not valid JSON"),
            (
                "repeated",
                b"[{\"peer\":\"a\",\"peer\":\"b\",\"requestType\":\"fact.lookup\",\"project\":\"p\",\"decision\":\"refuse\"}]",
                REPEATED_KEY,
            ),
            ("object", b"{}", "not a list"),
            ("unknown", b"[{\"peer\":\"a\",\"requestType\":\"fact.lookup\",\"project\":\"p\",\"decision\":\"refuse\",\"x\":1}]", "rule 1 is malformed"),
        ];
        for (name, bytes, reason) in cases {
            let dir = inbox(&format!("refused-{name}"));
            std::fs::write(dir.join(RULES), bytes).unwrap();
            let mut io = Scripted::new(&[]);
            let Failure(why, ..) = rule_add(&dir, &mut io, &two_peers).unwrap_err();
            assert!(why.contains(reason), "{name}: {why}");
            assert!(!why.contains("secret-ish"), "{name}: {why}");
            assert!(io.asked.is_empty(), "{name}: a question was asked");
            assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), bytes, "{name}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let dir = inbox("refused-link");
        std::fs::write(dir.join("elsewhere.json"), b"[]").unwrap();
        std::fs::remove_file(dir.join(RULES)).unwrap();
        std::os::unix::fs::symlink("elsewhere.json", dir.join(RULES)).unwrap();
        // The store directory's own check refuses a link in the inbox before anything is
        // read; read_snapshot's no-follow open is the second line.
        let Failure(why, ..) = rule_add(&dir, &mut Scripted::new(&[]), &two_peers).unwrap_err();
        assert!(why.contains("not a plain file"), "{why}");
        assert!(
            matches!(read_snapshot(&dir, RULES), Err(Failure(why, ..)) if why.contains("is a link"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While run (or any command) holds the inbox's lock, nothing is asked or written.
    #[test]
    fn a_running_inbox_is_refused() {
        let dir = inbox("busy");
        write(&dir, RULES, &serde_json::json!([]));
        let held = Claimed::new(&dir, false).unwrap();
        let mut io = Scripted::new(&[]);
        let Failure(why, _, code) = rule_add(&dir, &mut io, &two_peers).unwrap_err();
        assert!(why.contains("run is using this inbox"), "{why}");
        assert_eq!(code, "store-in-use");
        let Failure(why, ..) = fact_add(&dir, &mut io, &two_peers).unwrap_err();
        assert!(why.contains("run is using this inbox"), "{why}");
        assert!(io.asked.is_empty());
        drop(held);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A fact is written with a fresh local ID, unchecked unless the owner says otherwise,
    /// with the source's date; entries run rejects (an unknown field) are kept exactly as
    /// they were read.
    #[test]
    fn fact_add_keeps_every_entry_and_asks_about_checking() {
        let dir = inbox("fact-add");
        let mut odd = fact_json("fact-1", "garden", &["fact.lookup"], true);
        odd["futureField"] = serde_json::json!({"kept": [1, 2.5, "x"]});
        let kept = fact_json("fact-2", "garden", &["fact.lookup"], true);
        write(&dir, FACTS, &serde_json::json!([odd, kept]));
        write(&dir, RULES, &serde_json::json!([]));
        let mut io = Scripted::new(&[
            "garden",
            "The synthetic gate code is 1234",
            "1, 3",
            "synthetic-notebook",
            "2026-03-01",
            "",
            "gate, entry code",
            "y",
        ]);
        fact_add(&dir, &mut io, &two_peers).unwrap();
        let facts = read(&dir, FACTS);
        assert_eq!(facts[0], odd);
        assert_eq!(facts[1], kept);
        let added = &facts[2];
        assert_eq!(added["id"], "fact-3");
        assert_eq!(added["reviewed"], false);
        assert_eq!(
            added["answers"],
            serde_json::json!(["fact.lookup", "activity.query"])
        );
        assert_eq!(added["provenance"]["recordedAt"], "2026-03-01T00:00:00Z");
        assert_eq!(added["synonyms"], serde_json::json!(["gate", "entry code"]));
        let text = io.text();
        assert!(text.contains("most permissive rule"), "{text}");
        assert!(text.contains("the time 2026-03-01T00:00:00Z"), "{text}");
        assert!(text.contains("No rule reaches it yet"), "{text}");
        let after = classify_facts(facts.as_array().unwrap().clone());
        assert_eq!(after.rejected.len(), 1);
        assert_eq!(after.accepted.len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A new fact an existing auto rule would answer is named, and needs its own yes: also
    /// under an auto rule without requireReviewed, for an unchecked fact.
    #[test]
    fn a_fact_an_auto_rule_would_answer_needs_its_own_yes() {
        let dir = inbox("fact-auto");
        write(&dir, FACTS, &serde_json::json!([]));
        write(
            &dir,
            RULES,
            &serde_json::json!([
                {"peer": "pairing-0001", "requestType": "fact.lookup", "project": "garden",
                 "decision": "auto", "requireReviewed": false},
                {"peer": "pairing-0002", "requestType": "fact.lookup", "project": "garden",
                 "decision": "auto", "requireReviewed": true},
            ]),
        );
        let answers = [
            "garden",
            "Synthetic fact",
            "1",
            "label",
            "2026-03-01",
            "n",
            "",
        ];
        // Declined: nothing written.
        let mut script = answers.to_vec();
        script.push("n");
        let mut io = Scripted::new(&script);
        fact_add(&dir, &mut io, &two_peers).unwrap();
        let text = io.text();
        assert!(
            text.contains("answered to @bob:relay.example (pairing pairing-0001) without you"),
            "{text}"
        );
        assert!(
            !text.contains("@carol:relay.example (pairing pairing-0002) without you"),
            "an unchecked fact was named for a checked-only rule: {text}"
        );
        assert_eq!(read(&dir, FACTS), serde_json::json!([]));
        // Accepted, then written.
        let mut script = answers.to_vec();
        script.extend(["y", "y"]);
        fact_add(&dir, &mut Scripted::new(&script), &two_peers).unwrap();
        assert_eq!(read(&dir, FACTS).as_array().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The facts listing gives metadata only; a statement appears only in the one-entry
    /// remove confirmation. Removing an entry that would make a rejected one (a repeated
    /// ID) accepted is refused.
    #[test]
    fn listing_and_removing_facts() {
        let dir = inbox("facts-list");
        let a = fact_json("same", "garden", &["fact.lookup"], true);
        let b = fact_json("same", "garden", &["billing.question"], true);
        let c = fact_json("other", "garden", &["fact.lookup"], false);
        write(&dir, FACTS, &serde_json::json!([a, b, c]));
        let lines = list_facts(&dir).unwrap().join("\n");
        assert!(!lines.contains("synthetic statement"), "{lines}");
        assert!(
            lines.contains("entry 2: rejected by run: duplicate fact id"),
            "{lines}"
        );
        assert!(lines.contains("fact 3: project \"garden\""), "{lines}");
        // v0.2.1: the source's day, as `dated`; the full time only in machine output.
        assert!(
            lines.contains(
                "fact 3: project \"garden\", answers fact.lookup, source \"label-other\", dated 2026-01-02, not checked"
            ),
            "{lines}"
        );
        assert!(
            !lines.contains("recorded") && !lines.contains("T00:00:00Z"),
            "{lines}"
        );

        let Failure(why, ..) = fact_remove(&dir, "1", &mut Scripted::new(&["y"])).unwrap_err();
        assert!(
            why.contains("would change which other facts run accepts"),
            "{why}"
        );
        let mut io = Scripted::new(&["y"]);
        fact_remove(&dir, "3", &mut io).unwrap();
        assert!(
            io.text().contains("The fact: synthetic statement other"),
            "{}",
            io.text()
        );
        assert_eq!(read(&dir, FACTS), serde_json::json!([a, b]));
        let Failure(why, ..) = fact_remove(&dir, "9", &mut Scripted::new(&[])).unwrap_err();
        assert!(why.contains("from 1 to 2"), "{why}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// If the backup cannot be written, the file is left as it was. A staging file an
    /// interrupted change left is removed; a link of that name is not followed.
    #[test]
    fn a_failed_backup_writes_nothing_and_leftovers_are_cleared() {
        let dir = inbox("backup");
        let before = write(
            &dir,
            RULES,
            &serde_json::json!([{"peer": "pairing-0001", "requestType": "fact.lookup",
                "project": "garden", "decision": "refuse"}]),
        );
        std::fs::create_dir(dir.join("rules.json.bak")).unwrap();
        let Failure(why, ..) =
            rule_remove(&dir, "1", &mut Scripted::new(&["y"]), &two_peers).unwrap_err();
        assert!(why.contains("the backup was not made"), "{why}");
        assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), before);
        std::fs::remove_dir(dir.join("rules.json.bak")).unwrap();

        // A link at a staging name: the inbox is refused as a whole, nothing followed.
        std::fs::write(dir.join("target.txt"), b"keep").unwrap();
        let link = dir.join(staging_name(FACTS));
        std::os::unix::fs::symlink("target.txt", &link).unwrap();
        let Failure(why, ..) =
            rule_remove(&dir, "1", &mut Scripted::new(&["y"]), &two_peers).unwrap_err();
        assert!(why.contains("not a plain file"), "{why}");
        assert_eq!(std::fs::read(dir.join("target.txt")).unwrap(), b"keep");
        assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), before);
        std::fs::remove_file(&link).unwrap();

        let leftover = dir.join(staging_name(RULES));
        std::fs::write(&leftover, b"partial").unwrap();
        rule_remove(&dir, "1", &mut Scripted::new(&["y"]), &two_peers).unwrap();
        assert!(!leftover.exists());
        assert_eq!(read(&dir, RULES), serde_json::json!([]));
        assert_eq!(std::fs::read(dir.join("rules.json.bak")).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An answer that is refused is asked again with its reason; the end of input writes
    /// nothing.
    #[test]
    fn answers_are_checked_and_the_end_of_input_writes_nothing() {
        let dir = inbox("answers");
        write(&dir, RULES, &serde_json::json!([]));
        let mut io = Scripted::new(&["0", "x", "1", "1", "", "1", ""]);
        let Failure(why, ..) = rule_add(&dir, &mut io, &two_peers).unwrap_err();
        assert!(why.contains("no answer"), "{why}");
        let text = io.text();
        assert!(text.contains("Answer with a number from 1 to 2."), "{text}");
        assert!(text.contains("a project name is needed."), "{text}");
        assert_eq!(read(&dir, RULES), serde_json::json!([]));
        assert!(parse_date("2026-02-30").is_none());
        assert!(parse_date("2026-2-3").is_none());
        assert!(parse_date("2026-02-28").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// run needs both files to start: an add refuses when the other one is missing,
    /// before asking anything. The file being written may be missing: it is made, with
    /// no backup.
    #[test]
    fn a_missing_companion_is_refused_and_a_missing_target_is_made() {
        let dir = inbox("companion");
        std::fs::remove_file(dir.join(FACTS)).unwrap();
        let mut io = Scripted::new(&[]);
        let Failure(why, ..) = rule_add(&dir, &mut io, &two_peers).unwrap_err();
        assert!(why.contains("facts.json is missing"), "{why}");
        assert!(io.asked.is_empty());
        assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), b"[]\n");

        std::fs::write(dir.join(FACTS), b"[]").unwrap();
        std::fs::remove_file(dir.join(RULES)).unwrap();
        let Failure(why, ..) = fact_add(&dir, &mut Scripted::new(&[]), &two_peers).unwrap_err();
        assert!(why.contains("rules.json is missing"), "{why}");
        assert!(!dir.join(RULES).exists());

        let mut io = Scripted::new(&["1", "1", "garden", "", "y"]);
        rule_add(&dir, &mut io, &two_peers).unwrap();
        assert_eq!(read(&dir, RULES).as_array().unwrap().len(), 1);
        assert!(!dir.join("rules.json.bak").exists());
        assert!(!io.text().contains(".bak"), "{}", io.text());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A result longer than the commands can read again is not written: both files stay
    /// byte for byte.
    #[test]
    fn an_oversized_result_writes_nothing() {
        let dir = inbox("oversized");
        let rules: Vec<Value> = (0..20)
            .map(|n| {
                serde_json::json!({"peer": "pairing-0001", "requestType": "fact.lookup",
                    "project": format!("p{n}"), "decision": "refuse"})
            })
            .collect();
        let compact = serde_json::to_vec(&rules).unwrap();
        let pretty = serde_json::to_vec_pretty(&rules[1..]).unwrap();
        assert!(
            pretty.len() > compact.len(),
            "the case does not reach the bound"
        );
        std::fs::write(dir.join(RULES), &compact).unwrap();
        std::fs::write(dir.join("rules.json.bak"), b"earlier").unwrap();
        // Read fits; the pretty-printed result of removing one rule does not.
        LIMIT.with(|l| l.set(compact.len() as u64));
        let result = rule_remove(&dir, "1", &mut Scripted::new(&["y"]), &two_peers);
        LIMIT.with(|l| l.set(MAX_FILE));
        let Failure(why, ..) = result.unwrap_err();
        assert!(why.contains("would be longer than"), "{why}");
        assert_eq!(std::fs::read(dir.join(RULES)).unwrap(), compact);
        assert_eq!(
            std::fs::read(dir.join("rules.json.bak")).unwrap(),
            b"earlier"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The listings read the checked store under its lock: not while run runs.
    #[test]
    fn listings_wait_for_run_to_stop() {
        let dir = inbox("list-busy");
        let held = Claimed::new(&dir, false).unwrap();
        let Failure(why, ..) = list_rules(&dir, &two_peers).unwrap_err();
        assert!(why.contains("run is using this inbox"), "{why}");
        let Failure(why, ..) = list_facts(&dir).unwrap_err();
        assert!(why.contains("run is using this inbox"), "{why}");
        drop(held);
        assert_eq!(
            list_rules(&dir, &two_peers).unwrap()[0],
            "rules.json: 0 rules"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A template written by answering: its record is exactly what run's loader accepts,
    /// the question is shown as the peer reads it with an example of each input, with the
    /// T3 line; templates.json may be missing (run treats it as empty), and is made.
    #[test]
    fn template_add_writes_what_run_loads() {
        let dir = inbox("template-add");
        let mut io = Scripted::new(&[
            "order-due",
            "1",
            "garden",
            "When is order {order_ref} due, counting from {day}, for {count} boxes in {size}?",
            "4",
            "12",
            "2",
            "3",
            "0",
            "x",
            "5",
            "1",
            "1",
            "50",
            "1",
            "small, large",
            "",
            "y",
        ]);
        template_add(&dir, &mut io).unwrap();
        let text = io.text();
        assert!(
            text.contains("The peer reads, for example: When is order REF-0042 due, counting from 2026-03-01, for 1 boxes in small?"),
            "{text}"
        );
        assert!(
            text.contains("can still carry something sensitive"),
            "{text}"
        );
        assert!(text.contains("sends nothing and grants nothing"), "{text}");
        assert!(text.contains("Answer with two whole numbers"), "{text}");
        let written = read(&dir, TEMPLATES);
        assert_eq!(
            written,
            serde_json::json!([{
                "id": "order-due", "type": "fact.lookup", "project": "garden",
                "text": "When is order {order_ref} due, counting from {day}, for {count} boxes in {size}?",
                "inputs": {
                    "order_ref": {"kind": "reference", "maxLength": 12},
                    "day": {"kind": "date"},
                    "count": {"kind": "integer", "min": 1, "max": 50},
                    "size": {"kind": "choice", "values": ["small", "large"]},
                },
                "validMinutes": 60,
            }])
        );
        let (loaded, rejected) = crate::requester::Templates::load(&written);
        assert_eq!((loaded.len(), rejected.len()), (1, 0));
        assert!(!dir.join("templates.json.bak").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A question that breaks T2 or T4 is asked again with the reason.
    #[test]
    fn a_question_is_checked_as_the_loader_checks_it() {
        for (text, reason) in [
            ("Due {a} or {a}?", "each placeholder is named once"),
            ("Due {bad name}?", "a placeholder's name is letters"),
            ("Due } now?", "a } has no { before it"),
            ("Due { now?", "a { has no } after it"),
        ] {
            assert!(
                placeholders(text).unwrap_err().starts_with(reason),
                "{text}"
            );
        }
        let long = "x".repeat(4000 - 64 + 1) + "{a}";
        assert!(placeholders(&long).unwrap_err().contains("4000"));
        assert_eq!(
            placeholders("No inputs at all.").unwrap(),
            Vec::<String>::new()
        );
    }

    /// A template with the same ID is replaced only on yes; entries run rejects are kept,
    /// and a change while asking writes nothing.
    #[test]
    fn a_template_id_is_replaced_only_on_yes() {
        let dir = inbox("template-dup");
        let record = |id: &str, text: &str| {
            serde_json::json!({"id": id, "type": "fact.lookup", "project": "garden",
                "text": text, "inputs": {}, "validMinutes": 30})
        };
        let rejected = serde_json::json!({"id": "broken", "unknown": true});
        let first = record("same", "First question?");
        write(&dir, TEMPLATES, &serde_json::json!([first, rejected]));
        let answers = ["same", "y", "2", "garden", "Second question?", "", "y"];
        let mut io = Scripted::new(&["same", "n"]);
        template_add(&dir, &mut io).unwrap();
        assert!(
            io.text().contains("Its question: First question?"),
            "{}",
            io.text()
        );
        assert_eq!(read(&dir, TEMPLATES), serde_json::json!([first, rejected]));

        let path = dir.join(TEMPLATES);
        let mut io = Scripted::new(&answers);
        io.hook = Some((
            "Write this template?",
            Box::new(move || std::fs::write(&path, b"[]").unwrap()),
        ));
        let Failure(why, ..) = template_add(&dir, &mut io).unwrap_err();
        assert!(why.contains("changed while you were answering"), "{why}");

        write(&dir, TEMPLATES, &serde_json::json!([first, rejected]));
        template_add(&dir, &mut Scripted::new(&answers)).unwrap();
        let after = read(&dir, TEMPLATES);
        assert_eq!(after[0]["text"], "Second question?");
        assert_eq!(after[0]["type"], "billing.question");
        assert_eq!(after[1], rejected);
        let lines = list_templates(&dir).unwrap().join("\n");
        assert!(
            lines.contains(
                "template 1: same, billing.question about project \"garden\": Second question?"
            ),
            "{lines}"
        );
        assert!(lines.contains("entry 2: rejected by run:"), "{lines}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Removing a template that would make a repeated ID accepted is refused.
    #[test]
    fn template_remove_keeps_what_run_accepts() {
        let dir = inbox("template-remove");
        let record = |text: &str| {
            serde_json::json!({"id": "same", "type": "fact.lookup", "project": "garden",
                "text": text, "inputs": {}, "validMinutes": 30})
        };
        let (a, b) = (record("A?"), record("B?"));
        write(&dir, TEMPLATES, &serde_json::json!([a, b]));
        let Failure(why, ..) = template_remove(&dir, "1", &mut Scripted::new(&["y"])).unwrap_err();
        assert!(why.contains("would change which other templates"), "{why}");
        template_remove(&dir, "2", &mut Scripted::new(&["y"])).unwrap();
        assert_eq!(read(&dir, TEMPLATES), serde_json::json!([a]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// An add never repairs an entry run rejects: an ID held only by a malformed record is
    /// refused with nothing written (the file and its backup byte for byte); where a
    /// rejected record precedes an accepted one with the same ID, only the accepted one is
    /// replaced, and the rejected one stays where and as it was.
    #[test]
    fn template_add_never_repairs_a_rejected_entry() {
        let dir = inbox("template-rejected");
        let malformed = serde_json::json!({"id": "same", "type": "fact.lookup", "project": "garden",
            "text": "Old?", "inputs": {}});
        let bytes = write(&dir, TEMPLATES, &serde_json::json!([malformed]));
        std::fs::write(dir.join("templates.json.bak"), b"earlier").unwrap();
        let mut io = Scripted::new(&["same", "1", "garden", "New?", "", "y"]);
        let Failure(why, ..) = template_add(&dir, &mut io).unwrap_err();
        assert!(
            why.contains("held by an entry run rejects: entry 1"),
            "{why}"
        );
        assert_eq!(io.asked.len(), 1, "asked past the ID: {:?}", io.asked);
        assert_eq!(std::fs::read(dir.join(TEMPLATES)).unwrap(), bytes);
        assert_eq!(
            std::fs::read(dir.join("templates.json.bak")).unwrap(),
            b"earlier"
        );

        let accepted = serde_json::json!({"id": "same", "type": "fact.lookup", "project": "garden",
            "text": "Accepted?", "inputs": {}, "validMinutes": 30});
        write(&dir, TEMPLATES, &serde_json::json!([malformed, accepted]));
        let mut io = Scripted::new(&["same", "y", "1", "garden", "Newer?", "", "y"]);
        template_add(&dir, &mut io).unwrap();
        let text = io.text();
        assert!(
            text.contains(
                "Template 2: same, fact.lookup about project \"garden\", valid 30 minutes."
            ),
            "{text}"
        );
        let after = read(&dir, TEMPLATES);
        assert_eq!(after[0], malformed);
        assert_eq!(after[1]["text"], "Newer?");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// remove shows the entry's scope (or a rejected entry's reason, not its record), and
    /// writes nothing if the file changed before the confirmation.
    #[test]
    fn template_remove_shows_the_entry_and_checks_again() {
        let dir = inbox("template-remove-stale");
        let a = serde_json::json!({"id": "a", "type": "billing.question", "project": "garden",
            "text": "Owed for {order}?", "inputs": {"order": {"kind": "reference", "maxLength": 8}},
            "validMinutes": 15});
        let broken = serde_json::json!({"id": "b", "secretish": "do not echo"});
        write(&dir, TEMPLATES, &serde_json::json!([a, broken]));
        let path = dir.join(TEMPLATES);
        let mut io = Scripted::new(&["y"]);
        io.hook = Some((
            "Remove entry",
            Box::new(move || std::fs::write(&path, b"[]").unwrap()),
        ));
        let Failure(why, ..) = template_remove(&dir, "1", &mut io).unwrap_err();
        assert!(why.contains("changed while you were answering"), "{why}");
        let text = io.text();
        assert!(
            text.contains(
                "Template 1: a, billing.question about project \"garden\", valid 15 minutes."
            ),
            "{text}"
        );
        assert!(text.contains("<order>: 1 to 8 characters"), "{text}");
        assert_eq!(std::fs::read(dir.join(TEMPLATES)).unwrap(), b"[]");

        write(&dir, TEMPLATES, &serde_json::json!([a, broken]));
        let mut io = Scripted::new(&["y"]);
        template_remove(&dir, "2", &mut io).unwrap();
        assert!(
            io.text()
                .contains("Entry 2 is one run rejects: it has missing or unexpected fields."),
            "{}",
            io.text()
        );
        assert!(!io.text().contains("do not echo"), "{}", io.text());
        assert_eq!(read(&dir, TEMPLATES), serde_json::json!([a]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
