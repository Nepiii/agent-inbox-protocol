//! The owner's runtime: the one place that holds the rules, the facts, the replay markers
//! and the desk together, and the only way to change any of them (spec 8.5, G12).
//!
//! Every change that can affect a held reply goes through a method here, and every such
//! method ends by putting all held replies through the release gate again, on a fresh
//! reading of the clock. So a rule that is withdrawn, a fact that is replaced, a pairing
//! that is revoked or an approval that is given takes effect on what is held without any
//! further step by the caller. Expiry is handled the same way by [`Owner::run_expiry`],
//! which waits for the next deadline and then settles, and by [`Owner::start`], which a
//! program calls when it starts.
//!
//! Independent of the transport, which it sees only as an [`Outbox`].

use std::future::Future;

use serde_json::Value;
use time::OffsetDateTime;

use crate::{
    inbox::{Handled, InboxError, MarkerStore, MemoryFacts, Responder, Rule, RuleTable, ValidFact},
    release::{
        AlertSurface, Desk, ItemKey, NotCommitted, Outbox, ReleaseError, Released, Review, World,
    },
};

/// What became of each held reply when the desk was settled.
pub type Settled = Vec<(ItemKey, Result<Released, ReleaseError>)>;

/// What became of a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// A repeat of a recorded request: nothing was done.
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
}

pub struct Owner<A: AlertSurface> {
    rules: RuleTable,
    facts: MemoryFacts,
    markers: MarkerStore,
    desk: Desk,
    alerts: A,
    clock: Box<dyn Fn() -> OffsetDateTime>,
    task_ids: Box<dyn FnMut() -> String>,
}

impl<A: AlertSurface> Owner<A> {
    /// `clock` is read afresh for every decision. `task_ids` supplies the ID of each
    /// composed reply; it should be random, since it is sent.
    pub fn new(
        rules: RuleTable,
        facts: MemoryFacts,
        markers: MarkerStore,
        alerts: A,
        clock: impl Fn() -> OffsetDateTime + 'static,
        task_ids: impl FnMut() -> String + 'static,
    ) -> Self {
        Self {
            rules,
            facts,
            markers,
            desk: Desk::default(),
            alerts,
            clock: Box::new(clock),
            task_ids: Box::new(task_ids),
        }
    }

    pub fn alerts(&self) -> &A {
        &self.alerts
    }

    pub fn held(&self) -> impl Iterator<Item = &ItemKey> {
        self.desk.held()
    }

    pub fn review(&self, key: &ItemKey) -> Result<Review, ReleaseError> {
        self.desk.review(key)
    }

    pub fn next_expiry(&self) -> Option<OffsetDateTime> {
        self.desk.next_expiry()
    }

    /// Puts every held reply through the gate on current state and a fresh clock reading.
    /// Each reply is settled on its own; a failure for one does not stop the others.
    pub async fn settle<O: Outbox>(&mut self, outbox: &mut O) -> Settled {
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk.reevaluate(&world, outbox).await
    }

    /// To be called when the owner's program starts: whatever expired, was revoked or was
    /// otherwise overtaken while nothing was running is resolved before anything else.
    pub async fn start<O: Outbox>(&mut self, outbox: &mut O) -> Settled {
        self.settle(outbox).await
    }

    /// The pairing list changed (a pairing was revoked or halted).
    pub async fn pairing_changed<O: Outbox>(&mut self, outbox: &mut O) -> Settled {
        self.settle(outbox).await
    }

    /// Waits for each next deadline of a held reply and settles when it is reached, until
    /// nothing is held. `sleep_until` is the caller's timer. An expired reply is destroyed
    /// here without anything being sent, with no other action by anyone.
    pub async fn run_expiry<O: Outbox, S: Future<Output = ()>>(
        &mut self,
        outbox: &mut O,
        sleep_until: impl Fn(OffsetDateTime) -> S,
    ) -> Settled {
        let mut all = Vec::new();
        while let Some(deadline) = self.desk.next_expiry() {
            sleep_until(deadline).await;
            all.extend(self.settle(outbox).await);
        }
        all
    }

    // ---- requests -----------------------------------------------------------------------

