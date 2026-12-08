use super::*;
use crate::{
    ExternalEffect, ServiceBinding, ServiceMode, ServicePurpose, authorize,
    profile::{
        AiService, DirectProtocol, LocalCredentials, LocalDevice, LocalExecution, ProfileData,
        ProfileLimits, ProviderConfig, S3Location, Secret,
    },
};
use graphit_core::{
    brand::Brand,
    file_io::SnapshotContext,
    file_lock::Cancellation,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::ProjectPaths,
    version_context::Checkout,
};
use graphit_hub::native::Role;
use tempfile::TempDir;

pub(crate) struct Fixture {
    pub(crate) issuer: RoleIssuer,
    runtime: Arc<RuntimeKeyOwner>,
    projects: Vec<(PublicationScope, VersionContext)>,
    _temp: TempDir,
}
pub(crate) fn fixture(runtime_permissions: &[Permission]) -> Fixture {
    let temp = TempDir::new().unwrap();
    let paths = InstallationPaths::resolve(
        Brand::default(),
        temp.path(),
        None,
        Some(&temp.path().join("installation")),
    )
    .unwrap();
    graphit_fs::create_private_directory(paths.root()).unwrap();
    let original = SnapshotContext::service(Cancellation::default());
    let runtime = Arc::new(RuntimeKeyOwner::start(paths.root().to_owned(), &original).unwrap());
    let mut projects = Vec::new();
    for name in ["first", "second"] {
        let root = temp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        let project = ProjectPaths::at(&root, &paths).unwrap();
        let id = ProjectIdentityStore::at(&project)
            .writer(Duration::from_secs(5), &Cancellation::default())
            .unwrap()
            .ensure(&ProjectMetadata::new(name).unwrap())
            .unwrap();
        let scope = PublicationScope::project(&project, id.id()).unwrap();
        let version = VersionContext::select(&project, Checkout::NonGit, "", None, "").unwrap();
        projects.push((scope, version));
    }
    let realm = PublicationScope::installation(
        &paths,
        InstallationId::new("test-installation").unwrap(),
        [paths.root().to_owned()],
    )
    .unwrap();
    let store = Arc::new(AuthStore::new(paths.root(), ProfileLimits::default()).unwrap());
    let issuer = RoleIssuer::new(
        &realm,
        Arc::clone(&runtime),
        store,
        AuthPolicy {
            runtime: runtime_permissions.to_vec(),
            local: vec![Permission::Read(Module::Memory)],
            ..AuthPolicy::default()
        },
    )
    .unwrap();
    Fixture {
        issuer,
        runtime,
        projects,
        _temp: temp,
    }
}
impl Fixture {
    fn project(&self, index: usize) -> ProjectSelection<'_> {
        let (scope, version) = &self.projects[index];
        ProjectSelection { scope, version }
    }
    fn key(&self) -> String {
        let path = self.runtime.root().join("daemon/mcp.key");
        std::fs::read_to_string(path).unwrap()
    }
    fn tool_role(&self, role: Role, permissions: &[Permission]) -> RoleDefinition {
        RoleDefinition::tool_owned(
            role,
            self.issuer.installation().brand(),
            graphit_hub::NativeBinding::KiroV3,
            permissions,
            [0; 32],
        )
        .unwrap()
    }
    fn local_profile(&self, mcp_key: &str, embedding: AiService) {
        self.issuer
            .store()
            .mutate(|doc| {
                doc.add_provider(
                    "local".into(),
                    ProviderConfig {
                        kind: ProviderKind::Local {
                            allow_aws_credential_chain: false,
                            broker: None,
                        },
                        embedding,
                        rerank: AiService::Disabled,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: crate::profile::S3Source::LocalCredentials,
                        },
                    },
                    1,
                )?;
                doc.replace_profile_data(
                    ProfileData {
                        name: "me".into(),
                        provider: "local".into(),
                        username: "me".into(),
                        organization: None,
                        teams: vec![],
                        credentials: ProfileCredentials::Local(LocalCredentials {
                            anonymous: false,
                            mcp_key: Some(Secret::new(mcp_key.to_owned().into())),
                            broker_key: None,
                            embedding_api_key: Some(Secret::new("api-key".to_owned().into())),
                            rerank_api_key: None,
                            s3: None,
                        }),
                    },
                    1,
                )?;
                doc.activate("me")
            })
            .unwrap();
    }
}

