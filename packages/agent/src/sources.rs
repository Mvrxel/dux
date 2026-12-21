use dux_protocol::{Message, Role};
use std::collections::HashMap;

const EXCERPT: usize = 1024;
/// Public messages and bytes a conversation can carry into its next request.
pub const MOST: (usize, usize) = (128, 128 * 1024);
/// What is left once a conversation outgrows that. The gap lets it grow for a while with the same
/// beginning, which a provider then does not have to read again for every message.
const KEPT: (usize, usize) = (64, 64 * 1024);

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

/// Counts the oldest exchanges to leave out for good. That is none until the history outgrows its
/// limit. The newest exchange always stays.
pub fn surplus(history: &[Vec<Message>]) -> usize {
    let mut total = (0usize, 0usize);
    let mut kept = 0usize;
    for (index, turn) in history.iter().rev().enumerate() {
        total.0 = total.0.saturating_add(turn.len());
        total.1 = turn
            .iter()
            .fold(total.1, |sum, m| sum.saturating_add(m.text.len()));
        if index == 0 || (total.0 <= KEPT.0 && total.1 <= KEPT.1) {
            kept = index.saturating_add(1);
        }
    }
    if total.0 <= MOST.0 && total.1 <= MOST.1 {
        return 0;
    }
    history.len().saturating_sub(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dux_protocol::RunId;
    use uuid::Uuid;

    fn said(text: String) -> Message {
        Message {
            id: Uuid::new_v4(),
            run_id: RunId(1),
            reply_to: None,
            role: Role::User,
            text,
        }
    }

    fn answered(question: &Message, text: String) -> Message {
        Message {
            reply_to: Some(question.id),
            role: Role::Assistant,
            ..said(text)
        }
    }

    #[test]
    fn a_long_answer_is_shortened_and_names_the_original() {
        let prompt = said("The rate is 17.3%".into());
        for size in [200, 1024] {
            let answer = answered(&prompt, "🌲".repeat(size * 256));
            let history = exchanges([prompt.clone(), answer.clone()]);
            let turn = history.first().expect("one exchange");
            assert_eq!(turn.first(), Some(&prompt));
            let kept = turn.last().expect("excerpt");
            assert!(kept.text.len() < 2200 && kept.text.contains(&answer.id.to_string()));
        }
    }

    #[test]
    fn a_growing_history_keeps_its_beginning_until_it_drops_many_exchanges_at_once() {
        for (bytes, longest) in [(100, MOST.0), (4000, MOST.1 / 4000)] {
            let mut history: Vec<Vec<Message>> = Vec::new();
            let mut cuts = 0;
            for _ in 0..400 {
                let question = said("q".repeat(bytes));
                let answer = answered(&question, "a".repeat(bytes));
                history.push(vec![question, answer]);
                let extra = surplus(&history);
                if extra > 0 {
                    cuts += 1;
                    assert!(extra >= longest / 5, "a cut makes room: {extra}");
                    history.drain(..extra);
                    assert_eq!(surplus(&history), 0);
                }
                let count = history.iter().flatten().count();
                assert!(count <= longest && (cuts == 0 || count >= longest / 2 - 2));
            }
            assert!((5..50).contains(&cuts), "{cuts} cuts in 400 exchanges");
        }
    }

    #[test]
    fn the_newest_exchange_stays_even_when_it_is_too_large() {
        let old = vec![said("old".into())];
        let huge = vec![said("x".repeat(MOST.1 + 1))];
        assert_eq!(surplus(&[]), 0);
        assert_eq!(surplus(std::slice::from_ref(&huge)), 0);
        assert_eq!(surplus(&[old, huge]), 1);
    }
}
