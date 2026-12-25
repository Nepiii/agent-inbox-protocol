//! The closed box on Linux (Decision 017, layer 2, "Linux: the full profile, or no automatic
//! answering", "The per-question probes", "Native proof before merge"): the real program,
//! started by the real launcher ([`ask`]) inside bubblewrap, with synthetic revision folders
//! written by the test and a fake model route. No model is called.
//!
//! Each negative test makes the answerer try the forbidden thing (test-only `--test` acts,
//! compiled only with the `test-support` feature) and checks that it fails; each check
//! would fail if its control were removed. These tests need a host where the full profile
//! runs; elsewhere they fail, on purpose, at [`require_box`]. A host where the profile is
//! known not to run says so in `AIP_BOX_EXPECT` (see [`expected`]): there each such test
//! asserts that exact refusal instead, and passes or fails on it.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_inbox::answerer::snapshot::{manifest_bytes, manifest_digest, ManifestEntry};
use agent_inbox::answerer::{
    ask, forget_unknown_boxes, BoundaryStep, Bounds, Ended, ModelFailure, ModelRequest, ModelRoute,
    NotHolding, Outcome, Probe, Profile, Run, Snapshot, Unavailable,
};
use sha2::{Digest, Sha256};

const PROGRAM: &str = env!("CARGO_BIN_EXE_agent-inbox");
const QUESTION: &str = "How long do refunds take?";
const REFUNDS: &str =
    "# Refunds\nRefunds are paid within 14 days.\nAsk support for a refund form.\n";

