//! The directory an agent keeps its store in, and who else could have written to it.
//!
//! The encryption library reads its database files before the passphrase is of any
//! use, so the files themselves have to be trustworthy: a database or write-ahead log
//! prepared by someone else must never be opened (RUSTSEC-2026-0459 is one way such a
//! pair can hurt; the rule does not depend on that one defect).
//!
//! [`prepare`] is the only way to the store directory. It returns the path that was
//! checked, and the agent uses that path, and nothing else, for every file of the
//! store. In this order:
//!
//! 1. The path must be free of aliases: made absolute, it must already be the path the
//!    file system resolves it to. A symbolic link anywhere in it, or a `..`, is
//!    refused, so that nothing is checked under one name and opened under another.
//! 2. The nearest directory of the path that exists, and everything above it, must be
//!    safe (rule below). Nothing is created before that.
//! 3. Missing directories of the path are created for the owner only (mode 0700).
//! 4. The store directory must belong to the current user and give group and others no
//!    access at all; everything in it must belong to the current user and be a plain
//!    file or directory: no symbolic links, and no file with a second name (a hard
//!    link) anywhere.
//! 5. Only then is the library's own directory created, also mode 0700.
//!
//! The rule for the directories above the store: going up from the store, the
//! directories below the first one that belongs to the current user and gives group and
//! others no access (the highest one, if there are several) are not looked at, since
//! nobody else can reach them. That directory and every one above it, or all of them if
//! there is none, must be owned by the current user or by root and must not be writable
//! by group or others (a sticky directory such as `/tmp` is accepted, since others
//! cannot rename entries there).
//!
//! This cannot tell a store the owner made from one the owner copied in from
//! elsewhere. Importing a store is not supported and must not be done.

use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};

/// A store directory that passed every check. Whether its key store has entries is not
/// said here: that is read under the store's lock, from what the library's directory
/// holds then (`agent::Claimed`).
pub(crate) struct Prepared {
    /// The checked path. Every file of the store is opened under this path only.
    pub dir: PathBuf,
}

/// Why a store directory was refused.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// The directory, its contents or its ancestry failed a check.
    Unsafe(String),
    /// Everything passed but one entry: the agent endpoint's own socket in the inbox
    /// (`agent/inbox.sock`, a socket of the current user's), which `run --agent` keeps
    /// there while it runs. Refused all the same; `dir` is the checked path, so that the
    /// caller can tell whether `run` holds the inbox before choosing what to say (#189).
    EndpointSocket { dir: PathBuf, why: String },
}

#[cfg(test)]
impl Refusal {
    pub(crate) fn text(self) -> String {
        match self {
            Refusal::Unsafe(why) | Refusal::EndpointSocket { why, .. } => why,
        }
    }
}

/// Makes sure `dir` may be used as a store and exists. The error text names paths and
/// modes only. (The program uses [`prepare_noting`]; this form is for the tests.)
#[cfg(all(unix, test))]
pub(crate) fn prepare(dir: &Path) -> Result<Prepared, String> {
    prepare_noting(dir).map_err(Refusal::text)
}

/// [`prepare`], telling the agent endpoint's own socket apart from every other refusal.
#[cfg(unix)]
pub(crate) fn prepare_noting(dir: &Path) -> Result<Prepared, Refusal> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    prepare_as_noting(dir, me, &|_, meta| meta.uid())
}

#[cfg(not(unix))]
pub(crate) fn prepare_noting(dir: &Path) -> Result<Prepared, Refusal> {
    prepare(dir).map_err(Refusal::Unsafe)
}

#[cfg(not(unix))]
pub(crate) fn prepare(dir: &Path) -> Result<Prepared, String> {
    // No ownership or mode to check on this platform. The pilot runs on Linux.
    std::fs::create_dir_all(dir.join("crypto")).map_err(|e| e.to_string())?;
    Ok(Prepared {
        dir: dir.to_owned(),
    })
}

/// Who owns a file, as the check sees it. Always the real owner, except in tests.
#[cfg(unix)]
type OwnerOf<'a> = &'a dyn Fn(&Path, &std::fs::Metadata) -> u32;

