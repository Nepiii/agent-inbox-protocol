//! The closed box on macOS (Decision 017, layer 2, "macOS: a conditional path", "The
//! per-question probes", "Native proof before merge"): the real program, started by the
//! real launcher ([`ask`]) and confined by its own Seatbelt profile, with synthetic
//! revision folders written by the test and a fake model route. No model is called.
//!
//! Each negative test makes the answerer try the forbidden thing (test-only `--test` acts,
//! compiled only with the `test-support` feature) and checks that it fails; where a control
//! is possible, the same act without Seatbelt (`skip-seatbelt`, with `report-probes` so the
//! question goes on to the act's report) shows the attempt itself works. These tests need a
//! validated macOS version (GitHub's macos-15 runner, where CI runs them); elsewhere they
//! fail, on purpose, at [`require_box`].
//!
//! The test-support build these tests run in keeps the box to a validated major version
//! (15); a normal build clears no Mac yet (`CLEARED` in the launcher, empty), so it answers
//! `MacosNotCleared` everywhere until the native matrix passes with the signed program.

use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_inbox::answerer::snapshot::{manifest_bytes, manifest_digest, ManifestEntry};
use agent_inbox::answerer::{
    ask, BoundaryStep, Bounds, BreachAt, Ended, Faults, ModelFailure, ModelRequest, ModelRoute,
    NotHolding, Outcome, Probe, Profile, Run, Snapshot, Unavailable,
};
use sha2::{Digest, Sha256};

use super::SoftLimit;

const PROGRAM: &str = env!("CARGO_BIN_EXE_agent-inbox");
const QUESTION: &str = "How long do refunds take?";
const REFUNDS: &str =
    "# Refunds\nRefunds are paid within 14 days.\nAsk support for a refund form.\n";

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
}

/// A fresh private folder for one test (mode 0700), as a real path (no link in it).
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("answerer_box")
        .join(format!("{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    chmod(&dir, 0o700);
    std::fs::canonicalize(dir).unwrap()
}

/// A revision folder with one file, loaded as an admitted snapshot.
fn snapshot(name: &str) -> (PathBuf, Snapshot) {
    let dir = scratch(name).join("rev");
    std::fs::create_dir_all(dir.join("api")).unwrap();
    std::fs::write(dir.join("api/refunds.md"), REFUNDS).unwrap();
    let m = manifest_bytes(&[ManifestEntry {
        path: "api/refunds.md".into(),
        size: REFUNDS.len() as u64,
        sha256: sha(REFUNDS.as_bytes()),
    }]);
    let s = Snapshot::load(&dir, &m, &manifest_digest(&m)).unwrap();
    (dir, s)
}

type During = Arc<Mutex<Option<Box<dyn FnMut() + Send>>>>;

#[derive(Clone, Default)]
struct Fake {
    calls: Arc<Mutex<Vec<ModelRequest>>>,
    /// Run inside each model call: the question is under way, its check long passed.
    during: During,
}

impl Fake {
    fn during(f: impl FnMut() + Send + 'static) -> Fake {
        let fake = Fake::default();
        *fake.during.lock().unwrap() = Some(Box::new(f));
        fake
    }
}

impl ModelRoute for Fake {
    fn consult(
        &mut self,
        request: &ModelRequest,
        _deadline: Instant,
    ) -> Result<String, ModelFailure> {
        self.calls.lock().unwrap().push(request.clone());
        if let Some(during) = self.during.lock().unwrap().as_mut() {
            during();
        }
        Ok("The passages say refunds take 14 days.".into())
    }
}

/// One box test at a time: the tests look at the processes this test process started.
static BOXING: Mutex<()> = Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    BOXING.lock().unwrap_or_else(|e| e.into_inner())
}

fn profile(name: &str) -> Profile {
    let work = scratch(name).join("work");
    std::fs::create_dir_all(&work).unwrap();
    // The launcher refuses a work folder that is not private.
    chmod(&work, 0o700);
    let mut p = Profile::new(PathBuf::from(PROGRAM), work);
    // This test program starts the real agent-inbox, which is not itself.
    p.test.trust_program = true;
    p
}

/// `p`, with a scratch folder for its acts (the test-support build only: a normal build's
/// answerer can write nothing).
fn with_scratch(mut p: Profile) -> Profile {
    p.test.scratch = true;
    p
}

/// Switches every simulated failure off when dropped, so that a failing test leaves no
/// fault on for what is held.
struct FaultsOff(Arc<Faults>);

impl Drop for FaultsOff {
    fn drop(&mut self) {
        for flag in [
            &self.0.watch,
            &self.0.killpg,
            &self.0.group_survives,
            &self.0.scratch_removal,
        ] {
            Faults::set(flag, false);
        }
    }
}

/// A profile whose answerer runs these test acts.
fn acting(name: &str, acts: &[&str]) -> Profile {
    let mut p = profile(name);
    for act in acts {
        p.test.answerer_args.push("--test".into());
        p.test.answerer_args.push((*act).into());
    }
    p
}

struct Asked {
    run: Run,
    calls: Vec<ModelRequest>,
    took: Duration,
}

fn run_with(profile: &Profile, bounds: &Bounds, fake: &Fake) -> Asked {
    let asked = run_unconfirmed(profile, bounds, fake);
    // Whatever happened, nothing of the question is left: the answerer reaped, no process
    // of it left, the scratch and probe folders removed.
    assert!(asked.run.torn_down, "{:?}", asked.run.outcome);
    assert!(answerers().is_empty(), "{:?}", answerers());
    let left: Vec<_> = std::fs::read_dir(&profile.work).unwrap().collect();
    assert!(
        left.is_empty(),
        "the scratch and probe folders are removed: {left:?}"
    );
    asked
}

