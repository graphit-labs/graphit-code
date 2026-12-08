use super::memory_api::{MemoryHeadReadLimits, MemoryStoreReadLimits, MemoryStoreWriteLimits};
use graphit_auth::*;
use graphit_auth::{profile::ProfileLimits, store::AuthStore};
use graphit_core::{
    artifact_store::PublicationScope,
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationId,
    module_settings::Module,
    native_path::NativePath,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::RuntimeKeyOwner,
    version_context::{Checkout, VersionContext},
};
use graphit_hub::{
    ArtifactType, NativeBinding, ProjectionLimits, SourceOrigin, SourceRecord, SourceRef,
    native::{ContentLimits, Role},
    policy::RequestContext,
};
use std::{
    num::{NonZeroU32, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
pub fn request(cancel: &Cancellation) -> RequestContext<'_> {
    request_until(cancel, Instant::now() + Duration::from_secs(120))
}
pub fn request_until(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 1048576,
            max_output_bytes: 1048576,
            max_depth: 64,
            max_nodes: 65536,
            max_scalar_bytes: 65536,
            max_collection_entries: 65536,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
pub fn read_limits() -> MemoryStoreReadLimits {
    MemoryStoreReadLimits {
        max_query_bytes: NonZeroUsize::new(4 * 1024 * 1024).unwrap(),
        batch_rows: NonZeroU32::new(16).unwrap(),
    }
}
pub fn write_limits() -> MemoryStoreWriteLimits {
    MemoryStoreWriteLimits {
        max_input_bytes: NonZeroUsize::new(1024 * 1024).unwrap(),
        max_row_bytes: NonZeroUsize::new(2 * 1024 * 1024).unwrap(),
        read: read_limits(),
    }
}
pub struct Fixture {
    pub installation: PublicationScope,
    pub project: PublicationScope,
    pub version: VersionContext,
    pub root: PathBuf,
    runtime: Arc<RuntimeKeyOwner>,
    _temp: tempfile::TempDir,
}
impl Fixture {
    pub fn new(ctx: &RequestContext<'_>, version: &str) -> Self {
        Self::new_for(ctx, version, "01KSH1CRFFG8Z74B5ZS78WW808")
    }
    pub fn new_for(ctx: &RequestContext<'_>, version: &str, project_id: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&root).unwrap();
        let install =
            InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
        let private = {
            std::fs::create_dir_all(install.root().parent().unwrap()).unwrap();
            match graphit_fs::create_private_directory(install.root()) {
                Ok(_) => (),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(error) => panic!("private credential root: {error}"),
            }
            install.root().to_owned()
        };
        let runtime = Arc::new(RuntimeKeyOwner::start(private, ctx.snapshot()).unwrap());
        let paths = ProjectPaths::at(&root, &install).unwrap();
        let root = paths.root().to_owned();
        let project_id = project_id.parse().unwrap();
        ProjectIdentityStore::at(&paths)
            .writer(Duration::from_secs(5), ctx.snapshot().cancellation())
            .unwrap()
            .ensure_with_id(&ProjectMetadata::new("memory-fixture").unwrap(), project_id)
            .unwrap();

        let installation = PublicationScope::installation(
            &install,
            InstallationId::new("native-memory-test").unwrap(),
            [root.clone()],
        )
        .unwrap();
        let project = PublicationScope::project(&paths, project_id).unwrap();
        let version = VersionContext::select(&paths, Checkout::NonGit, version, None, "").unwrap();

        Self {
            installation,
            project,

            version,
            root,
            runtime,
            _temp: temp,
        }
    }
    pub fn selection(&self) -> ProjectSelection<'_> {
        ProjectSelection {
            scope: &self.project,
            version: &self.version,
        }
    }
    pub fn issuer(&self) -> RoleIssuer {
        let store =
            AuthStore::new(self.installation.owner_root(), ProfileLimits::default()).unwrap();
        let policy = AuthPolicy {
            runtime: PERMISSIONS.to_vec(),
            ..AuthPolicy::default()
        };
        RoleIssuer::new(
            &self.installation,
            Arc::clone(&self.runtime),
            Arc::new(store),
            policy,
        )
        .unwrap()
    }
    /// The installation owner acting in this fixture's project.
    #[allow(dead_code, reason = "shared fixture")]
    pub fn principal(&self, issuer: &RoleIssuer) -> Principal {
        issuer
            .installation_principal()
            .with_project(self.selection())
            .unwrap()
    }
    /// A helper-agent role principal holding exactly `permissions` in this project.
    #[allow(
        dead_code,
        reason = "shared fixture; roles are exercised by some suites"
    )]
    pub fn role(&self, issuer: &RoleIssuer, role: Role, permissions: &[Permission]) -> Principal {
        let source = SourceRef::restore(
            SourceRecord {
                remote_file_origin: None,
                archive_sha256: None,
                origin: SourceOrigin::LocalLink,
                producer: "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap(),
                artifact_type: ArtifactType::Agent,
                id: format!("roles/{role:?}"),
                physical_id: None,
                version: "1.0.0".into(),
                root: NativePath::new(self.root.clone()).unwrap(),
            },
            ProjectionLimits::new(128, 32, 128, 32).unwrap(),
        )
        .unwrap();
        let definition =
            RoleDefinition::new(role, &source, NativeBinding::KiroV3, permissions, [1; 32])
                .unwrap();
        let issued = issuer
            .issue_role(
                &issuer.installation_principal(),
                &definition,
                self.selection(),
                permissions,
                Duration::from_secs(3600),
            )
            .unwrap();
        issuer
            .verify_role(issued.bearer.expose_for_transport())
            .unwrap()
    }
}

pub const PERMISSIONS: [Permission; 9] = [
    Permission::Read(Module::Memory),
    Permission::Read(Module::Answer),
    Permission::MutateModule(Module::Answer),
    Permission::WriteMemory,
    Permission::WriteFencedMemory,
    Permission::Read(Module::Task),
    Permission::WriteTask,
    Permission::ManageAccessGrants,
    Permission::Delegate,
];

#[allow(
    dead_code,
    reason = "shared fixture; head scans are exercised by memory_store integration tests"
)]
pub fn head_limits() -> MemoryHeadReadLimits {
    let r = read_limits();
    MemoryHeadReadLimits {
        batch_rows: r.batch_rows,
    }
}
