//! One private Chrome profile per open preview. No listening debugger port.
use crate::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rune::{Pixels, TextEdit, Waker};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub fn address(input: &str) -> Result<Url> {
    let input = input.trim();
    if input.len() > 4096 || input.contains(['\\', '\n', '\r', '\t']) {
        return Err("Check the address and try again.".into());
    }
    let local = ["localhost:", "127.0.0.1:", "[::1]:"]
        .iter()
        .any(|host| input.starts_with(host));
    let url = if local {
        Url::parse(&format!("http://{input}"))
    } else {
        Url::parse(input)
    }
    .map_err(|error| format!("Enter an HTTP or HTTPS address ({error})."))?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err("Only HTTP and HTTPS pages can be previewed.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Remove credentials from the address.".into());
    }
    Ok(url)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Viewport {
    Fit(u16, u16),
    Desktop,
    Phone,
}

impl Default for Viewport {
    fn default() -> Self {
        Self::Fit(390, 600)
    }
}

impl Viewport {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Layout points are rounded and clamped to positive viewport bounds"
    )]
    pub fn fit(width: f32, height: f32) -> Self {
        Self::Fit(
            width.round().clamp(200.0, 1280.0) as u16,
            height.round().clamp(120.0, 900.0) as u16,
        )
    }

    pub fn size(self) -> (u16, u16) {
        match self {
            Self::Fit(w, h) => (w, h),
            Self::Desktop => (1280, 900),
            Self::Phone => (390, 844),
        }
    }
}

pub enum Action {
    Navigate(Url),
    Resize(Viewport),
    Click(f32, f32),
    Scroll(f32, f32, i32),
    Reload,
    Back,
}

pub struct Frame {
    pub pixels: Pixels,
    pub url: Url,
    pub back: bool,
}

struct Session {
    commands: SyncSender<Action>,
    frames: Receiver<Result<(Frame, bool)>>,
    // Drop both channels before joining so neither send nor recv can block.
    _worker: Worker,
}

struct Worker {
    interrupt: UnixStream,
    handle: Option<thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Err(error) = self.interrupt.shutdown(Shutdown::Both) {
            eprintln!("Could not interrupt the preview: {error}");
        }
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            if handle.join().is_err() {
                eprintln!("Preview stopped unexpectedly.");
            }
        }
    }
}

#[derive(Default)]
pub struct Preview {
    pub address: TextEdit,
    pub viewport: Viewport,
    pub frame: Option<Frame>,
    pub error: Option<String>,
    pub busy: bool,
    session: Option<Session>,
    pending_size: Option<Viewport>,
}

impl Preview {
    pub fn stop(&mut self) {
        self.session = None;
        self.frame = None;
        self.busy = false;
        self.pending_size = None;
    }

    pub fn layout(&mut self, size: Viewport) {
        if matches!(self.viewport, Viewport::Fit(..)) && self.viewport != size {
            if self.busy {
                self.pending_size = Some(size);
            } else {
                self.send(Action::Resize(size));
            }
        }
    }

    pub fn open(&mut self, wake: Option<Waker>) {
        if self.busy {
            return;
        }
        let result = address(&self.address.text).and_then(|url| {
            if self.session.is_none() {
                self.session = Some(Session::start(self.viewport, wake)?);
            }
            self.send(Action::Navigate(url));
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(error.to_string());
        }
    }

    pub fn send(&mut self, action: Action) {
        if self.busy {
            return;
        }
        self.error = None;
        if let Action::Resize(viewport) = action {
            self.viewport = viewport;
        } else if matches!(action, Action::Navigate(_)) {
            self.frame = None;
        }
        if let Some(session) = &self.session {
            if session.commands.try_send(action).is_ok() {
                self.busy = true;
            } else {
                self.stop();
                self.error = Some("Preview closed. Open the page again.".into());
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(session) = &self.session else {
            return false;
        };
        match session.frames.try_recv() {
            Ok(Ok((frame, background))) => {
                if background && self.busy {
                    return false;
                }
                if self.frame.as_ref().is_none_or(|prior| {
                    prior.url != frame.url && prior.url.as_str() == self.address.text
                }) {
                    self.address = TextEdit::new(frame.url.as_str());
                }
                self.frame = Some(frame);
                self.busy = false;
                if let Some(size) = self.pending_size.take() {
                    self.layout(size);
                }
            }
            Err(mpsc::TryRecvError::Empty) => return false,
            result => {
                self.stop();
                self.error = Some(match result {
                    Ok(Err(error)) => error.to_string(),
                    _ => "Preview closed. Open the page again.".into(),
                });
            }
        }
        true
    }
}

impl Session {
    fn start(viewport: Viewport, wake: Option<Waker>) -> Result<Self> {
        let (commands, input) = mpsc::sync_channel(1);
        let (output, frames) = mpsc::sync_channel(1);
        let pipes = UnixStream::pair()?;
        let interrupt = pipes.0.try_clone()?;
        let handle = thread::Builder::new()
            .name("web-preview".into())
            .spawn(move || {
                let mut browser = Browser::start(viewport, pipes);
                loop {
                    let action = match input.recv_timeout(Duration::from_secs(2)) {
                        Ok(action) => Some(action),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let result = match &mut browser {
                        Ok(browser) => match action {
                            Some(action) => browser.render(action).map(|frame| (frame, false)),
                            None => browser.capture().map(|frame| (frame, true)),
                        },
                        Err(error) => Err(error.to_string().into()),
                    };
                    let failed = result.is_err();
                    if output.send(result).is_err() {
                        break;
                    }
                    if let Some(wake) = &wake {
                        wake();
                    }
                    if failed {
                        break;
                    }
                }
            })?;
        Ok(Self {
            commands,
            frames,
            _worker: Worker {
                interrupt,
                handle: Some(handle),
            },
        })
    }
}

fn executable() -> Result<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
    ];
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path).filter(|p| p.is_absolute()) {
            for name in [
                "google-chrome",
                "google-chrome-stable",
                "chromium",
                "chromium-browser",
            ] {
                paths.push(dir.join(name));
            }
        }
    }
    paths
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "Install Google Chrome or Chromium to preview pages.".into())
}

