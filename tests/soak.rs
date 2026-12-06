//! #49 step 2: a soak of the owner and agent loop through the built program. Built only
//! with the `soak` feature, by scripts/soak.sh (CI runs it on pushes to main and daily).

mod common;

use std::path::PathBuf;

use common::{
    process::{wait_exit, DevRelay, Running},
    scratch,
};

#[path = "support/owners.rs"]
#[allow(dead_code)]
mod owners;
use owners::*;

// ---- soak (#49): the owner and agent loop over a long run ------------------------------

/// One sample of a process: resident memory, open descriptors and, of those, sockets.
#[cfg(target_os = "linux")]
fn sample(pid: u32) -> Option<(u64, usize, usize)> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let rss_kib = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let mut fds = 0;
    let mut sockets = 0;
    for entry in std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten() {
        fds += 1;
        if std::fs::read_link(entry.path())
            .is_ok_and(|t| t.to_string_lossy().starts_with("socket:"))
        {
            sockets += 1;
        }
    }
    Some((rss_kib, fds, sockets))
}

/// The program a terminal-run owner runs as: the one child of the terminal bridge.
#[cfg(target_os = "linux")]
fn program_pid(bridge_pid: u32) -> u32 {
    let children =
        std::fs::read_to_string(format!("/proc/{bridge_pid}/task/{bridge_pid}/children"))
            .unwrap_or_default();
    let pids: Vec<u32> = children
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    assert_eq!(
        pids.len(),
        1,
        "the terminal bridge runs one program: {children:?}"
    );
    pids[0]
}

/// Grants the agent `asks` asks of the soak template for an hour; returns the grant ID.
fn soak_grant(a: &mut Running, at: &mut usize, asks: u32) -> String {
    a.type_line(&format!("grant pairing-0001 60 {asks} soak"));
    *at = a.wait_for(*at, "Purpose of this grant").1;
    a.type_line("Soak run (synthetic)");
    *at = a.wait_for(*at, "Type yes to grant exactly this").1;
    a.type_line("yes");
    let (granted, next) = a.wait_for(*at, "Granted g-");
    *at = next;
    granted
        .split_whitespace()
        .nth(1)
        .unwrap()
        .trim_end_matches(':')
        .to_owned()
}

/// How often the processes are sampled during the run.
const SAMPLE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// The baseline is the first sample taken at least this long after the start: by then
/// every process has done each kind of work at least once.
const WARM_UP: std::time::Duration = std::time::Duration::from_secs(30);
/// A run shorter than this cannot have a warm baseline distinct from its final sample.
const MIN_COMPARED_SECS: u64 = 60;

/// Resident memory (KiB), open descriptors and, of those, sockets, per process.
type Sample = (u64, usize, usize);

/// The report and the samples of one run.
struct Recorder {
    out: String,
    report: PathBuf,
    times: Vec<u128>,
    samples: Vec<(std::time::Duration, Vec<Sample>)>,
}

impl Recorder {
    /// Samples every process, with the answer times since the last sample, and writes
    /// the report so far.
    #[cfg(target_os = "linux")]
    fn sample(
        &mut self,
        elapsed: std::time::Duration,
        asks: u64,
        answered: u64,
        pids: &[(&str, u32)],
        kind: &str,
    ) {
        self.times.sort_unstable();
        let times = &self.times;
        let pct = |q: f64| {
            times
                .get(((times.len() as f64 - 1.0) * q) as usize)
                .copied()
                .unwrap_or(0)
        };
        let (p50, p95, max) = (pct(0.5), pct(0.95), times.last().copied().unwrap_or(0));
        let mut row = Vec::new();
        for (name, pid) in pids {
            let s = sample(*pid).unwrap_or_else(|| panic!("{name} ({pid}) is gone"));
            self.out.push_str(&format!(
                "{},{asks},{answered},{name},{},{},{},{p50},{p95},{max},{kind}\n",
                elapsed.as_secs(),
                s.0,
                s.1,
                s.2
            ));
            row.push(s);
        }
        self.samples.push((elapsed, row));
        std::fs::write(&self.report, &self.out).unwrap();
        self.times.clear();
    }
}

