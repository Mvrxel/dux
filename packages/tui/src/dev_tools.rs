use super::Update;
use opentui::{
    input::KeyEventKind,
    native::Corner,
    prelude::{
        App, Container, Edge, FlexDirection, KeyEvent, Length, Overflow, Span, Stylize, TabSelect,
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

fn activity(app: &App) -> View {
    const ROWS: usize = 9;
    let start = app.now();
    let mut entries = VecDeque::with_capacity(ROWS);
    let events = Text::new(app, "Waiting for a snapshot…")
        .wrap(WrapMode::None)
        .truncate(true);
    let view = View::new(app)
        .padding_x(2)
        .padding_edge(Edge::Top, 1)
        .child(&Text::new(app, "Elapsed    Latest updates").fg(app.theme().muted))
        .child(&events);
    app.on_message(move |cx, update: &Update| {
        let message = match update {
            Update::Snapshot(Some(run)) => format!("#{}  {}", run.id, run.status.label()),
            Update::Snapshot(None) => "Live · No runs".into(),
            Update::Offline => "Reconnecting".into(),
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
    shortcuts: Text,
}

pub(super) fn mount(app: &App, workflow: &View, status: Text) {
    let body = View::new(app)
        .grow(1.0)
        .min_height(0)
        .overflow(Overflow::Hidden);
    let panels: Rc<[Panel]> = Rc::new([
        Panel {
            title: "Performance",
            set_visible: Box::new(performance),
        },
        Panel::widget("Activity", &body, activity(app)),
    ]);
    let theme = app.theme();
    let options = Rc::clone(&panels);
    let tabs = TabSelect::new(app)
        .options(panels.iter().map(|panel| panel.title))
        .show_description(false)
        .show_underline(false)
        .wrap_selection(true)
        .tab_width(14)
        .grow(1.0)
        .on_change(move |cx, index, _| select(cx, &options, Some(index)));
    let heading = View::new(app)
        .row()
        .padding_x(1)
        .gap(1)
        .child(&Text::new(app, " Dev Tools ").bold().fg(theme.accent))
        .child(&tabs);
    let dock = View::new(app)
        .bg(theme.surface)
        .shrink(0.0)
        .child(&heading)
        .child(&body);
    let content = View::new(app)
        .grow(1.0)
        .min_height(0)
        .child(&dock)
        .child(workflow);
    let shortcuts = Text::new(app, "").margin_x(2).shrink(0.0);
    app.root().gap(1).child(&content).child(&shortcuts);

    let workspace = Rc::new(Workspace {
        content,
        dock,
        tabs,
        panels,
        status,
        shortcuts,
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
        if too_small {
            self.status
                .set_text(format!("Need {MIN_WIDTH} × {MIN_HEIGHT}"));
        } else {
            self.status.set_text(format!("{width} × {height}"));
        }
        if width >= SIDE_BY_SIDE {
            self.content.direction(FlexDirection::RowReverse);
            self.dock.width(MIN_WIDTH).height(Length::Auto);
        } else {
            self.content.column();
            self.dock.width(Length::Auto).height(12);
        }
        self.dock.visible(visible);
        select(app, &self.panels, visible.then(|| self.tabs.selected()));
        self.shortcuts.set_text(shortcuts(app, visible));
    }

    fn handle_key(&self, app: &App, key: &KeyEvent) -> bool {
        let open = self.dock.is_visible();
        if key.matches("ctrl+d") || key.matches("cmd+d") {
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

fn shortcuts(app: &App, open: bool) -> Vec<Span<'static>> {
    let theme = app.theme();
    let key = |label: &'static str| label.bg(theme.highlight_bg).fg(theme.accent).bold();
    let wide = app.size().0 >= 52;
    let mut hints = if open {
        vec![
            key(" ←→ "),
            " panel ".into(),
            key(" Esc "),
            " close ".into(),
        ]
    } else {
        let toggle = if wide { " Ctrl+D / Cmd+D " } else { " Ctrl+D " };
        vec![key(toggle), " dev tools ".into()]
    };
    if wide {
        hints.extend([key(" ↑↓ "), " scroll ".into()]);
    }
    hints.extend([key(" q "), " quit".into()]);
    hints
}
