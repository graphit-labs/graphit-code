use super::*;
use clap::Parser;
use graphit_auth::{AuthPolicy, Permission, profile::ProfileLimits};
use graphit_core::{brand::Brand, file_lock::Cancellation, project_paths::InstallationPaths};
use graphit_daemon::auth_startup::{DaemonAuth, StartupPolicy};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use std::time::{Duration, Instant};

#[derive(Parser)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}
pub(super) fn command(arguments: &[&str]) -> Command {
    Arguments::try_parse_from(std::iter::once("graphit").chain(arguments.iter().copied()))
        .unwrap()
        .command
}
pub(super) fn request(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
fn policy(admin: bool) -> StartupPolicy {
    StartupPolicy {
        profiles: ProfileLimits {
            bytes: 65536,
            nodes: 4096,
            scalar_bytes: 4096,
            collection_entries: 64,
            providers: 16,
            profiles: 16,
        },
        authority: AuthPolicy {
            runtime: if admin {
                vec![Permission::ManageAuthProfiles]
            } else {
                vec![]
            },
            ..AuthPolicy::default()
        },
    }
}
pub(super) struct Fixture {
    _directory: tempfile::TempDir,
    paths: InstallationPaths,
    pub(super) auth: DaemonAuth,
}
impl Fixture {
    pub(super) fn new(admin: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        let cancel = Cancellation::default();
        let original = request(&cancel, Instant::now() + Duration::from_secs(30));
        let auth = DaemonAuth::start(&paths, policy(admin), &original).unwrap();
        Self {
            _directory: directory,
            paths,
            auth,
        }
    }
    fn run(&self, arguments: &[&str], now: i64) -> Result<CommandResult, CommandError> {
        let cancel = Cancellation::default();
        let original = request(&cancel, Instant::now() + Duration::from_secs(30));
        let caller = self.auth.issuer().installation_principal();
        let manager = NativeProfileManager::new(self.auth.issuer(), &caller, &original)
            .map_err(|error| CommandError::Profile(error.into()))?;
        execute(command(arguments), &manager, now)
    }
    pub(super) fn read(&self, arguments: &[&str]) -> Value {
        match self.run(arguments, 20).unwrap() {
            CommandResult::Read(value) => value,
            CommandResult::Publication(_) => panic!("expected read"),
        }
    }
    /// A change that applied: a publication, or the answer of `provider add|remove`.
    pub(super) fn publish(&self, arguments: &[&str], now: i64) {
        match self.run(arguments, now).unwrap() {
            CommandResult::Publication(publication) => {
                assert_eq!(publication, AuthPublicationEffect::Applied);
            }
            CommandResult::Read(value) => assert_eq!(value["status"], "applied", "{value}"),
        }
    }
    /// The answer of `provider add|remove`.
    pub(super) fn change(&self, arguments: &[&str], now: i64) -> Value {
        match self.run(arguments, now).unwrap() {
            CommandResult::Read(value) => value,
            CommandResult::Publication(_) => panic!("expected an answer"),
        }
    }
    fn authenticate_local(&self, key: &str) -> Result<(), graphit_auth::AuthError> {
        self.auth.issuer().authenticate_local(key).map(|_| ())
    }
    pub(super) fn bytes(&self) -> Option<Vec<u8>> {
        std::fs::read(self.paths.global_path(&["auth.json"]).unwrap()).ok()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let cancel = Cancellation::default();
        let original = request(&cancel, Instant::now() + Duration::from_secs(30));
        self.auth.remove_runtime(original.snapshot()).unwrap();
    }
}

#[test]
fn local_login_replaces_the_one_sign_in_and_logout_keeps_credentials_private() {
    let f = Fixture::new(true);
    let added = f.change(&["provider", "add", "workstation", "--type", "local"], 1);
    assert_eq!(added["provider"], "workstation");
    assert_eq!(added["active"], "workstation");
    for (name, now) in [("alice", 2), ("bob", 3)] {
        let key = if name == "alice" {
            "secret-cli-canary"
        } else {
            "other-secret-canary"
        };
        f.publish(
            &[
                "login",
                "--provider",
                "workstation",
                "--profile",
                name,
                "--username",
                name,
                "--mcp-key",
                key,
                "--organization",
                "acme",
                "--team",
                "platform",
            ],
            now,
        );
    }
    // One sign-in at a time: bob's replaced alice's.
    let account = f.read(&["account", "show"]);
    assert_eq!(account["profile"]["name"], "bob");
    assert_eq!(account["profile"]["active"], true);
    assert!(!account.to_string().contains("secret-cli-canary"));
    assert!(!account.to_string().contains("mcp_key"));
    assert!(f.authenticate_local("secret-cli-canary").is_err());
    assert!(f.authenticate_local("other-secret-canary").is_ok());
    // Signing out of the local provider leaves it active with a fresh sign-in, keys gone.
    f.publish(&["logout"], 5);
    let account = f.read(&["account", "show"]);
    assert_eq!(account["profile"]["name"], "workstation");
    assert_eq!(account["profile"]["active"], true);
    assert!(f.authenticate_local("other-secret-canary").is_err());
    for canary in [b"secret-cli-canary".as_slice(), b"other-secret-canary"] {
        assert!(
            !f.bytes()
                .unwrap()
                .windows(canary.len())
                .any(|v| v == canary)
        );
    }
}
#[test]
fn provider_creation_defaults_match_kind_and_each_provider_replaces_the_last() {
    let f = Fixture::new(true);
    let added = f.change(&["provider", "add", "local", "--type", "local"], 1);
    assert!(added["replaced"].is_null());
    assert_eq!(added["active"], "local");
    let local = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(local["name"], "local");
    assert_eq!(local["config"]["s3"]["source"], "login");
    assert_eq!(local["config"]["embedding"]["mode"], "local");
    assert_eq!(local["config"]["rerank"]["mode"], "local");
    f.publish(
        &[
            "login",
            "--provider",
            "local",
            "--profile",
            "workstation",
            "--username",
            "workstation",
            "--mcp-key",
            "provider-default-canary",
        ],
        2,
    );
    assert!(f.authenticate_local("provider-default-canary").is_ok());
    // A Broker replaces the local provider and its sign-in; nothing is active until sign-in.
    let added = f.change(
        &[
            "provider",
            "add",
            "broker-local",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://127.0.0.1:34461",
            "--mcp-resource",
            "http://127.0.0.1:34461/v1",
            "--embedding-mode",
            "disabled",
            "--rerank-mode",
            "disabled",
        ],
        3,
    );
    assert_eq!(added["replaced"], "local");
    assert!(added["active"].is_null());
    assert!(f.authenticate_local("provider-default-canary").is_err());
    assert!(f.read(&["account", "show"])["profile"].is_null());
    let broker = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(broker["name"], "broker-local");
    assert_eq!(broker["config"]["type"], "broker");
    assert_eq!(broker["config"]["s3"]["source"], "broker");
    assert!(broker["config"]["s3"]["bucket"].is_null());
    assert_eq!(broker["config"]["embedding"]["mode"], "disabled");
    assert_eq!(broker["config"]["rerank"]["mode"], "disabled");
    // A second Broker replaces the first.
    let added = f.change(
        &[
            "provider",
            "add",
            "broker-defaults",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://127.0.0.1:34461",
        ],
        4,
    );
    assert_eq!(added["replaced"], "broker-local");
    let defaults = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(defaults["name"], "broker-defaults");
    assert_eq!(defaults["config"]["s3"]["source"], "broker");
    assert_eq!(defaults["config"]["embedding"]["mode"], "broker");
    assert_eq!(defaults["config"]["rerank"]["mode"], "broker");
    // A local provider replaces the Broker and is active at once.
    let added = f.change(
        &[
            "provider",
            "add",
            "workstation",
            "--type",
            "local",
            "--embedding-device",
            "vulkan",
        ],
        5,
    );
    assert_eq!(added["replaced"], "broker-defaults");
    assert_eq!(added["active"], "workstation");
    // And a new local configuration replaces the previous one, even under the same name.
    let added = f.change(&["provider", "add", "workstation", "--type", "local"], 6);
    assert_eq!(added["replaced"], "workstation");
    assert_eq!(added["active"], "workstation");
    assert_eq!(
        f.read(&["provider", "show"])["provider"]["config"]["embedding"]["device"],
        "cpu"
    );
}

#[test]
fn broker_provider_rejects_local_direct_and_device_options_without_publication() {
    let f = Fixture::new(true);
    for purpose in ["--embedding-mode", "--rerank-mode"] {
        for mode in ["local", "direct"] {
            let prior = f.bytes();
            assert!(
                f.run(
                    &[
                        "provider",
                        "add",
                        "invalid-ai",
                        "--type",
                        "broker",
                        "--broker-endpoint",
                        "http://127.0.0.1:34461",
                        purpose,
                        mode,
                    ],
                    1
                )
                .is_err()
            );
            assert_eq!(f.bytes(), prior);
        }
    }
    f.publish(
        &[
            "provider",
            "add",
            "managed",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://127.0.0.1:34461",
        ],
        1,
    );
    for options in [
        ["--embedding-mode", "local"],
        ["--rerank-mode", "local"],
        ["--embedding-device", "cpu"],
        ["--rerank-device", "cpu"],
    ] {
        let prior = f.bytes();
        assert!(
            f.run(&["provider", "update", options[0], options[1]], 2)
                .is_err()
        );
        assert_eq!(f.bytes(), prior);
    }
}

#[test]
fn provider_updates_preserve_sources_and_require_explicit_kind_transition() {
    let f = Fixture::new(true);
    f.publish(
        &[
            "provider",
            "add",
            "storage",
            "--type",
            "local",
            "--allow-aws-credential-chain",
            "--s3-credential-source",
            "aws-chain",
            "--s3-bucket",
            "data",
        ],
        1,
    );
    f.publish(&["provider", "update", "--rerank-mode", "disabled"], 2);
    assert_eq!(
        f.read(&["provider", "show"])["provider"]["config"]["s3"]["source"],
        "aws-chain"
    );
    let prior = f.bytes();
    let transition = [
        "provider",
        "update",
        "--type",
        "broker",
        "--broker-endpoint",
        "http://127.0.0.1:34461",
    ];
    assert!(matches!(
        f.run(&transition, 3),
        Err(CommandError::Profile(_))
    ));
    assert_eq!(f.bytes(), prior);
    let explicit: Vec<&str> = transition
        .into_iter()
        .chain(["--s3-credential-source", "broker"])
        .collect();
    f.publish(&explicit, 3);
    f.publish(&["provider", "update", "--embedding-mode", "disabled"], 4);
    let broker = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(broker["config"]["s3"]["source"], "broker");
    assert_eq!(broker["config"]["s3"]["bucket"], "data");
    let prior = f.bytes();
    assert!(matches!(
        f.run(&["provider", "update", "--clear-s3"], 5),
        Err(CommandError::Profile(_))
    ));
    assert_eq!(f.bytes(), prior);
    f.publish(
        &[
            "provider",
            "update",
            "--type",
            "local",
            "--clear-broker",
            "--s3-credential-source",
            "login",
        ],
        5,
    );
    assert_eq!(
        f.read(&["provider", "show"])["provider"]["config"]["s3"]["source"],
        "login"
    );
}

#[test]
fn provider_creation_rejects_explicit_incompatible_source_and_nonloopback_http() {
    let f = Fixture::new(true);
    let prior = f.bytes();
    for args in [
        vec![
            "provider",
            "add",
            "invalid-source",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://127.0.0.1:34461",
            "--s3-credential-source",
            "login",
        ],
        vec![
            "provider",
            "add",
            "invalid-url",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://broker.example",
        ],
    ] {
        assert!(matches!(f.run(&args, 1), Err(CommandError::Profile(_))));
        assert_eq!(f.bytes(), prior);
    }
}

#[test]
fn provider_update_preserves_omitted_settings_and_keeps_the_local_sign_in() {
    let f = Fixture::new(true);
    f.publish(
        &[
            "provider",
            "add",
            "local",
            "--type",
            "local",
            "--embedding-device",
            "vulkan",
            "--embedding-device-id",
            "2",
            "--s3-bucket",
            "data",
            "--s3-region",
            "us-east-1",
        ],
        1,
    );
    f.publish(
        &[
            "login",
            "--provider",
            "local",
            "--profile",
            "alice",
            "--username",
            "alice",
            "--mcp-key",
            "local-profile-canary",
            "--s3-access-key",
            "local-access-canary",
            "--s3-secret-key",
            "local-s3-secret-canary",
            "--s3-expires-at",
            "1000",
        ],
        2,
    );
    assert!(
        !f.read(&["account", "show"])
            .to_string()
            .contains("local-s3-secret-canary")
    );
    assert!(f.authenticate_local("local-profile-canary").is_ok());
    f.publish(&["provider", "update", "--rerank-mode", "disabled"], 3);
    let config = &f.read(&["provider", "show"])["provider"]["config"];
    assert_eq!(config["embedding"]["device_id"], 2);
    assert_eq!(config["s3"]["bucket"], "data");
    assert_eq!(config["rerank"]["mode"], "disabled");
    assert_eq!(f.read(&["account", "show"])["profile"]["name"], "alice");
    assert!(f.authenticate_local("local-profile-canary").is_ok());
}
#[test]
fn provider_removal_requires_explicit_intent_and_returns_to_the_local_provider() {
    assert!(Arguments::try_parse_from(["graphit", "provider", "remove"]).is_err());
    let f = Fixture::new(true);
    f.publish(
        &[
            "provider",
            "add",
            "company",
            "--type",
            "broker",
            "--broker-endpoint",
            "http://127.0.0.1:34461",
        ],
        1,
    );
    let removed = f.change(&["provider", "remove", "--yes"], 2);
    assert_eq!(removed["removed"], "company");
    assert_eq!(removed["active"], "local");
    let provider = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(provider["name"], "local");
    assert_eq!(provider["config"]["type"], "local");
    assert_eq!(f.read(&["account", "show"])["profile"]["active"], true);
    // Removing the local provider resets it.
    let removed = f.change(&["provider", "remove", "--yes"], 3);
    assert_eq!(removed["removed"], "local");
    assert_eq!(removed["active"], "local");
}
#[test]
fn runtime_identity_without_administrative_permission_is_denied() {
    let f = Fixture::new(false);
    let before = f.bytes();
    assert!(matches!(
        f.run(&["provider", "add", "local", "--type", "local"], 1),
        Err(CommandError::Profile(_))
    ));
    assert_eq!(f.bytes(), before);
}
#[test]
fn conflicting_and_unknown_arguments_are_errors() {
    for args in [
        vec![
            "login",
            "--profile",
            "x",
            "--provider",
            "local",
            "--anonymous",
            "--username",
            "x",
        ],
        vec![
            "login",
            "--profile",
            "x",
            "--provider",
            "local",
            "--username",
            "x",
            "--s3-secret-key",
            "secret",
        ],
        vec![
            "provider",
            "add",
            "x",
            "--type",
            "local",
            "--clear-s3",
            "--s3-bucket",
            "data",
        ],
        vec!["account", "show", "--unknown"],
    ] {
        assert!(Arguments::try_parse_from(std::iter::once("graphit").chain(args)).is_err());
    }
    let f = Fixture::new(true);
    assert!(matches!(
        f.run(
            &[
                "provider",
                "add",
                "direct",
                "--type",
                "local",
                "--embedding-mode",
                "direct",
                "--embedding-device",
                "cpu"
            ],
            1
        ),
        Err(CommandError::InvalidInput(_))
    ));
    assert!(f.bytes().is_none());
}
#[test]
fn provider_endpoint_projection_does_not_expose_url_credentials() {
    let value = provider(&ProviderConfig {
        kind: ProviderKind::Broker(graphit_auth::profile::BrokerService {
            endpoint: "https://user:private@example.com/api?token=private#private".into(),
            mcp_resource: Some("https://example.com/mcp?key=private".into()),
            allow_anonymous: false,
        }),
        embedding: AiService::Broker,
        rerank: AiService::Broker,
        s3: graphit_auth::profile::S3Location {
            bucket: None,
            region: None,
            endpoint: None,
            prefix: None,
            source: graphit_auth::profile::S3Source::BrokerScope,
        },
    });
    assert_eq!(value["broker"]["endpoint"], "https://example.com/api");
    assert!(!value.to_string().contains("private"));
}

#[test]
fn literal_ai_options_preserve_omission_and_require_explicit_clearing() {
    let f = Fixture::new(true);
    f.publish(
        &[
            "provider",
            "add",
            "openai",
            "--type",
            "local",
            "--embedding-mode",
            "direct",
            "--embedding-protocol",
            "openai",
            "--embedding-endpoint",
            "https://ai.example/v1/embeddings",
            "--embedding-model",
            "text-embedding-3-small",
            "--embedding-model-revision",
            "fixture-deployment-2026-10",
            "--embedding-recipe",
            "fixture-vector-v1",
            "--embedding-dimensions",
            "512",
            "--embedding-request-dimensions",
            "512",
        ],
        1,
    );
    f.publish(&["provider", "update", "--rerank-mode", "disabled"], 2);
    let config = f.read(&["provider", "show"])["provider"].clone();
    assert_eq!(
        config["config"]["embedding"]["model_revision"],
        "fixture-deployment-2026-10"
    );
    assert_eq!(config["config"]["embedding"]["recipe"], "fixture-vector-v1");
    assert_eq!(
        f.read(&["provider", "show"])["provider"]["config"]["embedding"]["request_dimensions"],
        512
    );
    let prior = f.bytes();
    assert!(
        f.run(
            &[
                "provider",
                "update",
                "--embedding-protocol",
                "openai-compatible"
            ],
            3
        )
        .is_err()
    );
    assert_eq!(f.bytes(), prior);
    f.publish(
        &[
            "provider",
            "update",
            "--embedding-protocol",
            "openai-compatible",
            "--embedding-clear-request-dimensions",
        ],
        3,
    );
    assert!(
        f.read(&["provider", "show"])["provider"]["config"]["embedding"]["request_dimensions"]
            .is_null()
    );
    f.publish(
        &[
            "provider",
            "add",
            "google",
            "--type",
            "local",
            "--embedding-mode",
            "direct",
            "--embedding-protocol",
            "google-gemini-2",
            "--embedding-endpoint",
            "https://ai.example/v1/models/retrieval:embedContent",
            "--embedding-batch-endpoint",
            "https://ai.example/v1/models/retrieval:batchEmbedContents",
            "--embedding-model",
            "models/retrieval",
            "--embedding-model-revision",
            "fixture-deployment-2026-10",
            "--embedding-recipe",
            "fixture-vector-v1",
            "--embedding-dimensions",
            "768",
        ],
        4,
    );
    f.publish(&["provider", "update", "--rerank-mode", "disabled"], 5);
    assert_eq!(
        f.read(&["provider", "show"])["provider"]["config"]["embedding"]["batch_endpoint"],
        "https://ai.example/v1/models/retrieval:batchEmbedContents"
    );
    let prior = f.bytes();
    assert!(
        f.run(
            &["provider", "update", "--embedding-clear-batch-endpoint"],
            6
        )
        .is_err()
    );
    assert_eq!(f.bytes(), prior);
    assert!(
        Arguments::try_parse_from([
            "graphit",
            "provider",
            "update",
            "--embedding-protocol",
            "google"
        ])
        .is_err()
    );
    assert!(
        Arguments::try_parse_from([
            "graphit",
            "provider",
            "update",
            "--embedding-request-dimensions",
            "128",
            "--embedding-clear-request-dimensions"
        ])
        .is_err()
    );
}

#[test]
fn direct_identity_options_are_required_and_local_device_flags_are_canonical() {
    let f = Fixture::new(true);
    let complete = vec![
        "provider",
        "add",
        "direct",
        "--type",
        "local",
        "--embedding-mode",
        "direct",
        "--embedding-protocol",
        "openai",
        "--embedding-endpoint",
        "https://ai.example/v1/embeddings",
        "--embedding-model",
        "embedding-model",
        "--embedding-dimensions",
        "768",
        "--embedding-model-revision",
        "deployment-2026-10",
        "--embedding-recipe",
        "retrieval-v1",
    ];
    for omitted in ["--embedding-model-revision", "--embedding-recipe"] {
        let mut arguments = complete.clone();
        let index = arguments
            .iter()
            .position(|option| *option == omitted)
            .unwrap();
        arguments.drain(index..index + 2);
        assert!(matches!(
            f.run(&arguments, 1),
            Err(CommandError::InvalidInput(_))
        ));
        assert!(f.bytes().is_none());
    }
    for option in ["--embedding-device", "--rerank-device"] {
        for (literal, expected) in [
            ("cpu", graphit_auth::profile::LocalDevice::Cpu),
            ("vulkan", graphit_auth::profile::LocalDevice::Vulkan),
            ("metal", graphit_auth::profile::LocalDevice::Metal),
            ("auto", graphit_auth::profile::LocalDevice::Auto),
        ] {
            let Command::Provider(arguments) = command(&[
                "provider", "add", "local", "--type", "local", option, literal,
            ]) else {
                panic!("expected provider add");
            };
            let ProviderCommand::Add { fields, kind, .. } = arguments.command else {
                panic!("expected provider add");
            };
            let config = fields.apply(Some(kind), None).unwrap();
            let execution = if option == "--embedding-device" {
                &config.embedding
            } else {
                &config.rerank
            };
            assert!(
                matches!(execution, AiService::Local(execution) if execution.device == expected && execution.device_id == 0)
            );
        }
        assert!(
            Arguments::try_parse_from([
                "graphit", "provider", "add", "local", "--type", "local", option, "coreml"
            ])
            .is_err()
        );
    }
    for option in ["--embedding-onnx-device", "--rerank-onnx-device"] {
        assert!(
            Arguments::try_parse_from([
                "graphit", "provider", "add", "local", "--type", "local", option, "cpu"
            ])
            .is_err()
        );
    }
    let config = ProviderFields::default()
        .apply(Some(ProviderType::Local), None)
        .unwrap();
    for service in [&config.embedding, &config.rerank] {
        assert!(
            matches!(service, AiService::Local(execution) if execution.device == graphit_auth::profile::LocalDevice::Cpu && execution.device_id == 0)
        );
    }
}

#[test]
fn direct_rerank_admits_native_protocols_and_rejects_embedding_only_configuration() {
    let f = Fixture::new(true);
    let args = |protocol| {
        vec![
            "provider",
            "add",
            "rerank",
            "--type",
            "local",
            "--rerank-mode",
            "direct",
            "--rerank-protocol",
            protocol,
            "--rerank-endpoint",
            "https://ai.example/rerank",
            "--rerank-model",
            "reranker",
            "--rerank-model-revision",
            "deployment-1",
            "--rerank-recipe",
            "native-logit-v1",
            "--rerank-dimensions",
            "0",
        ]
    };
    for protocol in [
        "openai",
        "openai-compatible",
        "google-gemini-1",
        "google-gemini-2",
    ] {
        assert!(matches!(
            f.run(&args(protocol), 1),
            Err(CommandError::InvalidInput(_))
        ));
        assert!(f.bytes().is_none());
    }
    f.publish(&args("cohere-v2"), 1);
    for protocol in [
        "cohere",
        "cohere-v2",
        "voyage",
        "voyage-v1",
        "jina",
        "jina-v1",
    ] {
        f.publish(&["provider", "update", "--rerank-protocol", protocol], 2);
        assert_eq!(
            f.read(&["provider", "show"])["provider"]["config"]["rerank"]["protocol"],
            protocol
        );
    }
    let prior = f.bytes();
    for protocol in [
        "openai",
        "openai-compatible",
        "google-gemini-1",
        "google-gemini-2",
    ] {
        assert!(
            f.run(&["provider", "update", "--rerank-protocol", protocol], 3)
                .is_err()
        );
        assert_eq!(f.bytes(), prior);
    }
    for (flag, value) in [
        ("--rerank-request-dimensions", Some("128")),
        ("--rerank-clear-request-dimensions", None),
        ("--rerank-batch-endpoint", Some("https://ai.example/batch")),
        ("--rerank-clear-batch-endpoint", None),
    ] {
        let mut arguments = vec!["graphit", "provider", "update", flag];
        arguments.extend(value);
        match Arguments::try_parse_from(arguments) {
            Err(error) => assert_eq!(error.kind(), clap::error::ErrorKind::UnknownArgument),
            Ok(_) => panic!("removed rerank option was accepted: {flag}"),
        }
    }
}
