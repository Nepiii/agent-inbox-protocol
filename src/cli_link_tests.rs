//! `setup` with a link (Decision 017, "Making the account"), on the inbox's own side: what is
//! asked, what is in its store, and what the relay hears. A scripted relay; synthetic names.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::share::account::{self, Account, Joining, State};
use crate::share::connect::Question;
use crate::share::link::Making;
use crate::share::Link;

const PASSPHRASE: &str = "synthetic setup passphrase";
const USER: &str = "@abcdefghijkm:relay.example.org";

/// A relay that answers by rule, and what it was asked.
struct Front {
    base: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Front {
    fn new(answer: impl Fn(&str, &str) -> (u16, Value) + Send + 'static) -> Front {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:"));
                let length = length.map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0u8; length];
                stream.read_exact(&mut body).unwrap();
                let line = head.lines().next().unwrap_or_default().to_owned();
                log.lock().unwrap().push(line.clone());
                let (status, answer) = answer(&line, &String::from_utf8_lossy(&body));
                let answer = answer.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} x\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        Front { base, asked }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

/// A link on `relay`, made at `made` for a week.
fn link(relay: &str, made: OffsetDateTime) -> Link {
    let relay = crate::relay::Origin::parse(relay).unwrap();
    let making = Making {
        relay: &relay,
        owner: "@sam:relay.example.org",
        device: "SAMDEV",
        key: &"A".repeat(43),
        master: &"I".repeat(43),
        invite: Some("synthetic-invite"),
        until: made + time::Duration::days(7),
        project: "payments-api",
        from: "sam",
    };
    Link::make(making, true).unwrap()
}

fn joining(relay: &str, made: OffsetDateTime) -> Joining {
    let question = Question::ask("Can a refund be partial?", made).unwrap();
    Joining::new(link(relay, made), "payments-api".into(), Some(&question))
}

fn secrets() -> SessionSecrets {
    SessionSecrets {
        passphrase: Some(PASSPHRASE.into()),
        password: None,
    }
}

struct Home(PathBuf);

impl Home {
    fn new(case: &str) -> Home {
        let name = format!("cli-link-{case}-{}", std::process::id());
        let home = std::env::temp_dir().canonicalize().unwrap().join(name);
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir(&home).unwrap();
        let own = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(&home, own).unwrap();
        Home(home)
    }

    fn inbox(&self) -> PathBuf {
        self.0.join("agent-inbox")
    }

    /// The inbox, opened as `run` opens it.
    async fn open(&self) -> (Local, Config, crate::relay::Relay) {
        let dir = self.inbox();
        let claimed = Claimed::new(&dir, false).unwrap();
        let local = Session::load(claimed, &mut secrets()).await.unwrap();
        let config: Config = read_json(&dir.join("config.json")).unwrap();
        let relay = config_relay(&dir, &config).unwrap();
        (local, config, relay)
    }

