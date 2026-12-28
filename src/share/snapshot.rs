//! A snapshot, read only (Decision 017, layer 1): the files of a revision the inbox staged
//! ([`super::copy`]), and the manifest of what it holds.
//!
//! Loading opens the folder once with `O_DIRECTORY | O_NOFOLLOW` and reaches every file from
//! that descriptor with `openat(.., O_NOFOLLOW | O_CLOEXEC)`, never by a path again. Each
//! file must be a regular file (checked with `fstat` on the opened descriptor), have the
//! manifest's size, and hash to the manifest's SHA-256; the manifest must hash to the digest
//! the owner's yes named. Any mismatch fails the load. A failure that proves no mismatch (too
//! many open files, an error of the disk) is told apart: [`SnapshotError::unread`].
//!
//! The folder's descriptor stays open, not the files' (a revision may hold more files than a
//! program may have open): [`Snapshot::verified_span`], used for what leaves, reaches the file
//! again from that descriptor, reads it whole, verifies it against the manifest once more, and
//! only then cuts the span from those bytes.
//!
//! It says nothing about the owner's yes: the caller gives the digest that the yes named.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::fs::{file_type, only_ours, open_at, open_folder, stat, stat_at};

/// The manifest format this code reads.
pub const MANIFEST_VERSION: u32 = 1;
/// At most this many files in one revision (Decision 017, layer 1, limits).
pub const MAX_ENTRIES: usize = 500;
/// At most this many bytes in all the files of one revision.
pub const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
/// At most this many bytes of manifest.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// At most this many bytes in one entry's relative path.
pub const MAX_PATH_BYTES: usize = 1024;

/// One file of the manifest: its path relative to the revision folder (components joined
/// with `/`), its size and the SHA-256 of its bytes as lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    v: u32,
    entries: Vec<ManifestEntry>,
}

/// The manifest's bytes for these entries: the RFC 8785 canonical form of
/// `{"entries": [...], "v": 1}`. Entries must be sorted by path for [`Snapshot::load`] to
/// accept the result.
pub fn manifest_bytes(entries: &[ManifestEntry]) -> Vec<u8> {
    let value = serde_json::to_value(ManifestFile {
        v: MANIFEST_VERSION,
        entries: entries.to_vec(),
    })
    .expect("a manifest is plain data");
    serde_json_canonicalizer::to_vec(&value).expect("a manifest is plain data")
}

/// The digest the owner's yes names: SHA-256 of the manifest's bytes, lower-case hex.
pub fn manifest_digest(manifest: &[u8]) -> String {
    hex(&Sha256::digest(manifest).into())
}

/// Why a snapshot was not loaded. It never carries file contents.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("the manifest does not have the admitted digest")]
    ManifestDigest,
    #[error("the manifest is not in the expected form: {0}")]
    Manifest(String),
    #[error("the revision folder could not be opened: {0}")]
    Folder(io::Error),
    #[error("entry {index} ({path}) {why}")]
    Entry {
        index: usize,
        path: String,
        why: &'static str,
    },
    /// It could not be read now. That says nothing about what it holds.
    #[error("the revision could not be read: {0}")]
    Unread(io::Error),
}

impl SnapshotError {
    /// Whether this leaves open what the revision holds. Everything else proves that it is not
    /// the admitted one.
    pub fn unread(&self) -> bool {
        matches!(self, SnapshotError::Unread(_))
    }
}

