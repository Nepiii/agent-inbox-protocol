//! Decision 017, "Making the account", on a real relay that registers by invitation only.
//! Synthetic accounts and invitations.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::sync::Mutex;

use agent_inbox::share::account::{settle, Heard, Invite, State, Wanted};
use agent_inbox::transport::{HttpTransport, Method, Transport, TransportError};
use common::*;
use serde_json::Value;
use time::{Duration, OffsetDateTime};

const TOKEN: &str = "synthetic-invitation-0001";
const DEVICE: &str = "AGENTINBOX";
const PASSWORD: &str = "synthetic-relay-password";

/// The relay, without an account; and whatever may go wrong on the way to it and back.
struct Way {
    inner: HttpTransport,
    /// Requests like this never arrive, or arrive and are never answered.
    lost: Mutex<Option<(&'static str, bool)>>,
    /// How many carried the invitation.
    invited: Mutex<usize>,
    /// The link ends while a request like this is answered.
    ends_in: Mutex<Option<&'static str>>,
    /// Whether it has ended, and how many requests registered since.
    ended: Mutex<Option<usize>>,
}

impl Way {
    fn to(relay: &Relay) -> Way {
        Way {
            inner: HttpTransport::new(&relay.base, "").unwrap(),
            lost: Mutex::new(None),
            invited: Mutex::new(0),
            ends_in: Mutex::new(None),
            ended: Mutex::new(None),
        }
    }

    fn lose(&self, what: Option<(&'static str, bool)>) {
        *self.lost.lock().unwrap() = what;
    }

    fn invited(&self) -> usize {
        *self.invited.lock().unwrap()
    }
}

impl Transport for Way {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        let text = body.as_ref().map(Value::to_string).unwrap_or_default();
        let gone = || Err(TransportError::Unreachable("lost by the test".into()));
        let lost = *self.lost.lock().unwrap();
        let lost = lost.filter(|(what, _)| path.contains(what) || text.contains(what));
        if lost.is_some_and(|(_, arrives)| !arrives) {
            return gone();
        }
        if text.contains("m.login.registration_token") {
            *self.invited.lock().unwrap() += 1;
        }
        if let Some(since) = self.ended.lock().unwrap().as_mut() {
            *since += usize::from(path.ends_with("/register"));
        }
        let answer = self.inner.call(method, path, body).await;
        let ends = *self.ends_in.lock().unwrap();
        if ends.is_some_and(|what| path.contains(what) || text.contains(what)) {
            self.ended.lock().unwrap().get_or_insert(0);
        }
        if lost.is_some() {
            return gone();
        }
        answer
    }
}

fn id(name: &str) -> String {
    format!("@{name}:localhost")
}

fn relay() -> &'static Relay {
    static RELAY: std::sync::OnceLock<Relay> = std::sync::OnceLock::new();
    RELAY.get_or_init(|| start_relay_by_invitation("share-account", TOKEN))
}

/// The server's name, as it stands in the user ID of an account made for the purpose.
async fn server(way: &Way, name: &str) -> String {
    let user = format!("{name}-first");
    let _ = settle_as(way, &id(&user), PASSWORD, Some(TOKEN), false).await;
    let body = serde_json::json!({
        "type": "m.login.password",
        "identifier": { "type": "m.id.user", "user": user },
        "password": PASSWORD,
    });
    let answer = way
        .inner
        .call(Method::Post, "/_matrix/client/v3/login", Some(body));
    let user = answer.await.unwrap()["user_id"]
        .as_str()
        .unwrap()
        .to_owned();
    user.split_once(':').unwrap().1.to_owned()
}

async fn settle_as(
    way: &Way,
    user_id: &str,
    password: &str,
    invite: Option<&str>,
    sent: bool,
) -> State {
    let wanted = Wanted {
        user_id,
        device_id: DEVICE,
        password,
    };
    // To the nanosecond: right before its end, or at it.
    let until = OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
    let now = || match (invite, *way.ended.lock().unwrap()) {
        (Some(_), None) => until - Duration::nanoseconds(1),
        _ => until,
    };
    let invite = Invite {
        code: invite.or(Some(TOKEN)),
        until: Some(until),
        now: &now,
    };
    settle(way, &wanted, &invite, sent).await
}

