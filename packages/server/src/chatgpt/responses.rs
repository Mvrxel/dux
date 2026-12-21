use super::{NOT_CONNECTED, Service};
use crate::{
    Fault, Result,
    engine::chat::MAX_ANSWER,
    generation::{Completion, ModelProvider},
};
use dux_protocol::Usage;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicI64, Ordering},
    time::Duration,
};
use tokio::sync::mpsc;

pub(crate) struct Responses {
    accounts: Service,
    client: reqwest::Client,
    url: String,
    limited_until: AtomicI64,
}

const INVALID: Fault = Fault::Provider("Unexpected response from the model.");
const DISCONNECTED: Fault = Fault::Provider("The model stream ended before completion.");

fn network(error: reqwest::Error) -> Fault {
    if error.is_timeout() {
        Fault::Provider("The model request timed out.")
    } else if error.is_connect() {
        Fault::Provider("Could not reach the model.")
    } else {
        DISCONNECTED
    }
}

impl Responses {
    pub(super) fn new(accounts: Service, url: String) -> Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(90))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| Fault::Storage(e.into()))?;
        Ok(Self {
            accounts,
            client,
            limited_until: AtomicI64::new(0),
            url,
        })
    }

    async fn access(&self) -> Result<String> {
        self.accounts
            .call(|accounts| {
                let mut profile = accounts.read()?;
                if profile.needs_refresh() {
                    accounts.refresh(&mut profile)?;
                }
                let session = profile.session().ok_or(Fault::Conflict(NOT_CONNECTED))?;
                if !session.plan_enabled {
                    return Err(Fault::Conflict(
                        "Sign in again and allow dux to use your ChatGPT plan.",
                    ));
                }
                Ok(session.access.clone())
            })
            .await
    }
}

fn request_body(model: &str, request: &dux_agent::ModelRequest) -> Value {
    let mut input: Vec<_> = request
        .messages
        .iter()
        .map(|message| {
            json!({
                "role": message.role, "content": message.text
            })
        })
        .collect();
    input.extend_from_slice(&request.continuation);
    let tools = if cfg!(target_os = "linux")
        && let Some((description, code)) = request.tools.code()
    {
        vec![
            json!({"type":"namespace","name":"dux","description":description,
            "tools":[{"type":"custom","name":"code","description":code}]}),
        ]
    } else {
        Vec::new()
    };
    let mut body = json!({
        "model": model,
        "instructions": request.instructions,
        "input": input,
        "tools": tools,
        "include":["reasoning.encrypted_content"],
        "stream": true,
        "store": false
    });
    if model == super::GPT_6_3_ASTRA
        && let Some(fields) = body.as_object_mut()
    {
        fields.insert("reasoning".into(), json!({"effort": request.effort}));
    }
    body
}

impl ModelProvider for Responses {
    fn account(&self) -> BoxFuture<'_, Result<dux_protocol::AccountState>> {
        let limited =
            self.limited_until.load(Ordering::Relaxed) > jiff::Timestamp::now().as_second();
        Box::pin(self.accounts.call(move |accounts| {
            Ok(
                if accounts.read()?.session().is_some_and(|s| s.plan_enabled) {
                    if limited {
                        dux_protocol::AccountState::LimitReached
                    } else {
                        dux_protocol::AccountState::Ready
                    }
                } else {
                    dux_protocol::AccountState::SetupRequired
                },
            )
        }))
    }
    fn stream<'a>(
        &'a self,
        model: &'a str,
        request: &'a dux_agent::ModelRequest,
        output: mpsc::Sender<String>,
    ) -> BoxFuture<'a, Result<Completion>> {
        Box::pin(async move {
            let response = self
                .client
                .post(&self.url)
                .bearer_auth(self.access().await?)
                .json(&request_body(model, request))
                .send()
                .await
                .map_err(network)?;
            if !response.status().is_success() {
                return Err(Fault::Provider(match response.status().as_u16() {
                    401 => "ChatGPT rejected the session. Sign in again.",
                    403 => "ChatGPT access is restricted for this account.",
                    429 => {
                        let delay = response
                            .headers()
                            .get(reqwest::header::RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse::<i64>().ok())
                            .unwrap_or(30)
                            .clamp(1, 3600);
                        self.limited_until.store(
                            jiff::Timestamp::now().as_second() + delay,
                            Ordering::Relaxed,
                        );
                        "ChatGPT limit reached. Check https://chatgpt.com/settings/usage"
                    }
                    500..=599 => "The model is temporarily unavailable.",
                    _ => "Request rejected. Check your model with /models.",
                }));
            }
            consume(response, output).await
        })
    }
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    delta: Option<String>,
    item: Option<Value>,
    item_id: Option<String>,
    output_index: Option<usize>,
    response: Option<Summary>,
}