/// Why a name in a revision was not opened.
pub(super) enum Flaw {
    /// What is there, or that nothing is, is not what the inbox made.
    Other(&'static str),
    /// Nothing is known of it.
    Unread(io::Error),
}

/// An error that says what is there: nothing, a link, or another kind of thing.
pub(super) fn proves(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::InvalidInput
        || matches!(
            e.raw_os_error(),
            Some(libc::ENOENT | libc::ELOOP | libc::ENOTDIR | libc::ENXIO | libc::EOPNOTSUPP)
        )
}

/// `name` in `dir`, for reading. In a copy the inbox made (`made`) it must still be only this
/// user's, with the permissions in `need`. Being refused alone proves no change of them.
pub(super) fn open_made(
    dir: &OwnedFd,
    name: &str,
    flags: libc::c_int,
    made: bool,
    need: libc::mode_t,
    other: &'static str,
) -> Result<OwnedFd, Flaw> {
    const MODE: Flaw = Flaw::Other("has other permissions than the inbox gave it");
    let fd = match open_at(dir, name.as_ref(), flags) {
        Ok(fd) => fd,
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(Flaw::Other("is a symbolic link"));
        }
        Err(e) if proves(&e) => return Err(Flaw::Other(other)),
        Err(e) if made && e.kind() == io::ErrorKind::PermissionDenied => {
            return Err(match stat_at(dir, name.as_ref()) {
                Ok(st) if !only_ours(&st, need) => MODE,
                _ => Flaw::Unread(e),
            });
        }
        Err(e) => return Err(Flaw::Unread(e)),
    };
    if made && !only_ours(&stat(&fd).map_err(Flaw::Unread)?, need) {
        return Err(MODE);
    }
    Ok(fd)
}

/// One entry as [`Snapshot::list`] gives it: what the inbox's own record says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    pub entry: u32,
    pub path: String,
    pub size: u64,
    pub lines: u32,
}

/// Why a span was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanError {
    /// No such entry, or the lines do not exist in it (lines are numbered from 1, and
    /// `first <= last`).
    OutOfRange,
    /// The file's bytes, read again, no longer match the manifest.
    Changed,
    /// The file could not be read now. That says nothing about what it holds.
    Unread,
}

struct Entry {
    path: String,
    size: u64,
    sha256: [u8; 32],
    /// The verified bytes, as they were at load.
    bytes: Vec<u8>,
    /// The byte offset at which each line starts.
    starts: Vec<usize>,
}

