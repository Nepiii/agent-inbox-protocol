//! The owner runtime (spec 8.5, G12): a change of a rule, a fact or a pairing, and the
//! passing of a deadline, take effect on held replies with no further step by anyone;
//! the live loop serves the owner and keeps deadlines whatever the relay does.
//! No relay: the channel is a recording stand-in. Synthetic records only.
//!
//! Time is tokio's paused test clock: the owner's clock and the loop's timer both read
//! it, so waits are exact and take no real time.

use std::{cell::RefCell, collections::VecDeque, path::PathBuf, rc::Rc};

use agent_inbox::owner::Answering;
use agent_inbox::{
    inbox::{load_facts, Decision, MarkerStore, MemoryFacts, ReadLog, Rule, RuleTable, ValidFact},
    owner::{
        AgentCall, AgentEvent, AgentReply, AgentRequest, Answer, Channel, Command, Console,
        Incoming, Line, NotDone, Outcome, Owner,
    },
    release::{AlertSurface, Approved, Handoff, ItemKey, NotCommitted, Outbox, Refusal, Released},
    requester::{AgentError, AnswerStatus, Final, GrantSpec, Requester, Templates},
};
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, Duration, OffsetDateTime};

const PROJECT: &str = "example-garden-app";
const PEER: &str = "pairing-0001";
const BILLING_TEXT: &str = "Invoice 7 for the seed order is 120 euros.";
const START: &str = "2030-02-12T10:01:00Z";
/// `expiresAt` of the example request.
const DEADLINE: &str = "2030-02-13T10:00:00Z";

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

