use crate::{Client, Result, State, Work};
use dux_client::{
    connection::{self, Pairing},
    workspace::Workspace,
};
use dux_protocol::{AccountState, Profile, Space, SpaceSnapshot};
use rune::{TextEdit, Waker};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Default)]
pub struct Connection {
    pub host: TextEdit,
    pub hosts: Vec<String>,
    pub saved: Option<Pairing>,
    pub error: Option<String>,
    pub install: bool,
    pub revoked: bool,
    pub wake: Option<Waker>,
    pub startup: Option<String>,
    loading: Option<Receiver<Result<Loaded>>>,
}

struct Loaded {
    stream: Workspace,
    profile: Profile,
    pairing: Option<Pairing>,
}

impl Connection {
    pub fn busy(&self) -> bool {
        self.loading.is_some()
    }

    pub fn active(&self) -> Option<&Pairing> {
        self.saved.as_ref().filter(|s| s.connected)
    }

    pub fn load(&mut self, home: &std::path::Path) -> Result<()> {
        self.hosts = connection::hosts();
        self.saved = connection::saved(home)?;
        if let Some(pairing) = &self.saved {
            self.host = TextEdit::new(&pairing.host);
        }
        Ok(())
    }
}

impl State {
    pub fn starting(home: PathBuf, name: String) -> Result<Self> {
        let mut state = Self::new(
            home,
            SpaceSnapshot {
                sequence: 0,
                messages: vec![],
                tasks: vec![],
                names: vec![],
                spaces: vec![],
                entries: vec![],
                space: Space {
                    id: 0,
                    name: String::new(),
                },
                focus: None,
                previous: None,
                next: None,
                needs_you: vec![],
                folder: None,
            },
        );
        state.connection.load(&state.home)?;
        state.connection.startup = Some(name);
        state.personal = true;
        state.focus_input = false;
        Ok(state)
    }

    pub fn has_drafts(&self) -> bool {
        !self.input.text.is_empty() || self.drafts.values().any(|d| !d.text.is_empty())
    }

    pub fn connect(&mut self) {
        self.change_connection(false, None);
    }

    pub fn disconnect(&mut self) {
        self.change_connection(true, None);
    }

    pub fn change_connection(&mut self, local: bool, startup: Option<String>) {
        if self.connection.busy() {
            return;
        }
        if self.pending || self.has_drafts() {
            self.connection.error =
                Some("Finish or clear your drafts before switching computers.".into());
            return;
        }
        let Some(wake) = self.connection.wake.clone() else {
            return;
        };
        let host = self.connection.host.text.trim().to_owned();
        let install = self.connection.install;
        let saved = self.connection.saved.clone();
        let revoked = self.connection.revoked;
        self.connection.error = None;
        let home = self.home.clone();
        let (send, receive) = mpsc::sync_channel(1);
        self.connection.loading = Some(receive);
        thread::spawn(move || {
            let open = || -> Result<Loaded> {
                let client = if local {
                    let status =
                        std::process::Command::new(std::env::current_exe()?.with_file_name("dux"))
                            .args(["connection", "local"])
                            .status()?;
                    if !status.success() {
                        return Err("Couldn’t open dux on this computer.".into());
                    }
                    Client::local(&home)?
                } else {
                    match saved {
                        Some(pairing) if pairing.host == host && !revoked => {
                            connection::resume(&home, pairing, install)?
                        }
                        previous => {
                            let (name, access) =
                                connection::device_defaults(previous.as_ref(), &host);
                            connection::pair(&home, &host, name, access, install)?
                        }
                    }
                };
                let pairing = if local {
                    connection::saved(&home)?.filter(|s| !s.connected)
                } else {
                    client.target().pairing().cloned()
                };
                let profile = client.verified_profile()?;
                let space = match startup.as_deref() {
                    None | Some("Main") => profile.main_space_id,
                    Some(name) => client.personal_space(name)?.id,
                };
                Ok(Loaded {
                    stream: client.workspace(space)?,
                    pairing,
                    profile,
                })
            };
            if send.send(open()).is_ok() {
                wake();
            }
        });
    }

    pub fn poll_connection(&mut self) -> bool {
        let Some(loading) = &self.connection.loading else {
            return false;
        };
        let result = match loading.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Connection interrupted. Try again.".into())
            }
        };
        self.connection.loading = None;
        match result {
            Err(error) => {
                self.connection.install = error.is::<connection::InstallRequired>();
                self.connection.revoked |= error.is::<connection::Revoked>();
                self.connection.error = Some(error.to_string());
                self.open_work(Work::Connection);
            }
            Ok(loaded) => {
                let mut next = Self::new(self.home.clone(), loaded.stream.page().clone());
                next.personal = true;
                next.scheme = self.scheme;
                next.setup_required = loaded.profile.account == AccountState::SetupRequired;
                next.model = Some(loaded.profile.model);
                next.stream = Some(loaded.stream);
                next.connection.hosts = std::mem::take(&mut self.connection.hosts);
                next.connection.saved = loaded.pairing;
                if let Some(pairing) = &next.connection.saved {
                    next.connection.host = TextEdit::new(&pairing.host);
                }
                if let Some(wake) = self.connection.wake.take() {
                    next.setup(wake);
                }
                *self = next;
            }
        }
        true
    }
}
