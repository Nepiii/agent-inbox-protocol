//! Test harness: a local Synapse as the relay, a transport wrapper that records and can
//! alter relay traffic (a hostile relay), and a hand-driven device used as an attacker.
//! Everything here is synthetic: accounts, passwords and content are made up per run.
#![allow(dead_code)]

pub mod front;
pub mod process;
#[path = "../support/spawn_guard.rs"]
pub mod spawn_guard;

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use agent_inbox::share::record::How;
use agent_inbox::{
    transport::{Method, Transport, TransportError},
    Agent, HttpTransport, PairingState,
};
use serde_json::{json, Value};

pub struct Relay {
    pub base: String,
    pub dir: PathBuf,
    /// The shell that launched the relay (and ends it when the test process goes away).
    pub launcher_pid: u32,
}

impl Relay {
    /// Stops the Tuwunel relay the way an operator would (SIGTERM to the relay process
    /// itself, its graceful shutdown) and returns once that process has exited and has
    /// logged a clean shutdown, so that its files can be searched as a settled snapshot.
    /// The pinned Tuwunel runs RocksDB with `manual_wal_flush=true` (its OPTIONS file):
    /// while it runs, the latest writes can still be in its memory, and a graceful
    /// shutdown writes them out. What the snapshot then holds is checked by the caller's
    /// positive control, not assumed here. Tuwunel's "Received SIGTERM" and "Shutdown
    /// complete." log lines are required: a stop that did not complete cleanly fails.
    /// Signalling the sandbox (bwrap) instead would end the relay with SIGKILL, which is not
    /// a clean stop. The optional Synapse relay is not stopped here (see below).
    pub fn stop_cleanly(&self) {
        // Only the pinned Tuwunel (the default and CI's relay) is stopped here; the
        // optional Synapse path (AGENT_INBOX_TEST_RELAY=synapse) keeps its earlier behaviour.
        if relay_is_synapse() {
            return;
        }
        let pid = process::relay_pid_under(self.launcher_pid)
            .expect("the relay process was not found under its launcher");
        assert!(
            spawn_guard::status(Command::new("kill").args(["-TERM", &pid.to_string()]))
                .unwrap()
                .success()
        );
        // Waits for the event (the process is gone), not for a time; the bound only
        // turns a hang into a failure.
        let gone = (0..240).any(|_| {
            std::thread::sleep(Duration::from_millis(250));
            !Path::new(&format!("/proc/{pid}")).exists()
        });
        assert!(gone, "the relay did not exit within 60 s of SIGTERM");
        let log = std::fs::read_to_string(self.dir.join("homeserver.log")).unwrap_or_default();
        assert!(
            log.contains("Received SIGTERM") && log.contains("Shutdown complete."),
            "the relay did not log a clean shutdown; see {}/homeserver.log",
            self.dir.display()
        );
    }
}

static RELAY: OnceLock<Relay> = OnceLock::new();

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Removes what earlier runs of the relay tests left behind: directories named for a
/// process that no longer exists. Each run's relay database and stores would otherwise
/// stay for ever.
fn sweep_old_runs() {
    static SWEPT: OnceLock<()> = OnceLock::new();
    SWEPT.get_or_init(|| {
        let Ok(entries) = std::fs::read_dir(env!("CARGO_TARGET_TMPDIR")) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = name.rsplit('-').next().and_then(|p| p.parse::<u32>().ok()) else {
                continue;
            };
            if pid != std::process::id() && !Path::new(&format!("/proc/{pid}")).exists() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    });
}

pub fn scratch(name: &str) -> PathBuf {
    sweep_old_runs();
    let dir =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A store directory is for its owner only; the agent refuses anything else.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

/// The relay shared by the tests of this binary.
pub fn relay() -> &'static Relay {
    RELAY.get_or_init(|| start_relay("relay"))
}

/// Starts a homeserver reachable at 127.0.0.1 on a free port. The default is Tuwunel,
/// the relay the committed evidence is produced against, run exactly as
/// `scripts/dev-relay.sh` runs it (#47): in the sandbox of `scripts/relay-sandbox.sh`,
/// with no network, listening on a Unix socket only, and reached through
/// `scripts/relay-forward.py` on 127.0.0.1. `AGENT_INBOX_TEST_RELAY=synapse`
/// selects a locally installed Synapse instead, for cross-checking on a developer machine.
pub fn start_relay(name: &str) -> Relay {
    start_relay_with_env(name, &[])
}

/// [`start_relay`], with these variables given to the relay's launcher only (not to the
/// test process): for the check that the relay itself inherits none of them.
pub fn start_relay_with_env(name: &str, env: &[(&str, &str)]) -> Relay {
    start_relay_full(name, env, OPEN_REGISTRATION)
}

/// Open registration, as the pilot's local relay has it (scripts/dev-relay.sh).
const OPEN_REGISTRATION: &str = "allow_registration = true
yes_i_am_very_very_sure_i_want_an_open_registration_server_prone_to_abuse = true";

/// [`start_relay`], registering only with this invitation (a registration token), as a
/// relay run by Decision 008's script does (Decision 009). Tuwunel only; synthetic tokens.
pub fn start_relay_by_invitation(name: &str, token: &str) -> Relay {
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "a plain synthetic token"
    );
    start_relay_full(
        name,
        &[],
        &format!("allow_registration = true\nregistration_token = \"{token}\""),
    )
}

