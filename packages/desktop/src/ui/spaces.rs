use super::*;
use crate::folders::{Adding, Goal};
use dux_protocol::Listed;

impl State {
    fn open_space(&mut self, id: i64) {
        if self.page.space.id == id {
            self.spaces_open = false;
            self.space_filter.clear();
            self.focus_input = true;
        } else {
            self.post(Command::Browse(id, None));
        }
    }

    fn create_space(&mut self, _: &mut Tx) {
        let name = self.space_filter.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let wanted = name.to_lowercase();
        let mut found = self.page.spaces.iter();
        match found.find(|s| s.name.to_lowercase() == wanted) {
            Some(space) => self.open_space(space.id),
            None if self.folder_query(&wanted) => {}
            None => self.post(Command::Create(name)),
        }
    }

    fn folder_query(&self, query: &str) -> bool {
        query.contains('/')
            || self
                .page
                .spaces
                .iter()
                .filter_map(|space| space.folder.as_deref())
                .any(|folder| folder.to_lowercase().contains(query))
    }

    fn toggle_project(&mut self, folder: &str) {
        if !self.collapsed.remove(folder) {
            self.collapsed.insert(folder.to_owned());
        }
    }
}

struct Project<'a> {
    folder: &'a str,
    name: String,
    spaces: Vec<&'a Listed>,
}

fn is_main(space: &Listed) -> bool {
    space.name == "Main"
}

/// Groups spaces by folder. Two folders with the same name also show the one above them.
fn projects(spaces: &[Listed]) -> Vec<Project<'_>> {
    let mut groups = std::collections::BTreeMap::<&str, Vec<&Listed>>::new();
    for space in spaces.iter().filter(|s| !is_main(s)) {
        if let Some(folder) = &space.folder {
            groups.entry(folder).or_default().push(space);
        }
    }
    fn tail(path: &str, parts: usize) -> String {
        let mut names: Vec<_> = path.rsplit('/').take(parts).collect();
        names.reverse();
        names.join("/")
    }
    let folders: Vec<_> = groups.keys().copied().collect();
    let mut projects: Vec<_> = groups
        .into_iter()
        .map(|(folder, spaces)| {
            let short = tail(folder, 1);
            let shared = folders.iter().filter(|f| tail(f, 1) == short).count() > 1;
            Project {
                folder,
                name: if shared { tail(folder, 2) } else { short },
                spaces,
            }
        })
        .collect();
    projects.sort_by_key(|p| p.name.to_lowercase());
    projects
}

impl Palette {
    fn space_item(&self, s: &State, space: &Listed, nested: bool) -> El {
        let selected = s.page.space.id == space.id;
        let id = space.id;
        // Inside a project the indent already says where a space belongs.
        let image = if nested {
            None
        } else if is_main(space) {
            Some(&HOME)
        } else {
            Some(&TOPIC)
        };
        let mut body = self
            .button(&format!("space-{id}"), &space.name)
            .w_full()
            .h(34.0)
            .pl(if nested { 34.0 } else { 10.0 })
            .pr(10.0)
            .gap(9.0)
            .hover(self.selected);
        if let Some(id) = space.robot {
            body = body.child(robots::sprite(id, 20.0));
        } else if let Some(image) = image {
            body = body.child(icon(image, 15.0).color(self.muted));
        }
        let body = body
            .child(
                self.label(&space.name)
                    .color(if selected { self.ink } else { self.muted })
                    .min_w(0.0)
                    .shrink()
                    .truncate(),
            )
            .child(spacer())
            .on_press(move |s: &mut State| s.open_space(id));
        if selected {
            body.fill(self.selected)
        } else {
            body
        }
    }

    /// The one place that counts what waits for the user. Spaces themselves carry no badges.
    fn needs_you_item(&self, s: &State) -> El {
        let count = s.page.needs_you.len();
        let mut item = self
            .button("needs-you", "Needs you")
            .w_full()
            .h(34.0)
            .px(10.0)
            .gap(9.0)
            .hover(self.selected)
            .child(icon(&BELL, 15.0).color(self.muted))
            .child(self.label("Needs you").color(self.muted))
            .child(spacer())
            .on_press(|s: &mut State| {
                s.spaces_open = false;
                s.open_work(Work::NeedsYou);
            });
        if count > 0 {
            item = item.child(self.note(&count.to_string()));
        }
        item
    }

    fn group_heading(&self, title: &str, add: El) -> El {
        row()
            .w_full()
            .pt(14.0)
            .px(9.0)
            .center_y()
            .child(self.note(title))
            .child(spacer())
            .child(add)
    }

