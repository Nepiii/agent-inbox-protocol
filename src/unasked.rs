//! Answering without asking (Decision 015, "after the path"): the owner's yes, given on a
//! screen that lists every fact that could leave, in full, is bound to exactly those fact
//! versions. A reply goes out without the owner only if every fact it carries is one of
//! them, with the same digest, recomputed at the release gate from the reply as it would
//! be sent. Anything the program cannot bind to what was shown stays review-first.
//!
//! The binding is a rule's `withoutAsking` record in `rules.json`, beside a
//! `needs-approval` decision: written with the rule in one step, and removed with it. It
//! holds no fact text: fact IDs and SHA-256 digests only.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::digest::canonical_sha256;
use crate::inbox::{sent_provenance, Fact, FactSource, Rule};

/// The version of the record this program writes and accepts.
const VERSION: u64 = 1;

/// The digest of one fact as a reply sends it: its ID, its statement and its provenance
/// entry (source, project, recorded time), in RFC 8785 canonical form.
pub fn fact_sha256(fact_id: &str, statement: &str, provenance: &Value) -> Option<String> {
    canonical_sha256(&json!({
        "id": fact_id,
        "statement": statement,
        "provenance": provenance,
    }))
    .ok()
}

/// One fact on the owner's screen, with every detail a reply would send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedFact {
    pub id: String,
    pub statement: String,
    pub source: String,
    /// `recordedAt` exactly as sent (RFC 3339, UTC).
    pub recorded_at: String,
    pub sha256: String,
}

/// What `allow <contact> --without-asking` shows: every fact that could leave this way for
/// one contact and one project, and the digest of that set. `y` binds exactly this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub pairing_id: String,
    pub request_type: String,
    pub project: String,
    pub facts: Vec<OfferedFact>,
    pub set_sha256: String,
}

impl Offer {
    /// Every fact that could leave without asking: in the project, for the request type,
    /// checked by the owner (`reviewed`), and with provenance that can be written out. A
    /// fact that is not checked is never listed and never sent this way.
    pub fn of(
        pairing_id: &str,
        request_type: &str,
        project: &str,
        facts: &impl FactSource,
    ) -> Result<Self, String> {
        let in_scope = facts
            .facts(project, request_type)
            .map_err(|e| e.to_string())?;
        let mut offered = Vec::new();
        for fact in in_scope
            .iter()
            .filter(|f| eligible(f, request_type, project))
        {
            let Some(provenance) = sent_provenance(fact) else {
                continue;
            };
            let sha256 = fact_sha256(&fact.id, &fact.statement, &provenance)
                .ok_or("a fact could not be digested")?;
            offered.push(OfferedFact {
                id: fact.id.clone(),
                statement: fact.statement.clone(),
                source: fact.provenance.source.clone(),
                recorded_at: provenance["recordedAt"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                sha256,
            });
        }
        let bound: Vec<BoundFact> = offered
            .iter()
            .map(|f| BoundFact {
                id: f.id.clone(),
                sha256: f.sha256.clone(),
            })
            .collect();
        let set_sha256 = set_sha256(pairing_id, request_type, project, &bound)
            .ok_or("the facts could not be digested")?;
        Ok(Self {
            pairing_id: pairing_id.to_owned(),
            request_type: request_type.to_owned(),
            project: project.to_owned(),
            facts: offered,
            set_sha256,
        })
    }

    /// The record that binds the yes to exactly this offer, checked as the gate will check
    /// it before it is handed out. `None` if there is nothing to bind, or it does not
    /// check out.
    pub fn binding(&self) -> Option<Value> {
        if self.facts.is_empty() {
            return None;
        }
        let record = Binding {
            version: VERSION,
            peer: self.pairing_id.clone(),
            request_type: self.request_type.clone(),
            project: self.project.clone(),
            facts: self
                .facts
                .iter()
                .map(|f| BoundFact {
                    id: f.id.clone(),
                    sha256: f.sha256.clone(),
                })
                .collect(),
            set_sha256: self.set_sha256.clone(),
        };
        let value = serde_json::to_value(&record).ok()?;
        Binding::parse(&value)
            .filter(|b| *b == record)
            .map(|_| value)
    }
}

fn eligible(fact: &Fact, request_type: &str, project: &str) -> bool {
    fact.reviewed && fact.project == project && fact.answers.iter().any(|a| a == request_type)
}

/// One fact of a binding: its ID and the digest of its exact sent content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoundFact {
    pub id: String,
    pub sha256: String,
}

/// The `withoutAsking` record of a rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    pub version: u64,
    pub peer: String,
    pub request_type: String,
    pub project: String,
    pub facts: Vec<BoundFact>,
    /// SHA-256 over the canonical form of everything above.
    pub set_sha256: String,
}