struct Browser {
    child: Child,
    _profile: tempfile::TempDir,
    pipe: BufReader<UnixStream>,
    session: String,
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("Could not stop the preview: {error}");
        }
    }
}

impl Browser {
    fn stop(&mut self) -> std::io::Result<()> {
        // Closing the pipe lets Chrome stop its helpers before the profile is removed.
        if self.pipe.get_mut().shutdown(Shutdown::Both).is_ok() {
            let deadline = Instant::now() + Duration::from_millis(300);
            while Instant::now() < deadline {
                if self.child.try_wait()?.is_some() {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.child.kill()?;
        self.child.wait()?;
        Ok(())
    }

    fn start(viewport: Viewport, (pipe, remote): (UnixStream, UnixStream)) -> Result<Self> {
        let profile = tempfile::tempdir()?;
        let timeout = Some(Duration::from_secs(12));
        pipe.set_read_timeout(timeout)?;
        pipe.set_write_timeout(timeout)?;
        // Chrome reads fd 3 and writes fd 4. Only the constant redirections use a shell.
        let child = Command::new("/bin/sh")
            .args([
                "-c",
                r#"exec "$@" 3<&0 4>&1 </dev/null >/dev/null"#,
                "preview",
            ])
            .arg(executable()?)
            .args([
                "--headless",
                "--hide-scrollbars",
                "--remote-debugging-pipe",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-networking",
                "--disable-extensions",
                "--disable-sync",
                "--password-store=basic",
                "--use-mock-keychain",
            ])
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .arg("about:blank")
            .current_dir(profile.path())
            .stdin(OwnedFd::from(remote.try_clone()?))
            .stdout(OwnedFd::from(remote))
            .stderr(Stdio::null())
            .spawn()?;
        let mut browser = Self {
            child,
            _profile: profile,
            pipe: BufReader::new(pipe),
            session: String::new(),
        };
        browser.call("Browser.setDownloadBehavior", json!({"behavior":"deny"}))?;
        let target = browser.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let attached = browser.call(
            "Target.attachToTarget",
            json!({"targetId":target.get("targetId"),"flatten":true}),
        )?;
        browser.session = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("Cannot attach to the preview.")?
            .to_owned();
        browser.call("Page.enable", json!({}))?;
        browser.call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"worldName":"dux-preview","source": r#"
                document.addEventListener('click', event => {
                    const link = event.composedPath().find(node => node instanceof HTMLAnchorElement);
                    if (link && link.target.toLowerCase() === '_blank' &&
                        (link.protocol === 'https:' || link.protocol === 'http:')) {
                        link.target = '_self';
                    }
                }, true);
            "#}),
        )?;
        browser.resize(viewport)?;
        Ok(browser)
    }

    // Requests are serial. Skip unsolicited events, bounding both message size and wait time.
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let request = if self.session.is_empty() {
            json!({"id":1,"method":method,"params":params})
        } else {
            json!({"id":1,"method":method,"params":params,"sessionId":self.session})
        };
        let stream = self.pipe.get_mut();
        serde_json::to_writer(&mut *stream, &request)?;
        stream.write_all(&[0])?;
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut bytes = Vec::new();
        while Instant::now() < deadline {
            bytes.clear();
            (&mut self.pipe)
                .take(12 * 1024 * 1024)
                .read_until(0, &mut bytes)?;
            if bytes.pop() != Some(0) {
                return Err("Chrome stopped responding. Try opening the page again.".into());
            }
            let mut reply: Value = serde_json::from_slice(&bytes)?;
            if reply.get("id").and_then(Value::as_u64) == Some(1) {
                return reply
                    .get_mut("result")
                    .map(Value::take)
                    .ok_or_else(|| "Chrome could not display this page.".into());
            }
        }
        Err("Page timed out. Try again.".into())
    }

    fn resize(&mut self, viewport: Viewport) -> Result<()> {
        let (width, height) = viewport.size();
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":height,"deviceScaleFactor":1,"mobile":false}),
        )?;
        Ok(())
    }

