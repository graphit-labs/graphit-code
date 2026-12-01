//! Real Linux startup composition; Broker failures are exercised before any remote publication.
#![cfg(target_os = "linux")]
use crate::finite_cli::FiniteOutput;
use graphit_app::foreground_source::{ForegroundFailure, ForegroundSource};
use graphit_auth::{
    profile::{
        AiService, BrokerService, LocalCredentials, OidcTokens, ProfileCredentials, ProfileData,
        ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::AuthStore,
};
use graphit_core::{
    brand::Brand,
    config::{ConfigDocument, ConfigKey, ConfigSnapshot, ConfigSource},
    file_lock::Cancellation,
    installation_identity::{InstallationId, InstallationIdentityStore},
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_inventory::GlobalProjectInventory,
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_daemon::{
    maintained_inventory::MaintainedProjectVersions, project_bootstrap::ProjectBootstrapInput,
};
use graphit_http::client::NetworkError;
use graphit_hub::{
    NativeBinding,
    policy::{HubResourcePolicy, RequestContext, ResourceSetting},
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    net::TcpListener,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn config(paths: &InstallationPaths, values: &[(&str, Value)]) -> ConfigSnapshot {
    ConfigSnapshot::new(
        paths.brand(),
        [ConfigDocument::new(
            paths.brand(),
            ConfigSource::Command,
            values
                .iter()
                .map(|(key, value)| (ConfigKey::new(key).unwrap(), value.clone())),
        )
        .unwrap()],
    )
    .unwrap()
}
struct Fixture {
    _directory: tempfile::TempDir,
    paths: InstallationPaths,
    project: ProjectPaths,
    config: ConfigSnapshot,
    policy: HubResourcePolicy,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        let root = directory.path().join("project");
        fs::create_dir(&root).unwrap();
        let project = ProjectPaths::at(&root, &paths).unwrap();
        let cancellation = Cancellation::default();
        ProjectIdentityStore::at(&project)
            .writer(Duration::from_secs(5), &cancellation)
            .unwrap()
            .ensure(&ProjectMetadata::new("fixture-project").unwrap())
            .unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ],
            vec!["branch", "feature"],
        ] {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut command = Command::new(which::which_in("git", Some(&path), &root).unwrap());
            command
                .env_clear()
                .env("PATH", &path)
                .env("HOME", directory.path());
            let result = command
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "tag.gpgsign=false",
                    "-c",
                    "gc.auto=0",
                ])
                .args(args)
                .current_dir(&root);
            let result =
                std::thread::scope(|scope| scope.spawn(|| result.finite_output()).join().unwrap())
                    .unwrap();
            assert!(result.status.success(), "temporary Git setup failed");
        }
        let config = config(&paths, &[("broker.allow_loopback_http", json!(true))]);
        let policy = HubResourcePolicy::resolve(&config).unwrap();
        Self {
            _directory: directory,
            paths,
            project,
            config,
            policy,
        }
    }
    fn request<'a>(&self, cancel: &'a Cancellation) -> RequestContext<'a> {
        RequestContext::new(
            self.policy.content(),
            cancel,
            Instant::now() + Duration::from_secs(600),
        )
        .unwrap()
    }
    fn number(&self, setting: ResourceSetting) -> usize {
        usize::try_from(self.policy.limit(setting).value).unwrap()
    }
    fn id(&self, original: &RequestContext<'_>) -> InstallationId {
        InstallationIdentityStore::new(&self.paths)
            .unwrap()
            .ensure(
                original
                    .remaining()
                    .unwrap()
                    .expect("finite fixture deadline"),
                original.cancellation(),
            )
            .unwrap()
            .unit_id()
            .clone()
    }
    fn store(&self, original: &RequestContext<'_>) -> AuthStore {
        self.id(original);
        let bytes = self.number(ResourceSetting::ContentInputBytes);
        let scalar = self.number(ResourceSetting::ContentScalarBytes);
        let entries = self.number(ResourceSetting::ContentCollectionEntries);
        let _ = original;
        AuthStore::new(
            self.paths.root().to_owned(),
            ProfileLimits {
                bytes,
                nodes: self.number(ResourceSetting::ContentNodes),
                scalar_bytes: scalar,
                collection_entries: entries,
                providers: entries,
                profiles: entries,
            },
        )
        .unwrap()
    }
    fn profile(
        &self,
        kind: ProviderKind,
        credentials: ProfileCredentials,
        username: &str,
        original: &RequestContext<'_>,
    ) {
        let s3_source = if matches!(&kind, ProviderKind::Broker(_)) {
            S3Source::BrokerScope
        } else {
            S3Source::LocalCredentials
        };
        let store = self.store(original);
        store
            .mutate(|doc| {
                doc.add_provider(
                    "inventory".into(),
                    ProviderConfig {
                        kind,
                        embedding: AiService::Disabled,
                        rerank: AiService::Disabled,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: s3_source,
                        },
                    },
                    1,
                )?;
                doc.replace_profile_data(
                    ProfileData {
                        name: "fixture".into(),
                        provider: "inventory".into(),
                        username: username.into(),
                        organization: None,
                        teams: vec![],
                        credentials,
                    },
                    1,
                )?;
                doc.activate("fixture")?;
                Ok(())
            })
            .unwrap();
    }
    async fn start(
        &self,
        version: &str,
        original: &RequestContext<'_>,
    ) -> Result<ForegroundSource, ForegroundFailure> {
        ForegroundSource::start_and_publish(
            &self.paths,
            &[ProjectBootstrapInput {
                project: &self.project,
                explicit_version: version,
                pin: None,
                detached_base: "",
            }],
            0,
            &self.config,
            NativeBinding::Codex,
            Vec::new(),
            original,
        )
        .await
    }
    fn core(&self, original: &RequestContext<'_>) -> Vec<MaintainedProjectVersions> {
        GlobalProjectInventory::at(&self.paths, self.number(ResourceSetting::ContentInputBytes))
            .unwrap()
            .load(original.snapshot())
            .unwrap()
            .projects()
            .map(|p| MaintainedProjectVersions {
                project_id: p.identity().id(),
                versions: p.versions().map(str::to_owned).collect(),
            })
            .collect()
    }
    fn cleaned(&self) {
        assert!(!self.paths.root().join("daemon/mcp.json").exists());
        assert!(!self.paths.root().join("daemon/mcp.key").exists());
    }
}
fn local(key: Option<&str>) -> ProfileCredentials {
    ProfileCredentials::Local(LocalCredentials {
        anonymous: false,
        mcp_key: Some(Secret::new(SecretString::from("temporary-local-mcp"))),
        broker_key: key.map(|value| Secret::new(SecretString::from(value))),
        embedding_api_key: None,
        rerank_api_key: None,
        s3: None,
    })
}
fn broker_kind(endpoint: &str) -> ProviderKind {
    ProviderKind::Local {
        allow_aws_credential_chain: false,
        broker: Some(BrokerService {
            endpoint: endpoint.into(),
            mcp_resource: None,
            allow_anonymous: false,
        }),
    }
}
#[tokio::test]
async fn exact_absence_no_active_and_local_without_broker_use_real_local_startup() {
    for mode in 0..3 {
        let f = Fixture::new();
        let cancel = Cancellation::default();
        let original = f.request(&cancel);
        if mode == 1 {
            let store = f.store(&original);
            store.mutate(|_| Ok(())).unwrap();
        } else if mode == 2 {
            f.profile(
                ProviderKind::Local {
                    allow_aws_credential_chain: false,
                    broker: None,
                },
                local(None),
                "fixture-user",
                &original,
            );
        }
        let owner = f.start("", &original).await.unwrap();
        assert!(owner.address().is_some());
        assert!(!f.core(&original).is_empty());
        owner.shutdown().await.unwrap();
        f.cleaned();
        f.start("", &original)
            .await
            .unwrap()
            .shutdown()
            .await
            .unwrap();
        f.cleaned();
    }
}

