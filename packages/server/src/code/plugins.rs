use super::worker::Pool;
use dux_codemode::{Frame, Job, SOURCE_LIMIT};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, io, path::Path, sync::Arc};

#[derive(Deserialize)]
struct Descriptor {
    name: String,
    operations: BTreeMap<String, Signature>,
}

#[derive(Deserialize)]
pub(super) struct Signature {
    pub input: Value,
    pub output: Value,
}

pub(super) struct Plugin {
    pub source: Arc<String>,
    pub method: String,
    pub signature: Signature,
}

pub(super) type Plugins = BTreeMap<String, Plugin>;

fn identifier(name: &str) -> bool {
    name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn valid(schema: &Value, value: &Value) -> bool {
    match schema {
        Value::String(t) => match t.as_str() {
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "number" => value.is_number(),
            _ => false,
        },
        Value::Array(types) if types.len() == 1 => types.first().is_some_and(|ty| {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(|item| valid(ty, item)))
        }),
        Value::Object(fields) => value.as_object().is_some_and(|object| {
            object.len() == fields.len()
                && fields
                    .iter()
                    .all(|(name, ty)| object.get(name).is_some_and(|v| valid(ty, v)))
        }),
        _ => false,
    }
}

pub(super) async fn load(home: &Path, pool: &Pool) -> io::Result<Plugins> {
    let mut plugins = Plugins::new();
    let folder = home.join("plugins");
    if !folder.try_exists()? {
        return Ok(plugins);
    }
    for entry in std::fs::read_dir(folder)?.take(16) {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || entry.path().extension().is_none_or(|s| s != "js")
            || entry.metadata()?.len() > 32_768
        {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(entry.path()) else {
            eprintln!("Cannot read plugin {:?}", entry.file_name());
            continue;
        };
        if source.len() > SOURCE_LIMIT {
            continue;
        }
        let mut worker = pool.take()?;
        worker
            .start(Job {
                source: source.clone(),
                api: BTreeMap::new(),
                input: Value::Null,
                plugin: Some(String::new()),
            })
            .await?;
        let Ok(Frame::Done(value)) = worker.next().await else {
            eprintln!("Could not load plugin {:?}", entry.file_name());
            continue;
        };
        let Ok(descriptor) = serde_json::from_value::<Descriptor>(value) else {
            eprintln!("Invalid plugin descriptor");
            continue;
        };
        if !identifier(&descriptor.name)
            || matches!(
                descriptor.name.as_str(),
                "api"
                    | "input"
                    | "fs"
                    | "agent"
                    | "scripts"
                    | "skills"
                    | "schedules"
                    | "shell"
                    | "constructor"
                    | "eval"
                    | "arguments"
            )
        {
            continue;
        }
        let source = Arc::new(source);
        for (method, signature) in descriptor.operations {
            if !identifier(&method) || plugins.len() >= 64 {
                continue;
            }
            let key = format!("{}.{method}", descriptor.name);
            plugins.entry(key).or_insert_with(|| Plugin {
                source: source.clone(),
                method,
                signature,
            });
        }
    }
    Ok(plugins)
}
