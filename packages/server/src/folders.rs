//! Choosing a folder on this machine from a client that may run on another one.
use crate::{Fault, Host, Result, routes::canonical};
use axum::{
    Json,
    extract::{Query, State},
};
use dux_protocol::{Listing, OpenProject, Repositories, Space};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

const MAX_PATH: usize = 4096;
const MAX_SCAN: usize = 10_000;
const MAX_FOLDERS: usize = 1000;
/// Repositories offered to someone who has no project yet.
const MAX_REPOSITORIES: usize = 4;
/// How far below home to look, as in `~/code/github.com/someone/project`.
const DEPTH: usize = 4;
const LOOKING: Duration = Duration::from_secs(1);
/// Folders in home that hold no projects, or that macOS guards with a question to the user.
const PRIVATE: [&str; 8] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Browse {
    path: String,
}

/// Accepts an absolute path, or one under the home folder of the server's account.
fn resolve(path: &str, home: Option<PathBuf>) -> Result<PathBuf> {
    if path.len() > MAX_PATH {
        return Err(Fault::Invalid("That path is too long."));
    }
    if let Some(rest) = path.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let home = home.ok_or(Fault::Invalid("dux could not find your home folder."))?;
        return Ok(home.join(rest.trim_start_matches('/')));
    }
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(Fault::Invalid("Start the path with / or ~/."));
    }
    Ok(path)
}

fn unreadable(error: io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
            Fault::Invalid("This folder does not exist.")
        }
        io::ErrorKind::PermissionDenied => {
            Fault::Invalid("dux is not allowed to open this folder.")
        }
        _ => Fault::Storage(error.into()),
    }
}

fn list(directory: &Path) -> Result<Listing> {
    let mut folders = Vec::new();
    let mut partial = false;
    for (index, entry) in std::fs::read_dir(directory)
        .map_err(unreadable)?
        .enumerate()
    {
        if index == MAX_SCAN {
            partial = true;
            break;
        }
        let entry = entry.map_err(unreadable)?;
        let kind = entry.file_type().map_err(unreadable)?;
        // A link counts when it leads to a folder. A broken one is left out.
        if (kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()))
            && let Ok(name) = entry.file_name().into_string()
        {
            folders.push(name);
        }
    }
    folders.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    partial |= folders.len() > MAX_FOLDERS;
    folders.truncate(MAX_FOLDERS);
    Ok(Listing {
        directory: directory
            .to_str()
            .ok_or(Fault::Invalid("Invalid directory"))?
            .to_owned(),
        folders,
        partial,
    })
}

/// When someone last staged, committed or switched branches here. None without a repository of
/// its own: a linked worktree has a file named `.git` and belongs to another folder.
fn last_used(folder: &Path) -> Option<SystemTime> {
    let git = folder.join(".git");
    let time = |path: &Path| path.metadata().and_then(|m| m.modified()).ok();
    if !git.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    time(&git.join("HEAD")).max(time(&git.join("index")))
}

