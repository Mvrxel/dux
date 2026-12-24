use super::*;
use dux_protocol::pull_request::Status;
use std::cell::Cell;

const TWO_CHECKS: &str = r#"HTTP/2.0 200 OK
X-RateLimit-Remaining: 4999

{"data":{"repository":{"ref":{"associatedPullRequests":{"nodes":[{
    "repository":{"nameWithOwner":"upstream/project"},
    "headRepository":{"nameWithOwner":"example/project"},
    "number":42,"bodyText":"Include the complete path when filtering local projects.","title":"Search projects by folder","isDraft":false,"state":"OPEN",
    "headRefName":"search","baseRefName":"main","author":{"login":"atlas"},
    "changedFiles":3,"additions":64,"deletions":18,
    "commits":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{
        "pageInfo":{"hasNextPage":false},"nodes":[
        {"name":"Desktop","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://github.com/example"},
        {"context":"Integration","state":"FAILURE","targetUrl":"file:///tmp/test"}]
    }}}}]}
}]}}}}}"#;

fn branch() -> Branch {
    Branch {
        repository: "example/project".into(),
        name: "search".into(),
        head: "abc".into(),
    }
}

#[tokio::test]
async fn two_windows_share_one_detail_read_including_both_checks() {
    let cache = Cache::default();
    let key = branch();
    let calls = Cell::new(0);
    let fetch = async || {
        calls.set(calls.get() + 1);
        tokio::task::yield_now().await;
        TWO_CHECKS.to_owned()
    };
    let (first, second) = tokio::join!(cache.load(&key, fetch()), cache.load(&key, fetch()));
    for view in [first, second, cache.load(&key, fetch()).await] {
        let view = view.expect("snapshot available");
        let checks = match &view {
            View::Found(pr) => {
                assert_eq!(pr.repository, "upstream/project");
                Some(&pr.checks)
            }
            _ => None,
        }
        .expect("PR found");
        assert_eq!(checks.len(), 2);
        let failed = checks.first().expect("failed check comes first");
        assert_eq!(failed.status, Status::Failed);
        assert!(failed.url.is_none());
        assert_eq!(checks.last().expect("passing check").status, Status::Passed);
    }
    assert_eq!(calls.get(), 1);
    let updated = Branch {
        head: "def".into(),
        ..key
    };
    cache
        .load(&updated, fetch())
        .await
        .expect("new commit refreshes checks");
    assert_eq!(calls.get(), 2);
}

#[tokio::test]
async fn pause_applies_to_other_branches() {
    let cache = Cache::default();
    let key = branch();
    let response = "HTTP/2.0 403 Forbidden\r\nRetry-After: 45\r\n\r\n{}".to_owned();
    cache
        .load(&key, async { response })
        .await
        .expect("limit returned in view");
    let other = Branch {
        name: "other".into(),
        ..key
    };
    assert!(
        matches!(cache.load(&other, async { TWO_CHECKS.to_owned() }).await,
        Ok(View::Unavailable(message)) if message.contains("rate limit"))
    );
}

#[test]
fn no_checks_or_missing_pull_are_not_success() {
    let key = branch();
    let empty = TWO_CHECKS.replace(
        "\"statusCheckRollup\":{",
        "\"statusCheckRollup\":null, \"ignored\":{",
    );
    assert!(
        matches!(github::response(&key,&empty,SystemTime::now()).0,View::Found(pr) if pr.checks.is_empty())
    );
    let none = "HTTP/2.0 200 OK\n\n{\"data\":{\"repository\":{\"ref\":null}}}";
    assert!(matches!(
        github::response(&key, none, SystemTime::now()).0,
        View::Missing { .. }
    ));
    assert!(matches!(
        github::response(&key, "", SystemTime::now()).0,
        View::Unavailable(_)
    ));
}

#[test]
fn a_deleted_branch_uses_its_commit_without_matching_another_fork() {
    let deleted = TWO_CHECKS
        .replace(r#""ref":{"#, r#""ref":null,"object":{"#)
        .replace("OPEN", "MERGED");
    let view = |raw: &str| github::response(&branch(), raw, SystemTime::now()).0;
    assert!(matches!(view(&deleted), View::Found(pr) if pr.state == "MERGED"));
    assert!(matches!(
        view(&deleted.replace("example/project", "other/project")),
        View::Missing { .. }
    ));
    assert!(matches!(
        view(&deleted.replace("search", "other")),
        View::Missing { .. }
    ));
}

#[test]
fn restrict_origin_to_github() {
    assert_eq!(repository("git@github.com:team/app.git"), Some("team/app"));
    assert_eq!(repository("https://github.com/team/app"), Some("team/app"));
    assert_eq!(repository("https://github.com.evil/team/app"), None);
    assert_eq!(repository("https://github.com/team/app/sub"), None);
}

#[test]
fn identically_named_checks_keep_their_trigger() {
    let data = TWO_CHECKS.replace("\"name\":\"Desktop\"",r#""name":"Rust checks","checkSuite":{"workflowRun":{"event":"push"}}"#)
        .replace(r#""context":"Integration","state":"FAILURE""#,r#""name":"Rust checks","status":"COMPLETED","conclusion":"SUCCESS","checkSuite":{"workflowRun":{"event":"pull_request"}}"#);
    let view = github::response(&branch(), &data, SystemTime::now()).0;
    assert!(
        matches!(view,View::Found(pr) if pr.checks.iter().map(|c| c.name.as_str()).eq(["Rust checks · Push","Rust checks · PR"]))
    );
}
