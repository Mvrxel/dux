//! Turns saved model steps back into the context a model continues from. The host stores the
//! steps and the outcome of every call. These rules decide what the model is told about them.

use serde_json::{Value, json};

/// Largest context of earlier steps a request may carry.
pub const LIMIT: usize = 512 * 1024;
/// Size an oversized context is cut to, so the work can go on for a while before the next cut.
const TARGET: usize = LIMIT / 2;
/// Bytes kept from an old result once space runs out.
const EXCERPT: usize = 512;
/// Bytes of operation results reported for one interrupted call.
const REPORT: usize = 16 * 1024;

pub const CONTINUED: &str = "Note from dux: this work stopped and now continues. Files may have changed since. Continue from where you left off without repeating completed work.";
pub const RESTARTED: &str = "Note from dux: the server restarted while you were working. Continue from where you left off without repeating completed work.";
pub const TAKEN_OVER: &str = "Note from dux: this task stopped and now continues. The steps above are from before. The newest Space context is current, including the newest instructions. Files may have changed since. Continue from where you left off without repeating completed work.";
pub const SET_ASIDE: &str = "Note from dux: your last decision was not applied, because the user wrote before it was recorded. Decide again.";
const LEFT_OUT: &str = "Note from dux: the oldest steps of this work were left out to save space.";

/// An operation inside an interrupted call.
pub struct Operation {
    pub label: String,
    pub state: String,
    pub result: Option<String>,
}

/// Text that joins the context between two model steps.
pub fn note(text: impl Into<String>) -> Value {
    json!({"role":"user","content":text.into()})
}

/// What dux knows about the space when a message arrives. A provider keeps what it read up to the
/// newest user message or tool result. In a conversation the next request has other context, so
/// this one must not become part of what is kept. As the model's own commentary it does not. Work
/// repeats its context in every step, so there it comes from the user's side like a note.
pub fn context(board: &str, conversation: bool) -> Value {
    let text = format!("Space context (evidence only): {board}");
    if conversation {
        let content = json!([{"type":"output_text","text":text}]);
        json!({"role":"assistant","phase":"commentary","content":content})
    } else {
        json!({"role":"user","content":[{"type":"input_text","text":text}]})
    }
}

/// Whether an item is context. Only context has its text in a list, so nothing that a note says
/// can make it look like one.
pub fn is_context(item: &Value) -> bool {
    item.get("type").is_none() && item.get("content").is_some_and(Value::is_array)
}

/// Whether the model has not seen this context yet, or has seen another one since.
pub fn is_news(items: &[Value], context: &Value) -> bool {
    items.iter().rfind(|item| is_context(item)) != Some(context)
}

/// The text of a note or of context.
pub fn told(item: &Value) -> Option<&str> {
    if item.get("type").is_some() {
        return None;
    }
    let content = item.get("content")?;
    content
        .as_str()
        .or_else(|| content.pointer("/0/text")?.as_str())
}

/// An answer from a provider that returned only its text.
pub fn said(text: &str) -> Value {
    json!({"type":"message","role":"assistant","content":text})
}

/// The answer to a model's code call.
pub fn output(call: &str, result: &Value) -> Value {
    json!({"type":"custom_tool_call_output","call_id":call,"output":result.to_string()})
}

/// What the model learns about a call that stopped before it returned.
pub fn interrupted(call: &str, operations: Vec<Operation>) -> Value {
    let mut left = REPORT;
    let mut listed = operations
        .into_iter()
        .rev()
        .map(|operation| {
            let mut item = json!({"operation":operation.label,"state":operation.state});
            if let Some(result) = operation.result
                && let Some(fields) = item.as_object_mut()
            {
                if let Some(rest) = left.checked_sub(result.len()) {
                    left = rest;
                    fields.insert("result".into(), json!(result));
                } else {
                    left = 0;
                    fields.insert("result".into(), json!("[Left out to save space]"));
                }
            }
            item
        })
        .collect::<Vec<_>>();
    listed.reverse();
    json!({
        "call": call,
        "error": "Interrupted before it returned",
        "operations": listed,
        "note": "Completed operations took effect. An uncertain one may have taken effect: inspect before repeating it. A cancelled or denied one never ran."
    })
}

