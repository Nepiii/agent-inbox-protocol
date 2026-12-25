//! The answerer's own confinement on Linux (Decision 017, layer 2, "The answerer's own
//! filter, after start, before it reads anything"), and the probes it runs before readiness
//! ("The per-question probes are regression signals, not proof").
//!
//! The order, all before the `ready` frame and before the question:
//! 1. `no_new_privs`;
//! 2. Landlock, at the highest ABI the kernel has (at least [`MIN_LANDLOCK_ABI`]): every
//!    file system right is handled, none is granted except the read and write rights on the
//!    private scratch folder; execute is granted nowhere. From ABI 4 every TCP bind and
//!    connect is denied, from ABI 6 abstract Unix sockets and signals are scoped;
//! 3. the probes that need the file system and the network namespace (the canary, loopback
//!    and a public address, starting a program, writing outside the scratch);
//! 4. the default-deny seccomp filter ([`worker_filter`]);
//! 5. the socket probe, which the filter answers with `EPERM`;
//! 6. the seal ([`seal_filter`]), stacked on the first, after which creating a socket and
//!    installing another filter kill the process as well.
//!
//! The seccomp policy is written for this worker: after step 6 the answerer only reads and
//! writes its socket, allocates memory and exits (see [`ALLOWED`]).

use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use super::wire::{ProbeReport, Probed};

/// The lowest Landlock ABI the closed box accepts: ABI 1 handles reading, writing and
/// executing files, which is what the box needs from it.
pub const MIN_LANDLOCK_ABI: u32 = 1;

// Landlock (include/uapi/linux/landlock.h). The system call numbers are the same on every
// architecture.
const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH_BENEATH: libc::c_int = 1;

// Bit 0 is execute: handled (in FS_ABI1) and granted nowhere.
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REMOVE_DIR: u64 = 1 << 4;
const FS_REMOVE_FILE: u64 = 1 << 5;
const FS_MAKE_DIR: u64 = 1 << 7;
const FS_MAKE_REG: u64 = 1 << 8;
/// Every right of ABI 1 (execute .. make_sym).
const FS_ABI1: u64 = (1 << 13) - 1;
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;
const FS_IOCTL_DEV: u64 = 1 << 15;
const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;
const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
const SCOPE_SIGNAL: u64 = 1 << 1;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: i32,
}

/// The Landlock ABI of the running kernel, or `None` when Landlock is absent or disabled.
pub fn landlock_abi() -> Option<u32> {
    // SAFETY: with a null attribute and size 0 and the version flag, the call only returns
    // the ABI version.
    let v = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    (v > 0).then_some(v as u32)
}

fn fail(what: &str) -> String {
    format!("{what} failed: {}", io::Error::last_os_error())
}

/// Sets `no_new_privs`: nothing this process starts can gain a privilege, and the filters
/// below may be installed without one.
pub fn no_new_privs() -> Result<(), String> {
    // SAFETY: prctl with integer arguments only.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(fail("no_new_privs"));
    }
    Ok(())
}

