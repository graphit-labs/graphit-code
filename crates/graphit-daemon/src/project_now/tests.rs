//! Native consumer tests use public SDK operations and temporary private storage.
use super::*;
use graphit_auth::{
    AuthPolicy, RoleDefinition, RoleIssuer,
    profile::{
        AiService, LocalCredentials, ProfileCredentials, ProfileData, ProfileLimits,
        ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::{AuthPublicationEffect, AuthStore},
};
use graphit_core::{
    artifact_store::PublicationScope,
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationIdentityStore,
    module_settings::Module,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::{RuntimeKeyEffect, RuntimeKeyOwner},
    version_context::{Checkout, VersionContext},
};
use graphit_data::{
    knowledge_document_projection as h,
    knowledge_index::{
        KnowledgeIndexContentLimits, KnowledgeIndexWriteLimits, publish_native_authored,
    },
};
use graphit_hub::{
    NativeBinding,
    native::{ContentLimits, Role},
};
use graphit_records::{
    memory_attributes::{MemoryAttributes, MemoryClass},
    memory_store::{CreateMemory, MemoryStoreReadLimits, MemoryStoreWriteLimits},
    task_store::{
        NewSession, NewTask, Session, SessionPatch, Task, TaskGeneration, TaskPatch,
        TaskStoreWriteLimits,
    },
};
use secrecy::SecretString;
use std::{
    num::{NonZeroU32, NonZeroU128, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}
fn content() -> ContentLimits {
    ContentLimits {
        max_input_bytes: 1048576,
        max_output_bytes: 1048576,
        max_depth: 64,
        max_nodes: 65536,
        max_scalar_bytes: 65536,
        max_collection_entries: 65536,
    }
}
fn request(cancel: &Cancellation) -> RequestContext<'_> {
    RequestContext::new(content(), cancel, Instant::now() + Duration::from_secs(120)).unwrap()
}
fn limits() -> ProjectNowLimits {
    ProjectNowLimits {
        task: TaskStoreReadLimits {
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        memory: MemoryHeadReadLimits {
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        knowledge: KnowledgeHeadReadLimits {
            max_slug_bytes: n(256),
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
    }
}

fn task_write() -> TaskStoreWriteLimits {
    TaskStoreWriteLimits {
        read: limits().task,
        references: graphit_records::task_store::TaskReferencesInputLimits {
            max_entries: n(content().max_collection_entries),
            max_text_bytes: n(content().max_input_bytes),
        },
    }
}
fn memory_write() -> MemoryStoreWriteLimits {
    MemoryStoreWriteLimits {
        read: MemoryStoreReadLimits {
            max_query_bytes: n(4 * 1024 * 1024),
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        max_input_bytes: n(1048576),
        max_row_bytes: n(2 * 1048576),
    }
}
fn knowledge_write() -> KnowledgeIndexWriteLimits {
    KnowledgeIndexWriteLimits {
        content: KnowledgeIndexContentLimits {
            max_identifier_bytes: n(256),
        },
    }
}
fn reads_and_writes() -> Vec<Permission> {
    vec![
        Permission::Read(Module::Task),
        Permission::Read(Module::Memory),
        Permission::Read(Module::Knowledge),
        Permission::WriteTask,
        Permission::WriteOwnTask,
        Permission::CoordinateTask,
        Permission::WriteMemory,
        Permission::MutateModule(Module::Knowledge),
    ]
}

struct Fixture {
    issuer: RoleIssuer,
    store: Arc<AuthStore>,
    installation_paths: InstallationPaths,
    peer_root: PathBuf,
    runtime: Arc<RuntimeKeyOwner>,
    project: PublicationScope,

    version: VersionContext,
    paths: ProjectPaths,
    root: PathBuf,
    _directory: tempfile::TempDir,
}
impl Fixture {
    fn new(ctx: &RequestContext<'_>, permissions: &[Permission]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        let peer_root = directory.path().join("peer-project");
        let installation_root = directory.path().join("installation");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&peer_root).unwrap();
        let install = InstallationPaths::resolve(
            Brand::new("now-test").unwrap(),
            &root,
            None,
            Some(&installation_root),
        )
        .unwrap();
        graphit_fs::create_private_directory(install.root()).unwrap();
        let identity = InstallationIdentityStore::new(&install)
            .unwrap()
            .ensure(Duration::from_secs(5), ctx.snapshot().cancellation())
            .unwrap();
        let runtime = Arc::new(
            RuntimeKeyOwner::start(install.root().to_path_buf(), ctx.snapshot())
                .ok()
                .unwrap(),
        );
        let paths = ProjectPaths::at(&root, &install).unwrap();
        let root = paths.root().to_owned();
        let peer_root = ProjectPaths::at(&peer_root, &install)
            .unwrap()
            .root()
            .to_owned();
        let project_identity = ProjectIdentityStore::at(&paths)
            .writer(Duration::from_secs(5), ctx.snapshot().cancellation())
            .unwrap()
            .ensure(&ProjectMetadata::new("now-fixture").unwrap())
            .unwrap();
        let installation = PublicationScope::installation(
            &install,
            identity.unit_id().clone(),
            [install.root().to_owned(), root.clone(), peer_root.clone()],
        )
        .unwrap();
        let project = PublicationScope::project(&paths, project_identity.id()).unwrap();
        let version = VersionContext::select(&paths, Checkout::NonGit, "main", None, "").unwrap();
        let store = Arc::new(AuthStore::new(install.root(), ProfileLimits::default()).unwrap());
        let policy = AuthPolicy {
            runtime: permissions.to_vec(),
            local: permissions.to_vec(),
            ..AuthPolicy::default()
        };
        let issuer =
            RoleIssuer::new(&installation, runtime.clone(), store.clone(), policy).unwrap();
        Self {
            issuer,
            store,
            installation_paths: install,
            peer_root,
            runtime,
            project,
            version,
            paths,
            root,
            _directory: directory,
        }
    }
    fn publish_local(&self) {
        let result = self
            .store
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
                        name: "temporary-local".into(),
                        provider: "local".into(),
                        username: "native-fixture".into(),
                        organization: None,
                        teams: vec![],
                        credentials: ProfileCredentials::Local(LocalCredentials {
                            anonymous: false,
                            mcp_key: Some(Secret::new(SecretString::from(
                                "temporary-native-local-key",
                            ))),
                            broker_key: None,
                            embedding_api_key: None,
                            rerank_api_key: None,
                            s3: None,
                        }),
                    },
                    1,
                )?;
                doc.activate("temporary-local")
            })
            .unwrap();
        assert_eq!(result, AuthPublicationEffect::Applied);
    }
    fn selection(&self) -> ProjectSelection<'_> {
        self.selection_for(&self.version)
    }
    fn selection_for<'a>(&'a self, version: &'a VersionContext) -> ProjectSelection<'a> {
        ProjectSelection {
            scope: &self.project,
            version,
        }
    }
    /// The runtime owner, authenticated by its key, acting in this project.
    fn principal(&self, ctx: &RequestContext<'_>) -> Principal {
        self.principal_for(ctx, &self.version)
    }
    fn principal_for(&self, ctx: &RequestContext<'_>, version: &VersionContext) -> Principal {
        self.issuer
            .authenticate_runtime(&self.secret(ctx))
            .unwrap()
            .with_project(self.selection_for(version))
            .unwrap()
    }
    fn secret(&self, ctx: &RequestContext<'_>) -> String {
        String::from_utf8(
            self.runtime
                .check(ctx.snapshot())
                .unwrap()
                .secret(ctx.snapshot())
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    }
    fn remove(&self, ctx: &RequestContext<'_>) {
        let outcome = self.runtime.remove(ctx.snapshot());
        assert_eq!(outcome.unwrap(), RuntimeKeyEffect::Applied);
    }
}
fn session_input(key: &str) -> NewSession {
    NewSession {
        title: key.into(),
        description: "Native Now fixture demand".into(),
        strategy: "Read actual heads".into(),
    }
}
fn task_input(session_id: SessionId, key: &str) -> NewTask {
    NewTask {
        commit: None,
        session_id,
        parent_id: None,
        depends_on: vec![],
        title: key.into(),
        description: "Native Now fixture work".into(),
        task_type: "task".into(),
        priority: 2,
        schedule: None,
        acceptance: vec!["Produce fixture outcome".into()],
    }
}
async fn set_task(
    ctx: &RequestContext<'_>,
    write: &Principal,
    id: TaskId,
    status: TaskStatus,
) -> Task {
    NativeTaskStore::update_task(
        ctx.snapshot(),
        write,
        id,
        TaskPatch {
            status: Some(status),
            ..TaskPatch::default()
        },
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap()
}
async fn start_session(ctx: &RequestContext<'_>, write: &Principal, id: SessionId) -> Session {
    NativeTaskStore::update_session(
        ctx.snapshot(),
        write,
        id,
        SessionPatch {
            status: Some(TaskStatus::InProgress),
            ..SessionPatch::default()
        },
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap()
}
fn memory_input(key: &str) -> CreateMemory {
    CreateMemory {
        title: key.into(),
        body: "PRIVATE_BODY_MUST_NOT_BE_WIRE".into(),
        attributes: MemoryAttributes {
            classification: MemoryClass::Decision,
            mandatory: false,
            important: true,
        },
        tags: vec![],
        references: None,
    }
}
fn page(slug: &str, at: Option<SystemTime>) -> h::AuthoredPageFields<'_> {
    h::AuthoredPageFields {
        slug: Some(slug),
        title: Some(slug),
        body: Some("PRIVATE_KNOWLEDGE_BODY"),
        kind: Some("page"),
        summary: Some("Private summary"),
        description: None,
        summary_truncated: false,
        source_path: "private/wiki.md",
        physical_digest: None,
        compilation_digest: h::CompilationDigest32::from_bytes([1; 32]),
        recipe: h::RecipeFields {
            id: h::AUTHORED_RECIPE_ID,
            parameters: Some(h::AuthoredParameters {
                fallback_title: "fallback",
                kind_on_absent: "page",
                max_summary_bytes: n(256),
            }),
        },
        updated_at: at,
        stale_since: None,
        stale_after: None,
        resolved_wiki_targets: &[],
    }
}
fn prepared<'data, 'context>(
    ctx: &'context RequestContext<'_>,
    pages: &[h::AuthoredPageFields<'data>],
) -> h::PreparedKnowledgeDocumentRows<'data, 'context> {
    h::prepare(
        ctx.snapshot(),
        pages,
        &[],
        h::KnowledgeDocumentProjectionLimits {
            max_documents: n(128),
            max_observations: n(128),
            max_rows: n(1024),
            max_field_bytes: n(65536),
            max_text_bytes: n(4 * 1024 * 1024),
        },
    )
    .unwrap()
}
async fn seed(principal: &Principal, ctx: &RequestContext<'_>, with_tasks: bool) {
    seed_scope(principal, ctx, with_tasks, "seed-knowledge").await;
}
async fn seed_scope(
    write: &Principal,
    ctx: &RequestContext<'_>,
    with_tasks: bool,
    knowledge_slug: &str,
) {
    if with_tasks {
        let session = NativeTaskStore::create_session(
            ctx.snapshot(),
            write,
            session_input("seed-session"),
            graphit_records::reference_projection::AuthoredReferencesField::Omitted,
            task_write(),
        )
        .await
        .unwrap();
        let task = NativeTaskStore::create_task(
            ctx.snapshot(),
            write,
            task_input(session.id, "seed-task"),
            graphit_records::reference_projection::AuthoredReferencesField::Omitted,
            task_write(),
        )
        .await
        .unwrap();
        set_task(ctx, write, task.specification.id, TaskStatus::InProgress).await;
        start_session(ctx, write, session.id).await;
    }
    NativeMemoryStore::create(
        ctx.snapshot(),
        write,
        memory_input("seed-memory"),
        memory_write(),
    )
    .await
    .unwrap();
    let pages = [page(knowledge_slug, Some(UNIX_EPOCH))];
    publish_native_authored(
        ctx.snapshot(),
        write,
        &prepared(ctx, &pages),
        knowledge_write(),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn native_two_projects_share_caller_without_sharing_any_section() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    let caller = f.principal(&ctx);
    seed(&caller, &ctx, true).await;
    let peer_paths = ProjectPaths::at(&f.peer_root, &f.installation_paths).unwrap();
    let peer_identity = ProjectIdentityStore::at(&peer_paths)
        .writer(Duration::from_secs(5), ctx.snapshot().cancellation())
        .unwrap()
        .ensure(&ProjectMetadata::new("peer-project").unwrap())
        .unwrap();
    let peer = PublicationScope::project(&peer_paths, peer_identity.id()).unwrap();
    let peer_version =
        VersionContext::select(&peer_paths, Checkout::NonGit, "main", None, "").unwrap();
    let peer_caller = caller
        .with_project(ProjectSelection {
            scope: &peer,
            version: &peer_version,
        })
        .unwrap();
    let absent = read_project_now(&peer_caller, &ctx, limits())
        .await
        .unwrap();
    assert_eq!(absent.project_id(), peer_identity.id());
    empty(absent.sections().tasks(), SectionAvailability::NoCorpus);
    empty(absent.sections().sessions(), SectionAvailability::NoCorpus);
    empty(absent.sections().memories(), SectionAvailability::NoCorpus);
    empty(absent.sections().knowledge(), SectionAvailability::NoCorpus);
    seed_scope(&peer_caller, &ctx, true, "peer-knowledge").await;
    let first = read_project_now(&caller, &ctx, limits()).await.unwrap();
    let second = read_project_now(&peer_caller, &ctx, limits())
        .await
        .unwrap();
    assert_ne!(first.project_id(), second.project_id());
    assert_eq!(second.project_id(), peer_identity.id());
    assert_eq!(first.sections().tasks().total(), Some(1));
    assert_eq!(second.sections().tasks().total(), Some(1));
    assert_ne!(
        first.sections().tasks().items()[0].id,
        second.sections().tasks().items()[0].id
    );
    assert_eq!(
        first.sections().tasks().items()[0].session_id,
        first.sections().sessions().items()[0].id
    );
    assert_eq!(
        second.sections().tasks().items()[0].session_id,
        second.sections().sessions().items()[0].id
    );
    assert_eq!(first.sections().sessions().total(), Some(1));
    assert_eq!(second.sections().sessions().total(), Some(1));
    assert_ne!(
        first.sections().sessions().items()[0].id,
        second.sections().sessions().items()[0].id
    );
    assert_eq!(first.sections().memories().total(), Some(1));
    assert_eq!(second.sections().memories().total(), Some(1));
    assert_ne!(
        first.sections().memories().items()[0].id,
        second.sections().memories().items()[0].id
    );
    assert_eq!(first.sections().knowledge().total(), Some(1));
    assert_eq!(second.sections().knowledge().total(), Some(1));
    assert_eq!(
        first.sections().knowledge().items()[0].slug,
        "seed-knowledge"
    );
    assert_eq!(
        second.sections().knowledge().items()[0].slug,
        "peer-knowledge"
    );
    f.remove(&ctx);
}

#[tokio::test]
async fn native_local_caller_and_incomplete_task_preserve_other_corpora() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    assert!(
        f.issuer
            .authenticate_local("temporary-native-local-key")
            .is_err()
    );
    f.publish_local();
    assert!(f.issuer.authenticate_local("wrong").is_err());
    let caller = f
        .issuer
        .authenticate_local("temporary-native-local-key")
        .unwrap()
        .with_project(f.selection())
        .unwrap();
    seed(&caller, &ctx, false).await;
    // A present native index directory without SDK metadata fails acquisition.
    drop(graphit_fs::create_private_directory(&f.project.runtime_root().join("task")).unwrap());
    drop(
        graphit_fs::create_private_directory(&f.project.runtime_root().join("task/index.lance"))
            .unwrap(),
    );
    let now = read_project_now(&caller, &ctx, limits()).await.unwrap();
    failed(now.sections().tasks(), NowErrorCode::Unavailable);
    failed(now.sections().sessions(), NowErrorCode::Unavailable);
    assert_eq!(
        now.sections().memories().availability(),
        SectionAvailability::Available
    );
    assert_eq!(now.sections().memories().total(), Some(1));
    assert_eq!(
        now.sections().knowledge().availability(),
        SectionAvailability::Available
    );
    assert_eq!(now.sections().knowledge().total(), Some(1));
    assert_eq!(now.sections().knowledge().items()[0].slug, "seed-knowledge");
    f.remove(&ctx);
}

fn failed<T: Serialize>(section: &NowSection<T>, error: NowErrorCode) {
    assert_eq!(section.availability(), SectionAvailability::Failed);
    assert!(section.items().is_empty());
    assert_eq!(section.total(), None);
    assert_eq!(section.has_more(), None);
    assert_eq!(section.error(), Some(error));
    let value = serde_json::to_value(section).unwrap();
    assert!(value["total"].is_null());
    assert!(value["has_more"].is_null());
}
fn empty<T>(section: &NowSection<T>, availability: SectionAvailability) {
    assert_eq!(section.availability(), availability);
    assert!(section.items().is_empty());
    assert_eq!(section.total(), Some(0));
    assert_eq!(section.has_more(), Some(false));
    assert_eq!(section.error(), None);
}

#[tokio::test]
async fn native_no_corpus_partial_policy_and_all_denied_keep_real_identity() {
    for permissions in [
        reads_and_writes(),
        vec![Permission::Read(Module::Task)],
        vec![],
    ] {
        let cancel = Cancellation::default();
        let ctx = request(&cancel);
        let f = Fixture::new(&ctx, &permissions);
        let caller = f.principal(&ctx);
        let now = read_project_now(&caller, &ctx, limits()).await.unwrap();
        assert_eq!(
            now.project_id(),
            project_identity(ctx.snapshot(), f.selection()).unwrap()
        );
        if permissions.is_empty() {
            failed(now.sections().tasks(), NowErrorCode::Forbidden);
            failed(now.sections().sessions(), NowErrorCode::Forbidden);
        } else {
            empty(now.sections().tasks(), SectionAvailability::NoCorpus);
            empty(now.sections().sessions(), SectionAvailability::NoCorpus);
        }
        if permissions.len() <= 1 {
            failed(now.sections().memories(), NowErrorCode::Forbidden);
            failed(now.sections().knowledge(), NowErrorCode::Forbidden);
        } else {
            empty(now.sections().memories(), SectionAvailability::NoCorpus);
            empty(now.sections().knowledge(), SectionAvailability::NoCorpus);
        }
        assert!(!f.project.runtime_root().join("task").exists());
        assert!(!f.project.runtime_root().join("memory").exists());
        assert!(!f.project.runtime_root().join("knowledge").exists());
        f.remove(&ctx);
    }
}

#[tokio::test]
async fn native_populated_sdk_lifecycle_counts_metadata_and_allowlist() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    let caller = f.principal(&ctx);
    let write = caller.clone();
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("active-session"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let completed = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "completed"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    set_task(
        &ctx,
        &write,
        completed.specification.id,
        TaskStatus::Completed,
    )
    .await;
    let cancelled = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "cancelled"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    set_task(
        &ctx,
        &write,
        cancelled.specification.id,
        TaskStatus::Cancelled,
    )
    .await;
    let active_task = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "active-task"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let owned = set_task(
        &ctx,
        &write,
        active_task.specification.id,
        TaskStatus::InProgress,
    )
    .await;
    let active_session = start_session(&ctx, &write, session.id).await;
    let memory_write_admission = caller.clone();
    let memory = NativeMemoryStore::create(
        ctx.snapshot(),
        &memory_write_admission,
        memory_input("memory-title"),
        memory_write(),
    )
    .await
    .unwrap();
    let other = VersionContext::select(&f.paths, Checkout::NonGit, "other", None, "").unwrap();
    let knowledge_write_admission = f.principal_for(&ctx, &other);
    let pages = [
        page("negative", Some(UNIX_EPOCH - Duration::from_nanos(100))),
        page("unknown", None),
    ];
    publish_native_authored(
        ctx.snapshot(),
        &knowledge_write_admission,
        &prepared(&ctx, &pages),
        knowledge_write(),
    )
    .await
    .unwrap();
    let now = read_project_now(&f.principal_for(&ctx, &other), &ctx, limits())
        .await
        .unwrap();
    let tasks = now.sections().tasks();
    assert_eq!(tasks.total(), Some(1));
    assert_eq!(tasks.items()[0].id, owned.specification.id);
    assert_eq!(tasks.items()[0].owner, owned.ownership.owner.unwrap());
    let sessions = now.sections().sessions();
    assert_eq!(sessions.total(), Some(1));
    assert_eq!(sessions.items()[0].id, active_session.id);
    assert_eq!(sessions.items()[0].completed_tasks, 1);
    assert_eq!(sessions.items()[0].total_tasks, 2);
    let memories = now.sections().memories();
    assert_eq!(memories.total(), Some(1));
    assert_eq!(memories.items()[0].updated_by, memory.updated_by);
    assert_eq!(
        now.sections().knowledge().items()[0].updated_at.as_deref(),
        Some("-100")
    );
    assert_eq!(now.sections().knowledge().items()[1].updated_at, None);
    let wire = serde_json::to_value(&now).unwrap();
    keys(&wire, &["project_id", "generated_at", "sections"]);
    keys(
        &wire["sections"],
        &["tasks", "sessions", "memories", "knowledge"],
    );
    for name in ["tasks", "sessions", "memories", "knowledge"] {
        keys(
            &wire["sections"][name],
            &["availability", "items", "total", "has_more", "error"],
        );
    }
    keys(
        &wire["sections"]["tasks"]["items"][0],
        &["id", "session_id", "title", "owner", "updated_at"],
    );
    keys(
        &wire["sections"]["sessions"]["items"][0],
        &[
            "id",
            "title",
            "owner",
            "updated_at",
            "completed_tasks",
            "total_tasks",
        ],
    );
    keys(
        &wire["sections"]["memories"]["items"][0],
        &["id", "title", "updated_by", "updated_at"],
    );
    keys(
        &wire["sections"]["knowledge"]["items"][0],
        &["slug", "title", "updated_at"],
    );
    // The Now subscriber decodes exactly what the publisher sends.
    let relayed: crate::broker_wire::NowSnapshotData =
        serde_json::from_value(wire.clone()).unwrap();
    assert!(relayed.valid());
    assert!(!wire.to_string().contains("PRIVATE_"));
    assert!(!wire.to_string().contains(f.root.to_str().unwrap()));
    assert_eq!(
        wire["sections"]["knowledge"]["items"][1]["updated_at"],
        serde_json::Value::Null
    );
    // Knowledge first publication confirms real default/named SDK pins. A
    // subsequent native Task write materializes only its selected named version.
    let named_task = f.principal_for(&ctx, &other);
    NativeTaskStore::create_task(
        ctx.snapshot(),
        &named_task,
        task_input(session.id, "named-only-task"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let default_now = read_project_now(&caller, &ctx, limits()).await.unwrap();
    assert_eq!(default_now.project_id(), now.project_id());
    assert_eq!(default_now.sections().knowledge().total(), Some(2));
    assert_eq!(default_now.sections().sessions().items()[0].total_tasks, 2);
    let named_now = read_project_now(&f.principal_for(&ctx, &other), &ctx, limits())
        .await
        .unwrap();
    assert_eq!(named_now.sections().knowledge().total(), Some(2));
    assert_eq!(named_now.sections().sessions().items()[0].total_tasks, 3);
    assert_eq!(
        named_now.sections().knowledge().items()[0].title,
        "negative"
    );
    f.remove(&ctx);
}

#[tokio::test]
async fn native_published_empty_sections_are_available() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    let caller = f.principal(&ctx);
    let task = caller.clone();
    NativeTaskStore::create_session(
        ctx.snapshot(),
        &task,
        session_input("open-empty-session"),
        graphit_records::reference_projection::AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let memory = caller.clone();
    let saved = NativeMemoryStore::create(
        ctx.snapshot(),
        &memory,
        memory_input("deleted-memory"),
        memory_write(),
    )
    .await
    .unwrap();
    NativeMemoryStore::delete(ctx.snapshot(), &memory, saved.id, memory_write())
        .await
        .unwrap();
    let knowledge = caller.clone();
    publish_native_authored(
        ctx.snapshot(),
        &knowledge,
        &prepared(&ctx, &[]),
        knowledge_write(),
    )
    .await
    .unwrap();
    let now = read_project_now(&caller, &ctx, limits()).await.unwrap();
    empty(now.sections().tasks(), SectionAvailability::Available);
    empty(now.sections().sessions(), SectionAvailability::Available);
    empty(now.sections().memories(), SectionAvailability::Available);
    empty(now.sections().knowledge(), SectionAvailability::Available);
    f.remove(&ctx);
}

fn keys(value: &serde_json::Value, expected: &[&str]) {
    let actual: std::collections::BTreeSet<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(actual, expected.iter().copied().collect());
}
fn id(value: u128) -> NonZeroU128 {
    NonZeroU128::new(value).unwrap()
}
fn task_head(value: u128, updated_at: u64) -> TaskActivityHead {
    TaskActivityHead {
        id: TaskId::new(id(value)),
        session_id: SessionId::new(id(1)),
        title: format!("task-{value}"),
        status: TaskStatus::InProgress,
        owner: Some("a".repeat(64)),
        claimed_at: Some(1),
        updated_at,
    }
}
fn session_head(value: u128) -> SessionHead {
    SessionHead {
        id: SessionId::new(id(value)),
        title: format!("session-{value}"),
        status: TaskStatus::InProgress,
        owner: Some("a".repeat(64)),
        completed_tasks: 1,
        total_tasks: 3,
        updated_at: 7,
        progress_summary: None,
        next_step: None,
    }
}

#[test]
fn projection_activity_totals_top20_numeric_order_and_all_contributors() {
    let mut heads: Vec<_> = (1..=24).rev().map(|i| task_head(i, 7)).collect();
    heads[0].owner = Some("b".repeat(64));
    let mut absent = task_head(31, 8);
    absent.owner = None;
    let mut completed = task_head(32, 8);
    completed.status = TaskStatus::Completed;
    heads.extend([absent, completed]);
    let section = tasks_section(heads);
    assert_eq!(section.total(), Some(24));
    assert_eq!(section.items().len(), 20);
    assert_eq!(section.has_more(), Some(true));
    assert_eq!(section.items()[0].id.get().get(), 1);
    assert_eq!(section.items()[19].id.get().get(), 20);
    let owner = "a".repeat(64);
    assert!(active(TaskStatus::InProgress, Some(&owner)));
    assert!(!active(TaskStatus::InProgress, None));
    assert!(!active(TaskStatus::Open, Some(&owner)));
    let mut contributors = vec![task_head(1, 9), task_head(2, 10)];
    contributors[1].owner = Some("b".repeat(64));
    let section = tasks_section(contributors);
    assert_eq!(section.items()[0].owner, "b".repeat(64));
    assert_eq!(section.items()[1].owner, "a".repeat(64));
    let section = sessions_section((1..=24).rev().map(session_head).collect());
    assert_eq!(section.total(), Some(24));
    assert_eq!(section.items()[0].id.get().get(), 1);
    assert_eq!(section.items()[19].total_tasks, 3);
    let memories = (1..=24)
        .rev()
        .map(|i| MemoryActivityHead {
            id: MemoryId::new(id(i)),
            title: "memory".into(),
            updated_by: "b".repeat(64),
            updated_at: 7,
        })
        .collect();
    let section = memories_section(memories);
    assert_eq!(section.total(), Some(24));
    assert_eq!(section.items()[0].id.get().get(), 1);
    assert_eq!(section.has_more(), Some(true));
}

#[test]
fn projection_times_are_lossless_strings_and_unknown_last() {
    assert_eq!(milliseconds_ns(u64::MAX), "18446744073709551615000000");
    assert_eq!(system_time_ns(UNIX_EPOCH).unwrap(), "0");
    // Windows SystemTime represents 100ns ticks. These exact instants exceed
    // i64 nanoseconds in both directions without relying on finer precision.
    let wide = Duration::from_secs(10_000_000_000);
    assert_eq!(
        system_time_ns(UNIX_EPOCH - wide).unwrap(),
        "-10000000000000000000"
    );
    assert_eq!(
        system_time_ns(UNIX_EPOCH + wide).unwrap(),
        "10000000000000000000"
    );
    assert_eq!(
        Observation::at(UNIX_EPOCH - Duration::from_nanos(100))
            .unwrap()
            .generated_at,
        "-100"
    );
    let at = Observation::at(UNIX_EPOCH + Duration::from_nanos(1_234_500)).unwrap();
    assert_eq!(at.generated_at, "1234500");
    let heads = vec![
        KnowledgeHead {
            slug: "unknown".into(),
            title: "".into(),
            updated_at: None,
            source_path: None,
        },
        KnowledgeHead {
            slug: "b".into(),
            title: "".into(),
            updated_at: Some(UNIX_EPOCH - Duration::from_nanos(100)),
            source_path: None,
        },
        KnowledgeHead {
            slug: "a".into(),
            title: "".into(),
            updated_at: Some(UNIX_EPOCH - Duration::from_nanos(100)),
            source_path: None,
        },
        KnowledgeHead {
            slug: "latest".into(),
            title: "".into(),
            updated_at: Some(UNIX_EPOCH + Duration::from_nanos(1_000)),
            source_path: None,
        },
    ];
    let section = knowledge_section(heads);
    assert_eq!(
        section
            .items()
            .iter()
            .map(|h| h.slug.as_str())
            .collect::<Vec<_>>(),
        vec!["latest", "a", "b", "unknown"]
    );
    let wire = serde_json::to_value(section).unwrap();
    assert_eq!(wire["items"][1]["updated_at"], "-100");
    assert!(wire["items"][3]["updated_at"].is_null());
}

#[test]
#[cfg(target_pointer_width = "64")]
fn projection_safe_counts_validate_all_active_sessions_before_top20() {
    let max = usize::try_from(SAFE_COUNT_MAX).unwrap();
    assert_eq!(safe_count(max).unwrap(), SAFE_COUNT_MAX);
    assert_eq!(safe_count(max + 1), Err(NowErrorCode::LimitExceeded));
    let mut heads: Vec<_> = (1..=24).map(session_head).collect();
    heads[23].total_tasks = max + 1;
    failed(&sessions_section(heads), NowErrorCode::LimitExceeded);
    let mut head = session_head(1);
    head.completed_tasks = max;
    head.total_tasks = max;
    let wire = serde_json::to_value(sessions_section(vec![head])).unwrap();
    assert_eq!(
        wire["items"][0]["total_tasks"].as_u64(),
        Some(SAFE_COUNT_MAX)
    );
}

#[test]
fn projection_task_session_errors_and_finite_error_privacy() {
    let observation = TaskHeadObservation::Published {
        generation: TaskGeneration {
            version: 1,
            physical_branch: None,
            inherited_target: None,
        },
        tasks: Ok(vec![task_head(1, 7)]),
        sessions: Err(Box::new(TaskStoreError::Invalid("PRIVATE_ERROR_CAUSE"))),
    };
    let (tasks, sessions) = task_sections(observation);
    assert_eq!(tasks.total(), Some(1));
    failed(&sessions, NowErrorCode::InvalidData);
    let observation = TaskHeadObservation::Published {
        generation: TaskGeneration {
            version: 1,
            physical_branch: None,
            inherited_target: None,
        },
        tasks: Err(Box::new(TaskStoreError::Invalid("PRIVATE_ERROR_CAUSE"))),
        sessions: Err(Box::new(TaskStoreError::CountsUnavailable)),
    };
    let (tasks, sessions) = task_sections(observation);
    failed(&tasks, NowErrorCode::InvalidData);
    failed(&sessions, NowErrorCode::CountsUnavailable);
    assert!(
        !serde_json::to_string(&sessions)
            .unwrap()
            .contains("PRIVATE_")
    );
    assert_eq!(auth_code(&AuthError::Request), NowErrorCode::Unavailable);
    assert_eq!(auth_code(&AuthError::Expired), NowErrorCode::Forbidden);
    assert_eq!(
        auth_code(&AuthError::Unavailable),
        NowErrorCode::Unavailable
    );
    assert_eq!(
        task_code(&TaskStoreError::WrongAdmission),
        NowErrorCode::Forbidden
    );
    assert_eq!(
        task_code(&TaskStoreError::MissingTask),
        NowErrorCode::Unavailable
    );
    assert_eq!(
        memory_code(&MemoryStoreError::IncompleteCorpus),
        NowErrorCode::InvalidData
    );
    assert_eq!(
        memory_code(&MemoryStoreError::Limit("private")),
        NowErrorCode::LimitExceeded
    );
    assert_eq!(
        knowledge_code(&KnowledgeIndexError::DuplicateSlug),
        NowErrorCode::InvalidData
    );
    assert_eq!(
        knowledge_code(&KnowledgeIndexError::Overflow("private")),
        NowErrorCode::LimitExceeded
    );
    let empty = task_sections(TaskHeadObservation::Published {
        generation: TaskGeneration {
            version: 1,
            physical_branch: None,
            inherited_target: None,
        },
        tasks: Ok(vec![]),
        sessions: Ok(vec![]),
    });
    super::tests::empty(&empty.0, SectionAvailability::Available);
    super::tests::empty(&empty.1, SectionAvailability::Available);
}

#[tokio::test]
async fn native_cancelled_and_expired_original_fail_the_whole_read() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    let caller = f.principal(&ctx);
    let unselected = f.issuer.installation_principal();
    assert!(matches!(
        read_project_now(&unselected, &ctx, limits()).await,
        Err(ProjectNowError::Scope(_))
    ));
    let expired_cancel = Cancellation::default();
    let expired = RequestContext::new(
        content(),
        &expired_cancel,
        Instant::now() + Duration::from_millis(50),
    )
    .unwrap();
    tokio::time::sleep(
        expired
            .snapshot()
            .deadline()
            .expect("finite fixture deadline")
            .saturating_duration_since(Instant::now())
            + Duration::from_millis(10),
    )
    .await;
    assert!(
        matches!(read_project_now(&caller, &expired, limits()).await, Err(ProjectNowError::Request(e)) if e.kind() == io::ErrorKind::TimedOut)
    );
    let cancelled_signal = Cancellation::default();
    let cancelled = request(&cancelled_signal);
    cancelled_signal.cancel();
    assert!(
        matches!(read_project_now(&caller, &cancelled, limits()).await, Err(ProjectNowError::Request(e)) if e.kind() == io::ErrorKind::Interrupted)
    );
    f.remove(&ctx);
}

fn with_grants(mut permissions: Vec<Permission>) -> Vec<Permission> {
    permissions.push(Permission::ManageAccessGrants);
    permissions
}
/// A helper-agent role principal holding `permissions` in `f`'s project.
fn role(
    f: &Fixture,
    ctx: &RequestContext<'_>,
    role: Role,
    permissions: &[Permission],
) -> (Principal, graphit_auth::RunId) {
    let definition = RoleDefinition::tool_owned(
        role,
        f.paths.brand(),
        NativeBinding::KiroV3,
        permissions,
        [37; 32],
    )
    .unwrap();
    let parent = f.issuer.authenticate_runtime(&f.secret(ctx)).unwrap();
    let issued = f
        .issuer
        .issue_role(
            &parent,
            &definition,
            f.selection(),
            permissions,
            Duration::from_secs(60),
        )
        .unwrap();
    let principal = f
        .issuer
        .verify_role(issued.bearer.expose_for_transport())
        .unwrap();
    (principal, issued.run)
}

#[tokio::test]
async fn native_role_modules_share_compositor_and_keep_independent_denials() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &with_grants(reads_and_writes()));
    let caller = f.principal(&ctx);
    seed(&caller, &ctx, true).await;
    for (kind, modules) in [
        (
            Role::Scout,
            vec![Module::Task, Module::Memory, Module::Knowledge],
        ),
        (Role::Tracker, vec![Module::Task, Module::Knowledge]),
        (Role::Scribe, vec![Module::Task, Module::Memory]),
    ] {
        let permissions: Vec<_> = modules.iter().copied().map(Permission::Read).collect();
        let (grant, run) = role(&f, &ctx, kind, &permissions);
        let now = read_project_now(&grant, &ctx, limits()).await.unwrap();
        assert_eq!(
            now.project_id(),
            project_identity(ctx.snapshot(), f.selection()).unwrap()
        );
        assert_eq!(now.sections().tasks().total(), Some(1));
        assert_eq!(now.sections().sessions().total(), Some(1));
        if modules.contains(&Module::Memory) {
            assert_eq!(now.sections().memories().total(), Some(1));
        } else {
            failed(now.sections().memories(), NowErrorCode::Forbidden);
        }
        if modules.contains(&Module::Knowledge) {
            assert_eq!(now.sections().knowledge().total(), Some(1));
        } else {
            failed(now.sections().knowledge(), NowErrorCode::Forbidden);
        }
        let wire = serde_json::to_value(&now).unwrap();
        keys(&wire, &["project_id", "generated_at", "sections"]);
        f.issuer.close_run(run).unwrap();
    }
    f.remove(&ctx);
}

#[tokio::test]
async fn native_role_now_stays_in_its_project_and_version() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &with_grants(reads_and_writes()));
    let caller = f.principal(&ctx);
    seed(&caller, &ctx, true).await;
    let permissions = [
        Permission::Read(Module::Task),
        Permission::Read(Module::Memory),
        Permission::Read(Module::Knowledge),
    ];
    let (grant, run) = role(&f, &ctx, Role::Scout, &permissions);
    let other_version =
        VersionContext::select(&f.paths, Checkout::NonGit, "other", None, "").unwrap();
    assert!(grant.with_project(f.selection_for(&other_version)).is_err());
    let peer_paths = ProjectPaths::at(&f.peer_root, &f.installation_paths).unwrap();
    let peer_identity = ProjectIdentityStore::at(&peer_paths)
        .writer(Duration::from_secs(5), ctx.snapshot().cancellation())
        .unwrap()
        .ensure(&ProjectMetadata::new("role-peer").unwrap())
        .unwrap();
    let peer_capture = PublicationScope::project(&peer_paths, peer_identity.id()).unwrap();
    let peer_version =
        VersionContext::select(&peer_paths, Checkout::NonGit, "main", None, "").unwrap();
    assert!(
        grant
            .with_project(ProjectSelection {
                scope: &peer_capture,
                version: &peer_version,
            })
            .is_err()
    );
    let now = read_project_now(&grant, &ctx, limits()).await.unwrap();
    assert_eq!(now.sections().tasks().total(), Some(1));
    assert_eq!(now.sections().memories().total(), Some(1));
    assert_eq!(now.sections().knowledge().total(), Some(1));
    f.issuer.close_run(run).unwrap();
    cancel.cancel();
    assert!(
        matches!(read_project_now(&grant, &ctx, limits()).await, Err(ProjectNowError::Request(e)) if e.kind() == io::ErrorKind::Interrupted)
    );
    let cleanup_cancel = Cancellation::default();
    let cleanup = request(&cleanup_cancel);
    f.remove(&cleanup);
}

/// Genuine allowlisted observations for publisher coordination tests. The test
/// controls completion separately; this does not simulate a blocked Lance read.
#[cfg(target_os = "linux")]
pub(crate) async fn publisher_observations() -> (NowLocal, NowLocal) {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, &reads_and_writes());
    let caller = f.principal(&ctx);
    let first = read_project_now(&caller, &ctx, limits()).await.unwrap();
    let second = read_project_now(&caller, &ctx, limits()).await.unwrap();
    f.remove(&ctx);
    (first, second)
}
