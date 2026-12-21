use super::{DONE, HELLO, WAIT, attempt, fixture, restarting_fixture, wait};
use dux_client::{
    Client,
    workspace::{Selection, Update},
};
use dux_protocol::{Control, Decision, Prompt, RunId, SpaceSnapshot, Start, Status, Steer};
use std::{path::Path, sync::mpsc, thread, time::Instant};
use uuid::Uuid;

struct Reader {
    page: SpaceSnapshot,
    select: mpsc::SyncSender<Selection>,
    updates: mpsc::Receiver<Update>,
}

impl Reader {
    fn open(home: &Path, space: i64) -> Self {
        let stream = Client::discover(home)
            .expect("profile")
            .workspace(space)
            .expect("workspace");
        let page = stream.page().clone();
        let (select, changes) = mpsc::sync_channel(1);
        let (send, updates) = mpsc::sync_channel(4);
        let home = home.to_owned();
        thread::spawn(move || {
            stream.follow(&home, changes, |update| {
                send.send(update)?;
                Ok(())
            });
        });
        Self {
            page,
            select,
            updates,
        }
    }

    fn until(&mut self, ready: impl Fn(&SpaceSnapshot) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !ready(&self.page) {
            match self
                .updates
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("live page update")
            {
                Update::Page(page) => self.page = page,
                Update::Selected(result) => self.page = result.expect("valid selection"),
                Update::Offline | Update::Revoked => break,
                Update::Text(changes) => {
                    for change in changes {
                        change.apply(&mut self.page);
                    }
                }
            }
        }
        assert!(
            ready(&self.page),
            "disconnected before receiving the update"
        );
    }

    fn navigate(&mut self, space: i64, focus: Option<RunId>) {
        self.select
            .send(Selection { space, focus })
            .expect("select a page");
        self.until(|p| p.space.id == space && p.focus == focus);
    }
}

fn token(status: Status) -> Option<Uuid> {
    match status {
        Status::AwaitingApproval { approval } => Some(approval),
        _ => None,
    }
}

fn last(page: &SpaceSnapshot) -> &dux_protocol::Run {
    &page.entries.last().expect("visible run").run
}

#[tokio::test]
async fn both_interfaces_apply_only_new_text_and_keep_the_final_quote_and_activity() {
    fixture(|home, requests| {
        let client = Client::discover(home).expect("server");
        let space = client.open_space(home, "notes").expect("space").id;
        let mut readers = [Reader::open(home, space), Reader::open(home, space)];
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Summarize"))
            .expect("start");
        let call = requests.recv_timeout(WAIT).expect("provider");
        for reader in &mut readers {
            reader.until(|p| !p.messages.is_empty());
            assert_eq!(last(&reader.page).id, run.id);
        }
        call.output.blocking_send(HELLO).expect("first words");
        for reader in &mut readers {
            let changes = match reader
                .updates
                .recv_timeout(WAIT)
                .expect("incremental update")
            {
                Update::Text(changes) => Some(changes),
                _ => None,
            }
            .expect("a text append must not reload the page");
            for change in &changes {
                change.apply(&mut reader.page);
                change.apply(&mut reader.page);
            }
            assert_eq!(
                last(&reader.page).chat.as_ref().expect("preview").answer(),
                "Hello"
            );
        }
        call.output.blocking_send(DONE).expect("complete");
        wait(&client, run.id, |r| r.status == Status::Completed);
        let expected = client.space(space, None).expect("saved data");
        for reader in &mut readers {
            reader.until(|p| last(p).status == Status::Completed);
            assert_eq!(reader.page.messages, expected.messages);
            assert_eq!(reader.page.sequence, expected.sequence);
            assert_eq!(last(&reader.page).chat, last(&expected).chat);
            assert_eq!(
                reader.page.entries.last().expect("run").activity,
                expected.entries.last().expect("record").activity
            );
        }
        assert_eq!(Reader::open(home, space).page.messages, expected.messages);
    })
    .await;
}

