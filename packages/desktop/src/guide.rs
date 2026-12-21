//! The first run: connect ChatGPT, choose a folder and decide when dux asks.
use super::{Command, Result, State, TextEdit, Tx, Work};
use crate::session::{Answer, Link};
use dux_protocol::{Account, AccountState, Approvals, Profile, Repositories, device::Access};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    sync::mpsc::{self, SyncSender},
};
use uuid::Uuid;

const FILE: &str = "desktop-guide";

/// How far this computer's user got. Only someone who went through the guide sees the note
/// about Work, so people who already know dux are left alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Progress {
    #[default]
    New,
    Started,
    Done,
}

impl Progress {
    pub fn load(home: &Path) -> io::Result<Self> {
        let file = match fs::File::open(home.join(FILE)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Self::New),
            result => result?,
        };
        let mut value = String::new();
        file.take(32).read_to_string(&mut value)?;
        match value.trim() {
            "started" => Ok(Self::Started),
            "done" => Ok(Self::Done),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unknown progress",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    /// Connect ChatGPT, here or on the server this window is paired with.
    #[default]
    Start,
    /// The sign-in page is open in a browser.
    Browser,
    /// Signed in without the permission to use the plan.
    Plan,
    Folder,
    Approvals,
}

#[derive(Default)]
pub struct Guide {
    pub step: Step,
    pub link: Option<Link>,
    pub pasting: bool,
    pub address: TextEdit,
    pub copied: bool,
    pub email: Option<String>,
    /// Suggestions, once the server has looked for them.
    pub repositories: Option<Vec<String>>,
    pub folder: Option<String>,
    pub approvals: Approvals,
    asked: bool,
    /// Tells the current sign-in from one the user gave up on.
    pub attempt: Uuid,
    answers: Option<SyncSender<Answer>>,
}

impl Guide {
    fn answer(&self, answer: Answer) -> bool {
        self.answers
            .as_ref()
            .is_some_and(|answers| answers.try_send(answer).is_ok())
    }
}

impl State {
    /// Shows a new user the guide, and anyone else their conversations.
    pub fn greet(&mut self, profile: &Profile) {
        self.signed_out = profile.account == AccountState::SetupRequired;
        match Progress::load(&self.home) {
            Ok(progress) => self.progress = progress,
            Err(error) => {
                self.progress = Progress::Done;
                self.error = Some(format!("Could not read {FILE}. {error}"));
            }
        }
        if self.untouched() && (self.signed_out || self.can_set_up()) {
            self.guide = Some(Guide {
                step: if self.signed_out {
                    Step::Start
                } else {
                    Step::Folder
                },
                approvals: profile.approvals,
                ..Guide::default()
            });
        }
    }

    /// Nothing was said and no Space was added, so there is nothing to return to.
    fn untouched(&self) -> bool {
        let page = &self.page;
        page.entries.is_empty()
            && page.messages.is_empty()
            && page.tasks.is_empty()
            && page.folder.is_none()
            && page.spaces.iter().all(|space| space.name == "Main")
    }

    /// Folders and approvals belong to someone who may approve actions.
    fn can_set_up(&self) -> bool {
        let access = self.connection.active().map(|paired| paired.device.access);
        self.progress == Progress::New && access.is_none_or(|access| access == Access::Approve)
    }

    pub fn has_conversations(&self) -> bool {
        !self.untouched()
    }

    pub fn open_guide(&mut self) {
        self.menu = None;
        self.error = None;
        self.guide = Some(Guide::default());
    }

    pub fn leave_guide(&mut self) {
        self.guide = None;
        self.error = None;
        self.panel_closed = false;
        self.focus_input = true;
    }

    pub fn finish_guide(&mut self) {
        self.leave_guide();
        if self.progress == Progress::New {
            self.remember(Progress::Started);
        }
    }

    pub fn remember(&mut self, progress: Progress) {
        self.progress = progress;
        let value = match progress {
            Progress::New => return,
            Progress::Started => "started",
            Progress::Done => "done",
        };
        if let Err(error) = crate::appearance::store(&self.home, FILE, value) {
            self.error = Some(format!("Could not save {FILE}. {error}"));
        }
    }

    pub fn sign_in(&mut self) {
        let attempt = Uuid::new_v4();
        let (send, answers) = mpsc::sync_channel(4);
        if !self.request(Command::Login(attempt, answers)) {
            return;
        }
        if let Some(guide) = &mut self.guide {
            guide.step = Step::Browser;
            guide.link = None;
            guide.pasting = false;
            guide.address.clear();
            guide.copied = false;
            guide.attempt = attempt;
            guide.answers = Some(send);
        }
    }

