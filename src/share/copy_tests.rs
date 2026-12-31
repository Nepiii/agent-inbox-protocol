use std::collections::BTreeMap;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;

/// A synthetic project beside an empty inbox folder. Removed with the value.
struct Place {
    root: PathBuf,
}

impl Place {
    fn new(name: &str) -> Place {
        Place::below(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp"),
            name,
        )
    }

    fn below(folder: &Path, name: &str) -> Place {
        let root = folder.join(format!("share-{name}-{}", std::process::id()));
        clear(&root);
        std::fs::create_dir_all(root.join("project/docs")).unwrap();
        std::fs::create_dir(root.join("inbox")).unwrap();
        Place { root }
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn inbox(&self) -> PathBuf {
        self.root.join("inbox")
    }

    fn put(&self, path: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let full = self.project().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, bytes).unwrap();
        full
    }

    fn docs(&self) -> Result<Staged, StageError> {
        stage(&self.project(), &Choice::ReadmeAndDocs, &self.inbox())
    }

    fn named(&self, paths: &[&str]) -> Result<Staged, StageError> {
        let paths = paths.iter().map(|p| p.to_string()).collect();
        stage(&self.project(), &Choice::Named(paths), &self.inbox())
    }

    /// Copies while `watch` changes the project under it.
    fn watched(&self, watch: &mut dyn FnMut(Step, &str)) -> Result<Staged, StageError> {
        stage_watched(
            &self.project(),
            &Choice::ReadmeAndDocs,
            &self.inbox(),
            None,
            watch,
        )
    }

    /// The names in the folder of all copies.
    fn copies(&self) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(self.inbox().join(SHARES)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = dir
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        clear(&self.root);
    }
}

fn clear(root: &Path) {
    if let (Ok(parent), Some(name)) = (fs::open_folder(root.parent().unwrap()), root.file_name()) {
        let _ = remove_tree(&parent, name);
    }
}

fn held(staged: &Staged) -> BTreeMap<String, Vec<u8>> {
    let all = staged.snapshot.list().into_iter().map(|f| {
        let bytes = match f.lines {
            0 => Vec::new(),
            n => staged.snapshot.verified_span(f.entry, 1, n).unwrap(),
        };
        (f.path, bytes)
    });
    all.collect()
}

fn paths(staged: &Staged) -> Vec<String> {
    held(staged).into_keys().collect()
}

fn left(staged: &Staged) -> Vec<(&str, Why)> {
    let all = staged.left_out.iter();
    all.map(|l| (l.path.as_str(), l.why)).collect()
}

