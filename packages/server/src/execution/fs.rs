mod edit;

pub(super) use edit::Edit;

use aws_lc_rs::digest::{SHA256, digest};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use regex_automata::meta::Regex;
use rustix::fs::{self, Mode, OFlags, ResolveFlags};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

const FILE_LIMIT: u64 = 1024 * 1024;
const PAGE: usize = 64 * 1024;
const ENTRIES: usize = 500;

/// The change an approval shows, and the hash of the content it was computed from.
pub(super) struct Preview {
    pub detail: String,
    pub hash: Option<String>,
}

#[derive(Clone)]
pub(super) struct Workspace {
    pub root: PathBuf,
    pub home: PathBuf,
}

fn deny() -> io::Error {
    io::Error::other("Unavailable workspace path")
}

fn hash(data: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, data.as_bytes()))
}

fn open(parent: &File, path: &Path, flags: OFlags) -> io::Result<File> {
    Ok(fs::openat2(
        parent,
        path,
        flags | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?
    .into())
}

fn contents(file: &File) -> io::Result<String> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(deny());
    }
    let mut text = String::new();
    file.take(FILE_LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > FILE_LIMIT {
        return Err(io::Error::other("File exceeds 1 MiB"));
    }
    Ok(text)
}

fn changed() -> io::Error {
    io::Error::other("File changed. Read it again.")
}

fn exists() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "File already exists. Use fs.edit, or read it and pass its hash as expectedHash.",
    )
}

/// Parent and file name of a path that already passed `check`.
fn split(path: &Path) -> io::Result<(&Path, &std::ffi::OsStr)> {
    Ok((
        path.parent().unwrap_or(Path::new("")),
        path.file_name().ok_or_else(deny)?,
    ))
}

impl Workspace {
    /// Accepts the spellings a model picks for a project path: `.`, `./file` or an absolute path.
    pub fn relative(&self, path: String) -> String {
        let inner = Path::new(&path)
            .strip_prefix(&self.root)
            .ok()
            .and_then(Path::to_str)
            .unwrap_or(&path);
        match inner {
            "." => String::new(),
            inner => inner.strip_prefix("./").unwrap_or(inner).to_owned(),
        }
    }

    fn check(&self, path: &Path) -> io::Result<()> {
        if path.as_os_str().len() > 1024
            || self.root.join(path).starts_with(&self.home)
            || path.components().any(|c| {
                !matches!(c, Component::Normal(_))
                    || matches!(
                        c.as_os_str().to_str(),
                        Some(".git" | ".ssh" | ".aws" | ".gnupg" | ".config" | ".codex" | ".netrc")
                    )
                    || c.as_os_str().to_string_lossy().starts_with(".env")
            })
        {
            return Err(deny());
        }
        Ok(())
    }

    fn directory(&self) -> io::Result<File> {
        self.check(Path::new(""))?;
        Ok(fs::openat2(
            fs::CWD,
            &self.root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?
        .into())
    }

    pub fn text(&self, path: &str) -> io::Result<String> {
        self.check(Path::new(path))?;
        contents(&open(&self.directory()?, Path::new(path), OFlags::RDONLY)?)
    }

    /// Whole lines from `offset`, up to 64 KiB. Only a complete file has a hash, so a page can
    /// never be written back over the rest.
    pub fn read(
        &self,
        path: &str,
        offset: Option<usize>,
        limit: Option<usize>,
    ) -> io::Result<Value> {
        let text = self.text(path)?;
        let start = offset.unwrap_or(1).max(1);
        let mut page = String::new();
        let mut next = None;
        for (index, line) in text.split_inclusive('\n').enumerate().skip(start - 1) {
            let full = limit.is_some_and(|limit| index - (start - 1) >= limit.max(1));
            if full || page.len() + line.len() > PAGE {
                if page.is_empty() {
                    return Err(io::Error::other(format!(
                        "Line {} exceeds 64 KiB",
                        index + 1
                    )));
                }
                next = Some(index + 1);
                break;
            }
            page.push_str(line);
        }
        Ok(match next {
            None if start == 1 => json!({"path":path,"text":page,"hash":hash(&text)}),
            next => json!({"path":path,"text":page,"nextOffset":next}),
        })
    }

    pub fn list(&self, path: &str) -> io::Result<Value> {
        self.check(Path::new(path))?;
        let mut entries = Vec::new();
        for entry in fs::Dir::read_from(&self.parent(Path::new(path))?)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if matches!(name, "." | "..") || self.check(&Path::new(path).join(name)).is_err() {
                continue;
            }
            let kind = match entry.file_type() {
                fs::FileType::Directory => "directory",
                fs::FileType::RegularFile => "file",
                fs::FileType::Symlink => "link",
                _ => continue,
            };
            entries.push((name.to_owned(), kind));
            if entries.len() > ENTRIES {
                return Err(io::Error::other(
                    "Directory has over 500 entries. Use fs.glob with a narrower pattern.",
                ));
            }
        }
        entries.sort();
        Ok(entries
            .into_iter()
            .map(|(name, kind)| json!({"name":name,"type":kind}))
            .collect())
    }

