//! On-demand reads only. Windows share the server's GitHub CLI identity and quota.
use crate::{Fault, Host, Result};
use axum::{
    Json,
    extract::{Path, State},
};
use dux_protocol::pull_request::View;
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::{io::AsyncReadExt, process::Command, sync::OnceCell};

mod github;

const FRESH: Duration = Duration::from_secs(15);
const MAX_READS: usize = 32;
type Read = Arc<OnceCell<(Instant, View)>>;

#[derive(Default)]
pub(crate) struct Cache {
    reads: Mutex<HashMap<Branch, Read>>,
    paused: Mutex<Option<Instant>>,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct Branch {
    repository: String,
    name: String,
    head: String,
}

impl Cache {
    fn slot(&self, branch: &Branch) -> Result<Read> {
        let mut reads = self.reads.lock().map_err(|_poisoned| Fault::Busy)?;
        reads.retain(|_, read| match read.get() {
            Some((at, _)) => at.elapsed() < FRESH,
            None => Arc::strong_count(read) > 1,
        });
        if let Some(read) = reads.get(branch) {
            return Ok(read.clone());
        }
        if reads.len() >= MAX_READS {
            return Err(Fault::Busy);
        }
        Ok(reads.entry(branch.clone()).or_default().clone())
    }

    async fn load(&self, branch: &Branch, fetch: impl Future<Output = String>) -> Result<View> {
        let slot = self.slot(branch)?;
        let (_, view) = slot
            .get_or_try_init(|| async {
                if self
                    .paused
                    .lock()
                    .map_err(|_poisoned| Fault::Busy)?
                    .is_some_and(|until| until > Instant::now())
                {
                    return Ok::<_, Fault>((
                        Instant::now(),
                        unavailable("GitHub rate limit reached. Try again after the quota resets."),
                    ));
                }
                let raw = fetch.await;
                let (result, pause) = github::response(branch, &raw, SystemTime::now());
                if let Some(delay) = pause {
                    let mut paused = self.paused.lock().map_err(|_poisoned| Fault::Busy)?;
                    *paused = (*paused).max(Instant::now().checked_add(delay));
                }
                Ok((Instant::now(), result))
            })
            .await?;
        Ok(view.clone())
    }
}

fn unavailable(message: &str) -> View {
    View::Unavailable(message.into())
}

pub(crate) async fn view(State(host): State<Host>, Path(space): Path<i64>) -> Result<Json<View>> {
    let Some(folder) = host.engine.call(move |e| e.current_folder(space)).await? else {
        return Ok(Json(unavailable(
            "Choose a project folder to see its pull request.",
        )));
    };
    let read = async {
        let Some(branch) = branch(folder).await else {
            return Ok(Json(unavailable(
                "Check out a branch with a github.com origin to view its pull request.",
            )));
        };
        host.pulls
            .load(&branch, github::fetch(&branch))
            .await
            .map(Json)
    };
    tokio::time::timeout(Duration::from_secs(9), read)
        .await
        .unwrap_or_else(|_| {
            Ok(Json(unavailable(
                "GitHub took too long to respond. Try again.",
            )))
        })
}

async fn output(command: &mut Command, limit: u64, require_success: bool) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut text = String::new();
    let bytes = child
        .stdout
        .take()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .await
        .ok()?;
    if u64::try_from(bytes).ok()? > limit {
        return None;
    }
    let status = child.wait().await.ok()?;
    (!require_success || status.success()).then(|| text.trim().to_owned())
}

async fn branch(folder: PathBuf) -> Option<Branch> {
    let git = async |args: &[&str]| {
        output(
            Command::new("git").current_dir(&folder).args(args),
            4096,
            true,
        )
        .await
    };
    let origin = git(&["config", "--get", "remote.origin.url"]).await?;
    let repository = repository(&origin)?.to_owned();
    let name = git(&["symbolic-ref", "--short", "HEAD"]).await?;
    let head = git(&["rev-parse", "--verify", "HEAD"]).await?;
    Some(Branch {
        repository,
        name,
        head,
    })
}

fn repository(origin: &str) -> Option<&str> {
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    [owner, name]
        .iter()
        .all(|part| {
            !matches!(*part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .then_some(path)
}

#[cfg(test)]
mod tests;
