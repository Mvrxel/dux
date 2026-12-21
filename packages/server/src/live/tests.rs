use super::read;
use crate::{
    Engine,
    engine::chat::{Generation, Progress},
};
use dux_protocol::{
    OpenSpace, Prompt,
    live::{Change, Cursor, Frame, MAX_PENDING, MAX_SNAPSHOT, MAX_TEXT, View, WINDOW},
};
use rusqlite::{Connection, OpenFlags};

fn space(engine: &mut Engine, name: &str) -> i64 {
    engine
        .open_space(OpenSpace {
            directory: "/project".into(),
            name: name.into(),
        })
        .expect("open fixture space")
        .id
}

fn fixture() -> (tempfile::TempDir, Engine, Connection, i64) {
    let dir = tempfile::tempdir().expect("private test directory");
    let path = dir.path().join("live.db");
    let mut engine = Engine::open(Connection::open(&path).expect("writer")).expect("engine");
    let id = space(&mut engine, "default");
    let reader =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("reader");
    (dir, engine, reader, id)
}

fn begin(engine: &mut Engine, space: i64) -> Generation {
    engine
        .prompt(space, Prompt::new("test", "Summarize the meeting"))
        .expect("start")
        .1
        .expect("job")
}

fn send(engine: &mut Engine, job: &Generation, text: &str) {
    engine
        .progress(job.id, job.attempt, Progress::Text(text.into()))
        .expect("write text");
}

fn snapshot(frame: Frame) -> View {
    match frame {
        Frame::Snapshot(view) => Some(view),
        _ => None,
    }
    .expect("a bounded snapshot replaces unavailable replay")
}

fn packet(db: &mut Connection, space: i64, cursor: Option<Cursor>) -> (Cursor, Frame) {
    read::read(db, space, cursor).expect("consistent live projection")
}

#[test]
fn replay_retains_128_commits_and_falls_back_to_a_bounded_view() {
    let (_dir, mut engine, mut reader, id) = fixture();
    let job = begin(&mut engine, id);
    let (start, _) = packet(&mut reader, id, None);
    for _ in 0..MAX_PENDING {
        send(&mut engine, &job, "🦆");
    }
    let (cursor, frame) = packet(&mut reader, id, Some(start));
    assert!(matches!(frame, Frame::Append(_, _, _, 0, text) if text == "🦆".repeat(MAX_PENDING)));
    send(&mut engine, &job, "!");
    let (end, frame) = packet(&mut reader, id, Some(start));
    assert!(matches!(frame, Frame::Snapshot(_)));
    let count: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM live_changes WHERE space=?1",
            [id],
            |r| r.get(0),
        )
        .expect("journal length");
    assert_eq!(
        usize::try_from(count).expect("positive event count"),
        MAX_PENDING
    );
    let (_, frame) = packet(&mut reader, id, Some(cursor));
    assert!(matches!(frame, Frame::Append(_, _, _, 512, text) if text == "!"));
    let ahead = Cursor {
        seq: end.seq + 1,
        ..end
    };
    assert!(matches!(
        packet(&mut reader, id, Some(ahead)).1,
        Frame::Snapshot(_)
    ));
    assert_eq!(packet(&mut reader, id, Some(end)).1, Frame::Ready(end));
}

#[test]
fn a_restart_during_an_answer_makes_every_client_read_the_space_again() {
    let (dir, mut engine, mut reader, id) = fixture();
    let restart = |engine: Engine| {
        drop(engine);
        Engine::open(Connection::open(dir.path().join("live.db")).expect("writer")).expect("engine")
    };
    let job = begin(&mut engine, id);
    send(&mut engine, &job, "text the disk may not have yet");
    let (seen, _) = packet(&mut reader, id, None);
    let engine = restart(engine);
    let (next, frame) = packet(&mut reader, id, Some(seen));
    assert_ne!(next.epoch, seen.epoch);
    assert!(snapshot(frame).active.is_empty());
    restart(engine);
    assert_eq!(packet(&mut reader, id, Some(next)).1, Frame::Ready(next));
}

