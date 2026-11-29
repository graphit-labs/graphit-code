//! Native Data facade exercised with real runtime-key issuer admissions and SDK corpora.
use crate::knowledge_manifest_fixture as manifest;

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
use graphit_data::{knowledge_document_projection as h, knowledge_index::*};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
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

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    runtime: Arc<RuntimeKeyOwner>,
    installation: PublicationScope,

    project: PublicationScope,

    version: VersionContext,
    paths: ProjectPaths,
}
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
    fn principal(&self) -> Principal {
        self.issuer()
            .installation_principal()
            .with_project(self.scope())
            .unwrap()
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
fn head_limits() -> KnowledgeHeadReadLimits {
    KnowledgeHeadReadLimits {
        max_slug_bytes: n(256),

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

#[tokio::test]
async fn metadata_heads_keep_literal_dates_and_exact_budgets_without_body_reads() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let read = f.principal();
    let write = f.principal();
    let body = "B".repeat(60000);
    let mut first = page("z", &[]);
    first.body = Some(&body);
    first.updated_at = None;
    first.stale_after = None;
    let second = page("á", &[]);
    let docs = [first, second];
    let prepared = h::prepare(ctx.snapshot(), &docs, &[], hlimits()).unwrap();
    let published = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
        .await
        .unwrap();
    let exact = KnowledgeHeadReadLimits {
        max_slug_bytes: n(2),
        ..head_limits()
    };
    let expected = KnowledgeHeadRead::Published {
        generation: published.default,
        heads: vec![
            KnowledgeHead {
                slug: "z".into(),
                title: "".into(),
                updated_at: None,
                source_path: Some("wiki/document.md".into()),
            },
            KnowledgeHead {
                slug: "á".into(),
                title: "".into(),
                updated_at: second.updated_at,
                source_path: Some("wiki/document.md".into()),
            },
        ],
    };
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, exact)
            .await
            .unwrap(),
        expected
    );
    let KnowledgeIndexRead::Published {
        documents: full, ..
    } = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("full corpus");
    };
    let KnowledgeHeadRead::Published { heads, .. } = &expected else {
        panic!("heads");
    };
    assert_eq!(full.len(), heads.len());
    for (limited, expected_error) in [(
        KnowledgeHeadReadLimits {
            max_slug_bytes: n(1),
            ..exact
        },
        "slug_bytes",
    )] {
        assert!(
            matches!(read_native_knowledge_heads(ctx.snapshot(), &read, limited).await,Err(KnowledgeIndexError::LimitExceeded(name)) if name==expected_error)
        );
    }
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, exact)
            .await
            .unwrap(),
        expected
    );
}

#[tokio::test]
async fn metadata_empty_published_preserves_generation_and_present_schema_failure() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let read = f.principal();
    let write = f.principal();
    let prepared = h::prepare(ctx.snapshot(), &[], &[], hlimits()).unwrap();
    let published = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
        .await
        .unwrap();
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
            .await
            .unwrap(),
        KnowledgeHeadRead::Published {
            generation: published.default.clone(),
            heads: vec![]
        }
    );
    // Foreign fixture schema, even when the three requested names exist: open
    // must validate the full corpus schema before exposing metadata.
    std::fs::remove_dir_all(f.project.runtime_root().join("knowledge/index.lance")).unwrap();
    let schema = Arc::new(arrow_schema::Schema::new(vec![
        arrow_schema::Field::new("slug", arrow_schema::DataType::Utf8, false),
        arrow_schema::Field::new("title", arrow_schema::DataType::Utf8, false),
        arrow_schema::Field::new(
            "updated_at",
            arrow_schema::DataType::Timestamp(
                arrow_schema::TimeUnit::Nanosecond,
                Some("UTC".into()),
            ),
            true,
        ),
    ]));
    graphit_data::lance_module_store::LanceModuleStore::create(
        &published.default.corpus_uri,
        schema.clone(),
        vec![arrow_array::RecordBatch::new_empty(schema)],
    )
    .await
    .unwrap();
    let error = read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
        .await
        .unwrap_err();
    assert!(matches!(error, KnowledgeIndexError::InvalidField("schema")));
}

