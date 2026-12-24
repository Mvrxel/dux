//! Picking a folder on the server and grouping spaces by project.

use super::*;
use crate::folders::Goal;
use dux_protocol::{Listed, Listing};

fn listed(id: i64, name: &str, folder: Option<&str>) -> Listed {
    Listed {
        id,
        name: name.into(),
        robot: None,
        folder: folder.map(Into::into),
    }
}

fn window() -> (
    Runtime<State>,
    mpsc::Receiver<Command>,
    mpsc::Receiver<String>,
) {
    let (mut state, queue) = connected();
    let (folders, paths) = mpsc::sync_channel(1);
    state.personal = true;
    state.session.as_mut().expect("session").folders = folders;
    state.page.spaces = vec![
        listed(1, "Main", None),
        listed(2, "General", Some("/home/me/a/shop")),
        listed(3, "Checkout", Some("/home/me/a/shop")),
        listed(4, "General", Some("/home/me/b/shop")),
        listed(5, "Ideas", None),
    ];
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut ui = Runtime::new(state, ui::view, (1120.0, 760.0), env);
    ui.frame(0.0);
    (ui, queue, paths)
}

fn says(ui: &Runtime<State>, words: &str) -> bool {
    ui.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .any(|e| e.text.as_deref() == Some(words))
}

fn answer(ui: &mut Runtime<State>, path: &str, directory: &str, folders: &[&str]) {
    let listing = Listing {
        directory: directory.into(),
        folders: folders.iter().map(|f| (*f).to_owned()).collect(),
        partial: false,
    };
    ui.update(|s, tx| s.receive(Event::Folders(path.into(), Ok(listing)), tx));
    ui.frame(0.1);
}

/// Draws the change and lets the window ask for the folder it now shows.
fn settle(ui: &mut Runtime<State>) {
    ui.update(|s, _| s.load_folders());
    ui.frame(0.4);
}

#[test]
fn clicking_through_folders_adds_the_project_without_typing_a_path() {
    let (mut ui, queue, paths) = window();
    ui.click("add-project");
    settle(&mut ui);
    assert_eq!(paths.try_recv().as_deref(), Ok("~/"));
    answer(&mut ui, "~/", "/home/me", &[".cache", "code", "notes"]);
    assert!(says(&ui, "code") && !says(&ui, ".cache"));
    ui.click("folder-0");
    settle(&mut ui);
    assert_eq!(paths.try_recv().as_deref(), Ok("~/code/"));
    // A late answer for the previous folder must not be used for this one.
    answer(&mut ui, "~/", "/home/me", &["old"]);
    assert!(!says(&ui, "old"));
    answer(&mut ui, "~/code/", "/home/me/code", &["shop"]);
    ui.click("folder-0");
    settle(&mut ui);
    answer(&mut ui, "~/code/shop/", "/home/me/code/shop", &[]);
    assert!(says(&ui, "Add “shop”"));
    ui.click("use-folder");
    assert!(matches!(queue.try_recv(), Ok(Command::Project(path, None))
        if path == std::path::Path::new("/home/me/code/shop")));
    ui.update(|s, tx| s.receive(Event::Done(Err("Refused".into())), tx));
    ui.frame(0.1);
    assert!(ui.find("folder-browser").is_some() && says(&ui, "Refused"));
    ui.update(|s, tx| s.receive(Event::Done(Ok(Some(page(9)))), tx));
    ui.frame(0.4);
    assert!(ui.find("folder-browser").is_none());
}

