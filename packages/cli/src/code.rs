use crate::Result;
use clap::{ArgMatches, Command, arg};
use dux_client::Client;
use dux_protocol::{Execute, Program, Run, RunId, Save, Schedule, Status};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

pub(super) fn commands() -> Vec<Command> {
    let input = arg!(--input <JSON> "Script input as JSON").default_value("{}");
    vec![
        Command::new("code")
            .about("Execute a JavaScript body in Code Mode")
            .arg(arg!(<source>))
            .arg(input.clone()),
        Command::new("run")
            .about("Run name@version or project:name")
            .arg(arg!(<script>))
            .arg(input.clone())
            .arg(arg!(--branch <BRANCH> "Set input.branch")),
        Command::new("runs").about("List recent background and script run IDs"),
        Command::new("calls")
            .about("Inspect JavaScript calls and results")
            .arg(arg!(<run>)),
        Command::new("save")
            .about("Save a completed call as an immutable version")
            .arg(arg!(<call>))
            .arg(arg!(<name>)),
        Command::new("scripts").about("List private and project scripts"),
        Command::new("publish")
            .about("Create .dux/scripts/NAME.js from a private version")
            .arg(arg!(<script>)),
        Command::new("schedule")
            .about("Schedule name@version on the server")
            .arg(arg!(<script>))
            .arg(arg!(<cron>))
            .arg(input)
            .arg(arg!(--timezone <ZONE>).default_value("UTC"))
            .arg(
                arg!(--notify <MODE>)
                    .value_parser(["on_change", "on_failure", "always", "never"])
                    .default_value("on_failure"),
            ),
        Command::new("schedules").about("Show scheduled scripts"),
        Command::new("unschedule")
            .about("Stop future occurrences")
            .arg(arg!(<id>)),
    ]
    .into_iter()
    .map(|command| command.arg(arg!(--space <NAME>).default_value("default")))
    .collect()
}

fn show(client: &Client, mut run: Run) -> Result<()> {
    eprintln!("Run #{}", run.id);
    while run.status == Status::Generating {
        std::thread::sleep(Duration::from_millis(60));
        run = client.show(run.id)?;
    }
    if matches!(run.status, Status::AwaitingApproval { .. }) {
        return Err(format!(
            "Inspect and approve the operation in dux with /focus {}",
            run.id
        )
        .into());
    }
    let chat = run.chat.as_ref().ok_or("Missing script response")?;
    if run.status != Status::Completed {
        return Err(format!(
            "{} {}",
            chat.error.as_deref().unwrap_or(run.status.label()),
            chat.answer()
        )
        .into());
    }
    println!("{}", chat.answer());
    Ok(())
}

pub(super) fn run(client: &Client, command: &str, args: &ArgMatches) -> Result<()> {
    let get = |key: &str| {
        args.get_one::<String>(key)
            .map(String::as_str)
            .ok_or("Missing argument")
    };
    let space = client.open_space(&std::env::current_dir()?, get("space")?)?;
    let code = client.code(space.id);
    match command {
        "code" | "run" => {
            let mut input: Value = serde_json::from_str(get("input")?)?;
            let program = if command == "code" {
                Program::Eval {
                    source: get("source")?.into(),
                }
            } else {
                if let Some(branch) = args.get_one::<String>("branch") {
                    input
                        .as_object_mut()
                        .ok_or("Expected an object for --branch")?
                        .insert("branch".into(), json!(branch));
                }
                Program::Run {
                    script: get("script")?.into(),
                }
            };
            show(client, code.execute(&Execute::new(program, input))?)?
        }
        "runs" => println!("{}", serde_json::to_string(&code.runs()?)?),
        "calls" => println!(
            "{}",
            serde_json::to_string_pretty(&code.calls(RunId(get("run")?.parse()?))?)?
        ),
        "save" => println!(
            "{}",
            code.save(&Save {
                from: get("call")?.parse()?,
                name: get("name")?.into()
            })?
        ),
        "scripts" => println!("{}", code.scripts()?.join("\n")),
        "publish" => println!("{}", code.publish(get("script")?)?),
        "schedule" => {
            let schedule = Schedule {
                request_id: Uuid::new_v4(),
                script: get("script")?.into(),
                cron: get("cron")?.into(),
                timezone: get("timezone")?.into(),
                notify: serde_json::from_value(json!(get("notify")?))?,
                input: serde_json::from_str(get("input")?)?,
            };
            println!("{}", serde_json::to_string(&code.schedule(&schedule)?)?)
        }
        "schedules" => println!("{}", serde_json::to_string_pretty(&code.schedules()?)?),
        "unschedule" => code.remove(get("id")?.parse()?)?,
        _ => return Err("Unknown Code Mode command".into()),
    }
    Ok(())
}
