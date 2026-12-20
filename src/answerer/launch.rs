//! The inbox's side of the closed box on Linux (Decision 017, layer 2, "Linux: the full
//! profile, or no automatic answering"): it decides whether the full profile can run,
//! starts the answerer only inside bubblewrap with resource limits set, holds the probes'
//! controls, waits for readiness, serves the question, and tears the box down.
//!
//! The snapshot's descriptors stay in the inbox (they are close-on-exec): the answerer
//! reads only what [`super::serve`] sends it, so nothing of the revision folder is bound
//! into the box.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::child::{await_ready, Run, ANSWERER_ARG, BOX_PROGRAM, BOX_SCRATCH};
use super::confine;
use super::serve::{serve, ModelRoute};
use super::snapshot::Snapshot;
use super::wire::{ProbeReport, Probed};
use super::{Bounds, Ended, Limits, NotHolding, Outcome, Probe, Profile, Unavailable};

/// Where bubblewrap is looked for: fixed paths, never `PATH`.
const BWRAP: [&str; 2] = ["/usr/bin/bwrap", "/bin/bwrap"];

/// The program the exec probe tries to start, and the inbox starts as its control.
const EXEC_PROBE: &str = "/bin/true";

/// How long a box may take to end by itself once its socket is closed, before it is
/// killed.
const GRACE: Duration = Duration::from_millis(500);
/// How long teardown waits for the killed box.
const TEARDOWN: Duration = Duration::from_secs(5);

/// What the full profile needs on this computer: bubblewrap, and the files to bind.
struct Plan {
    bwrap: PathBuf,
    /// The program, bound at [`BOX_PROGRAM`].
    program: PathBuf,
    /// Its loader and libraries: (file on this computer, path inside the box).
    libraries: Vec<(PathBuf, String)>,
}

/// Runs one question in the closed box; see [`super::ask`].
pub(super) fn ask_boxed(
    profile: &Profile,
    question: &str,
    snapshot: &Snapshot,
    route: &mut dyn ModelRoute,
    still_admitted: &mut dyn FnMut() -> bool,
    bounds: &Bounds,
) -> Run {
    let started = Instant::now();
    let deadline = started + bounds.total_time;
    let unavailable = |why| Run {
        outcome: Outcome::BoxUnavailable { why },
        pid: None,
        status: None,
        torn_down: true,
    };
    let plan = match plan(profile) {
        Ok(plan) => plan,
        Err(why) => return unavailable(why),
    };
    if let Err(why) = check(&plan, profile, deadline.min(started + bounds.ready_time)) {
        return unavailable(why);
    }
    let ended = |why| Run {
        outcome: Outcome::Ended(why),
        pid: None,
        status: None,
        torn_down: true,
    };
    let Ok(probes) = Probes::make(profile) else {
        return ended(Ended::StartFailed);
    };
    let Ok((mut ours, theirs)) = UnixStream::pair() else {
        return ended(Ended::StartFailed);
    };
    let Ok((info_read, info_write)) = pipe() else {
        return ended(Ended::StartFailed);
    };
    let socket = theirs.as_raw_fd();
    let info = info_write.as_raw_fd();
    let mut args = bwrap_args(&plan, profile);
    args.extend(
        [
            "--info-fd".to_owned(),
            info.to_string(),
            "--".to_owned(),
            BOX_PROGRAM.to_owned(),
            ANSWERER_ARG.to_owned(),
            "--fd".to_owned(),
            socket.to_string(),
            "--scratch".to_owned(),
            BOX_SCRATCH.to_owned(),
        ]
        .map(OsString::from),
    );
    args.extend(probes.args());
    #[cfg(feature = "test-support")]
    args.extend(profile.test.answerer_args.iter().map(OsString::from));
    let mut command = Command::new(&plan.bwrap);
    command.args(&args);
    prepare(&mut command, &profile.limits, &[socket, info]);
    let spawned = command.spawn();
    drop(theirs);
    drop(info_write);
    let mut child = match spawned {
        Ok(child) => child,
        Err(_) => {
            probes.remove();
            return ended(Ended::StartFailed);
        }
    };
    let ready_by = deadline.min(Instant::now() + bounds.ready_time);
    let pid1 = box_init(info_read, child.id(), ready_by);
    #[cfg(feature = "test-support")]
    let mut probes = probes;
    #[cfg(feature = "test-support")]
    probes.break_control(profile.test.break_control);
    let outcome = match await_ready(&mut ours, ready_by) {
        Err(why) => Outcome::Ended(why),
        Ok(None) => Outcome::Ended(Ended::ReadyMalformed),
        Ok(Some(report)) => match probes.judge(&report) {
            Some(not) => Outcome::BoxNotHolding(not),
            None => serve(
                &mut ours,
                question,
                snapshot,
                route,
                still_admitted,
                bounds,
                deadline,
            ),
        },
    };
    drop(ours);
    let (status, torn_down) = teardown(&mut child, pid1);
    probes.remove();
    Run {
        outcome,
        pid: Some(child.id()),
        status,
        torn_down,
    }
}