#[tokio::test]
async fn real_admissions_classify_before_payload_then_publish_named_and_read_owned() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::with_version(&ctx, "development");
    let issuer = f.issuer();
    let docs = [page("z", &["ghost", "z", "ghost", ""]), page("á", &[])];
    let prepared = h::prepare(ctx.snapshot(), &docs, &[], hlimits()).unwrap();
    let other = f
        .issuer_permissions(&[
            Permission::Read(Module::Memory),
            Permission::Read(Module::Task),
            Permission::WriteMemory,
            Permission::WriteTask,
        ])
        .installation_principal()
        .with_project(f.scope())
        .unwrap();
    assert!(matches!(
        publish_native_authored(ctx.snapshot(), &other, &prepared, write_limits()).await,
        Err(KnowledgeIndexError::Auth(AuthError::Denied))
    ));
    assert!(matches!(
        read_native_knowledge_index(ctx.snapshot(), &other, read_limits()).await,
        Err(KnowledgeIndexError::Auth(AuthError::Denied))
    ));
    assert!(matches!(
        read_native_knowledge_heads(ctx.snapshot(), &other, head_limits()).await,
        Err(KnowledgeIndexError::Auth(AuthError::Denied))
    ));
    assert!(!f.project.runtime_root().join("knowledge").exists());
    let read = f.principal();
    assert_eq!(
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        KnowledgeIndexRead::NoCorpus
    );
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
            .await
            .unwrap(),
        KnowledgeHeadRead::NoCorpus
    );
    let write = f.principal();
    let first = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
        .await
        .unwrap();
    assert_eq!(first.default.version, first.named.as_ref().unwrap().version);
    assert_eq!(
        first.named.as_ref().unwrap().physical_branch.as_deref(),
        Some(f.version.lance_branch().as_str())
    );
    let KnowledgeIndexRead::Published {
        generation,
        documents,
    } = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("published");
    };
    assert_eq!(generation, first.named.unwrap());
    assert_eq!(
        documents
            .iter()
            .map(|d| d.slug.as_str())
            .collect::<Vec<_>>(),
        ["z", "á"]
    );
    assert_eq!(
        documents[0].resolved_wiki_targets,
        ["ghost", "z", "ghost", ""]
    );
    assert_eq!(documents[0].body, docs[0].body.unwrap());
    assert_eq!(documents[0].title, "");
    // Every SDK batch is observed through EOF; repeated reading preserves the corpus.
    let KnowledgeIndexRead::Published {
        generation: repeated_generation,
        documents: repeated,
    } = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("complete corpus still required");
    };
    assert_eq!(repeated_generation, generation);
    assert_eq!(repeated, documents);
    // A foreign producer can persist duplicate slugs. Validate globally across
    // real SDK batches before returning any owned corpus to the consumer.
    let dataset = lance::dataset::builder::DatasetBuilder::from_uri(&first.default.corpus_uri)
        .load()
        .await
        .unwrap();
    let schema = Arc::new(arrow_schema::Schema::from(dataset.schema()));
    drop(dataset);
    let store =
        graphit_data::lance_module_store::LanceModuleStore::open(&first.default.corpus_uri, schema)
            .await
            .unwrap();
    let snapshot = store.snapshot();
    let mut scanner = snapshot.scan();
    scanner.batch_size(1);
    let mut stream = scanner.try_into_stream().await.unwrap();
    let batch = stream.try_next().await.unwrap().unwrap();
    drop(stream);
    drop(scanner);
    snapshot
        .prepare_replace(vec![batch.clone(), batch])
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();
    let default_version = VersionContext::select(&f.paths, Checkout::NonGit, "", None, "").unwrap();
    let default_read = issuer
        .installation_principal()
        .with_project(f.scope_for(&default_version))
        .unwrap();
    assert!(matches!(
        read_native_knowledge_index(ctx.snapshot(), &default_read, read_limits()).await,
        Err(KnowledgeIndexError::DuplicateSlug)
    ));
    assert!(matches!(
        read_native_knowledge_heads(ctx.snapshot(), &default_read, head_limits()).await,
        Err(KnowledgeIndexError::DuplicateSlug)
    ));
    let repeated = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits()).await;
    assert!(
        matches!(repeated, Err(KnowledgeIndexError::InitialTargetChanged)),
        "published Main must refuse a second creation: {repeated:?}"
    );
    cancel.cancel();
    assert!(matches!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits()).await,
        Err(KnowledgeIndexError::Request(_))
    ));
    assert!(matches!(
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits()).await,
        Err(KnowledgeIndexError::Request(_))
    ));
}

