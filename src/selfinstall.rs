//! `agent-inbox self-install --to <dir> --program-sha256 <hex> --notices-sha256 <hex>`
//! (Decision 016, 3): the verified program installs itself, with the guarantees of
//! `scripts/install-release.py`. It is a narrow install operation, not a general copy tool.
//!
//! - [`privileges`]: never as root (also not through sudo), never with a user or group
//!   other than the one that started it. Checked before anything else.
//! - [`check_staged`]: it runs only as the copy the installer staged. The running program
//!   is a regular file named `agent-inbox` (no link), in a folder that is the person's own,
//!   mode 0700, not a link, with no access-control entry for anyone else, holding exactly
//!   the two regular files `agent-inbox` and `THIRD-PARTY-NOTICES` and nothing else, each
//!   with one link and no access-control entry for anyone else. The folders above it are
//!   not checked (the installer stages with `mktemp -d`, under `/tmp` or `$TMPDIR`). The
//!   opened `agent-inbox` must have the device and inode of the path the system reports
//!   for the running program: a consistency check only. What binds the installed bytes to
//!   the release is the next point.
//! - The bytes: each file is copied from the descriptor opened in [`check_staged`], and the
//!   SHA-256 of exactly the bytes read and written is compared with `--program-sha256` and
//!   `--notices-sha256`, which the installer pins from the release's reviewed evidence.
//!   Any difference refuses before the copy is run.
//! - [`check_destination`]: `--to` is a plain absolute path that does not exist.
//! - The parent: [`crate::connect::open_checked_directory`] walks from `/` down to the
//!   destination's parent, each step opened through the one above it without following a
//!   link, each a real folder owned by the person or root that nobody else may write in,
//!   by mode or by an access-control entry; it keeps the parent's descriptor. Everything
//!   after that is done through that descriptor, and through the staging folder's own
//!   ([`Stage`]): the staging folder is made with `mkdirat`, its files with `openat`, the
//!   publish is `renameat2`/`renameatx_np` between two names in the held parent, and the
//!   cleanup is `unlinkat`.
//! - [`Stage::check_identity`], before the smoke run, after it and immediately before the
//!   publish: the staging folder's name in the parent is still the folder held, its two
//!   files are still the ones written, and a fresh walk of the parent's path from `/`
//!   passes the checks again and reaches the same folder as the one held.
//! - [`smoke`]: the copy is run once by its exact path (`--help`, an empty environment,
//!   bounded time) between two identity checks, and must exit 0 and answer
//!   `Usage: agent-inbox setup`.
//! - [`rename_noreplace_at`]: the publish, one exclusive atomic rename that fails if the
//!   destination exists, even one made a moment ago. There is no other way to publish.
//!
//! On every failure only what this run made is removed, by descriptor, and only while it
//! is still what this run made: the two files it wrote, then its staging folder. Never the
//! destination, never the running staged folder, never anything that took the place of
//! what it made. It reads no standard input, no secret, no inbox store, and opens no
//! network connection.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// The refusal codes of `self-install`, each printed in brackets after its line. They are
/// its own: self-install never sends a usage report, so they are not in
/// [`crate::cli::ERROR_CODES`]. docs/cli.md lists them (a test checks it).
pub const CODES: &[(&str, &str)] = &[
    (
        "usage",
        "the arguments are not exactly --to, --program-sha256 and --notices-sha256, each once with its value",
    ),
    ("platform-unsupported", "self-install runs on Linux and macOS only"),
    (
        "root-refused",
        "it runs as root (also through sudo); the installer is run as yourself",
    ),
    (
        "privileges-changed",
        "the process runs with another user or group than the one that started it",
    ),
    (
        "not-staged",
        "the running program is not the copy the installer staged in its private folder",
    ),
    (
        "destination-relative",
        "the destination is not a plain absolute path",
    ),
    ("destination-exists", "the destination exists"),
    (
        "parent-unsafe",
        "a folder above the destination is not a real folder of yours or root's that only its owner may write in",
    ),
    (
        "staging-failed",
        "the private staging folder next to the destination could not be made, kept private or filled",
    ),
    (
        "member-digest",
        "a copied file does not match the SHA-256 the installer gave for it",
    ),
    (
        "identity-changed",
        "the destination's parent, the staging folder or a copied file was replaced while it ran",
    ),
    (
        "smoke-failed",
        "the copied program did not answer as expected when run by its exact path",
    ),
    (
        "publish-failed",
        "the exclusive rename into place failed or is not available",
    ),
];

/// The members, by name, with the mode each is written with (install-release.py's).
pub const MEMBERS: [(&str, u32); 2] = [("agent-inbox", 0o700), ("THIRD-PARTY-NOTICES", 0o600)];
const PROGRAM: &str = "agent-inbox";
/// No member is copied past this size (a debug build is about 400 MB).
const MAX_MEMBER: u64 = 1 << 30;
/// How long the smoke run may take.
pub const SMOKE_LIMIT: Duration = Duration::from_secs(30);
/// How much of the smoke run's output is read.
const SMOKE_OUTPUT: u64 = 64 * 1024;
const SMOKE_ANSWER: &str = "Usage: agent-inbox setup";
const NOTHING: &str = "nothing was installed";

/// Why self-install stopped: its code (one of [`CODES`]) and its one line.
#[derive(Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, what: impl std::fmt::Display) -> Refusal {
    debug_assert!(CODES.iter().any(|(c, _)| *c == code), "{code}");
    Refusal {
        code,
        message: format!("{what}; {NOTHING}"),
    }
}