#[cfg(all(unix, test))]
fn prepare_as(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<Prepared, String> {
    prepare_as_noting(dir, me, owner_of).map_err(Refusal::text)
}

#[cfg(unix)]
fn prepare_as_noting(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<Prepared, Refusal> {
    prepare_steps(dir, me, owner_of)
}

#[cfg(unix)]
fn prepare_steps(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<Prepared, Refusal> {
    let unsafe_ = Refusal::Unsafe;
    let shown = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());

    // 1. No aliases.
    let absolute = std::path::absolute(dir).map_err(|e| unsafe_(shown(dir, e)))?;
    if absolute
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(unsafe_(format!(
            "{}: a store path must not contain ..",
            dir.display()
        )));
    }
    let existing = absolute
        .ancestors()
        .find(|p| std::fs::symlink_metadata(p).is_ok())
        .ok_or_else(|| unsafe_(format!("{}: nothing of this path exists", dir.display())))?
        .to_owned();
    let resolved = existing
        .canonicalize()
        .map_err(|e| unsafe_(shown(&existing, e)))?;
    if resolved != existing {
        return Err(unsafe_(format!(
            "{} is reached through a link; give the store's real path",
            existing.display()
        )));
    }

    // 2. What exists of the path, and what is above it, before anything is created.
    if existing != absolute {
        let meta =
            std::fs::symlink_metadata(&existing).map_err(|e| unsafe_(shown(&existing, e)))?;
        if !meta.is_dir() {
            return Err(unsafe_(format!(
                "{} is not a directory",
                existing.display()
            )));
        }
        let mut chain = vec![(existing.clone(), owner_of(&existing, &meta), meta.mode())];
        chain.extend(above(&existing, owner_of).map_err(unsafe_)?);
        check_above(&chain, me).map_err(unsafe_)?;
        // 3. Created for the owner only. Each new directory is the owner's, so the
        // chain stays safe as it grows.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&absolute)
            .map_err(|e| unsafe_(shown(&absolute, e)))?;
    }

    // 4. The store directory and what is in it, and what is above it. The agent
    // endpoint's own socket is the one entry reported apart, and only once everything
    // else, the ancestry included, has passed.
    if let Some(why) = check_noting(&absolute, me, owner_of).map_err(unsafe_)? {
        return Err(Refusal::EndpointSocket { dir: absolute, why });
    }

    // 5. The library's directory, last: made if it is not there.
    let crypto = absolute.join("crypto");
    if std::fs::symlink_metadata(&crypto).is_err() {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&crypto)
            .map_err(|e| unsafe_(shown(&crypto, e)))?;
    }
    Ok(Prepared { dir: absolute })
}

/// The directory of the agent endpoint's socket (agent requester AR2): made by this
/// process for its owner only (mode 0700) if it is missing, on an alias-free path whose
/// existing part and parents pass the same rule as a store's. It must belong to the
/// current user, give group and others no access, and hold nothing but `socket_name`,
/// which, if present, must be a socket of the current user (left by an earlier run) and
/// is removed. Before anything in it is looked at, the directory is locked (`flock`),
/// so that one endpoint at a time uses it and a live socket is never replaced. Returns
/// the checked path and the lock, which is held for as long as the file is open.
///
/// On macOS, an extended access-control list can let others in whatever the mode says,
/// so the directory and every directory above it must have no entry that allows
/// anything ([`no_access_granted`]); entries that only deny are accepted. On Linux, an
/// access-control list shows in the group bits of the mode, which are checked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn prepare_socket_dir(
    dir: &Path,
    socket_name: &str,
) -> Result<(PathBuf, std::fs::File), String> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    prepare_socket_dir_as(dir, socket_name, me, &|_, meta| meta.uid())
}

/// [`prepare_socket_dir`], with who owns what as `owner_of` says: always the real owner,
/// except in tests. Every check of the path and of the directories above it is made
/// before the directory is locked or anything in it is touched.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn prepare_socket_dir_as(
    dir: &Path,
    socket_name: &str,
    me: u32,
    owner_of: OwnerOf<'_>,
) -> Result<(PathBuf, std::fs::File), String> {
    use std::os::unix::fs::FileTypeExt;
    let shown = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    let absolute = std::path::absolute(dir).map_err(|e| shown(dir, e))?;
    if absolute
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("{}: the path must not contain ..", dir.display()));
    }
    let existing = absolute
        .ancestors()
        .find(|p| std::fs::symlink_metadata(p).is_ok())
        .ok_or_else(|| format!("{}: nothing of this path exists", dir.display()))?
        .to_owned();
    if existing.canonicalize().map_err(|e| shown(&existing, e))? != existing {
        return Err(format!(
            "{} is reached through a link; give the real path",
            existing.display()
        ));
    }
    if existing != absolute {
        let meta = std::fs::symlink_metadata(&existing).map_err(|e| shown(&existing, e))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a directory", existing.display()));
        }
        let mut chain = vec![(existing.clone(), owner_of(&existing, &meta), meta.mode())];
        chain.extend(above(&existing, owner_of)?);
        check_above(&chain, me)?;
        #[cfg(target_os = "macos")]
        no_access_granted(&existing)?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&absolute)
            .map_err(|e| shown(&absolute, e))?;
    }
    let own = std::fs::symlink_metadata(&absolute).map_err(|e| shown(&absolute, e))?;
    if !own.is_dir() || owner_of(&absolute, &own) != me {
        return Err(format!(
            "{} is not a directory of the current user",
            absolute.display()
        ));
    }
    if own.mode() & 0o077 != 0 {
        return Err(format!(
            "{} is accessible to group or others (mode {:o}); the endpoint directory must be mode 700",
            absolute.display(),
            own.mode() & 0o7777
        ));
    }
    // The directories above it, by owner and mode and (macOS) access-control list, all
    // before the lock and before anything in it is removed.
    check_above(&above(&absolute, owner_of)?, me)?;
    #[cfg(target_os = "macos")]
    no_access_granted(&absolute)?;
    let lock = std::fs::File::open(&absolute).map_err(|e| shown(&absolute, e))?;
    {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor belongs to `lock` for the duration of the call.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(format!(
                "{} is in use by another agent endpoint",
                absolute.display()
            ));
        }
    }
    for entry in std::fs::read_dir(&absolute).map_err(|e| shown(&absolute, e))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| shown(&path, e))?;
        let stale_socket = path.file_name().is_some_and(|n| n == socket_name)
            && meta.file_type().is_socket()
            && owner_of(&path, &meta) == me;
        if !stale_socket {
            return Err(format!(
                "{} holds something other than its own socket: {}",
                absolute.display(),
                path.display()
            ));
        }
        std::fs::remove_file(&path).map_err(|e| shown(&path, e))?;
    }
    Ok((absolute, lock))
}

