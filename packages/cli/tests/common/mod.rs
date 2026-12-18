pub mod server;

use std::time::Duration;

/// An HTTP client that reports error statuses as responses and never uses a proxy.
pub fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}