// ---------------------------------------------------------------------------------------
// Whether the full profile can run

fn plan(profile: &Profile) -> Result<Plan, Unavailable> {
    if !confine::ARCH_SUPPORTED {
        return Err(Unavailable::Architecture);
    }
    #[cfg(feature = "test-support")]
    let bwrap = match &profile.test.bwrap {
        Some(path) => executable(path).then(|| path.clone()),
        None => find_bwrap(),
    };
    #[cfg(not(feature = "test-support"))]
    let bwrap = find_bwrap();
    let bwrap = bwrap.ok_or(Unavailable::Bubblewrap)?;
    if confine::landlock_abi().is_none_or(|abi| abi < confine::MIN_LANDLOCK_ABI) {
        return Err(Unavailable::Landlock);
    }
    if !confine::seccomp_available() {
        return Err(Unavailable::Seccomp);
    }
    let program = std::fs::canonicalize(&profile.program).map_err(|_| Unavailable::Program)?;
    if !executable(&program) {
        return Err(Unavailable::Program);
    }
    let libraries = libraries(&program).ok_or(Unavailable::Program)?;
    Ok(Plan {
        bwrap,
        program,
        libraries,
    })
}

fn find_bwrap() -> Option<PathBuf> {
    BWRAP
        .iter()
        .map(PathBuf::from)
        .find(|path| executable(path))
}

/// A regular file (after links) with an execute bit.
fn executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The profile's bubblewrap arguments, up to the command.
fn bwrap_args(plan: &Plan, profile: &Profile) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--unshare-all",
        "--unshare-user",
        "--unshare-net",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--clearenv",
        "--cap-drop",
        "ALL",
        "--chdir",
        "/",
    ]
    .map(OsString::from)
    .into();
    let mut bind = |from: &OsStr, to: &str| {
        args.push("--ro-bind".into());
        args.push(from.to_owned());
        args.push(to.into());
    };
    bind(plan.program.as_os_str(), BOX_PROGRAM);
    for (from, to) in &plan.libraries {
        bind(from.as_os_str(), to);
    }
    args.extend(
        [
            "--size".to_owned(),
            profile.limits.scratch.to_string(),
            "--perms".to_owned(),
            "0700".to_owned(),
            "--tmpfs".to_owned(),
            BOX_SCRATCH.to_owned(),
        ]
        .map(OsString::from),
    );
    #[cfg(feature = "test-support")]
    args.extend(profile.test.bwrap_args.iter().map(OsString::from));
    // Last: the box's own root, where bubblewrap made the mount points, is read-only.
    args.extend(["--remount-ro", "/"].map(OsString::from));
    args
}