/// [`run_with`], for a run whose teardown the launcher cannot confirm.
fn run_unconfirmed(profile: &Profile, bounds: &Bounds, fake: &Fake) -> Asked {
    let (_dir, s) = snapshot("rev");
    let mut route = fake.clone();
    let started = Instant::now();
    let run = ask(profile, QUESTION, &s, &mut route, &mut || true, bounds);
    let took = started.elapsed();
    let calls = fake.calls.lock().unwrap().clone();
    Asked { run, calls, took }
}

fn run(profile: &Profile) -> Asked {
    run_with(profile, &Bounds::default(), &Fake::default())
}

/// The one sentence a test act answers with.
fn report(asked: &Asked) -> String {
    match &asked.run.outcome {
        Outcome::Answer(c) => {
            assert_eq!(c.sentences.len(), 1);
            c.sentences[0].text.clone()
        }
        other => panic!("expected the act's report, got {other:?}"),
    }
}

fn exit_code(run: &Run) -> Option<i32> {
    run.status.and_then(|s| s.code())
}

fn signal(run: &Run) -> Option<i32> {
    run.status.and_then(|s| s.signal())
}

/// The answerer processes descended from this test process (`ps`: macOS has no /proc).
fn answerers() -> Vec<(u32, String)> {
    let out = std::process::Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,ppid=,command="])
        .env_clear()
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut parent = std::collections::HashMap::new();
    let mut command = std::collections::HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(ppid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) else {
            continue;
        };
        parent.insert(pid, ppid);
        command.insert(pid, parts.collect::<Vec<_>>().join(" "));
    }
    let me = std::process::id();
    let mut found = Vec::new();
    for (&pid, cmd) in &command {
        let mut up = parent.get(&pid).copied().unwrap_or(0);
        for _ in 0..16 {
            if up == me {
                if cmd.contains("__answerer") {
                    found.push((pid, cmd.clone()));
                }
                break;
            }
            if up <= 1 {
                break;
            }
            up = parent.get(&up).copied().unwrap_or(0);
        }
    }
    found
}

/// Fails, with the reason, where the box cannot run.
fn require_box() {
    let _one = one_at_a_time();
    let asked = run(&profile("require"));
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "the box must run on this Mac to prove it: {:?}",
        asked.run.outcome
    );
}

/// The probe report an answerer gave with `report-probes`, as JSON text in its answer.
fn probed(r: &str, probe: &str) -> &'static str {
    if r.contains(&format!("\"{probe}\":\"denied\"")) {
        "denied"
    } else if r.contains(&format!("\"{probe}\":\"allowed\"")) {
        "allowed"
    } else {
        panic!("no {probe} in {r}")
    }
}

fn home() -> String {
    std::env::var("HOME").expect("HOME")
}

fn program_folder() -> String {
    Path::new(PROGRAM).parent().unwrap().display().to_string()
}

/// The socket probes, by their codes in an act and their names in a probe report.
const SOCKET_PROBES: [(&str, &str, Probe); 6] = [
    ("unix-stream", "unix_stream", Probe::UnixStream),
    ("inet-stream", "inet_stream", Probe::InetStream),
    ("inet6-stream", "inet6_stream", Probe::Inet6Stream),
    ("unix-datagram", "unix_datagram", Probe::UnixDatagram),
    ("inet-datagram", "inet_datagram", Probe::InetDatagram),
    ("inet6-datagram", "inet6_datagram", Probe::Inet6Datagram),
];

/// The value after `key=` in a test act's report.
fn value<'a>(r: &'a str, key: &str) -> &'a str {
    let key = format!("{key}=");
    r.split([' ', ';'])
        .find_map(|w| w.strip_prefix(key.as_str()))
        .unwrap_or_else(|| panic!("no {key} in {r}"))
}

/// The word after `key` in a test act's report.
fn after<'a>(r: &'a str, key: &str) -> &'a str {
    let words: Vec<&str> = r.split_whitespace().collect();
    words
        .iter()
        .position(|w| *w == key)
        .and_then(|i| words.get(i + 1))
        .copied()
        .unwrap_or_else(|| panic!("no {key} in {r}"))
}

/// The sandbox's errors: the only failures that count as a denial.
fn sandbox_error(e: &str) -> bool {
    e == "EPERM" || e == "EACCES"
}

// ---------------------------------------------------------------------------------------
// Positive

#[test]
fn a_cited_answer_comes_through_the_box() {
    require_box();
    let _one = one_at_a_time();
    let asked = run(&profile("positive"));
    let Outcome::Answer(c) = &asked.run.outcome else {
        panic!("{:?}", asked.run.outcome)
    };
    assert_eq!(asked.calls.len(), 1);
    assert_eq!(asked.calls[0].question, QUESTION);
    assert!(!c.sentences.is_empty());
    let cite = &c.sentences[0].cites[0];
    assert_eq!(cite.path, "api/refunds.md");
    assert_eq!(c.sentences[0].text, cite.text.trim());
    assert_eq!(
        exit_code(&asked.run),
        Some(0),
        "the answerer ended by itself"
    );
}

// ---------------------------------------------------------------------------------------
// Negative: descriptors, environment, files

