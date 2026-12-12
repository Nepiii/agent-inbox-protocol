//! `agent-inbox self-install --to <dir>` (Decision 016, 3): the verified program installs
//! itself, with the guarantees of `scripts/install-release.py`. It is a narrow install
//! operation, not a general copy tool:
//!
//! - [`check_staged`]: it runs only as the copy the installer staged. The running program
//!   is a regular file named `agent-inbox` (no link), in a folder that is the person's own,
//!   mode 0700, not a link, holding exactly the two regular files `agent-inbox` and
//!   `THIRD-PARTY-NOTICES` and nothing else. The folders above it are not checked (the
//!   installer stages with `mktemp -d`, under `/tmp` or `$TMPDIR`).
//! - [`check_destination`]: `--to` is a plain absolute path that does not exist.
//! - [`trusted_parent`]: every folder from `/` down to the destination's parent is a real
//!   folder, owned by the person or root, that nobody else may write in, by mode or by an
//!   access-control entry ([`crate::connect::check_directory`]'s walk). Checked before
//!   anything is made, and again just before the publish.
//! - [`Stage`]: a fresh private folder (exclusive, 0700) inside the destination's parent,
//!   so that the publish is one rename on one file system. Only the two verified files are
//!   copied into it, from the opened staged files, each written new (exclusive) as
//!   install-release.py writes them: the program 0700, the notices 0600.
//! - [`smoke`]: the copy is run once by its exact path (`--help`, an empty environment,
//!   bounded time) and must exit 0 and answer `Usage: agent-inbox setup`.
//! - [`rename_noreplace`]: the publish, one exclusive atomic rename that fails if the
//!   destination exists, even one made a moment ago (Linux `renameat2(RENAME_NOREPLACE)`,
//!   macOS `renamex_np(RENAME_EXCL)`). There is no other way to publish.
//!
//! On every failure only what this run made is removed (its staging folder and the two
//! files it wrote there); never the destination, never the running staged folder. It reads
//! no standard input, no secret, no inbox store, and opens no network connection.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The refusal codes of `self-install`, each printed in brackets after its line. They are
/// its own: self-install never sends a usage report, so they are not in
/// [`crate::cli::ERROR_CODES`]. docs/cli.md lists them (a test checks it).
pub const CODES: &[(&str, &str)] = &[
    ("usage", "the arguments are not exactly --to and one folder"),
    ("platform-unsupported", "self-install runs on Linux and macOS only"),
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
        "the private staging folder next to the destination could not be made or filled",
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

/// The arguments after `self-install`: exactly `--to <dir>`.
pub fn parse(args: &[String]) -> Result<PathBuf, Refusal> {
    match args {
        [flag, dir] if flag == "--to" => Ok(PathBuf::from(dir)),
        _ => Err(refuse(
            "usage",
            "self-install takes exactly --to <dir> (agent-inbox self-install --to <dir>)",
        )),
    }
}

/// `agent-inbox self-install`, as the program runs it: the running program is the staged
/// copy, the destination is checked from `/` down.
pub fn run(args: &[String]) -> Result<(), Refusal> {
    let to = parse(args)?;
    // SAFETY: these four calls have no preconditions and cannot fail.
    let (uid, euid, gid, egid) = unsafe {
        (
            libc::getuid(),
            libc::geteuid(),
            libc::getgid(),
            libc::getegid(),
        )
    };
    if uid != euid || gid != egid {
        return Err(refuse(
            "privileges-changed",
            "it does not run with privileges other than the person's own",
        ));
    }
    let exe = std::env::current_exe().map_err(|_| {
        refuse(
            "not-staged",
            "it runs only as the program the installer staged (its own path cannot be read)",
        )
    })?;
    install(&exe, &to, euid, None, SMOKE_LIMIT)
}

/// For tests only, and absent from a normal build: [`run`]'s steps for the staged program
/// at `staged_program` (instead of the running one), with the destination's folders
/// checked from `check_below` down only (a test's private scratch folder; the folders above
/// it belong to the machine), and the smoke run bounded by `smoke_limit`.
#[cfg(feature = "test-support")]
pub fn install_checking_below(
    staged_program: &Path,
    to: &Path,
    check_below: &Path,
    smoke_limit: Duration,
) -> Result<(), Refusal> {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    install(staged_program, to, me, Some(check_below), smoke_limit)
}

fn install(
    exe: &Path,
    to: &Path,
    me: u32,
    top: Option<&Path>,
    smoke_limit: Duration,
) -> Result<(), Refusal> {
    let staged = check_staged(exe, me)?;
    let (parent, name) = check_destination(to)?;
    trusted_parent(&parent, me, top)?;
    let stage = Stage::create(&parent, &name, me)?;
    let outcome = (|| {
        stage.fill(&staged)?;
        smoke(&stage.path.join(PROGRAM), smoke_limit)?;
        // The checks hold through publication: the parent again, then the exclusive rename,
        // which refuses a destination that appeared meanwhile.
        trusted_parent(&parent, me, top)?;
        publish(&stage.path, to)
    })();
    match outcome {
        Ok(()) => {
            stage.published();
            // The rename is durable once the parent is synced; it has happened already, so
            // a failure here changes nothing that was done.
            if let Ok(dir) = open_dir(&parent) {
                let _ = File::from(dir).sync_all();
            }
            Ok(())
        }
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
    if dir_meta.uid() != me {
        return Err(not_staged(format!("{} is not your own folder", shown(dir))));
    }
    if dir_meta.mode() & 0o7777 != 0o700 {
        return Err(not_staged(format!(
            "{} is not private: its mode is {:o}, not 700",
            shown(dir),
            dir_meta.mode() & 0o7777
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
        if name == PROGRAM && (m.dev(), m.ino()) != (meta.dev(), meta.ino()) {
            return Err(not_staged(format!(
                "{} is not the running program",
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
        Ok(_) => {
            return Err(refuse(
                "destination-exists",
                format!(
                    "{} exists already: move it away yourself, then run this again",
                    shown(to)
                ),
            ))
        }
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

/// Every folder from `/` down to `parent` (from `top` down only, in tests): a real folder,
/// owned by `me` or root, that neither group nor others may write in, by mode or by an
/// access-control entry; nothing on the way is a link. A shared sticky folder (`/tmp`) is
/// refused too. Whatever cannot be checked counts as unsafe.
pub fn trusted_parent(parent: &Path, me: u32, top: Option<&Path>) -> Result<(), Refusal> {
    crate::connect::check_directory_below(parent, me, top).map_err(|u| {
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
fn open_at(dir: &OwnedFd, name: &str, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    let raw = unsafe {
        libc::openat(
            dir.as_raw_fd(),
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

/// This run's private staging folder next to the destination, and what it wrote in it.
/// Dropped without [`Stage::published`] or [`Stage::discard`], it is removed.
pub struct Stage {
    path: PathBuf,
    dir: OwnedFd,
    written: std::cell::RefCell<Vec<&'static str>>,
    done: std::cell::Cell<bool>,
}

fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Stage {
    /// A new folder `.<name>.staging-<random>` in `parent`, made exclusively (an existing
    /// one is never used), the person's own, exactly 0700.
    fn create(parent: &Path, name: &str, me: u32) -> Result<Self, Refusal> {
        let failed = |why: &str| {
            refuse(
                "staging-failed",
                format!("the staging folder in {} {why}", shown(parent)),
            )
        };
        for _ in 0..8 {
            let path = parent.join(format!(
                ".{name}.staging-{}",
                random_hex().map_err(|_| failed("could not be named"))?
            ));
            match std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
                .create(&path)
            {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(failed("could not be made")),
            }
            // From here on the folder is this run's: it is removed on any failure.
            let opened = open_dir(&path);
            let Ok(dir) = opened else {
                let _ = std::fs::remove_dir(&path);
                return Err(failed("could not be opened"));
            };
            let stage = Self {
                path,
                dir,
                written: Default::default(),
                done: Default::default(),
            };
            let file = File::from(
                stage
                    .dir
                    .try_clone()
                    .map_err(|_| failed("could not be opened"))?,
            );
            file.set_permissions(std::fs::Permissions::from_mode(0o700))
                .map_err(|_| failed("could not be made private"))?;
            let m = file.metadata().map_err(|_| failed("could not be read"))?;
            if !m.is_dir() || m.uid() != me || m.mode() & 0o7777 != 0o700 {
                return Err(failed("is not private"));
            }
            return Ok(stage);
        }
        Err(failed("could not be given a new name"))
    }

    /// The two staged files copied in, from their opened descriptors, each written new
    /// with its mode, then synced, and the folder synced.
    fn fill(&self, staged: &Staged) -> Result<(), Refusal> {
        for (name, source, len) in &staged.files {
            let mode = MEMBERS
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0o600, |m| m.1);
            let failed = |why: &str| {
                refuse(
                    "staging-failed",
                    format!("{name} could not be {why} in {}", shown(&self.path)),
                )
            };
            let mut target = open_at(
                &self.dir,
                name,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                mode as libc::c_uint,
            )
            .map_err(|_| failed("written"))?;
            self.written.borrow_mut().push(name);
            target
                .set_permissions(std::fs::Permissions::from_mode(mode))
                .map_err(|_| failed("made private"))?;
            let mut from = source.try_clone().map_err(|_| failed("read"))?;
            std::io::Seek::rewind(&mut from).map_err(|_| failed("read"))?;
            let copied = io::copy(&mut (&from).take(MAX_MEMBER + 1), &mut target)
                .map_err(|_| failed("copied"))?;
            if copied != *len {
                return Err(failed("copied whole (its size changed)"));
            }
            target.sync_all().map_err(|_| failed("synced"))?;
        }
        File::from(self.dir.try_clone().map_err(|_| {
            refuse(
                "staging-failed",
                format!("{} could not be synced", shown(&self.path)),
            )
        })?)
        .sync_all()
        .map_err(|_| {
            refuse(
                "staging-failed",
                format!("{} could not be synced", shown(&self.path)),
            )
        })
    }

    /// Published: the folder is the destination now, and nothing is removed.
    fn published(&self) {
        self.done.set(true);
    }

    /// Removes what this run made: the files it wrote, then its folder. Nothing else is
    /// removed; a folder that holds anything else is left, and named.
    fn discard(&self) -> Result<(), PathBuf> {
        if self.done.replace(true) {
            return Ok(());
        }
        for name in self.written.borrow().iter() {
            if let Ok(c) = CString::new(*name) {
                // SAFETY: `c` is NUL-terminated and the folder's descriptor is open.
                unsafe { libc::unlinkat(self.dir.as_raw_fd(), c.as_ptr(), 0) };
            }
        }
        std::fs::remove_dir(&self.path).map_err(|_| self.path.clone())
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
    let mut child = Command::new(program)
        .arg("--help")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed("could not be started"))?;
    let stdout = child.stdout.take();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            let _ = stdout.take(SMOKE_OUTPUT).read_to_end(&mut out);
        }
        let _ = send.send(out);
    });
    let deadline = Instant::now() + limit;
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
    // until the limit.
    let out = receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()) + Duration::from_secs(1))
        .map_err(|_| failed("did not finish its output in time"))?;
    let first = out.split(|b| *b == b'\n').next().unwrap_or_default();
    if !status.success() || first != SMOKE_ANSWER.as_bytes() {
        return Err(failed("did not answer as expected"));
    }
    Ok(())
}

/// One exclusive, atomic rename: it fails with `AlreadyExists` if `dst` exists, whatever it
/// is. Linux: `renameat2` with `RENAME_NOREPLACE`; macOS: `renamex_np` with `RENAME_EXCL`.
/// Where neither is available (an old kernel, a file system without it), it fails with
/// `Unsupported` rather than rename in a way that could replace something.
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    let s = CString::new(src.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let d = CString::new(dst.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    #[cfg(target_os = "linux")]
    // SAFETY: both paths are NUL-terminated; the system call reads them only.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            s.as_ptr(),
            libc::AT_FDCWD,
            d.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both paths are NUL-terminated; the call reads them only.
    let r = unsafe { libc::renamex_np(s.as_ptr(), d.as_ptr(), libc::RENAME_EXCL) } as libc::c_long;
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

fn publish(stage: &Path, to: &Path) -> Result<(), Refusal> {
    rename_noreplace(stage, to).map_err(|e| match e.kind() {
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
    })
}

#[cfg(test)]
mod tests {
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
        let src = root.join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("f"), b"new").unwrap();
        let empty = root.join("empty");
        std::fs::create_dir(&empty).unwrap();
        let full = root.join("full");
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("g"), b"old").unwrap();
        let file = root.join("file");
        std::fs::write(&file, b"old").unwrap();
        for dst in [&empty, &full, &file] {
            let e = rename_noreplace(&src, dst).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{dst:?}");
            assert_eq!(std::fs::read(src.join("f")).unwrap(), b"new");
        }
        assert_eq!(std::fs::read(full.join("g")).unwrap(), b"old");
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        assert!(std::fs::read_dir(&empty).unwrap().next().is_none());
        // And as self-install words it.
        let r = publish(&src, &full).unwrap_err();
        assert_eq!(r.code, "destination-exists");
        assert!(
            r.message.contains("exists now: nothing was replaced"),
            "{}",
            r.message
        );
        let fresh = root.join("fresh");
        rename_noreplace(&src, &fresh).unwrap();
        assert!(!src.exists());
        assert_eq!(std::fs::read(fresh.join("f")).unwrap(), b"new");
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

    #[test]
    fn the_arguments_are_exactly_to_and_a_folder() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse(&args(&["--to", "/x/aip"])).unwrap(),
            PathBuf::from("/x/aip")
        );
        for bad in [
            &[][..],
            &["--to"][..],
            &["/x/aip"][..],
            &["--to", "/x", "--to", "/y"][..],
            &["--to=/x"][..],
            &["--dir", "/x"][..],
            &["--help"][..],
        ] {
            assert_eq!(parse(&args(bad)).unwrap_err().code, "usage", "{bad:?}");
        }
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
