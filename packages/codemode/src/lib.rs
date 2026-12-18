//! One isolated process per invocation. The parent treats every frame as untrusted.
use rquickjs::{CatchResultExt, Context, Function, Promise, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

pub const SOURCE_LIMIT: usize = 32 * 1024;
pub const FRAME_LIMIT: usize = 512 * 1024;
pub const RESULT_LIMIT: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
pub struct Job {
    pub source: String,
    pub input: Value,
    pub api: std::collections::BTreeMap<String, String>,
    pub plugin: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frame {
    Call { name: String, args: Vec<Value> },
    Done(Value),
    Error(String),
}

fn receive() -> io::Result<String> {
    let mut line = String::new();
    io::stdin().lock().take(524_289).read_line(&mut line)?;
    if line.len() > FRAME_LIMIT || !line.ends_with('\n') {
        return Err(io::Error::other("Missing or oversized host frame"));
    }
    Ok(line)
}

fn send(frame: &Frame) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, frame)?;
    writeln!(output)?;
    output.flush()
}

fn exchange(message: String) -> String {
    fn request(message: &str) -> io::Result<String> {
        if message.len() > SOURCE_LIMIT * 2 {
            return Err(io::Error::other("Operation input too large"));
        }
        let call: Frame = serde_json::from_str(message)?;
        if !matches!(call, Frame::Call { .. }) {
            return Err(io::Error::other("Invalid operation"));
        }
        send(&call)?;
        receive()
    }
    request(&message).unwrap_or_else(|e| json!({"error":e.to_string()}).to_string())
}

fn execute() -> Result<Value, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(32 * 1024 * 1024);
    rt.set_max_stack_size(512 * 1024);
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    ctx.with(|ctx| {
        let run = || -> rquickjs::Result<String> {
            let start: Function = ctx.eval(include_str!("runtime.js"))?;
            let rpc = Function::new(ctx.clone(), exchange)?;
            let job = receive()?;
            let result: Promise = start.call((job, rpc))?;
            result.finish()
        };
        let result = run().catch(&ctx).map_err(|e| e.to_string())?;
        if result.len() > RESULT_LIMIT {
            return Err("Return a smaller result (16 KiB maximum)".into());
        }
        serde_json::from_str(&result).map_err(|e| e.to_string())
    })
}

pub fn worker() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    restrict()?;
    let result = match execute() {
        Ok(value) => Frame::Done(value),
        Err(message) => Frame::Error(message.chars().take(512).collect()),
    };
    send(&result)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn restrict() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use rustix::process::{Resource, Rlimit, setrlimit};
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
    for (resource, limit) in [
        (Resource::Cpu, 4),
        (Resource::As, 256 * 1024 * 1024),
        (Resource::Core, 0),
    ] {
        setrlimit(
            resource,
            Rlimit {
                current: Some(limit),
                maximum: Some(limit),
            },
        )?;
    }
    let allowed = [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_close,
        libc::SYS_futex,
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_mprotect,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigprocmask,
        libc::SYS_sigaltstack,
        libc::SYS_exit_group,
        libc::SYS_exit,
        libc::SYS_getrandom,
        libc::SYS_gettid,
    ];
    let filter: BpfProgram = SeccompFilter::new(
        allowed
            .into_iter()
            .map(|number| (number, Vec::new()))
            .collect(),
        SeccompAction::Errno(1),
        SeccompAction::Allow,
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    seccompiler::apply_filter(&filter)?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn restrict() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    Err("Code Mode needs a supported Linux sandbox".into())
}