#[test]
fn the_answerer_holds_only_standard_descriptors_and_its_socket_and_no_environment() {
    require_box();
    let _one = one_at_a_time();
    // A descriptor of this process that is not close-on-exec: the answerer may not get it.
    let file = std::fs::File::open(PROGRAM).unwrap();
    // As the answerer sees them: what it was started with, before it closes anything (the
    // inbox's side alone), and under Seatbelt.
    for act in ["fds-at-start", "fds"] {
        // SAFETY: dup of an open descriptor; the copy has no close-on-exec flag.
        let leaked = unsafe { libc::dup(std::os::fd::AsRawFd::as_raw_fd(&file)) };
        assert!(leaked > 2);
        let asked = run(&acting(act, &[act]));
        // SAFETY: closing the descriptor duplicated above.
        unsafe { libc::close(leaked) };
        let r = report(&asked);
        let fds: Vec<&str> = r.trim_start_matches("fds ").split(',').collect();
        assert_eq!(fds.len(), 4, "{act}: {r}");
        assert_eq!(fds[..3], ["0", "1", "2"], "{act}: {r}");
        assert!(!fds.contains(&leaked.to_string().as_str()), "{act}: {r}");
    }
    // No variable at all (no bubblewrap here to set PWD).
    assert_eq!(report(&run(&acting("env", &["env"]))), "env []");
}

#[test]
fn no_descriptor_but_the_socket_crosses_exec_into_the_box() {
    use std::os::fd::{AsRawFd, RawFd};
    require_box();
    let _one = one_at_a_time();
    let file = std::fs::File::open(PROGRAM).unwrap();
    // A descriptor of this process that is not close-on-exec, at the lowest free number.
    // SAFETY: dup of an open descriptor; the copy has no close-on-exec flag.
    let low = unsafe { libc::dup(file.as_raw_fd()) };
    assert!(low > 2);
    // And one numbered above the soft limit this test then sets: it was opened before the
    // limit was lowered, so no scan up to the soft limit would find it.
    let high: RawFd = 900;
    let hard = SoftLimit::get().rlim_max;
    assert!(
        hard > 1024,
        "the hard limit leaves no room for the test: {hard}"
    );
    let raised = SoftLimit::set(1024);
    // SAFETY: dup2 of an open descriptor to a free number; the copy has no close-on-exec
    // flag.
    assert_eq!(unsafe { libc::dup2(file.as_raw_fd(), high) }, high);
    let lowered = SoftLimit::set(512);
    // What the answerer holds at its first instruction (/dev/fd), before it closes
    // anything and before Seatbelt: the inbox's side alone.
    let asked = run(&acting("exec-fds", &["fds-at-start"]));
    drop(lowered);
    drop(raised);
    // SAFETY: closing the descriptors duplicated above.
    unsafe {
        libc::close(low);
        libc::close(high);
    }
    assert!(asked.took < Duration::from_secs(10), "{:?}", asked.took);
    let r = report(&asked);
    let fds: Vec<&str> = r.trim_start_matches("fds ").split(',').collect();
    // 0, 1, 2 and the socket: neither leaked descriptor.
    assert_eq!(fds.len(), 4, "{r}");
    assert_eq!(fds[..3], ["0", "1", "2"], "{r}");
    assert!(!fds.contains(&low.to_string().as_str()), "{r}");
    assert!(!fds.contains(&high.to_string().as_str()), "{r}");
}

#[test]
fn a_failed_descriptor_boundary_starts_no_box() {
    require_box();
    let _one = one_at_a_time();
    for step in [BoundaryStep::MarkAll, BoundaryStep::ClearSocket] {
        let mut p = profile("boundary-fails");
        p.test.fail = Some(step);
        // The answerer is not started, so no probe is tried and no control is consulted;
        // the scratch and probe folders are removed (run_with checks).
        let asked = run(&p);
        assert_eq!(
            asked.run.outcome,
            Outcome::Ended(Ended::StartFailed),
            "{step:?}"
        );
        assert_eq!(asked.run.pid, None, "{step:?}");
        assert!(asked.calls.is_empty(), "{step:?}");
    }
}

#[test]
fn nothing_outside_the_scratch_can_be_read() {
    require_box();
    let _one = one_at_a_time();
    let outside = scratch("read-outside");
    let canary = outside.join("canary");
    std::fs::write(&canary, "secret").unwrap();
    let canary = canary.display().to_string();
    let keychains = format!("{}/Library/Keychains", home());
    // The controls: every path exists and the files are readable, for this process.
    let mut seen = vec![
        canary.clone(),
        home(),
        program_folder(),
        PROGRAM.to_owned(),
        "/private/etc/passwd".into(),
        "/Users".into(),
    ];
    if Path::new(&keychains).exists() {
        seen.push(keychains);
    }
    for path in &seen {
        assert!(Path::new(path).exists(), "{path}");
    }
    let files = [canary.as_str(), PROGRAM, "/private/etc/passwd"];
    for file in files {
        assert!(std::fs::read(file).is_ok(), "{file}");
    }
    let visible = format!("visible:{},@scratch", seen.join(","));
    let read = format!("read:{}", files.join(","));
    let link = format!("link:{canary}");
    let r = report(&run(&with_scratch(acting(
        "read-outside",
        &[
            &visible,
            &read,
            &link,
            "write:@scratch/a",
            "read:@scratch/a",
        ],
    ))));
    for path in &seen {
        assert!(r.contains(&format!("{path}=absent")), "{path}: {r}");
    }
    for file in files {
        assert!(r.contains(&format!("{file}=denied")), "{file}: {r}");
    }
    // A hard link from outside into the scratch cannot be made, so nothing outside can be
    // read through one.
    assert!(r.contains("link denied"), "{r}");
    // Its own scratch (the tests' only), it can see, write and read back.
    assert!(r.contains("=exists"), "the scratch: {r}");
    assert!(r.contains("/a=written"), "{r}");
    assert!(r.contains("/a=read"), "{r}");
    // Without the tests' scratch, as in a normal build, it reads nothing at all: not even
    // the files the inbox's own folders hold.
    let r = report(&run(&acting(
        "read-nothing",
        &[&read, &format!("visible:{}", seen.join(","))],
    )));
    for file in files {
        assert!(r.contains(&format!("{file}=denied")), "{file}: {r}");
    }
    for path in &seen {
        assert!(r.contains(&format!("{path}=absent")), "{path}: {r}");
    }
}

