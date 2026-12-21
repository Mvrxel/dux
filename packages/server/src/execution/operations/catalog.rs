use super::Runner;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) enum Handler {
    Workspace(WorkspaceOp),
    ScriptsList,
    ScriptsSave,
    ScriptsRun,
    SchedulesCreate,
    SchedulesList,
    SchedulesRemove,
    AgentSpawn,
    AgentSteer,
    AgentResult,
    Coordinate,
}

#[derive(Clone, Copy)]
pub(super) enum WorkspaceOp {
    FsRead,
    FsGlob,
    FsSearch,
    FsPatch,
    ShellExec,
    SkillsList,
    SkillsLoad,
}

pub(super) enum Access {
    Read,
    Local,
    Approval(&'static str),
}
use Access::{Approval, Local, Read};

const CREDITS: &str = " · may use model credits";
const COORDINATOR: &str = " · may use model credits and up to three coordinator turns";
const SHELL: &str = " · runs as your OS user with filesystem and network access";

pub(super) struct Spec {
    pub(super) name: &'static str,
    signature: &'static str,
    pub(super) access: Access,
    pub(super) handler: Handler,
}

pub(super) const BUILTINS: &[Spec] = &[
    Spec {
        name: "projects.list",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "tasks.propose",
        handler: Handler::Coordinate,
        signature: "(step) -> return directive",
        access: Local,
    },
    Spec {
        name: "space.current",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "space.read",
        handler: Handler::Coordinate,
        signature: "({messageId,offsetBytes?})",
        access: Local,
    },
    Spec {
        name: "space.search",
        handler: Handler::Coordinate,
        signature: "(query, {topicId?, limit?}?)",
        access: Local,
    },
    Spec {
        name: "topics.list",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "topics.get",
        handler: Handler::Coordinate,
        signature: "(id)",
        access: Local,
    },
    Spec {
        name: "topics.remember",
        handler: Handler::Coordinate,
        signature: "({id?,title,brief,sources})",
        access: Local,
    },
    Spec {
        name: "chat.reply",
        handler: Handler::Coordinate,
        signature: "(parts) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.list",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "tasks.get",
        handler: Handler::Coordinate,
        signature: "(id)",
        access: Local,
    },
    Spec {
        name: "tasks.current",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "tasks.create",
        handler: Handler::Coordinate,
        signature: "({goal,notify?: 'auto'|'always'|'never'|'on_failure'})",
        access: Local,
    },
    Spec {
        name: "tasks.steer",
        handler: Handler::Coordinate,
        signature: "(id,text,{expectedRevision})",
        access: Approval(CREDITS),
    },
    Spec {
        name: "tasks.wait",
        handler: Handler::Coordinate,
        signature: "({until?: 'all'|'any',question?}?) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.complete",
        handler: Handler::Coordinate,
        signature: "({summary,reply?}) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.fail",
        handler: Handler::Coordinate,
        signature: "({reason,reply?}) -> return directive",
        access: Local,
    },
    Spec {
        name: "tasks.block",
        handler: Handler::Coordinate,
        signature: "({question}) -> return directive",
        access: Local,
    },
    Spec {
        name: "agent.send",
        handler: Handler::Coordinate,
        signature: "(to,text)",
        access: Local,
    },
    Spec {
        name: "agent.ask",
        handler: Handler::Coordinate,
        signature: "(to,text,{timeoutSeconds?}?)",
        access: Local,
    },
    Spec {
        name: "agent.answer",
        handler: Handler::Coordinate,
        signature: "(questionId,text)",
        access: Local,
    },
    Spec {
        name: "workflows.list",
        handler: Handler::Coordinate,
        signature: "()",
        access: Local,
    },
    Spec {
        name: "workflows.get",
        handler: Handler::Coordinate,
        signature: "(reference)",
        access: Local,
    },
    Spec {
        name: "workflows.save",
        handler: Handler::Coordinate,
        signature: "({schemaVersion:1,name,steps})",
        access: Local,
    },
    Spec {
        name: "workflows.run",
        handler: Handler::Coordinate,
        signature: "(reference,input?)",
        access: Approval(COORDINATOR),
    },
    Spec {
        name: "hooks.on",
        handler: Handler::Coordinate,
        signature: "({event,script,scope?: 'task'|'space',allowScript?})",
        access: Approval(""),
    },
    Spec {
        name: "hooks.off",
        handler: Handler::Coordinate,
        signature: "(id)",
        access: Approval(""),
    },
    Spec {
        name: "checks.watch",
        handler: Handler::Coordinate,
        signature: "({connector,repository,revision,build})",
        access: Approval(COORDINATOR),
    },
    Spec {
        name: "fs.read",
        handler: Handler::Workspace(WorkspaceOp::FsRead),
        signature: "(path) -> {path, text, hash}",
        access: Read,
    },
    Spec {
        name: "fs.glob",
        handler: Handler::Workspace(WorkspaceOp::FsGlob),
        signature: "(pattern) -> path[]",
        access: Read,
    },
    Spec {
        name: "fs.search",
        handler: Handler::Workspace(WorkspaceOp::FsSearch),
        signature: "(literal, {glob}?) -> {path, line, text}[]",
        access: Read,
    },
    Spec {
        name: "fs.patch",
        handler: Handler::Workspace(WorkspaceOp::FsPatch),
        signature: "(path, replacementText, {expectedHash}) -> {path, hash}",
        access: Approval(""),
    },
    Spec {
        name: "shell.exec",
        handler: Handler::Workspace(WorkspaceOp::ShellExec),
        signature: "(command, {timeout}?) -> {stdout, stderr, code}, timeout in seconds",
        access: Approval(SHELL),
    },
    Spec {
        name: "skills.list",
        handler: Handler::Workspace(WorkspaceOp::SkillsList),
        signature: "() -> {name, description}[]",
        access: Local,
    },
    Spec {
        name: "skills.load",
        handler: Handler::Workspace(WorkspaceOp::SkillsLoad),
        signature: "(name) -> instructions",
        access: Local,
    },
    Spec {
        name: "scripts.list",
        handler: Handler::ScriptsList,
        signature: "() -> reference[]",
        access: Local,
    },
    Spec {
        name: "scripts.save",
        handler: Handler::ScriptsSave,
        signature: "({name, from: completedCallId}) -> reference",
        access: Local,
    },
    Spec {
        name: "scripts.run",
        handler: Handler::ScriptsRun,
        signature: "(reference, input?) -> result",
        access: Local,
    },
    Spec {
        name: "schedules.create",
        handler: Handler::SchedulesCreate,
        signature: "({script, cron, timezone?, notify?, input?}) -> schedule",
        access: Approval(""),
    },
    Spec {
        name: "schedules.list",
        handler: Handler::SchedulesList,
        signature: "() -> schedule[]",
        access: Local,
    },
    Spec {
        name: "schedules.remove",
        handler: Handler::SchedulesRemove,
        signature: "(id)",
        access: Approval(""),
    },
    Spec {
        name: "agent.spawn",
        handler: Handler::AgentSpawn,
        signature: "({task, harness?: 'dux'|'codex', model?, input?, peers?}) -> {id, steer(text), result()}",
        access: Approval(COORDINATOR),
    },
    Spec {
        name: "agent.steer",
        handler: Handler::AgentSteer,
        signature: "(childId, text)",
        access: Approval(CREDITS),
    },
    Spec {
        name: "agent.result",
        handler: Handler::AgentResult,
        signature: "(childId) -> answer",
        access: Local,
    },
];

impl Runner<'_> {
    pub(super) fn allowed(&self, name: &str) -> bool {
        let folder = self.workspace.is_some();
        let (group, _) = name.split_once('.').unwrap_or((name, ""));
        match group {
            // One-off requests remain for a conversation that has no folder and must ask.
            "projects" => self.conversation && !folder && !self.auto,
            _ if name == "tasks.propose" => self.conversation && !folder && !self.auto,
            "fs" | "shell" | "skills" | "scripts" => folder,
            // Their results post to a project timeline, which conversations do not have.
            "schedules" | "workflows" | "hooks" | "checks" => !self.personal,
            // The model answers a conversation in plain text and can only pause its work.
            "chat" => !self.personal,
            "tasks" if self.conversation => !matches!(
                name,
                "tasks.complete" | "tasks.fail" | "tasks.block" | "tasks.steer"
            ),
            _ => folder || BUILTINS.iter().any(|op| op.name == name),
        }
    }

    pub(in crate::execution) fn catalog(&self, readonly: bool) -> BTreeMap<String, String> {
        let mut items: BTreeMap<_, _> = BUILTINS
            .iter()
            .filter(|op| self.allowed(op.name) && (!readonly || matches!(op.access, Read)))
            .map(|op| (op.name.to_owned(), format!("{}{}", op.name, op.signature)))
            .collect();
        if !readonly && self.workspace.is_some() {
            for (name, plugin) in &self.host.code.plugins.operations {
                items.insert(
                    name.clone(),
                    format!(
                        "{}({}) -> {}",
                        name, plugin.signature.input, plugin.signature.output
                    ),
                );
            }
        }
        items
    }
}