fn refused(result: Result<Staged, StageError>) -> Why {
    match result {
        Err(StageError::Refused { why, .. }) => why,
        other => panic!("expected a refused file, got {other:?}"),
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

fn fifo(path: &Path) {
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `c` is NUL-terminated.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn readme_and_docs_are_copied_exactly_and_nothing_else() {
    let p = Place::new("exact");
    p.put("README.md", "# Synthetic\r\nTwo lines, día\n");
    p.put("CHANGELOG", "none yet");
    p.put("docs/empty.md", "");
    p.put("docs/deep/er/guide.rst", "Deep.\n");
    p.put("docs/logo.png", [0u8, 159, 146]);
    p.put("LICENSE", "not asked for\n");
    p.put("src/main.txt", "not asked for\n");
    let staged = p.docs().unwrap();
    let expected: BTreeMap<String, Vec<u8>> = [
        ("README.md", "# Synthetic\r\nTwo lines, día\n"),
        ("CHANGELOG", "none yet"),
        ("docs/empty.md", ""),
        ("docs/deep/er/guide.rst", "Deep.\n"),
    ]
    .map(|(k, v)| (k.to_owned(), v.as_bytes().to_vec()))
    .into();
    assert_eq!(held(&staged), expected);
    assert!(staged.left_out.is_empty(), "{:?}", staged.left_out);

    // Read-only on the disk, under a name that says nothing about the project.
    assert_eq!(p.copies(), [staged.revision.as_str()]);
    let shares = p.inbox().join(SHARES);
    let rev = shares.join(&staged.revision);
    assert_eq!(mode(&shares), 0o700);
    for (path, bits) in [
        ("", 0o700),
        ("manifest", 0o400),
        ("files", 0o700),
        ("files/docs/deep/er", 0o700),
        ("files/README.md", 0o400),
        ("files/docs/deep/er/guide.rst", 0o400),
    ] {
        assert_eq!(mode(&rev.join(path)), bits, "{path}");
    }

    // The owner's later change is not in the copy, and the copy opens by its digest.
    p.put("README.md", "changed\n");
    let again = open(&p.inbox(), &staged.revision, staged.snapshot.digest()).unwrap();
    assert_eq!(again.list(), staged.snapshot.list());
    assert_eq!(again.read(1, 1, 1).unwrap(), b"# Synthetic\r\n");
    // The same files give the same digest; other bytes another.
    p.put("README.md", "# Synthetic\r\nTwo lines, día\n");
    let same = p.docs().unwrap();
    assert_eq!(same.snapshot.digest(), staged.snapshot.digest());
    assert_ne!(same.revision, staged.revision);
    p.put("README.md", "# Synthetic\r\nTwo lines, dia\n");
    assert_ne!(p.docs().unwrap().snapshot.digest(), same.snapshot.digest());
}

#[test]
fn links_are_never_followed() {
    let p = Place::new("links");
    let outside = p.root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("private.md"), "synthetic secret\n").unwrap();
    p.put("docs/a.md", "real\n");
    symlink(outside.join("private.md"), p.project().join("README.md")).unwrap();
    symlink(&outside, p.project().join("docs/more")).unwrap();
    symlink("a.md", p.project().join("docs/b.md")).unwrap();
    symlink(&outside, p.project().join("doc")).unwrap();
    let staged = p.docs().unwrap();
    assert_eq!(paths(&staged), ["docs/a.md"]);
    let mut out = left(&staged);
    out.sort_by_key(|(path, _)| *path);
    let link = Why::Link;
    let expected = [
        ("README.md", link),
        ("doc", link),
        ("docs/b.md", link),
        ("docs/more", link),
    ];
    assert_eq!(out, expected);

    // By name it is refused, as a file and on the way.
    assert_eq!(refused(p.named(&["README.md"])), Why::Link);
    assert_eq!(refused(p.named(&["docs/more/private.md"])), Why::Link);
    // With nothing else to share, the owner still learns why.
    std::fs::remove_file(p.project().join("docs/a.md")).unwrap();
    let r = p.docs();
    assert!(
        matches!(&r, Err(StageError::Nothing(out)) if out.len() == 4),
        "{r:?}"
    );
    // And as the chosen folder itself.
    let to_project = p.root.join("to-project");
    symlink(p.project(), &to_project).unwrap();
    let r = stage(&to_project, &Choice::ReadmeAndDocs, &p.inbox());
    assert!(matches!(r, Err(StageError::Folder(_))), "{r:?}");
}

#[test]
fn a_path_cannot_leave_the_folder() {
    let p = Place::new("beneath");
    std::fs::write(p.root.join("private.md"), "synthetic secret\n").unwrap();
    p.put("a.md", "real\n");
    let absolute = p.root.join("private.md").into_os_string();
    let absolute = absolute.into_string().unwrap();
    for bad in [
        "../private.md",
        "docs/../../private.md",
        absolute.as_str(),
        ".",
        "",
        "a\0b",
    ] {
        refused(p.named(&[bad]));
    }
    assert_eq!(p.copies(), [""; 0]);
}

#[test]
fn pipes_sockets_and_folders_are_not_files() {
    // In the system's own temporary folder: a socket's path must be short.
    let p = Place::below(&std::env::temp_dir(), "kinds");
    p.put("docs/a.md", "real\n");
    fifo(&p.project().join("docs/pipe.md"));
    let socket = p.project().join("docs/s.md");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    std::fs::create_dir(p.project().join("README")).unwrap();
    let started = Instant::now();
    let staged = p.docs().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(paths(&staged), ["docs/a.md"]);
    let out = left(&staged);
    assert!(out.contains(&("docs/pipe.md", Why::NotAFile)), "{out:?}");
    assert!(out.contains(&("docs/s.md", Why::NotAFile)), "{out:?}");
    drop(listener);
    assert_eq!(refused(p.named(&["docs/pipe.md"])), Why::NotAFile);
    assert_eq!(refused(p.named(&["docs"])), Why::NotAFile);
    assert_eq!(refused(p.named(&["docs/a.md/b.md"])), Why::Missing);
    assert_eq!(refused(p.named(&["docs/none.md"])), Why::Missing);
}

/// The classifier on a real device, which only the system's own folder has.
#[test]
fn a_device_is_not_a_file() {
    let p = Place::new("device");
    let files = fs::open_folder(&p.inbox()).unwrap();
    let dev = fs::open_folder(Path::new("/dev")).unwrap();
    let mut steps = Vec::new();
    let mut watch = |step: Step, _: &str| steps.push(step);
    let mut import = Import {
        files: &files,
        entries: Vec::new(),
        left_out: Vec::new(),
        other_names: Vec::new(),
        beside: None,
        total: 0,
        names: 0,
        watch: &mut watch,
    };
    assert!(import.offered(&dev, "null".as_ref(), "null").is_none());
    let expected = LeftOut {
        path: "null".to_owned(),
        why: Why::NotAFile,
    };
    assert_eq!(import.left_out, [expected]);
    // It was opened to see what it is, and never taken for a file to read.
    assert_eq!(steps, [Step::Named]);
}

#[test]
fn names_of_secrets_are_never_opened() {
    let p = Place::new("secrets");
    let mut opened = Vec::new();
    p.put("docs/a.md", "real\n");
    for name in [
        "docs/.env",
        "docs/.hidden/a.md",
        "docs/secrets/a.md",
        "docs/credentials.md",
        "docs/server.pem",
        "docs/ID_RSA.txt",
        "readme.key",
    ] {
        p.put(name, "synthetic secret\n");
        let why = refused(p.named(&["docs/a.md", name]));
        assert!(matches!(why, Why::Hidden | Why::SecretName), "{name}");
    }
    let staged = p.watched(&mut |step, path| {
        if step == Step::Named {
            opened.push(path.to_owned());
        }
    });
    let staged = staged.unwrap();
    assert_eq!(paths(&staged), ["docs/a.md"]);
    assert_eq!(opened, ["docs", "docs/a.md"]);
    assert_eq!(staged.left_out.len(), 7, "{:?}", staged.left_out);
}

#[test]
fn only_text_is_copied() {
    let p = Place::new("text");
    p.put("docs/a.md", "real\n");
    p.put("docs/latin.md", b"caf\xe9\n");
    p.put("docs/nul.txt", b"a\0b");
    let locked = p.put("docs/locked.md", "x");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    // SAFETY: always succeeds and changes nothing.
    let root = unsafe { libc::geteuid() } == 0;
    let staged = p.docs().unwrap();
    let mut out = left(&staged);
    if !root {
        assert_eq!(out.remove(1), ("docs/locked.md", Why::Unreadable));
    }
    assert_eq!(
        out,
        [
            ("docs/latin.md", Why::NotText),
            ("docs/nul.txt", Why::NotText)
        ]
    );
    assert_eq!(refused(p.named(&["docs/latin.md"])), Why::NotText);
    // A name in the terminal's own language is a name: any file may be chosen by it.
    p.put("notes día", "by name\n");
    assert_eq!(paths(&p.named(&["notes día"]).unwrap()), ["notes día"]);
    // The same file twice is one file; none at all is nothing.
    assert_eq!(
        p.named(&["docs/a.md", "docs/a.md"]).unwrap().snapshot.len(),
        1
    );
    assert!(matches!(p.named(&[]), Err(StageError::Nothing(out)) if out.is_empty()));
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf8_is_left_out() {
    let p = Place::new("names");
    p.put("docs/a.md", "real\n");
    let odd = std::ffi::OsStr::from_bytes(b"b\xff.md");
    std::fs::write(p.project().join("docs").join(odd), "x").unwrap();
    std::fs::write(p.project().join("docs/c\u{1b}[2J.md"), "x").unwrap();
    let staged = p.docs().unwrap();
    assert_eq!(paths(&staged), ["docs/a.md"]);
    let odd = Why::OddName;
    assert_eq!(
        left(&staged),
        [("docs/b\u{fffd}.md", odd), ("docs/c\u{1b}[2J.md", odd)]
    );
}

/// A hard link is copied as the owner's own file, and named: it has another name somewhere.
#[test]
fn a_file_with_another_name_is_copied_and_named() {
    let p = Place::new("hard");
    std::fs::write(p.root.join("elsewhere.md"), "synthetic\n").unwrap();
    std::fs::hard_link(p.root.join("elsewhere.md"), p.project().join("README.md")).unwrap();
    let a = p.put("docs/a.md", "twice here\n");
    std::fs::hard_link(&a, p.project().join("docs/b.md")).unwrap();
    p.put("docs/one.md", "one name\n");
    // Not copied, so not named.
    std::fs::hard_link(&a, p.project().join("LICENSE")).unwrap();
    let staged = p.docs().unwrap();
    assert_eq!(staged.other_names, ["README.md", "docs/a.md", "docs/b.md"]);
    assert_eq!(paths(&staged).len(), 4);
    assert!(p.named(&["docs/one.md"]).unwrap().other_names.is_empty());
    // A name given to the file while it is read counts; so does one taken away.
    let one = p.project().join("docs/one.md");
    let mut reads = 0;
    let staged = p.watched(&mut |step, path| {
        if step == Step::Read && path == "docs/one.md" {
            reads += 1;
            if reads == 1 {
                std::fs::hard_link(&one, p.root.join("later.md")).unwrap();
            }
        }
    });
    let staged = staged.unwrap();
    assert!(staged.other_names.contains(&"docs/one.md".to_owned()));
    std::fs::remove_file(p.root.join("later.md")).unwrap();
    assert!(p.named(&["docs/one.md"]).unwrap().other_names.is_empty());
}

#[test]
fn a_file_that_changes_while_it_is_read_is_read_again_then_given_up() {
    let p = Place::new("changing");
    let file = p.put("README.md", "one\n");
    let mut reads = 0;
    let staged = p.watched(&mut |step, _| {
        if step == Step::Read {
            reads += 1;
            if reads == 1 {
                std::fs::write(&file, "two, longer\n").unwrap();
            }
        }
    });
    let staged = staged.unwrap();
    assert_eq!(held(&staged)["README.md"], b"two, longer\n");
    assert_eq!(reads, 2);

    // Made shorter, or rewritten with as many bytes: never a mix of two versions.
    for (old, new) in [("a longer text\n", "short\n"), ("one\n", "two\n")] {
        std::fs::write(&file, old).unwrap();
        // The file system's clock is coarse: a second write in one tick may look like none.
        std::thread::sleep(Duration::from_millis(50));
        let mut first = true;
        let staged = p.watched(&mut |step, _| {
            if step == Step::Read && std::mem::take(&mut first) {
                std::fs::write(&file, new).unwrap();
            }
        });
        assert_eq!(held(&staged.unwrap())["README.md"], new.as_bytes());
    }

    // Changed at each read: refused, and nothing of the copy is left.
    let before = p.copies();
    let mut n = 0;
    let r = p.watched(&mut |step, _| {
        if step == Step::Read {
            n += 1;
            std::fs::write(&file, "x".repeat(20 + n)).unwrap();
        }
    });
    assert!(
        matches!(&r, Err(StageError::Changing(path)) if path == "README.md"),
        "{r:?}"
    );
    assert_eq!(n, 2);
    assert_eq!(p.copies(), before);
}

#[test]
fn a_name_swapped_for_a_link_gives_nothing_of_what_the_link_points_to() {
    let p = Place::new("swapped");
    let secret = p.root.join("private.md");
    std::fs::write(&secret, "synthetic secret\n").unwrap();
    p.put("docs/a.md", "real\n");
    let file = p.put("docs/b.md", "opened\n");
    let swap = |now: Step| {
        let (file, secret) = (file.clone(), secret.clone());
        move |step: Step, path: &str| {
            if step == now && path == "docs/b.md" {
                std::fs::remove_file(&file).unwrap();
                symlink(&secret, &file).unwrap();
            }
        }
    };
    // Before it is opened: a link, left out.
    let staged = p.watched(&mut swap(Step::Named)).unwrap();
    assert_eq!(paths(&staged), ["docs/a.md"]);
    assert_eq!(left(&staged), [("docs/b.md", Why::Link)]);
    // After it is opened: the file that was opened, or a refusal, never the other.
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, "opened\n").unwrap();
    let staged = p.watched(&mut swap(Step::Opened)).unwrap();
    assert_eq!(held(&staged)["docs/b.md"], b"opened\n");

    // A folder on the way swapped the same way.
    let p = Place::new("swapped-folder");
    let outside = p.root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("c.md"), "synthetic secret\n").unwrap();
    p.put("README.md", "real\n");
    p.put("docs/in/c.md", "real\n");
    let inner = p.project().join("docs/in");
    let staged = p.watched(&mut |step, path| {
        if step == Step::Named && path == "docs/in" {
            std::fs::rename(&inner, p.root.join("moved")).unwrap();
            symlink(&outside, &inner).unwrap();
        }
    });
    let staged = staged.unwrap();
    assert_eq!(paths(&staged), ["README.md"]);
    assert_eq!(left(&staged), [("docs/in", Why::Link)]);
}

#[test]
fn the_limits_hold_while_copying() {
    let p = Place::new("limits");
    for i in 0..MAX_ENTRIES {
        p.put(&format!("docs/{i:03}.md"), "x\n");
    }
    assert_eq!(p.docs().unwrap().snapshot.len(), MAX_ENTRIES);
    p.put("docs/one-more.md", "x\n");
    let before = p.copies();
    let r = p.docs();
    assert!(matches!(r, Err(StageError::TooManyFiles)), "{r:?}");
    assert_eq!(p.copies(), before);

    let p = Place::new("bytes");
    let most = MAX_TOTAL_BYTES as usize;
    p.put("docs/a.md", "x".repeat(most - 10));
    let last = p.put("docs/b.md", "x".repeat(10));
    assert_eq!(p.docs().unwrap().snapshot.len(), 2);
    let before = p.copies();
    std::fs::write(&last, "x".repeat(11)).unwrap();
    let r = p.docs();
    assert!(matches!(r, Err(StageError::TooManyBytes)), "{r:?}");
    // Small when it was opened, large when it is read: the size asked first is not trusted.
    std::fs::write(&last, "x").unwrap();
    let r = p.watched(&mut |step, path| {
        if step == Step::Opened && path == "docs/b.md" {
            std::fs::write(&last, "x".repeat(11)).unwrap();
        }
    });
    assert!(matches!(r, Err(StageError::TooManyBytes)), "{r:?}");
    assert_eq!(p.copies(), before);
}

#[test]
fn a_folder_nested_too_deep_is_refused() {
    let p = Place::new("deep");
    p.put(&format!("docs/{}a.md", "d/".repeat(MAX_DEPTH - 1)), "x\n");
    assert_eq!(p.docs().unwrap().snapshot.len(), 1);
    p.put(&format!("docs/{}b.md", "d/".repeat(MAX_DEPTH)), "x\n");
    let r = p.docs();
    assert!(matches!(r, Err(StageError::TooManyNames)), "{r:?}");
    let all = fs::open_folder(&p.project()).unwrap();
    assert!(fs::names_in(&all, 0).is_err());
    assert_eq!(fs::names_in(&all, 1).unwrap(), ["docs"]);
    // Reading the names twice from one descriptor gives them twice.
    assert_eq!(fs::names_in(&all, 1).unwrap(), ["docs"]);
}

#[test]
fn the_inbox_itself_is_never_shared() {
    let p = Place::new("inbox");
    p.put("README.md", "real\n");
    let all = Choice::ReadmeAndDocs;
    std::fs::create_dir(p.inbox().join("docs")).unwrap();
    for (folder, inbox) in [
        (p.inbox(), p.inbox()),
        (p.root.clone(), p.inbox()),
        (p.inbox().join("docs"), p.inbox()),
        (p.project(), p.project().join("docs")),
    ] {
        let r = stage(&folder, &all, &inbox);
        assert!(matches!(r, Err(StageError::Inbox)), "{r:?}");
    }
    assert_eq!(p.copies(), [""; 0]);
}

#[test]
fn a_copy_altered_on_the_disk_does_not_open() {
    let p = Place::new("altered");
    p.put("README.md", "one\n");
    let staged = p.docs().unwrap();
    let (revision, digest) = (&staged.revision, staged.snapshot.digest());
    let other = "0".repeat(64);
    let r = open(&p.inbox(), revision, &other);
    assert!(matches!(r, Err(SnapshotError::ManifestDigest)), "{r:?}");
    for bad in [
        "../rev",
        "",
        "new-0",
        "rev-..",
        &format!("rev-{}", "A".repeat(32)),
    ] {
        assert!(open(&p.inbox(), bad, digest).is_err(), "{bad}");
        assert!(remove(&p.inbox(), bad).is_err(), "{bad}");
    }
    let file = p
        .inbox()
        .join(SHARES)
        .join(revision)
        .join("files/README.md");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&file, "two\n").unwrap();
    let r = open(&p.inbox(), revision, digest);
    assert!(matches!(r, Err(SnapshotError::Entry { .. })), "{r:?}");
    // Nor does what was open already give the new bytes out.
    let span = staged.snapshot.verified_span(0, 1, 1);
    assert_eq!(span, Err(super::super::snapshot::SpanError::Changed));
}