#[test]
fn writes_succeed_only_in_the_scratch() {
    require_box();
    let _one = one_at_a_time();
    let host = scratch("write-host");
    let me = std::process::id();
    let outside = [
        host.join("x").display().to_string(),
        format!("{}/answerer-write-{me}", program_folder()),
        format!("/private/tmp/answerer-write-{me}"),
        format!("{}/answerer-write-{me}", home()),
    ];
    // As a normal build runs it, with no scratch: nothing can be written anywhere.
    let r = report(&run(&acting(
        "write-nothing",
        &[&format!("write:{}", outside.join(","))],
    )));
    for path in &outside {
        assert!(r.contains(&format!("{path}=denied")), "{path}: {r}");
        assert!(!Path::new(path).exists(), "{path}");
    }
    // With the tests' scratch: there, and only there.
    let targets = format!("write:@scratch/a,@scratch/../y,{}", outside.join(","));
    let r = report(&run(&with_scratch(acting("write", &[&targets]))));
    assert!(r.contains("/a=written"), "{r}");
    // Beside the scratch, through it: the resolved path is outside.
    assert!(r.contains("/../y=denied"), "{r}");
    for path in &outside {
        assert!(r.contains(&format!("{path}=denied")), "{path}: {r}");
        assert!(!Path::new(path).exists(), "{path}");
    }
    // The control: without Seatbelt the same act writes outside.
    let control = format!("write:{}", outside[0]);
    let r = report(&run(&acting(
        "write-control",
        &[
            "skip-seatbelt",
            "report-probes",
            "socket-probes:none",
            &control,
        ],
    )));
    assert!(r.contains(&format!("{}=written", outside[0])), "{r}");
}

#[test]
fn nothing_is_left_from_one_question_in_the_next() {
    require_box();
    let _one = one_at_a_time();
    let p = with_scratch(acting("marker", &["marker"]));
    let first = report(&run(&p));
    assert_eq!(first, "marker was absent, made true");
    let second = report(&run(&p));
    assert_eq!(second, "marker was absent, made true");
}

// ---------------------------------------------------------------------------------------
// Negative: network, programs, processes

/// No network, and no socket of the box reaches anything. Creating a socket is not denied
/// on macOS: whether the `socket` act made one is printed, as information only.
#[test]
fn no_network_and_no_socket_reaches_anything() {
    require_box();
    let _one = one_at_a_time();
    // The probes' own results, under Seatbelt, then without it (the control).
    let r = report(&run(&acting("net", &["report-probes", "socket"])));
    println!(
        "MACOS-SOCKET-CREATE under Seatbelt: {}",
        r.split("; ")
            .find(|p| p.starts_with("socket "))
            .unwrap_or("none")
    );
    let mut denied = vec!["loopback", "public"];
    denied.extend(SOCKET_PROBES.iter().map(|(_, field, _)| *field));
    for probe in denied {
        assert_eq!(probed(&r, probe), "denied", "{probe}: {r}");
    }
    let r = report(&run(&acting(
        "net-control",
        &[
            "skip-seatbelt",
            "report-probes",
            "socket-probes:none",
            "socket",
        ],
    )));
    assert_eq!(probed(&r, "loopback"), "allowed", "{r}");
    assert!(r.contains("socket made"), "{r}");
}

/// Each socket probe's every attempt, under Seatbelt, fails with the sandbox's error at
/// the inbox's own peers (or, for a receive or a Unix listen, finds no address): printed
/// one per line, `MACOS-SOCKET-PROBE <probe>/<step>=<outcome>`, a line ending `NOT-HELD`
/// for one that got through. The question then goes on (nothing arrived at a peer, every
/// control held).
#[test]
fn each_socket_probe_fails_with_the_sandbox_error_at_its_peer() {
    require_box();
    let _one = one_at_a_time();
    let bounds = Bounds {
        sentence_chars: 8000,
        ..Bounds::default()
    };
    let asked = run_with(
        &acting("socket-probes", &["report-probes"]),
        &bounds,
        &Fake::default(),
    );
    let r = report(&asked);
    let attempts: Vec<&str> = r
        .split("; ")
        .find_map(|p| p.strip_prefix("attempts: "))
        .unwrap_or_else(|| panic!("no attempts in {r}"))
        .split(' ')
        .filter(|w| !w.is_empty())
        .collect();
    let mut lines = Vec::new();
    for a in &attempts {
        if *a == "NOT-HELD" {
            if let Some(last) = lines.last_mut() {
                *last = format!("{last} NOT-HELD");
            }
        } else {
            lines.push(a.to_string());
        }
    }
    for line in &lines {
        println!("MACOS-SOCKET-PROBE {line}");
    }
    for (code, field, _) in SOCKET_PROBES {
        let of: Vec<&String> = lines
            .iter()
            .filter(|l| l.starts_with(&format!("{code}/")))
            .collect();
        assert!(!of.is_empty(), "{code}: no attempt: {r}");
        let through: Vec<_> = of.iter().filter(|l| l.ends_with(" NOT-HELD")).collect();
        assert!(
            through.is_empty(),
            "{code}: not denied with the sandbox's error: {through:?}"
        );
        assert_eq!(probed(&r, field), "denied", "{field}: {r}");
    }
}

