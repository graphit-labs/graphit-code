use super::*;
use graphit_auth::profile::{
    AiService, AuthDocument, BrokerService, ProfileLimits, ProviderConfig, S3Location, S3Source,
};
use graphit_core::{brand::Brand, config::ConfigDocument, file_lock::Cancellation};
use serde_json::{Value, json};

/// The installation's one provider: a Broker, or (when `broker` is false) the local one.
fn provider(broker: bool) -> AuthDocument {
    let mut document = AuthDocument::new(ProfileLimits {
        bytes: 65536,
        nodes: 4096,
        scalar_bytes: 4096,
        collection_entries: 64,
        providers: 16,
        profiles: 16,
    })
    .unwrap();
    document.activate_local(1).unwrap();
    if broker {
        document
            .add_provider(
                "company".into(),
                ProviderConfig {
                    kind: ProviderKind::Broker(BrokerService {
                        endpoint: "https://broker.example".into(),
                        mcp_resource: None,
                        allow_anonymous: false,
                    }),
                    embedding: AiService::Disabled,
                    rerank: AiService::Disabled,
                    s3: S3Location {
                        bucket: None,
                        region: None,
                        endpoint: None,
                        prefix: None,
                        source: S3Source::BrokerScope,
                    },
                },
                1,
            )
            .unwrap();
    }
    document
}
fn capture_with(
    layers: Vec<(ConfigSource, Value)>,
    broker: bool,
) -> io::Result<Option<ForegroundTaskConfig>> {
    let brand = Brand::default();
    let documents = layers
        .into_iter()
        .map(|(source, value)| {
            ConfigDocument::new(
                &brand,
                source,
                [(ConfigKey::new("task.browser").unwrap(), value)],
            )
        })
        .collect::<io::Result<Vec<_>>>()?;
    let snapshot = ConfigSnapshot::new(&brand, documents)?;
    let hub = HubResourcePolicy::resolve(&snapshot).map_err(io::Error::other)?;
    let cancel = Cancellation::default();
    let original = hub
        .request_context(Instant::now(), &cancel)
        .map_err(io::Error::other)?;
    let document = provider(broker);
    ForegroundTaskConfig::capture(
        &snapshot,
        document.broker(),
        &hub,
        NativeBinding::Codex,
        original.snapshot(),
    )
}
fn capture(layers: Vec<(ConfigSource, Value)>) -> io::Result<Option<ForegroundTaskConfig>> {
    capture_with(layers, true)
}
fn valid() -> Value {
    json!({"public_origin":"https://graphit.example"})
}

#[test]
fn web_sign_in_is_the_brokers_and_task_browser_only_tunes_it() {
    // Without a Broker there is no web sign-in, whatever task.browser says.
    assert!(capture_with(vec![], false).unwrap().is_none());
    assert!(
        capture_with(vec![(ConfigSource::Global, valid())], false)
            .unwrap()
            .is_none()
    );
    // With the Broker, its name and project-access route are the web sign-in's, with or
    // without task.browser; the defaults allow loopback HTTP.
    let defaults = capture(vec![]).unwrap().unwrap();
    assert_eq!(defaults.browser_providers(), ["company"]);
    assert_eq!(
        defaults.config.project_endpoint,
        "https://broker.example/v1/project/access/authorize"
    );
    assert!(defaults.config.allow_loopback_http);
    let configured = capture(vec![(ConfigSource::Global, valid())])
        .unwrap()
        .unwrap();
    assert_eq!(configured.browser_providers(), ["company"]);
    assert_eq!(
        configured.config.project_endpoint,
        "https://broker.example/v1/project/access/authorize"
    );
    assert!(!configured.config.allow_loopback_http);
    // The provider list and endpoint are no longer settings.
    for key in ["providers", "project_endpoint"] {
        let mut config = valid();
        config[key] = json!(["company"]);
        assert!(capture(vec![(ConfigSource::Global, config)]).is_err());
    }
}

#[test]
fn global_opt_in_ignores_project_and_preserves_sdk_bounds() {
    let mut global = valid();
    global["public_origin"] = json!("https://graphit.example");
    let mut project = valid();
    project["public_origin"] = json!("https://untrusted-project.example");
    let captured = capture(vec![
        (ConfigSource::Global, global),
        (ConfigSource::Project, project),
    ])
    .unwrap()
    .unwrap();
    assert_eq!(
        captured.config.public_origin.as_deref(),
        Some("https://graphit.example")
    );
    assert_eq!(captured.browser.login_timeout, Duration::from_secs(300));
    assert_eq!(captured.browser.session_lifetime, Duration::from_secs(3600));
    assert_eq!(captured.browser.refresh_margin, Duration::from_secs(60));
    assert!(!captured.browser.allow_loopback_http);
    assert_eq!(captured.task.read.batch_rows.get(), 8192);
    let mut zero = valid();
    zero["refresh_margin_ms"] = json!(0);
    assert!(
        capture(vec![(ConfigSource::Command, zero)])
            .unwrap()
            .unwrap()
            .browser
            .refresh_margin
            .is_zero()
    );
}
#[test]
fn invalid_objects_are_causal_and_never_become_disabled() {
    for value in [json!(null), json!("false")] {
        let error = match capture(vec![(ConfigSource::Global, value)]) {
            Err(e) => e,
            Ok(_) => panic!("invalid browser configuration accepted"),
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
    for (key, value) in [
        ("login_timeout_ms", json!(0)),
        ("session_lifetime_ms", json!(0)),
        ("refresh_margin_ms", json!(-1)),
        ("allow_loopback_http", json!("true")),
        ("public_origin", json!(false)),
        ("unknown", json!(true)),
    ] {
        let mut config = valid();
        config[key] = value;
        assert!(capture(vec![(ConfigSource::Global, config)]).is_err());
    }
}
#[test]
fn environment_json_and_command_precedence_use_core_capture() {
    let brand = Brand::default();
    let key = ConfigKey::new("task.browser").unwrap();
    let env = ConfigSnapshot::capture_environment(
        &brand,
        std::slice::from_ref(&key),
        [(
            key.environment_variable(&brand).into(),
            valid().to_string().into(),
        )],
    )
    .unwrap();
    let snapshot = ConfigSnapshot::new(&brand, [env]).unwrap();
    assert_eq!(
        snapshot
            .get::<BrowserConfig>(&key)
            .unwrap()
            .unwrap()
            .public_origin
            .as_deref(),
        Some("https://graphit.example")
    );
    let mut command = valid();
    command["refresh_margin_ms"] = json!(0);
    let captured = capture(vec![
        (ConfigSource::Global, json!({"refresh_margin_ms": 5})),
        (ConfigSource::Command, command),
    ])
    .unwrap()
    .unwrap();
    assert_eq!(captured.browser.refresh_margin, Duration::ZERO);
}
#[test]
fn cancelled_original_does_not_capture_policy() {
    let brand = Brand::default();
    let config = ConfigSnapshot::new(&brand, []).unwrap();
    let hub = HubResourcePolicy::resolve(&config).unwrap();
    let cancellation = Cancellation::default();
    let original = hub.request_context(Instant::now(), &cancellation).unwrap();
    cancellation.cancel();
    let document = provider(true);
    let result = ForegroundTaskConfig::capture(
        &config,
        document.broker(),
        &hub,
        NativeBinding::Codex,
        original.snapshot(),
    );
    assert!(result.is_err());
}