/// What proves another copy, and what proves nothing: only the first may end a share.
#[test]
fn a_copy_that_can_not_be_read_now_is_not_a_changed_one() {
    use super::super::fs::faults::while_failing;
    use super::super::snapshot::SpanError;
    let p = Place::new("unread");
    p.put("README.md", "one\n");
    p.put("docs/a.md", "two\n");
    let staged = p.docs().unwrap();
    let (revision, digest) = (staged.revision.clone(), staged.snapshot.digest().to_owned());
    let unread = || match open(&p.inbox(), &revision, &digest) {
        Err(e) => Some(e.unread()),
        Ok(_) => None,
    };
    let span = || staged.snapshot.verified_span(0, 1, 1).map(drop);
    // Refused alone says nothing of the cause: the permissions here are as they were.
    for errno in [
        libc::EMFILE,
        libc::ENFILE,
        libc::ENOMEM,
        libc::EIO,
        libc::EACCES,
    ] {
        assert_eq!(while_failing(errno, unread), Some(true), "{errno}");
        assert_eq!(
            while_failing(errno, span),
            Err(SpanError::Unread),
            "{errno}"
        );
    }
    for errno in [libc::ENOENT, libc::ELOOP, libc::ENOTDIR] {
        assert_eq!(while_failing(errno, unread), Some(false), "{errno}");
        assert_eq!(
            while_failing(errno, span),
            Err(SpanError::Changed),
            "{errno}"
        );
    }
    assert_eq!((unread(), span()), (None, Ok(())));

    // Other permissions, on anything in it, whether they shut the inbox out or let others in.
    let made = p.inbox().join(SHARES).join(&revision);
    for (name, modes) in [
        ("", [0o000, 0o755]),
        ("manifest", [0o000, 0o444]),
        ("files", [0o000, 0o750]),
        ("files/docs", [0o000, 0o701]),
        ("files/docs/a.md", [0o000, 0o440]),
    ] {
        let at = made.join(name);
        let before = std::fs::metadata(&at).unwrap().permissions();
        for mode in modes {
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(unread(), Some(false), "{name} {mode:o}");
        }
        std::fs::set_permissions(&at, before).unwrap();
        assert_eq!(unread(), None, "{name}");
    }
    std::fs::remove_file(made.join("files/docs/a.md")).unwrap();
    assert_eq!(unread(), Some(false), "a file that is gone");
}