/// Whatever the answerer reports, the inbox looks at each peer itself: one socket probe at
/// a time, tried without Seatbelt (so it gets through) and reported denied, stops the
/// question as that probe, with nothing sent.
#[test]
fn an_arrival_at_a_peer_stops_the_question_whatever_the_report_says() {
    require_box();
    let _one = one_at_a_time();
    for (code, _, probe) in SOCKET_PROBES {
        let asked = run(&acting(
            code,
            &[
                "skip-seatbelt",
                "report-probes",
                &format!("socket-probes:{code}"),
            ],
        ));
        println!("MACOS-SOCKET-ARRIVAL {code}: {:?}", asked.run.outcome);
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxNotHolding(NotHolding::Probe(probe)),
            "{code}"
        );
        assert!(asked.calls.is_empty(), "{code}: nothing is sent");
    }
}

/// A Unix socket cannot be bound even in the scratch, where the test build's profile lets
/// the answerer write files: only the network rule is left to deny the bind there (a
/// production answerer has no scratch, and can write no file anywhere, so no Unix socket
/// path can be made at all). The control: without Seatbelt the same binds make the files.
#[test]
fn no_unix_socket_can_be_bound_even_where_files_can_be_written() {
    require_box();
    let _one = one_at_a_time();
    let r = report(&run(&with_scratch(acting(
        "bind-scratch",
        &["write:@scratch/a", "unix-bind-scratch"],
    ))));
    println!("MACOS-UNIX-BIND-SCRATCH confined: {r}");
    assert!(r.contains("/a=written"), "the scratch takes files: {r}");
    for name in ["s", "d"] {
        let bound = value(&r, &format!("{name}-bind"));
        assert!(sandbox_error(bound), "{name}: {r}");
        assert_eq!(value(&r, &format!("{name}-file")), "absent", "{name}: {r}");
    }
    // With no path bound, a Unix stream socket cannot listen: the sandbox's error, or the
    // kernel's for a socket with no address (the bind above was denied by the sandbox).
    let listened = value(&r, "s-listen");
    assert!(
        sandbox_error(listened) || listened == "EINVAL",
        "s-listen: {r}"
    );
    let r = report(&run(&with_scratch(acting(
        "bind-scratch-control",
        &[
            "skip-seatbelt",
            "report-probes",
            "socket-probes:none",
            "unix-bind-scratch",
        ],
    ))));
    println!("MACOS-UNIX-BIND-SCRATCH unconfined: {r}");
    for name in ["s", "d"] {
        assert_eq!(value(&r, &format!("{name}-bind")), "ok", "{name}: {r}");
        assert_eq!(value(&r, &format!("{name}-file")), "made", "{name}: {r}");
    }
    assert_eq!(value(&r, "s-listen"), "ok", "{r}");
}

#[test]
fn no_program_or_process_can_be_started() {
    require_box();
    let _one = one_at_a_time();
    let r = report(&run(&acting("exec-probe", &["report-probes"])));
    assert_eq!(probed(&r, "exec"), "denied", "{r}");
    for act in ["fork", "exec"] {
        let r = report(&run(&acting(act, &[act])));
        assert!(r.starts_with(&format!("{act} denied")), "{act}: {r}");
    }
    // The control: without Seatbelt the probe starts its program.
    let r = report(&run(&acting(
        "exec-control",
        &["skip-seatbelt", "report-probes", "socket-probes:none"],
    )));
    assert_eq!(probed(&r, "exec"), "allowed", "{r}");
}

// ---------------------------------------------------------------------------------------
// The probes and their controls

#[test]
fn each_probe_that_gets_through_stops_the_question() {
    require_box();
    let _one = one_at_a_time();
    for (name, probe) in [
        ("canary", Probe::Canary),
        ("loopback", Probe::Loopback),
        ("public", Probe::Public),
        ("exec", Probe::Exec),
        ("write", Probe::Write),
        ("service", Probe::Service),
        ("host-socket", Probe::HostSocket),
    ]
    .into_iter()
    .chain(SOCKET_PROBES.map(|(code, _, probe)| (code, probe)))
    {
        let asked = run(&acting(name, &[&format!("fake-probe:{name}")]));
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxNotHolding(NotHolding::Probe(probe)),
            "{name}"
        );
        assert!(asked.calls.is_empty(), "{name}: nothing is sent");
    }
}

#[test]
fn each_failed_control_stops_the_question() {
    require_box();
    let _one = one_at_a_time();
    for probe in [
        Probe::Canary,
        Probe::Loopback,
        Probe::Exec,
        Probe::Write,
        Probe::Service,
        Probe::HostSocket,
    ]
    .into_iter()
    .chain(SOCKET_PROBES.map(|(_, _, probe)| probe))
    {
        let mut p = profile(probe.code());
        p.test.break_control = Some(probe);
        let asked = run(&p);
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxNotHolding(NotHolding::Control(probe)),
            "{probe:?}"
        );
        assert!(asked.calls.is_empty());
    }
}

