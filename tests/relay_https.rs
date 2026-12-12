//! A relay reached over HTTPS (Decision 004), against the test relay behind a TLS front
//! (`tests/support/tls_front.py`) on 127.0.0.1, with synthetic certificates made here by
//! `openssl`: the pinned CA's round trip (registration, login, the agent's first calls),
//! and each refusal with no HTTP request let through. Also the binding: a `config.json`
//! that names another relay sends nothing, and the pinned CA's replacement, interrupted
//! and finished. Synthetic accounts and certificates only.

mod common;

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use agent_inbox::Transport as _;
use agent_inbox::{
    cli::{self, Failure, Secret, Secrets},
    relay::{read_ca, Origin, Relay, Trust},
    HttpTransport,
};
use common::process::{repo, Running};
use common::*;

struct Fixed {
    passphrase: String,
    password: String,
}

impl Fixed {
    fn new(name: &str) -> Self {
        Self {
            passphrase: format!("synthetic-store-{name}-{}", std::process::id()),
            password: format!("synthetic-account-{name}-{}", std::process::id()),
        }
    }
}

impl Secrets for &Fixed {
    fn get(&mut self, secret: Secret) -> Result<String, Failure> {
        Ok(match secret {
            Secret::StorePassphrase => self.passphrase.clone(),
            Secret::AccountPassword => self.password.clone(),
            // These relays register openly: an invitation is never asked for.
            Secret::RegistrationToken => return Err(Failure::secret("no invitation in this test")),
        })
    }
}

/// Runs openssl in `dir`; `false` if it is missing or fails.
fn openssl(dir: &Path, args: &[&str]) -> bool {
    Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

const OPENSSL_CONFIG: &str = "\
[req]
distinguished_name = dn
[dn]
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
[ip]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = IP:127.0.0.1
[name]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = DNS:other.example
[cn]
basicConstraints = CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
";

/// A synthetic CA `name`: `name.pem` and `name.key` in `dir`.
fn mint_ca(dir: &Path, name: &str) {
    assert!(openssl(
        dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            &format!("{name}.key"),
            "-out",
            &format!("{name}.pem"),
            "-days",
            "3",
            "-subj",
            &format!("/CN=synthetic {name}"),
            "-config",
            "openssl.cnf",
            "-extensions",
            "ca",
        ]
    ));
}

/// A leaf `name` of the CA `ca`, with the extensions `section` and `days` of validity;
/// `false` if openssl cannot make it.
fn mint_leaf(dir: &Path, ca: &str, name: &str, section: &str, subject: &str, days: &str) -> bool {
    openssl(
        dir,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            &format!("{name}.key"),
            "-out",
            &format!("{name}.csr"),
            "-subj",
            subject,
            "-config",
            "openssl.cnf",
        ],
    ) && openssl(
        dir,
        &[
            "x509",
            "-req",
            "-in",
            &format!("{name}.csr"),
            "-CA",
            &format!("{ca}.pem"),
            "-CAkey",
            &format!("{ca}.key"),
            "-CAcreateserial",
            "-out",
            &format!("{name}.pem"),
            "-days",
            days,
            "-extfile",
            "openssl.cnf",
            "-extensions",
            section,
        ],
    )
}

/// The TLS front: its process, its port and its log. The process belongs to the test that
/// holds this: it ends when this is dropped.
struct Front {
    process: Running,
    port: u16,
    log: PathBuf,
}

/// Letting go of the front ends it. Its standard input is closed, which is what it waits
/// for (`tls_front.py`), and it is then waited for, so that nothing of it is left; if it
/// has not ended by itself it is stopped. A passing test's `Running` does none of this
/// by itself: most of what tests start ends on its own, and the front never did.
impl Drop for Front {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while matches!(self.process.child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        common::process::stop(&mut self.process.child, Duration::from_secs(5));
    }
}

impl Front {
    fn start(dir: &Path, leaf: &str, mode: &str, target: &str) -> Self {
        Self::start_with(dir, leaf, mode, target, None)
    }

