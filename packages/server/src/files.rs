//! Inspect the current worktree, not the history of any particular run.
use crate::{Fault, Host, Result};
use axum::{
    Json,
    extract::{Path as Param, State},
};
use dux_protocol::files::{Change, Document, Files, Kind, Line};
use git2::{Delta, DiffOptions, ErrorCode, FileMode, Patch, Repository};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};
use tokio::sync::Semaphore;

const MAX_FILES: usize = 64;
const MAX_LINES: usize = 400;
const MAX_DOCUMENT: usize = 32 * 1024;
const MAX_BYTES: usize = 192 * 1024;
static READERS: Semaphore = Semaphore::const_new(2);

pub(crate) async fn inspect(
    State(host): State<Host>,
    Param(space): Param<i64>,
) -> Result<Json<Files>> {
    let permit = READERS.try_acquire().map_err(|_busy| Fault::Busy)?;
    let root = host.engine.call(move |engine| engine.folder(space)).await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        snapshot(&root, host.code.profile()).map(Json)
    })
    .await
    .map_err(|e| Fault::Storage(e.into()))?
}

fn visible(root: &Path, profile: &Path, path: &Path) -> bool {
    path.as_os_str().len() <= 1024 && !root.join(path).starts_with(profile)
        && path.components().all(|part| matches!(part, Component::Normal(name)
            if name.to_str().is_some_and(|s| !s.starts_with('.') && !s.chars().any(char::is_control))))
}

fn markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown"))
}

// Open each component from its parent so that a replaced folder cannot redirect a read.
fn read(root: &Path, path: &Path, limit: usize) -> Option<Vec<u8>> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut fd = open(root, flags | OFlags::DIRECTORY, Mode::empty()).ok()?;
    for name in path.iter() {
        fd = openat(fd, name, flags, Mode::empty()).ok()?;
    }
    let file = fs::File::from(fd);
    if !file.metadata().ok()?.is_file() || rustix::fs::fstat(&file).ok()?.st_nlink != 1 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).ok()? + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn document(root: &Path, path: &Path, budget: &mut usize) -> Option<Document> {
    let limit = MAX_DOCUMENT.min(*budget);
    let mut bytes = read(root, path, limit)?;
    if bytes.contains(&0) {
        return None;
    }
    let partial = bytes.len() > limit;
    bytes.truncate(limit);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    *budget = budget.saturating_sub(text.len());
    Some(Document {
        path: path.to_str()?.into(),
        text,
        partial,
    })
}

fn preview(
    change: &mut Change,
    patch: &Patch<'_>,
    budget: &mut usize,
) -> std::result::Result<(), git2::Error> {
    let (_, added, removed) = patch.line_stats()?;
    change.added = added;
    change.removed = removed;
    for hunk in 0..patch.num_hunks() {
        let (header, count) = patch.hunk(hunk)?;
        change.lines.push(Line {
            old: None,
            new: None,
            text: format!(
                "@@ -{},{} +{},{} @@",
                header.old_start(),
                header.old_lines(),
                header.new_start(),
                header.new_lines()
            ),
        });
        for index in 0..count {
            let line = patch.line_in_hunk(hunk, index)?;
            let text = String::from_utf8_lossy(line.content());
            if change.lines.len() >= MAX_LINES || text.len() > *budget || text.len() > 4096 {
                change.partial = true;
                return Ok(());
            }
            *budget -= text.len();
            change.lines.push(Line {
                old: line.old_lineno(),
                new: line.new_lineno(),
                text: text.trim_end_matches(['\r', '\n']).to_owned(),
            });
        }
    }
    Ok(())
}

fn git(error: git2::Error) -> Fault {
    Fault::Storage(error.into())
}