fn example(name: &str) -> Value {
    let path = format!(
        "{}/docs/spec/v0.1/examples/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn billing_fact(statement: &str) -> ValidFact {
    let record = json!({
        "id": "fact-billing", "project": PROJECT, "answers": ["billing.question"], "statement": statement,
        "provenance": { "source": "note:example-003", "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": ["invoice"], "reviewed": true,
    });
    ValidFact::new(serde_json::from_value(record).unwrap()).unwrap()
}

#[derive(Default)]
struct Alerts(usize);

impl AlertSurface for Alerts {
    fn notify(&mut self, _: &[u8]) {
        self.0 += 1;
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Out {
    Reply(String),
    Refusal(String),
    Unsupported(String),
}

/// The test's clock: a fixed start plus tokio's (paused) time.
#[derive(Clone, Copy)]
struct Clock(tokio::time::Instant);

impl Clock {
    fn now(&self) -> OffsetDateTime {
        at(START) + Duration::try_from(self.0.elapsed()).unwrap()
    }
    async fn sleep_until(self, when: OffsetDateTime) {
        tokio::time::sleep((when - self.now()).try_into().unwrap_or_default()).await;
    }
    async fn go_to(self, when: &str) {
        self.sleep_until(at(when)).await;
    }
}

/// Waits for as long as the flag the closure reads is set.
async fn while_stalled(stalled: impl Fn() -> bool) {
    while stalled() {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// What the stand-in relay does and what it saw. Shared with the test, since the owner
/// keeps the channel to itself.
#[derive(Default)]
struct Wire {
    out: Vec<Out>,
    /// What the line says of the owner's own questions; of any other, that the relay has it.
    ways: std::collections::BTreeMap<String, agent_inbox::owner::ReplyFate>,
    /// Questions of which nothing more is asked at the line.
    forgotten: Vec<String>,
    /// Replies the owner is said to have been told of.
    told: Vec<ItemKey>,
    /// Suspended pairings the owner has not been told of yet, with their reasons.
    suspensions: Vec<(String, String)>,
    revoked: bool,
    /// Commits fail before anything is read.
    down: bool,
    /// While set: commits and deliveries do not finish.
    stalled: bool,
    /// While set: the hand-over for this one request does not finish; others do.
    stalled_for: Option<String>,
    /// While set: taking in news does not finish.
    take_in_stalled: bool,
    /// The next news are not taken in; whether the relay is then asked again at once.
    not_taken_in: VecDeque<bool>,
    again_now: bool,
    /// When news was taken in, or was not.
    news_at: Vec<OffsetDateTime>,
    /// While set: a hand-over reads the reply's bytes and then does not finish.
    stalled_after_reading: bool,
    /// If set: what a hand-over asks the relay before it reads the reply takes this long.
    slow_before_reading: Option<std::time::Duration>,
    /// Replies for which the line was asked to send just that one.
    tried: Vec<String>,
    /// If set: after reading the reply's bytes, the hand-over's local work takes this
    /// long (encryption and storing, on a slow machine).
    slow_after_reading: Option<std::time::Duration>,
    /// The same, for one request only.
    slow_for: Option<(String, std::time::Duration)>,
    /// Deadline of the one piece of stored ciphertext, while there is one.
    stored_until: Option<OffsetDateTime>,
    /// Deadlines of what is stored next, each once the one before it was deleted.
    stores_next: VecDeque<OffsetDateTime>,
    /// When stored ciphertext was deleted.
    pruned_at: Vec<OffsetDateTime>,
    /// How many questions of agents had been taken by then.
    takes_when_pruned: Vec<usize>,
    /// While set: the owner's own requests cannot be committed now.
    requests_down: bool,
    /// The owner's own requests: the commit's outcome is not known (past the queue).
    requests_uncertain: bool,
    /// While set: a commit of the owner's own request does not finish.
    request_stalled: bool,
    /// The owner's requests that were committed, as (pairing, request ID).
    asked: Vec<(String, String)>,
    /// The agent's requests that were taken and stored, in full.
    taken: Vec<Value>,
    /// While set: an agent's commit waits before its take (the relay round-trips).
    before_take_stalled: bool,
    /// While set: an agent's commit waits after its take (encryption and storage).
    after_take_stalled: bool,
    /// If set: an agent's commit fails after its take (storage failed).
    after_take_fails: bool,
    /// Takes the check refused.
    declined: usize,
    /// Takes the check allowed.
    takes: usize,
    /// What became of each taken event's write, by queue identifier (the line's view).
    writes: std::collections::BTreeMap<String, agent_inbox::owner::Settlement>,
    /// Answers taken in, waiting for the owner.
    arrivals: Vec<agent_inbox::owner::Arrival>,
    /// `unsupported` answers staged on the line, as (pairing, request ID, deadline).
    staged: Vec<(String, String, OffsetDateTime)>,
    /// If set: taking in stages this `unsupported` answer, with this deadline, before
    /// it does anything else (as the agent does when it sees such a request).
    take_in_stages: Option<(String, OffsetDateTime)>,
    /// While set: a leaving that the relay showed is missing. When it was asked then.
    leaving_missing: bool,
    asked_missing_at: Vec<OffsetDateTime>,
    /// News that the relay has only from a certain time on.
    later: VecDeque<(OffsetDateTime, Vec<Value>, bool)>,
    /// While set: delivering stored ciphertext does not finish. Listening still works.
    deliver_stalled: bool,
    /// If set: taking in news stores ciphertext with this deadline (as an answer to
    /// something in the news would), before it does anything else.
    take_in_stores_until: Option<OffsetDateTime>,
    /// If set: a committed refusal is stored as ciphertext with this deadline.
    refusals_stored_until: Option<OffsetDateTime>,
    /// Something of a share ends then; and when it was ended.
    share_ends: Option<OffsetDateTime>,
    share_ended_at: Vec<OffsetDateTime>,
    /// Counts changes of what is stored and of the pairing, for the owner's timer.
    version: tokio::sync::watch::Sender<u64>,
    /// News waiting for `wait`: requests, and whether taking them in halts the pairing.
    news: VecDeque<(Vec<Value>, bool)>,
    delivered: usize,
}

struct Recorder {
    wire: Rc<RefCell<Wire>>,
    clock: Clock,
}

impl Recorder {
    async fn check(&self, not_after: OffsetDateTime) -> Result<(), NotCommitted> {
        while_stalled(|| self.wire.borrow().stalled).await;
        if self.clock.now() >= not_after {
            return Err(NotCommitted::Expired);
        }
        if self.wire.borrow().down {
            return Err(NotCommitted::Unavailable("connection lost".into()));
        }
        Ok(())
    }
}

impl Outbox for Recorder {
    fn pairing_active(&self, _: &str) -> bool {
        !self.wire.borrow().revoked
    }
    async fn commit_reply(&mut self, reply: Approved<'_>) -> Result<Handoff, NotCommitted> {
        let request_id = reply.request_id().to_owned();
        while_stalled(|| self.wire.borrow().stalled_for.as_deref() == Some(&request_id)).await;
        let not_after = reply.not_after();
        let slow = self.wire.borrow().slow_before_reading;
        if let Some(slow) = slow {
            tokio::time::sleep(slow).await;
        }
        self.check(not_after).await?;
        let _bytes = reply.take();
        while_stalled(|| self.wire.borrow().stalled_after_reading).await;
        let slow = self.wire.borrow().slow_after_reading;
        if let Some(slow) = slow {
            tokio::time::sleep(slow).await;
        }
        let slow = self
            .wire
            .borrow()
            .slow_for
            .clone()
            .filter(|(id, _)| *id == request_id);
        if let Some((_, slow)) = slow {
            tokio::time::sleep(slow).await;
        }
        if self.clock.now() >= not_after {
            return Ok(Handoff::Uncertain("its deadline passed meanwhile".into()));
        }
        self.wire.borrow_mut().out.push(Out::Reply(request_id));
        Ok(Handoff::Committed)
    }
    async fn commit_refusal(&mut self, refusal: Refusal<'_>) -> Result<Handoff, NotCommitted> {
        self.check(refusal.not_after()).await?;
        let unsupported = refusal.kind() == agent_inbox::release::Answer::Unsupported;
        let id: String = refusal.take().into();
        let slow = self.wire.borrow().slow_for.clone();
        if let Some((_, slow)) = slow.filter(|(of, _)| *of == id) {
            tokio::time::sleep(slow).await;
        }
        let sent = if unsupported {
            Out::Unsupported(id)
        } else {
            Out::Refusal(id)
        };
        let mut wire = self.wire.borrow_mut();
        wire.out.push(sent);
        if let Some(until) = wire.refusals_stored_until {
            wire.stored_until = Some(until);
            wire.version.send_modify(|v| *v += 1);
        }
        Ok(Handoff::Committed)
    }
}

impl Channel for Recorder {
    type Line = Kept;
    fn line(&self) -> Kept {
        Kept {
            wire: self.wire.clone(),
            clock: self.clock,
        }
    }
    fn asks_again_now(&mut self) -> bool {
        std::mem::take(&mut self.wire.borrow_mut().again_now)
    }
    async fn take_in(
        &mut self,
        (requests, halts): (Vec<Value>, bool),
    ) -> Result<Vec<Incoming>, String> {
        {
            let (mut wire, now) = (self.wire.borrow_mut(), self.clock.now());
            wire.news_at.push(now);
            if let Some(again_now) = wire.not_taken_in.pop_front() {
                wire.again_now = again_now;
                return Err("not taken in".into());
            }
        }
        // A halt takes effect at once, before anything else is asked of the relay.
        if halts {
            let mut wire = self.wire.borrow_mut();
            wire.revoked = true;
            wire.version.send_modify(|v| *v += 1);
        }
        {
            let mut wire = self.wire.borrow_mut();
            if let Some(until) = wire.take_in_stores_until.take() {
                wire.stored_until = Some(until);
                wire.version.send_modify(|v| *v += 1);
            }
            if let Some((id, until)) = wire.take_in_stages.take() {
                wire.staged.push((PEER.into(), id, until));
                wire.version.send_modify(|v| *v += 1);
            }
        }
        while_stalled(|| self.wire.borrow().take_in_stalled).await;
        Ok(requests
            .into_iter()
            .map(|message| Incoming {
                pairing_id: PEER.into(),
                message,
            })
            .collect())
    }
    async fn revoke(&mut self, _: &str) -> Result<(), String> {
        let mut wire = self.wire.borrow_mut();
        wire.revoked = true;
        wire.version.send_modify(|v| *v += 1);
        Ok(())
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn next_end(&self) -> Option<OffsetDateTime> {
        self.wire.borrow().share_ends
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    async fn end_due(&mut self, now: OffsetDateTime) {
        let mut wire = self.wire.borrow_mut();
        if wire.share_ends.take_if(|end| *end <= now).is_some() {
            wire.share_ended_at.push(now);
        }
    }
    fn retire(&mut self, _: &str) -> Result<(), String> {
        Err("only a revoked pairing can be retired".into())
    }
    async fn request(
        &mut self,
        pairing: &str,
        message: &Value,
    ) -> Result<(), agent_inbox::owner::Unsent> {
        if self.wire.borrow().requests_down {
            return Err(agent_inbox::owner::Unsent::NotNow("relay down".into()));
        }
        while_stalled(|| self.wire.borrow().request_stalled).await;
        if self.wire.borrow().requests_uncertain {
            return Err(agent_inbox::owner::Unsent::Uncertain(
                "the write's outcome is not known".into(),
            ));
        }
        let id = message["messageId"].as_str().unwrap_or_default().to_owned();
        self.wire.borrow_mut().asked.push((pairing.to_owned(), id));
        Ok(())
    }
    async fn request_once(
        &mut self,
        pairing: &str,
        message: &Value,
        take: impl FnOnce(&str) -> bool,
    ) -> agent_inbox::owner::TakeResult {
        use agent_inbox::owner::{TakeResult, Unsent};
        let _ = pairing;
        if self.wire.borrow().requests_down {
            return TakeResult::NotTaken(Unsent::NotNow("relay down".into()));
        }
        while_stalled(|| self.wire.borrow().before_take_stalled).await;
        let id = message["messageId"].as_str().unwrap_or_default().to_owned();
        if !take(&id) {
            self.wire.borrow_mut().declined += 1;
            return TakeResult::Declined;
        }
        self.wire.borrow_mut().takes += 1;
        // The event's write is on its way to the store from the take on.
        self.wire
            .borrow_mut()
            .writes
            .insert(id.clone(), agent_inbox::owner::Settlement::Pending);
        while_stalled(|| self.wire.borrow().after_take_stalled).await;
        if self.wire.borrow().after_take_fails {
            return TakeResult::Failed(id);
        }
        let mut wire = self.wire.borrow_mut();
        wire.taken.push(message.clone());
        wire.writes
            .insert(id.clone(), agent_inbox::owner::Settlement::Queued);
        TakeResult::Stored(Some(id))
    }
    fn arrived(&mut self) -> Vec<agent_inbox::owner::Arrival> {
        std::mem::take(&mut self.wire.borrow_mut().arrivals)
    }
    fn suspended(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.wire.borrow_mut().suspensions)
    }
    fn peers(&self) -> Vec<agent_inbox::owner::Peer> {
        let state = if self.wire.borrow().revoked {
            "revoked"
        } else {
            "active"
        };
        vec![agent_inbox::owner::Peer {
            projects: None,
            pairing_id: PEER.into(),
            name: None,
            user_id: "@agent-b:relay.example".into(),
            state,
            paired_on: None,
        }]
    }
}

/// The stand-in's line: listening, delivering, and one stored entry with a deadline.
#[derive(Clone)]
struct Kept {
    wire: Rc<RefCell<Wire>>,
    clock: Clock,
}

impl Line for Kept {
    type News = (Vec<Value>, bool);

    fn question_fate(&self, _: &str, request_id: &str) -> agent_inbox::owner::ReplyFate {
        use agent_inbox::owner::{ReplyEnd, ReplyFate};
        let way = self.wire.borrow().ways.get(request_id).copied();
        way.unwrap_or(ReplyFate::Ended(ReplyEnd::Relayed))
    }
    fn forget_question(&self, _: &str, request_id: &str) {
        self.wire.borrow_mut().forgotten.push(request_id.to_owned());
    }

    fn told_reply(&self, key: &ItemKey) {
        self.wire.borrow_mut().told.push(key.clone());
    }

    fn waits_for(&self) -> Option<String> {
        self.wire.borrow().leaving_missing.then(|| PEER.to_owned())
    }
    fn waits_left(&self) -> Option<String> {
        let missing = self.wire.borrow().leaving_missing;
        missing.then(|| PROJECT.to_owned())
    }
    async fn wait(&self) -> Result<Self::News, String> {
        if self.wire.borrow().leaving_missing {
            let now = self.clock.now();
            self.wire.borrow_mut().asked_missing_at.push(now);
            return Err("the leaving is missing".into());
        }
        loop {
            {
                let mut wire = self.wire.borrow_mut();
                if let Some(news) = wire.news.pop_front() {
                    return Ok(news);
                }
                let now = self.clock.now();
                if let Some((_, requests, halts)) = wire.later.pop_front_if(|n| now >= n.0) {
                    return Ok((requests, halts));
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
    async fn deliver(&self) -> Result<(), String> {
        while_stalled(|| {
            let wire = self.wire.borrow();
            wire.stalled || wire.deliver_stalled
        })
        .await;
        self.wire.borrow_mut().delivered += 1;
        Ok(())
    }
    async fn deliver_reply(
        &self,
        key: &ItemKey,
        _until: tokio::time::Instant,
    ) -> Result<(), String> {
        self.wire.borrow_mut().tried.push(key.request_id.clone());
        while_stalled(|| self.wire.borrow().deliver_stalled).await;
        Ok(())
    }
    fn next_deadline(&self) -> Option<OffsetDateTime> {
        let wire = self.wire.borrow();
        let stored = match wire.stored_until {
            Some(_) if wire.revoked => Some(OffsetDateTime::UNIX_EPOCH),
            until => until,
        };
        let staged = wire.staged.iter().map(|(_, _, until)| *until).min();
        [stored, staged].into_iter().flatten().min()
    }
    fn owed_count(&self) -> std::sync::Arc<agent_inbox::release::OwedCount> {
        std::sync::Arc::default()
    }
    fn take_unsupported(&self) -> Vec<(String, String, OffsetDateTime)> {
        let now = self.clock.now();
        let mut staged = std::mem::take(&mut self.wire.borrow_mut().staged);
        staged.retain(|(_, _, until)| now < *until);
        staged
    }
    /// The deletion is begun at once; how the store then does it is the queue's own matter
    /// (tested there, and at the real agent in `exchange.rs`).
    fn begin_prune(&self) {
        let mut wire = self.wire.borrow_mut();
        while wire
            .stored_until
            .is_some_and(|t| wire.revoked || self.clock.now() >= t)
        {
            wire.stored_until = wire.stores_next.pop_front();
            wire.pruned_at.push(self.clock.now());
            let takes = wire.takes;
            wire.takes_when_pruned.push(takes);
            wire.version.send_modify(|v| *v += 1);
        }
    }
    async fn prune(&self) {
        self.begin_prune();
    }
    fn version(&self) -> u64 {
        *self.wire.borrow().version.borrow()
    }
    async fn changed_since(&self, seen: u64) {
        let mut version = self.wire.borrow().version.subscribe();
        let _ = version.wait_for(|now| *now != seen).await;
    }
    fn gone(&self, _: &str) -> bool {
        self.wire.borrow().revoked
    }
    fn holds(&self, queue_id: &str) -> bool {
        matches!(
            self.settlement(queue_id),
            agent_inbox::owner::Settlement::Queued | agent_inbox::owner::Settlement::Pending
        )
    }
    fn settlement(&self, queue_id: &str) -> agent_inbox::owner::Settlement {
        self.wire
            .borrow()
            .writes
            .get(queue_id)
            .copied()
            .unwrap_or(agent_inbox::owner::Settlement::Gone)
    }
}

/// The owner's commands, each given at a set time, and the answers.
struct Script {
    todo: VecDeque<(OffsetDateTime, Command)>,
    answers: Vec<(OffsetDateTime, Outcome)>,
    arrived: Vec<agent_inbox::owner::Arrival>,
    settled: Vec<(OffsetDateTime, ItemKey, Released)>,
    refused: Vec<(ItemKey, Option<(String, String)>)>,
    events: Vec<(OffsetDateTime, AgentEvent)>,
    committed: Vec<(String, String)>,
    unsent: Vec<(String, String, String)>,
    uncertain: Vec<(String, String, String)>,
    closed: Vec<(String, String, bool)>,
    /// What the console was told, in order: `committed:`, `unsent:`, `uncertain:`,
    /// `arrived:` with the request ID, and `answer` for each command's outcome.
    order: Vec<String>,
    /// The questions that could still be answered, at each summary.
    open: Vec<Vec<String>>,
    /// Replies the console was told went out without asking the owner.
    unasked: Vec<ItemKey>,
    /// What the console was last told goes out without asking, as (pairing, project).
    bound: Vec<(String, String)>,
    /// The contacts the console was told may ask with each reply waiting.
    may_ask: Vec<String>,
    /// If set: the stop comes from outside, and gives this long for what has a yes.
    finishes: Option<std::time::Duration>,
    not_sent: Vec<String>,
    /// What half a second after the stop was still unsaved, and saved and still tried.
    still: Vec<(Vec<String>, Vec<String>)>,
    clock: Clock,
}

impl Console for Script {
    fn finish_until(&self) -> Option<tokio::time::Instant> {
        self.finishes.map(|time| tokio::time::Instant::now() + time)
    }
    async fn finishing(&mut self, left: &RefCell<agent_inbox::owner::Unfinished>) {
        tokio::time::sleep(seconds(0.5)).await;
        let of = |keys: &[ItemKey]| keys.iter().map(|k| k.request_id.clone()).collect();
        let left = left.borrow();
        self.still.push((of(&left.unsaved), of(&left.saved)));
    }
    fn not_sent(&mut self, key: &ItemKey) {
        self.not_sent.push(key.request_id.clone());
    }
    fn committed(&mut self, pairing_id: &str, request_id: &str) {
        self.order.push(format!("committed:{request_id}"));
        self.committed
            .push((pairing_id.to_owned(), request_id.to_owned()));
    }
    fn question_on_its_way(&mut self, _: &str, request_id: &str, until: OffsetDateTime) {
        self.order
            .push(format!("waits:{request_id} until {}", until.time()));
    }
    fn question_relayed(&mut self, _: &str, request_id: &str) {
        self.order.push(format!("relayed:{request_id}"));
    }
    fn unsent(&mut self, pairing_id: &str, request_id: &str, why: &str) {
        self.order.push(format!("unsent:{request_id}"));
        self.unsent
            .push((pairing_id.to_owned(), request_id.to_owned(), why.to_owned()));
    }
    fn question_closed(&mut self, pairing_id: &str, request_id: &str, timed_out: bool) {
        self.order.push(format!("closed:{request_id}"));
        self.closed
            .push((pairing_id.to_owned(), request_id.to_owned(), timed_out));
    }
    fn uncertain(&mut self, pairing_id: &str, request_id: &str, why: &str) {
        self.order.push(format!("uncertain:{request_id}"));
        self.uncertain
            .push((pairing_id.to_owned(), request_id.to_owned(), why.to_owned()));
    }
    fn agent_event(&mut self, event: AgentEvent) {
        self.events.push((self.clock.now(), event));
    }
    fn refusals_uncertain(&mut self) {
        self.order.push("refusals uncertain".into());
    }
    fn suspended(&mut self, pairing_id: &str, reason: &str) {
        self.order.push(format!("suspended:{pairing_id}:{reason}"));
    }
    fn arrived(&mut self, arrival: agent_inbox::owner::Arrival) {
        self.order.push(format!("arrived:{}", arrival.in_reply_to));
        self.arrived.push(arrival);
    }
    fn settled(&mut self, key: &ItemKey, released: Released) {
        self.settled.push((self.clock.now(), key.clone(), released));
    }
    fn sent_without_asking(&mut self, key: &ItemKey) {
        self.unasked.push(key.clone());
    }
    fn without_asking(&mut self, bound: &[(String, String)]) {
        self.bound = bound.to_vec();
    }
    fn may_ask(&mut self, pairing_ids: &[String]) {
        self.may_ask = pairing_ids.to_vec();
    }
    fn refused(&mut self, key: &ItemKey, scope: Option<(&str, &str)>) {
        self.refused.push((
            key.clone(),
            scope.map(|(t, p)| (t.to_owned(), p.to_owned())),
        ));
    }
    async fn next(&mut self) -> Option<Command> {
        let when = self.todo.front()?.0;
        self.clock.sleep_until(when).await;
        self.todo.pop_front().map(|(_, command)| command)
    }
    fn summary(
        &mut self,
        held: Vec<agent_inbox::release::HeldSummary>,
        open: &dyn Fn() -> Vec<(String, String)>,
    ) {
        let open = open().into_iter().map(|(pairing, id)| {
            assert_eq!(pairing, PEER);
            id
        });
        self.open.push(open.collect());
        self.answer(Outcome::Summary(held));
    }
    fn answer(&mut self, outcome: Outcome) {
        self.order.push("answer".into());
        self.answers.push((self.clock.now(), outcome));
    }
}

/// One that has nothing to do and was told nothing.
fn script(clock: Clock) -> Script {
    Script {
        todo: VecDeque::new(),
        answers: Vec::new(),
        arrived: Vec::new(),
        settled: Vec::new(),
        refused: Vec::new(),
        events: Vec::new(),
        committed: Vec::new(),
        unsent: Vec::new(),
        uncertain: Vec::new(),
        closed: Vec::new(),
        order: Vec::new(),
        open: Vec::new(),
        unasked: Vec::new(),
        bound: Vec::new(),
        may_ask: Vec::new(),
        finishes: None,
        not_sent: Vec::new(),
        still: Vec::new(),
        clock,
    }
}

struct Bench {
    owner: Owner<Alerts, Recorder>,
    wire: Rc<RefCell<Wire>>,
    clock: Clock,
    /// The IDs of the facts that were read.
    read: ReadLog,
    /// What the loop told the console about replies, in the last run.
    settled: Vec<(OffsetDateTime, ItemKey, Released)>,
    /// Answers the loop passed to the console, in the last run.
    arrived: Vec<agent_inbox::owner::Arrival>,
    /// Refusals the loop reported to the console, in the last run.
    refused: Vec<(ItemKey, Option<(String, String)>)>,
    /// What the loop told the owner about the agent, in the last run.
    events: Vec<(OffsetDateTime, AgentEvent)>,
    /// The owner's own requests the loop reported committed, in the last run.
    committed: Vec<(String, String)>,
    /// The owner's own requests the loop reported as not sent, in the last run.
    unsent: Vec<(String, String, String)>,
    /// The owner's own requests reported as not known to be sent, in the last run.
    uncertain: Vec<(String, String, String)>,
    closed: Vec<(String, String, bool)>,
    /// The questions that could still be answered, at each summary of the last run.
    open: Vec<Vec<String>>,
    /// What the console was told, in order, in the last run (see `Script::order`).
    order: Vec<String>,
    /// Replies the loop reported as sent without asking, in the last run.
    unasked: Vec<ItemKey>,
    /// What the loop last reported as going out without asking, in the last run.
    bound: Vec<(String, String)>,
    /// The contacts the loop said may ask with each reply waiting, in the last run.
    may_ask: Vec<String>,
}

fn bench(name: &str) -> Bench {
    let (mut facts, _) = load_facts(&json!([example("fact")]));
    facts.push(billing_fact(BILLING_TEXT));
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("owner-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let clock = Clock(tokio::time::Instant::now());
    let wire = Rc::new(RefCell::new(Wire::default()));
    let mut n = 0;
    let read = ReadLog::default();
    let owner = Owner::new(
        RuleTable::new(serde_json::from_value(example("rules")).unwrap()).unwrap(),
        MemoryFacts::new(facts).observed(read.clone()),
        spawn_guard::quietly(|| MarkerStore::create(&dir.join("markers.json"))).unwrap(),
        Alerts::default(),
        Recorder {
            wire: wire.clone(),
            clock,
        },
        move || clock.now(),
        move || {
            n += 1;
            format!("task-{n}")
        },
    );
    Bench {
        owner,
        wire,
        clock,
        read,
        settled: Vec::new(),
        open: Vec::new(),
        arrived: Vec::new(),
        refused: Vec::new(),
        events: Vec::new(),
        committed: Vec::new(),
        unsent: Vec::new(),
        uncertain: Vec::new(),
        closed: Vec::new(),
        order: Vec::new(),
        unasked: Vec::new(),
        bound: Vec::new(),
        may_ask: Vec::new(),
    }
}

fn billing(id: &str) -> Value {
    let mut message = example("request")["content"]["body"]["message"].clone();
    message["messageId"] = json!(id);
    message["parts"] = json!([{ "text": "What is the invoice amount for the seed order?" }]);
    message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("billing.question");
    message
}

fn key(id: &str) -> ItemKey {
    ItemKey::new(PEER, id)
}

impl Bench {
    fn out(&self) -> Vec<Out> {
        self.wire.borrow().out.clone()
    }

    async fn hold(&mut self, id: &str) -> u64 {
        let answer = self.owner.on_request(PEER, &billing(id)).await.unwrap();
        assert_eq!(answer, Answer::Composed(Released::Held));
        self.owner.review(&key(id)).unwrap().revision
    }

    /// One held, approved reply that the transport could not take yet.
    async fn approved_and_waiting(&mut self, id: &str) {
        let revision = self.hold(id).await;
        self.wire.borrow_mut().down = true;
        assert!(self.owner.approve(&key(id), revision).await.is_err());
        self.wire.borrow_mut().down = false;
        assert_eq!(self.owner.held().count(), 1);
        assert!(self.out().is_empty());
    }

    /// Runs the owner's loop with these commands until it stops by itself.
    async fn run(&mut self, commands: Vec<(&str, Command)>) -> Vec<(OffsetDateTime, Outcome)> {
        let clock = self.clock;
        let mut script = script(clock);
        script.todo = commands.into_iter().map(|(t, c)| (at(t), c)).collect();
        self.owner
            .run(&mut script, |when| clock.sleep_until(when))
            .await;
        self.settled = script.settled;
        self.arrived = script.arrived;
        self.refused = script.refused;
        self.events = script.events;
        self.committed = script.committed;
        self.unsent = script.unsent;
        self.uncertain = script.uncertain;
        self.closed.extend(script.closed);
        self.order = script.order;
        self.open = script.open;
        self.unasked = script.unasked;
        self.bound = script.bound;
        self.may_ask = script.may_ask;
        script.answers
    }
}

/// The owner changes a rule, a fact or a pairing. The call that makes the change also
/// settles what is held: nothing else has to be called for the reply to be stopped.
#[tokio::test(start_paused = true)]
async fn a_state_change_settles_held_replies_by_itself() {
    for change in [
        "rule-refuses",
        "rule-removed",
        "fact-replaced",
        "fact-deleted",
        "fact-moved",
        "pairing-revoked",
        "pairing-halted-by-relay",
    ] {
        let mut b = bench(change);
        b.approved_and_waiting("req-b1").await;
        let refuse = Rule {
            peer: PEER.into(),
            request_type: "billing.question".into(),
            project: PROJECT.into(),
            decision: Decision::Refuse,
            require_reviewed: false,
            without_asking: None,
        };
        let gone = matches!(change, "pairing-revoked" | "pairing-halted-by-relay");
        let settled = match change {
            "rule-refuses" => b.owner.set_rule(refuse).await,
            "rule-removed" => b.owner.remove_rule(PEER, "billing.question", PROJECT).await,
            "fact-replaced" => b.owner.put_fact(billing_fact(BILLING_TEXT)).await,
            "fact-deleted" => b.owner.remove_fact("fact-billing").await,
            "fact-moved" => b
                .owner
                .set_fact_scope(
                    "fact-billing",
                    "example-other-project",
                    &["billing.question"],
                )
                .await
                .unwrap(),
            // One call on the owner revokes and clears; there is no second step.
            "pairing-revoked" => {
                assert_eq!(b.owner.revoke(PEER).await.unwrap(), [key("req-b1")]);
                Vec::new()
            }
            // The relay's news halts the pairing while it is taken in. The same call
            // that took it in has cleared the desk.
            _ => {
                b.wire.borrow_mut().news.push_back((Vec::new(), true));
                b.owner.sync().await.unwrap();
                Vec::new()
            }
        };
        if !gone {
            let results: Vec<Released> = settled.into_iter().map(|(_, r)| r.unwrap()).collect();
            let expected = if gone {
                Released::Discarded
            } else {
                Released::Refused
            };
            assert_eq!(results, [expected], "{change}");
        }
        assert_eq!(
            b.owner.held().count(),
            0,
            "{change}: the reply is still held"
        );
        if gone {
            assert!(b.out().is_empty(), "{change}");
        } else {
            assert_eq!(b.out(), [Out::Refusal("req-b1".into())], "{change}");
        }
    }
    // A change that does not affect the reply lets the waiting, approved reply go out.
    let mut b = bench("unrelated-change");
    b.approved_and_waiting("req-b1").await;
    b.owner.set_fact_reviewed("fact-0001", false).await.unwrap();
    assert_eq!(b.out(), [Out::Reply("req-b1".into())]);
}

/// A leaving that the relay never shows again is asked for ever more rarely, at least every
/// five minutes; a command, which may have ended that very connection, brings the next try near.
#[tokio::test(start_paused = true)]
async fn a_leaving_that_stays_missing_does_not_keep_the_relay_busy() {
    let mut b = bench("leaving-missing");
    b.wire.borrow_mut().leaving_missing = true;
    let start = b.clock.now();
    let after = |s| start + time::Duration::seconds(s);
    let clock = b.clock;
    let mut script = script(clock);
    script.todo = [(after(2000), Command::Held), (after(2100), Command::Stop)].into();
    b.owner
        .run(&mut script, |when| clock.sleep_until(when))
        .await;
    let wire = b.wire.borrow();
    let asked = wire.asked_missing_at.iter();
    let asked: Vec<i64> = asked.map(|t| (*t - start).whole_seconds()).collect();
    let rare = [0, 5, 15, 35, 75, 155, 315, 615, 915, 1215, 1515, 1815];
    assert_eq!(asked[..12], rare, "{asked:?}");
    assert_eq!(asked[12..], [2005, 2010, 2020, 2040, 2080], "{asked:?}");
}

/// News that was only looked through is followed by the next question at once. What fails after it
/// pauses as ever, and so does everything else that is not taken in.
#[tokio::test(start_paused = true)]
async fn only_an_answer_that_was_looked_through_is_followed_at_once() {
    for (not_taken_in, asked) in [
        (vec![true, false, false], vec![0, 0, 5, 10]),
        (vec![false, false], vec![0, 5, 10]),
    ] {
        let mut b = bench(&format!("looked-through-{}", asked.len()));
        b.wire.borrow_mut().news = vec![(Vec::new(), false); asked.len()].into();
        b.wire.borrow_mut().not_taken_in = not_taken_in.into();
        let start = b.clock.now();
        let clock = b.clock;
        let mut script = script(clock);
        script.todo = [(start + time::Duration::seconds(60), Command::Stop)].into();
        b.owner
            .run(&mut script, |when| clock.sleep_until(when))
            .await;
        let at: Vec<i64> = (b.wire.borrow().news_at.iter())
            .map(|t| (*t - start).whole_seconds())
            .collect();
        assert_eq!(at, asked);
    }
}

/// One running owner, two held replies. The owner looks at one and approves it: it goes
/// out at that moment. Nobody touches the other: it is still there one second before
/// its deadline and gone at the deadline, and nothing was sent for it. Both happen in
/// the same run of the same loop.
#[tokio::test(start_paused = true)]
async fn a_running_owner_serves_commands_and_destroys_at_the_deadline() {
    let mut b = bench("live");
    let revision = b.hold("req-b1").await;
    b.hold("req-b2").await;

    let answers = b
        .run(vec![
            ("2030-02-12T11:00:00Z", Command::Review(key("req-b1"))),
            (
                "2030-02-12T11:00:05Z",
                Command::Approve {
                    key: key("req-b1"),
                    revision,
                },
            ),
            ("2030-02-13T09:59:59Z", Command::Held),
            (DEADLINE, Command::Held),
            ("2030-02-13T11:00:00Z", Command::Stop),
        ])
        .await;

    let Outcome::Review(shown) = &answers[0].1 else {
        panic!("{answers:?}")
    };
    assert_eq!(shown.statements, [BILLING_TEXT]);
    // Served when given, not at some later wake-up.
    assert_eq!(answers[1].0, at("2030-02-12T11:00:05Z"));
    assert!(matches!(answers[1].1, Outcome::Decided));
    // The reply went out at the moment it was approved, and the other one was
    // destroyed at its deadline; the console was told both.
    assert_eq!(
        b.settled,
        [
            (at("2030-02-12T11:00:05Z"), key("req-b1"), Released::Sent),
            (at(DEADLINE), key("req-b2"), Released::Discarded),
        ]
    );
    // This console does not say that a line reached the owner: the end is kept as not told.
    assert_eq!(b.wire.borrow().told, []);
    let Outcome::Held(before) = &answers[2].1 else {
        panic!("{answers:?}")
    };
    assert_eq!(before, &[key("req-b2")], "positive control: it was held");
    let Outcome::Held(after) = &answers[3].1 else {
        panic!("{answers:?}")
    };
    assert_eq!(answers[3].0, at(DEADLINE));
    assert!(after.is_empty(), "held past its deadline");
    assert_eq!(b.out(), [Out::Reply("req-b1".into())]);
    assert_eq!(b.owner.held().count(), 0);
}

/// A reply that falls due while the loop is running and idle is destroyed at the
/// deadline with no command at all: the loop is stopped (by dropping it) at the
/// deadline exactly, and the desk is already empty.
#[tokio::test(start_paused = true)]
async fn an_idle_running_owner_destroys_a_held_reply_at_its_deadline() {
    for (stop, held) in [("2030-02-13T09:59:59Z", 1), (DEADLINE, 0)] {
        let mut b = bench("idle");
        b.hold("req-b1").await;
        let clock = b.clock;
        let wait = (at(stop) - clock.now()).try_into().unwrap();
        // The console has a command far in the future, so the loop would go on.
        let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
        let stopped = tokio::time::timeout(wait, b.run(far)).await;
        assert!(stopped.is_err(), "the loop ended by itself");
        assert_eq!(clock.now(), at(stop));
        assert_eq!(b.owner.held().count(), held, "at {stop}");
        assert!(b.out().is_empty());
    }
}

/// Nothing happens, the relay is silent, and a question from a share reaches its end: it is
/// ended then, once.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test(start_paused = true)]
async fn an_idle_running_owner_ends_a_share_s_question_on_time() {
    let mut b = bench("idle-share");
    let end = at("2030-02-12T11:00:00Z");
    b.wire.borrow_mut().share_ends = Some(end);
    b.run(vec![("2030-02-12T12:00:00Z", Command::Stop)]).await;
    assert_eq!(b.wire.borrow().share_ended_at, [end]);
}

/// The relay stops answering. In each case the held replies are gone at the deadline,
/// nothing was sent, and the owner's commands were still served:
/// - a hand-over (after approval) that never finishes: cut off at the deadline, and
///   reported to the owner as interrupted;
/// - a delivery of stored ciphertext that never finishes;
/// - news from the relay whose taking-in never finishes: the loop cannot be asked
///   anything meanwhile, so it is stopped from outside one second after the deadline.
#[tokio::test(start_paused = true)]
async fn deadlines_are_kept_while_the_relay_stalls() {
    // Hand-over and delivery stall.
    let mut b = bench("stall-commit");
    let revision = b.hold("req-b1").await;
    b.hold("req-b2").await;
    {
        let mut wire = b.wire.borrow_mut();
        wire.stalled = true;
        wire.stored_until = Some(at("2030-02-12T12:00:00Z"));
    }
    let answers = b
        .run(vec![
            (
                "2030-02-12T11:00:00Z",
                Command::Approve {
                    key: key("req-b1"),
                    revision,
                },
            ),
            ("2030-02-13T10:00:01Z", Command::Held),
            ("2030-02-13T11:00:00Z", Command::Stop),
        ])
        .await;
    // The command itself does not wait for the relay: the decision is recorded at
    // once. The hand-over that follows never finishes, and the reply is destroyed at
    // its deadline like the one nobody touched.
    assert!(
        matches!(answers[0], (when, Outcome::Decided) if when == at("2030-02-12T11:00:00Z")),
        "{answers:?}"
    );
    assert_eq!(
        b.settled,
        [
            (at(DEADLINE), key("req-b1"), Released::Discarded),
            (at(DEADLINE), key("req-b2"), Released::Discarded),
        ]
    );
    assert!(matches!(&answers[1].1, Outcome::Held(held) if held.is_empty()));
    assert!(b.out().is_empty());
    assert_eq!(b.wire.borrow().delivered, 0, "the stand-in did deliver");
    // The stored ciphertext was deleted at its own deadline, in the middle of the
    // hand-over that never finished.
    assert_eq!(b.wire.borrow().pruned_at, [at("2030-02-12T12:00:00Z")]);

    // Taking in stalls for ever.
    let mut b = bench("stall-take-in");
    b.hold("req-b1").await;
    {
        let mut wire = b.wire.borrow_mut();
        wire.take_in_stalled = true;
        wire.news.push_back((Vec::new(), false));
        wire.stored_until = Some(at("2030-02-12T12:00:00Z"));
    }
    let clock = b.clock;
    let wait = (at("2030-02-13T10:00:01Z") - clock.now())
        .try_into()
        .unwrap();
    let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
    assert!(tokio::time::timeout(wait, b.run(far)).await.is_err());
    assert!(
        b.wire.borrow().news.is_empty(),
        "the news was never taken up: the stall was not exercised"
    );
    assert_eq!(b.owner.held().count(), 0, "held past its deadline");
    assert!(b.out().is_empty());
    assert_eq!(
        b.wire.borrow().pruned_at,
        [at("2030-02-12T12:00:00Z")],
        "stored ciphertext was not deleted by the timer while taking in was stuck"
    );
}

/// The queue is empty when the owner turns to the relay. Then a request comes in and is
/// refused, and its refusal is stored as ciphertext because the relay does not take it:
/// delivery hangs. The timer was armed when nothing was stored, and still deletes the
/// entry at its deadline. Meanwhile listening goes on: a second request, which the
/// relay has later, is received and held while the delivery is still stuck.
#[tokio::test(start_paused = true)]
async fn ciphertext_stored_during_a_step_is_deleted_on_time_and_does_not_stop_listening() {
    let mut b = bench("stored-mid-step");
    let mut refused = billing("req-a1");
    refused["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("activity.query");
    {
        let mut wire = b.wire.borrow_mut();
        assert!(wire.stored_until.is_none(), "the queue must start empty");
        wire.deliver_stalled = true;
        wire.refusals_stored_until = Some(at("2030-02-12T12:00:00Z"));
        wire.later
            .push_back((at("2030-02-12T10:30:00Z"), vec![refused], false));
        wire.later
            .push_back((at("2030-02-12T11:00:00Z"), vec![billing("req-b2")], false));
    }
    let answers = b
        .run(vec![
            ("2030-02-12T11:00:05Z", Command::Held),
            ("2030-02-12T11:59:59Z", Command::Stop),
        ])
        .await;
    assert_eq!(b.out(), [Out::Refusal("req-a1".into())]);
    assert!(
        matches!(&answers[0].1, Outcome::Held(held) if held == &[key("req-b2")]),
        "the second request was not received while delivery was stuck: {answers:?}"
    );
    assert!(b.wire.borrow().pruned_at.is_empty(), "positive control");
    assert_eq!(b.wire.borrow().delivered, 0, "the stand-in did deliver");

    // The same loop again, across the deadline.
    b.run(vec![("2030-02-12T12:00:01Z", Command::Stop)]).await;
    assert_eq!(b.wire.borrow().pruned_at, [at("2030-02-12T12:00:00Z")]);

    // The case in which the timer was armed with nothing held and nothing stored: the
    // taking-in of news itself stores ciphertext and then waits for the relay for
    // ever. The entry is still deleted at its deadline. Each run is a fresh owner, so
    // the deadline is crossed in the same step in which the entry appeared.
    for (stop, pruned) in [
        ("2030-02-12T11:59:59Z", vec![]),
        ("2030-02-12T12:00:01Z", vec![at("2030-02-12T12:00:00Z")]),
    ] {
        let mut b = bench("stored-inside-a-step");
        {
            let mut wire = b.wire.borrow_mut();
            wire.take_in_stores_until = Some(at("2030-02-12T12:00:00Z"));
            wire.take_in_stalled = true;
            wire.later
                .push_back((at("2030-02-12T10:30:00Z"), Vec::new(), false));
        }
        assert!(b.wire.borrow().stored_until.is_none() && b.owner.held().count() == 0);
        let wait = (at(stop) - b.clock.now()).try_into().unwrap();
        let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
        assert!(tokio::time::timeout(wait, b.run(far)).await.is_err());
        assert_eq!(b.wire.borrow().pruned_at, pruned, "at {stop}");
        assert_eq!(
            b.wire.borrow().stored_until.is_some(),
            pruned.is_empty(),
            "at {stop}"
        );
    }
}

/// A pairing is halted by something found while news is being taken in, and the
/// taking-in then waits for the relay for ever. The held reply of that pairing and the
/// ciphertext stored for it are gone at that moment, although both had a day to go.
/// One second earlier both are still there (positive control).
#[tokio::test(start_paused = true)]
async fn a_halt_found_while_taking_in_clears_the_desk_and_the_store_at_once() {
    for (stop, held, stored) in [
        ("2030-02-12T10:59:59Z", 1, true),
        ("2030-02-12T11:00:05Z", 0, false),
    ] {
        let mut b = bench("halt-mid-step");
        b.hold("req-b1").await;
        {
            let mut wire = b.wire.borrow_mut();
            wire.stored_until = Some(at(DEADLINE));
            wire.take_in_stalled = true;
            wire.later
                .push_back((at("2030-02-12T11:00:00Z"), Vec::new(), true));
        }
        let clock = b.clock;
        let wait = (at(stop) - clock.now()).try_into().unwrap();
        let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
        assert!(tokio::time::timeout(wait, b.run(far)).await.is_err());
        assert_eq!(b.owner.held().count(), held, "at {stop}");
        assert_eq!(b.wire.borrow().stored_until.is_some(), stored, "at {stop}");
        if !stored {
            assert_eq!(b.wire.borrow().pruned_at, [at("2030-02-12T11:00:00Z")]);
            assert!(b.out().is_empty());
        }
    }
}

/// A command that is cut off for a deadline is reported for what it is. Cut off before
/// the reply's bytes were read: "interrupted", the reply is still held (shown by
/// `deadlines_are_kept_while_the_relay_stalls` and the test below). Cut off after: the
/// reply has left the desk and may be on its way, and the owner is told exactly that,
/// not that nothing was handed over.
#[tokio::test(start_paused = true)]
async fn a_command_cut_off_after_the_hand_over_is_not_reported_as_nothing_sent() {
    let mut b = bench("cut-after");
    let revision = b.hold("req-b1").await;
    b.hold("req-b2").await;
    b.wire.borrow_mut().stalled_after_reading = true;
    let answers = b
        .run(vec![
            (
                "2030-02-12T11:00:00Z",
                Command::Approve {
                    key: key("req-b1"),
                    revision,
                },
            ),
            ("2030-02-13T10:00:01Z", Command::Held),
            ("2030-02-13T11:00:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Decided), "{answers:?}");
    // The transport had taken the reply and never finished: the hand-over was cut off ten
    // seconds after the deadline (G12a). The console is told that the outcome is uncertain,
    // not that it was discarded.
    let when = at(DEADLINE) + Duration::seconds(10);
    assert!(
        b.settled
            .contains(&(when, key("req-b1"), Released::Uncertain)),
        "{:?}",
        b.settled
    );
    assert!(!b
        .settled
        .iter()
        .any(|(_, k, r)| k == &key("req-b1") && *r != Released::Uncertain));
    assert!(b.owner.review(&key("req-b1")).is_err(), "offered again");
}

/// The hand-over of one approved reply never finishes (the relay does not answer for
/// that pairing's preparation), while the relay otherwise works. The owner's loop goes
/// on receiving: a request that arrives later is taken in, answered and sent while the
/// first hand-over is still stuck; and a command is served at once.
#[tokio::test(start_paused = true)]
async fn receiving_goes_on_while_a_hand_over_is_stuck() {
    let mut b = bench("stuck-hand-over");
    let revision = b.hold("req-b1").await;
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    {
        let mut wire = b.wire.borrow_mut();
        wire.stalled_for = Some("req-b1".into());
        wire.later
            .push_back((at("2030-02-12T11:30:00Z"), vec![ordinary], false));
    }
    let answers = b
        .run(vec![
            (
                "2030-02-12T11:00:00Z",
                Command::Approve {
                    key: key("req-b1"),
                    revision,
                },
            ),
            ("2030-02-12T11:30:05Z", Command::Held),
            ("2030-02-12T12:00:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Decided));
    assert!(
        matches!(&answers[1], (when, Outcome::Held(held)) if *when == at("2030-02-12T11:30:05Z") && held == &[key("req-b1")]),
        "{answers:?}"
    );
    // Positive control: the stuck reply did not go out. The later one did, when it came.
    assert_eq!(b.out(), [Out::Reply("req-f1".into())]);
    assert_eq!(
        b.settled,
        [(at("2030-02-12T11:30:00Z"), key("req-f1"), Released::Sent)]
    );
}

/// Once the transport has taken an approved reply's bytes, the rest of the hand-over
/// is local and is finished even though news and a command arrive meanwhile: the reply
/// is sent, not lost as uncertain. Here that local work takes two seconds, news comes
/// one second in and a command half a second later.
#[tokio::test(start_paused = true)]
async fn a_hand_over_past_the_take_is_not_dropped_for_news_or_commands() {
    let mut b = bench("past-the-take");
    let revision = b.hold("req-b1").await;
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    {
        let mut wire = b.wire.borrow_mut();
        wire.slow_after_reading = Some(std::time::Duration::from_secs(2));
        wire.later
            .push_back((at("2030-02-12T11:00:01Z"), vec![ordinary], false));
    }
    let answers = b
        .run(vec![
            (
                "2030-02-12T11:00:00Z",
                Command::Approve {
                    key: key("req-b1"),
                    revision,
                },
            ),
            ("2030-02-12T11:00:01.500Z", Command::Held),
            ("2030-02-12T11:01:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Decided));
    let first = b
        .settled
        .iter()
        .find(|(_, k, _)| k == &key("req-b1"))
        .cloned()
        .expect("nothing was reported for the approved reply");
    assert_eq!(first.2, Released::Sent, "{:?}", b.settled);
    assert!(b.out().contains(&Out::Reply("req-b1".into())));
    // The news and the command were served after it, not lost.
    assert!(
        b.out().contains(&Out::Reply("req-f1".into())),
        "{:?}",
        b.out()
    );
    assert!(answers.iter().any(|(_, o)| matches!(o, Outcome::Held(_))));
}

/// The same, with the competitor already there in the very poll in which the take
/// happens: news waiting at the relay, and an earlier outcome of the same pass over
/// the desk (a first approved reply that was just sent). Neither may drop the second
/// hand-over once its bytes are taken.
#[tokio::test(start_paused = true)]
async fn a_hand_over_taken_in_the_same_poll_as_a_ready_event_is_finished() {
    let mut b = bench("same-poll");
    let first = b.hold("req-b1").await;
    let second = b.hold("req-b2").await;
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    // Both are approved before the loop runs; the relay cannot take commits yet.
    b.wire.borrow_mut().down = true;
    assert!(b.owner.approve(&key("req-b1"), first).await.is_err());
    assert!(b.owner.approve(&key("req-b2"), second).await.is_err());
    {
        let mut wire = b.wire.borrow_mut();
        wire.down = false;
        // The second hand-over takes its bytes and then needs a second of local work.
        wire.slow_for = Some(("req-b2".into(), std::time::Duration::from_secs(1)));
        // News is already waiting when the loop starts.
        wire.news.push_back((vec![ordinary], false));
    }
    b.run(vec![("2030-02-12T10:05:00Z", Command::Stop)]).await;
    for id in ["req-b1", "req-b2"] {
        let outcome = b.settled.iter().find(|(_, k, _)| k == &key(id)).cloned();
        assert_eq!(
            outcome.map(|(_, _, r)| r),
            Some(Released::Sent),
            "{id}: {:?}",
            b.settled
        );
    }
    assert!(
        b.out().contains(&Out::Reply("req-f1".into())),
        "the news was lost"
    );
}

/// A revocation that the owner has already typed wins over a hand-over that has not
/// started yet: an approved reply waits because the transport was down; the transport
/// is back and the owner's `revoke` is ready at the very first poll of the loop.
/// Nothing is sent and the reply is destroyed with its pairing.
#[tokio::test(start_paused = true)]
async fn a_ready_revocation_comes_before_a_new_hand_over() {
    let mut b = bench("ready-revoke");
    let revision = b.hold("req-b1").await;
    b.wire.borrow_mut().down = true;
    assert!(b.owner.approve(&key("req-b1"), revision).await.is_err());
    b.wire.borrow_mut().down = false;
    let answers = b
        .run(vec![
            ("2030-02-12T10:01:00Z", Command::Revoke(PEER.into())),
            ("2030-02-12T10:02:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Done), "{answers:?}");
    assert!(
        b.out().is_empty(),
        "sent before the revocation: {:?}",
        b.out()
    );
    assert_eq!(b.owner.held().count(), 0);
}

/// Two approved replies wait for a transport that comes back; each takes two seconds
/// of local work after its take. A revoke is typed one second into the first. The
/// first, already taken, is finished and sent; then the revoke comes before the second
/// is taken, so the second is destroyed with its pairing and never sent.
#[tokio::test(start_paused = true)]
async fn a_revoke_during_one_hand_over_comes_before_the_next() {
    let mut b = bench("revoke-between");
    let first = b.hold("req-b1").await;
    let second = b.hold("req-b2").await;
    b.wire.borrow_mut().down = true;
    assert!(b.owner.approve(&key("req-b1"), first).await.is_err());
    assert!(b.owner.approve(&key("req-b2"), second).await.is_err());
    {
        let mut wire = b.wire.borrow_mut();
        wire.down = false;
        wire.slow_after_reading = Some(std::time::Duration::from_secs(2));
    }
    let answers = b
        .run(vec![
            ("2030-02-12T10:01:01Z", Command::Revoke(PEER.into())),
            ("2030-02-12T10:02:00Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(&answers[0], (when, Outcome::Done) if *when <= at("2030-02-12T10:01:02Z")),
        "the revoke waited for more than the hand-over under way: {answers:?}"
    );
    assert_eq!(b.out().len(), 1, "both were sent: {:?}", b.out());
    assert_eq!(b.owner.held().count(), 0);
}

fn question(id: &str, expires: &str) -> Value {
    json!({
        "messageId": id, "role": "ROLE_USER", "parts": [{ "text": "synthetic question" }],
        "extensions": ["urn:agent-inbox:v0:request"],
        "metadata": { "urn:agent-inbox:v0:request": {
            "type": "fact.lookup", "project": PROJECT,
            "createdAt": START, "expiresAt": expires,
        }},
    })
}

fn answer_to(pairing: &str, id: &str) -> agent_inbox::owner::Arrival {
    agent_inbox::owner::Arrival {
        pairing_id: pairing.into(),
        in_reply_to: id.into(),
        task: Some(json!({ "metadata": {} })),
    }
}

/// Only an answer to a question this owner asked that peer, while the question is
/// live, reaches the console, and only once. Unsolicited answers, answers from another
/// pairing, a second answer to the same question, and an answer after the question's
/// deadline are dropped unseen.
#[tokio::test(start_paused = true)]
async fn only_answers_to_live_questions_of_this_owner_reach_the_console() {
    let mut b = bench("solicited");
    {
        let mut wire = b.wire.borrow_mut();
        wire.later
            .push_back((at("2030-02-12T10:02:00Z"), Vec::new(), false));
        wire.later
            .push_back((at("2030-02-12T10:40:00Z"), Vec::new(), false));
    }
    let wire = b.wire.clone();
    let clock = b.clock;
    let answers = tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:01:30Z").await;
                {
                    let mut w = wire.borrow_mut();
                    w.arrivals.push(answer_to(PEER, "req-q1"));
                    w.arrivals.push(answer_to(PEER, "req-never-asked"));
                    w.arrivals.push(answer_to("pairing-0002", "req-q1"));
                    w.arrivals.push(answer_to(PEER, "req-q1"));
                }
                clock.go_to("2030-02-12T10:39:00Z").await;
                // After req-q2's deadline (10:30).
                wire.borrow_mut().arrivals.push(answer_to(PEER, "req-q2"));
            });
            b.run(vec![
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-q1", "2030-02-12T11:00:00Z"),
                    },
                ),
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-q2", "2030-02-12T10:30:00Z"),
                    },
                ),
                ("2030-02-12T10:41:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    assert!(
        answers.iter().all(|(_, o)| matches!(o, Outcome::Done)),
        "{answers:?}"
    );
    let seen: Vec<(String, String)> = b
        .arrived
        .iter()
        .map(|a| (a.pairing_id.clone(), a.in_reply_to.clone()))
        .collect();
    assert_eq!(seen, [(PEER.to_owned(), "req-q1".to_owned())]);
}

/// What closing the inbox would lose: each question of the owner's own, from the moment it is
/// asked until it is answered, its time is over, or its pairing is ended.
#[tokio::test(start_paused = true)]
async fn a_summary_names_the_questions_that_can_still_be_answered() {
    let mut b = bench("summary-open");
    for look in ["2030-02-12T10:02:00Z", "2030-02-12T10:40:00Z"] {
        let news = (at(look), Vec::new(), false);
        b.wire.borrow_mut().later.push_back(news);
    }
    let wire = b.wire.clone();
    let clock = b.clock;
    let ask = |id: &str, until: &str| Command::Ask {
        pairing_id: PEER.into(),
        message: question(id, until),
    };
    let answers = tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:01:30Z").await;
                wire.borrow_mut().arrivals.push(answer_to(PEER, "req-q1"));
            });
            b.run(vec![
                ("2030-02-12T10:01:00Z", Command::Summary),
                (
                    "2030-02-12T10:01:00Z",
                    ask("req-q1", "2030-02-12T11:00:00Z"),
                ),
                (
                    "2030-02-12T10:01:00Z",
                    ask("req-q2", "2030-02-12T10:30:00Z"),
                ),
                (
                    "2030-02-12T10:01:00Z",
                    ask("req-q3", "2030-02-12T12:00:00Z"),
                ),
                ("2030-02-12T10:01:10Z", Command::Summary),
                ("2030-02-12T10:02:30Z", Command::Summary),
                ("2030-02-12T10:30:00Z", Command::Summary),
                ("2030-02-12T10:31:00Z", Command::Revoke(PEER.into())),
                ("2030-02-12T10:32:00Z", Command::Summary),
                ("2030-02-12T10:41:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    assert_eq!(
        b.open,
        [
            vec![] as Vec<&str>,
            vec!["req-q1", "req-q2", "req-q3"],
            vec!["req-q2", "req-q3"],
            vec!["req-q3"],
            vec![]
        ],
        "{answers:?}"
    );
}

/// A question that is stored and that the relay has not confirmed is told as such, right after
/// it is told as committed, and then once that the relay has it: as soon as that is known, with
/// nothing else to wake the loop. Nothing more is said of the way of one that is answered or
/// whose time runs out meanwhile, or of one that the relay had at once. In the end the line is
/// asked about none of them.
#[tokio::test(start_paused = true)]
async fn a_question_the_relay_has_not_confirmed_is_told_and_then_its_confirmation() {
    use agent_inbox::owner::{ReplyEnd, ReplyFate};
    let mut b = bench("question-way");
    let until = "2030-02-12T10:30:00Z";
    for id in ["req-q1", "req-q2", "req-q3"] {
        let way = ReplyFate::OnItsWay(at(until));
        b.wire.borrow_mut().ways.insert(id.into(), way);
    }
    let (wire, clock) = (b.wire.clone(), b.clock);
    let ask = |id: &str| {
        let message = question(id, until);
        let pairing_id = PEER.into();
        let ask = Command::Ask {
            pairing_id,
            message,
        };
        ("2030-02-12T10:01:00Z", ask)
    };
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:01:30Z").await;
                {
                    let mut w = wire.borrow_mut();
                    let relayed = ReplyFate::Ended(ReplyEnd::Relayed);
                    w.ways.insert("req-q1".into(), relayed);
                    w.version.send_modify(|v| *v += 1);
                }
                clock.go_to("2030-02-12T10:02:00Z").await;
                let mut w = wire.borrow_mut();
                w.arrivals.push(answer_to(PEER, "req-q2"));
                w.news.push_back((Vec::new(), false));
            });
            let mut todo = Vec::from(["req-q1", "req-q2", "req-q3", "req-q4"].map(ask));
            todo.push(("2030-02-12T10:01:50Z", Command::Summary));
            todo.push(("2030-02-12T10:31:00Z", Command::Stop));
            b.run(todo).await
        })
        .await;
    let told: Vec<&str> = b.order.iter().map(String::as_str).collect();
    let of = |id: &str| -> Vec<&str> {
        let of = told.iter().filter(|said| said.contains(id));
        of.copied().collect()
    };
    let waits = |id: &str| format!("waits:{id} until 10:30:00.0");
    let (w1, w2, w3) = (waits("req-q1"), waits("req-q2"), waits("req-q3"));
    assert_eq!(
        of("req-q1")[..3],
        ["committed:req-q1", &w1, "relayed:req-q1"]
    );
    assert_eq!(of("req-q2"), ["committed:req-q2", &w2, "arrived:req-q2"]);
    assert_eq!(of("req-q3"), ["committed:req-q3", &w3, "closed:req-q3"]);
    assert_eq!(of("req-q4")[0], "committed:req-q4");
    assert!(!told.contains(&"waits:req-q4") && !told.contains(&"relayed:req-q4"));
    // Before the command that came 20 seconds after it.
    let relayed = told.iter().position(|said| *said == "relayed:req-q1");
    let answers = told
        .iter()
        .enumerate()
        .filter(|(_, said)| **said == "answer");
    assert!(relayed < answers.map(|(i, _)| i).nth(4), "{told:?}");
    let mut forgotten = b.wire.borrow().forgotten.clone();
    forgotten.sort();
    assert_eq!(forgotten, ["req-q1", "req-q2", "req-q3", "req-q4"]);
}

/// An answer that arrives while the question's commit is still being repeated (the
/// first commit went through, the loop was interrupted before it noted that) is still
/// an answer to a question this owner asked: it reaches the console.
#[tokio::test(start_paused = true)]
async fn an_answer_before_the_commit_is_noted_still_reaches_the_console() {
    let mut b = bench("answer-early");
    // The relay does not take the owner's requests; the answer arrives anyway (as it
    // would if an earlier commit had gone through).
    b.wire.borrow_mut().requests_down = true;
    let wire = b.wire.clone();
    let clock = b.clock;
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:01:30Z").await;
                let mut w = wire.borrow_mut();
                w.arrivals.push(answer_to(PEER, "req-q1"));
                w.news.push_back((Vec::new(), false));
            });
            b.run(vec![
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-q1", "2030-02-12T11:00:00Z"),
                    },
                ),
                ("2030-02-12T10:03:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    assert_eq!(b.arrived.len(), 1, "the answer was dropped as unsolicited");
}

/// A question that cannot be committed yet ("not now", as while a pairing is still
/// joining its room) is tried again on later turns and committed once that works. The
/// owner is told it is committed (the terminal's "Asked as") only then, and once; never
/// before, and never as not sent.
#[tokio::test(start_paused = true)]
async fn a_question_is_reported_committed_only_once_it_is() {
    let mut b = bench("question-committed");
    b.wire.borrow_mut().requests_down = true;
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:00Z",
                Command::Ask {
                    pairing_id: PEER.into(),
                    message: question("req-q2", "2030-02-12T10:30:00Z"),
                },
            ),
            ("2030-02-12T10:02:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Done));
    assert!(b.committed.is_empty(), "told before it was committed");
    assert!(b.unsent.is_empty(), "{:?}", b.unsent);
    assert_eq!(
        b.owner.pending_questions(),
        1,
        "dropped while it could still go"
    );
    b.wire.borrow_mut().requests_down = false;
    // A turn of the loop (any command) tries the waiting question again.
    b.run(vec![
        ("2030-02-12T10:05:00Z", Command::Held),
        ("2030-02-12T10:05:01Z", Command::Stop),
    ])
    .await;
    assert_eq!(
        b.committed,
        [(PEER.to_owned(), "req-q2".to_owned())],
        "committed, and told once"
    );
    assert!(b.unsent.is_empty(), "{:?}", b.unsent);
    assert_eq!(
        b.wire.borrow().asked,
        [(PEER.to_owned(), "req-q2".to_owned())]
    );
    b.run(vec![("2030-02-12T10:06:00Z", Command::Stop)]).await;
    assert!(b.committed.is_empty(), "told twice");
}

/// Decision 015, 5: a question that was sent and never answered goes at its deadline, and
/// one whose pairing ends goes with it; the console is told each once, as closed (so that
/// it forgets the text it kept), never as not sent or not known.
#[tokio::test(start_paused = true)]
async fn a_sent_question_that_goes_unanswered_is_closed_for_the_console() {
    let mut b = bench("question-closed");
    b.run(vec![
        (
            "2030-02-12T10:01:00Z",
            Command::Ask {
                pairing_id: PEER.into(),
                message: question("req-c1", "2030-02-12T10:10:00Z"),
            },
        ),
        ("2030-02-12T10:02:00Z", Command::Held),
        ("2030-02-12T10:03:00Z", Command::Stop),
    ])
    .await;
    assert_eq!(b.committed, [(PEER.to_owned(), "req-c1".to_owned())]);
    // Past its deadline, with no answer: closed, once.
    b.run(vec![
        ("2030-02-12T10:20:00Z", Command::Held),
        ("2030-02-12T10:21:00Z", Command::Stop),
    ])
    .await;
    // Its deadline passed while the pairing was there: told as timed out.
    assert_eq!(b.closed, [(PEER.to_owned(), "req-c1".to_owned(), true)]);
    assert!(b.unsent.is_empty(), "{:?}", b.unsent);
    assert!(b.uncertain.is_empty(), "{:?}", b.uncertain);
    // A second one, sent, then its pairing is revoked: closed too.
    b.run(vec![
        (
            "2030-02-12T10:22:00Z",
            Command::Ask {
                pairing_id: PEER.into(),
                message: question("req-c2", "2030-02-12T12:00:00Z"),
            },
        ),
        ("2030-02-12T10:23:00Z", Command::Held),
        ("2030-02-12T10:24:00Z", Command::Revoke(PEER.into())),
        ("2030-02-12T10:25:00Z", Command::Held),
        ("2030-02-12T10:26:00Z", Command::Stop),
    ])
    .await;
    // Gone with its pairing: not told as timed out.
    assert!(
        b.closed
            .iter()
            .any(|(_, r, timed_out)| r == "req-c2" && !timed_out),
        "{:?}",
        b.closed
    );
    assert_eq!(
        b.closed.iter().filter(|(_, r, _)| r == "req-c1").count(),
        1,
        "told twice"
    );
    assert!(b.unsent.is_empty(), "{:?}", b.unsent);
    assert!(b.uncertain.is_empty(), "{:?}", b.uncertain);
}

/// #111: a question still waiting to be committed goes at its deadline even while news
/// is being taken in (a separate path in the loop), and the owner is told it was not
/// sent. Taking in is held past the deadline; the relay does not take the question.
#[tokio::test(start_paused = true)]
async fn a_question_that_expires_while_news_is_taken_in_is_reported() {
    let mut b = bench("ask-expires-in-news");
    {
        let mut wire = b.wire.borrow_mut();
        wire.requests_down = true;
        wire.take_in_stalled = true;
        wire.later
            .push_back((at("2030-02-12T10:05:00Z"), Vec::new(), false));
    }
    let (wire, clock) = (b.wire.clone(), b.clock);
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:15:00Z").await;
                wire.borrow_mut().take_in_stalled = false;
            });
            b.run(vec![
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-n1", "2030-02-12T10:10:00Z"),
                    },
                ),
                ("2030-02-12T10:20:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    assert_eq!(
        b.unsent,
        [(
            PEER.to_owned(),
            "req-n1".to_owned(),
            "its deadline passed before it could be sent".to_owned()
        )]
    );
    assert!(b.committed.is_empty() && b.uncertain.is_empty());
    assert_eq!(b.owner.pending_questions(), 0);
}

/// #111: "Asked as" (the console's `committed`) comes before the answer to the same
/// question, also when the question is committed in a turn that then takes in the
/// answer; and a stop right after a commit still tells it.
#[tokio::test(start_paused = true)]
async fn a_commit_is_told_before_its_answer_and_before_a_stop() {
    let mut b = bench("ask-order");
    let (wire, clock) = (b.wire.clone(), b.clock);
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:02:00Z").await;
                let mut wire = wire.borrow_mut();
                wire.arrivals.push(reply_to("req-o1", "answer"));
                wire.news.push_back((vec![], false));
            });
            b.run(vec![
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-o1", "2030-02-12T10:30:00Z"),
                    },
                ),
                ("2030-02-12T10:05:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    let place = |entry: &str| b.order.iter().position(|e| e == entry);
    let (done, committed, arrived) = (
        place("answer").expect("no Done"),
        place("committed:req-o1").expect("never told committed"),
        place("arrived:req-o1").expect("the answer did not arrive"),
    );
    assert!(done < committed && committed < arrived, "{:?}", b.order);

    // A stop right after the commit: told before the loop returns.
    let mut b = bench("ask-stop");
    b.run(vec![
        (
            "2030-02-12T10:01:00Z",
            Command::Ask {
                pairing_id: PEER.into(),
                message: question("req-o2", "2030-02-12T10:30:00Z"),
            },
        ),
        ("2030-02-12T10:01:01Z", Command::Stop),
    ])
    .await;
    assert_eq!(
        b.committed,
        [(PEER.to_owned(), "req-o2".to_owned())],
        "{:?}",
        b.order
    );
}

/// #111: a question whose commit may have got past the queue is never reported as "not
/// sent" when it then goes at its deadline: it is reported as not known. Two ways: the
/// commit's outcome was uncertain, or the commit was still under way (here held) when
/// the deadline ended it. Control: a question the relay never took is "not sent" (see
/// an_unsent_question_is_dropped_at_its_deadline_and_open_questions_are_bounded).
#[tokio::test(start_paused = true)]
async fn a_question_that_may_have_been_sent_is_not_reported_unsent() {
    for (case, uncertain, stalled) in [("uncertain", true, false), ("held", false, true)] {
        let mut b = bench(&format!("ask-maybe-{case}"));
        {
            let mut wire = b.wire.borrow_mut();
            wire.requests_uncertain = uncertain;
            wire.request_stalled = stalled;
        }
        b.run(vec![
            (
                "2030-02-12T10:01:00Z",
                Command::Ask {
                    pairing_id: PEER.into(),
                    message: question("req-m1", "2030-02-12T10:10:00Z"),
                },
            ),
            ("2030-02-12T10:12:00Z", Command::Stop),
        ])
        .await;
        assert!(b.unsent.is_empty(), "{case}: {:?}", b.unsent);
        assert!(b.committed.is_empty(), "{case}: {:?}", b.committed);
        assert_eq!(
            b.uncertain,
            [(
                PEER.to_owned(),
                "req-m1".to_owned(),
                "its deadline passed".to_owned()
            )],
            "{case}"
        );
        assert_eq!(b.owner.pending_questions(), 0, "{case}");
    }
}

/// #111: a reply proves that its question reached the peer. A question whose commit was
/// uncertain, and so is still being tried, is settled by its reply: it is told as
/// committed before the reply is shown, and it is never tried again or reported as not
/// known afterwards.
#[tokio::test(start_paused = true)]
async fn a_reply_settles_a_question_whose_commit_was_uncertain() {
    let mut b = bench("ask-reply-settles");
    b.wire.borrow_mut().requests_uncertain = true;
    let (wire, clock) = (b.wire.clone(), b.clock);
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:02:00Z").await;
                let mut wire = wire.borrow_mut();
                wire.arrivals.push(reply_to("req-r1", "answer"));
                wire.news.push_back((vec![], false));
            });
            b.run(vec![
                (
                    "2030-02-12T10:01:00Z",
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-r1", "2030-02-12T10:10:00Z"),
                    },
                ),
                ("2030-02-12T10:05:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    let place = |entry: &str| b.order.iter().position(|e| e == entry);
    let committed = place("committed:req-r1").expect("not settled by its reply");
    let arrived = place("arrived:req-r1").expect("the reply was not shown");
    assert!(committed < arrived, "{:?}", b.order);
    assert_eq!(b.owner.pending_questions(), 0, "still being tried");

    // Past its deadline, with the relay taking commits again: no retry, no report.
    b.wire.borrow_mut().requests_uncertain = false;
    b.run(vec![
        ("2030-02-12T10:08:00Z", Command::Held),
        ("2030-02-12T10:12:00Z", Command::Stop),
    ])
    .await;
    assert!(
        b.wire.borrow().asked.is_empty(),
        "tried again after its reply"
    );
    assert!(
        b.committed.is_empty() && b.uncertain.is_empty() && b.unsent.is_empty(),
        "{:?}",
        b.order
    );
}

/// A question that cannot be committed while the relay is down waits in memory only
/// until its deadline: then it is gone, also while the relay is still down, and it is
/// not sent when the relay comes back. The number of open questions is bounded.
#[tokio::test(start_paused = true)]
async fn an_unsent_question_is_dropped_at_its_deadline_and_open_questions_are_bounded() {
    let mut b = bench("question-deadline");
    b.wire.borrow_mut().requests_down = true;
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:00Z",
                Command::Ask {
                    pairing_id: PEER.into(),
                    message: question("req-q1", "2030-02-12T10:10:00Z"),
                },
            ),
            ("2030-02-12T10:02:00Z", Command::Held),
            ("2030-02-12T10:11:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Done));
    assert_eq!(b.owner.pending_questions(), 0, "kept past its deadline");
    // The owner is told: never committed, and not sent, with the reason.
    assert!(b.committed.is_empty(), "{:?}", b.committed);
    assert_eq!(
        b.unsent,
        [(
            PEER.to_owned(),
            "req-q1".to_owned(),
            "its deadline passed before it could be sent".to_owned()
        )]
    );
    b.wire.borrow_mut().requests_down = false;
    assert!(run_until(&mut b, "2030-02-12T10:20:00Z").await);
    assert!(b.wire.borrow().asked.is_empty(), "sent after its deadline");

    // The bound.
    let mut b = bench("question-bound");
    b.wire.borrow_mut().requests_down = true;
    let max = agent_inbox::owner::MAX_QUESTIONS;
    let commands: Vec<(String, Command)> = (0..=max)
        .map(|n| {
            (
                "2030-02-12T10:01:00Z".to_owned(),
                Command::Ask {
                    pairing_id: PEER.into(),
                    message: question(&format!("req-{n}"), "2030-02-12T11:00:00Z"),
                },
            )
        })
        .collect();
    let mut script: Vec<(&str, Command)> = commands
        .iter()
        .map(|(t, c)| (t.as_str(), clone_ask(c)))
        .collect();
    script.push(("2030-02-12T10:02:00Z", Command::Stop));
    let answers = b.run(script).await;
    assert_eq!(answers.len(), max + 1);
    assert!(answers[..max]
        .iter()
        .all(|(_, o)| matches!(o, Outcome::Done)));
    assert!(
        matches!(answers[max].1, Outcome::Failed(_)),
        "beyond the bound"
    );
    assert_eq!(b.owner.pending_questions(), max);
}

/// One open question per (pairing, request ID): asking again under an ID that is still
/// open, or with no usable ID at all, is refused, so repeated input cannot grow the
/// questions held in memory past the bound, here while the relay takes nothing.
#[tokio::test(start_paused = true)]
async fn a_question_needs_a_new_usable_id() {
    let mut b = bench("question-ids");
    b.wire.borrow_mut().requests_down = true;
    let mut no_id = question("req-x", "2030-02-12T11:00:00Z");
    no_id.as_object_mut().unwrap().remove("messageId");
    let ask = |message: Value| Command::Ask {
        pairing_id: PEER.into(),
        message,
    };
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:00Z",
                ask(question("req-dup", "2030-02-12T11:00:00Z")),
            ),
            (
                "2030-02-12T10:01:00Z",
                ask(question("req-dup", "2030-02-12T11:00:00Z")),
            ),
            (
                "2030-02-12T10:01:00Z",
                ask(question("req-dup", "2030-02-12T11:30:00Z")),
            ),
            ("2030-02-12T10:01:00Z", ask(no_id)),
            (
                "2030-02-12T10:01:00Z",
                ask(question("not a usable id", "2030-02-12T11:00:00Z")),
            ),
            ("2030-02-12T10:02:00Z", Command::Stop),
        ])
        .await;
    assert!(matches!(answers[0].1, Outcome::Done), "{answers:?}");
    // The same ID again: still open. No usable ID: refused.
    for (_, outcome) in &answers[1..3] {
        assert!(
            matches!(outcome, Outcome::NotDone(NotDone::AlreadyOpen)),
            "{answers:?}"
        );
    }
    for (_, outcome) in &answers[3..5] {
        assert!(matches!(outcome, Outcome::Failed(_)), "{answers:?}");
    }
    assert_eq!(b.owner.pending_questions(), 1);
}

fn clone_ask(command: &Command) -> Command {
    match command {
        Command::Ask {
            pairing_id,
            message,
        } => Command::Ask {
            pairing_id: pairing_id.clone(),
            message: message.clone(),
        },
        _ => unreachable!(),
    }
}

/// A request that was received, and is waiting to be handled, when its pairing is
/// halted or revoked: no rule is consulted for it, no fact is read, nothing is sent.
/// The same request for an active pairing reads the fact (positive control).
#[tokio::test(start_paused = true)]
async fn a_buffered_request_reads_nothing_once_its_pairing_is_gone() {
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    for halts in [false, true] {
        let mut b = bench(&format!("buffered-{halts}"));
        b.wire
            .borrow_mut()
            .news
            .push_back((vec![ordinary.clone()], halts));
        let answers = b.owner.sync().await.unwrap();
        let read = b.read.lock().unwrap().clone();
        if halts {
            assert_eq!(answers, [Answer::NoResponse]);
            assert!(read.is_empty(), "facts were read: {read:?}");
            assert!(b.out().is_empty());
        } else {
            assert_eq!(answers, [Answer::Composed(Released::Sent)]);
            assert_eq!(read, ["fact-0001"]);
        }
    }
}

/// Runs the owner's loop until `until`, with a console that has nothing to say.
/// True if the loop was still running then.
async fn run_until(b: &mut Bench, until: &str) -> bool {
    let wait = (at(until) - b.clock.now()).try_into().unwrap();
    let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
    tokio::time::timeout(wait, b.run(far)).await.is_err()
}

/// A refusal that cannot be handed over now is owed, and the running owner keeps its
/// deadline even when nothing else is held or stored. The request here is out of
/// policy (valid for 30 days, which R3 refuses), so its own stated deadline is not
/// used: five minutes are. The relay never takes a commit; the refusal is in hand-over
/// and owed at 10:05:59, and gone at 10:06:00. When the relay works again, nothing is
/// sent for it.
#[tokio::test(start_paused = true)]
async fn an_owed_refusal_is_dropped_at_its_deadline_while_the_relay_stalls() {
    let mut b = bench("owed-refusal");
    let mut out_of_policy = billing("req-r1");
    out_of_policy["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] =
        json!("2030-03-14T10:00:00Z");
    {
        let mut wire = b.wire.borrow_mut();
        wire.stalled = true;
        wire.later
            .push_back((at("2030-02-12T10:01:00Z"), vec![out_of_policy], false));
    }
    assert!(b.owner.owed().is_empty() && b.owner.next_expiry().is_none());
    assert!(run_until(&mut b, "2030-02-12T10:05:59Z").await);
    let owed = b.owner.owed();
    let in_hand = b.owner.answer_in_hand();
    assert!(
        in_hand || owed.iter().any(|(k, _, _)| k == &key("req-r1")),
        "positive control: the refusal was owed"
    );
    if let Some((_, _, until)) = owed.first() {
        assert_eq!(
            *until,
            at("2030-02-12T10:06:00Z"),
            "the stated deadline was used"
        );
    }
    assert!(run_until(&mut b, "2030-02-12T10:06:01Z").await);
    assert!(b.owner.owed().is_empty() && !b.owner.answer_in_hand());
    // The relay works again: nothing was owed any more, nothing is sent.
    b.wire.borrow_mut().stalled = false;
    assert!(run_until(&mut b, "2030-02-12T10:10:00Z").await);
    assert!(b.out().is_empty(), "sent after its deadline: {:?}", b.out());
}

/// An owed refusal and an owed `unsupported` answer for a pairing that the relay's news
/// then halts are dropped at once, with minutes (the `unsupported` answer) and hours
/// (the refusal) to go; one second before, they are owed.
#[tokio::test(start_paused = true)]
async fn owed_answers_are_dropped_when_their_pairing_is_halted() {
    let mut refused = billing("req-r1");
    refused["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("activity.query");
    for (stop, owed) in [("2030-02-12T10:31:59Z", 2), ("2030-02-12T10:32:05Z", 0)] {
        let mut b = bench("owed-halt");
        {
            let mut wire = b.wire.borrow_mut();
            wire.stalled = true;
            wire.staged
                .push((PEER.into(), "req-u1".into(), at("2030-02-12T10:35:00Z")));
            wire.later
                .push_back((at("2030-02-12T10:30:00Z"), vec![refused.clone()], false));
            wire.later
                .push_back((at("2030-02-12T10:32:00Z"), Vec::new(), true));
        }
        let clock = b.clock;
        let wait = (at(stop) - clock.now()).try_into().unwrap();
        let far = vec![("2031-01-01T00:00:00Z", Command::Stop)];
        assert!(tokio::time::timeout(wait, b.run(far)).await.is_err());
        let count = b.owner.owed().len() + usize::from(b.owner.answer_in_hand());
        assert_eq!(count, owed, "at {stop}: {:?}", b.owner.owed());
        assert!(b.out().is_empty());
    }
}

/// Taking in stages an `unsupported` answer whose deadline was fixed earlier (10:32,
/// for a request seen before this taking-in began at 10:30), and then waits for the
/// relay for ever. The answer is owed meanwhile and gone at 10:32, not at the 10:35 a
/// fresh deadline would give, while taking in is still stuck; when taking in finishes later, it is
/// not owed again with a new deadline, and nothing is sent for it. With the relay
/// healthy, the same staged answer goes out as `unsupported`, not as a refusal
/// (positive control).
#[tokio::test(start_paused = true)]
async fn a_staged_unsupported_answer_keeps_its_first_deadline() {
    let mut b = bench("staged-deadline");
    {
        let mut wire = b.wire.borrow_mut();
        wire.stalled = true;
        wire.take_in_stalled = true;
        wire.take_in_stages = Some(("req-u1".into(), at("2030-02-12T10:32:00Z")));
        wire.later
            .push_back((at("2030-02-12T10:30:00Z"), Vec::new(), false));
    }
    let owed = |b: &Bench| b.owner.owed().len() + usize::from(b.owner.answer_in_hand());
    assert!(run_until(&mut b, "2030-02-12T10:31:59Z").await);
    assert_eq!(
        owed(&b),
        1,
        "positive control: owed while taking in is stuck"
    );
    assert!(run_until(&mut b, "2030-02-12T10:32:01Z").await);
    assert_eq!(owed(&b), 0, "kept past its deadline");
    {
        let mut wire = b.wire.borrow_mut();
        wire.take_in_stalled = false;
        wire.stalled = false;
    }
    assert!(run_until(&mut b, "2030-02-12T11:00:00Z").await);
    assert_eq!(owed(&b), 0, "owed again after taking in finished");
    assert!(b.out().is_empty(), "{:?}", b.out());

    let mut b = bench("staged-healthy");
    b.wire.borrow_mut().take_in_stages = Some(("req-u2".into(), at("2030-02-12T10:35:00Z")));
    b.wire
        .borrow_mut()
        .later
        .push_back((at("2030-02-12T10:30:00Z"), Vec::new(), false));
    assert!(run_until(&mut b, "2030-02-12T10:31:00Z").await);
    assert_eq!(b.out(), [Out::Unsupported("req-u2".into())]);
}

/// A hand-over that was cut off at a deadline leaves the approved reply as it was: when
/// the relay answers again, the same loop sends it, once.
#[tokio::test(start_paused = true)]
async fn a_hand_over_cut_off_by_another_deadline_is_made_later() {
    let mut b = bench("cut-off");
    // req-b0 expires an hour from the start; req-b1 at the example's deadline.
    let mut early = billing("req-b0");
    early["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T11:01:00Z");
    assert_eq!(
        b.owner.on_request(PEER, &early).await.unwrap(),
        Answer::Composed(Released::Held)
    );
    let revision = b.hold("req-b1").await;
    b.wire.borrow_mut().stalled = true;
    let wire = b.wire.clone();
    let clock = b.clock;
    tokio::task::LocalSet::new()
        .run_until(async {
            // The relay answers again two hours in.
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T12:00:00Z").await;
                wire.borrow_mut().stalled = false;
            });
            let answers = b
                .run(vec![
                    (
                        "2030-02-12T11:00:00Z",
                        Command::Approve {
                            key: key("req-b1"),
                            revision,
                        },
                    ),
                    ("2030-02-12T12:00:00Z", Command::Held),
                    ("2030-02-12T13:00:00Z", Command::Stop),
                ])
                .await;
            assert!(matches!(answers[0].1, Outcome::Decided), "{answers:?}");
        })
        .await;
    assert_eq!(b.out(), [Out::Reply("req-b1".into())]);
    assert_eq!(b.owner.held().count(), 0);
    assert_eq!(
        b.settled[0],
        (
            at("2030-02-12T11:01:00Z"),
            key("req-b0"),
            Released::Discarded
        )
    );
    // Sent when the relay answered again (the stand-in looks once a second).
    let (when, sent, outcome) = &b.settled[1];
    assert_eq!((sent, outcome), (&key("req-b1"), &Released::Sent));
    assert!(*when >= at("2030-02-12T12:00:00Z") && *when <= at("2030-02-12T12:00:01Z"));
    assert_eq!(b.settled.len(), 2);
}

/// What expired while no program was running is destroyed when the next one starts,
/// before anything is shown: the first command of a new loop, given at once, already
/// finds nothing.
#[tokio::test(start_paused = true)]
async fn expired_replies_are_destroyed_when_a_program_starts() {
    let mut b = bench("start");
    b.approved_and_waiting("req-b1").await;
    assert_eq!(b.owner.held().count(), 1, "positive control");
    // Nothing runs until after the deadline.
    b.clock.go_to("2030-02-13T12:00:00Z").await;
    let answers = b
        .run(vec![
            ("2030-02-13T12:00:00Z", Command::Review(key("req-b1"))),
            ("2030-02-13T12:00:00Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(&answers[0].1, Outcome::NotDone(NotDone::NoReply(p)) if p == PEER),
        "an expired reply was shown: {answers:?}"
    );
    assert!(b.out().is_empty());
    assert_eq!(b.owner.held().count(), 0);

    // The same through `start`, for a program that does not run the loop.
    let mut b = bench("start-call");
    b.approved_and_waiting("req-b1").await;
    b.clock.go_to("2030-02-13T12:00:00Z").await;
    let settled = b.owner.start().await;
    assert!(settled.is_empty(), "{settled:?}");
    assert_eq!(b.owner.held().count(), 0);
    assert!(b.out().is_empty());
}

/// A new request also settles what is already held: an approved reply that was waiting
/// for the transport goes out when the next request is handled. Here the request comes
/// in through the loop, from the relay's news.
#[tokio::test(start_paused = true)]
async fn handling_a_request_settles_other_held_replies() {
    let mut b = bench("request-settles");
    b.wire.borrow_mut().down = true;
    let revision = b.hold("req-b1").await;
    assert!(b.owner.approve(&key("req-b1"), revision).await.is_err());
    let mut ordinary = example("request")["content"]["body"]["message"].clone();
    ordinary["messageId"] = json!("req-f1");
    {
        let mut wire = b.wire.borrow_mut();
        wire.down = false;
        wire.news.push_back((vec![ordinary], false));
    }
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    let mut out = b.out();
    out.sort_by_key(|o| format!("{o:?}"));
    assert_eq!(
        out,
        [Out::Reply("req-b1".into()), Out::Reply("req-f1".into())]
    );
    assert_eq!(
        b.owner.alerts().0,
        1,
        "one alert, for the one reply that was held"
    );
}

/// What the owner is shown of a refusal follows how far the request got. One that the
/// rules refuse reached the rule table: its type and project are reported. One that is
/// well formed but outside its validity (R3) was refused before that: nothing of it is
/// reported but the pairing, although its type and project parse.
#[tokio::test(start_paused = true)]
async fn a_refusal_shows_type_and_project_only_for_a_request_that_reached_the_rules() {
    let mut b = bench("refusal-display");
    let mut denied = example("request")["content"]["body"]["message"].clone();
    denied["messageId"] = json!("req-a1");
    denied["parts"] = json!([{ "text": "What did the owner work on?" }]);
    denied["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("activity.query");
    let mut expired = billing("req-x1");
    expired["metadata"]["urn:agent-inbox:v0:request"]["createdAt"] = json!("2030-02-12T09:00:00Z");
    expired["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T09:30:00Z");
    b.wire
        .borrow_mut()
        .news
        .push_back((vec![denied, expired], false));
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    let mut refused = b.refused.clone();
    refused.sort_by_key(|(k, _)| k.request_id.clone());
    assert_eq!(
        refused,
        [
            (
                key("req-a1"),
                Some(("activity.query".to_owned(), "example-garden-app".to_owned()))
            ),
            (key("req-x1"), None),
        ],
        "{:?}",
        b.refused
    );
    assert!(
        b.read.lock().unwrap().is_empty(),
        "a fact was read for a refused request"
    );
}

// ---- the agent requester interface (docs/spec/v0.1/agent-requester.md) ------------------

/// The harness account of these tests (configuration C: the owner's own, in a real run).
const HARNESS: u32 = 4242;

/// A bench that serves agents with the example templates. Returns the sender of the
/// endpoint's calls, for calls made while the loop runs.
fn agent_bench(name: &str) -> (Bench, tokio::sync::mpsc::UnboundedSender<AgentCall>) {
    let mut b = bench(name);
    let (templates, rejected) = Templates::load(&example("templates"));
    assert!(rejected.is_empty());
    let mut n = 0u32;
    let requester = Requester::new(templates, move || {
        n += 1;
        format!("{n:032x}")
    });
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    b.owner.serve_agents(requester, HARNESS, rx);
    (b, tx)
}

/// The session's flag; cleared to end the session as the endpoint would.
fn open(b: &mut Bench, session: u64) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    b.owner.agent(AgentCall {
        session,
        caller_uid: HARNESS,
        request: AgentRequest::Opened(flag.clone()),
        reply: None,
    });
    flag
}

fn agent_call(
    session: u64,
    caller_uid: u32,
    request: AgentRequest,
) -> (AgentCall, tokio::sync::oneshot::Receiver<AgentReply>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    (
        AgentCall {
            session,
            caller_uid,
            request,
            reply: Some(tx),
        },
        rx,
    )
}

fn call(b: &mut Bench, session: u64, caller_uid: u32, request: AgentRequest) -> AgentReply {
    let (c, mut rx) = agent_call(session, caller_uid, request);
    b.owner.agent(c);
    // A final status comes with its write gate; the tests compare the status.
    match rx.try_recv().expect("an agent call is answered at once") {
        AgentReply::Final { status, .. } => AgentReply::Answer(status),
        other => other,
    }
}

fn ask_seed(grant: &str) -> AgentRequest {
    AgentRequest::Ask {
        grant: grant.into(),
        template: "delivery-date".into(),
        inputs: json!({ "item": "seed" }).as_object().unwrap().clone(),
    }
}

fn spec(minutes: i64, max_asks: u32) -> GrantSpec {
    GrantSpec {
        peer: PEER.into(),
        templates: vec!["delivery-date".into()],
        purpose: "Plan the planting week".into(),
        max_asks,
        minutes,
    }
}

async fn grant(b: &mut Bench, minutes: i64, max_asks: u32) -> String {
    let answers = b
        .run(vec![
            (START, Command::Grant(spec(minutes, max_asks))),
            (START, Command::Stop),
        ])
        .await;
    match &answers[0].1 {
        Outcome::Granted(g) => g.id.clone(),
        other => panic!("not granted: {other:?}"),
    }
}

fn asked(reply: AgentReply) -> String {
    match reply {
        AgentReply::Asked { handle, .. } => handle,
        other => panic!("not asked: {other:?}"),
    }
}

/// Default deny, every bound of the grant, and the control that a granted ask is sent
/// with exactly the template's text, type and project.
#[tokio::test(start_paused = true)]
async fn agents_ask_only_within_a_grant() {
    let (mut b, _tx) = agent_bench("agent-deny");
    open(&mut b, 1);
    let denied = AgentReply::Error(AgentError::NotPermitted);
    assert_eq!(
        call(&mut b, 1, HARNESS, ask_seed("g-none")),
        denied,
        "no grant: default deny"
    );
    let g = grant(&mut b, 60, 1).await;
    // Another account, a session that was never opened, a template outside the grant.
    assert_eq!(call(&mut b, 1, HARNESS + 1, ask_seed(&g)), denied);
    assert_eq!(call(&mut b, 2, HARNESS, ask_seed(&g)), denied);
    let other = AgentRequest::Ask {
        grant: g.clone(),
        template: "invoice-status".into(),
        inputs: json!({ "invoice": "INV-7", "date": "2030-02-01" })
            .as_object()
            .unwrap()
            .clone(),
    };
    assert_eq!(call(&mut b, 1, HARNESS, other), denied);
    b.owner.settle().await;
    assert!(b.wire.borrow().taken.is_empty(), "nothing was sent");
    // Control: within the grant it reaches the peer, as the filled-in template.
    asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.owner.settle().await;
    let taken = b.wire.borrow().taken.clone();
    assert_eq!(taken.len(), 1);
    assert_eq!(
        taken[0]["parts"][0]["text"],
        "What delivery date did we agree for the seed order?"
    );
    let ext = &taken[0]["metadata"]["urn:agent-inbox:v0:request"];
    assert_eq!(
        (ext["type"].as_str(), ext["project"].as_str()),
        (Some("fact.lookup"), Some(PROJECT))
    );
    assert!(
        !taken[0].to_string().contains("Plan the planting week"),
        "the purpose stays local"
    );
    // No ask left, then an ended grant and a revoked pairing.
    assert_eq!(
        call(&mut b, 1, HARNESS, ask_seed(&g)),
        denied,
        "no ask left"
    );
    let g2 = grant(&mut b, 60, 5).await;
    b.run(vec![
        (START, Command::EndGrant(g2.clone())),
        (START, Command::Stop),
    ])
    .await;
    assert_eq!(
        call(&mut b, 1, HARNESS, ask_seed(&g2)),
        denied,
        "ended grant"
    );
    let g3 = grant(&mut b, 60, 5).await;
    b.owner.revoke(PEER).await.unwrap();
    assert_eq!(
        call(&mut b, 1, HARNESS, ask_seed(&g3)),
        denied,
        "revoked pairing"
    );
    b.owner.settle().await;
    assert_eq!(b.wire.borrow().taken.len(), 1, "only the control was sent");
    // The responder was not consulted for any of it.
    assert!(b.read.lock().unwrap().is_empty(), "no fact was read");
}

/// The grant expires naturally: its questions are cut to its end, and asks are refused.
#[tokio::test(start_paused = true)]
async fn a_grant_bounds_the_deadline_and_expires() {
    let (mut b, _tx) = agent_bench("agent-expiry");
    open(&mut b, 1);
    let g = grant(&mut b, 30, 5).await;
    let AgentReply::Asked { expires_at, .. } = call(&mut b, 1, HARNESS, ask_seed(&g)) else {
        panic!("not asked");
    };
    assert_eq!(
        expires_at,
        at(START) + Duration::minutes(30),
        "1440 minutes cut to the grant's 30"
    );
    b.clock.go_to("2030-02-12T10:31:00Z").await;
    assert_eq!(
        call(&mut b, 1, HARNESS, ask_seed(&g)),
        AgentReply::Error(AgentError::NotPermitted)
    );
}

/// Each of these, between the ask and its take, drops the ask: nothing is encrypted and
/// the use stays counted. Run while the commit waits before its take.
#[tokio::test(start_paused = true)]
async fn before_the_take_an_end_drops_the_ask() {
    for case in [
        "grant-ended",
        "session-ended",
        "pairing-revoked",
        "deadline-passed",
    ] {
        let (mut b, tx) = agent_bench(&format!("agent-before-{case}"));
        let flag = open(&mut b, 1);
        let minutes = if case == "deadline-passed" { 3 } else { 60 };
        let g = grant(&mut b, minutes, 5).await;
        let handle = asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
        b.wire.borrow_mut().before_take_stalled = true;
        let wire = b.wire.clone();
        let flag2 = flag.clone();
        let clock = b.clock;
        let end_at = "2030-02-12T10:02:00Z";
        let mut commands = vec![];
        match case {
            "grant-ended" => commands.push((end_at, Command::EndGrant(g.clone()))),
            "pairing-revoked" => commands.push((end_at, Command::Revoke(PEER.into()))),
            _ => {}
        }
        commands.push(("2030-02-12T10:10:00Z", Command::Stop));
        let _ = &tx;
        tokio::task::LocalSet::new()
            .run_until(async {
                tokio::task::spawn_local(async move {
                    clock.go_to(end_at).await;
                    if case == "session-ended" {
                        flag2.store(false, std::sync::atomic::Ordering::SeqCst);
                    }
                    clock.go_to("2030-02-12T10:05:00Z").await;
                    wire.borrow_mut().before_take_stalled = false;
                });
                b.run(commands).await
            })
            .await;
        assert!(
            b.wire.borrow().taken.is_empty(),
            "{case}: nothing was encrypted"
        );
        let status = call(
            &mut b,
            1,
            HARNESS,
            AgentRequest::Answer {
                handle: handle.clone(),
            },
        );
        let want = if case == "deadline-passed" {
            AgentReply::Answer(AnswerStatus::Final(Final::Expired))
        } else {
            AgentReply::Error(if case == "session-ended" {
                AgentError::NotPermitted
            } else {
                AgentError::UnknownHandle
            })
        };
        // A deadline that came first gives `expired` while the grant is live; here the
        // grant (3 minutes) also ended, and an ended grant gives `unknown-handle` (H2a).
        let want = if case == "deadline-passed" {
            AgentReply::Error(AgentError::UnknownHandle)
        } else {
            want
        };
        assert_eq!(status, want, "{case}");
    }
}

/// Observed after the take, an end does not undo it: the commit is not dropped, and the
/// owner's message on ending the grant counts the stored question.
#[tokio::test(start_paused = true)]
async fn after_the_take_the_question_stands_and_is_counted() {
    let (mut b, _tx) = agent_bench("agent-after-take");
    open(&mut b, 1);
    let g = grant(&mut b, 60, 5).await;
    asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.wire.borrow_mut().after_take_stalled = true;
    let wire = b.wire.clone();
    let clock = b.clock;
    let answers = tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:05:00Z").await;
                wire.borrow_mut().after_take_stalled = false;
            });
            b.run(vec![
                ("2030-02-12T10:02:00Z", Command::EndGrant(g.clone())),
                ("2030-02-12T10:06:00Z", Command::Stop),
            ])
            .await
        })
        .await;
    assert_eq!(b.wire.borrow().taken.len(), 1, "the take stood");
    let (when, ended) = &answers[0];
    assert!(
        *when >= at("2030-02-12T10:05:00Z"),
        "the end waited for the take to settle"
    );
    match ended {
        Outcome::GrantEnded(end) => {
            assert_eq!((end.queued, end.uncertain), (1, 0));
            assert_eq!(end.latest, Some(at(START) + Duration::minutes(60)));
        }
        other => panic!("{other:?}"),
    }
}

/// A failure after the take, seen by the running process: `uncertain` once, the owner is
/// told, nothing is resubmitted, and the grant-end message reports it separately.
#[tokio::test(start_paused = true)]
async fn a_failed_storage_is_uncertain_and_never_retried() {
    let (mut b, _tx) = agent_bench("agent-uncertain");
    open(&mut b, 1);
    let g = grant(&mut b, 60, 5).await;
    let handle = asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.wire.borrow_mut().after_take_fails = true;
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    assert!(b
        .events
        .iter()
        .any(|(_, e)| matches!(e, AgentEvent::Uncertain { .. })));
    b.wire.borrow_mut().after_take_fails = false;
    b.owner.settle().await;
    assert!(b.wire.borrow().taken.is_empty(), "not resubmitted");
    assert_eq!(
        call(
            &mut b,
            1,
            HARNESS,
            AgentRequest::Answer {
                handle: handle.clone()
            }
        ),
        AgentReply::Answer(AnswerStatus::Final(Final::Uncertain))
    );
    assert_eq!(
        call(&mut b, 1, HARNESS, AgentRequest::Answer { handle }),
        AgentReply::Error(AgentError::UnknownHandle)
    );
}

fn reply_to(id: &str, outcome: &str) -> agent_inbox::owner::Arrival {
    agent_inbox::owner::Arrival {
        pairing_id: PEER.into(),
        in_reply_to: id.into(),
        task: Some(json!({
            "id": "task-9",
            "status": { "state": "TASK_STATE_COMPLETED" },
            "artifacts": [{ "artifactId": "a", "parts": [{ "text": "Due on 2030-03-01." }],
                "metadata": { "urn:agent-inbox:v0:reply": { "provenance": [
                    { "source": "order-log", "project": PROJECT, "recordedAt": "2030-02-10T09:30:00Z" }
                ]}}}],
            "metadata": { "urn:agent-inbox:v0:reply": { "inReplyTo": id, "outcome": outcome } }
        })),
    }
}

/// The answer reaches the handle that asked, once; the owner sees ids only.
#[tokio::test(start_paused = true)]
async fn the_answer_reaches_its_handle_once() {
    let (mut b, _tx) = agent_bench("agent-answer");
    open(&mut b, 1);
    open(&mut b, 2);
    let g = grant(&mut b, 60, 5).await;
    let handle = asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.owner.settle().await;
    let id = b.wire.borrow().taken[0]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        call(
            &mut b,
            1,
            HARNESS,
            AgentRequest::Answer {
                handle: handle.clone()
            }
        ),
        AgentReply::Answer(AnswerStatus::Pending)
    );
    b.wire.borrow_mut().arrivals.push(reply_to(&id, "answer"));
    b.wire.borrow_mut().news.push_back((vec![], false));
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    assert!(
        b.arrived.is_empty(),
        "an agent's answer is not shown to the owner as text"
    );
    // Another session's caller gets nothing; the asking session gets it once.
    assert_eq!(
        call(
            &mut b,
            2,
            HARNESS,
            AgentRequest::Answer {
                handle: handle.clone()
            }
        ),
        AgentReply::Error(AgentError::UnknownHandle)
    );
    let AgentReply::Answer(AnswerStatus::Final(Final::Answered(statements))) = call(
        &mut b,
        1,
        HARNESS,
        AgentRequest::Answer {
            handle: handle.clone(),
        },
    ) else {
        panic!("no answer");
    };
    assert_eq!(statements[0].text, "Due on 2030-03-01.");
    assert_eq!(statements[0].source, "order-log");
    assert_eq!(
        call(&mut b, 1, HARNESS, AgentRequest::Answer { handle }),
        AgentReply::Error(AgentError::UnknownHandle),
        "spent"
    );
    let printed: Vec<String> = b.events.iter().map(|(_, e)| format!("{e:?}")).collect();
    assert!(
        printed.iter().all(|e| !e.contains("Due on")),
        "no answer text: {printed:?}"
    );
}

/// A late answer, after the handle ended, is discarded with an ids-only line; after a
/// restart the same answer is dropped unseen.
#[tokio::test(start_paused = true)]
async fn late_answers_are_discarded() {
    let (mut b, _tx) = agent_bench("agent-late");
    let flag = open(&mut b, 1);
    let g = grant(&mut b, 60, 5).await;
    asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.owner.settle().await;
    let id = b.wire.borrow().taken[0]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    flag.store(false, std::sync::atomic::Ordering::SeqCst);
    b.owner.agent(AgentCall {
        session: 1,
        caller_uid: HARNESS,
        request: AgentRequest::Ended,
        reply: None,
    });
    b.wire.borrow_mut().arrivals.push(reply_to(&id, "answer"));
    b.wire.borrow_mut().news.push_back((vec![], false));
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    let late: Vec<AgentEvent> = b
        .events
        .iter()
        .map(|(_, e)| e.clone())
        .filter(|e| !matches!(e, AgentEvent::Asked { .. }))
        .collect();
    assert_eq!(
        late,
        vec![AgentEvent::LateAnswerDiscarded {
            request_id: id.clone()
        }]
    );
    // A restarted owner knows nothing of the ask: dropped unseen, no line.
    let (mut fresh, _tx) = agent_bench("agent-late-restart");
    fresh
        .wire
        .borrow_mut()
        .arrivals
        .push(reply_to(&id, "answer"));
    fresh.wire.borrow_mut().news.push_back((vec![], false));
    fresh
        .run(vec![("2030-02-12T10:02:00Z", Command::Stop)])
        .await;
    assert!(fresh.events.is_empty() && fresh.arrived.is_empty());
}

/// The agent's open questions and the owner's share the one limit.
#[tokio::test(start_paused = true)]
async fn agent_and_owner_share_the_open_question_limit() {
    let (mut b, _tx) = agent_bench("agent-limit");
    open(&mut b, 1);
    let mut grants = Vec::new();
    for _ in 0..2 {
        grants.push(grant(&mut b, 60, 50).await);
    }
    b.wire.borrow_mut().requests_down = true;
    let mut accepted = 0;
    for n in 0..70 {
        match call(&mut b, 1, HARNESS, ask_seed(&grants[n / 50])) {
            AgentReply::Asked { .. } => accepted += 1,
            AgentReply::Error(AgentError::TooManyOpen) => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(accepted, agent_inbox::owner::MAX_QUESTIONS);
    let mut message = billing("req-owner");
    message["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!(DEADLINE);
    let answers = b
        .run(vec![
            (
                START,
                Command::Ask {
                    pairing_id: PEER.into(),
                    message,
                },
            ),
            (START, Command::Stop),
        ])
        .await;
    assert!(matches!(&answers[0].1, Outcome::Failed(why) if why.contains("too many")));
}

/// An unrelated deadline wins while an agent's commit is past its take: the loop drops
/// the commit, and the ask is never taken again. Its outcome is not known.
#[tokio::test(start_paused = true)]
async fn a_deadline_that_wins_after_the_take_never_causes_a_second_take() {
    let (mut b, _tx) = agent_bench("agent-deadline-after-take");
    open(&mut b, 1);
    let g = grant(&mut b, 60, 5).await;
    // An unrelated deadline in the middle of the commit: a held reply that expires.
    // (Composed first: handling a request settles, and would take the ask too early.)
    let mut held = billing("req-held");
    held["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:03:00Z");
    assert_eq!(
        b.owner.on_request(PEER, &held).await.unwrap(),
        Answer::Composed(Released::Held)
    );
    let handle = asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.wire.borrow_mut().after_take_stalled = true;
    let wire = b.wire.clone();
    let clock = b.clock;
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::task::spawn_local(async move {
                clock.go_to("2030-02-12T10:10:00Z").await;
                wire.borrow_mut().after_take_stalled = false;
            });
            b.run(vec![("2030-02-12T10:20:00Z", Command::Stop)]).await
        })
        .await;
    assert_eq!(b.owner.held().count(), 0, "the unrelated deadline was kept");
    assert_eq!(b.wire.borrow().takes, 1, "one take only");
    assert!(
        b.wire.borrow().taken.is_empty(),
        "the dropped commit stored nothing here"
    );
    assert!(b
        .events
        .iter()
        .any(|(_, e)| matches!(e, AgentEvent::Uncertain { .. })));
    assert_eq!(
        call(&mut b, 1, HARNESS, AgentRequest::Answer { handle }),
        AgentReply::Answer(AnswerStatus::Final(Final::Uncertain))
    );
}

/// The asking session disconnects, then the owner ends the grant: the message still
/// counts the question that is stored and waiting.
#[tokio::test(start_paused = true)]
async fn ending_a_grant_after_a_disconnect_still_counts_its_queued_question() {
    let (mut b, _tx) = agent_bench("agent-disconnect-ungrant");
    let flag = open(&mut b, 1);
    let g = grant(&mut b, 60, 5).await;
    asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
    b.owner.settle().await;
    flag.store(false, std::sync::atomic::Ordering::SeqCst);
    b.owner.agent(AgentCall {
        session: 1,
        caller_uid: HARNESS,
        request: AgentRequest::Ended,
        reply: None,
    });
    let answers = b
        .run(vec![(START, Command::EndGrant(g)), (START, Command::Stop)])
        .await;
    match &answers[0].1 {
        Outcome::GrantEnded(end) => {
            assert_eq!((end.queued, end.uncertain), (1, 0));
            assert_eq!(end.latest, Some(at(START) + Duration::minutes(60)));
        }
        other => panic!("{other:?}"),
    }
}

/// An answer counts as handed off only when the endpoint confirms the write; a session
/// that ends first discards it, and the owner is told which.
#[tokio::test(start_paused = true)]
async fn an_answer_is_handed_off_only_once_written() {
    for written in [true, false] {
        let (mut b, _tx) = agent_bench(&format!("agent-handoff-{written}"));
        open(&mut b, 1);
        let g = grant(&mut b, 60, 5).await;
        let handle = asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
        b.owner.settle().await;
        let id = b.wire.borrow().taken[0]["messageId"]
            .as_str()
            .unwrap()
            .to_owned();
        b.wire.borrow_mut().arrivals.push(reply_to(&id, "no-facts"));
        b.wire.borrow_mut().news.push_back((vec![], false));
        b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
        assert_eq!(
            call(
                &mut b,
                1,
                HARNESS,
                AgentRequest::Answer {
                    handle: handle.clone()
                }
            ),
            AgentReply::Answer(AnswerStatus::Final(Final::NoFacts))
        );
        assert_eq!(
            call(
                &mut b,
                1,
                HARNESS,
                AgentRequest::Answer {
                    handle: handle.clone()
                }
            ),
            AgentReply::Error(AgentError::UnknownHandle),
            "spent for the agent at once"
        );
        let request = if written {
            AgentRequest::Delivered { handle }
        } else {
            AgentRequest::Ended
        };
        b.owner.agent(AgentCall {
            session: 1,
            caller_uid: HARNESS,
            request,
            reply: None,
        });
        b.run(vec![("2030-02-12T10:03:00Z", Command::Stop)]).await;
        let want = if written {
            AgentEvent::HandedOff { request_id: id }
        } else {
            AgentEvent::NotHandedOff { request_id: id }
        };
        assert!(b.events.iter().any(|(_, e)| *e == want), "{:?}", b.events);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "support/bridge.rs"]
mod bridge_support;
#[path = "support/spawn_guard.rs"]
mod spawn_guard;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod over_the_socket {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::{fs::PermissionsExt, net::UnixStream};

    fn endpoint_dir(name: &str) -> PathBuf {
        // Short: a socket path has at most 107 bytes (103 on macOS), and CI checkouts are deep.
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let label: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(4)
            .collect();
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("o{n}{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
        base.join("a")
    }

    fn me() -> u32 {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// A bench whose owner serves a real endpoint, for the current user (configuration C).
    fn socket_bench(name: &str) -> (Bench, agent_inbox::endpoint::Endpoint) {
        let mut b = bench(name);
        let (templates, _) = Templates::load(&example("templates"));
        let mut n = 0u32;
        let requester = Requester::new(templates, move || {
            n += 1;
            format!("{n:032x}")
        });
        let (endpoint, calls) = spawn_guard::quietly(|| {
            agent_inbox::endpoint::Endpoint::serve(&endpoint_dir(name), me())
        })
        .unwrap();
        b.owner.serve_agents(requester, me(), calls);
        (b, endpoint)
    }

    fn send(stream: &mut UnixStream, line: &str) -> Value {
        stream.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut reply)
            .unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    /// The bridge asks, then its connection closes while the commit waits before the
    /// take: the take sees the closed session, nothing is encrypted.
    #[tokio::test(start_paused = true)]
    async fn a_real_close_before_the_take_drops_the_ask() {
        // With the connection kept open (the control), the same ask is taken.
        for close in [true, false] {
            let (mut b, endpoint) = socket_bench(&format!("close-before-take-{close}"));
            let socket = endpoint.socket().to_owned();
            let g = {
                let answers = b
                    .run(vec![
                        (
                            START,
                            Command::Grant(GrantSpec {
                                peer: PEER.into(),
                                templates: vec!["delivery-date".into()],
                                purpose: "Plan the planting week".into(),
                                max_asks: 5,
                                minutes: 60,
                            }),
                        ),
                        (START, Command::Stop),
                    ])
                    .await;
                match &answers[0].1 {
                    Outcome::Granted(g) => g.id.clone(),
                    other => panic!("{other:?}"),
                }
            };
            b.wire.borrow_mut().before_take_stalled = true;
            let wire = b.wire.clone();
            let clock = b.clock;
            let asked = std::sync::Arc::new(std::sync::Mutex::new(None));
            let seen = asked.clone();
            let (release, keep) = std::sync::mpsc::channel::<()>();
            let client = std::thread::spawn(move || {
                let mut c = UnixStream::connect(&socket).unwrap();
                let r = send(
                    &mut c,
                    &format!(
                        r#"{{"id":1,"tool":"inbox_ask","arguments":{{"grant":"{g}","template":"delivery-date","inputs":{{"item":"seed"}}}}}}"#
                    ),
                );
                *seen.lock().unwrap() = Some(r);
                if !close {
                    let _ = keep.recv();
                }
                drop(c);
            });
            let answered = asked.clone();
            tokio::task::LocalSet::new()
                .run_until(async {
                    tokio::task::spawn_local(async move {
                        // Real time for the client thread; paused time for the owner.
                        while answered.lock().unwrap().is_none() {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            clock.sleep_until(clock.now() + Duration::seconds(1)).await;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        clock.go_to("2030-02-12T10:30:00Z").await;
                        wire.borrow_mut().before_take_stalled = false;
                    });
                    b.run(vec![("2030-02-12T10:40:00Z", Command::Stop)]).await
                })
                .await;
            let _ = release.send(());
            client.join().unwrap();
            let r = asked.lock().unwrap().clone().expect("the ask was answered");
            assert!(r["result"]["handle"].is_string(), "{r}");
            let takes = b.wire.borrow().takes;
            if close {
                assert_eq!(takes, 0, "nothing was taken after the close");
                assert!(b.wire.borrow().taken.is_empty());
            } else {
                assert_eq!(takes, 1, "control: with the session live it is taken");
            }
            drop(endpoint);
        }
    }

    /// The owner ends the permission while a final status is authorized and its write
    /// has not begun (a barrier in the endpoint): ungrant, pairing revocation, or the
    /// grant's expiry. No content reaches the bridge and nothing is reported as handed
    /// off. Control: with the permission kept, it is written and handed off.
    #[tokio::test(start_paused = true)]
    async fn an_end_before_the_write_begins_sends_no_content() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::sync::Arc;
        // Paused before the gate opens, the owner's end wins; paused after it opened
        // (the write has begun), the write completes and is counted as handed off.
        for case in [
            "kept",
            "ungrant",
            "revoke",
            "expire",
            "ungrant-after-gate",
            "ungrant-after-gate-closed",
        ] {
            let after_gate = case.starts_with("ungrant-after-gate");
            let pause_at = if after_gate {
                "after-gate"
            } else {
                "before-gate"
            };
            let mut b = bench(&format!("write-barrier-{case}"));
            let (templates, _) = Templates::load(&example("templates"));
            let mut n = 0u32;
            let requester = Requester::new(templates, move || {
                n += 1;
                format!("{n:032x}")
            });
            let (reached, release) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            let (r1, r2) = (reached.clone(), release.clone());
            let (endpoint, calls) = spawn_guard::quietly(|| {
                agent_inbox::endpoint::Endpoint::serve_with_write_barrier(
                    &endpoint_dir(case),
                    me(),
                    Arc::new(move |stage: &'static str| {
                        if stage != pause_at {
                            return;
                        }
                        r1.store(true, SeqCst);
                        while !r2.load(SeqCst) {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                    }),
                )
            })
            .unwrap();
            b.owner.serve_agents(requester, me(), calls);
            // In the expiry case the grant ends at 10:16, while the write waits.
            let minutes = if case == "expire" { 15 } else { 60 };
            let answers = b
                .run(vec![
                    (
                        START,
                        Command::Grant(GrantSpec {
                            peer: PEER.into(),
                            templates: vec!["delivery-date".into()],
                            purpose: "Plan the planting week".into(),
                            max_asks: 5,
                            minutes,
                        }),
                    ),
                    (START, Command::Stop),
                ])
                .await;
            let Outcome::Granted(grant) = &answers[0].1 else {
                panic!("{:?}", answers[0].1)
            };
            let grant = grant.id.clone();
            let socket = endpoint.socket().to_owned();
            let (ask_tx, ask_rx) = std::sync::mpsc::channel::<Value>();
            let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
            let (close_tx, close_rx) = std::sync::mpsc::channel::<()>();
            let closing = case == "ungrant-after-gate-closed";
            let g2 = grant.clone();
            // The bridge: asks, then (when told) asks for the answer and reads the result.
            let client = std::thread::spawn(move || {
                let mut c = UnixStream::connect(&socket).unwrap();
                let r = send(
                    &mut c,
                    &format!(
                        r#"{{"id":1,"tool":"inbox_ask","arguments":{{"grant":"{g2}","template":"delivery-date","inputs":{{"item":"seed"}}}}}}"#
                    ),
                );
                ask_tx.send(r.clone()).unwrap();
                go_rx.recv().unwrap();
                let handle = r["result"]["handle"].as_str().unwrap().to_owned();
                let line = format!(
                    r#"{{"id":2,"tool":"inbox_answer","arguments":{{"handle":"{handle}"}}}}"#
                );
                if closing {
                    // The bridge goes away while the write waits after the gate.
                    c.write_all(format!("{line}\n").as_bytes()).unwrap();
                    close_rx.recv().unwrap();
                    drop(c);
                    return Value::Null;
                }
                send(&mut c, &line)
            });
            let wire = b.wire.clone();
            let clock = b.clock;
            let (reached2, release2) = (reached.clone(), release.clone());
            let mut commands = vec![];
            match case {
                "ungrant" | "ungrant-after-gate" | "ungrant-after-gate-closed" => {
                    commands.push(("2030-02-12T10:20:00Z", Command::EndGrant(grant.clone())))
                }
                "revoke" => commands.push(("2030-02-12T10:20:00Z", Command::Revoke(PEER.into()))),
                _ => {}
            }
            commands.push(("2030-02-12T10:40:00Z", Command::Stop));
            // Waits in real time, letting the owner loop run, until `done` holds.
            async fn until(clock: Clock, done: impl Fn() -> bool) {
                while !done() {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    tokio::task::yield_now().await;
                    let _ = clock;
                }
            }
            let ended = tokio::task::LocalSet::new()
                .run_until(async {
                    tokio::task::spawn_local(async move {
                        let asked = loop {
                            if let Ok(r) = ask_rx.try_recv() {
                                break r;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            tokio::task::yield_now().await;
                        };
                        assert!(asked["result"]["handle"].is_string(), "{asked}");
                        clock.go_to("2030-02-12T10:05:00Z").await;
                        let id = wire.borrow().taken[0]["messageId"]
                            .as_str()
                            .unwrap()
                            .to_owned();
                        wire.borrow_mut().arrivals.push(reply_to(&id, "answer"));
                        wire.borrow_mut().news.push_back((vec![], false));
                        clock.go_to("2030-02-12T10:10:00Z").await;
                        go_tx.send(()).unwrap();
                        // The final status is authorized; the endpoint waits before the write.
                        until(clock, || reached2.load(SeqCst)).await;
                        if closing {
                            close_tx.send(()).unwrap();
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                        // The owner's end (10:16 expiry, or the 10:20 command) is served
                        // while the write waits.
                        clock.go_to("2030-02-12T10:30:00Z").await;
                        release2.store(true, SeqCst);
                    });
                    b.run(commands).await
                })
                .await;
            let reply = client.join().unwrap();
            let text = reply.to_string();
            if after_gate {
                // The grant-end message tells the write as in progress, either way.
                let end = ended.iter().find_map(|(_, o)| match o {
                    Outcome::GrantEnded(end) => Some(end.clone()),
                    _ => None,
                });
                assert_eq!(
                    end.map(|e| e.handing),
                    Some(1),
                    "the owner's message counts it"
                );
                if !closing {
                    assert_eq!(
                        reply["result"]["status"], "answered",
                        "begun before the end: {reply}"
                    );
                }
            } else if case == "kept" {
                assert_eq!(reply["result"]["status"], "answered", "control: {reply}");
                assert!(text.contains("Due on 2030-03-01."));
            } else {
                assert!(
                    !text.contains("Due on 2030-03-01."),
                    "{case}: content after the end: {reply}"
                );
                assert_eq!(reply["result"]["error"], "unknown-handle", "{case}");
            }
            // The endpoint's confirmation, served by a further turn.
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut all: Vec<AgentEvent> = b.events.iter().map(|(_, e)| e.clone()).collect();
            b.run(vec![("2030-02-12T10:41:00Z", Command::Stop)]).await;
            all.extend(b.events.iter().map(|(_, e)| e.clone()));
            let handed = all
                .iter()
                .any(|e| matches!(e, AgentEvent::HandedOff { .. }));
            let not_handed = all
                .iter()
                .any(|e| matches!(e, AgentEvent::NotHandedOff { .. }));
            if case == "kept" || case == "ungrant-after-gate" {
                assert!(handed && !not_handed, "{case}: {all:?}");
            } else if closing {
                // The write failed: told as not handed off, never as handed off.
                assert!(!handed && not_handed, "{case}: {all:?}");
            } else {
                assert!(!handed && not_handed, "{case}: {all:?}");
            }
            drop(endpoint);
        }
    }

    /// An agent asks through the program's own bridge (#68), end to end except the relay:
    /// the bridge program, started with an empty environment (no secret and no owner
    /// setup), speaks MCP on its standard input and output and reaches the real endpoint
    /// over its real socket, served by the real owner loop. The relay leg is played by
    /// the bench (an in-memory channel answering like a paired owner); it is not relay
    /// evidence. The agent sees exactly the three tools, each with its published
    /// outputSchema; `inbox_grants`, `inbox_ask` and `inbox_answer` give results whose
    /// `structuredContent` fits that schema; the answer is the peer's, marked as no
    /// isolation; and it is confirmed to the owner as handed off. Every wait is bounded
    /// in wall-clock time, and a bridge that exits early or says nothing fails the test
    /// (tests/support/bridge.rs).
    #[tokio::test(start_paused = true)]
    async fn an_agent_asks_through_the_bridge_program() {
        use crate::bridge_support::{Bridge, BOUND};
        use agent_inbox::bridge::schema;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::sync::Arc;
        let (mut b, endpoint) = socket_bench("bridge-program");
        let answers = b
            .run(vec![
                (
                    START,
                    Command::Grant(GrantSpec {
                        peer: PEER.into(),
                        templates: vec!["delivery-date".into()],
                        purpose: "Plan the planting week".into(),
                        max_asks: 5,
                        minutes: 60,
                    }),
                ),
                (START, Command::Stop),
            ])
            .await;
        let Outcome::Granted(grant) = &answers[0].1 else {
            panic!("{:?}", answers[0].1)
        };
        let grant = grant.id.clone();
        let socket = endpoint.socket().to_owned();
        let (ask_tx, ask_rx) = std::sync::mpsc::channel::<Value>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let done = Arc::new(AtomicBool::new(false));
        let done2 = done.clone();
        // Set when the agent thread ends, however it ends (a panic included).
        let ended = Arc::new(AtomicBool::new(false));
        struct SetOnDrop(Arc<AtomicBool>);
        impl Drop for SetOnDrop {
            fn drop(&mut self) {
                self.0.store(true, SeqCst);
            }
        }
        let ended_guard = SetOnDrop(ended.clone());
        let g2 = grant.clone();
        // The agent: its harness starts the bridge and speaks MCP to it. If anything goes
        // wrong here the thread ends, which the waits below see at once.
        let agent = std::thread::spawn(move || {
            let _ended = ended_guard;
            let mut bridge = Bridge::start(&socket, me());
            let listed = bridge.call(1, "tools/list", json!({}));
            let grants = bridge.tool(2, "inbox_grants", json!({}));
            let asked = bridge.tool(
                3,
                "inbox_ask",
                json!({ "grant": g2, "template": "delivery-date", "inputs": { "item": "seed" } }),
            );
            ask_tx.send(asked.clone()).unwrap();
            go_rx
                .recv_timeout(BOUND)
                .expect("the peer's answer never came");
            let handle = asked["result"]["structuredContent"]["handle"]
                .as_str()
                .unwrap_or_else(|| panic!("no handle: {asked}"))
                .to_owned();
            let answered = bridge.tool(4, "inbox_answer", json!({ "handle": handle }));
            done2.store(true, SeqCst);
            // The harness ends the session: the bridge exits when its input ends.
            let status = bridge.finish();
            (listed, grants, asked, answered, status)
        });
        let wire = b.wire.clone();
        let clock = b.clock;
        tokio::task::LocalSet::new()
            .run_until(async {
                tokio::task::spawn_local(async move {
                    let start = std::time::Instant::now();
                    let asked = loop {
                        match ask_rx.try_recv() {
                            Ok(r) => break r,
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                panic!("the agent ended before its ask was answered")
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        }
                        assert!(start.elapsed() < 3 * BOUND, "no ask within {:?}", 3 * BOUND);
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        tokio::task::yield_now().await;
                    };
                    assert_eq!(asked["result"]["isError"], false, "{asked}");
                    clock.go_to("2030-02-12T10:05:00Z").await;
                    let id = wire.borrow().taken[0]["messageId"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    wire.borrow_mut().arrivals.push(reply_to(&id, "answer"));
                    wire.borrow_mut().news.push_back((vec![], false));
                    clock.go_to("2030-02-12T10:10:00Z").await;
                    // The agent may already have ended (then the send fails, and the
                    // wait below sees it).
                    let _ = go_tx.send(());
                    let start = std::time::Instant::now();
                    while !done.load(SeqCst) {
                        assert!(
                            start.elapsed() < 3 * BOUND,
                            "the answer was not taken within {:?}",
                            3 * BOUND
                        );
                        assert!(
                            !ended.load(SeqCst),
                            "the agent ended before taking the answer"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        tokio::task::yield_now().await;
                    }
                    clock.go_to("2030-02-12T10:30:00Z").await;
                });
                b.run(vec![("2030-02-12T10:40:00Z", Command::Stop)]).await
            })
            .await;
        let (listed, grants, asked, answered, status) = agent.join().unwrap();
        assert!(status.success(), "the bridge exited with {status}");

        // Exactly the three tools, each with its published outputSchema; no owner control.
        let tools = listed["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["inbox_grants", "inbox_ask", "inbox_answer"]);
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert_eq!(t["outputSchema"], schema::output(name), "{name}");
        }
        // Each result as the agent got it: not an error, and its structured content fits
        // the published schema.
        for (name, reply) in [
            ("inbox_grants", &grants),
            ("inbox_ask", &asked),
            ("inbox_answer", &answered),
        ] {
            let result = &reply["result"];
            assert_eq!(result["isError"], false, "{name}: {reply}");
            schema::check(&schema::output(name), &result["structuredContent"], name)
                .unwrap_or_else(|e| panic!("{name}: {e}: {reply}"));
        }
        let listed_grants = grants["result"]["structuredContent"]["grants"]
            .as_array()
            .unwrap();
        assert_eq!(listed_grants.len(), 1, "{grants}");
        assert_eq!(listed_grants[0]["grant"], grant.as_str(), "{grants}");
        let content = &answered["result"]["structuredContent"];
        assert_eq!(content["status"], "answered", "{answered}");
        assert_eq!(content["isolation"], "none", "{answered}");
        assert!(
            answered.to_string().contains("Due on 2030-03-01."),
            "{answered}"
        );

        // Confirmed to the owner as handed off, served by a further turn.
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut all: Vec<AgentEvent> = b.events.iter().map(|(_, e)| e.clone()).collect();
        b.run(vec![("2030-02-12T10:41:00Z", Command::Stop)]).await;
        all.extend(b.events.iter().map(|(_, e)| e.clone()));
        assert!(
            all.iter()
                .any(|e| matches!(e, AgentEvent::HandedOff { .. })),
            "{all:?}"
        );
        drop(endpoint);
    }

    /// #111: the agent requester's deadlines are acted on while news is being taken in,
    /// as the owner's own are: a grant that ends while taking in is held does not make
    /// the loop spin (its deadline, once reached, would otherwise wake it again at once,
    /// with no yield). Run on a thread of its own and waited for with a real-time bound,
    /// so that a spin fails the test instead of holding it up. Afterwards the grant has
    /// ended.
    #[test]
    fn a_grant_that_ends_while_news_is_taken_in_does_not_spin_the_loop() {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .start_paused(true)
                .build()
                .unwrap();
            let grants = runtime.block_on(async {
                let (mut b, endpoint) = socket_bench("grant-ends-in-news");
                {
                    let mut wire = b.wire.borrow_mut();
                    wire.take_in_stalled = true;
                    wire.later
                        .push_back((at("2030-02-12T10:03:00Z"), Vec::new(), false));
                }
                let (wire, clock) = (b.wire.clone(), b.clock);
                let answers = tokio::task::LocalSet::new()
                    .run_until(async {
                        tokio::task::spawn_local(async move {
                            clock.go_to("2030-02-12T10:20:00Z").await;
                            wire.borrow_mut().take_in_stalled = false;
                        });
                        b.run(vec![
                            (
                                START,
                                Command::Grant(GrantSpec {
                                    peer: PEER.into(),
                                    templates: vec!["delivery-date".into()],
                                    purpose: "Plan the planting week".into(),
                                    max_asks: 5,
                                    minutes: 5,
                                }),
                            ),
                            ("2030-02-12T10:25:00Z", Command::Grants),
                            ("2030-02-12T10:26:00Z", Command::Stop),
                        ])
                        .await
                    })
                    .await;
                drop(endpoint);
                answers
            });
            let _ = done_tx.send(grants);
        });
        let answers = done_rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the loop made no progress: it spun on a reached deadline");
        assert!(
            matches!(answers[0].1, Outcome::Granted(_)),
            "{:?}",
            answers[0].1
        );
        match &answers[1].1 {
            Outcome::Grants(live) => assert!(live.is_empty(), "the grant did not end: {live:?}"),
            other => panic!("{other:?}"),
        }
    }

    /// Idle bridges holding every session do not hold up the owner: commands are served
    /// and a held reply is destroyed at its deadline.
    #[tokio::test(start_paused = true)]
    async fn idle_clients_do_not_hold_up_the_owner_loop() {
        let (mut b, endpoint) = socket_bench("idle-clients");
        let idle: Vec<UnixStream> = (0..agent_inbox::endpoint::MAX_SESSIONS)
            .map(|_| UnixStream::connect(endpoint.socket()).unwrap())
            .collect();
        let mut held = billing("req-held");
        held["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:05:00Z");
        b.owner.on_request(PEER, &held).await.unwrap();
        let answers = b
            .run(vec![
                ("2030-02-12T10:02:00Z", Command::Grants),
                ("2030-02-12T10:06:00Z", Command::Summary),
                ("2030-02-12T10:07:00Z", Command::Stop),
            ])
            .await;
        assert_eq!(answers[0].0, at("2030-02-12T10:02:00Z"));
        assert!(
            matches!(&answers[1].1, Outcome::Summary(held) if held.is_empty()),
            "destroyed at its deadline"
        );
        assert!(b
            .settled
            .iter()
            .any(|(t, _, r)| *r == Released::Discarded && *t == at("2030-02-12T10:05:00Z")));
        drop(idle);
        drop(endpoint);
    }
}

/// A commit dropped after its take (an unrelated deadline won) while its write is at the
/// store; the owner ends the grant. The end is answered at once with the write pending,
/// and the final report follows when the write settles: counted as queued, with its
/// deadline, if confirmed; apart, as not known, if it failed. Never taken twice.
#[tokio::test(start_paused = true)]
async fn a_grant_end_waits_for_an_unconfirmed_write_to_report_it() {
    use agent_inbox::owner::Settlement;
    for confirmed in [true, false] {
        let (mut b, _tx) = agent_bench(&format!("agent-unconfirmed-{confirmed}"));
        open(&mut b, 1);
        let g = grant(&mut b, 60, 5).await;
        let mut held = billing("req-held");
        held["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:03:00Z");
        b.owner.on_request(PEER, &held).await.unwrap();
        asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
        b.wire.borrow_mut().after_take_stalled = true;
        let wire = b.wire.clone();
        let clock = b.clock;
        let answers = tokio::task::LocalSet::new()
            .run_until(async {
                tokio::task::spawn_local(async move {
                    // The write settles at 10:15, after the grant ended at 10:10.
                    clock.go_to("2030-02-12T10:15:00Z").await;
                    let mut w = wire.borrow_mut();
                    let id = w.writes.keys().next().cloned().unwrap();
                    w.writes.insert(
                        id,
                        if confirmed {
                            Settlement::Queued
                        } else {
                            Settlement::Failed
                        },
                    );
                    w.version.send_modify(|v| *v += 1);
                });
                b.run(vec![
                    ("2030-02-12T10:10:00Z", Command::EndGrant(g.clone())),
                    ("2030-02-12T10:20:00Z", Command::Stop),
                ])
                .await
            })
            .await;
        assert_eq!(b.wire.borrow().takes, 1, "one take only");
        let Outcome::GrantEnded(end) = &answers[0].1 else {
            panic!("{:?}", answers[0].1)
        };
        assert_eq!(
            (end.queued, end.uncertain, end.pending),
            (0, 0, 1),
            "answered at once"
        );
        let reports: Vec<&agent_inbox::requester::GrantEnd> = b
            .events
            .iter()
            .filter_map(|(_, e)| match e {
                AgentEvent::GrantReport(r) => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(reports.len(), 1, "{:?}", b.events);
        if confirmed {
            assert_eq!((reports[0].queued, reports[0].uncertain), (1, 0));
            assert_eq!(reports[0].latest, Some(at(START) + Duration::minutes(60)));
        } else {
            assert_eq!((reports[0].queued, reports[0].uncertain), (0, 1));
        }
    }
}

/// #146: a pairing that is suspended when the loop starts is told to the owner at its
/// first turn, before any command is answered, and once only while the loop runs.
#[tokio::test(start_paused = true)]
async fn a_suspended_pairing_is_told_to_the_owner_at_the_start_once() {
    let mut b = bench("suspension-told");
    b.wire
        .borrow_mut()
        .suspensions
        .push((PEER.into(), "a synthetic reason".into()));
    b.run(vec![
        ("2030-02-12T10:01:00Z", Command::Peers),
        ("2030-02-12T10:02:00Z", Command::Stop),
    ])
    .await;
    let told: Vec<&String> = b
        .order
        .iter()
        .filter(|o| o.starts_with("suspended:"))
        .collect();
    assert_eq!(told, [&format!("suspended:{PEER}:a synthetic reason")]);
    assert_eq!(
        b.order.first().map(String::as_str),
        Some(format!("suspended:{PEER}:a synthetic reason").as_str()),
        "told after a command was answered: {:?}",
        b.order
    );
}

// ---- answering without asking (Decision 015, after the path) ------------------------------

/// The session's files as a stand-in: every rule written, and whether writing fails.
#[derive(Clone, Default)]
struct Files {
    rules: Rc<RefCell<Vec<Rule>>>,
    fail: Rc<std::cell::Cell<bool>>,
}

impl agent_inbox::owner::LocalFiles for Files {
    fn add_fact(&mut self, fact: agent_inbox::inbox::Fact) -> Result<ValidFact, String> {
        ValidFact::new(fact).map_err(str::to_owned)
    }
    fn set_rule(&mut self, rule: Rule) -> Result<(), String> {
        if self.fail.get() {
            return Err("rules.json cannot be written (synthetic)".into());
        }
        self.rules.borrow_mut().push(rule);
        Ok(())
    }
}

fn bench_with_files(name: &str) -> (Bench, Files) {
    let mut b = bench(name);
    let files = Files::default();
    b.owner = b.owner.with_files(Box::new(files.clone()));
    (b, files)
}

fn invoice_fact(id: &str, statement: &str, source: &str) -> ValidFact {
    let record = json!({
        "id": id, "project": PROJECT, "answers": ["billing.question"], "statement": statement,
        "provenance": { "source": source, "recordedAt": "2030-02-10T09:00:00Z" },
        "synonyms": ["invoice"], "reviewed": true,
    });
    ValidFact::new(serde_json::from_value(record).unwrap()).unwrap()
}

fn offer_command() -> Command {
    Command::OfferWithoutAsking {
        pairing_id: PEER.into(),
        request_type: "billing.question".into(),
        project: PROJECT.into(),
    }
}

/// Shows the screen's offer and says yes to exactly it, as the session does.
async fn allow_without_asking(b: &mut Bench) -> agent_inbox::unasked::Offer {
    let answers = b
        .run(vec![
            (START, offer_command()),
            ("2030-02-12T10:01:01Z", Command::Stop),
        ])
        .await;
    let Outcome::WithoutAskingOffer(offer, _) = &answers[0].1 else {
        panic!("{answers:?}");
    };
    let offer = (**offer).clone();
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:02Z",
                Command::AllowWithoutAsking(Box::new(offer.clone())),
            ),
            ("2030-02-12T10:01:03Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(
            &answers[0].1,
            Outcome::AllowedWithoutAsking { facts: 1, .. }
        ),
        "{answers:?}"
    );
    assert_eq!(b.bound, [(PEER.to_owned(), PROJECT.to_owned())]);
    offer
}

/// The screen lists every checked fact that could leave, with every detail a reply sends;
/// the yes binds exactly those; a reply from them goes out without asking (no alert), and
/// the console is told so, with no content.
#[tokio::test(start_paused = true)]
async fn a_reply_from_the_facts_shown_goes_out_without_asking() {
    let (mut b, files) = bench_with_files("unasked-sent");
    // An unchecked fact of the same scope is never on the screen.
    let mut unchecked = invoice_fact("fact-unchecked", "Not checked yet.", "a draft");
    unchecked = ValidFact::new(agent_inbox::inbox::Fact {
        reviewed: false,
        ..(*unchecked).clone()
    })
    .unwrap();
    b.owner.put_fact(unchecked).await;
    let offer = allow_without_asking(&mut b).await;
    assert_eq!(offer.facts.len(), 1);
    let shown = &offer.facts[0];
    assert_eq!(
        (
            shown.id.as_str(),
            shown.statement.as_str(),
            shown.source.as_str(),
            shown.recorded_at.as_str()
        ),
        (
            "fact-billing",
            BILLING_TEXT,
            "note:example-003",
            "2030-02-10T09:00:00Z"
        )
    );
    // Written once, with the rule, as needs-approval with the binding.
    let written = files.rules.borrow().clone();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].decision, Decision::NeedsApproval);
    assert!(agent_inbox::unasked::Binding::of_rule(&written[0]).is_some());

    // The unchecked fact would match the question too, and a reply that carried it would
    // wait: it goes, so that the reply carries the shown fact alone.
    b.owner.remove_fact("fact-unchecked").await;
    let answer = b.owner.on_request(PEER, &billing("req-u1")).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Sent));
    assert_eq!(b.out(), [Out::Reply("req-u1".into())]);
    assert_eq!(b.owner.alerts().0, 0, "the owner was alerted");
    b.run(vec![("2030-02-12T10:02:00Z", Command::Stop)]).await;
    assert_eq!(b.unasked, [key("req-u1")]);
    assert!(
        b.settled.iter().all(|(_, k, _)| *k != key("req-u1")),
        "{:?}",
        b.settled
    );
}

/// Anything the yes did not see waits for review, exactly as before, with nothing told to
/// the asker: a fact added, edited (statement or source), removed and added again
/// differently, or no longer checked; a tampered record; a record whose write failed.
/// The same content saved again is the version shown, and still goes.
#[tokio::test(start_paused = true)]
async fn what_the_yes_did_not_see_waits_for_review() {
    for case in [
        "fact-added",
        "statement-edited",
        "source-edited",
        "removed-and-added-differently",
        "unchecked",
        "tampered",
        "write-failed",
        "same-content-saved-again",
    ] {
        let (mut b, files) = bench_with_files(case);
        if case == "write-failed" {
            files.fail.set(true);
            let answers = b
                .run(vec![
                    (START, offer_command()),
                    ("2030-02-12T10:01:01Z", Command::Stop),
                ])
                .await;
            let Outcome::WithoutAskingOffer(offer, _) = &answers[0].1 else {
                panic!("{answers:?}");
            };
            let answers = b
                .run(vec![
                    (
                        "2030-02-12T10:01:02Z",
                        Command::AllowWithoutAsking(offer.clone()),
                    ),
                    ("2030-02-12T10:01:03Z", Command::Stop),
                ])
                .await;
            assert!(
                matches!(&answers[0].1, Outcome::NotBound { .. }),
                "{answers:?}"
            );
            assert!(b.bound.is_empty());
        } else {
            allow_without_asking(&mut b).await;
        }
        match case {
            "fact-added" => {
                b.owner
                    .put_fact(invoice_fact(
                        "fact-billing-2",
                        "Invoice 8 is 80 euros.",
                        "note:example-004",
                    ))
                    .await;
            }
            "statement-edited" => {
                b.owner
                    .put_fact(invoice_fact(
                        "fact-billing",
                        "Invoice 7 for the seed order is 130 euros.",
                        "note:example-003",
                    ))
                    .await;
            }
            "source-edited" => {
                b.owner
                    .put_fact(invoice_fact(
                        "fact-billing",
                        BILLING_TEXT,
                        "note:example-009",
                    ))
                    .await;
            }
            "removed-and-added-differently" => {
                b.owner.remove_fact("fact-billing").await;
                b.owner
                    .put_fact(invoice_fact(
                        "fact-billing",
                        "Invoice 7 was cancelled.",
                        "note:example-003",
                    ))
                    .await;
            }
            "unchecked" => {
                b.owner
                    .set_fact_reviewed("fact-billing", false)
                    .await
                    .unwrap();
            }
            "tampered" => {
                let mut rule = files.rules.borrow().last().unwrap().clone();
                let record = rule.without_asking.as_mut().unwrap();
                record["facts"][0]["sha256"] = json!("0".repeat(64));
                b.owner.set_rule(rule).await;
            }
            "same-content-saved-again" => {
                b.owner
                    .put_fact(invoice_fact(
                        "fact-billing",
                        BILLING_TEXT,
                        "note:example-003",
                    ))
                    .await;
            }
            _ => {}
        }
        let answer = b.owner.on_request(PEER, &billing("req-w1")).await.unwrap();
        if case == "same-content-saved-again" {
            assert_eq!(answer, Answer::Composed(Released::Sent), "{case}");
            continue;
        }
        assert_eq!(answer, Answer::Composed(Released::Held), "{case}");
        assert!(b.out().is_empty(), "{case}: {:?}", b.out());
        assert_eq!(b.owner.alerts().0, 1, "{case}: the owner was not alerted");
    }
}

/// Going back removes the binding: the next reply waits for the owner again.
#[tokio::test(start_paused = true)]
async fn going_back_restores_review_first() {
    let (mut b, files) = bench_with_files("unasked-back");
    allow_without_asking(&mut b).await;
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:10Z",
                Command::BackToReview {
                    pairing_id: PEER.into(),
                    request_type: "billing.question".into(),
                    project: PROJECT.into(),
                },
            ),
            ("2030-02-12T10:01:11Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(&answers[0].1, Outcome::BackToReview { .. }),
        "{answers:?}"
    );
    assert!(b.bound.is_empty());
    let last = files.rules.borrow().last().unwrap().clone();
    assert_eq!(
        (last.decision, last.without_asking),
        (Decision::NeedsApproval, None)
    );
    let answer = b.owner.on_request(PEER, &billing("req-b1")).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Held));
}

/// With no checked fact for the contact and project, the screen has nothing to show, and
/// a yes to it binds nothing: no rule is written.
#[tokio::test(start_paused = true)]
async fn with_no_eligible_fact_nothing_changes() {
    let (mut b, files) = bench_with_files("unasked-none");
    let answers = b
        .run(vec![
            (
                START,
                Command::OfferWithoutAsking {
                    pairing_id: PEER.into(),
                    request_type: "billing.question".into(),
                    project: "no-such-project".into(),
                },
            ),
            ("2030-02-12T10:01:01Z", Command::Stop),
        ])
        .await;
    let Outcome::WithoutAskingOffer(offer, _) = &answers[0].1 else {
        panic!("{answers:?}");
    };
    assert!(offer.facts.is_empty());
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:02Z",
                Command::AllowWithoutAsking(offer.clone()),
            ),
            ("2030-02-12T10:01:03Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(&answers[0].1, Outcome::NotBound { .. }),
        "{answers:?}"
    );
    assert!(files.rules.borrow().is_empty());
    assert!(b.bound.is_empty());
}

/// An older plain `auto` rule keeps its behaviour: it answers from facts checked later too,
/// its replies are told as before (not as sent without asking), and a fact it would send
/// is still refused at `fact add`.
#[tokio::test(start_paused = true)]
async fn an_older_auto_rule_is_unchanged() {
    let (mut b, files) = bench_with_files("unasked-auto");
    let mut seed = example("request")["content"]["body"]["message"].clone();
    seed["messageId"] = json!("req-a1");
    let answer = b.owner.on_request(PEER, &seed).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Sent));
    let fact: agent_inbox::inbox::Fact = serde_json::from_value(example("fact")).unwrap();
    let answers = b
        .run(vec![
            (START, Command::AddFact(Box::new(fact))),
            ("2030-02-12T10:01:01Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(&answers[0].1, Outcome::Failed(why) if why.contains("automatically")),
        "{answers:?}"
    );
    assert!(b.unasked.is_empty());
    assert!(b
        .settled
        .iter()
        .any(|(_, k, r)| *k == key("req-a1") && *r == Released::Sent));
    assert!(b.bound.is_empty());
    assert!(files.rules.borrow().is_empty());
}

/// What the screen says after a choice that changes nothing must be true: with a binding
/// already in place, a new offer says so (and nothing is written until a yes); with an
/// older automatic rule, the offer and a failed binding say so too, and the rule stays.
#[tokio::test(start_paused = true)]
async fn an_offer_knows_what_already_goes_out_without_asking() {
    // A binding in place: the next offer is marked, and declining it writes nothing.
    let (mut b, files) = bench_with_files("unasked-again");
    allow_without_asking(&mut b).await;
    let written = files.rules.borrow().clone();
    let answers = b
        .run(vec![
            ("2030-02-12T10:02:00Z", offer_command()),
            ("2030-02-12T10:02:01Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(
            &answers[0].1,
            Outcome::WithoutAskingOffer(_, Answering::SomeWithoutAsking)
        ),
        "{answers:?}"
    );
    assert_eq!(*files.rules.borrow(), written);
    assert_eq!(b.bound, [(PEER.to_owned(), PROJECT.to_owned())]);

    // An older automatic rule: the offer is marked, and a yes that cannot be bound (the
    // fact it offered is gone) leaves that rule as it was.
    let (mut b, files) = bench_with_files("unasked-legacy");
    let answers = b
        .run(vec![
            (START, offer_command()),
            ("2030-02-12T10:01:01Z", Command::Stop),
        ])
        .await;
    let Outcome::WithoutAskingOffer(offer, Answering::SomeWithoutAsking) = &answers[0].1 else {
        panic!("{answers:?}");
    };
    let mut changed = (**offer).clone();
    if let Some(first) = changed.facts.first_mut() {
        first.statement.push_str(" (changed)");
    } else {
        changed.project = "elsewhere".into();
    }
    let answers = b
        .run(vec![
            (
                "2030-02-12T10:01:02Z",
                Command::AllowWithoutAsking(Box::new(changed)),
            ),
            ("2030-02-12T10:01:03Z", Command::Stop),
        ])
        .await;
    assert!(
        matches!(
            &answers[0].1,
            Outcome::NotBound {
                answering: Answering::SomeWithoutAsking,
                ..
            }
        ),
        "{answers:?}"
    );
    assert!(
        files.rules.borrow().is_empty(),
        "the older rule is untouched"
    );
    assert!(b.bound.is_empty());
}

/// Reopened with a binding in force, a named active contact is not said to have each reply
/// wait (#253's opening line): its bound replies go out without asking. Before the binding,
/// and after going back to review-first, the line is true and is said.
#[tokio::test(start_paused = true)]
async fn reopened_with_a_binding_no_one_is_said_to_wait_for_each_reply() {
    let (mut b, _files) = bench_with_files("unasked-reopen");
    // The example rules answer fact.lookup automatically: make it review-first, so that
    // the binding (on billing.question) is what decides.
    let waiting = Rule {
        peer: PEER.into(),
        request_type: "fact.lookup".into(),
        project: PROJECT.into(),
        decision: Decision::NeedsApproval,
        require_reviewed: false,
        without_asking: None,
    };
    let _ = b
        .run(vec![
            ("2030-02-12T10:00:10Z", Command::Allow(waiting)),
            ("2030-02-12T10:00:11Z", Command::Stop),
        ])
        .await;
    let _ = b.run(vec![("2030-02-12T10:00:20Z", Command::Stop)]).await;
    assert_eq!(
        b.may_ask,
        [PEER.to_owned()],
        "review-first: the line is true"
    );

    allow_without_asking(&mut b).await;
    let _ = b.run(vec![("2030-02-12T10:05:00Z", Command::Stop)]).await;
    assert_eq!(b.bound, [(PEER.to_owned(), PROJECT.to_owned())]);
    assert!(b.may_ask.is_empty(), "bound, yet said: {:?}", b.may_ask);

    let _ = b
        .run(vec![
            (
                "2030-02-12T10:06:00Z",
                Command::BackToReview {
                    pairing_id: PEER.into(),
                    request_type: "billing.question".into(),
                    project: PROJECT.into(),
                },
            ),
            ("2030-02-12T10:06:01Z", Command::Stop),
        ])
        .await;
    let _ = b.run(vec![("2030-02-12T10:07:00Z", Command::Stop)]).await;
    assert!(b.bound.is_empty());
    assert_eq!(b.may_ask, [PEER.to_owned()], "back to review-first");
}

/// Going back to review in the bound project changes that project's rule only: a rule
/// for the same contact in general is left exactly as it was.
#[tokio::test(start_paused = true)]
async fn going_back_in_one_project_leaves_general_alone() {
    let (mut b, files) = bench_with_files("unasked-back-one");
    let general = Rule {
        peer: PEER.into(),
        request_type: "fact.lookup".into(),
        project: "general".into(),
        decision: Decision::NeedsApproval,
        require_reviewed: false,
        without_asking: None,
    };
    let _ = b
        .run(vec![
            ("2030-02-12T10:00:10Z", Command::Allow(general.clone())),
            ("2030-02-12T10:00:11Z", Command::Stop),
        ])
        .await;
    allow_without_asking(&mut b).await;
    let _ = b
        .run(vec![
            (
                "2030-02-12T10:06:00Z",
                Command::BackToReview {
                    pairing_id: PEER.into(),
                    request_type: "billing.question".into(),
                    project: PROJECT.into(),
                },
            ),
            ("2030-02-12T10:06:01Z", Command::Stop),
        ])
        .await;
    assert!(b.bound.is_empty());
    let rules = files.rules.borrow();
    let in_general: Vec<_> = rules.iter().filter(|r| r.project == "general").collect();
    assert_eq!(in_general.len(), 1, "{rules:?}");
    assert_eq!(in_general[0].decision, general.decision);
    assert_eq!(in_general[0].without_asking, None);
}

/// A request that the rules refuse.
fn refused(id: &str) -> Value {
    let mut message = billing(id);
    message["metadata"]["urn:agent-inbox:v0:request"]["type"] = json!("activity.query");
    message
}

/// Runs a loop in which the hand-over of a reply, or else of a refusal, takes its bytes at
/// 10:30:00 and then needs this long.
async fn taken_at_half_past(b: &mut Bench, reply: bool, seconds: u64) {
    let slow = std::time::Duration::from_secs(seconds);
    b.wire.borrow_mut().slow_for = Some(("req-x1".into(), slow));
    let mut commands = Vec::new();
    if reply {
        let (key, revision) = (key("req-x1"), b.hold("req-x1").await);
        commands.push(("2030-02-12T10:30:00Z", Command::Approve { key, revision }));
    } else {
        let news = (at("2030-02-12T10:30:00Z"), vec![refused("req-x1")], false);
        b.wire.borrow_mut().later.push_back(news);
    }
    commands.push(("2030-02-12T11:00:00Z", Command::Stop));
    b.run(commands).await;
}

fn sent_once(b: &Bench, reply: bool) {
    let sent = match reply {
        true => Out::Reply("req-x1".into()),
        false => Out::Refusal("req-x1".into()),
    };
    assert_eq!(b.out(), [sent]);
    assert!(!b.order.contains(&"refusals uncertain".to_owned()));
    if reply {
        let outcomes: Vec<_> = b.settled.iter().map(|(_, k, r)| (k.clone(), *r)).collect();
        assert_eq!(outcomes, [(key("req-x1"), Released::Sent)]);
    }
}

/// Other stored ciphertext falls due while the bytes of a reply, or of a refusal, are taken
/// and being encrypted (#351). The hand-over goes on to its end and is made once; then
/// everything that fell due is deleted.
#[tokio::test(start_paused = true)]
async fn what_is_stored_and_due_is_deleted_right_after_a_taken_hand_over() {
    for reply in [true, false] {
        let mut b = bench("due-beside");
        let due = [
            "2030-02-12T10:30:01Z",
            "2030-02-12T10:30:02Z",
            "2030-02-12T10:30:02Z",
            "2030-02-12T10:30:03.500Z",
        ];
        {
            let mut wire = b.wire.borrow_mut();
            wire.stored_until = Some(at(due[0]));
            wire.stores_next = due[1..].iter().map(|t| at(t)).collect();
        }
        taken_at_half_past(&mut b, reply, 4).await;
        sent_once(&b, reply);
        assert_eq!(b.wire.borrow().pruned_at, [at("2030-02-12T10:30:04Z"); 4]);
    }
}

/// Whatever falls due while a hand-over is taken: a held reply, a question of the owner, a
/// grant, a share, stored ciphertext, or a pairing that is gone. The hand-over has ten seconds
/// from that deadline on (G12a). It ends in time and was made; or it does not, also if it would
/// end at that very moment, is cut off, is not made again, and the owner is told. What fell due
/// is gone right after, in both cases. A pairing that is gone gives no time at all.
#[tokio::test(start_paused = true)]
async fn whatever_falls_due_gives_a_taken_hand_over_ten_seconds() {
    // Taken at 10:30:00; the other thing is due at 10:30:01.
    let due = "2030-02-12T10:30:01Z";
    for what in ["held", "question", "grant", "share", "stored", "gone"] {
        for (needs, in_time) in [(10_999, true), (11_000, false), (60_000, false)] {
            let in_time = in_time && what != "gone";
            let (mut b, _tx) = agent_bench(&format!("due-{what}-{needs}"));
            let mut commands = Vec::new();
            match what {
                "held" => {
                    let mut other = billing("req-short");
                    other["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!(due);
                    let answer = b.owner.on_request(PEER, &other).await.unwrap();
                    assert_eq!(answer, Answer::Composed(Released::Held));
                }
                "question" => commands.push((
                    START,
                    Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-q1", due),
                    },
                )),
                // Granted at 10:01:01 for 29 minutes.
                "grant" => {
                    let granted = Command::Grant(spec(29, 1));
                    commands.push(("2030-02-12T10:01:01Z", granted));
                }
                "share" => b.wire.borrow_mut().share_ends = Some(at(due)),
                _ => b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:40:00Z")),
            }
            let revision = b.hold("req-x1").await;
            {
                let mut wire = b.wire.borrow_mut();
                let needs = std::time::Duration::from_millis(needs);
                wire.slow_for = Some(("req-x1".into(), needs));
                if what == "stored" {
                    wire.stored_until = Some(at(due));
                }
            }
            let (key_of, then) = (key("req-x1"), "2030-02-12T10:30:00Z");
            let approve = Command::Approve {
                key: key_of.clone(),
                revision,
            };
            commands.push((then, approve));
            commands.push(("2030-02-12T10:31:00Z", Command::Stop));
            let (wire, clock) = (b.wire.clone(), b.clock);
            let goes = async {
                if what == "gone" {
                    clock.go_to(due).await;
                    let mut wire = wire.borrow_mut();
                    wire.revoked = true;
                    wire.version.send_modify(|v| *v += 1);
                }
            };
            tokio::join!(b.run(commands), goes);
            let case = format!("{what} {needs}");
            let ended = match (in_time, what) {
                (true, _) => at("2030-02-12T10:30:10.999Z"),
                (false, "gone") => at(due),
                (false, _) => at("2030-02-12T10:30:11Z"),
            };
            let outcome = match in_time {
                true => Released::Sent,
                false => Released::Uncertain,
            };
            assert_eq!(b.settled[0], (ended, key_of, outcome), "{case}");
            assert_eq!(b.settled.len(), 1 + usize::from(what == "held"), "{case}");
            let replies = b
                .out()
                .iter()
                .filter(|o| **o == Out::Reply("req-x1".into()))
                .count();
            assert_eq!(replies, usize::from(in_time), "{case}");
            let wire = b.wire.borrow();
            match what {
                "held" => {
                    let gone = (ended, key("req-short"), Released::Discarded);
                    assert_eq!(b.settled[1], gone, "{case}");
                }
                "question" => assert_eq!(b.closed.len(), 1, "{case}: {:?}", b.closed),
                // A grant nobody used ends without a word. That its end counted shows in the
                // hand-over that was cut off.
                "grant" => {}
                "share" => assert_eq!(wire.share_ended_at, [ended], "{case}"),
                _ => assert_eq!(wire.pruned_at, [ended], "{case}"),
            }
        }
    }
}

/// Several things fall due at one time, or one after the other: the limit is that of the
/// earliest, and nothing that falls due later begins it again.
#[tokio::test(start_paused = true)]
async fn the_limit_is_that_of_the_earliest_deadline() {
    for (needs, in_time) in [(9, true), (12, false)] {
        let mut b = bench("due-several");
        for (id, until) in [
            ("req-s1", "2030-02-12T10:30:01Z"),
            ("req-s2", "2030-02-12T10:30:01Z"),
            ("req-s3", "2030-02-12T10:30:08Z"),
        ] {
            let mut short = billing(id);
            short["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!(until);
            let answer = b.owner.on_request(PEER, &short).await.unwrap();
            assert_eq!(answer, Answer::Composed(Released::Held));
        }
        b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:30:01Z"));
        b.wire
            .borrow_mut()
            .stores_next
            .push_back(at("2030-02-12T10:30:05Z"));
        taken_at_half_past(&mut b, true, needs).await;
        let ended = match in_time {
            true => at("2030-02-12T10:30:09Z"),
            false => at("2030-02-12T10:30:11Z"),
        };
        assert_eq!(b.out().len(), usize::from(in_time));
        assert_eq!(b.settled.len(), 4);
        assert!(
            b.settled.iter().all(|(when, ..)| *when == ended),
            "{:?}",
            b.settled
        );
        assert_eq!(b.wire.borrow().pruned_at, [ended; 2]);
    }
}

/// The timer wakes late. The limit is still counted from the deadline, and it is looked at
/// before the hand-over goes on: one that would end now, after its limit, is cut off.
#[tokio::test(start_paused = true)]
async fn a_timer_that_wakes_late_moves_no_deadline() {
    for (needs, in_time) in [(10_u64, true), (13, false)] {
        let mut b = bench("late-wake");
        b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:30:01Z"));
        let needs = std::time::Duration::from_secs(needs);
        b.wire.borrow_mut().slow_for = Some(("req-x1".into(), needs));
        let (key, revision) = (key("req-x1"), b.hold("req-x1").await);
        let mut script = script(b.clock);
        script.todo = VecDeque::from([
            (
                at("2030-02-12T10:30:00Z"),
                Command::Approve { key, revision },
            ),
            (at("2030-02-12T10:31:00Z"), Command::Stop),
        ]);
        let clock = b.clock;
        let late = |when: OffsetDateTime| clock.sleep_until(when + Duration::seconds(5));
        b.owner.run(&mut script, late).await;
        let outcome = match in_time {
            true => Released::Sent,
            false => Released::Uncertain,
        };
        assert_eq!(script.settled[0].2, outcome);
        assert_eq!(b.out().len(), usize::from(in_time));
        assert_eq!(b.wire.borrow().pruned_at.len(), 1);
    }
}

/// A reply's own deadline passes while it is encrypted and stored. What was stored is not
/// delivered, and the owner is not told that it was sent.
#[tokio::test(start_paused = true)]
async fn a_reply_whose_own_deadline_passes_during_its_hand_over_is_not_sent() {
    let mut b = bench("own-deadline");
    let mut short = billing("req-x1");
    short["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:30:02Z");
    let answer = b.owner.on_request(PEER, &short).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Held));
    let revision = b.owner.review(&key("req-x1")).unwrap().revision;
    let slow = std::time::Duration::from_secs(4);
    b.wire.borrow_mut().slow_for = Some(("req-x1".into(), slow));
    let key = key("req-x1");
    let approve = Command::Approve {
        key: key.clone(),
        revision,
    };
    b.run(vec![
        ("2030-02-12T10:30:00Z", approve),
        ("2030-02-12T10:31:00Z", Command::Stop),
    ])
    .await;
    assert!(b.out().is_empty());
    let when = at("2030-02-12T10:30:04Z");
    assert_eq!(b.settled, [(when, key, Released::Uncertain)]);
}

/// The store never answers again and the owner types `quit`: it is served at the limit, not
/// never.
#[tokio::test(start_paused = true)]
async fn quit_is_served_at_the_limit_when_the_store_never_answers() {
    let mut b = bench("stalled-quit");
    b.wire.borrow_mut().stalled_after_reading = true;
    b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:30:01Z"));
    let (key, revision) = (key("req-x1"), b.hold("req-x1").await);
    b.run(vec![
        ("2030-02-12T10:30:00Z", Command::Approve { key, revision }),
        ("2030-02-12T10:30:02Z", Command::Stop),
    ])
    .await;
    assert_eq!(b.clock.now(), at("2030-02-12T10:30:11Z"));
    assert_eq!(b.settled[0].2, Released::Uncertain);
}

/// What fell due goes before the next reply is taken: of two approved replies the first is
/// sent, then the held one that expired meanwhile is destroyed, then the second is sent.
#[tokio::test(start_paused = true)]
async fn what_fell_due_goes_before_the_next_reply_is_taken() {
    let mut b = bench("due-between");
    let mut short = billing("req-short");
    short["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:01:01Z");
    let answer = b.owner.on_request(PEER, &short).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Held));
    let first = b.hold("req-b1").await;
    let second = b.hold("req-b2").await;
    b.wire.borrow_mut().down = true;
    assert!(b.owner.approve(&key("req-b1"), first).await.is_err());
    assert!(b.owner.approve(&key("req-b2"), second).await.is_err());
    {
        let mut wire = b.wire.borrow_mut();
        wire.down = false;
        wire.slow_after_reading = Some(std::time::Duration::from_secs(2));
    }
    b.run(vec![("2030-02-12T10:10:00Z", Command::Stop)]).await;
    let order: Vec<_> = b.settled.iter().map(|(_, k, r)| (k.clone(), *r)).collect();
    let expected = [
        (key("req-b1"), Released::Sent),
        (key("req-short"), Released::Discarded),
        (key("req-b2"), Released::Sent),
    ];
    assert_eq!(order, expected);
    assert_eq!(b.settled[0].0, b.settled[1].0, "destroyed right after");
}

/// An `unsupported` answer staged on the line needs the desk. Meanwhile it does not cut off a
/// taken hand-over, does not keep the loop busy, and what is stored and due still goes. After
/// the hand-over it is sent, or, if it expired, dropped.
#[tokio::test(start_paused = true)]
async fn a_staged_answer_waits_for_the_end_of_a_taken_hand_over() {
    for (until, still_due) in [
        ("2030-02-12T10:30:02Z", false),
        ("2030-02-12T10:35:00Z", true),
    ] {
        let mut b = bench("staged-beside");
        let (wire, clock) = (b.wire.clone(), b.clock);
        let stages = async {
            clock.go_to("2030-02-12T10:30:01Z").await;
            let mut wire = wire.borrow_mut();
            wire.staged.push((PEER.into(), "req-u1".into(), at(until)));
            wire.stored_until = Some(at("2030-02-12T10:30:03Z"));
            wire.version.send_modify(|v| *v += 1);
        };
        tokio::join!(taken_at_half_past(&mut b, true, 4), stages);
        let reply = Out::Reply("req-x1".into());
        let unsupported = Out::Unsupported("req-u1".into());
        match still_due {
            true => assert_eq!(b.out(), [reply, unsupported]),
            false => assert_eq!(b.out(), [reply]),
        }
        assert_eq!(b.settled[0].2, Released::Sent);
        assert_eq!(b.wire.borrow().pruned_at, [at("2030-02-12T10:30:04Z")]);
    }
}

/// A held reply expires while a hand-over is taken. The hand-over that ends soon is made. The
/// one that does not is cut off and not offered again, and the owner is told: of a reply, that
/// it may have been sent; of a refusal, the same without whose it was.
#[tokio::test(start_paused = true)]
async fn a_taken_hand_over_that_does_not_end_is_cut_off_and_the_owner_is_told() {
    for (reply, needs) in [(true, 4), (false, 4), (true, 60), (false, 60)] {
        let mut b = bench("held-expires");
        let mut other = billing("req-short");
        other["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] =
            json!("2030-02-12T10:30:01Z");
        let answer = b.owner.on_request(PEER, &other).await.unwrap();
        assert_eq!(answer, Answer::Composed(Released::Held));
        taken_at_half_past(&mut b, reply, needs).await;
        let made = needs == 4;
        assert_eq!(b.out().len(), usize::from(made), "{:?}", b.out());
        let (when, outcome) = match made {
            true => (at("2030-02-12T10:30:04Z"), Released::Sent),
            false => (at("2030-02-12T10:30:11Z"), Released::Uncertain),
        };
        let mut settled = vec![(when, key("req-short"), Released::Discarded)];
        if reply {
            settled.insert(0, (when, key("req-x1"), outcome));
        }
        assert_eq!(b.settled, settled);
        let told = |line: &&String| *line == "refusals uncertain";
        let expected = usize::from(!reply && !made);
        assert_eq!(b.order.iter().filter(told).count(), expected);
        assert_eq!(b.owner.held().count(), 0);
    }
}

/// The same for an agent's questions. The first is taken, and stored ciphertext falls due: if
/// its write ends within ten seconds it is confirmed, else its outcome is uncertain; it is
/// taken once. What fell due goes before the second question is taken.
#[tokio::test(start_paused = true)]
async fn what_falls_due_gives_an_agents_question_past_its_take_ten_seconds() {
    for in_time in [true, false] {
        let (mut b, _tx) = agent_bench(&format!("agent-due-beside-{in_time}"));
        open(&mut b, 1);
        let g = grant(&mut b, 60, 5).await;
        asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
        asked(call(&mut b, 1, HARNESS, ask_seed(&g)));
        b.wire.borrow_mut().after_take_stalled = true;
        b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:03:00Z"));
        let (wire, clock) = (b.wire.clone(), b.clock);
        let ends = async {
            let when = match in_time {
                true => "2030-02-12T10:03:08Z",
                false => "2030-02-12T10:05:00Z",
            };
            clock.go_to(when).await;
            wire.borrow_mut().after_take_stalled = false;
        };
        tokio::join!(b.run(vec![("2030-02-12T10:10:00Z", Command::Stop)]), ends);
        let wire = b.wire.borrow();
        assert_eq!(wire.takes_when_pruned, [1], "the second was taken first");
        assert!(wire.pruned_at[0] <= at("2030-02-12T10:03:10Z"));
        assert_eq!(
            (wire.takes, wire.taken.len()),
            (2, 1 + usize::from(in_time))
        );
        let uncertain =
            |e: &&(OffsetDateTime, AgentEvent)| matches!(e.1, AgentEvent::Uncertain { .. });
        let told = b.events.iter().filter(uncertain).count();
        assert_eq!(told, usize::from(!in_time), "{:?}", b.events);
    }
}

/// What an owner stopped from outside leaves behind: what went out, what was tried at the
/// relay, what was told as settled, what was told as not sent, and when it ended.
type Stopped = (
    Vec<Out>,
    Vec<String>,
    Vec<(String, Released)>,
    Vec<String>,
    OffsetDateTime,
);

/// Runs the loop from 10:00:00 with these commands. At 10:30:00.300 a stop comes from outside
/// (`within`: five seconds for what has a yes) or as `quit`.
async fn stopped(b: &mut Bench, within: bool, commands: Vec<(&str, Command)>) -> Stopped {
    let clock = b.clock;
    let mut script = script(clock);
    script.finishes = within.then(|| std::time::Duration::from_secs(5));
    script.todo = commands.into_iter().map(|(t, c)| (at(t), c)).collect();
    let stop = (at("2030-02-12T10:30:00.300Z"), Command::Stop);
    script.todo.push_back(stop);
    b.owner
        .run(&mut script, |when| clock.sleep_until(when))
        .await;
    let settled = script.settled.into_iter();
    (
        b.out(),
        b.wire.borrow().tried.clone(),
        settled.map(|(_, k, r)| (k.request_id, r)).collect(),
        script.not_sent,
        clock.now(),
    )
}

const YES_AT: &str = "2030-02-12T10:30:00Z";

async fn yes(b: &mut Bench, id: &str) -> (&'static str, Command) {
    let (key, revision) = (key(id), b.hold(id).await);
    (YES_AT, Command::Approve { key, revision })
}

fn seconds(s: f64) -> std::time::Duration {
    std::time::Duration::from_secs_f64(s)
}

/// Stopped from outside right after a yes, while the relay is still asked for the contact's
/// keys: the reply is saved, tried once, and told. At `quit`, which warned, it is not.
#[tokio::test(start_paused = true)]
async fn a_reply_with_a_yes_is_finished_before_a_stop_from_outside() {
    for within in [true, false] {
        let mut b = bench("finish-one");
        b.wire.borrow_mut().slow_before_reading = Some(seconds(1.0));
        let yes = yes(&mut b, "req-x1").await;
        let (out, tried, settled, lost, ended) = stopped(&mut b, within, vec![yes]).await;
        assert!(lost.is_empty());
        if within {
            assert_eq!(out, [Out::Reply("req-x1".into())]);
            assert_eq!(tried, ["req-x1"]);
            assert_eq!(settled, [("req-x1".into(), Released::Sent)]);
            // The relay is asked from the start again, and no longer than that.
            assert_eq!(ended, at("2030-02-12T10:30:01.300Z"));
        } else {
            assert!(out.is_empty() && tried.is_empty() && settled.is_empty());
            assert_eq!(ended, at("2030-02-12T10:30:00.300Z"));
        }
    }
}

/// The relay does not answer in time: the reply never left, and that is told at the limit.
#[tokio::test(start_paused = true)]
async fn what_can_not_be_finished_in_time_is_told_as_not_sent() {
    let mut b = bench("finish-late");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(60.0));
    let yeses = vec![yes(&mut b, "req-x1").await, yes(&mut b, "req-x2").await];
    let (out, tried, settled, lost, ended) = stopped(&mut b, true, yeses).await;
    assert!(out.is_empty() && tried.is_empty() && settled.is_empty());
    assert_eq!(lost, ["req-x1", "req-x2"]);
    assert_eq!(ended, at("2030-02-12T10:30:05.300Z"));

    // Refused at once by the relay: nothing is tried again and again.
    let mut b = bench("finish-down");
    b.wire.borrow_mut().down = true;
    let yes = yes(&mut b, "req-x1").await;
    let (out, _, _, lost, ended) = stopped(&mut b, true, vec![yes]).await;
    assert!(out.is_empty());
    assert_eq!(lost, ["req-x1"]);
    assert_eq!(ended, at("2030-02-12T10:30:00.300Z"));
}

/// A reply that is taken is not cut off at the limit, and nothing more is begun after it. A
/// store that never answers is given up ten seconds later: then it is not known.
#[tokio::test(start_paused = true)]
async fn a_taken_reply_outlives_the_limit_but_not_for_ever() {
    let mut b = bench("finish-taken");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(3.0));
    b.wire.borrow_mut().slow_after_reading = Some(seconds(4.0));
    let yeses = vec![yes(&mut b, "req-x1").await, yes(&mut b, "req-x2").await];
    let (out, tried, settled, lost, ended) = stopped(&mut b, true, yeses).await;
    assert_eq!(out, [Out::Reply("req-x1".into())]);
    assert!(tried.is_empty());
    assert_eq!(settled, [("req-x1".into(), Released::Sent)]);
    assert_eq!(lost, ["req-x2"]);
    assert_eq!(ended, at("2030-02-12T10:30:07.300Z"));

    let mut b = bench("finish-stuck");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(3.0));
    b.wire.borrow_mut().stalled_after_reading = true;
    let yes = yes(&mut b, "req-x1").await;
    let (out, _, settled, lost, ended) = stopped(&mut b, true, vec![yes]).await;
    assert!(out.is_empty() && lost.is_empty());
    assert_eq!(settled, [("req-x1".into(), Released::Uncertain)]);
    assert_eq!(ended, at("2030-02-12T10:30:15.300Z"));
}

/// Only what has a yes: no reply that waits for one, no refusal that is owed, no question of
/// the owner, no news. All are saved, in the order of the yeses, before one is tried.
#[tokio::test(start_paused = true)]
async fn nothing_but_what_has_a_yes_is_finished() {
    let mut b = bench("finish-only");
    b.hold("req-a0").await;
    let mut yeses = vec![yes(&mut b, "req-x2").await, yes(&mut b, "req-x1").await];
    yeses[1].0 = "2030-02-12T10:30:00.100Z";
    {
        let mut wire = b.wire.borrow_mut();
        wire.slow_before_reading = Some(seconds(1.0));
        wire.requests_down = true;
        let news = (
            at("2030-02-12T10:30:00.200Z"),
            vec![refused("req-r")],
            false,
        );
        wire.later.push_back(news);
        let news = (at("2030-02-12T10:30:01Z"), vec![billing("req-new")], false);
        wire.later.push_back(news);
    }
    let asks = Command::Ask {
        pairing_id: PEER.into(),
        message: question("req-own", "2030-02-12T12:00:00Z"),
    };
    let mut commands = yeses;
    commands.insert(1, (YES_AT, asks));
    let (out, tried, settled, lost, _) = stopped(&mut b, true, commands).await;
    let both = ["req-x2", "req-x1"];
    assert_eq!(out, both.map(|id| Out::Reply(id.into())));
    assert_eq!(tried, both);
    assert_eq!(settled, both.map(|id| (id.to_owned(), Released::Sent)));
    assert!(lost.is_empty() && b.wire.borrow().asked.is_empty());
    assert!(b.owner.held().any(|k| *k == key("req-a0")));
}

/// A yes that no longer stands sends nothing: its time ran out, or the contact was removed.
#[tokio::test(start_paused = true)]
async fn a_yes_that_no_longer_stands_is_not_finished() {
    let mut b = bench("finish-expired");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(3.0));
    let mut short = billing("req-short");
    short["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:30:02Z");
    let answer = b.owner.on_request(PEER, &short).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Held));
    let revision = b.owner.review(&key("req-short")).unwrap().revision;
    let key = key("req-short");
    let yeses = vec![
        (YES_AT, Command::Approve { key, revision }),
        yes(&mut b, "req-x1").await,
    ];
    let (out, _, settled, lost, ended) = stopped(&mut b, true, yeses).await;
    assert_eq!(out, [Out::Reply("req-x1".into())]);
    let ends = [
        ("req-short", Released::Discarded),
        ("req-x1", Released::Sent),
    ];
    assert_eq!(settled, ends.map(|(id, end)| (id.to_owned(), end)));
    assert!(lost.is_empty());
    assert_eq!(ended, at("2030-02-12T10:30:05Z"));

    let mut b = bench("finish-revoked");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(3.0));
    let revoke = Command::Revoke(PEER.into());
    let commands = vec![yes(&mut b, "req-x1").await, (YES_AT, revoke)];
    let (out, tried, settled, lost, _) = stopped(&mut b, true, commands).await;
    assert!(out.is_empty() && tried.is_empty() && lost.is_empty());
    assert_eq!(settled, [("req-x1".into(), Released::Discarded)]);
}