#[test]
fn typing_narrows_the_list_and_enter_opens_the_best_match() {
    let (mut ui, queue, paths) = window();
    ui.update(|s, tx| s.browse(Goal::Space(1), tx));
    settle(&mut ui);
    assert_eq!(paths.try_recv().as_deref(), Ok("~/"));
    answer(
        &mut ui,
        "~/",
        "/home/me",
        &[".config", "my-code", "code", "notes"],
    );
    // Enter straight after opening must not hand over the home folder.
    ui.update(|s, tx| s.submit_folder(tx));
    assert!(queue.try_recv().is_err());
    let edit = |ui: &mut Runtime<State>, path: &str| {
        ui.update(|s, tx| {
            s.browser.as_mut().expect("open").path = TextEdit::new(path);
            s.browser_edited(tx);
        });
        ui.frame(0.1);
    };
    edit(&mut ui, "~/CO");
    let names = |ui: &Runtime<State>| -> Vec<String> {
        let (names, _) = ui.state.browser.as_ref().expect("open").matches();
        names.into_iter().map(Into::into).collect()
    };
    assert_eq!(names(&ui), ["code", "my-code"]);
    edit(&mut ui, "~/.c");
    assert_eq!(names(&ui), [".config"]);
    edit(&mut ui, "~/co");
    ui.update(|s, tx| s.submit_folder(tx));
    assert_eq!(
        ui.state.browser.as_ref().expect("open").path.text,
        "~/code/"
    );
    settle(&mut ui);
    answer(&mut ui, "~/code/", "/home/me/code", &[]);
    ui.update(|s, tx| s.submit_folder(tx));
    assert!(
        matches!(queue.try_recv(), Ok(Command::Folder(1, Some(path)))
        if path == std::path::Path::new("/home/me/code"))
    );
}

#[test]
fn going_up_leaves_home_and_stops_at_the_root() {
    let (mut ui, _queue, _paths) = window();
    ui.update(|s, tx| s.browse(Goal::Project, tx));
    settle(&mut ui);
    let above = |ui: &Runtime<State>| ui.state.browser.as_ref().expect("open").above();
    answer(&mut ui, "~/", "/home/me", &[]);
    assert_eq!(above(&ui).as_deref(), Some("/home/"));
    ui.click("folder-up");
    settle(&mut ui);
    assert_eq!(above(&ui).as_deref(), Some("/"));
    ui.click("folder-up");
    settle(&mut ui);
    assert_eq!(above(&ui), None);
}

#[test]
fn projects_hold_their_spaces_and_open_the_one_that_was_clicked() {
    let (mut ui, queue, _paths) = window();
    assert!(says(&ui, "a/shop") && says(&ui, "b/shop"));
    // Both projects have a General. The click must reach the right one.
    ui.click("space-4");
    assert!(matches!(queue.try_recv(), Ok(Command::Browse(4, None))));
    ui.update(|s, _| s.pending = false);
    ui.click("project-0");
    ui.frame(0.4);
    assert!(ui.find("space-2").is_none() && ui.find("space-4").is_some());
    // Adding a space unfolds the project and creates the space inside it.
    ui.click("add-to-0");
    ui.frame(0.4);
    assert!(ui.find("space-2").is_some());
    ui.update(|s, tx| {
        s.new_name = TextEdit::new(" Fixes ");
        s.submit_space(tx);
    });
    assert!(
        matches!(queue.try_recv(), Ok(Command::Project(path, Some(name)))
        if path == std::path::Path::new("/home/me/a/shop") && name == "Fixes")
    );
}

#[test]
fn a_folder_match_still_allows_a_new_space_name() {
    let (mut ui, queue, _paths) = window();
    ui.update(|s, _| s.space_filter = TextEdit::new("shop"));
    ui.frame(0.4);
    ui.click("create-space");
    assert!(matches!(queue.try_recv(), Ok(Command::Create(name)) if name == "shop"));
}

#[test]
fn a_parent_path_shows_all_its_spaces_without_changing_folded_projects() {
    let (mut ui, _queue, _paths) = window();
    ui.click("project-0");
    for query in ["  /HOME/ME/A  ", "~/a/"] {
        ui.update(|s, _| s.space_filter = TextEdit::new(query));
        ui.frame(0.4);
        assert!(ui.find("create-space").is_none());
        assert!(ui.find("space-2").is_some() && ui.find("space-3").is_some());
        assert!(ui.find("space-4").is_none() && ui.find("space-5").is_none());
    }
    ui.click("clear-space-filter");
    ui.frame(0.4);
    assert!(ui.find("space-2").is_none() && ui.find("space-4").is_some());
}

#[test]
fn search_finds_spaces_inside_folded_projects() {
    let (mut ui, _queue, _paths) = window();
    ui.click("project-0");
    ui.update(|s, _| s.space_filter = TextEdit::new("check"));
    ui.frame(0.4);
    assert!(ui.find("space-3").is_some());
    for hidden in ["space-2", "space-4", "space-5"] {
        assert!(ui.find(hidden).is_none(), "{hidden}");
    }
}