/// A path as it may be printed: control characters escaped, so the line stays one line.
fn shown(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .flat_map(|c| -> Vec<char> {
            if c.is_control() {
                c.escape_default().collect()
            } else {
                vec![c]
            }
        })
        .collect()
}

/// What self-install is asked: the destination, and the SHA-256 the installer pinned for
/// each member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub to: PathBuf,
    pub program_sha256: [u8; 32],
    pub notices_sha256: [u8; 32],
}

/// 64 lowercase hexadecimal digits.
fn sha256_hex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The arguments after `self-install`: `--to <dir>`, `--program-sha256 <hex>` and
/// `--notices-sha256 <hex>`, each exactly once, in any order, and nothing else.
pub fn parse(args: &[String]) -> Result<Request, Refusal> {
    let usage = |why: &str| {
        refuse(
            "usage",
            format!(
                "{why} (agent-inbox self-install --to <dir> --program-sha256 <64 hex digits> \
                 --notices-sha256 <64 hex digits>)"
            ),
        )
    };
    let (mut to, mut program, mut notices) = (None, None, None);
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--to" => &mut to,
            "--program-sha256" => &mut program,
            "--notices-sha256" => &mut notices,
            _ => return Err(usage("self-install takes only these three options")),
        };
        let Some(value) = rest.next() else {
            return Err(usage(&format!("{flag} needs a value")));
        };
        if slot.replace(value.clone()).is_some() {
            return Err(usage(&format!("{flag} is given twice")));
        }
    }
    let (Some(to), Some(program), Some(notices)) = (to, program, notices) else {
        return Err(usage(
            "self-install needs --to, --program-sha256 and --notices-sha256",
        ));
    };
    let digest = |flag: &str, value: &str| {
        sha256_hex(value)
            .ok_or_else(|| usage(&format!("{flag} is 64 lowercase hexadecimal digits")))
    };
    Ok(Request {
        to: PathBuf::from(to),
        program_sha256: digest("--program-sha256", &program)?,
        notices_sha256: digest("--notices-sha256", &notices)?,
    })
}

/// The privilege policy: never root, by real or effective user (sudo included), and never
/// with a user or group other than the one that started the process.
pub fn privileges(uid: u32, euid: u32, gid: u32, egid: u32) -> Result<(), Refusal> {
    if uid == 0 || euid == 0 {
        return Err(refuse(
            "root-refused",
            "it does not run as root (also not through sudo): run the installer as yourself",
        ));
    }
    if uid != euid || gid != egid {
        return Err(refuse(
            "privileges-changed",
            "it does not run with privileges other than the person's own",
        ));
    }
    Ok(())
}

/// The points between the steps, where a test may act ([`install_checking_below`]): after
/// the copy is filled and verified, after the smoke run, and just before the last identity
/// check and the publish. The program does nothing there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Filled,
    Smoked,
    Publishing,
}

/// `agent-inbox self-install`, as the program runs it: the running program is the staged
/// copy, the destination is checked from `/` down.
pub fn run(args: &[String]) -> Result<(), Refusal> {
    // SAFETY: these four calls have no preconditions and cannot fail.
    let (uid, euid, gid, egid) = unsafe {
        (
            libc::getuid(),
            libc::geteuid(),
            libc::getgid(),
            libc::getegid(),
        )
    };
    privileges(uid, euid, gid, egid)?;
    let request = parse(args)?;
    let exe = std::env::current_exe().map_err(|_| not_staged("its own path cannot be read"))?;
    install(
        &exe,
        &request,
        euid,
        None,
        SMOKE_LIMIT,
        &|_: Step, _: &Path| {},
    )
}

/// For tests only, and absent from a normal build: [`run`]'s steps (after the privilege
/// policy, which [`privileges`]'s own test covers) for the staged program at
/// `staged_program` instead of the running one, with the destination's folders checked
/// from `check_below` down only (a test's private scratch folder; the folders above it
/// belong to the machine), the smoke run bounded by `smoke_limit`, and `hook` called at
/// each [`Step`] with the staging folder's path.
#[cfg(feature = "test-support")]
pub fn install_checking_below(
    staged_program: &Path,
    request: &Request,
    check_below: &Path,
    smoke_limit: Duration,
    hook: &dyn Fn(Step, &Path),
) -> Result<(), Refusal> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    install(
        staged_program,
        request,
        me,
        Some(check_below),
        smoke_limit,
        hook,
    )
}

fn install(
    exe: &Path,
    request: &Request,
    me: u32,
    top: Option<&Path>,
    smoke_limit: Duration,
    hook: &dyn Fn(Step, &Path),
) -> Result<(), Refusal> {
    let staged = check_staged(exe, me)?;
    let (parent_path, name) = check_destination(&request.to)?;
    let parent = open_parent(&parent_path, me, top)?;
    // The name again, in the folder now held.
    match entry_id(&parent, &name) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(exists_already(&request.to)),
        Err(_) => {
            return Err(refuse(
                "parent-unsafe",
                format!("{} cannot be checked", shown(&request.to)),
            ))
        }
    }
    let stage = Stage::create(parent, parent_path, &name, me, top)?;
    let outcome = (|| {
        let (program, notices) = stage.fill(&staged)?;
        for (member, got, want) in [
            (PROGRAM, program, request.program_sha256),
            ("THIRD-PARTY-NOTICES", notices, request.notices_sha256),
        ] {
            if got != want {
                return Err(refuse(
                    "member-digest",
                    format!(
                        "the copied {member} does not match the SHA-256 the installer gave for it"
                    ),
                ));
            }
        }
        hook(Step::Filled, &stage.path());
        stage.check_identity()?;
        smoke(&stage.path().join(PROGRAM), smoke_limit)?;
        hook(Step::Smoked, &stage.path());
        stage.check_identity()?;
        hook(Step::Publishing, &stage.path());
        stage.check_identity()?;
        stage.publish(&name, &request.to)
    })();
    match outcome {
        Ok(()) => Ok(()),
        Err(mut refusal) => {
            if let Err(left) = stage.discard() {
                refusal.message.push_str(&format!(
                    " (its staging folder {} could not be removed: remove it yourself)",
                    shown(&left)
                ));
            }
            Err(refusal)
        }
    }
}

