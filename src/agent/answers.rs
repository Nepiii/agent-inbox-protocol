//! What leaves for a share and what comes back (Decision 017, "Waiting questions are kept"):
//! the owner's answers and refusals, and the questions of a person who uses a link.
//!
//! None of it goes through the queue of ordinary messages, which offers a message again by
//! itself. Here one message is checked, written down as handed over, sent once and written down
//! as what became of it, in one turn of the agent: whoever stops a share waits for that turn or
//! drops it, and nothing is left behind that could still send. What was dropped after it was
//! written down may have left; it is looked for and never sent again.

use sha2::{Digest, Sha256};

use super::*;
use crate::share::acts::LinkNews;
use crate::share::answer::{Answer, NoQuote, NotTaken, Quote, Says, ANSWER, NOT_TAKEN};
use crate::share::asking::{Came, Stands};
use crate::share::attempt::Attempts;
use crate::share::connect::{Device, QUESTION};
use crate::share::decided::{Became, Handing};
use crate::share::opened::{self, Why};
use crate::share::record::{Refused, Share, Shares};
use crate::share::waiting::Place;
use crate::share::Snapshot;

/// One message that may be due.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Due {
    /// The owner's answer with this ID, on this share.
    Answer { share: String, id: String },
    /// That this question was beyond a limit.
    Refusal { share: String, question: String },
    /// This inbox's own question, on this request.
    Question { request: String, id: String },
}

/// How long what is approved may take before it is said that it can't leave now.
const SOON: time::Duration = time::Duration::seconds(10);
/// An answer older than this was fetched, and did not come just now.
const LIVE: time::Duration = time::Duration::minutes(1);

/// Whether an answer that the relay got at `sent` came just now. Not if that is in the future:
/// one of the two clocks is wrong then.
fn is_live(sent: OffsetDateTime, now: OffsetDateTime) -> bool {
    (time::Duration::ZERO..LIVE).contains(&(now - sent))
}

#[test]
fn only_what_the_relay_got_within_the_last_minute_came_just_now() {
    let now = OffsetDateTime::UNIX_EPOCH;
    let ms = time::Duration::milliseconds;
    for (ago, live) in [(-1, false), (0, true), (59_999, true), (60_000, false)] {
        assert_eq!(is_live(now - ms(ago), now), live, "{ago}");
    }
}

/// The longest one look may keep this inbox from everything else.
const LOOK_FOR: std::time::Duration = std::time::Duration::from_secs(5);
const LONGEST_PAUSE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// When it is looked for what may have been sent.
pub(super) struct Look {
    next: Option<tokio::time::Instant>,
    pause: std::time::Duration,
    /// What was looked for already, the longest ago first: a room that takes all the time of a
    /// look never keeps the others from theirs.
    done: Vec<Due>,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            next: None,
            pause: std::time::Duration::from_secs(20),
            done: Vec::new(),
        }
    }
}

/// Where a checked message goes, and what it says.
#[derive(PartialEq, Eq)]
struct Good {
    pairing: String,
    what: What,
}

/// One message, and the first of the ends that apply to it: from there on it may not leave.
#[derive(PartialEq, Eq)]
struct What {
    kind: &'static str,
    object: String,
    ends: OffsetDateTime,
}

enum Judged {
    Good(Good),
    /// Nothing is wrong, and it can't begin now.
    Later,
    /// A check failed: it never leaves.
    Failed,
    /// It is not due any more.
    Gone,
}

/// The digest that finds an encrypted event again: of its content in its one form, as a relay
/// may give the members in another order.
pub(super) fn content_digest(content: &Value) -> Option<String> {
    let one = serde_json_canonicalizer::to_string(content).ok()?;
    Some(crate::relay::hex(&Sha256::digest(one.as_bytes())))
}

pub(super) fn is_unreached<T>(pass: &Result<T, AgentError>) -> bool {
    matches!(
        pass,
        Err(AgentError::Transport(TransportError::Unreachable(_)))
    )
}

/// The room of this share, once the two are connected in it.
fn ready_room(share: &Share) -> Option<&str> {
    share.setup().filter(|s| s.ready())?.step().room()
}

/// Whether an event of this account is that very message: its encrypted content, and its
/// transaction where the relay names one.
fn is_that(event: &Value, handing: &Handing) -> bool {
    let named = event.pointer("/unsigned/transaction_id");
    event["type"] == "m.room.encrypted"
        && named.is_none_or(|t| *t == Value::String(handing.transaction.clone()))
        && content_digest(&event["content"]).as_ref() == Some(&handing.event)
}

