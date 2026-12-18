use super::{
    chat::mount_with_profile,
    commands,
    state::{Command, Retry, Update},
    theme::Profile,
};
use dux_client::{
    Client,
    workspace::{Selection, Update as Live},
};
use opentui::prelude::{App, AppOptions, AppProxy};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

pub fn watch(
    client: Client,
    home: PathBuf,
    directory: Option<PathBuf>,
    space: i64,
    workflow: String,
) -> opentui::Result<()> {
    let model = if directory.is_none() {
        Some(client.profile().map_err(std::io::Error::other)?.model)
    } else {
        None
    };
    let stream = client.workspace(space).map_err(std::io::Error::other)?;
    let app = App::new(AppOptions::default())?;
    let (commands, queue) = mpsc::sync_channel(8);
    let (select, changes) = mpsc::sync_channel(1);
    let accounts = mount_with_profile(&app, commands, workflow, space, Profile::load(&home), model);
    let target = stream.target();
    commands::run(app.proxy(), target.clone(), accounts);
    let (proxy, following) = (app.proxy(), home);
    proxy
        .send(Update::Snapshot(Arc::new(stream.page().clone()), false))
        .map_err(std::io::Error::other)?;
    thread::spawn(move || {
        stream.follow(&following, changes, |update| {
            proxy.send(match update {
                Live::Page(page) => Update::Snapshot(Arc::new(page), false),
                Live::Text(text) => Update::Text(text),
                Live::Offline => Update::Offline,
                Live::Revoked => Update::Failed {
                    navigation: false,
                    retry: None,
                    error: dux_client::connection::Revoked.to_string(),
                },
                Live::Selected(Ok(page)) => Update::Snapshot(Arc::new(page), true),
                Live::Selected(Err(error)) => Update::Failed {
                    navigation: true,
                    retry: None,
                    error: error.to_string(),
                },
            })?;
            Ok(())
        });
    });
    let proxy = app.proxy();
    thread::spawn(move || deliver(&target, directory.as_deref(), queue, select, &proxy));
    app.run()
}

fn deliver(
    target: &dux_client::connection::Target,
    directory: Option<&Path>,
    queue: mpsc::Receiver<Command>,
    select: mpsc::SyncSender<Selection>,
    proxy: &AppProxy,
) {
    for command in queue {
        let navigation = matches!(command, Command::Switch(_) | Command::Focus { .. });
        let mut retry = None;
        let result = target.client();
        let sent = match command {
            Command::Cancel(space, id, input) => result
                .and_then(|client| client.chat(space).cancel(id, &input))
                .map(|_| ()),
            Command::Resume(space, id, input) => result
                .and_then(|client| client.chat(space).resume(id, &input))
                .map(|_| ()),
            Command::SelectModel(model) => result.and_then(|client| client.select_model(&model)),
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
                result.and_then(|client| {
                    if directory.is_none() {
                        client.turn(
                            space,
                            &dux_protocol::Turn {
                                request_id: prompt.request_id,
                                reply_to: prompt.reply_to,
                                attention: prompt.attention,
                                text: prompt.text,
                            },
                        )?;
                    } else {
                        client.chat(space).send(&prompt)?;
                    }
                    Ok(())
                })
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
            Command::Decide { decision, .. } if directory.is_none() => result
                .and_then(|client| client.answer_personal(decision))
                .map(|_| ()),
            Command::Decide { id, decision } => result
                .and_then(|client| client.answer(id, decision))
                .map(|_| ()),
            Command::Switch(name) => result.and_then(|client| {
                let space = match directory {
                    Some(path) => client.open_space(path, &name)?,
                    None => client.personal_space(&name)?,
                }
                .id;
                select.try_send(Selection { space, focus: None })?;
                Ok(())
            }),
            Command::Focus { space, id } => select
                .try_send(Selection { space, focus: id })
                .map_err(Into::into),
        };
        if sent.is_ok()
            && directory.is_none()
            && let Some(message) = &retry
            && proxy.send(Update::Accepted(message.clone())).is_err()
        {
            return;
        }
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