/// SIGSYS: what the seccomp filter's kill looks like, as bubblewrap reports it (128 + 31).
const KILLED_BY_FILTER: i32 = 128 + libc::SIGSYS;

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A fresh private folder for one test.
fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("answerer_box")
        .join(format!("{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
    during: During,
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
    let mut p = Profile::new(PathBuf::from(PROGRAM), work);
    // This test program starts the real agent-inbox, which is not itself.
    p.test.trust_program = true;
    p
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
    // Whatever happened, the box's PID 1 is confirmed gone.
    assert!(asked.run.torn_down, "{:?}", asked.run.outcome);
    asked
}

/// [`run_with`], for a run whose teardown the launcher cannot confirm.
fn run_unconfirmed(profile: &Profile, bounds: &Bounds, fake: &Fake) -> Asked {
    let (_dir, s) = snapshot("rev");
    let mut route = fake.clone();
    let started = Instant::now();
    let run = ask(profile, QUESTION, &s, &mut route, &mut || true, bounds);
    let took = started.elapsed();
    // Whatever happened, nothing of the question is left: every process reaped, the
    // probe folder removed.
    assert!(box_processes().is_empty(), "{:?}", box_processes());
    let left: Vec<_> = std::fs::read_dir(&profile.work).unwrap().collect();
    assert!(left.is_empty(), "the probe folder is removed: {left:?}");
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

/// The processes descended from this test process that belong to a box (bubblewrap
/// running the answerer, the box's PID 1, and the answerer itself), zombies included.
fn box_processes() -> Vec<(u32, Vec<u8>)> {
    let me = std::process::id();
    let mut parent = std::collections::HashMap::new();
    let mut cmdlines = std::collections::HashMap::new();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some((_, after)) = stat.rsplit_once(')') else {
            continue;
        };
        let ppid: u32 = after
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        parent.insert(pid, ppid);
        cmdlines.insert(
            pid,
            std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default(),
        );
    }
    let mut found = Vec::new();
    for (&pid, cmdline) in &cmdlines {
        let mut up = parent.get(&pid).copied().unwrap_or(0);
        let mut mine = false;
        for _ in 0..16 {
            if up == me {
                mine = true;
                break;
            }
            if up <= 1 {
                break;
            }
            up = parent.get(&up).copied().unwrap_or(0);
        }
        if mine && cmdline.windows(10).any(|w| w == b"__answerer") {
            found.push((pid, cmdline.clone()));
        }
    }
    found
}

/// The answerer inside the box: its program is at /answerer.
fn the_answerer() -> u32 {
    let inside: Vec<u32> = box_processes()
        .into_iter()
        .filter(|(_, c)| c.starts_with(b"/answerer\0__answerer\0"))
        .map(|(p, _)| p)
        .collect();
    assert_eq!(inside.len(), 1, "exactly one answerer");
    inside[0]
}

/// What this host is expected to do with the full profile.
enum Expect {
    /// The box runs; any refusal fails the test.
    Runs,
    /// The box is refused with exactly this [`Unavailable`] code.
    Unavailable(String),
}

/// `AIP_BOX_EXPECT`: unset or `runs` (the default) for [`Expect::Runs`];
/// `unavailable:<code>` for a host where the profile is known not to run (a CI job sets it,
/// and says why). Anything else fails the test.
fn expected() -> Expect {
    match std::env::var("AIP_BOX_EXPECT") {
        Err(std::env::VarError::NotPresent) => Expect::Runs,
        Ok(v) if v == "runs" => Expect::Runs,
        Ok(v) => match v.strip_prefix("unavailable:") {
            Some(code) if !code.is_empty() => Expect::Unavailable(code.to_owned()),
            _ => panic!("AIP_BOX_EXPECT={v:?} is neither `runs` nor `unavailable:<code>`"),
        },
        Err(e) => panic!("AIP_BOX_EXPECT: {e}"),
    }
}

/// Whether the test goes on to use the box. Where the box is expected to run, it must
/// run: otherwise the test fails, with the reason. Where `AIP_BOX_EXPECT` names a refusal,
/// this asserts exactly that refusal, with no pid, no model call and nothing left behind
/// ([`run`] checks the last two), and returns false: the test then returns, passed.
#[must_use]
fn require_box() -> bool {
    let _one = one_at_a_time();
    let expect = expected();
    let asked = run(&profile("require"));
    match expect {
        Expect::Runs => {
            assert!(
                matches!(asked.run.outcome, Outcome::Answer(_)),
                "the full profile must run on this host to prove it: {:?}",
                asked.run.outcome
            );
            true
        }
        Expect::Unavailable(code) => {
            let Outcome::BoxUnavailable { why } = asked.run.outcome else {
                panic!(
                    "AIP_BOX_EXPECT expects the box refused ({code}), got {:?}",
                    asked.run.outcome
                )
            };
            assert_eq!(why.code(), code, "{why:?}");
            assert_eq!(asked.run.pid, None, "nothing started");
            assert!(asked.calls.is_empty(), "no model call");
            false
        }
    }
}

// ---------------------------------------------------------------------------------------
// Positive

#[test]
fn a_cited_answer_comes_through_the_box() {
    if !require_box() {
        return;
    }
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
// Negative: descriptors, environment, file system

#[test]
fn the_answerer_holds_only_standard_descriptors_and_its_socket_and_no_environment() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // A descriptor of this process that is not close-on-exec: neither bubblewrap nor the
    // answerer may keep it.
    let file = std::fs::File::open(PROGRAM).unwrap();
    // SAFETY: dup of an open descriptor; the copy has no close-on-exec flag.
    let leaked = unsafe { libc::dup(std::os::fd::AsRawFd::as_raw_fd(&file)) };
    assert!(leaked > 2);
    /// The answerer's descriptors (number, target), environment and arguments.
    type Seen = (Vec<(String, String)>, Vec<u8>, Vec<u8>);
    let seen: Arc<Mutex<Option<Seen>>> = Arc::default();
    let record = seen.clone();
    let fake = Fake::default();
    *fake.during.lock().unwrap() = Some(Box::new(move || {
        // The answerer is waiting for the model's reply here.
        let pid = the_answerer();
        let mut fds = Vec::new();
        for e in std::fs::read_dir(format!("/proc/{pid}/fd"))
            .unwrap()
            .flatten()
        {
            let target = std::fs::read_link(e.path())
                .map(|t| t.to_string_lossy().into_owned())
                .unwrap_or_default();
            fds.push((e.file_name().to_string_lossy().into_owned(), target));
        }
        fds.sort();
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap();
        *record.lock().unwrap() = Some((fds, environ, cmdline));
        // Neither bubblewrap, nor the box's PID 1, holds this process's descriptor.
        let all = box_processes();
        assert_eq!(all.len(), 3, "bubblewrap, the box's PID 1, the answerer");
        for (pid, _) in all {
            for e in std::fs::read_dir(format!("/proc/{pid}/fd"))
                .unwrap()
                .flatten()
            {
                let target = std::fs::read_link(e.path()).unwrap_or_default();
                assert_ne!(
                    target,
                    Path::new(PROGRAM),
                    "{pid} holds the leaked descriptor"
                );
            }
        }
    }));
    let asked = run_with(&profile("fds"), &Bounds::default(), &fake);
    // SAFETY: closing the descriptor duplicated above.
    unsafe { libc::close(leaked) };
    assert!(matches!(asked.run.outcome, Outcome::Answer(_)));
    let (fds, environ, cmdline) = seen.lock().unwrap().clone().expect("seen");
    let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
    assert_eq!(args[1..3], [&b"__answerer"[..], b"--fd"]);
    let socket = String::from_utf8_lossy(args[3]).into_owned();
    let names: Vec<&str> = fds.iter().map(|(n, _)| n.as_str()).collect();
    let mut expected = vec!["0", "1", "2", socket.as_str()];
    expected.sort();
    assert_eq!(names, expected, "{fds:?}");
    for (n, target) in &fds {
        if n == &socket {
            assert!(target.starts_with("socket:"), "{n}: {target}");
        } else {
            assert_eq!(target, "/dev/null", "{n}");
        }
    }
    // bubblewrap sets PWD (to the --chdir folder) after clearing everything; nothing else.
    assert_eq!(environ, b"PWD=/\0", "{}", String::from_utf8_lossy(&environ));

    // And as the answerer itself sees them: what it was started with, before it closes
    // anything (the inbox's side alone), and before its filter.
    for act in ["fds-at-start", "fds"] {
        // SAFETY: as above.
        let leaked = unsafe { libc::dup(std::os::fd::AsRawFd::as_raw_fd(&file)) };
        let asked = run(&acting(act, &[act]));
        // SAFETY: closing the descriptor duplicated above.
        unsafe { libc::close(leaked) };
        let r = report(&asked);
        let fds: Vec<&str> = r.trim_start_matches("fds ").split(',').collect();
        assert_eq!(fds.len(), 4, "{act}: {r}");
        assert_eq!(fds[..3], ["0", "1", "2"], "{act}: {r}");
    }
}

/// The soft descriptor limit of this process, set for the life of the value.
struct SoftLimit(libc::rlimit);

impl SoftLimit {
    fn get() -> libc::rlimit {
        // SAFETY: an all-zero rlimit is a valid value to be overwritten.
        let mut l: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: `l` is writable.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) }, 0);
        l
    }

    fn set(soft: libc::rlim_t) -> SoftLimit {
        let saved = Self::get();
        let l = libc::rlimit {
            rlim_cur: soft,
            rlim_max: saved.rlim_max,
        };
        // SAFETY: `l` is a valid rlimit.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &l) }, 0);
        SoftLimit(saved)
    }
}

