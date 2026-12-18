use aws_lc_rs::digest::{SHA256, digest};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rustix::fs::{self, Mode, OFlags, ResolveFlags};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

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
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > 65_536 {
        return Err(deny());
    }
    let mut text = String::new();
    file.take(65_537).read_to_string(&mut text)?;
    if text.len() > 65_536 {
        return Err(deny());
    }
    Ok(text)
}

impl Workspace {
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

    pub fn read(&self, path: &str) -> io::Result<Value> {
        let text = self.text(path)?;
        Ok(json!({"path":path,"text":text,"hash":hash(&text)}))
    }

    pub fn replace(&self, path: &str, text: &str, expected: &str) -> io::Result<Value> {
        let path = Path::new(path);
        self.check(path)?;
        let name = path.file_name().ok_or_else(deny)?;
        let dir = self.directory()?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => {
                open(&dir, p, OFlags::DIRECTORY | OFlags::RDONLY)?
            }
            _ => dir,
        };
        let current = open(&parent, Path::new(name), OFlags::RDONLY)?;
        if hash(&contents(&current)?) != expected {
            return Err(io::Error::other("File changed. Read it again."));
        }
        write(&parent, name, text, Some((&current, expected)))?;
        Ok(json!({"path":path,"hash":hash(text)}))
    }

    pub fn publish(&self, name: &str, text: &str) -> io::Result<()> {
        if !crate::project::valid_name(name) {
            return Err(deny());
        }
        let mut dir = self.directory()?;
        self.check(Path::new(".dux/scripts"))?;
        for component in [".dux", "scripts"] {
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

    pub fn find(&self, pattern: &str, needle: Option<&str>) -> io::Result<Value> {
        if pattern.len() > 256 || needle.is_some_and(|n| n.is_empty() || n.len() > 1024) {
            return Err(deny());
        }
        let pattern = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(io::Error::other)?
            .compile_matcher();
        let mut todo = vec![PathBuf::new()];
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
                if visited > 8192 {
                    return Err(io::Error::other("Too many files to scan"));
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
                    if size > 16 * 1024 * 1024 {
                        return Err(io::Error::other("Search exceeds 16 MiB"));
                    }
                    for (line, body) in text
                        .lines()
                        .enumerate()
                        .filter(|(_, body)| body.contains(needle))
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
        Mode::from_raw_mode(0o600),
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