    /// The field for naming a new space, in the place where that space will appear.
    fn new_space(&self, s: &State, nested: bool) -> El {
        let mut block = col().w_full().gap(4.0).child(
            row()
                .w_full()
                .pl(if nested { 24.0 } else { 0.0 })
                .child(
                    self.field().child(
                        text_input(&s.new_name, LABEL)
                            .key("new-name")
                            .label("Name of the new space")
                            .placeholder("Name this space", self.muted)
                            .color(self.ink)
                            .min_w(0.0)
                            .grow(1.0)
                            .on_edit(|s: &mut State| &mut s.new_name)
                            .on_submit(State::submit_space),
                    ),
                )
                .child(
                    self.tool("cancel-space", "Cancel", &CLOSE)
                        .on_press(|s: &mut State| s.adding = None),
                ),
        );
        if let Some(error) = &s.error {
            block = block.child(self.warning(error).px(10.0));
        }
        block
    }

    fn project(&self, s: &State, index: usize, project: &Project, open: bool) -> El {
        let folder = project.folder.to_owned();
        let add = Adding::Project(folder.clone());
        let adding = s.adding.as_ref() == Some(&add);
        let title = self
            .button(&format!("project-{index}"), &project.name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(34.0)
            .px(10.0)
            .gap(9.0)
            .hover(self.selected)
            .expanded(open)
            .help(short_path(project.folder))
            .child(icon(&FOLDER, 15.0).color(self.muted))
            .child(self.label(&project.name).min_w(0.0).shrink().truncate())
            .child(icon(&CHEVRON, 12.0).color(self.muted).rotate(if open {
                0.0
            } else {
                -std::f32::consts::FRAC_PI_2
            }))
            .child(spacer())
            .on_press(move |s: &mut State| s.toggle_project(&folder));
        let mut block = col().w_full().gap(2.0).child(
            row().w_full().center_y().pr(9.0).child(title).child(
                self.tool(
                    &format!("add-to-{index}"),
                    &format!("New space in {}", project.name),
                    &PLUS,
                )
                .help("New space")
                .on_press(move |s: &mut State, tx: &mut Tx| s.add_space(add.clone(), tx)),
            ),
        );
        if open {
            for space in &project.spaces {
                block = block.child(self.space_item(s, space, true));
            }
            if adding {
                block = block.child(self.new_space(s, true));
            }
        }
        block
    }

    fn space_list(&self, s: &State) -> El {
        let query = s.space_filter.text.trim().to_lowercase();
        let matches = |name: &str| name.to_lowercase().contains(&query);
        let mut list = col()
            .key("space-list")
            .w_full()
            .gap(2.0)
            .min_h(0.0)
            .grow(1.0)
            .scroll(ScrollSpec::default());
        if let Some(main) = s.page.spaces.iter().find(|s| is_main(s)) {
            list = list.child(self.space_item(s, main, false));
        }
        list = list.child(self.needs_you_item(s));
        list = list.child(self.new_robot(s));
        list = list.child(
            self.group_heading(
                "Projects",
                self.tool("add-project", "Add a project", &PLUS)
                    .help("Add a project")
                    .on_press(|s: &mut State, tx: &mut Tx| s.browse(Goal::Project, tx)),
            ),
        );
        let all = projects(&s.page.spaces);
        if all.is_empty() {
            list = list.child(
                self.button("first-project", "Choose a project folder")
                    .w_full()
                    .h(34.0)
                    .px(10.0)
                    .gap(9.0)
                    .hover(self.selected)
                    .child(icon(&FOLDER, 15.0).color(self.muted))
                    .child(self.label("Choose a folder…").color(self.muted))
                    .child(spacer())
                    .on_press(|s: &mut State, tx: &mut Tx| s.browse(Goal::Project, tx)),
            );
        }
        for (index, mut project) in all.into_iter().enumerate() {
            if !matches(project.folder)
                && !(query.starts_with("~/") && matches(&short_path(project.folder)))
            {
                project.spaces.retain(|space| matches(&space.name));
                if project.spaces.is_empty() {
                    continue;
                }
            }
            let open = !query.is_empty() || !s.collapsed.contains(project.folder);
            list = list.child(self.project(s, index, &project, open));
        }
        list = list.child(
            self.group_heading(
                "Spaces",
                self.tool("new-space", "New space without a folder", &PLUS)
                    .help("New space")
                    .on_press(|s: &mut State, tx: &mut Tx| s.add_space(Adding::Loose, tx)),
            ),
        );
        for space in &s.page.spaces {
            if !is_main(space) && space.folder.is_none() && matches(&space.name) {
                list = list.child(self.space_item(s, space, false));
            }
        }
        if s.adding == Some(Adding::Loose) {
            list = list.child(self.new_space(s, false));
        }
        if !query.is_empty()
            && !s.folder_query(&query)
            && !s
                .page
                .spaces
                .iter()
                .any(|space| space.name.to_lowercase() == query)
        {
            list = list.child(
                self.button("create-space", "Create space")
                    .w_full()
                    .px(10.0)
                    .gap(6.0)
                    .child(icon(&PLUS, 15.0).color(self.accent))
                    .child(
                        self.label(&format!("Create “{}”", s.space_filter.text.trim()))
                            .min_w(0.0)
                            .shrink()
                            .truncate(),
                    )
                    .on_press(State::create_space),
            );
        }
        list
    }

    pub(super) fn spaces(&self, s: &State, width: f32, overlay: bool) -> El {
        let mut search = row()
            .w_full()
            .h(34.0)
            .gap(8.0)
            .center_y()
            .px(10.0)
            .radius(17.0)
            .fill(self.panel)
            .border(1.0, self.edge)
            .focus_within_ring(1.0, -1.0, self.ink.alpha(0.14))
            .child(icon(&SEARCH, 14.0).color(self.muted))
            .child(
                text_input(&s.space_filter, LABEL)
                    .key("space-filter")
                    .label("Find or create a space")
                    .placeholder("Spaces and folders", self.muted)
                    .color(self.ink)
                    .min_w(0.0)
                    .grow(1.0)
                    .on_edit(|s: &mut State| &mut s.space_filter)
                    .on_submit(State::create_space),
            );
        if !s.space_filter.text.is_empty() {
            search = search.child(
                self.tool("clear-space-filter", "Clear search", &CLOSE)
                    .size(24.0, 24.0)
                    .mr(-5.0)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        s.space_filter.clear();
                        tx.focus("space-filter", false);
                    }),
            );
        }
        let mut header = row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(search.grow(1.0).min_w(0.0));
        if overlay {
            header = header.child(
                self.tool("close-spaces", "Close spaces", &CLOSE)
                    .on_press(|s: &mut State| s.spaces_open = false),
            );
        }
        col()
            .key("personal-spaces")
            .role("navigation")
            .label("Spaces")
            .w(width)
            .h_full()
            .px(if overlay { 8.0 } else { 0.0 })
            .py(8.0)
            .gap(12.0)
            .child(header)
            .child(self.space_list(s))
            .child(
                self.button("settings", "Settings")
                    .w_full()
                    .h(34.0)
                    .px(10.0)
                    .gap(8.0)
                    .hover(self.selected)
                    .child(icon(&GEAR, 15.0).color(self.muted))
                    .child(self.label("Settings").color(self.muted))
                    .child(spacer())
                    .on_press(|s: &mut State| {
                        s.spaces_open = false;
                        s.open_work(Work::Details);
                    }),
            )
    }

    /// An empty conversation, with a few things to ask for. They fill the message box, so the
    /// user can change one before sending it.
    pub(super) fn personal_welcome(&self, s: &State) -> El {
        let project = s.page.folder.as_deref().map(folder_name);
        if let Some(id) = s.robot_avatar() {
            return self.robot_welcome(s, id);
        }
        let title = project.map_or_else(
            || "What should we get done?".into(),
            |name| format!("What should we do in {name}?"),
        );
        let ideas = if project.is_some() {
            [
                "Explain how this project works",
                "Run the tests and fix what fails",
                "Find a small bug and fix it",
            ]
        } else {
            [
                "Help me compare two options",
                "Help me plan my week",
                "Explain something I am stuck on",
            ]
        };
        let mut list = col().max_w(440.0).w_full().gap(2.0).child(
            text(title)
                .font(TextStyle::new(24.0, 600.0).lh(31.0).tracking(-0.65))
                .color(self.ink)
                .px(12.0)
                .pb(12.0)
                .wrap_anywhere(),
        );
        for (index, idea) in ideas.into_iter().enumerate() {
            list = list.child(
                self.button(&format!("idea-{index}"), idea)
                    .w_full()
                    .h(40.0)
                    .px(12.0)
                    .hover(self.selected)
                    .child(self.label(idea).shrink().min_w(0.0).truncate())
                    .child(spacer())
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        if !s.pending && s.input.text.is_empty() {
                            s.input = TextEdit::new(idea);
                            s.begin_draft();
                        }
                        tx.focus("composer", false);
                    }),
            );
        }
        col()
            .w_full()
            .min_h(0.0)
            .grow(1.0)
            .shrink()
            .center()
            .px(22.0)
            .child(list)
    }
}
