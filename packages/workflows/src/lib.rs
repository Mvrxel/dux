pub mod orchestration;
pub mod queue;
use dux_protocol::{Run, Status};

pub enum Action {
    Draft(String),
    RequestRevision,
    Revise(String),
    RequestApproval(&'static str),
}

pub struct Workflow {
    pub name: &'static str,
    pub next: fn(&Run, &[String]) -> Option<Action>,
}

const PLUGINS: &[Workflow] = &[
    Workflow {
        name: "solo",
        next: solo,
    },
    Workflow {
        name: "reviewed",
        next: reviewed,
    },
];

pub fn find(name: &str) -> Option<&'static Workflow> {
    PLUGINS.iter().find(|plugin| plugin.name == name)
}

fn draft(task: &str, instructions: &[String]) -> Action {
    let mut parts = task.split(';').map(str::trim).filter(|s| !s.is_empty());
    let mut note = format!("# {}\n", parts.next().unwrap_or(task));
    for step in parts.chain(instructions.iter().map(|s| s.trim())) {
        note.push_str(&format!("\n- [ ] {step}"));
    }
    Action::Draft(note)
}

fn solo(run: &Run, instructions: &[String]) -> Option<Action> {
    match run.status {
        Status::Queued => Some(draft(&run.task, instructions)),
        Status::Drafted => Some(Action::RequestApproval("Draft ready for approval")),
        _ => None,
    }
}

fn reviewed(run: &Run, instructions: &[String]) -> Option<Action> {
    match run.status {
        Status::Queued => Some(draft(&run.task, instructions)),
        Status::Drafted if !has_verification(&run.draft) => Some(Action::RequestRevision),
        Status::Revising => Some(Action::Revise(format!(
            "{}\n- [ ] Verify the result and record the evidence.",
            run.draft
        ))),
        Status::Drafted | Status::Revised => Some(Action::RequestApproval(
            "Reviewer confirmed a verification step",
        )),
        _ => None,
    }
}

fn has_verification(draft: &str) -> bool {
    draft
        .lines()
        .filter_map(|line| line.strip_prefix("- [ ] "))
        .filter_map(|step| step.split_whitespace().next())
        .any(|verb| {
            ["test", "verify", "check"]
                .iter()
                .any(|v| v.eq_ignore_ascii_case(verb))
        })
}
