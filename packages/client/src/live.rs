mod channel;
use channel::Channel;
mod apply;

use crate::{Client, Result};
use dux_protocol::live::{Command, Cursor, Frame, MAX_FRAME, MAX_SNAPSHOT, PROTOCOL, Page, View};
use flate2::read::GzDecoder;
use std::{
    io::Read,
    net::{Ipv4Addr, Shutdown, TcpStream},
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    client::{IntoClientRequest, client_with_config},
    http::header,
    protocol::WebSocketConfig,
};

/// How long a read waits before the reader looks for local navigation or shutdown. Opening
/// another Space waits this long at worst.
const NAVIGATION_WAIT: Duration = Duration::from_millis(20);

pub struct Live {
    socket: WebSocket<Channel>,
    view: View,
    pending: usize,
    bytes: usize,
    pub(crate) revision: Option<i64>,
    last_read: Instant,
}

impl Client {
    pub fn home(&self, focus: i64) -> Result<View> {
        self.get_json(&format!("home?focus={focus}"))
    }

    pub fn timeline(&self, space: i64, before: i64) -> Result<Page> {
        self.get_json(&format!("spaces/{space}/timeline?before={before}"))
    }

    fn socket(&self, focus: i64, cursor: Option<Cursor>, work: bool) -> Result<WebSocket<Channel>> {
        let port = self.port;
        let scheme = if self.remote() { "wss" } else { "ws" };
        let mut url = format!("{scheme}://127.0.0.1:{port}/v1/live?focus={focus}&gzip=true");
        if work {
            url.push_str("&work=true");
        }
        if let Some(after) = cursor {
            url.push_str(&format!("&epoch={}&after={}", after.epoch, after.seq));
        }
        let mut request = url.into_client_request()?;
        request
            .headers_mut()
            .insert(header::AUTHORIZATION, self.authorization().parse()?);
        request
            .headers_mut()
            .insert(header::SEC_WEBSOCKET_PROTOCOL, PROTOCOL.parse()?);
        let stream = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_secs(3),
        )?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let config = WebSocketConfig::default()
            .read_buffer_size(4096)
            .write_buffer_size(0)
            .max_message_size(Some(MAX_FRAME))
            .max_frame_size(Some(MAX_FRAME));
        let stream = Channel {
            tcp: stream,
            tls: self.link.as_ref().map(|l| l.socket()).transpose()?,
            _link: self.link.clone(),
        };
        let (socket, _) = client_with_config(request, stream, Some(config))?;
        socket
            .get_ref()
            .tcp
            .set_read_timeout(Some(Duration::from_secs(60)))?;
        Ok(socket)
    }

    pub fn live(&self, focus: i64) -> Result<Live> {
        self.subscribe(focus, None, false)
    }

    pub fn resume_live(&self, view: &View) -> Result<Live> {
        self.subscribe(view.focus, Some(view.clone()), false)
    }

    pub(crate) fn subscribe(&self, focus: i64, cached: Option<View>, work: bool) -> Result<Live> {
        let mut socket = self.socket(focus, cached.as_ref().map(|view| view.cursor), work)?;
        let mut last_read = Instant::now();
        let mut revision = None;
        let (first, size) = receive(&mut socket, &mut last_read, &mut revision)?;
        if work != revision.is_some() {
            return Err("Expected the requested live projection".into());
        }
        let view = match (first, cached) {
            (Frame::Snapshot(view), _) if view.focus == focus => view,
            (Frame::Ready(cursor), Some(view)) if cursor == view.cursor => view,
            (Frame::Delta(delta), Some(mut view)) if delta.seq > view.cursor.seq => {
                if apply::delta(&mut view, &delta).is_err() {
                    return self.subscribe(focus, None, work);
                }
                view
            }
            _ => return Err("Expected initial live state".into()),
        };
        let mut live = Live {
            socket,
            view,
            pending: 0,
            bytes: 0,
            revision,
            last_read,
        };
        if work {
            live.read_timeout(NAVIGATION_WAIT)?;
        }
        live.ack(size)?;
        Ok(live)
    }
}