    /// Asks a server where the user signed in with a command.
    pub fn check_account(&mut self) {
        let attempt = Uuid::new_v4();
        if self.request(Command::Account(attempt))
            && let Some(guide) = &mut self.guide
        {
            guide.attempt = attempt;
        }
    }

    /// Closing the channel cancels the sign-in on the server.
    pub fn cancel_sign_in(&mut self) {
        self.error = None;
        if let Some(guide) = &mut self.guide {
            guide.step = Step::Start;
            guide.answers = None;
            guide.attempt = Uuid::nil();
        }
    }

    pub fn reopen_page(&mut self) {
        if let Some(guide) = &self.guide {
            guide.answer(Answer::Open);
        }
    }

    pub fn paste_address(&mut self, _: &mut Tx) {
        if let Some(guide) = &mut self.guide {
            let address = guide.address.text.trim().to_owned();
            if !address.is_empty() && guide.answer(Answer::Paste(address)) {
                guide.address.clear();
            }
        }
    }

    pub fn received_link(&mut self, attempt: Uuid, link: Link) {
        if let Some(guide) = &mut self.guide
            && guide.attempt == attempt
        {
            // With no browser here, the page ends on another computer and has to come back.
            guide.pasting |= !link.opened;
            guide.link = Some(link);
        }
    }

    pub fn signed_in(&mut self, attempt: Uuid, result: Result<Account>) {
        let connected = matches!(
            result,
            Ok(Account::Connected {
                plan_enabled: true,
                ..
            })
        );
        self.signed_out &= !connected;
        let new_user = self.untouched() && self.can_set_up();
        let remote = self.connection.active().is_some();
        let Some(guide) = self.guide.as_mut().filter(|g| g.attempt == attempt) else {
            return;
        };
        guide.answers = None;
        self.error = None;
        match result {
            Err(error) => {
                guide.step = Step::Start;
                self.error = Some(error.to_string());
            }
            Ok(Account::SignedOut) => {
                guide.step = Step::Start;
                self.error = Some("dux is still signed out there.".into());
            }
            Ok(Account::Connected {
                plan_enabled: false,
                ..
            }) if remote => {
                self.error = Some(
                    "ChatGPT did not let dux use your plan. Run the command again and leave that permission on.".into(),
                );
            }
            Ok(Account::Connected {
                plan_enabled: false,
                ..
            }) => guide.step = Step::Plan,
            Ok(Account::Connected { email, .. }) if new_user => {
                guide.email = email;
                guide.step = Step::Folder;
            }
            Ok(Account::Connected { .. }) => self.finish_guide(),
        }
    }

    /// Asks once for suggestions. A busy queue leaves the question for the next frame.
    pub fn load_repositories(&mut self) {
        if let Some(guide) = &mut self.guide
            && guide.step == Step::Folder
            && !guide.asked
            && let Some(session) = &self.session
        {
            guide.asked = session.commands.try_send(Command::Repositories).is_ok();
        }
    }

    /// Without suggestions the user can still browse, so a failed search only ends the wait.
    pub fn suggest(&mut self, found: Result<Repositories>) {
        if let Some(guide) = &mut self.guide {
            let mut folders = match found {
                Ok(found) => found.folders,
                Err(error) => {
                    eprintln!("Could not look for repositories: {error}");
                    Vec::new()
                }
            };
            if let Some(chosen) = &guide.folder {
                folders.retain(|folder| folder != chosen);
                folders.insert(0, chosen.clone());
            } else {
                guide.folder = folders.first().cloned();
            }
            guide.repositories = Some(folders);
        }
    }

    pub fn choose_folder(&mut self, folder: String) {
        if let Some(guide) = &mut self.guide {
            let folders = guide.repositories.get_or_insert_default();
            if !folders.contains(&folder) {
                folders.insert(0, folder.clone());
            }
            guide.folder = Some(folder);
        }
    }

    pub fn show_step(&mut self, step: Step) {
        self.error = None;
        if let Some(guide) = &mut self.guide {
            guide.step = step;
        }
    }

    /// Saves when dux asks, then opens the project. The guide closes once the project is here.
    pub fn begin(&mut self) {
        if let Some(guide) = &self.guide
            && let Some(folder) = &guide.folder
        {
            let command = Command::Begin(folder.into(), guide.approvals);
            self.post(command);
        }
    }

    pub fn connect_server(&mut self) {
        self.error = None;
        self.work = Some(Work::Connection);
    }
}
