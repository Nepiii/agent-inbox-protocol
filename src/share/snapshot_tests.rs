//! A snapshot read back and checked against its manifest, with synthetic revision folders
//! written by the test. How the inbox makes one is tested in `copy_tests.rs`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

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
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp/snapshot")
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
fn a_copy_changed_after_it_was_opened_gives_nothing_out() {
    let (r, s) = standard("changed");
    let path = r.dir.join("api/refunds.md");
    // Same size, so only the hash can tell.
    std::fs::write(&path, REFUNDS.replace("14", "99")).unwrap();
    assert_eq!(s.verified_span(0, 2, 2), Err(SpanError::Changed));
    // Replaced by a link to the very same bytes, or gone: the same.
    let same = r.dir.parent().unwrap().join("same.md");
    std::fs::write(&same, REFUNDS).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(s.verified_span(0, 2, 2), Err(SpanError::Changed));
    std::os::unix::fs::symlink(&same, &path).unwrap();
    assert_eq!(s.verified_span(0, 2, 2), Err(SpanError::Changed));
    // The right bytes back in a plain file: given out again.
    std::fs::remove_file(&path).unwrap();
    std::fs::copy(&same, &path).unwrap();
    assert_eq!(s.verified_span(0, 2, 2).unwrap(), s.read(0, 2, 2).unwrap());
}

#[test]
fn lines_and_spans() {
    let b = b"one\ntwo\nthree";
    let s = line_starts(b);
    assert_eq!(s, vec![0, 4, 8]);
    assert_eq!(&b[span_range(&s, b.len(), 1, 1)], b"one\n");
    assert_eq!(&b[span_range(&s, b.len(), 2, 3)], b"two\nthree");
    assert!(line_starts(b"").is_empty());
    assert_eq!(line_starts(b"a\n"), vec![0]);
}

#[test]
fn paths() {
    for ok in ["a", "a/b.md", "x y/z"] {
        assert!(valid_path(ok), "{ok}");
    }
    for bad in ["", "/a", "a/", "a//b", "./a", "a/../b", "..", "a\0b"] {
        assert!(!valid_path(bad), "{bad:?}");
    }
}
