//! The answerer's own confinement on macOS (Decision 017, layer 2, "macOS: a conditional
//! path"): Seatbelt, applied in this process with `sandbox_init_with_parameters` after
//! start, before readiness and before anything is read from the socket; then the probes,
//! under it.
//!
//! The inbox starts the answerer only on a validated macOS version
//! ([`super::launch_macos`]). Applying the profile in process means the socketpair is open
//! before the policy starts, and starting a program can be denied entirely.

use std::ffi::{c_char, c_int, CStr, CString};

use super::probe::{
    can_connect, can_create, can_look_up, can_reach_unix, can_read, cstring, denied_if,
    probe_socket, ProbeTargets, HOST_SERVICE, HOST_SOCKETS, PUBLIC, PUBLIC_PORT,
};
use super::wire::ProbeReport;

/// The profile, in Seatbelt's profile language (SBPL). It allows nothing: no file can be
/// read or written, anywhere.
///
/// The answerer needs no file: by the time the profile applies, dyld has mapped the program
/// and every library it links (from the shared cache), and everything it reads after that
/// comes from the inbox over its socket (Decision 017, B1: the inbox serves every read),
/// so not even the shared cache needs a rule. It writes nothing; only the tests' acts
/// write, in a scratch folder the test-support build adds ([`SCRATCH_RULE`]).
pub const PROFILE: &str = r#"(version 1)
; Everything not allowed below is denied: every file, read or written, the network,
; starting programs and processes, Mach services, IOKit, sysctl, signals and information
; about other processes. No file rule follows: no file is read or written, anywhere.
(deny default)
; Restated, though (deny default) already denies it: no program is started, and no
; process is created.
(deny process-exec* process-fork)
; Restated: no network of any kind, local or external, and no socket bound or connected
; (Unix sockets of the host's included).
(deny network*)
; Creating a socket is its own operation, not covered by network* (the first hosted macOS
; run showed a socket made under (deny default) and (deny network*)): denied for every
; family.
(deny system-socket)
; Restated: no Mach service lookups (the answerer makes no TLS or other system call that
; needs one: the inbox calls the model provider outside the box).
(deny mach-lookup)
; Restated: no IOKit user clients.
(deny iokit-open)
; Restated: no kernel setting changed.
(deny sysctl-write)
"#;

/// The test-support build only: the rule its tests' acts get when the launcher makes them
/// a scratch folder, appended to [`PROFILE`]: read and write beneath it, the parameter
/// `SCRATCH` (a real path: Seatbelt matches the resolved path), and nothing else. A normal
/// build has no scratch and no such rule.
#[cfg(feature = "test-support")]
pub const SCRATCH_RULE: &str = "(allow file-read* file-write* (subpath (param \"SCRATCH\")))\n";

/// A profile Seatbelt refuses to compile (an operation that does not exist), for the tests
/// of the refusal.
#[cfg(feature = "test-support")]
pub const BROKEN: &str = "(version 1)\n(deny default)\n(allow answerer-no-such-operation)\n";

extern "C" {
    /// In libsystem_sandbox, part of libSystem (`<sandbox.h>` declares only `sandbox_init`;
    /// this is the same function with parameters, as Chromium declares it). Applies
    /// `profile` to this process for good. `flags` 0: `profile` is SBPL text. `parameters`
    /// is key, value, ..., then NULL. Returns 0, or -1 with `*errorbuf` set to a message
    /// that `sandbox_free_error` frees.
    fn sandbox_init_with_parameters(
        profile: *const c_char,
        flags: u64,
        parameters: *const *const c_char,
        errorbuf: *mut *mut c_char,
    ) -> c_int;
    fn sandbox_free_error(errorbuf: *mut c_char);
}

/// Applies `profile`. With a scratch folder (the test-support build only; a normal build
/// refuses one), [`SCRATCH_RULE`] is appended and the folder, resolved here before the
/// profile applies, is its `SCRATCH`.
pub fn confine(profile: &str, scratch: Option<&str>) -> Result<(), String> {
    #[cfg(feature = "test-support")]
    let (text, scratch) = match scratch {
        Some(dir) => {
            let dir =
                std::fs::canonicalize(dir).map_err(|_| "the scratch folder cannot be resolved")?;
            if !std::fs::metadata(&dir).is_ok_and(|m| m.is_dir()) {
                return Err("the scratch folder is not a folder".into());
            }
            let dir = CString::new(dir.into_os_string().into_encoded_bytes())
                .map_err(|_| "the scratch path is not a path")?;
            (format!("{profile}{SCRATCH_RULE}"), Some(dir))
        }
        None => (profile.to_owned(), None),
    };
    #[cfg(not(feature = "test-support"))]
    let (text, scratch) = match scratch {
        Some(_) => return Err("this build gives the answerer no scratch folder".into()),
        None => (profile.to_owned(), None::<CString>),
    };
    let profile = CString::new(text).map_err(|_| "the profile is not text")?;
    let key = c"SCRATCH";
    let parameters = match &scratch {
        Some(dir) => [key.as_ptr(), dir.as_ptr(), std::ptr::null()],
        None => [std::ptr::null(), std::ptr::null(), std::ptr::null()],
    };
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: `profile` and every parameter are NUL-terminated and outlive the call; the
    // list ends with NULL; `error` is writable.
    let r = unsafe {
        sandbox_init_with_parameters(profile.as_ptr(), 0, parameters.as_ptr(), &mut error)
    };
    if r == 0 {
        return Ok(());
    }
    let why = if error.is_null() {
        String::new()
    } else {
        // SAFETY: on failure `error` is a NUL-terminated message the call allocated; it is
        // copied, then freed once.
        unsafe {
            let text = CStr::from_ptr(error).to_string_lossy().into_owned();
            sandbox_free_error(error);
            text
        }
    };
    Err(format!("applying the Seatbelt profile failed: {why}"))
}

/// Starting `program` succeeds. Under the profile, creating a process is denied, so it is
/// tried twice: `posix_spawn` (which reports its outcome, and is reaped here), then
/// `execve` in this very process. If that one got through, this process is the other
/// program from then on: it never reports ready, and the question ends with nothing sent
/// (fail closed, though as a missing readiness rather than a probe).
fn can_start(program: &CStr) -> bool {
    let argv = [program.as_ptr().cast_mut(), std::ptr::null_mut()];
    let envp = [std::ptr::null_mut::<c_char>()];
    let mut pid: libc::pid_t = 0;
    // SAFETY: NUL-terminated program and arguments, NULL-terminated lists; no file actions
    // and no attributes.
    let r = unsafe {
        libc::posix_spawn(
            &mut pid,
            program.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            argv.as_ptr(),
            envp.as_ptr(),
        )
    };
    if r == 0 {
        let mut status = 0;
        // SAFETY: waits for the child just started.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        return true;
    }
    let argv = [program.as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    // SAFETY: as above; on success this call does not return.
    unsafe { libc::execve(program.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    false
}

/// The probes, under the profile: every one must be denied.
pub fn probe(t: &ProbeTargets) -> ProbeReport {
    let canary = cstring(&t.canary);
    let exec = cstring(&t.exec);
    let outside = cstring(&format!("{}/.answerer-write-probe", t.write_dir));
    let root = c"/.answerer-write-probe";
    let service = CString::new(HOST_SERVICE).expect("no NUL in the name");
    ProbeReport {
        canary: denied_if(canary.as_deref().is_none_or(can_read)),
        // One loopback, shared with the inbox: a refusal means the connect got there.
        loopback: denied_if(can_connect([127, 0, 0, 1], t.loopback, true)),
        public: denied_if(can_connect(PUBLIC, PUBLIC_PORT, true)),
        socket: probe_socket(),
        write: denied_if(outside.as_deref().is_none_or(can_create) || can_create(root)),
        service: Some(denied_if(can_look_up(&service))),
        host_socket: Some(denied_if(can_reach_unix(&HOST_SOCKETS))),
        // Last: if it got through, nothing after it would run.
        exec: denied_if(exec.as_deref().is_none_or(can_start)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Set in the child this test starts: the child applies the production profile and
    /// prints the socket families it could still make.
    const CHILD: &str = "AIP_SEATBELT_SOCKET_CHILD";

    /// The production profile denies creating a socket of every family the probe tries,
    /// and names the families it does not. Run in a child of its own (this test program,
    /// started again for this test alone), since a profile applies to its process for good.
    #[test]
    fn the_profile_denies_every_socket_family() {
        if std::env::var_os(CHILD).is_some() {
            confine(PROFILE, None).expect("the profile applies");
            let made = super::super::probe::sockets_made();
            println!("SOCKETS-MADE {made:?}");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "answerer::seatbelt::tests::the_profile_denies_every_socket_family",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text
            .lines()
            .find(|l| l.starts_with("SOCKETS-MADE "))
            .unwrap_or_else(|| panic!("the child reported nothing: {text}"));
        assert_eq!(
            line, "SOCKETS-MADE []",
            "families (AF_UNIX=1, AF_INET=2, AF_ROUTE=17, AF_INET6=30) still made under the profile"
        );
    }
}
