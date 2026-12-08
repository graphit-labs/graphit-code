//! Live search routes for local daemons, with the same paths and shapes as the Broker ones:
//! `GET /api/live/agents`, `GET|POST /api/live/sessions`, `GET /api/live/sessions/{id}`,
//! `POST …/{id}/messages|cancel|close` and the `GET …/{id}/events` stream.
use super::*;
use crate::knowledge_live::{ProjectSelection, SendRequest, SessionState};
use crate::live_local::{CreateRequest, LiveLocal, LiveLocalError, Source};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};

pub(super) fn service(source: &SourceServer) -> LiveLocal {
    LiveLocal::new(crate::live_local::Launcher {
        binding: source.0.policy.binding,
        agent: source.0.agent.clone(),
        mcp: crate::agent_service::local_mcp(&source.0.policy.installation),
        turn_timeout: std::time::Duration::from_secs(15 * 60),
        semantic: {
            let source = source.clone();
            std::sync::Arc::new(move || {
                source
                    .task_server()
                    .ok()
                    .and_then(|tasks| tasks.memory_model().ok().flatten())
                    .is_some()
            })
        },
        answers: {
            let owner = source.clone();
            Some(crate::live_local::LocalAnswers {
                caller: std::sync::Arc::new(move |original| {
                    let tasks = owner.task_server().ok()?;
                    let limits = tasks.answer_write_limits().ok()?;
                    let key = owner.0.auth.runtime().check(original).ok()?;
                    let secret = zeroize::Zeroizing::new(
                        std::str::from_utf8(key.secret(original).ok()?)
                            .ok()?
                            .to_owned(),
                    );
                    let caller = owner.0.auth.issuer().authenticate_runtime(&secret).ok()?;
                    Some((
                        caller,
                        crate::live_answers::LiveAnswers {
                            limits,
                            embeddings: Some(tasks),
                        },
                    ))
                }),
            })
        },
    })
}

fn error(failure: LiveLocalError) -> Response {
    let status = match failure {
        LiveLocalError::NotFound => StatusCode::NOT_FOUND,
        LiveLocalError::Invalid => StatusCode::BAD_REQUEST,
        LiveLocalError::Busy | LiveLocalError::Closed => StatusCode::CONFLICT,
        LiveLocalError::NoAgent | LiveLocalError::Io => StatusCode::SERVICE_UNAVAILABLE,
    };
    super::failure(status, failure.code())
}

/// A selected project, as a source the agent may read.
fn resolve(ui: &LocalUi, selection: &ProjectSelection) -> Option<Source> {
    let snapshot = ui.source.0.live_projects.snapshot().ok()?;
    let (paths, id, version) = snapshot.projects.iter().find(|(_, id, version)| {
        id.to_string() == selection.project_id && version.version() == selection.project_version
    })?;
    let name = graphit_core::project_identity::ProjectIdentityStore::at(paths)
        .load()
        .ok()
        .flatten()
        .map(|identity| identity.metadata().name.clone())
        .unwrap_or_else(|| id.to_string());
    Some(Source {
        id: id.to_string(),
        version: version.version().to_owned(),
        name,
        dir: paths.root().to_owned(),
    })
}

pub(super) async fn route(ui: &LocalUi, request: Request) -> Response {
    let live = &ui.live;
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let parts: Vec<&str> = path.trim_start_matches("/api/live/").split('/').collect();
    let json_body = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).ok();
    let body = if method == Method::POST {
        match axum::body::to_bytes(
            request.into_body(),
            ui.source.0.policy.content.max_input_bytes,
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(_) => return super::failure(StatusCode::PAYLOAD_TOO_LARGE, "invalid_arguments"),
        }
    } else {
        Default::default()
    };
    let reply = |result: Result<crate::knowledge_live::Session, LiveLocalError>| match result {
        Ok(session) => Json(session).into_response(),
        Err(failure) => error(failure),
    };
    match (method, parts.as_slice()) {
        (Method::GET, ["agents"]) => Json(json!({"agents": live.agents().await})).into_response(),
        (Method::GET, ["sessions"]) => Json(json!({"sessions": live.list()})).into_response(),
        (Method::POST, ["sessions"]) => match serde_json::from_slice::<CreateRequest>(&body) {
            Ok(input) => reply(live.create(input, |selection| resolve(ui, selection))),
            Err(_) => super::failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        },
        (Method::GET, ["sessions", id]) => match live.observe(id, 0) {
            Ok((replay, _)) => {
                Json(json!({"session": replay.session, "events": replay.events, "terminal": null}))
                    .into_response()
            }
            Err(failure) => error(failure),
        },
        (Method::POST, ["sessions", id, "messages"]) => {
            match json_body(&body).and_then(|v| serde_json::from_value::<SendRequest>(v).ok()) {
                Some(input) => reply(live.send(id, input)),
                None => super::failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
            }
        }
        (Method::POST, ["sessions", id, "cancel"]) => reply(live.cancel(id)),
        (Method::POST, ["sessions", id, "close"]) => reply(live.close(id)),
        (Method::GET, ["sessions", id, "events"]) => {
            let after = query
                .as_deref()
                .and_then(|q| {
                    q.split('&')
                        .find_map(|pair| pair.strip_prefix("sequence="))
                        .map(str::to_owned)
                })
                .map_or(Ok(0), |s| s.parse::<u64>())
                .unwrap_or(u64::MAX);
            if after == u64::MAX {
                return super::failure(StatusCode::BAD_REQUEST, "invalid_arguments");
            }
            events(live.clone(), (*id).to_owned(), after)
        }
        _ => super::failure(StatusCode::NOT_FOUND, "unknown_operation"),
    }
}

/// Server-sent events: `opened` with the session, then one `event` per transcript event
/// (those after `sequence` first), and `closed` when the session ends.
fn events(live: LiveLocal, id: String, after: u64) -> Response {
    let (replay, changed) = match live.observe(&id, after) {
        Ok(value) => value,
        Err(failure) => return error(failure),
    };
    let opened = SseEvent::default()
        .event("opened")
        .json_data(json!({"session": replay.session, "after": {"generation": replay.session.cursor.generation, "sequence": after.to_string()}, "terminal": null}))
        .expect("JSON frame");
    struct State {
        live: LiveLocal,
        id: String,
        after: u64,
        changed: tokio::sync::watch::Receiver<()>,
        pending: std::collections::VecDeque<SseEvent>,
        done: bool,
    }
    let state = State {
        live,
        id,
        after,
        changed,
        pending: std::collections::VecDeque::from([opened]),
        done: false,
    };
    let stream = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(frame) = state.pending.pop_front() {
                return Some((Ok::<_, std::convert::Infallible>(frame), state));
            }
            if state.done {
                return None;
            }
            let (replay, _) = state.live.observe(&state.id, state.after).ok()?;
            for event in replay.events {
                state.after = event.sequence;
                state
                    .pending
                    .push_back(SseEvent::default().event("event").json_data(&event).ok()?);
            }
            if replay.session.state == SessionState::Closed {
                state.pending.push_back(
                    SseEvent::default()
                        .event("closed")
                        .json_data(&replay.session)
                        .ok()?,
                );
                state.done = true;
                continue;
            }
            if state.pending.is_empty() && state.changed.changed().await.is_err() {
                return None;
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}
