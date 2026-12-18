use super::*;
use crate::picker::Menu;
use rune::HasPopup;

impl Palette {
    pub(super) fn details(&self, s: &State, width: f32, height: f32) -> El {
        let model = self
            .button("model", "Choose model")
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
            .on_press(State::open_models);
        let mut card = col().w_full().gap(12.0).child(model);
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
        card = card.child(themes);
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
            .child(card);
        match &s.inspection {
            Some(Ok(Inspection::Details { topics, routines })) => {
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
                    let mut recent = col()
                        .w_full()
                        .gap(4.0)
                        .child(self.note("Recent topics").pl(5.0));
                    for topic in topics.iter().take(6) {
                        let key = format!("topic-{}", topic.id);
                        let line = if let Some(task) =
                            s.page.tasks.iter().find(|t| t.topics.contains(&topic.id))
                        {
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
                    details = details.child(recent);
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