#[test]
fn a_large_reply_can_be_paged_in_full_after_a_snapshot_or_resync() {
    let (_dir, mut engine, mut reader, id) = fixture();
    let job = begin(&mut engine, id);
    let (start, _) = packet(&mut reader, id, None);
    let text = "🦆".repeat(MAX_TEXT / 4);
    send(&mut engine, &job, &text);
    let (before, frame) = packet(&mut reader, id, Some(start));
    let view = snapshot(frame);
    let preview = view.active.first().expect("tail");
    assert_eq!(preview.offset + preview.message.text.len(), text.len());
    assert!(preview.offset > 0);
    engine
        .progress(job.id, job.attempt, Progress::Completed(None))
        .expect("persist public reply");
    let (_, finish) = packet(&mut reader, id, Some(before));
    assert!(
        matches!(finish, Frame::Delta(ref d) if matches!(d.changes.as_slice(), [Change::Finish {bytes: MAX_TEXT, ..}]))
    );
    assert!(serde_json::to_vec(&finish).expect("finish frame").len() < 150);
    let (_, frame) = packet(&mut reader, id, None);
    let view = snapshot(frame);
    let tail = view.history.last().expect("final message");
    assert!(tail.offset > 0 && text.ends_with(&tail.message.text));
    let full = read::history(&reader, id, tail.position + 1).expect("full message");
    let reply = full.history.last().expect("reply");
    assert_eq!(reply.offset, 0);
    assert_eq!(reply.message.text, text);
    assert!(full.older);
    let prior = read::history(&reader, id, tail.position).expect("earlier history");
    assert_eq!(prior.history.len(), 1);
    assert!(!prior.older);
}

#[test]
fn escaped_text_with_all_previews_and_space_names_stays_inside_the_wire_limit() {
    let (_dir, mut engine, mut reader, id) = fixture();
    for n in 1..64 {
        space(&mut engine, &format!("{n:064}"));
    }
    let (cursor, _) = packet(&mut reader, id, None);
    for _ in 0..WINDOW {
        let job = begin(&mut engine, id);
        send(&mut engine, &job, &"\u{1}".repeat(1024));
    }
    let (_, frame) = packet(&mut reader, id, Some(cursor));
    assert!(
        matches!(&frame, Frame::Snapshot(view) if view.active.len()==WINDOW && view.spaces.len()==64)
    );
    let size = serde_json::to_vec(&frame).expect("snapshot JSON").len();
    assert!(size <= MAX_SNAPSHOT, "{size}");
}

#[test]
fn an_answer_under_4_kib_on_the_wire_never_repeats_history_or_other_spaces() {
    let (_dir, mut engine, mut reader, id) = fixture();
    let other = space(&mut engine, "other");
    for _ in 0..15 {
        let job = begin(&mut engine, id);
        send(&mut engine, &job, &"yesterday".repeat(96));
        engine
            .progress(job.id, job.attempt, Progress::Completed(None))
            .expect("prior answer");
    }
    let (mut cursor, initial) = packet(&mut reader, id, None);
    assert!(serde_json::to_vec(&initial).expect("opening JSON").len() < 8192);
    let other_job = begin(&mut engine, other);
    send(&mut engine, &other_job, "private to another space");
    assert_eq!(
        packet(&mut reader, id, Some(cursor)).1,
        Frame::Ready(cursor)
    );
    let job = begin(&mut engine, id);
    let mut bytes = 0;
    let mut collect = || {
        let (next, frame) = packet(&mut reader, id, Some(cursor));
        let body = serde_json::to_string(&frame).expect("payload");
        assert!(!body.contains("yesterday") && !body.contains("private"));
        bytes += body.len() + if body.len() < 126 { 2 } else { 4 };
        cursor = next;
    };
    collect();
    for n in 0..30 {
        send(&mut engine, &job, "12345678901234567890");
        send(
            &mut engine,
            &job,
            if n == 0 {
                "123456789012345678901234567890"
            } else {
                "12345678901234567890"
            },
        );
        collect();
    }
    engine
        .progress(job.id, job.attempt, Progress::Completed(None))
        .expect("complete");
    collect();
    assert!(bytes < 4096, "{bytes} bytes for a 1210-byte response");
}
