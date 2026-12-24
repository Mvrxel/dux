//! A read-only view of project changes and Markdown, independent of the composer.
use super::*;
use dux_protocol::files::{Change, Files, Kind, Line};
use rune_kit::Markdown;

#[derive(Default)]
pub(crate) struct Viewer {
    pub refresh: u64,
    pub due: Option<f64>,
    documents: bool,
    source: bool,
    selected: Option<String>,
    folded: bool,
}

impl Viewer {
    pub fn reload(&mut self) {
        self.refresh = self.refresh.wrapping_add(1);
        self.due = None;
    }

    pub fn reset(&mut self) {
        self.select(false);
        self.reload();
    }

    fn select(&mut self, documents: bool) {
        self.documents = documents;
        self.source = false;
        self.folded = false;
        self.selected = None;
    }

    fn open(&self, path: &str, first: bool) -> bool {
        !self.folded && self.selected.as_ref().map_or(first, |name| name == path)
    }
}

const CODE_FONT: TextStyle = TextStyle::new(12.0, 440.0).mono().lh(19.0);

fn handoff_preview(body: &str) -> String {
    body.split_inclusive('\n')
        .map(|line| {
            if let Some(task) = line.strip_prefix("- [ ] ") {
                format!("- **Open** · {task}")
            } else if let Some(task) = line
                .strip_prefix("- [x] ")
                .or_else(|| line.strip_prefix("- [X] "))
            {
                format!("- **Done** · {task}")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

impl Palette {
    pub(super) fn file_viewer(&self, s: &State) -> El {
        let documents = s.files.documents;
        let tabs = row()
            .grow(1.0)
            .gap(2.0)
            .radius(12.0)
            .padding(3.0)
            .fill(self.track)
            .child(
                self.segment("files-changes", "Changes", !documents)
                    .on_press(|s: &mut State| s.files.select(false)),
            )
            .child(
                self.segment("files-documents", "Documents", documents)
                    .on_press(|s: &mut State| s.files.select(true)),
            );
        let mut panel = col()
            .key("files")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .px(14.0)
                    .gap(6.0)
                    .child(tabs)
                    .child(
                        self.button("files-refresh", "Refresh files")
                            .px(8.0)
                            .help("Refresh files")
                            .child(self.label("Refresh"))
                            .on_press(|s: &mut State| {
                                s.files.reload();
                            }),
                    ),
            );
        let mut list = col()
            .key(if documents {
                "document-list"
            } else {
                "change-list"
            })
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(8.0)
            .px(12.0)
            .pt(14.0)
            .pb(20.0)
            .gap(9.0);
        let empty = Files::default();
        let files = match &s.inspection {
            Some(Ok(Inspection::Files(files))) => files,
            _ if s.personal && s.page.folder.is_none() => {
                list = list.child(
                    self.button("files-settings", "Choose a folder")
                        .child(self.label("Choose a folder").color(self.accent))
                        .on_press(|s: &mut State| s.open_work(Work::Details)),
                );
                &empty
            }
            Some(Err(error)) => {
                panel = panel.child(self.warning(&error.to_string()).padding(14.0));
                &empty
            }
            _ => return panel.child(self.note("Reading files…").padding(18.0)),
        };
        if files.partial {
            list = list.child(
                self.note("Showing a limited preview of this folder.")
                    .wrap_anywhere(),
            );
        }
        if documents {
            let handoffs = s
                .page
                .entries
                .iter()
                .rev()
                .filter(|entry| entry.run.chat.is_none() && !entry.run.draft.is_empty())
                .map(|entry| {
                    (
                        format!("Handoff #{} · {}", entry.run.id, entry.run.status.label()),
                        entry.run.draft.as_str(),
                        false,
                        true,
                    )
                });
            let docs = files
                .documents
                .iter()
                .map(|doc| (doc.path.clone(), doc.text.as_str(), doc.partial, false));
            let mut any = false;
            for (index, (name, body, partial, handoff)) in handoffs.chain(docs).enumerate() {
                any = true;
                let open = s.files.open(&name, index == 0);
                let mut card = self.file_card().child(self.file_toggle(&name, open, &BOOK));
                if open {
                    let source = s.files.source;
                    let content = if source {
                        text(body)
                            .font(CODE_FONT)
                            .color(self.ink)
                            .wrap_anywhere()
                            .selectable(true)
                    } else {
                        let preview;
                        let body = if handoff {
                            preview = handoff_preview(body);
                            preview.as_str()
                        } else {
                            body
                        };
                        Markdown::new(body)
                            .key(format!("read-{name}"))
                            .selectable(true)
                            .scroll_wide(true)
                            .wrap_anywhere(true)
                            .on_link_tx(reply::open_link)
                            .render(&self.prose)
                    };
                    let switch = if source { "Preview" } else { "Source" };
                    card = card
                        .child(
                            row()
                                .w_full()
                                .px(12.0)
                                .center_y()
                                .child(self.note(if handoff {
                                    "Read only"
                                } else if partial {
                                    "Truncated"
                                } else {
                                    "Markdown"
                                }))
                                .child(spacer())
                                .child(
                                    self.button("document-mode", switch)
                                        .px(8.0)
                                        .h(24.0)
                                        .child(self.note(switch).color(self.accent))
                                        .on_press(|s: &mut State| s.files.source = !s.files.source),
                                ),
                        )
                        .child(col().w_full().padding(14.0).child(content));
                }
                list = list.child(card);
            }
            if !any {
                list = list.child(
                    self.note("No Markdown files or handoffs here yet.")
                        .padding(6.0)
                        .wrap_anywhere(),
                );
            }
        } else if files.repository {
            if files.changes.is_empty() {
                list = list.child(self.note("No visible changes against HEAD.").padding(6.0));
            } else {
                let count = files.changes.len();
                let label = if count == 1 {
                    "1 changed file".into()
                } else {
                    format!("{count} changed files")
                };
                list = list.child(
                    row()
                        .w_full()
                        .px(5.0)
                        .center_y()
                        .child(self.label(&label))
                        .child(spacer())
                        .child(self.note("vs HEAD")),
                );
                for (index, change) in files.changes.iter().enumerate() {
                    list = list
                        .child(self.change_card(change, s.files.open(&change.path, index == 0)));
                }
            }
        } else if matches!(s.inspection, Some(Ok(Inspection::Files(_)))) {
            list = list.child(
                self.note("Open a Git repository to see changes.")
                    .padding(6.0)
                    .wrap_anywhere(),
            );
        }
        panel.child(list)
    }

    fn file_card(&self) -> El {
        col()
            .w_full()
            .radius(14.0)
            .border(1.0, self.edge)
            .fill(self.surface)
            .pb(5.0)
    }

    fn file_toggle(&self, path: &str, open: bool, glyph: &'static Icon) -> El {
        let name = path.to_owned();
        self.button(&format!("file-{path}"), path)
            .expanded(open)
            .w_full()
            .h(38.0)
            .px(10.0)
            .gap(7.0)
            .radius(12.0)
            .hover(self.track)
            .child(self.chevron(open))
            .child(icon(glyph, 14.0).color(self.muted))
            .child(self.row_title(path).grow(1.0).shrink().min_w(0.0))
            .on_press(move |s: &mut State| {
                s.files.selected = Some(name.clone());
                s.files.folded = open;
                s.files.source = false;
            })
    }

    fn change_card(&self, change: &Change, open: bool) -> El {
        let mut head = self.file_toggle(&change.path, open, &CODE);
        let badge = match change.kind {
            Kind::Added => Some(("New", self.green)),
            Kind::Deleted => Some(("Deleted", self.error)),
            Kind::Conflict => Some(("Conflict", self.error)),
            Kind::Modified => None,
        };
        if let Some((label, color)) = badge {
            head = head.child(self.note(label).color(color));
        }
        if change.added > 0 {
            head = head.child(self.note(&format!("+{}", change.added)).color(self.green));
        }
        if change.removed > 0 {
            head = head.child(self.note(&format!("−{}", change.removed)).color(self.error));
        }
        let mut card = self.file_card().child(head);
        if open {
            for line in &change.lines {
                card = card.child(self.diff_line(line));
            }
            let hint = if change.binary {
                Some("Binary or oversized file")
            } else if change.partial {
                Some("Preview truncated")
            } else if change.lines.is_empty() {
                Some("No text changes")
            } else {
                None
            };
            if let Some(label) = hint {
                card = card.child(self.note(label).padding(9.0));
            }
        }
        card
    }

    fn diff_line(&self, line: &Line) -> El {
        let (sign, tint, fill) = match (line.old, line.new) {
            (None, None) => {
                return row()
                    .w_full()
                    .fill(self.track)
                    .px(11.0)
                    .py(3.0)
                    .child(self.note(&line.text).font(CODE_FONT).wrap_anywhere());
            }
            (None, Some(_)) => ("+", self.green, self.green.alpha(0.12)),
            (Some(_), None) => ("−", self.error, self.error.alpha(0.10)),
            _ => (" ", self.muted, Color::TRANSPARENT),
        };
        let number = |n: Option<u32>| n.map_or_else(|| "   ".into(), |n| format!("{n:>3}"));
        row()
            .w_full()
            .fill(fill)
            .items_start()
            .gap(6.0)
            .pr(8.0)
            .child(el().w(2.0).h(19.0).fill(if sign == " " {
                Color::TRANSPARENT
            } else {
                tint
            }))
            .child(self.note(&number(line.old)).font(CODE_FONT))
            .child(self.note(&number(line.new)).font(CODE_FONT))
            .child(text(sign).font(CODE_FONT).color(tint))
            .child(
                text(&line.text)
                    .font(CODE_FONT)
                    .color(self.ink)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .wrap_anywhere()
                    .selectable(true),
            )
    }
}