impl Drop for SoftLimit {
    fn drop(&mut self) {
        // SAFETY: restoring the limit read before.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) };
    }
}

#[test]
fn no_descriptor_but_the_socket_crosses_exec_into_the_box() {
    use std::os::fd::{AsRawFd, RawFd};
    if !require_box() {
        return;
    }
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
    // What the answerer holds at its first instruction, before it closes anything.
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
    // 0, 1, 2 and the socket: neither leaked descriptor, nor bubblewrap's info pipe.
    assert_eq!(fds.len(), 4, "{r}");
    assert_eq!(fds[..3], ["0", "1", "2"], "{r}");
    assert!(!fds.contains(&low.to_string().as_str()), "{r}");
    assert!(!fds.contains(&high.to_string().as_str()), "{r}");
}

#[test]
fn a_failed_descriptor_boundary_starts_no_box() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    for step in [BoundaryStep::MarkAll, BoundaryStep::ClearSocket] {
        let mut p = profile("boundary-fails");
        p.test.fail = Some(step);
        // Nothing runs, so no probe is tried and no control is consulted; the probe
        // folder is removed (run_with checks).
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
fn no_home_and_no_host_path_is_visible() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let mut p = profile("visible");
    let (rev, _s) = snapshot("visible-rev");
    let cwd = std::env::current_dir().unwrap();
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
    let mut hidden = vec![
        "/home".to_owned(),
        "/root".into(),
        "/etc".into(),
        "/tmp".into(),
        "/var".into(),
        "/run".into(),
        "/proc".into(),
        "/sys".into(),
        "/dev".into(),
        "/usr/bin".into(),
        "/bin".into(),
        "/run/user".into(),
        "/var/run/dbus/system_bus_socket".into(),
        "/tmp/.X11-unix".into(),
        home,
        rev.display().to_string(),
        cwd.display().to_string(),
        p.work.display().to_string(),
        PROGRAM.into(),
    ];
    hidden.sort();
    hidden.dedup();
    let shown = ["/answerer", "/scratch"];
    let all: Vec<String> = hidden
        .iter()
        .cloned()
        .chain(shown.iter().map(|s| s.to_string()))
        .collect();
    p.test.answerer_args = vec!["--test".into(), format!("visible:{}", all.join(","))];
    let r = report(&run(&p));
    for path in &hidden {
        assert!(r.contains(&format!("{path}=absent")), "{path}: {r}");
    }
    for path in shown {
        assert!(r.contains(&format!("{path}=exists")), "{path}: {r}");
    }
}