#[test]
fn runtime_key_authenticates_only_the_live_key() {
    let f = fixture(&[Permission::Read(Module::Task)]);
    let principal = f.issuer.authenticate_runtime(&f.key()).unwrap();
    assert!(matches!(principal.kind(), PrincipalKind::Runtime));
    assert_eq!(
        f.issuer.authenticate_runtime("wrong").unwrap_err(),
        AuthError::Denied
    );
    let mut wrong = f.key();
    wrong.replace_range(0..1, if wrong.starts_with('0') { "1" } else { "0" });
    assert!(f.issuer.authenticate_runtime(&wrong).is_err());
    let key = f.key();
    f.runtime
        .remove(&SnapshotContext::service(Cancellation::default()))
        .unwrap();
    assert!(f.issuer.authenticate_runtime(&key).is_err());
}

#[test]
fn authorize_allows_exactly_the_granted_permissions() {
    let granted = [
        Permission::Read(Module::Memory),
        Permission::WriteMemory,
        Permission::External(ExternalEffect::RemoteRequest),
    ];
    let f = fixture(&granted);
    let principal = f.issuer.installation_principal();
    for permission in granted {
        assert_eq!(authorize(&principal, permission), Ok(()));
    }
    for permission in [
        Permission::Read(Module::Task),
        Permission::WriteTask,
        Permission::WriteFencedMemory,
        Permission::ManageAuthProfiles,
        Permission::MutateModule(Module::Knowledge),
        Permission::External(ExternalEffect::NativeLaunch),
    ] {
        assert_eq!(authorize(&principal, permission), Err(AuthError::Denied));
    }
}

#[test]
fn permission_codes_stay_byte_compatible() {
    for (permission, code) in [
        (Permission::Read(Module::Task), 0),
        (Permission::Read(Module::Hub), Module::Hub as u16),
        (
            Permission::MutateModule(Module::Knowledge),
            32 + Module::Knowledge as u16,
        ),
        (Permission::Read(Module::Answer), 12),
        (Permission::MutateModule(Module::Answer), 44),
        (Permission::WriteMemory, 64),
        (Permission::WriteOwnTask, 65),
        (Permission::WriteFencedMemory, 66),
        (Permission::InspectGit, 67),
        (Permission::CoordinateTask, 68),
        (Permission::Delegate, 69),
        (Permission::WriteTask, 70),
        (Permission::ReadUser, 71),
        (Permission::MutateUser, 72),
        (Permission::Configure, 73),
        (Permission::ManageAuthProfiles, 74),
        (Permission::ManageAccessGrants, 75),
        (Permission::ManageCache, 76),
        (Permission::External(ExternalEffect::NativeLaunch), 80),
        (
            Permission::External(ExternalEffect::PublishedFilesystem),
            83,
        ),
    ] {
        assert_eq!(permission.code(), Ok(code));
    }
    assert!(Permission::MutateModule(Module::Memory).code().is_err());
}

#[test]
fn permission_codes_are_unique() {
    let fixed = [
        Permission::WriteMemory,
        Permission::WriteOwnTask,
        Permission::WriteFencedMemory,
        Permission::InspectGit,
        Permission::CoordinateTask,
        Permission::Delegate,
        Permission::WriteTask,
        Permission::ReadUser,
        Permission::MutateUser,
        Permission::Configure,
        Permission::ManageAuthProfiles,
        Permission::ManageAccessGrants,
        Permission::ManageCache,
        Permission::External(ExternalEffect::NativeLaunch),
        Permission::External(ExternalEffect::HookExecution),
        Permission::External(ExternalEffect::RemoteRequest),
        Permission::External(ExternalEffect::PublishedFilesystem),
    ];
    let all = Module::ALL
        .into_iter()
        .flat_map(|m| [Permission::Read(m), Permission::MutateModule(m)])
        .chain(fixed);
    let mut seen = std::collections::HashMap::new();
    for permission in all {
        if let Ok(code) = permission.code() {
            assert!(
                seen.insert(code, permission).is_none(),
                "{permission:?} reuses code {code}"
            );
        }
    }
    assert!(seen.contains_key(&12) && seen.contains_key(&44));
    // Module codes stay inside their ranges.
    assert!(Module::ALL.len() <= 32);
}