    /// The database of the inbox's encrypted store.
    fn database(&self) -> PathBuf {
        database(&self.inbox().join("crypto"))
    }
}

fn database(store: &Path) -> PathBuf {
    let files = std::fs::read_dir(store).unwrap();
    let mut files = files.map(|f| f.unwrap().path());
    files
        .find(|f| f.extension().is_some_and(|e| e == "sqlite3"))
        .expect("the store's database")
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// From here on the store takes no value, as one on a full disk.
fn full(database: &Path) {
    let store = rusqlite::Connection::open(database).unwrap();
    store
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON kv BEGIN SELECT RAISE(FAIL, 'full'); END;",
        )
        .unwrap();
}

fn forbidden() -> (u16, Value) {
    (403, json!({ "errcode": "M_FORBIDDEN" }))
}

/// The recovery record can't be written, before the inbox is there or at its opening: the
/// relay is asked nothing.
#[tokio::test(flavor = "multi_thread")]
async fn without_its_record_nothing_is_asked_of_the_relay() {
    let relay = Front::new(|_, _| forbidden());
    let now = OffsetDateTime::now_utc();

    // The key store that this inbox finds takes no value from the first on.
    struct Swap(PathBuf, PathBuf);
    impl Secrets for Swap {
        fn get(&mut self, _: Secret) -> Result<String, Failure> {
            for file in std::fs::read_dir(&self.0).unwrap() {
                let file = file.unwrap();
                std::fs::create_dir_all(&self.1).unwrap();
                std::fs::copy(file.path(), self.1.join(file.file_name())).unwrap();
            }
            Ok(PASSPHRASE.into())
        }
    }
    let home = Home::new("full-first");
    let made = home.0.join("made");
    let store = matrix_sdk_sqlite::SqliteCryptoStore::open(&made, Some(PASSPHRASE)).await;
    drop(store.unwrap());
    full(&database(&made));
    let mut swap = Swap(made, home.inbox().join("crypto"));
    let failed = init_from_link(&home.inbox(), USER, joining(&relay.base, now), &mut swap).await;
    let Err(Failure(why, ..)) = failed else {
        panic!("made without its record")
    };
    assert!(why.contains("full"), "{why}");
    assert!(!home.inbox().join("config.json").exists());

    let home = Home::new("full-later");
    init_from_link(
        &home.inbox(),
        USER,
        joining(&relay.base, now),
        &mut secrets(),
    )
    .await
    .unwrap();
    full(&home.database());
    let dir = home.inbox();
    let (mut local, config, origin) = home.open().await;
    let mut said = Vec::new();
    let settled = settle_account(&mut local, &dir, &config, &origin, &mut said, None);
    let settled = tokio::time::timeout(Duration::from_secs(20), settled).await;
    let Err(Failure(why, ..)) = settled.expect("it does not wait for the relay") else {
        panic!("settled without its record")
    };
    assert!(why.contains("full"), "{why}");
    let account = local.loaded.new_account().await.unwrap().unwrap();
    assert_eq!(account.state(), State::Prepared);
    assert_eq!(relay.asked(), Vec::<String>::new());
}

/// The first question ended while the inbox was closed. It is gone from the store at the next
/// opening, though no relay answers there.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_question_is_gone_after_an_opening_without_the_relay() {
    // Nothing listens there, nor does another test meanwhile.
    let gone = "http://127.0.0.1:1".to_owned();
    let home = Home::new("question");
    let dir = home.inbox();
    let long_ago = OffsetDateTime::now_utc() - time::Duration::days(60);
    init_from_link(
        &home.inbox(),
        USER,
        joining(&gone, long_ago),
        &mut secrets(),
    )
    .await
    .unwrap();
    let (local, ..) = home.open().await;
    let mut account = local.loaded.new_account().await.unwrap().unwrap();
    account.set(State::Unknown);
    local.loaded.set_new_account(&account).await.unwrap();
    assert!(account.joining().unwrap().question().is_some());
    drop(local);

    let (mut local, config, origin) = home.open().await;
    let mut said = Vec::new();
    let settled = settle_account(&mut local, &dir, &config, &origin, &mut said, None);
    let waits = tokio::time::timeout(Duration::from_secs(3), settled).await;
    assert!(waits.is_err(), "it goes on asking");
    drop(local);
    let said = String::from_utf8(said).unwrap();
    let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let away = "I couldn't get a complete reply from the relay, so I don't know yet whether your \
                account was made.";
    assert!(flat.contains(away), "{said}");

    let (local, ..) = home.open().await;
    let account = local.loaded.new_account().await.unwrap().unwrap();
    assert_eq!(account.state(), State::Unknown);
    assert!(account.joining().unwrap().question().is_none());
}

/// The question ends while the relay has the login, which then settles nothing: it is deleted
/// when that call returns, before the next wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_ends_during_a_call_is_gone_before_the_next_wait() {
    // The question's end, known only once the inbox is set up and open.
    let end = Arc::new(Mutex::new(None));
    let first = Arc::new(Mutex::new(None));
    let (its_end, seen) = (end.clone(), first.clone());
    let relay = Front::new(move |_, _| {
        let now = OffsetDateTime::now_utc();
        seen.lock().unwrap().get_or_insert(now);
        let ends: OffsetDateTime = its_end.lock().unwrap().expect("asked before it was set");
        if let Ok(left) = Duration::try_from(ends - now) {
            std::thread::sleep(left + Duration::from_millis(50));
        }
        (500, json!({}))
    });
    let home = Home::new("during");
    let dir = home.inbox();
    let made = joining(&relay.base, OffsetDateTime::now_utc());
    init_from_link(&dir, USER, made, &mut secrets())
        .await
        .unwrap();
    let (mut local, config, origin) = home.open().await;
    // Only now the record with the question that ends soon: how long the setup and the opening
    // took, on a slow computer, is no part of its time.
    let week = time::Duration::days(7);
    let asked = OffsetDateTime::now_utc() + time::Duration::seconds(8) - week;
    let joining = joining(&relay.base, asked);
    let ends = joining.question().unwrap().until();
    *end.lock().unwrap() = Some(ends);
    let mut account = Account::prepared(joining);
    account.set(State::Unknown);
    local.loaded.set_new_account(&account).await.unwrap();

    let mut said = Vec::new();
    let settled = settle_account(&mut local, &dir, &config, &origin, &mut said, None);
    // The first ordinary wait is 5 seconds: this ends before it would.
    let stop = Duration::try_from(ends - OffsetDateTime::now_utc()).unwrap();
    let waits = tokio::time::timeout(stop + Duration::from_secs(3), settled).await;
    assert!(waits.is_err(), "it goes on asking");
    assert!(
        first.lock().unwrap().unwrap() < ends,
        "asked before its end"
    );
    drop(local);

    let (local, ..) = home.open().await;
    let account = local.loaded.new_account().await.unwrap().unwrap();
    assert_eq!(account.state(), State::Unknown);
    assert!(account.joining().unwrap().question().is_none());
}

