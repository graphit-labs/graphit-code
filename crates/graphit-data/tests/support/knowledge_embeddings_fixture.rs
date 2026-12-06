// Shared genuine Core/Auth/SDK setup; tests keep their own independent corpus.
use arrow_array::RecordBatch;
use futures::TryStreamExt;
use graphit_auth::*;
use graphit_auth::{profile::ProfileLimits, store::AuthStore};
use graphit_core::{
    artifact_store::PublicationScope,
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationId,
    module_settings::Module,
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::RuntimeKeyOwner,
    version_context::{Checkout, VersionContext},
};
use graphit_data::knowledge_embeddings::*;
use graphit_data::{knowledge_document_projection as h, knowledge_index::*};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use lance::{
    Dataset,
    dataset::{CommitBuilder, WriteMode, WriteParams, write::InsertBuilder},
};
use std::{
    num::{NonZeroU32, NonZeroUsize},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, UNIX_EPOCH},
};

fn n(v: usize) -> NonZeroUsize {
    NonZeroUsize::new(v).unwrap()
}
fn request(cancel: &Cancellation) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 65536,
            max_scalar_bytes: 4096,
            max_collection_entries: 128,
        },
        cancel,
        Instant::now() + Duration::from_secs(180),
    )
    .unwrap()
}
fn permissions() -> Vec<Permission> {
    vec![
        Permission::Read(Module::Memory),
        Permission::Read(Module::Task),
        Permission::Read(Module::Knowledge),
        Permission::MutateModule(Module::Knowledge),
        Permission::WriteMemory,
        Permission::WriteTask,
        Permission::ManageAuthProfiles,
        Permission::ManageAccessGrants,
        Permission::Delegate,
    ]
}

#[allow(dead_code)]
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    runtime: Arc<RuntimeKeyOwner>,
    installation: PublicationScope,

    project: PublicationScope,

    version: VersionContext,
    paths: ProjectPaths,
}
#[allow(dead_code)]
impl Fixture {
    fn new(ctx: &RequestContext<'_>) -> Self {
        Self::with_version(ctx, "")
    }
    fn with_version(ctx: &RequestContext<'_>, version_name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let home = dir.path().join("home");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&home).unwrap();
        let install = InstallationPaths::resolve(
            Brand::new("knowledge-test").unwrap(),
            &root,
            Some(&home),
            None,
        )
        .unwrap();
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

        let installation = PublicationScope::installation(
            &install,
            InstallationId::new("local-installation").unwrap(),
            [paths.root().to_owned()],
        )
        .unwrap();
        let project =
            PublicationScope::project(&paths, "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap())
                .unwrap();
        let version =
            VersionContext::select(&paths, Checkout::NonGit, version_name, None, "").unwrap();

        Self {
            _dir: dir,
            root,
            runtime,
            installation,

            project,

            version,
            paths,
        }
    }
    fn realm(&self) -> &PublicationScope {
        &self.installation
    }
    fn scope(&self) -> ProjectSelection<'_> {
        self.scope_for(&self.version)
    }
    fn scope_for<'a>(&'a self, version: &'a VersionContext) -> ProjectSelection<'a> {
        ProjectSelection {
            scope: &self.project,
            version,
        }
    }
    fn issuer(&self) -> RoleIssuer {
        self.issuer_permissions(&permissions())
    }
    fn issuer_permissions(&self, perms: &[Permission]) -> RoleIssuer {
        let store =
            AuthStore::new(self.installation.owner_root(), ProfileLimits::default()).unwrap();
        let policy = AuthPolicy {
            runtime: perms.to_vec(),
            ..AuthPolicy::default()
        };
        RoleIssuer::new(self.realm(), self.runtime.clone(), Arc::new(store), policy).unwrap()
    }
}
fn content() -> KnowledgeIndexContentLimits {
    KnowledgeIndexContentLimits {
        max_identifier_bytes: n(256),
    }
}

fn read_limits() -> KnowledgeIndexReadLimits {
    KnowledgeIndexReadLimits {
        content: content(),

        batch_rows: NonZeroU32::new(1).unwrap(),
    }
}
fn write_limits() -> KnowledgeIndexWriteLimits {
    KnowledgeIndexWriteLimits { content: content() }
}
fn hlimits() -> h::KnowledgeDocumentProjectionLimits {
    h::KnowledgeDocumentProjectionLimits {
        max_documents: n(8),
        max_observations: n(8),
        max_rows: n(64),
        max_field_bytes: n(65536),
        max_text_bytes: n(131072),
    }
}
fn page<'a>(slug: &'a str, targets: &'a [&'a str]) -> h::AuthoredPageFields<'a> {
    h::AuthoredPageFields {
        slug: Some(slug),
        title: Some(""),
        body: Some("---\ntitle: body literal\n---\ntext\n"),
        kind: Some("page"),
        summary: Some("text"),
        description: None,
        summary_truncated: false,
        source_path: "wiki/document.md",
        physical_digest: None,
        compilation_digest: h::CompilationDigest32::from_bytes([0xff; 32]),
        recipe: h::RecipeFields {
            id: h::AUTHORED_RECIPE_ID,
            parameters: Some(h::AuthoredParameters {
                fallback_title: "fallback",
                kind_on_absent: "page",
                max_summary_bytes: n(16),
            }),
        },
        updated_at: Some(UNIX_EPOCH - Duration::from_nanos(17)),
        stale_since: None,
        stale_after: None,
        resolved_wiki_targets: targets,
    }
}