#[test]
fn projects_are_selected_per_principal() {
    let f = fixture(&[Permission::Read(Module::Ast)]);
    let principal = f.issuer.installation_principal();
    assert_eq!(principal.project().err(), Some(AuthError::Denied));
    let first = principal.with_project(f.project(0)).unwrap();
    assert!(first.project().unwrap().scope == f.project(0).scope);
    let second = first.with_project(f.project(1)).unwrap();
    assert!(second.project().unwrap().scope == f.project(1).scope);
    // The installation scope is not a project.
    let installation = f.issuer.installation().clone();
    assert!(
        principal
            .with_project(ProjectSelection {
                scope: &installation,
                version: f.project(0).version,
            })
            .is_err()
    );
}

#[test]
fn broker_admissions_keep_only_the_approved_write() {
    let writes = [
        Permission::WriteMemory,
        Permission::WriteFencedMemory,
        Permission::MutateUser,
        Permission::MutateModule(Module::Knowledge),
        Permission::MutateModule(Module::Answer),
    ];
    let mut base = vec![Permission::ReadUser, Permission::Read(Module::Memory)];
    base.extend(writes);
    let f = fixture(&base);
    let principal = f.issuer.installation_principal();

    let read = principal.admitted(f.project(0), Permission::Read(Module::Knowledge));
    assert!(read.project().unwrap().scope == f.project(0).scope);
    assert!(read.has(Permission::Read(Module::Knowledge)));
    assert!(read.has(Permission::Read(Module::Memory)) && read.has(Permission::ReadUser));
    assert!(writes.iter().all(|write| !read.has(*write)));

    let write = principal.admitted(f.project(0), Permission::WriteMemory);
    assert!(write.has(Permission::WriteMemory));
    assert!(writes[1..].iter().all(|other| !write.has(*other)));

    let answer = principal.admitted(f.project(0), Permission::MutateModule(Module::Answer));
    assert!(answer.has(Permission::MutateModule(Module::Answer)));
    assert!(writes[..4].iter().all(|other| !answer.has(*other)));
    // The unscoped principal keeps its own permissions.
    assert!(writes.iter().all(|write| principal.has(*write)));
}

#[test]
fn roles_carry_a_subset_and_stay_in_their_project() {
    let f = fixture(&[
        Permission::ManageAccessGrants,
        Permission::Read(Module::Memory),
        Permission::Read(Module::Task),
        Permission::WriteMemory,
    ]);
    let owner = f.issuer.installation_principal();
    let scribe = f.tool_role(
        Role::Scribe,
        &[Permission::Read(Module::Memory), Permission::WriteMemory],
    );
    let issued = f
        .issuer
        .issue_role(
            &owner,
            &scribe,
            f.project(0),
            &[Permission::Read(Module::Memory)],
            Duration::from_secs(60),
        )
        .unwrap();
    assert!(issued.bearer.expose_for_transport().starts_with("gr1_"));
    let role = f
        .issuer
        .verify_role(issued.bearer.expose_for_transport())
        .unwrap();
    assert!(matches!(role.kind(), PrincipalKind::Role { run, .. } if *run == issued.run));
    assert_eq!(authorize(&role, Permission::Read(Module::Memory)), Ok(()));
    assert_eq!(
        authorize(&role, Permission::WriteMemory),
        Err(AuthError::Denied)
    );
    assert!(role.with_project(f.project(0)).is_ok());
    assert_eq!(
        role.with_project(f.project(1)).err(),
        Some(AuthError::Denied)
    );
    // Not in the definition, or not held by the parent.
    for permissions in [
        &[Permission::Read(Module::Task)][..],
        &[Permission::WriteOwnTask][..],
    ] {
        assert!(
            f.issuer
                .issue_role(
                    &owner,
                    &scribe,
                    f.project(0),
                    permissions,
                    Duration::from_secs(60)
                )
                .is_err()
        );
    }
    // A role cannot mint roles.
    assert!(
        f.issuer
            .issue_role(&role, &scribe, f.project(0), &[], Duration::from_secs(60))
            .is_err()
    );
    f.issuer.close_run(issued.run).unwrap();
    assert_eq!(
        f.issuer
            .verify_role(issued.bearer.expose_for_transport())
            .err(),
        Some(AuthError::Denied)
    );
}

