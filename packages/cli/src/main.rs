mod code;
mod connection;
mod daemon;
mod desktop;
mod login;
mod personal;
mod service;

use clap::{ArgAction, Command, arg, value_parser};
use std::{env, path::PathBuf, process::ExitCode};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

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
    if env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--internal-code-worker")
    {
        return dux_codemode::worker();
    }
    let args = desktop::options(Command::new("dux"))
        .version(env!("CARGO_PKG_VERSION"))
        .about("Open Main, or choose a project directory.")
        .arg(
            arg!([directory] "Open a project here instead of Main")
                .value_parser(value_parser!(PathBuf)),
        )
        .arg(arg!(--space <NAME> "Open or create a named space in this directory"))
        .arg(
            arg!(--personal <NAME> "Open or create a personal space")
                .conflicts_with_all(["directory", "space"]),
        )
        .args_conflicts_with_subcommands(true)
        .disable_help_subcommand(true)
        .subcommands(code::commands())
        .subcommands(personal::commands())
        .subcommands(connection::commands())
        .subcommand(
            Command::new("login")
                .about("Connect your ChatGPT plan")
                .arg(arg!(--"no-browser" "Print the sign-in link without opening a browser")),
        )
        .subcommand(
            Command::new("status").about("Show the connected ChatGPT account and plan access"),
        )
        .subcommand(Command::new("models").about("List models available with your ChatGPT plan"))
        .subcommand(Command::new("logout").about("Disconnect ChatGPT and clear stored tokens"))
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
    if let Some((
        name @ ("connect" | "disconnect" | "connection" | "devices" | "service"),
        options,
    )) = args.subcommand()
    {
        return connection::run(&home, name, options);
    }
    if dux_client::connection::paired(&home)? {
        if args.contains_id("directory") || args.contains_id("space") {
            return Err("Open Main to choose a project on the server, or disconnect first.".into());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if args.subcommand().is_none() && !args.get_flag("tui") {
            return desktop::launch(
                &args,
                args.get_one::<String>("personal")
                    .map_or("Main", String::as_str),
                false,
            );
        }
    }
    let client = daemon::connect(&home)?;
    match args.subcommand() {
        Some((
            name @ ("ask" | "inbox" | "approvals" | "decision" | "projects" | "folder" | "mode"),
            options,
        )) => personal::run(&client, name, options)?,
        Some(("login", options)) => login::run(&client, options.get_flag("no-browser"))?,
        Some(("status", _)) => println!("{}", client.account()?),
        Some(("models", _)) => println!("{}", dux_client::chatgpt::model_list(&client.models()?)),
        Some(("logout", _)) => println!("{}", client.logout()?),
        Some((name, options)) => code::run(&client, name, options)?,
        None => {
            let project = args.contains_id("directory") || args.contains_id("space");
            let name = if project {
                args.get_one::<String>("space")
                    .map_or("default", String::as_str)
            } else {
                args.get_one::<String>("personal")
                    .map_or("Main", String::as_str)
            };
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if !args.get_flag("tui") {
                return desktop::launch(&args, name, project);
            }
            let directory = project.then(env::current_dir).transpose()?;
            let space = match &directory {
                Some(path) => client.open_space(path, name)?,
                None => client.personal_space(name)?,
            };
            dux_tui::watch(client, home, directory, space.id, WORKFLOW.into())?;
        }
    }
    Ok(())
}
