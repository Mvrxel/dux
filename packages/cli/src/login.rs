use crate::Result;
use dux_client::{Client, chatgpt};
use std::{
    io::{self, BufRead, Read},
    sync::mpsc,
    thread,
    time::Duration,
};

pub(super) fn run(client: &Client, no_browser: bool) -> Result<()> {
    let login = client.login()?;
    println!("Continue with ChatGPT\n\n{}\n", login.url);
    if !no_browser && let Err(error) = chatgpt::open_browser(&login) {
        eprintln!("Could not launch the browser ({error}). Open the link above.");
    }
    println!(
        "Waiting for sign-in. If the browser cannot reach dux, paste the full redirect URL here and press Enter. Type cancel to stop."
    );
    let (send, input) = mpsc::sync_channel(1);
    thread::spawn(move || {
        loop {
            let mut line = String::new();
            match io::stdin().lock().take(4097).read_line(&mut line) {
                Ok(0) => break,
                Ok(_) if line.len() > 4096 => {
                    eprintln!("Redirect URL is too long.");
                    break;
                }
                Ok(_) => {
                    if send.send(line).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    eprintln!("Cannot read a pasted redirect ({error}).");
                    break;
                }
            }
        }
    });

    loop {
        if let Ok(line) = input.try_recv() {
            if line.trim() == "cancel" {
                client.cancel_login(login.id)?;
                return Err("Sign-in cancelled".into());
            }
            if let Err(error) = client.submit_redirect(login.id, line.trim().to_owned()) {
                eprintln!("{error}");
            }
        }
        if let Some(account) = client.login_result(login.id)? {
            println!("{account}");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(500));
    }
}
