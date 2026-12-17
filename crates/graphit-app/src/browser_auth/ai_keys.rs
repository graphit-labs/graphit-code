//! A signed-in user's own AI keys: `GET /api/ai-keys` (what is saved and what the agent can
//! use), `PUT` and `DELETE /api/ai-keys/{provider}`. Keys go to the user's Broker and never
//! come back to the browser.
use super::answer::caller;
use super::*;
use crate::task_server::TaskServer;
use axum::extract::Path;
use graphit_auth::broker::{
    ai_keys::{AiKeys, AiKeysError},
    project_access::BrokerProjectAccess,
};
use graphit_hub::{agents::AI_PROVIDERS, policy::RequestContext};
use secrecy::{ExposeSecret, SecretString};

/// The Broker takes keys of at most 4 KiB.
const MAX_BODY_BYTES: usize = 8 * 1024;

#[derive(Clone)]
struct Routes {
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
}
pub(super) fn router(
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
) -> Router {
    Router::new()
        .route("/api/ai-keys", get(list))
        .route(
            "/api/ai-keys/{provider}",
            axum::routing::put(save).delete(delete),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(axum::middleware::map_response(private_response_async))
        .with_state(Routes {
            sessions,
            tasks,
            backend,
        })
}

impl IntoResponse for KeyFailure {
    fn into_response(self) -> Response {
        let status = match self.0 {
            AiKeysError::InvalidKey => StatusCode::BAD_REQUEST,
            AiKeysError::User => StatusCode::FORBIDDEN,
            AiKeysError::Unreadable => StatusCode::CONFLICT,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        (
            status,
            Json(json!({"error":{"code":self.0.code(),"message":self.0.to_string()}})),
        )
            .into_response()
    }
}
/// A failed key operation as the browser sees it.
pub(super) struct KeyFailure(pub(super) AiKeysError);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    key: SecretString,
}
enum Operation {
    List,
    Save(String, SecretString),
    Delete(String),
}

async fn list(state: State<Routes>, jar: CookieJar, headers: HeaderMap) -> Response {
    run(state, jar, headers, Operation::List).await
}
async fn save(
    state: State<Routes>,
    Path(provider): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Result<Json<Save>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // The rejection's text could quote the key.
    let Ok(Json(Save { key })) = body else {
        return KeyFailure(AiKeysError::InvalidKey).into_response();
    };
    run(state, jar, headers, Operation::Save(provider, key)).await
}
async fn delete(
    state: State<Routes>,
    Path(provider): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
) -> Response {
    run(state, jar, headers, Operation::Delete(provider)).await
}

async fn run(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    operation: Operation,
) -> Response {
    let cancellation = Cancellation::default();
    let _cancel_on_drop = super::live::CancelOnDrop(cancellation.clone());
    let (limits, timeout, stop) = routes.tasks.browser_policy();
    let Some(original) = Instant::now()
        .checked_add(timeout)
        .and_then(|deadline| RequestContext::new(limits, &cancellation, deadline).ok())
    else {
        return Failure::Invalid.into_response();
    };
    let work = async {
        let readonly = matches!(operation, Operation::List);
        let (user, ..) = caller(
            &routes.sessions,
            &routes.tasks,
            jar,
            &headers,
            readonly,
            &original,
        )
        .await?;
        let keys = AiKeys {
            backend: &routes.backend,
            issuer: routes.tasks.issuer(),
            user: &user,
        };
        let refused = |error| Box::new(KeyFailure(error).into_response());
        match operation {
            Operation::Save(provider, key) => {
                let key = key.expose_secret().trim();
                if key.is_empty() {
                    return Err(refused(AiKeysError::InvalidKey));
                }
                keys.save(&provider, key, &original)
                    .await
                    .map_err(refused)?;
            }
            Operation::Delete(provider) => {
                keys.delete(&provider, &original).await.map_err(refused)?;
            }
            Operation::List => {}
        }
        // A server that is not set up says why instead of failing the page.
        let (saved, unavailable) = match keys.list(&original).await {
            Ok(saved) => (saved, None),
            Err(error) if error.not_set_up() => (Vec::new(), Some(error.code())),
            Err(error) => return Err(refused(error)),
        };
        let agent = routes
            .tasks
            .agent()
            .ok()
            .flatten()
            .map(|agent| agent.info())
            .map(|agent| {
                json!({
                    "binding": agent.binding,
                    "name": agent.name,
                    "providers": agent.binding.spec().driver.keys.providers,
                })
            });
        let providers: Vec<_> = AI_PROVIDERS
            .iter()
            .map(|provider| json!({"id": provider.id, "name": provider.name}))
            .collect();
        Ok::<_, Box<Response>>(
            Json(json!({
                "agent": agent,
                "providers": providers,
                "keys": saved,
                "unavailable": unavailable,
            }))
            .into_response(),
        )
    };
    tokio::select! {
        result = work => result.unwrap_or_else(|response| *response),
        () = routes.sessions.0.stop.cancelled() => Failure::Unavailable.into_response(),
        () = stop.cancelled() => Failure::Unavailable.into_response(),
    }
}