    /// [`Front::start`] for the tests of the front's own ending: the front keeps `alive`
    /// locked for as long as it lives, and ends by itself after `longest` at the latest.
    fn start_watched(
        dir: &Path,
        leaf: &str,
        mode: &str,
        target: &str,
        alive: &Path,
        longest: Duration,
    ) -> Self {
        Self::start_with(dir, leaf, mode, target, Some((alive, longest)))
    }

    fn start_with(
        dir: &Path,
        leaf: &str,
        mode: &str,
        target: &str,
        watched: Option<(&Path, Duration)>,
    ) -> Self {
        let tag = format!("{leaf}-{mode}-{}", std::process::id());
        let port_file = dir.join(format!("{tag}.port"));
        let log = dir.join(format!("{tag}.log"));
        let _ = std::fs::remove_file(&port_file);
        let _ = std::fs::remove_file(&log);
        let mut command = Command::new("python3");
        command
            .arg("-I")
            .arg(repo().join("tests/support/tls_front.py"))
            .arg(dir.join(format!("{leaf}.pem")))
            .arg(dir.join(format!("{leaf}.key")))
            .arg(&port_file)
            .arg(&log)
            .arg(mode)
            .arg(target);
        if let Some((alive, longest)) = watched {
            command.arg(alive).arg(longest.as_secs().to_string());
        }
        let process = Running::start(command);
        let port = (0..200)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                std::fs::read_to_string(&port_file)
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            })
            .expect("the TLS front did not start");
        Front { process, port, log }
    }

    fn origin(&self) -> String {
        format!("https://127.0.0.1:{}", self.port)
    }

    /// Each connection's line: `handshake-failed`, or `requests <bytes>`.
    fn lines(&self) -> Vec<String> {
        // The front writes a connection's line when it ends: give it a moment.
        std::thread::sleep(Duration::from_millis(300));
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// At least one connection, and no HTTP byte got through any.
    fn let_nothing_through(&self) -> bool {
        let lines = self.lines();
        !lines.is_empty()
            && lines
                .iter()
                .all(|l| l == "handshake-failed" || l == "requests 0")
    }
}

/// A listener that counts connections and answers none.
fn counting() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (port, count)
}

fn pinned(origin: &str, ca: &Path) -> Relay {
    let (der, sha256) = read_ca(&std::fs::read(ca).unwrap()).unwrap();
    Relay::new(
        Origin::parse(origin).unwrap(),
        Trust::Pinned { sha256, der },
    )
    .unwrap()
}

/// The staging files of `relay-ca replace` in an inbox's folder, by name: the run's own
/// names, `relay-ca.pem.new-…` and `config.json.new-…`.
fn staging_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("relay-ca.pem.new-") || n.starts_with("config.json.new-"))
        .collect();
    names.sort();
    names
}

/// Opens the inbox at `dir` and closes it, and fails only if the inbox's own checks
/// refused it (their refusals end "nothing was sent"). Past them, the relay may log it in
/// or refuse (the test relay limits how often one address logs in); either way the binding
/// and the pinned CA agreed.
async fn passes_its_own_checks(dir: &Path, secrets: &Fixed, what: &str) {
    match cli::Session::open(dir, &mut &*secrets).await {
        Ok(session) => session.close().await,
        Err(e) => assert!(
            !e.0.contains("nothing was sent"),
            "{what}: refused by its own checks: {}",
            e.0
        ),
    }
}