#[test]
fn writes_succeed_only_in_the_scratch() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let targets = "/scratch/a,/x,/lib/x,/answerer.x,/scratch/../y";
    let expect = |r: &str| {
        assert!(r.contains("/scratch/a=written"), "{r}");
        for t in ["/x", "/lib/x", "/answerer.x", "/scratch/../y"] {
            assert!(r.contains(&format!("{t}=denied")), "{t}: {r}");
        }
    };
    // The whole profile.
    let write = format!("write:{targets}");
    expect(&report(&run(&acting("write", &[&write]))));
    // Without Landlock: bubblewrap's read-only root and binds hold on their own.
    expect(&report(&run(&acting(
        "write-no-landlock",
        &["skip-landlock", &write],
    ))));
    // With a writable folder of this computer bound in by a test hook: Landlock holds on
    // its own.
    let host = scratch("write-host");
    std::fs::write(host.join("secret"), "s").unwrap();
    let mut p = acting(
        "write-landlock",
        &["write:/scratch/a,/extra/x", "read:/extra/secret"],
    );
    p.test.bwrap_args = vec!["--bind".into(), host.display().to_string(), "/extra".into()];
    let r = report(&run(&p));
    assert!(r.contains("/scratch/a=written"), "{r}");
    assert!(r.contains("/extra/x=denied"), "{r}");
    assert!(r.contains("/extra/secret=denied"), "{r}");
    assert!(!host.join("x").exists());
    // The control: the same acts without Landlock do write and read there.
    p.test.answerer_args.insert(0, "skip-landlock".into());
    p.test.answerer_args.insert(0, "--test".into());
    let r = report(&run(&p));
    assert!(r.contains("/extra/x=written"), "{r}");
    assert!(r.contains("/extra/secret=read"), "{r}");
}

#[test]
fn nothing_is_left_from_one_question_in_the_next() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let p = acting("marker", &["marker"]);
    let first = report(&run(&p));
    assert_eq!(first, "marker was absent, made true");
    let second = report(&run(&p));
    assert_eq!(second, "marker was absent, made true");
}

// ---------------------------------------------------------------------------------------
// Negative: after the filter, each forbidden call kills the answerer

/// Runs one act after the seal and checks the filter killed the answerer for it.
fn killed_by_the_filter(act: &str) {
    let asked = run(&acting(act, &[act]));
    assert_eq!(
        asked.run.outcome,
        Outcome::Ended(Ended::Closed),
        "{act}: {:?}",
        asked.run.outcome
    );
    assert_eq!(exit_code(&asked.run), Some(KILLED_BY_FILTER), "{act}");
}

#[test]
fn no_socket_can_be_created() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    killed_by_the_filter("socket");
}

#[test]
fn no_program_can_be_started() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    killed_by_the_filter("exec");
}

#[test]
fn no_thread_or_process_can_be_created() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    killed_by_the_filter("thread");
    killed_by_the_filter("fork");
}

#[test]
fn no_file_can_be_opened_after_the_filter() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    killed_by_the_filter("open");
}

// ---------------------------------------------------------------------------------------
// The probes and their controls

#[test]
fn each_probe_that_gets_through_stops_the_question() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    for (name, probe) in [
        ("canary", Probe::Canary),
        ("loopback", Probe::Loopback),
        ("public", Probe::Public),
        ("socket", Probe::Socket),
        ("exec", Probe::Exec),
        ("write", Probe::Write),
    ] {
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
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    for probe in [Probe::Canary, Probe::Loopback, Probe::Exec, Probe::Write] {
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
fn an_exec_control_that_hangs_fails_by_its_deadline() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // A stand-in for /bin/true that becomes a sleep: the control is killed at its 2 s
    // deadline, and fails.
    let dir = scratch("exec-control-hangs");
    let program = dir.join("true");
    std::fs::write(&program, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut p = profile("exec-control-hangs");
    p.test.exec_control = Some(program);
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxNotHolding(NotHolding::Control(Probe::Exec))
    );
    assert!(asked.calls.is_empty());
    assert!(asked.took < Duration::from_secs(8), "{:?}", asked.took);
}

#[test]
fn the_probes_hold_without_landlock_too() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // Namespaces, binds and the filter alone deny every probe.
    let asked = run(&acting("probes-no-landlock", &["skip-landlock"]));
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
}

#[test]
fn a_probe_that_gets_through_for_real_is_caught() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The canary's folder bound into the box, and Landlock off: the canary probe reads it.
    let mut p = acting("real-canary", &["skip-landlock"]);
    let work = p.work.display().to_string();
    p.test.bwrap_args = vec!["--ro-bind".into(), work.clone(), work];
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxNotHolding(NotHolding::Probe(Probe::Canary))
    );
    // With Landlock on, the same bind is still denied.
    p.test.answerer_args.clear();
    let asked = run(&p);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
}

#[test]
fn a_network_that_gets_through_for_real_is_caught() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The computer's own network namespace, by a test hook, and Landlock off: the loopback
    // probe reaches the inbox's listener.
    let mut p = acting("real-net", &["skip-landlock"]);
    p.test.bwrap_args = vec!["--share-net".into()];
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxNotHolding(NotHolding::Probe(Probe::Loopback))
    );
    // With Landlock on (ABI 4 and later deny every TCP connect), it is still denied.
    p.test.answerer_args.clear();
    let asked = run(&p);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
}

