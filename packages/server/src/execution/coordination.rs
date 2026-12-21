use super::{Output, Runner, message};
use crate::{
    Engine, Fault, Result,
    engine::{chat::Part, code::Scope},
};
use dux_protocol::{Launch, SaveWorkflow};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remember {
    id: Option<i64>,
    title: String,
    brief: String,
    sources: Vec<Uuid>,
}

fn arg<T: serde::de::DeserializeOwned>(args: &[Value], index: usize) -> Result<T> {
    super::operations::argument(args, index)
        .map_err(|_e| Fault::Invalid("Invalid operation arguments"))
}
fn handle(
    e: &mut Engine,
    scope: Scope,
    name: &str,
    args: &[Value],
    model: String,
) -> Result<Value> {
    let active = e.active(scope)?;
    let space = scope.space;
    let first = || arg::<i64>(args, 0);
    let text = || arg::<String>(args, 0);
    let field = |i: usize, key: &str| args.get(i).and_then(|v| v.get(key)).and_then(Value::as_i64);
    let view = |task: dux_protocol::Task| {
        let mut v = json!(task);
        if let Some(obj) = v.as_object_mut() {
            obj.insert("remainingTurns".into(), json!(task.remaining_turns));
            obj.insert("events".into(), json!(task.events));
        }
        v
    };
    Ok(match name {
        "projects.list" => json!(e.projects(space)?),
        "space.current" => {
            let origin = active
                .chat
                .as_ref()
                .and_then(|chat| chat.messages.first())
                .ok_or(Fault::Missing)?;
            json!({"messageId":origin.id,"replyTo":origin.reply_to})
        }
        "space.read" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Read {
                message_id: Uuid,
                #[serde(default)]
                offset_bytes: usize,
            }
            let input: Read = arg(args, 0)?;
            e.read_message(space, input.message_id, input.offset_bytes)?
        }
        "space.search" => json!(e.search(
            space,
            &text()?,
            field(1, "topicId"),
            field(1, "limit").unwrap_or(6)
        )?),
        "topics.list" => json!(e.topics(space)?),
        "topics.get" => json!(e.topic(space, first()?)?),
        "topics.remember" => {
            let r: Remember = arg(args, 0)?;
            json!(e.remember(scope, r.id, r.title, r.brief, r.sources)?)
        }
        "tasks.list" => json!(e.tasks(space)?),
        "tasks.get" => view(e.task(space, first()?)?),
        "tasks.current" => e.current(scope)?.map_or(Value::Null, view),
        "tasks.create" => view(e.create_task(scope, arg(args, 0)?)?),
        "tasks.tell" => {
            e.tell(scope, first()?, &arg::<String>(args, 1)?)?;
            Value::Null
        }
        "tasks.report" => {
            e.report_progress(scope, arg(args, 0)?)?;
            Value::Null
        }
        "agent.ask" | "agent.send" | "agent.answer" => {
            json!({"id":e.communicate(scope,name,arg(args,0)?,arg(args,1)?,field(2,"timeoutSeconds").unwrap_or(300))?})
        }
        "workflows.list" => json!(e.workflows(space)?),
        "workflows.get" => json!(e.workflow(space, &text()?)?),
        "workflows.save" => json!(e.save_workflow(
            space,
            SaveWorkflow {
                request_id: Uuid::new_v4(),
                definition: arg(args, 0)?
            }
        )?),
        "workflows.run" => view(e.launch(
            space,
            text()?,
            Launch {
                request_id: Uuid::new_v4(),
                input: args.get(1).cloned().unwrap_or(Value::Null),
                model: Some(model),
                notify: Default::default(),
            },
            Some(scope),
        )?),
        "hooks.on" => json!(e.subscribe(scope, arg(args, 0)?)?),
        "hooks.off" => {
            e.unsubscribe(scope, arg(args, 0)?)?;
            Value::Null
        }
        "checks.watch" => json!(e.watch_check(scope, arg(args, 0)?)?),
        _ => return Err(Fault::Invalid("Return a directive from the top-level call")),
    })
}

impl Runner<'_> {
    pub(super) async fn coordinate(&self, name: &str, args: &[Value]) -> Output {
        let scope = self.scope;
        let own_task = matches!(name, "workflows.run" | "checks.watch")
            || (name == "hooks.on"
                && args.first().and_then(|o| o.get("scope")) != Some(&json!("space")));
        if own_task && self.part == Part::Conversation {
            self.track().await?;
        }
        let method = name.to_owned();
        let data = args.to_vec();
        let model = self.model.to_owned();
        self.host
            .change(move |e| handle(e, scope, &method, &data, model))
            .await
            .map(|v| v.0)
            .map_err(message)
    }
}