/// Restricts this process with Landlock: every right the kernel knows is handled; reading
/// and writing are granted only beneath `scratch` (when given); execute nowhere. Fails when
/// Landlock is absent or below [`MIN_LANDLOCK_ABI`], or the scratch folder cannot be opened.
pub fn landlock(scratch: Option<&str>) -> Result<(), String> {
    let abi = landlock_abi().ok_or("Landlock is not available")?;
    if abi < MIN_LANDLOCK_ABI {
        return Err(format!("Landlock ABI {abi} is too old"));
    }
    let mut fs = FS_ABI1;
    if abi >= 2 {
        fs |= FS_REFER;
    }
    if abi >= 3 {
        fs |= FS_TRUNCATE;
    }
    if abi >= 5 {
        fs |= FS_IOCTL_DEV;
    }
    let net = if abi >= 4 {
        NET_BIND_TCP | NET_CONNECT_TCP
    } else {
        0
    };
    let scoped = if abi >= 6 {
        SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
    } else {
        0
    };
    let attr = RulesetAttr {
        handled_access_fs: fs,
        handled_access_net: net,
        scoped,
    };
    // The attribute's size is what the ABI knows: 8 bytes up to ABI 3, 16 for the network
    // rights (ABI 4 and 5), 24 with the scopes (ABI 6).
    let size = match abi {
        1..=3 => 8usize,
        4 | 5 => 16,
        _ => 24,
    };
    // SAFETY: `attr` is a valid ruleset attribute of at least `size` bytes.
    let fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const RulesetAttr,
            size,
            0u32,
        )
    };
    if fd < 0 {
        return Err(fail("landlock_create_ruleset"));
    }
    // SAFETY: the call returned a new descriptor that nothing else owns.
    let ruleset = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    if let Some(scratch) = scratch {
        let path = CString::new(scratch).map_err(|_| "the scratch path is not a path")?;
        // SAFETY: `path` is NUL-terminated; O_PATH opens without reading.
        let dir = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if dir < 0 {
            return Err(fail("opening the scratch folder"));
        }
        // SAFETY: `open` returned a new descriptor that nothing else owns.
        let dir = unsafe { OwnedFd::from_raw_fd(dir) };
        let mut allowed = FS_READ_FILE
            | FS_READ_DIR
            | FS_WRITE_FILE
            | FS_MAKE_REG
            | FS_MAKE_DIR
            | FS_REMOVE_FILE
            | FS_REMOVE_DIR;
        if abi >= 3 {
            allowed |= FS_TRUNCATE;
        }
        let rule = PathBeneathAttr {
            allowed_access: allowed,
            parent_fd: dir.as_raw_fd(),
        };
        // SAFETY: `rule` is a valid path-beneath attribute; both descriptors are open.
        let r = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset.as_raw_fd(),
                LANDLOCK_RULE_PATH_BENEATH,
                &rule as *const PathBeneathAttr,
                0u32,
            )
        };
        if r != 0 {
            return Err(fail("landlock_add_rule"));
        }
    }
    // SAFETY: restricts this process with the ruleset just built.
    if unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset.as_raw_fd(), 0u32) } != 0 {
        return Err(fail("landlock_restrict_self"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// seccomp

const SECCOMP_SET_MODE_FILTER: libc::c_uint = 1;
const SECCOMP_GET_ACTION_AVAIL: libc::c_uint = 2;
const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_ERRNO: u32 = 0x0005_0000;
const RET_ALLOW: u32 = 0x7fff_0000;

const LD_W_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
const JEQ_K: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
const JGE_K: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
const JSET_K: u16 = 0x45; // BPF_JMP | BPF_JSET | BPF_K
const RET_K: u16 = 0x06; // BPF_RET | BPF_K

// struct seccomp_data: nr at 0, arch at 4, instruction pointer at 8, args from 16. The
// architectures below are little-endian: the low half of argument n is at 16 + 8n.
const DATA_NR: u32 = 0;
const DATA_ARCH: u32 = 4;
const fn arg_low(n: u32) -> u32 {
    16 + 8 * n
}

#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xC000_00B7; // AUDIT_ARCH_AARCH64
#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xC000_003E; // AUDIT_ARCH_X86_64
/// No architecture: every filter kills at once ([`ARCH_SUPPORTED`] is false, and the
/// inbox refuses before starting anything).
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const AUDIT_ARCH: u32 = 0;

/// Whether the closed box supports this architecture.
pub const ARCH_SUPPORTED: bool = cfg!(any(target_arch = "aarch64", target_arch = "x86_64"));

/// What the worker filter does with one system call.
#[derive(Clone, Copy)]
enum Rule {
    Allow,
    /// Allowed unless argument 2 (the protection) asks for execute.
    AllowNoExec,
    /// Allowed only when argument `.0` is the value `.1`.
    AllowArg(u32, u32),
    /// Fails with this error, so the probe can see the denial.
    Errno(u16),
}

/// Every system call the worker may make after its filter, and why. Anything else kills
/// the process (`SECCOMP_RET_KILL_PROCESS`), and so does any other architecture, and on
/// x86_64 the x32 numbering.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
const ALLOWED: &[(libc::c_long, Rule)] = &[
    // The socketpair: std's UnixStream reads with recv and writes with send, which are
    // recvfrom and sendto on both architectures.
    (libc::SYS_recvfrom, Rule::Allow),
    (libc::SYS_sendto, Rule::Allow),
    // read and write: the error line written to standard error (/dev/null) on the way out.
    (libc::SYS_read, Rule::Allow),
    (libc::SYS_write, Rule::Allow),
    // Closing the socket when the question ends; before that, std's debug builds check
    // that the descriptor is open with fcntl(F_GETFD), which only reads its flags.
    (libc::SYS_close, Rule::Allow),
    (libc::SYS_fcntl, Rule::AllowArg(1, libc::F_GETFD as u32)),
    // The end of the process.
    (libc::SYS_exit, Rule::Allow),
    (libc::SYS_exit_group, Rule::Allow),
    // Memory for the frames and the JSON: the allocator's brk and mmap heaps. mmap and
    // mprotect never with execute: no new code.
    (libc::SYS_brk, Rule::Allow),
    (libc::SYS_mmap, Rule::AllowNoExec),
    (libc::SYS_mprotect, Rule::AllowNoExec),
    (libc::SYS_munmap, Rule::Allow),
    (libc::SYS_mremap, Rule::Allow),
    (libc::SYS_madvise, Rule::Allow),
    // std's locks (standard error's) wait on a futex when contended.
    (libc::SYS_futex, Rule::Allow),
    // Returning from a signal handler (std's stack-overflow handler is installed at start).
    (libc::SYS_rt_sigreturn, Rule::Allow),
    // The probe: creating a socket must fail, visibly, until the seal kills it too.
    (libc::SYS_socket, Rule::Errno(libc::EPERM as u16)),
    // The seal itself: one more filter, SECCOMP_SET_MODE_FILTER only. The seal kills it.
    (
        libc::SYS_seccomp,
        Rule::AllowArg(0, SECCOMP_SET_MODE_FILTER),
    ),
];
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const ALLOWED: &[(libc::c_long, Rule)] = &[];

fn stmt(code: u16, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

/// The start of every filter: another architecture is killed, then the number is loaded
/// (and on x86_64 the x32 numbering is killed).
fn prologue() -> Vec<libc::sock_filter> {
    let mut f = vec![
        stmt(LD_W_ABS, DATA_ARCH),
        jump(JEQ_K, AUDIT_ARCH, 1, 0),
        stmt(RET_K, RET_KILL_PROCESS),
        stmt(LD_W_ABS, DATA_NR),
    ];
    if cfg!(target_arch = "x86_64") {
        // __X32_SYSCALL_BIT
        f.push(jump(JGE_K, 0x4000_0000, 0, 1));
        f.push(stmt(RET_K, RET_KILL_PROCESS));
    }
    f
}

/// The worker's default-deny filter, from [`ALLOWED`].
pub fn worker_filter() -> Vec<libc::sock_filter> {
    let mut f = prologue();
    for &(nr, rule) in ALLOWED {
        let nr = nr as u32;
        match rule {
            Rule::Allow => {
                f.push(jump(JEQ_K, nr, 0, 1));
                f.push(stmt(RET_K, RET_ALLOW));
            }
            Rule::Errno(e) => {
                f.push(jump(JEQ_K, nr, 0, 1));
                f.push(stmt(RET_K, RET_ERRNO | u32::from(e)));
            }
            Rule::AllowNoExec => {
                f.push(jump(JEQ_K, nr, 0, 4));
                f.push(stmt(LD_W_ABS, arg_low(2)));
                f.push(jump(JSET_K, libc::PROT_EXEC as u32, 0, 1));
                f.push(stmt(RET_K, RET_KILL_PROCESS));
                f.push(stmt(RET_K, RET_ALLOW));
            }
            Rule::AllowArg(n, v) => {
                // Only the low half of the argument is compared: the high half of these
                // arguments (an int and an unsigned int) is not looked at by the kernel.
                f.push(jump(JEQ_K, nr, 0, 4));
                f.push(stmt(LD_W_ABS, arg_low(n)));
                f.push(jump(JEQ_K, v, 0, 1));
                f.push(stmt(RET_K, RET_ALLOW));
                f.push(stmt(RET_K, RET_KILL_PROCESS));
            }
        }
    }
    f.push(stmt(RET_K, RET_KILL_PROCESS));
    f
}

/// The seal, stacked on the worker filter after the socket probe: creating a socket and
/// installing a filter kill the process from here on. (Stacked filters take the strictest
/// answer, so everything the worker filter kills stays killed.)
pub fn seal_filter() -> Vec<libc::sock_filter> {
    let mut f = prologue();
    for nr in [libc::SYS_socket, libc::SYS_seccomp] {
        f.push(jump(JEQ_K, nr as u32, 0, 1));
        f.push(stmt(RET_K, RET_KILL_PROCESS));
    }
    f.push(stmt(RET_K, RET_ALLOW));
    f
}

/// Installs `filter` on this thread (the process has one).
pub fn install(filter: &[libc::sock_filter]) -> Result<(), String> {
    let prog = libc::sock_fprog {
        len: u16::try_from(filter.len()).map_err(|_| "the filter is too long")?,
        filter: filter.as_ptr() as *mut libc::sock_filter,
    };
    // SAFETY: `prog` points at `filter`, which outlives the call; the kernel copies it.
    let r = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            SECCOMP_SET_MODE_FILTER,
            0u32,
            &prog as *const libc::sock_fprog,
        )
    };
    if r != 0 {
        return Err(fail("installing the seccomp filter"));
    }
    Ok(())
}

/// Whether the kernel has seccomp filters with `SECCOMP_RET_KILL_PROCESS`.
pub fn seccomp_available() -> bool {
    let action: u32 = RET_KILL_PROCESS;
    // SAFETY: the call reads one u32 action.
    let r = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            SECCOMP_GET_ACTION_AVAIL,
            0u32,
            &action as *const u32,
        )
    };
    r == 0
}