fn exists_already(to: &Path) -> Refusal {
    refuse(
        "destination-exists",
        format!(
            "{} exists already: move it away yourself, then run this again",
            shown(to)
        ),
    )
}

/// The destination's parent, walked and checked from `/` (from `top` down in tests), its
/// descriptor kept.
fn open_parent(parent: &Path, me: u32, top: Option<&Path>) -> Result<OwnedFd, Refusal> {
    crate::connect::open_checked_directory(parent, me, top).map_err(|u| {
        refuse(
            "parent-unsafe",
            format!(
                "{}: {}: install somewhere only you can write",
                shown(&u.at),
                u.why
            ),
        )
    })
}

/// The device and inode of an open file or folder.
fn id_of(fd: &impl AsFd) -> io::Result<(u64, u64)> {
    let m = File::from(fd.as_fd().try_clone_to_owned()?).metadata()?;
    Ok((m.dev(), m.ino()))
}

/// The device and inode of `name` in the folder `dir`, not following a link; `None` if
/// nothing is there.
fn entry_id(dir: &impl AsFd, name: &str) -> io::Result<Option<(u64, u64)>> {
    let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: a zeroed stat is a valid value; `c` is NUL-terminated and `dir` is open
    // while borrowed.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::fstatat(
            dir.as_fd().as_raw_fd(),
            c.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if r != 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ENOENT) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    #[allow(clippy::unnecessary_cast)]
    Ok(Some((st.st_dev as u64, st.st_ino as u64)))
}

