use super::*;
use crate::picker::{Action, Catalog, Menu};
use dux_protocol::Control;
use rune::{Align, Curve, Easing, HasPopup, Side, Transition, auto_grow};

impl Palette {
    pub(super) fn composer(&self, s: &State, height: f32) -> El {
        let can_send = !s.pending && !s.input.text.trim().is_empty();
        let model_hint;
        let placeholder = if s.steering() {
            "Add an instruction"
        } else if s.reply.is_some() || s.open_thread().is_some() {
            "Write a reply"
        } else if s.page.focus.is_some() {
            "Viewing earlier tasks"
        } else if s.robot_avatar().is_some() {
            model_hint = format!("Message {}", s.page.space.name);
            &model_hint
        } else if s.model.is_some() && !s.personal {
            model_hint = format!("Message {}", s.model_label());
            &model_hint
        } else {
            "Message dux"
        };
        let mut field = text_input(&s.input, BODY)
            .key("composer")
            .label("Message")
            .placeholder(placeholder, self.muted)
            .caret(self.accent, self.accent.alpha(0.24))
            .color(self.ink)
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
                .active_descendant(Self::command_id(action))
                .controls("command-list");
        }

        let show_commands = matches!(s.menu, Some(Menu::Commands(_)));
        let mut commands = self
            .button("commands", "Commands")
            .size(30.0, 30.0)
            .radius(15.0)
            .fill(self.track)
            .has_popup(HasPopup::Listbox)
            .expanded(show_commands)
            .child(icon(&PLUS, 17.0).color(if show_commands {
                self.accent
            } else {
                self.muted
            }))
            .on_press(State::toggle_commands)
            .disabled(s.pending);
        if !show_commands {
            commands = commands.help("Commands  /").help_above();
        }
        // With nothing typed, the button stops the answer in progress. Its key names the
        // attempt, so a press that began on Send can never land on Stop.
        let send = if let Some((id, attempt)) = s.answering().filter(|_| !can_send) {
            let space = s.page.space.id;
            self.button(&format!("stop-{id}-{attempt}"), "Stop")
                .size(30.0, 30.0)
                .radius(15.0)
                .fill(self.outgoing)
                .hover(self.outgoing)
                .help("Stop")
                .help_above()
                .child(icon(&STOP, 15.0).color(self.outgoing_ink))
                .on_press(move |s: &mut State| {
                    s.post(Command::Cancel(space, id, Control::new(attempt)))
                })
                .disabled(s.pending)
        } else {
            self.button("send", "Send message")
                .size(30.0, 30.0)
                .radius(15.0)
                .fill(if can_send { self.outgoing } else { self.edge })
                .hover(self.outgoing)
                .child(icon(&SEND, 17.0).color(if can_send {
                    self.outgoing_ink
                } else {
                    self.muted
                }))
                .on_press(State::send)
                .disabled(!can_send)
        };
        let model = self
            .button("composer-model", "Choose model")
            .px(8.0)
            .shrink()
            .min_w(0.0)
            .child(self.note(s.model_label()).shrink().min_w(0.0).truncate())
            .on_press(State::open_models);
        let controls = row()
            .w_full()
            .center_y()
            .gap(4.0)
            .child(commands)
            .child(model)
            .child(spacer())
            .child(send);
        let mut container = col()
            .key("compose")
            .w_full()
            .gap(12.0)
            .pt(13.0)
            .px(10.0)
            .pb(10.0)
            .radius(24.0)
            .fill(self.surface)
            .border(1.0, self.edge)
            .shadow(4.0, 14.0, self.shadow)
            .focus_within_ring(1.0, -1.0, self.accent.alpha(0.36))
            .child(col().w_full().px(6.0).child(auto_grow(
                field,
                1,
                if height < 540.0 { 2 } else { 6 },
            )))
            .child(controls);
        if let Some(Menu::Commands(index)) = s.menu {
            container = container
                .modal_tx(true, State::close_menu)
                .child(self.command_list(s, index, 300.0));
        }
        container
    }

    fn popup(&self, key: &str, title: &str, width: f32) -> El {
        col()
            .key(key)
            .role("listbox")
            .label(title)
            .w(width)
            .padding(6.0)
            .gap(2.0)
            .radius(18.0)
            .fill(self.surface)
            .border(1.0, self.edge)
            .shadow(8.0, 24.0, self.shadow)
            .transition(Transition::opacity())
            .transition_motion(
                Curve::tween(0.14, Easing::EASE_OUT),
                Curve::tween(0.10, Easing::EASE_OUT),
            )
    }

    fn command_id(action: Action) -> String {
        format!("command-{}", action.name().trim_start_matches('/'))
    }

    fn command_list(&self, s: &State, active: usize, width: f32) -> El {
        let mut list = self.popup("command-list", "Commands", width).anchored(
            "compose",
            Side::Top,
            Align::Start,
            8.0,
        );
        for (index, action) in s.commands().enumerate() {
            let image = match action {
                Action::Model => &LAYERS,
                Action::Work => &WORK,
                Action::Focus => &HASH,
                Action::Latest => &CHEVRON,
            };
            let mut item = self
                .button(&Self::command_id(action), action.description())
                .role("option")
                .a11y_selected(active == index)
                .w_full()
                .px(11.0)
                .gap(9.0)
                .h(37.0)
                .radius(8.0)
                .child(icon(image, 16.0).color(if index == active {
                    self.accent
                } else {
                    self.muted
                }))
                .child(self.label(action.name()))
                .child(spacer())
                .child(self.note(action.description()).truncate())
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_command(action, tx));
            if index == active {
                item = item.fill(self.accent.alpha(0.12));
            }
            list = list.child(item);
        }
        list
    }

    fn model_item(&self, key: &str, name: &str, slug: Option<&str>, current: Option<&str>) -> El {
        let selected = current == slug;
        let slug = slug.map(str::to_owned);
        let mut option = self
            .button(key, name)
            .role("option")
            .a11y_selected(selected)
            .w_full()
            .h(38.0)
            .px(11.0)
            .radius(8.0)
            .gap(9.0)
            .child(icon(&LAYERS, 16.0).color(if selected { self.accent } else { self.muted }))
            .child(self.label(name).shrink().min_w(0.0).truncate())
            .child(spacer())
            .on_press(move |s: &mut State, tx: &mut Tx| s.choose_model(slug.clone(), tx));
        if selected {
            option = option
                .autofocus()
                .child(icon(&CHECK, 17.0).color(self.accent));
        }
        option
    }

    pub(super) fn models(&self, s: &State, width: f32, height: f32) -> El {
        let current = s.model.as_deref();
        let mut list = self
            .popup("models", "Choose a model", width)
            .modal_tx(true, State::close_menu)
            .anchored("model", Side::Bottom, Align::End, 6.0)
            .focus_return("model")
            .focus_group()
            .max_h((height - 210.0).clamp(120.0, 344.0))
            .scroll(ScrollSpec::default());
        if !s.personal {
            list = list.child(self.model_item("local", "Local", None, current));
        }
        let hint = match &s.catalog {
            Catalog::Ready(items) if !items.is_empty() => {
                for model in items {
                    list = list.child(self.model_item(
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
            self.note(hint)
                .key("model-info")
                .w_full()
                .px(11.0)
                .py(8.0)
                .wrap_anywhere(),
        )
    }
}
