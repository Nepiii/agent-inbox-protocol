//! The closed box around the answerer (Decision 017, layer 2), proved with the real program
//! and the real launcher: on Linux bubblewrap and the answerer's own filters
//! (`answerer_box/linux.rs`), on macOS Seatbelt on a validated version
//! (`answerer_box/macos.rs`). One suite on both systems, each running its own tests.
#![cfg(any(target_os = "linux", target_os = "macos"))]

#[cfg(target_os = "linux")]
#[path = "answerer_box/linux.rs"]
mod linux;
#[cfg(target_os = "macos")]
#[path = "answerer_box/macos.rs"]
mod macos;

/// The soft descriptor limit of this process, set for the life of the value. Both systems
/// use it to leave a descriptor above the soft limit the answerer is started under.
struct SoftLimit(libc::rlimit);

impl SoftLimit {
    fn get() -> libc::rlimit {
        // SAFETY: an all-zero rlimit is a valid value to be overwritten.
        let mut l: libc::rlimit = unsafe { std::mem::zeroed() };
        // SAFETY: `l` is writable.
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) }, 0);
        l
    }

    fn set(soft: libc::rlim_t) -> SoftLimit {
        let saved = Self::get();
        let l = libc::rlimit {
            rlim_cur: soft,
            rlim_max: saved.rlim_max,
        };
        // SAFETY: `l` is a valid rlimit.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &l) }, 0);
        SoftLimit(saved)
    }
}

impl Drop for SoftLimit {
    fn drop(&mut self) {
        // SAFETY: restoring the limit read before.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) };
    }
}
