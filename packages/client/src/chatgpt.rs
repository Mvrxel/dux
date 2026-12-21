use crate::{Client, Result};
use dux_protocol::{Account, Login, LoginRedirect, Logout, Model};
use std::env;
use uuid::Uuid;

impl Client {
    pub fn login(&self) -> Result<Login> {
        let login: Login = self.post_json("chatgpt/login", ())?;
        if !login
            .url
            .starts_with("https://auth.openai.com/api/accounts/authorize?")
            || login.url.chars().any(char::is_control)
        {
            return Err("Invalid ChatGPT sign-in URL".into());
        }
        Ok(login)
    }

    pub fn login_result(&self, id: Uuid) -> Result<Option<Account>> {
        self.get_json(&format!("chatgpt/login/{id}"))
    }

    pub fn submit_redirect(&self, id: Uuid, url: String) -> Result<()> {
        self.post(&format!("chatgpt/login/{id}"), LoginRedirect { url })?;
        Ok(())
    }

    pub fn cancel_login(&self, id: Uuid) -> Result<()> {
        self.delete(&format!("chatgpt/login/{id}"))?;
        Ok(())
    }

    pub fn account(&self) -> Result<Account> {
        self.get_json("chatgpt/status")
    }

    pub fn models(&self) -> Result<Vec<Model>> {
        self.get_json("chatgpt/models")
    }

    pub fn logout(&self) -> Result<Logout> {
        self.post_json("chatgpt/logout", ())
    }
}

/// Opens the sign-in page. Over SSH the browser is on another computer, so nothing opens and
/// this returns false.
pub fn open_browser(login: &Login) -> std::io::Result<bool> {
    if env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some() {
        return Ok(false);
    }
    open::that_detached(&login.url)?;
    Ok(true)
}

pub fn model_list(models: &[Model]) -> String {
    if models.is_empty() {
        return "No models are available for this ChatGPT account.".to_owned();
    }
    models
        .iter()
        .map(|m| format!("{}  ·  {}", m.display_name, m.slug))
        .collect::<Vec<_>>()
        .join("\n")
}
