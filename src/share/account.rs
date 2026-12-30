//! The account that a link makes for somebody who has none on its relay (Decision 017, "Making
//! the account"). The inbox is whole on the disk, with this record in its encrypted store,
//! before the relay hears of it: the user ID, the device and the password are chosen then. So
//! every opening of the inbox can find out whether the account was made, by logging in to it,
//! and no answer that was lost can leave an account behind that nobody can use.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::OffsetDateTime;

use super::connect::Question;
use super::link::Link;
use crate::cli::{register_account, Failure, Secret, Secrets};
use crate::transport::{Method, Transport, TransportError};

/// How far the making of the account is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Nothing was sent to the relay.
    Prepared,
    /// A registration may have been sent, and no answer settled it.
    Unknown,
    /// The account is there. The request to connect comes next.
    Made,
    /// The relay does not take the invitation, and there is no such account.
    Refused,
}

/// What the one yes was given to, until the request to connect is saved in its own record.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Joining {
    pub link: Link,
    /// What the project is called here.
    pub called: String,
    /// The first question's object.
    question: Option<String>,
}

impl Joining {
    pub fn new(link: Link, called: String, question: Option<&Question>) -> Joining {
        Joining {
            link,
            called,
            question: question.map(Question::object),
        }
    }

    pub fn question(&self) -> Option<Question> {
        Question::read(self.question.as_deref()?).ok()
    }
}

impl std::fmt::Debug for Joining {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Joining(not shown)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    v: u8,
    state: State,
    /// Gone once it was refused: the invitation and the link's secret with it.
    joining: Option<Joining>,
}

impl Account {
    pub fn prepared(joining: Joining) -> Account {
        Account {
            v: 1,
            state: State::Prepared,
            joining: Some(joining),
        }
    }

    pub fn read(stored: &[u8]) -> Result<Account, &'static str> {
        serde_json::from_slice(stored)
            .ok()
            .filter(|a: &Account| a.v == 1 && a.joining.is_some() == (a.state != State::Refused))
            .ok_or("the record of this inbox's account is not one this version can read")
    }

    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("plain values")
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn joining(&self) -> Option<&Joining> {
        self.joining.as_ref()
    }

    /// Deletes the first question once its own time is over, whether or not the relay can be
    /// reached. The link has ended by then as well: it lasts no longer than a question.
    pub fn forget(&mut self, now: OffsetDateTime) -> bool {
        let ended = |j: &&mut Joining| j.question().is_none_or(|q| q.until() <= now);
        let joining = self.joining.as_mut().filter(ended);
        joining.is_some_and(|j| j.question.take().is_some())
    }

    /// How long to wait before the relay is asked again: `wait`, but not past the end of the
    /// first question, which is deleted then: from its end on, not at all. Without a question,
    /// `wait`.
    pub fn next_look(&self, wait: Duration, now: OffsetDateTime) -> Duration {
        let question = self.joining.as_ref().and_then(Joining::question);
        question.map_or(wait, |q| {
            // Negative once it is over.
            let left = Duration::try_from(q.until() - now).unwrap_or(Duration::ZERO);
            wait.min(left)
        })
    }

    pub fn set(&mut self, state: State) {
        self.state = state;
        match state {
            State::Refused => self.joining = None,
            // The link stays as it was made until the request is saved in its own record, and
            // this one goes: without its invitation it would be a link for a contact.
            State::Prepared | State::Unknown | State::Made => {}
        }
    }
}

/// Exactly the account to make.
pub struct Wanted<'a> {
    pub user_id: &'a str,
    pub device_id: &'a str,
    pub password: &'a str,
}

/// The link's invitation, and until when it may make an account. `now` is asked again before
/// every request that registers.
pub struct Invite<'a> {
    pub code: Option<&'a str>,
    pub until: Option<OffsetDateTime>,
    pub now: &'a (dyn Fn() -> OffsetDateTime + Sync),
}