#[test]
fn role_credentials_expire_and_revoke() {
    let f = fixture(&[
        Permission::ManageAccessGrants,
        Permission::Read(Module::Memory),
    ]);
    let owner = f.issuer.installation_principal();
    let scout = f.tool_role(Role::Scout, &[Permission::Read(Module::Memory)]);
    let short = f
        .issuer
        .issue_role(&owner, &scout, f.project(0), &[], Duration::ZERO)
        .unwrap();
    assert_eq!(
        f.issuer
            .verify_role(short.bearer.expose_for_transport())
            .err(),
        Some(AuthError::Expired)
    );
    let issued = f
        .issuer
        .issue_role(&owner, &scout, f.project(0), &[], Duration::from_secs(60))
        .unwrap();
    f.issuer.revoke(&issued.bearer).unwrap();
    assert_eq!(
        f.issuer
            .verify_role(issued.bearer.expose_for_transport())
            .err(),
        Some(AuthError::Denied)
    );
    assert!(f.issuer.verify_role("gr1_unknown").is_err());
}

#[test]
fn local_key_authenticates_the_active_local_profile() {
    let f = fixture(&[]);
    assert!(f.issuer.authenticate_local("local-key").is_err());
    f.local_profile("local-key", AiService::Disabled);
    assert_eq!(f.issuer.active_broker(), None);
    let principal = f.issuer.authenticate_local("local-key").unwrap();
    assert!(matches!(principal.kind(), PrincipalKind::Local { profile, .. } if profile == "me"));
    assert_eq!(
        authorize(&principal, Permission::Read(Module::Memory)),
        Ok(())
    );
    assert!(principal.user().is_ok());
    assert!(f.issuer.authenticate_local("other").is_err());
    assert!(f.issuer.authenticate_local("").is_err());
}

#[test]
fn services_follow_the_active_provider() {
    let f = fixture(&[]);
    let execution = LocalExecution {
        device: LocalDevice::Cpu,
        device_id: 0,
    };
    f.local_profile("key", AiService::Local(execution));
    let principal = f.issuer.installation_principal();
    let local = f
        .issuer
        .service(&principal, ServicePurpose::Embedding)
        .unwrap();
    assert_eq!(local.mode(), ServiceMode::LocalAuthorized);
    assert_eq!(local.execution(), Some(execution));
    assert_eq!(local.credential(), None);
    assert!(matches!(
        f.issuer.service(&principal, ServicePurpose::Rerank),
        Err(ServiceUseError::Disabled)
    ));
    f.issuer
        .store()
        .mutate(|doc| {
            let mut config = doc.provider("local").unwrap().config().clone();
            config.embedding = AiService::Direct {
                protocol: DirectProtocol::OpenAi,
                endpoint: "https://api.openai.com/v1/embeddings".into(),
                model: "text-embedding-3-small".into(),
                model_revision: "r1".into(),
                recipe: "openai-v1".into(),
                dimensions: 1536,
                request_dimensions: None,
                batch_endpoint: None,
            };
            doc.update_provider("local", config, 2)
        })
        .unwrap();
    // A changed local provider keeps its sign-in: the direct API uses the stored key.
    let direct = f
        .issuer
        .service(&principal, ServicePurpose::Embedding)
        .unwrap();
    assert_eq!(direct.mode(), ServiceMode::Direct);
    assert_eq!(direct.credential(), Some("api-key"));
}

#[test]
fn direct_services_use_the_profile_key() {
    let f = fixture(&[]);
    f.local_profile(
        "key",
        AiService::Direct {
            protocol: DirectProtocol::OpenAi,
            endpoint: "https://api.openai.com/v1/embeddings".into(),
            model: "text-embedding-3-small".into(),
            model_revision: "r1".into(),
            recipe: "openai-v1".into(),
            dimensions: 1536,
            request_dimensions: None,
            batch_endpoint: None,
        },
    );
    let service = f
        .issuer
        .service(
            &f.issuer.installation_principal(),
            ServicePurpose::Embedding,
        )
        .unwrap();
    assert_eq!(service.mode(), ServiceMode::Direct);
    assert_eq!(service.credential(), Some("api-key"));
    assert!(matches!(
        service.binding(),
        ServiceBinding::Direct {
            dimensions: 1536,
            ..
        }
    ));
    assert!(matches!(
        f.issuer
            .service(&f.issuer.installation_principal(), ServicePurpose::HubWrite),
        Err(ServiceUseError::WrongMode)
    ));
}