#[derive(Deserialize)]
struct Summary {
    usage: Option<Usage>,
    #[serde(default)]
    output: Vec<Value>,
    status: Option<String>,
}

async fn consume(
    mut response: reqwest::Response,
    output: mpsc::Sender<String>,
) -> Result<Completion> {
    let mut items = std::collections::BTreeMap::new();
    let mut line = Vec::new();
    let mut size = 0usize;
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        for piece in chunk.split_inclusive(|&byte| byte == b'\n') {
            if line.len().saturating_add(piece.len()) > 1024 * 1024 {
                return Err(INVALID);
            }
            line.extend_from_slice(piece);
            if !line.ends_with(b"\n") {
                continue;
            }
            if let Some(data) = line.strip_prefix(b"data:") {
                let event: Event = serde_json::from_slice(data).map_err(|error| {
                    eprintln!("Failed to decode a model event: {error}");
                    INVALID
                })?;
                match event.kind.as_str() {
                    "response.output_item.added" => {
                        let item = event.item.ok_or(INVALID)?;
                        let index = event.output_index.ok_or(INVALID)?;
                        let id = item.get("id").and_then(Value::as_str).ok_or(INVALID)?;
                        let public = item.get("type").is_some_and(|v| v == "message")
                            && item.get("role").is_some_and(|v| v == "assistant");
                        if items.len() >= 128
                            || id.len() > 256
                            || items.insert(index, (id.to_owned(), public)).is_some()
                        {
                            return Err(INVALID);
                        }
                    }
                    "response.output_text.delta" | "response.refusal.delta" => {
                        if !items.is_empty()
                            || event.item_id.is_some()
                            || event.output_index.is_some()
                        {
                            let (id, public) = items
                                .get(&event.output_index.ok_or(INVALID)?)
                                .ok_or(INVALID)?;
                            if !public || event.item_id.as_ref() != Some(id) {
                                return Err(INVALID);
                            }
                        }
                        let mut text = event.delta.ok_or(INVALID)?;
                        text.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
                        size = size.saturating_add(text.len());
                        if size > MAX_ANSWER {
                            return Err(Fault::Provider(
                                "The reply exceeded the local size limit.",
                            ));
                        }
                        if !text.is_empty() && output.send(text).await.is_err() {
                            return Err(DISCONNECTED);
                        }
                    }
                    "response.completed" => return complete(event.response, size),
                    "response.failed" | "response.incomplete" | "error" => {
                        return Err(Fault::Provider("The model could not finish this reply."));
                    }
                    _ => (),
                }
            }
            line.clear();
        }
    }
    Err(DISCONNECTED)
}

fn complete(summary: Option<Summary>, size: usize) -> Result<Completion> {
    let summary = summary.unwrap_or(Summary {
        usage: None,
        output: vec![],
        status: None,
    });
    if summary.status.as_deref().is_some_and(|s| s != "completed") {
        return Err(INVALID);
    }
    let mut calls = Vec::new();
    for item in &summary.output {
        match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => continue,
            Some("message")
                if item.get("role").is_some_and(|v| v == "assistant")
                    && item.get("status").is_none_or(|v| v == "completed") =>
            {
                continue;
            }
            Some("custom_tool_call")
                if item.get("name").and_then(Value::as_str) == Some("code")
                    && item.get("namespace").is_none_or(|v| v == "dux")
                    && item.get("status").is_none_or(|v| v == "completed") => {}
            _ => return Err(INVALID),
        }
        let id = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or(INVALID)?;
        let source = item
            .get("input")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty() && s.len() <= dux_codemode::SOURCE_LIMIT)
            .ok_or(INVALID)?;
        calls.push(dux_agent::CodeCall {
            id: id.into(),
            source: source.into(),
        });
    }
    if size == 0 && calls.is_empty() {
        return Err(Fault::Provider("The model returned no text."));
    }
    Ok(Completion {
        usage: summary.usage,
        items: summary.output,
        calls,
    })
}
