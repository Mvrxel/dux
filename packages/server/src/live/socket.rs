use super::read;
use crate::{Fault, Host, Result, Worker};
use axum::extract::ws::{Message, WebSocket};
use dux_protocol::live::{Command, Cursor, Frame, MAX_FRAME, MAX_PENDING};
use flate2::{Compression, write::GzEncoder};
use rusqlite::Connection;
use std::{collections::VecDeque, io::Write, time::Duration};
use tokio::{
    sync::{broadcast, watch},
    time::{self, Instant},
};

pub(super) struct Feed {
    db: Worker<Connection>,
    focus: i64,
    gzip: bool,
    work: bool,
    revision: Option<i64>,
    changed: watch::Receiver<()>,
    text: broadcast::Receiver<i64>,
}

pub(super) struct Packet {
    cursor: Cursor,
    message: Message,
    revision: Option<i64>,
}

fn encode(frame: &Frame, gzip: bool) -> Result<Message> {
    let json = serde_json::to_string(frame)?;
    if json.len() > MAX_FRAME {
        return Err(Fault::Invalid("Oversized live frame"));
    }
    let content = match frame {
        Frame::Work { feed, .. } => feed.as_ref(),
        other => other,
    };
    if gzip && matches!(content, Frame::Snapshot(_)) && json.len() > 1024 {
        let mut writer = GzEncoder::new(Vec::new(), Compression::fast());
        writer
            .write_all(json.as_bytes())
            .map_err(|e| Fault::Storage(e.into()))?;
        let data = writer.finish().map_err(|e| Fault::Storage(e.into()))?;
        if data.len() < json.len() {
            return Ok(Message::Binary(data.into()));
        }
    }
    Ok(Message::Text(json.into()))
}

#[derive(Default)]
struct Pending {
    frames: VecDeque<(Cursor, usize)>,
    bytes: usize,
}

impl Pending {
    fn ack(&mut self, through: Cursor) {
        if let Some(last) = self
            .frames
            .iter()
            .rposition(|(cursor, _)| *cursor == through)
        {
            for (_, size) in self.frames.drain(..=last) {
                self.bytes -= size;
            }
        }
    }

    fn reserve(&mut self, cursor: Cursor, size: usize) -> Result<()> {
        if self.bytes.saturating_add(size) > 64 * 1024 || self.frames.len() >= MAX_PENDING {
            return Err(Fault::Busy);
        }
        self.bytes += size;
        self.frames.push_back((cursor, size));
        Ok(())
    }

    async fn send(&mut self, socket: &mut WebSocket, packet: Packet) -> Result<Cursor> {
        let size = match &packet.message {
            Message::Text(t) => t.len(),
            Message::Binary(b) => b.len(),
            _ => return Err(Fault::Invalid("Invalid data frame")),
        };
        self.reserve(packet.cursor, size)?;
        send(socket, packet.message).await?;
        Ok(packet.cursor)
    }
}

async fn send(socket: &mut WebSocket, message: Message) -> Result<()> {
    time::timeout(Duration::from_secs(10), socket.send(message))
        .await
        .map_err(|_timeout| Fault::Busy)?
        .map_err(|_disconnected| Fault::Missing)
}

impl Feed {
    pub(super) fn new(host: &Host, focus: i64, gzip: bool, work: bool) -> Self {
        Self {
            db: host.reader.clone(),
            focus,
            gzip,
            work,
            revision: None,
            changed: host.changed.subscribe(),
            text: host.text.subscribe(),
        }
    }

    pub(super) async fn read(&mut self, after: Option<Cursor>) -> Result<Packet> {
        let (space, gzip) = (self.focus, self.gzip);
        let (work, prior) = (self.work, self.revision);
        let packet = self
            .db
            .call(move |db| {
                let (cursor, mut frame, revision) = read::subscribe(db, space, after, work)?;
                if let Some(value) = revision
                    && (revision != prior || after.is_none())
                {
                    frame = Frame::Work {
                        revision: value,
                        feed: Box::new(frame),
                    };
                }
                Ok(Packet {
                    cursor,
                    revision,
                    message: encode(&frame, gzip)?,
                })
            })
            .await?;
        self.revision = packet.revision;
        Ok(packet)
    }

    pub(super) async fn run(mut self, mut socket: WebSocket, first: Packet) -> Result<()> {
        let mut pending = Pending::default();
        let mut cursor = pending.send(&mut socket, first).await?;
        let period = Duration::from_secs(25);
        let mut ping = time::interval_at(Instant::now() + period, period);
        let mut heard = Instant::now();
        let mut next = Instant::now();
        let mut flush = false;
        loop {
            tokio::select! {
                msg = socket.recv() => {
                    heard = Instant::now();
                    let Some(Ok(msg)) = msg else { return Ok(()) };
                    let command = match msg {
                        Message::Text(json) => serde_json::from_str::<Command>(&json)
                            .map_err(|_malformed| Fault::Invalid("Invalid live command"))?,
                        Message::Pong(_) | Message::Ping(_) => continue,
                        _ => return Ok(()),
                    };
                    match command {
                        Command::Ack(ack) => {
                            pending.ack(ack);
                            continue;
                        }
                        Command::Focus(space) => self.focus = space,
                        Command::Resync => {}
                    }
                    cursor = pending.send(&mut socket, self.read(None).await?).await?;
                    next = Instant::now();
                    flush = false;
                    continue;
                }
                _ = ping.tick() => {
                    if heard.elapsed() > period * 2 { return Ok(()); }
                    send(&mut socket, Message::Ping(Default::default())).await?;
                    continue;
                }
                change = self.changed.changed() => {
                    if change.is_err() { return Ok(()); }
                    next = Instant::now();
                }
                space = self.text.recv() => match space {
                    Ok(id) if id != self.focus => continue,
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                    _ => {
                        flush = true;
                        continue;
                    }
                },
                _ = time::sleep_until(next), if flush => {}
            }
            self.text = self.text.resubscribe();
            let prior = self.revision;
            let packet = self.read(Some(cursor)).await?;
            if packet.cursor != cursor || prior != self.revision {
                cursor = pending.send(&mut socket, packet).await?;
                if flush {
                    next = Instant::now() + Duration::from_millis(95);
                }
            }
            flush = false;
        }
    }
}

#[test]
fn the_unacknowledged_budget_spans_focus_changes_and_ignores_unknown_cursors() {
    let a = Cursor {
        epoch: uuid::Uuid::new_v4(),
        seq: 5,
    };
    let b = Cursor {
        epoch: uuid::Uuid::new_v4(),
        seq: 5,
    };
    let mut pending = Pending::default();
    pending.reserve(a, MAX_FRAME).expect("first space");
    pending.reserve(b, MAX_FRAME).expect("second space");
    pending.ack(Cursor { seq: 6, ..b });
    assert!(matches!(pending.reserve(a, 1), Err(Fault::Busy)));
    pending.ack(a);
    pending
        .reserve(a, MAX_FRAME)
        .expect("previous bytes released");
    pending.ack(a);
    for seq in 0..128 {
        pending
            .reserve(Cursor { seq, ..a }, 1)
            .expect("within frame budget");
    }
    assert!(matches!(pending.reserve(b, 1), Err(Fault::Busy)));
}
