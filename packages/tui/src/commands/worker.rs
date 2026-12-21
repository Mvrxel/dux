//! A thread that runs the palette's account, skill and Code Mode commands against the server.

use super::code;
use dux_client::{chatgpt, connection::Target};
use opentui::prelude::AppProxy;
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Login,
    Status,
    Models,
    Skills(i64),
    Code(i64, Option<dux_protocol::RunId>, String),
    Logout,
    Redirect(String),
    Cancel,
}

pub(crate) enum Reply {
    Waiting { url: String, hint: String },
    Notice(String),
    Done(String),
}

pub(crate) fn run(proxy: AppProxy, target: Target, commands: Receiver<Command>) {
    thread::spawn(move || {
        while let Ok(command) = commands.recv() {
            if matches!(command, Command::Cancel | Command::Redirect(_)) {
                continue;
            }
            let response = match perform(&proxy, &target, &commands, command) {
                Ok(text) => text,
                Err(error) => error.to_string(),
            };
            if proxy.send(Reply::Done(response)).is_err() {
                break;
            }
        }
    });
}

fn perform(
    proxy: &AppProxy,
    target: &Target,
    commands: &Receiver<Command>,
    command: Command,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let client = target.client()?;
    match command {
        Command::Status => return Ok(client.account()?.to_string()),
        Command::Models => return Ok(chatgpt::model_list(&client.models()?)),
        Command::Code(space, run, text) => return code::perform(&client, space, run, &text),
        Command::Skills(space) => {
            let skills = client.chat(space).skills()?;
            if skills.is_empty() {
                return Ok("No skills found in .agents/skills.".to_owned());
            }
            let mut lines = vec!["Select with /skill NAME. Clear with /skill off.".to_owned()];
            lines.extend(
                skills
                    .iter()
                    .map(|s| format!("{}  ·  {}", s.name, s.description)),
            );
            return Ok(lines.join("\n"));
        }
        Command::Logout => return Ok(client.logout()?.to_string()),
        Command::Login => (),
        Command::Cancel | Command::Redirect(_) => return Err("No pending sign-in.".into()),
    }
    let login = client.login()?;
    let hint = match chatgpt::open_browser(&login) {
        Ok(true) => "Continue with ChatGPT in your browser.".to_owned(),
        Ok(false) => "Open the link below in your browser to continue.".to_owned(),
        Err(error) => format!("Cannot launch the browser ({error}). Open the link below."),
    };
    proxy.send(Reply::Waiting {
        url: login.url,
        hint,
    })?;
    loop {
        if let Some(account) = client.login_result(login.id)? {
            return Ok(account.to_string());
        }
        match commands.recv_timeout(Duration::from_millis(500)) {
            Ok(Command::Redirect(url)) => {
                if let Err(error) = client.submit_redirect(login.id, url) {
                    proxy.send(Reply::Notice(error.to_string()))?;
                }
            }
            Err(RecvTimeoutError::Timeout) => (),
            _ => {
                client.cancel_login(login.id)?;
                return Ok("Sign-in cancelled.".into());
            }
        }
    }
}
