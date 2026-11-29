// Shared real Source/Auth fixture for unit and compiled-CLI ingress tests.
use super::{NativeInstallPolicy, SourcePolicy, SourceServer};
use graphit_auth::{AuthPolicy, Permission, WebPolicy, profile::ProfileLimits};
use graphit_core::{
    artifact_store::{
        CopyLimits, CopyPolicy, RetainedBytesLimits, RetainedFileSet, SnapshotPolicy,
        SourceReadLimits,
    },
    brand::Brand,
    file_lock::Cancellation,
    git_checkout::GitCheckout,
    project_identity::{ProjectId, ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
    version_context::VersionContext,
};
use graphit_daemon::auth_startup::{DaemonAuth, StartupPolicy};
use graphit_hub::{
    NativeBinding, native::ContentLimits, policy::RequestContext, registry::HubRegistry,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub server: SourceServer,
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "used by Linux Source shutdown fixtures")
    )]
    pub stop: CancellationToken,
    pub raw: String,
    pub auth: Arc<DaemonAuth>,
    pub paths: InstallationPaths,
    pub projects: Arc<Vec<(ProjectPaths, ProjectId, VersionContext)>>,
}

pub fn fixture(permissions: &[Permission], brand: Brand, binding: NativeBinding) -> Fixture {
    fixture_with_projects(permissions, brand, binding, &["project"])
}

pub fn fixture_with_projects(
    permissions: &[Permission],
    brand: Brand,
    binding: NativeBinding,
    names: &[&str],
) -> Fixture {
    fixture_with_projects_and_authority(permissions, &[], brand, binding, names)
}

/// The runtime owner holds `permissions` plus the `administrative` ones.
pub fn fixture_with_projects_and_authority(
    permissions: &[Permission],
    administrative: &[Permission],
    brand: Brand,
    binding: NativeBinding,
    names: &[&str],
) -> Fixture {
    fixture_with_web_read_providers(permissions, administrative, brand, binding, names, &[])
}

/// Web users of `providers` may read imported AST/Knowledge and installed Hub content.
pub(crate) fn fixture_with_web_read_providers(
    permissions: &[Permission],
    administrative: &[Permission],
    brand: Brand,
    binding: NativeBinding,
    names: &[&str],
    providers: &[&str],
) -> Fixture {
    let mut runtime = permissions.to_vec();
    runtime.extend_from_slice(administrative);
    fixture_with_policy(
        AuthPolicy {
            runtime,
            local: permissions.to_vec(),
            web: providers
                .iter()
                .map(|provider| WebPolicy {
                    provider: (*provider).to_owned(),
                    user: Vec::new(),
                    imported_reads: true,
                })
                .collect(),
            ..AuthPolicy::default()
        },
        brand,
        binding,
        names,
    )
}

pub(crate) fn fixture_with_policy(
    authority: AuthPolicy,
    brand: Brand,
    binding: NativeBinding,
    names: &[&str],
) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let paths = InstallationPaths::resolve(
        brand,
        temp.path(),
        None,
        Some(&temp.path().join("installation")),
    )
    .unwrap();
    let cancel = Cancellation::default();
    let content = ContentLimits {
        max_input_bytes: 65536,
        max_output_bytes: 65536,
        max_depth: 32,
        max_nodes: 4096,
        max_scalar_bytes: 4096,
        max_collection_entries: 64,
    };
    let ctx =
        RequestContext::new(content, &cancel, Instant::now() + Duration::from_secs(30)).unwrap();
    let policy = StartupPolicy {
        profiles: ProfileLimits {
            bytes: 65536,
            nodes: 4096,
            scalar_bytes: 4096,
            collection_entries: 64,
            providers: 16,
            profiles: 16,
        },
        authority,
    };
    let project_paths: Vec<_> = names
        .iter()
        .map(|name| {
            let root = temp.path().join(name);
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("raw"), "actual native payload").unwrap();
            ProjectPaths::at(&root, &paths).unwrap()
        })
        .collect();
    let auth = Arc::new(DaemonAuth::start(&paths, policy, &ctx).unwrap());
    let raw = {
        let key = auth.runtime().check(ctx.snapshot()).unwrap();
        String::from_utf8(key.secret(ctx.snapshot()).unwrap().to_vec()).unwrap()
    };
    let projects: Vec<_> = project_paths
        .into_iter()
        .zip(names)
        .map(|(project, name)| {
            let id = ProjectIdentityStore::at(&project)
                .writer(Duration::from_secs(5), &cancel)
                .unwrap()
                .ensure(&ProjectMetadata::new(name).unwrap())
                .unwrap()
                .id();
            let checkout =
                GitCheckout::inspect(project.root(), Duration::from_secs(5), &cancel).unwrap();
            let version =
                VersionContext::select(&project, checkout.as_checkout(), "", None, "").unwrap();
            (project, id, version)
        })
        .collect();
    let retained = RetainedBytesLimits::new(65536, 32).unwrap();
    let native_config = graphit_core::config::ConfigSnapshot::new(paths.brand(), []).unwrap();
    let native_original = graphit_core::file_io::SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    );
    let policy = SourcePolicy {
        graph_query: graphit_ast::icebug_query::QueryOptions {
            buffer_pool_bytes: 128 * 1024 * 1024,
            query_threads: 2,
            max_rows: (content).max_collection_entries,
            max_bytes: (content).max_output_bytes,
            max_depth: (content).max_depth,
        },
        installation: paths.clone(),
        native_install: NativeInstallPolicy::capture(&native_config, &native_original).unwrap(),
        content,
        timeout: Duration::from_secs(30),
        file: SnapshotPolicy::new(
            CopyPolicy::FollowLinks,
            CopyLimits::new(1048576, 128).unwrap(),
            RetainedFileSet::new([], retained).unwrap(),
            retained,
        )
        .unwrap(),
        read: SourceReadLimits::new(65536, 4096, 1048576).unwrap(),
        path: retained,
        binding,
        registry: {
            let graphit_core::artifact_store::StoreOwner::Installation { installation_id } =
                auth.installation().owner()
            else {
                unreachable!()
            };
            let config =
                graphit_core::config::ConfigSnapshot::new(auth.installation().brand(), []).unwrap();
            HubRegistry::global(
                &paths,
                installation_id,
                graphit_hub::policy::HubResourcePolicy::resolve(&config)
                    .unwrap()
                    .hub(),
            )
            .unwrap()
        },
    };
    let projects = Arc::new(projects);
    let stop = CancellationToken::new();
    let server =
        SourceServer::new(auth.clone(), projects.clone(), 0, policy, stop.clone()).unwrap();
    Fixture {
        temp,
        server,
        stop,
        raw,
        auth,
        paths,
        projects,
    }
}