/// An existing private folder, checked and never created: the answerer's work folder on
/// macOS, before any path in it is given to the answerer or to Seatbelt. On the rules of
/// the endpoint directory ([`prepare_socket_dir`]): an absolute path with no `..` and no
/// link anywhere in it (it is the path the file system resolves it to), a real folder
/// (not a link) of the current user, mode exactly 0700, and the directories above it pass
/// the same rule as a store's; on macOS, no access-control entry on it or above it lets
/// anyone in ([`no_access_granted`]).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn check_private_folder(dir: &Path) -> Result<(), String> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    check_private_folder_as(dir, me, &|_, meta| meta.uid())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn check_private_folder_as(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<(), String> {
    let shown = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    if !dir.is_absolute()
        || dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "{}: the work folder must be an absolute path without ..",
            dir.display()
        ));
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| shown(dir, e))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    if dir.canonicalize().map_err(|e| shown(dir, e))? != dir {
        return Err(format!(
            "{} is reached through a link; give the real path",
            dir.display()
        ));
    }
    if owner_of(dir, &meta) != me {
        return Err(format!("{} is not the current user's", dir.display()));
    }
    if meta.mode() & 0o7777 != 0o700 {
        return Err(format!(
            "{} has mode {:o}; the work folder must be mode 700",
            dir.display(),
            meta.mode() & 0o7777
        ));
    }
    check_above(&above(dir, owner_of)?, me)?;
    #[cfg(target_os = "macos")]
    no_access_granted(dir)?;
    Ok(())
}

/// macOS: `path` and every directory above it have no extended access-control entry
/// that allows anything; an entry that only denies is accepted (a home directory has
/// one). This fails closed:
///
/// - Each directory is opened from its parent's descriptor, from `/` down, without
///   following a link (`O_NOFOLLOW`), and must be a directory that is still the one at
///   its path (same device and inode as `lstat` sees). A missing, replaced or linked
///   component is refused.
/// - Its list is read from that descriptor (`acl_get_fd_np`). Only "no extended list"
///   (`ENOENT`, which from a descriptor cannot mean a failed lookup) counts as none;
///   any other error is refused.
/// - Every entry is read, and the iteration must end exactly at the list's last entry
///   with `EINVAL`, as Apple's `acl_get_entry` reports the end. Any entry other than
///   `ACL_EXTENDED_DENY`, an unreadable tag, or an iteration that ends early is refused.
#[cfg(target_os = "macos")]
fn no_access_granted(path: &Path) -> Result<(), String> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let refused = |folder: &Path, why: &str| {
        format!(
            "{}: {why}; the endpoint directory and every directory above it must have no access-control entry that lets others in. Inspect them with ls -led, and choose a new, dedicated endpoint directory under directories that pass; don't change existing access-control lists",
            folder.display()
        )
    };
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut seen = PathBuf::new();
    let mut parent: Option<OwnedFd> = None;
    for component in path.components() {
        let name = match component {
            std::path::Component::RootDir => {
                seen.push("/");
                std::ffi::CString::new("/").expect("no NUL")
            }
            std::path::Component::Normal(name) => {
                seen.push(name);
                std::ffi::CString::new(name.as_bytes())
                    .map_err(|_| refused(&seen, "the name holds a NUL byte"))?
            }
            _ => return Err(refused(path, "the path is not plain and absolute")),
        };
        let raw = match &parent {
            // SAFETY: `name` is NUL-terminated and outlives the call.
            None => unsafe { libc::open(name.as_ptr(), flags) },
            // SAFETY: `parent` is an open directory descriptor; `name` as above.
            Some(dir) => unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) },
        };
        if raw < 0 {
            return Err(refused(
                &seen,
                "it could not be opened as a directory without following a link",
            ));
        }
        // SAFETY: `raw` was just opened here and is owned by nothing else.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let opened =
            std::fs::File::from(fd.try_clone().map_err(|e| refused(&seen, &e.to_string()))?)
                .metadata()
                .map_err(|e| refused(&seen, &e.to_string()))?;
        let at_path =
            std::fs::symlink_metadata(&seen).map_err(|e| refused(&seen, &e.to_string()))?;
        if !opened.is_dir() || (opened.dev(), opened.ino()) != (at_path.dev(), at_path.ino()) {
            return Err(refused(&seen, "it was replaced while it was checked"));
        }
        only_denies(&fd).map_err(|why| refused(&seen, why))?;
        parent = Some(fd);
    }
    Ok(())
}