/// The same, tried again as the program does while nothing is known: the relay refuses quick
/// repeated logins for a while (429), which settles nothing.
async fn settled(way: &Way, user_id: &str, invite: Option<&str>) -> State {
    for _ in 0..30 {
        let state = settle_as(way, user_id, PASSWORD, invite, true).await;
        if state != State::Unknown {
            return state;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    State::Unknown
}

/// Stopped before the registration was sent, or with its answer lost, also when the login
/// that would settle it fails: in the end one account, found by its login, and the invitation
/// was sent once where it had arrived.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_or_a_stop_ends_with_one_account_found_by_its_login() {
    let way = Way::to(relay());
    let server = server(&way, "lost").await;
    let me = |name: &str| format!("@{name}:{server}");
    // The record said "may have been sent", and it never was.
    let before = way.invited();
    let made = settled(&way, &me("lost-1"), Some(TOKEN)).await;
    assert_eq!((made, way.invited() - before), (State::Made, 1));
    // Again, as after a stop just after it: a login, and no second registration.
    let made = settled(&way, &me("lost-1"), Some(TOKEN)).await;
    assert_eq!((made, way.invited() - before), (State::Made, 1));

    // The invitation arrived, and the answer did not. At once, the login settles it if the
    // relay made the account; otherwise the next try does.
    let before = way.invited();
    way.lose(Some(("m.login.registration_token", true)));
    let first = settle_as(&way, &me("lost-2"), PASSWORD, Some(TOKEN), false).await;
    assert!(matches!(first, State::Made | State::Unknown));
    assert_eq!(way.invited() - before, 1);
    way.lose(None);
    let made = settled(&way, &me("lost-2"), Some(TOKEN)).await;
    assert_eq!(made, State::Made);

    // The registration's last answer is lost, and the login after it as well.
    way.lose(Some(("/login", false)));
    let user = me("lost-3");
    let made = settle_as(&way, &user, PASSWORD, Some(TOKEN), true).await;
    assert_eq!(made, State::Unknown, "nothing is registered unasked");
    way.lose(None);
    let made = settled(&way, &user, Some(TOKEN)).await;
    assert_eq!(made, State::Made);
}

/// A relay that can't be reached, at whichever step: not known, and never "nothing was made".
#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_relay_settles_nothing() {
    let way = Way::to(relay());
    let server = server(&way, "gone").await;
    let me = format!("@gone-1:{server}");
    for step in [
        "/login",
        "/register",
        "/available",
        "m.login.registration_token",
    ] {
        way.lose(Some((step, false)));
        let state = settle_as(&way, &me, PASSWORD, Some(TOKEN), true).await;
        assert_eq!(state, State::Unknown, "{step}");
    }
    // Whether a complete reply came, by the last thing it was asked.
    let heard = Heard::by(&way);
    way.lose(Some(("/login", false)));
    let versions = "/_matrix/client/versions";
    for (path, away) in [("/_matrix/client/v3/login", true), (versions, false)] {
        let _ = heard.call(Method::Get, path, None).await;
        assert_eq!(heard.away(), away, "{path}");
    }
    way.lose(None);
    // An answer that refuses is one.
    let nothing = heard.call(Method::Get, "/_matrix/client/v3/no-such", None);
    assert!(nothing.await.is_err() && !heard.away());
    let made = settled(&way, &me, Some(TOKEN)).await;
    assert_eq!(made, State::Made);
}

/// An invitation the relay does not take: refused, and only when the login says as clearly
/// that the account is not there.
#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_the_relay_does_not_take_is_refused() {
    let way = Way::to(relay());
    let server = server(&way, "bad").await;
    let me = format!("@bad-1:{server}");
    let bad = Some("synthetic-used-up");
    way.lose(Some(("/login", false)));
    assert_eq!(
        settle_as(&way, &me, PASSWORD, bad, false).await,
        State::Unknown
    );
    way.lose(None);
    for sent in [false, true] {
        assert_eq!(
            settle_as(&way, &me, PASSWORD, bad, sent).await,
            State::Refused
        );
    }
    // Used up by this very account's own registration: the account is there.
    let made = settled(&way, &me, Some(TOKEN)).await;
    assert_eq!(made, State::Made);
    assert_eq!(settled(&way, &me, bad).await, State::Made);
}

