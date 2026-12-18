use dux_protocol::{SearchHit, Topic};
use serde_json::Value;

/// Rank subjects only. A matching title or a client focus never authorizes steering.
pub fn rank(
    topics: &mut [Topic],
    query: &str,
    hits: &[SearchHit],
    anchored: impl Fn(&Topic) -> bool,
) {
    let query = query.to_lowercase();
    topics.sort_by_key(|topic| {
        let anchored = anchored(topic);
        let title = topic.title.to_lowercase();
        let matched = query.split(|c: char| !c.is_alphanumeric()).any(|term| {
            term.len() >= 3
                && title
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word == term)
        });
        let evidence = hits.iter().position(|hit| hit.topics.contains(&topic.id));
        (!anchored, !matched, evidence.unwrap_or(usize::MAX))
    });
}

/// A plugin can nominate existing IDs. Keep every omitted candidate in its prior order.
pub fn reorder(items: &mut [Value], ids: &[Value]) -> bool {
    if ids.len() > items.len()
        || ids.iter().enumerate().any(|(i, id)| {
            !id.is_i64()
                || ids.iter().take(i).any(|prior| prior == id)
                || !items.iter().any(|v| v.get("id") == Some(id))
        })
    {
        return false;
    }
    items.sort_by_key(|item| {
        ids.iter()
            .position(|id| Some(id) == item.get("id"))
            .unwrap_or(usize::MAX)
    });
    true
}