    fn render(&mut self, action: Action) -> Result<Frame> {
        match action {
            Action::Navigate(url) => {
                let result = self.call("Page.navigate", json!({"url":url.as_str()}))?;
                if result.get("errorText").is_some() {
                    return Err("Couldn’t reach this page. Check the address or server.".into());
                }
            }
            Action::Resize(viewport) => self.resize(viewport)?,
            Action::Reload => {
                self.call("Page.reload", json!({}))?;
            }
            Action::Back => {
                let history = self.call("Page.getNavigationHistory", json!({}))?;
                if let Some(id) = index(&history)?
                    .checked_sub(1)
                    .and_then(|i| history.get("entries")?.get(i)?.get("id"))
                {
                    self.call("Page.navigateToHistoryEntry", json!({"entryId":id}))?;
                }
            }
            Action::Scroll(x, y, delta) => {
                self.call(
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseWheel","x":x,"y":y,"deltaX":0,"deltaY":delta}),
                )?;
            }
            Action::Click(x, y) => {
                for kind in ["mousePressed", "mouseReleased"] {
                    self.call(
                        "Input.dispatchMouseEvent",
                        json!({"type":kind,"x":x,"y":y,"button":"left","clickCount":1}),
                    )?;
                }
            }
        }
        thread::park_timeout(Duration::from_millis(180));
        self.capture()
    }

    fn capture(&mut self) -> Result<Frame> {
        let history = self.call("Page.getNavigationHistory", json!({}))?;
        let current = index(&history)?;
        let url = address(
            history
                .get("entries")
                .and_then(|entries| entries.get(current))
                .and_then(|entry| entry.get("url"))
                .and_then(Value::as_str)
                .ok_or("No page to preview.")?,
        )?;
        let result = self.call("Page.captureScreenshot", json!({"format":"png"}))?;
        let data = STANDARD.decode(
            result
                .get("data")
                .and_then(Value::as_str)
                .ok_or("Empty page image.")?,
        )?;
        let (width, height, rgba) =
            rune::raster_rgba_contain(&data, 1280, 900, rune::ImageLimits::default())?;
        Ok(Frame {
            pixels: Pixels::from_rgba(width, height, rgba),
            url,
            back: current > 1,
        })
    }
}

fn index(history: &Value) -> Result<usize> {
    Ok(usize::try_from(
        history
            .get("currentIndex")
            .and_then(Value::as_u64)
            .ok_or("No browser history.")?,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Chrome or Chromium"]
    fn renders_and_navigates_a_local_page() -> Result<()> {
        let server = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = address(&format!("http://{}/", server.local_addr()?))?;
        let worker = thread::spawn(move || -> Result<()> {
            let (mut client, _) = server.accept()?;
            client.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut request = BufReader::new(&client);
            let mut line = String::new();
            while request.read_line(&mut line)? != 0 && line != "\r\n" {
                line.clear();
            }
            client.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<a target='_blank' href='#clicked' style='position:fixed;inset:0;background:blue'>Next</a>")?;
            Ok(())
        });
        let mut browser = Browser::start(Viewport::Desktop, UnixStream::pair()?)?;
        let frame = browser.render(Action::Navigate(url.clone()))?;
        worker.join().expect("fixture server")?;
        assert_eq!(frame.pixels.size(), (1280, 900));
        assert_eq!(frame.url, url);
        let phone = browser.render(Action::Resize(Viewport::Phone))?;
        assert_eq!(phone.pixels.size(), (390, 844));
        let clicked = browser.render(Action::Click(100.0, 200.0))?;
        assert_eq!(clicked.url.fragment(), Some("clicked"));
        assert!(clicked.back);
        assert_eq!(browser.render(Action::Back)?.url, url);
        Ok(())
    }

    #[test]
    fn web_addresses_only() {
        for value in [
            "file:///tmp/test",
            "about:blank",
            "javascript:alert(1)",
            "https://name:pass@example.org",
            "--version",
            "data:text/html,hello",
            "",
        ] {
            assert!(address(value).is_err(), "{value}");
        }
        assert_eq!(
            address(" localhost:3000 ")
                .expect("local dev server")
                .as_str(),
            "http://localhost:3000/"
        );
        assert_eq!(
            address("https://example.org/a?q=x#top")
                .expect("web url")
                .as_str(),
            "https://example.org/a?q=x#top"
        );
    }
}