macro_rules! setup {
    ($cancel:ident,$ctx:ident,$f:ident,$issuer:ident,$read:ident,$write:ident) => {
        let $cancel = Cancellation::default();
        let $ctx = request(&$cancel);
        let $f = Fixture::new(&$ctx);
        let $issuer = $f.issuer();
        let $read = $issuer
            .installation_principal()
            .with_project($f.scope())
            .unwrap();
        let $write = $read.clone();
    };
}
fn identity(config: u8, dimensions: u32) -> KnowledgeEmbeddingIdentity {
    KnowledgeEmbeddingIdentity::new(
        [config; 32],
        NonZeroU32::new(dimensions).unwrap(),
        "knowledge-section-chunks-v1".into(),
    )
    .unwrap()
}
fn input<'a>(slug: &'a str, fingerprint: u8) -> KnowledgeEmbeddingInput<'a> {
    KnowledgeEmbeddingInput {
        slug,
        input_fingerprint: [fingerprint; 32],
    }
}
/// One single-chunk row. The window list is leaked: fixtures build a handful.
fn row<'a>(slug: &'a str, fingerprint: u8, vector: &'a [f32]) -> KnowledgeEmbeddingRow<'a> {
    KnowledgeEmbeddingRow {
        input: input(slug, fingerprint),
        vectors: Box::leak(vec![vector.to_vec()].into_boxed_slice()),
    }
}
// This fixture may retain bodies for image/ABI assertions; productive consumers do not.
struct TestCorpus {
    capture: KnowledgeEmbeddingCapture,
    documents: Vec<KnowledgeDocument>,
}
impl std::ops::Deref for TestCorpus {
    type Target = KnowledgeEmbeddingCapture;
    fn deref(&self) -> &Self::Target {
        &self.capture
    }
}
impl TestCorpus {
    fn documents(&self) -> &[KnowledgeDocument] {
        &self.documents
    }
}
async fn capture(ctx: &RequestContext<'_>, read: &Principal) -> TestCorpus {
    let capture = match capture_knowledge_embedding_corpus(ctx.snapshot(), read, read_limits())
        .await
        .unwrap()
    {
        KnowledgeEmbeddingRead::Published(value) => *value,
        KnowledgeEmbeddingRead::NoCorpus => panic!("expected Knowledge corpus"),
    };
    let mut documents = Vec::new();
    while let Some(batch) = capture.next_documents(ctx.snapshot(), read).await.unwrap() {
        assert!(batch.len() <= read_limits().batch_rows.get() as usize);
        documents.extend(batch);
    }
    documents.sort_unstable_by(|a, b| a.slug.cmp(&b.slug));
    TestCorpus { capture, documents }
}

async fn publish_source(
    ctx: &RequestContext<'_>,
    write: &Principal,
    slugs: &[&str],
) -> KnowledgeFirstPublication {
    let pages: Vec<_> = slugs.iter().map(|slug| page(slug, &[])).collect();
    let prepared = h::prepare(ctx.snapshot(), &pages, &[], hlimits()).unwrap();
    publish_native_authored(ctx.snapshot(), write, &prepared, write_limits())
        .await
        .unwrap()
}
fn committed(
    value: KnowledgeEmbeddingPublication,
) -> (KnowledgeEmbeddingGeneration, KnowledgeEmbeddingRecoveryKey) {
    match value {
        KnowledgeEmbeddingPublication::Committed {
            generation,
            recovery,
            ..
        } => (generation, recovery),
        KnowledgeEmbeddingPublication::Unchanged => panic!("expected publication"),
    }
}
async fn sdk_batches(dataset: &Dataset) -> Vec<RecordBatch> {
    dataset
        .scan()
        .try_into_stream()
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap()
}

// Independent SDK observation remains possible after the Original is cancelled.
// The documentary corpus must survive every rejected/aborted vector operation.
async fn assert_source_without_vectors(f: &Fixture) {
    let path = f.project.runtime_root().join("knowledge/index.lance");
    assert!(path.is_dir());
    let uri = url::Url::from_file_path(path).unwrap().to_string();
    let dataset = Dataset::open(&uri).await.unwrap();
    let schema = arrow_schema::Schema::from(dataset.schema());
    native_knowledge_embedding_dimensions(&schema).unwrap();
    if schema.field_with_name("vector").is_ok() {
        assert_eq!(
            dataset
                .count_rows(Some("vector IS NOT NULL".into()))
                .await
                .unwrap(),
            0
        );
    }
}

async fn overwrite(dataset: Arc<Dataset>, batches: Vec<RecordBatch>) -> Dataset {
    let transaction = InsertBuilder::new(Arc::clone(&dataset))
        .with_params(&WriteParams {
            mode: WriteMode::Overwrite,
            skip_auto_cleanup: true,
            ..Default::default()
        })
        .execute_uncommitted(batches)
        .await
        .unwrap();
    CommitBuilder::new(dataset)
        .with_max_retries(0)
        .with_skip_auto_cleanup(true)
        .execute(transaction)
        .await
        .unwrap()
}
