use graphit_auth::{
    AuthPolicy, Permission, ProjectSelection,
    profile::{
        AiService, LocalCredentials, ProfileCredentials, ProfileData, ProfileLimits,
        ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::{AuthPublicationEffect, AuthStore},
};
use graphit_core::{
    artifact_store::PublicationScope,
    brand::Brand,
    file_lock::{Cancellation, FileLock},
    installation_identity::InstallationIdentityStore,
    module_settings::Module,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::{RuntimeKeyEffect, RuntimeKeyError},
    version_context::{Checkout, VersionContext},
};
use graphit_daemon::auth_startup::{DaemonAuth, StartupError, StartupPolicy};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use secrecy::SecretString;
use std::{
    io,
    path::PathBuf,
    time::{Duration, Instant},
};

fn request(cancel: &Cancellation) -> RequestContext<'_> {
    request_until(cancel, Instant::now() + Duration::from_secs(30))
}
fn request_until(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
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
fn policy() -> StartupPolicy {
    policy_with_permissions(&[Permission::Read(Module::Ast)])
}
fn policy_with_permissions(permissions: &[Permission]) -> StartupPolicy {
    StartupPolicy {
        profiles: ProfileLimits::default(),
        authority: AuthPolicy {
            runtime: permissions.to_vec(),
            local: permissions.to_vec(),
            ..AuthPolicy::default()
        },
    }
}
struct Fixture {
    _directory: tempfile::TempDir,
    paths: InstallationPaths,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("installation");
        let paths =
            InstallationPaths::resolve(Brand::default(), directory.path(), None, Some(&root))
                .unwrap();
        Self {
            _directory: directory,
            paths,
        }
    }
    fn key_path(&self) -> PathBuf {
        self.paths.global_path(&["daemon", "mcp.key"]).unwrap()
    }
    fn lock_path(&self) -> PathBuf {
        self.paths.global_path(&["daemon.pid"]).unwrap()
    }
}
fn key(auth: &DaemonAuth, ctx: &RequestContext<'_>) -> String {
    let checked = auth.runtime().check(ctx.snapshot()).unwrap();
    String::from_utf8(checked.secret(ctx.snapshot()).unwrap().to_vec()).unwrap()
}
fn admitted(auth: &DaemonAuth, key: &str) {
    assert!(
        auth.issuer()
            .authenticate_runtime(key)
            .unwrap()
            .has(Permission::Read(Module::Ast))
    );
}
fn remove(auth: &DaemonAuth, ctx: &RequestContext<'_>) {
    assert_eq!(
        auth.remove_runtime(ctx.snapshot()),
        Ok(RuntimeKeyEffect::Applied)
    );
}
/// Publish an active Local profile through the issuer's own store.
fn publish_local(auth: &DaemonAuth, paths: &InstallationPaths) {
    let store: &AuthStore = auth.issuer().store();
    let result = store
        .mutate(|doc| {
            doc.add_provider(
                "local".into(),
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
                1,
            )?;
            doc.replace_profile_data(
                ProfileData {
                    name: "actual-local".into(),
                    provider: "local".into(),
                    username: "tester".into(),
                    organization: None,
                    teams: vec![],
                    credentials: ProfileCredentials::Local(LocalCredentials {
                        anonymous: false,
                        mcp_key: Some(Secret::new(SecretString::from("test-local-key"))),
                        broker_key: None,
                        embedding_api_key: None,
                        rerank_api_key: None,
                        s3: None,
                    }),
                },
                1,
            )?;
            doc.activate("actual-local")
        })
        .unwrap();
    assert_eq!(result, AuthPublicationEffect::Applied);
    assert_eq!(auth.installation().owner_root(), paths.root());
}

