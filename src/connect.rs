//! `agent-inbox connect claude|codex` (Decision 003): connecting a person's coding agent
//! to their inbox. It checks that the inbox's agent endpoint answers, checks that the
//! program's own path is safe to keep in a harness's configuration, and prints the
//! harness's own command to run. It writes no harness configuration and runs no harness.
//!
//! - [`check_program`]: the path a harness will keep and run. It must be a regular
//!   executable owned by the caller or root that nobody else can write, in directories
//!   nobody else can write. The path given is fully resolved (no link in it), so the
//!   harness follows no link.
//! - [`probe`]: one grants listing through the endpoint socket, as the bridge asks it,
//!   with the peer's credentials checked, a time budget and a size bound, and a positive
//!   check of the answer. It has no side effect, and its result is discarded.
//! - [`lines`]: what is printed, fixed text around the checked values.

use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use crate::cli::AGENT_DIR;
/// How long [`probe`] waits for the endpoint, in all: connecting, writing and reading.
pub const PROBE_BUDGET: Duration = Duration::from_secs(5);
/// The name the harness's configuration gives the bridge.
pub const SERVER_NAME: &str = "agent-inbox";

/// The harnesses `connect` knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
}

impl Harness {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }
}

/// Why a path cannot be kept in a harness's configuration: the part of it that failed,
/// and why.
#[derive(Debug, PartialEq, Eq)]
pub struct Unsafe {
    pub at: PathBuf,
    pub why: &'static str,
}

/// Checks the program at `path`, which must be absolute and fully resolved, for a
/// harness to keep and run as the user `me`. It is a check at this moment: whoever can
/// replace the file later changes what the harness runs.
pub fn check_program(path: &Path, me: u32) -> Result<(), Unsafe> {
    check_program_below(path, me, None)
}

/// [`check_program`], with the directories checked up to `top` only (tests build their
/// chains inside a private directory); `None` checks every directory up to `/`.
fn check_program_below(path: &Path, me: u32, top: Option<&Path>) -> Result<(), Unsafe> {
    let fail = |at: &Path, why| Unsafe {
        at: at.to_owned(),
        why,
    };
    if !path.is_absolute() {
        return Err(fail(path, "it is not an absolute path"));
    }
    match path.to_str() {
        None => return Err(fail(path, "its path is not text")),
        Some(text) if text.chars().any(char::is_control) => {
            return Err(fail(path, "its path holds a control character"))
        }
        Some(_) => {}
    }
    let file = std::fs::symlink_metadata(path).map_err(|_| fail(path, "it cannot be read"))?;
    if !file.file_type().is_file() {
        return Err(fail(path, "it is not a regular file"));
    }
    if file.uid() != me && file.uid() != 0 {
        return Err(fail(path, "it belongs to another user"));
    }
    if file.mode() & 0o100 == 0 {
        return Err(fail(path, "its owner cannot run it"));
    }
    if file.mode() & 0o022 != 0 {
        return Err(fail(path, "its group or others may write it"));
    }
    if others_may_write(path, false, me) {
        return Err(fail(
            path,
            "an access-control entry lets someone else write it",
        ));
    }
    for dir in path.ancestors().skip(1) {
        if top.is_some_and(|top| !dir.starts_with(top)) {
            break;
        }
        let meta = std::fs::symlink_metadata(dir).map_err(|_| fail(dir, "it cannot be read"))?;
        if meta.file_type().is_symlink() {
            return Err(fail(dir, "it is a link"));
        }
        if !meta.is_dir() {
            return Err(fail(dir, "it is not a directory"));
        }
        if meta.uid() != me && meta.uid() != 0 {
            return Err(fail(dir, "it belongs to another user"));
        }
        // Sticky shared directories (/tmp) are refused too: anyone may add to them.
        if meta.mode() & 0o022 != 0 {
            return Err(fail(dir, "its group or others may write in it"));
        }
        if others_may_write(dir, true, me) {
            return Err(fail(
                dir,
                "an access-control entry lets someone else write in it",
            ));
        }
    }
    Ok(())
}

