mod daemon;

use clap::{ArgAction, Command, arg, value_parser};
use std::{env, path::PathBuf, process::ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const SERVER_ENV: &str = "_DUX_INTERNAL_SERVER";
/// The workflow that runs a task sent from the chat.
const WORKFLOW: &str = "reviewed";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("dux: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args = Command::new("dux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Open dux in a directory.")
        .arg(
            arg!([directory] "Defaults to the current directory")
                .value_parser(value_parser!(PathBuf)),
        )
        .disable_help_flag(true)
        .disable_version_flag(true)
        .arg(arg!(--help "Show help").action(ArgAction::Help))
        .arg(arg!(--version "Show version").action(ArgAction::Version))
        .get_matches();
    if let Some(path) = args.get_one::<PathBuf>("directory") {
        env::set_current_dir(path)
            .map_err(|error| format!("cannot open directory '{}': {error}", path.display()))?;
    }
    let home = dux_local::home()?;
    if env::var_os(SERVER_ENV).is_some_and(|value| value == "1") {
        #[cfg(unix)]
        rustix::process::setsid()?;
        return dux_server::serve(&home);
    }
    dux_tui::watch(daemon::connect(&home)?, home, WORKFLOW.into())?;
    Ok(())
}