#[test]
fn real_installation_runtime_and_current_local_profile_admit_only_valid_credentials() {
    let fixture = Fixture::new();
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let auth = DaemonAuth::start(&fixture.paths, policy(), &ctx).unwrap();
    let current = key(&auth, &ctx);
    admitted(&auth, &current);
    assert!(auth.issuer().authenticate_runtime("wrong").is_err());
    assert!(auth.issuer().authenticate_local("test-local-key").is_err());
    let persisted = InstallationIdentityStore::new(&fixture.paths)
        .unwrap()
        .load()
        .unwrap();
    assert!(persisted.is_provisioned());
    publish_local(&auth, &fixture.paths);
    assert!(
        auth.issuer()
            .authenticate_local("test-local-key")
            .unwrap()
            .has(Permission::Read(Module::Ast))
    );
    assert!(auth.issuer().authenticate_local("wrong").is_err());
    remove(&auth, &ctx);
    assert!(!fixture.key_path().exists());
}
#[test]
fn startup_original_ends_without_ending_service_but_new_requests_remain_cancellable() {
    let fixture = Fixture::new();
    let startup = Cancellation::default();
    let deadline = Instant::now() + Duration::from_secs(2);
    let auth = {
        let ctx = request_until(&startup, deadline);
        DaemonAuth::start(&fixture.paths, policy(), &ctx).unwrap()
    };
    startup.cancel();
    std::thread::sleep(
        deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
    );
    let fresh = Cancellation::default();
    let ctx = request(&fresh);
    let current = key(&auth, &ctx);
    admitted(&auth, &current);
    let cancelled = Cancellation::default();
    let denied = request(&cancelled);
    cancelled.cancel();
    assert_eq!(
        auth.runtime().check(denied.snapshot()).err(),
        Some(RuntimeKeyError::Cancelled)
    );
    remove(&auth, &ctx);
}
#[test]
fn same_root_is_exclusive_before_rotation_other_roots_work_and_restart_gets_new_key() {
    let fixture = Fixture::new();
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let auth = DaemonAuth::start(&fixture.paths, policy(), &ctx).unwrap();
    let first = key(&auth, &ctx);
    let failure = DaemonAuth::start(&fixture.paths, policy(), &ctx)
        .err()
        .unwrap();
    assert!(
        matches!(failure.cause(),StartupError::Io(error) if error.kind()==io::ErrorKind::WouldBlock)
    );
    admitted(&auth, &first);
    let other = Fixture::new();
    let independent = DaemonAuth::start(&other.paths, policy(), &ctx).unwrap();
    admitted(&independent, &key(&independent, &ctx));
    remove(&independent, &ctx);
    remove(&auth, &ctx);
    assert!(auth.issuer().authenticate_runtime(&first).is_err());
    drop(auth);
    let restarted = DaemonAuth::start(&fixture.paths, policy(), &ctx).unwrap();
    let second = key(&restarted, &ctx);
    assert_ne!(first, second);
    admitted(&restarted, &second);
    remove(&restarted, &ctx);
}
#[test]
fn cancelled_and_expired_startup_do_not_create_runtime_or_installation() {
    let fixture = Fixture::new();
    let service_signal = Cancellation::default();
    let service = RequestContext::service(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        &service_signal,
    )
    .unwrap();
    let failure = DaemonAuth::start(&fixture.paths, policy(), &service)
        .err()
        .unwrap();
    let cause = failure.cause();
    assert!(
        matches!(cause, StartupError::Io(error) if error.kind() == io::ErrorKind::InvalidInput)
    );
    assert!(!fixture.paths.root().exists());
    assert!(!fixture.key_path().exists());
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    cancel.cancel();
    let failure = DaemonAuth::start(&fixture.paths, policy(), &ctx)
        .err()
        .unwrap();
    let cause = failure.cause();
    assert!(matches!(cause, StartupError::Io(error) if error.kind() == io::ErrorKind::Interrupted));
    assert!(!fixture.paths.root().exists());
    let fresh = Cancellation::default();
    let expired = RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        &fresh,
        Instant::now() + Duration::from_millis(10),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let failure = DaemonAuth::start(&fixture.paths, policy(), &expired)
        .err()
        .unwrap();
    let cause = failure.cause();
    assert!(matches!(cause, StartupError::Io(error) if error.kind() == io::ErrorKind::TimedOut));
    assert!(!fixture.paths.root().exists());
    assert!(!fixture.key_path().exists());
}
#[test]
fn post_key_failure_releases_locks_and_explicit_restart_rotates_the_derived_key() {
    let fixture = Fixture::new();
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    // Task mutation is not a grantable permission, so the issuer rejects this policy.
    let invalid = policy_with_permissions(&[Permission::MutateModule(Module::Task)]);
    let failure = DaemonAuth::start(&fixture.paths, invalid, &ctx)
        .err()
        .unwrap();
    assert!(matches!(failure.cause(), StartupError::Authority(_)));
    let previous = std::fs::read(fixture.key_path()).unwrap();
    drop(FileLock::try_acquire(fixture.lock_path()).unwrap());
    let restarted = DaemonAuth::start(&fixture.paths, policy(), &ctx).unwrap();
    let next = key(&restarted, &ctx);
    assert_ne!(previous, next.as_bytes());
    admitted(&restarted, &next);
    remove(&restarted, &ctx);
}

fn project(
    fixture: &Fixture,
    name: &str,
    ctx: &RequestContext<'_>,
) -> (PublicationScope, VersionContext) {
    let root = fixture._directory.path().join(name);
    std::fs::create_dir(&root).unwrap();
    let paths = ProjectPaths::at(root, &fixture.paths).unwrap();
    let identity = ProjectIdentityStore::at(&paths)
        .writer(Duration::from_secs(5), ctx.cancellation())
        .unwrap()
        .ensure(&ProjectMetadata::new("maintained-project").unwrap())
        .unwrap();
    let scope = PublicationScope::project(&paths, identity.id()).unwrap();
    let version = VersionContext::select(&paths, Checkout::NonGit, "", None, "").unwrap();
    (scope, version)
}
#[test]
fn runtime_and_local_principals_act_in_sibling_projects_with_only_their_permissions() {
    let fixture = Fixture::new();
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let auth = DaemonAuth::start(
        &fixture.paths,
        policy_with_permissions(&[Permission::Read(Module::Task)]),
        &ctx,
    )
    .unwrap();
    publish_local(&auth, &fixture.paths);
    let runtime = auth
        .issuer()
        .authenticate_runtime(&key(&auth, &ctx))
        .unwrap();
    let local = auth.issuer().authenticate_local("test-local-key").unwrap();
    for name in ["first", "second"] {
        let (scope, version) = project(&fixture, name, &ctx);
        let selection = ProjectSelection {
            scope: &scope,
            version: &version,
        };
        for principal in [&runtime, &local] {
            let acting = principal.with_project(selection).unwrap();
            assert_eq!(acting.project().unwrap().scope, &scope);
            assert!(acting.has(Permission::Read(Module::Task)));
            assert!(!acting.has(Permission::WriteTask));
        }
    }
    remove(&auth, &ctx);
}
