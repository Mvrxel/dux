//! Choosing a folder on this machine from a client that may run on another one.
use crate::{Fault, Host, Result, routes::canonical};
use axum::{
    Json,
    extract::{Query, State},
};
use dux_protocol::{Listing, OpenProject, Space};
use serde::Deserialize;
use std::{
    io,
    path::{Path, PathBuf},
};

const MAX_PATH: usize = 4096;
const MAX_SCAN: usize = 10_000;
const MAX_FOLDERS: usize = 1000;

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