impl Invite<'_> {
    fn live(&self) -> bool {
        self.code.is_some() && self.until.is_some_and(|until| (self.now)() < until)
    }
}

/// The relay, for a registration that ends with its link: each request that registers is held
/// back from that moment on, whichever stage it is for.
struct WhileLive<'a, T> {
    relay: &'a T,
    invite: &'a Invite<'a>,
    held_back: AtomicBool,
}

impl<T: Transport> Transport for WhileLive<'_, T> {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        if path == format!("{CS}/register") && !self.invite.live() {
            self.held_back.store(true, Ordering::Relaxed);
            return Err(TransportError::Unreachable("the link has ended".into()));
        }
        self.relay.call(method, path, body).await
    }
}

/// The relay, and whether a complete reply came the last time it was asked anything.
pub struct Heard<'a, T> {
    relay: &'a T,
    away: AtomicBool,
}

impl<'a, T: Transport> Heard<'a, T> {
    pub fn by(relay: &'a T) -> Heard<'a, T> {
        let away = AtomicBool::new(false);
        Heard { relay, away }
    }

    /// None did: no answer, one that was cut off, or one that took too long. A complete reply
    /// that settles nothing is another thing.
    pub fn away(&self) -> bool {
        self.away.load(Ordering::Relaxed)
    }
}

impl<T: Transport> Transport for Heard<'_, T> {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        let answer = self.relay.call(method, path, body).await;
        let away = matches!(answer, Err(TransportError::Unreachable(_)));
        self.away.store(away, Ordering::Relaxed);
        answer
    }
}

/// Gives the invitation, and nothing else, when the relay asks for one.
struct Invitation<'a>(Option<&'a str>);

impl Secrets for Invitation<'_> {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        match (secret, self.0.take()) {
            (Secret::RegistrationToken, Some(invite)) => Ok(invite.to_owned()),
            _ => Err(Failure::refused("this link holds no invitation")),
        }
    }
}

const CS: &str = "/_matrix/client/v3";

/// Whether the account can be logged in to; `None` when no answer says it.
async fn logs_in(relay: &impl Transport, wanted: &Wanted<'_>) -> Option<bool> {
    let body = json!({
        "type": "m.login.password",
        "identifier": { "type": "m.id.user", "user": wanted.user_id },
        "password": wanted.password,
        "device_id": wanted.device_id,
    });
    let answer = relay
        .call(Method::Post, &format!("{CS}/login"), Some(body))
        .await;
    match answer {
        Ok(answer) => is_wanted(&answer, wanted).then_some(true),
        // The one clear refusal of these credentials. A relay that refuses this address gives
        // a 403 as well, with another code.
        Err(TransportError::Status { status: 403, body }) if body["errcode"] == "M_FORBIDDEN" => {
            Some(false)
        }
        Err(_) => None,
    }
}

fn is_wanted(answer: &Value, wanted: &Wanted<'_>) -> bool {
    answer["user_id"].as_str() == Some(wanted.user_id)
        && answer["device_id"].as_str() == Some(wanted.device_id)
}