/// Whether an open object of the person's own has an access-control entry that grants
/// anyone else anything. Linux: the `system.posix_acl_access` attribute, and for a folder
/// also `system.posix_acl_default` (what new entries in it inherit), each absent, or
/// granting nothing to a named user other than the person, a named group, the owning
/// group or others. macOS: the extended list holds deny entries only. Whatever cannot be
/// read counts as granting.
fn private_acl(fd: &impl AsFd, folder: bool, me: u32) -> Result<(), &'static str> {
    #[cfg(target_os = "linux")]
    {
        let mut names = vec![c"system.posix_acl_access"];
        if folder {
            names.push(c"system.posix_acl_default");
        }
        for name in names {
            let mut buf = vec![0u8; 64 * 1024];
            // SAFETY: the name is NUL-terminated, `buf` is valid for writes of its
            // length, and the descriptor is open while borrowed.
            let read = unsafe {
                libc::fgetxattr(
                    fd.as_fd().as_raw_fd(),
                    name.as_ptr(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if read < 0 {
                match io::Error::last_os_error().raw_os_error() {
                    Some(libc::ENODATA) | Some(libc::EOPNOTSUPP) => continue,
                    _ => return Err("its access-control list could not be read"),
                }
            }
            if posix_acl_grants_others(&buf[..read as usize], me) {
                return Err("an access-control entry grants someone else access");
            }
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (folder, me);
        let owned = fd
            .as_fd()
            .try_clone_to_owned()
            .map_err(|_| "its access-control list could not be read")?;
        crate::storedir::only_denies(&owned)
    }
}

/// A Linux POSIX access-control list (`system.posix_acl_access` or `_default`): a version
/// (2), then entries of a tag, permissions and an ID, little-endian. On a private object
/// it may grant only its owner: any permission for a named user other than `me`, a named
/// group, the owning group or others, an unknown tag, or anything malformed, counts as
/// granting. The mask only limits, so it grants nothing itself.
#[cfg(any(target_os = "linux", test))]
fn posix_acl_grants_others(data: &[u8], me: u32) -> bool {
    const USER_OBJ: u16 = 0x01;
    const USER: u16 = 0x02;
    const GROUP_OBJ: u16 = 0x04;
    const GROUP: u16 = 0x08;
    const MASK: u16 = 0x10;
    const OTHER: u16 = 0x20;
    if data.len() < 4 || !(data.len() - 4).is_multiple_of(8) {
        return true;
    }
    if u32::from_le_bytes([data[0], data[1], data[2], data[3]]) != 2 {
        return true;
    }
    data[4..].as_chunks::<8>().0.iter().any(|entry| {
        let tag = u16::from_le_bytes([entry[0], entry[1]]);
        let perm = u16::from_le_bytes([entry[2], entry[3]]);
        let id = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        match tag {
            USER_OBJ | MASK => false,
            USER => id != me && perm != 0,
            GROUP_OBJ | GROUP | OTHER => perm != 0,
            _ => true,
        }
    })
}

/// The staged files, opened: the program and the notices, in [`MEMBERS`] order.
pub struct Staged {
    files: Vec<(&'static str, File, u64)>,
}

fn not_staged(why: impl std::fmt::Display) -> Refusal {
    refuse(
        "not-staged",
        format!("it runs only as the program the installer staged ({why})"),
    )
}

/// The running program `exe` is the staged copy: see the module text.
pub fn check_staged(exe: &Path, me: u32) -> Result<Staged, Refusal> {
    if !exe.is_absolute() {
        return Err(not_staged("its path is not absolute"));
    }
    let meta = std::fs::symlink_metadata(exe)
        .map_err(|_| not_staged(format!("{} cannot be read", shown(exe))))?;
    if !meta.file_type().is_file() {
        return Err(not_staged(format!(
            "{} is a link or not a regular file",
            shown(exe)
        )));
    }
    if exe.file_name() != Some(OsStr::new(PROGRAM)) {
        return Err(not_staged(format!("{} is not named {PROGRAM}", shown(exe))));
    }
    let Some(dir) = exe.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Err(not_staged("it has no folder"));
    };
    let dir_meta = std::fs::symlink_metadata(dir)
        .map_err(|_| not_staged(format!("{} cannot be read", shown(dir))))?;
    if !dir_meta.file_type().is_dir() {
        return Err(not_staged(format!(
            "{} is a link or not a folder",
            shown(dir)
        )));
    }
    let dir_fd =
        open_dir(dir).map_err(|_| not_staged(format!("{} cannot be opened", shown(dir))))?;
    let opened = File::from(
        dir_fd
            .try_clone()
            .map_err(|_| not_staged(format!("{} cannot be opened", shown(dir))))?,
    )
    .metadata()
    .map_err(|_| not_staged(format!("{} cannot be read", shown(dir))))?;
    if (opened.dev(), opened.ino()) != (dir_meta.dev(), dir_meta.ino()) {
        return Err(not_staged(format!(
            "{} changed while it was checked",
            shown(dir)
        )));
    }
    if opened.uid() != me {
        return Err(not_staged(format!("{} is not your own folder", shown(dir))));
    }
    if opened.mode() & 0o7777 != 0o700 {
        return Err(not_staged(format!(
            "{} is not private: its mode is {:o}, not 700",
            shown(dir),
            opened.mode() & 0o7777
        )));
    }
    private_acl(&dir_fd, true, me)
        .map_err(|why| not_staged(format!("{} is not private: {why}", shown(dir))))?;
    // Exactly the two names, nothing else.
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)
        .map_err(|_| not_staged(format!("{} cannot be listed", shown(dir))))?
    {
        let entry = entry.map_err(|_| not_staged(format!("{} cannot be listed", shown(dir))))?;
        names.push(entry.file_name());
    }
    names.sort();
    let mut expected: Vec<&OsStr> = MEMBERS.iter().map(|(n, _)| OsStr::new(*n)).collect();
    expected.sort();
    if names.iter().map(|n| n.as_os_str()).collect::<Vec<_>>() != expected {
        return Err(not_staged(format!(
            "{} does not hold exactly agent-inbox and THIRD-PARTY-NOTICES",
            shown(dir)
        )));
    }
    let mut files = Vec::new();
    for (name, _) in MEMBERS {
        let at = dir.join(name);
        let file = open_at(&dir_fd, name, libc::O_RDONLY | libc::O_NONBLOCK, 0).map_err(|_| {
            not_staged(format!("{} cannot be opened as a regular file", shown(&at)))
        })?;
        let m = file
            .metadata()
            .map_err(|_| not_staged(format!("{} cannot be read", shown(&at))))?;
        if !m.file_type().is_file() {
            return Err(not_staged(format!("{} is not a regular file", shown(&at))));
        }
        if m.uid() != me {
            return Err(not_staged(format!("{} is not your own file", shown(&at))));
        }
        if m.nlink() != 1 {
            return Err(not_staged(format!("{} has other links", shown(&at))));
        }
        if m.len() > MAX_MEMBER {
            return Err(not_staged(format!("{} is too large", shown(&at))));
        }
        private_acl(&file, false, me)
            .map_err(|why| not_staged(format!("{} is not private: {why}", shown(&at))))?;
        // A consistency check only: the path the system gives for the running program
        // names this file. It does not prove which bytes are running; the SHA-256 of the
        // bytes copied does the binding.
        if name == PROGRAM && (m.dev(), m.ino()) != (meta.dev(), meta.ino()) {
            return Err(not_staged(format!(
                "{} is not the file the running program was started from",
                shown(&at)
            )));
        }
        files.push((name, file, m.len()));
    }
    Ok(Staged { files })
}

/// `to` is a plain absolute path (no `.`, `..`, repeated or trailing `/`, no control
/// character, not `/`) that does not exist. Returns its parent and its last name.
pub fn check_destination(to: &Path) -> Result<(PathBuf, String), Refusal> {
    let plain = || {
        refuse(
            "destination-relative",
            format!(
                "the destination must be a plain absolute path, such as $HOME/aip: {}",
                shown(to)
            ),
        )
    };
    let text = to.to_str().ok_or_else(plain)?;
    if !text.starts_with('/') || text.chars().any(char::is_control) {
        return Err(plain());
    }
    let mut names = Vec::new();
    for c in to.components() {
        match c {
            Component::RootDir => {}
            Component::Normal(n) => names.push(n.to_str().ok_or_else(plain)?),
            _ => return Err(plain()),
        }
    }
    if names.is_empty() || format!("/{}", names.join("/")) != text {
        return Err(plain());
    }
    match std::fs::symlink_metadata(to) {
        Ok(_) => return Err(exists_already(to)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(refuse(
                "parent-unsafe",
                format!("{} cannot be checked", shown(to)),
            ))
        }
    }
    let name = names.pop().unwrap_or_default().to_owned();
    let parent = PathBuf::from(format!("/{}", names.join("/")));
    Ok((parent, name))
}

fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is NUL-terminated.
    let raw = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` was just opened here and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// `name` in the folder `dir`, opened without following a link.
fn open_at(
    dir: &impl AsFd,
    name: &str,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> io::Result<File> {
    let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    let raw = unsafe {
        libc::openat(
            dir.as_fd().as_raw_fd(),
            c.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` was just opened here and is owned by nothing else.
    Ok(unsafe { File::from_raw_fd(raw) })
}

/// `unlinkat(dir, name, flags)`.
fn unlink_at(dir: &impl AsFd, name: &str, flags: libc::c_int) -> io::Result<()> {
    let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    if unsafe { libc::unlinkat(dir.as_fd().as_raw_fd(), c.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A file this run wrote in its staging folder: its name, its device and inode, and the
/// read-only descriptor kept open (see [`Stage`]).
type Written = (&'static str, (u64, u64), Option<File>);

/// This run's private staging folder, made in the held destination parent, and what it
/// wrote in it. Dropped without being published or discarded, it is removed.
pub struct Stage {
    parent: OwnedFd,
    parent_path: PathBuf,
    parent_id: (u64, u64),
    me: u32,
    top: Option<PathBuf>,
    name: String,
    dir: OwnedFd,
    dir_id: (u64, u64),
    /// Each file written, its device and inode, and a read-only descriptor of it kept open
    /// for the whole run: while it is open, its inode cannot be freed and given to another
    /// file, so the comparison by device and inode stays meaningful. (Not the write
    /// descriptor: a program open for writing cannot be run.)
    written: std::cell::RefCell<Vec<Written>>,
    done: std::cell::Cell<bool>,
}

impl Stage {
    /// A new folder `.<name>.staging-<random>` in the held `parent`, made with `mkdirat`
    /// (an existing one is never used), opened without following a link, the person's
    /// own, exactly 0700, with no access-control entry for anyone else.
    fn create(
        parent: OwnedFd,
        parent_path: PathBuf,
        name: &str,
        me: u32,
        top: Option<&Path>,
    ) -> Result<Self, Refusal> {
        let where_ = shown(&parent_path);
        let failed = |why: &str| {
            refuse(
                "staging-failed",
                format!("the staging folder in {where_} {why}"),
            )
        };
        let parent_id = id_of(&parent).map_err(|_| failed("could not be made"))?;
        for _ in 0..8 {
            let stage_name = format!(
                ".{name}.staging-{}",
                random_hex().map_err(|_| failed("could not be named"))?
            );
            let c = CString::new(stage_name.as_str()).map_err(|_| failed("could not be named"))?;
            // SAFETY: `c` is NUL-terminated and `parent` is open.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), c.as_ptr(), 0o700) } != 0 {
                match io::Error::last_os_error().raw_os_error() {
                    Some(libc::EEXIST) => continue,
                    _ => return Err(failed("could not be made")),
                }
            }
            // From here on the name is this run's, until something else takes its place.
            let opened = open_at(&parent, &stage_name, libc::O_RDONLY | libc::O_DIRECTORY, 0);
            let (Ok(dir), Ok(Some(entry))) = (opened, entry_id(&parent, &stage_name)) else {
                // An empty folder only: rmdir removes nothing else.
                let _ = unlink_at(&parent, &stage_name, libc::AT_REMOVEDIR);
                return Err(failed("could not be opened"));
            };
            let dir = OwnedFd::from(dir);
            let dir_id = id_of(&dir).map_err(|_| failed("could not be read"))?;
            if dir_id != entry {
                return Err(refuse(
                    "identity-changed",
                    format!("the staging folder in {where_} was replaced as it was made"),
                ));
            }
            let stage = Self {
                parent,
                parent_path,
                parent_id,
                me,
                top: top.map(Path::to_path_buf),
                name: stage_name,
                dir,
                dir_id,
                written: Default::default(),
                done: Default::default(),
            };
            let file = File::from(
                stage
                    .dir
                    .try_clone()
                    .map_err(|_| failed("could not be read"))?,
            );
            file.set_permissions(std::fs::Permissions::from_mode(0o700))
                .map_err(|_| failed("could not be made private"))?;
            let m = file.metadata().map_err(|_| failed("could not be read"))?;
            if !m.is_dir() || m.uid() != me || m.mode() & 0o7777 != 0o700 {
                return Err(failed("is not private"));
            }
            if let Err(why) = private_acl(&stage.dir, true, me) {
                return Err(failed(&format!(
                    "is not private ({why}; the folder above may pass one on)"
                )));
            }
            return Ok(stage);
        }
        Err(failed("could not be given a new name"))
    }

    fn path(&self) -> PathBuf {
        self.parent_path.join(&self.name)
    }

    /// The two staged files copied in, read from the descriptors opened when they were
    /// checked, each written new (`openat`, exclusive, no link) with its mode and no
    /// access-control entry for anyone else, then synced, and the folder synced. Returns
    /// the SHA-256 of exactly the bytes read and written, the program's and the notices'.
    fn fill(&self, staged: &Staged) -> Result<([u8; 32], [u8; 32]), Refusal> {
        let mut digests = Vec::new();
        for (name, source, len) in &staged.files {
            let mode = MEMBERS
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0o600, |m| m.1);
            let failed = |why: &str| {
                refuse(
                    "staging-failed",
                    format!("{name} could not be {why} in {}", shown(&self.path())),
                )
            };
            let mut target = open_at(
                &self.dir,
                name,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                mode as libc::c_uint,
            )
            .map_err(|_| failed("written"))?;
            let id = id_of(&target).map_err(|_| failed("read"))?;
            self.written.borrow_mut().push((name, id, None));
            target
                .set_permissions(std::fs::Permissions::from_mode(mode))
                .map_err(|_| failed("made private"))?;
            private_acl(&target, false, self.me).map_err(|_| failed("made private"))?;
            let mut hash = Sha256::new();
            let mut buf = vec![0u8; 1 << 16];
            let mut copied: u64 = 0;
            let mut from: &File = source;
            loop {
                let n = match from.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(failed("read")),
                };
                copied += n as u64;
                if copied > MAX_MEMBER {
                    return Err(failed("copied (it is too large)"));
                }
                hash.update(&buf[..n]);
                target.write_all(&buf[..n]).map_err(|_| failed("copied"))?;
            }
            if copied != *len {
                return Err(failed("copied whole (its size changed)"));
            }
            target.sync_all().map_err(|_| failed("synced"))?;
            let kept = open_at(&self.dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)
                .map_err(|_| failed("kept open"))?;
            if id_of(&kept).ok() != Some(id) {
                return Err(refuse(
                    "identity-changed",
                    format!(
                        "{} was replaced while it ran",
                        shown(&self.path().join(name))
                    ),
                ));
            }
            drop(target);
            if let Some(last) = self.written.borrow_mut().last_mut() {
                last.2 = Some(kept);
            }
            digests.push(<[u8; 32]>::from(hash.finalize()));
        }
        File::from(self.dir.try_clone().map_err(|_| {
            refuse(
                "staging-failed",
                format!("{} could not be synced", shown(&self.path())),
            )
        })?)
        .sync_all()
        .map_err(|_| {
            refuse(
                "staging-failed",
                format!("{} could not be synced", shown(&self.path())),
            )
        })?;
        match digests[..] {
            [program, notices] => Ok((program, notices)),
            _ => Err(refuse(
                "staging-failed",
                "the staged files were not both copied",
            )),
        }
    }

    /// The staging folder's name in the held parent is still the folder held, its files
    /// are still the ones written, and a fresh walk of the parent's path from `/` passes
    /// the checks and reaches the folder held.
    fn check_identity(&self) -> Result<(), Refusal> {
        let changed = |what: &Path| {
            refuse(
                "identity-changed",
                format!("{} was replaced while it ran", shown(what)),
            )
        };
        if entry_id(&self.parent, &self.name).ok().flatten() != Some(self.dir_id) {
            return Err(changed(&self.path()));
        }
        for (name, id, _) in self.written.borrow().iter() {
            if entry_id(&self.dir, name).ok().flatten() != Some(*id) {
                return Err(changed(&self.path().join(name)));
            }
        }
        let fresh = open_parent(&self.parent_path, self.me, self.top.as_deref())?;
        if id_of(&fresh).ok() != Some(self.parent_id) {
            return Err(changed(&self.parent_path));
        }
        Ok(())
    }

    /// The staging folder becomes `dest_name` in the held parent, in one exclusive rename,
    /// and the parent is synced.
    fn publish(&self, dest_name: &str, to: &Path) -> Result<(), Refusal> {
        rename_noreplace_at(&self.parent, &self.name, dest_name).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => refuse(
                "destination-exists",
                format!("{} exists now: nothing was replaced", shown(to)),
            ),
            io::ErrorKind::Unsupported => refuse(
                "publish-failed",
                "this system offers no rename that cannot replace",
            ),
            _ => refuse(
                "publish-failed",
                format!("the program could not be placed at {}", shown(to)),
            ),
        })?;
        self.done.set(true);
        // The rename has happened; syncing makes it durable and changes nothing that was
        // done, so a failure here is not a refusal.
        if let Ok(parent) = self.parent.try_clone() {
            let _ = File::from(parent).sync_all();
        }
        Ok(())
    }

    /// Removes what this run made, by descriptor, and only while it is still what this run
    /// made: each file it wrote, then its folder (empty, `AT_REMOVEDIR`). Anything that took
    /// their place is left, and the folder is named.
    fn discard(&self) -> Result<(), PathBuf> {
        if self.done.replace(true) {
            return Ok(());
        }
        for (name, id, _) in self.written.borrow().iter() {
            if entry_id(&self.dir, name).ok().flatten() == Some(*id) {
                let _ = unlink_at(&self.dir, name, 0);
            }
        }
        if entry_id(&self.parent, &self.name).ok().flatten() == Some(self.dir_id)
            && unlink_at(&self.parent, &self.name, libc::AT_REMOVEDIR).is_ok()
        {
            return Ok(());
        }
        Err(self.path())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.discard();
    }
}