#[tokio::test]
async fn open_windows_follow_projects_added_and_moved_elsewhere() {
    fixture(|home, _requests| {
        let client = Client::discover(home).expect("server");
        let main = client.profile().expect("profile").main_space_id;
        let mut reader = Reader::open(home, main);
        let shop = tempfile::tempdir().expect("folder");
        let site = tempfile::tempdir().expect("folder");
        let path = |dir: &tempfile::TempDir| {
            let path = dir.path().canonicalize().expect("path");
            path.to_str().expect("UTF-8").to_owned()
        };
        let space = client.add_project(shop.path(), None).expect("project");
        let shows = |p: &dux_protocol::SpaceSnapshot, folder: Option<String>| {
            p.spaces
                .iter()
                .any(|s| s.id == space.id && s.folder == folder)
        };
        reader.until(|p| shows(p, Some(path(&shop))));
        client
            .set_folder(space.id, Some(site.path()))
            .expect("move the space");
        reader.until(|p| shows(p, Some(path(&site))));
        client.set_folder(space.id, None).expect("leave projects");
        reader.until(|p| shows(p, None));
        let error = client
            .folders(&format!("{}/gone & more/", path(&shop)))
            .expect_err("missing folder");
        assert_eq!(error.to_string(), "This folder does not exist.");
        std::fs::create_dir(shop.path().join("ąę & 50%")).expect("unusual name");
        let listing = client.folders(&path(&shop)).expect("list");
        assert_eq!(listing.folders, ["ąę & 50%"]);
        let inner = client.folders(&format!("{}/ąę & 50%/", path(&shop)));
        assert!(inner.expect("open unusual name").folders.is_empty());
    })
    .await;
}

#[tokio::test]
async fn a_background_approval_replaces_the_token_and_survives_switching_and_pinning() {
    fixture(|home, _requests| {
        let client = Client::discover(home).expect("server");
        let a = client.open_space(home, "a").expect("space").id;
        let mut reader = Reader::open(home, a);
        let b = client.open_space(home, "b").expect("second space").id;
        reader.until(|p| p.names.iter().any(|name| name == "b"));
        reader.navigate(b, None);
        let run = client
            .start_in(
                a,
                Start {
                    request_id: Uuid::new_v4(),
                    workflow: "reviewed".into(),
                    task: "Prepare minutes".into(),
                },
            )
            .expect("review");
        let status = wait(&client, run.id, |r| {
            matches!(r.status, Status::AwaitingApproval { .. })
        })
        .status;
        reader.navigate(a, Some(run.id));
        assert_eq!(last(&reader.page).status, status);
        let approval = token(status).expect("initial approval");
        client
            .steer(
                a,
                run.id,
                Steer {
                    request_id: Uuid::new_v4(),
                    text: "Add owners".into(),
                },
            )
            .expect("revise");
        reader.until(|p| {
            matches!(last(p).status, Status::AwaitingApproval { .. }) && last(p).status != status
        });
        let next = token(last(&reader.page).status).expect("replacement approval");
        assert!(last(&reader.page).draft.contains("Add owners"));
        assert!(
            client
                .answer(
                    run.id,
                    Decision {
                        approval,
                        allow: true
                    }
                )
                .is_err()
        );
        client
            .answer(
                run.id,
                Decision {
                    approval: next,
                    allow: false,
                },
            )
            .expect("reject");
        reader.until(|p| last(p).status == Status::Rejected);
        reader.navigate(a, None);
        assert_eq!(last(&reader.page).status, Status::Rejected);
    })
    .await;
}

#[tokio::test]
async fn restart_refreshes_credentials_and_preserves_a_pinned_selection_without_replaying_work() {
    restarting_fixture(|home, requests, restart| {
        let client = Client::discover(home).expect("server");
        let space = client.open_space(home, "default").expect("space").id;
        let run = client
            .chat(space)
            .send(&Prompt::new("test", "Start"))
            .expect("chat");
        let call = requests.recv_timeout(WAIT).expect("provider");
        call.output.blocking_send(HELLO).expect("prefix");
        wait(&client, run.id, |r| {
            r.chat.as_ref().is_some_and(|c| c.answer() == "Hello")
        });
        let mut reader = Reader::open(home, space);
        reader.navigate(space, Some(run.id));
        client.stop(home).expect("stop");
        assert!(matches!(
            reader.updates.recv_timeout(WAIT),
            Ok(Update::Offline)
        ));
        restart.blocking_send(()).expect("restart");
        reader.until(|p| last(p).status == Status::Interrupted);
        assert_eq!(reader.page.focus, Some(run.id));
        assert!(requests.try_recv().is_err());
        let client = Client::discover(home).expect("restarted server");
        let new = client
            .chat(space)
            .resume(run.id, &Control::new(attempt(&run)))
            .expect("resume once");
        let _call = requests.recv_timeout(WAIT).expect("new attempt");
        reader.until(|p| attempt(last(p)) == attempt(&new));
        client
            .chat(space)
            .cancel(run.id, &Control::new(attempt(&new)))
            .expect("cancel");
        reader.until(|p| last(p).status == Status::Cancelled);
    })
    .await;
}
