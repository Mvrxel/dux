//! A reply as it arrives: dots while dux works, then Markdown that keeps its place when the
//! stream settles into a public message. The composer carries Stop.

use super::*;
use dux_protocol::{Entry, Message, Role, Status, workflow};
use rune::{Beat, Easing, Sequence};
use rune_kit::Markdown;
use uuid::Uuid;

const DOT: &[Beat] = &[
    Beat::new(0.0).opacity(0.45),
    Beat::new(0.28)
        .opacity(1.0)
        .translate(0.0, -3.0)
        .easing(Easing::EASE_OUT),
    Beat::new(0.56).opacity(0.45).easing(Easing::EASE_IN),
    Beat::new(1.2).opacity(0.45),
];

/// A reply that follows another in the same turn tucks under it.
pub(super) const CONTINUED: [f32; 4] = [7.0, 21.0, 21.0, 21.0];

fn open_link(s: &mut State, url: &str, tx: &mut Tx) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        s.error = Some("dux only opens web links.".into());
    } else if let Err(error) = tx.open_url(url) {
        s.error = Some(format!("Could not open the link. {error}"));
    }
}

impl Palette {
    /// The bubble around one message. A reply's tail points left, the user's right.
    pub(super) fn shell(&self, user: bool, width: f32) -> El {
        col()
            .max_w(width)
            .corners(if user {
                [21.0, 21.0, 7.0, 21.0]
            } else {
                [21.0, 21.0, 21.0, 7.0]
            })
            .px(16.0)
            .py(10.0)
            .fill(if user { self.outgoing } else { self.surface })
            .shadow(1.0, 3.0, self.shadow)
    }

    /// An assistant message drawn as Markdown. `live` marks text that is still arriving, so
    /// an open table or emphasis draws as what it is about to become.
    fn reply(&self, id: Uuid, value: &str, width: f32, live: bool) -> El {
        let prose = Markdown::new(value)
            .key(format!("prose-{id}"))
            .selectable(true)
            .scroll_wide(true)
            .wrap_anywhere(true)
            .streaming(live)
            .reveal(0.18)
            .on_link_tx(open_link)
            .render(&self.prose);
        self.shell(false, width).child(prose)
    }

    /// One assistant message of a run. A script's result is data, so it stays plain text.
    pub(super) fn answer(&self, kind: &str, message: &Message, width: f32, live: bool) -> El {
        if kind == workflow::SCRIPT {
            self.content(&message.text, false, width)
        } else {
            self.reply(message.id, &message.text, width, live)
        }
    }

    fn typing(&self, reduced: bool) -> El {
        let mut dots = row()
            .key("typing")
            .role("status")
            .label("dux is working")
            .h(22.0)
            .center_y()
            .gap(5.0);
        for delay in [0.0, 0.16, 0.32] {
            let mut dot = el().size(7.0, 7.0).radius(3.5).fill(self.muted);
            if !reduced {
                dot = dot.sequence(Sequence::new(DOT).delay(delay).repeating());
            }
            dots = dots.child(dot);
        }
        self.shell(false, 96.0).child(dots)
    }

    /// The answer a chat run is producing. The row keeps the message's key, so the bubble
    /// stays mounted from the first dot to the settled reply. `continued` joins it to the
    /// reply above, as a second message in the same turn.
    pub(super) fn live(
        &self,
        entry: &Entry,
        width: f32,
        continued: bool,
        reduced: bool,
    ) -> Option<El> {
        let run = &entry.run;
        let chat = run.chat.as_ref()?;
        if !matches!(run.status, Status::Generating | Status::Queued) {
            return None;
        }
        let answer = chat.messages.last().filter(|m| m.role == Role::Assistant);
        let body = match answer {
            Some(message) if !message.text.is_empty() => {
                self.answer(&run.workflow, message, width, true)
            }
            _ => self.typing(reduced),
        };
        let body = if continued {
            body.corners(CONTINUED)
        } else {
            body
        };
        let key = answer.map_or_else(
            || format!("typing-{}", run.id),
            |m| format!("message-{}", m.id),
        );
        Some(row().key(key).w_full().child(body))
    }
}
