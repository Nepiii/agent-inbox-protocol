//! Files the program makes in the owner's directory: owner-only (mode 0600), whatever
//! the process's umask is.
//!
//! The directory itself is the owner's only (mode 0700, checked by
//! [`crate::storedir`]), so this is defence in depth, applied when a file is made: a
//! file that already exists keeps its mode until it is replaced (`state.json` and
//! `markers.json` are, at their next write). The umask is never changed; each file is
//! made with mode 0600 and then set to exactly 0600.
//!
//! - [`create`]: a new file, refused if anything is at the path already.
//! - [`create_or_nothing`]: the same, for a caller that removes the file again if it
//!   cannot finish: an error always means that nothing of the call is at the path.
//! - [`staging`]: the staging file of an atomic replacement. Whatever an earlier write
//!   left at its path is removed first, so a loose leftover is never reused: the file
//!   is always new, and the file it replaces becomes owner-only with the rename.
//! - [`lock`]: a lock file. A new one is owner-only; an existing one is opened as it is,
//!   with its mode unchanged.
//!
//! Files the owner wrote (rules, facts) are rewritten only by the guided commands
//! ([`crate::guided`]: `rule add`, `fact add`, `remove`) when the owner runs one, through
//! [`staging`]; the encryption library's files are never changed here.

use std::{fs::File, io, path::Path};

/// A new file at `path` for the owner only (0600, whatever the umask). Fails if
/// anything is there already, a link included.
pub(crate) fn create(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        let file = options.open(path)?;
        // The umask can only have taken bits away; this sets exactly 0600 either way.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    options.open(path)
}

/// [`create`], for a caller that cleans up after itself: an error always means that
/// nothing of this call is at `path`. If anything was there already, nothing is made and
/// it is left as it is. If the file was made and its mode then cannot be set, it is
/// removed again before the error is returned (it is this call's: it was made new).
pub(crate) fn create_or_nothing(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        // An error here: nothing was made.
        let file = options.open(path)?;
        if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o600)) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(e);
        }
        Ok(file)
    }
    #[cfg(not(unix))]
    options.open(path)
}

/// The staging file for an atomic replacement at `path`: anything an earlier write left
/// there is removed, then a new owner-only file is made ([`create`]).
pub(crate) fn staging(path: &Path) -> io::Result<File> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    create(path)
}

/// A lock file at `path`, open for writing: made owner-only if it is new; an existing
/// one is opened as it is.
pub(crate) fn lock(path: &Path) -> io::Result<File> {
    match create(path) {
        Ok(file) => Ok(file),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::OpenOptions::new().write(true).open(path)
        }
        Err(e) => Err(e),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    fn private(name: &str) -> std::path::PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("ownerfile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    /// Under the process's own umask: a new file, a staging file over a loose leftover
    /// and the file it replaces, a new lock file, and the inbox's marker store (its lock
    /// and its staged writes) are all exactly 0600. An existing lock file keeps its
    /// mode, and an existing file is never taken over by `create`. The test below runs
    /// this one alone in a child process for each umask.
    #[test]
    fn files_made_here_are_owner_only() {
        let root = private("modes");
        let made = root.join("config.json");
        drop(create(&made).unwrap());
        assert_eq!(mode(&made), 0o600, "new file");
        assert_eq!(
            create(&made).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );

        // The same for a caller that cleans up after itself: a new file is owner-only,
        // and a file that is there is neither taken over nor changed.
        let staged = root.join("config.json.new-synthetic");
        drop(create_or_nothing(&staged).unwrap());
        assert_eq!(mode(&staged), 0o600, "new staging file");
        std::fs::write(&staged, b"synthetic").unwrap();
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(
            create_or_nothing(&staged).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"synthetic");
        assert_eq!(mode(&staged), 0o640, "a file that was there");

        // Staging over a loose leftover of an earlier write, then the replacement.
        let target = root.join("state.json");
        std::fs::write(&target, b"{}").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o664)).unwrap();
        let tmp = root.join("state.json.tmp");
        std::fs::write(&tmp, b"synthetic leftover").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o666)).unwrap();
        {
            use std::io::Write;
            let mut file = staging(&tmp).unwrap();
            assert_eq!(mode(&tmp), 0o600, "staging file");
            file.write_all(b"{\"synthetic\": true}").unwrap();
        }
        std::fs::rename(&tmp, &target).unwrap();
        assert_eq!(mode(&target), 0o600, "the replaced file");
        assert_eq!(std::fs::read(&target).unwrap(), b"{\"synthetic\": true}");

        // Locks: a new one is owner-only; an existing one is left as it is.
        let new_lock = root.join("agent.lock");
        drop(lock(&new_lock).unwrap());
        assert_eq!(mode(&new_lock), 0o600, "new lock");
        let old_lock = root.join("old.lock");
        std::fs::write(&old_lock, b"").unwrap();
        std::fs::set_permissions(&old_lock, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(lock(&old_lock).unwrap());
        assert_eq!(mode(&old_lock), 0o644, "an existing lock keeps its mode");

        // The inbox's marker store, through its own code: its lock and its writes.
        let markers = root.join("markers.json");
        let mut store = crate::inbox::MarkerStore::create(&markers).unwrap();
        let now = time::OffsetDateTime::now_utc();
        store
            .claim(
                "pairing-0001",
                "synthetic-request",
                now + time::Duration::hours(1),
                now,
            )
            .unwrap();
        assert_eq!(mode(&markers.with_extension("lock")), 0o600, "marker lock");
        assert_eq!(mode(&markers), 0o600, "marker file");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The same checks under the umasks that would otherwise leave files readable or
    /// writable by group or others (0000, 0002, 0022), each in a child process that
    /// runs only that test, so that no other test's files are made under the changed
    /// umask. The umask is set in the child before it starts (`sh -c 'umask …; exec'`).
    #[test]
    fn files_made_here_are_owner_only_under_any_umask() {
        let me = std::env::current_exe().unwrap();
        for mask in ["0000", "0002", "0022"] {
            let out = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(format!(
                    "umask {mask}; exec \"$0\" --exact ownerfile::tests::files_made_here_are_owner_only --test-threads=1"
                ))
                .arg(&me)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && text.contains("test result: ok. 1 passed"),
                "umask {mask}: {text}{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
