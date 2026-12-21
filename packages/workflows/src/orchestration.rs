use dux_protocol::Notification;

#[derive(Debug, PartialEq, Eq)]
pub enum Continuation {
    Wait,
    Wake,
    RequireAuthorization,
    Finish { failed: bool },
}

pub struct Settlement {
    pub pending: bool,
    pub failed: bool,
    pub decision: bool,
    pub automated: bool,
    pub authorized: bool,
}

pub fn settle(input: Settlement) -> Continuation {
    if input.automated && !input.pending {
        Continuation::Finish {
            failed: input.failed,
        }
    } else if input.automated || (input.pending && !input.decision) {
        Continuation::Wait
    } else if input.authorized {
        Continuation::Wake
    } else {
        Continuation::RequireAuthorization
    }
}

pub fn notify(policy: Notification, failed: bool, proposed: bool) -> bool {
    match policy {
        Notification::Never => false,
        Notification::OnFailure => failed,
        Notification::Always => true,
        // A coordinator may finish quietly. A failure always reaches the user.
        Notification::Auto => proposed || failed,
    }
}