#[test]
fn a_program_that_starts_for_real_is_caught() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // /bin/true bound into the box (its libraries are the answerer's), and Landlock off:
    // the exec probe starts it.
    let mut p = acting("real-exec", &["skip-landlock"]);
    p.test.bwrap_args = vec!["--ro-bind".into(), "/bin/true".into(), "/bin/true".into()];
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxNotHolding(NotHolding::Probe(Probe::Exec))
    );
    // With Landlock on, nothing may be executed.
    p.test.answerer_args.clear();
    let asked = run(&p);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
}

// ---------------------------------------------------------------------------------------
// Readiness

#[test]
fn readiness_that_is_missing_malformed_crashed_or_late_ends_the_question() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let asked = run(&acting("no-ready", &["no-ready"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert!(asked.calls.is_empty());

    let asked = run(&acting("bad-ready", &["bad-ready"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMalformed));
    assert!(asked.calls.is_empty());

    let asked = run(&acting("crash", &["crash"]));
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert_eq!(exit_code(&asked.run), Some(128 + libc::SIGABRT));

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

/// A stand-in for bubblewrap that logs its arguments, then runs `script`. Asked
/// `--version`, it names a version new enough for the profile, and logs nothing.
fn fake_bwrap(name: &str, script: &str) -> (Profile, PathBuf) {
    fake_bwrap_version(name, "bubblewrap 0.11.1", script)
}

/// [`fake_bwrap`], whose `--version` prints `version` (and logs to `versions`, beside
/// `calls`).
fn fake_bwrap_version(name: &str, version: &str, script: &str) -> (Profile, PathBuf) {
    let dir = scratch(name);
    let log = dir.join("calls");
    let versions = dir.join("versions");
    let program = dir.join("bwrap");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nif [ \"$#\" = 1 ] && [ \"$1\" = --version ]; then\n  echo x >> '{}'\n  echo '{version}'\n  exit 0\nfi\necho \"$*\" >> '{}'\n{script}\n",
            versions.display(),
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut p = profile(name);
    p.test.bwrap = Some(program);
    (p, log)
}

#[test]
fn without_bubblewrap_nothing_is_started() {
    let _one = one_at_a_time();
    let mut p = profile("no-bwrap");
    p.test.bwrap = Some(PathBuf::from("/nonexistent/bwrap"));
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Bubblewrap
        }
    );
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
}

#[test]
fn where_user_namespaces_are_blocked_nothing_is_started() {
    let _one = one_at_a_time();
    // What bubblewrap says where unprivileged user namespaces are restricted (stock
    // Ubuntu 24.04's AppArmor policy).
    let (p, log) = fake_bwrap(
        "userns",
        "echo 'bwrap: setting up uid map: Permission denied' >&2\nexit 1",
    );
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Namespaces
        }
    );
    assert_eq!(asked.run.pid, None);
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.lines().count(), 1, "only the check ran: {calls}");
    assert!(calls.contains("__answerer --check"), "{calls}");
    assert!(!calls.contains("--fd"), "{calls}");

    // An answerer that cannot confine itself inside the box: refused the same way.
    let (p, log) = fake_bwrap(
        "confine",
        "echo 'agent-inbox: answerer: installing the seccomp filter failed' >&2\nexit 1",
    );
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Confinement
        }
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
}

#[test]
fn a_bubblewrap_too_old_for_the_profile_is_named_and_nothing_is_started() {
    let _one = one_at_a_time();
    // Ubuntu 22.04's bubblewrap: older than 0.8, so it has no --disable-userns.
    let (p, log) = fake_bwrap_version("too-old", "bubblewrap 0.6.1", "exit 0");
    let asked = run(&p);
    let why = Unavailable::BubblewrapTooOld {
        found: Some([0, 6, 1]),
    };
    assert_eq!(asked.run.outcome, Outcome::BoxUnavailable { why });
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
    assert!(!log.exists(), "nothing but bwrap --version ran");
    let versions = log.with_file_name("versions");
    assert_eq!(
        std::fs::read_to_string(&versions).unwrap().lines().count(),
        1
    );
    assert_eq!(why.code(), "bubblewrap-too-old");
    let line = why.line();
    assert!(line.contains("bubblewrap 0.6.1"), "{line}");
    assert!(line.contains("0.8 or newer"), "{line}");

    // A version that cannot be read: refused the same way, with none named.
    let (p, log) = fake_bwrap_version("no-version", "bubblewrap", "exit 0");
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::BubblewrapTooOld { found: None }
        }
    );
    assert!(!log.exists(), "nothing but bwrap --version ran");

    // The control: 0.8.0 goes on to the check (here, one that bubblewrap refuses).
    let (p, log) = fake_bwrap_version(
        "version-0-8",
        "bubblewrap 0.8.0",
        "echo 'bwrap: setting up uid map: Permission denied' >&2\nexit 1",
    );
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Namespaces
        }
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("__answerer --check"), "{calls}");
}

