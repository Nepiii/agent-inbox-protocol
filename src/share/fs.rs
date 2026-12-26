//! Files and folders reached from an open descriptor, never by a path again and never
//! through a link.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// The folder at `path`; a symbolic link there is refused.
pub(super) fn open_folder(path: &Path) -> io::Result<OwnedFd> {
    let c = c_name(path.as_os_str())?;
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

/// `name` in the folder `dir`, for reading.
pub(super) fn open_at(dir: &impl AsFd, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
    open_with(dir, name, flags | libc::O_RDONLY, 0)
}

/// A new file `name` in `dir`, owner-only, for writing. Fails if anything is there.
pub(super) fn create_at(dir: &impl AsFd, name: &OsStr) -> io::Result<OwnedFd> {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
    open_with(dir, name, flags, 0o600)
}

fn open_with(
    dir: &impl AsFd,
    name: &OsStr,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> io::Result<OwnedFd> {
    let c = c_name(name)?;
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
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// A new folder `name` in `dir`, owner-only, opened. Fails if anything is there.
pub(super) fn make_folder_at(dir: &impl AsFd, name: &OsStr) -> io::Result<OwnedFd> {
    let c = c_name(name)?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    if unsafe { libc::mkdirat(dir.as_fd().as_raw_fd(), c.as_ptr(), 0o700) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let made = open_at(dir, name, libc::O_DIRECTORY)?;
    set_mode(&made, 0o700)?;
    Ok(made)
}

/// The permission bits of an open file or folder, whatever the umask was.
pub(super) fn set_mode(fd: &impl AsFd, mode: u32) -> io::Result<()> {
    // SAFETY: the descriptor is open while borrowed.
    if unsafe { libc::fchmod(fd.as_fd().as_raw_fd(), mode as libc::mode_t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Removes `name` from `dir`: a file or a link itself, or with `AT_REMOVEDIR` an empty folder.
pub(super) fn unlink_at(dir: &impl AsFd, name: &OsStr, flags: libc::c_int) -> io::Result<()> {
    let c = c_name(name)?;
    // SAFETY: `c` is NUL-terminated and `dir` is open while borrowed.
    if unsafe { libc::unlinkat(dir.as_fd().as_raw_fd(), c.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn stat(fd: &impl AsFd) -> io::Result<libc::stat> {
    // SAFETY: an all-zero `stat` is a valid value to be overwritten by fstat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: the descriptor is open while borrowed and `st` is writable.
    if unsafe { libc::fstat(fd.as_fd().as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

pub(super) fn file_type(fd: &impl AsFd) -> io::Result<libc::mode_t> {
    Ok(stat(fd)?.st_mode & libc::S_IFMT)
}

/// What is at `name` in `dir`, without following a link or opening it.
pub(super) fn type_at(dir: &impl AsFd, name: &OsStr) -> io::Result<libc::mode_t> {
    let c = c_name(name)?;
    // SAFETY: an all-zero `stat` is a valid value to be overwritten by fstatat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is NUL-terminated, `dir` is open while borrowed, and `st` is writable.
    let r = unsafe {
        libc::fstatat(
            dir.as_fd().as_raw_fd(),
            c.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st.st_mode & libc::S_IFMT)
}

fn clear_errno() {
    // SAFETY: errno is this thread's own.
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = 0;
    }
    // SAFETY: errno is this thread's own.
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = 0;
    }
}

/// The names in the folder `dir`, sorted by their bytes, without `.` and `..`. More than
/// `most` names is an error, before they are all read.
pub(super) fn names_in(dir: &impl AsFd, most: usize) -> io::Result<Vec<OsString>> {
    // A descriptor of its own: a duplicate would share its reading position with `dir`.
    let own = open_at(dir, OsStr::new("."), libc::O_DIRECTORY)?.into_raw_fd();
    // SAFETY: `own` is an open folder owned by nothing else; on success the stream owns it.
    let stream = unsafe { libc::fdopendir(own) };
    if stream.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: fdopendir failed, so `own` is still ours.
        drop(unsafe { OwnedFd::from_raw_fd(own) });
        return Err(e);
    }
    let mut names = Vec::new();
    let result = loop {
        clear_errno();
        // SAFETY: `stream` is open and used by this thread only.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            let e = io::Error::last_os_error();
            break match e.raw_os_error() {
                Some(0) | None => Ok(()),
                Some(_) => Err(e),
            };
        }
        // SAFETY: `d_name` is NUL-terminated and valid until the next readdir.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if names.len() == most {
            break Err(io::Error::other("too many names in one folder"));
        }
        names.push(OsString::from_vec(name.to_vec()));
    };
    // SAFETY: `stream` is open; this closes it and its descriptor.
    unsafe { libc::closedir(stream) };
    result?;
    names.sort();
    Ok(names)
}
