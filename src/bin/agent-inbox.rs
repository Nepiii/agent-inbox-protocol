//! The `agent-inbox` program. Everything it does is in `agent_inbox::cli`; this file
//! only connects that to the process: arguments, standard input and output, exit code.

use std::process::ExitCode;

use std::path::PathBuf;

use agent_inbox::cli::{self, EnvOrTerminal, Failure, Invocation};
use agent_inbox::pairfile::{self, Kind};
use agent_inbox::pairtext;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The bridge for an agent harness (docs/spec/v0.1/agent-requester.md, section 4) is
    // its own path, taken before anything of the owner's, and before any credential is
    // looked at: it reads no secret variable, opens no owner directory or store, and
    // starts no process.
    if args.first().map(String::as_str) == Some("bridge") {
        return bridge(&args[1..]);
    }
    // Decision 016, 3: the staged program installs itself. Its own path too, taken before
    // the secret variables are looked at: it reads no secret, no inbox and no standard
    // input, and opens no network connection.
    if args.first().map(String::as_str) == Some("self-install") {
        return self_install(&args[1..]);
    }
    // For every other command, first: the secret variables leave the environment, so
    // that nothing this process starts (the terminal's stty included) inherits them.
    let secrets_given = cli::secrets_given();
    let secrets = EnvOrTerminal::from_environment();
    // Decision 016: the installer's last step. It says how to open the inbox, and goes on to
    // setup only for a person at this terminal who has no inbox yet.
    let from_installer = args.first().map(String::as_str) == Some("first-start");
    let args = if from_installer {
        match first_start(&args[1..], secrets_given) {
            Ok(true) => vec!["setup".to_owned()],
            Ok(false) => return ExitCode::SUCCESS,
            Err(Failure(why, exit, _)) => {
                let _ = std::io::Write::write_all(
                    &mut std::io::stderr(),
                    format!("agent-inbox: {why}\n").as_bytes(),
                );
                return ExitCode::from(exit as u8);
            }
        }
    } else {
        args
    };
    // Decision 015, 1: the program alone opens the inbox in the default folder, or, with no
    // inbox there yet, starts setup. Usage stays under --help.
    let args = if args.is_empty() {
        match bare_invocation() {
            Ok(args) => args,
            Err(Failure(why, exit, _)) => {
                let _ = std::io::Write::write_all(
                    &mut std::io::stderr(),
                    format!("agent-inbox: {why}\n").as_bytes(),
                );
                return ExitCode::from(exit as u8);
            }
        }
    } else {
        args
    };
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
    let outcome = runtime.block_on(command(&args, secrets, from_installer));
    // run's own teardown (owner loop, store, endpoint) is complete here. Reads still
    // waiting on an idle terminal or an open standard input are not waited for: they
    // would otherwise hold the program open after a clean stop (#71).
    runtime.shutdown_background();
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        // A `Failure` never carries reply, fact or question text, or a secret. Its class
        // is the exit code (cli::Exit); with --json it is also printed as one JSON object.
        // Its error code (cli::ERROR_CODES) is printed with it: in brackets (cli::refusal_text),
        // unless it is `other`, and as `code` in the JSON object.
        Err(Failure(message, exit, code)) => {
            let line = if cli::requested_mode(&args).json {
                serde_json::json!({ "error": message, "exit": exit as u8, "code": code })
                    .to_string()
            } else {
                cli::refusal_text(&message, code)
            };
            // The line is assembled first, then written with one write_all call: standard
            // error is unbuffered, and eprintln! writes each piece of its format on its
            // own. write_all does not promise one underlying write; a reader still reads
            // until the program's output ends.
            let _ =
                std::io::Write::write_all(&mut std::io::stderr(), format!("{line}\n").as_bytes());
            ExitCode::from(exit as u8)
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn bridge(args: &[String]) -> ExitCode {
    let (socket, owner_uid) = match cli::parse_bridge(args) {
        Ok(parsed) => parsed,
        Err(Failure(message, ..)) => {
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

/// `agent-inbox self-install --to <dir>`: nothing on standard output on success; a refusal
/// is one line on standard error with its code in brackets, and exit code 1.
fn self_install(args: &[String]) -> ExitCode {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let outcome = agent_inbox::selfinstall::run(args).map_err(|r| (r.message, r.code));
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let outcome: Result<(), (String, &str)> = {
        let _ = args;
        Err((
            "self-install runs on Linux and macOS only; nothing was installed".to_owned(),
            "platform-unsupported",
        ))
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err((message, code)) => {
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                format!("agent-inbox: self-install: {message} [{code}]\n").as_bytes(),
            );
            ExitCode::from(cli::Exit::Refused as u8)
        }
    }
}

/// `agent-inbox first-start` (Decision 016): the installer's last lines, on standard output.
/// True: setup follows, at once and in this process.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn first_start(rest: &[String], secrets_given: bool) -> Result<bool, Failure> {
    use std::io::Write;
    if !rest.is_empty() {
        return Err(Failure::refused("first-start takes nothing"));
    }
    let start = cli::first_start(
        cli::whole_foreground_terminal(),
        secrets_given,
        cli::default_inbox_dir().as_deref(),
    );
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| cli::shell_word(&p))
        .unwrap_or_else(|| "(the installed program, by its full path)".to_owned());
    let mut out = std::io::stdout();
    out.write_all(cli::first_start_lines(start, &program).as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| {
            Failure::refused(format!("the last lines could not be shown ({})", e.kind()))
        })?;
    Ok(start == cli::FirstStart::Setup)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn first_start(_: &[String], _: bool) -> Result<bool, Failure> {
    Err(Failure::refused("first-start runs on Linux and macOS only"))
}

/// The invite or acceptance a pairing command was given: the named file, or standard
/// input. Neither is a secret. It is read before any secret is asked for, so on a
/// terminal it is asked for by name: without that, an owner waiting for the passphrase
/// prompt would type the passphrase here, with echo on.
fn pairing_input(
    kind: Kind,
    file: Option<&std::path::Path>,
    cwd: &std::path::Path,
    command: &str,
    mode: cli::Mode,
) -> Result<Vec<u8>, Failure> {
    use std::io::IsTerminal;
    let what = kind.word();
    if let Some(file) = file {
        let name = file
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| file.to_owned());
        let example = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads").join(&name))
            .unwrap_or_else(|| cwd.join(&name));
        return cli::read_pairing_file(kind, file, cwd, command, &example);
    }
    if std::io::stdin().is_terminal() {
        // A script's input comes from a pipe or a file. On a terminal, the cue below is
        // what keeps a person from typing a secret here; with --json or
        // --non-interactive there is no cue, so a terminal is refused before anything is
        // read from it.
        if mode.json || mode.non_interactive {
            return Err(Failure::refused(format!(
                "with --json or --non-interactive, give the {what} on standard input from a pipe or a file, not a terminal"
            )));
        }
        eprintln!("Paste the {what}, then press Enter:");
        let line = cli::read_pairing_line(&mut std::io::stdin().lock(), what)?;
        if line.len() > pairfile::MAX_PAIRING_FILE {
            return Err(Failure::refused(format!(
                "that is not an {what}: it is too long"
            )));
        }
        return Ok(line.into_bytes());
    }
    pairfile::read_bounded(std::io::stdin().lock())
        .map_err(|why| Failure::refused(format!("that is not an {what}: {why}")))
}

/// What the program alone does (Decision 015, 1): `run` on the inbox in the default folder
/// when a finished one is there, `setup` when nothing is there, or only what a setup that
/// stopped before it made any key left (`cli::open_to_setup`), and otherwise a refusal
/// that says what to do, before any question is asked or the relay is contacted. Without a
/// home folder, the usage as before.
fn bare_invocation() -> Result<Vec<String>, Failure> {
    let Some(dir) = cli::default_inbox_dir() else {
        return Ok(Vec::new());
    };
    let shown = cli::inert_path(&dir);
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| cli::shell_word(&p))
        .unwrap_or_else(|| "agent-inbox".to_owned());
    let unfinished = || {
        Failure::refused(format!(
            "there is something at {shown}, but not a finished inbox. To finish it or start again, run: {program} setup"
        ))
    };
    // Nothing there, or only what a setup that stopped left: there is no inbox to open.
    if cli::open_to_setup(&dir) {
        eprintln!("You have no inbox yet. Let's make one.");
        return Ok(vec!["setup".into()]);
    }
    match std::fs::symlink_metadata(&dir) {
        Err(e) => {
            return Err(Failure::refused(format!(
                "{shown} could not be checked ({}): nothing was done",
                e.kind()
            )))
        }
        Ok(found) if !found.is_dir() => return Err(unfinished()),
        Ok(_) => {}
    }
    match std::fs::symlink_metadata(dir.join("config.json")) {
        Ok(config) if config.is_file() => {}
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(Failure::refused(format!(
                "{shown} could not be checked ({}): nothing was done",
                e.kind()
            )))
        }
        _ => return Err(unfinished()),
    }
    // The path as it is, never a lossy copy of it.
    let Some(dir) = dir.to_str() else {
        return Err(Failure::refused(format!(
            "the path of {shown} cannot be used here: open it with {program} --dir <folder>"
        )));
    };
    Ok(vec!["--dir".into(), dir.to_owned(), "run".into()])
}