/// An admitted revision, verified against its manifest.
pub struct Snapshot {
    digest: String,
    root: OwnedFd,
    /// The inbox made the folder: nobody else may have access to anything in it.
    made: bool,
    entries: Vec<Entry>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("digest", &self.digest)
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl Snapshot {
    /// Loads the revision folder `revision` described by `manifest`, whose digest must be
    /// `admitted_digest`. Every file is opened, checked and verified here.
    pub fn load(
        revision: &Path,
        manifest: &[u8],
        admitted_digest: &str,
    ) -> Result<Snapshot, SnapshotError> {
        let root = open_folder(revision).map_err(SnapshotError::Folder)?;
        Snapshot::load_from(root, manifest, admitted_digest, false)
    }

    /// The same from the revision folder's open descriptor. `made`: the inbox made it.
    pub(super) fn load_from(
        root: OwnedFd,
        manifest: &[u8],
        admitted_digest: &str,
        made: bool,
    ) -> Result<Snapshot, SnapshotError> {
        if manifest.len() > MAX_MANIFEST_BYTES {
            return Err(SnapshotError::Manifest("too large".into()));
        }
        let digest = manifest_digest(manifest);
        if digest != admitted_digest {
            return Err(SnapshotError::ManifestDigest);
        }
        let parsed: ManifestFile = serde_json::from_slice(manifest)
            .map_err(|e| SnapshotError::Manifest(format!("not a manifest ({e})")))?;
        if parsed.v != MANIFEST_VERSION {
            return Err(SnapshotError::Manifest("unknown version".into()));
        }
        // One manifest, one encoding: anything but the canonical form is refused, so the
        // digest names exactly one list.
        let value: serde_json::Value =
            serde_json::from_slice(manifest).map_err(|e| SnapshotError::Manifest(e.to_string()))?;
        let canonical = serde_json_canonicalizer::to_vec(&value)
            .map_err(|e| SnapshotError::Manifest(e.to_string()))?;
        if canonical != manifest {
            return Err(SnapshotError::Manifest("not in canonical form".into()));
        }
        if parsed.entries.len() > MAX_ENTRIES {
            return Err(SnapshotError::Manifest("too many entries".into()));
        }
        let mut total: u64 = 0;
        for (index, e) in parsed.entries.iter().enumerate() {
            let bad = |why| SnapshotError::Entry {
                index,
                path: e.path.clone(),
                why,
            };
            if !valid_path(&e.path) {
                return Err(bad("has a path that is not a plain relative path"));
            }
            if index > 0 && parsed.entries[index - 1].path.as_bytes() >= e.path.as_bytes() {
                return Err(bad("is out of order or repeated"));
            }
            if unhex(&e.sha256).is_none() {
                return Err(bad("has a malformed SHA-256"));
            }
            total = total.saturating_add(e.size);
        }
        if total > MAX_TOTAL_BYTES {
            return Err(SnapshotError::Manifest("too many bytes".into()));
        }

        let mut entries = Vec::with_capacity(parsed.entries.len());
        for (index, e) in parsed.entries.into_iter().enumerate() {
            let bad = |why| SnapshotError::Entry {
                index,
                path: e.path.clone(),
                why,
            };
            let sha256 = unhex(&e.sha256).expect("checked above");
            let file = open_beneath(&root, &e.path, made).map_err(|flaw| match flaw {
                Flaw::Other(why) => bad(why),
                Flaw::Unread(e) => SnapshotError::Unread(e),
            })?;
            let bytes = read_whole(&file, e.size).map_err(SnapshotError::Unread)?;
            if bytes.len() as u64 != e.size {
                return Err(bad("does not have the manifest's size"));
            }
            if <[u8; 32]>::from(Sha256::digest(&bytes)) != sha256 {
                return Err(bad("does not match the manifest's SHA-256"));
            }
            if std::str::from_utf8(&bytes).is_err() {
                return Err(bad("is not UTF-8 text"));
            }
            let starts = line_starts(&bytes);
            if starts.len() > u32::MAX as usize {
                return Err(bad("has too many lines"));
            }
            entries.push(Entry {
                path: e.path,
                size: e.size,
                sha256,
                bytes,
                starts,
            });
        }
        Ok(Snapshot {
            digest,
            root,
            made,
            entries,
        })
    }

    /// The manifest digest this snapshot was admitted under.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the revision holds no file.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The manifest, from the inbox's own record: entry number, path, size, lines.
    pub fn list(&self) -> Vec<Listed> {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, e)| Listed {
                entry: i as u32,
                path: e.path.clone(),
                size: e.size,
                lines: e.starts.len() as u32,
            })
            .collect()
    }

    /// The path of `entry`, if it exists.
    pub fn path(&self, entry: u32) -> Option<&str> {
        self.entries.get(entry as usize).map(|e| e.path.as_str())
    }

    /// The number of lines of `entry`, if it exists.
    pub fn lines(&self, entry: u32) -> Option<u32> {
        self.entries
            .get(entry as usize)
            .map(|e| e.starts.len() as u32)
    }

    /// Whether `first..=last` are lines of `entry`.
    pub fn span_exists(&self, entry: u32, first: u32, last: u32) -> bool {
        self.lines(entry)
            .is_some_and(|n| first >= 1 && first <= last && last <= n)
    }

    /// The bytes of lines `first..=last` of `entry` (numbered from 1, each with its
    /// newline), from the copy verified at load.
    pub fn read(&self, entry: u32, first: u32, last: u32) -> Result<&[u8], SpanError> {
        if !self.span_exists(entry, first, last) {
            return Err(SpanError::OutOfRange);
        }
        let e = &self.entries[entry as usize];
        Ok(&e.bytes[span_range(&e.starts, e.bytes.len(), first, last)])
    }

    /// The same span as [`Snapshot::read`], from the file opened and read again, after the
    /// whole of it was verified once more against the manifest.
    /// This is what may be sent beyond the inbox.
    pub fn verified_span(&self, entry: u32, first: u32, last: u32) -> Result<Vec<u8>, SpanError> {
        if !self.span_exists(entry, first, last) {
            return Err(SpanError::OutOfRange);
        }
        let e = &self.entries[entry as usize];
        let file = open_beneath(&self.root, &e.path, self.made).map_err(|flaw| match flaw {
            Flaw::Other(_) => SpanError::Changed,
            Flaw::Unread(_) => SpanError::Unread,
        })?;
        let bytes = read_whole(&file, e.size).map_err(|_| SpanError::Unread)?;
        if bytes.len() as u64 != e.size || <[u8; 32]>::from(Sha256::digest(&bytes)) != e.sha256 {
            return Err(SpanError::Changed);
        }
        let starts = line_starts(&bytes);
        Ok(bytes[span_range(&starts, bytes.len(), first, last)].to_vec())
    }
}

