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
        println!("{}", cli::USAGE);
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
    match runtime.block_on(command(&args, secrets)) {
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

#[cfg(target_os = "linux")]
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

#[cfg(not(target_os = "linux"))]
fn bridge(_args: &[String]) -> ExitCode {
    eprintln!("agent-inbox bridge: available on Linux only");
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
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line)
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
        Invocation::Run { agent_endpoint } => {
            let input = tokio::io::BufReader::new(tokio::io::stdin());
            match agent_endpoint {
                Some(endpoint) => {
                    cli::run_with_agents(&dir, &mut secrets, input, Stdout, &endpoint).await?
                }
                None => cli::run(&dir, &mut secrets, input, Stdout).await?,
            }
        }
    }
    Ok(())
}

/// Standard output as a value that can be handed to two writers.
#[derive(Clone)]
struct Stdout;

impl std::io::Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        std::io::stdout().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}
