use super::{Branch, Command, Duration, SystemTime, View, output, unavailable};
use dux_protocol::pull_request::{Check, PullRequest, Status};
use serde::Deserialize;

const QUERY: &str = r#"query($owner:String!, $name:String!, $branch:String!, $head:String!) {
  repository(owner:$owner, name:$name) {
    ref(qualifiedName:$branch) {
      associatedPullRequests(first:1, orderBy:{field:UPDATED_AT,direction:DESC}) { nodes { ...Details } }
    }
    object(expression:$head) {
      ... on Commit {
        associatedPullRequests(first:1, orderBy:{field:UPDATED_AT,direction:DESC}) { nodes { ...Details } }
      }
    }
  }
}
fragment Details on PullRequest {
  repository { nameWithOwner }
  headRepository { nameWithOwner }
  number title bodyText state isDraft headRefName baseRefName author { login }
  changedFiles additions deletions
  commits(last:1) { nodes { commit { statusCheckRollup {
    contexts(first:100) {
      pageInfo { hasNextPage }
      nodes {
        ... on CheckRun { name status conclusion detailsUrl checkSuite { workflowRun { event } } }
        ... on StatusContext { context state targetUrl }
      }
    }
  } } } }
}"#;

pub(super) async fn fetch(branch: &Branch) -> String {
    let Some((owner, name)) = branch.repository.split_once('/') else {
        return String::new();
    };
    // Raw fields keep branch names literal, including values beginning with @.
    output(
        Command::new("gh")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .args([
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "--include",
                "-f",
                &format!("query={QUERY}"),
                "-f",
                &format!("owner={owner}"),
                "-f",
                &format!("name={name}"),
                "-f",
                &format!("branch=refs/heads/{}", branch.name),
                "-f",
                &format!("head={}", branch.head),
            ]),
        512 * 1024,
        false,
    )
    .await
    .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Detail {
    repository: Repository,
    head_repository: Option<Repository>,
    number: u64,
    title: String,
    body_text: String,
    state: String,
    is_draft: bool,
    head_ref_name: String,
    base_ref_name: String,
    author: Option<Author>,
    changed_files: u64,
    additions: u64,
    deletions: u64,
    commits: Nodes<Revision>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
}
#[derive(Deserialize)]
struct Author {
    login: String,
}
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}
#[derive(Deserialize)]
struct Revision {
    commit: Commit,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<Rollup>,
}
#[derive(Deserialize)]
struct Rollup {
    contexts: Contexts,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    nodes: Vec<Context>,
    page_info: Page,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    has_next_page: bool,
}

#[derive(Deserialize)]
struct Suite {
    #[serde(rename = "workflowRun")]
    workflow_run: Option<Workflow>,
}

