//! Separate processes for the tests that drive programs and scripts from outside: their
//! output collected line by line, and every wait bounded. No fixed sleep stands in for
//! an event: each wait polls for what it waits for and reports how long it waited.

use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// The bound of every wait.
pub const WAIT: Duration = Duration::from_secs(120);

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Starts a process. A script a test has just written can be "busy" for a moment (a
/// process forked meanwhile by another test thread still holds it open for writing):
/// that one error is retried, a bounded number of times.
pub fn spawn(command: &mut Command) -> Child {
    for _ in 0..100 {
        match super::spawn_guard::spawn(command) {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return other.unwrap(),
        }
    }
    panic!("{command:?} stayed busy");
}

/// Runs a process to its end, with the same retry as [`spawn`] and a bounded wait.
pub fn output(command: &mut Command) -> std::process::Output {
    let mut child = spawn(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    );
    let read = |stream: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = BufReader::new(stream).read_to_end(&mut bytes);
            bytes
        })
    };
    let out = read(Box::new(child.stdout.take().unwrap()));
    let err = read(Box::new(child.stderr.take().unwrap()));
    let status = wait_exit(&mut child, &format!("{command:?}"));
    std::process::Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}

/// A running process whose standard output and error are collected, line by line.
pub struct Running {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    lines: Arc<Mutex<Vec<String>>>,
    /// The program's name, for the output shown when a test fails.
    label: String,
}