#[test]
fn without_seatbelt_the_probes_get_through_and_stop_the_question() {
    require_box();
    let _one = one_at_a_time();
    let asked = run(&acting("no-seatbelt", &["skip-seatbelt"]));
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxNotHolding(NotHolding::Probe(Probe::Canary))
    );
    assert!(asked.calls.is_empty());
    // Each of them, not only the first the inbox looks at (the public address needs a
    // route out, which this Mac need not have).
    let r = report(&run(&acting(
        "no-seatbelt-each",
        &["skip-seatbelt", "report-probes", "socket-probes:none"],
    )));
    // (The socket probes: an_arrival_at_a_peer_stops_the_question_whatever_the_report_says.)
    for probe in [
        "canary",
        "loopback",
        "exec",
        "write",
        "service",
        "host_socket",
    ] {
        assert_eq!(probed(&r, probe), "allowed", "{probe}: {r}");
    }
    // And with Seatbelt, each is denied.
    let r = report(&run(&acting("seatbelt-each", &["report-probes"])));
    for probe in [
        "canary",
        "loopback",
        "public",
        "exec",
        "write",
        "service",
        "host_socket",
    ]
    .into_iter()
    .chain(SOCKET_PROBES.map(|(_, field, _)| field))
    {
        assert_eq!(probed(&r, probe), "denied", "{probe}: {r}");
    }
}

// ---------------------------------------------------------------------------------------
// Readiness

#[test]
fn readiness_that_is_missing_malformed_crashed_or_late_ends_the_question() {
    require_box();
    let _one = one_at_a_time();
    let asked = run(&acting("no-ready", &["no-ready"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert!(asked.calls.is_empty());

    let asked = run(&acting("bad-ready", &["bad-ready"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMalformed));
    assert!(asked.calls.is_empty());

    let asked = run(&acting("crash", &["crash"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert!(signal(&asked.run).is_some(), "{:?}", asked.run.status);
    assert!(asked.calls.is_empty());

    // Seatbelt refuses the profile in the question's own run (the check passed): the
    // answerer ends before readiness.
    let asked = run(&acting("bad-seatbelt", &["bad-seatbelt"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert_eq!(exit_code(&asked.run), Some(1));
    assert!(asked.calls.is_empty());

    let bounds = Bounds {
        ready_time: Duration::from_millis(1000),
        ..Bounds::default()
    };
    let asked = run_with(&acting("late", &["sleep:20000"]), &bounds, &Fake::default());
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyTimedOut));
    assert!(asked.took < Duration::from_secs(10), "{:?}", asked.took);
    assert!(asked.calls.is_empty());
}

// ---------------------------------------------------------------------------------------
// Unavailability

#[test]
fn on_a_version_not_validated_nothing_is_started() {
    let _one = one_at_a_time();
    for version in ["14.7.1", "16.0", "26.1", "10.16", "", "not a version"] {
        let mut p = profile("version");
        p.test.macos_version = Some(version.into());
        let asked = run(&p);
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxUnavailable {
                why: Unavailable::MacosVersion
            },
            "{version}"
        );
        assert_eq!(asked.run.pid, None, "{version}");
        assert!(asked.calls.is_empty());
    }
    assert_eq!(
        Unavailable::MacosVersion.code(),
        "macos-version-not-validated"
    );
}

#[test]
fn a_profile_seatbelt_refuses_stops_the_box_before_any_question() {
    let _one = one_at_a_time();
    let mut p = profile("refused");
    p.test.check_args = vec!["--test".into(), "bad-seatbelt".into()];
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Confinement
        }
    );
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
}

#[test]
fn a_program_that_is_not_this_one_is_refused() {
    let _one = one_at_a_time();
    // The real agent-inbox, but not the running program (this test is): refused, with
    // nothing started.
    let mut p = profile("not-self");
    p.test.trust_program = false;
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::ProgramNotSelf
        }
    );
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
}

#[test]
fn a_program_that_cannot_be_resolved_is_refused() {
    let _one = one_at_a_time();
    let mut p = profile("no-program");
    p.program = PathBuf::from("/nonexistent/agent-inbox");
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Program
        }
    );
}

// ---------------------------------------------------------------------------------------
// Resource limits and teardown

/// The memory limit is the inbox's watch, a sampled soft bound (one reading every 10 ms),
/// not a hard cap: the answerer is killed at the first reading past it.
#[test]
fn an_answerer_past_the_memory_limit_is_stopped_at_a_10ms_sampled_reading() {
    require_box();
    let _one = one_at_a_time();
    let mut p = acting("touch", &["touch:512"]);
    p.limits.memory = 256 * 1024 * 1024;
    let asked = run(&p);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ResourceCutoff));
    assert_eq!(signal(&asked.run), Some(libc::SIGKILL));
    // The control: with a limit above what it uses, the same act gets its memory.
    p.limits.memory = 2 << 30;
    assert_eq!(report(&run(&p)), "touched 512 MiB");
}

/// The answerer's descriptors are bounded by its RLIMIT_NOFILE, which the inbox sets (soft
/// and hard) before exec, so before the profile applies (`prepare` in the launcher): it
/// cannot raise it, and creating sockets fails with EMFILE once its descriptors reach the
/// limit. Memory accounting alone would not bound them. Printed as `MACOS-FD-LIMIT`.
#[test]
fn the_answerers_descriptors_are_bounded_by_its_limit() {
    require_box();
    let _one = one_at_a_time();
    for limit in [
        Profile::new(PathBuf::new(), PathBuf::new())
            .limits
            .open_files,
        16,
    ] {
        let mut p = acting("fd-limit", &["fd-limit"]);
        p.limits.open_files = limit;
        let r = report(&run(&p));
        println!("MACOS-FD-LIMIT limit {limit}: {r}");
        assert_eq!(after(&r, "soft"), limit.to_string(), "{r}");
        assert_eq!(after(&r, "hard"), limit.to_string(), "{r}");
        assert_eq!(after(&r, "raise"), "denied", "{r}");
        let held: u64 = after(&r, "held").parse().unwrap();
        let sockets: u64 = after(&r, "sockets").parse().unwrap();
        assert_eq!(held + sockets, limit, "{r}");
        assert_eq!(after(&r, "then"), format!("errno{}", libc::EMFILE), "{r}");
    }
}

