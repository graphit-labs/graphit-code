//! Cohere, Jina and Voyage dialects of the one hosted HTTP reranker.
use crate::rerank_http;
use graphit_ai::{
    context::{ContextError, InferenceContext},
    http_rerank::{HttpReranker, RerankApi},
    native_rerank::{NativeRerankError, NativeRerankLimits},
    ranking::{RankingLimits, rank_order},
};
use graphit_core::file_lock::Cancellation;
use graphit_http::client::{BoundedClient, ClientPolicy, Limits, NetworkError};
use http::StatusCode;
use rerank_http::{Reply, fixture, fixture_with_barriers, reply};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Semaphore};

const APIS: [RerankApi; 3] = [RerankApi::Cohere, RerankApi::Jina, RerankApi::Voyage];

/// Response envelope the dialect requires and the one it must reject.
fn envelope(api: RerankApi) -> (&'static str, &'static str) {
    match api {
        RerankApi::Cohere | RerankApi::Jina => ("results", "data"),
        RerankApi::Voyage => ("data", "results"),
    }
}
fn top_field(api: RerankApi) -> &'static str {
    match api {
        RerankApi::Voyage => "top_k",
        RerankApi::Cohere | RerankApi::Jina => "top_n",
    }
}
/// The exact JSON body each dialect sends for one batch.
fn request(api: RerankApi, query: &str, documents: Value) -> Value {
    let count = documents.as_array().unwrap().len();
    let mut body = json!({"model":"fixture-model","query":query,"documents":documents});
    body[top_field(api)] = json!(count);
    if api != RerankApi::Cohere {
        body["return_documents"] = json!(false);
    }
    body
}
fn wrap(api: RerankApi, rows: Value) -> Value {
    let mut body = json!({"meta":{"tokens":1}});
    body[envelope(api).0] = rows;
    body
}
fn rows(api: RerankApi, count: usize) -> Value {
    wrap(
        api,
        (0..count)
            .rev()
            .map(|i| json!({"index":i,"relevance_score":i as f64}))
            .collect(),
    )
}
fn limits() -> NativeRerankLimits {
    NativeRerankLimits::new(10000, 200, 200000, 200000, 400000).unwrap()
}
fn client(origin: &str) -> BoundedClient {
    client_caps(origin, 200000, 400000)
}
fn client_caps(
    origin: &str,
    request_body_bytes: usize,
    response_body_bytes: usize,
) -> BoundedClient {
    BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        Limits {
            request_body_bytes,
            response_body_bytes,
            url_bytes: 2048,
            header_bytes: 4096,
            header_count: 32,
            max_in_flight: 1,
            max_idle_per_host: 1,
            idle_timeout: Duration::from_secs(1),
            max_certificates: 1,
            max_certificate_bytes: 4096,
        },
    )
    .unwrap()
}
fn key() -> SecretString {
    SecretString::from("fixture-key-canary")
}
fn context(cancel: &Cancellation) -> InferenceContext<'_> {
    InferenceContext::new(cancel, Instant::now() + Duration::from_secs(5))
}
fn adapter<'a>(
    api: RerankApi,
    client: &'a BoundedClient,
    endpoint: &'a str,
    policy: NativeRerankLimits,
) -> HttpReranker<'a> {
    HttpReranker::new(api, client, endpoint, "fixture-model", policy).unwrap()
}
fn error<T>(result: Result<T, NativeRerankError>) -> NativeRerankError {
    match result {
        Err(e) => e,
        Ok(_) => panic!("expected rerank error"),
    }
}
fn redacted(e: NativeRerankError) {
    let mut diagnostic = format!("{e:?} {e}");
    if let Some(source) = std::error::Error::source(&e) {
        diagnostic.push_str(&source.to_string());
    }
    for canary in [
        "fixture-key-canary",
        "fixture-input-canary",
        "fixture-model",
        "fixture-query-canary",
        "127.0.0.1",
        "provider-secret-canary",
    ] {
        assert!(!diagnostic.contains(canary));
    }
}

