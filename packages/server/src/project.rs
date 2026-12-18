use crate::{Fault, Host, Result};
use axum::{
    Json,
    extract::{Path as Param, State},
};
use dux_agent::Skill;
use dux_protocol::SkillInfo;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_SOURCE: u64 = 32 * 1024;
const MAX_SKILLS: usize = 512;

pub(crate) struct Project {
    pub instructions: Option<String>,
    pub skills: Vec<Skill>,
}

fn storage(err: io::Error) -> Fault {
    Fault::Storage(err.into())
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn roots(directory: &Path) -> impl Iterator<Item = PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    std::iter::once(directory.to_path_buf()).chain(home)
}

// Only ordinary files below the chosen root can contribute model instructions.
fn source(root: &Path, relative: &Path) -> Result<Option<PathBuf>> {
    let path = root.join(relative);
    let canonical = match path.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage(error)),
    };
    if canonical != path || !canonical.is_file() {
        return Ok(None);
    }
    Ok(Some(canonical))
}

fn read(path: &Path) -> Result<String> {
    let mut body = String::new();
    fs::File::open(path)
        .map_err(storage)?
        .take(MAX_SOURCE + 1)
        .read_to_string(&mut body)
        .map_err(storage)?;
    if body.len() as u64 > MAX_SOURCE {
        return Err(Fault::Invalid("An instruction file exceeds 32 KiB."));
    }
    Ok(body)
}

fn skill_file(root: &Path, name: &str) -> Result<Option<PathBuf>> {
    if !valid_name(name) {
        return Err(Fault::Invalid("Invalid skill name."));
    }
    let path = Path::new(".agents/skills").join(name).join("SKILL.md");
    source(root, &path)
}

pub(crate) fn load(directory: &Path, names: &[String]) -> Result<Project> {
    let instructions = source(directory, Path::new("AGENTS.md"))?
        .as_deref()
        .map(read)
        .transpose()?;
    let mut skills = Vec::new();
    for name in names {
        let mut selected = None;
        for root in roots(directory) {
            if let Some(path) = skill_file(&root, name)? {
                selected = Some(read(&path)?);
                break;
            }
        }
        skills.push(Skill {
            name: name.clone(),
            instructions: selected.ok_or(Fault::Invalid("Skill not found. Check /skills."))?,
        });
    }
    Ok(Project {
        instructions,
        skills,
    })
}

fn description(path: &Path) -> Result<String> {
    let mut head = Vec::new();
    fs::File::open(path)
        .map_err(storage)?
        .take(4096)
        .read_to_end(&mut head)
        .map_err(storage)?;
    let source = String::from_utf8_lossy(&head);
    let mut lines = source.lines();
    if lines.next() != Some("---") {
        return Ok(String::new());
    }
    let text = lines
        .take_while(|line| *line != "---")
        .find_map(|line| line.strip_prefix("description:"))
        .unwrap_or("");
    Ok(text
        .trim()
        .trim_matches(['\'', '"'])
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect())
}

pub(crate) fn catalog(directory: &Path) -> Result<Vec<SkillInfo>> {
    let mut found = BTreeMap::new();
    for root in roots(directory) {
        let folder = root.join(".agents/skills");
        let folder = match folder.canonicalize() {
            Ok(path) if path == folder => path,
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(storage(error)),
        };
        for entry in fs::read_dir(folder).map_err(storage)?.take(MAX_SKILLS) {
            let Ok(name) = entry.map_err(storage)?.file_name().into_string() else {
                continue;
            };
            if !valid_name(&name) || found.contains_key(&name) {
                continue;
            }
            if let Some(path) = skill_file(&root, &name)? {
                found.insert(
                    name.clone(),
                    SkillInfo {
                        name,
                        description: description(&path)?,
                    },
                );
            }
            if found.len() >= MAX_SKILLS {
                return Ok(found.into_values().collect());
            }
        }
    }
    Ok(found.into_values().collect())
}

pub(super) async fn skills(
    State(host): State<Host>,
    Param(space): Param<i64>,
) -> Result<Json<Vec<SkillInfo>>> {
    let directory = host
        .engine
        .call(move |engine| engine.directory(space))
        .await?;
    tokio::task::spawn_blocking(move || catalog(&directory).map(Json))
        .await
        .map_err(|e| Fault::Storage(e.into()))?
}
