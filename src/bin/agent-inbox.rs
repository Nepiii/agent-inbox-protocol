//! The `agent-inbox` program. Everything it does is in `agent_inbox::cli`; this file
//! only connects that to the process: arguments, standard input and output, exit code.

use std::process::ExitCode;

use agent_inbox::cli::{self, EnvOrTerminal, Failure, Invocation};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The bridge for an agent harness (docs/spec/v0.1/agent-requester.md, section 4) is
    // its own path, taken before anything of the owner's, and before any credential is
    // looked at: it reads no secret variable, opens no owner directory or store, and
    // starts no process.
    if args.first().map(String::as_str) == Some("bridge") {
        return bridge(&args[1..]);
    }
    // For every other command, first: the secret variables leave the environment, so
    // that nothing this process starts (the terminal's stty included) inherits them.
    let secrets = EnvOrTerminal::from_environment();
    if args.is_empty() || args.iter().any(|a| a == "--help" || a == "-h") {
        // With --json: the command line as data, from the parser's own tables.
        if args.iter().any(|a| a == "--json") {
            println!("{}", cli::help_json());
        } else {
            println!("{}", cli::USAGE);
        }
        return ExitCode::SUCCESS;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("agent-inbox: {e}");
            return ExitCode::FAILURE;
        }
    };
    let outcome = runtime.block_on(command(&args, secrets));
    // run's own teardown (owner loop, store, endpoint) is complete here. Reads still
    // waiting on an idle terminal or an open standard input are not waited for: they
    // would otherwise hold the program open after a clean stop (#71).
    runtime.shutdown_background();
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        // A `Failure` never carries reply, fact or question text, or a secret. Its class
        // is the exit code (cli::Exit); with --json it is also printed as one JSON object.
        Err(Failure(message, exit)) => {
            if cli::requested_mode(&args).json {
                eprintln!(
                    "{}",
                    serde_json::json!({ "error": message, "exit": exit as u8 })
                );
            } else {
                eprintln!("agent-inbox: {message}");
            }
            ExitCode::from(exit as u8)
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn bridge(args: &[String]) -> ExitCode {
    let (socket, owner_uid) = match cli::parse_bridge(args) {
        Ok(parsed) => parsed,
        Err(Failure(message, _)) => {
            eprintln!("agent-inbox bridge: {message}");
            return ExitCode::FAILURE;
        }
    };
    let mut upstream = agent_inbox::bridge::Socket::new(socket, owner_uid);
    agent_inbox::bridge::run(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        &mut upstream,
    );
    ExitCode::SUCCESS
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn bridge(_args: &[String]) -> ExitCode {
    eprintln!("agent-inbox bridge: available on Linux and macOS only");
    ExitCode::FAILURE
}

/// One line from standard input, for an invite or an acceptance. Neither is a secret.
/// It is read before any secret is asked for, so on a terminal it is asked for by name:
/// without that, an owner waiting for the passphrase prompt would type the passphrase
/// here, with echo on.
fn line_from_stdin(what: &str, mode: cli::Mode) -> Result<String, Failure> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        // A script's line comes from a pipe or a file. On a terminal, the cue above is
        // what keeps a person from typing a secret here; with --json or
        // --non-interactive there is no cue, so a terminal is refused before anything is
        // read from it.
        if mode.json || mode.non_interactive {
            return Err(Failure::refused(format!(
                "with --json or --non-interactive, give the {what} on standard input from a pipe or a file, not a terminal"
            )));
        }
        eprintln!("Paste the {what}, then press Enter:");
    }
    cli::read_pairing_line(&mut std::io::stdin().lock(), what)
}

