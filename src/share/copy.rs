//! The copy of the files an owner chose (Decision 017, layer 1, "How the copy is made").
//!
//! [`stage`] opens the chosen folder once and reaches everything below it from that
//! descriptor, one name at a time, following no link (so there is no longer path for
//! `openat2` to resolve). What an opened descriptor is (`fstat`)
//! decides; a regular file is read from that same descriptor, and read again if it changed
//! meanwhile. The copy goes into a new folder below the inbox's own, is flushed, and
//! then read back and checked against its manifest before [`stage`] returns. Only the owner
//! can enter or change these folders (0700; files 0400). The inbox never edits a finished
//! revision.
//! The owner's files are only read.
//!
//! Two limits, for the owner to know when choosing files:
//!
//! - A hard link is a regular file like any other, and is copied. Its link count could say
//!   that the file has another name, not where.
//! - A change is seen by the file's size and its two times. Where the file system's clock is
//!   coarse, a rewrite with as many bytes, in the same tick as the last change, can be missed.
//!   The copy is still exactly what the owner is shown and what its manifest names.
//!
//! ```text
//! <inbox>/shares/rev-<32 hex>/manifest      0400
//! <inbox>/shares/rev-<32 hex>/files/...     folders 0700, files 0400
//! ```
//!
//! The caller holds the inbox's lock: two programs staging or sweeping at once is not
//! provided for.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::choose::{is_docs_folder, is_readme, is_text_name, never_offered, Choice, Why};
use super::fs;
use super::snapshot::{
    hex, manifest_bytes, manifest_digest, open_made, proves, valid_path, Flaw, ManifestEntry,
    Snapshot, SnapshotError, MAX_ENTRIES, MAX_MANIFEST_BYTES, MAX_TOTAL_BYTES,
};

/// The folder of all copies, below the inbox's own folder.
pub const SHARES: &str = "shares";
const FILES: &str = "files";
const MANIFEST: &str = "manifest";
/// How deep a docs folder is followed.
const MAX_DEPTH: usize = 32;
/// At most this many names are looked at in one import, whatever they are.
const MAX_NAMES: usize = 20_000;

/// A file or folder that is not in the copy. `path` is for the owner's screen; a name that is
/// not UTF-8 is shown with replacement characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub path: String,
    pub why: Why,
}

/// Why nothing was staged. Whatever had been copied is removed.
#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error("the chosen folder could not be opened: {0}")]
    Folder(io::Error),
    #[error("the chosen folder holds the inbox, or is inside it")]
    Inbox,
    #[error("{path} cannot be shared ({why:?})")]
    Refused { path: String, why: Why },
    /// With what was met and left out.
    #[error("there is no text file to share here")]
    Nothing(Vec<LeftOut>),
    #[error("more than {MAX_ENTRIES} files")]
    TooManyFiles,
    #[error("more than {} MB of text", MAX_TOTAL_BYTES / 1024 / 1024)]
    TooManyBytes,
    #[error("the folder is too large to look through")]
    TooManyNames,
    #[error("{0} kept changing while it was copied")]
    Changing(String),
    #[error("the copy could not be written: {0}")]
    Write(io::Error),
    #[error("the copy could not be verified: {0}")]
    Verify(SnapshotError),
}

/// A finished copy: verified, and not yet anybody's to ask.
#[derive(Debug)]
pub struct Staged {
    /// The name of its folder below [`SHARES`]. Generated; it says nothing about the project.
    pub revision: String,
    /// What the copy holds. Its digest is what the owner's yes names.
    pub snapshot: Snapshot,
    /// What was met and is not in the copy.
    pub left_out: Vec<LeftOut>,
    /// The copied files that had more than one name when they were read, by their path here.
    /// The other name may be anywhere, this folder included. A file system that does not
    /// count names says one, so a file that is not listed may have another name too.
    pub other_names: Vec<String>,
}