fn start_relay_full(name: &str, env: &[(&str, &str)], registration: &str) -> Relay {
    let dir = scratch(name);
    // Tuwunel's forwarder binds a free port itself and writes it to forward.port, so no
    // port is picked here and released for another process to take first. Synapse, a
    // developer's local cross-check that never runs in CI, binds the port it is given.
    let mut synapse_port = None;
    let command = match std::env::var("AGENT_INBOX_TEST_RELAY").as_deref() {
        Ok("synapse") => {
            let port = TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            synapse_port = Some(port);
            synapse_command(&dir, port)
        }
        Ok("tuwunel") | Err(_) => tuwunel_command(&dir, registration),
        Ok(other) => panic!("unknown AGENT_INBOX_TEST_RELAY {other:?}"),
    };
    // The command starts the homeserver (and its forwarder, if any) in the background as
    // `relay` (and `fwd`); the wrapper stops them when the test process goes away.
    let wrapped = format!(
        "{command}; while kill -0 $PPID 2>/dev/null; do sleep 1; done; kill $relay ${{fwd:-}}",
    );
    // Not waited on by design: the relay must outlive this function, and the wrapper
    // ends it once the test process is gone.
    #[allow(clippy::zombie_processes)]
    let launcher = spawn_guard::spawn(
        Command::new("sh")
            .arg("-c")
            .arg(wrapped)
            .envs(env.iter().copied())
            .current_dir(&dir)
            .stdin(Stdio::null()),
    )
    .unwrap();
    let launcher_pid = launcher.id();
    let port = match synapse_port {
        Some(port) => port,
        None => {
            let file = dir.join("forward.port");
            let start = std::time::Instant::now();
            loop {
                if let Some(port) = std::fs::read_to_string(&file)
                    .ok()
                    .and_then(|p| p.trim().parse::<u16>().ok())
                {
                    break port;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "the forwarder never reported its port; see {}/homeserver.log",
                    dir.display()
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let base = format!("http://127.0.0.1:{port}");
    let ready = (0..120).any(|_| {
        std::thread::sleep(Duration::from_millis(250));
        spawn_guard::status(
            Command::new("curl")
                .args([
                    "-fsS",
                    "-o",
                    "/dev/null",
                    &format!("{base}/_matrix/client/versions"),
                ])
                .stderr(Stdio::null()),
        )
        .is_ok_and(|s| s.success())
    });
    assert!(
        ready,
        "relay did not start; see {}/homeserver.log",
        dir.display()
    );
    Relay {
        base,
        dir,
        launcher_pid,
    }
}

/// Tuwunel (Apache-2.0), installed by scripts/test-relay.sh. Database compression is
/// switched off so that the "relay never sees plaintext" test can search what is stored;
/// that test proves the search works with a deliberately unencrypted message. The
/// release binary logs at info level at most (debug is compiled out).
fn tuwunel_command(dir: &Path, registration: &str) -> String {
    let binary = repo().join(".relay/tuwunel/tuwunel");
    assert!(
        binary.exists(),
        "test relay missing: run scripts/test-relay.sh first"
    );
    let d = dir.display();
    std::fs::write(
        dir.join("tuwunel.toml"),
        format!(
            r#"[global]
server_name = "relay.test"
database_path = "{d}/db"
{registration}
allow_federation = false
trusted_servers = []
grant_admin_to_first_user = false
create_admin_room = false
new_user_displayname_suffix = ""
startup_netburst = false
log = "info"
log_colors = false
rocksdb_compression_algo = "none"
rocksdb_bottommost_compression = false

# No TCP listener: a Unix socket in the relay's own directory only (#47).
[global.http.listen]
address = []
unix_socket_path = "r.sock"
unix_socket_perms = 600

# The known outbound features of the loopback relay are off (#54): federation above;
# room policy servers, which Tuwunel 2.x enforces by default and which would ask another
# server to sign events in a room that names one; and Sentry reporting, built in and off
# by default. This turns features off; it does not confine outbound connections
# (decision 001, section 5b).
[global.rooms.policy_server]
enable = false

[global.telemetry.sentry]
enable = false
"#
        ),
    )
    .unwrap();
    // In the relay's sandbox: no network, and an empty environment, so that no inherited
    // TUWUNEL_*, CONDUWUIT_* or CONDUIT_* variable overrides the file (#54, #47). Once its
    // socket exists, the forwarder offers it on a free port of 127.0.0.1 that it binds
    // itself and writes to forward.port, as dev-relay.sh --port 0 does.
    let repo = repo();
    format!(
        "'{sandbox}' '{d}' '{binary}' -c '{d}/tuwunel.toml' >'{d}/homeserver.log' 2>&1 & relay=$!; \
         n=0; while [ ! -S '{d}/r.sock' ] && [ $n -lt 240 ]; do sleep 0.25; n=$((n+1)); done; \
         python3 -I '{forward}' --listen 127.0.0.1:0 --port-file '{d}/forward.port' --socket '{d}/r.sock' --parent $$ >>'{d}/homeserver.log' 2>&1 & fwd=$!",
        sandbox = repo.join("scripts/relay-sandbox.sh").display(),
        forward = repo.join("scripts/relay-forward.py").display(),
        binary = binary.display(),
    )
}

/// Synapse from a local virtual environment. Not installed by any script in this
/// repository; its licence is not on the project's allow-list.
fn synapse_command(dir: &Path, port: u16) -> String {
    let python = repo().join(".relay/venv/bin/python");
    assert!(
        python.exists(),
        "no local Synapse environment at .relay/venv"
    );
    let d = dir.display();
    std::fs::write(
        dir.join("homeserver.yaml"),
        format!(
            r#"server_name: "relay.test"
pid_file: "{d}/homeserver.pid"
listeners:
  - port: {port}
    tls: false
    type: http
    bind_addresses: ["127.0.0.1"]
    resources:
      - names: [client]
        compress: false
database:
  name: sqlite3
  args:
    database: "{d}/homeserver.db"
log_config: "{d}/log.yaml"
media_store_path: "{d}/media"
signing_key_path: "{d}/signing.key"
report_stats: false
enable_registration: true
enable_registration_without_verification: true
trusted_key_servers: []
federation_domain_whitelist: []
rc_message: {{ per_second: 1000, burst_count: 1000 }}
rc_registration: {{ per_second: 1000, burst_count: 1000 }}
rc_joins:
  local: {{ per_second: 1000, burst_count: 1000 }}
rc_invites:
  per_room: {{ per_second: 1000, burst_count: 1000 }}
  per_user: {{ per_second: 1000, burst_count: 1000 }}
  per_issuer: {{ per_second: 1000, burst_count: 1000 }}
rc_login:
  address: {{ per_second: 1000, burst_count: 1000 }}
  account: {{ per_second: 1000, burst_count: 1000 }}
"#
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("log.yaml"),
        "version: 1\nformatters:\n  f: { format: '%(asctime)s %(name)s %(levelname)s %(message)s' }\n\
         handlers:\n  console: { class: logging.StreamHandler, formatter: f }\n\
         root: { level: DEBUG, handlers: [console] }\ndisable_existing_loggers: false\n",
    )
    .unwrap();
    let generated = spawn_guard::status(
        Command::new(&python)
            .args(["-m", "synapse.app.homeserver", "--generate-keys", "-c"])
            .arg(dir.join("homeserver.yaml"))
            .current_dir(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .unwrap();
    assert!(generated.success(), "synapse --generate-keys failed");
    // A developer-machine cross-check only, not sandboxed: not the relay of the evidence.
    format!(
        "'{}' -m synapse.app.homeserver -c '{d}/homeserver.yaml' >'{d}/homeserver.log' 2>&1 & relay=$!",
        python.display()
    )
}

/// A synthetic account on the relay.
#[derive(Clone)]
pub struct Account {
    pub base: String,
    pub user_id: String,
    pub device_id: String,
    pub token: String,
    pub password: String,
}

async fn post(base: &str, path: &str, body: Value) -> Value {
    HttpTransport::new(base, "")
        .unwrap()
        .call(Method::Post, path, Some(body))
        .await
        .unwrap()
}

pub async fn register(relay: &Relay, name: &str, device_id: &str) -> Account {
    let password = format!("synthetic-{name}-{}", std::process::id());
    let anonymous = HttpTransport::new(relay.base.clone(), "").unwrap();
    let mut body = json!({ "username": name, "password": password, "device_id": device_id, "auth": { "type": "m.login.dummy" } });
    let path = "/_matrix/client/v3/register";
    let v = match anonymous.call(Method::Post, path, Some(body.clone())).await {
        Ok(v) => v,
        // Some servers want the dummy stage tied to the session they hand out first.
        Err(TransportError::Status {
            status: 401,
            body: challenge,
        }) => {
            body["auth"]["session"] = challenge["session"].clone();
            anonymous
                .call(Method::Post, path, Some(body))
                .await
                .unwrap()
        }
        Err(e) => panic!("registration failed: {e:?}"),
    };
    Account {
        base: relay.base.clone(),
        user_id: v["user_id"].as_str().unwrap().into(),
        device_id: device_id.into(),
        token: v["access_token"].as_str().unwrap().into(),
        password,
    }
}

/// Registers `name` with `password` and no device at all (`inhibit_login`): an account as
/// a relay's operator makes one for an inbox, with nothing on it (Decision 009, 2b).
/// Returns its user ID.
pub async fn register_without_device(base: &str, name: &str, password: &str) -> String {
    let anonymous = HttpTransport::new(base.to_owned(), "").unwrap();
    let mut body = json!({ "username": name, "password": password, "inhibit_login": true, "auth": { "type": "m.login.dummy" } });
    let path = "/_matrix/client/v3/register";
    let v = match anonymous.call(Method::Post, path, Some(body.clone())).await {
        Ok(v) => v,
        Err(TransportError::Status {
            status: 401,
            body: challenge,
        }) => {
            body["auth"]["session"] = challenge["session"].clone();
            anonymous
                .call(Method::Post, path, Some(body))
                .await
                .unwrap()
        }
        Err(e) => panic!("registration failed: {e:?}"),
    };
    // No login: no token. (The pinned relay's answer still names a device ID, but makes
    // no device: the account's device list is empty, as the tests that use this show.)
    assert!(
        v.get("access_token").is_none(),
        "the relay logged in an account registered without a login"
    );
    v["user_id"].as_str().unwrap().to_owned()
}

/// Logs `name` in with its password, as another client of the account would: a new device
/// the relay names. Returns that device's token and ID.
pub async fn login_as_another_client(base: &str, name: &str, password: &str) -> (String, String) {
    let v = post(
        base,
        "/_matrix/client/v3/login",
        json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": name },
            "password": password,
        }),
    )
    .await;
    (
        v["access_token"].as_str().unwrap().to_owned(),
        v["device_id"].as_str().unwrap().to_owned(),
    )
}

/// The IDs of the devices the relay lists for the account of `token`, sorted.
pub async fn devices_of(base: &str, token: &str) -> Vec<String> {
    let v = HttpTransport::new(base.to_owned(), token)
        .unwrap()
        .call(Method::Get, "/_matrix/client/v3/devices", None)
        .await
        .unwrap();
    let mut ids: Vec<String> = v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["device_id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

/// Logs out every device of the account of `token`, as its owner could from any client.
/// The account's cross-signing keys stay.
pub async fn logout_all(base: &str, token: &str) {
    HttpTransport::new(base.to_owned(), token)
        .unwrap()
        .call(
            Method::Post,
            "/_matrix/client/v3/logout/all",
            Some(json!({})),
        )
        .await
        .unwrap();
}

/// The relay's keys/query answer about `user_id`, asked with `token`.
pub async fn keys_of(base: &str, token: &str, user_id: &str) -> Value {
    HttpTransport::new(base.to_owned(), token)
        .unwrap()
        .call(
            Method::Post,
            "/_matrix/client/v3/keys/query",
            Some(json!({ "device_keys": { user_id: [] } })),
        )
        .await
        .unwrap()
}

/// Logs the same user in on a second device.
pub async fn login_second_device(account: &Account, device_id: &str) -> Account {
    let v = post(
        &account.base,
        "/_matrix/client/v3/login",
        json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": account.user_id },
            "password": account.password,
            "device_id": device_id
        }),
    )
    .await;
    Account {
        device_id: device_id.into(),
        token: v["access_token"].as_str().unwrap().into(),
        ..account.clone()
    }
}

/// One relay call as the agent made it and as the relay answered (before any rewrite).
#[derive(Clone, Debug)]
pub struct Call {
    pub method: Method,
    pub path: String,
    pub request: Option<Value>,
    pub response: Value,
}

type Rewrite = Box<dyn FnMut(&str, &mut Value) + Send>;
type HangWhen = Box<dyn Fn(&str, Option<&Value>) -> bool + Send>;

/// Wraps the real transport. Records every call; an installed rewrite alters what the
/// agent receives, which is how the tests play a hostile relay.
#[derive(Clone)]
pub struct Tap {
    inner: Arc<HttpTransport>,
    pub calls: Arc<Mutex<Vec<Call>>>,
    rewrite: Arc<Mutex<Option<Rewrite>>>,
    /// Path fragment of requests that are cut off before they reach the relay.
    interrupt: Arc<Mutex<Option<String>>>,
    /// Paths of the requests that were cut off.
    pub cut_off: Arc<Mutex<Vec<String>>>,
    /// Path fragment of requests that never get an answer.
    hang: Arc<Mutex<Option<String>>>,
    /// Paths of the requests that were left hanging.
    pub hung: Arc<Mutex<Vec<String>>>,
    /// Decides from path and body which requests are never answered.
    hang_when: Arc<Mutex<Option<HangWhen>>>,
    /// Requests whose path contains the fragment wait this long before they are sent.
    delay: Arc<Mutex<Option<(String, Duration)>>>,
    /// Requests whose path contains the fragment are refused with this status and code.
    refuse: Arc<Mutex<Option<(String, u16, String)>>>,
    /// Answers to requests whose path contains the fragment are over this side's own limit.
    too_large: Arc<Mutex<Option<String>>>,
}

impl Tap {
    pub fn new(account: &Account) -> Self {
        Self {
            inner: Arc::new(
                HttpTransport::new(account.base.clone(), account.token.clone()).unwrap(),
            ),
            calls: Arc::default(),
            rewrite: Arc::default(),
            interrupt: Arc::default(),
            cut_off: Arc::default(),
            hang: Arc::default(),
            hung: Arc::default(),
            hang_when: Arc::default(),
            delay: Arc::default(),
            refuse: Arc::default(),
            too_large: Arc::default(),
        }
    }

    /// `f(path, response)` runs on every later response.
    pub fn rewrite(&self, f: impl FnMut(&str, &mut Value) + Send + 'static) {
        *self.rewrite.lock().unwrap() = Some(Box::new(f));
    }

    /// Every later request whose path contains `fragment` fails without reaching the
    /// relay, as if the connection had dropped. `None` restores normal service.
    pub fn interrupt(&self, fragment: Option<&str>) {
        *self.interrupt.lock().unwrap() = fragment.map(str::to_owned);
    }

    /// Every later request whose path contains `fragment` is never answered, as with a
    /// relay that has stopped responding. `None` restores normal service.
    pub fn hang(&self, fragment: Option<&str>) {
        *self.hang.lock().unwrap() = fragment.map(str::to_owned);
    }

    /// Comes back when more than `before` requests hang, and a moment later, in which one more
    /// would have been noted. How long that takes is up to the machine: only a request that
    /// never comes fails here.
    pub async fn until_hung(&self, before: usize) {
        until("a request that hangs", || {
            self.hung.lock().unwrap().len() > before
        })
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    /// Like [`Tap::hang`], decided by path and request body.
    pub fn hang_when(&self, f: impl Fn(&str, Option<&Value>) -> bool + Send + 'static) {
        *self.hang_when.lock().unwrap() = Some(Box::new(f));
    }

    /// Every later request whose path contains `fragment` waits `by` before it is sent,
    /// as over a slow relay. `None` restores normal service.
    pub fn delay(&self, slow: Option<(&str, Duration)>) {
        *self.delay.lock().unwrap() = slow.map(|(f, d)| (f.to_owned(), d));
    }

    /// Every later request whose path contains the fragment gets this refusal, and is noted
    /// among those cut off. `None` restores normal service.
    pub fn refuse(&self, with: Option<(&str, u16, &str)>) {
        *self.refuse.lock().unwrap() = with.map(|(f, s, c)| (f.to_owned(), s, c.to_owned()));
    }

    /// The answer to every later request whose path contains the fragment is larger than this side
    /// takes, and is noted among those cut off. `None` restores normal service.
    pub fn too_large(&self, fragment: Option<&str>) {
        *self.too_large.lock().unwrap() = fragment.map(str::to_owned);
    }

    pub fn clear_rewrite(&self) {
        *self.rewrite.lock().unwrap() = None;
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        self.inner.call(method, path, body).await
    }
}

impl Transport for Tap {
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, TransportError> {
        if self
            .interrupt
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|fragment| path.contains(fragment))
        {
            self.cut_off.lock().unwrap().push(path.to_owned());
            return Err(TransportError::Unreachable(
                "interrupted by the test".into(),
            ));
        }
        let refused = self.refuse.lock().unwrap().clone();
        if let Some((_, status, code)) = refused.filter(|(f, _, _)| path.contains(f.as_str())) {
            self.cut_off.lock().unwrap().push(path.to_owned());
            let body = json!({ "errcode": code });
            return Err(TransportError::Status { status, body });
        }
        let too_large = self.too_large.lock().unwrap().clone();
        if too_large.is_some_and(|fragment| path.contains(&fragment)) {
            self.cut_off.lock().unwrap().push(path.to_owned());
            return Err(TransportError::TooLarge);
        }
        let hangs = self
            .hang
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|fragment| path.contains(fragment))
            || self
                .hang_when
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|f| f(path, body.as_ref()));
        if hangs {
            self.hung.lock().unwrap().push(path.to_owned());
            std::future::pending::<()>().await;
        }
        let slow = self
            .delay
            .lock()
            .unwrap()
            .clone()
            .filter(|(fragment, _)| path.contains(fragment.as_str()));
        if let Some((_, by)) = slow {
            tokio::time::sleep(by).await;
        }
        let mut response = self.inner.call(method, path, body.clone()).await?;
        self.calls.lock().unwrap().push(Call {
            method,
            path: path.into(),
            request: body,
            response: response.clone(),
        });
        if let Some(f) = self.rewrite.lock().unwrap().as_mut() {
            f(path, &mut response);
        }
        Ok(response)
    }
}

pub struct Party {
    pub account: Account,
    pub tap: Tap,
    pub agent: Agent<Tap>,
    pub dir: PathBuf,
}

pub async fn party(test: &str, name: &str) -> Party {
    party_on(relay(), test, name).await
}

pub async fn party_on(relay: &Relay, test: &str, name: &str) -> Party {
    let device = format!("{}DEVICE", name.to_uppercase());
    let account = register(relay, &format!("{test}-{name}"), &device).await;
    let dir = scratch(&format!("{test}-{name}"));
    let tap = Tap::new(&account);
    let agent = open(&account, &tap, &dir).await;
    Party {
        account,
        tap,
        agent,
        dir,
    }
}

/// The store passphrase is made up per run; a real agent gets it from the owner's secret store.
pub fn passphrase() -> String {
    format!("synthetic-store-{}", std::process::id())
}

pub async fn open(account: &Account, tap: &Tap, dir: &Path) -> Agent<Tap> {
    spawn_guard::quietly_async(Agent::open(
        tap.clone(),
        &account.user_id,
        &account.device_id,
        dir,
        &passphrase(),
        Some(&account.password),
    ))
    .await
    .unwrap()
}

/// Full pairing: invite, acceptance, confirmation, and the inviter joining the room.
pub async fn pair(inviter: &mut Party, invitee: &mut Party) -> (String, String) {
    let invite = inviter
        .agent
        .create_invite(Duration::from_secs(600))
        .await
        .unwrap();
    let (invitee_pairing, acceptance) = invitee.agent.accept_invite(&invite).await.unwrap();
    let inviter_pairing = inviter.agent.confirm(&acceptance).await.unwrap();
    for _ in 0..20 {
        inviter.agent.sync_once(200).await.unwrap();
        if inviter.agent.pairing_state(&inviter_pairing) == Some(&PairingState::Active) {
            invitee.agent.sync_once(0).await.unwrap();
            return (inviter_pairing, invitee_pairing);
        }
    }
    panic!("inviter never joined the pairing room");
}

pub fn example(name: &str) -> Value {
    let path = repo().join(format!("docs/spec/v0.1/examples/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Timeline events of one joined room in a sync response.
pub fn timeline<'a>(sync: &'a mut Value, room_id: &str) -> Option<&'a mut Vec<Value>> {
    sync.get_mut("rooms")?
        .get_mut("join")?
        .get_mut(room_id)?
        .get_mut("timeline")?
        .get_mut("events")?
        .as_array_mut()
}

/// Sends one request and returns what the receiver's next sync yields.
pub async fn deliver(
    from: &mut Party,
    pairing: &str,
    to: &mut Party,
    envelope: &agent_inbox::Envelope,
) -> Vec<agent_inbox::Received> {
    from.agent.send_unguarded(pairing, envelope).await.unwrap();
    to.agent.sync_once(500).await.unwrap()
}

/// A device driven by hand with the encryption library, outside the agent's rules: what
/// an attacker who controls a second device of a paired account (or the relay) could do.
pub struct RawDevice {
    pub account: Account,
    pub tap: Tap,
    pub machine: matrix_sdk_crypto::OlmMachine,
}

impl RawDevice {
    pub async fn new(account: Account) -> Self {
        use ruma::{OwnedDeviceId, UserId};
        let user = UserId::parse(&account.user_id).unwrap();
        let device: OwnedDeviceId = account.device_id.as_str().into();
        let machine = matrix_sdk_crypto::OlmMachine::new(&user, &device).await;
        let this = Self {
            tap: Tap::new(&account),
            account,
            machine,
        };
        this.drive().await;
        this
    }

    pub async fn typed<R: ruma::api::IncomingResponse>(v: &Value) -> R {
        use ruma::api::IncomingResponseExt;
        let bytes = serde_json::to_vec(v).unwrap();
        let r = http::Response::builder()
            .status(200)
            .header("content-type", "application/json")
            .body(bytes.as_slice())
            .unwrap();
        R::try_from_http_response(r).ok().unwrap()
    }

    async fn to_device(&self, r: &matrix_sdk_crypto::types::requests::ToDeviceRequest) {
        let path = format!(
            "/_matrix/client/v3/sendToDevice/{}/{}",
            r.event_type, r.txn_id
        );
        let v = self
            .tap
            .call(Method::Put, &path, Some(json!({ "messages": r.messages })))
            .await
            .unwrap();
        let resp: ruma::api::client::to_device::send_event_to_device::v3::Response =
            Self::typed(&v).await;
        self.machine
            .mark_request_as_sent(&r.txn_id, &resp)
            .await
            .unwrap();
    }

    pub async fn drive(&self) {
        use matrix_sdk_crypto::types::requests::AnyOutgoingRequest as Any;
        use ruma::api::client::keys::{claim_keys, get_keys, upload_keys};
        for request in self.machine.outgoing_requests().await.unwrap() {
            let id = request.request_id();
            match request.request() {
                Any::KeysUpload(r) => {
                    let body = json!({ "device_keys": r.device_keys, "one_time_keys": r.one_time_keys, "fallback_keys": r.fallback_keys });
                    let v = self
                        .tap
                        .call(Method::Post, "/_matrix/client/v3/keys/upload", Some(body))
                        .await
                        .unwrap();
                    let resp: upload_keys::v3::Response = Self::typed(&v).await;
                    self.machine.mark_request_as_sent(id, &resp).await.unwrap();
                }
                Any::KeysQuery(r) => {
                    let v = self
                        .tap
                        .call(
                            Method::Post,
                            "/_matrix/client/v3/keys/query",
                            Some(json!({ "device_keys": r.device_keys })),
                        )
                        .await
                        .unwrap();
                    let resp: get_keys::v3::Response = Self::typed(&v).await;
                    self.machine.mark_request_as_sent(id, &resp).await.unwrap();
                }
                Any::KeysClaim(r) => {
                    let v = self
                        .tap
                        .call(
                            Method::Post,
                            "/_matrix/client/v3/keys/claim",
                            Some(json!({ "one_time_keys": r.one_time_keys })),
                        )
                        .await
                        .unwrap();
                    let resp: claim_keys::v3::Response = Self::typed(&v).await;
                    self.machine.mark_request_as_sent(id, &resp).await.unwrap();
                }
                Any::ToDeviceRequest(r) => self.to_device(r).await,
                _ => {}
            }
        }
    }

    /// Encrypts `content` for every device of `recipient` (no trust check at all) and
    /// posts it to `room_id` as this device.
    pub async fn send_encrypted(
        &self,
        room_id: &str,
        recipient: &str,
        event_type: &str,
        content: &Value,
    ) {
        use ruma::{api::client::keys::claim_keys, serde::Raw, RoomId, TransactionId, UserId};
        let room = RoomId::parse(room_id).unwrap();
        let user = UserId::parse(recipient).unwrap();
        self.machine
            .update_tracked_users([user.as_ref()])
            .await
            .unwrap();
        self.drive().await;
        if let Some((txn, r)) = self
            .machine
            .get_missing_sessions([user.as_ref()].into_iter())
            .await
            .unwrap()
        {
            let v = self
                .tap
                .call(
                    Method::Post,
                    "/_matrix/client/v3/keys/claim",
                    Some(json!({ "one_time_keys": r.one_time_keys })),
                )
                .await
                .unwrap();
            let resp: claim_keys::v3::Response = Self::typed(&v).await;
            self.machine
                .mark_request_as_sent(&txn, &resp)
                .await
                .unwrap();
        }
        let settings = matrix_sdk_crypto::EncryptionSettings::default();
        for r in self
            .machine
            .share_room_key(&room, [user.as_ref()].into_iter(), settings)
            .await
            .unwrap()
        {
            self.to_device(&r).await;
        }
        let raw = Raw::new(content).unwrap().cast_unchecked();
        let encrypted = self
            .machine
            .encrypt_room_event_raw(&room, event_type, &raw)
            .await
            .unwrap();
        let body: Value = encrypted.content.deserialize_as_unchecked().unwrap();
        let path = format!(
            "/_matrix/client/v3/rooms/{room_id}/send/m.room.encrypted/{}",
            TransactionId::new()
        );
        self.tap.call(Method::Put, &path, Some(body)).await.unwrap();
    }
}

impl RawDevice {
    /// Replaces the account's cross-signing identity with a new one made on this device.
    pub async fn reset_identity(&self) {
        let b = self.machine.bootstrap_cross_signing(true).await.unwrap();
        let k = &b.upload_signing_keys_req;
        let mut body = json!({ "master_key": k.master_key, "self_signing_key": k.self_signing_key, "user_signing_key": k.user_signing_key });
        let path = "/_matrix/client/v3/keys/device_signing/upload";
        if let Err(TransportError::Status {
            status: 401,
            body: challenge,
        }) = self.tap.call(Method::Post, path, Some(body.clone())).await
        {
            body["auth"] = json!({
                "type": "m.login.password",
                "identifier": { "type": "m.id.user", "user": self.account.user_id },
                "password": self.account.password,
                "session": challenge["session"],
            });
            self.tap.call(Method::Post, path, Some(body)).await.unwrap();
        }
    }
}

/// Every timeline event the relay returned for `room_id` in the recorded sync calls.
pub fn seen_events(calls: &[Call], room_id: &str) -> Vec<Value> {
    calls
        .iter()
        .filter(|c| c.path.contains("/sync"))
        .flat_map(|c| {
            c.response
                .pointer(&format!(
                    "/rooms/join/{}/timeline/events",
                    room_id.replace('~', "~0").replace('/', "~1")
                ))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

/// (user, device) pairs to which this party sent any to-device message.
pub fn to_device_recipients(calls: &[Call]) -> std::collections::BTreeSet<(String, String)> {
    calls
        .iter()
        .filter(|c| c.path.contains("/sendToDevice/"))
        .flat_map(|c| {
            c.request
                .as_ref()
                .and_then(|r| r["messages"].as_object())
                .cloned()
                .unwrap_or_default()
        })
        .flat_map(|(user, devices)| {
            devices
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |(d, _)| (user.clone(), d))
        })
        .collect()
}

/// Puts `event` into the timeline of `room_id` in a sync response, creating the room entry if needed.
pub fn inject(sync: &mut Value, room_id: &str, event: Value) {
    let events = &mut sync["rooms"]["join"][room_id]["timeline"]["events"];
    if !events.is_array() {
        *events = json!([]);
    }
    events.as_array_mut().unwrap().push(event);
}

/// All regular files under `dir`, recursively.
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// Whether the tests' relay is the optional local Synapse (`AGENT_INBOX_TEST_RELAY=synapse`)
/// rather than the pinned Tuwunel, the default and CI's relay.
pub fn relay_is_synapse() -> bool {
    std::env::var("AGENT_INBOX_TEST_RELAY").as_deref() == Ok("synapse")
}

/// The positive control of a search of what the tests' relay stored: `needle` is found in
/// a readable regular file of that relay's database. See [`found_in_store`].
pub fn found_in_database(relay_dir: &Path, needle: &str) -> bool {
    found_in_store(relay_dir, needle, relay_is_synapse())
}

/// `needle` is in a readable regular file of the relay's database, by backend:
/// - Tuwunel: any file under `<relay_dir>/db`, its RocksDB directory;
/// - Synapse: its SQLite database `<relay_dir>/homeserver.db` and that database's own
///   companion files beside it (`-wal`, `-journal`, `-shm`).
///
/// A hit anywhere else (a log, the configuration, or the other backend's layout) does not
/// count: the control is about what the database holds.
pub fn found_in_store(relay_dir: &Path, needle: &str, synapse: bool) -> bool {
    let files: Vec<PathBuf> = if synapse {
        [
            "homeserver.db",
            "homeserver.db-wal",
            "homeserver.db-journal",
            "homeserver.db-shm",
        ]
        .iter()
        .map(|name| relay_dir.join(name))
        .collect()
    } else {
        let db = relay_dir.join("db");
        if db.is_dir() {
            files_under(&db)
        } else {
            Vec::new()
        }
    };
    files.iter().any(|path| {
        std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
            && std::fs::read(path).is_ok_and(|bytes| contains(&bytes, needle))
    })
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// Creates and publishes a cross-signing identity on this device, with its signature
/// over this device.
pub async fn publish_identity(device: &RawDevice) {
    let b = device.machine.bootstrap_cross_signing(false).await.unwrap();
    let k = &b.upload_signing_keys_req;
    let mut body = json!({ "master_key": k.master_key, "self_signing_key": k.self_signing_key, "user_signing_key": k.user_signing_key });
    let path = "/_matrix/client/v3/keys/device_signing/upload";
    if let Err(TransportError::Status {
        status: 401,
        body: challenge,
    }) = device
        .tap
        .call(Method::Post, path, Some(body.clone()))
        .await
    {
        body["auth"] = json!({
            "type": "m.login.password",
            "identifier": { "type": "m.id.user", "user": device.account.user_id },
            "password": device.account.password,
            "session": challenge["session"],
        });
        device
            .tap
            .call(Method::Post, path, Some(body))
            .await
            .unwrap();
    }
    let signatures = serde_json::to_value(&b.upload_signatures_req.signed_keys).unwrap();
    device
        .tap
        .call(
            Method::Post,
            "/_matrix/client/v3/keys/signatures/upload",
            Some(signatures),
        )
        .await
        .unwrap();
}

/// `observer` asks the relay for this account's keys now.
pub async fn follow(observer: &RawDevice, of: &Account) {
    let them = ruma::UserId::parse(&of.user_id).unwrap();
    observer
        .machine
        .update_tracked_users([them.as_ref()])
        .await
        .unwrap();
    observer
        .machine
        .mark_all_tracked_users_as_dirty()
        .await
        .unwrap();
    observer.drive().await;
}

pub async fn refresh(observer: &RawDevice, of: &RawDevice) {
    follow(observer, &of.account).await;
}

/// Encrypts one message to `to`'s device outside any room and sends it.
pub async fn send_direct(from: &RawDevice, to: &Account, kind: &str, content: &Value) {
    use ruma::api::client::keys::claim_keys;
    follow(from, to).await;
    let them = ruma::UserId::parse(&to.user_id).unwrap();
    let missing = from
        .machine
        .get_missing_sessions([them.as_ref()].into_iter());
    if let Some((id, request)) = missing.await.unwrap() {
        let body = json!({ "one_time_keys": request.one_time_keys });
        let path = "/_matrix/client/v3/keys/claim";
        let v = from.tap.call(Method::Post, path, Some(body)).await.unwrap();
        let response: claim_keys::v3::Response = RawDevice::typed(&v).await;
        from.machine
            .mark_request_as_sent(&id, &response)
            .await
            .unwrap();
    }
    let device_id = to.device_id.as_str();
    let device = from.machine.get_device(&them, device_id.into(), None);
    let device = device.await.unwrap().unwrap();
    let sealed = device
        .encrypt_event_raw(
            kind,
            content,
            matrix_sdk_crypto::CollectStrategy::AllDevices,
        )
        .await
        .unwrap();
    let path = format!(
        "/_matrix/client/v3/sendToDevice/m.room.encrypted/{}",
        ruma::TransactionId::new()
    );
    let body = json!({ "messages": { them.as_str(): { device_id: sealed } } });
    from.tap.call(Method::Put, &path, Some(body)).await.unwrap();
}

/// Waits until it is so, for as long as a busy machine may need.
pub async fn until(what: &str, so: impl Fn() -> bool) {
    let waiting = async {
        while !so() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(60), waiting).await;
    assert!(waited.is_ok(), "it did not come: {what}");
}

/// One round with the relay, as the running inbox does it: an answer that has to wait until
/// the history of a room is read is asked for once more. Any other failure is one.
pub async fn look(of: &mut Party) -> Vec<agent_inbox::agent::Received> {
    match of.agent.sync_once(0).await {
        Err(agent_inbox::agent::AgentError::HistoryOpen) => of.agent.sync_once(0).await.unwrap(),
        looked => looked.unwrap(),
    }
}

/// How the inbox knows whom this name stands for, as `share` reads it.
pub async fn known(of: &Party, name: &str) -> Option<How> {
    use agent_inbox::share::acts::{Act, Done};
    let now = time::OffsetDateTime::now_utc();
    let Done::List { contacts, .. } = of.agent.share(Act::List, now).await.unwrap() else {
        panic!("no list");
    };
    contacts.iter().find(|c| c.name == name).map(|c| c.how)
}

/// How many requests since `from` handed something over or changed something: all but reading,
/// this account's own keys, and the sync.
pub fn leaving(of: &Party, from: usize) -> usize {
    let calls = of.tap.calls().split_off(from);
    let own = ["/keys/query", "/keys/upload", "/login"];
    let leaves = |c: &&Call| c.method != Method::Get && !own.iter().any(|o| c.path.contains(o));
    calls.iter().filter(leaves).count()
}

/// Keeps the messages that carry room keys away from this inbox, as a relay may that gives a
/// room's message first.
#[derive(Clone, Default)]
#[allow(dead_code)]
pub struct Keys(Arc<Mutex<(bool, Vec<Value>)>>);

#[allow(dead_code)]
impl Keys {
    pub fn held_from(party: &Party) -> Self {
        let keys = Self(Arc::new(Mutex::new((true, Vec::new()))));
        let of = keys.clone();
        party.tap.rewrite(move |path, answer| {
            if path.contains("/sync") {
                of.pass(answer);
            }
        });
        keys
    }
    pub fn pass(&self, answer: &mut Value) {
        let (holding, held) = &mut *self.0.lock().unwrap();
        if let Some(events) = answer["to_device"]["events"].as_array() {
            held.extend(events.iter().cloned());
        }
        let now = if *holding {
            Vec::new()
        } else {
            std::mem::take(held)
        };
        answer["to_device"] = serde_json::json!({ "events": now });
    }
    /// The next answer has them.
    pub fn let_go(&self) {
        self.0.lock().unwrap().0 = false;
    }
    pub fn hold(&self) {
        self.0.lock().unwrap().0 = true;
    }
    /// How many are held now.
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().1.len()
    }
}
