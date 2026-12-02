use super::*;

/// Run the compiled CLI against the running daemon and require success.
async fn cli(fixture: &Prepared, args: &[&str]) -> Value {
    let mut command = fixture.command();
    command.current_dir(fixture.temp.path()).args(args);
    let output = tokio::task::spawn_blocking(move || command.output().unwrap())
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or(Value::Null)
}

async fn session(client: &reqwest::Client, origin: &str, cookie: &str) -> reqwest::Response {
    client
        .get(format!("{origin}/auth/session"))
        .header(header::COOKIE, cookie)
        .send()
        .await
        .unwrap()
}

/// Wait until the daemon has followed the provider change: `/auth/session` answers `status`.
async fn until_session(client: &reqwest::Client, origin: &str, cookie: &str, status: StatusCode) {
    let until = Instant::now() + Duration::from_secs(10);
    while session(client, origin, cookie).await.status() != status {
        assert!(Instant::now() < until, "provider change not followed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_sign_in_follows_the_configured_broker_without_a_restart() {
    let first = Broker::new().await;
    let second = Broker::new().await;
    let fixture = prepared(&first).await;
    let owner = fixture.start(Some(config(&first.issuer))).unwrap();
    let origin = format!("http://{}", owner.address().unwrap());
    let cancellation = Cancellation::default();
    let stop = cancellation.clone();
    let running = tokio::spawn(async move { owner.run(&stop).await });
    let client = client();

    let old = login(&client, &origin, &first.issuer).await;
    assert_eq!(
        session(&client, &origin, &old).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        read(&client, &origin, &old, "context", json!({}))
            .await
            .status(),
        StatusCode::OK
    );

    // Another Broker replaces the first on the running daemon.
    cli(
        &fixture,
        &[
            "provider",
            "add",
            "broker",
            "--type",
            "broker",
            "--broker-endpoint",
            &second.issuer.origin,
        ],
    )
    .await;
    until_session(&client, &origin, &old, StatusCode::UNAUTHORIZED).await;
    // The old session is gone: a clean 401 that clears the cookie, for reads too.
    let refused = session(&client, &origin, &old).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(
        refused
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .any(|cookie| cookie.to_str().unwrap().starts_with("graphit_session=;"))
    );
    assert_eq!(
        read(&client, &origin, &old, "context", json!({}))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    // A new sign-in goes through the new Broker at once.
    let calls = first.issuer.calls.load(Ordering::SeqCst);
    let new = login(&client, &origin, &second.issuer).await;
    assert_eq!(
        session(&client, &origin, &new).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        read(&client, &origin, &new, "context", json!({}))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(first.issuer.calls.load(Ordering::SeqCst), calls);
    assert!(second.issuer.calls.load(Ordering::SeqCst) > 0);

    // Removing the Broker brings the local provider back: the UI is the local one.
    cli(&fixture, &["provider", "remove", "--yes"]).await;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let capabilities: Value = client
            .get(format!("{origin}/api/capabilities"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if capabilities["mode"] == "local" {
            break;
        }
        assert!(Instant::now() < until, "Broker removal not followed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let local: Value = session(&client, &origin, &new).await.json().await.unwrap();
    assert_eq!(local["mode"], "local");
    assert_eq!(
        client
            .get(format!("{origin}/auth/providers"))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        json!({"providers":[]})
    );

    cancellation.cancel();
    running.await.unwrap().unwrap();
    fixture.assert_clean();
}
