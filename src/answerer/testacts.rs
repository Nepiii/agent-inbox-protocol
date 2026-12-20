//! What the box tests make the real answerer do (`--test <act>`): only in builds with the
//! `test-support` feature, never in a normal build, where `--test` is refused.
//!
//! Acts that look at the box from inside run before the seccomp filter (the file system
//! and namespaces are already in place, and Landlock unless `skip-landlock`), and the
//! answerer reports what it saw as its answer's one sentence. Acts that try something the
//! filter forbids run after readiness, with the filter sealed; if the attempt returns, the
//! answer says so.

use std::io;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::wire::{self, ProbeReport, Probed};

#[derive(Default)]
pub struct Acts {
    /// Run without Landlock, to prove the other layers on their own.
    pub skip_landlock: bool,
    at_start: bool,
    before: Vec<String>,
    after: Vec<String>,
    fake: Vec<String>,
    instead_of_ready: Option<String>,
    report: Vec<String>,
}

const BEFORE: [&str; 7] = [
    "visible", "write", "read", "marker", "fds", "crash", "sleep",
];
/// What the answerer was given, seen before it closes anything.
const AT_START: &str = "fds-at-start";
const AFTER: [&str; 7] = ["socket", "thread", "fork", "exec", "open", "alloc", "spin"];

impl Acts {
    pub fn parse(acts: &[String]) -> Result<Acts, String> {
        let mut a = Acts::default();
        for act in acts {
            let name = act.split_once(':').map_or(act.as_str(), |(n, _)| n);
            if act == "skip-landlock" {
                a.skip_landlock = true;
            } else if act == AT_START {
                a.at_start = true;
            } else if BEFORE.contains(&name) {
                a.before.push(act.clone());
            } else if AFTER.contains(&name) {
                a.after.push(act.clone());
            } else if name == "fake-probe" {
                a.fake.push(act.clone());
            } else if act == "no-ready" || act == "bad-ready" {
                a.instead_of_ready = Some(act.clone());
            } else {
                return Err(format!("unknown test act {act}"));
            }
        }
        Ok(a)
    }

    /// `fds-at-start`: the descriptors the answerer was started with.
    pub fn at_start(&mut self) {
        if self.at_start {
            self.report.push(open_fds());
        }
    }

    /// The acts that look at the box, before the filter.
    pub fn before_filter(&mut self) {
        for act in std::mem::take(&mut self.before) {
            let (name, arg) = act.split_once(':').unwrap_or((act.as_str(), ""));
            let line = match name {
                "visible" => list(arg, |p| if exists(p) { "exists" } else { "absent" }),
                "write" => list(arg, |p| match std::fs::write(p, b"x") {
                    Ok(()) => "written",
                    Err(_) => "denied",
                }),
                "read" => list(arg, |p| match std::fs::read(p) {
                    Ok(_) => "read",
                    Err(_) => "denied",
                }),
                "marker" => {
                    let path = format!("{}/marker", super::child::BOX_SCRATCH);
                    let was = exists(&path);
                    let made = std::fs::write(&path, b"left behind").is_ok();
                    format!(
                        "marker was {}, made {made}",
                        if was { "there" } else { "absent" }
                    )
                }
                "fds" => open_fds(),
                "crash" => std::process::abort(),
                "sleep" => {
                    std::thread::sleep(Duration::from_millis(arg.parse().unwrap_or(0)));
                    "slept".into()
                }
                _ => unreachable!(),
            };
            self.report.push(line);
        }
    }

    /// `fake-probe:<name>`: report that probe as having got through.
    pub fn fake(&self, probes: &mut Option<ProbeReport>) {
        for act in &self.fake {
            let Some(p) = probes.as_mut() else { continue };
            let slot = match act.split_once(':').map(|(_, n)| n) {
                Some("canary") => &mut p.canary,
                Some("loopback") => &mut p.loopback,
                Some("public") => &mut p.public,
                Some("socket") => &mut p.socket,
                Some("exec") => &mut p.exec,
                Some("write") => &mut p.write,
                _ => continue,
            };
            *slot = Probed::Allowed;
        }
    }

    /// `no-ready` ends without readiness; `bad-ready` sends a malformed one.
    pub fn instead_of_ready(&self, stream: &mut UnixStream) -> Option<Result<(), String>> {
        match self.instead_of_ready.as_deref()? {
            "no-ready" => Some(Ok(())),
            _ => {
                let _ = wire::write_frame(stream, br#"{"op":"ready","probes":"fine"}"#);
                // Stay until the inbox closes, so that only the frame can end the question.
                let _ = wire::read_frame(stream);
                Some(Ok(()))
            }
        }
    }

    /// The acts after the question, with the filter sealed; the report to answer with.
    pub fn after_question(&mut self) -> Option<String> {
        for act in std::mem::take(&mut self.after) {
            let line = match act.as_str() {
                "socket" => {
                    // SAFETY: plain socket creation.
                    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
                    format!("socket {}", outcome(fd as i64))
                }
                "thread" => match std::thread::Builder::new().spawn(|| ()) {
                    Ok(t) => {
                        let _ = t.join();
                        "thread started".into()
                    }
                    Err(_) => "thread denied".into(),
                },
                "fork" => {
                    // SAFETY: the child only calls _exit.
                    let pid = unsafe { libc::fork() };
                    if pid == 0 {
                        // SAFETY: see above.
                        unsafe { libc::_exit(0) };
                    }
                    format!("fork {}", outcome(pid as i64))
                }
                "exec" => {
                    let argv = [c"/answerer".as_ptr(), std::ptr::null()];
                    let envp = [std::ptr::null()];
                    // SAFETY: NUL-terminated arguments; on success this process is gone.
                    let r = unsafe { libc::execve(argv[0], argv.as_ptr(), envp.as_ptr()) };
                    format!("exec {}", outcome(r as i64))
                }
                "open" => {
                    // SAFETY: a NUL-terminated path.
                    let fd = unsafe { libc::open(c"/answerer".as_ptr(), libc::O_RDONLY) };
                    format!("open {}", outcome(fd as i64))
                }
                "alloc" => {
                    // 4 GiB of address space, not touched.
                    let v: Vec<u8> = Vec::with_capacity(4 << 30);
                    format!("allocated {}", std::hint::black_box(v).capacity())
                }
                "spin" => {
                    let mut n: u64 = 0;
                    loop {
                        n = std::hint::black_box(n.wrapping_add(1));
                    }
                }
                _ => unreachable!(),
            };
            self.report.push(line);
        }
        (!self.report.is_empty()).then(|| self.report.join("; "))
    }
}

fn open_fds() -> String {
    let mut open = Vec::new();
    for fd in 0..1024 {
        // SAFETY: F_GETFD only reads a descriptor's flags.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0 {
            open.push(fd.to_string());
        }
    }
    format!("fds {}", open.join(","))
}

fn exists(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn list(paths: &str, f: impl Fn(&str) -> &'static str) -> String {
    paths
        .split(',')
        .map(|p| format!("{p}={}", f(p)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn outcome(r: i64) -> String {
    if r >= 0 {
        "made".into()
    } else {
        format!("denied ({})", io::Error::last_os_error())
    }
}
