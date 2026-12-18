use super::*;

fn open_terminal(home: &Path, cwd: &Path, args: &[&str], expected: &Path) {
    use rustix::{
        fs::{OFlags, fcntl_setfl},
        pty::{self, OpenptFlags},
        termios::{Winsize, tcsetwinsize},
    };
    use std::io::{self, Read, Write};

    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut terminal = fs::File::from(pty::openpt(flags).expect("a test terminal is required"));
    pty::unlockpt(&terminal).expect("the terminal must be accessible");
    let peer = pty::ioctl_tiocgptpeer(&terminal, flags).expect("open the terminal for dux");
    tcsetwinsize(
        &peer,
        Winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .expect("set the test terminal size");
    fcntl_setfl(&terminal, OFlags::NONBLOCK).expect("terminal reads must honor the deadline");
    let mut client = Process(
        dux(home)
            .current_dir(cwd)
            .arg("--tui")
            .args(args)
            .stdin(peer.try_clone().expect("the terminal must accept input"))
            .stdout(peer)
            .spawn()
            .expect("the terminal client must launch"),
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut screen = Vec::new();
    let mut output = (&mut terminal).take(64 * 1024);
    let prompt = b"What should we work on?";
    while !screen.windows(prompt.len()).any(|bytes| bytes == prompt) {
        assert!(Instant::now() < deadline, "client did not connect");
        match output.read_to_end(&mut screen) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            result => {
                result.expect("read the terminal");
                assert!(
                    output.limit() > 0,
                    "client never displayed the welcome prompt"
                );
            }
        }
    }
    let path =
        fs::read_link(format!("/proc/{}/cwd", client.0.id())).expect("inspect the open directory");
    assert_eq!(path, expected);
    terminal
        .write_all(b"\x03")
        .expect("the client must accept quit");
    client.expect_success();
}

#[test]
fn concurrent_launches_open_their_own_directories_and_share_one_server() {
    let root = tempfile::tempdir().expect("test directory");
    let home = root.path().join("profile");
    let project = root.path().join("my project");
    let nested = project.join("serve");
    fs::create_dir_all(&nested).expect("test project must exist");
    thread::scope(|scope| {
        scope.spawn(|| open_terminal(&home, &project, &[], &project));
        open_terminal(&home, &project, &["serve"], &nested);
    });
    let login = project.join("login");
    fs::create_dir(&login).expect("a directory can have the same name as a command");
    open_terminal(&home, &project, &["./login"], &login);
    open_terminal(&home, &project, &["--", "login"], &login);
    client(&home)
        .stop(&home)
        .expect("the shared server should stop");
    assert_eq!(
        fs::read_to_string(home.join("server.log")).expect("read startup log"),
        ""
    );
}
