use super::*;
use crate::picker::{Action, Catalog, Menu};
use rune::{Align, Curve, Easing, HasPopup, Side, Transition, auto_grow};

pub(super) fn view(s: &State, width: f32, height: f32) -> El {
    let can_send = !s.pending && !s.input.text.trim().is_empty();
    let placeholder = if s.steer.is_some() {
        "Add an instruction"
    } else if s.page.focus.is_some() {
        "Viewing earlier tasks"
    } else {
        "Message dux"
    };
    let mut field = text_input(&s.input, BODY)
        .key("composer")
        .label("Message")
        .placeholder(placeholder, color(MUTED))
        .caret(color(ACCENT), color(ACCENT).alpha(0.24))
        .color(color(INK))
        .w_full()
        .wrap_anywhere()
        .on_edit(|s: &mut State| &mut s.input)
        .on_input_change(State::edited)
        .on_input_key(State::command_key)
        .read_only(s.pending)
        .on_submit(State::send);

    if let Some(Menu::Commands(index)) = s.menu
        && let Some(action) = s.commands().nth(index)
    {
        field = field
            .active_descendant(command_id(action))
            .controls("command-list");
    }

    let mut tools = row().w_full().center_y().gap(4.0);
    if s.steer.is_none() {
        tools = tools.child(
            button("model", "Choose model")
                .px(9.0)
                .gap(7.0)
                .shrink()
                .min_w(0.0)
                .max_w(240.0)
                .has_popup(HasPopup::Listbox)
                .expanded(s.menu == Some(Menu::Models))
                .child(icon(&LAYERS, 16.0).color(color(ACCENT)))
                .child(label(s.model_label()).shrink().min_w(0.0).truncate())
                .child(icon(&CHEVRON, 13.0).color(color(MUTED)))
                .on_press(State::open_models),
        );
    }
    let show_commands = matches!(s.menu, Some(Menu::Commands(_)));
    let commands = button("commands", "Commands")
        .px(9.0)
        .gap(6.0)
        .has_popup(HasPopup::Listbox)
        .expanded(show_commands)
        .child(icon(&SLASH, 16.0).color(color(if show_commands { ACCENT } else { MUTED })))
        .child(note("Commands"))
        .on_press(State::toggle_commands)
        .disabled(s.pending);
    tools = tools.child(commands).child(spacer()).child(
        button("send", "Send message")
            .size(34.0, 34.0)
            .radius(17.0)
            .fill(color(if can_send { ACCENT } else { EDGE }))
            .hover(color(ACCENT_HOVER))
            .child(icon(&SEND, 19.0).color(color(if can_send { BACKGROUND } else { MUTED })))
            .on_press(State::send)
            .disabled(!can_send),
    );
    let mut container = col()
        .key("compose")
        .w_full()
        .gap(12.0)
        .pt(15.0)
        .px(10.0)
        .pb(9.0)
        .radius(23.0)
        .fill(color(SURFACE))
        .border(1.0, color(EDGE))
        .focus_within_ring(1.0, -1.0, color(ACCENT).alpha(0.28))
        .shadow(5.0, 18.0, color(0x000000).alpha(0.20))
        .child(col().w_full().px(9.0).child(auto_grow(
            field,
            1,
            if height < 540.0 { 2 } else { 5 },
        )))
        .child(tools);
    let menu_width = (width - 36.0).clamp(240.0, 336.0);
    match s.menu {
        Some(Menu::Commands(index)) => {
            container = container
                .modal_tx(true, State::close_menu)
                .child(command_list(s, index, menu_width));
        }
        Some(Menu::Models) => {
            container = container.child(models(s, menu_width, height));
        }
        None => (),
    }
    container
}

fn popup(key: &str, title: &str, width: f32) -> El {
    col()
        .key(key)
        .role("listbox")
        .label(title)
        .w(width)
        .padding(6.0)
        .gap(2.0)
        .radius(17.0)
        .fill(color(SURFACE))
        .border(1.0, color(EDGE))
        .shadow(8.0, 24.0, color(0x000000).alpha(0.32))
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.14, Easing::EASE_OUT),
            Curve::tween(0.10, Easing::EASE_OUT),
        )
        .anchored("compose", Side::Top, Align::Start, 8.0)
}

fn command_id(action: Action) -> String {
    format!("command-{}", action.name().trim_start_matches('/'))
}

fn command_list(s: &State, active: usize, width: f32) -> El {
    let mut list = popup("command-list", "Commands", width);
    for (index, action) in s.commands().enumerate() {
        let image = match action {
            Action::Model => &LAYERS,
            Action::Work => &WORK,
            Action::Focus => &HASH,
            Action::Latest => &CHEVRON,
        };
        let mut item = button(&command_id(action), action.description())
            .role("option")
            .a11y_selected(active == index)
            .w_full()
            .px(11.0)
            .gap(9.0)
            .h(37.0)
            .radius(11.0)
            .child(icon(image, 16.0).color(color(if index == active { ACCENT } else { MUTED })))
            .child(label(action.name()))
            .child(spacer())
            .child(note(action.description()).truncate())
            .on_press(move |s: &mut State, tx: &mut Tx| s.choose_command(action, tx));
        if index == active {
            item = item.fill(color(ACCENT).alpha(0.12));
        }
        list = list.child(item);
    }
    list
}

fn model_item(key: &str, name: &str, slug: Option<&str>, current: Option<&str>) -> El {
    let selected = current == slug;
    let slug = slug.map(str::to_owned);
    let mut option = button(key, name)
        .role("option")
        .a11y_selected(selected)
        .w_full()
        .h(38.0)
        .px(11.0)
        .radius(11.0)
        .gap(9.0)
        .child(icon(&LAYERS, 16.0).color(color(if selected { ACCENT } else { MUTED })))
        .child(label(name).shrink().min_w(0.0).truncate())
        .child(spacer())
        .on_press(move |s: &mut State, tx: &mut Tx| s.choose_model(slug.clone(), tx));
    if selected {
        option = option
            .autofocus()
            .child(icon(&CHECK, 17.0).color(color(ACCENT)));
    }
    option
}

fn models(s: &State, width: f32, height: f32) -> El {
    let current = s.model.as_deref();
    let mut list = popup("models", "Choose a model", width)
        .modal_tx(true, State::close_menu)
        .focus_return("composer")
        .focus_group()
        .max_h((height - 210.0).clamp(120.0, 344.0))
        .scroll(ScrollSpec::default())
        .child(model_item("local", "Local", None, current));
    let hint = match &s.catalog {
        Catalog::Ready(items) if !items.is_empty() => {
            for model in items {
                list = list.child(model_item(
                    &format!("model-{}", model.slug),
                    &model.display_name,
                    Some(&model.slug),
                    current,
                ));
            }
            return list;
        }
        Catalog::Ready(_) => "No models are available for this account.",
        Catalog::Unavailable(reason) => reason,
        Catalog::Idle | Catalog::Loading => "Loading models…",
    };
    list.child(
        note(hint)
            .key("model-info")
            .w_full()
            .px(11.0)
            .py(8.0)
            .wrap_anywhere(),
    )
}
