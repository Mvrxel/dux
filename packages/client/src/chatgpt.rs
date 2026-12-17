use crate::{Client, Result, check};
use dux_protocol::{Account, Login, LoginRedirect, Logout, Model};
use std::env;
use uuid::Uuid;

impl Client {
    pub fn login(&self) -> Result<Login> {
        let login: Login = self.post("chatgpt/login", ())?.read_json()?;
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
        Ok(self.get(&format!("chatgpt/login/{id}"))?.read_json()?)
    }

    pub fn submit_redirect(&self, id: Uuid, url: String) -> Result<()> {
        self.post(&format!("chatgpt/login/{id}"), LoginRedirect { url })?;
        Ok(())
    }

    pub fn cancel_login(&self, id: Uuid) -> Result<()> {
        let route = format!("chatgpt/login/{id}");
        check(
            &route,
            self.agent
                .delete(self.url(&route))
                .config()
                .timeout_recv_response(Some(crate::response_timeout(&route)))
                .build()
                .header("Authorization", self.authorization())
                .call()?,
        )?;
        Ok(())
    }

    pub fn account(&self) -> Result<Account> {
        Ok(self.get("chatgpt/status")?.read_json()?)
    }

    pub fn models(&self) -> Result<Vec<Model>> {
        Ok(self.get("chatgpt/models")?.read_json()?)
    }

    pub fn logout(&self) -> Result<Logout> {
        Ok(self.post("chatgpt/logout", ())?.read_json()?)
    }
}

pub fn open_browser(login: &Login) -> std::io::Result<()> {
    if env::var_os("SSH_CONNECTION").is_none() && env::var_os("SSH_TTY").is_none() {
        open::that_detached(&login.url)?;
    }
    Ok(())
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
