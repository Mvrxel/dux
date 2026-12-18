use super::{
    Accounts, EXPIRED, Fault, LIFETIME, Login, Provider, Result, Service, Worker, openai,
    responses, storage,
};
use axum::{
    Json, Router,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    routing::{get, post},
};
use dux_protocol::LoginRedirect;
use std::{
    net::Ipv4Addr,
    sync::{Arc, Weak, mpsc},
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use uuid::Uuid;

async fn start(State(service): State<Service>) -> Result<Json<Login>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(storage)?;
    let redirect = format!(
        "http://{}/auth/callback",
        listener.local_addr().map_err(storage)?
    );
    let (stop, closed) = oneshot::channel();
    let callback = redirect.clone();
    let login = service.call(move |a| a.login(redirect, stop)).await?;
    let worker = Arc::downgrade(&service);
    let id = login.id;
    let router = Router::new().route(
        "/auth/callback",
        get(move |RawQuery(query): RawQuery| async move {
            let result = browser_callback(worker, id, callback, query).await;
            let (status, message) = match result {
                Ok(()) => (StatusCode::OK, "ChatGPT connected. Return to dux."),
                Err(_) => (
                    StatusCode::BAD_REQUEST,
                    "Could not connect. Return to dux to check sign-in.",
                ),
            };
            (
                status,
                [
                    (header::CACHE_CONTROL, "no-store"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                message,
            )
        }),
    );
    tokio::spawn(async move {
        let server = axum::serve(listener, router).with_graceful_shutdown(async move {
            tokio::select! {
                _ = closed => (),
                _ = tokio::time::sleep(LIFETIME) => (),
            }
        });
        if let Err(error) = server.await {
            eprintln!("Cannot receive the ChatGPT callback: {error}");
        }
    });
    Ok(Json(login))
}

async fn browser_callback(
    worker: Weak<Worker<Accounts>>,
    id: Uuid,
    redirect: String,
    query: Option<String>,
) -> Result<()> {
    let service = worker.upgrade().ok_or(Fault::Conflict(EXPIRED))?;
    let query = query.ok_or(Fault::Invalid("Missing sign-in parameters."))?;
    service
        .call(move |a| a.complete(id, &format!("{redirect}?{query}")))
        .await
}

pub(crate) fn routes(
    home: &std::path::Path,
    url: String,
) -> Result<(Router, JoinHandle<()>, responses::Responses)> {
    let (router, worker, service) = build(home, Box::new(openai::OpenAi::new()));
    Ok((router, worker, responses::Responses::new(service, url)?))
}

pub(super) fn build(
    home: &std::path::Path,
    provider: Box<dyn Provider>,
) -> (Router, JoinHandle<()>, Service) {
    let (queue, receiver) = mpsc::sync_channel::<crate::Job<Accounts>>(8);
    let mut accounts = Accounts {
        file: home.join("chatgpt.json"),
        provider,
        pending: None,
        finished: None,
    };
    let worker = tokio::task::spawn_blocking(move || {
        for job in receiver {
            job(&mut accounts);
        }
    });
    let service = Arc::new(Worker(queue));
    let router = Router::new()
        .route("/v1/chatgpt/login", post(start))
        .route(
            "/v1/chatgpt/login/{id}",
            get(
                |State(s): State<Service>, Path(id): Path<Uuid>| async move {
                    s.call(move |a| a.poll(id).map(Json)).await
                },
            )
            .post(
                |State(s): State<Service>,
                 Path(id): Path<Uuid>,
                 Json(input): Json<LoginRedirect>| async move {
                    s.call(move |a| a.complete(id, &input.url).map(Json)).await
                },
            )
            .delete(
                |State(s): State<Service>, Path(id): Path<Uuid>| async move {
                    s.call(move |a| {
                        a.pending(id)?;
                        a.pending = None;
                        Ok(StatusCode::NO_CONTENT)
                    })
                    .await
                },
            ),
        )
        .route(
            "/v1/chatgpt/status",
            get(|State(s): State<Service>| async move { s.call(|a| a.status().map(Json)).await }),
        )
        .route(
            "/v1/chatgpt/models",
            get(|State(s): State<Service>| async move { s.call(|a| a.models().map(Json)).await }),
        )
        .route(
            "/v1/chatgpt/logout",
            post(|State(s): State<Service>| async move { s.call(|a| a.logout().map(Json)).await }),
        )
        .with_state(service.clone());
    (router, worker, service)
}