/// One attempt to get from `Prepared` or `Unknown` to an answer. `Prepared` becomes `Unknown`
/// in the store before this is called: from the first byte sent, the account may exist.
/// Once the link has ended, no account is made any more, also in the middle of a registration;
/// one that an earlier try made is still found. `sent`: a registration may have been sent before.
pub async fn settle(
    relay: &impl Transport,
    wanted: &Wanted<'_>,
    invite: &Invite<'_>,
    sent: bool,
) -> State {
    if sent {
        match logs_in(relay, wanted).await {
            Some(true) => return State::Made,
            Some(false) => {}
            None => return State::Unknown,
        }
    }
    if !invite.live() {
        return State::Refused;
    }
    let name = wanted.user_id.trim_start_matches('@').split(':').next();
    let name = name.unwrap_or_default();
    let (password, device) = (wanted.password, wanted.device_id);
    let gate = WhileLive {
        relay,
        invite,
        held_back: AtomicBool::new(false),
    };
    let mut code = Invitation(invite.code);
    match register_account(&gate, name, password, device, &mut code).await {
        Ok(registered) if is_wanted(&registered.answer, wanted) => State::Made,
        // An answer that names another account settles nothing about this one.
        Ok(_) => State::Unknown,
        // The relay says that the invitation can't be used. If it was used by the
        // registration just sent, the account is there.
        Err(Failure(_, _, "invitation-refused")) => match logs_in(relay, wanted).await {
            Some(true) => State::Made,
            Some(false) => State::Refused,
            None => State::Unknown,
        },
        Err(_) => match logs_in(relay, wanted).await {
            Some(true) => State::Made,
            // Everything sent before the link ended was answered, and made no account.
            Some(false) if gate.held_back.load(Ordering::Relaxed) => State::Refused,
            _ => State::Unknown,
        },
    }
}

/// A new account's name: random, so that it says nothing about the person.
pub fn random_name() -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let bytes = crate::requester::os_random_bytes();
    let mut name = String::from(LETTERS[usize::from(bytes[0] % 23)] as char);
    name.extend(
        bytes[1..12]
            .iter()
            .map(|b| LETTERS[usize::from(b & 31)] as char),
    );
    name
}

/// The user ID the account will have: on the server the link's owner is on.
pub fn user_id(name: &str, link: &Link) -> Option<String> {
    let (_, server) = link.owner().split_once(':')?;
    Some(format!("@{name}:{server}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_kept_until_its_own_end_and_no_longer() {
        let now = OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
        let relay = crate::relay::Origin::parse("https://relay.example.org").unwrap();
        let making = crate::share::link::Making {
            relay: &relay,
            owner: "@sam:relay.example.org",
            device: "SAMDEV",
            key: &"A".repeat(43),
            master: &"I".repeat(43),
            invite: Some("synthetic-invite"),
            until: now + time::Duration::days(7),
            project: "payments-api",
            from: "sam",
        };
        let link = Link::make(making, false).unwrap();
        let question = Question::ask("Can a refund be partial?", now).unwrap();
        let ends = question.until();
        assert!(
            link.until().unwrap() <= ends,
            "the link does not outlast it"
        );
        let joining = Joining::new(link, "payments-api".into(), Some(&question));
        let mut account = Account::prepared(joining);
        assert!(!account.forget(ends - time::Duration::nanoseconds(1)));
        // The wait for the relay ends with it as well.
        let full = Duration::from_secs(300);
        let nano = time::Duration::nanoseconds(1);
        for (now, wait) in [
            (ends - time::Duration::hours(1), full),
            (ends - time::Duration::seconds(7), Duration::from_secs(7)),
            (ends - nano, Duration::from_nanos(1)),
            (ends, Duration::ZERO),
            (ends + nano, Duration::ZERO),
            (ends + time::Duration::days(1), Duration::ZERO),
        ] {
            assert_eq!(account.next_look(full, now), wait, "{}", now - ends);
        }
        assert!(account.forget(ends) && !account.forget(ends));
        // Nothing is left to delete: the ordinary wait.
        for now in [ends - nano, ends, ends + nano] {
            assert_eq!(account.next_look(full, now), full);
        }
        let stored = String::from_utf8(account.bytes()).unwrap();
        assert!(!stored.contains("refund"), "{stored}");
        assert!(Account::read(&account.bytes()).unwrap().joining().is_some());
    }

    #[test]
    fn a_name_is_random_and_one_a_relay_takes() {
        let (one, other) = (random_name(), random_name());
        assert!(one != other && one.len() == 12, "{one} {other}");
        for name in [one, other] {
            assert!(crate::cli::valid_user_name(&name), "{name}");
            assert!(name.starts_with(|c: char| c.is_ascii_lowercase()));
        }
    }
}