    /// Opens a directory below the root. An empty path is the root itself.
    fn parent(&self, path: &Path) -> io::Result<File> {
        let root = self.directory()?;
        if path.as_os_str().is_empty() {
            return Ok(root);
        }
        open(&root, path, OFlags::DIRECTORY | OFlags::RDONLY)
    }

    pub fn working_directory(&self, path: &str) -> io::Result<PathBuf> {
        let path = Path::new(path);
        self.check(path)?;
        self.parent(path)?;
        Ok(self.root.join(path))
    }

    pub fn preview_edit(&self, path: &str, edits: &[Edit]) -> io::Result<Preview> {
        let text = self.text(path)?;
        let changes = edit::plan(&text, edits).map_err(io::Error::other)?;
        Ok(Preview {
            detail: edit::describe(&text, &changes),
            hash: Some(hash(&text)),
        })
    }

    pub fn preview_write(
        &self,
        path: &str,
        text: &str,
        expected: Option<&str>,
    ) -> io::Result<Preview> {
        let old = match (self.text(path), expected) {
            (Ok(old), Some(expected)) if hash(&old) == expected => old,
            (Ok(_), Some(_)) => return Err(changed()),
            (Ok(_), None) => return Err(exists()),
            (Err(e), None) if e.kind() == io::ErrorKind::NotFound => {
                let body: String = text.lines().map(|line| format!("+ {line}\n")).collect();
                return Ok(Preview {
                    detail: format!("New file\n{body}"),
                    hash: None,
                });
            }
            (Err(e), _) => return Err(e),
        };
        Ok(Preview {
            detail: edit::describe(&old, &edit::difference(&old, text)),
            hash: Some(hash(&old)),
        })
    }

    pub fn edit(&self, path: &str, edits: &[Edit], expected: &str) -> io::Result<Value> {
        let text = self.text(path)?;
        let changes = edit::plan(&text, edits).map_err(|_stale| changed())?;
        self.replace(path, &edit::apply(&text, &changes), expected)
    }

    pub fn replace(&self, path: &str, text: &str, expected: &str) -> io::Result<Value> {
        self.check(Path::new(path))?;
        let (parent, name) = split(Path::new(path))?;
        let parent = self.parent(parent)?;
        let current = open(&parent, Path::new(name), OFlags::RDONLY)?;
        if hash(&contents(&current)?) != expected {
            return Err(changed());
        }
        write(&parent, name, text, Some((&current, expected)))?;
        Ok(json!({"path":path,"hash":hash(text)}))
    }