/// Copies what `choice` takes from `folder` into the inbox folder `inbox`.
pub fn stage(folder: &Path, choice: &Choice, inbox: &Path) -> Result<Staged, StageError> {
    stage_watched(folder, choice, inbox, None, &mut |_, _| {})
}

/// What README and docs leaves out of the chosen folder itself, for one line on the owner's
/// screen: it is in no copy, no list and no log, so it has no `Debug`.
#[derive(Default)]
pub(super) struct Beside {
    /// Regular files with an ending of text whose names can be shown as they are. Whether they
    /// are text, or could be shared, is not known: none was opened.
    pub count: usize,
    /// The first of those names that are clear in a list, at most [`Beside::NAMED`].
    pub names: Vec<String>,
}

impl Beside {
    pub const NAMED: usize = 3;

    fn note(&mut self, dir: &OwnedFd, name: &str) {
        if never_offered(name).is_some()
            || !is_text_name(name)
            || !valid_path(name)
            || crate::cli::inert_text(name) != name
            || !matches!(fs::type_at(dir, name.as_ref()), Ok(libc::S_IFREG))
        {
            return;
        }
        self.count += 1;
        if !name.contains([',', ':', ';', '"']) && name.trim() == name && !name.contains("  ") {
            self.names.push(name.to_owned());
            self.names.sort_unstable();
            self.names.truncate(Self::NAMED);
        }
    }
}

/// [`stage`] for README and docs, and what is beside them.
pub(super) fn stage_docs(folder: &Path, inbox: &Path) -> Result<(Staged, Beside), StageError> {
    let mut beside = Beside::default();
    let choice = Choice::ReadmeAndDocs;
    let staged = stage_watched(folder, &choice, inbox, Some(&mut beside), &mut |_, _| {})?;
    Ok((staged, beside))
}

/// A moment inside the copying of one file, for the tests that change it just then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The name was listed or given; it is not open yet.
    Named,
    /// It is open and was seen to be a regular file.
    Opened,
    /// Its bytes were read; whether it changed is asked next.
    Read,
}

fn stage_watched(
    folder: &Path,
    choice: &Choice,
    inbox: &Path,
    beside: Option<&mut Beside>,
    watch: &mut dyn FnMut(Step, &str),
) -> Result<Staged, StageError> {
    let source = fs::open_folder(folder).map_err(StageError::Folder)?;
    let theirs = std::fs::canonicalize(folder).map_err(StageError::Folder)?;
    let ours = std::fs::canonicalize(inbox).map_err(StageError::Write)?;
    if theirs.starts_with(&ours) || ours.starts_with(&theirs) {
        return Err(StageError::Inbox);
    }
    let shares = shares_folder(inbox).map_err(StageError::Write)?;
    let id = random_hex().map_err(StageError::Write)?;
    let making = Making::new(&shares, format!("new-{id}")).map_err(StageError::Write)?;
    let files = fs::make_folder_at(&making.dir, FILES.as_ref()).map_err(StageError::Write)?;

    let mut import = Import {
        files: &files,
        entries: Vec::new(),
        left_out: Vec::new(),
        other_names: Vec::new(),
        total: 0,
        names: 0,
        beside,
        watch,
    };
    match choice {
        Choice::ReadmeAndDocs => import.readme_and_docs(&source)?,
        Choice::Named(paths) => import.named(&source, paths)?,
    }
    let Import {
        mut entries,
        left_out,
        mut other_names,
        ..
    } = import;
    if entries.is_empty() {
        return Err(StageError::Nothing(left_out));
    }
    other_names.sort_unstable();
    entries.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let manifest = manifest_bytes(&entries);
    let digest = manifest_digest(&manifest);
    write_new(&making.dir, MANIFEST, &manifest).map_err(StageError::Write)?;
    seal(&files).map_err(StageError::Write)?;
    // Read back from the disk, not from what was in memory.
    let snapshot =
        Snapshot::load_from(files, &manifest, &digest, true).map_err(StageError::Verify)?;
    let revision = format!("rev-{id}");
    making.publish(&revision).map_err(StageError::Write)?;
    Ok(Staged {
        revision,
        snapshot,
        left_out,
        other_names,
    })
}

