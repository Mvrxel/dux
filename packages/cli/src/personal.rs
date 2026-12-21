use super::Result;
use clap::{ArgMatches, Command, arg, value_parser};
use dux_client::Client;
use dux_protocol::Approvals;
use std::path::PathBuf;

pub(super) fn commands() -> Vec<Command> {
    vec![
        Command::new("projects")
            .about("List, attach or detach projects for a personal space")
            .arg(arg!(--space <NAME>).default_value("Main"))
            .arg(
                arg!(--attach <PATH>)
                    .value_parser(value_parser!(PathBuf))
                    .conflicts_with("detach"),
            )
            .arg(arg!(--detach <ID>).value_parser(value_parser!(i64))),
        Command::new("folder")
            .about("Show or choose the folder where a personal space works")
            .arg(arg!([path] "Full path on the server").value_parser(value_parser!(PathBuf)))
            .arg(arg!(--space <NAME>).default_value("Main"))
            .arg(arg!(--clear "Stop using a folder").conflicts_with("path")),
        Command::new("mode")
            .about("Show or choose when dux asks before edits, commands and helpers")
            .arg(
                arg!([mode] "auto checks risky actions, ask always asks, full never does")
                    .value_parser(["auto", "ask", "full"]),
            ),
        Command::new("approvals")
            .about("List actions waiting for your decision")
            .arg(arg!(--space <NAME>).default_value("Main")),
        Command::new("decision")
            .about("Inspect or decide a specific request")
            .arg(arg!(<id>))
            .arg(arg!([choice]).value_parser(["allow", "deny"])),
        Command::new("ask")
            .about("Queue a message and print its receipt")
            .arg(arg!(<text>))
            .arg(arg!(--space <NAME>).default_value("Main"))
            .arg(arg!(--"request-id" <ID>))
            .arg(arg!(--"reply-to" <ID>)),
        Command::new("inbox")
            .about("Read a personal conversation")
            .arg(arg!(--space <NAME>).default_value("Main"))
            .arg(arg!(--follow "Follow live replies")),
    ]
}

pub(super) fn run(client: &Client, name: &str, options: &ArgMatches) -> Result<()> {
    match name {
        "mode" => {
            if let Some(mode) = options.get_one::<String>("mode") {
                client.set_approvals(match mode.as_str() {
                    "auto" => Approvals::Auto,
                    "full" => Approvals::Full,
                    _ => Approvals::Ask,
                })?;
            }
            println!(
                "{}",
                match client.profile()?.approvals {
                    Approvals::Auto => "auto",
                    Approvals::Full => "full",
                    Approvals::Ask => "ask",
                }
            );
        }
        "folder" => {
            let space = client
                .personal_space(options.get_one::<String>("space").ok_or("Missing space")?)?
                .id;
            if let Some(path) = options.get_one::<PathBuf>("path") {
                client.set_folder(space, Some(path))?;
            } else if options.get_flag("clear") {
                client.set_folder(space, None)?;
            }
            println!(
                "{}",
                client
                    .space(space, None)?
                    .folder
                    .as_deref()
                    .unwrap_or("No folder")
            );
        }
        "approvals" => {
            let space = client
                .personal_space(options.get_one::<String>("space").ok_or("Missing space")?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&client.pending_approvals(space.id)?)?
            );
        }
        "decision" => {
            let approval = options
                .get_one::<String>("id")
                .ok_or("Missing approval")?
                .parse()?;
            if let Some(choice) = options.get_one::<String>("choice") {
                println!(
                    "{}",
                    serde_json::to_string(&client.answer_personal(dux_protocol::Decision {
                        approval,
                        allow: choice == "allow"
                    })?)?
                );
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&client.approval(approval)?)?
                );
            }
        }
        "projects" => {
            let space = client
                .personal_space(options.get_one::<String>("space").ok_or("Missing space")?)?
                .id;
            let change = if let Some(path) = options.get_one::<PathBuf>("attach") {
                Some((client.open_project(path)?.id, true))
            } else {
                options.get_one::<i64>("detach").map(|id| (*id, false))
            };
            let projects = if let Some((project_id, attached)) = change {
                client.link_project(
                    space,
                    dux_protocol::approval::ProjectLink {
                        request_id: uuid::Uuid::new_v4(),
                        project_id,
                        attached,
                    },
                )?
            } else {
                client.projects(space)?
            };
            println!("{}", serde_json::to_string(&projects)?);
        }
        "ask" | "inbox" => {
            client.recover_turns()?;
            let space = client
                .personal_space(options.get_one::<String>("space").ok_or("Missing space")?)?;
            if name == "ask" {
                let mut turn = dux_protocol::Turn::new(
                    options.get_one::<String>("text").ok_or("Missing message")?,
                );
                if let Some(id) = options.get_one::<String>("request-id") {
                    turn.request_id = id.parse()?;
                }
                turn.reply_to = options
                    .get_one::<String>("reply-to")
                    .map(|id| id.parse())
                    .transpose()?;
                println!("{}", serde_json::to_string(&client.turn(space.id, &turn)?)?);
            } else if options.get_flag("follow") {
                let mut live = client.live(space.id)?;
                println!("{}", serde_json::to_string(live.view())?);
                loop {
                    println!("{}", serde_json::to_string(&live.next_frame()?)?);
                }
            } else {
                println!("{}", serde_json::to_string(&client.home(space.id)?)?);
            }
        }
        _ => return Err("Unknown conversation command".into()),
    }
    Ok(())
}
