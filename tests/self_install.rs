//! `agent-inbox self-install --to <dir>` (Decision 016, 3), with synthetic files in this
//! test's private scratch folders: the staged program installs itself, or refuses with
//! nothing installed and nothing of its own left behind.
//!
//! The program's own run (`agent-inbox self-install`) checks every folder from `/` down to
//! the destination's parent; a checkout's folders may be writable by its group, so the
//! steps the program runs are also exercised through
//! `selfinstall::install_checking_below`, which checks from the scratch folder down only.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agent_inbox::selfinstall::{install_checking_below, Refusal};

const PROGRAM: &str = env!("CARGO_BIN_EXE_agent-inbox");
const NOTICES: &[u8] = b"synthetic third-party notices\n";

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn me() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    n.sort();
    n
}

/// A staging folder as the installer leaves it: private (700), holding exactly
/// `agent-inbox` (a copy of `program`, 700) and `THIRD-PARTY-NOTICES`.
fn stage(root: &Path, program: &[u8]) -> PathBuf {
    let staged = root.join("staged");
    std::fs::create_dir(&staged).unwrap();
    chmod(&staged, 0o700);
    std::fs::write(staged.join("agent-inbox"), program).unwrap();
    chmod(&staged.join("agent-inbox"), 0o700);
    std::fs::write(staged.join("THIRD-PARTY-NOTICES"), NOTICES).unwrap();
    chmod(&staged.join("THIRD-PARTY-NOTICES"), 0o644);
    staged
}

fn real_program() -> Vec<u8> {
    std::fs::read(PROGRAM).unwrap()
}

fn script(body: &str) -> Vec<u8> {
    format!("#!/bin/sh\n{body}\n").into_bytes()
}