/// Until it is set to `None`, no file of a copy can be opened on this thread.
#[cfg(feature = "test-support")]
pub fn set_failing(errno: Option<i32>) {
    super::fs::faults::set_failing(errno);
}

/// The revision `revision` of `inbox`, verified against `digest`, the one the yes named.
/// An error either proves that it is another one, or another's by now, or is
/// [`SnapshotError::unread`].
pub fn open(inbox: &Path, revision: &str, digest: &str) -> Result<Snapshot, SnapshotError> {
    let folder = |e: io::Error| match proves(&e) {
        true => SnapshotError::Folder(e),
        false => SnapshotError::Unread(e),
    };
    let flaw = |flaw| match flaw {
        Flaw::Other(why) => SnapshotError::Folder(io::Error::other(why)),
        Flaw::Unread(e) => SnapshotError::Unread(e),
    };
    if !is_revision(revision) {
        return Err(folder(io::ErrorKind::InvalidInput.into()));
    }
    const MISSING: &str = "is not there as the inbox made it";
    let shares = fs::open_folder(&inbox.join(SHARES)).map_err(folder)?;
    let is_folder = libc::O_DIRECTORY;
    let dir = open_made(&shares, revision, is_folder, true, 0o500, MISSING).map_err(flaw)?;
    let file = open_made(&dir, MANIFEST, libc::O_NONBLOCK, true, 0o400, MISSING);
    let file = file.map_err(flaw)?;
    if fs::file_type(&file).map_err(SnapshotError::Unread)? != libc::S_IFREG {
        return Err(SnapshotError::Manifest("not a regular file".into()));
    }
    let mut manifest = Vec::new();
    File::from(file)
        .take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut manifest)
        .map_err(SnapshotError::Unread)?;
    let files = open_made(&dir, FILES, is_folder, true, 0o500, MISSING).map_err(flaw)?;
    Snapshot::load_from(files, &manifest, digest, true)
}