/// What grew too much from `base` to `end`, per process: descriptors or sockets by more
/// than 4, resident memory past 1.5 times plus 16 MiB.
fn growth_problems(names: &[&str], base: &[Sample], end: &[Sample]) -> Vec<String> {
    let mut problems = Vec::new();
    for (n, name) in names.iter().enumerate() {
        let ((b_rss, b_fds, b_sockets), (e_rss, e_fds, e_sockets)) = (base[n], end[n]);
        if e_fds > b_fds + 4 || e_sockets > b_sockets + 4 {
            problems.push(format!(
                "{name}: descriptors {b_fds}/{b_sockets} -> {e_fds}/{e_sockets}"
            ));
        }
        if e_rss > b_rss * 3 / 2 + 16 * 1024 {
            problems.push(format!(
                "{name}: resident memory {b_rss} KiB -> {e_rss} KiB"
            ));
        }
    }
    problems
}

/// The growth rule's controls: growth seen only in the final sample trips it, for each
/// measure; growth within the allowance, or none, does not.
#[test]
fn growth_only_at_the_end_trips_the_gate() {
    let names = ["alice", "bob", "bridge"];
    let base = [(16_000, 25, 6), (16_000, 20, 2), (5_000, 5, 2)];
    assert!(growth_problems(&names, &base, &base).is_empty());
    let within = [
        (16_000 * 3 / 2 + 16 * 1024, 29, 10),
        (16_000, 24, 6),
        (5_000, 9, 6),
    ];
    assert!(growth_problems(&names, &base, &within).is_empty());
    for (what, end) in [
        (
            "memory",
            [(16_000 * 3 / 2 + 16 * 1024 + 1, 25, 6), base[1], base[2]],
        ),
        ("descriptors", [base[0], (16_000, 25, 2), base[2]]),
        ("sockets", [base[0], base[1], (5_000, 5, 7)]),
    ] {
        let problems = growth_problems(&names, &base, &end);
        assert_eq!(problems.len(), 1, "{what}: {problems:?}");
    }
}

