use crate::Result;
use clap::{ArgMatches, Command, arg};

pub fn options(command: Command) -> Command {
    command
        .arg(
            arg!(--tui "Use the terminal interface")
                .conflicts_with_all(["snap", "tree", "script", "size", "at"]),
        )
        .arg(arg!(--snap <PNG> "Render the desktop to a PNG without opening a window"))
        .arg(arg!(--tree <JSON> "Write the desktop element and accessibility trees"))
        .arg(arg!(--script <JSON> "Replay a Rune input script against this space"))
        .arg(arg!(--size <WIDTHxHEIGHT> "Set the desktop capture size"))
        .arg(arg!(--at <SECONDS> "Capture after this many seconds"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn launch(args: &ArgMatches, name: &str, project: bool) -> Result<()> {
    use std::{env, os::unix::process::CommandExt, process};

    let path = env::current_exe()?.with_file_name("dux-desktop");
    let mut desktop = process::Command::new(&path);
    desktop
        .env("_DUX_DESKTOP_SPACE", name)
        .env("_DUX_PROJECT", if project { "1" } else { "0" });
    for flag in ["snap", "tree", "script", "size", "at"] {
        if let Some(value) = args.get_one::<String>(flag) {
            desktop.arg(format!("--{flag}")).arg(value);
        }
    }
    if args.contains_id("script") {
        desktop.arg("--realtime");
    }
    let error = desktop.exec();
    Err(format!(
        "Cannot launch {} ({error}). Build the desktop with ./scripts/build-desktop.sh or run dux --tui.",
        path.display()
    ).into())
}
