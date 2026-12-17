mod daemon;

use clap::{Parser, Subcommand};
use dux_protocol::{RunId, Start};
use std::process::ExitCode;
use uuid::Uuid;

const DEFAULT_WORKFLOW: &str = "reviewed";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Parser)]
#[command(version, about = "Follow the latest local workflow or manage a run")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Draft a Markdown handoff offline. Separate the goal and steps with semicolons.
    Start {
        task: String,
        #[arg(
            long,
            env = "DUX_WORKFLOW",
            default_value = DEFAULT_WORKFLOW,
            value_name = "solo|reviewed"
        )]
        workflow: String,
        /// Reuse this UUID to retry a submission safely.
        #[arg(long)]
        request_id: Option<Uuid>,
    },
    /// Follow one run in the terminal.
    Watch { id: i64 },
    /// Print a run's history and draft.
    Show { id: i64 },
    /// Release a handoff for export.
    Approve { id: i64 },
    /// Decline a handoff.
    Reject { id: i64 },
    /// Print the approved Markdown to stdout.
    Export { id: i64 },
    /// Run the local server in the foreground.
    Serve {
        #[arg(long, hide = true)]
        detached: bool,
    },
    /// Stop the local server. Unfinished runs resume on startup.
    Stop,
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dux: {error}");
            ExitCode::FAILURE
        }
    }
}

/// The workflow for tasks sent from the terminal UI, chosen as `start --workflow` chooses it.
fn chat_workflow() -> Result<String> {
    match std::env::var("DUX_WORKFLOW") {
        Ok(name) => Ok(name),
        Err(std::env::VarError::NotPresent) => Ok(DEFAULT_WORKFLOW.into()),
        Err(error) => Err(error.into()),
    }
}

fn run(command: Option<Command>) -> Result<()> {
    let home = dux_local::home()?;
    let connect = || daemon::connect(&home, true);
    let Some(command) = command else {
        dux_tui::watch(connect()?, home, None, chat_workflow()?)?;
        return Ok(());
    };
    let run = match command {
        Command::Serve { detached } => {
            if detached {
                #[cfg(unix)]
                rustix::process::setsid()?;
            }
            return dux_server::serve(&home);
        }
        Command::Start {
            task,
            workflow,
            request_id,
        } => {
            let run = connect()?.start(Start {
                request_id: request_id.unwrap_or_else(Uuid::new_v4),
                task,
                workflow,
            })?;
            println!(
                "Started #{} · {}\nWatch with dux watch {}",
                run.id, run.workflow, run.id
            );
            return Ok(());
        }
        Command::Watch { id } => {
            let client = connect()?;
            client.show(RunId(id))?;
            dux_tui::watch(client, home, Some(RunId(id)), chat_workflow()?)?;
            return Ok(());
        }
        Command::Approve { id } => connect()?.decide(RunId(id), true)?,
        Command::Reject { id } => connect()?.decide(RunId(id), false)?,
        Command::Show { id } => connect()?.show(RunId(id))?,
        Command::Export { id } => {
            println!("{}", connect()?.export(RunId(id))?);
            return Ok(());
        }
        Command::Stop => return daemon::connect(&home, false)?.stop(&home),
    };
    println!(
        "#{} · {} · {}\n{}\n",
        run.id,
        run.workflow,
        run.status.label(),
        run.task
    );
    for (i, event) in run.history.iter().enumerate() {
        println!("  {}  {event}", i + 1);
    }
    if !run.draft.is_empty() {
        println!("\n{}", run.draft);
    }
    Ok(())
}
