//! The `agent-inbox` program. Everything it does is in `agent_inbox::cli`; this file
//! only connects that to the process: arguments, standard input and output, exit code.

use std::process::ExitCode;

use agent_inbox::cli::{self, EnvOrTerminal, Failure, Invocation};

fn main() -> ExitCode {
    // First thing: the secret variables leave the environment, so that nothing this
    // process starts (the terminal's stty included) inherits them.
    let secrets = EnvOrTerminal::from_environment();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The bridge for an agent harness (docs/spec/v0.1/agent-requester.md, section 4) is
    // its own path, taken before anything of the owner's: it holds no secret (the ones
    // just taken out of the environment are dropped unread), opens no owner directory
    // or store, and starts no process.
    if args.first().map(String::as_str) == Some("bridge") {
        drop(secrets);
        return bridge(&args[1..]);
    }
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
        // A `Failure` never carries reply, fact or question text, or a secret.
        Err(Failure(message)) => {
            eprintln!("agent-inbox: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn bridge(args: &[String]) -> ExitCode {
    let (socket, owner_uid) = match cli::parse_bridge(args) {
        Ok(parsed) => parsed,
        Err(Failure(message)) => {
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
fn line_from_stdin(what: &str) -> Result<String, Failure> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        eprintln!("Paste the {what}, then press Enter:");
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line)
}

async fn command(args: &[String], mut secrets: EnvOrTerminal) -> Result<(), Failure> {
    let (dir, invocation) = cli::parse(args)?;
    match invocation {
        Invocation::Init {
            relay,
            user,
            device,
        } => {
            let config = cli::init(&dir, &relay, &user, &device, &mut secrets).await?;
            println!("Created the agent of {}.", config.user_id);
            println!("Its rules are in rules.json and its facts in facts.json, in that directory.");
        }
        Invocation::PairInvite { minutes } => {
            let invite = cli::pair_invite(&dir, minutes, &mut secrets).await?;
            println!("{}", serde_json::to_string(&invite)?);
        }
        Invocation::PairAccept => {
            let invite = serde_json::from_str(&line_from_stdin("invite")?)
                .map_err(|_| Failure("that is not an invite".into()))?;
            let (pairing, acceptance) = cli::pair_accept(&dir, &invite, &mut secrets).await?;
            eprintln!("Paired as {pairing}. Give this acceptance to the inviter:");
            println!("{}", serde_json::to_string(&acceptance)?);
        }
        Invocation::PairConfirm => {
            let acceptance = serde_json::from_str(&line_from_stdin("acceptance")?)
                .map_err(|_| Failure("that is not an acceptance".into()))?;
            let pairing = cli::pair_confirm(&dir, &acceptance, &mut secrets).await?;
            println!("Paired as {pairing}. The pairing becomes active when 'run' is started.");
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
