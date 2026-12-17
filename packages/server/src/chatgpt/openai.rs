use super::{
    Authorization, Fault, Model, ModelResponse, Profile, Provider, Registration, Result, Session,
};
use aws_lc_rs::{digest, rand};
use base64::prelude::{BASE64_URL_SAFE_NO_PAD as BASE64, Engine};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::{Deserialize, de::DeserializeOwned};
use std::time::{Duration, SystemTime};
use ureq::{Agent, Body, http::Response};

const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
const PLAN: &str = "chatgpt.tokens.use.direct";
const INVALID_TOKEN: &str = "ChatGPT returned invalid credentials. Sign in again.";
const UNAVAILABLE: &str = "Could not reach OpenAI. Check your connection and try again.";

pub(super) struct OpenAi {
    http: Agent,
    auth: String,
    api: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    id_token: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    nonce: String,
    email: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<Listing>,
}

#[derive(Deserialize)]
struct Listing {
    visibility: String,
    slug: String,
    display_name: String,
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    rand::fill(&mut bytes).map_err(|aws_lc_rs::error::Unspecified| {
        Fault::Provider("Cannot generate sign-in challenge.")
    })?;
    Ok(BASE64.encode(bytes))
}

fn identity_error(error: jsonwebtoken::errors::Error) -> Fault {
    use jsonwebtoken::errors::ErrorKind;
    Fault::Provider(match error.kind() {
        ErrorKind::ExpiredSignature => "ChatGPT sign-in expired. Sign in again.",
        ErrorKind::InvalidSignature => "Cannot verify the ChatGPT signature.",
        _ => INVALID_TOKEN,
    })
}

fn request_error(error: ureq::Error) -> Fault {
    Fault::Provider(match error {
        ureq::Error::Timeout(_) => "OpenAI request timed out. Try again.",
        ureq::Error::Json(_) | ureq::Error::BodyExceedsLimit(_) => "Unexpected OpenAI response.",
        _ => UNAVAILABLE,
    })
}

fn json<T: DeserializeOwned>(mut response: Response<Body>) -> Result<T> {
    if !response.status().is_success() {
        return Err(Fault::Provider(match response.status().as_u16() {
            401 => "ChatGPT rejected the session. Sign in again.",
            403 => "ChatGPT access is restricted for this account.",
            429 => "ChatGPT limit reached. Check https://chatgpt.com/settings/usage",
            500..=599 => "OpenAI is temporarily unavailable. Try again later.",
            _ => "OpenAI rejected the request. Check your ChatGPT connection.",
        }));
    }
    response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_json()
        .map_err(request_error)
}

impl Tokens {
    fn session(self, prior_permission: bool) -> Result<Session> {
        if self.access_token.is_empty() || self.refresh_token.is_empty() || self.expires_in == 0 {
            return Err(Fault::Provider(INVALID_TOKEN));
        }
        let expires = SystemTime::now()
            .checked_add(Duration::from_secs(self.expires_in))
            .ok_or(Fault::Provider(INVALID_TOKEN))?;
        let plan_enabled = self.scope.as_deref().map_or(prior_permission, |s| {
            s.split_ascii_whitespace().any(|part| part == PLAN)
        });
        Ok(Session {
            access: self.access_token,
            refresh: self.refresh_token,
            expires,
            plan_enabled,
        })
    }
}

impl OpenAi {
    pub(super) fn new() -> Self {
        Self {
            http: Agent::config_builder()
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(10)))
                .build()
                .into(),
            auth: ISSUER.into(),
            api: RESOURCE.into(),
        }
    }

    fn identity(&self, token: &str, client: &str, nonce: &str) -> Result<Identity> {
        let invalid = || Fault::Provider(INVALID_TOKEN);
        let kid = decode_header(token)
            .map_err(identity_error)?
            .kid
            .ok_or_else(invalid)?;
        let jwks: JwkSet = json(
            self.http
                .get(format!("{}/.well-known/jwks.json", self.auth))
                .call()
                .map_err(request_error)?,
        )?;
        let key =
            DecodingKey::from_jwk(jwks.find(&kid).ok_or_else(invalid)?).map_err(identity_error)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[client]);
        validation.leeway = 0;
        validation.validate_nbf = true;
        let identity = decode::<Identity>(token, &key, &validation)
            .map_err(identity_error)?
            .claims;
        if identity.nonce != nonce
            || identity.sub.trim().is_empty()
            || identity.email.as_ref().is_some_and(|s| !label(s))
        {
            return Err(invalid());
        }
        Ok(identity)
    }

    fn token(&self, form: &[(&str, &str)]) -> Result<Response<Body>> {
        self.http
            .post(format!("{}/api/accounts/oauth/token", self.auth))
            .send_form(form.iter().copied())
            .map_err(request_error)
    }
}

fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 320 && !value.chars().any(char::is_control)
}

pub(super) fn issued_client(client: &str) -> bool {
    label(client) && client != DYNAMIC_CLIENT
}

impl Provider for OpenAi {
    fn authorize(&self, profile: &Profile, redirect: String) -> Result<(String, Authorization)> {
        let auth = Authorization {
            redirect,
            state: random()?,
            nonce: random()?,
            verifier: random()?,
        };
        let challenge = BASE64.encode(digest::digest(&digest::SHA256, auth.verifier.as_bytes()));
        let mut query = form_urlencoded::Serializer::new(String::new());
        if let Some(client) = profile.client_id() {
            query.append_pair("client_id", client);
            if profile
                .session()
                .is_some_and(|session| !session.plan_enabled)
            {
                query.append_pair("prompt", "consent");
            }
        } else {
            query
                .append_pair("client_id", DYNAMIC_CLIENT)
                .append_pair("agent_name_hint", "dux");
        }
        query.extend_pairs([
            ("ext_agent_host_id", profile.host.urn().to_string().as_str()),
            ("response_type", "code"),
            ("redirect_uri", &auth.redirect),
            ("resource", RESOURCE),
            (
                "scope",
                &format!("openid profile email offline_access resource.invoke {PLAN}"),
            ),
            ("state", &auth.state),
            ("nonce", &auth.nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        Ok((
            format!("{ISSUER}/api/accounts/authorize?{}", query.finish()),
            auth,
        ))
    }

    fn exchange(&self, auth: &Authorization, client: &str, code: &str) -> Result<Registration> {
        let tokens: Tokens = json(self.token(&[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("code_verifier", &auth.verifier),
            ("redirect_uri", &auth.redirect),
            ("resource", RESOURCE),
        ])?)?;
        let id = self.identity(
            tokens
                .id_token
                .as_deref()
                .ok_or(Fault::Provider(INVALID_TOKEN))?,
            client,
            &auth.nonce,
        )?;
        Ok(Registration {
            client: client.to_owned(),
            subject: id.sub,
            email: id.email,
            session: Some(tokens.session(false)?),
        })
    }

    fn refresh(&self, client: &str, session: &Session) -> Result<Option<Session>> {
        let response = self.token(&[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", &session.refresh),
            ("resource", RESOURCE),
        ])?;
        if matches!(response.status().as_u16(), 400 | 401) {
            let error: serde_json::Value = response
                .into_body()
                .with_config()
                .limit(16384)
                .read_json()
                .map_err(request_error)?;
            let code = error
                .pointer("/error/code")
                .or_else(|| error.get("error"))
                .and_then(serde_json::Value::as_str);
            return match code {
                Some(
                    "invalid_grant"
                    | "invalid_refresh_token"
                    | "token_expired"
                    | "refresh_token_expired"
                    | "refresh_token_invalidated"
                    | "refresh_token_reused",
                ) => Ok(None),
                Some("invalid_client") => Err(Fault::Provider(
                    "ChatGPT did not recognize this registration.",
                )),
                _ => Err(Fault::Provider(
                    "Could not renew ChatGPT access. Try again.",
                )),
            };
        }
        let tokens: Tokens = json(response)?;
        tokens.session(session.plan_enabled).map(Some)
    }

    fn models(&self, access: &str) -> Result<ModelResponse> {
        let response = self
            .http
            .get(format!("{}/models", self.api))
            .header("Authorization", format!("Bearer {access}"))
            .call()
            .map_err(request_error)?;
        if response.status().as_u16() == 401 {
            return Ok(ModelResponse::Unauthorized);
        }
        let catalog: Catalog = json(response)?;
        let mut models = Vec::new();
        for model in catalog
            .models
            .into_iter()
            .filter(|m| m.visibility == "list")
        {
            if models.len() >= 512 || !label(&model.slug) || !label(&model.display_name) {
                return Err(Fault::Provider("Invalid ChatGPT model catalog."));
            }
            models.push(Model {
                slug: model.slug,
                display_name: model.display_name,
            });
        }
        Ok(ModelResponse::Available(models))
    }

    fn revoke(&self, client: &str, refresh: &str) -> bool {
        for attempt in 0..2 {
            if attempt != 0 {
                std::thread::sleep(Duration::from_millis(250));
            }
            if let Ok(response) = self
                .http
                .post(format!("{}/api/accounts/oauth/revoke", self.auth))
                .send_form([
                    ("client_id", client),
                    ("token", refresh),
                    ("token_type_hint", "refresh_token"),
                ])
                && !response.status().is_server_error()
            {
                return response.status().as_u16() == 200;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests;