    /// An authenticated request from a pairing (spec 8.2), from the rule check to the
    /// gate. Other held replies are settled as well.
    pub async fn on_request<O: Outbox>(
        &mut self,
        pairing_id: &str,
        message: &Value,
        outbox: &mut O,
    ) -> Result<Answer, OwnerError> {
        let now = (self.clock)();
        let task_id = (self.task_ids)();
        let handled = {
            let mut responder = Responder {
                facts: &self.facts,
                rules: &self.rules,
                markers: &mut self.markers,
            };
            responder.handle(pairing_id, message, now, &task_id)?
        };
        let answer = match handled {
            Handled::NoResponse => Answer::NoResponse,
            Handled::Refuse => {
                // A refusal for a request the step-2 checks accepted far enough to have an
                // ID. Its deadline is unknown here if the request was malformed; "now" is
                // then the only safe one, and the transport refuses anything later.
                let request_id = message
                    .get("messageId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let not_after =
                    crate::inbox::expiry_of(message).unwrap_or(now + time::Duration::minutes(5));
                match outbox
                    .commit_refusal(pairing_id, request_id, not_after)
                    .await
                {
                    Ok(()) | Err(NotCommitted::Expired | NotCommitted::PairingGone) => {
                        Answer::Refused
                    }
                    Err(NotCommitted::Unavailable(why)) => {
                        return Err(ReleaseError::Unavailable(why).into())
                    }
                }
            }
            Handled::Release(item) => {
                let world = World {
                    time: (self.clock)(),
                    rules: &self.rules,
                    facts: &self.facts,
                };
                Answer::Composed(
                    self.desk
                        .submit(item, &world, outbox, &mut self.alerts)
                        .await?,
                )
            }
        };
        self.settle(outbox).await;
        Ok(answer)
    }

    // ---- the owner's decisions -----------------------------------------------------------

    pub async fn approve<O: Outbox>(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
        outbox: &mut O,
    ) -> Result<Released, ReleaseError> {
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk.approve(key, shown_revision, &world, outbox).await
    }

    pub async fn decline<O: Outbox>(
        &mut self,
        key: &ItemKey,
        shown_revision: u64,
        outbox: &mut O,
    ) -> Result<Released, ReleaseError> {
        let world = World {
            time: (self.clock)(),
            rules: &self.rules,
            facts: &self.facts,
        };
        self.desk.decline(key, shown_revision, &world, outbox).await
    }

    /// Changes the text of one statement of a held reply; returns its new revision.
    pub fn edit_statement(
        &mut self,
        key: &ItemKey,
        index: usize,
        text: &str,
    ) -> Result<u64, ReleaseError> {
        self.desk.edit_statement(key, index, text)
    }

    // ---- rules and facts -----------------------------------------------------------------

    pub async fn set_rule<O: Outbox>(&mut self, rule: Rule, outbox: &mut O) -> Settled {
        self.rules.set(rule);
        self.settle(outbox).await
    }

    pub async fn remove_rule<O: Outbox>(
        &mut self,
        peer: &str,
        request_type: &str,
        project: &str,
        outbox: &mut O,
    ) -> Settled {
        self.rules.remove(peer, request_type, project);
        self.settle(outbox).await
    }

    /// Stores a fact, replacing any with the same ID. Replies composed from the earlier
    /// one are refused when the desk is settled.
    pub async fn put_fact<O: Outbox>(&mut self, fact: ValidFact, outbox: &mut O) -> Settled {
        self.facts.put(fact);
        self.settle(outbox).await
    }

    pub async fn remove_fact<O: Outbox>(&mut self, fact_id: &str, outbox: &mut O) -> Settled {
        self.facts.remove(fact_id);
        self.settle(outbox).await
    }

    pub async fn set_fact_scope<O: Outbox>(
        &mut self,
        fact_id: &str,
        project: &str,
        answers: &[&str],
        outbox: &mut O,
    ) -> Result<Settled, OwnerError> {
        self.facts
            .set_scope(fact_id, project, answers)
            .map_err(OwnerError::Fact)?;
        Ok(self.settle(outbox).await)
    }

    pub async fn set_fact_reviewed<O: Outbox>(
        &mut self,
        fact_id: &str,
        reviewed: bool,
        outbox: &mut O,
    ) -> Result<Settled, OwnerError> {
        self.facts
            .set_reviewed(fact_id, reviewed)
            .map_err(OwnerError::Fact)?;
        Ok(self.settle(outbox).await)
    }
}