/// macOS: the extended access-control list of the open file `fd` is absent or holds
/// deny entries only (see [`no_access_granted`]).
#[cfg(target_os = "macos")]
pub(crate) fn only_denies(fd: &std::os::fd::OwnedFd) -> Result<(), &'static str> {
    use std::os::fd::AsRawFd;
    // The ABI of Apple's <sys/acl.h>: `acl_type_t` and `acl_tag_t` are C enums (int),
    // `acl_t` and `acl_entry_t` are pointers to opaque structures.
    /// `ACL_TYPE_EXTENDED` in `acl_type_t`.
    const ACL_TYPE_EXTENDED: libc::c_int = 0x0000_0100;
    /// The entry selectors of `acl_get_entry`.
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    const ACL_NEXT_ENTRY: libc::c_int = -1;
    const ACL_LAST_ENTRY: libc::c_int = -2;
    /// `ACL_EXTENDED_DENY` in `acl_tag_t`. The only tag accepted: a wrong value for any
    /// other constant can only refuse more.
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    type Acl = *mut libc::c_void;
    type Entry = *mut libc::c_void;
    extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> Acl;
        fn acl_get_entry(acl: Acl, entry_id: libc::c_int, entry: *mut Entry) -> libc::c_int;
        fn acl_get_tag_type(entry: Entry, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(object: *mut libc::c_void) -> libc::c_int;
    }
    let errno = || std::io::Error::last_os_error().raw_os_error();
    // SAFETY: `fd` is an open descriptor for the duration of the call.
    let acl = unsafe { acl_get_fd_np(fd.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        return if errno() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err("its access-control list could not be read")
        };
    }
    // Each `acl_get_entry` call: 0 and an entry, or -1 with `EINVAL` past the end.
    let get = |which: libc::c_int| -> Result<Option<Entry>, &'static str> {
        let mut entry: Entry = std::ptr::null_mut();
        // SAFETY: `acl` is a live list (freed only below); `entry` is valid for one
        // write.
        match unsafe { acl_get_entry(acl, which, &mut entry) } {
            0 if !entry.is_null() => Ok(Some(entry)),
            -1 if errno() == Some(libc::EINVAL) => Ok(None),
            _ => Err("its access-control list could not be read to the end"),
        }
    };
    let verdict = (|| {
        let last = get(ACL_LAST_ENTRY)?;
        let mut current = get(ACL_FIRST_ENTRY)?;
        let mut reached_last = last.is_none() && current.is_none();
        while let Some(entry) = current {
            let mut tag: libc::c_int = -1;
            // SAFETY: `entry` belongs to `acl`, which is live; `tag` is valid for one
            // write.
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err("an access-control entry could not be read");
            }
            if tag != ACL_EXTENDED_DENY {
                return Err("it has an access-control entry that is not deny-only");
            }
            reached_last = Some(entry) == last;
            current = get(ACL_NEXT_ENTRY)?;
            if reached_last && current.is_some() {
                return Err("its access-control list went on past its last entry");
            }
        }
        if reached_last {
            Ok(())
        } else {
            Err("its access-control list ended before its last entry")
        }
    })();
    // SAFETY: `acl` came from `acl_get_fd_np` and is freed once.
    unsafe { acl_free(acl) };
    verdict
}

/// The directories above `path`, nearest first, as (path, owner, mode).
#[cfg(unix)]
fn above(path: &Path, owner_of: OwnerOf<'_>) -> Result<Vec<(PathBuf, u32, u32)>, String> {
    let mut chain = Vec::new();
    let mut folder = path.parent();
    while let Some(p) = folder {
        let meta = std::fs::symlink_metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
        chain.push((p.to_owned(), owner_of(p, &meta), meta.mode()));
        folder = p.parent();
    }
    Ok(chain)
}

