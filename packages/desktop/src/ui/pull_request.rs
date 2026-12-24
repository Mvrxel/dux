//! The branch on the server, read only when someone opens the panel or asks for a refresh.
use super::*;
use dux_protocol::pull_request::{Check, PullRequest, Status, View};

static PULL: Icon = Icon {
    name: "pull-request",
    view: 24.0,
    body: r#"<g stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="5" r="2.4"/><circle cx="6" cy="19" r="2.4"/><circle cx="18" cy="19" r="2.4"/><path d="M6 8v8M18 16V9q0-4-4-4h-2m3-3-3 3 3 3"/></g>"#,
};

impl Palette {
    pub(super) fn pull_entry(&self) -> El {
        self.button("open-pull-request", "Pull request and checks")
            .w_full()
            .mt(10.0)
            .h(42.0)
            .px(12.0)
            .gap(9.0)
            .radius(13.0)
            .fill(self.track)
            .child(icon(&PULL, 16.0).color(self.accent))
            .child(self.label("Pull request"))
            .child(spacer())
            .child(self.note("Checks"))
            .child(self.chevron(false))
            .on_press(|s: &mut State| s.open_work(Work::PullRequest))
    }

    pub(super) fn pull_request(&self, s: &State, reduced: bool) -> El {
        let panel = col()
            .key("pull-request")
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .px(16.0)
            .pb(20.0)
            .gap(14.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .child(icon(&PULL, 17.0).color(self.accent))
                    .child(self.label("Pull request").font(TITLE))
                    .child(spacer())
                    .child(
                        self.button("refresh-pull-request", "Refresh pull request")
                            .px(9.0)
                            .radius(14.0)
                            .fill(self.track)
                            .child(self.note("Refresh"))
                            .disabled(s.inspection.is_none())
                            .help("Recheck this branch. Results are shared for 15 seconds.")
                            .on_press(State::refresh_pull),
                    ),
            );
        let note = |message: &str| {
            self.note(message)
                .w_full()
                .wrap_anywhere()
                .padding(14.0)
                .radius(14.0)
                .fill(self.track)
        };
        match &s.inspection {
            Some(Ok(Inspection::PullRequest(View::Found(pr)))) => {
                let mut view = panel.child(self.pull_summary(pr));
                if !pr.description.trim().is_empty() {
                    view = view.child(
                        self.button("pr-description", "Description")
                            .expanded(s.pull_description)
                            .w_full()
                            .px(5.0)
                            .child(self.label("Description"))
                            .child(spacer())
                            .child(self.chevron(s.pull_description))
                            .on_press(|s: &mut State| s.pull_description = !s.pull_description),
                    );
                    if s.pull_description {
                        view =
                            view.child(self.note(&pr.description).wrap_anywhere().w_full().px(5.0));
                    }
                }
                view.child(self.checks(pr, s.check_filter))
            }
            Some(Ok(Inspection::PullRequest(View::Missing { repository, branch }))) => panel.child(
                note(&format!("No pull request for {branch} in {repository}.")),
            ),
            Some(Ok(Inspection::PullRequest(View::Unavailable(message)))) => {
                panel.child(note(message))
            }
            Some(Err(error)) => panel.child(note(&format!("Could not load this branch. {error}"))),
            _ => panel.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(self.spinner("pull", reduced))
                    .child(self.note("Looking up this branch…")),
            ),
        }
    }

    fn pull_summary(&self, pr: &PullRequest) -> El {
        let (state, tint) = match pr.state.as_str() {
            "OPEN" => ("Open", self.green),
            "CLOSED" => ("Closed", self.error),
            "MERGED" => ("Merged", self.accent),
            _ => ("Draft", self.muted),
        };
        let url = format!("https://github.com/{}/pull/{}", pr.repository, pr.number);
        let branch = |name: &str| {
            self.note(name)
                .font(SMALL.mono())
                .color(self.ink)
                .truncate()
                .help_when_truncated(name)
                .shrink()
                .min_w(52.0)
                .px(8.0)
                .py(4.0)
                .radius(8.0)
                .fill(self.track)
        };
        let files = if pr.files == 1 {
            "1 file".into()
        } else {
            format!("{} files", pr.files)
        };
        let mut summary = col()
            .w_full()
            .gap(10.0)
            .padding(14.0)
            .radius(18.0)
            .border(1.0, self.edge)
            .fill(self.surface)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(
                        self.label(state)
                            .color(tint)
                            .px(10.0)
                            .py(4.0)
                            .radius(14.0)
                            .fill(tint.alpha(0.12)),
                    )
                    .child(spacer())
                    .child(
                        self.button("open-github", "Open pull request on GitHub")
                            .px(5.0)
                            .child(self.note("GitHub ↗"))
                            .help(&url)
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                reply::open_link(s, &url, tx)
                            }),
                    ),
            )
            .child(
                self.note(&format!("{}  #{}", pr.repository, pr.number))
                    .wrap_anywhere(),
            )
            .child(
                text(&pr.title)
                    .font(TextStyle::new(18.0, 610.0).lh(23.0))
                    .color(self.ink)
                    .wrap_anywhere(),
            );
        if let Some(author) = &pr.author {
            summary = summary.child(self.note(&format!("@{author}")).truncate());
        }
        summary
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(7.0)
                    .child(branch(&pr.base))
                    .child(self.note("←"))
                    .child(branch(&pr.branch)),
            )
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(9.0)
                    .child(self.note(&files))
                    .child(self.label(&format!("+{}", pr.additions)).color(self.green))
                    .child(self.label(&format!("−{}", pr.deletions)).color(self.error)),
            )
    }

    fn check_style(&self, status: Status) -> (&'static str, Color, &'static Icon) {
        match status {
            Status::Failed => ("Failed", self.error, &REVIEW),
            Status::Pending => ("Pending", self.accent, &CLOCK),
            Status::Passed => ("Passed", self.green, &DONE),
            Status::Skipped => ("Skipped", self.muted, &STOPPED),
        }
    }

    fn check_row(&self, index: usize, check: &Check) -> El {
        let (label, tint, glyph) = self.check_style(check.status);
        let item = row()
            .key(format!("pr-check-{index}"))
            .w_full()
            .center_y()
            .gap(8.0)
            .px(8.0)
            .py(9.0)
            .label(format!("{}: {label}", check.name))
            .child(icon(glyph, 15.0).color(tint))
            .child(self.row_title(&check.name).grow(1.0).shrink().min_w(0.0))
            .child(self.note(label).color(tint));
        if let Some(link) = check.url.clone() {
            item.role("button")
                .focusable(true)
                .radius(10.0)
                .hover(self.track)
                .focus_ring(1.5, 1.0, self.accent)
                .help(&link)
                .on_press(move |s: &mut State, tx: &mut Tx| reply::open_link(s, &link, tx))
        } else {
            item
        }
    }

    fn checks(&self, pr: &PullRequest, filter: Option<Status>) -> El {
        let mut list = col().key("pr-checks").w_full().gap(2.0).child(
            row()
                .w_full()
                .gap(7.0)
                .center_y()
                .px(4.0)
                .pb(7.0)
                .child(self.label("Checks").font(TITLE))
                .child(
                    self.note(&pr.checks.len().to_string())
                        .px(7.0)
                        .radius(9.0)
                        .fill(self.track),
                ),
        );
        if pr.checks.is_empty() {
            return list.child(
                self.note("No checks reported for this commit.")
                    .wrap_anywhere(),
            );
        }
        let mut counts = row().w_full().padding(4.0).radius(15.0).fill(self.track);
        for status in [
            Status::Pending,
            Status::Failed,
            Status::Passed,
            Status::Skipped,
        ] {
            let (label, tint, _) = self.check_style(status);
            let count = pr
                .checks
                .iter()
                .filter(|check| check.status == status)
                .count();
            counts = counts.child(
                col()
                    .key(format!("pr-filter-{label}"))
                    .label(format!("{count} {label}"))
                    .role("button")
                    .focusable(true)
                    .disabled(count == 0)
                    .focus_ring(1.5, 1.0, self.accent)
                    .a11y_selected(filter == Some(status))
                    .radius(11.0)
                    .py(6.0)
                    .hover(self.edge)
                    .fill(if filter == Some(status) {
                        self.surface
                    } else {
                        Color::TRANSPARENT
                    })
                    .on_press(move |s: &mut State| {
                        s.check_filter = (s.check_filter != Some(status)).then_some(status)
                    })
                    .grow(1.0)
                    .items_center()
                    .gap(2.0)
                    .child(text(count.to_string()).font(TITLE).color(if count > 0 {
                        tint
                    } else {
                        self.muted
                    }))
                    .child(self.note(label).font(TextStyle::new(11.0, 500.0).lh(15.0))),
            );
        }
        list = list.child(counts.mb(7.0));
        for (index, check) in pr.checks.iter().enumerate() {
            if filter.is_none_or(|status| check.status == status) {
                list = list.child(self.check_row(index, check));
            }
        }
        if pr.more_checks {
            list = list.child(
                self.note("Showing the first 100. Open GitHub for all checks.")
                    .wrap_anywhere(),
            );
        }
        list
    }
}