impl Running {
    pub fn start(mut command: Command) -> Self {
        let mut child = spawn(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        );
        let lines = Arc::new(Mutex::new(Vec::new()));
        for stream in [
            Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>,
            Box::new(child.stderr.take().unwrap()),
        ] {
            let lines = lines.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    lines.lock().unwrap().push(line);
                }
            });
        }
        let stdin = child.stdin.take();
        let label = Path::new(command.get_program())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            child,
            stdin,
            lines,
            label,
        }
    }

    /// Like [`Running::start`], but the program runs on a pseudo-terminal that is its
    /// controlling terminal (tests/support/pty_bridge.py): what is typed with
    /// [`Running::type_line`] arrives on that terminal, and its output is read as usual.
    /// This shows input arriving on the controlling terminal, not that a person typed it.
    pub fn start_on_terminal(command: Command) -> Self {
        let mut running = Self::start(bridge(&command, true));
        if let Some(name) = Path::new(command.get_program()).file_name() {
            running.label = format!("{} on a terminal", name.to_string_lossy());
        }
        running
    }

    /// Like [`Running::start_on_terminal`], but the program's standard input and
    /// standard output are pipes of their own, apart from its controlling terminal: type
    /// with [`Running::type_terminal`] and [`Running::type_machine`]; output lines read
    /// "T| ..." (the terminal) or "O| ..." (standard output).
    pub fn start_separate(mut command: Command) -> Self {
        command.env("PTY_BRIDGE_SEPARATE", "1");
        Self::start_on_terminal(command)
    }

    /// A line on the controlling terminal (separate mode).
    pub fn type_terminal(&mut self, line: &str) {
        self.type_line(&format!("T {line}"));
    }

    /// A line on standard input (separate mode).
    pub fn type_machine(&mut self, line: &str) {
        self.type_line(&format!("M {line}"));
    }

    /// Text written to the terminal as it is, with no line end added: what a paste
    /// delivers, marks included.
    pub fn type_raw(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        write!(stdin, "{text}").unwrap();
        stdin.flush().unwrap();
    }

    pub fn type_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
    }

    pub fn text(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }

    /// The index after the first line from `from` on that `matches` accepts, if one has
    /// come yet. Unlike [`Running::wait_for`], it never waits.
    pub fn seen(&self, from: usize, matches: impl Fn(&str) -> bool) -> Option<usize> {
        let lines = self.lines.lock().unwrap();
        lines
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, l)| matches(l))
            .map(|(i, _)| i + 1)
    }

    pub fn count(&self) -> usize {
        self.lines.lock().unwrap().len()
    }

    /// Waits until a line from `from` on contains `needle`; returns that line and the
    /// position after it. The line is read past `run`'s `inbox> ` prompt (see
    /// [`without_prompt`]), so a needle and the returned line never include it.
    pub fn wait_for(&self, from: usize, needle: &str) -> (String, usize) {
        let start = Instant::now();
        loop {
            {
                let lines = self.lines.lock().unwrap();
                if let Some((i, line)) = lines
                    .iter()
                    .enumerate()
                    .skip(from)
                    .map(|(i, l)| (i, without_prompt(l)))
                    .find(|(_, l)| l.contains(needle))
                {
                    return (line, i + 1);
                }
            }
            assert!(
                start.elapsed() < WAIT,
                "no line with {needle:?} after {:?} of waiting; the output is:\n{}",
                start.elapsed(),
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Waits until one of `needles` appears from `from` on; returns its index.
    pub fn wait_for_any(&self, from: usize, needles: &[&str]) -> usize {
        let start = Instant::now();
        loop {
            {
                let lines = self.lines.lock().unwrap();
                if let Some(n) = needles.iter().position(|needle| {
                    lines
                        .iter()
                        .skip(from)
                        .any(|l| without_prompt(l).contains(needle))
                }) {
                    return n;
                }
            }
            assert!(
                start.elapsed() < WAIT,
                "none of {needles:?} after {:?} of waiting; the output is:\n{}",
                start.elapsed(),
                self.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// An output line without `run`'s `inbox> ` prompt: on a terminal, `run` prints the prompt
/// with no line end while it waits for a command, so the next line it prints starts with
/// it ("inbox> ..." or, in separate mode, "T| inbox> ..."). Any other line is unchanged.
pub fn without_prompt(line: &str) -> String {
    const PROMPT: &str = "inbox> ";
    let (channel, mut rest) = match line.strip_prefix("T| ") {
        Some(rest) => ("T| ", rest),
        None => ("", line),
    };
    while let Some(after) = rest.strip_prefix(PROMPT) {
        rest = after;
    }
    format!("{channel}{rest}")
}

/// A process a test still holds when it lets go of it is stopped with [`stop`], whether the
/// test passed or failed: the process itself and, for a program on the pty bridge, that
/// program and its group, within about seven seconds. A process those start in turn is
/// theirs to stop (the relay script stops its relay on SIGTERM). When a test fails, each one
/// shows what it printed first (the wait that failed shows only its own process).
impl Drop for Running {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Best effort: a diagnostic that cannot be written must not stop the cleanup.
            let pid = self.child.id();
            let _ = writeln!(
                std::io::stderr(),
                "--- output of process {pid} ({}) when the test failed ---\n{}\n--- end of process {pid} ---",
                self.label,
                self.text()
            );
        }
        stop(&mut self.child, Duration::from_secs(5));
    }
}

/// A process that a test starts and reads by itself: stopped like a [`Running`] when the test
/// lets go of it.
pub struct Ours(pub Child);

impl std::ops::Deref for Ours {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}

impl std::ops::DerefMut for Ours {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        stop(&mut self.0, Duration::from_secs(5));
    }
}

/// `command` run by tests/support/pty_bridge.py, on a terminal of its own or in a session with
/// none. A test process that is killed drops nothing; the bridge then ends the program and
/// itself. A program that goes on until it is told to stop is started through this.
fn bridge(command: &Command, terminal: bool) -> Command {
    let mut bridge = Command::new("python3");
    bridge
        .arg("-I")
        .arg(repo().join("tests/support/pty_bridge.py"));
    if !terminal {
        bridge.arg("--no-terminal");
    }
    bridge
        .arg(std::process::id().to_string())
        .arg(command.get_program())
        .args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => bridge.env(key, value),
            None => bridge.env_remove(key),
        };
    }
    if let Some(dir) = command.get_current_dir() {
        bridge.current_dir(dir);
    }
    bridge
}

/// `command` in a session with no controlling terminal, as a service or an agent's harness
/// starts it. It has the standard input, output and error given to the returned command;
/// SIGTERM to that process reaches the program, and its exit status is the program's.
pub fn without_terminal(command: &Command) -> Command {
    bridge(command, false)
}

/// The text of a Python helper given with `-c` that drives a program on a terminal: it ends,
/// and with its terminal the program, when this test process is gone.
pub fn driver(helper: &str) -> String {
    let parent = include_str!("../support/parent.py");
    format!("{parent}end_with({})\n{helper}", std::process::id())
}

/// Stops a process a test started, within a bound: SIGTERM, up to `grace` for it to end,
/// then a second SIGTERM, which the pty bridge turns into SIGKILL for its program (and
/// which ends `run` too), up to two seconds more, then SIGKILL. Only this one process is
/// signalled (and, through the bridge, the program it forked with its own group): no search by
/// name, so other tests' processes are never touched.
pub fn stop(child: &mut Child, grace: Duration) {
    let ended = |child: &mut Child, within: Duration| {
        let end = Instant::now() + within;
        loop {
            if !matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let term = |child: &Child| {
        let _ = super::spawn_guard::status(
            Command::new("kill").args(["-TERM", &child.id().to_string()]),
        );
    };
    if ended(child, Duration::ZERO) {
        return;
    }
    term(child);
    if ended(child, grace) {
        return;
    }
    term(child);
    if ended(child, Duration::from_secs(2)) {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Waits for a process to end, with a bound: a hang fails the test instead of the job.
pub fn wait_exit(child: &mut Child, what: &str) -> ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > WAIT {
            let waited = start.elapsed();
            stop(child, Duration::from_secs(5));
            panic!("{what} did not end after {waited:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs `scripts/dev-relay.sh` with these arguments to its end; returns its exit status
/// and everything it printed.
pub fn dev_relay_once(args: &[&str]) -> (ExitStatus, String) {
    let mut command = Command::new(repo().join("scripts/dev-relay.sh"));
    command.args(args).current_dir(repo());
    let mut running = Running::start(command);
    drop(running.stdin.take());
    let status = wait_exit(&mut running.child, &format!("dev-relay.sh {args:?}"));
    // The readers finish once the streams close; give them that moment, bounded.
    let start = Instant::now();
    while Arc::strong_count(&running.lines) > 1 && start.elapsed() < WAIT {
        std::thread::sleep(Duration::from_millis(10));
    }
    (status, running.text())
}

/// The relay as the quickstart starts it, under a name of the test's own (its data in
/// `.relay/dev/<name>/`), stopped by its own Ctrl-C handling. [`DevRelay::stop`]
/// deletes its data through the script and asserts that it did. A relay dropped without
/// `stop` (a test that ends early, by a failed assertion or with no `stop` at all) has
/// its data deleted by [`delete_relay_data`], best effort, with a failure reported on
/// stderr.
pub struct DevRelay {
    pub script: Running,
    pub url: String,
    pub name: String,
}

/// The script's own sentence when something else listens on its port, whole, with a real port.
fn is_taken_line(line: &str) -> bool {
    let port = line
        .strip_prefix("another process listens on port ")
        .and_then(|l| l.strip_suffix("; the relay was stopped and nothing is ready"));
    port.and_then(|p| p.parse::<u16>().ok().filter(|n| n.to_string() == p))
        .is_some_and(|port| port > 0)
}

/// Whether the script ended for that one reason: as a refusal, with that sentence once.
pub fn port_taken(code: Option<i32>, text: &str) -> bool {
    code == Some(1) && text.lines().filter(|l| is_taken_line(l)).count() == 1
}

impl DevRelay {
    /// Starts it on a free port that its forwarder binds itself (`--port 0`): no port is
    /// picked here and released for another process to take first.
    pub fn start(name: &str) -> Self {
        Self::start_with_env(name, &[])
    }

    /// [`DevRelay::start`], with these variables in the script's environment. If the script
    /// refuses because something else listens on the port its forwarder was given, it is started
    /// again, at most twice, and so on a port given anew; each refusal is written to this
    /// process's own standard error, which the test runner does not hold back, with what the
    /// script saw and nothing else of its output. Any other end of the script before the relay
    /// is ready fails at once.
    pub fn start_with_env(name: &str, env: &[(&str, &str)]) -> Self {
        for again in [true, true, false] {
            let (code, text) = match Self::start_once(name, env) {
                Ok(relay) => return relay,
                Err(ended) => ended,
            };
            assert!(
                again && port_taken(code, &text),
                "the relay script ended ({code:?}) before the relay was ready:\n{text}"
            );
            let said = |l: &&str| l.starts_with("  seen: a listener on ") || is_taken_line(l);
            let said: Vec<&str> = text.lines().filter(said).collect();
            let said = said.join("\n");
            let _ = writeln!(
                std::io::stderr(),
                "--- a local test relay is started again after: ---\n{said}"
            );
        }
        unreachable!("the last start returns or fails")
    }

    /// One start: the relay, or the exit code and all that the script printed if it ended before
    /// that. [`WAIT`] is the limit for all of it together; what takes longer fails.
    pub fn start_once(name: &str, env: &[(&str, &str)]) -> Result<Self, (Option<i32>, String)> {
        let mut command = Command::new(repo().join("scripts/dev-relay.sh"));
        command
            .args(["--port", "0", "--name", name])
            .envs(env.iter().copied())
            .current_dir(repo());
        let mut script = Running::start(command);
        let ready = |l: &str| l.contains("local relay ready: ");
        let start = Instant::now();
        let in_time = |script: &Running, what: &str| {
            assert!(
                start.elapsed() < WAIT,
                "the relay script {what} after {WAIT:?}:\n{}",
                script.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        while script.seen(0, ready).is_none() {
            if let Some(status) = script.child.try_wait().unwrap() {
                // The readers finish once the streams close.
                while Arc::strong_count(&script.lines) > 1 {
                    in_time(&script, "ended, but its output is still open");
                }
                return Err((status.code(), script.text()));
            }
            in_time(&script, "is neither ready nor ended");
        }
        // It is there: this only reads it.
        let (line, _) = script.wait_for(0, "local relay ready: ");
        // "local relay ready: http://127.0.0.1:<port> (...". The port is the one the
        // forwarder bound itself.
        let url = line
            .split("local relay ready: ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap_or_default()
            .to_owned();
        assert!(
            url.starts_with("http://127.0.0.1:")
                && url["http://127.0.0.1:".len()..]
                    .parse::<u16>()
                    .is_ok_and(|p| p > 0),
            "{line}"
        );
        Ok(Self {
            script,
            url,
            name: name.to_owned(),
        })
    }

    /// Stops it the way the script's Ctrl-C does, checks that it ended cleanly, and
    /// deletes its data.
    pub fn stop(mut self) {
        let pid = self.script.child.id().to_string();
        assert!(
            super::spawn_guard::status(Command::new("kill").args(["-TERM", &pid]))
                .unwrap()
                .success()
        );
        let status = wait_exit(&mut self.script.child, "the relay script");
        assert!(status.success(), "the relay script ended with {status}");
        self.script.wait_for(0, "local relay stopped");
        let (status, text) = dev_relay_once(&["--name", &self.name, "reset"]);
        assert!(status.success(), "reset after stop failed: {text}");
    }
}

impl Drop for DevRelay {
    fn drop(&mut self) {
        // Only if it still runs (after `stop` it does not). The script stops its relay
        // on SIGTERM; it is given a minute for that, and is killed after that.
        stop(&mut self.script.child, Duration::from_secs(60));
        // After `stop` the data is already gone; without `stop` this deletes it. The lock
        // file stays either way. This may run while a test panics, where a second panic
        // would abort the whole test binary, so it starts no process and nothing in it
        // panics.
        if let Err(why) = delete_relay_data(&self.name) {
            let _ = writeln!(
                std::io::stderr(),
                "--- the data of local relay '{}' was not deleted: {why} ---",
                self.name
            );
        }
    }
}

/// Deletes `.relay/dev/<name>/` as `dev-relay.sh reset` would, in this process, starting
/// nothing and never panicking: for a relay dropped while a test may be unwinding.
pub fn delete_relay_data(name: &str) -> Result<(), String> {
    delete_relay_data_in(&repo(), name)
}

/// [`delete_relay_data`] for the repository at `repo`, with the script's checks, each on
/// a directory already opened, so that no later change of a path can redirect it:
/// - `name` is one path component;
/// - `.relay` is a directory (not a link) of this user's that group and others cannot
///   write, and `.relay/dev` is one (not a link) of this user's with mode 700;
/// - the name's lock file is a regular file (not a link) of this user's, and its lock is
///   taken, not waited for: while anything still holds the name (a relay that did not
///   stop), nothing is deleted;
/// - only a directory the script made is deleted: not a link, this user's, with the
///   script's marker file in it. Its contents are deleted through the opened directory,
///   never following a link.
///
/// The lock file always stays: removing it could let two holders lock two different
/// files under the same name (the script keeps it for the same reason).
///
/// It runs under the spawn guard, as every lock a test takes is opened: no child is
/// being started while its files are open, so no child holds a copy of the lock after
/// it returns. Taking the guard does not panic.
pub fn delete_relay_data_in(repo: &Path, name: &str) -> Result<(), String> {
    super::spawn_guard::quietly(|| delete_relay_data_guarded(repo, name))
}

fn delete_relay_data_guarded(repo: &Path, name: &str) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err("the name is not one path component".into());
    }
    let uid = unsafe { libc::geteuid() };
    let relay = open_dir(None, repo.join(".relay").as_os_str().as_bytes())
        .map_err(|e| format!(".relay cannot be opened as a directory: {e}"))?;
    let st = fstat(&relay)?;
    if st.st_uid != uid || st.st_mode & 0o022 != 0 {
        return Err(".relay is not this user's, or group or others can write it".into());
    }
    let dev = open_dir(Some(&relay), b"dev")
        .map_err(|e| format!(".relay/dev cannot be opened as a directory: {e}"))?;
    let st = fstat(&dev)?;
    if st.st_uid != uid || st.st_mode & 0o777 != 0o700 {
        return Err(".relay/dev is not this user's with mode 700".into());
    }
    // A FIFO or device there must not block the open: its type is checked first, without
    // following a link, and the open itself does not wait (the opened file is checked
    // again below, in case it was replaced in between).
    let lock_name = format!("{name}.lock");
    let named = stat_at(&dev, lock_name.as_bytes())
        .map_err(|e| format!("its lock file cannot be read: {e}"))?;
    if named.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err("its lock file is not a regular file of this user's".into());
    }
    let lock = open_at(
        Some(&dev),
        lock_name.as_bytes(),
        libc::O_WRONLY | libc::O_APPEND | libc::O_NONBLOCK,
    )
    .map_err(|e| format!("its lock file cannot be opened: {e}"))?;
    let st = fstat(&lock)?;
    if st.st_mode & libc::S_IFMT != libc::S_IFREG || st.st_uid != uid {
        return Err("its lock file is not a regular file of this user's".into());
    }
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(format!(
            "its name is still held: {}",
            std::io::Error::last_os_error()
        ));
    }
    let leaf = match open_dir(Some(&dev), name.as_bytes()) {
        Ok(leaf) => leaf,
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(()),
        Err(e) => return Err(format!("its directory cannot be opened: {e}")),
    };
    let st = fstat(&leaf)?;
    let marked = stat_at(&leaf, b".dev-relay")
        .is_ok_and(|marker| marker.st_mode & libc::S_IFMT == libc::S_IFREG);
    if st.st_uid != uid || !marked {
        return Err("its directory was not made by the script; nothing deleted".into());
    }
    remove_contents(&leaf).map_err(|e| format!("its directory could not be emptied: {e}"))?;
    drop(leaf);
    unlink_at(&dev, name.as_bytes(), libc::AT_REMOVEDIR)
        .map_err(|e| format!("its directory could not be removed: {e}"))
    // `lock` is closed here, which releases the name.
}

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// Opens `name` relative to `at` (or as given, without `at`), never through a link in its
/// last component, close-on-exec.
fn open_at(at: Option<&OwnedFd>, name: &[u8], flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let c = std::ffi::CString::new(name).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let dirfd = at.map_or(libc::AT_FDCWD, |d| d.as_raw_fd());
    let fd = unsafe {
        libc::openat(
            dirfd,
            c.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_dir(at: Option<&OwnedFd>, name: &[u8]) -> std::io::Result<OwnedFd> {
    open_at(at, name, libc::O_RDONLY | libc::O_DIRECTORY)
}

fn fstat(fd: &OwnedFd) -> Result<libc::stat, String> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(format!(
            "cannot be read: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(st)
}

/// What `name` in the opened directory is, without following a link.
fn stat_at(dir: &OwnedFd, name: &[u8]) -> std::io::Result<libc::stat> {
    let c = std::ffi::CString::new(name).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(st)
}

fn unlink_at(dir: &OwnedFd, name: &[u8], flags: libc::c_int) -> std::io::Result<()> {
    let c = std::ffi::CString::new(name).map_err(|_| std::io::ErrorKind::InvalidInput)?;
    if unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), flags) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Deletes everything in the opened directory: a subdirectory is opened (never through
/// a link) and emptied first; anything else, links included, is unlinked, not followed.
/// The entries are listed through the open directory itself (`/proc/self/fd`, Linux).
fn remove_contents(dir: &OwnedFd) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    for entry in std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.as_bytes();
        if stat_at(dir, name)?.st_mode & libc::S_IFMT == libc::S_IFDIR {
            let child = open_dir(Some(dir), name)?;
            remove_contents(&child)?;
            unlink_at(dir, name, libc::AT_REMOVEDIR)?;
        } else {
            unlink_at(dir, name, 0)?;
        }
    }
    Ok(())
}

/// The names in the environment a running process was started with (Linux). Values are
/// never returned: they could be anything the process inherited. A process that cannot
/// be read (gone, or not ours) is an error, never an empty environment.
pub fn environ_names(pid: u32) -> Result<Vec<String>, &'static str> {
    let bytes = std::fs::read(format!("/proc/{pid}/environ"))
        .map_err(|_| "the process's environment could not be read")?;
    // The process is still the one asked about: its status names a pid of its own.
    std::fs::metadata(format!("/proc/{pid}")).map_err(|_| "the process is gone")?;
    Ok(bytes
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .map(|e| {
            let name = e.split(|b| *b == b'=').next().unwrap_or_default();
            String::from_utf8_lossy(name).into_owned()
        })
        .collect())
}

/// The pid of the process that listens on 127.0.0.1:`port`, from `ss`.
pub fn listener_pid(port: u16) -> Option<u32> {
    let out = super::spawn_guard::output(
        Command::new("ss").args(["-Hltnp", &format!("sport = :{port}")]),
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let at = text.find("pid=")? + 4;
    text[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// The relay process (the pinned Tuwunel binary) among the descendants of `root`, found
/// by its executable (Linux): its listener is in its own network namespace, where this
/// machine's tools do not see it.
pub fn relay_pid_under(root: u32) -> Option<u32> {
    let relay = repo().join(".relay/tuwunel/tuwunel");
    let mut todo = vec![root];
    while let Some(pid) = todo.pop() {
        if std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == relay) {
            return Some(pid);
        }
        let children =
            std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
        todo.extend(
            children
                .split_whitespace()
                .filter_map(|c| c.parse::<u32>().ok()),
        );
    }
    None
}

/// The network namespace of a process (Linux), or `None` if it cannot be read.
pub fn net_namespace(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/ns/net")).ok()
}
