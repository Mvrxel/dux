//! Picking a folder on the server by browsing it. The window may run on another computer,
//! so every listing comes from the server.
use super::{Command, Key, KeyEvent, Result, State, TextEdit, Tx};
use dux_protocol::Listing;

const SHOWN: usize = 200;

#[derive(Clone, Copy, PartialEq)]
pub enum Goal {
    /// Open the folder as a project.
    Project,
    /// Move this space to the folder.
    Space(i64),
    /// Pick the first project. The guide opens it after one more question.
    Guide,
}

pub struct Browser {
    pub goal: Goal,
    pub path: TextEdit,
    pub index: Option<usize>,
    start: String,
    sent: Option<String>,
    loaded: Option<(String, std::result::Result<Listing, String>)>,
}

/// Where a new space goes.
#[derive(Clone, PartialEq)]
pub enum Adding {
    Loose,
    Project(String),
}

fn split(text: &str) -> (&str, &str) {
    match text.rfind('/') {
        Some(slash) => text.split_at(slash + 1),
        None => ("~/", if text == "~" { "" } else { text }),
    }
}

/// The folder that contains `path`, written with a trailing slash.
fn parent(path: &str) -> Option<&str> {
    let path = path.strip_suffix('/')?;
    path.rfind('/').map(|slash| path.split_at(slash + 1).0)
}

impl Browser {
    pub fn new(goal: Goal, start: String) -> Self {
        Self {
            goal,
            path: TextEdit::new(&start),
            index: None,
            start,
            sent: None,
            loaded: None,
        }
    }

    fn directory(&self) -> &str {
        split(&self.path.text).0
    }

    pub fn filter(&self) -> &str {
        split(&self.path.text).1
    }

    /// The reply for the folder in the path field, once it arrives.
    pub fn listing(&self) -> Option<std::result::Result<&Listing, &str>> {
        let (path, result) = self.loaded.as_ref()?;
        (path == self.directory()).then(|| result.as_ref().map_err(String::as_str))
    }

    /// Matching folders and whether some were left out. Names that start with the filter
    /// come first. Hidden folders appear once the filter starts with a dot.
    pub fn matches(&self) -> (Vec<&str>, bool) {
        let Some(Ok(listing)) = self.listing() else {
            return (Vec::new(), false);
        };
        let filter = self.filter().to_lowercase();
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for name in &listing.folders {
            if name.starts_with('.') && !filter.starts_with('.') {
                continue;
            }
            let lower = name.to_lowercase();
            if lower.starts_with(&filter) {
                first.push(name.as_str());
            } else if lower.contains(&filter) {
                rest.push(name.as_str());
            }
        }
        first.append(&mut rest);
        let partial = listing.partial || first.len() > SHOWN;
        first.truncate(SHOWN);
        (first, partial)
    }

    fn highlighted(&self) -> Option<&str> {
        self.matches().0.get(self.index?).copied()
    }

    /// The full path that the confirm button uses.
    pub fn target(&self) -> Option<String> {
        let base = &self.listing()?.ok()?.directory;
        if let Some(name) = self.highlighted() {
            return Some(format!("{}/{name}", base.trim_end_matches('/')));
        }
        self.filter().is_empty().then(|| base.clone())
    }

    pub fn above(&self) -> Option<String> {
        match self.directory() {
            "~/" => parent(&format!("{}/", self.listing()?.ok()?.directory)).map(Into::into),
            path => parent(path).map(Into::into),
        }
    }

    fn go(&mut self, path: String) {
        self.path = TextEdit::new(path);
        self.index = None;
    }

    pub fn receive(&mut self, path: String, result: Result<Listing>) {
        if self.sent.as_ref() == Some(&path) {
            self.loaded = Some((path, result.map_err(|e| e.to_string())));
            self.highlight();
        }
    }

    fn highlight(&mut self) {
        self.index = (!self.filter().is_empty() && !self.matches().0.is_empty()).then_some(0);
    }
}

