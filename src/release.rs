//! Holding a composed reply for the owner, approval bound to the exact reply, and the
//! release gate (spec 8.4 to 8.6). Independent of the transport: the gate's result is
//! "send this snapshot", "send the uniform refusal", "keep holding" or "send nothing".
//!
//! The gate reads current state every time it is asked. It never reads fact content:
//! only the recorded fact IDs and their current scope metadata (G3a).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::{
    envelope::{AIP_VERSION, REPLY_EXT},
    inbox::{Decision, FactScopes, Outcome, ReleaseItem, Rules},
};

/// The whole alert (8.6). It is the same for every held reply and names nothing: no
/// text, peer, project, request type or identifier.
pub fn alert() -> Value {
    json!({ "aip": AIP_VERSION, "kind": "alert", "text": "An item is waiting for your review." })
}

/// Where an alert goes. For the pilot this is a local surface only; anything that leaves
/// the machine would see exactly the bytes of [`alert`].
pub trait AlertSurface {
    fn notify(&mut self, alert: &[u8]);
}

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("the reply cannot be put into canonical form: {0}")]
    Canonical(String),
    #[error("no held reply for this request")]
    NotHeld,
}

/// A2: SHA-256 over the reply `task` in RFC 8785 canonical form, as lower-case hex.
pub fn reply_digest(task: &Value) -> Result<String, ReleaseError> {
    let canonical = serde_json_canonicalizer::to_vec(task)
        .map_err(|e| ReleaseError::Canonical(e.to_string()))?;
    Ok(Sha256::digest(&canonical)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnerDecision {
    Approved,
    Declined,
}

/// A2. Local only: it never leaves the machine and nothing on the wire claims it (A4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalRecord {
    pub request_id: String,
    /// The local pairing ID.
    pub peer: String,
    pub request_type: String,
    pub project: String,
    pub decision: OwnerDecision,
    pub reply_sha256: String,
    #[serde(with = "time::serde::rfc3339")]
    pub decided_at: OffsetDateTime,
}

/// The one result of the gate (8.5).
#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// G1, G2: destroy the item and send nothing, not even a refusal.
    Discard,
    /// G3, G3a, G4, G5: destroy the item and send the uniform refusal.
    Refuse,
    /// G6, G7: keep the item for the owner; send nothing.
    Hold,
    /// G8: send exactly this snapshot.
    Send(Value),
}

/// What the gate needs to know about the world at this moment.
pub struct Now<'a, R: Rules, F: FactScopes> {
    pub time: OffsetDateTime,
    /// G1: the pairing is active and its session binding holds.
    pub pairing_active: bool,
    pub rules: &'a R,
    pub facts: &'a F,
}

/// 8.5, G1 to G9, in order, on current state. `record` is the owner's decision for this
/// request, if any.
pub fn gate<R: Rules, F: FactScopes>(
    item: &ReleaseItem,
    record: Option<&ApprovalRecord>,
    now: &Now<'_, R, F>,
) -> Gate {
    // G1, G2.
    if !now.pairing_active || now.time >= item.expires_at {
        return Gate::Discard;
    }
    // G3: the snapshot answers this request and stays inside its project.
    let reply = &item.snapshot["metadata"][REPLY_EXT];
    if reply["inReplyTo"] != item.request_id.as_str() {
        return Gate::Refuse;
    }
    let artifacts = item
        .snapshot
        .get("artifacts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut statements = 0;
    for artifact in &artifacts {
        statements += artifact["parts"].as_array().map_or(0, Vec::len);
        let Some(provenance) = artifact["metadata"][REPLY_EXT]["provenance"].as_array() else {
            return Gate::Refuse;
        };
        if provenance
            .iter()
            .any(|p| p["project"] != item.project.as_str())
        {
            return Gate::Refuse;
        }
    }
    // G3a, fact list: complete and non-empty for an answer, empty for "no facts".
    let listed_as_expected = match item.outcome {
        Outcome::Answer => !item.fact_ids.is_empty() && item.fact_ids.len() == statements,
        Outcome::NoFacts => item.fact_ids.is_empty() && artifacts.is_empty(),
    };
    let outcome_matches = reply["outcome"]
        == if item.outcome == Outcome::Answer {
            "answer"
        } else {
            "no-facts"
        };
    if !(listed_as_expected && outcome_matches) {
        return Gate::Refuse;
    }
    // G3a, eligibility: every used fact still exists and is still in scope. Metadata only.
    let mut all_reviewed = true;
    for id in &item.fact_ids {
        match now.facts.scope(id) {
            Some(scope)
                if scope.project == item.project && scope.answers.contains(&item.request_type) =>
            {
                all_reviewed &= scope.reviewed;
            }
            _ => return Gate::Refuse,
        }
    }
    // G4, G9: the effective decision, recomputed from the current rule and review state.
    let Some(rule) = now
        .rules
        .lookup(&item.pairing_id, &item.request_type, &item.project)
    else {
        return Gate::Refuse;
    };
    let effective = match rule.decision {
        Decision::Refuse => return Gate::Refuse,
        Decision::Auto if !(rule.require_reviewed && !all_reviewed) => Decision::Auto,
        _ => Decision::NeedsApproval,
    };
    // G5: the owner declined this item.
    let concerns_this_request = |r: &ApprovalRecord| {
        r.request_id == item.request_id
            && r.peer == item.pairing_id
            && r.request_type == item.request_type
            && r.project == item.project
    };
    if record.is_some_and(|r| r.decision == OwnerDecision::Declined && concerns_this_request(r)) {
        return Gate::Refuse;
    }
    if effective == Decision::Auto {
        return Gate::Send(item.snapshot.clone());
    }
    // G6 to G8: approval must be for exactly this request and exactly this snapshot.
    let Ok(current) = reply_digest(&item.snapshot) else {
        return Gate::Hold;
    };
    match record {
        Some(r)
            if r.decision == OwnerDecision::Approved
                && concerns_this_request(r)
                && r.reply_sha256 == current =>
        {
            Gate::Send(item.snapshot.clone())
        }
        _ => Gate::Hold,
    }
}

/// What the owner is shown (A1): the complete reply that would be sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub request_id: String,
    pub request_type: String,
    pub project: String,
    pub statements: Vec<String>,
    pub provenance: Vec<Value>,
    /// The exact `task` that would be sent.
    pub snapshot: Value,
}