    pub fn create(&self, path: &str, text: &str) -> io::Result<Value> {
        self.check(Path::new(path))?;
        let (parent, name) = split(Path::new(path))?;
        write(&self.ensure(parent)?, name, text, None).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                exists()
            } else {
                e
            }
        })?;
        Ok(json!({"path":path,"hash":hash(text)}))
    }

    /// Creates missing directories one at a time, without following links out of the project.
    fn ensure(&self, path: &Path) -> io::Result<File> {
        let mut dir = self.directory()?;
        for component in path.components() {
            let component = component.as_os_str();
            match fs::mkdirat(&dir, component, Mode::from_raw_mode(0o755)) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                Err(error) => return Err(error.into()),
            }
            dir = open(
                &dir,
                Path::new(component),
                OFlags::DIRECTORY | OFlags::RDONLY,
            )?;
        }
        Ok(dir)
    }

    pub fn publish(&self, name: &str, text: &str) -> io::Result<()> {
        if !crate::project::valid_name(name) {
            return Err(deny());
        }
        self.check(Path::new(".dux/scripts"))?;
        let dir = self.ensure(Path::new(".dux/scripts"))?;
        let name = format!("{name}.js");
        match write(&dir, name.as_ref(), text, None) {
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    && contents(&open(&dir, Path::new(&name), OFlags::RDONLY)?)? == text =>
            {
                Ok(())
            }
            other => other,
        }
    }

    pub fn project_scripts(&self) -> io::Result<Vec<String>> {
        let dir = self.directory()?;
        let scripts = match open(
            &dir,
            Path::new(".dux/scripts"),
            OFlags::DIRECTORY | OFlags::RDONLY,
        ) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e),
        };
        let mut entries = Vec::new();
        for entry in fs::Dir::read_from(&scripts)?.take(128) {
            let item = entry?;
            if item.file_type() == fs::FileType::RegularFile
                && let Some(name) = item
                    .file_name()
                    .to_str()
                    .ok()
                    .and_then(|f| f.strip_suffix(".js"))
                && crate::project::valid_name(name)
            {
                entries.push(format!("project:{name}"));
            }
        }
        entries.sort();
        Ok(entries)
    }

    pub fn find(&self, base: &str, pattern: &str, needle: Option<&Regex>) -> io::Result<Value> {
        if pattern.len() > 256 {
            return Err(deny());
        }
        self.check(Path::new(base))?;
        let pattern = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(io::Error::other)?
            .compile_matcher();
        let mut todo = vec![PathBuf::from(base)];
        let root = self.directory()?;
        let mut matches = Vec::new();
        let mut visited = 0;
        let mut size = 0;
        while let Some(path) = todo.pop() {
            let dir = if path.as_os_str().is_empty() {
                root.try_clone()?
            } else {
                open(&root, &path, OFlags::DIRECTORY | OFlags::RDONLY)?
            };
            for entry in fs::Dir::read_from(&dir)? {
                visited += 1;
                if visited > 65_536 {
                    return Err(io::Error::other(
                        "Too many files to scan. Pass a narrower path.",
                    ));
                }
                let entry = entry?;
                let Ok(name) = entry.file_name().to_str() else {
                    continue;
                };
                if name.starts_with('.') || matches!(name, "target" | "node_modules") {
                    continue;
                }
                let file = path.join(name);
                if self.check(&file).is_err() {
                    continue;
                }
                if entry.file_type() == fs::FileType::Directory {
                    todo.push(file);
                    continue;
                }
                if entry.file_type() != fs::FileType::RegularFile || !pattern.is_match(&file) {
                    continue;
                }
                if let Some(needle) = needle {
                    let Ok(text) = contents(&open(&root, &file, OFlags::RDONLY)?) else {
                        continue;
                    };
                    size += text.len();
                    if size > 64 * 1024 * 1024 {
                        return Err(io::Error::other(
                            "Search exceeds 64 MiB. Pass a narrower path.",
                        ));
                    }
                    for (line, body) in text
                        .lines()
                        .enumerate()
                        .filter(|(_, body)| needle.is_match(body))
                    {
                        matches.push(json!({"path":file,"line":line+1,"text":body.chars().take(180).collect::<String>()}));
                        if matches.len() >= 100 {
                            break;
                        }
                    }
                } else {
                    matches.push(json!(file));
                }
                if matches.len() >= 100 {
                    return Ok(Value::Array(matches));
                }
            }
        }
        Ok(Value::Array(matches))
    }
}

/// A literal unless `regex` is set. Compilation is bounded, and matching takes linear time.
pub(super) fn matcher(pattern: &str, regex: bool) -> io::Result<Regex> {
    if pattern.is_empty() || pattern.len() > 1024 {
        return Err(io::Error::other("Search for 1 to 1024 bytes of text"));
    }
    let mut source = String::new();
    for c in pattern.chars() {
        // `\<` and `\>` are word boundaries. Every other escaped punctuation mark is itself.
        if !regex && c.is_ascii_punctuation() && !matches!(c, '<' | '>') {
            source.push('\\');
        }
        source.push(c);
    }
    Regex::builder()
        .configure(Regex::config().nfa_size_limit(Some(1024 * 1024)))
        .build(&source)
        .map_err(|e| match e.syntax_error() {
            Some(e) => io::Error::other(e.to_string()),
            None => io::Error::other(e),
        })
}

fn write(
    parent: &File,
    name: &std::ffi::OsStr,
    text: &str,
    current: Option<(&File, &str)>,
) -> io::Result<()> {
    let temp = format!(".dux-{}", Uuid::new_v4());
    let mut file = File::from(fs::openat(
        parent,
        &temp,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        // The umask applies to a new file. Private content being replaced must not be readable early.
        Mode::from_raw_mode(if current.is_some() { 0o600 } else { 0o666 }),
    )?);
    let result = (|| -> io::Result<()> {
        file.write_all(text.as_bytes())?;
        if let Some((original, _)) = current {
            let meta = original.metadata()?;
            fs::fchmod(&file, Mode::from_raw_mode(meta.mode() & 0o777))?;
        }
        file.sync_all()?;
        if let Some((original, expected)) = current {
            let latest = open(parent, Path::new(name), OFlags::RDONLY)?;
            if latest.metadata()?.ino() != original.metadata()?.ino()
                || hash(&contents(&latest)?) != expected
            {
                return Err(deny());
            }
            fs::renameat(parent, &temp, parent, name)?;
        } else {
            fs::renameat_with(parent, &temp, parent, name, fs::RenameFlags::NOREPLACE)?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        fs::unlinkat(parent, &temp, fs::AtFlags::empty())?;
        return Err(e);
    }
    parent.sync_all()
}