/// Removes one revision. One that is not there is not an error.
pub fn remove(inbox: &Path, revision: &str) -> io::Result<()> {
    if !is_revision(revision) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    match fs::open_folder(&inbox.join(SHARES)) {
        Ok(shares) => remove_tree(&shares, revision.as_ref()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Removes every revision whose name is not in `keep`, and what a stopped [`stage`] left.
/// One that can't be removed keeps none of the others here; the next sweep tries it again.
/// Anything else in the folder is not ours and stays.
pub fn sweep(inbox: &Path, keep: &[&str]) -> io::Result<()> {
    let shares = match fs::open_folder(&inbox.join(SHARES)) {
        Ok(shares) => shares,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut all = Ok(());
    for name in fs::names_in(&shares, usize::MAX)? {
        let Some(text) = name.to_str() else { continue };
        let unfinished = text.strip_prefix("new-").is_some_and(is_id);
        if unfinished || (is_revision(text) && !keep.contains(&text)) {
            all = all.and(remove_tree(&shares, &name));
        }
    }
    all
}

fn is_id(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_revision(name: &str) -> bool {
    name.strip_prefix("rev-").is_some_and(is_id)
}

fn random_hex() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn shares_folder(inbox: &Path) -> io::Result<OwnedFd> {
    let inbox = fs::open_folder(inbox)?;
    match fs::make_folder_at(&inbox, SHARES.as_ref()) {
        Ok(made) => {
            sync(&inbox)?;
            Ok(made)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let there = fs::open_at(&inbox, SHARES.as_ref(), libc::O_DIRECTORY)?;
            fs::set_mode(&there, 0o700)?;
            Ok(there)
        }
        Err(e) => Err(e),
    }
}

/// The folder a copy is made in. Dropped before it is published, it is removed.
struct Making<'a> {
    shares: &'a OwnedFd,
    name: String,
    dir: OwnedFd,
    published: bool,
}

impl<'a> Making<'a> {
    fn new(shares: &'a OwnedFd, name: String) -> io::Result<Self> {
        let dir = fs::make_folder_at(shares, name.as_ref())?;
        Ok(Making {
            shares,
            name,
            dir,
            published: false,
        })
    }

    fn publish(mut self, revision: &str) -> io::Result<()> {
        sync(&self.dir)?;
        crate::selfinstall::rename_noreplace_at(self.shares, &self.name, revision)?;
        // From here the copy has its final name: that is what a failure has to remove.
        self.name = revision.to_owned();
        sync(&self.dir)?;
        sync(self.shares)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        if !self.published {
            // What cannot be removed now is found by the next `sweep`.
            let _ = remove_tree(self.shares, self.name.as_ref());
        }
    }
}

struct Import<'a> {
    files: &'a OwnedFd,
    entries: Vec<ManifestEntry>,
    left_out: Vec<LeftOut>,
    other_names: Vec<String>,
    total: u64,
    names: usize,
    beside: Option<&'a mut Beside>,
    watch: &'a mut dyn FnMut(Step, &str),
}

/// What an opened name turned out to be.
enum Opened {
    Folder(OwnedFd),
    File(File),
}

impl Import<'_> {
    fn leave_out(&mut self, path: String, why: Why) {
        self.left_out.push(LeftOut { path, why });
    }

    fn names_in(&mut self, dir: &OwnedFd) -> Result<Vec<std::ffi::OsString>, StageError> {
        let most = MAX_NAMES - self.names;
        let names = fs::names_in(dir, most).map_err(|_| StageError::TooManyNames)?;
        self.names += names.len();
        Ok(names)
    }

    fn readme_and_docs(&mut self, source: &OwnedFd) -> Result<(), StageError> {
        for name in self.names_in(source)? {
            // Only names that this choice asks about are opened or listed.
            let Some(text) = name.to_str() else { continue };
            let (readme, docs) = (is_readme(text), is_docs_folder(text));
            if !readme && !docs {
                if let Some(beside) = self.beside.as_mut() {
                    beside.note(source, text);
                }
                continue;
            }
            match self.offered(source, &name, text) {
                Some(Opened::File(file)) if readme => self.take_or_leave(file, text)?,
                Some(Opened::Folder(dir)) if docs => self.docs(&dir, text, 1)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn docs(&mut self, dir: &OwnedFd, at: &str, depth: usize) -> Result<(), StageError> {
        if depth > MAX_DEPTH {
            return Err(StageError::TooManyNames);
        }
        for name in self.names_in(dir)? {
            let path = format!("{at}/{}", name.to_string_lossy());
            match self.offered(dir, &name, &path) {
                Some(Opened::Folder(dir)) => self.docs(&dir, &path, depth + 1)?,
                Some(Opened::File(file)) if is_text_name(&path) => {
                    self.take_or_leave(file, &path)?;
                }
                // A picture, a script: not what this choice is about.
                Some(Opened::File(_)) | None => {}
            }
        }
        Ok(())
    }

    /// Opens `name` if its name allows it; what is not offered is written down.
    fn offered(&mut self, dir: &OwnedFd, name: &OsStr, path: &str) -> Option<Opened> {
        let refused = match name.to_str() {
            None => Some(Why::OddName),
            Some(text) => never_offered(text),
        };
        let opened = match refused {
            Some(why) => Err(why),
            None => self.open(dir, name, path),
        };
        match opened {
            Ok(opened) => Some(opened),
            Err(why) => {
                self.leave_out(path.to_owned(), why);
                None
            }
        }
    }

    fn open(&mut self, dir: &OwnedFd, name: &OsStr, path: &str) -> Result<Opened, Why> {
        (self.watch)(Step::Named, path);
        // Non-blocking, so that a pipe cannot hold the import; a regular file reads the same.
        let fd = fs::open_at(dir, name, libc::O_NONBLOCK).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                return Why::Missing;
            }
            match fs::type_at(dir, name) {
                Ok(libc::S_IFLNK) => Why::Link,
                Ok(libc::S_IFREG | libc::S_IFDIR) | Err(_) => Why::Unreadable,
                Ok(_) => Why::NotAFile,
            }
        })?;
        match fs::file_type(&fd) {
            Ok(libc::S_IFREG) => {
                (self.watch)(Step::Opened, path);
                Ok(Opened::File(File::from(fd)))
            }
            Ok(libc::S_IFDIR) => Ok(Opened::Folder(fd)),
            Ok(_) => Err(Why::NotAFile),
            Err(_) => Err(Why::Unreadable),
        }
    }

    fn named(&mut self, source: &OwnedFd, paths: &[String]) -> Result<(), StageError> {
        let mut paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        paths.sort_unstable();
        paths.dedup();
        for path in paths {
            let refused = |why| StageError::Refused {
                path: path.to_owned(),
                why,
            };
            if !valid_path(path) {
                return Err(refused(Why::OddName));
            }
            if let Some(why) = path.split('/').find_map(never_offered) {
                return Err(refused(why));
            }
            let mut held: Option<OwnedFd> = None;
            let mut parts = path.split('/').peekable();
            while let Some(part) = parts.next() {
                let dir = held.as_ref().unwrap_or(source);
                match (
                    self.open(dir, part.as_ref(), path).map_err(refused)?,
                    parts.peek().is_some(),
                ) {
                    (Opened::Folder(dir), true) => held = Some(dir),
                    (Opened::File(file), false) => {
                        if let Some(why) = self.take(file, path)? {
                            return Err(refused(why));
                        }
                        break;
                    }
                    (Opened::File(_), true) => return Err(refused(Why::Missing)),
                    (Opened::Folder(_), false) => return Err(refused(Why::NotAFile)),
                }
            }
        }
        Ok(())
    }

    fn take_or_leave(&mut self, file: File, path: &str) -> Result<(), StageError> {
        if let Some(why) = self.take(file, path)? {
            self.leave_out(path.to_owned(), why);
        }
        Ok(())
    }

    /// Copies one opened regular file, or says why it is not text to share.
    fn take(&mut self, file: File, path: &str) -> Result<Option<Why>, StageError> {
        if !valid_path(path) {
            return Ok(Some(Why::OddName));
        }
        if self.entries.len() == MAX_ENTRIES {
            return Err(StageError::TooManyFiles);
        }
        let room = MAX_TOTAL_BYTES - self.total;
        let (bytes, names) = match self.read_unchanged(&file, path, room)? {
            Ok(read) => read,
            Err(why) => return Ok(Some(why)),
        };
        if std::str::from_utf8(&bytes).is_err() || bytes.contains(&0) {
            return Ok(Some(Why::NotText));
        }
        self.write(path, &bytes).map_err(StageError::Write)?;
        self.total += bytes.len() as u64;
        if names > 1 {
            self.other_names.push(path.to_owned());
        }
        self.entries.push(ManifestEntry {
            path: path.to_owned(),
            size: bytes.len() as u64,
            sha256: hex(&Sha256::digest(&bytes).into()),
        });
        Ok(None)
    }

    /// The whole file from its descriptor, at most `room` bytes, as it was at one moment: if
    /// it changed while it was read it is read once more, and then given up. With it, how many
    /// names the file had just before or just after, whichever is more.
    fn read_unchanged(
        &mut self,
        file: &File,
        path: &str,
        room: u64,
    ) -> Result<Result<(Vec<u8>, u64), Why>, StageError> {
        for _ in 0..2 {
            let Ok((before, names_before)) = state_of(file) else {
                return Ok(Err(Why::Unreadable));
            };
            let Ok(bytes) = read_at_most(file, room + 1) else {
                return Ok(Err(Why::Unreadable));
            };
            (self.watch)(Step::Read, path);
            let Ok((after, names_after)) = state_of(file) else {
                return Ok(Err(Why::Unreadable));
            };
            if before == after {
                if bytes.len() as u64 > room {
                    return Err(StageError::TooManyBytes);
                }
                if bytes.len() as i128 == i128::from(before.0) {
                    return Ok(Ok((bytes, names_before.max(names_after))));
                }
            }
        }
        Err(StageError::Changing(path.to_owned()))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let (folders, name) = match path.rsplit_once('/') {
            Some((folders, name)) => (Some(folders), name),
            None => (None, path),
        };
        let mut held: Option<OwnedFd> = None;
        for part in folders.into_iter().flat_map(|f| f.split('/')) {
            let at = held.as_ref().unwrap_or(self.files);
            let dir = match fs::make_folder_at(at, part.as_ref()) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    fs::open_at(at, part.as_ref(), libc::O_DIRECTORY)?
                }
                made => made?,
            };
            held = Some(dir);
        }
        write_new(held.as_ref().unwrap_or(self.files), name, bytes)
    }
}