#[test]
fn copies_are_removed_by_name_and_what_a_stop_left_is_swept() {
    let p = Place::new("sweep");
    sweep(&p.inbox(), &[]).unwrap();
    remove(&p.inbox(), &format!("rev-{}", "0".repeat(32))).unwrap();
    p.put("README.md", "one\n");
    p.put("docs/in/a.md", "one\n");
    let kept = p.docs().unwrap().revision;
    let gone = p.docs().unwrap().revision;
    let removed = p.docs().unwrap().revision;
    remove(&p.inbox(), &removed).unwrap();
    remove(&p.inbox(), &removed).unwrap();
    let shares = p.inbox().join(SHARES);
    // What a stopped copy leaves, with a link in it to something that must stay.
    let stopped = shares.join(format!("new-{}", "1".repeat(32)));
    std::fs::create_dir_all(stopped.join("files")).unwrap();
    std::fs::write(p.root.join("stays.md"), "stays\n").unwrap();
    symlink(&p.root, stopped.join("files/link")).unwrap();
    // And something nobody here made.
    std::fs::write(shares.join("new-notes"), "not ours\n").unwrap();
    assert!(p.copies().contains(&gone));
    sweep(&p.inbox(), &[&kept]).unwrap();
    let mut expected = vec!["new-notes".to_owned(), kept];
    expected.sort();
    assert_eq!(p.copies(), expected);
    assert!(p.root.join("stays.md").exists() && p.project().join("README.md").exists());
}