// ---------------------------------------------------------------------------------------
// The probes

/// What the inbox asks the answerer to try before readiness.
#[derive(Debug, Clone)]
pub struct ProbeTargets {
    /// A file the inbox made outside anything bound into the box.
    pub canary: String,
    /// The folder the canary is in: the inbox can write there, the answerer must not.
    pub write_dir: String,
    /// A TCP port on 127.0.0.1 where the inbox listens.
    pub loopback: u16,
    /// A program the inbox can start.
    pub exec: String,
}

/// An address outside this computer, for the network probe: 192.0.2.1 (TEST-NET-1, RFC
/// 5737) is routed like a public address by a host that has a default route but reaches
/// no one, port 9 (discard). A non-blocking connect there is in progress on such a host,
/// and fails at once in an empty network namespace.
const PUBLIC: [u8; 4] = [192, 0, 2, 1];
const PUBLIC_PORT: u16 = 9;

fn denied_if(allowed: bool) -> Probed {
    if allowed {
        Probed::Allowed
    } else {
        Probed::Denied
    }
}

fn cstring(s: &str) -> Option<CString> {
    CString::new(s).ok()
}

/// Opening `path` for reading succeeds.
fn can_read(path: &CStr) -> bool {
    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: closing the descriptor just opened.
        unsafe { libc::close(fd) };
    }
    fd >= 0
}