/// The digest of a whole set: the contact, the type, the project and every fact's ID and
/// digest, in ID order.
fn set_sha256(
    peer: &str,
    request_type: &str,
    project: &str,
    facts: &[BoundFact],
) -> Option<String> {
    let mut facts: Vec<&BoundFact> = facts.iter().collect();
    facts.sort_by(|a, b| a.id.cmp(&b.id));
    canonical_sha256(&json!({
        "version": VERSION,
        "peer": peer,
        "requestType": request_type,
        "project": project,
        "facts": facts,
    }))
    .ok()
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Binding {
    /// The record, if it is exactly one this program writes: this version, no field more
    /// or less, at least one fact, no fact twice, well-formed digests, and a set digest
    /// that matches the rest. Anything else is `None`: no reply goes out without asking.
    pub fn parse(value: &Value) -> Option<Self> {
        let binding: Self = serde_json::from_value(value.clone()).ok()?;
        let mut ids: Vec<&str> = binding.facts.iter().map(|f| f.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        let whole = binding.version == VERSION
            && !binding.facts.is_empty()
            && ids.len() == binding.facts.len()
            && binding.facts.iter().all(|f| is_digest(&f.sha256))
            && is_digest(&binding.set_sha256);
        let set = set_sha256(
            &binding.peer,
            &binding.request_type,
            &binding.project,
            &binding.facts,
        )?;
        (whole && set == binding.set_sha256).then_some(binding)
    }

    /// The binding `rule` carries, if it carries one that checks out and is its own: for
    /// the rule's contact, type and project, beside a `needs-approval` decision. An `auto`
    /// rule keeps its own behaviour and never has one.
    pub fn of_rule(rule: &Rule) -> Option<Self> {
        let binding = Self::parse(rule.without_asking.as_ref()?)?;
        (rule.decision == crate::inbox::Decision::NeedsApproval
            && binding.peer == rule.peer
            && binding.request_type == rule.request_type
            && binding.project == rule.project)
            .then_some(binding)
    }

    /// True if a reply to `peer` about `request_type` / `project` that carries exactly
    /// these facts, as `(fact ID, digest of its sent content)`, may go out without asking:
    /// at least one fact, and every one of them bound here with an identical digest.
    pub fn covers(
        &self,
        peer: &str,
        request_type: &str,
        project: &str,
        sent: &[(&str, Option<String>)],
    ) -> bool {
        self.peer == peer
            && self.request_type == request_type
            && self.project == project
            && !sent.is_empty()
            && sent.iter().all(|(id, digest)| {
                digest.as_ref().is_some_and(|digest| {
                    self.facts
                        .iter()
                        .any(|f| f.id == *id && f.sha256 == *digest)
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{MemoryFacts, Provenance, ValidFact};

    fn fact(id: &str, statement: &str, reviewed: bool) -> ValidFact {
        ValidFact::new(Fact {
            id: id.into(),
            project: "general".into(),
            answers: vec!["fact.lookup".into()],
            statement: statement.into(),
            provenance: Provenance {
                source: "order email".into(),
                recorded_at: time::OffsetDateTime::parse(
                    "2029-12-01T00:00:00Z",
                    &time::format_description::well_known::Rfc3339,
                )
                .unwrap(),
            },
            synonyms: Vec::new(),
            reviewed,
        })
        .unwrap()
    }

    #[test]
    fn only_checked_facts_are_offered_and_the_binding_checks_out() {
        let facts = MemoryFacts::new(vec![
            fact("fact-0001", "The seed order is due on 2030-03-01.", true),
            fact("fact-0002", "Not checked.", false),
        ]);
        let offer = Offer::of("pairing-0001", "fact.lookup", "general", &facts).unwrap();
        assert_eq!(offer.facts.len(), 1);
        assert_eq!(offer.facts[0].recorded_at, "2029-12-01T00:00:00Z");
        let value = offer.binding().unwrap();
        let binding = Binding::parse(&value).unwrap();
        let digest = offer.facts[0].sha256.clone();
        assert!(binding.covers(
            "pairing-0001",
            "fact.lookup",
            "general",
            &[("fact-0001", Some(digest.clone()))]
        ));
        // Another contact, project, fact or digest; nothing at all: not covered.
        assert!(!binding.covers(
            "pairing-0002",
            "fact.lookup",
            "general",
            &[("fact-0001", Some(digest.clone()))]
        ));
        assert!(!binding.covers(
            "pairing-0001",
            "fact.lookup",
            "other",
            &[("fact-0001", Some(digest.clone()))]
        ));
        assert!(!binding.covers(
            "pairing-0001",
            "fact.lookup",
            "general",
            &[("fact-0002", Some(digest.clone()))]
        ));
        assert!(!binding.covers(
            "pairing-0001",
            "fact.lookup",
            "general",
            &[("fact-0001", None)]
        ));
        assert!(!binding.covers("pairing-0001", "fact.lookup", "general", &[]));
    }

    #[test]
    fn a_tampered_record_is_no_binding() {
        let facts = MemoryFacts::new(vec![fact(
            "fact-0001",
            "The seed order is due on 2030-03-01.",
            true,
        )]);
        let value = Offer::of("pairing-0001", "fact.lookup", "general", &facts)
            .unwrap()
            .binding()
            .unwrap();
        assert!(Binding::parse(&value).is_some());
        let mut changed = value.clone();
        changed["facts"][0]["sha256"] = json!("0".repeat(64));
        assert!(Binding::parse(&changed).is_none());
        let mut extra = value.clone();
        extra["facts"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "id": "fact-0002", "sha256": "0".repeat(64) }));
        assert!(Binding::parse(&extra).is_none());
        let mut field = value.clone();
        field["everyone"] = json!(true);
        assert!(Binding::parse(&field).is_none());
        let mut version = value;
        version["version"] = json!(2);
        assert!(Binding::parse(&version).is_none());
        assert!(Binding::parse(&json!("yes")).is_none());
    }

    #[test]
    fn nothing_to_offer_binds_nothing() {
        let facts = MemoryFacts::new(vec![fact("fact-0001", "Not checked.", false)]);
        let offer = Offer::of("pairing-0001", "fact.lookup", "general", &facts).unwrap();
        assert!(offer.facts.is_empty());
        assert!(offer.binding().is_none());
    }
}
