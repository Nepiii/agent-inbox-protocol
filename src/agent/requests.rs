//! Requests to connect through a link, on the side of the person who was sent it (Decision
//! 017): sending the one saved request until it is answered, taking the owner's answers, and
//! entering the room the owner names.
//!
//! The record of requests is the truth; the pairing is made from it once the request is
//! connected, and again at the next pass if the program stopped between the two writes.

use std::time::Instant;

use super::links::Members;
use super::*;
use crate::pairing::Linked;
use crate::share::acts::{self, LinkNews};
use crate::share::asked::{self, Tells};
use crate::share::asking::Stands;
use crate::share::attempt::{self, Attempt, Attempts, Heard, Line, Over, State as Asked, Unfit};
use crate::share::connect::{Device, Envelope, Kind, Question};
use crate::share::record::{same_project, Contact, How};
use crate::share::Link;

/// The links this inbox's person used: secrets, so in the store's encrypted values.
const ATTEMPTS: &str = "agent-inbox.link-requests";
/// The first pause before a request is sent again; each next one is twice as long.
const FIRST_REPEAT: Duration = Duration::from_secs(60);

impl<T: Transport> Agent<T> {
    /// Puts these bytes where the record of requests is.
    #[cfg(feature = "test-support")]
    pub async fn set_attempts_bytes(&self, bytes: &[u8]) {
        let store = self.machine.store();
        let set = store.set_custom_value(ATTEMPTS, bytes.to_vec()).await;
        set.unwrap();
    }

    /// The next [`crate::owner::Channel::end_due`] looks at the record again, as after a change.
    #[cfg(feature = "test-support")]
    pub fn look_at_asked_again(&self) {
        self.asked_changed.store(true, Ordering::Relaxed);
    }

    /// The requests to connect made here. A record this version cannot read is an error.
    pub async fn attempts(&self) -> Result<Attempts, AgentError> {
        let stored = self.machine.store().get_custom_value(ATTEMPTS).await;
        Attempts::read(stored.map_err(crypto_err)?.as_deref())
            .map_err(|why| AgentError::State(why.into()))
    }