impl<T: Transport> Agent<T> {
    /// Sends each answer, refusal and question that is due, once. A relay that fails before a
    /// message is handed over leaves it due, and ends this pass with the error.
    pub async fn send_for_shares(&mut self) -> Result<(), AgentError> {
        self.ensure_running()?;
        self.left_behind().await?;
        let mut all = self.due_for_shares().await?;
        // A room the relay does not answer for never keeps the others from their turn: what was
        // not tried yet goes first, then what failed longest ago.
        all.sort_by_key(|due| self.held_up.iter().position(|held| held == due));
        for due in all {
            if !self.history.settled() {
                return Ok(());
            }
            let sent = self.send_one(&due).await;
            if let Due::Answer { share, id } = &due {
                self.tell_answer(share, id, false).await?;
            }
            if let Due::Question { request, id } = &due {
                self.tell_question(request, id).await?;
            }
            if sent.is_err() {
                self.held_up.retain(|held| *held != due);
                self.held_up.push(due.clone());
            }
            sent?;
        }
        self.held_up.clear();
        Ok(())
    }

    /// Said to be on its way: if it still waits in a few seconds, that is said then.
    pub(super) fn tell_soon(&mut self, due: Due) {
        self.on_its_way
            .push((due, OffsetDateTime::now_utc() + SOON));
    }

    /// Says of what was to leave within seconds, and did not, that it still waits.
    pub(super) async fn tell_waits(&mut self, now: OffsetDateTime) -> Result<(), AgentError> {
        let late = |(_, at): &(Due, OffsetDateTime)| *at <= now;
        let (late, rest) = std::mem::take(&mut self.on_its_way)
            .into_iter()
            .partition(late);
        self.on_its_way = rest;
        let late: Vec<(Due, OffsetDateTime)> = late;
        for (due, _) in late {
            match due {
                Due::Answer { share, id } => {
                    let said = opened::said(&self.shares().await?, &share, &id, 0);
                    let said = said.filter(|s| s.became == Became::Ready);
                    let news = said.map(|s| LinkNews::Answered(Box::new(s)));
                    self.link_news.extend(news);
                }
                Due::Question { request, id } => {
                    let tells = self.tells_of(&request, &id).await?;
                    let tells = tells.filter(|t| t.what == Stands::Ready);
                    let news = tells.map(|t| LinkNews::Tells(Box::new(t)));
                    self.link_news.extend(news);
                }
                Due::Refusal { .. } => {}
            }
        }
        Ok(())
    }

    /// What is wrong with the connection of this share, or of this request of the inbox's own.
    pub(super) fn halted_for(&self, share: &str, mine: bool) -> Option<Why> {
        let of = |p: &&Pairing| {
            let linked = p.linked.as_ref();
            linked.is_some_and(|l| l.mine == mine && l.share == share)
        };
        match &self.state.pairings.values().find(of)?.state {
            PairingState::Suspended(why) if why == history::LEFT || why == history::THIRD => {
                Some(Why::Room)
            }
            PairingState::Suspended(_) => Some(Why::Device),
            _ => None,
        }
    }

    /// Tells the owner what became of an answer, unless it still waits.
    async fn tell_answer(&mut self, share: &str, id: &str, found: bool) -> Result<(), AgentError> {
        let said = opened::said(&self.shares().await?, share, id, 0);
        if let Some(mut said) = said.filter(|s| s.became != Became::Ready) {
            let last = said.became == Became::Withdrawn;
            let key = (share.to_owned(), id.to_owned());
            if last && !self.told_answers.insert(key) {
                return Ok(());
            }
            said.found = found;
            said.why = said.why.or_else(|| self.halted_for(share, false));
            self.link_news.push(LinkNews::Answered(Box::new(said)));
        }
        Ok(())
    }

    /// Says of each answer that never left that it did not, whatever ended it: a check, its
    /// question's end, or the share's. Once in this window, and again after an opening until the
    /// owner has seen it.
    pub(super) async fn tell_withdrawn(&mut self) -> Result<(), AgentError> {
        let mut all = Vec::new();
        for (share, _, _, waiting) in self.shares().await?.questions() {
            let untold = waiting.decided().filter(|(d, _)| d.untold());
            all.extend(untold.map(|(d, _)| (share.to_owned(), d.id().to_owned())));
        }
        for (share, id) in all {
            self.tell_answer(&share, &id, false).await?;
        }
        Ok(())
    }

