//! `agent-inbox self-install --to <dir> --program-sha256 <hex> --notices-sha256 <hex>`
//! (Decision 016, 3), with synthetic files in this test's private scratch folders: the
//! staged program installs itself, or refuses with nothing installed and nothing of its
//! own left behind, and nothing it did not make removed.
//!
//! The program's own run (`agent-inbox self-install`) checks every folder from `/` down to
//! the destination's parent; a checkout's folders may be writable by its group, so the
//! steps the program runs are also exercised through
//! `selfinstall::install_checking_below`, which checks from the scratch folder down only,
//! and lets a test act between the steps.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agent_inbox::selfinstall::{install_checking_below, Refusal, Request, Step};
use sha2::{Digest, Sha256};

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

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn hex(digest: [u8; 32]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A staging folder as the installer leaves it: private (700), holding exactly
/// `agent-inbox` (`program`, 700) and `THIRD-PARTY-NOTICES`.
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

/// The request for `dest`, pinning `program` and the synthetic notices.
fn request(dest: &Path, program: &[u8]) -> Request {
    Request {
        to: dest.to_owned(),
        program_sha256: sha(program),
        notices_sha256: sha(NOTICES),
    }
}

fn real_program() -> Vec<u8> {
    std::fs::read(PROGRAM).unwrap()
}

fn script(body: &str) -> Vec<u8> {
    format!("#!/bin/sh\n{body}\n").into_bytes()
}

/// A program that answers as agent-inbox does.
fn answering() -> Vec<u8> {
    script("echo 'Usage: agent-inbox setup'")
}

fn nothing(_: Step, _: &Path) {}

fn go(
    staged: &Path,
    request: &Request,
    root: &Path,
    hook: &dyn Fn(Step, &Path),
) -> Result<(), Refusal> {
    install_checking_below(
        &staged.join("agent-inbox"),
        request,
        root,
        Duration::from_secs(60),
        hook,
    )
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

/// `setfacl` with these arguments, if the tool and the file system allow it.
#[cfg(target_os = "linux")]
fn setfacl(args: &[&str]) -> bool {
    Command::new("setfacl")
        .args(args)
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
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
    go(&staged, &request(&dest, &program), &root, &nothing).unwrap();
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
        go(&staged, &request(&dest, &program), &root, &nothing),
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
    let program = real_program();
    let staged = stage(&root, &program);
    let copy = staged.join("agent-inbox");
    let dest = root.join("aip");
    let to = dest.to_str().unwrap();
    let p = hex(sha(&program));
    let n = hex(sha(NOTICES));
    let with = |to: &str| {
        vec![
            "--to".to_owned(),
            to.to_owned(),
            "--program-sha256".into(),
            p.clone(),
            "--notices-sha256".into(),
            n.clone(),
        ]
    };
    let call = |args: &[String]| run(&copy, &args.iter().map(String::as_str).collect::<Vec<_>>());
    let left = |expected: &[&str]| assert_eq!(names(&root), expected);

    // Not the staged copy: the program where cargo built it.
    let e = assert_refused(
        run(
            Path::new(PROGRAM),
            &with(to).iter().map(String::as_str).collect::<Vec<_>>(),
        ),
        "not-staged",
    );
    assert!(
        e.contains("runs only as the program the installer staged"),
        "{e}"
    );
    left(&["staged"]);

    // The arguments: --to, and both digests, each well-formed.
    assert_refused(run(&copy, &[]), "usage");
    assert_refused(run(&copy, &["--to", to]), "usage");
    assert_refused(run(&copy, &["--to", to, "--program-sha256", &p]), "usage");
    assert_refused(run(&copy, &["--to", to, "--notices-sha256", &n]), "usage");
    let upper = p.to_uppercase();
    assert_refused(
        run(
            &copy,
            &[
                "--to",
                to,
                "--program-sha256",
                &upper,
                "--notices-sha256",
                &n,
            ],
        ),
        "usage",
    );
    assert_refused(
        run(
            &copy,
            &[
                "--to",
                to,
                "--program-sha256",
                &p,
                "--notices-sha256",
                &n[..63],
            ],
        ),
        "usage",
    );
    let mut extra = with(to);
    extra.extend(["--dir".to_owned(), to.to_owned()]);
    assert_refused(call(&extra), "usage");
    assert_refused(call(&with("aip")), "destination-relative");
    assert_refused(call(&with("~/aip")), "destination-relative");
    assert_refused(
        call(&with(&format!("{}/../aip", staged.display()))),
        "destination-relative",
    );
    left(&["staged"]);

    // A destination that exists, a folder or a link, is never touched.
    std::fs::create_dir(root.join("there")).unwrap();
    std::fs::write(root.join("there/keep"), b"keep").unwrap();
    assert_refused(
        call(&with(root.join("there").to_str().unwrap())),
        "destination-exists",
    );
    std::os::unix::fs::symlink("/nonexistent-target", root.join("link")).unwrap();
    assert_refused(
        call(&with(root.join("link").to_str().unwrap())),
        "destination-exists",
    );
    assert_eq!(std::fs::read(root.join("there/keep")).unwrap(), b"keep");
    left(&["link", "staged", "there"]);
    std::fs::remove_dir_all(root.join("there")).unwrap();
    std::fs::remove_file(root.join("link")).unwrap();

    // A staging folder with a third file, or open to the group or others.
    std::fs::write(staged.join("extra"), b"x").unwrap();
    assert_refused(call(&with(to)), "not-staged");
    std::fs::remove_file(staged.join("extra")).unwrap();
    for open in [0o750, 0o705, 0o770] {
        chmod(&staged, open);
        let e = assert_refused(call(&with(to)), "not-staged");
        assert!(e.contains("not private"), "{e}");
    }
    chmod(&staged, 0o700);
    left(&["staged"]);

    // The install, as the program runs it: from / down.
    let ancestors_safe = agent_inbox::connect::check_directory(&root, me()).is_ok();
    let outcome = call(&with(to));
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

/// Bytes that differ from the pinned SHA-256, even at the same length, in the program or
/// in the notices, are refused before the copy is run, and the copy is removed.
#[test]
fn bytes_other_than_the_pinned_ones_are_refused() {
    let root = common::scratch("si-digest");
    let dest = root.join("aip");
    let ran = root.join("ran");
    let program = script(&format!("touch '{}'", ran.display()));
    // The program changed, same length.
    let staged = stage(&root, &program);
    let mut changed = program.clone();
    let last = changed.len() - 2;
    changed[last] ^= 0x01;
    std::fs::write(staged.join("agent-inbox"), &changed).unwrap();
    let message = refused(
        go(&staged, &request(&dest, &program), &root, &nothing),
        "member-digest",
    );
    assert!(message.contains("agent-inbox"), "{message}");
    assert_eq!(names(&root), ["staged"]);
    // The notices changed, same length.
    std::fs::write(staged.join("agent-inbox"), &program).unwrap();
    let mut notices = NOTICES.to_vec();
    notices[0] ^= 0x01;
    std::fs::write(staged.join("THIRD-PARTY-NOTICES"), &notices).unwrap();
    let message = refused(
        go(&staged, &request(&dest, &program), &root, &nothing),
        "member-digest",
    );
    assert!(message.contains("THIRD-PARTY-NOTICES"), "{message}");
    assert_eq!(names(&root), ["staged"]);
    assert!(!ran.exists(), "a copy that did not match was run");
    std::fs::remove_dir_all(&root).unwrap();
}

/// A destination's parent that others may write in (by mode, or shared and sticky as
/// /tmp) is refused before anything is made.
#[test]
fn a_parent_others_may_write_in_is_refused() {
    let root = common::scratch("si-parent");
    let program = answering();
    let staged = stage(&root, &program);
    let open = root.join("open");
    std::fs::create_dir(&open).unwrap();
    for m in [0o777, 0o1777, 0o720, 0o702] {
        chmod(&open, m);
        let message = refused(
            go(
                &staged,
                &request(&open.join("aip"), &program),
                &root,
                &nothing,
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
        go(
            &staged,
            &request(&root.join("via/aip"), &program),
            &root,
            &nothing,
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
    let program = answering();
    let req = request(&dest, &program);
    let try_from = |program: &Path| {
        install_checking_below(program, &req, &root, Duration::from_secs(5), &nothing)
    };
    let staged = stage(&root, &program);
    // A link to the program, from elsewhere and as the program's own name.
    std::os::unix::fs::symlink(staged.join("agent-inbox"), root.join("agent-inbox")).unwrap();
    refused(try_from(&root.join("agent-inbox")), "not-staged");
    std::fs::remove_file(root.join("agent-inbox")).unwrap();
    // The staged folder reached through a link.
    std::os::unix::fs::symlink(&staged, root.join("linked")).unwrap();
    refused(try_from(&root.join("linked/agent-inbox")), "not-staged");
    std::fs::remove_file(root.join("linked")).unwrap();
    // Another name for the program.
    std::fs::rename(staged.join("agent-inbox"), staged.join("other")).unwrap();
    refused(try_from(&staged.join("other")), "not-staged");
    std::fs::rename(staged.join("other"), staged.join("agent-inbox")).unwrap();
    // The notices missing, a link, or a folder.
    let notices = staged.join("THIRD-PARTY-NOTICES");
    std::fs::remove_file(&notices).unwrap();
    refused(try_from(&staged.join("agent-inbox")), "not-staged");
    std::os::unix::fs::symlink("/nonexistent-notices", &notices).unwrap();
    refused(try_from(&staged.join("agent-inbox")), "not-staged");
    std::fs::remove_file(&notices).unwrap();
    std::fs::create_dir(&notices).unwrap();
    refused(try_from(&staged.join("agent-inbox")), "not-staged");
    std::fs::remove_dir(&notices).unwrap();
    // A second link to a staged file.
    std::fs::write(&notices, NOTICES).unwrap();
    std::fs::hard_link(&notices, root.join("hard")).unwrap();
    let message = refused(try_from(&staged.join("agent-inbox")), "not-staged");
    assert!(message.contains("other links"), "{message}");
    std::fs::remove_file(root.join("hard")).unwrap();
    // And with all of that put right, it installs.
    try_from(&staged.join("agent-inbox")).unwrap();
    assert_eq!(names(&dest), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
    assert_eq!(names(&root), ["aip", "staged"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Linux: an access-control entry that grants another user anything, on the staged folder
/// (access or default list) or on a staged file, refuses it even when the mode is private;
/// so does one the destination's parent would pass on to the new staging folder. Skipped
/// where `setfacl` or the file system's lists are not available.
#[cfg(target_os = "linux")]
#[test]
fn an_access_control_entry_for_someone_else_is_refused() {
    let root = common::scratch("si-acl");
    let program = answering();
    let staged = stage(&root, &program);
    let dest = root.join("aip");
    let other = if me() == 65534 { "65533" } else { "65534" };
    let s = staged.to_str().unwrap();
    if !setfacl(&["-m", &format!("u:{other}:rwx"), s]) {
        eprintln!("skipped: setfacl is not available here");
        std::fs::remove_dir_all(&root).unwrap();
        return;
    }
    // The entry stays, the mode is private again (the mask takes the group bits).
    chmod(&staged, 0o700);
    assert_eq!(mode(&staged), 0o700);
    let message = refused(
        go(&staged, &request(&dest, &program), &root, &nothing),
        "not-staged",
    );
    assert!(message.contains("access-control entry"), "{message}");
    assert!(setfacl(&["-b", s]));
    chmod(&staged, 0o700);
    // A default entry, which new entries in the folder would inherit.
    assert!(setfacl(&["-d", "-m", &format!("u:{other}:rx"), s]));
    refused(
        go(&staged, &request(&dest, &program), &root, &nothing),
        "not-staged",
    );
    assert!(setfacl(&["-b", s]));
    chmod(&staged, 0o700);
    // On a staged file.
    let notices = staged.join("THIRD-PARTY-NOTICES");
    assert!(setfacl(&[
        "-m",
        &format!("u:{other}:r"),
        notices.to_str().unwrap()
    ]));
    refused(
        go(&staged, &request(&dest, &program), &root, &nothing),
        "not-staged",
    );
    assert!(setfacl(&["-b", notices.to_str().unwrap()]));
    chmod(&notices, 0o644);
    // The destination's parent passes a read entry on: the parent itself may not be
    // written by others, so it passes; the new staging folder would not be private.
    let parent = root.join("p");
    std::fs::create_dir(&parent).unwrap();
    chmod(&parent, 0o700);
    assert!(setfacl(&[
        "-d",
        "-m",
        &format!("u:{other}:rx"),
        parent.to_str().unwrap()
    ]));
    let message = refused(
        go(
            &staged,
            &request(&parent.join("aip"), &program),
            &root,
            &nothing,
        ),
        "staging-failed",
    );
    assert!(message.contains("not private"), "{message}");
    assert!(names(&parent).is_empty());
    // With every entry gone, it installs.
    assert!(setfacl(&["-b", parent.to_str().unwrap()]));
    go(&staged, &request(&dest, &program), &root, &nothing).unwrap();
    assert_eq!(names(&root), ["aip", "p", "staged"]);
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
        let program = script(body);
        let staged = stage(&root, &program);
        let started = Instant::now();
        let message = refused(
            install_checking_below(
                &staged.join("agent-inbox"),
                &request(&dest, &program),
                &root,
                Duration::from_secs(1),
                &nothing,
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

/// The staging folder replaced by another folder between the steps (after the copy, after
/// the smoke run, just before the publish): refused, the other folder and what it holds
/// are left as they are, and the moved staging folder loses only the files this run wrote.
#[test]
fn a_staging_folder_replaced_between_the_steps_is_refused() {
    for at in [Step::Filled, Step::Smoked, Step::Publishing] {
        let root = common::scratch("si-stage-swap");
        let program = answering();
        let staged = stage(&root, &program);
        let dest = root.join("aip");
        let moved = root.join("moved");
        let swap = |step: Step, stage_path: &Path| {
            if step == at {
                std::fs::rename(stage_path, &moved).unwrap();
                std::fs::create_dir(stage_path).unwrap();
                std::fs::write(stage_path.join("unrelated"), b"keep").unwrap();
            }
        };
        let message = refused(
            go(&staged, &request(&dest, &program), &root, &swap),
            "identity-changed",
        );
        assert!(message.contains("was replaced"), "{at:?}: {message}");
        assert!(
            message.contains("could not be removed"),
            "{at:?}: {message}"
        );
        assert!(!dest.exists(), "{at:?}");
        let mut entries = names(&root);
        let other = entries
            .iter()
            .find(|n| n.starts_with(".aip.staging-"))
            .cloned()
            .unwrap_or_else(|| panic!("{at:?}: the other folder is gone"));
        assert_eq!(names(&root.join(&other)), ["unrelated"], "{at:?}");
        assert_eq!(
            std::fs::read(root.join(&other).join("unrelated")).unwrap(),
            b"keep"
        );
        assert!(names(&moved).is_empty(), "{at:?}: {:?}", names(&moved));
        entries.retain(|n| *n != other);
        assert_eq!(entries, ["moved", "staged"], "{at:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// A copied file replaced inside the staging folder between the steps: refused, and the
/// file that took its place is left.
#[test]
fn a_copied_file_replaced_between_the_steps_is_refused() {
    let root = common::scratch("si-file-swap");
    let program = answering();
    let staged = stage(&root, &program);
    let dest = root.join("aip");
    let swap = |step: Step, stage_path: &Path| {
        if step == Step::Filled {
            let p = stage_path.join("agent-inbox");
            std::fs::remove_file(&p).unwrap();
            std::fs::write(&p, answering()).unwrap();
            chmod(&p, 0o700);
        }
    };
    let message = refused(
        go(&staged, &request(&dest, &program), &root, &swap),
        "identity-changed",
    );
    assert!(message.contains("agent-inbox was replaced"), "{message}");
    assert!(!dest.exists());
    let stage_name = names(&root)
        .into_iter()
        .find(|n| n.starts_with(".aip.staging-"))
        .unwrap();
    assert_eq!(names(&root.join(stage_name)), ["agent-inbox"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The destination's parent path swapped for another folder between the steps: refused;
/// the new folder at the path is left untouched, and the staging folder is removed from
/// the folder that was checked and held.
#[test]
fn a_parent_swapped_between_the_steps_is_refused() {
    for at in [Step::Filled, Step::Smoked, Step::Publishing] {
        let root = common::scratch("si-parent-swap");
        let program = answering();
        let staged = stage(&root, &program);
        let parent = root.join("p");
        std::fs::create_dir(&parent).unwrap();
        chmod(&parent, 0o700);
        let held = root.join("p-held");
        let swap = |step: Step, _: &Path| {
            if step == at {
                std::fs::rename(&parent, &held).unwrap();
                std::fs::create_dir(&parent).unwrap();
                chmod(&parent, 0o700);
                std::fs::write(parent.join("unrelated"), b"keep").unwrap();
            }
        };
        let message = refused(
            go(
                &staged,
                &request(&parent.join("aip"), &program),
                &root,
                &swap,
            ),
            "identity-changed",
        );
        assert!(
            message.contains(parent.to_str().unwrap()),
            "{at:?}: {message}"
        );
        assert!(
            !message.contains("could not be removed"),
            "{at:?}: {message}"
        );
        assert_eq!(names(&parent), ["unrelated"], "{at:?}");
        assert!(names(&held).is_empty(), "{at:?}: {:?}", names(&held));
        assert_eq!(names(&root), ["p", "p-held", "staged"], "{at:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// A destination made after every check, just before the publish: the exclusive rename
/// refuses, the destination and what it holds are left, and the staging folder is removed.
#[test]
fn a_destination_made_just_before_the_publish_is_not_replaced() {
    let root = common::scratch("si-late-dest");
    let program = answering();
    let staged = stage(&root, &program);
    let dest = root.join("aip");
    let appear = |step: Step, _: &Path| {
        if step == Step::Publishing {
            std::fs::create_dir(&dest).unwrap();
            std::fs::write(dest.join("keep"), b"keep").unwrap();
        }
    };
    let message = refused(
        go(&staged, &request(&dest, &program), &root, &appear),
        "destination-exists",
    );
    assert!(
        message.contains("exists now: nothing was replaced"),
        "{message}"
    );
    assert_eq!(names(&dest), ["keep"]);
    assert_eq!(names(&root), ["aip", "staged"]);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The publish helper itself: onto an existing name it fails as `AlreadyExists` and
/// replaces nothing.
#[test]
fn the_publish_never_replaces_a_destination() {
    let root = common::scratch("si-publish");
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::create_dir(root.join("aip")).unwrap();
    std::fs::write(root.join("aip/keep"), b"keep").unwrap();
    let dir = std::fs::File::open(&root).unwrap();
    let e = agent_inbox::selfinstall::rename_noreplace_at(&dir, "src", "aip").unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(root.join("aip/keep")).unwrap(), b"keep");
    assert!(root.join("src").is_dir());
    std::fs::remove_dir_all(&root).unwrap();
}

/// Run on a machine whose folders from `/` down to `$AIP_SELF_INSTALL_PARENT` pass the
/// parent checks (scripts/macos-check.sh sets it to `$HOME` on the Apple silicon runner, and
/// `AIP_SELF_INSTALL_REQUIRED=1` so that it cannot be skipped there): the real program, run
/// by its own path as a staged copy, with no test seam, installs silently into a new folder
/// there; a second run is refused and leaves the install as it was; a digest that differs is
/// refused with nothing made; on macOS, an access-control entry that allows someone else on
/// the staged folder is refused.
#[test]
fn the_real_program_installs_under_a_trusted_parent() {
    let Some(parent) = std::env::var_os("AIP_SELF_INSTALL_PARENT").map(PathBuf::from) else {
        assert!(
            std::env::var_os("AIP_SELF_INSTALL_REQUIRED").is_none(),
            "AIP_SELF_INSTALL_REQUIRED is set but AIP_SELF_INSTALL_PARENT is not"
        );
        eprintln!("AIP_SELF_INSTALL_PARENT is not set: the real install is not run here");
        return;
    };
    let root = common::scratch("si-real");
    let program = real_program();
    let staged = stage(&root, &program);
    let unique = format!(
        "aip-selftest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dest = parent.join(&unique);
    assert!(
        std::fs::symlink_metadata(&dest).is_err(),
        "{} exists",
        dest.display()
    );
    let run = |to: &Path, program_sha: &str, notices_sha: &str| {
        let out = Command::new(staged.join("agent-inbox"))
            .arg("self-install")
            .arg("--to")
            .arg(to)
            .args([
                "--program-sha256",
                program_sha,
                "--notices-sha256",
                notices_sha,
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (good_program, good_notices) = (hex(sha(&program)), hex(sha(NOTICES)));
    let leftovers = |p: &Path| -> Vec<String> {
        names(p)
            .into_iter()
            .filter(|n| n.contains(&unique))
            .collect()
    };

    // The install itself, through the real walk from / down.
    let outcome = run(&dest, &good_program, &good_notices);
    assert_eq!(
        outcome,
        (Some(0), String::new(), String::new()),
        "{outcome:?}"
    );
    assert_eq!(names(&dest), ["THIRD-PARTY-NOTICES", "agent-inbox"]);
    assert_eq!(std::fs::read(dest.join("agent-inbox")).unwrap(), program);
    assert_eq!(
        std::fs::read(dest.join("THIRD-PARTY-NOTICES")).unwrap(),
        NOTICES
    );
    assert_eq!(mode(&dest.join("agent-inbox")), 0o700);
    assert_eq!(mode(&dest.join("THIRD-PARTY-NOTICES")), 0o600);
    assert_eq!(leftovers(&parent), std::slice::from_ref(&unique));

    // Again onto it: refused, and the install is as it was.
    let (code, stdout, stderr) = run(&dest, &good_program, &good_notices);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(
        stderr.trim_end().ends_with("[destination-exists]"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(dest.join("agent-inbox")).unwrap(), program);
    assert_eq!(leftovers(&parent), std::slice::from_ref(&unique));

    // A digest that is not the bytes': refused, nothing made.
    let other = parent.join(format!("{unique}-digest"));
    let (code, _, stderr) = run(&other, &good_program, &hex(sha(b"other notices")));
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.trim_end().ends_with("[member-digest]"), "{stderr}");
    assert_eq!(leftovers(&parent), std::slice::from_ref(&unique));

    // macOS: an entry that allows someone else on the staged folder, its mode still 700.
    #[cfg(target_os = "macos")]
    {
        let acl = Command::new("/bin/chmod")
            .args(["+a", "everyone allow list,search"])
            .arg(&staged)
            .status()
            .unwrap();
        assert!(acl.success(), "chmod +a failed");
        let (code, _, stderr) = run(&other, &good_program, &good_notices);
        assert_eq!(code, Some(1), "{stderr}");
        assert!(stderr.trim_end().ends_with("[not-staged]"), "{stderr}");
        assert_eq!(leftovers(&parent), std::slice::from_ref(&unique));
    }

    std::fs::remove_dir_all(&dest).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}