/// Runs `program` once by its exact path, with `--help`, an empty environment, no input,
/// from `/`, for at most `limit`: it must exit 0 and print `Usage: agent-inbox setup` as its
/// first line. Its output is not trusted beyond that. If it is still running at the limit,
/// it is killed (that one process, by its handle).
pub fn smoke(program: &Path, limit: Duration) -> Result<(), Refusal> {
    let failed = |why: &str| {
        refuse(
            "smoke-failed",
            format!("the copied program {} {why}", shown(program)),
        )
    };
    // A file just written can be refused for a moment with "text file busy" (ETXTBSY):
    // another thread of a process that forks may still hold the descriptor it was written
    // through, in a child between its fork and its exec (close-on-exec closes it only at
    // exec). That one error is retried, within the limit; any other refusal is final, and
    // its error is named.
    // One budget for the whole smoke run: the start (with its retries), the run and its
    // output all end at this deadline; a late start gets no fresh time.
    let deadline = Instant::now() + limit;
    let mut child = loop {
        let spawned = crate::forkguard::spawning(|| {
            Command::new(program)
                .arg("--help")
                .env_clear()
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        });
        match spawned {
            Ok(child) => break child,
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(failed(&format!("could not be started ({e})"))),
        }
    };
    let stdout = child.stdout.take();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(SMOKE_OUTPUT).read_to_end(&mut out);
        }
        let _ = send.send(out);
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed("did not finish in time"));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed("could not be waited for"));
            }
        }
    };
    // Whatever it started may still hold its output open: the output is waited for only
    // until the same deadline.
    let out = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| failed("did not finish its output in time"))?;
    let first = out.split(|b| *b == b'\n').next().unwrap_or_default();
    if !status.success() || first != SMOKE_ANSWER.as_bytes() {
        return Err(failed("did not answer as expected"));
    }
    Ok(())
}