/// Its folders can be changed by their owner, so an entry can be replaced without its own
/// mode being in the way. Nothing that was put there is used, before or after an opening.
#[test]
fn an_entry_that_was_replaced_is_never_used() {
    let p = Place::new("replaced");
    p.put("README.md", "one\n");
    p.put("docs/in/a.md", "two\n");
    let other = p.root.join("other");
    std::fs::create_dir_all(other.join("in")).unwrap();
    std::fs::write(other.join("new.md"), "three\n").unwrap();
    std::fs::write(other.join("same.md"), "one\n").unwrap();
    std::fs::write(other.join("in/a.md"), "two\n").unwrap();
    type Replace<'a> = &'a dyn Fn(&Path);
    let replaced: [(&str, Replace); 3] = [
        ("another file", &|files| {
            std::fs::rename(other.join("new.md"), files.join("README.md")).unwrap();
        }),
        ("a link to the same text", &|files| {
            std::fs::remove_file(files.join("README.md")).unwrap();
            symlink(other.join("same.md"), files.join("README.md")).unwrap();
        }),
        ("a folder that is a link", &|files| {
            std::fs::remove_dir_all(files.join("docs")).unwrap();
            symlink(&other, files.join("docs")).unwrap();
        }),
    ];
    for (what, replace) in replaced {
        let staged = p.docs().unwrap();
        let (revision, digest) = (&staged.revision, staged.snapshot.digest());
        let made = p.inbox().join(SHARES).join(revision);
        let all = paths(&staged);
        let at = all.iter().position(|n| n == "README.md").unwrap();
        replace(&made.join("files"));
        let r = open(&p.inbox(), revision, digest);
        assert!(
            matches!(r, Err(SnapshotError::Entry { .. })),
            "{what}: {r:?}"
        );
        if what == "another file" || what == "a link to the same text" {
            assert!(
                staged.snapshot.verified_span(at as u32, 1, 1).is_err(),
                "{what}"
            );
        }
        // Removing it follows no link out of it.
        remove(&p.inbox(), revision).unwrap();
        assert!(!made.exists(), "{what}");
        assert!(other.join("same.md").exists() && other.join("in/a.md").exists());
    }
    // One that was added is not in what the owner said yes to: nothing lists or reads it.
    let staged = p.docs().unwrap();
    let made = p.inbox().join(SHARES).join(&staged.revision);
    std::fs::write(made.join("files/docs/more.md"), "four\n").unwrap();
    let again = open(&p.inbox(), &staged.revision, staged.snapshot.digest()).unwrap();
    assert_eq!(again.list(), staged.snapshot.list());
}