#[tokio::test]
async fn absent_main_never_masks_published_corruption() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let read = f.principal();
    let write = f.principal();
    let runtime = f.project.runtime_root();
    let knowledge = runtime.join("knowledge");
    let corpus = knowledge.join("index.lance");
    for prefix in [runtime, knowledge.as_path(), corpus.as_path()] {
        assert_eq!(
            read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
                .await
                .unwrap(),
            KnowledgeIndexRead::NoCorpus
        );
        assert_eq!(
            read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
                .await
                .unwrap(),
            KnowledgeHeadRead::NoCorpus
        );
        std::fs::create_dir_all(prefix).unwrap();
    }
    assert_eq!(
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        KnowledgeIndexRead::NoCorpus
    );
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
            .await
            .unwrap(),
        KnowledgeHeadRead::NoCorpus
    );
    assert_eq!(
        read_native_knowledge_dates(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        KnowledgeDateRead::NoCorpus
    );
    assert_eq!(
        read_native_knowledge_page(ctx.snapshot(), &read, "page", read_limits())
            .await
            .unwrap(),
        KnowledgeIndexPageRead::NoCorpus
    );
    // A manifest selected by the SDK but unreadable is corruption, not absence.
    std::fs::remove_dir(&corpus).unwrap();
    let prepared = h::prepare(ctx.snapshot(), &[page("page", &[])], &[], hlimits()).unwrap();
    let published = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
        .await
        .unwrap();
    assert_eq!(std::path::Path::new(&published.default.corpus_uri), corpus);
    manifest::corrupt_published_manifest(&corpus);
    let error = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap_err();
    assert!(matches!(error, KnowledgeIndexError::Branch(_)));
    let head_error = read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
        .await
        .unwrap_err();
    assert!(matches!(head_error, KnowledgeIndexError::Branch(_)));
    assert!(std::error::Error::source(&head_error).is_some());
    assert!(std::error::Error::source(&error).is_some());
    assert!(
        std::error::Error::source(
            &read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
                .await
                .unwrap_err()
        )
        .is_some()
    );
    // A present non-directory at the dataset path is a causal error, not absence.
    std::fs::remove_dir_all(&corpus).unwrap();
    std::fs::write(&corpus, b"not a directory").unwrap();
    let error = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap_err();
    assert!(std::error::Error::source(&error).is_some());
    assert!(
        std::error::Error::source(
            &read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
                .await
                .unwrap_err()
        )
        .is_some()
    );
    std::fs::remove_file(&corpus).unwrap();
    assert_eq!(
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        KnowledgeIndexRead::NoCorpus
    );
    std::fs::rename(&f.root, f.root.with_extension("replaced")).unwrap();
    std::fs::create_dir(&f.root).unwrap();
    assert_eq!(
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        KnowledgeIndexRead::NoCorpus
    );
    assert_eq!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits())
            .await
            .unwrap(),
        KnowledgeHeadRead::NoCorpus
    );
}

#[tokio::test]
async fn concurrent_initializers_on_one_executor_confirm_one_default_and_refuse_residue() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let write = f.principal();
    let docs = [page("winner", &[])];
    let prepared = h::prepare(ctx.snapshot(), &docs, &[], hlimits()).unwrap();
    let (a, b) = tokio::join!(
        publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits()),
        publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
    );
    let (winner, loser) = match (a, b) {
        (Ok(w), Err(e)) | (Err(e), Ok(w)) => (w, e),
        other => panic!("one confirmed winner required: {other:?}"),
    };
    assert!(
        matches!(loser, KnowledgeIndexError::InitialTargetChanged),
        "the losing writer must observe the published Main: {loser:?}"
    );
    assert!(std::error::Error::source(&loser).is_none());
    let read = f.principal();
    let KnowledgeIndexRead::Published {
        generation,
        documents,
    } = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("published");
    };
    assert_eq!(generation, winner.default);
    assert_eq!(documents[0].slug, "winner");
}

