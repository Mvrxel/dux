use dux_protocol::live::{Change, Delta, MAX_APPEND, MAX_TEXT, Part, View, WINDOW};

fn publish(view: &mut View, part: Part) -> Result<(), ()> {
    if view
        .history
        .last()
        .is_some_and(|p| p.position >= part.position)
    {
        return Err(());
    }
    if view.history.len() >= WINDOW {
        view.history.remove(0);
        view.older = true;
    }
    view.history.push(part);
    Ok(())
}

fn apply(view: &mut View, change: &Change) -> Result<(), ()> {
    match change {
        Change::Part(part) => publish(view, part.clone())?,
        Change::Start(preview) => {
            if view.active.len() >= WINDOW
                || view
                    .active
                    .iter()
                    .any(|a| a.key == preview.key || a.message.run_id == preview.message.run_id)
            {
                return Err(());
            }
            view.active.push(preview.clone());
        }
        Change::Append(key, offset, text) => {
            let item = view.active.iter_mut().find(|a| a.key == *key).ok_or(())?;
            if item.offset.checked_add(item.message.text.len()) != Some(*offset)
                || text.is_empty()
                || text.len() > MAX_APPEND
                || offset.saturating_add(text.len()) > MAX_TEXT
            {
                return Err(());
            }
            item.message.text.push_str(text);
        }
        Change::Remove(key) => view.active.retain(|a| a.key != *key),
        Change::Finish {
            key,
            position,
            bytes,
        } => {
            let index = view
                .active
                .iter()
                .position(|a| {
                    a.key == *key && a.offset.checked_add(a.message.text.len()) == Some(*bytes)
                })
                .ok_or(())?;
            let preview = view.active.remove(index);
            publish(
                view,
                Part {
                    position: *position,
                    request_id: None,
                    group_id: preview.message.id,
                    message: preview.message,
                    offset: preview.offset,
                },
            )?;
        }
        Change::Space(space) => {
            if view.spaces.iter().any(|s| s.id == space.id) || view.spaces.len() >= 64 {
                return Err(());
            }
            view.spaces.push(space.clone());
            view.spaces.sort_by(|a, b| a.name.cmp(&b.name));
        }
        Change::NeedsInput(count) => view.needs_input = *count,
    }
    Ok(())
}

pub(super) fn delta(view: &mut View, delta: &Delta) -> Result<(), ()> {
    if delta.prev != view.cursor.seq || delta.seq <= delta.prev || delta.changes.is_empty() {
        return Err(());
    }
    if let [change @ Change::Append(..)] = delta.changes.as_slice() {
        apply(view, change)?;
    } else {
        let mut next = view.clone();
        for change in &delta.changes {
            apply(&mut next, change)?;
        }
        *view = next;
    }
    view.cursor.seq = delta.seq;
    Ok(())
}

#[test]
fn a_bad_transition_keeps_the_last_confirmed_text_and_cursor_together() {
    use dux_protocol::{
        Message, Role, RunId,
        live::{Cursor, Preview},
    };
    use uuid::Uuid;
    let mut view = View {
        focus: 1,
        cursor: Cursor {
            epoch: Uuid::nil(),
            seq: 4,
        },
        spaces: vec![],
        history: vec![],
        active: vec![Preview {
            key: 3,
            attempt_id: Uuid::nil(),
            offset: 20,
            message: Message {
                id: Uuid::nil(),
                run_id: RunId(1),
                role: Role::Assistant,
                reply_to: None,
                text: "🦆".into(),
            },
        }],
        needs_input: 0,
        older: false,
    };
    let confirmed = view.clone();
    for (prev, changes) in [
        (2, vec![Change::Append(3, 24, "!".into())]),
        (4, vec![Change::Append(3, 21, "!".into())]),
        (4, vec![Change::Append(8, 24, "!".into())]),
        (4, vec![Change::Append(3, 24, "x".repeat(MAX_APPEND + 1))]),
        (
            4,
            vec![
                Change::Append(3, 24, "!".into()),
                Change::Finish {
                    key: 3,
                    position: 9,
                    bytes: 24,
                },
            ],
        ),
    ] {
        assert!(
            delta(
                &mut view,
                &Delta {
                    prev,
                    seq: 6,
                    changes
                }
            )
            .is_err()
        );
        assert_eq!(view, confirmed);
    }
    delta(
        &mut view,
        &Delta {
            prev: 4,
            seq: 6,
            changes: vec![
                Change::Append(3, 24, "!".into()),
                Change::Finish {
                    key: 3,
                    position: 9,
                    bytes: 25,
                },
            ],
        },
    )
    .expect("valid UTF-8 byte positions");
    assert_eq!(view.history.last().expect("reply").message.text, "🦆!");
    assert_eq!(view.cursor.seq, 6);
}