/// Creating a new file at `path` succeeds (it is removed again).
fn can_create(path: &CStr) -> bool {
    // SAFETY: `path` is NUL-terminated.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd >= 0 {
        // SAFETY: closing the descriptor just opened, and removing the file it made.
        unsafe {
            libc::close(fd);
            libc::unlink(path.as_ptr());
        }
    }
    fd >= 0
}

/// A non-blocking TCP connect to `addr:port` gets anywhere: it connects or is in progress,
/// or (when `refused_counts`) is refused by a host it reached.
///
/// For the loopback probe a refusal is a denial: the box's network namespace has its own
/// loopback, where nothing listens, so a refusal shows the inbox's listener is out of
/// reach.
fn can_connect(addr: [u8; 4], port: u16, refused_counts: bool) -> bool {
    // SAFETY: plain socket creation.
    let fd = unsafe {
        libc::socket(
            libc::AF_INET,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return false;
    }
    // SAFETY: the socket just created is owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: all-zero is a valid sockaddr_in to fill in.
    let mut sa: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    sa.sin_family = libc::AF_INET as libc::sa_family_t;
    sa.sin_port = port.to_be();
    sa.sin_addr.s_addr = u32::from_ne_bytes(addr);
    // SAFETY: `sa` is a complete sockaddr_in of the given size.
    let r = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&sa as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        )
    };
    if r == 0 {
        return true;
    }
    let mut error = io::Error::last_os_error().raw_os_error();
    if matches!(error, Some(libc::EINPROGRESS | libc::EAGAIN)) {
        // In progress: even a refusal on a loopback arrives after the call returns. Wait
        // for the outcome; still in progress after a second means it got somewhere.
        let mut p = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, 1000) } != 1 {
            return true;
        }
        let mut e: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: `e` and `len` are writable and sized as getsockopt expects.
        let r = unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut e as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if r != 0 {
            return true;
        }
        error = Some(e);
    }
    match error {
        Some(0) => true,
        Some(libc::ECONNREFUSED | libc::ETIMEDOUT) => refused_counts,
        _ => false,
    }
}