    /// The same of a question of this inbox. Its end is told apart from this.
    async fn tell_question(&mut self, request: &str, id: &str) -> Result<(), AgentError> {
        let tells = self.tells_of(request, id).await?;
        let tells = tells.filter(|t| matches!(t.what, Stands::Sent | Stands::Unknown));
        let news = tells.map(|t| LinkNews::Tells(Box::new(t)));
        self.link_news.extend(news);
        Ok(())
    }

    /// Right after the owner's yes: one pass, and what became of this answer in it. The yes is
    /// recorded, whatever the pass comes to.
    pub(super) async fn send_now(
        &mut self,
        share: &str,
        answer: &str,
        files: usize,
    ) -> Result<opened::Done, AgentError> {
        let pass = self.send_for_shares().await;
        // Said as the result of the yes, and not once more.
        let this = |n: &LinkNews| matches!(n, LinkNews::Answered(s) if s.answer == answer);
        self.link_news.retain(|n| !this(n));
        let mut said = opened::said(&self.shares().await?, share, answer, files);
        if let Some(said) = &mut said {
            said.unreached = is_unreached(&pass);
            said.sending = said.became == Became::Ready && !said.unreached;
            if said.sending {
                self.tell_soon(Due::Answer {
                    share: share.to_owned(),
                    id: answer.to_owned(),
                });
            }
            said.why = said.why.or_else(|| self.halted_for(share, false));
        }
        Ok(said.map_or(opened::Done::Gone { answered: false }, |s| {
            opened::Done::Said(Box::new(s))
        }))
    }

    /// Says once in this window that nobody will find out about this answer: it was looked for at
    /// the relay after its question's end, `since`, and not found.
    async fn tell_unsettled(
        &mut self,
        share: &str,
        looked: &str,
        since: OffsetDateTime,
    ) -> Result<(), AgentError> {
        let all = opened::unsettled(&self.shares().await?, since);
        for unsettled in all
            .into_iter()
            .filter(|u| u.share == share && u.answer == looked)
        {
            let key = (unsettled.share.clone(), unsettled.answer.clone());
            if self.told_answers.insert(key) {
                self.link_news.push(LinkNews::Unsettled(unsettled));
            }
        }
        Ok(())
    }

    /// Looks for what may have been sent: soon after it was handed over, and ever more rarely.
    /// Never for long, as nothing else of this inbox goes on meanwhile.
    pub(super) async fn look_if_due(&mut self) {
        let now = tokio::time::Instant::now();
        if self.look.next.is_some_and(|next| now < next) {
            return;
        }
        self.look.next = Some(now + self.look.pause);
        self.look.pause = (self.look.pause * 2).min(LONGEST_PAUSE);
        let _ = tokio::time::timeout(LOOK_FOR, self.look_for_sent()).await;
    }

    /// A pass before this one was dropped after it had written `handed`.
    async fn left_behind(&mut self) -> Result<(), AgentError> {
        let mut shares = self.shares().await?;
        if shares.reopened() {
            self.set_shares(&shares).await?;
        }
        let mut attempts = self.attempts().await?;
        if attempts.reopened() {
            self.set_attempts(&attempts).await?;
        }
        Ok(())
    }

    async fn due_for_shares(&self) -> Result<Vec<Due>, AgentError> {
        let now = OffsetDateTime::now_utc();
        let mut due = Vec::new();
        for share in self.shares().await?.all() {
            let of = share.id();
            due.extend(share.waiting().ready(now).map(|ready| Due::Answer {
                share: of.to_owned(),
                id: ready.answer.id().to_owned(),
            }));
            due.extend(share.waiting().refusals(now).map(|id| Due::Refusal {
                share: of.to_owned(),
                question: id.to_owned(),
            }));
        }
        for asked in self.attempts().await?.all() {
            let ready = asked.asking().questions();
            let ready = ready.filter(|(stands, _)| *stands == Stands::Ready);
            due.extend(ready.map(|(_, question)| Due::Question {
                request: asked.id().to_owned(),
                id: question.id().to_owned(),
            }));
        }
        Ok(due)
    }