impl State {
    pub fn browse(&mut self, goal: Goal, tx: &mut Tx) {
        let folder = match goal {
            Goal::Space(_) => self.page.folder.as_deref(),
            Goal::Project | Goal::Guide => None,
        };
        let start = folder
            .and_then(|f| parent(&format!("{f}/")).map(str::to_owned))
            .unwrap_or_else(|| "~/".into());
        self.error = None;
        self.menu = None;
        self.spaces_open = false;
        self.browser = Some(Browser::new(goal, start));
        tx.focus("folder-path", false);
    }

    pub fn close_browser(&mut self, tx: &mut Tx) {
        self.browser = None;
        self.error = None;
        tx.focus("composer", false);
    }

    /// Asks for the folder on screen. While one request is on its way, the newest path waits.
    pub fn load_folders(&mut self) {
        if let Some(browser) = &mut self.browser
            && let Some(session) = &self.session
        {
            let path = browser.directory();
            if browser.sent.as_deref() != Some(path)
                && session.folders.try_send(path.to_owned()).is_ok()
            {
                browser.sent = Some(path.to_owned());
            }
        }
    }

    pub fn browser_edited(&mut self, _: &mut Tx) {
        self.error = None;
        if let Some(browser) = &mut self.browser {
            browser.highlight();
        }
    }

    pub fn enter_folder(&mut self, path: String, tx: &mut Tx) {
        self.error = None;
        if let Some(browser) = &mut self.browser {
            browser.go(path);
            tx.focus("folder-path", false);
        }
    }

    pub fn enter_named(&mut self, name: &str, tx: &mut Tx) {
        if let Some(browser) = &self.browser {
            self.enter_folder(format!("{}{name}/", browser.directory()), tx);
        }
    }

    /// Enter opens the highlighted folder. With none highlighted it confirms the folder
    /// the user went to, never the one where browsing started.
    pub fn submit_folder(&mut self, tx: &mut Tx) {
        let Some(browser) = &self.browser else {
            return;
        };
        if let Some(name) = browser.highlighted().map(str::to_owned) {
            self.enter_named(&name, tx);
        } else if !browser.filter().is_empty() {
            let name = browser.filter().to_owned();
            self.enter_named(&name, tx);
        } else if browser.path.text != browser.start {
            self.use_folder(tx);
        }
    }

    pub fn use_folder(&mut self, _: &mut Tx) {
        if let Some(browser) = &self.browser
            && let Some(path) = browser.target()
        {
            match browser.goal {
                Goal::Project => self.post(Command::Project(path.into(), None)),
                Goal::Space(space) => self.post(Command::Folder(space, Some(path.into()))),
                Goal::Guide => {
                    self.browser = None;
                    self.choose_folder(path);
                }
            }
        }
    }

    pub fn folder_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.key == Key::Enter && event.mods.cmd {
            self.use_folder(tx);
            return true;
        }
        let Some(browser) = &mut self.browser else {
            return false;
        };
        let count = browser.matches().0.len();
        match event.key {
            Key::Tab if !event.mods.shift && browser.index.is_some() => {
                self.submit_folder(tx);
                return true;
            }
            Key::Down if count > 0 => {
                browser.index = Some(browser.index.map_or(0, |i| (i + 1) % count));
            }
            Key::Up if count > 0 => {
                browser.index = Some(
                    browser
                        .index
                        .and_then(|i| i.checked_sub(1))
                        .unwrap_or(count - 1),
                );
            }
            _ => return false,
        }
        if let Some(index) = browser.index {
            tx.scroll_into_view(format!("folder-{index}"));
        }
        true
    }

    pub fn add_space(&mut self, place: Adding, tx: &mut Tx) {
        self.new_name.clear();
        self.error = None;
        if let Adding::Project(folder) = &place {
            self.collapsed.remove(folder);
        }
        self.adding = Some(place);
        tx.focus("new-name", false);
    }

    pub fn submit_space(&mut self, _: &mut Tx) {
        let name = self.new_name.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        match self.adding.clone() {
            Some(Adding::Project(folder)) => {
                self.post(Command::Project(folder.into(), Some(name)));
            }
            Some(Adding::Loose) => self.post(Command::Create(name)),
            None => (),
        }
    }
}