/// Linux: whether the POSIX access-control list of `path` (not following a link) has a
/// named user other than `me` or root, or a named group, with write permission. A list
/// that cannot be read is taken as letting others write (refused, not assumed safe).
#[cfg(target_os = "linux")]
fn others_may_write(path: &Path, _dir: bool, me: u32) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    let mut buf = vec![0u8; 64 * 1024];
    // SAFETY: both names are NUL-terminated, and `buf` is valid for writes of its length.
    let read = unsafe {
        libc::lgetxattr(
            name.as_ptr(),
            c"system.posix_acl_access".as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if read < 0 {
        // No list (ENODATA), or a file system without lists (EOPNOTSUPP): nothing to read.
        let none = matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ENODATA) | Some(libc::EOPNOTSUPP)
        );
        return !none;
    }
    posix_acl_lets_others_write(&buf[..read as usize], me)
}

/// The Linux extended attribute `system.posix_acl_access`: a version (2), then entries of
/// a tag, permissions and an ID, little-endian. Anything malformed counts as letting others
/// write.
#[cfg(any(target_os = "linux", test))]
fn posix_acl_lets_others_write(data: &[u8], me: u32) -> bool {
    const USER: u16 = 0x02;
    const GROUP: u16 = 0x08;
    const WRITE: u16 = 0x02;
    if data.len() < 4 || !(data.len() - 4).is_multiple_of(8) {
        return true;
    }
    if u32::from_le_bytes([data[0], data[1], data[2], data[3]]) != 2 {
        return true;
    }
    data[4..].as_chunks::<8>().0.iter().any(|entry| {
        let tag = u16::from_le_bytes([entry[0], entry[1]]);
        let perm = u16::from_le_bytes([entry[2], entry[3]]);
        let id = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        perm & WRITE != 0 && ((tag == USER && id != me && id != 0) || tag == GROUP)
    })
}

/// macOS: whether the extended access-control list of `path` (opened without following
/// a link) has any entry other than a deny, as the store and endpoint directories are
/// checked. A list that cannot be read is taken as letting others write.
#[cfg(target_os = "macos")]
fn others_may_write(path: &Path, dir: bool, _me: u32) -> bool {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | if dir { libc::O_DIRECTORY } else { 0 };
    // SAFETY: `name` is NUL-terminated; the descriptor returned is owned below.
    let raw = unsafe { libc::open(name.as_ptr(), flags) };
    if raw < 0 {
        return true;
    }
    // SAFETY: `raw` was just opened here and is owned by nothing else.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    crate::storedir::only_denies(&fd).is_err()
}

/// What [`probe`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Probe {
    /// The endpoint answered a grants listing, as the bridge would be answered.
    Answers,
    /// It did not, for this fixed reason.
    DidNotAnswer(&'static str),
}

/// One grants listing through the endpoint socket at `socket`, as the bridge asks it: the
/// process at the other end must run as `me`; connecting, writing and reading share
/// `budget`; the answer is at most [`crate::bridge::MAX_REPLY`] bytes and must be the
/// answer to this request, in the grants-list shape (an empty list counts). The listing
/// changes nothing, and its content is discarded.
pub fn probe(socket: &Path, me: u32, budget: Duration) -> Probe {
    use std::os::unix::net::UnixStream;
    use Probe::DidNotAnswer;
    let deadline = Instant::now() + budget;
    let left = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    };
    let mut stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return DidNotAnswer("there is no endpoint socket: run --agent is not running")
        }
        Err(_) => return DidNotAnswer("nothing accepted a connection on the endpoint socket"),
    };
    match crate::endpoint::peer_uid(&stream) {
        Ok(uid) if uid == me => {}
        _ => return DidNotAnswer("the process behind the endpoint does not run as you"),
    }
    let Some(time) = left() else {
        return DidNotAnswer("it did not answer in time");
    };
    if stream.set_write_timeout(Some(time)).is_err()
        || stream
            .write_all(b"{\"id\":1,\"tool\":\"inbox_grants\",\"arguments\":{}}\n")
            .is_err()
    {
        return DidNotAnswer("the request could not be written in time");
    }
    let mut answer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let Some(time) = left() else {
            return DidNotAnswer("it did not answer in time");
        };
        if stream.set_read_timeout(Some(time)).is_err() {
            return DidNotAnswer("it did not answer in time");
        }
        match stream.read(&mut chunk) {
            Ok(0) => return DidNotAnswer("the endpoint closed the connection without an answer"),
            Ok(n) => {
                answer.extend_from_slice(&chunk[..n]);
                if let Some(end) = answer.iter().position(|b| *b == b'\n') {
                    answer.truncate(end);
                    break;
                }
                if answer.len() > crate::bridge::MAX_REPLY {
                    return DidNotAnswer("its answer was too long");
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return DidNotAnswer("it did not answer in time")
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return DidNotAnswer("the connection failed"),
        }
    }
    let Ok(reply) = serde_json::from_slice::<serde_json::Value>(&answer) else {
        return DidNotAnswer("its answer was not one JSON object");
    };
    if reply["id"] != serde_json::json!(1) {
        return DidNotAnswer("its answer was not the answer to this request");
    }
    let result = &reply["result"];
    if result.get("error").is_some() {
        return DidNotAnswer("it answered with an error");
    }
    if !is_grants_listing(result) {
        return DidNotAnswer("its answer was not a grants listing");
    }
    Probe::Answers
}