#[derive(Deserialize)]
struct Workflow {
    event: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Context {
    Run {
        name: String,
        status: String,
        conclusion: Option<String>,
        #[serde(rename = "detailsUrl")]
        details_url: Option<String>,
        #[serde(rename = "checkSuite")]
        check_suite: Option<Suite>,
    },
    Legacy {
        context: String,
        state: String,
        #[serde(rename = "targetUrl")]
        target_url: Option<String>,
    },
}

impl Context {
    fn check(self) -> Check {
        let (name, result, url) = match self {
            Self::Run {
                name,
                status,
                conclusion,
                details_url,
                check_suite,
            } => {
                let trigger = check_suite.and_then(|suite| suite.workflow_run);
                let label = match trigger.as_ref().map(|run| run.event.as_str()) {
                    Some("push") => format!("{name} · Push"),
                    Some("pull_request") => format!("{name} · PR"),
                    _ => name,
                };
                (label, conclusion.unwrap_or(status), details_url)
            }
            Self::Legacy {
                context,
                state,
                target_url,
            } => (context, state, target_url),
        };
        let status = match result.as_str() {
            "SUCCESS" => Status::Passed,
            "SKIPPED" | "NEUTRAL" => Status::Skipped,
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" | "STALE" => Status::Failed,
            _ => Status::Pending,
        };
        Check {
            name,
            status,
            url: url.filter(|link| link.starts_with("https://")),
        }
    }
}

fn detail(branch: &Branch, body: &serde_json::Value) -> Option<View> {
    // A read-only credential can see checks without access to their workflow metadata.
    if let Some(errors) = body.get("errors") {
        for error in errors.as_array()? {
            let path = error.get("path")?.as_array()?;
            if !path
                .iter()
                .any(|field| field == "workflowRun" || field == "checkSuite")
            {
                return None;
            }
        }
    }
    let repository = body.pointer("/data/repository")?;
    // The remote ref can disappear at merge while the local checkout remains.
    let source = match repository.get("ref")? {
        serde_json::Value::Null => repository.get("object"),
        reference => Some(reference),
    };
    let pull = source
        .and_then(|node| {
            Nodes::<Detail>::deserialize(node.get("associatedPullRequests")?)
                .ok()?
                .nodes
                .pop()
        })
        .filter(|pr| {
            pr.head_ref_name == branch.name
                && pr.head_repository.as_ref().is_some_and(|repo| {
                    repo.name_with_owner
                        .eq_ignore_ascii_case(&branch.repository)
                })
        });
    let Some(pr) = pull else {
        return Some(View::Missing {
            repository: branch.repository.clone(),
            branch: branch.name.clone(),
        });
    };
    let mut checks = Vec::new();
    let mut more_checks = false;
    if let Some(rollup) = pr
        .commits
        .nodes
        .into_iter()
        .next()?
        .commit
        .status_check_rollup
    {
        more_checks = rollup.contexts.page_info.has_next_page;
        checks.extend(rollup.contexts.nodes.into_iter().map(Context::check));
        checks.sort_by_key(|check| check.status);
    }
    Some(View::Found(Box::new(PullRequest {
        repository: pr.repository.name_with_owner,
        number: pr.number,
        title: pr.title,
        description: pr.body_text,
        state: if pr.is_draft && pr.state == "OPEN" {
            "DRAFT".into()
        } else {
            pr.state
        },
        branch: pr.head_ref_name,
        base: pr.base_ref_name,
        author: pr.author.map(|a| a.login),
        files: pr.changed_files,
        additions: pr.additions,
        deletions: pr.deletions,
        checks,
        more_checks,
    })))
}

pub(super) fn response(branch: &Branch, raw: &str, now: SystemTime) -> (View, Option<Duration>) {
    let Some((headers, json)) = raw
        .split_once("\r\n\r\n")
        .or_else(|| raw.split_once("\n\n"))
    else {
        return (
            unavailable(
                "Install GitHub CLI and sign in with gh auth login on the server, then retry.",
            ),
            None,
        );
    };
    let header = |key: &str| {
        headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .and_then(|(_, value)| value.trim().parse::<u64>().ok())
    };
    let retry = header("retry-after");
    let code = headers.split_whitespace().nth(1);
    let body: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let limited = retry.is_some()
        || header("x-ratelimit-remaining") == Some(0)
        || code == Some("429")
        || body.pointer("/errors/0/type").and_then(|v| v.as_str()) == Some("RATE_LIMITED")
        || (code == Some("403") && json.to_ascii_lowercase().contains("rate limit"));
    let pause = limited.then(|| {
        let reset = header("x-ratelimit-reset").and_then(|reset| {
            reset.checked_sub(now.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs())
        });
        Duration::from_secs(retry.or(reset).unwrap_or(60).clamp(1, 86400))
    });
    if code == Some("200")
        && let Some(view) = detail(branch, &body)
    {
        return (view, pause);
    }
    let message = if limited {
        "GitHub rate limit reached. Try again after the quota resets."
    } else if matches!(code, Some("401" | "403" | "404")) || body.get("errors").is_some() {
        "GitHub could not read this repository. Check the server account’s access."
    } else {
        "Could not load the pull request from GitHub. Try again."
    };
    (unavailable(message), pause)
}