async fn command(args: &[String], secrets: EnvOrTerminal) -> Result<(), Failure> {
    let (dir, invocation, mode) = cli::parse(args)?;
    // --non-interactive: the terminal is never opened, for secrets or anything else.
    let mut secrets = if mode.non_interactive {
        secrets.non_interactive()
    } else {
        secrets
    };
    // With --json, standard output carries exactly one JSON object: the result. It is
    // trusted owner automation (it can name the pairing and the owner's account); it is
    // not for an agent requester (docs/cli.md).
    let json = |value: serde_json::Value| println!("{value}");
    match invocation {
        Invocation::Init {
            relay,
            user,
            device,
        } => {
            let config = cli::init(&dir, &relay, &user, &device, &mut secrets).await?;
            if mode.json {
                json(serde_json::json!({
                    "userId": config.user_id,
                    "deviceId": config.device_id,
                    "relay": config.relay,
                }));
            } else {
                println!("Created the agent of {}.", config.user_id);
                println!(
                    "Its rules are in rules.json and its facts in facts.json, in that directory."
                );
            }
        }
        Invocation::PairInvite { minutes } => {
            let invite = cli::pair_invite(&dir, minutes, &mut secrets).await?;
            if mode.json {
                json(serde_json::json!({ "invite": invite }));
            } else {
                println!("{}", serde_json::to_string(&invite)?);
            }
        }
        Invocation::PairAccept => {
            let invite = serde_json::from_str(&line_from_stdin("invite", mode)?)
                .map_err(|_| Failure::refused("that is not an invite"))?;
            let (pairing, acceptance) = cli::pair_accept(&dir, &invite, &mut secrets).await?;
            if mode.json {
                json(
                    serde_json::json!({ "pairing": pairing.to_string(), "acceptance": acceptance }),
                );
            } else {
                eprintln!("Paired as {pairing}. Give this acceptance to the inviter:");
                println!("{}", serde_json::to_string(&acceptance)?);
            }
        }
        Invocation::PairConfirm => {
            let acceptance = serde_json::from_str(&line_from_stdin("acceptance", mode)?)
                .map_err(|_| Failure::refused("that is not an acceptance"))?;
            let pairing = cli::pair_confirm(&dir, &acceptance, &mut secrets).await?;
            if mode.json {
                json(serde_json::json!({ "pairing": pairing.to_string() }));
            } else {
                println!("Paired as {pairing}. The pairing becomes active when 'run' is started.");
            }
        }
        Invocation::Status => {
            let cwd = std::env::current_dir()?;
            let inbox = if dir.is_absolute() {
                dir.clone()
            } else {
                cwd.join(&dir)
            };
            let report = cli::status(&dir).await?;
            if mode.json {
                json(serde_json::json!({
                    "inbox": inbox,
                    "user": report.user_id,
                    "relay": report.relay,
                    "relayAnswers": report.relay_answers,
                    "pairings": report.pairings.iter().map(|p| serde_json::json!({
                        "pairing": p.pairing_id,
                        "peer": p.user_id,
                        "state": p.state,
                        "reason": p.reason,
                    })).collect::<Vec<_>>(),
                }));
            } else {
                let shown = cli::status_lines(&inbox, &report);
                for line in shown {
                    println!("{line}");
                }
            }
        }
        Invocation::Run { agent_endpoint } => {
            // Owner decisions, and every other command, are read from the controlling
            // terminal only (#71). Standard input, when it is not a terminal, is read for
            // listings only: as words, or with --json as one JSON request per line, each
            // answered on standard output. Without a controlling terminal (or with
            // --non-interactive, which never opens it) there is no owner input: run keeps
            // serving until it is stopped by a signal.
            use std::io::IsTerminal;
            if mode.json && std::io::stdin().is_terminal() {
                return Err(Failure::refused(
                    "with --json, standard input carries JSON requests: give it from a pipe or a file, not a terminal",
                ));
            }
            let stop = stop_on_signal();
            let endpoint = agent_endpoint.as_deref();
            let terminal = if mode.non_interactive {
                None
            } else {
                owner_terminal()
            };
            let extras = cli::RunExtras {
                machine: machine_input(),
                machine_json: mode.json,
                stop: Some(stop),
                // Without a terminal, the no-isolation warning goes to standard error too.
                stderr_warning: match (&terminal, mode.json) {
                    (Some(_), _) => None,
                    (None, true) => Some(cli::StderrWarning::Json),
                    (None, false) => Some(cli::StderrWarning::Text),
                },
            };
            match terminal {
                // With a controlling terminal, the owner's output goes there too: every
                // prompt, review and notice, and only a complete write there counts as
                // shown. Standard output then carries the machine input's answers only.
                Some((input, output)) => {
                    cli::run_program(&dir, &mut secrets, input, output, endpoint, extras).await?
                }
                // Without one, with --json: standard output carries JSON only, so run's
                // own notices are not printed anywhere (nothing can be shown for a decision
                // then, and no owner text goes to standard error).
                None if mode.json => {
                    let never = tokio::io::BufReader::new(NoInput);
                    cli::run_program(&dir, &mut secrets, never, std::io::sink(), endpoint, extras)
                        .await?
                }
                // Without one, as text: run's notices go to standard output, through the
                // same bounded buffer as the machine answers, and never wait for it.
                None => {
                    let never = tokio::io::BufReader::new(NoInput);
                    let output = HeadlessOut::new();
                    cli::run_program(&dir, &mut secrets, never, output, endpoint, extras).await?
                }
            }
        }
    }
    Ok(())
}

/// The controlling terminal, if this process has one: the owner's input and output.
/// Writes to it are synchronous: a terminal that stops taking output (for example one
/// paused with Ctrl-S) pauses run until it takes output again. Only the machine output is
/// guarded against a reader that stops (`MachineOut`).
fn owner_terminal() -> Option<(tokio::io::BufReader<tokio::fs::File>, Tty)> {
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    let reader = tokio::fs::File::from_std(tty.try_clone().ok()?);
    Some((
        tokio::io::BufReader::new(reader),
        Tty(std::sync::Arc::new(tty)),
    ))
}

/// The controlling terminal as a writer that can be handed to two writers.
#[derive(Clone)]
struct Tty(std::sync::Arc<std::fs::File>);