/// The stop comes while the reply is being saved: it is saved, and then it has its one try as
/// well. One that was already told as on its way has none: a send of it may be under way.
#[tokio::test(start_paused = true)]
async fn a_reply_saved_at_the_very_stop_is_tried_once() {
    let mut b = bench("finish-saving");
    b.wire.borrow_mut().slow_after_reading = Some(seconds(1.0));
    let yeses = vec![yes(&mut b, "req-x1").await, yes(&mut b, "req-x2").await];
    let (out, tried, settled, lost, ended) = stopped(&mut b, true, yeses).await;
    let saved: Vec<_> = tried.iter().map(|id| Out::Reply(id.clone())).collect();
    assert_eq!((&out, out.len()), (&saved, 2));
    assert_eq!((settled.len(), lost.len()), (2, 0));
    assert_eq!(ended, at("2030-02-12T10:30:02Z"));

    // An automatic reply is saved as always, and has no extra try.
    let mut b = bench("finish-auto");
    b.wire.borrow_mut().slow_after_reading = Some(seconds(1.0));
    let automatic = example("request")["content"]["body"]["message"].clone();
    let news = (at(YES_AT), vec![automatic], false);
    b.wire.borrow_mut().later.push_back(news);
    let (out, tried, ..) = stopped(&mut b, true, vec![]).await;
    assert_eq!((out.len(), tried.len()), (1, 0));

    let mut b = bench("finish-saved");
    b.wire.borrow_mut().slow_after_reading = Some(seconds(0.1));
    let yes = yes(&mut b, "req-x1").await;
    let (out, tried, ..) = stopped(&mut b, true, vec![yes]).await;
    assert_eq!((out.len(), tried.len()), (1, 0));
}