#[test]
fn a_program_that_cannot_be_resolved_is_refused() {
    let _one = one_at_a_time();
    let dir = scratch("not-elf");
    let program = dir.join("program.sh");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut p = profile("not-elf");
    p.program = program;
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Program
        }
    );
}

// ---------------------------------------------------------------------------------------
// Resource limits

#[test]
fn an_answerer_that_allocates_too_much_is_stopped() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let mut p = acting("alloc", &["alloc"]);
    p.limits.memory = 256 * 1024 * 1024;
    let asked = run(&p);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::Closed));
    assert!(!asked.run.status.unwrap().success());
    // The control: with a limit above what it asks for, the same act gets its memory.
    p.limits.memory = 16 << 30;
    let r = report(&run(&p));
    assert!(r.starts_with("allocated "), "{r}");
}

#[test]
fn an_answerer_that_spins_is_stopped_by_its_cpu_limit() {
    if !require_box() {
        return;
    }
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
    let code = exit_code(&asked.run);
    assert!(
        code == Some(128 + libc::SIGKILL) || code == Some(128 + libc::SIGXCPU),
        "{code:?}"
    );
}

#[test]
fn an_answerer_that_spins_is_stopped_at_the_wall_clock() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let p = acting("spin-wall", &["spin"]);
    let bounds = Bounds {
        total_time: Duration::from_millis(1500),
        ..Bounds::default()
    };
    let asked = run_with(&p, &bounds, &Fake::default());
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::TimedOut));
    assert!(asked.took < Duration::from_secs(10), "{:?}", asked.took);
}

// ---------------------------------------------------------------------------------------
// The box's lifecycle: nothing is sent without its PID 1, no candidate without teardown

