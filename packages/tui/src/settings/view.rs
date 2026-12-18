use super::*;
use opentui::prelude::{Align, BorderStyle, Edge, Length};
fn shortcuts(app: &App, styles: &Styles) -> View {
    let keys = View::new(app).row().padding_x(1);
    for column in [
        [
            ("/", "Commands"),
            ("F12", "Dev tools"),
            ("Ctrl+R", "Steer"),
            ("Ctrl+C", "Quit"),
        ],
        [
            ("Ctrl+T", "Activity"),
            ("Ctrl+O", "Draft"),
            ("Ctrl+P", "Previous"),
            ("Ctrl+L", "Latest"),
        ],
    ] {
        let list = View::new(app).grow(1.0);
        for (key, action) in column {
            list.add(
                &View::new(app)
                    .row()
                    .child(&styles.text(app, key).width(8))
                    .child(&styles.muted(app, action)),
            );
        }
        keys.add(&list);
    }
    keys
}

pub(super) fn build(
    app: &App,
    chat: &View,
    composer: &Input,
    workflow: &str,
    appearance: Appearance,
) -> (Settings, Text, Text) {
    let styles = &appearance.styles;
    let close = styles
        .muted(app, "Esc  ×")
        .selectable(false)
        .mouse_pointer(MousePointer::POINTER);
    let title = styles.text(app, "Settings").bold();
    let heading = View::new(app)
        .row()
        .padding_x(1)
        .justify(Justify::SpaceBetween)
        .child(&title)
        .child(&close);
    let logo = Custom::new(
        app,
        Mark(appearance.profile.colors(app, appearance.profile.current())),
    )
    .size(13, 6);
    let dimensions = styles.muted(app, "");
    let about = View::new(app)
        .row()
        .padding_x(1)
        .align_items(Align::Center)
        .gap(2)
        .child(&logo)
        .child(
            &View::new(app)
                .child(
                    &View::new(app)
                        .row()
                        .child(&styles.text(app, "dux").bold())
                        .child(&styles.muted(app, format!("  v{}", env!("CARGO_PKG_VERSION")))),
                )
                .child(&styles.muted(app, format!("{workflow} workflow")))
                .child(&dimensions),
        );
    let options = View::new(app);
    let rows = CONTROLS.map(|label| {
        let value = line(app);
        let row = item(app)
            .child(&styles.text(app, label).selectable(false).shrink(0.0))
            .child(&value);
        options.add(&row);
        (row, value)
    });
    let help = shortcuts(app, styles);
    let themes = Results::new(app);
    let hint = line(app).margin_x(1);
    let dialog = View::new(app)
        .width(Length::Percent(100.0))
        .max_width(54)
        .border(BorderStyle::Rounded)
        .child(&heading)
        .child(&about)
        .child(&options)
        .child(&help)
        .child(&themes.search)
        .child(&themes.list)
        .child(&hint)
        .on_mouse(|cx, _| cx.stop_propagation());
    let overlay = View::new(app)
        .absolute()
        .position(Edge::All, 0)
        .align_items(Align::Center)
        .justify(Justify::Center)
        .visible(false)
        .child(&dialog);
    chat.add(&overlay);
    let settings = Settings {
        appearance,
        selected: 0,
        picker: None,
        composer: composer.clone(),
        overlay,
        dialog,
        title,
        about,
        logo,
        options,
        rows,
        help,
        themes,
        hint,
    };
    (settings, close, dimensions)
}