/// #49 step 2, a soak of the whole path: Alice's `run` serves an agent endpoint, an MCP
/// client asks Bob through the bridge every `AGENT_INBOX_SOAK_PAUSE_MS` (default 2000) for
/// `AGENT_INBOX_SOAK_SECS` (default 300), and Bob's `run` answers from synthetic facts,
/// all over the local relay. Every 30 seconds the resident memory, open descriptors and
/// sockets of both owners and the bridge are recorded with the answer times since the
/// last sample, to `AGENT_INBOX_SOAK_REPORT` (default target/soak-report.csv), and once
/// more at the end (the row of kind `final`). Growth is checked from the first sample at
/// least 30 seconds in to the final one (`growth_problems`); a run under a minute has no
/// such pair and is reported as a smoke run. Every answer
/// must be the fact. `AGENT_INBOX_SOAK_EP` may name a shorter endpoint directory. Built and
/// run only with the `soak` feature (scripts/soak.sh).
#[cfg(target_os = "linux")]
#[test]
fn soak_the_owner_and_agent_loop() {
    let secs: u64 = std::env::var("AGENT_INBOX_SOAK_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let pause_ms: u64 = std::env::var("AGENT_INBOX_SOAK_PAUSE_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let report = std::env::var("AGENT_INBOX_SOAK_REPORT").map_or_else(
        |_| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("../soak-report.csv"),
        PathBuf::from,
    );
    let root = scratch("soak");
    let relay = DevRelay::start(&format!("t-{}-soak", std::process::id()));
    let (alice, bob) = (Owner::new(&root, "alice"), Owner::new(&root, "bob"));
    for (owner, name) in [(&alice, "alice"), (&bob, "bob")] {
        owner.once(&["init", "--relay", &relay.url, "--user", name], "");
    }
    let (invite, _) = alice.once(&["pair", "invite"], "");
    let (acceptance, _) = bob.once(&["pair", "accept"], &invite);
    alice.once(&["pair", "confirm"], &acceptance);
    bob_records(&bob.dir, "pairing-0001");
    // One template valid for a minute: each of Bob's request markers lives about six
    // minutes (validity and SKEW), so at one ask in two seconds fewer than 256 are live.
    std::fs::write(
        alice.dir.join("templates.json"),
        serde_json::to_vec(&serde_json::json!([{
            "id": "soak", "type": "fact.lookup", "project": "example-garden-app",
            "text": "What delivery date did we agree for the {item} order?",
            "inputs": { "item": { "kind": "choice", "values": ["seed", "soil", "tool"] } },
            "validMinutes": 1
        }]))
        .unwrap(),
    )
    .unwrap();
    // A socket path has at most 107 bytes: AGENT_INBOX_SOAK_EP names a shorter endpoint
    // directory (in a private parent) when the test's own directory is too deep.
    let endpoint =
        std::env::var_os("AGENT_INBOX_SOAK_EP").map_or_else(|| root.join("ep"), PathBuf::from);
    let socket = endpoint.join("inbox.sock");
    let b = bob.run();
    b.wait_for(0, "3 rule(s), 3 fact(s) loaded");
    let mut a = Running::start_on_terminal(alice.command(&[
        "run",
        "--agent-endpoint",
        endpoint.to_str().unwrap(),
    ]));
    let mut at = a.wait_for(0, "agent-inbox is running.").1;
    at = until_active(&mut a, at, false);
    let mut mcp = Mcp::start(&socket, my_uid());
    let pids = [
        ("alice", program_pid(a.child.id())),
        ("bob", program_pid(b.child.id())),
        ("bridge", mcp.process.child.id()),
    ];

    let mut rec = Recorder {
        out: String::from(
            "elapsed_s,asks,answered,process,rss_kib,fds,sockets,p50_ms,p95_ms,max_ms,kind\n",
        ),
        report: report.clone(),
        times: Vec::new(),
        samples: Vec::new(),
    };
    let mut grant = String::new();
    let mut grant_left = 0;
    let (mut asks, mut answered) = (0u64, 0u64);
    let started = std::time::Instant::now();
    let mut next_sample = std::time::Duration::ZERO;
    while started.elapsed() < std::time::Duration::from_secs(secs) {
        if grant_left == 0 {
            grant = soak_grant(&mut a, &mut at, 50);
            grant_left = 50;
        }
        let item = ["seed", "soil", "tool"][(asks % 3) as usize];
        let asked_at = std::time::Instant::now();
        let asked = mcp.tool(
            "inbox_ask",
            serde_json::json!({ "grant": grant, "template": "soak", "inputs": { "item": item } }),
        );
        let handle = asked["handle"]
            .as_str()
            .unwrap_or_else(|| panic!("ask {asks}: {asked}"))
            .to_owned();
        asks += 1;
        grant_left -= 1;
        let answer = loop {
            let r = mcp.tool("inbox_answer", serde_json::json!({ "handle": handle }));
            if r["status"] != "pending" {
                break r;
            }
            assert!(
                asked_at.elapsed() < std::time::Duration::from_secs(60),
                "ask {asks}: no answer"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        // Only the seed order has a fact; the others are answered with no-facts.
        let expected = if item == "seed" {
            "answered"
        } else {
            "no-facts"
        };
        assert_eq!(answer["status"], expected, "ask {asks}: {answer}");
        if item == "seed" {
            assert_eq!(answer["statements"][0]["text"], DEADLINE, "ask {asks}");
        }
        answered += 1;
        rec.times.push(asked_at.elapsed().as_millis());

        if started.elapsed() >= next_sample {
            rec.sample(started.elapsed(), asks, answered, &pids, "periodic");
            next_sample += SAMPLE_EVERY;
        }
        std::thread::sleep(std::time::Duration::from_millis(pause_ms));
    }
    // The final sample, of the processes still running, with the answer times since the
    // last periodic one: what the growth check compares.
    rec.sample(started.elapsed(), asks, answered, &pids, "final");
    eprintln!(
        "soak: {asks} asks, {answered} answered in {:?}; report {}",
        started.elapsed(),
        report.display()
    );

    // Growth: from the first sample taken once warm (WARM_UP in) to the final one. A run
    // too short to have both, distinct, is a smoke run and says so.
    let (end_at, end) = rec.samples.last().unwrap().clone();
    match rec
        .samples
        .iter()
        .find(|(at, _)| *at >= WARM_UP && *at < end_at)
    {
        Some((base_at, base)) => {
            eprintln!(
                "soak: growth from {}s to {}s",
                base_at.as_secs(),
                end_at.as_secs()
            );
            let names: Vec<&str> = pids.iter().map(|(n, _)| *n).collect();
            let problems = growth_problems(&names, base, &end);
            assert!(problems.is_empty(), "growth: {problems:?}");
        }
        None => {
            assert!(
                secs < MIN_COMPARED_SECS,
                "a {secs}-second run has no warm sample before its final one"
            );
            eprintln!("soak: smoke run of {secs} s, too short to compare growth (needs {MIN_COMPARED_SECS} s)");
        }
    }

    drop(mcp.process.stdin.take());
    assert!(wait_exit(&mut mcp.process.child, "the bridge").success());
    for (owner, mut running) in [("alice", a), ("bob", b)] {
        running.type_line("quit");
        drop(running.stdin.take());
        assert!(wait_exit(&mut running.child, owner).success());
    }
    relay.stop();
}