/// Size, modification time and change time: what says that a file was written to.
type FileState = (i64, i64, i64, i64, i64);

/// That, and the number of names the file has.
#[allow(clippy::unnecessary_cast)] // the types differ between systems
fn state_of(file: &File) -> io::Result<(FileState, u64)> {
    let st = fs::stat(file)?;
    let state = (
        st.st_size as i64,
        st.st_mtime as i64,
        st.st_mtime_nsec as i64,
        st.st_ctime as i64,
        st.st_ctime_nsec as i64,
    );
    Ok((state, st.st_nlink as u64))
}

fn read_at_most(file: &File, limit: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    while (out.len() as u64) < limit {
        let want = (limit - out.len() as u64).min(buf.len() as u64) as usize;
        match file.read_at(&mut buf[..want], out.len() as u64) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn write_new(dir: &OwnedFd, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::from(fs::create_at(dir, name.as_ref())?);
    file.write_all(bytes)?;
    fs::set_mode(&file, 0o400)?;
    file.sync_all()
}

/// Flushes an open folder's own entries.
fn sync(dir: &OwnedFd) -> io::Result<()> {
    File::from(dir.try_clone()?).sync_all()
}

/// Flushes every folder from `dir` down. They stay writable for their owner (0700): in a 0500
/// one nothing can be deleted, so `rm -rf` of the inbox would leave the copied files behind.
/// So an entry can be replaced: what is used is checked against the manifest every time.
fn seal(dir: &OwnedFd) -> io::Result<()> {
    for name in fs::names_in(dir, usize::MAX)? {
        if fs::type_at(dir, &name)? == libc::S_IFDIR {
            seal(&fs::open_at(dir, &name, libc::O_DIRECTORY)?)?;
        }
    }
    sync(dir)
}

/// Removes the folder `name` of `parent` and all that is in it, following no link.
fn remove_tree(parent: &OwnedFd, name: &OsStr) -> io::Result<()> {
    let dir = match fs::open_at(parent, name, libc::O_DIRECTORY) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    fs::set_mode(&dir, 0o700)?;
    for inner in fs::names_in(&dir, usize::MAX)? {
        if fs::type_at(&dir, &inner)? == libc::S_IFDIR {
            remove_tree(&dir, &inner)?;
        } else {
            fs::unlink_at(&dir, &inner, 0)?;
        }
    }
    fs::unlink_at(parent, name, libc::AT_REMOVEDIR)?;
    sync(parent)
}

#[cfg(test)]
#[path = "copy_tests.rs"]
mod tests;