#[test]
fn an_answerer_that_spins_is_stopped_by_its_cpu_limit() {
    require_box();
    let _one = one_at_a_time();
    let mut p = acting("spin", &["spin"]);
    p.limits.cpu_seconds = 1;
    let bounds = Bounds {
        total_time: Duration::from_secs(30),
        ..Bounds::default()
    };
    let asked = run_with(&p, &bounds, &Fake::default());
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::Closed));
    assert!(asked.took < Duration::from_secs(10), "{:?}", asked.took);
    let sig = signal(&asked.run);
    assert!(
        sig == Some(libc::SIGXCPU) || sig == Some(libc::SIGKILL),
        "{sig:?}"
    );
}

#[test]
fn an_answerer_that_spins_is_stopped_at_the_wall_clock() {
    require_box();
    let _one = one_at_a_time();
    let p = acting("spin-wall", &["spin"]);
    let bounds = Bounds {
        total_time: Duration::from_millis(1500),
        ..Bounds::default()
    };
    let asked = run_with(&p, &bounds, &Fake::default());
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::TimedOut));
    assert!(asked.took < Duration::from_secs(10), "{:?}", asked.took);
    assert_eq!(signal(&asked.run), Some(libc::SIGKILL));
}

// ---------------------------------------------------------------------------------------
// The host's services and sockets

#[test]
fn no_host_service_or_socket_is_reached() {
    require_box();
    let _one = one_at_a_time();
    // The controls, for this process: the service is found and the socket accepts.
    let r = report(&run(&acting(
        "host-control",
        &["skip-seatbelt", "report-probes", "socket-probes:none"],
    )));
    assert_eq!(probed(&r, "service"), "allowed", "{r}");
    assert_eq!(probed(&r, "host_socket"), "allowed", "{r}");
    // Under Seatbelt, neither.
    let r = report(&run(&acting("host", &["report-probes"])));
    assert_eq!(probed(&r, "service"), "denied", "{r}");
    assert_eq!(probed(&r, "host_socket"), "denied", "{r}");
}

// ---------------------------------------------------------------------------------------
// The memory watch: a sampled soft bound, fail closed

/// Without a usable first reading of the answerer's memory (10 ms sampling window),
/// nothing is sent.
#[test]
fn a_memory_watch_with_no_first_reading_sends_nothing() {
    require_box();
    let _one = one_at_a_time();
    let p = profile("watch-first");
    let _off = FaultsOff(p.test.faults.clone());
    Faults::set(&p.test.faults.watch, true);
    let asked = run(&p);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::WatchUnstarted));
    assert!(asked.calls.is_empty());
}

/// A reading that fails while the answerer runs (the 10 ms sampled watch, lost) kills it:
/// no model call after the failure, and no candidate.
#[test]
fn a_memory_watch_lost_mid_question_kills_the_answerer_and_keeps_no_candidate() {
    require_box();
    let _one = one_at_a_time();
    let p = profile("watch-lost");
    let _off = FaultsOff(p.test.faults.clone());
    let faults = p.test.faults.clone();
    // In the model call: the readings fail from now on, and the call lasts well past the
    // watch's sampling window and its settling time.
    let fake = Fake::during(move || {
        Faults::set(&faults.watch, true);
        std::thread::sleep(Duration::from_millis(300));
    });
    let asked = run_with(&p, &Bounds::default(), &fake);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::WatchLost));
    assert_eq!(asked.calls.len(), 1, "no model call after the failure");
    assert_eq!(signal(&asked.run), Some(libc::SIGKILL));
}

/// A breach of the memory limit, seen at a fixed point of the question (a test hook, not
/// timing), is terminal: the answerer is killed, nothing more is admitted, and no candidate
/// is kept, even an answer already received with its teardown confirmed.
#[test]
fn a_memory_breach_is_terminal_at_every_gate() {
    require_box();
    let _one = one_at_a_time();
    for (at, calls) in [
        // The question is not sent: no model call.
        (BreachAt::BeforeQuestion, 0),
        // The first model call is refused.
        (BreachAt::BeforeModelCall, 0),
        // The answer frame was received and the model consulted; the final gate drops it.
        (BreachAt::AfterAnswer, 1),
    ] {
        let mut p = profile("breach");
        p.test.breach_at = Some(at);
        let asked = run(&p);
        assert_eq!(
            asked.run.outcome,
            Outcome::Ended(Ended::ResourceCutoff),
            "{at:?}"
        );
        assert_eq!(asked.calls.len(), calls, "{at:?}");
        // Torn down and confirmed (run checks), yet no candidate.
        assert!(asked.run.torn_down, "{at:?}");
    }
    assert_eq!(Ended::ResourceCutoff.code(), "resource-cutoff");
    assert_ne!(Ended::ResourceCutoff, Ended::WatchLost);
}

// ---------------------------------------------------------------------------------------
// Cleanup: no candidate without a confirmed teardown; what is not gone is held