/// The inbox's session in this terminal (`run`): what `setup` ends with, what the program
/// alone opens, and `run` itself (Decision 015, 1).
async fn run_session(
    dir: &std::path::Path,
    mode: cli::Mode,
    agent_endpoint: Option<&std::path::Path>,
    agent: bool,
    from_setup: bool,
    fresh: bool,
    secrets: &mut impl cli::Secrets,
) -> Result<(), Failure> {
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
    let first_stop = cli::FirstStop::heard_by(first_heard);
    let stop = stop_on_signal(first_stop.clone())
        .map_err(|e| Failure::refused(format!("signals cannot be handled ({})", e.kind())))?;
    // --agent: the endpoint in the inbox folder itself, by its resolved path, which
    // is the path connect prints for the bridge.
    let in_inbox = if agent {
        let inbox = std::fs::canonicalize(dir).map_err(|e| {
            Failure::refused(format!(
                "the inbox folder cannot be resolved ({})",
                e.kind()
            ))
        })?;
        Some(inbox.join(cli::AGENT_DIR))
    } else {
        None
    };
    let endpoint = in_inbox.as_deref().or(agent_endpoint);
    let terminal = if mode.non_interactive {
        None
    } else {
        owner_terminal()
    };
    if fresh && terminal.is_none() {
        return Err(Failure::refused(cli::made_not_opened(dir)));
    }
    let paste_terminal = terminal.as_ref().map(|(_, tty)| {
        use std::os::fd::AsRawFd;
        tty.0.as_raw_fd()
    });
    let extras = cli::RunExtras {
        from_setup,
        fresh,
        paste_terminal,
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        new_link: paste_terminal.map(|_| cli::new_link_from_terminal(dir)),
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
            let mut said = output.clone();
            cli::run_on_own_terminal_and_finish(
                dir, secrets, input, output, endpoint, extras, first_stop,
            )
            .await?;
            // On the owner's terminal only, once run has stopped: never on
            // standard output, with or without a terminal.
            let _ = std::io::Write::write_all(&mut said, b"agent-inbox stopped.\n");
            let closing = cli::closing_lines(dir).join("\n") + "\n";
            let _ = std::io::Write::write_all(&mut said, closing.as_bytes());
        }
        // Without one, with --json: standard output carries JSON only, so run's
        // own notices are not printed anywhere (nothing can be shown for a decision
        // then, and no owner text goes to standard error).
        None if mode.json => {
            let never = tokio::io::BufReader::new(NoInput);
            cli::run_program(dir, secrets, never, std::io::sink(), endpoint, extras).await?
        }
        // Without one, as text: run's notices go to standard output, through the
        // same bounded buffer as the machine answers, and never wait for it.
        None => {
            let never = tokio::io::BufReader::new(NoInput);
            let output = HeadlessOut::new();
            cli::run_program(dir, secrets, never, output, endpoint, extras).await?
        }
    }
    Ok(())
}

