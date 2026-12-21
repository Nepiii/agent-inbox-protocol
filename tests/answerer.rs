//! The answerer's protocol and process boundary (Decision 017, layer 2), with synthetic
//! revision folders written by the test and a fake model route that records what it was
//! given. No model is called and nothing is staged from a real folder.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_inbox::answerer::snapshot::{manifest_bytes, manifest_digest, ManifestEntry, SpanError};
use agent_inbox::answerer::wire::{read_frame, write_frame, MAX_FRAME};
use agent_inbox::answerer::{
    ask_unboxed, ask_with_hooks, serve, BoundaryStep, Bounds, Ended, ModelFailure, ModelRequest,
    ModelRoute, Outcome, Snapshot, SnapshotError, TestHooks,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const PROGRAM: &str = env!("CARGO_BIN_EXE_agent-inbox");

const REFUNDS: &str =
    "# Refunds\nRefunds are paid within 14 days.\nAsk support for a refund form.\n";
const GUIDE: &str = "Shipping takes 3 days.\nReturns need a receipt.\n";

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
        .join("answerer")
        .join(format!("{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Revision {
    dir: PathBuf,
    manifest: Vec<u8>,
    digest: String,
}

/// A revision folder holding `files`, and its manifest, as staging would make them.
fn revision(name: &str, files: &[(&str, &str)]) -> Revision {
    let dir = scratch(name).join("rev");
    std::fs::create_dir_all(&dir).unwrap();
    let mut entries = Vec::new();
    for (path, text) in files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, text).unwrap();
        entries.push(ManifestEntry {
            path: path.to_string(),
            size: text.len() as u64,
            sha256: sha(text.as_bytes()),
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = manifest_bytes(&entries);
    let digest = manifest_digest(&manifest);
    Revision {
        dir,
        manifest,
        digest,
    }
}

fn standard(name: &str) -> (Revision, Snapshot) {
    let r = revision(name, &[("api/refunds.md", REFUNDS), ("guide.txt", GUIDE)]);
    let s = Snapshot::load(&r.dir, &r.manifest, &r.digest).unwrap();
    (r, s)
}

type During = Arc<Mutex<Option<Box<dyn FnMut() + Send>>>>;
/// What the fd test saw of one answerer process: pid, descriptors, environment, arguments.
#[cfg(target_os = "linux")]
type Seen = Arc<Mutex<Vec<(u32, Vec<(String, String)>, Vec<u8>, Vec<u8>)>>>;

/// The model route of the tests: records each request, answers with canned text.
#[derive(Clone)]
struct Fake {
    calls: Arc<Mutex<Vec<ModelRequest>>>,
    reply: String,
    delay: Duration,
    during: During,
}

impl Fake {
    fn new() -> Self {
        Fake {
            calls: Arc::default(),
            reply: "The passages say refunds take 14 days.".into(),
            delay: Duration::ZERO,
            during: Arc::default(),
        }
    }

    fn calls(&self) -> Vec<ModelRequest> {
        self.calls.lock().unwrap().clone()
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
        std::thread::sleep(self.delay);
        Ok(self.reply.clone())
    }
}

// ---------------------------------------------------------------------------------------
// The snapshot

#[test]
fn a_snapshot_loads_verified_and_reads_exact_spans() {
    let (r, s) = standard("loads");
    assert_eq!(s.digest(), r.digest);
    let listed = s.list();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].path, "api/refunds.md");
    assert_eq!(listed[0].size, REFUNDS.len() as u64);
    assert_eq!(listed[0].lines, 3);
    assert_eq!(listed[1].path, "guide.txt");
    assert_eq!(listed[1].lines, 2);

    assert_eq!(
        s.read(0, 2, 2).unwrap(),
        b"Refunds are paid within 14 days.\n"
    );
    assert_eq!(s.read(0, 1, 3).unwrap(), REFUNDS.as_bytes());
    assert_eq!(s.read(1, 2, 2).unwrap(), b"Returns need a receipt.\n");
    assert_eq!(s.verified_span(0, 2, 3).unwrap(), s.read(0, 2, 3).unwrap());
    for (e, f, l) in [
        (0, 0, 1),
        (0, 2, 1),
        (0, 1, 4),
        (0, 4, 4),
        (2, 1, 1),
        (u32::MAX, 1, 1),
    ] {
        assert_eq!(s.read(e, f, l), Err(SpanError::OutOfRange), "{e} {f} {l}");
        assert_eq!(s.verified_span(e, f, l), Err(SpanError::OutOfRange));
    }
}

#[test]
fn a_search_returns_bounded_matching_spans() {
    let (_r, s) = standard("search");
    let hits = s.search(&["REFUND".into(), "days".into()], 20);
    // Line 2 holds both words; then lines 1 and 3 and the guide's first line hold one.
    assert_eq!((hits[0].entry, hits[0].first, hits[0].score), (0, 2, 2));
    assert_eq!(
        hits.iter()
            .map(|h| (h.entry, h.first, h.score))
            .collect::<Vec<_>>(),
        vec![(0, 2, 2), (0, 1, 1), (0, 3, 1), (1, 1, 1)]
    );
    assert!(hits.iter().all(|h| h.first == h.last));
    assert_eq!(s.search(&["refund".into()], 1).len(), 1);
    assert!(s.search(&["absent".into()], 20).is_empty());
}

fn entry_refused(result: Result<Snapshot, SnapshotError>) -> String {
    match result {
        Err(SnapshotError::Entry { why, .. }) => why.to_owned(),
        other => panic!("expected an entry refusal, got {other:?}"),
    }
}

#[test]
fn a_symbolic_link_entry_is_refused() {
    let r = revision("symlink", &[("a.md", "real\n")]);
    let outside = r.dir.parent().unwrap().join("outside.md");
    std::fs::write(&outside, "secret\n").unwrap();
    std::os::unix::fs::symlink(&outside, r.dir.join("b.md")).unwrap();
    let entries = vec![
        ManifestEntry {
            path: "a.md".into(),
            size: 5,
            sha256: sha(b"real\n"),
        },
        ManifestEntry {
            path: "b.md".into(),
            size: 7,
            sha256: sha(b"secret\n"),
        },
    ];
    let m = manifest_bytes(&entries);
    let why = entry_refused(Snapshot::load(&r.dir, &m, &manifest_digest(&m)));
    assert_eq!(why, "is a symbolic link");

    // A symbolic link as a folder on the way is not followed either.
    let r = revision("symlink-dir", &[]);
    let real = r.dir.parent().unwrap().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("c.md"), "secret\n").unwrap();
    std::os::unix::fs::symlink(&real, r.dir.join("d")).unwrap();
    let m = manifest_bytes(&[ManifestEntry {
        path: "d/c.md".into(),
        size: 7,
        sha256: sha(b"secret\n"),
    }]);
    entry_refused(Snapshot::load(&r.dir, &m, &manifest_digest(&m)));

    // And a symbolic link as the revision folder itself.
    let r = revision("symlink-root", &[("a.md", "real\n")]);
    let link = r.dir.parent().unwrap().join("rev-link");
    std::os::unix::fs::symlink(&r.dir, &link).unwrap();
    assert!(matches!(
        Snapshot::load(&link, &r.manifest, &r.digest),
        Err(SnapshotError::Folder(_))
    ));
}