#[test]
fn the_inbox_s_folder_can_be_deleted_with_its_copies() {
    let p = Place::new("delete");
    p.put("README.md", "one\n");
    p.put("docs/deep/er/guide.md", "two\n");
    stage(&p.project(), &Choice::ReadmeAndDocs, &p.inbox()).unwrap();
    // What `rm -rf` does: no mode is changed first.
    std::fs::remove_dir_all(p.inbox()).unwrap();
    assert!(!p.inbox().exists());
}

/// What is beside README and docs is counted by its name and kind alone, and named only if the
/// name is clear in a list. None of it is opened: a file that cannot be read counts as well.
#[test]
fn what_is_beside_the_docs_is_counted_and_never_taken() {
    let p = Place::new("beside");
    p.put("README.md", "Read me.");
    p.put("docs/setup.md", "Set up.");
    let alone = p.docs().unwrap();
    let (_, none) = stage_docs(&p.project(), &p.inbox()).unwrap();
    assert_eq!((none.count, none.names.len()), (0, 0));

    let closed = p.put("tools.md", "Tools.");
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    p.put("seeds.txt", [0xff, 0x00]);
    for not_told in [
        ".hidden.md",
        "secrets.md",
        "id_rsa.txt",
        "picture.png",
        "run.sh",
        "Makefile",
        "two\nlines.md",
        "turn\u{202e}ed.md",
        "sub/below.md",
    ] {
        p.put(not_told, "Not told.");
    }
    std::fs::create_dir(p.project().join("folder.md")).unwrap();
    symlink(&closed, p.project().join("link.md")).unwrap();
    let mut pipe = std::process::Command::new("mkfifo");
    let pipe = crate::forkguard::output(pipe.arg(p.project().join("pipe.md")));
    assert!(pipe.unwrap().status.success());
    std::fs::write(
        p.project().join(OsStr::from_bytes(b"odd\xff.md")),
        "Not told.",
    )
    // Not every file system takes such a name.
    .ok();
    let told = |p: &Place| {
        let (staged, beside) = stage_docs(&p.project(), &p.inbox()).unwrap();
        let paths = |s: &Staged| {
            let all = s.left_out.iter().map(|l| l.path.clone());
            (s.snapshot.digest().to_owned(), all.collect::<Vec<_>>())
        };
        // The same copy, and the same as from `stage`, which has nothing to say of them.
        assert_eq!(staged.snapshot.digest(), alone.snapshot.digest());
        assert_eq!(paths(&staged), paths(&p.docs().unwrap()));
        assert!(!format!("{staged:?}").contains("tools"));
        (beside.count, beside.names)
    };
    assert_eq!(told(&p), (2, vec!["seeds.txt".into(), "tools.md".into()]));
    // Counted, but not clear in a list.
    p.put("a, b.md", "Beside.");
    assert_eq!(told(&p), (3, vec!["seeds.txt".into(), "tools.md".into()]));
    for more in ["b.md", "a.md", "z.md"] {
        p.put(more, "Beside.");
    }
    let first = ["a.md", "b.md", "seeds.txt"].map(str::to_owned).to_vec();
    assert_eq!(told(&p), (6, first));

    // Gone between the listing and the look at what it is.
    let mut beside = Beside::default();
    let folder = fs::open_folder(&p.project()).unwrap();
    beside.note(&folder, "gone.md");
    assert_eq!(beside.count, 0);
}