/// A file as found: its inode, its modification time and its bytes.
fn as_found(path: &Path) -> (u64, i64, i64, Vec<u8>) {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).unwrap();
    (
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec(),
        std::fs::read(path).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_over_https() {
    let root = scratch("https");
    std::fs::write(root.join("openssl.cnf"), OPENSSL_CONFIG).unwrap();
    mint_ca(&root, "ca1");
    mint_ca(&root, "ca2");
    assert!(mint_leaf(
        &root,
        "ca1",
        "ip",
        "ip",
        "/CN=synthetic relay",
        "3"
    ));
    assert!(mint_leaf(
        &root,
        "ca1",
        "name",
        "name",
        "/CN=synthetic relay",
        "3"
    ));
    assert!(mint_leaf(&root, "ca1", "cn", "cn", "/CN=127.0.0.1", "3"));
    assert!(mint_leaf(
        &root,
        "ca2",
        "other",
        "ip",
        "/CN=synthetic relay",
        "3"
    ));
    let upstream = relay().base.rsplit_once(':').unwrap().1.to_owned();
    let ca1 = root.join("ca1.pem");
    let ca2 = root.join("ca2.pem");

    // The round trip with the CA pinned: registration (the password), then a login and the
    // agent's first authenticated calls, all over TLS.
    let front = Front::start(&root, "ip", "forward", &upstream);
    let alice = Fixed::new("alice");
    let dir_a = root.join("alice");
    let relay_a = pinned(&front.origin(), &ca1);
    let config = cli::init_relay(&dir_a, &relay_a, "alice", "AGENTINBOX", &mut &alice)
        .await
        .unwrap_or_else(|e| panic!("init over TLS: {}", e.0));
    assert_eq!(config.relay, format!("https://127.0.0.1:{}", front.port));
    assert_eq!(
        config.relay_ca_sha256.as_deref(),
        Some(agent_inbox::relay::hex(&read_ca(&std::fs::read(&ca1).unwrap()).unwrap().1).as_str())
    );
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir_a.join("relay-ca.pem"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let session = cli::Session::open(&dir_a, &mut &alice)
        .await
        .unwrap_or_else(|e| panic!("open over TLS: {}", e.0));
    session.close().await;
    assert!(front
        .lines()
        .iter()
        .any(|l| l.starts_with("requests ") && l != "requests 0"));

    // The system's trust store does not trust the synthetic CA: refused, nothing through.
    let system = Front::start(&root, "ip", "forward", &upstream);
    let bob = Fixed::new("bob");
    let e = cli::init(
        &root.join("bob"),
        &system.origin(),
        "bob",
        "AGENTINBOX",
        &mut &bob,
    )
    .await
    .unwrap_err();
    assert!(!e.0.is_empty());
    assert!(system.let_nothing_through(), "{:?}", system.lines());

    // Pinned to CA 1: a leaf for another name, one of another CA, and one whose only
    // match is the common name are each refused, with nothing through.
    for leaf in ["name", "other", "cn"] {
        let front = Front::start(&root, leaf, "forward", &upstream);
        let who = Fixed::new(leaf);
        let e = cli::init_relay(
            &root.join(leaf),
            &pinned(&front.origin(), &ca1),
            leaf,
            "AGENTINBOX",
            &mut &who,
        )
        .await
        .unwrap_err();
        assert!(!e.0.is_empty(), "{leaf}");
        assert!(front.let_nothing_through(), "{leaf}: {:?}", front.lines());
    }
    // An expired leaf, where this openssl can make one valid for no time at all.
    if mint_leaf(&root, "ca1", "expired", "ip", "/CN=synthetic relay", "0") {
        std::thread::sleep(Duration::from_secs(2));
        let front = Front::start(&root, "expired", "forward", &upstream);
        let who = Fixed::new("expired");
        assert!(cli::init_relay(
            &root.join("expired"),
            &pinned(&front.origin(), &ca1),
            "expired",
            "AGENTINBOX",
            &mut &who
        )
        .await
        .is_err());
        assert!(front.let_nothing_through(), "expired: {:?}", front.lines());
    } else {
        eprintln!("not covered here: this openssl cannot make an expired leaf");
    }

    // The binding: config.json moved to another origin sends nothing anywhere.
    let (port, count) = counting();
    let config_path = dir_a.join("config.json");
    let original = std::fs::read_to_string(&config_path).unwrap();
    let moved = original.replace(
        &format!("https://127.0.0.1:{}", front.port),
        &format!("https://127.0.0.1:{port}"),
    );
    assert_ne!(moved, original);
    std::fs::write(&config_path, &moved).unwrap();
    let e = cli::Session::open(&dir_a, &mut &alice)
        .await
        .err()
        .expect("opened on another origin");
    assert!(e.0.contains("nothing was sent"), "{}", e.0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count.load(Ordering::SeqCst), 0);
    std::fs::write(&config_path, &original).unwrap();

    // Replacing the pinned CA: then the binding holds, and the old front (CA 1's leaf)
    // is refused at the TLS layer.
    let sha2 = cli::replace_relay_ca(&dir_a, pinned(&front.origin(), &ca2).trust, &mut &alice)
        .await
        .unwrap_or_else(|e| panic!("replace: {}", e.0));
    assert_eq!(
        sha2,
        agent_inbox::relay::hex(&read_ca(&std::fs::read(&ca2).unwrap()).unwrap().1)
    );
    let e = cli::Session::open(&dir_a, &mut &alice)
        .await
        .err()
        .expect("opened with the wrong CA");
    assert!(
        !e.0.contains("nothing was sent"),
        "the binding refused: {}",
        e.0
    );
    // Interrupted after the record and config.json changed, before the new file took the
    // old one's place: every open refuses, sending nothing.
    std::fs::copy(&ca1, dir_a.join("relay-ca.pem")).unwrap();
    let e = cli::Session::open(&dir_a, &mut &alice)
        .await
        .err()
        .expect("opened half-replaced");
    assert!(e.0.contains("nothing was sent"), "{}", e.0);
    // The owner's recovery: the replacement again, with the new CA.
    cli::replace_relay_ca(&dir_a, pinned(&front.origin(), &ca2).trust, &mut &alice)
        .await
        .unwrap_or_else(|e| panic!("replace again: {}", e.0));
    let e = cli::Session::open(&dir_a, &mut &alice)
        .await
        .err()
        .expect("opened with the wrong CA");
    assert!(!e.0.contains("nothing was sent"), "{}", e.0);
    // Back to CA 1, and the round trip works again.
    cli::replace_relay_ca(&dir_a, pinned(&front.origin(), &ca1).trust, &mut &alice)
        .await
        .unwrap();
    let session = cli::Session::open(&dir_a, &mut &alice).await.unwrap();
    session.close().await;

    // A replacement CA that is well-formed PEM, with its own matching SHA-256, but not a
    // certificate TLS can take as a trust anchor: refused before anything is written, and
    // the inbox keeps its record, config.json and CA, and still works.
    let bad = root.join("bad-ca.pem");
    std::fs::write(
        &bad,
        "-----BEGIN CERTIFICATE-----\nMAMCAQE=\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let (_, bad_sha) = read_ca(&std::fs::read(&bad).unwrap()).unwrap();
    let before = (
        std::fs::read(dir_a.join("config.json")).unwrap(),
        std::fs::read(dir_a.join("relay-ca.pem")).unwrap(),
    );
    let mut never = |_: &str| -> std::io::Result<String> { panic!("asked about a bad CA") };
    let e = cli::confirmed_ca(
        &bad,
        Some(&agent_inbox::relay::hex(&bad_sha)),
        cli::Mode::default(),
        &mut never,
    )
    .unwrap_err();
    assert!(e.0.contains("trust anchor"), "{}", e.0);
    assert_eq!(
        before,
        (
            std::fs::read(dir_a.join("config.json")).unwrap(),
            std::fs::read(dir_a.join("relay-ca.pem")).unwrap(),
        )
    );
    assert_eq!(staging_files(&dir_a), Vec::<String>::new());
    let session = cli::Session::open(&dir_a, &mut &alice).await.unwrap();
    session.close().await;

    // A redirect to another origin is not followed.
    let (port, count) = counting();
    let redirecting = Front::start(
        &root,
        "ip",
        "redirect",
        &format!("https://127.0.0.1:{port}/_matrix/client/versions"),
    );
    let transport = HttpTransport::for_relay(&pinned(&redirecting.origin(), &ca1), "").unwrap();
    assert!(transport
        .call(
            agent_inbox::transport::Method::Get,
            "/_matrix/client/versions",
            None
        )
        .await
        .is_err());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(count.load(Ordering::SeqCst), 0);

    // Files at the names an earlier version staged under are the owner's: a replacement
    // neither reads, replaces nor removes them, and leaves no staging file of its own.
    let theirs = [
        dir_a.join("relay-ca.pem.new"),
        dir_a.join("config.json.new"),
    ];
    for (n, path) in theirs.iter().enumerate() {
        std::fs::write(path, format!("synthetic owner's file {n}")).unwrap();
    }
    let found: Vec<_> = theirs.iter().map(|p| as_found(p)).collect();
    for ca in [&ca2, &ca1] {
        cli::replace_relay_ca(&dir_a, pinned(&front.origin(), ca).trust, &mut &alice)
            .await
            .unwrap_or_else(|e| panic!("replace beside the owner's files: {}", e.0));
        assert_eq!(staging_files(&dir_a), Vec::<String>::new());
    }
    let still: Vec<_> = theirs.iter().map(|p| as_found(p)).collect();
    assert_eq!(still, found, "a file at an old staging name was touched");
    passes_its_own_checks(&dir_a, &alice, "beside the owner's files").await;

    // Stopped at each step, as a failure of that step stops it: the refusal says why and
    // what the inbox is left with; no staging file of the run is left; config.json and
    // relay-ca.pem are as that step leaves them; and the inbox opens (before the record
    // changes) or refuses, sending nothing, until the replacement is run again with the
    // new CA. (At the record, the failure made here is before the store is written: the
    // record is unchanged, which the refusal allows for.)
    use cli::ReplaceStep;
    let config_ca1 = std::fs::read(dir_a.join("config.json")).unwrap();
    let pem_ca1 = std::fs::read(dir_a.join("relay-ca.pem")).unwrap();
    for (step, left, config_changed, refused_code) in [
        (ReplaceStep::StageCa, "; nothing was changed", false, None),
        (ReplaceStep::StageConfig, "; nothing was changed", false, None),
        (
            ReplaceStep::Record,
            "may or may not have been changed to this CA",
            false,
            None,
        ),
        (
            ReplaceStep::Config,
            "the store's relay record was changed to this CA; config.json and relay-ca.pem were not replaced",
            false,
            Some("relay-binding-mismatch"),
        ),
        (
            ReplaceStep::Ca,
            "the store's relay record and config.json were changed to this CA; relay-ca.pem was not replaced",
            true,
            Some("relay-ca-refused"),
        ),
    ] {
        let e = cli::replace_relay_ca_failing_at(
            &dir_a,
            pinned(&front.origin(), &ca2).trust,
            &mut &alice,
            step,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{step:?}: the replacement did not stop"));
        assert!(e.0.contains(left), "{step:?}: {}", e.0);
        assert_eq!(staging_files(&dir_a), Vec::<String>::new(), "{step:?}");
        assert_eq!(
            std::fs::read(dir_a.join("config.json")).unwrap() != config_ca1,
            config_changed,
            "{step:?}: config.json"
        );
        assert_eq!(
            std::fs::read(dir_a.join("relay-ca.pem")).unwrap(),
            pem_ca1,
            "{step:?}: relay-ca.pem"
        );
        match refused_code {
            None => passes_its_own_checks(&dir_a, &alice, &format!("{step:?}")).await,
            Some(code) => {
                let e = cli::Session::open(&dir_a, &mut &alice)
                    .await
                    .err()
                    .unwrap_or_else(|| panic!("{step:?}: opened half-replaced"));
                assert!(e.0.contains("nothing was sent"), "{step:?}: {}", e.0);
                assert_eq!(e.2, code, "{step:?}: {}", e.0);
                // The owner's recovery: the replacement again, with the new CA. Then the
                // three agree (the old front's leaf is refused at the TLS layer, not by
                // the binding), and back to CA 1 for the next step.
                cli::replace_relay_ca(&dir_a, pinned(&front.origin(), &ca2).trust, &mut &alice)
                    .await
                    .unwrap_or_else(|e| panic!("{step:?}: replace again: {}", e.0));
                let e = cli::Session::open(&dir_a, &mut &alice)
                    .await
                    .err()
                    .unwrap_or_else(|| panic!("{step:?}: opened with the wrong CA"));
                assert!(!e.0.contains("nothing was sent"), "{step:?}: {}", e.0);
                cli::replace_relay_ca(&dir_a, pinned(&front.origin(), &ca1).trust, &mut &alice)
                    .await
                    .unwrap_or_else(|e| panic!("{step:?}: back to CA 1: {}", e.0));
                passes_its_own_checks(&dir_a, &alice, &format!("{step:?}: back to CA 1")).await;
            }
        }
    }
    let still: Vec<_> = theirs.iter().map(|p| as_found(p)).collect();
    assert_eq!(still, found, "a file at an old staging name was touched");

    // A failure after a staging file was made (while it is written): the file is this
    // run's from the moment it exists. Removed when it stops; and when removing it fails
    // too, named in the refusal, which still says that nothing was changed.
    use cli::ReplaceFault;
    for step in [ReplaceStep::StageCa, ReplaceStep::StageConfig] {
        let fault = ReplaceFault {
            step,
            after_creating: true,
            cleanup_fails: false,
        };
        let e = cli::replace_relay_ca_with_fault(
            &dir_a,
            pinned(&front.origin(), &ca2).trust,
            &mut &alice,
            fault,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{step:?}: the replacement did not stop"));
        assert!(e.0.ends_with("; nothing was changed"), "{step:?}: {}", e.0);
        assert_eq!(staging_files(&dir_a), Vec::<String>::new(), "{step:?}");
        let fault = ReplaceFault {
            cleanup_fails: true,
            ..fault
        };
        let e = cli::replace_relay_ca_with_fault(
            &dir_a,
            pinned(&front.origin(), &ca2).trust,
            &mut &alice,
            fault,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{step:?}: the replacement did not stop"));
        let left = staging_files(&dir_a);
        // The CA's staging file is made first, then the config's (at its own step).
        let expected = if step == ReplaceStep::StageCa { 1 } else { 2 };
        assert_eq!(left.len(), expected, "{step:?}: {left:?}");
        assert!(
            e.0.contains("; nothing was changed; this run's staging file(s) "),
            "{step:?}: {}",
            e.0
        );
        for name in &left {
            assert!(
                e.0.contains(name.as_str()),
                "{step:?}: {name} not named: {}",
                e.0
            );
        }
        assert!(!e.0.contains("was changed to this CA"), "{step:?}: {}", e.0);
        assert_eq!(
            std::fs::read(dir_a.join("config.json")).unwrap(),
            config_ca1
        );
        assert_eq!(std::fs::read(dir_a.join("relay-ca.pem")).unwrap(), pem_ca1);
        passes_its_own_checks(&dir_a, &alice, &format!("{step:?} after creating")).await;
        for name in left {
            std::fs::remove_file(dir_a.join(name)).unwrap();
        }
    }

    // A late stop does not always leave them disagreeing: the same CA again, stopped
    // after the record and after config.json, says what was done and was not, and the
    // inbox still passes its own checks.
    for step in [ReplaceStep::Config, ReplaceStep::Ca] {
        let e = cli::replace_relay_ca_failing_at(
            &dir_a,
            pinned(&front.origin(), &ca1).trust,
            &mut &alice,
            step,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{step:?}: the replacement did not stop"));
        assert!(e.0.contains("changed to this CA"), "{step:?}: {}", e.0);
        assert!(
            e.0.contains("were not replaced") || e.0.contains("was not replaced"),
            "{step:?}: {}",
            e.0
        );
        assert_eq!(staging_files(&dir_a), Vec::<String>::new(), "{step:?}");
        passes_its_own_checks(&dir_a, &alice, &format!("{step:?}, same CA")).await;
    }
}

/// Whether the front that keeps `alive` locked still lives. The lock is that process's
/// own, and the system releases it when that very process ends: no process number is
/// read, compared or trusted.
fn lives(alive: &Path) -> bool {
    let file = std::fs::File::open(alive).expect("the front made no alive file");
    match common::spawn_guard::quietly(|| file.try_lock()) {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(e)) => panic!("the alive file could not be tried: {e}"),
    }
}

/// Waits until the front that keeps `alive` locked has ended, at most `within`; whether
/// it ended.
fn ends_within(alive: &Path, within: Duration) -> bool {
    let end = std::time::Instant::now() + within;
    while lives(alive) {
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// The longest a front started for the two tests below may live. It ends by itself then,
/// whatever else fails: nothing is left running, and nothing ever has to be signalled.
const WATCHED_FRONT_LIFETIME: Duration = Duration::from_secs(60);

/// A synthetic certificate in `root` for a front of its own.
fn a_certificate(root: &Path) {
    std::fs::write(root.join("openssl.cnf"), OPENSSL_CONFIG).unwrap();
    mint_ca(root, "ca1");
    assert!(mint_leaf(
        root,
        "ca1",
        "ip",
        "ip",
        "/CN=synthetic relay",
        "3"
    ));
}

/// A front of its own in `root`, watched through `root/front.alive`: it answers every
/// request with a redirect, so it needs no relay.
fn a_watched_front(root: &Path) -> Front {
    Front::start_watched(
        root,
        "ip",
        "redirect",
        "https://127.0.0.1:9/",
        &root.join("front.alive"),
        WATCHED_FRONT_LIFETIME,
    )
}

/// The TLS front is a process of its test: when the test lets go of it, it is gone.
/// (Every passing run used to leave its fronts running for good.)
#[test]
fn a_front_is_gone_when_its_test_lets_go_of_it() {
    let root = scratch("https-front-let-go");
    a_certificate(&root);
    let front = a_watched_front(&root);
    let alive = root.join("front.alive");
    assert!(lives(&alive), "the front is not running");
    drop(front);
    // Letting go waits for the process: it has ended by now, not a moment later.
    assert!(!lives(&alive), "the front outlived its test");
}

/// The folder with the certificate, for the process that the next test starts and kills.
const FRONT_HOLDER: &str = "AIP_TEST_FRONT_HOLDER";

/// A process a test starts in order to kill it: killed and waited for when this goes,
/// whatever the test did before, so that a failing test leaves it neither running nor
/// unwaited.
struct Killed(std::process::Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A test process that is killed lets go of nothing. Its front ends by itself all the
/// same: it watches its standard input, whose other end only that test process held.
/// The process killed here is this test binary again, running the helper below alone.
#[test]
fn a_front_does_not_outlive_a_test_process_that_is_killed() {
    use std::io::BufRead as _;
    let root = scratch("https-front-killed");
    a_certificate(&root);
    let alive = root.join("front.alive");
    let mut holder = Killed(
        common::spawn_guard::spawn(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "holds_a_front_until_it_is_killed", "--nocapture"])
                .env(FRONT_HOLDER, &root)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null()),
        )
        .unwrap(),
    );
    // The helper says when its front is ready; that is waited for at most a minute.
    let (said, heard) = std::sync::mpsc::channel();
    let output = holder.0.stdout.take().unwrap();
    std::thread::spawn(move || {
        let ready = std::io::BufReader::new(output)
            .lines()
            .map_while(Result::ok)
            .any(|line| line == "front ready");
        let _ = said.send(ready);
    });
    assert_eq!(
        heard.recv_timeout(Duration::from_secs(60)),
        Ok(true),
        "the helper did not start a front"
    );
    assert!(lives(&alive), "the front is not running");
    // Killed outright: nothing in it runs again, no drop and no handler.
    holder.0.kill().unwrap();
    holder.0.wait().unwrap();
    assert!(
        ends_within(&alive, Duration::from_secs(20)),
        "the front outlived the test process that started it (it ends by itself within a minute of its start)"
    );
}

/// Not a test of its own: the process that the test above starts and kills. In any other
/// run it has nothing to do. Started by that test, it starts a front with the certificate
/// the test made, says so, and waits to be killed. If it never is, it ends by itself, as
/// its front does.
#[test]
fn holds_a_front_until_it_is_killed() {
    let Some(root) = std::env::var_os(FRONT_HOLDER) else {
        return;
    };
    let _front = a_watched_front(Path::new(&root));
    println!("front ready");
    std::thread::sleep(WATCHED_FRONT_LIFETIME);
}