/// One exclusive, atomic rename of `from` to `to`, both names in the folder `dir`: it fails
/// with `AlreadyExists` if `to` exists, whatever it is. Linux: `renameat2` with
/// `RENAME_NOREPLACE`; macOS: `renameatx_np` with `RENAME_EXCL`. Where neither is available
/// (an old kernel, a file system without it), it fails with `Unsupported` rather than
/// rename in a way that could replace something.
pub fn rename_noreplace_at(dir: &impl AsFd, from: &str, to: &str) -> io::Result<()> {
    let s = CString::new(from).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let d = CString::new(to).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let fd = dir.as_fd().as_raw_fd();
    #[cfg(target_os = "linux")]
    // SAFETY: both names are NUL-terminated and `fd` is open; the call reads them only.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            fd,
            s.as_ptr(),
            fd,
            d.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both names are NUL-terminated and `fd` is open; the call reads them only.
    let r = unsafe { libc::renameatx_np(fd, s.as_ptr(), fd, d.as_ptr(), libc::RENAME_EXCL) }
        as libc::c_long;
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    Err(match e.raw_os_error() {
        Some(libc::EEXIST) | Some(libc::ENOTEMPTY) => io::Error::from(io::ErrorKind::AlreadyExists),
        Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::ENOTSUP) => {
            io::Error::from(io::ErrorKind::Unsupported)
        }
        _ => e,
    })
}