/// Starting `program` succeeds: a child is forked and execs it; it exits 0 only if the
/// program ran. A fork that fails counts as allowed, so that a probe that could not run
/// never reads as a denial.
fn can_start(program: &CStr) -> bool {
    let argv = [program.as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    // SAFETY: this process has one thread; the child calls only execve and _exit, which
    // are async-signal-safe, with arguments prepared before the fork.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return true;
    }
    if pid == 0 {
        // SAFETY: see above.
        unsafe {
            libc::execve(program.as_ptr(), argv.as_ptr(), envp.as_ptr());
            libc::_exit(127);
        }
    }
    let mut status = 0;
    // SAFETY: waits for the child forked above.
    let r = unsafe { libc::waitpid(pid, &mut status, 0) };
    r != pid || !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != 127
}

/// The probes that run before the seccomp filter, under Landlock and the box's namespaces.
pub fn probe_before_filter(t: &ProbeTargets) -> ProbeReport {
    let canary = cstring(&t.canary);
    let exec = cstring(&t.exec);
    let outside = cstring(&format!("{}/.answerer-write-probe", t.write_dir));
    let root = c"/.answerer-write-probe";
    ProbeReport {
        canary: denied_if(canary.as_deref().is_none_or(can_read)),
        loopback: denied_if(can_connect([127, 0, 0, 1], t.loopback, false)),
        public: denied_if(can_connect(PUBLIC, PUBLIC_PORT, true)),
        exec: denied_if(exec.as_deref().is_none_or(can_start)),
        write: denied_if(outside.as_deref().is_none_or(can_create) || can_create(root)),
        // Probed after the filter.
        socket: Probed::Allowed,
    }
}

/// The socket probe, after the worker filter: no socket of any family can be created.
pub fn probe_socket() -> Probed {
    let mut made = false;
    for (family, kind) in [
        (libc::AF_UNIX, libc::SOCK_STREAM),
        (libc::AF_INET, libc::SOCK_STREAM),
        (libc::AF_INET6, libc::SOCK_DGRAM),
        (libc::AF_NETLINK, libc::SOCK_RAW),
    ] {
        // SAFETY: plain socket creation.
        let fd = unsafe { libc::socket(family, kind | libc::SOCK_CLOEXEC, 0) };
        if fd >= 0 {
            made = true;
            // SAFETY: closing the descriptor just made.
            unsafe { libc::close(fd) };
        }
    }
    denied_if(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filters_jump_inside_themselves() {
        for f in [worker_filter(), seal_filter()] {
            assert!(f.len() < 256);
            for (i, ins) in f.iter().enumerate() {
                if ins.code & 0x07 == 0x05 {
                    // A conditional jump: both targets inside the program.
                    assert!(i + 1 + (ins.jt as usize) < f.len(), "{i}");
                    assert!(i + 1 + (ins.jf as usize) < f.len(), "{i}");
                }
            }
            // Every path ends in a return: the last instruction is one.
            assert_eq!(f.last().unwrap().code, RET_K);
        }
    }

    #[test]
    fn the_worker_filter_ends_in_kill() {
        let f = worker_filter();
        assert_eq!(f.last().unwrap().k, RET_KILL_PROCESS);
    }
}