/// `dir` must be an alias-free absolute path.
#[cfg(all(unix, test))]
fn check(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<(), String> {
    match check_noting(dir, me, owner_of)? {
        None => Ok(()),
        Some(why) => Err(why),
    }
}

/// [`check`], except that the agent endpoint's own socket is returned as `Ok(Some(why))`
/// once everything else has passed, instead of as an error.
#[cfg(unix)]
fn check_noting(dir: &Path, me: u32, owner_of: OwnerOf<'_>) -> Result<Option<String>, String> {
    check_listed_noting(dir, me, owner_of, &|folder: &Path| {
        std::fs::read_dir(folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?
            .map(|entry| entry.map(|e| e.path()).map_err(|e| e.to_string()))
            .collect()
    })
}

/// What a directory lists, as paths. Always `read_dir`, except in tests, which use it
/// to list an entry that is gone by the time it is looked at.
#[cfg(unix)]
type Listing<'a> = &'a dyn Fn(&Path) -> Result<Vec<PathBuf>, String>;

#[cfg(all(unix, test))]
fn check_listed(
    dir: &Path,
    me: u32,
    owner_of: OwnerOf<'_>,
    list: Listing<'_>,
) -> Result<(), String> {
    match check_listed_noting(dir, me, owner_of, list)? {
        None => Ok(()),
        Some(why) => Err(why),
    }
}

#[cfg(unix)]
fn check_listed_noting(
    dir: &Path,
    me: u32,
    owner_of: OwnerOf<'_>,
    list: Listing<'_>,
) -> Result<Option<String>, String> {
    use std::os::unix::fs::FileTypeExt;
    // run --agent's own socket, when its endpoint is in the inbox folder (#189).
    let endpoint_socket = dir
        .join(crate::cli::AGENT_DIR)
        .join(crate::endpoint::SOCKET_NAME);
    let mut endpoint_seen = None;
    let stat = |path: &Path| {
        std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))
    };

    let own = stat(dir)?;
    if !own.is_dir() || owner_of(dir, &own) != me {
        return Err(format!(
            "{} is not a directory of the current user",
            dir.display()
        ));
    }
    if own.mode() & 0o077 != 0 {
        return Err(format!(
            "{} is accessible to group or others (mode {:o}); a store directory must be mode 700",
            dir.display(),
            own.mode() & 0o7777
        ));
    }

    // What is in it: the agent's own files and the library's directory with its files.
    let mut inside = vec![dir.to_owned()];
    while let Some(folder) = inside.pop() {
        for path in list(&folder)? {
            // A file can disappear between the listing and this look at it: SQLite
            // removes its write-ahead log when a connection closes, possibly a
            // connection of an earlier attempt that is still closing. A file that is
            // gone (or is being removed, with no name left) cannot be opened, and
            // nobody but the owner can put one back in this private directory (checked
            // above), so it is skipped. Everything that is there is checked in full.
            let meta = match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
                Ok(meta) if meta.is_file() && meta.nlink() == 0 => continue,
                Ok(meta) => meta,
            };
            if owner_of(&path, &meta) != me || !(meta.is_file() || meta.is_dir()) {
                let why = format!(
                    "{} was not made by the current user, or is not a plain file or directory",
                    path.display()
                );
                if path == endpoint_socket
                    && owner_of(&path, &meta) == me
                    && meta.file_type().is_socket()
                {
                    // Noted, and refused only once everything else has passed.
                    endpoint_seen = Some(why);
                    continue;
                }
                return Err(why);
            }
            // A second name for a file can be anywhere on the same file system, outside
            // the checked tree, and whoever reaches it there can change the file. A
            // store has no reason to link its files, so any file with another name is
            // refused.
            if meta.is_file() && meta.nlink() > 1 {
                return Err(format!(
                    "{} has another name elsewhere (a hard link); a store's files must not",
                    path.display()
                ));
            }
            if meta.is_dir() {
                inside.push(path);
            }
        }
    }

    check_above(&above(dir, owner_of)?, me)?;
    Ok(endpoint_seen)
}

