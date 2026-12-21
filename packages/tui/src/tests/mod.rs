mod chat;
mod commands;
mod composer;
mod dev_tools;
mod settings;

use super::{
    chat::{EXAMPLE, mount_with_profile},
    state::{Command, Retry, Update},
    theme::Profile,
};
use dux_protocol::{Run, RunId, Start, Status};
use opentui::testing::TestApp;
use std::sync::{Arc, mpsc};

fn mount(
    app: &opentui::prelude::App,
    commands: mpsc::SyncSender<Command>,
    workflow: String,
    space: i64,
) -> mpsc::Receiver<crate::commands::Command> {
    mount_with_profile(app, commands, workflow, space, Profile::default(), None)
}

fn chat(queue: usize) -> (TestApp, mpsc::Receiver<Command>) {
    let app = TestApp::new(80, 30);
    let (commands, sent) = mpsc::sync_channel(queue);
    mount(&app, commands, "solo".into(), 1);
    (app, sent)
}

fn started(sent: &mpsc::Receiver<Command>) -> Option<Start> {
    match sent.try_recv() {
        Ok(Command::Start(_, start)) => Some(start),
        _ => None,
    }
}

fn show(app: &TestApp, update: Update) {
    app.proxy()
        .send(update)
        .expect("the UI should accept a message");
}

pub(super) fn snapshot(run: Option<Run>) -> Update {
    use dux_protocol::{Entry, Space, SpaceSnapshot};
    Update::Snapshot(
        Arc::new(SpaceSnapshot {
            folder: None,
            needs_you: vec![],
            sequence: 0,
            messages: vec![],
            tasks: vec![],
            space: Space {
                id: 1,
                name: "default".into(),
            },
            names: vec!["default".into()],
            spaces: vec![],
            focus: None,
            previous: None,
            next: None,
            entries: run
                .into_iter()
                .map(|run| Entry {
                    run,
                    activity: Vec::new(),
                })
                .collect(),
        }),
        false,
    )
}

fn run(id: i64, status: Status) -> Update {
    snapshot(Some(Run {
        id: RunId(id),
        task: "Keep progress".into(),
        history: vec!["Task accepted".into(), "Draft ready for approval".into()],
        workflow: "solo".into(),
        status,
        chat: None,
        draft: "# Keep progress\n\n- [ ] Save".into(),
    }))
}

/// The cell where `label` starts on the screen.
fn find(app: &TestApp, label: &str) -> (u16, u16) {
    let screen = app.render();
    (0_u16..30)
        .find_map(|y| {
            let row = screen.row(u32::from(y));
            let before = row.find(label)?;
            let x = row.get(..before)?.chars().count();
            Some((u16::try_from(x).ok()?, y))
        })
        .expect("the label should be on screen")
}
