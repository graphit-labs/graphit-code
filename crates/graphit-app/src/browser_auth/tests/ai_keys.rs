//! A signed-in user's AI credentials go to their Broker with both credentials, keep their kind
//! and never come back.
use super::*;
use crate::task_server::tests::fixture_with_user_permissions;
use axum::extract::Path;
use graphit_auth::{
    Permission,
    profile::{BrokerDeviceMetadata, BrokerDeviceProfileData, BrokerDeviceTokens, Secret},
};

const SERVER: &str = "gb_sc_this-server";

/// The Broker's `/v1/ai-keys` (graphit-broker `broker-presence/src/ai_keys.rs`).
pub(super) fn router() -> Router<Arc<Issuer>> {
    Router::new().route("/v1/ai-keys", get(list)).route(
        "/v1/ai-keys/{provider}",
        axum::routing::put(save).delete(remove),
    )
}
/// Refuses anything but the server's service credential with an issued user token.
fn admit(s: &Issuer, headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let refused = |status, code| Err((status, Json(json!({"error":{"code":code,"message":""}}))));
    if headers.get(header::AUTHORIZATION).map(|v| v.as_bytes())
        != Some(format!("Bearer {SERVER}").as_bytes())
    {
        return refused(StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let user = headers.get("x-graphit-user-token").map(|v| v.as_bytes());
    let issued = s.issued.lock().unwrap();
    if !issued.iter().any(|token| Some(token.as_bytes()) == user) {
        return refused(StatusCode::UNAUTHORIZED, "user_unauthenticated");
    }
    if !s.ai_keys_grant.load(Ordering::SeqCst) {
        return refused(StatusCode::FORBIDDEN, "forbidden");
    }
    Ok(())
}
async fn list(
    FixtureState(s): FixtureState<Arc<Issuer>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admit(&s, &headers)?;
    let keys: Vec<_> = s
        .ai_keys
        .lock()
        .unwrap()
        .iter()
        .map(|(provider, (kind, key))| {
            json!({"provider":provider,"kind":kind,"hint":key[key.len() - 4..],"updated_at":"2026-01-01T00:00:00Z"})
        })
        .collect();
    Ok(Json(json!({"keys":keys})))
}
async fn save(
    FixtureState(s): FixtureState<Arc<Issuer>>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    admit(&s, &headers)?;
    let kind = body["kind"].as_str().unwrap().to_owned();
    let key = body["key"].as_str().unwrap().to_owned();
    s.ai_keys.lock().unwrap().insert(provider, (kind, key));
    Ok(StatusCode::NO_CONTENT)
}
async fn remove(
    FixtureState(s): FixtureState<Arc<Issuer>>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    admit(&s, &headers)?;
    s.ai_keys.lock().unwrap().remove(&provider);
    Ok(StatusCode::NO_CONTENT)
}

/// Sign this installation in to the fixture's Broker with a service credential.
fn sign_in_server(f: &Fixture) {
    let (server, _) = f.tasks.as_ref().unwrap();
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    )
    .unwrap();
    server
        .issuer()
        .store()
        .mutate(|document| {
            document.replace_broker_device_profile(
                BrokerDeviceProfileData {
                    name: "server".into(),
                    provider: "broker".into(),
                    issuer: f.issuer.origin.clone(),
                    subject: "local|code-server".into(),
                    tokens: BrokerDeviceTokens {
                        access_token: Secret::new(SERVER.to_owned().into()),
                        expires_at: now + 3600,
                    },
                    s3_disabled: false,
                    metadata: BrokerDeviceMetadata {
                        username: None,
                        organization: None,
                        teams: None,
                    },
                    service_credential: true,
                },
                now,
            )?;
            document.activate("server")
        })
        .unwrap();
}

async fn call(
    f: &Fixture,
    cookie: &str,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, String) {
    let mut request = f
        .client
        .request(method, format!("{}/api/ai-keys{path}", f.origin))
        .header(header::ORIGIN, &f.origin)
        .header(header::COOKIE, cookie);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    (response.status(), response.text().await.unwrap())
}
fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn keys_go_to_the_broker_with_both_credentials_and_never_come_back() {
    use reqwest::Method;
    let (_temp, tasks, raw) = fixture_with_user_permissions(
        &[Permission::ManageAuthProfiles],
        &[],
        Some(&[Permission::ReadUser, Permission::MutateUser]),
    );
    let f = Fixture::with_tasks(policy(), Some((tasks, raw))).await;
    let cookie = f.login().await;

    // A server without a service credential says so; it does not fail the page.
    let (status, view) = call(&f, &cookie, Method::GET, "", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(json(&view)["unavailable"], "ai_keys_server_credential");
    sign_in_server(&f);

    let key = "sk-ant-oat01-0123456789-wxyz";
    let body = || Some(json!({"kind":"subscription_token","key":format!(" {key}\n")}));
    let (status, view) = call(&f, &cookie, Method::PUT, "/anthropic", body()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(!view.contains(key), "{view}");
    let view = json(&view);
    assert_eq!(view["keys"][0]["provider"], "anthropic");
    assert_eq!(view["keys"][0]["kind"], "subscription_token");
    assert_eq!(view["keys"][0]["hint"], "wxyz");
    assert_eq!(view["unavailable"], Value::Null);
    assert_eq!(
        f.issuer.ai_keys.lock().unwrap()["anthropic"],
        ("subscription_token".to_owned(), key.to_owned())
    );
    // What each agent takes, so the page can offer only those and say how to make them.
    let choice = |provider: &str, kind: &str| {
        view["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["provider"] == provider && c["kind"] == kind)
            .cloned()
    };
    assert!(
        choice("anthropic", "subscription_token").unwrap()["agents"]
            .as_array()
            .unwrap()
            .contains(&json!("Claude Code"))
    );
    assert!(choice("openai", "auth_file").is_some());
    assert!(choice("github", "subscription_token").is_some());
    assert!(choice("augment", "api_key").is_none());
    // A login file is the JSON the agent wrote.
    let login = json!({"kind":"auth_file","key":"{\n \"tokens\": {\"refresh_token\": \"rt-0123456789\"}\n}"});
    let (status, view) = call(&f, &cookie, Method::PUT, "/openai", Some(login)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(json(&view)["keys"][1]["kind"], "auth_file");
    let (status, _) = call(&f, &cookie, Method::DELETE, "/openai", None).await;
    assert_eq!(status, StatusCode::OK);

    // Only credentials an agent takes, a secret of that kind, this UI's origin and a live
    // session.
    for (path, body) in [
        ("/unknown", json!({"kind":"api_key","key":"x"})),
        ("/..%2Fadmin", json!({"kind":"api_key","key":"x"})),
        ("/openai", json!({"kind":"api_key","key":"  "})),
        ("/openai", json!({"key":"sk-1"})),
        ("/openai", json!({"kind":"password","key":"sk-1"})),
        ("/augment", json!({"kind":"api_key","key":"sk-1"})),
        ("/openai", json!({"kind":"auth_file","key":"not json"})),
        ("/openai", json!({"kind":"auth_file","key":"{}"})),
        ("/openai", json!({"token":"x"})),
    ] {
        let (status, error) = call(&f, &cookie, Method::PUT, path, Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {error}");
        assert_eq!(json(&error)["error"]["code"], "invalid_ai_key");
    }
    let foreign = f
        .client
        .delete(format!("{}/api/ai-keys/anthropic", f.origin))
        .header(header::ORIGIN, "https://elsewhere.test")
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    let (status, _) = call(&f, "", Method::GET, "", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(f.issuer.ai_keys.lock().unwrap().len(), 1);

    let (status, view) = call(&f, &cookie, Method::DELETE, "/anthropic", None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(json(&view)["keys"], json!([]));

    // Without the capability the administrator's step is named, and saving fails.
    f.issuer.ai_keys_grant.store(false, Ordering::SeqCst);
    let (_, view) = call(&f, &cookie, Method::GET, "", None).await;
    assert_eq!(json(&view)["unavailable"], "ai_keys_server_not_allowed");
    let (status, error) = call(&f, &cookie, Method::PUT, "/anthropic", body()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{error}");
    assert_eq!(json(&error)["error"]["code"], "ai_keys_server_not_allowed");
}