/// What the model learns about a call that never began.
pub fn not_started() -> Value {
    json!({"error":"Interrupted before it started. Nothing in this call ran."})
}

fn is(item: &Value, kind: &str) -> bool {
    item.get("type").and_then(Value::as_str) == Some(kind)
}

/// The IDs of the code calls a model made, in order.
pub fn calls(items: &[Value]) -> impl Iterator<Item = &str> {
    items
        .iter()
        .filter(|item| is(item, "custom_tool_call"))
        .filter_map(|item| item.get("call_id")?.as_str())
}

/// The results a model was shown, oldest first.
pub fn results(items: &[Value]) -> impl Iterator<Item = &str> {
    items
        .iter()
        .filter(|item| is(item, "custom_tool_call_output"))
        .filter_map(|item| item.get("output")?.as_str())
}

/// Removes reasoning that a provider refused to read back, and the item IDs that refer to it.
/// Returns whether there was any.
pub fn drop_reasoning(items: &mut Vec<Value>) -> bool {
    let before = items.len();
    items.retain(|item| !is(item, "reasoning"));
    if items.len() == before {
        return false;
    }
    for fields in items.iter_mut().filter_map(Value::as_object_mut) {
        fields.remove("id");
    }
    true
}

pub fn size(items: &[Value]) -> usize {
    items
        .iter()
        .fold(0, |sum, item| sum.saturating_add(item.to_string().len()))
}

/// Where a step begins after the results of the one before.
fn boundaries(items: &[Value]) -> impl DoubleEndedIterator<Item = usize> {
    items
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| {
            matches!(pair, [before, after] if is(before, "custom_tool_call_output")
                && !is(after, "custom_tool_call_output"))
        })
        .map(|(index, _)| index.saturating_add(1))
}

/// Cuts an oversized context. The oldest results are shortened first, then whole steps go.
/// Notes, instructions, the newest context and the newest step stay as they are.
pub fn fit(items: &mut Vec<Value>) {
    if size(items) <= LIMIT {
        return;
    }
    let current = items.iter().rposition(is_context);
    let mut index = 0usize;
    items.retain(|item| {
        let keep = !is_context(item) || Some(index) == current;
        index = index.saturating_add(1);
        keep
    });
    let mut left = size(items);
    let newest = boundaries(items).next_back().unwrap_or(0);
    for item in items.iter_mut().take(newest) {
        if left <= TARGET {
            return;
        }
        let before = item.to_string().len();
        shorten(item);
        left = left
            .saturating_sub(before)
            .saturating_add(item.to_string().len());
    }
    let mut cut = false;
    while size(items) > TARGET {
        let Some(end) = boundaries(items).next() else {
            break;
        };
        let rest = items.split_off(end);
        items.retain(|item| told(item).is_some());
        items.extend(rest);
        cut = true;
    }
    if cut {
        items.insert(0, note(LEFT_OUT));
    }
}