/// The stop came long before the loop could look at it: no time is left, nothing is begun, and
/// what had a yes is told all the same.
#[tokio::test(start_paused = true)]
async fn a_stop_that_is_seen_late_still_says_what_was_not_sent() {
    let mut b = bench("finish-none");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(1.0));
    let clock = b.clock;
    let mut script = script(clock);
    script.finishes = Some(seconds(0.0));
    let (when, yes) = yes(&mut b, "req-x1").await;
    script.todo = [
        (at(when), yes),
        (at("2030-02-12T10:30:00.300Z"), Command::Stop),
    ]
    .into();
    b.owner
        .run(&mut script, |when| clock.sleep_until(when))
        .await;
    assert!(b.out().is_empty() && script.settled.is_empty());
    assert_eq!(script.not_sent, ["req-x1"]);
}

/// The relay does not answer the one try: the reply stays saved, and the loop ends at the limit.
#[tokio::test(start_paused = true)]
async fn the_one_try_ends_with_the_time() {
    let mut b = bench("finish-try");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(1.0));
    b.wire.borrow_mut().deliver_stalled = true;
    let yeses = vec![yes(&mut b, "req-x1").await, yes(&mut b, "req-x2").await];
    let (out, tried, _, lost, ended) = stopped(&mut b, true, yeses).await;
    assert_eq!((out.len(), lost.len()), (2, 0));
    assert_eq!(tried, ["req-x1"]);
    assert_eq!(ended, at("2030-02-12T10:30:05.300Z"));
}