/// A plain relative path: components joined by `/`, none empty, `.` or `..`, no NUL, at
/// most [`MAX_PATH_BYTES`].
pub(super) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.contains('\0')
        && path
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// The byte offset of each line's start; an empty file has no line.
fn line_starts(bytes: &[u8]) -> Vec<usize> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut starts = vec![0];
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' && i + 1 < bytes.len() {
            starts.push(i + 1);
        }
    }
    starts
}

/// The bytes of lines `first..=last` (checked by the caller), each with its newline.
fn span_range(starts: &[usize], len: usize, first: u32, last: u32) -> std::ops::Range<usize> {
    let start = starts[first as usize - 1];
    let end = starts.get(last as usize).copied().unwrap_or(len);
    start..end
}

pub(super) fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in text.as_bytes().chunks(2).enumerate() {
        out[i] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// The whole file from offset 0, through its descriptor, reading at most `size + 1` bytes
/// so that a file grown past its size is seen as different.
fn read_whole(file: &File, size: u64) -> io::Result<Vec<u8>> {
    let limit = size.saturating_add(1);
    let mut out = Vec::with_capacity(size.min(MAX_TOTAL_BYTES) as usize);
    let mut buf = [0u8; 64 * 1024];
    let mut at: u64 = 0;
    while at < limit {
        let want = ((limit - at) as usize).min(buf.len());
        let n = match file.read_at(&mut buf[..want], at) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        out.extend_from_slice(&buf[..n]);
        at += n as u64;
    }
    Ok(out)
}

/// The regular file at the relative `path` beneath `root`: each folder is opened from its
/// parent's descriptor, nothing is followed, and every opened descriptor is checked.
fn open_beneath(root: &OwnedFd, path: &str, made: bool) -> Result<File, Flaw> {
    const FOLDER: &str = "is not beneath a plain folder of the revision";
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().expect("a valid path has a component");
    let mut held: Option<OwnedFd> = None;
    for part in parts {
        let at: &OwnedFd = held.as_ref().unwrap_or(root);
        let dir = open_made(at, part, libc::O_DIRECTORY, made, 0o500, FOLDER)?;
        if file_type(&dir).map_err(Flaw::Unread)? != libc::S_IFDIR {
            return Err(Flaw::Other(FOLDER));
        }
        held = Some(dir);
    }
    let at: &OwnedFd = held.as_ref().unwrap_or(root);
    let fd = open_made(
        at,
        name,
        libc::O_NONBLOCK,
        made,
        0o400,
        "is not there as a file",
    )?;
    if file_type(&fd).map_err(Flaw::Unread)? != libc::S_IFREG {
        return Err(Flaw::Other("is not a regular file"));
    }
    // The descriptor was opened non-blocking so that opening a pipe could not hang; a
    // regular file reads the same either way.
    Ok(File::from(fd))
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