#[tokio::test]
async fn malformed_auth_and_untrusted_http_fail_before_remote_publication() {
    let f = Fixture::new();
    let cancel = Cancellation::default();
    let original = f.request(&cancel);
    f.id(&original);
    graphit_fs::create_private_file(&f.paths.root().join("auth.json"))
        .unwrap()
        .write_all(b"malformed")
        .unwrap();
    assert!(f.start("", &original).await.err().unwrap().owner.is_none());
    f.cleaned();
    fs::remove_file(f.paths.root().join("auth.json")).unwrap();
    let broker = TcpListener::bind("127.0.0.1:0").unwrap();
    broker.set_nonblocking(true).unwrap();
    f.profile(
        broker_kind(&format!("http://{}", broker.local_addr().unwrap())),
        local(Some("stored-key")),
        "fixture-user",
        &original,
    );
    let without_trust = config(&f.paths, &[]);
    let mut failure = ForegroundSource::start_and_publish(
        &f.paths,
        &[ProjectBootstrapInput {
            project: &f.project,
            explicit_version: "",
            pin: None,
            detached_base: "",
        }],
        0,
        &without_trust,
        NativeBinding::Codex,
        Vec::new(),
        &original,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        failure
            .error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<NetworkError>()),
        Some(&NetworkError::InvalidPolicy),
    );
    assert_eq!(
        broker.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    failure.owner.take().unwrap().shutdown().await.unwrap();
    f.cleaned();
}

