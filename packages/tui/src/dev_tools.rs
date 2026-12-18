use super::{state::Update, theme::Styles};
use opentui::{
    input::KeyEventKind,
    native::Corner,
    prelude::{
        App, Container, Edge, FlexDirection, KeyEvent, Length, Overflow, TabSelect,
        TabSelectAction, Text, View, Widget, WrapMode,
    },
};
use std::{collections::VecDeque, rc::Rc};

const MIN_WIDTH: u16 = 42;
const MIN_HEIGHT: u16 = 18;
const SIDE_BY_SIDE: u16 = 80;

type SetVisible = Box<dyn Fn(&App, bool)>;

struct Panel {
    title: &'static str,
    set_visible: SetVisible,
}

impl Panel {
    fn widget(title: &'static str, body: &View, widget: impl Widget) -> Self {
        body.add(&widget);
        Self {
            title,
            set_visible: Box::new(move |_, visible| {
                widget.visible(visible);
            }),
        }
    }
}

fn performance(app: &App, visible: bool) {
    let corner = if app.size().0 >= SIDE_BY_SIDE {
        Corner::TopRight
    } else {
        Corner::TopLeft
    };
    let overlay = visible.then_some(corner);
    if app.debug_overlay() != overlay {
        app.set_debug_overlay(overlay);
    }
}

fn activity(app: &App, styles: &Styles) -> View {
    const ROWS: usize = 9;
    let start = app.now();
    let mut entries = VecDeque::with_capacity(ROWS);
    let events = styles
        .text(app, "Waiting for a snapshot…")
        .wrap(WrapMode::None)
        .truncate(true);
    let view = View::new(app)
        .padding_x(2)
        .padding_edge(Edge::Top, 1)
        .child(&styles.muted(app, "Elapsed    Latest updates"))
        .child(&events);
    app.on_message(move |cx, update: &Update| {
        let message = match update {
            Update::Snapshot(page, _) => page.entries.last().map_or_else(
                || "No runs".into(),
                |entry| format!("#{}  {}", entry.run.id, entry.run.status.label()),
            ),
            Update::Text(_) => return,
            Update::Accepted(_) => "Message accepted".into(),
            Update::Offline => "Reconnecting".into(),
            Update::Failed { .. } => "Not sent".into(),
        };
        let elapsed = cx.now().duration_since(start).as_secs_f64();
        if entries.len() == ROWS {
            entries.pop_back();
        }
        entries.push_front(format!("{elapsed:>7.2}s   {message}"));
        events.set_text(entries.make_contiguous().join("\n"));
    });
    view
}

struct Workspace {
    content: View,
    dock: View,
    tabs: TabSelect,
    panels: Rc<[Panel]>,
    status: Text,
}

pub(super) fn mount(app: &App, workflow: &View, status: Text, styles: &Styles) {
    let body = View::new(app)
        .grow(1.0)
        .min_height(0)
        .overflow(Overflow::Hidden);
    let panels: Rc<[Panel]> = Rc::new([
        Panel {
            title: "Performance",
            set_visible: Box::new(performance),
        },
        Panel::widget("Activity", &body, activity(app, styles)),
    ]);
    let options = Rc::clone(&panels);
    let tabs = TabSelect::new(app)
        .options(panels.iter().map(|panel| panel.title))
        .show_description(false)
        .show_underline(false)
        .wrap_selection(true)
        .tab_width(14)
        .grow(1.0)
        .on_change(move |cx, index, _| select(cx, &options, Some(index)));
    styles.bind(&tabs, |tabs, t| {
        tabs.colors(t.muted, t.surface)
            .focused_colors(t.foreground, t.surface)
            .selected_colors(t.foreground, t.highlight_bg)
            .arrow_color(t.muted);
    });
    let label = Text::new(app, " Dev Tools ").bold();
    styles.bind(&label, |label, t| {
        label.fg(t.accent);
    });
    let heading = View::new(app)
        .row()
        .padding_x(1)
        .gap(1)
        .child(&label)
        .child(&tabs);
    let dock = View::new(app).shrink(0.0).child(&heading).child(&body);
    styles.bind(&dock, |dock, t| {
        dock.bg(t.surface);
    });
    let content = View::new(app)
        .grow(1.0)
        .min_height(0)
        .child(&dock)
        .child(workflow);
    app.root().child(&content);

    let workspace = Rc::new(Workspace {
        content,
        dock,
        tabs,
        panels,
        status,
    });
    workspace.layout(app, false);
    let resize = Rc::clone(&workspace);
    app.on_resize(move |cx, _, _| resize.layout(cx, resize.dock.is_visible()));
    app.on_key_capture(move |cx, key| {
        if workspace.handle_key(cx, key) {
            cx.stop_propagation();
        }
    });
}

fn select(app: &App, panels: &[Panel], selected: Option<usize>) {
    for (index, panel) in panels.iter().enumerate() {
        (panel.set_visible)(app, Some(index) == selected);
    }
}

impl Workspace {
    fn layout(&self, app: &App, open: bool) {
        let (width, height) = app.size();
        let too_small = open && (width < MIN_WIDTH || height < MIN_HEIGHT);
        let visible = open && !too_small;
        self.status
            .set_text(if too_small {
                format!("Need {MIN_WIDTH} × {MIN_HEIGHT}")
            } else {
                String::new()
            })
            .visible(too_small);
        if width >= SIDE_BY_SIDE {
            self.content.direction(FlexDirection::RowReverse);
            self.dock.width(MIN_WIDTH).height(Length::Auto);
        } else {
            self.content.column();
            self.dock.width(Length::Auto).height(12);
        }
        self.dock.visible(visible);
        select(app, &self.panels, visible.then(|| self.tabs.selected()));
    }

    fn handle_key(&self, app: &App, key: &KeyEvent) -> bool {
        let open = self.dock.is_visible();
        if key.matches("f12") {
            if key.kind == KeyEventKind::Press {
                self.layout(app, !open);
            }
        } else if open && key.matches("esc") {
            self.layout(app, false);
        } else if open && key.matches("left") {
            self.tabs.perform(TabSelectAction::MoveLeft);
        } else if open && key.matches("right") {
            self.tabs.perform(TabSelectAction::MoveRight);
        } else {
            return false;
        }
        true
    }
}
