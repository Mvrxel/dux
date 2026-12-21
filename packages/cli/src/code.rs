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
        Command::new("live")
            .about("Read the public conversation in a Space")
            .arg(arg!(--follow "Stream changes as newline-delimited JSON")),
        Command::new("message")
            .about("Send a Space message or reply to a public part")
            .arg(arg!(<text>))
            .arg(arg!(--model <MODEL>).required(true))
            .arg(arg!(--"reply-to" <ID>)),
        Command::new("tasks").about("List recent Space objectives"),
        Command::new("task")
            .about("Inspect or control one task")
            .arg(arg!(<id>))
            .arg(
                arg!([action])
                    .value_parser(["show", "history", "steer", "cancel", "resume"])
                    .default_value("show"),
            )
            .arg(arg!([text]))
            .arg(arg!(--revision <N> "Revision displayed by dux task")),
        Command::new("workflows").about("List pinned workflow versions"),
        Command::new("workflow")
            .about("Save a JSON file, inspect a version or start it")
            .arg(arg!(<action>).value_parser(["save", "get", "run"]))
            .arg(arg!(<name>))
            .arg(input.clone())
            .arg(arg!(--model <MODEL>)),
        Command::new("topics").about("List topics and evidence"),
        Command::new("search")
            .about("Find messages in this Space")
            .arg(arg!(<query>)),
        Command::new("capabilities").about("Show available operations and plugin grants"),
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
            .about("Schedule a script or workflow name@version on the server")
            .arg(arg!(<script>))
            .arg(arg!(--workflow "The name is a saved workflow"))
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

fn required<'a>(args: &'a ArgMatches, key: &str) -> Result<&'a str> {
    args.get_one::<String>(key)
        .map(String::as_str)
        .ok_or_else(|| "Missing argument".into())
}

fn task(tasks: &dux_client::tasks::Tasks<'_>, args: &ArgMatches) -> Result<()> {
    let id = required(args, "id")?.parse()?;
    let result = match required(args, "action")? {
        "history" => json!(tasks.history(id, 0)?),
        "show" => json!(tasks.get(id)?),
        action => {
            let control = dux_protocol::TaskControl {
                request_id: Uuid::new_v4(),
                expected_revision: required(args, "revision")
                    .map_err(|_e| "Supply --revision N from the task snapshot")?
                    .parse()?,
                text: args.get_one::<String>("text").cloned(),
            };
            json!(match action {
                "steer" => tasks.steer(id, &control)?,
                "cancel" => tasks.cancel(id, &control)?,
                "resume" => tasks.resume(id, &control)?,
                _ => return Err("Unknown task control".into()),
            })
        }
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

fn workflow(tasks: &dux_client::tasks::Tasks<'_>, args: &ArgMatches) -> Result<()> {
    let name = required(args, "name")?;
    match required(args, "action")? {
        "save" => println!(
            "{}",
            tasks.save(&dux_protocol::SaveWorkflow {
                request_id: Uuid::new_v4(),
                definition: serde_json::from_slice(&std::fs::read(name)?)?
            })?
        ),
        "get" => println!("{}", serde_json::to_string_pretty(&tasks.workflow(name)?)?),
        "run" => println!(
            "{}",
            serde_json::to_string_pretty(&tasks.launch(
                name,
                &dux_protocol::Launch {
                    request_id: Uuid::new_v4(),
                    input: serde_json::from_str(required(args, "input")?)?,
                    model: args.get_one::<String>("model").cloned(),
                    notify: Default::default()
                }
            )?)?
        ),
        _ => return Err("Unknown workflow command".into()),
    }
    Ok(())
}

fn program(command: &str, args: &ArgMatches) -> Result<Execute> {
    let mut input: Value = serde_json::from_str(required(args, "input")?)?;
    let program = if command == "code" {
        Program::Eval {
            source: required(args, "source")?.into(),
        }
    } else {
        if let Some(branch) = args.get_one::<String>("branch") {
            input
                .as_object_mut()
                .ok_or("Expected an object for --branch")?
                .insert("branch".into(), json!(branch));
        }
        Program::Run {
            script: required(args, "script")?.into(),
        }
    };
    Ok(Execute::new(program, input))
}

pub(super) fn run(client: &Client, command: &str, args: &ArgMatches) -> Result<()> {
    let get = |key: &str| required(args, key);
    let space = client.open_space(&std::env::current_dir()?, get("space")?)?;
    let code = client.code(space.id);
    let tasks = client.tasks(space.id);
    match command {
        "live" => {
            if args.get_flag("follow") {
                let mut live = client.live(space.id)?;
                println!("{}", json!({"snapshot": live.view()}));
                loop {
                    println!("{}", serde_json::to_string(&live.next_frame()?)?);
                }
            }
            println!("{}", serde_json::to_string(&client.home(space.id)?)?);
        }
        "message" => {
            let mut input = dux_protocol::Prompt::new(get("model")?, get("text")?);
            input.reply_to = args
                .get_one::<String>("reply-to")
                .map(|id| id.parse())
                .transpose()?;
            println!(
                "{}",
                serde_json::to_string(&client.chat(space.id).send(&input)?)?
            );
        }
        "tasks" => println!("{}", serde_json::to_string_pretty(&tasks.list()?)?),
        "topics" => println!("{}", serde_json::to_string_pretty(&tasks.topics()?)?),
        "search" => println!(
            "{}",
            serde_json::to_string_pretty(&tasks.search(get("query")?)?)?
        ),
        "capabilities" => println!("{}", tasks.capabilities()?),
        "task" => task(&tasks, args)?,
        "workflows" => println!("{}", tasks.workflows()?.join("\n")),
        "workflow" => workflow(&tasks, args)?,
        "code" | "run" => show(client, code.execute(&program(command, args)?)?)?,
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
            let reference = Some(get("script")?.to_owned());
            let (script, workflow) = if args.get_flag("workflow") {
                (None, reference)
            } else {
                (reference, None)
            };
            let schedule = Schedule {
                request_id: Uuid::new_v4(),
                script,
                workflow,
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
