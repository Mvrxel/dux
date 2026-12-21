//! What this Space repeats by itself, and what waits for the user in any Space.
//!
//! The server names and describes every item. A new kind of automation needs no code here, only
//! an icon if the default one does not fit.

use super::work::ago;
use super::*;
use dux_protocol::automation::{Automations, Item, Outcome};

fn symbol(section: &str, item: &str) -> &'static Icon {
    match (section, item) {
        ("workflows", _) => &FLOW,
        ("schedules", _) => &CLOCK,
        ("triggers", _) => &BOLT,
        (_, "scripts") => &CODE,
        (_, "skills") => &BOOK,
        _ => &LAYERS,
    }
}

/// The description, then how the latest use went.
fn line(item: &Item) -> String {
    let last = match (item.last, item.at.and_then(ago)) {
        (Some(Outcome::Running), _) => "running now".into(),
        (Some(Outcome::Passed), Some(ago)) => format!("worked {ago}"),
        (Some(Outcome::Failed), Some(ago)) => format!("failed {ago}"),
        (Some(Outcome::Stopped), Some(ago)) => format!("stopped {ago}"),
        _ => return item.detail.clone(),
    };
    format!("{} · {last}", item.detail)
}

impl Palette {
    pub(super) fn automations(&self, s: &State, narrow: bool) -> El {
        let mut list = col()
            .key("automation-list")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .px(10.0)
            .pb(16.0);
        list = match &s.inspection {
            Some(Ok(Inspection::Automations(found))) if found.sections.is_empty() => {
                let hint = if s.page.folder.is_some() || !s.personal {
                    "Nothing repeats here yet. Tell dux what to do again, like “run the tests every night”."
                } else {
                    "Choose a folder for this Space. Then dux can repeat work in it."
                };
                list.child(self.note(hint).padding(10.0).wrap_anywhere())
            }
            Some(Ok(Inspection::Automations(found))) => self.sections(s, list, found),
            Some(Err(error)) => list.child(self.warning(&error.to_string()).padding(10.0)),
            _ => list.child(self.note("Loading…").padding(10.0)),
        };
        let ask = self
            .button("ask-automation", "Ask dux to automate something")
            .mx(14.0)
            .mb(14.0)
            .h(38.0)
            .border(1.0, self.edge)
            .child(self.label("Ask dux to automate something"))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if narrow {
                    s.close_work();
                }
                tx.focus("composer", false);
            });
        col()
            .key("automations")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .child(list)
            .child(ask)
    }

    fn sections(&self, s: &State, mut list: El, found: &Automations) -> El {
        for section in &found.sections {
            list = list.child(self.section(&section.title));
            for item in &section.items {
                let row = self.work_row(
                    &format!("automation-{}", item.key),
                    icon(symbol(&section.key, &item.key), 16.0).color(self.muted),
                    self.row_title(&item.title),
                    Some(&line(item)),
                    None,
                );
                let open = item
                    .task
                    .filter(|id| s.page.tasks.iter().any(|task| task.id == *id));
                list = list.child(match open {
                    Some(id) => row.on_press(move |s: &mut State| s.open_work(Work::Task(id))),
                    None => row
                        .focusable(false)
                        .role("listitem")
                        .hover(Color::TRANSPARENT),
                });
            }
        }
        list
    }

    /// Decisions and paused work from every Space.
    pub(super) fn needs_you(&self, s: &State) -> El {
        let mut list = col()
            .key("needs-you-list")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .px(10.0)
            .pb(16.0);
        if s.page.needs_you.is_empty() {
            return list.child(self.note("Nothing waits for you.").padding(10.0));
        }
        let mut space = None;
        for (index, item) in s.page.needs_you.iter().enumerate() {
            if space != Some(item.space.id) {
                space = Some(item.space.id);
                let folder = s.page.spaces.iter().find(|l| l.id == item.space.id);
                let project = folder
                    .and_then(|l| l.folder.as_deref())
                    .and_then(|path| path.rsplit('/').next());
                list = list.child(self.section(&match project {
                    Some(project) => format!("{project} · {}", item.space.name),
                    None => item.space.name.clone(),
                }));
            }
            let target = item.clone();
            list = list.child(
                self.work_row(
                    &format!("needs-{index}"),
                    icon(&REVIEW, 16.0).color(self.muted),
                    self.row_title(&item.title),
                    Some(&item.detail),
                    None,
                )
                .on_press(move |s: &mut State| s.attend(&target)),
            );
        }
        list
    }
}