fn local_ai() -> AiService {
    AiService::Local(LocalExecution {
        device: LocalDevice::Cpu,
        device_id: 0,
    })
}
fn broker_provider(embedding: AiService, rerank: AiService) -> ProviderConfig {
    ProviderConfig {
        kind: ProviderKind::Broker(crate::profile::BrokerService {
            endpoint: "https://broker.example".into(),
            mcp_resource: Some("https://broker.example/mcp".into()),
            allow_anonymous: false,
        }),
        embedding,
        rerank,
        s3: S3Location {
            bucket: None,
            region: None,
            endpoint: None,
            prefix: None,
            source: crate::profile::S3Source::BrokerScope,
        },
    }
}
fn broker_session(f: &Fixture, web: bool) -> Principal {
    let identity = BrokerIdentity {
        issuer: "https://broker.example".into(),
        subject: "subject-1".into(),
        username: Some("alice".into()),
        organization: None,
        teams: Vec::new(),
        expires_at: SystemTime::now() + Duration::from_secs(3600),
        provider_revision: 1,
        bearer: "session-bearer".to_owned().into(),
    };
    let kind = if web {
        PrincipalKind::Web {
            provider: "company".into(),
            identity,
        }
    } else {
        PrincipalKind::Incoming {
            provider: "company".into(),
            identity,
        }
    };
    f.issuer.broker_principal(kind, Vec::new())
}

/// The rule: a Broker session's embedding and rerank are served by its Broker, never by this
/// machine's local models. A configured Broker replaces the local provider, so nothing local
/// serves the installation either, even before it signs in.
#[test]
fn broker_sessions_use_their_broker_for_models_and_the_local_provider_is_gone() {
    let f = fixture(&[]);
    f.issuer
        .store()
        .mutate(|doc| {
            doc.add_provider(
                "local".into(),
                ProviderConfig {
                    kind: ProviderKind::Local {
                        allow_aws_credential_chain: false,
                        broker: None,
                    },
                    embedding: local_ai(),
                    rerank: local_ai(),
                    s3: S3Location {
                        bucket: None,
                        region: None,
                        endpoint: None,
                        prefix: None,
                        source: crate::profile::S3Source::LocalCredentials,
                    },
                },
                1,
            )?;
            doc.add_provider(
                "company".into(),
                broker_provider(AiService::Broker, AiService::Broker),
                1,
            )
        })
        .unwrap();
    // The Broker replaced the local provider: the installation has no model until it signs in.
    let installation = f.issuer.installation_principal();
    for purpose in [ServicePurpose::Embedding, ServicePurpose::Rerank] {
        assert!(matches!(
            f.issuer.service(&installation, purpose),
            Err(ServiceUseError::Profile(ProfileError::NoActive))
        ));
    }
    assert!(
        f.issuer
            .store()
            .load()
            .unwrap()
            .document()
            .provider("local")
            .is_none()
    );
    for web in [true, false] {
        let session = broker_session(&f, web);
        for purpose in [ServicePurpose::Embedding, ServicePurpose::Rerank] {
            let service = f.issuer.service(&session, purpose).unwrap();
            assert!(
                matches!(
                    service.binding(),
                    ServiceBinding::Broker { provider, endpoint, purpose: bound, .. }
                        if provider == "company" && endpoint == "https://broker.example" && *bound == purpose
                ),
                "{purpose:?} of a Broker session must bind to its Broker"
            );
            assert_eq!(service.mode(), ServiceMode::BrokerIncoming);
            assert_eq!(service.credential(), Some("session-bearer"));
            assert_eq!(service.execution(), None);
        }
    }
    // A Broker without the service means no service, never the local one.
    f.issuer
        .store()
        .mutate(|doc| {
            doc.update_provider(
                "company",
                broker_provider(AiService::Broker, AiService::Disabled),
                2,
            )
        })
        .unwrap();
    assert!(matches!(
        f.issuer
            .service(&broker_session(&f, true), ServicePurpose::Rerank),
        Err(ServiceUseError::Disabled)
    ));
}

