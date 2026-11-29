//! The directory an agent keeps its store in, and who else could have written to it.
//!
//! The encryption library reads its database files before the passphrase is of any
//! use, so the files themselves have to be trustworthy: a database or write-ahead log
//! prepared by someone else must never be opened (RUSTSEC-2026-0459 is one way such a
//! pair can hurt; the rule does not depend on that one defect). Before the store is
//! opened, therefore:
//!
//! - a new store directory is created for its owner only (mode 0700);
//! - an existing one is refused unless it belongs to the current user and gives group
//!   and others no access at all;
//! - everything in it must belong to the current user and be a plain file or
//!   directory (no links);
//! - no directory above it may be one that somebody else could use to swap the store
//!   for another. Going up from the store, the directories below the first one that
//!   belongs to the current user and gives group and others no access (the highest
//!   one, if there are several) are not looked
//!   at: nobody else can reach them. That directory and every one above it, or all of
//!   them if there is none, must be owned by the current user or by root and must not
//!   be writable by group or others (a sticky directory such as `/tmp` is accepted,
//!   since others cannot rename entries there).
//!
//! This cannot tell a store the owner made from one the owner copied in from
//! elsewhere. Importing a store is not supported and must not be done.

use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};

/// Makes sure `dir` exists and may be used as a store, or says why not. The text names
/// paths and modes only.
#[cfg(unix)]
pub(crate) fn prepare(dir: &Path) -> Result<(), String> {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // The library would create this one with the process's default mode.
    let crypto = dir.join("crypto");
    if !crypto.exists() {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&crypto)
            .map_err(|e| format!("{}: {e}", crypto.display()))?;
    }
    check(dir, me)
}

#[cfg(not(unix))]
pub(crate) fn prepare(dir: &Path) -> Result<(), String> {
    // No ownership or mode to check on this platform. The pilot runs on Linux.
    std::fs::create_dir_all(dir.join("crypto")).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn check(dir: &Path, me: u32) -> Result<(), String> {
    let dir = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let stat = |path: &Path| {
        std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))
    };

    let own = stat(&dir)?;
    if !own.is_dir() || own.uid() != me {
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
    let mut inside = vec![dir.clone()];
    while let Some(folder) = inside.pop() {
        let entries =
            std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| e.to_string())?.path();
            let meta = stat(&path)?;
            if meta.uid() != me || !(meta.is_file() || meta.is_dir()) {
                return Err(format!(
                    "{} was not made by the current user, or is not a plain file or directory",
                    path.display()
                ));
            }
            if meta.is_dir() {
                inside.push(path);
            }
        }
    }

    // What is above it, from the store's parent up to the root.
    let mut above = Vec::new();
    let mut folder = dir.parent();
    while let Some(path) = folder {
        let meta = stat(path)?;
        above.push((path.to_owned(), meta.uid(), meta.mode()));
        folder = path.parent();
    }
    check_above(&above, me)
}

/// `above` lists the directories above a store, nearest first, as (path, owner, mode).
#[cfg(unix)]
fn check_above(above: &[(std::path::PathBuf, u32, u32)], me: u32) -> Result<(), String> {
    const STICKY: u32 = 0o1000;
    // Below a directory that only the current user can enter, nobody else can reach
    // anything. From that directory upwards, each one counts.
    let private =
        |(_, owner, mode): &(std::path::PathBuf, u32, u32)| *owner == me && mode & 0o077 == 0;
    // The highest such directory is the one to use: the fewer directories above it,
    // the fewer need to be safe, and every directory below it is shielded by it.
    let from = above.iter().rposition(private).unwrap_or(0);
    for (path, owner, mode) in &above[from..] {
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

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().mode() & 0o7777
    }

    fn chmod(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A private place for one test: a directory of the current user with mode 0700,
    /// so that whatever the test arranges beneath it is all that matters.
    fn private(name: &str) -> std::path::PathBuf {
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
    /// else can enter the directory.
    #[test]
    fn a_new_store_directory_is_for_its_owner_only() {
        let root = private("new");
        let store = root.join("a").join("store");
        prepare(&store).unwrap();
        assert_eq!(mode(&store), 0o700);
        assert_eq!(mode(&store.join("crypto")), 0o700);
        assert_eq!(mode(&root.join("a")), 0o700);
        std::fs::write(store.join("state.json"), "{}").unwrap();
        chmod(&store.join("state.json"), 0o664);
        prepare(&store).unwrap();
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
            let refused = check(&store, me()).unwrap_err();
            assert!(refused.contains("must be mode 700"), "{loose:o}: {refused}");
        }
        chmod(&store.join("crypto"), 0o777);
        chmod(&store, 0o700);
        check(&store, me()).unwrap();
    }

    /// The directories above a store, as the rule sees them. With no private
    /// directory on the way, every one counts: writable by group or by others is
    /// refused, a sticky one is accepted, one of another user is refused, root's and
    /// the user's own are accepted. Beneath a directory that only the user can enter,
    /// loose directories do not matter; but that directory and what is above it do.
    #[test]
    fn a_directory_above_the_store_that_others_could_use_is_refused() {
        let (me, root, other) = (1000, 0, 1001);
        let chain = |entries: &[(&str, u32, u32)]| -> Vec<(std::path::PathBuf, u32, u32)> {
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

    /// A store, or a file in it, that another user made is refused, and so is a link
    /// in it. (Another user is played by checking as a different user ID.)
    #[test]
    fn a_store_someone_else_made_is_refused() {
        let root = private("foreign");
        let store = root.join("store");
        prepare(&store).unwrap();
        std::fs::write(store.join("crypto").join("db.sqlite3"), "x").unwrap();
        std::fs::write(store.join("crypto").join("db.sqlite3-wal"), "x").unwrap();
        check(&store, me()).unwrap();
        let refused = check(&store, me() + 1).unwrap_err();
        assert!(
            refused.contains("not a directory of the current user"),
            "{refused}"
        );

        std::os::unix::fs::symlink(
            store.join("crypto").join("db.sqlite3"),
            store.join("crypto").join("linked.sqlite3-wal"),
        )
        .unwrap();
        let refused = check(&store, me()).unwrap_err();
        assert!(
            refused.contains("not a plain file or directory"),
            "{refused}"
        );
    }
}