/// `agent-inbox self-install` run from `program`, its exit code, standard output and error.
fn run(program: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(program)
        .arg("self-install")
        .args(args)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A refusal of the program: exit 1, nothing on standard output, one line on standard
/// error ending in "nothing was installed [code]".
fn assert_refused(outcome: (Option<i32>, String, String), code: &str) -> String {
    let (exit, stdout, stderr) = outcome;
    assert_eq!(exit, Some(1), "{stderr}");
    assert_eq!(stdout, "");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(
        stderr.starts_with("agent-inbox: self-install: "),
        "{stderr}"
    );
    assert!(
        stderr.ends_with(&format!("nothing was installed [{code}]\n")),
        "{stderr}"
    );
    stderr
}

fn refused(r: Result<(), Refusal>, code: &str) -> String {
    let r = r.unwrap_err();
    assert_eq!(r.code, code, "{}", r.message);
    assert!(r.message.contains("nothing was installed"), "{}", r.message);
    r.message
}

/// The staged program installs exactly the two files, with the program 700, the notices
/// 600 and the folder 700, byte for byte; nothing else is left beside it, and the staged
/// folder is as it was.
#[test]
fn the_staged_program_installs_exactly_its_two_files() {
    let root = common::scratch("si-installs");
    let program = real_program();
    let staged = stage(&root, &program);
    let dest = root.join("aip");
    install_checking_below(
        &staged.join("agent-inbox"),
        &dest,
        &root,
        Duration::from_secs(60),
    )
    .unwrap();
    assert_eq!(names(&root), ["aip", "staged"]);
    assert_eq!(names(&dest), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
    assert_eq!(mode(&dest), 0o700);
    assert_eq!(mode(&dest.join("agent-inbox")), 0o700);
    assert_eq!(mode(&dest.join("THIRD-PARTY-NOTICES")), 0o600);
    assert!(std::fs::read(dest.join("agent-inbox")).unwrap() == program);
    assert_eq!(
        std::fs::read(dest.join("THIRD-PARTY-NOTICES")).unwrap(),
        NOTICES
    );
    assert_eq!(names(&staged), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
    // Again onto the same destination: refused, and what is there is not touched.
    let message = refused(
        install_checking_below(
            &staged.join("agent-inbox"),
            &dest,
            &root,
            Duration::from_secs(60),
        ),
        "destination-exists",
    );
    assert!(message.contains("exists already"), "{message}");
    assert_eq!(names(&root), ["aip", "staged"]);
    assert!(std::fs::read(dest.join("agent-inbox")).unwrap() == program);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The real program, run as the staged copy: each refusal prints one line and leaves
/// nothing; the install itself succeeds silently where every folder above the scratch
/// folder passes the check, and is refused as `parent-unsafe` where one does not (a
/// checkout writable by its group).
#[test]
fn the_program_installs_itself_only_as_the_staged_copy() {
    let root = common::scratch("si-program");
    let staged = stage(&root, &real_program());
    let copy = staged.join("agent-inbox");
    let dest = root.join("aip");
    let to = dest.to_str().unwrap();
    let left = |expected: &[&str]| assert_eq!(names(&root), expected);

    // Not the staged copy: the program where cargo built it.
    let e = assert_refused(run(Path::new(PROGRAM), &["--to", to]), "not-staged");
    assert!(
        e.contains("runs only as the program the installer staged"),
        "{e}"
    );
    left(&["staged"]);

    // The arguments: exactly --to and one plain absolute path.
    assert_refused(run(&copy, &[]), "usage");
    assert_refused(run(&copy, &["--to", to, "--dir", to]), "usage");
    assert_refused(run(&copy, &["--to", "aip"]), "destination-relative");
    assert_refused(run(&copy, &["--to", "~/aip"]), "destination-relative");
    assert_refused(
        run(&copy, &["--to", &format!("{}/../aip", staged.display())]),
        "destination-relative",
    );
    left(&["staged"]);

    // A destination that exists, a folder or a link, is never touched.
    std::fs::create_dir(root.join("there")).unwrap();
    std::fs::write(root.join("there/keep"), b"keep").unwrap();
    assert_refused(
        run(&copy, &["--to", root.join("there").to_str().unwrap()]),
        "destination-exists",
    );
    std::os::unix::fs::symlink("/nonexistent-target", root.join("link")).unwrap();
    assert_refused(
        run(&copy, &["--to", root.join("link").to_str().unwrap()]),
        "destination-exists",
    );
    assert_eq!(std::fs::read(root.join("there/keep")).unwrap(), b"keep");
    left(&["link", "staged", "there"]);
    std::fs::remove_dir_all(root.join("there")).unwrap();
    std::fs::remove_file(root.join("link")).unwrap();

    // A staging folder with a third file, or open to the group or others.
    std::fs::write(staged.join("extra"), b"x").unwrap();
    assert_refused(run(&copy, &["--to", to]), "not-staged");
    std::fs::remove_file(staged.join("extra")).unwrap();
    for open in [0o750, 0o705, 0o770] {
        chmod(&staged, open);
        let e = assert_refused(run(&copy, &["--to", to]), "not-staged");
        assert!(e.contains("not private"), "{e}");
    }
    chmod(&staged, 0o700);
    left(&["staged"]);

    // The install, as the program runs it: from / down.
    let ancestors_safe = agent_inbox::connect::check_directory(&root, me()).is_ok();
    let outcome = run(&copy, &["--to", to]);
    if ancestors_safe {
        assert_eq!(outcome, (Some(0), String::new(), String::new()));
        assert_eq!(names(&dest), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
        assert_eq!(mode(&dest.join("THIRD-PARTY-NOTICES")), 0o600);
        left(&["aip", "staged"]);
    } else {
        eprintln!(
            "a folder above {} may be written by others: the refusal is checked",
            root.display()
        );
        assert_refused(outcome, "parent-unsafe");
        left(&["staged"]);
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// A destination's parent that others may write in (by mode, or shared and sticky as
/// /tmp) is refused before anything is made.
#[test]
fn a_parent_others_may_write_in_is_refused() {
    let root = common::scratch("si-parent");
    let staged = stage(&root, &script("exit 0"));
    let open = root.join("open");
    std::fs::create_dir(&open).unwrap();
    for m in [0o777, 0o1777, 0o720, 0o702] {
        chmod(&open, m);
        let message = refused(
            install_checking_below(
                &staged.join("agent-inbox"),
                &open.join("aip"),
                &root,
                Duration::from_secs(5),
            ),
            "parent-unsafe",
        );
        assert!(message.contains(open.to_str().unwrap()), "{message}");
        assert!(names(&open).is_empty(), "{m:o}");
    }
    // A link on the way is refused too.
    chmod(&open, 0o700);
    std::os::unix::fs::symlink(&open, root.join("via")).unwrap();
    refused(
        install_checking_below(
            &staged.join("agent-inbox"),
            &root.join("via/aip"),
            &root,
            Duration::from_secs(5),
        ),
        "parent-unsafe",
    );
    assert!(names(&open).is_empty());
    assert_eq!(names(&root), ["open", "staged", "via"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The staged folder: exactly the two regular files, the program named agent-inbox and not
/// a link, the folder the person's own, 700 and not a link.
#[test]
fn only_the_staged_copy_installs() {
    let root = common::scratch("si-staged");
    let dest = root.join("aip");
    let go = |program: &Path| install_checking_below(program, &dest, &root, Duration::from_secs(5));
    let staged = stage(&root, &script("echo 'Usage: agent-inbox setup'"));
    // A link to the program, from elsewhere and as the program's own name.
    std::os::unix::fs::symlink(staged.join("agent-inbox"), root.join("agent-inbox")).unwrap();
    refused(go(&root.join("agent-inbox")), "not-staged");
    std::fs::remove_file(root.join("agent-inbox")).unwrap();
    // The staged folder reached through a link.
    std::os::unix::fs::symlink(&staged, root.join("linked")).unwrap();
    refused(go(&root.join("linked/agent-inbox")), "not-staged");
    std::fs::remove_file(root.join("linked")).unwrap();
    // Another name for the program.
    std::fs::rename(staged.join("agent-inbox"), staged.join("other")).unwrap();
    refused(go(&staged.join("other")), "not-staged");
    std::fs::rename(staged.join("other"), staged.join("agent-inbox")).unwrap();
    // The notices missing, a link, or a folder.
    let notices = staged.join("THIRD-PARTY-NOTICES");
    std::fs::remove_file(&notices).unwrap();
    refused(go(&staged.join("agent-inbox")), "not-staged");
    std::os::unix::fs::symlink("/nonexistent-notices", &notices).unwrap();
    refused(go(&staged.join("agent-inbox")), "not-staged");
    std::fs::remove_file(&notices).unwrap();
    std::fs::create_dir(&notices).unwrap();
    refused(go(&staged.join("agent-inbox")), "not-staged");
    std::fs::remove_dir(&notices).unwrap();
    // A second link to a staged file.
    std::fs::write(&notices, NOTICES).unwrap();
    std::fs::hard_link(&notices, root.join("hard")).unwrap();
    let message = refused(go(&staged.join("agent-inbox")), "not-staged");
    assert!(message.contains("other links"), "{message}");
    std::fs::remove_file(root.join("hard")).unwrap();
    // And with all of that put right, it installs.
    go(&staged.join("agent-inbox")).unwrap();
    assert_eq!(names(&dest), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
    assert_eq!(names(&root), ["aip", "staged"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// A copy that does not answer as expected (fails, answers something else, or does not
/// finish in time) is not published, and its staging folder is removed.
#[test]
fn a_copy_that_does_not_answer_is_not_published() {
    let root = common::scratch("si-smoke");
    let dest = root.join("aip");
    for (body, why) in [
        ("exit 1", "did not answer as expected"),
        (
            "echo 'Usage: agent-inbox setup'; exit 3",
            "did not answer as expected",
        ),
        ("echo 'something else'", "did not answer as expected"),
        ("exec sleep 30", "did not finish in time"),
    ] {
        let staged = stage(&root, &script(body));
        let started = Instant::now();
        let message = refused(
            install_checking_below(
                &staged.join("agent-inbox"),
                &dest,
                &root,
                Duration::from_secs(1),
            ),
            "smoke-failed",
        );
        assert!(message.contains(why), "{body}: {message}");
        assert!(started.elapsed() < Duration::from_secs(15), "{body}");
        assert_eq!(names(&root), ["staged"], "{body}");
        std::fs::remove_dir_all(&staged).unwrap();
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// The publish is exclusive: a destination made after the checks (here: before the rename
/// helper is called) is never replaced.
#[test]
fn the_publish_never_replaces_a_destination() {
    let root = common::scratch("si-publish");
    let src = root.join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::create_dir(root.join("aip")).unwrap();
    std::fs::write(root.join("aip/keep"), b"keep").unwrap();
    let e = agent_inbox::selfinstall::rename_noreplace(&src, &root.join("aip")).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(root.join("aip/keep")).unwrap(), b"keep");
    assert!(src.is_dir());
    std::fs::remove_dir_all(&root).unwrap();
}