#[tokio::test]
async fn exact_wire_full_set_remap_and_per_call_credentials() {
    for api in APIS {
        let fixture = fixture(vec![
            reply(wrap(
                api,
                json!([
                    {"index":1,"relevance_score":0.5000000000001},
                    {"index":0,"relevance_score":0.5}]),
            )),
            reply(rows(api, 1)),
        ])
        .await;
        let client = client(&fixture.origin);
        let endpoint = format!("{}/v1/rerank?fixture-query-canary", fixture.origin);
        let adapter = adapter(api, &client, &endpoint, limits());
        let cancel = Cancellation::default();
        let scores = adapter
            .score(
                "fixture-query-canary",
                &["fixture-input-canary", "second"],
                &key(),
                context(&cancel),
            )
            .await
            .unwrap();
        assert_eq!(scores, [0.5, 0.5000000000001]);
        assert_eq!(
            adapter
                .score(
                    "another",
                    &["query"],
                    &SecretString::from("second-synthetic-key"),
                    context(&cancel)
                )
                .await
                .unwrap(),
            [0.0]
        );
        let requests = fixture.server.await.unwrap();
        assert_eq!(requests.len(), 2);
        for (r, q, docs, bearer) in [
            (
                &requests[0],
                "fixture-query-canary",
                json!(["fixture-input-canary", "second"]),
                "fixture-key-canary",
            ),
            (
                &requests[1],
                "another",
                json!(["query"]),
                "second-synthetic-key",
            ),
        ] {
            assert!(
                r.head
                    .starts_with("POST /v1/rerank?fixture-query-canary HTTP/1.1\r\n")
            );
            assert!(
                r.head
                    .to_ascii_lowercase()
                    .contains(&format!("authorization: bearer {bearer}\r\n"))
            );
            assert_eq!(r.body, request(api, q, docs), "{api:?}");
        }
    }
}
#[tokio::test]
async fn batch_policy_offsets_and_voyage_1000_ceiling() {
    for api in APIS {
        // Only Voyage has a provider ceiling; the others follow the policy exactly.
        let ceiling = if api == RerankApi::Voyage {
            1000
        } else {
            usize::MAX
        };
        for (count, batch) in [(201, 200), (5, 2), (1001, 1001), (1001, 2000)] {
            let step = batch.min(ceiling);
            let sizes: Vec<_> = (0..count)
                .step_by(step)
                .map(|i| (count - i).min(step))
                .collect();
            let fixture = fixture(sizes.iter().map(|n| reply(rows(api, *n))).collect()).await;
            let client = client(&fixture.origin);
            let endpoint = format!("{}/v1/rerank", fixture.origin);
            let cancel = Cancellation::default();
            let policy = NativeRerankLimits::new(2000, batch, 10000, 200000, 400000).unwrap();
            let result = adapter(api, &client, &endpoint, policy)
                .score("same query", &vec!["x"; count], &key(), context(&cancel))
                .await
                .unwrap();
            assert_eq!(result.len(), count);
            let requests = fixture.server.await.unwrap();
            assert_eq!(
                requests
                    .iter()
                    .map(|r| r.body[top_field(api)].as_u64().unwrap() as usize)
                    .collect::<Vec<_>>(),
                sizes,
                "{api:?}"
            );
            let mut offset = 0;
            for (request, size) in requests.iter().zip(sizes) {
                assert_eq!(request.body["query"], "same query");
                assert_eq!(request.body["documents"], json!(vec!["x"; size]));
                for i in 0..size {
                    assert_eq!(result[offset + i], i as f64);
                }
                offset += size;
            }
        }
    }
}
#[tokio::test]
async fn empty_preflight_and_original_context_have_zero_socket_effects() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let client = client(&origin);
    let endpoint = format!("{origin}/v1/rerank");
    for api in APIS {
        let cancel = Cancellation::default();
        let bounded = adapter(api, &client, &endpoint, limits());
        assert!(
            bounded
                .score("unused", &[], &SecretString::from(""), context(&cancel))
                .await
                .unwrap()
                .is_empty()
        );
        let policy = NativeRerankLimits::new(2, 1, 3, 1000, 1000).unwrap();
        let small = adapter(api, &client, &endpoint, policy);
        for (query, documents) in [("é", vec!["ab"]), ("q", vec!["a", "b", "c"])] {
            assert_eq!(
                error(
                    small
                        .score(query, &documents, &key(), context(&cancel))
                        .await
                ),
                NativeRerankError::Limit
            );
        }
        let cap = request(api, "q", json!(["x"])).to_string().len();
        let narrow = adapter(
            api,
            &client,
            &endpoint,
            NativeRerankLimits::new(3, 1, 100, cap, 1000).unwrap(),
        );
        let escaped = "\u{1}".repeat(20);
        // All JSON batches are checked before even validating header credentials.
        for key in [key(), SecretString::from("")] {
            assert_eq!(
                error(
                    narrow
                        .score("q", &["x", &escaped], &key, context(&cancel))
                        .await
                ),
                NativeRerankError::Limit
            );
        }
        for key in [SecretString::from(""), SecretString::from("bad\r\nkey")] {
            assert_eq!(
                error(bounded.score("q", &["x"], &key, context(&cancel)).await),
                NativeRerankError::Policy
            );
        }
        assert_eq!(
            error(
                bounded
                    .score(
                        "unused",
                        &[],
                        &key(),
                        InferenceContext::new(&cancel, Instant::now())
                    )
                    .await
            ),
            NativeRerankError::Context(ContextError::Deadline)
        );
        cancel.cancel();
        for documents in [&[][..], &["x"][..]] {
            assert_eq!(
                error(
                    bounded
                        .score("q", documents, &key(), context(&cancel))
                        .await
                ),
                NativeRerankError::Context(ContextError::Cancelled)
            );
        }
        for (e, m) in [("", "fixture-model"), (endpoint.as_str(), "")] {
            assert_eq!(
                error(HttpReranker::new(api, &client, e, m, policy)),
                NativeRerankError::Policy
            );
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(25), listener.accept())
            .await
            .is_err()
    );
}
#[tokio::test]
async fn invalid_wire_never_fills_zero_or_returns_partial() {
    for api in APIS {
        let (name, other) = envelope(api);
        let mut bodies: Vec<String> = ["{", "{}"].map(str::to_owned).into();
        bodies.extend(
            [
                "{\"E\":null}",
                "{\"E\":{}}",
                "{\"E\":[]}",
                "{\"E\":[{}]}",
                "{\"E\":[{\"index\":0}]}",
                "{\"E\":[{\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":null,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":null}]}",
                "{\"E\":[{\"index\":-1,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":1,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":18446744073709551616,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":1e400}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":NaN}]}",
                "{\"E\":[{\"index\":0,\"index\":0,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":1,\"relevance_score\":2}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":1}],\"E\":[{\"index\":0,\"relevance_score\":2}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":1},{\"index\":0,\"relevance_score\":1}]}",
                "{\"E\":[{\"index\":0,\"relevance_score\":1}]} trailing",
            ]
            .map(|body| body.replace('E', name)),
        );
        // The other dialect's envelope never substitutes for the required one.
        bodies.push(format!(
            "{{\"{other}\":[{{\"index\":0,\"relevance_score\":1}}]}}"
        ));
        for body in bodies {
            let fixture = fixture(vec![Reply {
                status: 200,
                body,
                delay: Duration::ZERO,
            }])
            .await;
            let client = client(&fixture.origin);
            let endpoint = format!("{}/v1/rerank", fixture.origin);
            let cancel = Cancellation::default();
            let e = error(
                adapter(api, &client, &endpoint, limits())
                    .score(
                        "fixture-query-canary",
                        &["fixture-input-canary"],
                        &key(),
                        context(&cancel),
                    )
                    .await,
            );
            assert!(matches!(
                e,
                NativeRerankError::Shape | NativeRerankError::Encoding
            ));
            redacted(e);
            assert_eq!(fixture.server.await.unwrap().len(), 1);
        }
        for value in [
            rows(api, 1),
            wrap(
                api,
                json!([{"index":0,"relevance_score":1},{"index":0,"relevance_score":2}]),
            ),
        ] {
            let fixture = fixture(vec![reply(value)]).await;
            let client = client(&fixture.origin);
            let endpoint = format!("{}/v1/rerank", fixture.origin);
            let cancel = Cancellation::default();
            assert_eq!(
                error(
                    adapter(api, &client, &endpoint, limits())
                        .score("q", &["a", "b"], &key(), context(&cancel))
                        .await
                ),
                NativeRerankError::Shape
            );
            fixture.server.await.unwrap();
        }
    }
}
#[tokio::test]
async fn real_status_refused_origin_and_body_caps_remain_typed_redacted() {
    for api in APIS {
        for status in [401, 429, 503] {
            let fixture = fixture(vec![Reply {
                status,
                body: "provider-secret-canary".to_owned(),
                delay: Duration::ZERO,
            }])
            .await;
            let client = client(&fixture.origin);
            let endpoint = format!("{}/v1/rerank", fixture.origin);
            let cancel = Cancellation::default();
            let e = error(
                adapter(api, &client, &endpoint, limits())
                    .score(
                        "fixture-query-canary",
                        &["fixture-input-canary"],
                        &key(),
                        context(&cancel),
                    )
                    .await,
            );
            assert_eq!(
                e,
                NativeRerankError::Status(StatusCode::from_u16(status).unwrap())
            );
            redacted(e);
            fixture.server.await.unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let client = client(&origin);
        let endpoint = format!("{origin}/v1/rerank");
        let cancel = Cancellation::default();
        let e = error(
            adapter(api, &client, &endpoint, limits())
                .score("q", &["x"], &key(), context(&cancel))
                .await,
        );
        assert_eq!(e, NativeRerankError::Network(NetworkError::Connection));
        redacted(e);
        let wrong = endpoint.replace("127.0.0.1", "localhost");
        let e = error(
            adapter(api, &client, &wrong, limits())
                .score("q", &["x"], &key(), context(&cancel))
                .await,
        );
        assert_eq!(e, NativeRerankError::Network(NetworkError::Origin));
        redacted(e);
    }
}
#[tokio::test]
async fn later_batch_failure_discards_scores_and_stops_before_third_request() {
    for api in APIS {
        let fixture = fixture(vec![
            reply(rows(api, 1)),
            Reply {
                status: 503,
                body: "provider-secret-canary".to_owned(),
                delay: Duration::ZERO,
            },
        ])
        .await;
        let client = client(&fixture.origin);
        let endpoint = format!("{}/v1/rerank", fixture.origin);
        let cancel = Cancellation::default();
        let policy = NativeRerankLimits::new(3, 1, 100, 1000, 1000).unwrap();
        assert_eq!(
            error(
                adapter(api, &client, &endpoint, policy)
                    .score("q", &["first", "second", "third"], &key(), context(&cancel))
                    .await
            ),
            NativeRerankError::Status(StatusCode::SERVICE_UNAVAILABLE)
        );
        assert_eq!(fixture.server.await.unwrap().len(), 2);
    }
}
#[tokio::test]
async fn stalled_body_preserves_signal_and_discriminates_absolute_batch_deadline() {
    // The batching and network path is dialect-independent; one dialect suffices.
    let api = RerankApi::Cohere;
    for cancelled in [true, false] {
        let release = Arc::new(Semaphore::new(0));
        let fixture =
            fixture_with_barriers(vec![reply(rows(api, 1))], vec![Arc::clone(&release)]).await;
        let client = client(&fixture.origin);
        let endpoint = format!("{}/v1/rerank", fixture.origin);
        let cancel = Cancellation::default();
        let signal = cancel.clone();
        let observed = fixture.observed.clone();
        let trigger = tokio::spawn(async move {
            observed.notified().await;
            if cancelled {
                signal.cancel();
            }
        });
        let budget = if cancelled {
            Duration::from_secs(5)
        } else {
            Duration::from_millis(250)
        };
        let ctx = InferenceContext::new(&cancel, Instant::now() + budget);
        let e = error(
            adapter(api, &client, &endpoint, limits())
                .score("q", &["x"], &key(), ctx)
                .await,
        );
        assert_eq!(
            e,
            NativeRerankError::Network(if cancelled {
                NetworkError::Cancelled
            } else {
                NetworkError::Deadline
            })
        );
        redacted(e);
        release.add_permits(1);
        assert_eq!(fixture.server.await.unwrap().len(), 1);
        trigger.await.unwrap();
    }
    // Body arrival crosses the original budget, before a renewed second one.
    let mut first = reply(rows(api, 1));
    first.delay = Duration::from_millis(600);
    let mut second = reply(rows(api, 1));
    second.delay = Duration::from_millis(600);
    let fixture = fixture(vec![first, second]).await;
    let client = client(&fixture.origin);
    let endpoint = format!("{}/v1/rerank", fixture.origin);
    let cancel = Cancellation::default();
    let policy = NativeRerankLimits::new(3, 1, 100, 1000, 1000).unwrap();
    let ctx = InferenceContext::new(&cancel, Instant::now() + Duration::from_secs(1));
    assert_eq!(
        error(
            adapter(api, &client, &endpoint, policy)
                .score("q", &["a", "b", "c"], &key(), ctx)
                .await
        ),
        NativeRerankError::Network(NetworkError::Deadline)
    );
    assert_eq!(fixture.server.await.unwrap().len(), 2);
}
#[tokio::test]
async fn exact_utf8_request_and_response_caps_then_plus_one() {
    for api in APIS {
        let request_bytes = request(api, "é", json!(["x"])).to_string().len();
        let response_bytes = rows(api, 1).to_string().len();
        for response_cap in [response_bytes, response_bytes - 1] {
            let fixture = fixture(vec![reply(rows(api, 1))]).await;
            let client = client(&fixture.origin);
            let endpoint = format!("{}/v1/rerank", fixture.origin);
            let cancel = Cancellation::default();
            let policy = NativeRerankLimits::new(1, 1, 3, request_bytes, response_cap).unwrap();
            let result = adapter(api, &client, &endpoint, policy)
                .score("é", &["x"], &key(), context(&cancel))
                .await;
            if response_cap == response_bytes {
                assert_eq!(result.unwrap(), [0.0]);
            } else {
                assert_eq!(error(result), NativeRerankError::Limit);
            }
            fixture.server.await.unwrap();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = client(&origin);
        let endpoint = format!("{origin}/v1/rerank");
        let cancel = Cancellation::default();
        let policy = NativeRerankLimits::new(1, 1, 3, request_bytes, response_bytes).unwrap();
        for (q, docs) in [("éx", vec!["x"]), ("é", vec!["x", "y"])] {
            assert_eq!(
                error(
                    adapter(api, &client, &endpoint, policy)
                        .score(q, &docs, &key(), context(&cancel))
                        .await
                ),
                NativeRerankError::Limit
            );
        }
        let low = NativeRerankLimits::new(1, 1, 3, request_bytes - 1, response_bytes).unwrap();
        assert_eq!(
            error(
                adapter(api, &client, &endpoint, low)
                    .score("é", &["x"], &key(), context(&cancel))
                    .await
            ),
            NativeRerankError::Limit
        );
        // The HTTP client's own caps still apply under a looser rerank policy.
        let narrow = client_caps(
            &origin,
            request(api, "q", json!(["x"])).to_string().len() - 1,
            400000,
        );
        assert_eq!(
            error(
                adapter(api, &narrow, &endpoint, limits())
                    .score("q", &["x"], &key(), context(&cancel))
                    .await
            ),
            NativeRerankError::Network(NetworkError::Limit)
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(25), listener.accept())
                .await
                .is_err()
        );
        let fixture = fixture(vec![reply(rows(api, 1))]).await;
        let narrow = client_caps(&fixture.origin, 200000, response_bytes - 1);
        let endpoint = format!("{}/v1/rerank", fixture.origin);
        assert_eq!(
            error(
                adapter(api, &narrow, &endpoint, limits())
                    .score("q", &["x"], &key(), context(&cancel))
                    .await
            ),
            NativeRerankError::Network(NetworkError::Limit)
        );
        assert_eq!(fixture.server.await.unwrap().len(), 1);
    }
}
#[tokio::test]
async fn signed_zero_negative_scores_and_caller_ranking_preserve_f64() {
    for api in APIS {
        let mut body = wrap(
            api,
            json!([
                {"index":3,"relevance_score":0.5000000000001},
                {"index":0,"relevance_score":-0.0},
                {"index":4,"relevance_score":0.5},
                {"index":2,"relevance_score":-1.25},
                {"index":1,"relevance_score":0.0}
            ]),
        );
        body["extra"] = json!({"nested":[{"ignored":true}]});
        let fixture = fixture(vec![reply(body)]).await;
        let client = client(&fixture.origin);
        let endpoint = format!("{}/v1/rerank", fixture.origin);
        let cancel = Cancellation::default();
        let scores = adapter(api, &client, &endpoint, limits())
            .score(
                "query",
                &["a", "b", "c", "d", "e"],
                &key(),
                context(&cancel),
            )
            .await
            .unwrap();
        assert_eq!(scores, [-0.0, 0.0, -1.25, 0.5000000000001, 0.5]);
        assert!(scores[0].is_sign_negative());
        assert!(!scores[1].is_sign_negative());
        assert_eq!(
            rank_order(
                &[20, 10, 0, 7, 6],
                &scores,
                RankingLimits::new(5, 1, 1).unwrap(),
                context(&cancel)
            )
            .unwrap(),
            [3, 4, 1, 0, 2]
        );
        assert_eq!(fixture.server.await.unwrap().len(), 1);
    }
}
