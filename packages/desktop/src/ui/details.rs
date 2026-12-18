use super::*;
use crate::picker::Menu;
use rune::HasPopup;

pub(super) fn view(s: &State, width: f32, height: f32) -> El {
    let mut card = col()
        .w_full()
        .radius(17.0)
        .fill(color(SURFACE))
        .padding(14.0)
        .gap(14.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(12.0)
                .child(label("Model"))
                .child(spacer())
                .child(
                    button("model", "Choose model")
                        .px(10.0)
                        .gap(7.0)
                        .shrink()
                        .min_w(0.0)
                        .radius(10.0)
                        .fill(color(BACKGROUND))
                        .border(1.0, color(EDGE))
                        .has_popup(HasPopup::Listbox)
                        .expanded(s.menu == Some(Menu::Models))
                        .child(icon(&LAYERS, 16.0).color(color(ACCENT)))
                        .child(label(s.model_label()).shrink().min_w(0.0).truncate())
                        .child(icon(&CHEVRON, 13.0).color(color(MUTED)))
                        .on_press(State::open_models),
                ),
        );
    if s.page.space.name != "default" {
        card = card.child(
            row()
                .w_full()
                .center_y()
                .gap(10.0)
                .child(label("Space"))
                .child(spacer())
                .child(note(&s.page.space.name).shrink().min_w(0.0).truncate()),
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
                .child(label("Tokens in view"))
                .child(spacer())
                .child(note(&usage.to_string())),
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
                details = details.child(note("Routines").pl(5.0));
                for routine in routines {
                    let schedule = &routine.schedule;
                    details = details.child(
                        col()
                            .w_full()
                            .gap(4.0)
                            .px(5.0)
                            .child(label(&schedule.script).truncate())
                            .child(
                                note(&format!("{} · {}", schedule.cron, schedule.timezone))
                                    .wrap_anywhere(),
                            ),
                    );
                }
            }
            if !topics.is_empty() {
                let mut recent = col().w_full().gap(4.0).child(note("Recent topics").pl(5.0));
                for topic in topics.iter().take(6) {
                    let key = format!("topic-{}", topic.id);
                    let line = if let Some(task) =
                        s.page.tasks.iter().find(|t| t.topics.contains(&topic.id))
                    {
                        let id = task.id;
                        button(&key, &topic.title)
                            .radius(10.0)
                            .on_press(move |s: &mut State| s.work = Some(Work::Task(id)))
                    } else {
                        row().key(key).center_y().h(32.0).help(&topic.brief)
                    };
                    recent = recent.child(
                        line.w_full()
                            .gap(9.0)
                            .px(6.0)
                            .child(icon(&HASH, 15.0).color(color(MUTED)))
                            .child(
                                label(&topic.title)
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
        Some(Err(error)) => details = details.child(warning(&error.to_string())),
        _ => (),
    }
    if s.menu == Some(Menu::Models) {
        details = details.child(composer::models(s, width - 58.0, height));
    }
    details
}