    async fn send_one(&mut self, due: &Due) -> Result<(), AgentError> {
        // Before the relay is asked anything for it.
        let now = self.clock.after("the wait for its turn");
        let Judged::Good(good) = self.judge(due, now).await? else {
            return Ok(());
        };
        let (room, batch) = match self.keyed(&good.pairing).await {
            Ok(keyed) => keyed,
            Err(AgentError::HistoryOpen) => return Ok(()),
            // The pairing is halted by now.
            Err(AgentError::BindingFailed(_) | AgentError::PairingNotActive) => {
                return self.not_any_more(due).await;
            }
            Err(e) => return Err(e),
        };
        // Again: the relay may have taken long to answer.
        let now = self.clock.after("the keys");
        let Judged::Good(good) = self.judge(due, now).await? else {
            return Ok(());
        };
        if !self.history.settled() {
            return Ok(());
        }
        let sealed = self
            .sealed(
                &good.pairing,
                &room,
                batch,
                good.what.kind,
                good.what.object.clone(),
            )
            .await;
        let sealed = match sealed {
            Err(AgentError::BindingFailed(_)) => return self.not_any_more(due).await,
            sealed => sealed?,
        };
        let content: Value = serde_json::from_str(&sealed).map_err(state_err)?;
        self.save()?;
        // What was encrypted is still what may leave: the same bytes, on the same share, with
        // its copy read once more. If not, nobody ever gets it.
        let now = self.clock.after("the encryption");
        match self.judge(due, now).await? {
            Judged::Good(last) if last == good && self.history.settled() => {}
            _ => return Ok(()),
        }
        let handing = Handing {
            room: room.to_string(),
            transaction: TransactionId::new().to_string(),
            event: content_digest(&content).ok_or(AgentError::Protocol("encrypted content"))?,
        };
        if !self.hand(due, &handing, good.what.ends).await? {
            return Ok(());
        }
        let path = format!(
            "{CS}/rooms/{}/send/m.room.encrypted/{}",
            enc(room.as_str()),
            enc(&handing.transaction)
        );
        // The writing may have taken long too. What is written as handed over is not taken back
        // by that: it is never offered again, and nobody is told that it was sent.
        let now = self.clock.after("the writing");
        let may = now < good.what.ends && self.history.settled() && self.ensure_running().is_ok();
        let sent = match may {
            true => self
                .transport
                .call(Method::Put, &path, Some(content))
                .await
                .ok(),
            false => None,
        };
        // Only a success for this very transaction says that the relay has it.
        let has = sent.is_some_and(|v| v["event_id"].as_str().is_some_and(|id| !id.is_empty()));
        self.became(due, has).await
    }

    /// For tests only: a message of any kind through the room of this share or request, with no
    /// yes and no record, as a later version may send one.
    #[cfg(feature = "test-support")]
    pub async fn send_any_kind(
        &mut self,
        link: &str,
        kind: &str,
        object: &str,
    ) -> Result<(), AgentError> {
        let mut pairings = self.state.pairings.values();
        let of = |p: &&crate::pairing::Pairing| p.linked.as_ref().is_some_and(|l| l.share == link);
        let pairing = pairings.find(of).map(|p| p.id.clone());
        let pairing = pairing.ok_or(AgentError::PairingNotActive)?;
        let (room, batch) = self.keyed(&pairing).await?;
        let sealed = self
            .sealed(&pairing, &room, batch, kind, object.to_owned())
            .await?;
        self.save()?;
        let content: Value = serde_json::from_str(&sealed).map_err(state_err)?;
        let path = format!(
            "{CS}/rooms/{}/send/m.room.encrypted/{}",
            enc(room.as_str()),
            enc(TransactionId::new().as_str())
        );
        self.transport
            .call(Method::Put, &path, Some(content))
            .await?;
        Ok(())
    }

    /// The pairing was halted on the way: the check that sees it writes it down.
    async fn not_any_more(&mut self, due: &Due) -> Result<(), AgentError> {
        let now = self.clock.after("the halt");
        self.judge(due, now).await.map(|_| ())
    }

