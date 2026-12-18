use super::{Command, Key, KeyEvent, RunId, State, TextEdit, Tx, Work};
use dux_protocol::Model;

pub(super) fn is_command(text: &str) -> bool {
    text.starts_with('/') && !text.starts_with("//")
}

pub enum Catalog {
    Idle,
    Loading,
    Ready(Vec<Model>),
    Unavailable(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Commands(usize),
    Models,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Model,
    Work,
    Focus,
    Latest,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Model => "/model",
            Self::Work => "/work",
            Self::Focus => "/focus",
            Self::Latest => "/latest",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Model => "Choose a model",
            Self::Work => "View tasks",
            Self::Focus => "Open a run by number",
            Self::Latest => "Back to latest",
        }
    }
}

impl State {
    pub fn model_label(&self) -> &str {
        let Some(slug) = self.model.as_deref() else {
            return "Local";
        };
        if let Catalog::Ready(models) = &self.catalog
            && let Some(found) = models.iter().find(|m| m.slug == slug)
        {
            return &found.display_name;
        }
        slug
    }

    pub fn close_menu(&mut self, tx: &mut Tx) {
        if matches!(self.menu, Some(Menu::Commands(_))) && self.input.text == "/" {
            self.input.clear();
        }
        let focus = if self.menu == Some(Menu::Models) {
            "model"
        } else {
            "composer"
        };
        self.menu = None;
        tx.focus(focus, false);
    }

    pub fn open_models(&mut self) {
        self.open_work(Work::Details);
        self.menu = Some(Menu::Models);
        if matches!(self.catalog, Catalog::Loading) {
            return;
        }
        self.catalog = if self
            .session
            .as_ref()
            .is_some_and(|s| s.models.try_send(()).is_ok())
        {
            Catalog::Loading
        } else {
            Catalog::Unavailable("Could not request the model list.".into())
        };
    }

    pub fn choose_model(&mut self, slug: Option<String>, tx: &mut Tx) {
        if self.personal {
            let Some(name) = &slug else {
                self.error = Some("Open a project to use local tasks.".into());
                return;
            };
            self.post(crate::Command::Model(name.clone()));
        }
        self.model = slug;
        self.error = None;
        self.close_menu(tx);
        self.close_work();
        tx.focus("composer", false);
    }

    fn available(&self) -> impl Iterator<Item = Action> {
        [Action::Model, Action::Work, Action::Focus, Action::Latest]
            .into_iter()
            .filter(|action| match action {
                Action::Model => !self.steering(),
                Action::Latest => self.page.focus.is_some(),
                Action::Focus | Action::Work => true,
            })
    }

    fn prefix(&self) -> Option<&str> {
        let text = self.input.text.as_str();
        (is_command(text) && self.available().any(|a| a.name().starts_with(text))).then_some(text)
    }

    pub fn commands(&self) -> impl Iterator<Item = Action> {
        let prefix = self.prefix();
        self.available().filter(move |action| match prefix {
            Some(query) => action.name().starts_with(query),
            None => *action != Action::Focus || self.input.text.is_empty(),
        })
    }

    fn command_at(&self, index: usize) -> Option<Action> {
        self.commands().nth(index)
    }

    pub fn toggle_commands(&mut self, tx: &mut Tx) {
        if matches!(self.menu, Some(Menu::Commands(_))) {
            self.close_menu(tx);
            return;
        }
        if self.input.text.is_empty() {
            self.input = TextEdit::new("/");
        }
        self.menu = Some(Menu::Commands(0));
        tx.focus("composer", false);
    }

    pub fn edited(&mut self, _: &mut Tx) {
        self.begin_draft();
        self.menu = self.prefix().map(|_| Menu::Commands(0));
    }

    pub fn command_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(Menu::Commands(index)) = self.menu else {
            return false;
        };
        let count = self.commands().count();
        let selected = match event.key {
            Key::Escape => {
                self.close_menu(tx);
                return true;
            }
            Key::Up if count > 0 => index.checked_sub(1).unwrap_or(count - 1),
            Key::Down if count > 0 => (index + 1) % count,
            Key::Tab if !event.mods.shift => {
                if let Some(action) = self.command_at(index) {
                    self.choose_command(action, tx);
                }
                return true;
            }
            _ => return false,
        };
        self.menu = Some(Menu::Commands(selected));
        true
    }

    pub fn choose_command(&mut self, action: Action, tx: &mut Tx) {
        self.close_menu(tx);
        self.error = None;
        if self.prefix().is_some() {
            self.input.clear();
        }
        match action {
            Action::Model => self.open_models(),
            Action::Work => self.open_work(Work::Tasks),
            Action::Focus => self.input = TextEdit::new("/focus "),
            Action::Latest => self.post(Command::Browse(self.page.space.id, None)),
        }
    }

    pub fn submit_command(&mut self, tx: &mut Tx) -> bool {
        if let Some(Menu::Commands(index)) = self.menu
            && let Some(action) = self.command_at(index)
        {
            self.choose_command(action, tx);
            return true;
        }
        let text = self.input.text.trim();
        if !is_command(text) {
            return false;
        }
        let (name, value) = text.split_once(' ').unwrap_or((text, ""));
        let value = value.trim();
        self.error = None;
        match (name, value) {
            ("/model" | "/models", "") if !self.steering() => {
                self.input.clear();
                self.choose_command(Action::Model, tx)
            }
            ("/model", slug) if !self.steering() && !slug.contains(char::is_whitespace) => {
                let model = (slug != "off").then(|| slug.to_owned());
                self.input.clear();
                self.choose_model(model, tx);
            }
            ("/runs" | "/work", "") => {
                self.input.clear();
                self.choose_command(Action::Work, tx)
            }
            ("/latest", "") => {
                self.input.clear();
                self.choose_command(Action::Latest, tx)
            }
            ("/focus", number) => {
                let Some(id) = number.parse::<i64>().ok().filter(|n| *n > 0) else {
                    self.error = Some("Enter a run number, for example /focus 2.".into());
                    return true;
                };
                self.input.clear();
                self.post(Command::Browse(self.page.space.id, Some(RunId(id))));
            }
            _ => {
                self.error =
                    Some("Unknown command. Type / for commands or // for a literal slash.".into())
            }
        }
        true
    }
}
