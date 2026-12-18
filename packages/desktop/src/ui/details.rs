use super::*;
use crate::picker::Menu;
use rune::HasPopup;

impl Palette {
    fn connections(&self, s: &State, projects: &[dux_protocol::Space]) -> El {
        use crate::session::Project;
        let space = s.page.space.id;
        let mut card = col()
            .w_full()
            .gap(10.0)
            .child(self.label("Projects"))
            .child(
                self.note("Each file read needs your permission.")
                    .wrap_anywhere(),
            );
        for project in projects {
            let id = project.id;
            card = card.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(self.label(&project.name).grow(1.0).min_w(0.0).truncate())
                    .child(
                        self.button(&format!("detach-{id}"), "Disconnect project")
                            .px(10.0)
                            .child(self.note("Disconnect"))
                            .disabled(s.pending)
                            .on_press(move |s: &mut State| {
                                s.post(Command::Project(space, Project::Detach(id)))
                            }),
                    ),
            );
        }
        let attach = move |s: &mut State, _: &mut Tx| {
            let path = s.project_path.text.trim();
            if !path.is_empty() {
                s.post(Command::Project(space, Project::Attach(path.into())));
            }
        };
        card = card.child(
            row()
                .w_full()
                .center_y()
                .gap(6.0)
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .h(36.0)
                        .radius(11.0)
                        .px(9.0)
                        .fill(self.track)
                        .center_y()
                        .child(
                            text_input(&s.project_path, LABEL)
                                .key("project-path")
                                .label("Project folder")
                                .placeholder(
                                    if s.connection.active().is_some() {
                                        "Folder on server"
                                    } else {
                                        "Full folder path"
                                    },
                                    self.muted,
                                )
                                .color(self.ink)
                                .min_w(0.0)
                                .grow(1.0)
                                .on_edit(|s: &mut State| &mut s.project_path)
                                .on_submit(attach),
                        ),
                )
                .child(
                    self.button("attach-project", "Connect project")
                        .fill(self.surface)
                        .px(10.0)
                        .child(self.label("Connect"))
                        .disabled(s.pending || s.project_path.text.trim().is_empty())
                        .on_press(attach),
                ),
        );
        if let Some(error) = &s.error {
            card = card.child(self.warning(error));
        }
        card.child(self.label("Helpers").pt(8.0)).child(
            self.note("Analyst and Editor can each use up to four messages you approve.")
                .wrap_anywhere(),
        )
    }

    fn model_button(&self, s: &State) -> El {
        self.button("model", "Choose model")
            .w_full()
            .h(48.0)
            .radius(16.0)
            .px(14.0)
            .gap(7.0)
            .fill(self.surface)
            .has_popup(HasPopup::Listbox)
            .expanded(s.menu == Some(Menu::Models))
            .child(self.label("Model"))
            .child(spacer())
            .child(
                self.label(s.model_label())
                    .color(self.muted)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(icon(&SELECT, 15.0).color(self.muted))
            .on_press(State::open_models)
    }

    fn theme_options(&self, s: &State) -> El {
        let mut themes = row()
            .key("appearance")
            .role("group")
            .label("Theme")
            .w_full()
            .padding(3.0)
            .radius(19.0)
            .fill(self.track);
        for (scheme, title) in crate::appearance::OPTIONS {
            let key = format!("theme-{}", title.to_lowercase());
            themes = themes.child(
                self.segment(&key, title, s.scheme == scheme)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.choose_theme(scheme, tx)),
            );
        }
        themes
    }

    fn preferences(&self, s: &State) -> El {
        let mut card = col()
            .w_full()
            .gap(12.0)
            .child(self.model_button(s))
            .child(self.theme_options(s));
        if s.personal {
            card = card.child(self.connection_row(s));
        }
        if let Some(err) = &s.theme_error {
            card = card.child(self.warning(err));
        }
        if s.page.space.name != "default" {
            card = card.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(10.0)
                    .child(self.label("Space"))
                    .child(spacer())
                    .child(self.note(&s.page.space.name).shrink().min_w(0.0).truncate()),
            );
        }
        let usage = s
            .page
            .entries
            .iter()
            .filter_map(|e| e.run.chat.as_ref()?.usage)
            .map(|u| u128::from(u.input_tokens) + u128::from(u.output_tokens))
            .sum::<u128>();
        if usage > 0 {
            card = card.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(self.label("Tokens in view"))
                    .child(spacer())
                    .child(self.note(&usage.to_string())),
            );
        }
        card
    }

    fn recent_topics(&self, s: &State, topics: &[dux_protocol::Topic]) -> El {
        let mut recent = col()
            .w_full()
            .gap(4.0)
            .child(self.note("Recent topics").pl(5.0));
        for topic in topics.iter().take(6) {
            let key = format!("topic-{}", topic.id);
            let line =
                if let Some(task) = s.page.tasks.iter().find(|t| t.topics.contains(&topic.id)) {
                    let id = task.id;
                    self.button(&key, &topic.title)
                        .radius(10.0)
                        .on_press(move |s: &mut State| s.open_work(Work::Task(id)))
                } else {
                    row().key(key).center_y().help(&topic.brief)
                };
            recent = recent.child(
                line.w_full()
                    .gap(9.0)
                    .px(12.0)
                    .h(46.0)
                    .radius(16.0)
                    .fill(self.surface)
                    .child(icon(&TOPIC, 17.0).color(self.muted))
                    .child(
                        self.label(&topic.title)
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .truncate()
                            .help_when_truncated(&topic.title),
                    ),
            );
        }
        recent
    }

    pub(super) fn details(&self, s: &State, width: f32, height: f32) -> El {
        let mut details = col()
            .key("details-view")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .px(15.0)
            .pb(18.0)
            .gap(15.0)
            .child(self.preferences(s));
        match &s.inspection {
            Some(Ok(Inspection::Details {
                topics,
                routines,
                projects,
                approvals,
            })) => {
                if !approvals.is_empty() {
                    details = details.child(self.label("Waiting for you"));
                    for proposal in approvals {
                        let space = proposal.space_id;
                        let id = proposal.run_id;
                        let title = format!("#{} · {}", id, proposal.target);
                        details = details.child(
                            self.button(&format!("proposal-{}", proposal.approval_id), &title)
                                .px(10.0)
                                .w_full()
                                .fill(self.surface)
                                .child(self.label(&title).min_w(0.0).shrink().truncate())
                                .on_press(move |s: &mut State| {
                                    s.post(Command::Browse(space, Some(id)))
                                }),
                        );
                    }
                }
                if s.personal {
                    details = details.child(self.connections(s, projects));
                }
                if !routines.is_empty() {
                    details = details.child(self.note("Routines").pl(5.0));
                    for routine in routines {
                        let schedule = &routine.schedule;
                        details = details.child(
                            col()
                                .w_full()
                                .gap(4.0)
                                .padding(13.0)
                                .radius(16.0)
                                .fill(self.surface)
                                .child(self.label(&schedule.script).truncate())
                                .child(
                                    self.note(&format!(
                                        "{} · {}",
                                        schedule.cron, schedule.timezone
                                    ))
                                    .wrap_anywhere(),
                                ),
                        );
                    }
                }
                if !topics.is_empty() {
                    details = details.child(self.recent_topics(s, topics));
                }
            }
            Some(Err(error)) => details = details.child(self.warning(&error.to_string())),
            _ => (),
        }
        if s.menu == Some(Menu::Models) {
            details = details.child(self.models(s, width - 30.0, height));
        }
        details
    }
}