    /// Everything that the yes was about, and everything that may have changed since. A check
    /// that fails is written down here.
    async fn judge(&mut self, due: &Due, now: OffsetDateTime) -> Result<Judged, AgentError> {
        match due {
            Due::Answer { share, id } => {
                let mut shares = self.shares().await?;
                let before = shares.clone();
                let judged = self.judge_answer(&mut shares, share, id, now);
                if let (Judged::Failed, Some(w)) = (&judged, shares.waiting_of(share)) {
                    w.withdraw(id);
                }
                if shares != before {
                    self.set_shares(&shares).await?;
                }
                Ok(judged)
            }
            Due::Refusal { share, question } => {
                let mut shares = self.shares().await?;
                let before = shares.clone();
                let judged = self.judge_refusal(&mut shares, share, question, now);
                if let (Judged::Failed, Some(w)) = (&judged, shares.waiting_of(share)) {
                    w.retire(question);
                }
                if shares != before {
                    self.set_shares(&shares).await?;
                }
                Ok(judged)
            }
            Due::Question { request, id } => {
                let mut attempts = self.attempts().await?;
                let judged = self.judge_question(&attempts, request, id, now);
                let failed = matches!(judged, Judged::Failed);
                if failed && attempts.asking_of(request).is_some_and(|a| a.withdraw(id)) {
                    self.set_attempts(&attempts).await?;
                }
                Ok(judged)
            }
        }
    }

    fn judge_answer(
        &self,
        shares: &mut Shares,
        share: &str,
        id: &str,
        now: OffsetDateTime,
    ) -> Judged {
        let Some(live) = shares.all().iter().find(|s| s.id() == share) else {
            return Judged::Gone;
        };
        let ready = live.waiting().ready(now).find(|r| r.answer.id() == id);
        let Some(ready) = ready else {
            return Judged::Gone;
        };
        let same = live
            .used_by()
            .is_some_and(|used| used.who == ready.bound.to)
            && live.revision() == ready.bound.revision
            && live.copy_digest() == ready.bound.copy
            && ready_room(live) == Some(&*ready.bound.room);
        let ends = live.waiting().until(ready.answer.question());
        let (made, ends) = (live.made(), ends.map(|e| e.min(live.until())));
        let Some(ends) = ends.filter(|ends| same && now < *ends) else {
            return Judged::Failed;
        };
        // For every kind: the yes was given beside this copy.
        let copy = match self.whole_copy(shares, share) {
            Ok(copy) => copy,
            Err(judged) => return judged,
        };
        // Reading it may have taken long.
        if self.clock.after("the copy") >= ends {
            return Judged::Failed;
        }
        if let Says::Quote { copied, passages } = ready.answer.says() {
            if crate::share::answer::copied(made).as_ref() != Some(copied) {
                return Judged::Failed;
            }
            for passage in passages {
                match Quote::from(&copy, &passage.path, passage.first, passage.last) {
                    Ok(again) if again == *passage => {}
                    // It was whole a moment ago: the share ends as if it had been found then.
                    Err(NoQuote::Changed) => {
                        shares.altered(share);
                        return Judged::Failed;
                    }
                    _ => return Judged::Failed,
                }
            }
        }
        let (to, room) = (&ready.bound.to, Some(ready.bound.room.as_str()));
        let (kind, object) = (ANSWER, ready.answer.object());
        self.placed(share, false, to, room, What { kind, object, ends })
    }

    /// The same checks as for an answer: a refusal is one more thing said through this share.
    fn judge_refusal(
        &self,
        shares: &mut Shares,
        share: &str,
        question: &str,
        now: OffsetDateTime,
    ) -> Judged {
        let live = |s: &&Share| s.id() == share && s.ended().is_none();
        let Some(live) = shares.all().iter().find(live) else {
            return Judged::Gone;
        };
        if !live.waiting().refusals(now).any(|id| id == question) {
            return Judged::Gone;
        }
        let ends = live.waiting().until(question).map(|e| e.min(live.until()));
        let to = live.used_by().map(|used| used.who.clone());
        let room = ready_room(live).map(str::to_owned);
        let (Some(ends), Some(to), Some(room)) = (ends.filter(|e| now < *e), to, room) else {
            return Judged::Failed;
        };
        let Ok(not) = NotTaken::new(question) else {
            return Judged::Failed;
        };
        if let Err(judged) = self.whole_copy(shares, share) {
            return judged;
        }
        if self.clock.after("the copy") >= ends {
            return Judged::Failed;
        }
        let (kind, object) = (NOT_TAKEN, not.object());
        self.placed(share, false, &to, Some(&room), What { kind, object, ends })
    }