/// Runs `work`, and after this long lets so much time pass at once: every timer that was reached
/// in it fires late, together.
async fn with_a_late_wake(work: impl std::future::Future<Output = ()>, after: f64, jump: f64) {
    let jumps = async {
        tokio::time::sleep(seconds(after)).await;
        tokio::time::advance(seconds(jump)).await;
    };
    tokio::join!(work, jumps);
}

/// The limit of a taken hand-over is ten seconds after the earliest deadline that was reached, a
/// question's of the owner too, or after the end of the time, whichever is first. It is a fixed
/// moment: seen late, with the work ready as well, it is over all the same.
#[tokio::test(start_paused = true)]
async fn the_limit_of_a_taken_reply_is_a_fixed_moment() {
    // Taken at 10:30:01.3; the time ends at 10:30:05.3, and its limit is at 10:30:15.3.
    for (due, needs, late, sent) in [
        // (something else due, seconds the work needs, all seen late, sent)
        (None, 13.0, false, true),
        (None, 15.0, false, false),
        (None, 15.0, true, false),
        (Some("2030-02-12T10:30:02Z"), 10.0, false, true),
        (Some("2030-02-12T10:30:02Z"), 11.5, false, false),
        (Some("2030-02-12T10:30:02Z"), 11.5, true, false),
    ] {
        for ask in [false, true] {
            let mut b = bench("finish-limit");
            b.wire.borrow_mut().slow_before_reading = Some(seconds(1.0));
            b.wire.borrow_mut().slow_after_reading = Some(seconds(needs));
            let mut commands = vec![yes(&mut b, "req-x1").await];
            match due {
                Some(due) if ask => {
                    let asks = Command::Ask {
                        pairing_id: PEER.into(),
                        message: question("req-own", due),
                    };
                    commands.insert(0, ("2030-02-12T10:20:00Z", asks));
                }
                _ => b.wire.borrow_mut().stored_until = due.map(at),
            }
            let mut outcome = None;
            let clock = b.clock;
            let jumps = async {
                if late {
                    clock.go_to("2030-02-12T10:30:04Z").await;
                    tokio::time::advance(seconds(20.0)).await;
                }
            };
            let work = async { outcome = Some(stopped(&mut b, true, commands).await) };
            tokio::join!(work, jumps);
            let (out, tried, settled, lost, _) = outcome.unwrap();
            let end = if sent {
                Released::Sent
            } else {
                Released::Uncertain
            };
            let what = format!("{due:?} {needs} {late} {ask}");
            assert_eq!(settled, [("req-x1".into(), end)], "{what}");
            assert_eq!((out.len(), lost.len()), (usize::from(sent), 0), "{what}");
            // After the time nothing is begun.
            assert!(tried.is_empty(), "{what}");
        }
    }
}