impl std::io::Write for Tty {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        (&*self.0).write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        (&*self.0).flush()
    }
}

/// Standard input as the machine input, with standard output for its answers, unless
/// standard input is a terminal: then the owner reads that terminal through `/dev/tty`,
/// and a terminal that is not the controlling one is not read at all.
#[allow(clippy::type_complexity)]
fn machine_input() -> Option<(
    Box<dyn tokio::io::AsyncBufRead + Unpin>,
    Box<dyn std::io::Write>,
)> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        None
    } else {
        Some((
            Box::new(tokio::io::BufReader::new(tokio::io::stdin())),
            Box::new(MachineOut::new()),
        ))
    }
}

/// An input that never yields a byte and never ends: run's owner input when there is no
/// controlling terminal.
struct NoInput;

impl tokio::io::AsyncRead for NoInput {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Pending
    }
}

/// SIGINT and SIGTERM are taken by a thread of their own (they are blocked here first,
/// before any other thread exists, so every later thread inherits that). Before run's
/// owner loop has started, a signal ends the program at once, as it always did; after
/// that, the first stops the loop as `quit` does, and a second ends the program at once.
fn stop_on_signal() -> tokio::sync::oneshot::Receiver<()> {
    let (tell, stop) = tokio::sync::oneshot::channel();
    // SAFETY: plain libc calls on a locally owned, initialised signal set.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut tell = Some(tell);
        loop {
            let mut signal = 0;
            // SAFETY: `set` is an initialised signal set; `signal` is a valid out-pointer.
            if unsafe { libc::sigwait(&set, &mut signal) } != 0 {
                continue;
            }
            let started = cli::OWNER_LOOP_STARTED.load(std::sync::atomic::Ordering::SeqCst);
            match tell.take() {
                Some(tell) if started => {
                    let _ = tell.send(());
                }
                _ => std::process::exit(128 + signal),
            }
        }
    });
    stop
}

/// Everything run writes to standard output goes through one bounded buffer (64 lines)
/// that a thread of its own writes out, in order; nothing on run's side ever waits for it.
/// A thread blocked on a full pipe does not hold up the program's exit.
fn stdout_lines() -> std::sync::mpsc::SyncSender<Vec<u8>> {
    static LINES: std::sync::OnceLock<std::sync::mpsc::SyncSender<Vec<u8>>> =
        std::sync::OnceLock::new();
    LINES
        .get_or_init(|| {
            let (lines, queued) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
            std::thread::spawn(move || {
                use std::io::Write;
                let mut out = std::io::stdout();
                for line in queued {
                    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
                        break;
                    }
                }
            });
            lines
        })
        .clone()
}

/// The machine input's answers, on standard output (through [`stdout_lines`]). If the
/// buffer is full (standard output is not being read) or the writer has stopped, the
/// line is refused with an error, and run closes the machine channel.
struct MachineOut {
    line: Vec<u8>,
    lines: std::sync::mpsc::SyncSender<Vec<u8>>,
}

impl MachineOut {
    fn new() -> Self {
        Self {
            line: Vec::new(),
            lines: stdout_lines(),
        }
    }
}

/// run's own output when there is no controlling terminal: notices, on standard output
/// (through [`stdout_lines`]). It never waits: a line the buffer cannot take is dropped
/// and counted, and once there is room again one line says how many were dropped.
#[derive(Clone)]
struct HeadlessOut {
    line: Vec<u8>,
    lines: std::sync::mpsc::SyncSender<Vec<u8>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl HeadlessOut {
    fn new() -> Self {
        Self {
            line: Vec::new(),
            lines: stdout_lines(),
            dropped: Default::default(),
        }
    }
}

impl HeadlessOut {
    /// Hands one line to the buffer without waiting; drops and counts it if it is full.
    fn send(&mut self, line: Vec<u8>) {
        use std::sync::atomic::Ordering::SeqCst;
        let dropped = self.dropped.load(SeqCst);
        if dropped > 0 {
            let note = format!(
                "({dropped} line(s) of output were dropped: standard output was not being read.)\n"
            );
            if self.lines.try_send(note.into_bytes()).is_err() {
                self.dropped.fetch_add(1, SeqCst);
                return;
            }
            self.dropped.fetch_sub(dropped, SeqCst);
        }
        if self.lines.try_send(line).is_err() {
            self.dropped.fetch_add(1, SeqCst);
        }
    }
}

impl std::io::Write for HeadlessOut {
    /// Each complete line goes out as soon as it is written (not only on flush), as a
    /// direct write to standard output would.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.line.extend_from_slice(bytes);
        while let Some(end) = self.line.iter().position(|b| *b == b'\n') {
            let rest = self.line.split_off(end + 1);
            let line = std::mem::replace(&mut self.line, rest);
            self.send(line);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() {
            self.send(line);
        }
        Ok(())
    }
}

impl std::io::Write for MachineOut {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.line.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let line = std::mem::take(&mut self.line);
        self.lines.try_send(line).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "standard output is not being read",
            )
        })
    }
}