/// A block pasted at the terminal (`--text`, Decision 011, A): the whole paste read and
/// checked, then any input still waiting discarded, so that nothing pasted can answer the
/// code's question that follows.
fn pasted_block(kind: Kind) -> Result<(cli::PasteTerminal, Vec<u8>), Failure> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        return Err(Failure::refused(
            "--text is for a block pasted at a terminal; a script gives the file, or its bytes on standard input",
        ));
    }
    let header = match kind {
        Kind::Invite => "AIP1-INVITE",
        Kind::Acceptance => "AIP1-ACCEPTANCE",
    };
    // The terminal is held in its paste-marking mode from now until the code's answer.
    // The controlling terminal, read and written through one descriptor; standard input
    // must be that same terminal.
    let mut terminal = cli::PasteTerminal::open(Some(0))?;
    if !terminal.say(&format!(
        "Paste the {} block, from the line {header} to the line AIP1-END:\n",
        kind.word()
    )) {
        return Err(Failure::refused(
            "the terminal could not be written to; nothing was done",
        ));
    }
    let bytes = terminal.block(kind)?;
    Ok((terminal, bytes))
}

async fn command(
    args: &[String],
    secrets: EnvOrTerminal,
    from_installer: bool,
) -> Result<(), Failure> {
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
            existing_account,
            relay_ca,
            relay_ca_sha256,
        } => {
            // Said once, before anything is asked or sent (Decision 009, 2b). With --json
            // the caller chose the flag from the help text, which says the same.
            if existing_account && !mode.json {
                eprintln!("{}", cli::EXISTING_ACCOUNT_NOTICE);
            }
            let config = match relay_ca {
                None if existing_account => {
                    let relay = cli::system_relay(&relay)?;
                    cli::init_existing_account(&dir, &relay, &user, &mut secrets, false).await?
                }
                None => cli::init(&dir, &relay, &user, &device, &mut secrets).await?,
                Some(file) => {
                    // The address first: a CA with plain HTTP is refused before the CA is read.
                    let origin = agent_inbox::relay::Origin::parse(&relay).map_err(|why| {
                        Failure::refused(format!("the relay address is not accepted: {why}"))
                    })?;
                    let trust = cli::confirmed_ca(
                        &file,
                        relay_ca_sha256.as_deref(),
                        mode,
                        &mut cli::ask_on_terminal,
                    )?;
                    let relay =
                        agent_inbox::relay::Relay::new(origin, trust).map_err(Failure::refused)?;
                    if existing_account {
                        cli::init_existing_account(&dir, &relay, &user, &mut secrets, false).await?
                    } else {
                        cli::init_relay(&dir, &relay, &user, &device, &mut secrets).await?
                    }
                }
            };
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
        Invocation::RelayCaReplace {
            file,
            relay_ca_sha256,
        } => {
            let trust = cli::confirmed_ca(
                &file,
                relay_ca_sha256.as_deref(),
                mode,
                &mut cli::ask_on_terminal,
            )?;
            let sha256 = cli::replace_relay_ca(&dir, trust, &mut secrets).await?;
            if mode.json {
                json(serde_json::json!({ "relayCaSha256": sha256 }));
            } else {
                println!("relay-ca: replaced; this inbox now trusts the CA with SHA-256 {sha256}");
            }
        }
        Invocation::PairInvite { minutes, out, text } => {
            let cwd = std::env::current_dir()?;
            // The file's place is taken before anything is asked or opened: a
            // destination that cannot be written stops the command before an invite is
            // issued. If issuing fails, the empty file is removed again.
            let target = out.as_ref().map(|out| cli::absolute(out, &cwd));
            let reserved = target
                .as_deref()
                .map(cli::ReservedFile::reserve)
                .transpose()?;
            let invite = match cli::pair_invite(&dir, minutes, &mut secrets).await {
                Ok(invite) => invite,
                Err(Failure(why, exit, code)) => {
                    let left = reserved.as_ref().map(cli::ReservedFile::left_behind);
                    return Err(Failure(
                        left.map_or(why.clone(), |left| format!("{why}; {left}")),
                        exit,
                        code,
                    ));
                }
            };
            let bytes = pairfile::to_file(&invite);
            let code = pairfile::code(Kind::Invite, &bytes);
            if let Some(reserved) = reserved {
                let path = cli::inert_path(reserved.path());
                reserved.fill(&bytes).map_err(|why| {
                    Failure::refused(format!(
                        "an invite was issued, but {path} is not it: {why}. Without its file it cannot be used, and it expires by itself: run pair invite again"
                    ))
                })?;
            }
            if mode.json {
                // `text` is exactly what the code is taken over: pass it on as it is.
                let result = serde_json::json!({
                    "invite": invite,
                    "text": String::from_utf8_lossy(pairfile::significant(&bytes)),
                    "code": code.to_string(),
                    "file": target,
                });
                json(result);
            } else if let Some(target) = &target {
                println!(
                    "pair: invite written to {} (valid for {minutes} minutes)",
                    cli::inert_path(target)
                );
                println!(
                    "Send that file to the other person. Then call them and read them this code:"
                );
                println!("  {code}");
            } else if text {
                print!(
                    "{}",
                    pairtext::encode(Kind::Invite, pairfile::significant(&bytes))
                );
                eprintln!(
                    "Paste the block above, from AIP1-INVITE to AIP1-END, into your chat with the other person (valid for {minutes} minutes). Then call them and read them this code, not in the chat:"
                );
                eprintln!("  {code}");
            } else {
                println!("{}", String::from_utf8_lossy(pairfile::significant(&bytes)));
                eprintln!("The code of this invite, to read to the other person on a call: {code}");
            }
        }
        Invocation::PairAccept {
            input,
            out,
            check,
            text,
        } => {
            let cwd = std::env::current_dir()?;
            let (mut pasted, bytes) = if text {
                let (terminal, bytes) = pasted_block(Kind::Invite)?;
                (Some(terminal), bytes)
            } else {
                let bytes =
                    pairing_input(Kind::Invite, input.as_deref(), &cwd, "pair accept", mode)?;
                (None, bytes)
            };
            let invite = pairfile::parse_invite(&bytes)
                .ok_or_else(|| Failure::refused("that is not an invite"))?;
            // A pasted block's code is answered by typing only, on the terminal still in
            // its paste-marking mode (Decision 011, A); then the terminal is put back.
            let basis = match pasted.as_mut() {
                Some(terminal) => {
                    let check = check.after_paste();
                    cli::check_pairing(Kind::Invite, &bytes, check, mode, &mut |q| terminal.ask(q))
                }
                None => {
                    cli::check_pairing(Kind::Invite, &bytes, check, mode, &mut cli::ask_on_terminal)
                }
            };
            drop(pasted);
            let basis = basis?;
            // A file given in, a file out: by default acceptance.aip next to where the
            // command is run. Its place is taken now, after the comparison and before
            // anything changes state: a destination that cannot be written stops the
            // command before a pin is stored or a room is made. If accepting fails, the
            // empty file is removed again.
            let target = out
                .or_else(|| input.as_ref().map(|_| PathBuf::from("acceptance.aip")))
                .map(|out| cli::absolute(&out, &cwd));
            let reserved = target
                .as_deref()
                .map(cli::ReservedFile::reserve)
                .transpose()?;
            let (pairing, acceptance) = match cli::pair_accept(&dir, &invite, &mut secrets).await {
                Ok(accepted) => accepted,
                Err(Failure(why, exit, code)) => {
                    let left = reserved.as_ref().map(cli::ReservedFile::left_behind);
                    return Err(Failure(
                        left.map_or(why.clone(), |left| format!("{why}; {left}")),
                        exit,
                        code,
                    ));
                }
            };
            let file = pairfile::to_file(&acceptance);
            let code = pairfile::code(Kind::Acceptance, &file);
            if let Some(reserved) = reserved {
                let path = cli::inert_path(reserved.path());
                reserved.fill(&file).map_err(|why| {
                    Failure::refused(format!(
                        "{pairing} was made, but {path} is not its acceptance: {why}. Without it the inviter cannot confirm: in run, revoke {pairing}, then pair again"
                    ))
                })?;
            }
            if mode.json {
                let result = serde_json::json!({
                    "pairing": pairing.to_string(),
                    "acceptance": acceptance,
                    "text": String::from_utf8_lossy(pairfile::significant(&file)),
                    "code": code.to_string(),
                    "basis": basis.word(),
                    "file": target,
                });
                json(result);
            } else {
                let mut lines = vec![format!(
                    "pair: accepted the invite of {} as {pairing} {}",
                    cli::inert_text(&invite.inviter.user_id),
                    basis.said()
                )];
                match &target {
                    Some(target) => {
                        lines.push(format!(
                            "pair: acceptance written to {}",
                            cli::inert_path(target)
                        ));
                        lines.push("Send that file to the person who sent the invite. Then read them this code:".into());
                    }
                    None if text => {
                        print!(
                            "{}",
                            pairtext::encode(Kind::Acceptance, pairfile::significant(&file))
                        );
                        lines.push("Paste the block above, from AIP1-ACCEPTANCE to AIP1-END, into your chat with the person who sent the invite. Then read them this code on a call, not in the chat:".into());
                    }
                    None => {
                        println!("{}", String::from_utf8_lossy(pairfile::significant(&file)));
                        lines.push("Give the acceptance above to the person who sent the invite. Then read them this code:".into());
                    }
                }
                lines.push(format!("  {code}"));
                lines.extend(cli::run_next(&cli::printed_folder(&dir, &cwd)));
                let to_stdout = target.is_some();
                for line in lines {
                    if to_stdout {
                        println!("{line}");
                    } else {
                        eprintln!("{line}");
                    }
                }
            }
        }
        Invocation::PairConfirm { input, check, text } => {
            let cwd = std::env::current_dir()?;
            let (mut pasted, bytes) = if text {
                let (terminal, bytes) = pasted_block(Kind::Acceptance)?;
                (Some(terminal), bytes)
            } else {
                let bytes = pairing_input(
                    Kind::Acceptance,
                    input.as_deref(),
                    &cwd,
                    "pair confirm",
                    mode,
                )?;
                (None, bytes)
            };
            let acceptance = pairfile::parse_acceptance(&bytes)
                .ok_or_else(|| Failure::refused("that is not an acceptance"))?;
            let basis = match pasted.as_mut() {
                Some(terminal) => {
                    let check = check.after_paste();
                    cli::check_pairing(Kind::Acceptance, &bytes, check, mode, &mut |q| {
                        terminal.ask(q)
                    })
                }
                None => cli::check_pairing(
                    Kind::Acceptance,
                    &bytes,
                    check,
                    mode,
                    &mut cli::ask_on_terminal,
                ),
            };
            drop(pasted);
            let basis = basis?;
            let pairing = cli::pair_confirm(&dir, &acceptance, &mut secrets).await?;
            if mode.json {
                json(serde_json::json!({ "pairing": pairing.to_string(), "basis": basis.word() }));
            } else {
                println!(
                    "pair: paired with {} as {pairing} {}",
                    cli::inert_text(&acceptance.invitee.user_id),
                    basis.said()
                );
                for line in cli::run_next(&cli::printed_folder(&dir, &cwd)) {
                    println!("{line}");
                }
            }
        }
        Invocation::Setup => {
            let cwd = std::env::current_dir()?;
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let mut answers = cli::setup_questions(
                &mut cli::TerminalSetup {
                    fresh: from_installer,
                },
                &mut cli::LiveChecks,
                &cwd,
                home.as_deref(),
            )
            .await?;
            let dir = answers.dir.clone();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Some(joining) = answers.joining.take() {
                // Whole on the disk first; the relay hears of it when the inbox opens, now.
                let user_id = answers.user.clone();
                cli::init_from_link(&dir, &user_id, joining, &mut answers).await?;
                eprintln!("{}\n{}", cli::CREATING_LINE, cli::KEYS_HERE_LINE);
                let mut secrets = answers.into_session_secrets();
                return run_session(&dir, mode, None, false, true, from_installer, &mut secrets)
                    .await;
            }
            let (relay, user) = (answers.relay.clone(), answers.user.clone());
            if let Some(account) = answers.existing_account.clone() {
                // The account exists (Decision 009, 2b): nothing is registered, the login
                // is for exactly the ID the person gave, and a refusal says itself what
                // became of the device it logged in.
                eprintln!("{}\n{}", cli::LOGGING_IN_LINE, cli::KEYS_HERE_LINE);
                let relay = cli::system_relay(&relay)?;
                cli::init_existing_account(&dir, &relay, &account, &mut answers, true).await?;
            } else {
                eprintln!("{}\n{}", cli::CREATING_LINE, cli::KEYS_HERE_LINE);
                cli::init_fresh(&dir, &relay, &user, "AGENTINBOX", &mut answers)
                    .await
                    .map_err(|Failure(why, exit, code)| {
                        // Made, but its password not kept, or no relay invitation for a
                        // relay that needs one (nothing was registered): that refusal says
                        // itself what to do.
                        if code == "stored-password-unusable"
                            || why == cli::setup_needs_invitation()
                        {
                            return Failure(why, exit, code);
                        }
                        Failure(cli::setup_stopped(&why, code), exit, code)
                    })?;
                // Decision 015, 1: its relay password was made here and is kept in the
                // inbox, under the passphrase.
                eprintln!("{}", cli::ONE_SECRET_LINE);
            }
            // Decision 015, 1: setup ends by opening the inbox here, with the secrets it
            // already has; nothing is asked again. The session says the inbox is ready.
            // The answers' secrets move into a provider that gives each once; the answers
            // themselves are gone before the session starts (Decision 015, 2).
            let mut secrets = answers.into_session_secrets();
            // Started by the installer: what was typed or pasted while the inbox was being
            // made and opened is no command to it.
            run_session(&dir, mode, None, false, true, from_installer, &mut secrets).await?;
        }
        // Decision 007: at the owner's terminal only; the listings read only.
        Invocation::RuleAdd => {
            agent_inbox::guided::require_terminal("rule add")?;
            agent_inbox::guided::rule_add(
                &dir,
                &mut cli::TerminalSetup { fresh: false },
                &agent_inbox::guided::state_pairings,
            )?;
        }
        Invocation::FactAdd => {
            agent_inbox::guided::require_terminal("fact add")?;
            agent_inbox::guided::fact_add(
                &dir,
                &mut cli::TerminalSetup { fresh: false },
                &agent_inbox::guided::state_pairings,
            )?;
        }
        Invocation::RuleRemove(n) => {
            agent_inbox::guided::require_terminal("rule remove")?;
            agent_inbox::guided::rule_remove(
                &dir,
                &n,
                &mut cli::TerminalSetup { fresh: false },
                &agent_inbox::guided::state_pairings,
            )?;
        }
        Invocation::FactRemove(n) => {
            agent_inbox::guided::require_terminal("fact remove")?;
            agent_inbox::guided::fact_remove(&dir, &n, &mut cli::TerminalSetup { fresh: false })?;
        }
        Invocation::Rules => {
            agent_inbox::guided::require_terminal_output("rules")?;
            for line in agent_inbox::guided::list_rules(&dir, &agent_inbox::guided::state_pairings)?
            {
                println!("{line}");
            }
        }
        Invocation::Facts => {
            agent_inbox::guided::require_terminal_output("facts")?;
            for line in agent_inbox::guided::list_facts(&dir)? {
                println!("{line}");
            }
        }
        Invocation::TemplateAdd => {
            agent_inbox::guided::require_terminal("template add")?;
            agent_inbox::guided::template_add(&dir, &mut cli::TerminalSetup { fresh: false })?;
        }
        Invocation::TemplateRemove(n) => {
            agent_inbox::guided::require_terminal("template remove")?;
            agent_inbox::guided::template_remove(
                &dir,
                &n,
                &mut cli::TerminalSetup { fresh: false },
            )?;
        }
        Invocation::Templates => {
            agent_inbox::guided::require_terminal_output("templates")?;
            for line in agent_inbox::guided::list_templates(&dir)? {
                println!("{line}");
            }
        }
        Invocation::Status => {
            let cwd = std::env::current_dir()?;
            let inbox = cli::printed_folder(&dir, &cwd);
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
        Invocation::Connect { harness, user_wide } => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let program = std::env::current_exe()?;
                // SAFETY: getuid cannot fail and has no preconditions.
                let me = unsafe { libc::getuid() };
                let (lines, answered) = cli::connect(&dir, &harness, user_wide, &program, me)?;
                for line in lines {
                    println!("{line}");
                }
                if !answered {
                    return Err(Failure::refused(
                        "the agent endpoint did not answer: start run --agent, then connect again",
                    )
                    .code("endpoint-not-answering"));
                }
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                let _ = (harness, user_wide);
                return Err(Failure::refused("connect exists on Linux and macOS only"));
            }
        }
        Invocation::Run {
            agent_endpoint,
            agent,
        } => {
            run_session(
                &dir,
                mode,
                agent_endpoint.as_deref(),
                agent,
                false,
                false,
                &mut secrets,
            )
            .await?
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
    // One byte at a time: the reader never takes input past the line it returns, so what
    // follows a typed `accept` or `confirm` is still on the terminal for the pasted
    // block's own reader (Decision 011 A). Typing is slow; a paste is read directly.
    Some((
        tokio::io::BufReader::with_capacity(1, reader),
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

/// How long after a hangup the program may still run. Nobody can press anything there any more:
/// if a disk or the relay holds it up, it is ended by force, and what it had not finished by
/// then may be lost.
const AFTER_A_HANGUP: std::time::Duration = std::time::Duration::from_secs(30);

/// What stops `run` from outside.
const STOPS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Where [`heard`] writes: one end of a pair that keeps each message whole and never waits. It
/// is set before the handler is, and never closed.
static TELLS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// The first signal that was heard, as [`heard_now`] gives it; 0 before.
static FIRST_HEARD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The clock that `Instant` reads here.
#[cfg(target_os = "macos")]
const CLOCK: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
#[cfg(not(target_os = "macos"))]
const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;

/// The clock's nanoseconds, if it can be read. Calls nothing but `clock_gettime`.
fn clock_now() -> Option<u64> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: an out-pointer to a live local.
    if unsafe { libc::clock_gettime(CLOCK, &mut now) } != 0 {
        return None;
    }
    let seconds = u64::try_from(now.tv_sec).ok()?;
    let nanos = u64::try_from(now.tv_nsec).ok()?;
    seconds.checked_mul(1_000_000_000)?.checked_add(nanos)
}

/// A signal and when it came, in one number: the nanoseconds, with the signal in place of the
/// last eight bits. That puts it up to 255 ns early, never late.
fn heard_now(signal: libc::c_int) -> Option<u64> {
    Some((clock_now()? & !0xff) | u64::from(signal as u8))
}

fn signal_of(heard: u64) -> libc::c_int {
    (heard & 0x7f) as libc::c_int
}

/// Set in what [`heard`] hands on of the signal that is in [`FIRST_HEARD`]. No signal's number
/// has this bit.
const IS_THE_FIRST: u64 = 0x80;

/// What to act on now that this was handed on, in this order. Two threads may each have a
/// signal, and hand theirs on in either order: the `first` comes before any other all the same,
/// and once.
fn in_order(first: u64, had_first: &mut bool, handed_on: u64) -> [Option<u64>; 2] {
    let first = (!std::mem::replace(had_first, true)).then_some(first);
    let other = (handed_on & IS_THE_FIRST == 0).then_some(handed_on);
    [first, other]
}

/// When it came, for this program's clock, or earlier, never later, however long whoever asks
/// was held up: `now` is read before the clock that says how long ago it was.
fn came(heard: u64) -> Option<std::time::Instant> {
    let now = std::time::Instant::now();
    let ago = clock_now()?.checked_sub(heard & !0xff)?;
    now.checked_sub(std::time::Duration::from_nanos(ago))
}

fn stopped_by(signal: libc::c_int) -> cli::StoppedBy {
    match signal {
        libc::SIGHUP => cli::StoppedBy::Hangup,
        libc::SIGINT => cli::StoppedBy::Interrupt,
        _ => cli::StoppedBy::Terminate,
    }
}

/// When it came, as what stopped the program. If the time can't be told, no time is given: the
/// program ends.
fn stop_of(heard: u64) -> cli::Stopped {
    let signal = signal_of(heard);
    let Some(came) = came(heard) else {
        std::process::exit(128 + signal);
    };
    (came, stopped_by(signal))
}

/// The first signal, always with the same time, also while the thread that reads them is held up.
fn first_heard() -> Option<cli::Stopped> {
    static FIRST: std::sync::OnceLock<cli::Stopped> = std::sync::OnceLock::new();
    match FIRST_HEARD.load(std::sync::atomic::Ordering::SeqCst) {
        0 => None,
        heard => Some(*FIRST.get_or_init(|| stop_of(heard))),
    }
}

/// This thread's `errno`.
fn errno() -> *mut libc::c_int {
    // SAFETY: they only give the address, which is valid as long as the thread is.
    #[cfg(target_os = "macos")]
    return unsafe { libc::__error() };
    #[cfg(not(target_os = "macos"))]
    return unsafe { libc::__errno_location() };
}

/// The handler of the signals of [`stop_on_signal`]. It may interrupt anything, so it only calls
/// what a signal handler may, never waits, and leaves `errno` as it was. Before run's owner loop
/// has started, or if the signal can't be handed on, the program ends here.
extern "C" fn heard(signal: libc::c_int) {
    use std::sync::atomic::Ordering::SeqCst;
    let errno = errno();
    // SAFETY: this thread's own `errno`.
    let before = unsafe { *errno };
    let handed_on = cli::OWNER_LOOP_STARTED.load(SeqCst)
        && heard_now(signal).is_some_and(|heard| {
            let first = FIRST_HEARD.compare_exchange(0, heard, SeqCst, SeqCst);
            let bytes = (heard | first.map_or(0, |_| IS_THE_FIRST)).to_ne_bytes();
            // SAFETY: the bytes of a live local, and their number.
            let taken = unsafe { libc::write(TELLS.load(SeqCst), bytes.as_ptr().cast(), 8) };
            taken == 8
        });
    if !handed_on {
        // SAFETY: ends the program without running anything of it.
        unsafe { libc::_exit(128 + signal) };
    }
    // SAFETY: as above.
    unsafe { *errno = before };
}

/// SIGINT, SIGTERM and SIGHUP (a closed window) are handled for the whole program, whichever
/// thread gets them: setup has started some before it opens the inbox. A thread of its own acts
/// on them. Before run's owner loop has started, a signal ends the program at once, as it always
/// did; after that, the first stops the loop, which still finishes what the owner said yes to,
/// and a second ends the program at once (see [`cli::FirstStop::signal`] for hangups). Started
/// with hangups ignored (`nohup`), it goes on ignoring them.
fn stop_on_signal(first: cli::FirstStop) -> std::io::Result<tokio::sync::oneshot::Receiver<()>> {
    use std::os::fd::IntoRawFd;
    let (tell, stop) = tokio::sync::oneshot::channel();
    let (signals, tells) = std::os::unix::net::UnixDatagram::pair()?;
    tells.set_nonblocking(true)?;
    TELLS.store(tells.into_raw_fd(), std::sync::atomic::Ordering::SeqCst);
    let (ready, is_ready) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut tell = Some(tell);
        let mut hung_up = false;
        let mut had_first = false;
        // Whoever started this program may have left them blocked: this thread takes them.
        // SAFETY: plain libc calls on a locally owned, initialised signal set.
        let unblocked = unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for signal in STOPS {
                libc::sigaddset(&mut set, signal);
            }
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut())
        };
        let _ = ready.send(unblocked);
        let mut bytes = [0; 8];
        loop {
            match signals.recv(&mut bytes) {
                Ok(8) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                // The next signal finds nobody here, and ends the program.
                _ => return,
            }
            let first_signal = FIRST_HEARD.load(std::sync::atomic::Ordering::SeqCst);
            let now = in_order(first_signal, &mut had_first, u64::from_ne_bytes(bytes));
            for (nth, heard) in now.into_iter().enumerate() {
                let Some(heard) = heard else { continue };
                let signal = signal_of(heard);
                let (came, by) = match first_heard() {
                    Some(stop) if nth == 0 => stop,
                    _ => stop_of(heard),
                };
                if by == cli::StoppedBy::Hangup && !std::mem::replace(&mut hung_up, true) {
                    std::thread::spawn(move || {
                        std::thread::sleep(AFTER_A_HANGUP.saturating_sub(came.elapsed()));
                        std::process::exit(128 + signal);
                    });
                }
                match (first.signal(by, came), tell.take()) {
                    (cli::AtSignal::Stop, Some(tell)) => {
                        let _ = tell.send(());
                    }
                    (cli::AtSignal::Nothing, kept) => tell = kept,
                    _ => std::process::exit(128 + signal),
                }
            }
        }
    });
    // `pthread_sigmask` gives its error itself.
    match is_ready.recv() {
        Ok(0) => {}
        Ok(error) => return Err(std::io::Error::from_raw_os_error(error)),
        Err(_) => return Err(std::io::ErrorKind::Other.into()),
    }
    for signal in STOPS {
        // SAFETY: plain libc calls on locally owned, initialised values; `heard` does only what a
        // signal handler may.
        let set = unsafe {
            let mut now: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut now) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if signal == libc::SIGHUP && now.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut ours: libc::sigaction = std::mem::zeroed();
            ours.sa_sigaction = heard as extern "C" fn(libc::c_int) as libc::sighandler_t;
            ours.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut ours.sa_mask);
            libc::sigaction(signal, &ours, std::ptr::null_mut())
        };
        if set != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(stop)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::IntoRawFd;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};

    /// Runs one case of [`in_a_program_of_its_own`] and gives how that program ended.
    fn ended(case: &str) -> Option<i32> {
        let this = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(this);
        child.args(["--exact", "tests::in_a_program_of_its_own", "--nocapture"]);
        child.env("AGENT_INBOX_TEST_SIGNAL", case);
        let out = child.output().unwrap();
        out.status.code()
    }

    /// Not a test by itself: what [`ended`] runs, since a signal and its handler are the whole
    /// program's. 7 at the end says that the program was not ended by the signal.
    #[test]
    fn in_a_program_of_its_own() {
        let Ok(case) = std::env::var("AGENT_INBOX_TEST_SIGNAL") else {
            return;
        };
        let raise = |signal| {
            // SAFETY: a signal to this thread, handled before this returns.
            unsafe { libc::raise(signal) };
        };
        // Nobody reads: the reader is held up for as long as this runs.
        let (_held, tells) = std::os::unix::net::UnixDatagram::pair().unwrap();
        tells.set_nonblocking(true).unwrap();
        let first = cli::FirstStop::heard_by(first_heard);
        let stop = stop_on_signal(first.clone()).unwrap();
        if ![
            "read",
            "the first is held, then TERM",
            "the first is held, then HUP",
        ]
        .contains(&&*case)
        {
            TELLS.store(tells.into_raw_fd(), SeqCst);
        }
        if case == "before the loop" {
            raise(libc::SIGTERM);
            // The reader would only now get to it.
        }
        cli::OWNER_LOOP_STARTED.store(true, SeqCst);
        match case.as_str() {
            "nobody reads" => (0..1_000_000).for_each(|_| raise(libc::SIGTERM)),
            "nowhere to write" => {
                TELLS.store(-1, SeqCst);
                raise(libc::SIGINT);
            }
            "held" => {
                let before = Instant::now();
                // SAFETY: this thread's own `errno`.
                unsafe { *errno() = libc::EXDEV };
                heard(libc::SIGHUP);
                // SAFETY: as above.
                assert_eq!(unsafe { *errno() }, libc::EXDEV);
                let after = Instant::now();
                std::thread::sleep(Duration::from_millis(300));
                let (came, by) = first_heard().unwrap();
                assert_eq!(by, cli::StoppedBy::Hangup);
                assert!(came <= after && came + Duration::from_millis(50) > before);
                assert_eq!(first_heard(), Some((came, by)));
            }
            // Another thread was first, and has yet to hand on its signal.
            "the first is held, then TERM" | "the first is held, then HUP" => {
                let ago = match case.as_str() {
                    "the first is held, then TERM" => 2,
                    _ => AFTER_A_HANGUP.as_secs() - 1,
                };
                let now = heard_now(libc::SIGHUP).unwrap();
                let first = (now - ago * 1_000_000_000) & !0xff | libc::SIGHUP as u64;
                FIRST_HEARD.store(first, SeqCst);
                raise(match ago {
                    2 => libc::SIGTERM,
                    _ => libc::SIGHUP,
                });
                std::thread::sleep(Duration::from_secs(15));
            }
            "read" => {
                raise(libc::SIGINT);
                stop.blocking_recv().unwrap();
                raise(libc::SIGINT);
                std::thread::sleep(Duration::from_secs(20));
            }
            _ => {}
        }
        std::process::exit(7);
    }

    /// Before the loop a signal ends the program where it is handled, also if the thread that
    /// reads them would get to it only after the loop's start. So does one that can't be handed
    /// on. Once the loop runs, the first is a stop, with the time it came, and the second ends it.
    #[test]
    fn a_signal_is_never_waited_for_nor_lost() {
        for (case, code) in [
            ("before the loop", 128 + libc::SIGTERM),
            ("nobody reads", 128 + libc::SIGTERM),
            ("nowhere to write", 128 + libc::SIGINT),
            ("held", 7),
            ("read", 128 + libc::SIGINT),
            ("the first is held, then TERM", 128 + libc::SIGTERM),
            ("the first is held, then HUP", 128 + libc::SIGHUP),
        ] {
            assert_eq!(ended(case), Some(code), "{case}");
        }
    }

    /// The first signal is acted on first and once, whoever hands on first, also if another has
    /// the very same time.
    #[test]
    fn the_first_signal_is_the_first_in_any_order() {
        use cli::AtSignal::{Exit, Nothing, Stop};
        let (hup, int, term) = (
            libc::SIGHUP as u64,
            libc::SIGINT as u64,
            libc::SIGTERM as u64,
        );
        let (early, late) = (1_u64 << 20, 1_u64 << 21);
        for (first, other, does) in [
            (early | hup, late | hup, [Stop, Nothing]),
            (early | hup, late | term, [Stop, Exit]),
            (early | int, late | int, [Stop, Exit]),
            (early | int, early | int, [Stop, Exit]),
            (early | hup, early | hup, [Stop, Nothing]),
        ] {
            let it = first | IS_THE_FIRST;
            for handed_on in [[it, other], [other, it]] {
                let mut had_first = false;
                let order = handed_on.map(|one| in_order(first, &mut had_first, one));
                let order: Vec<u64> = order.into_iter().flatten().flatten().collect();
                assert_eq!(order, [first, other]);
                let (stop, start) = (cli::FirstStop::default(), Instant::now());
                let did = order.iter().map(|one| {
                    let at = start + Duration::from_nanos(one & !0xff);
                    stop.signal(stopped_by(signal_of(*one)), at)
                });
                assert_eq!(did.collect::<Vec<_>>(), does);
            }
        }
    }

    /// A time that can't be told is not taken for a fresh one.
    #[test]
    fn a_signal_from_the_future_has_no_time() {
        assert!(came(clock_now().unwrap() + 60_000_000_000).is_none());
        let heard = heard_now(libc::SIGTERM).unwrap();
        assert_eq!(signal_of(heard), libc::SIGTERM);
        assert!(came(heard).unwrap() <= Instant::now());
    }
}