/// A loopback Broker that rejects every request with an authenticated-challenge 401 and
/// records each request line and bearer, until `stop` is set.
fn rejecting_broker(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<Vec<(String, Option<String>)>> {
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        while !stop.load(Ordering::Acquire) {
            let mut stream = match listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("fixture Broker accept failed: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = io::BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let (mut length, mut bearer) = (0, None);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                if name.eq_ignore_ascii_case("content-length") {
                    length = value.trim().parse().unwrap();
                } else if name.eq_ignore_ascii_case("authorization") {
                    bearer = Some(value.trim().to_owned());
                }
            }
            io::copy(&mut (&mut reader).take(length), &mut io::sink()).unwrap();
            let body = br#"{"error":{"code":"unauthenticated"}}"#;
            write!(
                stream,
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
            seen.push((request.trim_end().to_owned(), bearer));
        }
        seen
    })
}

#[tokio::test]
async fn rejected_native_publication_keeps_serving_reports_status_and_retains_cleanup_owner() {
    let f = Fixture::new();
    let cancel = Cancellation::default();
    let original = f.request(&cancel);
    let broker = TcpListener::bind("127.0.0.1:0").unwrap();
    broker.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", broker.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let server = rejecting_broker(broker, Arc::clone(&stop));
    let kind = ProviderKind::Broker(BrokerService {
        endpoint: endpoint.clone(),
        mcp_resource: None,
        allow_anonymous: false,
    });
    let credentials = ProfileCredentials::Broker {
        issuer: endpoint,
        subject: "stored-subject".into(),
        tokens: OidcTokens {
            access_token: Secret::new(SecretString::from("stored-native-access")),
            refresh_token: None,
            id_token: Secret::new(SecretString::from("stored-native-id")),
            expires_at: i64::try_from(
                (SystemTime::now() + Duration::from_secs(600))
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_micros(),
            )
            .unwrap(),
        },
        s3_disabled: true,
    };
    // auth.json is trusted as written at login; the Broker, not the daemon, judges the token.
    f.profile(kind, credentials, "fixture-user", &original);
    // A rejected publish does not stop the daemon: it serves, reports the problem in Status
    // and still owns cleanup, on every start.
    for _ in 0..2 {
        let source = match f.start("", &original).await {
            Ok(source) => source,
            Err(failure) => panic!("startup must keep serving: {}", failure.error),
        };
        assert!(!f.core(&original).is_empty());
        let address = graphit_app::source_entry::address(&f.paths, &original)
            .await
            .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let status = graphit_app::daemon_control::request(
            &f.paths,
            address,
            &client,
            &original,
            graphit_app::daemon_control::Operation::Status,
            None,
        )
        .await
        .unwrap();
        assert!(
            status
                .problems
                .iter()
                .any(|problem| problem.starts_with("Broker inventory publish failed")),
            "{:?}",
            status.problems
        );
        if let Err(failure) = source.shutdown().await {
            panic!("shutdown failed: {}", failure.error);
        }
        f.cleaned();
    }
    stop.store(true, Ordering::Release);
    let publications: Vec<_> = server
        .join()
        .unwrap()
        .into_iter()
        .filter(|(request, _)| request.starts_with("PUT ") && request.contains("/inventory "))
        .collect();
    assert_eq!(publications.len(), 2, "{publications:?}");
    for (_, bearer) in publications {
        assert_eq!(bearer.as_deref(), Some("Bearer stored-native-access"));
    }
}

#[tokio::test]
async fn canceled_and_expired_originals_never_start_an_owner() {
    let f = Fixture::new();
    let cancel = Cancellation::default();
    let original = f.request(&cancel);
    cancel.cancel();
    assert!(f.start("", &original).await.err().unwrap().owner.is_none());
    f.cleaned();
    let cancel = Cancellation::default();
    let deadline = Instant::now() + Duration::from_millis(5);
    let expired = RequestContext::new(f.policy.content(), &cancel, deadline).unwrap();
    tokio::time::sleep_until(tokio::time::Instant::from_std(
        deadline + Duration::from_millis(1),
    ))
    .await;
    assert!(f.start("", &expired).await.err().unwrap().owner.is_none());
    f.cleaned();
}