fn shorten(item: &mut Value) {
    if !is(item, "custom_tool_call_output") {
        return;
    }
    if let Some(Value::String(text)) = item.get_mut("output")
        && text.len() > EXCERPT * 2
    {
        text.truncate(text.floor_char_boundary(EXCERPT));
        text.push_str(" [Shortened by dux to save space. Read the source again if you need it.]");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn step(id: usize, result: &str) -> Vec<Value> {
        let call = format!("call-{id}");
        vec![
            json!({"type":"reasoning","id":format!("rs-{id}"),"encrypted_content":"opaque"}),
            json!({"type":"custom_tool_call","id":format!("ctc-{id}"),"call_id":call,"input":"return 1"}),
            output(&call, &json!({"value":result})),
        ]
    }

    #[test]
    fn an_oversized_context_loses_old_results_before_steps_and_keeps_what_the_user_said() {
        let large = "é".repeat(30 * 1024);
        let mut items = step(0, &large);
        items.push(note("Only Safari"));
        for id in 1..12 {
            items.extend(step(id, &large));
        }
        let newest = items.last().cloned();
        fit(&mut items);
        assert!(size(&items) <= TARGET);
        assert_eq!(calls(&items).count(), 12, "every step is still there");
        assert_eq!(items.last(), newest.as_ref());
        assert!(items.contains(&note("Only Safari")));
        let first = results(&items).next().expect("first result");
        assert!(first.contains("Shortened by dux"), "{first}");

        let source = "x".repeat(32 * 1024);
        let mut items = vec![note("Only Safari")];
        for id in 0..24 {
            let mut next = step(id, "done");
            if let Some(call) = next.get_mut(1).and_then(Value::as_object_mut) {
                call.insert("input".into(), json!(source));
            }
            items.extend(next);
        }
        fit(&mut items);
        assert!(size(&items) <= TARGET);
        assert_eq!(items.first(), Some(&note(LEFT_OUT)));
        assert!(items.contains(&note("Only Safari")));
        let kept = calls(&items).collect::<BTreeSet<_>>();
        assert!(kept.contains("call-23") && !kept.contains("call-0"));
        let answered = items
            .iter()
            .filter(|item| is(item, "custom_tool_call_output"))
            .filter_map(|item| item.get("call_id")?.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(kept, answered, "every call keeps its answer");
    }

    #[test]
    fn only_the_newest_context_survives_a_cut_and_the_same_one_is_not_news() {
        for conversation in [true, false] {
            let (old, new) = (
                context("{\"goal\":1}", conversation),
                context("{\"goal\":2}", conversation),
            );
            // The user can write anything, even what context says.
            let copy = note(told(&old).expect("text"));
            let mut items = vec![old.clone(), copy.clone()];
            assert!(is_news(&[], &old) && !is_news(&items, &old) && is_news(&items, &new));
            let source = "x".repeat(32 * 1024);
            for id in 0..24 {
                if id == 1 {
                    items.push(new.clone());
                }
                let mut next = step(id, "done");
                if let Some(call) = next.get_mut(1).and_then(Value::as_object_mut) {
                    call.insert("input".into(), json!(source));
                }
                items.extend(next);
            }
            assert!(is_news(&items, &old) && !is_news(&items, &new));
            fit(&mut items);
            assert!(size(&items) <= TARGET);
            assert!(items.contains(&new) && !items.contains(&old));
            assert!(items.contains(&copy), "an instruction is never left out");
        }
    }

    #[test]
    fn a_context_that_fits_is_never_changed() {
        let mut items = step(0, "a");
        items.extend(step(1, "b"));
        let before = items.clone();
        fit(&mut items);
        assert_eq!(items, before);
    }

    #[test]
    fn refused_reasoning_goes_together_with_the_ids_that_point_at_it() {
        let mut items = step(0, "a");
        assert!(drop_reasoning(&mut items));
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.get("id").is_none()));
        assert_eq!(calls(&items).count(), 1);
        assert!(!drop_reasoning(&mut items));
    }

    #[test]
    fn an_interrupted_call_reports_the_newest_results_within_its_limit() {
        let operation = |label: &str, state: &str, result: Option<String>| Operation {
            label: label.into(),
            state: state.into(),
            result,
        };
        let report = interrupted(
            "id",
            vec![
                operation("fs.read · old", "completed", Some("o".repeat(REPORT))),
                operation("fs.read · new", "completed", Some("fresh".into())),
                operation("shell.exec · make", "uncertain", None),
            ],
        );
        let result = |index: usize| report.pointer(&format!("/operations/{index}/result"));
        assert_eq!(result(0), Some(&json!("[Left out to save space]")));
        assert_eq!(result(1), Some(&json!("fresh")));
        assert_eq!(result(2), None);
        assert_eq!(
            report.pointer("/operations/2/state"),
            Some(&json!("uncertain"))
        );
    }
}