/// Refused: the password is deleted with the invitation, also if the program stopped between the
/// two. The inbox opens again, and the next link makes the account with a password of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_account_leaves_no_password_and_the_next_link_makes_another() {
    let used = Arc::new(Mutex::new(Vec::new()));
    let passwords = used.clone();
    let relay = Front::new(move |line, body| {
        let body: Value = serde_json::from_str(body).unwrap_or_default();
        let password = body["password"].as_str().unwrap_or_default().to_owned();
        passwords.lock().unwrap().push(password);
        if line.contains("/register") {
            (200, json!({ "user_id": USER, "device_id": "AGENTINBOX" }))
        } else {
            forbidden()
        }
    });
    let home = Home::new("refused");
    let dir = home.inbox();
    let now = OffsetDateTime::now_utc();
    let ended = now - time::Duration::days(8);
    init_from_link(
        &home.inbox(),
        USER,
        joining(&relay.base, ended),
        &mut secrets(),
    )
    .await
    .unwrap();
    let kept = |local: &Local| local.kept.as_ref().map(|p| p.0.clone());
    let (mut local, config, origin) = home.open().await;
    let first = kept(&local).unwrap();
    let record = local.loaded.account_password_record().await.unwrap();
    // An earlier try may have made it: found by a login alone, and there is none.
    let mut account = local.loaded.new_account().await.unwrap().unwrap();
    account.set(State::Unknown);
    local.loaded.set_new_account(&account).await.unwrap();
    for stopped_between in [false, true] {
        if stopped_between {
            let mut refused = Account::prepared(joining(&relay.base, ended));
            refused.set(State::Refused);
            let record = record.clone().unwrap();
            local.loaded.prepare(&refused, record).await.unwrap();
            drop(local);
            local = home.open().await.0;
            assert!(kept(&local).is_none(), "it is not taken up again");
        }
        let mut said = Vec::new();
        let settled = settle_account(&mut local, &dir, &config, &origin, &mut said, None);
        let Err(Failure(_, _, code)) = settled.await else {
            panic!("no account was made")
        };
        assert_eq!(code, "invitation-refused");
        assert!(kept(&local).is_none());
        let record = local.loaded.account_password_record().await.unwrap();
        assert!(record.is_none());
        let account = local.loaded.new_account().await.unwrap().unwrap();
        assert_eq!((account.state(), account.joining()), (State::Refused, None));
        drop(local);
        local = home.open().await.0;
    }
    assert!(relay.asked().iter().all(|line| !line.contains("/register")));

    let base = relay.base.clone();
    let mut another = move |_: &str| Ok(Some(joining(&base, OffsetDateTime::now_utc())));
    let another: &mut NewLink = &mut another;
    let mut said = Vec::new();
    let settled = settle_account(&mut local, &dir, &config, &origin, &mut said, Some(another));
    assert!(settled.await.unwrap().is_some());
    let second = kept(&local).unwrap();
    assert!(second != first);
    assert_eq!(used.lock().unwrap().last(), Some(&second));
    drop(local);
    assert_eq!(kept(&home.open().await.0), Some(second), "it is kept");
}

/// A relay that takes the invitation and then asks for one more step. The link ends in between:
/// the last request is held back, and the login says that there is no account. One nanosecond
/// before its end, that request is sent.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_step_of_a_registration_is_held_back_at_the_links_end() {
    let until = OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap();
    for (then, state, registers) in [
        (until, State::Refused, 2),
        (until - time::Duration::nanoseconds(1), State::Made, 3),
    ] {
        let taken = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (token, order) = (taken.clone(), std::sync::atomic::Ordering::SeqCst);
        let relay = Front::new(move |line, body| {
            let flows = json!([{ "stages": [TOKEN_STAGE, DUMMY_STAGE] }]);
            let challenge = |completed: Value| {
                let ask = json!({ "session": "s", "flows": flows, "completed": completed });
                (401, ask)
            };
            if line.contains("/available") {
                (200, json!({ "available": true }))
            } else if !line.contains("/register") {
                forbidden()
            } else if body.contains(TOKEN_STAGE) {
                token.store(true, order);
                challenge(json!([TOKEN_STAGE]))
            } else if token.load(order) {
                (200, json!({ "user_id": USER, "device_id": "AGENTINBOX" }))
            } else {
                challenge(json!([]))
            }
        });
        let now = || match taken.load(order) {
            true => then,
            false => until - time::Duration::hours(1),
        };
        let invite = account::Invite {
            code: Some("synthetic-invite"),
            until: Some(until),
            now: &now,
        };
        let wanted = account::Wanted {
            user_id: USER,
            device_id: "AGENTINBOX",
            password: "synthetic-password",
        };
        let way = HttpTransport::new(&relay.base, "").unwrap();
        assert_eq!(account::settle(&way, &wanted, &invite, false).await, state);
        let asked = relay.asked();
        let sent = asked
            .iter()
            .filter(|l| l.starts_with("post") && l.contains("/register"));
        assert_eq!(sent.count(), registers, "{asked:?}");
    }
}