fn receive(
    socket: &mut WebSocket<Channel>,
    last_read: &mut Instant,
    revision: &mut Option<i64>,
) -> Result<(Frame, usize)> {
    loop {
        let packet = match socket.read() {
            Err(tungstenite::Error::Io(source)) => return Err(source.into()),
            result => result?,
        };
        *last_read = Instant::now();
        let size = packet.len();
        let frame: Frame = match packet {
            Message::Text(json) => serde_json::from_str(&json)?,
            Message::Binary(bytes) => {
                let mut data = Vec::new();
                GzDecoder::new(bytes.as_ref())
                    .take(u64::try_from(MAX_SNAPSHOT + 1)?)
                    .read_to_end(&mut data)?;
                if data.len() > MAX_SNAPSHOT {
                    return Err("Oversized compressed live view".into());
                }
                serde_json::from_slice(&data)?
            }
            Message::Ping(_) => {
                socket.flush()?;
                continue;
            }
            Message::Pong(_) => continue,
            _ => return Err("Live connection closed".into()),
        };
        let frame = match frame {
            Frame::Work {
                revision: current,
                feed,
            } => {
                *revision = Some(current);
                *feed
            }
            other => other,
        };
        return Ok((frame.expanded(), size));
    }
}

impl Live {
    /// Move this handle to the UI thread to interrupt a blocking read on shutdown.
    /// Drop it with the subscription, since it holds a duplicate socket descriptor.
    pub fn interrupt_handle(&self) -> Result<impl FnOnce() -> std::io::Result<()> + use<>> {
        let stream = self.socket.get_ref().tcp.try_clone()?;
        Ok(move || stream.shutdown(Shutdown::Both))
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn into_view(self) -> View {
        self.view
    }

    pub fn select(&mut self, focus: i64) -> Result<&View> {
        self.command(Command::Focus(focus))?;
        self.snapshot(focus)
    }

    fn read_timeout(&self, timeout: Duration) -> Result<()> {
        self.socket.get_ref().tcp.set_read_timeout(Some(timeout))?;
        Ok(())
    }

    pub(crate) fn poll_work(&mut self) -> Result<Option<Frame>> {
        match self.next_frame() {
            Ok(frame) => Ok(Some(frame)),
            Err(error)
                if self.last_read.elapsed() < Duration::from_secs(60)
                    && matches!(error.downcast_ref::<std::io::Error>(), Some(e)
                    if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn snapshot(&mut self, focus: i64) -> Result<&View> {
        if self.revision.is_some() {
            self.read_timeout(Duration::from_secs(10))?;
        }
        loop {
            let (frame, _) = receive(&mut self.socket, &mut self.last_read, &mut self.revision)?;
            if let Frame::Snapshot(view) = frame
                && view.focus == focus
            {
                if self.revision.is_some() {
                    self.read_timeout(NAVIGATION_WAIT)?;
                }
                self.view = view;
                self.pending = 0;
                self.bytes = 0;
                self.command(Command::Ack(self.view.cursor))?;
                return Ok(&self.view);
            }
        }
    }

    pub fn update(&mut self) -> Result<&View> {
        self.next_frame()?;
        Ok(&self.view)
    }

    pub fn next_frame(&mut self) -> Result<Frame> {
        loop {
            let (frame, size) = receive(&mut self.socket, &mut self.last_read, &mut self.revision)?;
            match &frame {
                Frame::Snapshot(view) if view.focus == self.view.focus => self.view = view.clone(),
                Frame::Ready(cursor) if self.revision.is_some() && self.view.cursor == *cursor => {}
                Frame::Delta(delta) if delta.seq <= self.view.cursor.seq => continue,
                Frame::Delta(delta) => {
                    if apply::delta(&mut self.view, delta).is_err() {
                        self.command(Command::Resync)?;
                        return Ok(Frame::Snapshot(self.snapshot(self.view.focus)?.clone()));
                    }
                }
                _ => return Err("Unexpected live view".into()),
            }
            self.ack(size)?;
            return Ok(frame);
        }
    }

    fn command(&mut self, value: Command) -> Result<()> {
        self.socket
            .send(Message::Text(serde_json::to_string(&value)?.into()))?;
        Ok(())
    }

    fn ack(&mut self, size: usize) -> Result<()> {
        self.bytes += size;
        self.pending += 1;
        if self.pending >= 16 || self.bytes >= 16384 {
            self.command(Command::Ack(self.view.cursor))?;
            self.pending = 0;
            self.bytes = 0;
        }
        Ok(())
    }
}