/// Not taken yet when its time is over, and the relay's answer comes at the same late moment:
/// nothing is begun.
#[tokio::test(start_paused = true)]
async fn a_late_wake_begins_nothing_after_the_time() {
    let mut b = bench("finish-late-wake");
    b.wire.borrow_mut().slow_before_reading = Some(seconds(6.0));
    let yeses = vec![yes(&mut b, "req-x1").await];
    let mut outcome = None;
    let after = (at("2030-02-12T10:30:01Z") - b.clock.now()).as_seconds_f64();
    let work = async { outcome = Some(stopped(&mut b, true, yeses).await) };
    with_a_late_wake(work, after, 20.0).await;
    let (out, tried, settled, lost, _) = outcome.unwrap();
    assert!(out.is_empty() && tried.is_empty() && settled.is_empty());
    assert_eq!(lost, ["req-x1"]);
}

/// The relay does not answer the one try, and deadlines are kept all the same: a held reply, a
/// share's question and stored ciphertext go at their own time. The try is not made again.
#[tokio::test(start_paused = true)]
async fn deadlines_are_kept_while_the_one_try_is_stuck() {
    let mut b = bench("finish-stuck-try");
    b.wire.borrow_mut().deliver_stalled = true;
    b.wire.borrow_mut().slow_after_reading = Some(seconds(1.0));
    let mut short = billing("req-short");
    short["metadata"]["urn:agent-inbox:v0:request"]["expiresAt"] = json!("2030-02-12T10:30:02Z");
    let answer = b.owner.on_request(PEER, &short).await.unwrap();
    assert_eq!(answer, Answer::Composed(Released::Held));
    b.wire.borrow_mut().stored_until = Some(at("2030-02-12T10:30:03Z"));
    b.wire.borrow_mut().share_ends = Some(at("2030-02-12T10:30:04Z"));
    let yeses = vec![yes(&mut b, "req-x1").await];
    let (out, tried, settled, lost, ended) = stopped(&mut b, true, yeses).await;
    assert_eq!((out.len(), lost.len()), (1, 0));
    assert_eq!(tried, ["req-x1"]);
    assert!(settled.contains(&("req-short".into(), Released::Discarded)));
    let wire = b.wire.borrow();
    assert_eq!(wire.pruned_at, [at("2030-02-12T10:30:03Z")]);
    assert_eq!(wire.share_ended_at, [at("2030-02-12T10:30:04Z")]);
    // The stop was served after the save, at 10:30:01; this console counts from there.
    assert_eq!(ended, at("2030-02-12T10:30:06Z"));
}