/// Looks through home, nearest folders first, until it has seen enough or runs out of time.
/// This is a suggestion, so a folder it cannot read is left out.
fn repositories(home: &Path) -> Repositories {
    let started = Instant::now();
    let mut found = Vec::new();
    let mut scanned = 0_usize;
    let mut queue = VecDeque::from([(home.to_owned(), 0)]);
    while let Some((folder, depth)) = queue.pop_front() {
        if depth > 0
            && let Some(used) = last_used(&folder)
        {
            found.extend(folder.to_str().map(|path| (used, path.to_owned())));
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > MAX_SCAN || started.elapsed() > LOOKING {
                queue.clear();
                break;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let skip = name.starts_with('.')
                || matches!(&*name, "node_modules" | "target" | "vendor")
                || (depth == 0 && PRIVATE.contains(&&*name));
            if depth < DEPTH && !skip && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                queue.push_back((entry.path(), depth + 1));
            }
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    found.truncate(MAX_REPOSITORIES);
    Repositories {
        folders: found.into_iter().map(|(_, path)| path).collect(),
    }
}

pub(crate) async fn suggest() -> Result<Json<Repositories>> {
    tokio::task::spawn_blocking(|| {
        let home = resolve("~", std::env::var_os("HOME").map(PathBuf::from))?;
        Ok(Json(repositories(&home)))
    })
    .await
    .map_err(|e| Fault::Storage(e.into()))?
}

pub(crate) async fn browse(Query(input): Query<Browse>) -> Result<Json<Listing>> {
    tokio::task::spawn_blocking(move || {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        list(&resolve(&input.path, home)?).map(Json)
    })
    .await
    .map_err(|e| Fault::Storage(e.into()))?
}

pub(crate) async fn open(
    State(host): State<Host>,
    Json(input): Json<OpenProject>,
) -> Result<Json<Space>> {
    let directory = canonical(input.directory)
        .await?
        .to_str()
        .ok_or(Fault::Invalid("Invalid directory"))?
        .to_owned();
    host.change(move |e| e.open_project(input.request_id, directory, input.name))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_shows_only_folders_and_explains_a_wrong_path() {
        let root = tempfile::tempdir().expect("folder");
        for name in ["beta", "Alpha", ".hidden"] {
            std::fs::create_dir(root.path().join(name)).expect("seed");
        }
        std::fs::write(root.path().join("notes.txt"), "text").expect("seed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(root.path().join("beta"), root.path().join("linked")).expect("link");
            symlink(root.path().join("gone"), root.path().join("broken")).expect("link");
        }
        let found = list(root.path()).expect("list");
        #[cfg(unix)]
        assert_eq!(found.folders, [".hidden", "Alpha", "beta", "linked"]);
        assert!(!found.partial);
        for wrong in ["gone", "notes.txt"] {
            assert!(matches!(
                list(&root.path().join(wrong)),
                Err(Fault::Invalid("This folder does not exist."))
            ));
        }
    }

    #[test]
    fn suggestions_are_the_repositories_used_last() {
        let home = tempfile::tempdir().expect("home");
        let seed = |path: &str, age: u64| {
            let git = home.path().join(path).join(".git");
            std::fs::create_dir_all(&git).expect("repository");
            let head = std::fs::File::create(git.join("HEAD")).expect("head");
            let used = SystemTime::now() - Duration::from_secs(age * 3600);
            head.set_modified(used).expect("age");
        };
        seed("code/old", 9);
        seed("code/shop", 1);
        seed("code/shop/examples/nested", 0);
        seed("src/github.com/someone/site", 2);
        seed("notes", 3);
        seed("code/api", 4);
        for hidden in [
            ".cache/tool",
            "Documents/taxes",
            "code/app/node_modules/dep",
        ] {
            seed(hidden, 0);
        }
        seed("a/b/c/d/too-deep", 0);
        let linked = home.path().join("code/worktree");
        std::fs::create_dir(&linked).expect("worktree");
        std::fs::write(linked.join(".git"), "gitdir: elsewhere").expect("link");

        let expected = [
            "code/shop",
            "src/github.com/someone/site",
            "notes",
            "code/api",
        ];
        let paths = expected.map(|path| home.path().join(path).to_string_lossy().into_owned());
        assert_eq!(repositories(home.path()).folders, paths);
        assert!(repositories(&home.path().join("gone")).folders.is_empty());
    }

    #[test]
    fn paths_start_at_the_root_or_at_home() {
        let home = || Some(PathBuf::from("/home/me"));
        for (typed, expected) in [
            ("~", "/home/me"),
            ("~/", "/home/me"),
            ("~/code/", "/home/me/code"),
            ("/srv/", "/srv"),
        ] {
            assert_eq!(resolve(typed, home()).expect("valid"), Path::new(expected));
        }
        assert!(resolve("code", home()).is_err());
        assert!(resolve("~other/code", home()).is_err());
        assert!(resolve("~/code", None).is_err());
        assert!(resolve(&format!("/{}", "a".repeat(MAX_PATH)), home()).is_err());
    }
}