fn snapshot(root: &Path, profile: &Path) -> Result<Files> {
    if root.canonicalize().as_deref().ok() != Some(root) || root.starts_with(profile) {
        return Err(Fault::Conflict("Choose an available project folder."));
    }
    let mut files = Files::default();
    let mut docs = std::collections::BTreeSet::new();
    let mut budget = MAX_BYTES;
    if root.join(".git").exists() {
        let repo = Repository::open(root).map_err(git)?;
        if repo.workdir() != Some(root) {
            return Err(Fault::Conflict("Open the working tree of this repository."));
        }
        files.repository = true;
        let tree = match repo.head() {
            Ok(head) => Some(head.peel_to_tree().map_err(git)?),
            Err(e) if e.code() == ErrorCode::UnbornBranch => None,
            Err(e) => return Err(git(e)),
        };
        let mut options = DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .ignore_submodules(true)
            .max_size(1024 * 1024);
        let diff = repo
            .diff_tree_to_workdir_with_index(tree.as_ref(), Some(&mut options))
            .map_err(git)?;
        for delta in diff.deltas() {
            let Some(path) = delta.new_file().path() else {
                continue;
            };
            if !visible(root, profile, path)
                || [delta.old_file(), delta.new_file()]
                    .iter()
                    .any(|f| matches!(f.mode(), FileMode::Link | FileMode::Commit | FileMode::Tree))
            {
                continue;
            }
            if files.changes.len() >= MAX_FILES || budget == 0 {
                files.partial = true;
                break;
            }
            let Some(name) = path.to_str() else { continue };
            let kind = match delta.status() {
                Delta::Added | Delta::Untracked => Kind::Added,
                Delta::Deleted => Kind::Deleted,
                Delta::Conflicted => Kind::Conflict,
                _ => Kind::Modified,
            };
            if markdown(path) && kind != Kind::Deleted {
                docs.insert(path.to_owned());
            }
            let mut change = Change {
                path: name.to_owned(),
                kind,
                added: 0,
                removed: 0,
                lines: Vec::new(),
                binary: false,
                partial: false,
            };
            // Read only regular files in this Space, never a symlink or hard link.
            const MAX_FILE: usize = 1024 * 1024;
            let current = if change.kind == Kind::Deleted {
                Vec::new()
            } else if let Some(data) = read(root, path, MAX_FILE) {
                data
            } else {
                continue;
            };
            let old = delta.old_file().id();
            let oversized = current.len() > MAX_FILE
                || (!old.is_zero()
                    && repo.odb().map_err(git)?.read_header(old).map_err(git)?.0 > MAX_FILE);
            if oversized {
                change.binary = true;
            } else {
                let blob = (!old.is_zero())
                    .then(|| repo.find_blob(old))
                    .transpose()
                    .map_err(git)?;
                let previous = blob.as_ref().map_or(&[][..], git2::Blob::content);
                let patch =
                    Patch::from_buffers(previous, None, &current, None, None).map_err(git)?;
                if patch.delta().flags().is_binary() {
                    change.binary = true;
                } else {
                    preview(&mut change, &patch, &mut budget).map_err(git)?;
                }
            }
            files.changes.push(change);
        }
        for entry in repo.index().map_err(git)?.iter() {
            if let Ok(name) = std::str::from_utf8(&entry.path) {
                let path = Path::new(name);
                if markdown(path) && visible(root, profile, path) {
                    docs.insert(path.to_owned());
                }
            }
            if docs.len() > MAX_FILES {
                files.partial = true;
                break;
            }
        }
    } else {
        for item in fs::read_dir(root)
            .map_err(|e| Fault::Storage(e.into()))?
            .take(1000)
        {
            let path =
                std::path::PathBuf::from(item.map_err(|e| Fault::Storage(e.into()))?.file_name());
            if markdown(&path) && visible(root, profile, &path) {
                docs.insert(path);
            }
        }
    }
    let mut budget = MAX_BYTES;
    for path in docs {
        if files.documents.len() >= MAX_FILES || budget == 0 {
            files.partial = true;
            break;
        }
        if let Some(doc) = document(root, &path, &mut budget) {
            files.documents.push(doc);
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_compare_the_live_folder_to_head() {
        let tmp = tempfile::tempdir().expect("temporary project");
        let root = tmp.path().canonicalize().expect("canonical path");
        let repo = Repository::init(&root).expect("repository");
        let mut index = repo.index().expect("index");
        for name in ["notes.md", "gone.txt"] {
            fs::write(root.join(name), "before\n").expect("initial file");
            index.add_path(Path::new(name)).expect("track");
        }
        index.write().expect("persist");
        let tree = repo
            .find_tree(index.write_tree().expect("tree id"))
            .expect("tree");
        let author = git2::Signature::now("Tester", "tester@example.com").expect("signature");
        repo.commit(Some("HEAD"), &author, &author, "initial", &tree, &[])
            .expect("commit");
        fs::write(root.join("notes.md"), "after\n").expect("edit");
        fs::remove_file(root.join("gone.txt")).expect("delete");
        fs::write(root.join("new.txt"), "hello\n").expect("new file");
        fs::write(root.join("data.bin"), [0, 1]).expect("binary");
        fs::write(root.join(".env"), "private").expect("hidden");
        let files = snapshot(&root, &root.join("profile")).expect("read changes");
        assert_eq!(files.changes.len(), 4);
        let changed = |path: &str| {
            files
                .changes
                .iter()
                .find(|f| f.path == path)
                .expect("changed file")
        };
        assert_eq!(changed("new.txt").added, 1);
        assert_eq!(changed("gone.txt").kind, Kind::Deleted);
        assert_eq!(changed("notes.md").removed, 1);
        assert!(changed("data.bin").binary);
        assert_eq!(files.documents.first().expect("document").text, "after\n");
    }

    #[test]
    fn limits_new_files_and_excludes_links_and_profile() {
        let tmp = tempfile::tempdir().expect("temporary project");
        let root = tmp.path().canonicalize().expect("canonical path");
        let profile = root.join("profile");
        fs::create_dir(&profile).expect("profile");
        fs::write(profile.join("secret.md"), "private").expect("profile data");
        #[cfg(unix)]
        std::os::unix::fs::symlink(profile.join("secret.md"), root.join("link.md")).expect("link");
        fs::write(root.join("new.md"), "line\n".repeat(MAX_DOCUMENT)).expect("long document");
        let plain = snapshot(&root, &profile).expect("ordinary folder");
        assert!(!plain.repository);
        assert_eq!(plain.documents.len(), 1);
        assert!(plain.documents.first().expect("document").partial);
        let _repo = Repository::init(&root).expect("unborn repo");
        let files = snapshot(&root, &profile).expect("no commits yet");
        assert_eq!(files.changes.len(), 1);
        assert!(files.changes.first().expect("new file").partial);
    }
}