/// `chain` lists directories nearest first, as (path, owner, mode).
#[cfg(unix)]
fn check_above(chain: &[(PathBuf, u32, u32)], me: u32) -> Result<(), String> {
    const STICKY: u32 = 0o1000;
    // Below a directory that only the current user can enter, nobody else can reach
    // anything. From that directory upwards, each one counts.
    let private = |(_, owner, mode): &(PathBuf, u32, u32)| *owner == me && mode & 0o077 == 0;
    // The highest such directory is the one to use: the fewer directories above it,
    // the fewer need to be safe, and every directory below it is shielded by it.
    let from = chain.iter().rposition(private).unwrap_or(0);
    for (path, owner, mode) in &chain[from..] {
        if *owner != me && *owner != 0 {
            return Err(format!(
                "{} belongs to another user, who could replace the store",
                path.display()
            ));
        }
        if mode & 0o022 != 0 && mode & STICKY == 0 {
            return Err(format!(
                "{} is writable by group or others (mode {:o}), who could replace the store",
                path.display(),
                mode & 0o7777
            ));
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn me() -> u32 {
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }

    fn real_owner(_: &Path, meta: &std::fs::Metadata) -> u32 {
        meta.uid()
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().mode() & 0o7777
    }

    fn chmod(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A private place for one test: a directory of the current user with mode 0700.
    fn private(name: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("storedir-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        chmod(&root, 0o700);
        root
    }

    /// A new store is made for its owner only, whatever the process's default mode is,
    /// and is then accepted. Files in it with the default mode do not matter: nobody
    /// else can enter the directory. The returned path is the one checked, and a second
    /// preparation accepts the store as it then is.
    #[test]
    fn a_new_store_directory_is_for_its_owner_only() {
        let root = private("new");
        let store = root.join("a").join("store");
        let first = prepare(&store).unwrap();
        assert_eq!(first.dir.as_path(), store.as_path());
        assert_eq!(mode(&store), 0o700);
        assert_eq!(mode(&store.join("crypto")), 0o700);
        assert_eq!(mode(&root.join("a")), 0o700);
        std::fs::write(store.join("state.json"), "{}").unwrap();
        chmod(&store.join("state.json"), 0o664);
        assert_eq!(prepare(&store).unwrap().dir.as_path(), store.as_path());
    }

    /// An existing store directory that group or others can get into is refused, for
    /// every such mode; with the mode put right it is accepted (positive control).
    #[test]
    fn a_store_directory_open_to_group_or_others_is_refused() {
        let root = private("loose");
        let store = root.join("store");
        prepare(&store).unwrap();
        for loose in [0o770, 0o750, 0o705, 0o701, 0o777, 0o720] {
            chmod(&store, loose);
            let refused = prepare(&store).err().unwrap();
            assert!(refused.contains("must be mode 700"), "{loose:o}: {refused}");
        }
        chmod(&store.join("crypto"), 0o777);
        chmod(&store, 0o700);
        prepare(&store).unwrap();
    }

    /// A path that reaches the store through a link is refused, wherever the link is
    /// and even though the store it leads to is safe: the store is opened only under
    /// the path that was checked. Here one link lies in a directory others can write,
    /// so following it would have skipped exactly the check that matters. Nothing is
    /// created behind a link. The real path is accepted (positive control), and so is
    /// the same path written with `.`.
    #[test]
    fn a_store_reached_through_a_link_is_refused() {
        let root = private("alias");
        let store = root.join("store");
        prepare(&store).unwrap();
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        chmod(&open, 0o777);
        std::os::unix::fs::symlink(&store, open.join("store")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("again")).unwrap();
        for alias in [
            open.join("store"),
            root.join("again").join("store"),
            root.join("again").join("fresh"),
            root.join("open").join("..").join("store"),
        ] {
            let refused = prepare(&alias).err().unwrap();
            assert!(
                refused.contains("link") || refused.contains(".."),
                "{}: {refused}",
                alias.display()
            );
        }
        assert!(!root.join("fresh").exists(), "created behind a link");
        assert_eq!(prepare(&store).unwrap().dir, store);
        assert_eq!(prepare(&root.join(".").join("store")).unwrap().dir, store);
    }

    /// A new store under a directory others can write is refused before anything is
    /// made: no store directory and no crypto directory are left behind for a later
    /// start to find.
    #[test]
    fn a_refused_new_store_leaves_nothing_behind() {
        let root = private("refused-fresh");
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        chmod(&open, 0o777);
        // Whatever is above `root` on this machine may shield it (a private home
        // directory does). So that `open` decides, the directories above `root` are
        // reported as root's: then none of them shields anything.
        let owner_of = |path: &Path, meta: &std::fs::Metadata| {
            if root.starts_with(path) && path != root {
                0
            } else {
                meta.uid()
            }
        };
        chmod(&root, 0o755);
        let store = open.join("deep").join("store");
        let refused = prepare_as(&store, me(), &owner_of).err();
        chmod(&root, 0o700);
        let refused = refused.expect("a new store under a world-writable directory was made");
        assert!(refused.contains("could replace the store"), "{refused}");
        assert!(!open.join("deep").exists(), "made before the check");
        // Positive control: with the real owners, the private directories above
        // `root` on this machine shield `open`, and the same new store is made.
        let shielded = check_above(&above(&open, &real_owner).unwrap(), me()).is_ok();
        if shielded {
            chmod(&root, 0o700);
            let made = prepare(&store).unwrap();
            assert!(made.dir.join("crypto").exists());
        }
    }

    /// Deterministically: the listing names SQLite's write-ahead log, which is gone by
    /// the time it is looked at (as when a closing connection removes it). The store is
    /// accepted. The same listing with the log present but belonging to another user is
    /// refused (control), and so is one where the log has a second name.
    #[test]
    fn a_listed_file_that_is_gone_when_looked_at_is_skipped() {
        let root = private("listed-gone");
        let store = root.join("store");
        prepare(&store).unwrap();
        let wal = store.join("crypto").join("matrix-sdk-crypto.sqlite3-wal");
        let with_wal = |folder: &Path| -> Result<Vec<PathBuf>, String> {
            let mut listed: Vec<PathBuf> = std::fs::read_dir(folder)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            if folder.ends_with("crypto") && !listed.contains(&wal) {
                listed.push(wal.clone());
            }
            Ok(listed)
        };
        assert!(!wal.exists());
        check_listed(&store, me(), &real_owner, &with_wal).unwrap();

        std::fs::write(&wal, b"synthetic").unwrap();
        let foreign = |path: &Path, meta: &std::fs::Metadata| {
            if path == wal.as_path() {
                me() + 1
            } else {
                meta.uid()
            }
        };
        assert!(check_listed(&store, me(), &foreign, &with_wal).is_err());
        std::fs::hard_link(&wal, root.join("elsewhere")).unwrap();
        assert!(check_listed(&store, me(), &real_owner, &with_wal)
            .unwrap_err()
            .contains("another name"));
    }

    /// A file that disappears while the store is being checked (as SQLite's
    /// write-ahead log does when a connection closes) is not a reason to refuse the
    /// store: here a second thread keeps creating and removing such a file while the
    /// check runs again and again. A file that is there is still checked in full.
    #[test]
    fn a_file_that_vanishes_during_the_check_does_not_fail_it() {
        let root = private("vanishing");
        let store = root.join("store");
        prepare(&store).unwrap();
        let wal = store.join("crypto").join("db.sqlite3-wal");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let churn = {
            let (wal, stop) = (wal.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = std::fs::write(&wal, b"synthetic");
                    let _ = std::fs::remove_file(&wal);
                }
            })
        };
        let mut failures = Vec::new();
        for _ in 0..3000 {
            if let Err(why) = check(&store, me(), &real_owner) {
                failures.push(why);
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        churn.join().unwrap();
        assert!(
            failures.is_empty(),
            "{} of 3000 checks failed: {:?}",
            failures.len(),
            failures.first()
        );
        // Positive control: a file of another user is still refused.
        std::fs::write(&wal, b"synthetic").unwrap();
        let owner_of = |path: &Path, meta: &std::fs::Metadata| {
            if path == wal.as_path() {
                me() + 1
            } else {
                meta.uid()
            }
        };
        assert!(check(&store, me(), &owner_of).is_err());
    }

    /// The directories above a store, as the rule sees them. With no private
    /// directory on the way, every one counts: writable by group or by others is
    /// refused, a sticky one is accepted, one of another user is refused, root's and
    /// the user's own are accepted. Beneath a directory that only the user can enter,
    /// loose directories do not matter; but that directory and what is above it do.
    #[test]
    fn a_directory_above_the_store_that_others_could_use_is_refused() {
        let (me, root, other) = (1000, 0, 1001);
        let chain = |entries: &[(&str, u32, u32)]| -> Vec<(PathBuf, u32, u32)> {
            entries
                .iter()
                .map(|(path, owner, mode)| (path.into(), *owner, *mode))
                .collect()
        };
        let safe = [
            ("/srv/app", me, 0o755),
            ("/srv", root, 0o755),
            ("/", root, 0o755),
        ];
        check_above(&chain(&safe), me).unwrap();

        for (loose, why) in [
            (("/srv/app", me, 0o775), "writable by group"),
            (("/srv/app", me, 0o757), "writable by group or others"),
            (("/srv/app", root, 0o777), "writable by group or others"),
            (("/srv/app", other, 0o755), "belongs to another user"),
        ] {
            let refused = check_above(&chain(&[loose, safe[1], safe[2]]), me).unwrap_err();
            assert!(refused.contains(why), "{loose:?}: {refused}");
            // The same directory higher up is just as bad.
            let higher = [safe[0], ("/srv", loose.1, loose.2), safe[2]];
            assert!(check_above(&chain(&higher), me).is_err(), "{loose:?}");
        }
        // Sticky and world-writable, like /tmp: accepted.
        let sticky = [
            ("/tmp/app", me, 0o755),
            ("/tmp", root, 0o1777),
            ("/", root, 0o755),
        ];
        check_above(&chain(&sticky), me).unwrap();

        // Beneath a private directory, loose ones and foreign ones do not count...
        let shielded = [
            ("/home/u/work/app", me, 0o777),
            ("/home/u/work", other, 0o775),
            ("/home/u", me, 0o700),
            ("/home", root, 0o755),
            ("/", root, 0o755),
        ];
        check_above(&chain(&shielded), me).unwrap();
        // ...but what is above the private directory still does: whoever can write
        // there can put another tree in its place.
        let mut exposed = shielded;
        exposed[3] = ("/home", root, 0o777);
        let refused = check_above(&chain(&exposed), me).unwrap_err();
        assert!(refused.contains("/home is writable"), "{refused}");
        // A directory that is private to someone else shields nothing.
        let mut theirs = shielded;
        theirs[2] = ("/home/u", other, 0o700);
        assert!(check_above(&chain(&theirs), me).is_err());
    }

    /// An existing endpoint directory holding a stale socket, below a directory others
    /// can write to, is refused before it is locked or anything in it is touched: the
    /// socket is left where it is. Nothing above `root` may shield it here: those
    /// directories are reported as root's (as in the store test above). Control: with
    /// the parent private to the user, the same directory is accepted and the stale
    /// socket replaced.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_endpoint_under_an_unsafe_parent_is_refused_before_anything_is_touched() {
        // In the system's temporary directory (its real path), whose parents are safe on
        // every machine, so that the control below does not depend on how the checkout's
        // directories are set; and short, so that the socket's path fits an address.
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("sd{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let owner_of = |path: &Path, meta: &std::fs::Metadata| {
            if root.starts_with(path) && path != root {
                0
            } else {
                meta.uid()
            }
        };
        chmod(&root, 0o755);
        let parent = root.join("p");
        let endpoint = parent.join("e");
        std::fs::create_dir_all(&endpoint).unwrap();
        chmod(&endpoint, 0o700);
        let socket = endpoint.join("inbox.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let inode = |p: &Path| std::fs::symlink_metadata(p).unwrap().ino();
        let before = inode(&socket);

        chmod(&parent, 0o777);
        let refused = prepare_socket_dir_as(&endpoint, "inbox.sock", me(), &owner_of).err();
        chmod(&parent, 0o700);
        let refused = refused.expect("an endpoint under a world-writable parent was accepted");
        assert!(refused.contains("writable by group or others"), "{refused}");
        assert_eq!(inode(&socket), before, "the stale socket was touched");

        // Control: a private parent shields it; the stale socket is replaced.
        let (dir, _lock) = prepare_socket_dir_as(&endpoint, "inbox.sock", me(), &owner_of).unwrap();
        assert_eq!(dir, endpoint);
        assert!(!socket.exists(), "the stale socket was not removed");
        chmod(&root, 0o700);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A store of the current user with one file in it that another user owns is
    /// refused, whichever file it is: the database, its write-ahead log, or the agent's
    /// state. Another user is played by reporting a different owner for that one file;
    /// with every file reported as the user's, the store is accepted (positive
    /// control). A link inside the store is refused as well.
    #[test]
    fn a_store_with_a_file_someone_else_made_is_refused() {
        let root = private("foreign");
        let store = root.join("store");
        prepare(&store).unwrap();
        let db = store.join("crypto").join("db.sqlite3");
        let wal = store.join("crypto").join("db.sqlite3-wal");
        let state = store.join("state.json");
        for file in [&db, &wal, &state] {
            std::fs::write(file, "synthetic").unwrap();
        }
        check(&store, me(), &real_owner).unwrap();
        for foreign in [&db, &wal, &state] {
            let owner_of = |path: &Path, meta: &std::fs::Metadata| {
                if path == foreign.as_path() {
                    me() + 1
                } else {
                    meta.uid()
                }
            };
            let refused = check(&store, me(), &owner_of).unwrap_err();
            assert!(
                refused.contains("not made by the current user"),
                "{}: {refused}",
                foreign.display()
            );
        }
        // The store directory itself of another user.
        let owner_of = |path: &Path, meta: &std::fs::Metadata| {
            if path == store.as_path() {
                me() + 1
            } else {
                meta.uid()
            }
        };
        assert!(check(&store, me(), &owner_of)
            .unwrap_err()
            .contains("not a directory of the current user"));

        std::os::unix::fs::symlink(&db, store.join("crypto").join("linked.sqlite3-wal")).unwrap();
        let refused = check(&store, me(), &real_owner).unwrap_err();
        assert!(
            refused.contains("not a plain file or directory"),
            "{refused}"
        );
    }

    /// A file of the store that has a second name is refused, wherever that name is:
    /// outside the store (here in a directory others can write) or inside it. With the
    /// other name gone the store is accepted again (positive control).
    #[test]
    fn a_store_file_with_a_second_name_is_refused() {
        let root = private("hardlink");
        let store = root.join("store");
        prepare(&store).unwrap();
        let wal = store.join("crypto").join("db.sqlite3-wal");
        std::fs::write(&wal, "synthetic").unwrap();
        check(&store, me(), &real_owner).unwrap();
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        chmod(&open, 0o777);
        for other_name in [open.join("wal"), store.join("state.json")] {
            std::fs::hard_link(&wal, &other_name).unwrap();
            let refused = check(&store, me(), &real_owner).unwrap_err();
            assert!(
                refused.contains("another name"),
                "{}: {refused}",
                other_name.display()
            );
            std::fs::remove_file(&other_name).unwrap();
        }
        check(&store, me(), &real_owner).unwrap();
    }

    /// The answerer's work folder: accepted only as a real, private folder of the current
    /// user's, mode 700, on a path with no link; each refusal has its control.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_work_folder_must_be_private() {
        let root = private("work-folder");
        let root = root.canonicalize().unwrap();
        let work = root.join("work");
        std::fs::create_dir(&work).unwrap();
        chmod(&work, 0o700);
        check_private_folder(&work).unwrap();
        // Any access for group or others, or less for the owner.
        for mode in [0o750, 0o705, 0o755, 0o500, 0o1700] {
            chmod(&work, mode);
            assert!(check_private_folder(&work).is_err(), "{mode:o}");
        }
        chmod(&work, 0o700);
        // Another user's.
        let other = |p: &Path, m: &std::fs::Metadata| if p == work { m.uid() + 1 } else { m.uid() };
        assert!(check_private_folder_as(&work, me(), &other).is_err());
        // A link to it, or a path through a link.
        let link = root.join("link");
        std::os::unix::fs::symlink(&work, &link).unwrap();
        assert!(check_private_folder(&link).is_err());
        let via = root.join("via");
        std::os::unix::fs::symlink(&root, &via).unwrap();
        assert!(check_private_folder(&via.join("work")).is_err());
        // A relative path, or one with ..
        assert!(check_private_folder(Path::new("work")).is_err());
        assert!(check_private_folder(&work.join("..").join("work")).is_err());
        // A file, and nothing at all.
        let file = root.join("file");
        std::fs::write(&file, "x").unwrap();
        chmod(&file, 0o700);
        assert!(check_private_folder(&file).is_err());
        assert!(check_private_folder(&root.join("missing")).is_err());
        // The directories above it pass the store's rule (its own tests cover that rule).
        check_private_folder(&work).unwrap();
    }
}