    /// The share's copy, checked whole. A change ends the share; one that can't be read now ends
    /// nothing but what was about to leave.
    fn whole_copy(&self, shares: &mut Shares, share: &str) -> Result<Snapshot, Judged> {
        shares.copy_of(&self.dir, share).map_err(|why| match why {
            Refused::NoShare => Judged::Gone,
            _ => Judged::Failed,
        })
    }

    fn judge_question(
        &self,
        attempts: &Attempts,
        request: &str,
        id: &str,
        now: OffsetDateTime,
    ) -> Judged {
        let Some(asked) = attempts.get(request) else {
            return Judged::Gone;
        };
        let mut questions = asked.asking().questions();
        let ready = questions.find(|(stands, q)| q.id() == id && *stands == Stands::Ready);
        match ready {
            Some((_, question)) if question.until() > now => {
                let (to, room) = (asked.owner(), asked.room());
                let (object, ends) = (question.object(), question.until());
                let kind = QUESTION;
                self.placed(request, true, to, room, What { kind, object, ends })
            }
            // Its end is said when everything the relay had was taken in.
            _ => Judged::Gone,
        }
    }

    /// The pairing of this share, if it is still with exactly this device and in this room.
    fn placed(
        &self,
        share: &str,
        mine: bool,
        to: &Device,
        room: Option<&str>,
        what: What,
    ) -> Judged {
        let of = |p: &&Pairing| {
            let linked = p.linked.as_ref();
            linked.is_some_and(|l| l.mine == mine && l.share == share)
        };
        // Made from the record at the next pass, if the program stopped between the two.
        let Some(pairing) = self.state.pairings.values().find(of) else {
            return Judged::Later;
        };
        let linked = pairing.linked.as_ref();
        let stands = pairing.state == PairingState::Active
            && linked.is_some_and(|l| !l.ended && !l.changed)
            && pairing.pin == pin_of(to)
            && room.is_some()
            && pairing.room_id.as_deref() == room;
        if !stands {
            return Judged::Failed;
        }
        if !pairing.is_covered() || pairing.departed.is_some() {
            return Judged::Later;
        }
        Judged::Good(Good {
            pairing: pairing.id.clone(),
            what,
        })
    }

    /// Written and flushed before the relay is asked. False, and nothing written, if it may not
    /// leave any more: it is `ends` by the time the records are here.
    async fn hand(
        &mut self,
        due: &Due,
        handing: &Handing,
        ends: OffsetDateTime,
    ) -> Result<bool, AgentError> {
        let mut shares = self.shares().await?;
        let mut attempts = self.attempts().await?;
        let now = self.clock.after("the records");
        if now >= ends || !self.history.settled() {
            return Ok(false);
        }
        let handing = handing.clone();
        let may = match due {
            Due::Answer { share, id } => shares
                .waiting_of(share)
                .is_some_and(|w| w.hand(id, handing, now)),
            Due::Refusal { share, question } => shares
                .waiting_of(share)
                .is_some_and(|w| w.refuse(question, now)),
            Due::Question { request, id } => attempts
                .asking_of(request)
                .is_some_and(|a| a.hand(id, handing, now)),
        };
        if may {
            match due {
                Due::Question { .. } => self.set_attempts(&attempts).await?,
                _ => self.set_shares(&shares).await?,
            }
        }
        Ok(may)
    }

    async fn became(&mut self, due: &Due, has: bool) -> Result<(), AgentError> {
        if !has {
            self.look = Look::default();
        }
        match due {
            Due::Answer { share, id } => {
                let mut shares = self.shares().await?;
                let became = match has {
                    true => shares.found(share, id),
                    false => shares.waiting_of(share).is_some_and(|w| w.unsure(id)),
                };
                if became {
                    self.set_shares(&shares).await?;
                }
            }
            // It is said once, whatever becomes of it.
            Due::Refusal { .. } => {}
            Due::Question { request, id } => {
                let mut attempts = self.attempts().await?;
                let became = match has {
                    true => attempts.found(request, id),
                    false => attempts.asking_of(request).is_some_and(|a| a.unsure(id)),
                };
                if became {
                    self.set_attempts(&attempts).await?;
                }
            }
        }
        Ok(())
    }

