use super::{
    chat::mount_with_profile,
    commands,
    state::{Command, Retry, Update},
    theme::Profile,
};
use dux_client::Client;
use dux_protocol::RunId;
use opentui::prelude::{App, AppOptions, AppProxy};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

struct Selection {
    space: i64,
    focus: Option<RunId>,
}

pub fn watch(
    client: Client,
    home: PathBuf,
    directory: PathBuf,
    space: i64,
    workflow: String,
) -> opentui::Result<()> {
    let app = App::new(AppOptions::default())?;
    let (commands, queue) = mpsc::sync_channel(8);
    let (select, changes) = mpsc::sync_channel(1);
    let accounts = mount_with_profile(&app, commands, workflow, space, Profile::load(&home));
    commands::run(app.proxy(), home.clone(), accounts);
    let (proxy, following) = (app.proxy(), home.clone());
    thread::spawn(move || {
        listen(
            client,
            &following,
            Selection { space, focus: None },
            changes,
            &proxy,
        )
    });
    let proxy = app.proxy();
    thread::spawn(move || deliver(&home, &directory, queue, select, &proxy));
    app.run()
}

fn listen(
    mut client: Client,
    home: &Path,
    mut view: Selection,
    changes: mpsc::Receiver<Selection>,
    proxy: &AppProxy,
) {
    let mut switched = false;
    loop {
        let mut next = None;
        let result = client.follow_space(
            view.space,
            view.focus,
            |snapshot| {
                proxy.send(Update::Snapshot(
                    Arc::new(snapshot),
                    std::mem::take(&mut switched),
                ))?;
                Ok(())
            },
            || {
                next = changes.try_recv().ok();
                next.is_some()
            },
        );
        if let Some(selected) = next {
            view = selected;
            switched = true;
            continue;
        }
        if result.is_err() && proxy.send(Update::Offline).is_err() {
            return;
        }
        loop {
            thread::sleep(Duration::from_secs(1));
            if let Ok(server) = Client::discover(home) {
                client = server;
                break;
            }
        }
    }
}

fn deliver(
    home: &Path,
    directory: &Path,
    queue: mpsc::Receiver<Command>,
    select: mpsc::SyncSender<Selection>,
    proxy: &AppProxy,
) {
    for command in queue {
        let navigation = matches!(command, Command::Switch(_) | Command::Focus { .. });
        let mut retry = None;
        let result = Client::discover(home);
        let sent = match command {
            Command::Cancel(space, id, input) => result
                .and_then(|client| client.chat(space).cancel(id, &input))
                .map(|_| ()),
            Command::Resume(space, id, input) => result
                .and_then(|client| client.chat(space).resume(id, &input))
                .map(|_| ()),
            Command::Prompt(space, prompt) => {
                retry = Some(Retry {
                    attention: prompt.attention.clone(),
                    quote: prompt.reply_to,
                    skill: prompt.skills.first().cloned(),
                    space,
                    target: None,
                    request: prompt.request_id,
                    text: prompt.text.clone(),
                });
                result
                    .and_then(|client| client.chat(space).send(&prompt))
                    .map(|_| ())
            }
            Command::Start(space, start) => {
                retry = Some(Retry {
                    attention: None,
                    quote: None,
                    skill: None,
                    space,
                    target: None,
                    request: start.request_id,
                    text: start.task.clone(),
                });
                result
                    .and_then(|client| client.start_in(space, start))
                    .map(|_| ())
            }
            Command::Steer { space, id, input } => {
                retry = Some(Retry {
                    attention: None,
                    quote: None,
                    skill: None,
                    space,
                    target: Some(id),
                    request: input.request_id,
                    text: input.text.clone(),
                });
                result
                    .and_then(|client| client.steer(space, id, input))
                    .map(|_| ())
            }
            Command::Decide { id, decision } => result
                .and_then(|client| client.answer(id, decision))
                .map(|_| ()),
            Command::Switch(name) => result.and_then(|client| {
                let space = client.open_space(directory, &name)?.id;
                select.try_send(Selection { space, focus: None })?;
                Ok(())
            }),
            Command::Focus { space, id } => select
                .try_send(Selection { space, focus: id })
                .map_err(Into::into),
        };
        if let Err(error) = sent
            && proxy
                .send(Update::Failed {
                    retry,
                    navigation,
                    error: error.to_string(),
                })
                .is_err()
        {
            return;
        }
    }
}
