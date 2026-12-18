//! Shared desktop and terminal subscription. Commands stay on their own
//! connection so a disconnected reader never replays a user action.
mod page;
pub use page::Text;

use crate::{Client, Result, live::Live};
use dux_protocol::{RunId, SpaceSnapshot};
use page::State;
use std::{
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::Duration,
};

pub struct Workspace {
    client: Client,
    live: Live,
    state: State,
}

pub struct Selection {
    pub space: i64,
    pub focus: Option<RunId>,
}

pub enum Update {
    Page(SpaceSnapshot),
    Text(Vec<Text>),
    Selected(Result<SpaceSnapshot>),
    Offline,
    Revoked,
}

impl Client {
    pub fn workspace(self, space: i64) -> Result<Workspace> {
        if let Err(error) = self.recover_turns() {
            eprintln!("Could not restore pending messages: {error}");
        }
        let live = self.subscribe(space, None, true)?;
        let state = State::load(&self, live.view(), None, None)?;
        Ok(Workspace {
            client: self,
            live,
            state,
        })
    }
}

impl Workspace {
    pub fn target(&self) -> crate::connection::Target {
        self.client.target()
    }

    pub fn page(&self) -> &SpaceSnapshot {
        &self.state.page
    }

    fn select(&mut self, selection: Selection) -> Result<SpaceSnapshot> {
        if selection.space != self.live.view().focus {
            self.live.select(selection.space)?;
        }
        self.state = State::load(&self.client, self.live.view(), selection.focus, None)?;
        Ok(self.page().clone())
    }

    fn refresh(&mut self, reconnect: bool) -> Result<Option<Update>> {
        let view = self.live.view();
        let mut changed = reconnect;
        if view.cursor.epoch != self.state.epoch || self.live.revision > Some(self.state.revision) {
            self.state = State::load(&self.client, view, self.page().focus, Some(&self.state))?;
            changed = true;
        }
        if self
            .page()
            .names
            .iter()
            .ne(view.spaces.iter().map(|s| &s.name))
        {
            self.state.page.names = view.spaces.iter().map(|s| s.name.clone()).collect();
            changed = true;
        }
        let Some(text) = self.state.append(&view.active) else {
            self.state = State::load(&self.client, view, self.page().focus, None)?;
            return Ok(Some(Update::Page(self.page().clone())));
        };
        Ok(if changed {
            Some(Update::Page(self.page().clone()))
        } else if text.is_empty() {
            None
        } else {
            Some(Update::Text(text))
        })
    }

    fn reconnect(&mut self, _home: &Path) -> Result<Option<Update>> {
        let client = self.client.target.reconnect()?;
        if let Err(error) = client.recover_turns() {
            eprintln!("Could not restore pending messages: {error}");
        }
        let space = self.page().space.id;
        let cached = (space == self.live.view().focus).then(|| self.live.view().clone());
        self.live = client.subscribe(space, cached, true)?;
        self.client = client;
        self.refresh(true)
    }

    /// Run on the client's reader thread. Socket timeouts only check for
    /// local navigation or shutdown, with no network traffic while idle.
    pub fn follow(
        mut self,
        home: &Path,
        changes: Receiver<Selection>,
        mut emit: impl FnMut(Update) -> Result<()>,
    ) {
        let mut retry = None;
        let mut delay_ms = 200;
        loop {
            let result = if let Some(delay) = retry {
                match changes.recv_timeout(delay) {
                    Err(RecvTimeoutError::Disconnected) => return,
                    Ok(_) if emit(Update::Selected(Err("Reconnecting to dux".into()))).is_err() => {
                        return;
                    }
                    Ok(_) | Err(RecvTimeoutError::Timeout) => (),
                }
                self.reconnect(home)
            } else {
                match changes.try_recv() {
                    Ok(selection) => {
                        let result = self.select(selection);
                        let failed = result.is_err();
                        if emit(Update::Selected(result)).is_err() {
                            return;
                        }
                        if failed {
                            self.reconnect(home)
                        } else {
                            continue;
                        }
                    }
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => match self.live.poll_work() {
                        Ok(None) => continue,
                        Ok(Some(_)) => self.refresh(false),
                        Err(error) => Err(error),
                    },
                }
            };
            match result {
                Ok(update) => {
                    retry = None;
                    delay_ms = 200;
                    if let Some(update) = update
                        && emit(update).is_err()
                    {
                        return;
                    }
                }
                Err(error) if error.is::<crate::connection::Revoked>() => {
                    if emit(Update::Revoked).is_err() {
                        return;
                    }
                    return;
                }
                Err(_) => {
                    if retry.is_none() && emit(Update::Offline).is_err() {
                        return;
                    }
                    retry = Some(Duration::from_millis(delay_ms));
                    delay_ms = (delay_ms * 2).min(10000);
                }
            }
        }
    }
}