/// The shape of a successful `inbox_grants` result (docs/spec/v0.1/schemas/agent-tools.json):
/// exactly `isolation` and `grants`, each grant with its required fields of the right
/// types. An empty list is a listing.
fn is_grants_listing(result: &serde_json::Value) -> bool {
    let Some(object) = result.as_object() else {
        return false;
    };
    let isolation = matches!(
        object.get("isolation").and_then(|v| v.as_str()),
        Some("isolated" | "none")
    );
    let Some(grants) = object.get("grants").and_then(|v| v.as_array()) else {
        return false;
    };
    isolation
        && object.len() == 2
        && grants.iter().all(|grant| {
            let text = |key: &str| grant.get(key).is_some_and(|v| v.is_string());
            ["grant", "peer", "type", "project", "purpose", "expiresAt"]
                .iter()
                .all(|k| text(k))
                && grant.get("templates").is_some_and(|v| v.is_array())
                && grant
                    .get("asksLeft")
                    .is_some_and(|v| v.is_i64() || v.is_u64())
        })
}

/// What `connect` prints, once the program's path, the socket's path and the UID are
/// known to be safe to print as shell words (`program`, `socket` are already quoted
/// where needed). `None` for Codex without `--user-wide`: then no line is printed.
pub fn lines(
    harness: Harness,
    user_wide: bool,
    program: &str,
    socket: &str,
    uid: u32,
    probe: &Probe,
) -> Option<Vec<String>> {
    if harness == Harness::Codex && !user_wide {
        return None;
    }
    let name = harness.name();
    let mut out = Vec::new();
    match probe {
        Probe::Answers => out.push(
            "connect: your inbox's agent endpoint answers (run --agent is serving it).".to_owned(),
        ),
        Probe::DidNotAnswer(why) => {
            out.push(format!(
                "connect: your inbox's agent endpoint did not answer: {why}."
            ));
            out.push(
                "Start it first, in a terminal that stays open: agent-inbox --dir . run --agent"
                    .to_owned(),
            );
            out.push(
                "The lines below are instructions only: no connection was verified.".to_owned(),
            );
        }
    }
    let loaded = match harness {
        Harness::Claude => "Claude Code loads it only in the project where you add it.",
        Harness::Codex => "Codex loads it in every Codex session of yours: user-wide.",
    };
    out.extend([
        "Before you add it, know what this gives:".to_owned(),
        format!("  - {loaded}"),
        "    That decides where it is loaded, not who may use it: any program running as"
            .to_owned(),
        "    you that reaches this inbox's socket can use the grants you give, and see each"
            .to_owned(),
        "    grant's peer, project, purpose and templates.".to_owned(),
        format!("  - What your agent asks, and the answers it gets, pass through {name},"),
        "    which may send them to its model provider. Use synthetic data until you".to_owned(),
        "    have decided that is fine.".to_owned(),
        "  - The program's path below was checked now. Whoever can replace that file later"
            .to_owned(),
        format!("    changes what {name} runs."),
    ]);
    let bridge = format!("{SERVER_NAME} -- {program} bridge --socket {socket} --owner-uid {uid}");
    match harness {
        Harness::Claude => out.extend([
            "  - To undo it: claude mcp remove agent-inbox -s local. To end what your agent may"
                .to_owned(),
            "    ask: ungrant in run's terminal, or quit run.".to_owned(),
            "In the folder of the project your agent works in, run this one line:".to_owned(),
            format!("  claude mcp add --scope local {bridge}"),
            "If it says agent-inbox already exists: look with claude mcp get agent-inbox, and if"
                .to_owned(),
            "it is an old one, remove it with claude mcp remove agent-inbox -s local first."
                .to_owned(),
            "Then start Claude Code there, and ask it to list its inbox grants.".to_owned(),
        ]),
        Harness::Codex => out.extend([
            "  - To undo it: codex mcp remove agent-inbox. To end what your agent may ask:"
                .to_owned(),
            "    ungrant in run's terminal, or quit run.".to_owned(),
            "First look whether Codex already has an agent-inbox server:".to_owned(),
            "  codex mcp get agent-inbox".to_owned(),
            "If it shows one, it is yours to decide on: keep it, or remove it with".to_owned(),
            "codex mcp remove agent-inbox. A failed lookup does not prove there is none."
                .to_owned(),
            "Then, as its own command (it REPLACES an agent-inbox server if Codex has one):"
                .to_owned(),
            format!("  codex mcp add {bridge}"),
            "Then start Codex, and ask it to list its inbox grants.".to_owned(),
        ]),
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut data = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            data.extend(tag.to_le_bytes());
            data.extend(perm.to_le_bytes());
            data.extend(id.to_le_bytes());
        }
        data
    }

    /// A POSIX access-control list lets others write when a named user (not the caller,
    /// not root) or any named group has write; the owner's, group-owner's, mask and other
    /// entries are left to the mode check. Anything malformed counts as letting others.
    #[test]
    fn posix_acls_are_read_for_other_writers() {
        let me = 1000;
        let plain = acl(&[
            (0x01, 7, u32::MAX),
            (0x04, 5, u32::MAX),
            (0x20, 5, u32::MAX),
        ]);
        assert!(!posix_acl_lets_others_write(&plain, me));
        assert!(posix_acl_lets_others_write(&acl(&[(0x02, 2, 1001)]), me));
        assert!(!posix_acl_lets_others_write(&acl(&[(0x02, 2, me)]), me));
        assert!(!posix_acl_lets_others_write(&acl(&[(0x02, 5, 1001)]), me));
        assert!(posix_acl_lets_others_write(&acl(&[(0x08, 6, 50)]), me));
        assert!(posix_acl_lets_others_write(&[2, 0, 0], me));
        assert!(posix_acl_lets_others_write(&[1, 0, 0, 0], me));
        assert!(posix_acl_lets_others_write(&acl(&[(0x01, 7, 0)])[..9], me));
    }

    use std::os::unix::fs::PermissionsExt;

    /// A private scratch directory of this test, its real path, with the checks stopping
    /// at it (the directories above belong to the machine, not to the test).
    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("cn{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn me() -> u32 {
        // SAFETY: getuid cannot fail and has no preconditions.
        unsafe { libc::getuid() }
    }

    /// The program's path: a private executable in private directories passes; a file or
    /// directory others may write, a file its owner cannot run, a link, a non-file and a
    /// path with a control character do not, each naming the part that failed.
    #[test]
    fn the_program_path_is_checked_down_to_the_file() {
        let root = scratch("path");
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = bin.join("agent-inbox");
        std::fs::write(&program, b"synthetic").unwrap();
        let set = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let check = |path: &Path| check_program_below(path, me(), Some(&root));
        set(&program, 0o755);
        assert_eq!(check(&program), Ok(()));
        for (mode, why) in [
            (0o775, "its group or others may write it"),
            (0o757, "its group or others may write it"),
            (0o644, "its owner cannot run it"),
        ] {
            set(&program, mode);
            assert_eq!(
                check(&program).unwrap_err(),
                Unsafe {
                    at: program.clone(),
                    why
                }
            );
        }
        set(&program, 0o755);
        for mode in [0o775, 0o1777, 0o757] {
            set(&bin, mode);
            assert_eq!(
                check(&program).unwrap_err(),
                Unsafe {
                    at: bin.clone(),
                    why: "its group or others may write in it"
                }
            );
        }
        set(&bin, 0o755);
        // A link is not followed: connect resolves the path first, so a link here is refused.
        let link = bin.join("link");
        std::os::unix::fs::symlink(&program, &link).unwrap();
        assert_eq!(check(&link).unwrap_err().why, "it is not a regular file");
        let through = root.join("through");
        std::os::unix::fs::symlink(&bin, &through).unwrap();
        assert_eq!(
            check(&through.join("agent-inbox")).unwrap_err().why,
            "it is a link"
        );
        assert_eq!(check(&bin).unwrap_err().why, "it is not a regular file");
        let odd = bin.join("odd\nname");
        std::fs::write(&odd, b"synthetic").unwrap();
        set(&odd, 0o755);
        assert_eq!(
            check(&odd).unwrap_err().why,
            "its path holds a control character"
        );
        assert_eq!(
            check(Path::new("bin/agent-inbox")).unwrap_err().why,
            "it is not an absolute path"
        );
        // The whole chain, up to /: the system's temporary directory is shared.
        assert!(check_program(&program, me()).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Linux: an access-control entry that lets another user write the file is refused,
    /// whatever the mode bits say (where the file system keeps such lists).
    #[cfg(target_os = "linux")]
    #[test]
    fn an_acl_that_lets_another_user_write_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let root = scratch("acl");
        let program = root.join("agent-inbox");
        std::fs::write(&program, b"synthetic").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let other = me().wrapping_add(1);
        let list = acl(&[
            (0x01, 7, u32::MAX),
            (0x02, 6, other),
            (0x04, 5, u32::MAX),
            (0x10, 5, u32::MAX),
            (0x20, 5, u32::MAX),
        ]);
        let name = std::ffi::CString::new(program.as_os_str().as_bytes()).unwrap();
        // SAFETY: both names are NUL-terminated and `list` is valid for its length.
        let set = unsafe {
            libc::lsetxattr(
                name.as_ptr(),
                c"system.posix_acl_access".as_ptr(),
                list.as_ptr().cast(),
                list.len(),
                0,
            )
        };
        if set != 0 {
            // This file system keeps no access-control lists: nothing to test here.
            std::fs::remove_dir_all(&root).unwrap();
            return;
        }
        assert_eq!(
            check_program_below(&program, me(), Some(&root))
                .unwrap_err()
                .why,
            "an access-control entry lets someone else write it"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A fake endpoint at `socket` that answers one connection with `answer` (or, for
    /// `None`, reads the request and then says nothing until the connection is dropped).
    fn endpoint(socket: &Path, answer: Option<String>) -> std::thread::JoinHandle<String> {
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            std::io::BufRead::read_line(&mut reader, &mut request).unwrap();
            match answer {
                Some(answer) => (&stream).write_all(answer.as_bytes()).unwrap(),
                None => {
                    let mut rest = Vec::new();
                    let _ = reader.read_to_end(&mut rest);
                }
            }
            request
        })
    }

    /// The probe: a grants listing (empty or not) is an answer, and the request it sent
    /// is exactly the grants listing; an error, a malformed answer, another request's
    /// answer, silence past the budget, an early close, no socket and another UID are not.
    #[test]
    fn the_probe_accepts_only_a_grants_listing() {
        let root = scratch("probe");
        let socket = root.join("inbox.sock");
        let grant = r#"{"grant":"g1","peer":"@b:r","type":"t","project":"p","purpose":"x","templates":[],"asksLeft":1,"expiresAt":"2030-01-01T00:00:00Z"}"#;
        let cases: Vec<(Option<String>, Duration, Probe)> = vec![
            (Some(format!("{{\"id\":1,\"result\":{{\"isolation\":\"none\",\"grants\":[{grant}]}}}}\n")), PROBE_BUDGET, Probe::Answers),
            (Some("{\"id\":1,\"result\":{\"isolation\":\"none\",\"grants\":[]}}\n".into()), PROBE_BUDGET, Probe::Answers),
            (Some("{\"id\":1,\"result\":{\"error\":\"inbox-unavailable\",\"isolation\":\"none\"}}\n".into()), PROBE_BUDGET, Probe::DidNotAnswer("it answered with an error")),
            (Some("not json\n".into()), PROBE_BUDGET, Probe::DidNotAnswer("its answer was not one JSON object")),
            (Some("{\"id\":2,\"result\":{\"isolation\":\"none\",\"grants\":[]}}\n".into()), PROBE_BUDGET, Probe::DidNotAnswer("its answer was not the answer to this request")),
            (Some("{\"id\":1,\"result\":{\"isolation\":\"none\"}}\n".into()), PROBE_BUDGET, Probe::DidNotAnswer("its answer was not a grants listing")),
            (Some(String::new()), PROBE_BUDGET, Probe::DidNotAnswer("the endpoint closed the connection without an answer")),
            (None, Duration::from_millis(300), Probe::DidNotAnswer("it did not answer in time")),
        ];
        for (answer, budget, expected) in cases {
            let _ = std::fs::remove_file(&socket);
            let served = endpoint(&socket, answer);
            assert_eq!(probe(&socket, me(), budget), expected);
            let request = served.join().unwrap();
            assert_eq!(
                request,
                "{\"id\":1,\"tool\":\"inbox_grants\",\"arguments\":{}}\n"
            );
        }
        // Another UID behind the socket: refused before anything is written.
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert_eq!(
            probe(&socket, me().wrapping_add(1), PROBE_BUDGET),
            Probe::DidNotAnswer("the process behind the endpoint does not run as you")
        );
        drop(listener);
        let _ = std::fs::remove_file(&socket);
        assert_eq!(
            probe(&socket, me(), PROBE_BUDGET),
            Probe::DidNotAnswer("there is no endpoint socket: run --agent is not running")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The grants answer is checked by its shape: an empty listing counts; an error, a
    /// missing or extra field, or a grant missing a field does not.
    #[test]
    fn a_grants_listing_is_recognised() {
        use serde_json::json;
        assert!(is_grants_listing(
            &json!({"isolation": "none", "grants": []})
        ));
        let grant = json!({"grant": "g1", "peer": "@b:r", "type": "fact.lookup", "project": "p",
            "purpose": "x", "templates": [], "asksLeft": 3, "expiresAt": "2030-01-01T00:00:00Z"});
        assert!(is_grants_listing(
            &json!({"isolation": "none", "grants": [grant.clone()]})
        ));
        let mut short = grant.clone();
        short.as_object_mut().unwrap().remove("peer");
        assert!(!is_grants_listing(
            &json!({"isolation": "none", "grants": [short]})
        ));
        assert!(!is_grants_listing(
            &json!({"error": "inbox-unavailable", "isolation": "none"})
        ));
        assert!(!is_grants_listing(
            &json!({"isolation": "none", "grants": [], "more": 1})
        ));
        assert!(!is_grants_listing(
            &json!({"isolation": "maybe", "grants": []})
        ));
        assert!(!is_grants_listing(&json!([])));
    }

    /// Codex is printed only with --user-wide; its lookup and its add are separate lines,
    /// and the add carries the replacement warning. Claude's line is local scope.
    #[test]
    fn the_printed_lines() {
        let codex = lines(
            Harness::Codex,
            false,
            "/p/agent-inbox",
            "/i/agent/inbox.sock",
            1000,
            &Probe::Answers,
        );
        assert!(codex.is_none());
        let codex = lines(
            Harness::Codex,
            true,
            "/p/agent-inbox",
            "/i/agent/inbox.sock",
            1000,
            &Probe::Answers,
        )
        .unwrap();
        let get = codex
            .iter()
            .position(|l| l == "  codex mcp get agent-inbox")
            .unwrap();
        let add = codex
            .iter()
            .position(|l| l == "  codex mcp add agent-inbox -- /p/agent-inbox bridge --socket /i/agent/inbox.sock --owner-uid 1000")
            .unwrap();
        assert!(get < add);
        assert!(codex[add - 1].contains("REPLACES"));
        assert!(!codex
            .iter()
            .any(|l| l.contains("if ") && l.contains("codex mcp add")));
        let claude = lines(
            Harness::Claude,
            false,
            "/p/agent-inbox",
            "/i/agent/inbox.sock",
            1000,
            &Probe::Answers,
        )
        .unwrap();
        assert_eq!(
            claude[0],
            "connect: your inbox's agent endpoint answers (run --agent is serving it)."
        );
        assert!(claude.contains(&"  claude mcp add --scope local agent-inbox -- /p/agent-inbox bridge --socket /i/agent/inbox.sock --owner-uid 1000".to_owned()));
        let unverified = lines(
            Harness::Claude,
            false,
            "/p/a",
            "/i/s",
            1000,
            &Probe::DidNotAnswer("it did not answer in time"),
        )
        .unwrap();
        assert_eq!(
            unverified[0],
            "connect: your inbox's agent endpoint did not answer: it did not answer in time."
        );
        assert!(unverified
            .iter()
            .all(|l| !l.contains("answers (run --agent")));
        assert!(unverified[2].contains("no connection was verified"));
    }
}