    /// Commits a changed record, in one write. Until this has returned `Ok`, nothing may be
    /// sent, joined or shown because of the change.
    pub(super) async fn set_attempts(&self, attempts: &Attempts) -> Result<(), AgentError> {
        if self.halted.load(Ordering::Relaxed) {
            return Err(AgentError::Halted);
        }
        let store = self.machine.store();
        store
            .set_custom_value(ATTEMPTS, attempts.bytes())
            .await
            .map_err(crypto_err)?;
        *lock(&self.next_asked) = attempts.next_end();
        self.asked_changed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Whether this inbox can use a link, before anybody is asked anything about it: the name
    /// of the contact its project goes under, if there is one.
    pub fn link_fits(
        &self,
        link: &Link,
        relay: &str,
        now: OffsetDateTime,
    ) -> Result<Option<String>, Unfit> {
        let me = self.user_id.as_str();
        crate::share::attempt::fits(link, me, relay, &self.contacts(), now)
    }

    /// After the one yes: saves the request whole, then sends it once. Whatever comes of the
    /// sending, the saved request is gone on with. The request's ID.
    pub async fn use_link(
        &mut self,
        link: &Link,
        relay: &str,
        called: &str,
        question: Option<&Question>,
        now: OffsetDateTime,
    ) -> Result<Result<String, Unfit>, AgentError> {
        let own = self.pin().await?;
        let me = Device {
            user: own.user_id,
            device: own.device_id,
            key: own.device_key,
            master: own.master_key,
        };
        let mut attempts = self.attempts().await?;
        // Again, though it was asked about: another link may have been used since.
        if attempts.used(link).is_none() {
            let (person, names) = self.names_of(link).await?;
            if names.iter().any(|n| same_project(n, called)) {
                return Ok(Err(Unfit::Taken(
                    called.to_owned(),
                    person.unwrap_or_default(),
                )));
            }
        }
        let called = called.to_owned();
        let begun = attempts
            .begin(link, me, relay, question, &self.contacts(), now)
            .map_err(state_err)?;
        let id = match begun {
            Ok(attempt) => attempt.id().to_owned(),
            Err(why) => return Ok(Err(why)),
        };
        attempts.call(&id, &called);
        self.set_attempts(&attempts).await?;
        self.follow_requests(|_| false).await?;
        // The caller shows the digits.
        self.link_news
            .retain(|n| !matches!(n, LinkNews::Sent(line) if line.id == id));
        Ok(Ok(id))
    }

    /// After the account that a link made is there: the request to connect, which the one yes
    /// covered as well. What to say about it. The record of the new account goes only when the
    /// request is saved in its own, so a stop in between only repeats this.
    pub async fn join_first(
        &mut self,
        joining: &crate::share::account::Joining,
        relay: &crate::relay::Origin,
    ) -> Result<String, AgentError> {
        use crate::share::using;
        let (link, question) = (&joining.link, joining.question());
        // Nothing leaves before the first answer of the relay was taken in: at once, so that the
        // digits can be shown here. If it does not come, the request is saved and goes later.
        let mut away = false;
        if !self.open_for_links() {
            away = super::answers::is_unreached(&self.sync_once(0).await);
        }
        let relay = crate::share::link::written(relay);
        let now = OffsetDateTime::now_utc();
        let used = self.use_link(link, &relay, &joining.called, question.as_ref(), now);
        let used = used.await?;
        self.set_new_account(None).await?;
        let id = match used {
            Ok(id) => id,
            // Saved before the program stopped: it goes on by itself, and `links` shows it.
            Err(why @ Unfit::Here { over: false }) => return Ok(using::unfit(link, &why)),
            Err(why) => return Ok(using::unfit(link, &why)),
        };
        let line = self.asked_line(&id).await?;
        Ok(match line {
            Some(mut line) => {
                line.unreached |= line.unsent && away;
                using::to_send(&line).unwrap_or_else(|| using::unsent(&line))
            }
            // It came to nothing at once: its news says why.
            None => String::new(),
        })
    }

    /// One act of this inbox's person on a link they were sent.
    pub(super) async fn mine(
        &mut self,
        act: attempt::Act,
        now: OffsetDateTime,
    ) -> Result<attempt::Done, AgentError> {
        use crate::share::link::written;
        use attempt::{Act, Done};
        match act {
            Act::Fits { link, relay } => {
                // Before anything is asked about it.
                if let Some(why) = self.attempts().await?.used(&link) {
                    return Ok(Done::Unfit(link, why));
                }
                let contact = match self.link_fits(&link, &written(&relay), now) {
                    Ok(contact) => contact,
                    Err(why) => return Ok(Done::Unfit(link, why)),
                };
                let (person, taken) = self.names_of(&link).await?;
                let contact = contact.or(person);
                let ends = self.ends_exactly(&link, &taken).await?;
                Ok(Done::Fits {
                    link,
                    account: self.user_id.to_string(),
                    contact,
                    taken,
                    ends,
                })
            }
            Act::Use {
                link,
                relay,
                called,
                question,
            } => {
                let relay = written(&relay);
                let used = self.use_link(&link, &relay, &called, question.as_ref(), now);
                let id = match used.await? {
                    Ok(id) => id,
                    Err(why) => return Ok(Done::Unfit(link, why)),
                };
                Ok(self.asked_line(&id).await?.map_or(Done::Over, Done::Used))
            }
            Act::Stop { project, name } => {
                let lines = self.lines().await?;
                let is = |l: &Line| same_project(&l.project, &project) && l.name == name;
                let line = lines.into_iter().find(is);
                Ok(line.map_or(Done::None, Done::Leaving))
            }
            Act::Leave(id) => {
                let Some(line) = self.asked_line(&id).await? else {
                    return Ok(Done::None);
                };
                self.leave_link(&id).await?;
                Ok(Done::Left(line))
            }
            Act::Ask(act) => self.ask_project(act, now).await.map(Done::Ask),
        }
    }

    async fn ask_project(
        &mut self,
        act: asked::Act,
        now: OffsetDateTime,
    ) -> Result<asked::Done, AgentError> {
        use asked::{Act, Done, Means};
        match act {
            Act::Begin {
                word,
                contact,
                rest,
            } => {
                let mut lines = self.lines().await?;
                lines.retain(|l| same_project(&l.project, &word));
                let (mut lines, text) = match asked::means(contact.as_ref(), lines, &rest) {
                    Means::Project(lines, text) => (lines, text),
                    Means::Both(lines) => return Ok(Done::Both(word, lines)),
                    Means::Nothing => return Ok(Done::Unknown(word)),
                    Means::Person => {
                        let id = contact.map(|c| c.pairing_id);
                        return Ok(id.map_or(Done::Unknown(word), |id| Done::Person(id, rest)));
                    }
                };
                if lines.len() > 1 {
                    return Ok(Done::Which(lines));
                }
                let Some(line) = lines.pop() else {
                    return Ok(Done::Unknown(word));
                };
                if !line.connected {
                    return Ok(Done::Waits(line));
                }
                let attempts = self.attempts().await?;
                let may = attempts.get(&line.id).map(|a| a.asking().may_ask(now));
                let may = match self.owner_departed(&line.id) {
                    true => Some(Err(crate::share::asking::NotAsked::Left)),
                    false => may,
                };
                Ok(match may {
                    Some(Err(why)) => Done::Not {
                        line,
                        why,
                        typed: !text.is_empty(),
                    },
                    _ => Done::Ask(line, text),
                })
            }
            Act::Send { id, question } => {
                let Some(line) = self.asked_line(&id).await? else {
                    return Ok(Done::Gone);
                };
                let mut attempts = self.attempts().await?;
                let left = self.owner_departed(&id);
                let Some(asking) = attempts.asking_of(&id) else {
                    return Ok(Done::Waits(line));
                };
                let asked = match left {
                    true => Err(crate::share::asking::NotAsked::Left),
                    false => asking.ask(&question, now),
                };
                if let Err(why) = asked {
                    let typed = true;
                    return Ok(Done::Not { line, why, typed });
                }
                self.set_attempts(&attempts).await?;
                let pass = self.send_for_shares().await;
                // Said as the result of the yes, and not once more.
                let this =
                    |n: &LinkNews| matches!(n, LinkNews::Tells(t) if t.question == question.id());
                self.link_news.retain(|n| !this(n));
                let mut tells = self.tells_of(&id, question.id()).await?;
                if let Some(tells) = &mut tells {
                    tells.unreached = super::answers::is_unreached(&pass);
                    tells.sending = tells.what == Stands::Ready && !tells.unreached;
                    if tells.sending {
                        self.tell_soon(super::answers::Due::Question {
                            request: tells.id.clone(),
                            id: tells.question.clone(),
                        });
                    }
                }
                Ok(tells.map_or(Done::Gone, |t| Done::Sent(Box::new(t))))
            }
            Act::Shown { id, question, what } => {
                let mut attempts = self.attempts().await?;
                if attempts.shown(&id, &question, what) {
                    self.set_attempts(&attempts).await?;
                }
                Ok(Done::Told)
            }
        }
    }

    /// Whether the relay showed that the owner's account left this connection.
    fn leaving(&self, line: &Line) -> Option<attempt::Leaving> {
        let of = |p: &&Pairing| {
            let link = p.linked.as_ref();
            link.is_some_and(|l| l.mine && l.share == line.id)
        };
        let id = self.state.pairings.values().find(of).map(|p| &p.id);
        let missing = self.history.waits_left().is_some() && self.history.waits().as_ref() == id;
        let leaves = line.connected && self.owner_departed(&line.id);
        leaves.then_some(match missing {
            true => attempt::Leaving::Missing,
            false => attempt::Leaving::Ending,
        })
    }

    fn owner_departed(&self, request: &str) -> bool {
        let of = |p: &&Pairing| {
            let link = p.linked.as_ref();
            link.is_some_and(|l| l.mine && l.share == request)
        };
        let mut all = self.state.pairings.values().filter(of);
        all.any(|p| p.departed.is_some())
    }

    /// How this question stands, while something of it is here.
    pub(super) async fn tells_of(
        &self,
        id: &str,
        question: &str,
    ) -> Result<Option<Tells>, AgentError> {
        let all = self.all_tells().await?;
        let mut all = all.into_iter().map(|(tells, _)| tells);
        Ok(all.find(|t| t.id == id && t.question == question))
    }

    /// Every question of this inbox that has something to be said of; one that ended with the
    /// how-many-th it is of its minute, from the same reading of the record.
    async fn all_tells(&self) -> Result<Vec<(Tells, Option<usize>)>, AgentError> {
        let lines = self.lines().await?;
        let now = OffsetDateTime::now_utc();
        let mut all = Vec::new();
        for asked in self.attempts().await?.all() {
            let line = lines.iter().find(|l| l.id == asked.id());
            let asking = asked.asking();
            let base = |question: &str, what: Stands| Tells {
                id: asked.id().to_owned(),
                question: question.to_owned(),
                what,
                project: asked.project().to_owned(),
                name: line.map_or_else(|| crate::cli::inert_text(asked.from()), |l| l.name.clone()),
                text: None,
                asked: None,
                until: None,
                says: None,
                why: self.halted_for(asked.id(), true),
                unreached: false,
                sending: false,
                came: self
                    .just_came
                    .iter()
                    .find(|(id, _)| id == question)
                    .map(|(_, at)| *at),
            };
            for (what, question) in asking.questions() {
                let tells = Tells {
                    text: Some(question.text().to_owned()),
                    asked: Some(question.asked_at()),
                    until: Some(question.until()),
                    says: asking.answer(question.id()).map(|a| a.says().clone()),
                    ..base(question.id(), what)
                };
                all.push((tells, None));
            }
            all.extend(asking.late().map(|answer| {
                let tells = Tells {
                    says: Some(answer.says().clone()),
                    ..base(answer.question(), Stands::Late)
                };
                (tells, None)
            }));
            // What ended with its connection is said with that.
            if line.is_some_and(|l| l.connected) {
                all.extend(asking.untold().map(|(id, how, until)| {
                    let tells = Tells {
                        until: Some(until),
                        asked: asking.asked_on(id),
                        ..base(id, Stands::Over(how))
                    };
                    (tells, asking.place(id, now, asked::same_minute))
                }));
            }
        }
        Ok(all)
    }

    /// Tells the person each thing that came to an end, once in this window; it is forgotten
    /// once it was shown. An answer that comes after a question's end was told is another thing.
    pub(super) async fn tell_asked(&mut self) -> Result<(), AgentError> {
        // Nothing waits from here on: what is marked as told is also queued.
        for (tells, place) in self.all_tells().await? {
            let last = matches!(
                tells.what,
                Stands::Answered
                    | Stands::Late
                    | Stands::NotTaken
                    | Stands::Withdrawn
                    | Stands::Over(_)
            );
            let outcome = (
                tells.id.clone(),
                tells.question.clone(),
                format!("{:?}", tells.what),
            );
            if last && self.told_asked.insert(outcome) {
                let of = (tells.id.clone(), tells.question.clone());
                self.places.extend(place.map(|n| (of, n)));
                self.link_news.push(LinkNews::Tells(Box::new(tells)));
            }
        }
        self.just_came.clear();
        Ok(())
    }

    /// What this link's owner is called here, as a contact or as who is waited for, and the
    /// names of the projects there are with them, those that wait as well.
    async fn names_of(&self, link: &Link) -> Result<(Option<String>, Vec<String>), AgentError> {
        let lines = self.lines_of(link).await?;
        let theirs = || lines.iter();
        let contacts = self.contacts();
        let mut linked = contacts.iter().filter(|c| c.how == How::Linked);
        let contact =
            linked.find(|c| c.relay == link.relay() && c.who == crate::share::attempt::owner(link));
        let person = contact.map(|c| c.name.clone());
        let person = person.or_else(|| theirs().next().map(|l| l.name.clone()));
        let mut names: Vec<String> = theirs().map(|l| l.project.clone()).collect();
        for share in self.shares().await?.all() {
            if share.ended().is_none() && person.as_deref() == Some(share.whom()) {
                names.push(share.project().to_owned());
            }
        }
        Ok((person, names))
    }

    /// The requests and connections whose link named exactly what this one names.
    async fn lines_of(&self, link: &Link) -> Result<Vec<Line>, AgentError> {
        let attempts = self.attempts().await?;
        let same = |l: &Line| attempts.get(&l.id).is_some_and(|a| a.is_by_owner_of(link));
        let mut lines = self.lines().await?;
        lines.retain(same);
        Ok(lines)
    }

    /// The command that ends each of these, where one ends exactly what this very owner shares
    /// under that name: `stop <project>`, or with the person where that alone would not say which.
    async fn ends_exactly(
        &self,
        link: &Link,
        names: &[String],
    ) -> Result<Vec<(String, String)>, AgentError> {
        let (lines, theirs) = (self.lines().await?, self.lines_of(link).await?);
        let mut ends = Vec::new();
        for name in names {
            let Some(line) = theirs.iter().find(|l| same_project(&l.project, name)) else {
                continue;
            };
            let called = |l: &&Line| same_project(&l.project, name) && l.name == line.name;
            if lines.iter().filter(called).count() != 1 {
                continue;
            }
            let alone = matches!(
                self.stop_means(name, None).await?,
                Some(acts::Done::Mine(done))
                    if matches!(&*done, attempt::Done::Leaving(l) if l.id == line.id)
            );
            let stop = match alone {
                true => format!("stop {}", line.project),
                false => format!("stop {} from {}", line.project, line.name),
            };
            ends.push((line.project.clone(), stop));
        }
        Ok(ends)
    }

    /// `stop <project> [<person>]` may mean a project of this inbox's, or one that is shared
    /// with it. What to say or ask, unless only the first can be meant.
    pub(super) async fn stop_means(
        &self,
        project: &str,
        whom: Option<&str>,
    ) -> Result<Option<acts::Done>, AgentError> {
        let mut mine = self.lines().await?;
        mine.retain(|l| {
            same_project(&l.project, project) && whom.is_none_or(|whom| l.name == whom)
        });
        if mine.is_empty() {
            return Ok(None);
        }
        let shares = self.shares().await?;
        let rows = shares.all().iter().filter(|s| {
            s.ended().is_none()
                && same_project(s.project(), project)
                && whom.is_none_or(|whom| s.whom() == whom)
        });
        let rows: Vec<acts::Row> = rows.map(acts::Row::of).collect();
        Ok(Some(if rows.is_empty() && mine.len() == 1 {
            acts::Done::Mine(Box::new(attempt::Done::Leaving(mine.remove(0))))
        } else {
            acts::Done::WhichWay { rows, mine }
        }))
    }

    /// What waits to be connected, with its digits, for the opening of the inbox.
    /// Whether anything was shared by a link here, either way.
    pub async fn has_links(&self) -> Result<bool, AgentError> {
        let made = self.state.pairings.values().any(|p| p.linked.is_some());
        let asked = !self.attempts().await?.all().is_empty();
        Ok(made || asked || !self.shares().await?.all().is_empty())
    }

    pub async fn waits_for(&self) -> Result<String, AgentError> {
        let mut lines = self.lines().await?;
        lines.retain(|l| !l.connected);
        Ok(crate::share::using::list(&lines))
    }

    /// Whether this inbox is connected to somebody's project.
    pub async fn connected_by_a_link(&self) -> bool {
        let lines = self.lines().await;
        lines.is_ok_and(|all| all.iter().any(|l| l.connected))
    }

    /// Every request and connection that is not over, those of one person together.
    pub(super) async fn lines(&self) -> Result<Vec<Line>, AgentError> {
        let attempts = self.attempts().await?;
        let mut contacts = self.contacts();
        let known = contacts.clone();
        let mut lines = Vec::new();
        for asked in attempts.all() {
            if matches!(asked.state(), Asked::Over { .. }) {
                continue;
            }
            let same = |c: &&Contact| c.relay == asked.relay() && c.who == *asked.owner();
            let name = match contacts.iter().find(same) {
                Some(c) => c.name.clone(),
                None => {
                    // What it will be called, unless a contact takes that name before.
                    let name = free_name(asked.from(), &contacts);
                    contacts.push(Contact {
                        name: name.clone(),
                        relay: asked.relay().to_owned(),
                        who: asked.owner().clone(),
                        how: How::Linked,
                    });
                    name
                }
            };
            let linked = known.iter().any(|c| c.how == How::Linked && same(&c));
            let mut line = asked.line(name, linked);
            line.unreached = line.unsent && self.unreached.contains(&line.id);
            line.leaving = self.leaving(&line);
            lines.push(line);
        }
        lines.sort_by(|a, b| (&a.name, &a.owner).cmp(&(&b.name, &b.owner)));
        Ok(lines)
    }

    async fn asked_line(&self, id: &str) -> Result<Option<Line>, AgentError> {
        Ok(self.lines().await?.into_iter().find(|l| l.id == id))
    }

    /// Ends a request, or a connection through a link, at the word of this inbox's person.
    /// Nothing is sent. False if there is nothing to end.
    pub async fn leave_link(&mut self, id: &str) -> Result<bool, AgentError> {
        let mut attempts = self.attempts().await?;
        if !attempts.stop(id, Over::Stopped) {
            return Ok(false);
        }
        self.set_attempts(&attempts).await?;
        self.pairings_from_attempts().await?;
        Ok(true)
    }

    /// Takes every request as far as it goes now. `news`: whether this batch from the relay
    /// says something about a room; that room is looked at without a pause.
    pub(super) async fn follow_requests(
        &mut self,
        news: impl Fn(&str) -> bool,
    ) -> Result<(), AgentError> {
        let mut attempts = self.attempts().await?;
        // Also when another link is being used, and not only after a batch from the relay.
        if attempts.unfinished(self.clock.after("the requests")) {
            self.set_attempts(&attempts).await?;
            self.news_of_ends(&attempts);
        }
        let open = attempts.all().iter().filter(|a| a.open());
        let open: Vec<String> = open.map(|a| a.id().to_owned()).collect();
        for id in &open {
            // Read again for each: one that fails may have ended others with the same person.
            let attempts = self.attempts().await?;
            let Some(asked) = attempts.get(id).filter(|a| a.open()).cloned() else {
                continue;
            };
            let named = asked.room().is_some_and(&news);
            // Each step begins with something that leaves. It goes on right after the hold.
            if !self.open_for_links() {
                self.pauses.forget(id);
                continue;
            }
            if !named && !self.pauses.due(id, Instant::now()) {
                continue;
            }
            let went = match asked.room() {
                Some(room) => self.enter_room(&asked, room).await,
                None => self.send_connect(&asked).await.map(|()| false),
            };
            // For the screens only. A request that is not there any more is not asked about.
            if super::answers::is_unreached(&went) {
                self.unreached.insert(id.clone());
            } else {
                self.unreached.remove(id);
            }
            match went {
                Ok(_) if !self.open_for_links() => self.pauses.forget(id),
                Ok(true) => self.pauses.forget(id),
                Ok(false) => self.pauses.wait_from(id, Instant::now(), FIRST_REPEAT),
                Err(
                    e @ (AgentError::Transport(_)
                    | AgentError::Protocol(_)
                    | AgentError::BindingFailed(
                        BindFailure::IncompleteKeyQuery | BindFailure::RejectedKeyAnswer,
                    )),
                ) => {
                    self.pauses.wait_from(id, Instant::now(), FIRST_REPEAT);
                    if named {
                        return Err(e);
                    }
                }
                // Not the account, device and keys that the link names. If they were a
                // contact's, everything with that contact ends, both ways.
                Err(AgentError::BindingFailed(_)) => {
                    let contact = self.contacts().into_iter().find(|c| {
                        c.how == How::Linked && c.relay == asked.relay() && c.who == *asked.owner()
                    });
                    match contact {
                        Some(contact) => self.end_changed(contact).await?,
                        None => self.end_request(id, Over::Changed).await?,
                    }
                }
                Err(e) => return Err(e),
            }
        }
        self.pairings_from_attempts().await
    }

    /// After a batch was taken in: what waited past its link's last moment is over.
    pub(super) async fn late_requests(&mut self) -> Result<(), AgentError> {
        let mut attempts = self.attempts().await?;
        let now = OffsetDateTime::now_utc();
        if attempts.forget(now) | attempts.expire(now) {
            self.set_attempts(&attempts).await?;
            self.news_of_ends(&attempts);
        }
        Ok(())
    }

    /// Sends the saved request, to exactly the device the link names. Nothing is signed for
    /// it: the owner's identity is taken on only once the room is there.
    async fn send_connect(&mut self, asked: &Attempt) -> Result<(), AgentError> {
        let now = OffsetDateTime::now_utc();
        let (Some(request), Some(until)) = (asked.request(now), asked.sends_until()) else {
            return Ok(());
        };
        let pin = pin_of(asked.owner());
        let user =
            UserId::parse(&pin.user_id).map_err(|_| AgentError::InvalidPairingInput("user ID"))?;
        self.refresh_peer(&user, &pin).await?;
        let sent = self.send_sealed(&pin, false, Kind::Connect, &request, until);
        if sent.await? {
            let mut attempts = self.attempts().await?;
            if attempts.sent(asked.id()) {
                self.set_attempts(&attempts).await?;
                let line = self.asked_line(asked.id()).await?;
                self.link_news.extend(line.map(LinkNews::Sent));
            }
        }
        Ok(())
    }

    /// Joins the room the owner named, and only that one. Connected (true) once the
    /// relay's one answer shows this account and the owner's in it and nobody else, it is encrypted, the owner made it, and the owner's
    /// account still has exactly the device and keys of the link. All of it before the request's own last
    /// moment, which is read again after everything that takes time.
    async fn enter_room(&mut self, asked: &Attempt, room: &str) -> Result<bool, AgentError> {
        let pin = pin_of(asked.owner());
        let owner =
            UserId::parse(&pin.user_id).map_err(|_| AgentError::InvalidPairingInput("user ID"))?;
        if self.room_was_used(room) {
            self.end_request(asked.id(), Over::Room).await?;
            return Ok(true);
        }
        let (clock, finish) = (self.clock.clone(), asked.finish());
        let in_time = |work: &'static str| finish.is_some_and(|f| clock.after(work) < f);
        let history = self.history.clone();
        let on = |work: &'static str| in_time(work) && history.settled();
        if !in_time("the record") {
            self.end_request(asked.id(), Over::Unfinished).await?;
            return Ok(true);
        }
        let path = format!("{CS}/rooms/{}/join", enc(room));
        match self
            .transport
            .call(Method::Post, &path, Some(json!({})))
            .await
        {
            Ok(_) => {}
            // Not invited yet, or not any more.
            Err(TransportError::Status {
                status: 403 | 404, ..
            }) => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        // One reading for all of it.
        let state = self.room_state(room).await?;
        match self.members_in(&state, &owner) {
            Members::Stranger => {
                self.end_request(asked.id(), Over::Room).await?;
                return Ok(true);
            }
            // The owner's account was here and left, by the relay's clear word: nothing comes
            // of it any more. Anything less is waited for.
            Members::Alone if links::alone(&state, self.user_id.as_str(), owner.as_str()) => {
                self.end_request(asked.id(), Over::Left).await?;
                return Ok(true);
            }
            Members::Alone | Members::Invited => return Ok(false),
            Members::Joined => {}
        }
        let has = |kind: &str, holds: &dyn Fn(&Value) -> bool| {
            state.iter().any(|e| e["type"] == kind && holds(e))
        };
        // This account as well, by the relay's own word: that the join was answered is not it.
        let here = has("m.room.member", &|e| {
            e["state_key"] == self.user_id.as_str() && e["content"]["membership"] == "join"
        });
        if !here {
            return Ok(false);
        }
        let made = has("m.room.create", &|e| e["sender"] == owner.as_str());
        let sealed = has("m.room.encryption", &|e| {
            e["content"]["algorithm"] == "m.megolm.v1.aes-sha2"
        });
        if !made || !sealed {
            self.end_request(asked.id(), Over::Room).await?;
            return Ok(true);
        }
        let bound = self.bind_while(&pin, true, &on).await?;
        if !bound && !history.settled() {
            // Not over: nothing was signed, and it goes on after the hold.
            return Ok(false);
        }
        let mut attempts = self.attempts().await?;
        let now = self.clock.after("the last reading");
        if bound && attempts.connected(asked.id(), now) {
            self.set_attempts(&attempts).await?;
        } else {
            // Not revived later: a new link is needed.
            self.end_request(asked.id(), Over::Unfinished).await?;
        }
        Ok(true)
    }

    /// Takes in the owner's answers among what was opened. An answer counts only from the
    /// device the link names, as the relay shows it now, and with the link's own proof.
    pub(super) async fn take_answers(
        &mut self,
        direct: &[ProcessedToDeviceEvent],
    ) -> Result<(), AgentError> {
        for event in direct {
            let ProcessedToDeviceEvent::Decrypted {
                raw,
                encryption_info,
            } = event
            else {
                continue;
            };
            let kind = raw.get_field::<String>("type").ok().flatten();
            let answers = [Kind::Accept, Kind::Refuse, Kind::Room];
            let kind = answers
                .into_iter()
                .find(|k| kind.as_deref() == Some(k.label()));
            let content = raw.get_field::<Box<serde_json::value::RawValue>>("content");
            let (Some(kind), Some(content)) = (kind, content.ok().flatten()) else {
                continue;
            };
            let Some(answer) = Envelope::read(kind, content.get()) else {
                continue;
            };
            let mut attempts = self.attempts().await?;
            let Some(asked) = attempts.get(&answer.by().connect).filter(|a| a.open()) else {
                continue;
            };
            let owner = asked.owner().clone();
            let device = encryption_info.sender_device.as_ref().map(|d| d.as_str());
            if encryption_info.sender.as_str() != owner.user
                || device != Some(owner.device.as_str())
            {
                continue;
            }
            let (user, pin) = (&encryption_info.sender, pin_of(&owner));
            if !passing(self.refresh_peer(user, &pin).await)?
                || !passing(self.pinned_device(user, &pin, false).await.map(|_| ()))?
            {
                continue;
            }
            let id = asked.id().to_owned();
            let heard = attempts.hear(kind, &answer, &owner, OffsetDateTime::now_utc());
            if heard == Heard::Nothing {
                continue;
            }
            self.set_attempts(&attempts).await?;
            match heard {
                Heard::Nothing => {}
                Heard::Refused => self.news_of_ends(&attempts),
                Heard::Accepted => {
                    let asked = attempts.get(&id).expect("just heard");
                    self.link_news.push(LinkNews::Accepted {
                        project: asked.project().to_owned(),
                        from: asked.from().to_owned(),
                    });
                }
                // At once, in this same pass.
                Heard::Room(_) => self.pauses.forget(&id),
            }
        }
        Ok(())
    }

    pub(super) async fn end_request(&mut self, id: &str, why: Over) -> Result<(), AgentError> {
        let mut attempts = self.attempts().await?;
        if attempts.stop(id, why) {
            self.set_attempts(&attempts).await?;
            self.news_of_ends(&attempts);
        }
        self.pauses.forget(id);
        Ok(())
    }

    /// Says each end once in this window; what is not told now is said at the next opening.
    pub(super) fn news_of_ends(&mut self, attempts: &Attempts) {
        for asked in attempts.untold() {
            let news = asked.over().map(LinkNews::NotConnected);
            let news = news.filter(|n| !self.link_news.contains(n));
            self.link_news.extend(news);
        }
    }

    /// The accounts whose answers are waited for: their messages are opened though they are
    /// no contacts yet.
    pub(super) async fn awaited(&self) -> Result<Vec<String>, AgentError> {
        let attempts = self.attempts().await?;
        let open = attempts.all().iter().filter(|a| a.open());
        Ok(open.map(|a| a.owner().user.clone()).collect())
    }

    /// Ends every link used of this contact's: the contact is over. The names of the projects
    /// this inbox was connected to.
    pub(super) async fn end_links_with(
        &mut self,
        contact: &Contact,
        why: Over,
    ) -> Result<Vec<String>, AgentError> {
        let mut attempts = self.attempts().await?;
        let before = attempts.clone();
        let ended = attempts.end_with(&contact.relay, &contact.who, why);
        if attempts != before {
            self.set_attempts(&attempts).await?;
            self.news_of_ends(&attempts);
        }
        Ok(ended)
    }

    /// Brings the pairings in line with the record of requests: a connected one has a
    /// pairing, and one that is over has none that lives.
    async fn pairings_from_attempts(&mut self) -> Result<(), AgentError> {
        let attempts = self.attempts().await?;
        let connected = |a: &&Attempt| matches!(a.state(), Asked::Connected { .. });
        for asked in attempts.all().iter().filter(connected) {
            let mine = |p: &Pairing| {
                let link = p.linked.as_ref();
                link.is_some_and(|l| l.mine && l.share == asked.id())
            };
            if self.state.pairings.values().any(mine) {
                continue;
            }
            let Some(room) = asked.room() else { continue };
            let contacts = self.contacts();
            let known = contacts.iter().find(|c| {
                c.how == How::Linked && c.relay == asked.relay() && c.who == *asked.owner()
            });
            let name = match known {
                Some(c) => c.name.clone(),
                None => free_name(asked.from(), &contacts),
            };
            let known = known.is_some();
            let contact = Contact {
                name: name.clone(),
                relay: asked.relay().to_owned(),
                who: asked.owner().clone(),
                how: How::Linked,
            };
            let linked = Linked {
                share: asked.id().to_owned(),
                project: asked.project().to_owned(),
                relay: asked.relay().to_owned(),
                mine: true,
                ended: false,
                changed: false,
            };
            self.add_linked(&contact, linked, room)?;
            self.link_news.push(LinkNews::Joined {
                project: asked.project().to_owned(),
                name,
                known,
                asks: asked.asks(),
            });
        }
        let live = |id: &str| attempts.get(id).is_some_and(|a| connected(&a));
        let over = self.state.pairings.values().filter(|p| {
            p.state != PairingState::Revoked
                && p.linked.as_ref().is_some_and(|l| l.mine && !live(&l.share))
        });
        let over: Vec<String> = over.map(|p| p.id.clone()).collect();
        for id in over {
            self.stop_pairing(&id).await?;
        }
        Ok(())
    }
}

/// A contact's name from what the owner called themself, which may be anything: what the
/// grammar of names allows of it, and a number if somebody has that name already.
fn free_name(from: &str, contacts: &[Contact]) -> String {
    let mut name = String::new();
    for c in from.to_lowercase().chars() {
        if c.is_ascii_lowercase() || (c.is_ascii_digit() && !name.is_empty()) {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(crate::names::MAX_NAME - 4);
    let name = name.trim_end_matches('-');
    let name = match crate::names::check(name) {
        Ok(()) => name,
        Err(_) => "contact",
    };
    let free = |n: &str| contacts.iter().all(|c| c.name != n);
    let numbered = (2..1000).map(|n| format!("{name}-{n}"));
    let mut all = std::iter::once(name.to_owned()).chain(numbered);
    all.find(|n| free(n)).unwrap_or_else(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_made_of_whatever_the_owner_called_themself() {
        let contact = |name: &str| Contact {
            name: name.into(),
            relay: String::new(),
            who: Device {
                user: String::new(),
                device: String::new(),
                key: String::new(),
                master: String::new(),
            },
            how: How::Linked,
        };
        let some = [contact("sam"), contact("sam-2")];
        for (from, name) in [
            ("sam", "sam-3"),
            ("Sam R.", "sam-r"),
            ("  2 Zoë!! B ", "zo-b"),
            ("山田", "contact"),
            ("", "contact"),
            (&"x".repeat(90), &"x".repeat(28)),
        ] {
            let made = free_name(from, &some);
            assert_eq!(made, name, "{from}");
            assert_eq!(crate::names::check(&made), Ok(()));
        }
    }
}