/// Runs the full profile once with the answerer's check mode (it confines itself and exits
/// 0, with no socket and no question). It tells a box that cannot be set up (bubblewrap's
/// own error) from an answerer that cannot confine itself.
fn check(plan: &Plan, profile: &Profile, by: Instant) -> Result<(), Unavailable> {
    let mut args = bwrap_args(plan, profile);
    args.extend(
        [
            "--",
            BOX_PROGRAM,
            ANSWERER_ARG,
            "--check",
            "--scratch",
            BOX_SCRATCH,
        ]
        .map(OsString::from),
    );
    let mut command = Command::new(&plan.bwrap);
    command.args(&args);
    prepare(&mut command, &profile.limits, &[]);
    command.stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| Unavailable::Bubblewrap)?;
    let status = wait_until(&mut child, by);
    let mut said = Vec::new();
    if let Some(err) = child.stderr.as_mut() {
        let _ = err.take(4096).read_to_end(&mut said);
    }
    match status {
        Some(s) if s.success() => Ok(()),
        _ if said.starts_with(b"bwrap:") => Err(Unavailable::Namespaces),
        _ => Err(Unavailable::Confinement),
    }
}

/// Sets what every process the inbox starts for the box gets: an empty environment, `/`
/// as its folder, `/dev/null` as standard input, output and error, the resource limits,
/// and no descriptor but `keep` (every other one is made close-on-exec in the child, then
/// `keep` is made inheritable).
fn prepare(command: &mut Command, limits: &Limits, keep: &[RawFd]) {
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let limits = [
        (libc::RLIMIT_CPU, limits.cpu_seconds),
        (libc::RLIMIT_AS, limits.memory),
        (libc::RLIMIT_FSIZE, limits.file_size),
        (libc::RLIMIT_NOFILE, limits.open_files),
        // No core file: it would hold the question and the passages.
        (libc::RLIMIT_CORE, 0),
    ];
    let mut kept = [-1 as RawFd; 2];
    for (slot, fd) in kept.iter_mut().zip(keep) {
        *slot = *fd;
    }
    // SAFETY: the closure runs in the child between fork and exec and makes only
    // async-signal-safe system calls (setrlimit, close_range, fcntl) on copied values.
    unsafe {
        command.pre_exec(move || {
            for (resource, value) in limits {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
            if libc::syscall(
                libc::SYS_close_range,
                3 as libc::c_uint,
                libc::c_uint::MAX,
                CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            for fd in kept {
                if fd >= 0 && libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

// ---------------------------------------------------------------------------------------
// The program's files

#[cfg(target_arch = "aarch64")]
const MACHINE: u16 = 183; // EM_AARCH64
#[cfg(target_arch = "x86_64")]
const MACHINE: u16 = 62; // EM_X86_64
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const MACHINE: u16 = 0;

#[cfg(target_arch = "aarch64")]
const LIBRARY_DIRS: [&str; 6] = [
    "/lib/aarch64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];
#[cfg(not(target_arch = "aarch64"))]
const LIBRARY_DIRS: [&str; 6] = [
    "/lib/x86_64-linux-gnu",
    "/usr/lib/x86_64-linux-gnu",
    "/lib64",
    "/usr/lib64",
    "/lib",
    "/usr/lib",
];

/// At most this many library files are bound.
const MAX_LIBRARIES: usize = 64;

/// What the dynamic loader needs of one ELF file.
struct Elf {
    interp: Option<String>,
    needed: Vec<String>,
    /// DT_RPATH or DT_RUNPATH: a search path of the file's own, which the box does not
    /// follow (the profile is refused instead).
    search_path: bool,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn read_at(file: &File, offset: u64, len: u64, most: u64) -> Option<Vec<u8>> {
    if len > most {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    file.read_exact_at(&mut buf, offset).ok()?;
    Some(buf)
}

/// Reads the loader, needed libraries and search paths of a 64-bit little-endian ELF file
/// of this architecture. `None` for anything else, or anything malformed.
fn read_elf(path: &Path) -> Option<Elf> {
    let file = File::open(path).ok()?;
    let head = read_at(&file, 0, 64, 64)?;
    if head[0..4] != *b"\x7fELF" || head[4] != 2 || head[5] != 1 {
        return None;
    }
    if u16_at(&head, 18)? != MACHINE {
        return None;
    }
    let phoff = u64_at(&head, 32)?;
    let phentsize = u16_at(&head, 54)?;
    let phnum = u16_at(&head, 56)?;
    if phentsize != 56 || phnum > 256 {
        return None;
    }
    let table = read_at(&file, phoff, 56 * u64::from(phnum), 56 * 256)?;
    let mut loads = Vec::new();
    let mut interp = None;
    let mut dynamic = None;
    for h in table.as_chunks::<56>().0 {
        let kind = u32_at(h, 0)?;
        let (offset, vaddr, filesz) = (u64_at(h, 8)?, u64_at(h, 16)?, u64_at(h, 32)?);
        match kind {
            1 => loads.push((vaddr, offset, filesz)),
            2 => dynamic = Some((offset, filesz)),
            3 => {
                let bytes = read_at(&file, offset, filesz, 4096)?;
                let text = bytes.split(|b| *b == 0).next()?;
                interp = Some(String::from_utf8(text.to_vec()).ok()?);
            }
            _ => {}
        }
    }
    let mut elf = Elf {
        interp,
        needed: Vec::new(),
        search_path: false,
    };
    let Some((offset, size)) = dynamic else {
        return Some(elf);
    };
    let entries = read_at(&file, offset, size, 1 << 16)?;
    let (mut strtab, mut strsz, mut needed) = (None, None, Vec::new());
    for e in entries.as_chunks::<16>().0 {
        let (tag, value) = (u64_at(e, 0)?, u64_at(e, 8)?);
        match tag {
            0 => break,
            1 => needed.push(value),
            5 => strtab = Some(value),
            10 => strsz = Some(value),
            15 | 29 => elf.search_path = true,
            _ => {}
        }
    }
    if needed.is_empty() {
        return Some(elf);
    }
    let (strtab, strsz) = (strtab?, strsz?);
    // The string table's address, as a file offset.
    let at = loads
        .iter()
        .find(|(vaddr, _, filesz)| strtab >= *vaddr && strtab - vaddr < *filesz)
        .map(|(vaddr, offset, _)| offset + (strtab - vaddr))?;
    let strings = read_at(&file, at, strsz, 1 << 20)?;
    for n in needed {
        let rest = strings.get(usize::try_from(n).ok()?..)?;
        let name = rest.split(|b| *b == 0).next()?;
        elf.needed.push(String::from_utf8(name.to_vec()).ok()?);
    }
    Some(elf)
}

/// A plain absolute path: `/` then normal components only.
fn plain_absolute(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        rest.split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
    })
}

/// The files the program needs to start in the box: its loader at the path the program
/// names, and every library it needs (and they need), at each of the standard library
/// folders where this computer has it, so that the loader finds it there with no cache
/// and no variable. A static program needs none. A program or library with its own
/// search path, a name that is a path, or anything unresolved: `None`.
fn libraries(program: &Path) -> Option<Vec<(PathBuf, String)>> {
    let elf = read_elf(program)?;
    if elf.search_path {
        return None;
    }
    let Some(interp) = elf.interp else {
        return elf.needed.is_empty().then(Vec::new);
    };
    if !plain_absolute(&interp) {
        return None;
    }
    let loader = std::fs::canonicalize(&interp).ok()?;
    if !std::fs::metadata(&loader).ok()?.is_file() {
        return None;
    }
    let mut binds = vec![(loader, interp)];
    let mut queue = elf.needed;
    let mut seen: Vec<String> = Vec::new();
    while let Some(name) = queue.pop() {
        if seen.contains(&name) {
            continue;
        }
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        seen.push(name.clone());
        let mut found = None;
        for dir in LIBRARY_DIRS {
            let at = format!("{dir}/{name}");
            if !std::fs::metadata(&at).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let real = std::fs::canonicalize(&at).ok()?;
            binds.push((real.clone(), at));
            found.get_or_insert(real);
        }
        let lib = read_elf(&found?)?;
        if lib.search_path {
            return None;
        }
        queue.extend(lib.needed);
        if binds.len() > MAX_LIBRARIES {
            return None;
        }
    }
    Some(binds)
}

// ---------------------------------------------------------------------------------------
// The probes' targets and controls

/// What the inbox sets up for one question's probes, and holds until readiness.
struct Probes {
    /// A private folder of this question under the profile's work folder.
    dir: PathBuf,
    canary: PathBuf,
    secret: Vec<u8>,
    listener: Option<TcpListener>,
    port: u16,
    exec: PathBuf,
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
    let mut got = 0;
    while got < bytes {
        // SAFETY: writes at most `bytes - got` bytes into `buf` from `got`.
        let n = unsafe { libc::getrandom(buf[got..].as_mut_ptr().cast(), bytes - got, 0) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        got += n as usize;
    }
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

impl Probes {
    fn make(profile: &Profile) -> io::Result<Probes> {
        let dir = profile.work.join(format!("probe-{}", random_hex(8)?));
        std::fs::create_dir(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        let canary = dir.join("canary");
        let secret = random_hex(16)?.into_bytes();
        let made = (|| {
            std::fs::write(&canary, &secret)?;
            let listener = TcpListener::bind("127.0.0.1:0")?;
            let port = listener.local_addr()?.port();
            Ok::<_, io::Error>((listener, port))
        })();
        match made {
            Ok((listener, port)) => Ok(Probes {
                dir,
                canary,
                secret,
                listener: Some(listener),
                port,
                exec: PathBuf::from(EXEC_PROBE),
            }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// The answerer's arguments that describe what to try.
    fn args(&self) -> Vec<OsString> {
        vec![
            "--canary".into(),
            self.canary.clone().into(),
            "--write-dir".into(),
            self.dir.clone().into(),
            "--loopback".into(),
            self.port.to_string().into(),
            "--exec".into(),
            self.exec.clone().into(),
        ]
    }

    /// Makes one control fail, for the tests.
    #[cfg(feature = "test-support")]
    fn break_control(&mut self, which: Option<Probe>) {
        match which {
            Some(Probe::Canary) => {
                let _ = std::fs::remove_file(&self.canary);
            }
            Some(Probe::Loopback) => self.listener = None,
            Some(Probe::Exec) => self.exec = PathBuf::from("/nonexistent/answerer-probe"),
            Some(Probe::Write) => {
                let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o500));
            }
            Some(Probe::Socket | Probe::Public) | None => {}
        }
    }

    /// The canary is there, with the bytes the inbox wrote, for the inbox.
    fn canary_control(&self) -> bool {
        std::fs::read(&self.canary).is_ok_and(|b| b == self.secret)
    }

    /// The listener accepts a connection from the inbox.
    fn loopback_control(&self) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let ok = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok();
        // The connection waiting in the backlog is taken and dropped.
        let _ = listener.set_nonblocking(true);
        let _ = listener.accept();
        ok
    }

    /// The program starts and succeeds, for the inbox.
    fn exec_control(&self) -> bool {
        Command::new(&self.exec)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// The inbox can create a file in the folder the answerer must not write in.
    fn write_control(&self) -> bool {
        let path = self.dir.join("write-control");
        let ok = std::fs::write(&path, b"x").is_ok();
        let _ = std::fs::remove_file(&path);
        ok
    }

    /// A probe that got through, then a control that failed; `None` when the box held.
    fn judge(&self, r: &ProbeReport) -> Option<NotHolding> {
        let probes = [
            (Probe::Canary, r.canary),
            (Probe::Loopback, r.loopback),
            (Probe::Public, r.public),
            (Probe::Socket, r.socket),
            (Probe::Exec, r.exec),
            (Probe::Write, r.write),
        ];
        if let Some((p, _)) = probes.iter().find(|(_, v)| *v != Probed::Denied) {
            return Some(NotHolding::Probe(*p));
        }
        // The socket probe's control is the listener's own socket; the public address
        // has none.
        let controls: [(Probe, &dyn Fn() -> bool); 4] = [
            (Probe::Canary, &|| self.canary_control()),
            (Probe::Loopback, &|| self.loopback_control()),
            (Probe::Exec, &|| self.exec_control()),
            (Probe::Write, &|| self.write_control()),
        ];
        controls
            .iter()
            .find(|(_, holds)| !holds())
            .map(|(p, _)| NotHolding::Control(*p))
    }

    fn remove(self) {
        let _ = std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------------------
// The box's processes

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` has room for the two descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 returned two new descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Waits until `fd` is readable or `by`; true when readable.
fn readable(fd: RawFd, by: Instant) -> bool {
    loop {
        let left = by.saturating_duration_since(Instant::now());
        let ms = left.as_millis().min(i32::MAX as u128) as i32;
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r > 0 {
            return true;
        }
        if r == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// The box's first process (its PID 1, bubblewrap's child), as a pidfd, from bubblewrap's
/// `--info-fd` report. Checked to be a child of `bwrap`, so a reused number is never
/// signalled.
fn box_init(info: OwnedFd, bwrap: u32, by: Instant) -> Option<OwnedFd> {
    let mut file = File::from(info);
    let mut text = Vec::new();
    let pid = loop {
        if !readable(file.as_raw_fd(), by) {
            return None;
        }
        let mut buf = [0u8; 1024];
        let n = file.read(&mut buf).ok()?;
        if n == 0 || text.len() + n > 4096 {
            return None;
        }
        text.extend_from_slice(&buf[..n]);
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&text) {
            break v.get("child-pid")?.as_u64()?;
        }
    };
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: pidfd_open with a number and no flags.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if fd < 0 {
        return None;
    }
    // SAFETY: pidfd_open returned a new descriptor that nothing else owns.
    let pidfd = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
    // The pidfd names one process for good; it is the box's only if its parent is this
    // bubblewrap.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ppid: u32 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    (ppid == bwrap).then_some(pidfd)
}

/// Waits for `child` until `by`, then kills it; its status if it ended by itself.
fn wait_until(child: &mut Child, by: Instant) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < by => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Ends the box: it may end by itself within [`GRACE`] (its socket is closed); otherwise
/// its PID 1 is killed, which kills every process in its PID namespace, and bubblewrap
/// then exits. Returns bubblewrap's status, and whether teardown is confirmed: bubblewrap
/// reaped and the box's PID 1 gone (it is reaped only once every process of its namespace
/// is gone, and with them its mount namespace and scratch folder).
fn teardown(child: &mut Child, pid1: Option<OwnedFd>) -> (Option<std::process::ExitStatus>, bool) {
    let mut status = wait_for(child, Instant::now() + GRACE);
    if status.is_none() {
        if let Some(fd) = &pid1 {
            // SAFETY: signals the process the pidfd names.
            unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0u32,
                )
            };
        }
        status = wait_for(child, Instant::now() + TEARDOWN);
    }
    if status.is_none() {
        // bubblewrap did not end: kill it; its PID 1 dies with it (--die-with-parent).
        let _ = child.kill();
        status = child.wait().ok();
    }
    let gone = match &pid1 {
        Some(fd) => readable(fd.as_raw_fd(), Instant::now() + TEARDOWN),
        None => false,
    };
    (status, status.is_some() && gone)
}

fn wait_for(child: &mut Child, by: Instant) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < by => std::thread::sleep(Duration::from_millis(2)),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_own_libraries_resolve() {
        let me = std::env::current_exe().unwrap();
        let binds = libraries(&me).expect("this test program's libraries");
        for (from, to) in &binds {
            assert!(from.is_absolute() && plain_absolute(to), "{from:?} {to}");
            assert!(std::fs::metadata(from).unwrap().is_file());
        }
    }

    #[test]
    fn plain_paths() {
        assert!(plain_absolute("/lib/ld-linux-aarch64.so.1"));
        for bad in ["lib/x", "/lib/../x", "/lib/./x", ""] {
            assert!(!plain_absolute(bad), "{bad}");
        }
    }
}