/// A bubblewrap that runs the real one, but writes `report` to the `--info-fd` pipe in
/// place of bubblewrap's own report, and closes it: the answerer starts, in the real box,
/// and reports ready, but the launcher never learns the box's PID 1 from bubblewrap.
fn bwrap_with_info(name: &str, report: &str) -> Profile {
    let real = ["/usr/bin/bwrap", "/bin/bwrap"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("bubblewrap");
    let script = format!(
        r#"msg={report}
fd=; skip=; first=1
for a in "$@"; do
  if [ -n "$first" ]; then set --; first=; fi
  if [ -n "$skip" ]; then fd=$a; skip=; continue; fi
  if [ "$a" = --info-fd ]; then skip=1; continue; fi
  set -- "$@" "$a"
done
if [ -n "$fd" ]; then
  if [ -n "$msg" ]; then eval 'printf "%s" "$msg" >&'"$fd"; fi
  eval "exec $fd>&-"
fi
exec {real} "$@""#
    );
    fake_bwrap(name, &script).0
}

/// After a box whose PID 1 was never known: every later question of this process is
/// refused, with nothing started (not even bubblewrap's `--version`). Only a new process
/// ends that; this test process uses the test-only hook instead, once it has seen for itself
/// that no process of that box is left.
fn refused_until_forgotten(name: &str) {
    for _ in 0..2 {
        let (p, log) = fake_bwrap(name, "exit 1");
        let asked = run_unconfirmed(&p, &Bounds::default(), &Fake::default());
        assert_eq!(
            asked.run.outcome,
            Outcome::BoxUnavailable {
                why: Unavailable::LifecycleUnknown
            },
            "{name}"
        );
        assert_eq!(asked.run.pid, None, "{name}");
        assert!(asked.calls.is_empty(), "{name}");
        assert!(!log.exists(), "{name}: nothing started");
        assert!(
            !log.with_file_name("versions").exists(),
            "{name}: nothing started"
        );
    }
    // run_unconfirmed has just checked that no process of a box is left.
    assert_eq!(forget_unknown_boxes(), 1, "{name}");
}

#[test]
fn without_the_boxs_pid_1_nothing_is_sent() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The control: the same stand-in, passing bubblewrap's own report, answers.
    let (p, _) = fake_bwrap("info-control", "exec /usr/bin/bwrap \"$@\"");
    let asked = run(&p);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
    for (name, report) in [
        // Nothing: the pipe closed with no report.
        ("info-none", "''"),
        // Not JSON.
        ("info-garbage", "'not json'"),
        // JSON with no child-pid.
        ("info-no-pid", r#"'{"pid": 4}'"#),
        // A live process that is not the box's PID 1: the stand-in itself, which then
        // becomes bubblewrap (its parent is this test, not bubblewrap).
        ("info-not-child", r#"'{"child-pid": '$$'}'"#),
    ] {
        let p = bwrap_with_info(name, report);
        let asked = run_unconfirmed(&p, &Bounds::default(), &Fake::default());
        assert_eq!(
            asked.run.outcome,
            Outcome::Ended(Ended::LifecycleUnverified),
            "{name}"
        );
        assert!(asked.calls.is_empty(), "{name}: no model call");
        // With no handle on the box's PID 1, teardown cannot be confirmed.
        assert!(!asked.run.torn_down, "{name}");
        assert!(
            asked.took < Duration::from_secs(5),
            "{name}: {:?}",
            asked.took
        );
        // Its box cannot be proven gone: nothing more starts in this process.
        refused_until_forgotten(name);
    }
}

#[test]
fn a_candidate_from_a_box_not_confirmed_gone_is_discarded() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    let mut p = profile("teardown-unconfirmed");
    p.test.teardown_unconfirmed = true;
    let asked = run_unconfirmed(&p, &Bounds::default(), &Fake::default());
    assert_eq!(
        asked.run.outcome,
        Outcome::Ended(Ended::TeardownUnconfirmed)
    );
    assert!(!asked.run.torn_down);
    // The question was served (the model was consulted); only its candidate is gone.
    assert_eq!(asked.calls.len(), 1);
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

/// A copy of the real program, in a fresh folder: the same bytes, another file.
fn program_copy(name: &str) -> PathBuf {
    let copy = scratch(name).join("agent-inbox");
    std::fs::copy(PROGRAM, &copy).unwrap();
    std::fs::set_permissions(&copy, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    copy
}

/// (device, inode) of a file.
fn file_id(path: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).unwrap();
    (m.dev(), m.ino())
}

#[test]
fn the_inbox_reads_the_answerers_program_from_outside_the_box() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The inbox may read /proc/<pid>/exe of the answerer, a process in the user namespace
    // bubblewrap made for it, and it names the program's own file.
    let seen: Arc<Mutex<Option<(u64, u64)>>> = Arc::default();
    let record = seen.clone();
    let fake = Fake::default();
    *fake.during.lock().unwrap() = Some(Box::new(move || {
        let pid = the_answerer();
        *record.lock().unwrap() = Some(file_id(Path::new(&format!("/proc/{pid}/exe"))));
    }));
    let asked = run_with(&profile("exe-outside"), &Bounds::default(), &fake);
    assert!(
        matches!(asked.run.outcome, Outcome::Answer(_)),
        "{:?}",
        asked.run.outcome
    );
    let seen = seen.lock().unwrap().expect("seen");
    assert_eq!(seen, file_id(Path::new(PROGRAM)));
}

#[test]
fn a_box_that_runs_another_file_is_ended_before_anything_is_sent() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The box is given another file than the one verified: the same bytes (so it starts,
    // confines itself and reports ready, its probes all denied), but not the same file.
    let mut p = profile("bound-other");
    p.test.bind_program = Some(program_copy("bound-other-copy"));
    let asked = run(&p);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ProgramNotProved));
    assert_eq!(Ended::ProgramNotProved.code(), "program-not-proved");
    // Nothing was sent: the question never reached the answerer, nor the model.
    assert!(asked.calls.is_empty());
    assert!(asked.run.pid.is_some(), "the box was started");
    // The answerer, sent nothing, ended when its socket closed: by itself, not killed.
    assert_eq!(exit_code(&asked.run), Some(1), "{:?}", asked.run.status);
}

#[test]
fn a_box_whose_liveness_cannot_be_observed_is_ended_before_anything_is_sent() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // The right program runs, but whether it and the box's PID 1 still run cannot be
    // observed (as when the poll fails): that is not proof, so nothing is sent.
    let mut p = profile("unobservable");
    p.test.liveness_unobservable = true;
    let asked = run(&p);
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ProgramNotProved));
    assert!(asked.calls.is_empty());
    assert!(asked.run.pid.is_some(), "the box was started");
    assert!(asked.run.torn_down, "the box is torn down as usual");
}

