//! Plain words for the operations a run performs, shared by every interface.

/// Every operation with what it is doing now and what it did. A test in the server keeps this list
/// complete, so a new operation never shows its internal name.
const WORDS: &[(&str, &str, &str)] = &[
    ("fs.read", "Reading", "Read"),
    ("fs.edit", "Editing", "Edited"),
    ("fs.patch", "Editing", "Edited"),
    ("fs.write", "Writing", "Wrote"),
    ("fs.list", "Looking in", "Looked in"),
    ("fs.glob", "Looking for", "Looked for"),
    ("fs.search", "Searching for", "Searched for"),
    ("shell.exec", "Running", "Ran"),
    ("scripts.run", "Running script", "Ran script"),
    ("scripts.save", "Saving a script", "Saved a script"),
    (
        "scripts.list",
        "Looking at saved scripts",
        "Looked at saved scripts",
    ),
    ("skills.load", "Loading skill", "Loaded skill"),
    ("skills.list", "Looking at skills", "Looked at skills"),
    ("schedules.create", "Setting a schedule", "Set a schedule"),
    (
        "schedules.list",
        "Looking at schedules",
        "Looked at schedules",
    ),
    (
        "schedules.remove",
        "Removing a schedule",
        "Removed a schedule",
    ),
    (
        "workflows.list",
        "Looking at workflows",
        "Looked at workflows",
    ),
    ("workflows.get", "Reading a workflow", "Read a workflow"),
    ("workflows.save", "Saving a workflow", "Saved a workflow"),
    ("workflows.run", "Starting a workflow", "Started a workflow"),
    ("hooks.on", "Setting up a reaction", "Set up a reaction"),
    ("hooks.off", "Removing a reaction", "Removed a reaction"),
    ("checks.watch", "Waiting for CI", "Started waiting for CI"),
    ("agent.spawn", "Starting a helper", "Started a helper"),
    (
        "agent.result",
        "Reading a helper’s result",
        "Read a helper’s result",
    ),
    ("agent.ask", "Asking a question", "Asked a question"),
    (
        "agent.answer",
        "Answering a question",
        "Answered a question",
    ),
    ("agent.send", "Sending a note", "Sent a note"),
    ("agent.steer", "Redirecting a helper", "Redirected a helper"),
    ("tasks.create", "Planning", "Planned the work"),
    (
        "tasks.tell",
        "Passing on your words",
        "Passed on your words",
    ),
    ("tasks.report", "Reporting progress", "Reported progress"),
    (
        "tasks.propose",
        "Asking for permission",
        "Asked for permission",
    ),
    ("projects.list", "Looking at projects", "Looked at projects"),
    ("chat.reply", "Answering", "Answered"),
];

/// Says what an operation does. `live` describes work that is still going on.
pub fn describe(label: &str, live: bool) -> String {
    let (name, target) = label.split_once(" · ").unwrap_or((label, ""));
    let Some((now, then)) = words(name) else {
        return label.to_owned();
    };
    let verb = if live { now } else { then };
    if target.is_empty() {
        verb.to_owned()
    } else {
        format!("{verb} {target}")
    }
}

fn words(name: &str) -> Option<(&'static str, &'static str)> {
    if let Some((_, now, then)) = WORDS.iter().find(|(known, ..)| *known == name) {
        return Some((now, then));
    }
    match name.split_once('.')?.0 {
        "space" | "topics" => Some(("Checking the conversation", "Checked the conversation")),
        "tasks" => Some(("Checking the work", "Checked the work")),
        _ => None,
    }
}

/// Reports whether an operation has words of its own.
pub fn known(name: &str) -> bool {
    words(name).is_some()
}
