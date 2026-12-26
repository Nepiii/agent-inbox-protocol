//! An admitted snapshot, read only (Decision 017, layer 1, "How the copy is made", and
//! layer 2, "The send boundary, exactly"): a revision folder the inbox staged, and the
//! manifest of what it holds.
//!
//! Loading opens the folder once with `O_DIRECTORY | O_NOFOLLOW` and reaches every file from
//! that descriptor with `openat(.., O_NOFOLLOW | O_CLOEXEC)`, never by a path again. Each
//! file must be a regular file (checked with `fstat` on the opened descriptor), have the
//! manifest's size, and hash to the manifest's SHA-256; the manifest must hash to the digest
//! the owner's yes named. Any mismatch fails the load.
//!
//! The descriptors stay open: [`Snapshot::verified_span`], used at the send boundary, reads
//! the whole file again through the descriptor that was checked, verifies it against the
//! manifest once more, and only then cuts the span from those bytes.
//!
//! Staging (making a revision from the owner's folder) is not here.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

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

/// A matching line found by [`Snapshot::search`]: the span `first..=last` of `entry`, and
/// how many of the words it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hit {
    pub entry: u32,
    pub first: u32,
    pub last: u32,
    pub score: u32,
}

/// Why a span was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanError {
    /// No such entry, or the lines do not exist in it (lines are numbered from 1, and
    /// `first <= last`).
    OutOfRange,
    /// The file's bytes, read again, no longer match the manifest.
    Changed,
}

struct Entry {
    path: String,
    size: u64,
    sha256: [u8; 32],
    file: File,
    /// The verified bytes, as they were at load.
    bytes: Vec<u8>,
    /// The byte offset at which each line starts.
    starts: Vec<usize>,
}

/// An admitted revision, verified against its manifest.
pub struct Snapshot {
    digest: String,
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

        let root = open_folder(revision).map_err(SnapshotError::Folder)?;
        let mut entries = Vec::with_capacity(parsed.entries.len());
        for (index, e) in parsed.entries.into_iter().enumerate() {
            let bad = |why| SnapshotError::Entry {
                index,
                path: e.path.clone(),
                why,
            };
            let sha256 = unhex(&e.sha256).expect("checked above");
            let file = open_beneath(&root, &e.path).map_err(bad)?;
            let bytes = read_whole(&file, e.size).map_err(|_| bad("could not be read"))?;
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
                file,
                bytes,
                starts,
            });
        }
        Ok(Snapshot { digest, entries })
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

    /// The same span as [`Snapshot::read`], read again through the descriptor that was
    /// checked at load, after the whole file was verified once more against the manifest.
    /// This is what may be sent beyond the inbox.
    pub fn verified_span(&self, entry: u32, first: u32, last: u32) -> Result<Vec<u8>, SpanError> {
        if !self.span_exists(entry, first, last) {
            return Err(SpanError::OutOfRange);
        }
        let e = &self.entries[entry as usize];
        let bytes = read_whole(&e.file, e.size).map_err(|_| SpanError::Changed)?;
        if bytes.len() as u64 != e.size || <[u8; 32]>::from(Sha256::digest(&bytes)) != e.sha256 {
            return Err(SpanError::Changed);
        }
        let starts = line_starts(&bytes);
        Ok(bytes[span_range(&starts, bytes.len(), first, last)].to_vec())
    }

    /// The lines holding any of `words` (compared in lower case), at most `max_hits`, the
    /// lines with the most distinct words first, then in manifest and line order.
    pub fn search(&self, words: &[String], max_hits: usize) -> Vec<Hit> {
        let words: Vec<String> = words
            .iter()
            .map(|w| w.to_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        let mut hits = Vec::new();
        if words.is_empty() || max_hits == 0 {
            return hits;
        }
        for (i, e) in self.entries.iter().enumerate() {
            for (n, _) in e.starts.iter().enumerate() {
                let line = n as u32 + 1;
                let range = span_range(&e.starts, e.bytes.len(), line, line);
                let text = String::from_utf8_lossy(&e.bytes[range]).to_lowercase();
                let score = words.iter().filter(|w| text.contains(w.as_str())).count() as u32;
                if score > 0 {
                    hits.push(Hit {
                        entry: i as u32,
                        first: line,
                        last: line,
                        score,
                    });
                }
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then(a.entry.cmp(&b.entry))
                .then(a.first.cmp(&b.first))
        });
        hits.truncate(max_hits);
        hits
    }
}

/// A plain relative path: components joined by `/`, none empty, `.` or `..`, no NUL, at
/// most [`MAX_PATH_BYTES`].
fn valid_path(path: &str) -> bool {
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

fn hex(bytes: &[u8; 32]) -> String {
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

fn open_folder(path: &Path) -> io::Result<OwnedFd> {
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

fn open_at(dir: &impl AsFd, name: &str, flags: libc::c_int) -> io::Result<OwnedFd> {
    let c = CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    let raw = unsafe {
        libc::openat(
            dir.as_fd().as_raw_fd(),
            c.as_ptr(),
            flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` was just opened here and is owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

fn file_type(fd: &impl AsFd) -> io::Result<libc::mode_t> {
    // SAFETY: an all-zero `stat` is a valid value to be overwritten by fstat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptor is open while borrowed and `st` is writable.
    if unsafe { libc::fstat(fd.as_fd().as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st.st_mode & libc::S_IFMT)
}

/// The regular file at the relative `path` beneath `root`: each folder is opened from its
/// parent's descriptor, nothing is followed, and every opened descriptor is checked.
fn open_beneath(root: &OwnedFd, path: &str) -> Result<File, &'static str> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().expect("a valid path has a component");
    let mut held: Option<OwnedFd> = None;
    for part in parts {
        let dir = {
            let at: &OwnedFd = held.as_ref().unwrap_or(root);
            open_at(at, part, libc::O_DIRECTORY)
                .map_err(|_| "is not beneath a plain folder of the revision")?
        };
        if file_type(&dir).map_err(|_| "could not be checked")? != libc::S_IFDIR {
            return Err("is not beneath a plain folder of the revision");
        }
        held = Some(dir);
    }
    let at: &OwnedFd = held.as_ref().unwrap_or(root);
    let fd = open_at(at, name, libc::O_NONBLOCK).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            "is a symbolic link"
        } else {
            "could not be opened"
        }
    })?;
    if file_type(&fd).map_err(|_| "could not be checked")? != libc::S_IFREG {
        return Err("is not a regular file");
    }
    // The descriptor was opened non-blocking so that opening a pipe could not hang; a
    // regular file reads the same either way.
    Ok(File::from(fd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_spans() {
        let b = b"one\ntwo\nthree";
        let s = line_starts(b);
        assert_eq!(s, vec![0, 4, 8]);
        assert_eq!(&b[span_range(&s, b.len(), 1, 1)], b"one\n");
        assert_eq!(&b[span_range(&s, b.len(), 2, 3)], b"two\nthree");
        assert!(line_starts(b"").is_empty());
        assert_eq!(line_starts(b"a\n"), vec![0]);
    }

    #[test]
    fn paths() {
        for ok in ["a", "a/b.md", "x y/z"] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in ["", "/a", "a/", "a//b", "./a", "a/../b", "..", "a\0b"] {
            assert!(!valid_path(bad), "{bad:?}");
        }
    }
}
