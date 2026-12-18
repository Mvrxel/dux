use dux_protocol::{Message, Role};
use std::collections::HashMap;

const EXCERPT: usize = 1024;

pub fn excerpt(message: &mut Message) {
    if message.role != Role::Assistant || message.text.len() <= EXCERPT * 2 + 128 {
        return;
    }
    let text = &message.text;
    let (start, _) = text.split_at(text.floor_char_boundary(EXCERPT));
    let (_, end) = text.split_at(text.ceil_char_boundary(text.len().saturating_sub(EXCERPT)));
    message.text = format!(
        "{start}\n[Full answer available via space.read, messageId {}]\n{end}",
        message.id
    );
}

pub fn exchanges(messages: impl IntoIterator<Item = Message>) -> Vec<Vec<Message>> {
    let mut history: Vec<Vec<Message>> = Vec::new();
    let mut origins = HashMap::<_, usize>::new();
    for mut message in messages {
        if message.role == Role::User {
            origins.insert(message.id, history.len());
            history.push(vec![message]);
        } else if let Some(turn) = message
            .reply_to
            .and_then(|id| origins.get(&id))
            .and_then(|&index| history.get_mut(index))
        {
            excerpt(&mut message);
            turn.push(message);
        }
    }
    history
}

pub(super) fn select(history: &[Vec<Message>], budget: usize) -> Vec<Message> {
    let mut left = budget;
    let mut count = 0;
    for turn in history.iter().rev() {
        let required = turn
            .iter()
            .filter(|m| m.role == Role::User)
            .map(|m| m.text.len())
            .sum::<usize>();
        let Some(next) = left.checked_sub(required) else {
            break;
        };
        left = next;
        count += 1;
    }
    let mut selected = Vec::new();
    for turn in history.iter().rev().take(count) {
        let cost = turn
            .iter()
            .filter(|m| m.role == Role::Assistant)
            .map(|m| m.text.len())
            .sum::<usize>();
        let include = cost <= left;
        if include {
            left -= cost;
        }
        selected.extend(
            turn.iter()
                .rev()
                .filter(|m| include || m.role == Role::User)
                .cloned(),
        );
    }
    selected.reverse();
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    use dux_protocol::RunId;
    use uuid::Uuid;

    #[test]
    fn large_replies_preserve_questions_and_the_original_source_id() {
        let prompt = Message {
            id: Uuid::new_v4(),
            run_id: RunId(1),
            reply_to: None,
            role: Role::User,
            text: "The rate is 17.3%".into(),
        };
        for size in [23, 24, 25, 200, 1024] {
            let answer = Message {
                id: Uuid::new_v4(),
                reply_to: Some(prompt.id),
                role: Role::Assistant,
                text: "🌲".repeat(size * 256),
                ..prompt.clone()
            };
            let history = exchanges([prompt.clone(), answer.clone()]);
            assert_eq!(select(&history, 32), std::slice::from_ref(&prompt));
            let selected = select(&history, 4096);
            assert_eq!(selected.first(), Some(&prompt));
            assert!(
                selected
                    .last()
                    .expect("excerpt")
                    .text
                    .contains(&answer.id.to_string())
            );
        }
    }
}