#[tokio::test]
async fn authenticated_versions_select_distinct_persisted_pins() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let issuer = f.issuer();
    let write = f.principal();
    let docs = [page("default-old", &[])];
    let prepared = h::prepare(ctx.snapshot(), &docs, &[], hlimits()).unwrap();
    let first = publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
        .await
        .unwrap();
    assert!(first.named.is_none());
    assert_eq!(first.default.physical_branch, None);

    let feature =
        VersionContext::select(&f.paths, Checkout::NonGit, "development", None, "").unwrap();
    let other = VersionContext::select(&f.paths, Checkout::NonGit, "other", None, "").unwrap();
    let branch_name = feature.lance_branch();
    assert!(!branch_name.is_empty());
    assert_ne!(branch_name, other.lance_branch());
    let feature_read = issuer
        .installation_principal()
        .with_project(f.scope_for(&feature))
        .unwrap();

    let dataset = lance::dataset::builder::DatasetBuilder::from_uri(&first.default.corpus_uri)
        .load()
        .await
        .unwrap();
    let schema = Arc::new(arrow_schema::Schema::from(dataset.schema()));
    drop(dataset);
    let branches = graphit_data::lance_branch_store::LanceBranchStore::open(
        &first.default.corpus_uri,
        schema.clone(),
        None,
    )
    .await
    .unwrap();
    let pinned = branches
        .capture_target(Some(&branch_name))
        .await
        .unwrap()
        .materialize()
        .await
        .unwrap();
    let pinned_version = pinned.version();
    let store = graphit_data::lance_module_store::LanceModuleStore::open(
        &first.default.corpus_uri,
        schema.clone(),
    )
    .await
    .unwrap();
    let snapshot = store.snapshot();
    let scanner = snapshot.scan();
    let mut stream = scanner.try_into_stream().await.unwrap();
    let batch = stream.try_next().await.unwrap().unwrap();
    drop(stream);
    drop(scanner);
    let mut columns = batch.columns().to_vec();
    columns[0] = Arc::new(arrow_array::StringArray::from(vec!["default-new"]));
    let changed = arrow_array::RecordBatch::try_new(schema, columns).unwrap();
    snapshot
        .prepare_replace(vec![changed])
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();

    let read = f.principal();
    let KnowledgeIndexRead::Published {
        generation: default_generation,
        documents: default_documents,
    } = read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("default published");
    };
    let KnowledgeIndexRead::Published {
        generation: feature_generation,
        documents: feature_documents,
    } = read_native_knowledge_index(ctx.snapshot(), &feature_read, read_limits())
        .await
        .unwrap()
    else {
        panic!("feature published");
    };
    assert_eq!(default_generation.physical_branch, None);
    assert_eq!(
        feature_generation.physical_branch.as_deref(),
        Some(branch_name.as_str())
    );
    assert_eq!(feature_generation.inherited_target, None);
    assert_eq!(feature_generation.version, pinned_version);
    assert_ne!(default_generation.version, feature_generation.version);
    assert_eq!(default_documents[0].slug, "default-new");
    assert_eq!(feature_documents[0].slug, "default-old");

    let other_read = issuer
        .installation_principal()
        .with_project(f.scope_for(&other))
        .unwrap();
    let KnowledgeIndexRead::Published {
        generation: inherited,
        documents,
    } = read_native_knowledge_index(ctx.snapshot(), &other_read, read_limits())
        .await
        .unwrap()
    else {
        panic!("inherited default");
    };
    assert_eq!(inherited.physical_branch, None);
    assert_eq!(
        inherited.inherited_target.as_deref(),
        Some(other.lance_branch().as_str())
    );
    assert_eq!(documents, default_documents);
    for (admission, expected_generation, expected_slug) in [
        (&read, &default_generation, "default-new"),
        (&feature_read, &feature_generation, "default-old"),
        (&other_read, &inherited, "default-new"),
    ] {
        let KnowledgeHeadRead::Published { generation, heads } =
            read_native_knowledge_heads(ctx.snapshot(), admission, head_limits())
                .await
                .unwrap()
        else {
            panic!("metadata published")
        };
        assert_eq!(&generation, expected_generation);
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].slug, expected_slug);
        assert_eq!(heads[0].title, "");
    }
}

#[tokio::test]
async fn expired_original_request_never_turns_into_no_corpus_or_new_deadline() {
    let cancel = Cancellation::default();
    let ctx = RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 65536,
            max_scalar_bytes: 4096,
            max_collection_entries: 128,
        },
        &cancel,
        Instant::now() + Duration::from_secs(3),
    )
    .unwrap();
    let f = Fixture::new(&ctx);
    let read = f.principal();
    let write = f.principal();
    let prepared = h::prepare(ctx.snapshot(), &[], &[], hlimits()).unwrap();
    tokio::time::sleep_until(tokio::time::Instant::from_std(
        ctx.deadline().expect("finite fixture deadline"),
    ))
    .await;
    assert!(matches!(
        read_native_knowledge_heads(ctx.snapshot(), &read, head_limits()).await,
        Err(KnowledgeIndexError::Request(_))
    ));
    for error in [
        read_native_knowledge_index(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap_err(),
        publish_native_authored(ctx.snapshot(), &write, &prepared, write_limits())
            .await
            .unwrap_err(),
    ] {
        let KnowledgeIndexError::Request(cause) = error else {
            panic!("original timeout required");
        };
        assert_eq!(cause.kind(), std::io::ErrorKind::TimedOut);
    }
    assert!(!f.project.runtime_root().join("knowledge").exists());
}