/// After a paste that was no whole link, a Return alone is asked about once and is no "no
/// link"; the next one is.
#[test]
fn a_return_out_of_habit_after_a_cut_link_is_asked_about_once() {
    struct Pasting(Vec<Option<AskedLink>>, Vec<String>);
    impl SetupIo for Pasting {
        fn ask(&mut self, _: &str) -> std::io::Result<String> {
            unreachable!()
        }
        fn ask_hidden(&mut self, _: &str) -> std::io::Result<String> {
            unreachable!()
        }
        fn say(&mut self, line: &str) {
            self.1.push(line.to_owned());
        }
        fn ask_link(&mut self, _: &str) -> std::io::Result<Option<AskedLink>> {
            Ok(self.0.remove(0))
        }
    }
    let cut = || Some(AskedLink::Not("not whole".into()));
    let mut io = Pasting(vec![cut(), None, None], Vec::new());
    assert!(pasted_link(&mut io, "").unwrap().is_none());
    assert_eq!(io.1, ["not whole", crate::share::using::ONLY_RETURN]);
    let whole = link("http://127.0.0.1:8008", OffsetDateTime::now_utc());
    let whole = Some(AskedLink::Link(Box::new(whole)));
    let mut io = Pasting(vec![cut(), None, whole], Vec::new());
    assert!(pasted_link(&mut io, "").unwrap().is_some());
    // Return at the very first question means: no link.
    let mut io = Pasting(vec![None], Vec::new());
    assert!(pasted_link(&mut io, "").unwrap().is_none() && io.1.is_empty());
}

/// A person whose answers wait in the terminal already, but for a question that takes only an
/// answer given to it.
#[derive(Default)]
struct Early {
    fresh: Vec<String>,
    others: usize,
    /// At this fresh question, what waits can't be discarded.
    fails: Option<usize>,
}

impl SetupIo for Early {
    fn ask(&mut self, _: &str) -> std::io::Result<String> {
        self.others += 1;
        Ok(String::new())
    }
    fn ask_hidden(&mut self, _: &str) -> std::io::Result<String> {
        unreachable!("no secret is asked for here")
    }
    fn say(&mut self, _: &str) {}
    fn ask_fresh(&mut self, prompt: &str) -> std::io::Result<String> {
        self.fresh.push(prompt.to_owned());
        if self.fails == Some(self.fresh.len()) {
            return Err(std::io::Error::other("synthetic"));
        }
        Ok("y".into())
    }
}

/// Who sent the link and the last yes are both asked afresh, and nothing goes on if that can't
/// be done.
#[test]
fn both_decisions_about_a_link_need_a_fresh_answer() {
    let link = link("http://127.0.0.1:8008", OffsetDateTime::now_utc());
    let ask = |io: &mut Early| link_questions(io, link.clone(), USER, |_| Ok(()));
    let mut io = Early::default();
    assert!(ask(&mut io).unwrap().is_some());
    assert_eq!((io.fresh.len(), io.others), (2, 1), "{:?}", io.fresh);
    assert!(io.fresh[0].contains("Go on?"), "{:?}", io.fresh);
    assert!(io.fresh[1].contains("a new one is made for you"));
    for fails in [1, 2] {
        let mut io = Early {
            fails: Some(fails),
            ..Early::default()
        };
        assert!(ask(&mut io).is_err());
        assert_eq!(io.fresh.len(), fails);
    }
    // A way to ask that knows of no such question gets no yes.
    struct Plainly;
    impl SetupIo for Plainly {
        fn ask(&mut self, _: &str) -> std::io::Result<String> {
            Ok("y".into())
        }
        fn ask_hidden(&mut self, _: &str) -> std::io::Result<String> {
            Ok("y".into())
        }
        fn say(&mut self, _: &str) {}
    }
    assert!(link_questions(&mut Plainly, link.clone(), USER, |_| Ok(())).is_err());
    let name = account::user_id("abcdefghijkm", &link);
    assert_eq!(name.as_deref(), Some(USER));
}