#[test]
fn a_non_regular_entry_is_refused_without_hanging() {
    let r = revision("fifo", &[]);
    let fifo = r.dir.join("pipe");
    let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `c` is NUL-terminated.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    std::fs::create_dir(r.dir.join("folder")).unwrap();
    for name in ["pipe", "folder"] {
        let m = manifest_bytes(&[ManifestEntry {
            path: name.into(),
            size: 0,
            sha256: sha(b""),
        }]);
        let started = Instant::now();
        let why = entry_refused(Snapshot::load(&r.dir, &m, &manifest_digest(&m)));
        assert_eq!(why, "is not a regular file", "{name}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

#[test]
fn a_file_that_differs_from_the_manifest_is_refused() {
    let r = revision("differs", &[("a.md", "one\n")]);
    // Same size, other bytes.
    std::fs::write(r.dir.join("a.md"), "two\n").unwrap();
    let why = entry_refused(Snapshot::load(&r.dir, &r.manifest, &r.digest));
    assert_eq!(why, "does not match the manifest's SHA-256");
    // Another size.
    std::fs::write(r.dir.join("a.md"), "one more\n").unwrap();
    let why = entry_refused(Snapshot::load(&r.dir, &r.manifest, &r.digest));
    assert_eq!(why, "does not have the manifest's size");
    // A file missing.
    std::fs::remove_file(r.dir.join("a.md")).unwrap();
    entry_refused(Snapshot::load(&r.dir, &r.manifest, &r.digest));
}

#[test]
fn a_manifest_whose_digest_differs_is_refused() {
    let r = revision("digest", &[("a.md", "one\n")]);
    let other = "0".repeat(64);
    assert!(matches!(
        Snapshot::load(&r.dir, &r.manifest, &other),
        Err(SnapshotError::ManifestDigest)
    ));
    // A manifest replaced with another one (another digest) under the admitted digest.
    let replaced = manifest_bytes(&[ManifestEntry {
        path: "a.md".into(),
        size: 4,
        sha256: sha(b"one\n"),
    }]);
    let mut altered = replaced.clone();
    altered.extend_from_slice(b" ");
    assert!(matches!(
        Snapshot::load(&r.dir, &altered, &r.digest),
        Err(SnapshotError::ManifestDigest)
    ));
    // A manifest that matches its own digest but is not canonical, has an unknown member,
    // or lists entries out of order: refused.
    for text in [
        r#"{ "entries":[],"v":1}"#.to_owned(),
        r#"{"entries":[],"extra":1,"v":1}"#.to_owned(),
        format!(
            r#"{{"entries":[{{"path":"b","sha256":"{0}","size":0}},{{"path":"a","sha256":"{0}","size":0}}],"v":1}}"#,
            sha(b"")
        ),
        format!(
            r#"{{"entries":[{{"path":"../a","sha256":"{0}","size":0}}],"v":1}}"#,
            sha(b"")
        ),
    ] {
        let d = manifest_digest(text.as_bytes());
        assert!(
            Snapshot::load(&r.dir, text.as_bytes(), &d).is_err(),
            "{text}"
        );
    }
}

#[test]
fn a_copy_changed_after_load_is_caught_at_the_send_boundary() {
    let (r, s) = standard("changed");
    let path = r.dir.join("api/refunds.md");
    // Same size, so only the hash can tell.
    let changed = REFUNDS.replace("14", "99");
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all(changed.as_bytes())
        .unwrap();
    assert_eq!(s.verified_span(0, 2, 2), Err(SpanError::Changed));

    let fake = Fake::new();
    let (outcome, calls) = converse(
        &s,
        Bounds::default(),
        || true,
        &fake,
        |a| {
            a.question();
            a.ask(json!({"op":"consult","spans":[{"entry":0,"first":2,"last":2}]}));
        },
    );
    assert_eq!(outcome, Outcome::Ended(Ended::SnapshotChanged));
    assert!(calls.is_empty());
}

// ---------------------------------------------------------------------------------------
// The protocol, with an in-process fake answerer

/// The answerer's end of the socketpair, driven by the test.
struct Answerer(UnixStream);

impl Answerer {
    fn raw(&mut self, bytes: &[u8]) {
        let _ = self.0.write_all(bytes);
    }

    fn send(&mut self, body: &[u8]) {
        let _ = write_frame(&mut self.0, body);
    }

    fn receive(&mut self) -> Option<Value> {
        read_frame(&mut self.0)
            .ok()
            .map(|b| serde_json::from_slice(&b).unwrap())
    }

    fn question(&mut self) -> String {
        let q = self.receive().expect("the question");
        assert_eq!(q["reply"], "question");
        q["text"].as_str().unwrap().to_owned()
    }

    fn ask(&mut self, request: Value) -> Option<Value> {
        self.send(request.to_string().as_bytes());
        self.receive()
    }
}

const QUESTION: &str = "How long do refunds take?";

/// Serves QUESTION on one end while `script` drives the other end, in its own thread.
fn converse(
    snapshot: &Snapshot,
    bounds: Bounds,
    admitted: impl FnMut() -> bool,
    fake: &Fake,
    script: impl FnOnce(&mut Answerer) + Send + 'static,
) -> (Outcome, Vec<ModelRequest>) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    converse_on(ours, theirs, snapshot, bounds, admitted, fake, script)
}

/// [`converse`] on a socketpair the test has prepared.
fn converse_on(
    ours: UnixStream,
    theirs: UnixStream,
    snapshot: &Snapshot,
    bounds: Bounds,
    admitted: impl FnMut() -> bool,
    fake: &Fake,
    script: impl FnOnce(&mut Answerer) + Send + 'static,
) -> (Outcome, Vec<ModelRequest>) {
    let (outcome, calls, _) =
        converse_timed(ours, theirs, snapshot, bounds, admitted, fake, script);
    (outcome, calls)
}

/// [`converse_on`], also giving the moment `serve` returned: what a deadline governs. The
/// test's own answerer may still be draining what the kernel had buffered for it after that
/// (more on macOS, whose socket buffers are larger), which is not the inbox's time.
fn converse_timed(
    mut ours: UnixStream,
    theirs: UnixStream,
    snapshot: &Snapshot,
    bounds: Bounds,
    mut admitted: impl FnMut() -> bool,
    fake: &Fake,
    script: impl FnOnce(&mut Answerer) + Send + 'static,
) -> (Outcome, Vec<ModelRequest>, Instant) {
    let driver = std::thread::spawn(move || {
        let mut a = Answerer(theirs);
        script(&mut a);
        // The answerer is done: whatever follows, the inbox has closed, or closes now.
        let _ = a.0.shutdown(std::net::Shutdown::Write);
        let mut rest = Vec::new();
        let _ = a.0.read_to_end(&mut rest);
    });
    let mut route = fake.clone();
    let deadline = Instant::now() + bounds.total_time;
    let outcome = serve(
        &mut ours,
        QUESTION,
        snapshot,
        &mut route,
        &mut admitted,
        &bounds,
        deadline,
    );
    let served = Instant::now();
    drop(ours);
    driver.join().unwrap();
    (outcome, fake.calls(), served)
}

fn cite(entry: u32, first: u32, last: u32) -> Value {
    json!({"entry": entry, "first": first, "last": last})
}

#[test]
fn every_allowed_request_works() {
    let (_r, s) = standard("allowed");
    let fake = Fake::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let (outcome, calls) = converse(
        &s,
        Bounds::default(),
        || true,
        &fake,
        move |a| {
            let mut seen = Vec::new();
            seen.push(json!(a.question()));
            seen.push(a.ask(json!({"op":"list"})).unwrap());
            seen.push(
                a.ask(json!({"op":"read","entry":0,"first":2,"last":2}))
                    .unwrap(),
            );
            seen.push(a.ask(json!({"op":"search","words":["refund"]})).unwrap());
            seen.push(
                a.ask(json!({"op":"consult","spans":[cite(0, 2, 2)]}))
                    .unwrap(),
            );
            a.send(
                json!({"op":"answer","sentences":[
                    {"text":"Refunds are paid within 14 days.","cites":[cite(0, 2, 2)]}
                ]})
                .to_string()
                .as_bytes(),
            );
            *record.lock().unwrap() = seen;
        },
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0], QUESTION);
    assert_eq!(seen[1]["reply"], "list");
    assert_eq!(
        seen[1]["entries"][0],
        json!({"entry":0,"path":"api/refunds.md","size":REFUNDS.len(),"lines":3})
    );
    assert_eq!(
        seen[2],
        json!({"reply":"read","text":"Refunds are paid within 14 days.\n"})
    );
    assert_eq!(seen[3]["reply"], "search");
    assert_eq!(seen[3]["hits"].as_array().unwrap().len(), 3);
    assert_eq!(
        seen[4],
        json!({"reply":"consult","text":"The passages say refunds take 14 days."})
    );
    assert_eq!(calls.len(), 1);
    let Outcome::Answer(candidate) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(candidate.manifest, s.digest());
    assert_eq!(candidate.sentences.len(), 1);
    let c = &candidate.sentences[0].cites[0];
    assert_eq!(
        (c.entry, c.path.as_str(), c.first, c.last, c.text.as_str()),
        (
            0,
            "api/refunds.md",
            2,
            2,
            "Refunds are paid within 14 days.\n"
        )
    );
}

#[test]
fn reads_and_consults_outside_the_manifest_are_refused() {
    let (_r, s) = standard("outside");
    let fake = Fake::new();
    let replies = Arc::new(Mutex::new(Vec::new()));
    let record = replies.clone();
    let (outcome, calls) = converse(
        &s,
        Bounds::default(),
        || true,
        &fake,
        move |a| {
            a.question();
            let mut r = Vec::new();
            r.push(a.ask(json!({"op":"read","entry":7,"first":1,"last":1})));
            r.push(a.ask(json!({"op":"read","entry":0,"first":3,"last":4})));
            r.push(a.ask(json!({"op":"consult","spans":[cite(7, 1, 1)]})));
            r.push(a.ask(json!({"op":"consult","spans":[cite(0, 1, 1), cite(1, 3, 3)]})));
            r.push(a.ask(json!({"op":"consult","spans":[cite(0, 0, 1)]})));
            r.push(a.ask(json!({"op":"consult","spans":[]})));
            a.send(br#"{"op":"answer","sentences":[]}"#);
            *record.lock().unwrap() = r;
        },
    );
    for reply in replies.lock().unwrap().iter() {
        assert_eq!(
            reply.as_ref().unwrap(),
            &json!({"reply":"refused","why":"out-of-range"})
        );
    }
    assert!(calls.is_empty(), "no model call for a refused consult");
    assert!(matches!(outcome, Outcome::Answer(c) if c.sentences.is_empty()));
}

/// Runs one script that ends the question, and returns why. No model call is allowed.
fn ends(name: &str, bounds: Bounds, script: impl FnOnce(&mut Answerer) + Send + 'static) -> Ended {
    let (_r, s) = standard(name);
    let fake = Fake::new();
    let (outcome, calls) = converse(&s, bounds, || true, &fake, script);
    assert!(calls.is_empty(), "{name}: a model call was made");
    match outcome {
        Outcome::Ended(why) => why,
        other => panic!("{name}: {other:?}"),
    }
}

fn frame(text: &str) -> impl FnOnce(&mut Answerer) + Send + 'static {
    let text = text.to_owned();
    move |a| {
        a.question();
        a.send(text.as_bytes());
    }
}

#[test]
fn unknown_requests_end_the_question() {
    for text in [
        r#"{"op":"exec","command":"sh"}"#,
        r#"{"op":"prompt","text":"say this"}"#,
        r#"{"op":"LIST"}"#,
    ] {
        assert_eq!(
            ends("unknown", Bounds::default(), frame(text)),
            Ended::UnknownRequest,
            "{text}"
        );
    }
}

#[test]
fn an_extra_or_missing_member_ends_the_question() {
    for text in [
        r#"{"op":"list","extra":1}"#,
        r#"{"op":"read","entry":0,"first":1,"last":1,"path":"/etc/passwd"}"#,
        r#"{"op":"read","entry":0,"first":1}"#,
        r#"{"op":"read","entry":-1,"first":1,"last":1}"#,
        r#"{"op":"read","entry":"0","first":1,"last":1}"#,
        r#"{"op":"search","words":["a"],"limit":100}"#,
        r#"{"op":"consult","spans":[{"entry":0,"first":1,"last":1}],"text":"say this"}"#,
        r#"{"op":"consult","spans":[{"entry":0,"first":1,"last":1,"text":"say this"}]}"#,
        r#"{"op":"consult","spans":[],"spans":[]}"#,
        r#"{"op":"answer","sentences":[{"text":"x","cites":[],"note":1}]}"#,
        r#"{"spans":[]}"#,
        r#"[1,2]"#,
        r#"{"op":5}"#,
    ] {
        assert_eq!(
            ends("extra", Bounds::default(), frame(text)),
            Ended::Malformed,
            "{text}"
        );
    }
}

#[test]
fn broken_frames_end_the_question() {
    let over = (MAX_FRAME as u32 + 1).to_be_bytes();
    assert_eq!(
        ends("oversized", Bounds::default(), move |a| {
            a.question();
            a.raw(&over);
            a.raw(&[b' '; 64]);
        }),
        Ended::Oversized
    );
    assert_eq!(
        ends("empty", Bounds::default(), |a| {
            a.question();
            a.raw(&[0, 0, 0, 0]);
        }),
        Ended::Oversized
    );
    assert_eq!(
        ends("truncated-body", Bounds::default(), |a| {
            a.question();
            a.raw(&100u32.to_be_bytes());
            a.raw(br#"{"op":"#);
            let _ = a.0.shutdown(std::net::Shutdown::Write);
        }),
        Ended::Truncated
    );
    assert_eq!(
        ends("truncated-head", Bounds::default(), |a| {
            a.question();
            a.raw(&[0, 0]);
            let _ = a.0.shutdown(std::net::Shutdown::Write);
        }),
        Ended::Truncated
    );
    assert_eq!(
        ends("not-json", Bounds::default(), frame("list please")),
        Ended::NotJson
    );
    assert_eq!(
        ends("not-utf8", Bounds::default(), |a| {
            a.question();
            a.send(&[b'"', 0xff, 0xfe, b'"']);
        }),
        Ended::NotJson
    );
    assert_eq!(
        ends("closed", Bounds::default(), |a| {
            a.question();
        }),
        Ended::Closed
    );
}

#[test]
fn every_bound_ends_the_question() {
    let b = Bounds {
        model_bytes: 100,
        ..Bounds::default()
    };
    assert_eq!(
        ends("bytes", b, |a| {
            a.question();
            a.ask(json!({"op":"consult","spans":[cite(0, 1, 3)]}));
        }),
        Ended::ModelBytesLimit
    );
    let b = Bounds {
        spans_per_consult: 1,
        ..Bounds::default()
    };
    assert_eq!(
        ends("spans", b, |a| {
            a.question();
            a.ask(json!({"op":"consult","spans":[cite(0, 1, 1), cite(0, 2, 2)]}));
        }),
        Ended::SpanLimit
    );
    let b = Bounds {
        span_lines: 2,
        ..Bounds::default()
    };
    assert_eq!(
        ends("lines", b, |a| {
            a.question();
            a.ask(json!({"op":"read","entry":0,"first":1,"last":3}));
        }),
        Ended::SpanLimit
    );
    let b = Bounds {
        search_words: 1,
        ..Bounds::default()
    };
    assert_eq!(
        ends("words", b, |a| {
            a.question();
            a.ask(json!({"op":"search","words":["a","b"]}));
        }),
        Ended::SearchLimit
    );
    let b = Bounds {
        sentences: 1,
        ..Bounds::default()
    };
    assert_eq!(
        ends("sentences", b, |a| {
            a.question();
            a.ask(json!({"op":"answer","sentences":[
                {"text":"a","cites":[cite(0, 1, 1)]},
                {"text":"b","cites":[cite(0, 2, 2)]}
            ]}));
        }),
        Ended::SentenceLimit
    );
    let b = Bounds {
        requests: 2,
        ..Bounds::default()
    };
    assert_eq!(
        ends("requests", b, |a| {
            a.question();
            for _ in 0..3 {
                a.ask(json!({"op":"list"}));
            }
        }),
        Ended::RequestLimit
    );
    let b = Bounds {
        total_time: Duration::from_millis(300),
        ..Bounds::default()
    };
    let started = Instant::now();
    assert_eq!(
        ends("time", b, |a| {
            a.question();
            std::thread::sleep(Duration::from_secs(2));
        }),
        Ended::TimedOut
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

// The question's deadline is one instant for all of its I/O: progress inside a frame, a
// byte at a time, does not extend it.

/// The slack allowed past the deadline for the question to end and the test's peer to stop.
const SLACK: Duration = Duration::from_millis(500);

#[test]
fn a_frame_trickled_a_byte_at_a_time_ends_at_the_deadline() {
    let total = Duration::from_millis(500);
    let b = Bounds {
        total_time: total,
        ..Bounds::default()
    };
    let started = Instant::now();
    let why = ends("trickle", b, |a| {
        a.question();
        // A valid request, padded to 104 bytes in all: 5 seconds at one byte per 50 ms,
        // each byte well inside any one read's wait.
        let body = format!("{:<100}", r#"{"op":"list"}"#);
        let mut bytes = (body.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(body.as_bytes());
        for byte in bytes {
            if a.0.write_all(&[byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let took = started.elapsed();
    assert_eq!(why, Ended::TimedOut);
    assert!(took >= total, "{took:?}");
    assert!(took < total + SLACK, "{took:?}");
}

/// A file of 200 lines of 299 characters: one `read` of all of it is a reply of about 60 kB.
fn big(name: &str) -> (Revision, Snapshot) {
    let line = format!("{}\n", "x".repeat(299));
    let text = line.repeat(200);
    let r = revision(name, &[("big.txt", text.as_str())]);
    let s = Snapshot::load(&r.dir, &r.manifest, &r.digest).unwrap();
    (r, s)
}

#[test]
fn a_reply_read_slowly_ends_at_the_deadline() {
    let (_r, s) = big("slow-reader");
    let (ours, theirs) = UnixStream::pair().unwrap();
    // The smallest send buffer, so the reply cannot be queued at once.
    let size: libc::c_int = 4096;
    // SAFETY: `size` is a c_int, as SO_SNDBUF expects.
    let r = unsafe {
        libc::setsockopt(
            std::os::fd::AsRawFd::as_raw_fd(&ours),
            libc::SOL_SOCKET,
            libc::SO_SNDBUF,
            (&size as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    assert_eq!(r, 0);
    let total = Duration::from_millis(600);
    let bounds = Bounds {
        total_time: total,
        ..Bounds::default()
    };
    let fake = Fake::new();
    let started = Instant::now();
    let (outcome, _, served) = converse_timed(
        ours,
        theirs,
        &s,
        bounds,
        || true,
        &fake,
        |a| {
            a.question();
            a.send(
                json!({"op":"read","entry":0,"first":1,"last":200})
                    .to_string()
                    .as_bytes(),
            );
            // 256 bytes per 20 ms: about 5 seconds for the reply, each read well inside any
            // one write's wait. At most 10 seconds in all.
            let mut buf = [0u8; 256];
            for _ in 0..500 {
                match a.0.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        },
    );
    // Up to when the inbox gave up: the test's answerer then drains what the kernel holds.
    let took = served - started;
    assert_eq!(outcome, Outcome::Ended(Ended::TimedOut));
    assert!(took >= total, "{took:?}");
    assert!(took < total + SLACK, "{took:?}");
}

#[test]
fn an_answer_that_arrives_after_the_deadline_is_refused() {
    let total = Duration::from_millis(300);
    let b = Bounds {
        total_time: total,
        ..Bounds::default()
    };
    let started = Instant::now();
    let why = ends("late-answer", b, move |a| {
        a.question();
        std::thread::sleep(total + Duration::from_millis(30));
        a.send(
            json!({"op":"answer","sentences":[{"text":"x","cites":[cite(0, 1, 1)]}]})
                .to_string()
                .as_bytes(),
        );
    });
    let took = started.elapsed();
    assert_eq!(why, Ended::TimedOut);
    assert!(took < total + SLACK, "{took:?}");
}

#[test]
fn the_call_budget_stops_the_question_before_the_next_call() {
    let (_r, s) = standard("calls");
    let fake = Fake::new();
    let bounds = Bounds {
        consults: 2,
        ..Bounds::default()
    };
    let (outcome, calls) = converse(
        &s,
        bounds,
        || true,
        &fake,
        |a| {
            a.question();
            for _ in 0..3 {
                a.ask(json!({"op":"consult","spans":[cite(0, 2, 2)]}));
            }
        },
    );
    assert_eq!(outcome, Outcome::Ended(Ended::ConsultLimit));
    assert_eq!(calls.len(), 2);
}

#[test]
fn a_question_no_longer_admitted_stops_before_the_next_call() {
    let (_r, s) = standard("admitted");
    let fake = Fake::new();
    let (outcome, calls) = converse(
        &s,
        Bounds::default(),
        || false,
        &fake,
        |a| {
            a.question();
            a.ask(json!({"op":"consult","spans":[cite(0, 2, 2)]}));
        },
    );
    assert_eq!(outcome, Outcome::Ended(Ended::NotAdmitted));
    assert!(calls.is_empty());

    // Admitted for the first call only.
    let fake = Fake::new();
    let mut left = 1;
    let admitted = move || {
        let ok = left > 0;
        left -= 1;
        ok
    };
    let (outcome, calls) = converse(&s, Bounds::default(), admitted, &fake, |a| {
        a.question();
        a.ask(json!({"op":"consult","spans":[cite(0, 2, 2)]}));
        a.ask(json!({"op":"consult","spans":[cite(0, 3, 3)]}));
    });
    assert_eq!(outcome, Outcome::Ended(Ended::NotAdmitted));
    assert_eq!(calls.len(), 1);
}

#[test]
fn the_model_gets_only_the_question_and_the_snapshots_bytes() {
    let (_r, s) = standard("only");
    let fake = Fake::new();
    let (_outcome, calls) = converse(
        &s,
        Bounds::default(),
        || true,
        &fake,
        |a| {
            a.question();
            // Text of the answerer's own, everywhere it can put some.
            a.ask(json!({"op":"search","words":["zzcanary1"]}));
            a.ask(json!({"op":"consult","spans":[cite(0, 2, 3), cite(1, 1, 1)]}));
            a.ask(
                json!({"op":"answer","sentences":[{"text":"zzcanary2","cites":[cite(0, 2, 2)]}]}),
            );
        },
    );
    assert_eq!(calls.len(), 1);
    let request = &calls[0];
    assert_eq!(request.question, QUESTION);
    assert_eq!(request.instructions, agent_inbox::answerer::INSTRUCTIONS);
    let texts: Vec<(&str, u32, u32, &str)> = request
        .passages
        .iter()
        .map(|p| (p.path.as_str(), p.first, p.last, p.text.as_str()))
        .collect();
    assert_eq!(
        texts,
        vec![
            (
                "api/refunds.md",
                2,
                3,
                "Refunds are paid within 14 days.\nAsk support for a refund form.\n"
            ),
            ("guide.txt", 1, 1, "Shipping takes 3 days.\n"),
        ]
    );
    let rendered = request.render();
    assert!(!rendered.contains("zzcanary"));
    // Everything in the rendered request is accounted for: the instructions, the
    // question, and the passages with their provenance.
    let value: Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(value["question_from_the_other_side"], QUESTION);
    assert_eq!(value.as_object().unwrap().len(), 3);
}

#[test]
fn an_answer_with_a_bad_citation_is_refused() {
    for (name, cites) in [
        ("no-entry", json!([cite(9, 1, 1)])),
        ("line-zero", json!([cite(0, 0, 1)])),
        ("past-end", json!([cite(1, 2, 3)])),
        ("reversed", json!([cite(0, 3, 2)])),
        ("one-bad", json!([cite(0, 1, 1), cite(1, 5, 5)])),
    ] {
        let script = move |a: &mut Answerer| {
            a.question();
            a.ask(json!({"op":"answer","sentences":[{"text":"x","cites":cites}]}));
        };
        assert_eq!(
            ends(name, Bounds::default(), script),
            Ended::BadCitation,
            "{name}"
        );
    }
    for (name, sentence) in [
        ("no-cites", json!({"text":"x","cites":[]})),
        ("empty", json!({"text":"  ","cites":[cite(0, 1, 1)]})),
    ] {
        let script = move |a: &mut Answerer| {
            a.question();
            a.ask(json!({"op":"answer","sentences":[sentence]}));
        };
        assert_eq!(
            ends(name, Bounds::default(), script),
            Ended::BadSentence,
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// End to end: the real program in its answerer mode

/// One spawning test at a time, so that a test looking at the answerer's process sees only
/// its own.
static SPAWNING: Mutex<()> = Mutex::new(());

fn spawning() -> std::sync::MutexGuard<'static, ()> {
    SPAWNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The process is gone: reaped, not a zombie.
fn reaped(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[test]
fn the_answerer_answers_with_cited_quotes() {
    let _one = spawning();
    let (_r, s) = standard("e2e");
    let mut fake = Fake::new();
    let run = ask_unboxed(
        Path::new(PROGRAM),
        "How long do refunds take?",
        &s,
        &mut fake,
        &mut || true,
        &Bounds::default(),
    );
    let Outcome::Answer(candidate) = &run.outcome else {
        panic!("{:?}", run.outcome)
    };
    // The deterministic answerer: the best spans for "how", "long", "refunds", "take",
    // consulted once, then each quoted and cited.
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].question, "How long do refunds take?");
    assert!(!candidate.sentences.is_empty());
    for sentence in &candidate.sentences {
        assert_eq!(sentence.cites.len(), 1);
        let c = &sentence.cites[0];
        assert_eq!(sentence.text, c.text.trim());
        assert_eq!(c.text.as_bytes(), s.read(c.entry, c.first, c.last).unwrap());
    }
    assert_eq!(
        candidate.sentences[0].cites[0].path, "api/refunds.md",
        "{candidate:?}"
    );
    assert!(reaped(run.pid.unwrap()));
}

#[test]
fn a_slow_model_times_the_question_out_and_the_child_is_reaped() {
    let _one = spawning();
    let (_r, s) = standard("e2e-slow");
    let mut fake = Fake::new();
    fake.delay = Duration::from_millis(1500);
    let bounds = Bounds {
        total_time: Duration::from_millis(700),
        ..Bounds::default()
    };
    let run = ask_unboxed(
        Path::new(PROGRAM),
        "How long do refunds take?",
        &s,
        &mut fake,
        &mut || true,
        &bounds,
    );
    assert_eq!(run.outcome, Outcome::Ended(Ended::TimedOut));
    assert!(reaped(run.pid.unwrap()));
}

#[test]
fn a_silent_child_is_killed_at_the_limit_and_reaped() {
    let _one = spawning();
    let (_r, s) = standard("e2e-silent");
    let dir = scratch("silent");
    let program = dir.join("silent.sh");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let mut fake = Fake::new();
    let bounds = Bounds {
        total_time: Duration::from_millis(500),
        ..Bounds::default()
    };
    let started = Instant::now();
    let run = ask_unboxed(&program, QUESTION, &s, &mut fake, &mut || true, &bounds);
    // A child that never reports ready ends the question at the limit, with nothing sent.
    assert_eq!(run.outcome, Outcome::Ended(Ended::ReadyTimedOut));
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(reaped(run.pid.unwrap()));
    assert!(fake.calls().is_empty());
}

#[test]
fn the_answerer_refuses_a_descriptor_that_is_not_its_socket() {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let _one = spawning();
    let run = |fd: &str, setup: Option<std::os::fd::RawFd>| {
        let mut c = Command::new(PROGRAM);
        c.args(["__answerer", "--fd", fd])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(from) = setup {
            let to: std::os::fd::RawFd = fd.parse().unwrap();
            // SAFETY: dup2 is async-signal-safe; it gives the child `from` at `to`.
            unsafe {
                c.pre_exec(move || {
                    if libc::dup2(from, to) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let out = c.output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // Nothing at that number.
    let (ok, err) = run("57", None);
    assert!(!ok);
    assert!(err.contains("not the answerer's socket"), "{err}");
    // A regular file.
    let file = std::fs::File::open(PROGRAM).unwrap();
    let (ok, err) = run("57", Some(std::os::fd::AsRawFd::as_raw_fd(&file)));
    assert!(!ok);
    assert!(err.contains("not the answerer's socket"), "{err}");
    // A datagram socket.
    let (d, _other) = std::os::unix::net::UnixDatagram::pair().unwrap();
    let (ok, err) = run("57", Some(std::os::fd::AsRawFd::as_raw_fd(&d)));
    assert!(!ok);
    assert!(err.contains("not the answerer's socket"), "{err}");
    // Standard descriptors and malformed numbers.
    for fd in ["0", "2", "-1", "x"] {
        let (ok, _) = run(fd, None);
        assert!(!ok, "{fd}");
    }
}

#[test]
fn the_hidden_mode_is_not_in_the_usage() {
    let out = std::process::Command::new(PROGRAM)
        .args(["--help", "--json"])
        .env_clear()
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("answerer"));
    let out = std::process::Command::new(PROGRAM)
        .arg("--help")
        .env_clear()
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("answerer"));
}

/// The answerer processes started by this test process.
#[cfg(target_os = "linux")]
fn answerer_children() -> Vec<u32> {
    let me = std::process::id();
    let mut found = Vec::new();
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some(after) = stat.rsplit_once(')').map(|(_, a)| a.to_owned()) else {
            continue;
        };
        let ppid: u32 = after
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        if ppid == me && cmdline.windows(10).any(|w| w == b"__answerer") {
            found.push(pid);
        }
    }
    found
}

#[cfg(target_os = "linux")]
#[test]
fn the_answerer_holds_only_its_socket_and_the_standard_descriptors() {
    let _one = spawning();
    let (_r, s) = standard("e2e-fds");
    // A descriptor of this process that is not close-on-exec: the child must not keep it.
    let file = std::fs::File::open(PROGRAM).unwrap();
    // SAFETY: dup of an open descriptor; the copy has no close-on-exec flag.
    let leaked = unsafe { libc::dup(std::os::fd::AsRawFd::as_raw_fd(&file)) };
    assert!(leaked > 2);
    let seen: Seen = Arc::default();
    let record = seen.clone();
    let mut fake = Fake::new();
    *fake.during.lock().unwrap() = Some(Box::new(move || {
        // The child is waiting for the model's reply here, past its start.
        for pid in answerer_children() {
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
            record.lock().unwrap().push((pid, fds, environ, cmdline));
        }
    }));
    let run = ask_unboxed(
        Path::new(PROGRAM),
        "How long do refunds take?",
        &s,
        &mut fake,
        &mut || true,
        &Bounds::default(),
    );
    // SAFETY: closing the descriptor duplicated above.
    unsafe { libc::close(leaked) };
    assert!(
        matches!(run.outcome, Outcome::Answer(_)),
        "{:?}",
        run.outcome
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "exactly one answerer process");
    let (pid, fds, environ, cmdline) = &seen[0];
    assert_eq!(Some(*pid), run.pid);
    let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
    let socket = String::from_utf8_lossy(args[3]).into_owned();
    assert_eq!(args[1..4], [&b"__answerer"[..], b"--fd", socket.as_bytes()]);
    let names: Vec<&str> = fds.iter().map(|(n, _)| n.as_str()).collect();
    let mut expected = vec!["0", "1", "2", socket.as_str()];
    expected.sort();
    assert_eq!(names, expected, "{fds:?}");
    for (n, target) in fds {
        if n == &socket {
            assert!(target.starts_with("socket:"), "{n}: {target}");
        } else {
            assert_eq!(target, "/dev/null", "{n}");
        }
    }
    assert!(environ.is_empty(), "the environment is empty");
    assert!(reaped(*pid));
}

#[test]
fn a_failed_descriptor_boundary_starts_nothing() {
    let _one = spawning();
    let (_r, s) = standard("e2e-boundary-fails");
    for step in [BoundaryStep::MarkAll, BoundaryStep::ClearSocket] {
        let report = scratch("boundary-fails").join("fds");
        let mut fake = Fake::new();
        let run = ask_with_hooks(
            Path::new(PROGRAM),
            QUESTION,
            &s,
            &mut fake,
            &mut || true,
            &Bounds::default(),
            &TestHooks {
                report_fds: Some(report.clone()),
                fail: Some(step),
                ..TestHooks::default()
            },
        );
        assert_eq!(run.outcome, Outcome::Ended(Ended::StartFailed), "{step:?}");
        assert_eq!(run.pid, None, "{step:?}");
        // Never executed: the program's first act would have been the report.
        assert!(!report.exists(), "{step:?}");
        assert!(fake.calls().is_empty());
    }
}

/// The soft descriptor limit of this process, set for the life of the value.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct SoftLimit(libc::rlimit);

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for SoftLimit {
    fn drop(&mut self) {
        // SAFETY: restoring the limit read before.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) };
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn no_descriptor_but_the_socket_crosses_exec() {
    use std::os::fd::{AsRawFd, RawFd};
    let _one = spawning();
    let (_r, s) = standard("e2e-exec-fds");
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
    let report = scratch("exec-fds").join("fds");
    let mut fake = Fake::new();
    let started = Instant::now();
    let run = ask_with_hooks(
        Path::new(PROGRAM),
        QUESTION,
        &s,
        &mut fake,
        &mut || true,
        &Bounds::default(),
        &TestHooks {
            report_fds: Some(report.clone()),
            fail: None,
            ..TestHooks::default()
        },
    );
    let took = started.elapsed();
    drop(lowered);
    drop(raised);
    // SAFETY: closing the descriptors duplicated above.
    unsafe {
        libc::close(low);
        libc::close(high);
    }
    assert!(
        matches!(run.outcome, Outcome::Answer(_)),
        "{:?}",
        run.outcome
    );
    assert!(took < Duration::from_secs(10), "{took:?}");
    // What the answerer held at its first instruction, before it closed anything. On
    // Linux the listing of /proc/self/fd holds one descriptor of its own, identified by its
    // target, and only that one is left out. On macOS the kernel lists them (proc_pidinfo)
    // without opening any, so nothing is left out.
    let pid = run.pid.unwrap();
    let listing = if cfg!(target_os = "linux") {
        format!("/proc/{pid}/fd")
    } else {
        "\u{0}none".to_owned()
    };
    let report = std::fs::read_to_string(&report).unwrap();
    let held: Vec<(RawFd, &str)> = report
        .lines()
        .map(|l| {
            let (n, target) = l.split_once('\t').unwrap();
            (n.parse().unwrap(), target)
        })
        .filter(|(_, target)| *target != listing)
        .collect();
    let numbers: Vec<RawFd> = held.iter().map(|(n, _)| *n).collect();
    assert!(!numbers.contains(&low), "{report}");
    assert!(!numbers.contains(&high), "{report}");
    assert_eq!(held.len(), 4, "{report}");
    for (n, target) in &held {
        match n {
            0..=2 => assert_eq!(*target, "/dev/null", "{report}"),
            _ => assert!(target.starts_with("socket:"), "{report}"),
        }
    }
    assert!(reaped(pid));
}