/// An active Broker provider whose installation profile is signed in.
fn signed_in_broker(f: &Fixture) {
    let expires_at = (SystemTime::now() + Duration::from_secs(3600))
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    f.issuer
        .store()
        .mutate(|doc| {
            doc.add_provider(
                "company".into(),
                broker_provider(AiService::Broker, AiService::Disabled),
                1,
            )?;
            doc.replace_profile_data(
                ProfileData {
                    name: "alice".into(),
                    provider: "company".into(),
                    username: "alice".into(),
                    organization: None,
                    teams: vec![],
                    credentials: ProfileCredentials::Broker {
                        issuer: "https://broker.example".into(),
                        subject: "subject-1".into(),
                        tokens: crate::profile::OidcTokens {
                            access_token: Secret::new("broker-access".to_owned().into()),
                            refresh_token: Some(Secret::new("broker-refresh".to_owned().into())),
                            id_token: Secret::new("broker-id".to_owned().into()),
                            expires_at,
                        },
                        s3_disabled: false,
                    },
                },
                1,
            )?;
            doc.activate("alice")
        })
        .unwrap();
}

/// Under an active Broker provider every model call of the installation goes to the Broker.
#[test]
fn broker_provider_serves_installation_models_without_local_fallback() {
    let f = fixture(&[]);
    signed_in_broker(&f);
    let installation = f.issuer.installation_principal();
    let embedding = f
        .issuer
        .service(&installation, ServicePurpose::Embedding)
        .unwrap();
    assert!(matches!(
        embedding.binding(),
        ServiceBinding::Broker {
            purpose: ServicePurpose::Embedding,
            ..
        }
    ));
    assert_eq!(embedding.mode(), ServiceMode::BrokerNative);
    assert_eq!(embedding.credential(), Some("broker-access"));
    assert_eq!(embedding.execution(), None);
    assert!(matches!(
        f.issuer.service(&installation, ServicePurpose::Rerank),
        Err(ServiceUseError::Disabled)
    ));
    // A Broker provider can never hold a local or direct model service.
    for service in [local_ai(), AiService::Disabled] {
        let mut config = broker_provider(AiService::Broker, AiService::Broker);
        config.rerank = service.clone();
        assert_eq!(
            config.validate_ai_services().is_ok(),
            matches!(service, AiService::Disabled)
        );
    }
}

/// Remote record storage is a remote request: the installation's own callers need the
/// external permission (a role inherits its parent's); Broker users need only their bearer.
#[test]
fn remote_record_storage_requires_the_remote_request_permission() {
    let remote = Permission::External(ExternalEffect::RemoteRequest);
    for parent_remote in [true, false] {
        let mut runtime = vec![
            Permission::ManageAccessGrants,
            Permission::Read(Module::Memory),
        ];
        if parent_remote {
            runtime.push(remote);
        }
        let f = fixture(&runtime);
        signed_in_broker(&f);
        let owner = f.issuer.installation_principal();
        let scout = f.tool_role(Role::Scout, &[Permission::Read(Module::Memory)]);
        let issued = f
            .issuer
            .issue_role(
                &owner,
                &scout,
                f.project(0),
                &[Permission::Read(Module::Memory)],
                Duration::from_secs(60),
            )
            .unwrap();
        let role = f
            .issuer
            .verify_role(issued.bearer.expose_for_transport())
            .unwrap();
        for principal in [&owner, &role] {
            let service = f.issuer.service(principal, ServicePurpose::RecordStorage);
            if parent_remote {
                assert_eq!(service.unwrap().mode(), ServiceMode::BrokerNative);
            } else {
                assert!(matches!(
                    service,
                    Err(ServiceUseError::Auth(AuthError::Denied))
                ));
            }
        }
        // The role still cannot be granted the effect itself.
        assert!(
            f.issuer
                .issue_role(
                    &owner,
                    &scout,
                    f.project(0),
                    &[remote],
                    Duration::from_secs(60)
                )
                .is_err()
        );
        for web in [true, false] {
            let session = broker_session(&f, web);
            assert_eq!(
                f.issuer
                    .service(&session, ServicePurpose::RecordStorage)
                    .unwrap()
                    .mode(),
                ServiceMode::BrokerIncoming
            );
        }
    }
}
