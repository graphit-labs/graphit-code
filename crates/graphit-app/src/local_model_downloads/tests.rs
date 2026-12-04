//! The automatic download against a fake loopback model source: the real download, checksum,
//! publication and selection, never the upstream models.
use super::*;
use crate::model_provision::test_source;
use graphit_auth::{
    AuthPolicy, Permission,
    profile::{BrokerService, LocalDevice, LocalExecution, ProviderConfig, S3Location, S3Source},
};
use graphit_core::{brand::Brand, config::ConfigDocument};
use graphit_daemon::auth_startup::{DaemonAuth, StartupPolicy};
use graphit_hub::policy::HubResourcePolicy;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::atomic::AtomicUsize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// What the fake source answers to the next request.
pub(crate) enum Reply {
    /// The model's bytes.
    Model,
    /// An HTTP error status.
    Status(u16),
    /// The model's length with other bytes: the checksum must refuse it.
    Corrupt,
    /// The headers and half the body, then nothing until the client goes away.
    Stall,
    /// Accepts the request and never answers, until the client goes away.
    Silent,
}

/// A loopback model source serving fake payloads for both pinned models.
pub(crate) struct FakeSource {
    pub requests: Arc<AtomicUsize>,
    pub replies: Arc<Mutex<VecDeque<Reply>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for FakeSource {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) fn payload(model: PinnedModel) -> Vec<u8> {
    let seed = model.id().as_bytes();
    (0..96 * 1024)
        .map(|i| seed[i % seed.len()] ^ (i / 7) as u8)
        .collect()
}

impl FakeSource {
    /// Serves both models for `installation` and registers them as its model source.
    pub(crate) async fn start(installation: &InstallationPaths) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        for model in [PinnedModel::EmbeddingGemma2, PinnedModel::BgeRerankerV2M3] {
            let body = payload(model);
            test_source::register(
                &installation.models_directory(),
                model,
                format!("{origin}/{}", model.id()),
                body.len() as u64,
                Sha256::digest(&body).into(),
            );
        }
        let requests = Arc::new(AtomicUsize::new(0));
        let replies = Arc::new(Mutex::new(VecDeque::new()));
        let task = {
            let (requests, replies) = (Arc::clone(&requests), Arc::clone(&replies));
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let reply = replies.lock().unwrap().pop_front().unwrap_or(Reply::Model);
                    requests.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut block = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            match stream.read(&mut block).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => request.extend_from_slice(&block[..read]),
                            }
                        }
                        let path = String::from_utf8_lossy(&request)
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or_default()
                            .to_owned();
                        let model = if path.ends_with(PinnedModel::BgeRerankerV2M3.id()) {
                            PinnedModel::BgeRerankerV2M3
                        } else {
                            PinnedModel::EmbeddingGemma2
                        };
                        if matches!(reply, Reply::Silent) {
                            let _ = stream.read(&mut block).await;
                            return;
                        }
                        let mut body = payload(model);
                        let head = |status: &str, length: usize| {
                            format!(
                                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                            )
                        };
                        let _ = match reply {
                            Reply::Model => {
                                let _ = stream
                                    .write_all(head("200 OK", body.len()).as_bytes())
                                    .await;
                                stream.write_all(&body).await
                            }
                            Reply::Corrupt => {
                                body.reverse();
                                let _ = stream
                                    .write_all(head("200 OK", body.len()).as_bytes())
                                    .await;
                                stream.write_all(&body).await
                            }
                            Reply::Status(code) => {
                                stream
                                    .write_all(head(&format!("{code} Unavailable"), 0).as_bytes())
                                    .await
                            }
                            Reply::Stall => {
                                let _ = stream
                                    .write_all(head("200 OK", body.len()).as_bytes())
                                    .await;
                                let _ = stream.write_all(&body[..body.len() / 2]).await;
                                let _ = stream.flush().await;
                                // Until the client cancels and closes the connection.
                                let _ = stream.read(&mut block).await;
                                Ok(())
                            }
                            Reply::Silent => Ok(()),
                        };
                    });
                }
            })
        };
        Ok(Self {
            requests,
            replies,
            task,
        })
    }
    pub(crate) fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    installation: InstallationPaths,
    auth: Arc<DaemonAuth>,
    status: Arc<crate::index_control::IndexControl>,
    model_changes: Arc<tokio::sync::Notify>,
}

