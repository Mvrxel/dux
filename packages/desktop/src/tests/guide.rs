//! The first run, and coming back signed out.

use super::*;
use crate::guide::Step;
use crate::session::{Answer, Link};
use dux_protocol::{Account, AccountState, Approvals, Listed, Profile, Repositories};

struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let dir = env::temp_dir().join(format!("dux-test-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).expect("private profile");
        Self(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("remove the test profile");
    }
}

fn profile(account: AccountState) -> Profile {
    Profile {
        approvals: Approvals::Auto,
        server_id: Uuid::nil(),
        generation: Uuid::nil(),
        main_space_id: 1,
        features: vec![],
        account,
        model: "test".into(),
    }
}

fn listed(id: i64, name: &str) -> Listed {
    Listed {
        id,
        name: name.into(),
        robot: None,
        folder: None,
    }
}

fn open(
    home: &Home,
    account: AccountState,
    spaces: Vec<Listed>,
) -> (Runtime<State>, mpsc::Receiver<Command>) {
    let (mut state, queue) = connected();
    state.home = home.0.clone();
    state.personal = true;
    state.page.spaces = spaces;
    state.greet(&profile(account));
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut ui = Runtime::new(state, ui::view, (1120.0, 760.0), env);
    ui.frame(0.0);
    (ui, queue)
}

fn new_user(home: &Home, account: AccountState) -> (Runtime<State>, mpsc::Receiver<Command>) {
    open(home, account, vec![listed(1, "Main")])
}

fn tell(ui: &mut Runtime<State>, event: Event) {
    ui.update(|s, tx| s.receive(event, tx));
    ui.frame(0.4);
}

fn step(ui: &Runtime<State>) -> Option<Step> {
    ui.state.guide.as_ref().map(|guide| guide.step)
}

fn sign_in(
    ui: &mut Runtime<State>,
    queue: &mpsc::Receiver<Command>,
) -> (Uuid, mpsc::Receiver<Answer>) {
    ui.click("sign-in");
    let login = match queue.try_recv() {
        Ok(Command::Login(attempt, answers)) => Some((attempt, answers)),
        _ => None,
    };
    tell(ui, Event::Done(Ok(None)));
    login.expect("a sign-in should have started")
}

fn account(plan_enabled: bool) -> Account {
    Account::Connected {
        email: Some("anna@example.com".into()),
        plan_enabled,
    }
}

fn suggestions(folders: &[&str]) -> Event {
    let folders = folders.iter().map(|f| (*f).to_owned()).collect();
    Event::Repositories(Ok(Repositories { folders }))
}

#[test]
fn a_new_user_signs_in_picks_a_folder_and_opens_it_with_their_choice() {
    let home = Home::new();
    let (mut ui, queue) = new_user(&home, AccountState::SetupRequired);
    assert!(ui.find("composer").is_none() && ui.find("personal-spaces").is_none());
    let (attempt, _answers) = sign_in(&mut ui, &queue);
    tell(&mut ui, Event::SignIn(attempt, Ok(account(true))));
    assert_eq!(step(&ui), Some(Step::Folder));

    ui.update(|s, _| s.load_repositories());
    ui.update(|s, _| s.load_repositories());
    assert!(matches!(queue.try_recv(), Ok(Command::Repositories)));
    assert!(queue.try_recv().is_err(), "suggestions are asked for once");
    tell(&mut ui, suggestions(&["/home/me/shop", "/home/me/site"]));
    ui.click("repository-1");
    ui.frame(0.5);
    ui.click("use-repository");
    ui.frame(0.9);
    ui.click("guide-ask");
    ui.frame(1.0);
    ui.click("open-project");
    let site = std::path::Path::new("/home/me/site");
    assert!(matches!(queue.try_recv(),
        Ok(Command::Begin(folder, Approvals::Ask)) if folder == site));

    tell(&mut ui, Event::Done(Err("Refused".into())));
    assert_eq!(step(&ui), Some(Step::Approvals));
    assert_eq!(ui.state.error.as_deref(), Some("Refused"));
    ui.click("open-project");
    assert!(matches!(queue.try_recv(), Ok(Command::Begin(..))));
    let mut project = page(2);
    project.folder = Some("/home/me/site".into());
    tell(&mut ui, Event::Done(Ok(Some(project))));
    assert!(ui.state.guide.is_none());
    ui.click("idea-0");
    assert_eq!(ui.state.input.text, "Explain how this project works");
    assert!(queue.try_recv().is_err(), "an idea waits for Enter");
}

#[test]
fn signing_in_from_another_browser_takes_the_pasted_address() {
    let home = Home::new();
    let (mut ui, queue) = new_user(&home, AccountState::SetupRequired);
    let (attempt, answers) = sign_in(&mut ui, &queue);
    let link = |refused: Option<&str>| Link {
        url: "https://auth.openai.com/example".into(),
        opened: false,
        refused: refused.map(Into::into),
    };
    assert!(ui.find("paste-address").is_none());
    tell(&mut ui, Event::Link(attempt, link(None)));
    assert!(ui.find("copy-link").is_some() && ui.find("open-page").is_none());
    ui.update(|s, tx| {
        s.guide.as_mut().expect("guide").address = TextEdit::new(" http://127.0.0.1:1/x ");
        s.paste_address(tx);
    });
    assert!(matches!(answers.try_recv(),
        Ok(Answer::Paste(address)) if address == "http://127.0.0.1:1/x"));
    tell(&mut ui, Event::Link(attempt, link(Some("Wrong page"))));
    assert_eq!(step(&ui), Some(Step::Browser));
    assert!(
        ui.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Wrong page"))
    );
}

#[test]
fn giving_up_cancels_the_sign_in_and_ignores_its_late_failure() {
    let home = Home::new();
    let (mut ui, queue) = new_user(&home, AccountState::SetupRequired);
    let (old, answers) = sign_in(&mut ui, &queue);
    ui.click("guide-cancel");
    ui.frame(0.8);
    assert!(matches!(
        answers.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    let (new, _answers) = sign_in(&mut ui, &queue);
    tell(&mut ui, Event::SignIn(old, Err("Expired".into())));
    assert_eq!(step(&ui), Some(Step::Browser));
    assert!(ui.state.error.is_none());
    tell(&mut ui, Event::SignIn(new, Ok(account(false))));
    assert_eq!(step(&ui), Some(Step::Plan));
    assert!(ui.state.signed_out, "the plan is still missing");
}

#[test]
fn starting_without_a_folder_is_remembered() {
    let home = Home::new();
    let (mut ui, queue) = new_user(&home, AccountState::Ready);
    assert_eq!(step(&ui), Some(Step::Folder));
    ui.click("skip-folder");
    ui.frame(0.4);
    assert!(ui.state.guide.is_none() && ui.find("composer").is_some());
    assert!(
        queue.try_recv().is_err(),
        "skipping changes nothing on the server"
    );
    let (ui, _queue) = new_user(&home, AccountState::Ready);
    assert!(ui.state.guide.is_none());
}

#[test]
fn someone_with_conversations_keeps_them_while_signed_out() {
    let home = Home::new();
    let spaces = vec![listed(1, "Main"), listed(2, "Ideas")];
    let (mut ui, queue) = open(&home, AccountState::Ready, spaces);
    assert!(ui.state.guide.is_none() && ui.find("signed-out").is_none());
    ui.update(|s, tx| {
        s.input = TextEdit::new("Compare them");
        s.send(tx);
    });
    assert!(matches!(queue.try_recv(), Ok(Command::Send(..))));
    tell(&mut ui, Event::Done(Err(dux_client::SignInRequired.into())));
    assert_eq!(ui.state.input.text, "Compare them");
    ui.click("sign-in-again");
    ui.frame(0.8);
    assert!(ui.find("guide-close").is_some());
    let (attempt, _answers) = sign_in(&mut ui, &queue);
    tell(&mut ui, Event::SignIn(attempt, Ok(account(true))));
    assert!(ui.state.guide.is_none(), "setup is not repeated");
    assert!(ui.find("signed-out").is_none());
    assert_eq!(ui.state.input.text, "Compare them");
}

#[test]
fn a_paired_window_offers_only_what_its_access_allows() {
    let home = Home::new();
    let id = Uuid::nil();
    let paired = |access: &str| {
        format!(
            r#"{{"host":"devbox","device":{{"id":"{id}","name":"Laptop","access":"{access}","pending":false}},
            "server":{{"server_id":"{id}","generation":"{id}","certificate":[]}},
            "key":"{id}","certificate":[],"connected":true}}"#
        )
    };
    let open = |access: &str, account| {
        std::fs::write(home.0.join("connection.json"), paired(access)).expect("pairing");
        let (mut state, queue) = connected();
        state.home = home.0.clone();
        state.connection.load(&home.0).expect("saved pairing");
        state.greet(&profile(account));
        (state, queue)
    };
    for (access, asked) in [("read", None), ("approve", Some(Step::Folder))] {
        let (state, _queue) = open(access, AccountState::Ready);
        assert_eq!(state.guide.map(|guide| guide.step), asked, "{access}");
    }

    // A paired window cannot sign the server in, so it keeps showing the command.
    let (mut state, queue) = open("approve", AccountState::SetupRequired);
    state.check_account();
    assert!(matches!(queue.try_recv(), Ok(Command::Account(_))));
    let attempt = state.guide.as_ref().expect("guide").attempt;
    state.signed_in(attempt, Ok(account(false)));
    assert!(state.signed_out && state.error.is_some());
    assert_eq!(state.guide.map(|guide| guide.step), Some(Step::Start));
}