/// The name is another person's account: it is not taken over, and the invitation not used.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_of_that_name_that_is_somebody_elses_stays_theirs() {
    let way = Way::to(relay());
    let server = server(&way, "theirs").await;
    let me = format!("@theirs-1:{server}");
    let made = settle_as(
        &way,
        &me,
        "synthetic-password-of-theirs",
        Some(TOKEN),
        false,
    )
    .await;
    assert_eq!(made, State::Made);
    let before = way.invited();
    for sent in [false, true] {
        let state = settle_as(&way, &me, PASSWORD, Some(TOKEN), sent).await;
        assert_eq!(state, State::Unknown);
    }
    assert_eq!(way.invited(), before);
}

/// The link ended before its account was made: nothing is registered with its invitation. An
/// account that an earlier try made is still found.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_has_ended_makes_no_account() {
    let way = Way::to(relay());
    let server = server(&way, "ended").await;
    let me = format!("@ended-1:{server}");
    let before = way.invited();
    let state = settle_as(&way, &me, PASSWORD, None, false).await;
    assert_eq!(state, State::Refused);
    way.lose(Some(("/login", false)));
    let state = settle_as(&way, &me, PASSWORD, None, true).await;
    assert_eq!(state, State::Unknown);
    way.lose(None);
    assert_eq!(settled(&way, &me, None).await, State::Refused);
    assert_eq!(way.invited(), before);
    assert_eq!(settled(&way, &me, Some(TOKEN)).await, State::Made);
    assert_eq!(settled(&way, &me, None).await, State::Made);
}

/// The link ends in the middle of it: during the login, or between two steps of the
/// registration, the last one included. From that moment nothing registers any more. What was
/// made is still found by its login, and where that does not answer, nothing is known.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_ends_on_the_way_registers_nothing_more() {
    let way = Way::to(relay());
    let server = server(&way, "crossing").await;
    for (n, step) in ["/login", "auth", "/available", "m.login.registration_token"]
        .into_iter()
        .enumerate()
    {
        let me = format!("@crossing-{n}:{server}");
        // The login's clear answer first: the relay refuses quick repeated ones for a while.
        for _ in 0..30 {
            *way.ended.lock().unwrap() = None;
            *way.ends_in.lock().unwrap() = Some(step);
            let state = settle_as(&way, &me, PASSWORD, Some(TOKEN), step == "/login").await;
            assert_eq!(
                *way.ended.lock().unwrap(),
                Some(0),
                "{step}: registered after the end"
            );
            if step == "m.login.registration_token" {
                assert_eq!(state, State::Made);
                break;
            }
            assert!(
                matches!(state, State::Refused | State::Unknown),
                "{step}: {state:?}"
            );
            if state == State::Refused {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        *way.ends_in.lock().unwrap() = None;
        if step == "m.login.registration_token" {
            // This relay asks for no more after it: what it made before the end counts.
            assert_eq!(settled(&way, &me, Some(TOKEN)).await, State::Made);
            continue;
        }
        assert_eq!(
            settled(&way, &me, Some(TOKEN)).await,
            State::Refused,
            "{step}"
        );
        // There is no such account: another link still makes it.
        *way.ended.lock().unwrap() = None;
        assert_eq!(settled(&way, &me, Some(TOKEN)).await, State::Made, "{step}");
    }
    // Held back, and the login after it lost: not known.
    let me = format!("@crossing-lost:{server}");
    *way.ended.lock().unwrap() = None;
    *way.ends_in.lock().unwrap() = Some("/available");
    way.lose(Some(("/login", false)));
    let state = settle_as(&way, &me, PASSWORD, Some(TOKEN), false).await;
    assert_eq!(
        (state, *way.ended.lock().unwrap()),
        (State::Unknown, Some(0))
    );
}