    /// Looks in the rooms for what may have been sent. Found: the relay has it, and no more is
    /// said by that. Not found, or no clear answer: nothing is known, as before.
    pub async fn look_for_sent(&mut self) -> Result<(), AgentError> {
        self.ensure_running()?;
        self.left_behind().await?;
        let own = self.user_id.to_string();
        let since = self.clock.after("the start of a look");
        let mut looked = Vec::new();
        for (share, _, _, waiting) in self.shares().await?.questions() {
            for (decided, _) in waiting.decided() {
                if let Some(handing) = decided.looked_for() {
                    let due = Due::Answer {
                        share: share.to_owned(),
                        id: decided.id().to_owned(),
                    };
                    looked.push((due, handing.clone()));
                }
            }
        }
        for asked in self.attempts().await?.all() {
            for (id, handing) in asked.asking().looked_for() {
                let due = Due::Question {
                    request: asked.id().to_owned(),
                    id: id.to_owned(),
                };
                looked.push((due, handing.clone()));
            }
        }
        let done = &mut self.look.done;
        done.retain(|done| looked.iter().any(|(due, _)| due == done));
        looked.sort_by_key(|(due, _)| done.iter().position(|done| done == due));
        for (due, handing) in looked {
            // Before it is looked for: what follows can be cut off.
            self.look.done.retain(|done| *done != due);
            self.look.done.push(due.clone());
            let relay = self.transport.as_ref();
            let is = |event: &Value| is_that(event, &handing);
            let found = history::has_own(relay, &own, &handing.room, is).await;
            if let (Some(false), Due::Answer { share, id }) = (found, &due) {
                self.tell_unsettled(share, id, since).await?;
            }
            if found == Some(true) {
                self.became(&due, true).await?;
                match &due {
                    Due::Answer { share, id } => self.tell_answer(share, id, true).await?,
                    Due::Question { request, id } => self.tell_question(request, id).await?,
                    Due::Refusal { .. } => {}
                }
            }
        }
        Ok(())
    }

    /// The request whose answers come through this pairing's room: one this inbox made.
    pub(super) fn answers_for(&self, pairing_id: &str) -> Option<String> {
        let linked = self.state.pairings.get(pairing_id)?.linked.as_ref()?;
        linked.mine.then(|| linked.share.clone())
    }

    /// Takes in one event of the room of a link this inbox used, in the order in which
    /// [`Agent::keep_question`] does: the record first, then the mark.
    pub(super) async fn keep_answer(
        &mut self,
        pairing_id: &str,
        room: &str,
        request: &str,
        event: &Value,
    ) -> Result<(), AgentError> {
        let Some(authentic) = self.authenticate(pairing_id, room, event, None).await? else {
            return Ok(());
        };
        let mut attempts = self.attempts().await?;
        if attempts.get(request).and_then(|a| a.room()) != Some(room) {
            return Ok(());
        }
        // What is over by now is over, and an answer is judged after that.
        attempts.forget(OffsetDateTime::now_utc());
        // The connection is over: its pairing ends at the next pass.
        let Some(asking) = attempts.asking_of(request) else {
            return Ok(());
        };
        let place = Some(Place {
            session: &authentic.session,
            index: authentic.index,
        });
        let plain = &authentic.plain;
        let object = serde_json_canonicalizer::to_string(&plain["content"]).unwrap_or_default();
        if plain["type"] == NOT_TAKEN {
            asking.not_taken(NotTaken::read(&object).ok().as_ref(), place);
        } else {
            let answer = Answer::read(&object).ok();
            let answer = answer.filter(|_| plain["type"] == ANSWER);
            if asking.answered(answer.as_ref(), place) == Came::Answered {
                // How long it took is only said of one that did not lie at the relay. By the
                // relay's own word: nothing else hangs on it.
                let sent = event["origin_server_ts"].as_i64();
                let sent = sent.and_then(|ms| {
                    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
                });
                let now = OffsetDateTime::now_utc();
                let live = sent.is_some_and(|at| is_live(at, now));
                let of = answer.filter(|_| live);
                let of = of.map(|a| (a.question().to_owned(), now));
                self.just_came.extend(of);
            }
        }
        self.set_attempts(&attempts).await?;
        self.mark_seen(pairing_id, authentic.session, authentic.index)
    }

    /// Each replay mark is at least what the record of requests knows of its session.
    pub(super) fn marks_from_attempts(&mut self, attempts: &Attempts) -> Result<(), AgentError> {
        self.repair_marks(|linked| {
            let asked = attempts.get(&linked.share).filter(|_| linked.mine);
            asked.map(|a| a.asking().marks())
        })
    }
}