/// The owner's local desk: replies waiting for a decision, and the decisions. It is the
/// only place a held reply and an approval record live. Everything here is local.
#[derive(Default)]
pub struct Desk {
    held: BTreeMap<String, ReleaseItem>,
    records: BTreeMap<String, ApprovalRecord>,
}

impl Desk {
    /// Keeps a composed reply and raises the generic alert. Called for a reply the gate
    /// answered with `Hold`. No alert is ever raised for anything else.
    pub fn hold(&mut self, item: ReleaseItem, alerts: &mut dyn AlertSurface) {
        self.held.insert(item.request_id.clone(), item);
        alerts.notify(alert().to_string().as_bytes());
    }

    pub fn held(&self) -> impl Iterator<Item = &ReleaseItem> {
        self.held.values()
    }

    /// A1: the complete reply, text and provenance.
    pub fn review(&self, request_id: &str) -> Result<Review, ReleaseError> {
        let item = self.held.get(request_id).ok_or(ReleaseError::NotHeld)?;
        let artifact = &item.snapshot["artifacts"][0];
        let texts = artifact["parts"].as_array().cloned().unwrap_or_default();
        Ok(Review {
            request_id: item.request_id.clone(),
            request_type: item.request_type.clone(),
            project: item.project.clone(),
            statements: texts
                .iter()
                .filter_map(|p| p["text"].as_str().map(str::to_owned))
                .collect(),
            provenance: artifact["metadata"][REPLY_EXT]["provenance"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            snapshot: item.snapshot.clone(),
        })
    }

    /// A2: the owner approves what [`Desk::review`] shows now. The record binds to that
    /// exact snapshot by its digest.
    pub fn approve(
        &mut self,
        request_id: &str,
        at: OffsetDateTime,
    ) -> Result<&ApprovalRecord, ReleaseError> {
        self.decide(request_id, OwnerDecision::Approved, at)
    }

    /// A5.
    pub fn decline(
        &mut self,
        request_id: &str,
        at: OffsetDateTime,
    ) -> Result<&ApprovalRecord, ReleaseError> {
        self.decide(request_id, OwnerDecision::Declined, at)
    }

    fn decide(
        &mut self,
        request_id: &str,
        decision: OwnerDecision,
        at: OffsetDateTime,
    ) -> Result<&ApprovalRecord, ReleaseError> {
        let item = self.held.get(request_id).ok_or(ReleaseError::NotHeld)?;
        let record = ApprovalRecord {
            request_id: item.request_id.clone(),
            peer: item.pairing_id.clone(),
            request_type: item.request_type.clone(),
            project: item.project.clone(),
            decision,
            reply_sha256: reply_digest(&item.snapshot)?,
            decided_at: at,
        };
        self.records.insert(request_id.to_owned(), record);
        Ok(&self.records[request_id])
    }

    /// A3: the owner changes the text of one statement of a held reply. This makes a new
    /// snapshot; an approval given for the old one no longer matches and is void (G7).
    pub fn edit_statement(
        &mut self,
        request_id: &str,
        index: usize,
        text: &str,
    ) -> Result<(), ReleaseError> {
        let item = self.held.get_mut(request_id).ok_or(ReleaseError::NotHeld)?;
        match item.snapshot["artifacts"][0]["parts"].get_mut(index) {
            Some(part) => {
                part["text"] = json!(text);
                Ok(())
            }
            None => Err(ReleaseError::NotHeld),
        }
    }

    pub fn record(&self, request_id: &str) -> Option<&ApprovalRecord> {
        self.records.get(request_id)
    }

    /// Asks the gate about a held reply, on current state. On `Send`, `Refuse` and
    /// `Discard` the item and its record are destroyed and returned to the caller as the
    /// result; on `Hold` they stay. The caller hands a `Send` snapshot straight to the
    /// transport: the desk is borrowed mutably and the rules and facts are borrowed for
    /// the duration of the call, so no approval, decline, edit, rule change or fact
    /// change can happen between the check and this function's return (G10).
    pub fn release<R: Rules, F: FactScopes>(
        &mut self,
        request_id: &str,
        now: &Now<'_, R, F>,
    ) -> Result<Gate, ReleaseError> {
        let item = self.held.get(request_id).ok_or(ReleaseError::NotHeld)?;
        let result = gate(item, self.records.get(request_id), now);
        if result != Gate::Hold {
            self.held.remove(request_id);
            self.records.remove(request_id);
        }
        Ok(result)
    }
}