#[cfg(test)]
mod tests {

    /// "Text file busy" while a descriptor written through is still open elsewhere (another
    /// thread's child between fork and exec) is waited out within the limit; a file busy for
    /// the whole limit is refused, and the error is named.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_busy_program_is_waited_for_within_the_limit() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("si-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let program = dir.join("agent-inbox");
        let mut file = std::fs::File::create(&program).unwrap();
        file.write_all(b"#!/bin/sh\necho 'Usage: agent-inbox setup'\n")
            .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Held open for writing for 200 ms: the first attempts are busy, then it runs.
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(file);
        });
        // A wide limit: in the unit tests a start waits until no other test has an inbox open
        // (`forkguard`), and that wait comes out of the limit.
        smoke(&program, Duration::from_secs(60)).unwrap();
        holder.join().unwrap();
        // One budget: busy for most of a 1 s limit, then a program that needs longer than
        // what is left: refused in time, with no fresh budget after the late start.
        let slow = dir.join("slow");
        let mut file = std::fs::File::create(&slow).unwrap();
        file.write_all(b"#!/bin/sh\nsleep 0.6\necho 'Usage: agent-inbox setup'\n")
            .unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o700)).unwrap();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            drop(file);
        });
        // Other tests' open inboxes can hold up a start, in the unit tests only: that time
        // is not the smoke run's.
        let (started, waited) = (Instant::now(), crate::forkguard::waited());
        let refusal = smoke(&slow, Duration::from_secs(1)).unwrap_err();
        let took = started.elapsed() - (crate::forkguard::waited() - waited);
        holder.join().unwrap();
        assert!(
            format!("{refusal:?}").contains("smoke-failed"),
            "{refusal:?}"
        );
        assert!(
            took < Duration::from_millis(1600),
            "took {took:?}, without {:?} of waiting to start: a fresh budget was given",
            crate::forkguard::waited() - waited
        );
        // Busy for longer than the limit: refused, with the error named.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&program)
            .unwrap();
        let refusal = smoke(&program, Duration::from_millis(300)).unwrap_err();
        drop(file);
        let text = format!("{refusal:?}");
        assert!(text.contains("smoke-failed"), "{text}");
        assert!(text.contains("could not be started"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("si{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    /// The publish never replaces: onto an existing folder (empty or not), or file, the
    /// rename fails as `AlreadyExists` and both stay as they were; onto a new name it moves.
    #[test]
    fn the_rename_never_replaces() {
        let root = scratch("rename");
        let dir = open_dir(&root).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/f"), b"new").unwrap();
        std::fs::create_dir(root.join("empty")).unwrap();
        std::fs::create_dir(root.join("full")).unwrap();
        std::fs::write(root.join("full/g"), b"old").unwrap();
        std::fs::write(root.join("file"), b"old").unwrap();
        std::os::unix::fs::symlink("/nonexistent", root.join("link")).unwrap();
        for dst in ["empty", "full", "file", "link"] {
            let e = rename_noreplace_at(&dir, "src", dst).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{dst}");
            assert_eq!(std::fs::read(root.join("src/f")).unwrap(), b"new");
        }
        assert_eq!(std::fs::read(root.join("full/g")).unwrap(), b"old");
        assert_eq!(std::fs::read(root.join("file")).unwrap(), b"old");
        assert!(std::fs::read_dir(root.join("empty"))
            .unwrap()
            .next()
            .is_none());
        rename_noreplace_at(&dir, "src", "fresh").unwrap();
        assert!(!root.join("src").exists());
        assert_eq!(std::fs::read(root.join("fresh/f")).unwrap(), b"new");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_destination_is_a_plain_absolute_path() {
        for bad in [
            "aip",
            "./aip",
            "~/aip",
            "/",
            "//aip",
            "/home/../aip",
            "/home/./aip",
            "/home//aip",
            "/home/aip/",
            "/home/a\nb",
            "",
        ] {
            let r = check_destination(Path::new(bad)).unwrap_err();
            assert_eq!(r.code, "destination-relative", "{bad:?}");
            assert!(
                r.message.ends_with("; nothing was installed"),
                "{}",
                r.message
            );
            assert!(!r.message.contains('\n'), "{bad:?}");
        }
        let root = scratch("dest");
        let (parent, name) = check_destination(&root.join("aip")).unwrap();
        assert_eq!((parent.as_path(), name.as_str()), (root.as_path(), "aip"));
        assert_eq!(
            check_destination(&root).unwrap_err().code,
            "destination-exists"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    const HEX_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const HEX_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    #[test]
    fn the_arguments_are_the_destination_and_both_digests() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let r = parse(&args(&[
            "--notices-sha256",
            HEX_B,
            "--to",
            "/x/aip",
            "--program-sha256",
            HEX_A,
        ]))
        .unwrap();
        assert_eq!(r.to, PathBuf::from("/x/aip"));
        assert_eq!(r.program_sha256[..2], [0x01, 0x23]);
        assert_eq!(r.notices_sha256[31], 0x10);
        let upper = HEX_A.to_uppercase();
        let short = &HEX_A[..63];
        let long = format!("{HEX_A}0");
        let not_hex = format!("{}g", &HEX_A[..63]);
        for bad in [
            vec![],
            vec!["--to", "/x"],
            vec!["--to", "/x", "--program-sha256", HEX_A],
            vec!["--to", "/x", "--notices-sha256", HEX_B],
            vec!["--to", "/x", "--program-sha256", HEX_A, "--notices-sha256"],
            vec![
                "--to",
                "/x",
                "--program-sha256",
                &upper,
                "--notices-sha256",
                HEX_B,
            ],
            vec![
                "--to",
                "/x",
                "--program-sha256",
                short,
                "--notices-sha256",
                HEX_B,
            ],
            vec![
                "--to",
                "/x",
                "--program-sha256",
                &long,
                "--notices-sha256",
                HEX_B,
            ],
            vec![
                "--to",
                "/x",
                "--program-sha256",
                HEX_A,
                "--notices-sha256",
                &not_hex,
            ],
            vec![
                "--to",
                "/x",
                "--to",
                "/y",
                "--program-sha256",
                HEX_A,
                "--notices-sha256",
                HEX_B,
            ],
            vec![
                "--to",
                "/x",
                "--program-sha256",
                HEX_A,
                "--notices-sha256",
                HEX_B,
                "--dir",
                "/d",
            ],
            vec![
                "--to=/x",
                "--program-sha256",
                HEX_A,
                "--notices-sha256",
                HEX_B,
            ],
            vec!["--help"],
        ] {
            assert_eq!(parse(&args(&bad)).unwrap_err().code, "usage", "{bad:?}");
        }
    }

    /// Never root, by real or effective user (sudo), and never changed privileges.
    #[test]
    fn root_and_changed_privileges_are_refused() {
        for (uid, euid, gid, egid) in [
            (0, 0, 0, 0),
            (1000, 0, 1000, 1000),
            (0, 1000, 1000, 1000),
            (0, 0, 1000, 1000),
        ] {
            assert_eq!(
                privileges(uid, euid, gid, egid).unwrap_err().code,
                "root-refused",
                "{uid} {euid}"
            );
        }
        for (uid, euid, gid, egid) in [
            (1000, 1001, 1000, 1000),
            (1000, 1000, 1000, 0),
            (1000, 1000, 0, 1000),
        ] {
            assert_eq!(
                privileges(uid, euid, gid, egid).unwrap_err().code,
                "privileges-changed"
            );
        }
        assert!(privileges(1000, 1000, 1000, 1000).is_ok());
        assert!(privileges(501, 501, 20, 20).is_ok());
    }

    fn acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut out = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(perm.to_le_bytes());
            out.extend(id.to_le_bytes());
        }
        out
    }

    /// A private object's ACL may grant only its owner.
    #[test]
    fn a_private_acl_grants_nobody_else() {
        let me = 1000;
        let base = [
            (0x01, 7, u32::MAX),
            (0x04, 0, u32::MAX),
            (0x20, 0, u32::MAX),
        ];
        assert!(!posix_acl_grants_others(&acl(&base), me));
        assert!(!posix_acl_grants_others(
            &acl(&[(0x01, 7, 0), (0x02, 7, me), (0x10, 7, 0)]),
            me
        ));
        assert!(posix_acl_grants_others(&acl(&[(0x02, 4, 1001)]), me));
        assert!(posix_acl_grants_others(&acl(&[(0x08, 1, 50)]), me));
        assert!(posix_acl_grants_others(&acl(&[(0x04, 4, 0)]), me));
        assert!(posix_acl_grants_others(&acl(&[(0x20, 1, 0)]), me));
        assert!(posix_acl_grants_others(&acl(&[(0x40, 0, 0)]), me));
        assert!(posix_acl_grants_others(&[2, 0, 0], me));
        assert!(posix_acl_grants_others(&[1, 0, 0, 0], me));
        assert!(posix_acl_grants_others(&acl(&base)[..9], me));
    }

    /// Every refusal code is documented in docs/cli.md, in its self-install table.
    #[test]
    fn the_codes_are_documented() {
        let doc =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/cli.md"))
                .unwrap();
        for (code, meaning) in CODES {
            assert!(
                doc.contains(&format!("| {code} | {meaning} |")),
                "docs/cli.md does not document self-install's {code}"
            );
        }
    }
}