/// What was told as not sent is gone: the very same owner, run again with a relay that answers,
/// sends nothing of it. After `quit` it is still there, as ever, and goes.
#[tokio::test(start_paused = true)]
async fn what_was_told_as_not_sent_never_goes_out_later() {
    for within in [true, false] {
        let mut b = bench("finish-again");
        b.wire.borrow_mut().slow_before_reading = Some(seconds(60.0));
        let waits = b.hold("req-a0").await;
        let yeses = vec![yes(&mut b, "req-x1").await];
        let (out, _, _, lost, _) = stopped(&mut b, within, yeses).await;
        assert!(out.is_empty());
        assert_eq!(lost.len(), usize::from(within));
        let held: Vec<ItemKey> = b.owner.held().cloned().collect();
        assert!(held.contains(&key("req-a0")) && waits > 0);
        assert_eq!(held.contains(&key("req-x1")), !within);

        b.wire.borrow_mut().slow_before_reading = None;
        b.run(vec![("2030-02-12T10:40:00Z", Command::Stop)]).await;
        let sent = [Out::Reply("req-x1".into())];
        assert_eq!(b.out(), if within { &[][..] } else { &sent[..] });
    }
}

/// What the owner reads while it takes a moment is what is so then: one that is not saved yet,
/// or one that is saved and whose one try the relay does not answer.
#[tokio::test(start_paused = true)]
async fn what_is_still_worked_on_is_told_as_it_is_then() {
    for (keys_take, saved) in [(1.0, false), (0.4, true)] {
        let mut b = bench("finish-still");
        b.wire.borrow_mut().slow_before_reading = Some(seconds(keys_take));
        b.wire.borrow_mut().deliver_stalled = true;
        let clock = b.clock;
        let mut script = script(clock);
        script.finishes = Some(seconds(5.0));
        let (when, yes) = yes(&mut b, "req-x1").await;
        let stop = (at("2030-02-12T10:30:00.300Z"), Command::Stop);
        script.todo = [(at(when), yes), stop].into();
        b.owner
            .run(&mut script, |when| clock.sleep_until(when))
            .await;
        let one = vec!["req-x1".to_owned()];
        let still = if saved { (vec![], one) } else { (one, vec![]) };
        assert_eq!(script.still, [still], "{keys_take}");
        assert!(script.not_sent.is_empty());
    }
}