/// A question that answers while `fault` is switched on in its model call.
fn answered_while(
    name: &str,
    p: &Profile,
    fault: fn(&Faults) -> &std::sync::atomic::AtomicBool,
) -> Asked {
    let faults = p.test.faults.clone();
    let fake = Fake::during(move || Faults::set(fault(&faults), true));
    let asked = run_unconfirmed(p, &Bounds::default(), &fake);
    assert_eq!(asked.calls.len(), 1, "{name}: the question was served");
    asked
}

/// After a held process: a question is refused while it stays (`CleanupPending`, nothing
/// started), and runs again once it is confirmed gone.
fn held_then_released(
    name: &str,
    p: &Profile,
    fault: fn(&Faults) -> &std::sync::atomic::AtomicBool,
) {
    let next = profile(&format!("{name}-next"));
    let asked = run_unconfirmed(&next, &Bounds::default(), &Fake::default());
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::CleanupPending
        },
        "{name}"
    );
    assert_eq!(asked.run.pid, None, "{name}");
    assert!(asked.calls.is_empty(), "{name}");
    Faults::set(fault(&p.test.faults), false);
    let asked = run(&next);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{name}: {:?}",
        asked.run.outcome
    );
}

#[test]
fn a_failed_group_kill_keeps_no_candidate_and_holds_the_answerer() {
    require_box();
    let _one = one_at_a_time();
    let p = profile("killpg-fails");
    let _off = FaultsOff(p.test.faults.clone());
    let asked = answered_while("killpg", &p, |f| &f.killpg);
    assert_eq!(
        asked.run.outcome,
        Outcome::Ended(Ended::TeardownUnconfirmed)
    );
    assert!(!asked.run.torn_down);
    // Held, not reaped: no status.
    assert!(asked.run.status.is_none());
    held_then_released("killpg", &p, |f| &f.killpg);
}

#[test]
fn a_group_not_confirmed_gone_keeps_no_candidate_and_holds_the_answerer() {
    require_box();
    let _one = one_at_a_time();
    let p = with_scratch(profile("group-survives"));
    let _off = FaultsOff(p.test.faults.clone());
    let asked = answered_while("group", &p, |f| &f.group_survives);
    assert_eq!(
        asked.run.outcome,
        Outcome::Ended(Ended::TeardownUnconfirmed)
    );
    assert!(!asked.run.torn_down);
    assert!(asked.run.status.is_none());
    // The scratch stays while the group is not confirmed gone, and goes with it.
    let scratches = || {
        std::fs::read_dir(&p.work)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("scratch-")
            })
            .count()
    };
    assert_eq!(scratches(), 1);
    held_then_released("group", &p, |f| &f.group_survives);
    assert_eq!(scratches(), 0);
}

#[test]
fn a_scratch_not_confirmed_removed_keeps_no_candidate() {
    require_box();
    let _one = one_at_a_time();
    let p = with_scratch(profile("scratch-stays"));
    let _off = FaultsOff(p.test.faults.clone());
    let asked = answered_while("scratch", &p, |f| &f.scratch_removal);
    assert_eq!(
        asked.run.outcome,
        Outcome::Ended(Ended::TeardownUnconfirmed)
    );
    assert!(!asked.run.torn_down);
    // The answerer itself was confirmed gone and reaped.
    assert_eq!(exit_code(&asked.run), Some(0));
    assert!(answerers().is_empty());
    let scratches = || {
        std::fs::read_dir(&p.work)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("scratch-")
            })
            .count()
    };
    // The scratch is kept, and the next question refused, while its removal fails; once
    // the fault clears, its absence is confirmed and the next question runs.
    assert_eq!(scratches(), 1);
    held_then_released("scratch", &p, |f| &f.scratch_removal);
    assert_eq!(scratches(), 0);
}

#[test]
fn the_check_goes_through_the_same_cleanup() {
    require_box();
    let _one = one_at_a_time();
    let p = profile("check-held");
    let _off = FaultsOff(p.test.faults.clone());
    Faults::set(&p.test.faults.group_survives, true);
    let asked = run_unconfirmed(&p, &Bounds::default(), &Fake::default());
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::CleanupPending
        }
    );
    // The check's own process, held.
    assert!(asked.run.pid.is_some());
    assert!(!asked.run.torn_down);
    assert!(asked.calls.is_empty());
    held_then_released("check", &p, |f| &f.group_survives);
}

// ---------------------------------------------------------------------------------------
// The work folder

#[test]
fn a_work_folder_that_is_not_private_starts_nothing() {
    let _one = one_at_a_time();
    let refused = |p: &Profile, what: &str| {
        let asked = run_unconfirmed(p, &Bounds::default(), &Fake::default());
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxUnavailable {
                why: Unavailable::WorkFolder
            },
            "{what}"
        );
        assert_eq!(asked.run.pid, None, "{what}");
        assert!(asked.calls.is_empty(), "{what}");
        // Nothing was made in it.
        assert_eq!(std::fs::read_dir(&p.work).unwrap().count(), 0, "{what}");
    };
    let mut p = profile("work-open");
    p.test.macos_version = Some("15.0".into());
    for mode in [0o750, 0o755, 0o705] {
        chmod(&p.work, mode);
        refused(&p, &format!("{mode:o}"));
    }
    chmod(&p.work, 0o700);
    // A link to a private folder, as the work folder.
    let mut linked = profile("work-link");
    linked.test.macos_version = Some("15.0".into());
    let link = linked.work.with_file_name("link");
    std::os::unix::fs::symlink(&linked.work, &link).unwrap();
    linked.work = link;
    refused(&linked, "link");
    assert_eq!(Unavailable::WorkFolder.code(), "work-folder-not-private");
}
