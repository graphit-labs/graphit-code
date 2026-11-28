use super::*;
use crate::source_server::test_fixture as support;
#[path = "../../tests/support/now_fixture.rs"]
mod wire;
use graphit_auth::Permission;
use graphit_core::{brand::Brand, module_settings::Module};
use graphit_hub::NativeBinding;
use tokio_stream::StreamExt;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_wait_observes_request_deadline_without_admitting_a_worker() {
    let mut f = support::fixture(
        &[Permission::Read(Module::Task)],
        Brand::default(),
        NativeBinding::Codex,
    );
    f.server
        .attach_now(None, &ConfigSnapshot::new(f.paths.brand(), []).unwrap())
        .unwrap();
    Arc::get_mut(
        &mut Arc::get_mut(&mut f.server.0)
            .unwrap()
            .now
            .as_mut()
            .unwrap()
            .0,
    )
    .unwrap()
    .source
    .timeout = Duration::from_millis(20);
    let service = f.server.0.now.as_ref().unwrap().clone();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HOST,
        axum::http::HeaderValue::from_static("127.0.0.1"),
    );
    headers.insert(
        header::AUTHORIZATION,
        axum::http::HeaderValue::from_str(&format!("Bearer {}", f.raw)).unwrap(),
    );
    headers.insert(
        "x-graphit-auth-origin",
        axum::http::HeaderValue::from_static("runtime"),
    );
    let jobs = service.0.jobs.lock().await;
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        service.call(
            CallToolRequestParams::new(service.0.tools[0].name.clone()).with_arguments(
                json!({"project_id":f.projects[0].1,"version":f.projects[0].2.version(),"mode":"local"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            service.credential(&headers).unwrap(),
            CancellationToken::new(),
            None,
        ),
    )
    .await
    .expect("a blocked admission must finish at its own request deadline");
    assert_eq!(result.is_error, Some(true));
    assert!(
        serde_json::to_string(&result)
            .unwrap()
            .contains("now_deadline")
    );
    assert!(jobs.tasks.is_empty());
    drop(jobs);
    service.shutdown().await.unwrap();
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_unread_http_body_closes_actual_subscriber() {
    let mut protocol = wire::ProtocolServer::start().await;
    let f = wire::remote_fixture(&protocol.endpoint);
    let service = f.server.0.now.as_ref().unwrap().clone();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HOST,
        axum::http::HeaderValue::from_static("127.0.0.1"),
    );
    headers.insert(
        header::AUTHORIZATION,
        axum::http::HeaderValue::from_str(&format!("Bearer {}", f.raw)).unwrap(),
    );
    headers.insert(
        "x-graphit-auth-origin",
        axum::http::HeaderValue::from_static("runtime"),
    );
    let response = subscribe(
        State(service.clone()),
        headers,
        Bytes::from(json!({"project_id":f.projects[0].1,"provider":"now"}).to_string()),
    )
    .await;
    drop(response);
    protocol.closed().await;
    service.shutdown().await.unwrap();
    f.server.shutdown().await.unwrap();
    protocol.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_auth_notice_closes_subscriber_while_http_body_is_not_read() {
    let mut protocol = wire::ProtocolServer::start_with_terminal(true).await;
    let f = wire::remote_fixture(&protocol.endpoint);
    let service = f.server.0.now.as_ref().unwrap().clone();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HOST,
        axum::http::HeaderValue::from_static("127.0.0.1"),
    );
    headers.insert(
        header::AUTHORIZATION,
        axum::http::HeaderValue::from_str(&format!("Bearer {}", f.raw)).unwrap(),
    );
    headers.insert(
        "x-graphit-auth-origin",
        axum::http::HeaderValue::from_static("runtime"),
    );
    let response = subscribe(
        State(service.clone()),
        headers,
        Bytes::from(json!({"project_id":f.projects[0].1,"provider":"now"}).to_string()),
    )
    .await;
    // Keep the HTTP body completely unpolled: first snapshot in body, second fills queue(1).
    protocol.closed().await;
    let body = axum::body::to_bytes(response.into_body(), wire::content().max_output_bytes).await;
    assert!(body.is_err());
    tokio::time::timeout(Duration::from_secs(5), service.shutdown())
        .await
        .unwrap()
        .unwrap();
    f.server.shutdown().await.unwrap();
    protocol.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_shutdown_waiter_keeps_the_owned_join_set_until_next_shutdown() {
    let mut f = support::fixture(
        &[Permission::Read(Module::Task)],
        Brand::default(),
        NativeBinding::Codex,
    );
    f.server
        .attach_now(None, &ConfigSnapshot::new(f.paths.brand(), []).unwrap())
        .unwrap();
    let service = f.server.0.now.as_ref().unwrap().clone();
    let (release, receive) = oneshot::channel();
    service.0.jobs.lock().await.tasks.spawn(async move {
        receive.await.unwrap();
    });
    let waiting = service.clone();
    let waiter = tokio::spawn(async move { waiting.shutdown().await });
    service.0.stop.cancelled().await;
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert_eq!(service.0.jobs.lock().await.tasks.len(), 1);
    release.send(()).unwrap();
    service.shutdown().await.unwrap();
    assert!(service.0.jobs.lock().await.tasks.is_empty());
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reaped_panic_survives_new_call_and_cancelled_shutdown_until_all_joins() {
    let mut f = support::fixture(
        &[Permission::Read(Module::Task)],
        Brand::default(),
        NativeBinding::Codex,
    );
    f.server
        .attach_now(None, &ConfigSnapshot::new(f.paths.brand(), []).unwrap())
        .unwrap();
    let service = f.server.0.now.as_ref().unwrap().clone();
    let panic = service.0.jobs.lock().await.tasks.spawn(async {
        panic!("previous Now worker panic");
    });
    while !panic.is_finished() {
        tokio::task::yield_now().await;
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        axum::http::HeaderValue::from_str(&format!("Bearer {}", f.raw)).unwrap(),
    );
    headers.insert(
        "x-graphit-auth-origin",
        axum::http::HeaderValue::from_static("runtime"),
    );
    let result = service
        .call(
            CallToolRequestParams::new(service.0.tools[0].name.clone()).with_arguments(
                json!({"project_id":f.projects[0].1,"version":f.projects[0].2.version(),"mode":"local"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            service.credential(&headers).unwrap(),
            CancellationToken::new(),
            None,
        )
        .await;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let (release, receive) = oneshot::channel();
    service.0.jobs.lock().await.tasks.spawn(async move {
        receive.await.unwrap();
    });
    let waiting = service.clone();
    let waiter = tokio::spawn(async move { waiting.shutdown().await });
    service.0.stop.cancelled().await;
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    {
        let jobs = service.0.jobs.lock().await;
        assert!(jobs.first_failure.as_ref().unwrap().is_panic());
        assert!(!jobs.tasks.is_empty());
    }
    release.send(()).unwrap();
    let failure = service.shutdown().await.unwrap_err();
    assert!(
        failure
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<JoinError>())
            .is_some_and(JoinError::is_panic)
    );
    assert!(service.0.jobs.lock().await.tasks.is_empty());
    f.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn terminal_cancellation_discards_first_and_queued_snapshots() {
    let cancel = Cancellation::default();
    let (send, receive) = mpsc::channel(1);
    send.send(Ok(Bytes::from_static(b"queued\n")))
        .await
        .unwrap();
    let mut stream = ResponseStream {
        first: Some(Bytes::from_static(b"first\n")),
        lines: ReceiverStream::new(receive),
        _guard: CancelOnDrop(cancel.clone()),
        ended: false,
    };
    assert!(matches!(
        send.try_send(Err(Failure::Authentication)),
        Err(mpsc::error::TrySendError::Full(_))
    ));
    cancel.cancel();
    assert_eq!(
        stream.next().await.unwrap().unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert!(stream.next().await.is_none());
    assert!(send.is_closed());
}