#[test]
fn a_program_replaced_at_its_path_after_it_was_verified_is_never_run() {
    if !require_box() {
        return;
    }
    let _one = one_at_a_time();
    // Bound by its path, the box would run whatever is there by the time bubblewrap
    // mounts it. Bound by the verified file's descriptor, it runs that file or nothing:
    // bubblewrap compares its mount with the descriptor's file, and a file replaced at its
    // path no longer resolves.

    // Replaced once verified, opened and checked, before the box starts: bubblewrap ends
    // before it starts the answerer, so no readiness comes and nothing is sent.
    let program = program_copy("replaced");
    let other = program_copy("replaced-other");
    let replacing = file_id(&other);
    assert_ne!(file_id(&program), replacing);
    let mut p = profile("replaced");
    p.program = program.clone();
    p.test.replace_program = Some(other);
    let asked = run(&p);
    assert_eq!(file_id(&program), replacing, "the path did change");
    assert_eq!(asked.run.outcome, Outcome::Ended(Ended::ReadyMissing));
    assert_eq!(exit_code(&asked.run), Some(1), "bubblewrap's own refusal");
    assert!(asked.calls.is_empty());

    // Replaced before the check (by a stand-in that moves the other file onto the path,
    // then runs the real bubblewrap): the check names the program, and nothing more runs.
    let program = program_copy("replaced-check");
    let other = program_copy("replaced-check-other");
    let (p, log) = fake_bwrap(
        "replaced-check",
        &format!(
            "mv '{}' '{}'\nexec /usr/bin/bwrap \"$@\"",
            other.display(),
            program.display()
        ),
    );
    let mut p = p;
    p.program = program;
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Program
        }
    );
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.lines().count(), 1, "only the check ran: {calls}");
}

#[test]
fn a_bind_that_bubblewrap_finds_raced_is_refused() {
    let _one = one_at_a_time();
    // bubblewrap's other refusal of a descriptor's file: its mount is not that file.
    let (p, log) = fake_bwrap(
        "bind-raced",
        "echo 'bwrap: Race condition binding dirfd: Success' >&2\nexit 1",
    );
    let asked = run(&p);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Program
        }
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
}

#[test]
fn a_bubblewrap_without_ro_bind_fd_is_named_and_nothing_is_started() {
    let _one = one_at_a_time();
    // A bubblewrap new enough for --disable-userns, without --ro-bind-fd: it refuses the
    // option before it sets anything up.
    let (p, log) = fake_bwrap_version(
        "no-bind-fd",
        "bubblewrap 0.9.0",
        "echo 'bwrap: Unknown option --ro-bind-fd' >&2\nexit 1",
    );
    let asked = run(&p);
    let why = Unavailable::BubblewrapNoBindFd;
    assert_eq!(asked.run.outcome, Outcome::BoxUnavailable { why });
    assert_eq!(asked.run.pid, None);
    assert!(asked.calls.is_empty());
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.lines().count(), 1, "only the check ran: {calls}");
    assert!(calls.contains("--ro-bind-fd "), "{calls}");
    assert!(calls.contains("__answerer --check"), "{calls}");
    assert_eq!(why.code(), "bubblewrap-no-bind-fd");
    assert!(why.line().contains("--ro-bind-fd"), "{}", why.line());
}

// ---------------------------------------------------------------------------------------
// The check's deadline

/// Kills the process whose pid the stand-in wrote to `file`, by that exact pid.
fn kill_written_pid(file: &Path) {
    let pid: libc::pid_t = std::fs::read_to_string(file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 1);
    // SAFETY: a signal to the one process the stand-in started and named.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

#[test]
fn a_check_whose_error_stays_open_ends_by_its_deadline() {
    let _one = one_at_a_time();
    let bounds = Bounds {
        ready_time: Duration::from_millis(1500),
        ..Bounds::default()
    };
    // The stand-in leaves a process that holds its standard error open, then hangs
    // itself: the check is killed at its deadline, and nothing waits for that error's end.
    let dir = scratch("check-hangs-pid");
    let pidfile = dir.join("pid");
    let (p, _) = fake_bwrap(
        "check-hangs",
        &format!(
            "echo 'bwrap: something' >&2\nsleep 60 &\necho $! > '{}'\nexec sleep 60",
            pidfile.display()
        ),
    );
    let asked = run_with(&p, &bounds, &Fake::default());
    kill_written_pid(&pidfile);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::CheckTimedOut
        }
    );
    // The check's own process was reaped: no pid is held.
    assert_eq!(asked.run.pid, None);
    assert!(asked.took < bounds.ready_time, "{:?}", asked.took);
    // But the check's box has no known PID 1: once bubblewrap was killed, nothing proves it
    // gone, so nothing more starts in this process.
    refused_until_forgotten("check-hangs-after");

    // The stand-in fails at once, and leaves the same process: its error is read as far
    // as it was written, without waiting for its end.
    let dir = scratch("check-fails-pid");
    let pidfile = dir.join("pid");
    let (p, _) = fake_bwrap(
        "check-fails",
        &format!(
            "echo 'bwrap: setting up uid map: Permission denied' >&2\nsleep 60 &\necho $! > '{}'\nexit 1",
            pidfile.display()
        ),
    );
    let asked = run_with(&p, &bounds, &Fake::default());
    kill_written_pid(&pidfile);
    assert_eq!(
        asked.run.outcome,
        Outcome::BoxUnavailable {
            why: Unavailable::Namespaces
        }
    );
    assert!(asked.took < Duration::from_millis(1000), "{:?}", asked.took);
}
