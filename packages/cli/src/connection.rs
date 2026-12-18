use crate::{Result, daemon};
use clap::{ArgMatches, Command, arg};
use dux_client::{Client, connection};
use dux_protocol::device::Access;
use std::path::Path;
use uuid::Uuid;

pub(super) fn commands() -> Vec<Command> {
    vec![
        Command::new("connect")
            .about("Connect to your dux via SSH. Without a host, sign in to ChatGPT")
            .arg(arg!([host] "Saved SSH host or address"))
            .arg(arg!(--"no-browser").conflicts_with("host"))
            .arg(arg!(--name <NAME> "Name of this device").requires("host"))
            .arg(
                arg!(--access <ACCESS> "Read conversations, request work, or also approve actions")
                    .value_parser(["read", "work", "approve"])
                    .requires("host"),
            )
            .arg(
                arg!(--install "Install and start the dux user service on this host")
                    .requires("host"),
            )
            .arg(arg!(--pair "Explicitly pair again after access was removed").requires("host")),
        Command::new("disconnect").about("Use this computer again. Work on the server continues"),
        Command::new("connection")
            .about("Check which dux you are using")
            .subcommand_required(true)
            .subcommand(Command::new("status"))
            .subcommand(Command::new("local").hide(true)),
        Command::new("devices")
            .about("Manage devices on this server")
            .subcommand_required(true)
            .subcommand(Command::new("list"))
            .subcommand(Command::new("revoke").arg(arg!(<id> "Device ID"))),
        Command::new("service")
            .about("Run dux in the background on a Linux server")
            .subcommand_required(true)
            .subcommand(Command::new("install"))
            .subcommand(Command::new("run"))
            .subcommand(Command::new("address").hide(true))
            .subcommand(Command::new("pair").hide(true)),
    ]
}

pub(super) fn run(home: &Path, name: &str, options: &ArgMatches) -> Result<()> {
    match name {
        "connect" => {
            let Some(host) = options.get_one::<String>("host") else {
                return crate::login::run(&daemon::connect(home)?, options.get_flag("no-browser"));
            };
            let saved = connection::saved(home)?;
            match saved {
                Some(pairing) if pairing.host == *host && !options.get_flag("pair") => {
                    if options.contains_id("access") || options.contains_id("name") {
                        return Err(
                            "Use --pair to register this computer with new permissions.".into()
                        );
                    }
                    connection::resume(home, pairing, options.get_flag("install")).map_err(
                        |error| -> crate::Error {
                            if error.is::<connection::Revoked>() {
                                return format!("{error} Run dux connect {host} --pair.").into();
                            }
                            error
                        },
                    )?;
                }
                previous => {
                    let (default_name, default_access) =
                        connection::device_defaults(previous.as_ref(), host);
                    let access = match options.get_one::<String>("access").map(String::as_str) {
                        Some("read") => Access::Read,
                        Some("work") => Access::Work,
                        Some("approve") => Access::Approve,
                        _ => default_access,
                    };
                    let name = options
                        .get_one::<String>("name")
                        .map_or(default_name, String::as_str);
                    connection::pair(home, host, name, access, options.get_flag("install"))
                        .map_err(|error| -> crate::Error {
                            if error.is::<connection::InstallRequired>() {
                                return format!("{error} Run dux connect {host} --install.").into();
                            }
                            error
                        })?;
                }
            }
            println!("Connected to {host}. Open dux to continue in Main.");
        }
        "disconnect" => {
            connection::disconnect(home)?;
            println!("Disconnected. Your work continues on the server.");
        }
        "connection" if options.subcommand_name() == Some("local") => {
            daemon::local(home)?;
            connection::disconnect(home)?;
        }
        "connection" => {
            if let Some(pairing) = connection::saved(home)?.filter(|s| s.connected) {
                println!("{} · {}", pairing.host, pairing.device.name);
                Client::discover(home)?.health()?;
                println!("Connected");
            } else {
                println!("Using this computer");
            }
        }
        "devices" => {
            let client = daemon::local(home)?;
            if let Some(revoke) = options.subcommand_matches("revoke") {
                let id = revoke
                    .get_one::<String>("id")
                    .ok_or("Missing device ID")?
                    .parse::<Uuid>()?;
                client.revoke(id)?;
                println!("Access removed. If this computer is lost, also remove its SSH access.");
            } else {
                let devices = client.devices()?;
                if devices.is_empty() {
                    println!("No paired devices.");
                }
                for d in devices {
                    println!(
                        "{}  {}  {:?}{}",
                        d.id,
                        d.name,
                        d.access,
                        if d.pending {
                            " (waiting for connection)"
                        } else {
                            ""
                        }
                    );
                }
            }
        }
        "service" => {
            return crate::service::run(
                home,
                options
                    .subcommand_name()
                    .ok_or("Choose a service command")?,
            );
        }
        _ => return Err("Unknown connection command".into()),
    }
    Ok(())
}