fn fixture() -> Result<Fixture> {
    let directory = tempfile::tempdir()?;
    let brand = Brand::default();
    let installation = InstallationPaths::resolve(
        brand.clone(),
        directory.path(),
        None,
        Some(&directory.path().join("installation")),
    )?;
    let config = ConfigSnapshot::new(&brand, [HubResourcePolicy::distribution_defaults(&brand)?])?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = Cancellation::default();
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let auth = DaemonAuth::start(
        &installation,
        StartupPolicy {
            profiles: ProfileLimits::default(),
            authority: AuthPolicy {
                runtime: vec![Permission::ManageAuthProfiles],
                ..AuthPolicy::default()
            },
        },
        &original,
    )?;
    Ok(Fixture {
        _directory: directory,
        installation,
        auth: Arc::new(auth),
        status: Arc::new(crate::index_control::IndexControl::default()),
        model_changes: Arc::new(tokio::sync::Notify::new()),
    })
}

impl Fixture {
    fn downloader(&self, enabled: bool) -> Downloader {
        Downloader {
            installation: self.installation.clone(),
            auth: Arc::clone(&self.auth),
            status: Arc::clone(&self.status),
            model_changes: Arc::clone(&self.model_changes),
            enabled,
            backoff: Backoff {
                first: Duration::from_millis(300),
                max: Duration::from_millis(600),
            },
        }
    }
    fn mutate(
        &self,
        change: impl FnOnce(
            &mut AuthDocument,
        ) -> std::result::Result<(), graphit_auth::profile::ProfileError>,
    ) -> Result {
        self.auth.issuer().store().mutate(change)?;
        Ok(())
    }
    /// The daemon's own activation: no provider becomes the default local one, active.
    fn activate_local(&self) -> Result {
        self.mutate(|doc| doc.activate_local(1).map(drop))
    }
    fn broker(&self) -> Result {
        self.mutate(|doc| {
            doc.add_provider(
                "company".into(),
                ProviderConfig {
                    kind: ProviderKind::Broker(BrokerService {
                        endpoint: "https://broker.example.com".into(),
                        mcp_resource: None,
                        allow_anonymous: false,
                    }),
                    embedding: AiService::Broker,
                    rerank: AiService::Broker,
                    s3: S3Location {
                        bucket: None,
                        region: None,
                        endpoint: None,
                        prefix: None,
                        source: S3Source::BrokerScope,
                    },
                },
                2,
            )
        })
    }
    fn report(&self) -> Option<Value> {
        self.status.local_models.report()
    }
    async fn until(
        &self,
        what: &str,
        done: impl Fn(Option<&Value>) -> bool,
    ) -> Result<Option<Value>> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let report = self.report();
            if done(report.as_ref()) {
                return Ok(report);
            }
            if Instant::now() > deadline {
                return Err(format!("timed out waiting for {what}: {report:?}").into());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    fn selection(&self) -> Result<Option<Value>> {
        Ok(ConfigStore::global(&self.installation)?
            .load()?
            .get(&ConfigKey::new("daemon.models")?)?)
    }
    fn models_directory_entries(&self) -> Vec<String> {
        std::fs::read_dir(self.installation.models_directory())
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn state(report: Option<&Value>) -> Option<&str> {
    report.and_then(|report| report["state"].as_str())
}

fn bundle(installation: &InstallationPaths, model: PinnedModel) -> std::path::PathBuf {
    installation
        .models_directory()
        .join(format!("{}-{}", model.id(), model.revision()))
}

fn assert_installed(installation: &InstallationPaths, model: PinnedModel) {
    let file = bundle(installation, model).join(model.file());
    assert_eq!(std::fs::read(&file).unwrap(), payload(model), "{file:?}");
}

struct Running {
    stop: CancellationToken,
    job: tokio::task::JoinHandle<()>,
}
impl Running {
    fn start(downloader: Downloader) -> Self {
        let stop = CancellationToken::new();
        let job = tokio::spawn(downloader.run(stop.clone()));
        Self { stop, job }
    }
    async fn stop(self) -> Result {
        self.stop.cancel();
        tokio::time::timeout(Duration::from_secs(10), self.job).await??;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activating_local_downloads_verifies_and_selects_both_models_once() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    let running = Running::start(f.downloader(true));
    // Nothing is active yet: nothing to download.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(source.requests(), 0);
    assert!(f.report().is_none());
    f.activate_local()?;
    let ready = f
        .until("ready", |report| state(report) == Some("ready"))
        .await?
        .unwrap();
    assert_eq!(source.requests(), 2);
    assert_eq!(ready["received_bytes"], ready["total_bytes"]);
    let models = ready["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["model"], PinnedModel::EmbeddingGemma2.id());
    assert_eq!(models[1]["model"], PinnedModel::BgeRerankerV2M3.id());
    assert!(models.iter().all(|model| model["state"] == "present"));
    for model in [PinnedModel::EmbeddingGemma2, PinnedModel::BgeRerankerV2M3] {
        assert_installed(&f.installation, model);
    }
    let selection = f.selection()?.unwrap();
    let slots = selection["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 2);
    assert_eq!(
        slots[0]["selection"]["id"],
        PinnedModel::EmbeddingGemma2.id()
    );
    assert_eq!(
        slots[1]["selection"]["id"],
        PinnedModel::BgeRerankerV2M3.id()
    );
    // The daemon was told to start the model server and re-embed.
    tokio::time::timeout(Duration::from_secs(5), f.model_changes.notified()).await?;
    running.stop().await?;
    // A daemon starting again with the models present downloads nothing.
    let again = Running::start(f.downloader(true));
    f.until("ready again", |report| state(report) == Some("ready"))
        .await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(source.requests(), 2);
    again.stop().await?;
    assert!(
        f.models_directory_entries()
            .iter()
            .all(|name| !name.starts_with(".model-stage-"))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broker_replacing_local_cancels_the_download_and_removes_partial_files() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    source.replies.lock().unwrap().push_back(Reply::Stall);
    f.activate_local()?;
    let running = Running::start(f.downloader(true));
    let partial = f
        .until("a partial download", |report| {
            report.is_some_and(|report| {
                report["models"][0]["state"] == "downloading"
                    && report["received_bytes"].as_u64() > Some(0)
            })
        })
        .await?
        .unwrap();
    assert_eq!(partial["state"], "downloading");
    assert!(
        f.models_directory_entries()
            .iter()
            .any(|name| name.starts_with(".model-stage-")),
        "the partial download is staged"
    );
    f.broker()?;
    f.until("no local download", |report| report.is_none())
        .await?;
    // The staged bytes are gone and nothing was installed or selected.
    assert!(
        f.models_directory_entries().is_empty(),
        "{:?}",
        f.models_directory_entries()
    );
    assert!(f.selection()?.is_none());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(source.requests(), 1);
    running.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_does_not_wait_for_a_source_that_never_answers() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    source.replies.lock().unwrap().push_back(Reply::Silent);
    f.activate_local()?;
    let running = Running::start(f.downloader(true));
    f.until("a request waiting for its answer", |report| {
        report.is_some_and(|report| report["models"][0]["state"] == "downloading")
            && source.requests() == 1
    })
    .await?;
    assert!(
        f.models_directory_entries()
            .iter()
            .any(|name| name.starts_with(".model-stage-")),
        "the download is staged"
    );
    let stopping = Instant::now();
    running.stop().await?;
    // The request was aborted, not waited out: well within the join bound, with the
    // cancelled download's staged files removed.
    assert!(stopping.elapsed() < STOP_JOIN, "{:?}", stopping.elapsed());
    assert!(
        f.models_directory_entries().is_empty(),
        "{:?}",
        f.models_directory_entries()
    );
    assert!(f.selection()?.is_none());
    Ok(())
}

#[test]
fn an_attempt_ends_without_waiting_for_a_blocked_name_lookup() {
    // A cancelled connect leaves its `getaddrinfo` blocked; the attempt must not wait for it.
    let started = Instant::now();
    let result = on_own_runtime(|runtime| {
        runtime.block_on(async {
            let lookup =
                tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(30)));
            assert!(
                tokio::time::timeout(Duration::from_millis(20), lookup)
                    .await
                    .is_err()
            );
        });
        Ok(())
    });
    assert!(result.is_ok());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_broker_brings_local_back_and_downloads() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    f.broker()?;
    let running = Running::start(f.downloader(true));
    // Under a Broker nothing local is used, started or downloaded.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.requests(), 0);
    assert!(f.report().is_none());
    assert!(f.models_directory_entries().is_empty());
    f.mutate(|doc| doc.remove_provider("company", 3))?;
    f.until("ready", |report| state(report) == Some("ready"))
        .await?;
    assert_eq!(source.requests(), 2);
    running.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_provider_downloads_only_what_it_runs_locally() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    f.mutate(|doc| {
        doc.add_provider(
            "bound".into(),
            ProviderConfig {
                kind: ProviderKind::Local {
                    allow_aws_credential_chain: false,
                    broker: None,
                },
                embedding: AiService::Disabled,
                rerank: AiService::Disabled,
                s3: S3Location {
                    bucket: None,
                    region: None,
                    endpoint: None,
                    prefix: None,
                    source: S3Source::LocalCredentials,
                },
            },
            2,
        )
    })?;
    let running = Running::start(f.downloader(true));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.requests(), 0);
    assert!(f.report().is_none());
    // Turning on local rerank alone downloads only the reranker.
    f.mutate(|doc| {
        let mut config = doc.providers()[0].config().clone();
        config.rerank = AiService::Local(LocalExecution {
            device: LocalDevice::Cpu,
            device_id: 0,
        });
        doc.update_provider("bound", config, 3)
    })?;
    let ready = f
        .until("ready", |report| state(report) == Some("ready"))
        .await?
        .unwrap();
    assert_eq!(ready["models"].as_array().unwrap().len(), 1);
    assert_eq!(
        ready["models"][0]["model"],
        PinnedModel::BgeRerankerV2M3.id()
    );
    assert_eq!(source.requests(), 1);
    assert!(!bundle(&f.installation, PinnedModel::EmbeddingGemma2).exists());
    running.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failures_are_reported_and_retried_with_backoff() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    source
        .replies
        .lock()
        .unwrap()
        .extend([Reply::Status(503), Reply::Corrupt]);
    f.activate_local()?;
    let running = Running::start(f.downloader(true));
    let network = f
        .until("a network failure", |report| {
            report.is_some_and(|report| report["error"]["code"] == "network")
        })
        .await?
        .unwrap();
    assert_eq!(network["state"], "failed");
    assert_eq!(network["attempts"], 1);
    assert!(network["retry_in_seconds"].is_u64());
    assert_eq!(network["models"][0]["state"], "failed");
    let checksum = f
        .until("a checksum failure", |report| {
            report.is_some_and(|report| report["error"]["code"] == "checksum_mismatch")
        })
        .await?
        .unwrap();
    assert_eq!(checksum["attempts"], 2);
    // The corrupt bytes never reached the models directory.
    assert!(!bundle(&f.installation, PinnedModel::EmbeddingGemma2).exists());
    f.until("ready", |report| state(report) == Some("ready"))
        .await?;
    assert_eq!(source.requests(), 4);
    for model in [PinnedModel::EmbeddingGemma2, PinnedModel::BgeRerankerV2M3] {
        assert_installed(&f.installation, model);
    }
    running.stop().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turned_off_it_reports_the_missing_models_and_downloads_nothing() -> Result {
    let f = fixture()?;
    let source = FakeSource::start(&f.installation).await?;
    f.activate_local()?;
    let running = Running::start(f.downloader(false));
    let disabled = f
        .until("disabled", |report| state(report) == Some("disabled"))
        .await?
        .unwrap();
    assert!(disabled["hint"].as_str().unwrap().contains(AUTO_DOWNLOAD));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(source.requests(), 0);
    running.stop().await?;
    Ok(())
}

#[test]
fn an_explicit_empty_selection_means_no_local_models() -> Result {
    let f = fixture()?;
    let wanted = [PinnedModel::EmbeddingGemma2, PinnedModel::BgeRerankerV2M3];
    assert_eq!(missing(&f.installation, &wanted)?, wanted);
    ConfigStore::global(&f.installation)?.set(
        ConfigKey::new("daemon.models")?,
        json!({"slots":[]}),
        Duration::from_secs(5),
        &Cancellation::default(),
    )?;
    assert!(missing(&f.installation, &wanted)?.is_empty());
    Ok(())
}

#[test]
fn configuration_turns_it_on_and_off() -> Result {
    let brand = Brand::default();
    let with = |value: Option<bool>| -> Result<bool> {
        let entries = value
            .map(|value| (ConfigKey::new(AUTO_DOWNLOAD).unwrap(), json!(value)))
            .into_iter();
        let config = ConfigSnapshot::new(
            &brand,
            [ConfigDocument::new(
                &brand,
                graphit_core::config::ConfigSource::Command,
                entries,
            )?],
        )?;
        Ok(enabled(&config)?)
    };
    assert!(with(Some(true))?);
    assert!(!with(Some(false))?);
    // Development builds and their tests never download by default.
    assert_eq!(with(None)?, !cfg!(debug_assertions));
    Ok(())
}

#[test]
fn backoff_doubles_up_to_its_ceiling() {
    let backoff = Backoff::PRODUCT;
    assert_eq!(backoff.delay(1), Duration::from_secs(30));
    assert_eq!(backoff.delay(2), Duration::from_secs(60));
    assert_eq!(backoff.delay(3), Duration::from_secs(120));
    assert_eq!(backoff.delay(40), Duration::from_secs(30 * 60));
}

#[test]
fn notice_names_the_models_and_how_to_watch() {
    assert!(notice(&[]).is_none());
    let line = notice(&[PinnedModel::EmbeddingGemma2]).unwrap();
    assert!(line.contains("embeddinggemma2"), "{line}");
    assert!(line.contains("graphit models"), "{line}");
}
