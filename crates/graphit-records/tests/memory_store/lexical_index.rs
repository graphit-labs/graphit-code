use super::*;
use futures::TryStreamExt;
use graphit_data::lance_branch_store::{
    BranchError, DeltaResolution, JsonFtsIndexState, LanceBranchStore,
};
use lance_index::scalar::{
    FullTextSearchQuery,
    inverted::query::{FtsQuery, MatchQuery, Operator},
};

fn publication(value: MemoryLexicalIndexOutcome) -> MemoryLexicalIndexPublication {
    match value {
        MemoryLexicalIndexOutcome::Published(value) => value,
        MemoryLexicalIndexOutcome::NoCorpus | MemoryLexicalIndexOutcome::Ready(_) => {
            panic!("published index")
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_no_corpus_existing_parent_empty_and_authority_before_io() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    assert_eq!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Ensure,
            write_limits()
        )
        .await
        .unwrap(),
        MemoryLexicalIndexOutcome::NoCorpus
    );
    assert!(!f.project.runtime_root().join("memory").exists());
    let task = f.role(
        &issuer,
        graphit_hub::native::Role::Tracker,
        &[graphit_auth::Permission::Read(
            graphit_core::module_settings::Module::Task,
        )],
    );
    let fenced = f.role(
        &issuer,
        graphit_hub::native::Role::Dream,
        &[graphit_auth::Permission::WriteFencedMemory],
    );
    for wrong in [&task, &fenced] {
        assert!(matches!(
            NativeMemoryStore::maintain_lexical_index(
                ctx.snapshot(),
                wrong,
                MemoryLexicalIndexOperation::Ensure,
                write_limits()
            )
            .await,
            Err(MemoryStoreError::Auth(graphit_auth::AuthError::Denied))
        ));
    }
    assert!(!f.project.runtime_root().join("memory").exists());
    sdk::directory_only(&f, &ctx).await;
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Ensure,
            write_limits()
        )
        .await
        .unwrap(),
        MemoryLexicalIndexOutcome::NoCorpus
    ));
    let empty = Fixture::new_for(&ctx, "main", "01KSH1CRFFG8Z74B5ZS78WW809");
    let issuer2 = empty.issuer();
    let write2 = empty.principal(&issuer2);
    sdk::empty_with_schema(&empty, &ctx, sdk::schema()).await;
    let before = sdk::pin(&empty).await;
    let result = publication(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write2,
            MemoryLexicalIndexOperation::Ensure,
            write_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(result.generation.sdk_version, before.version() + 1);
    let after = sdk::pin(&empty).await;
    assert_eq!(
        after.json_fts_index_state("payload").await.unwrap(),
        JsonFtsIndexState::Ready
    );
    assert_eq!(sdk::all(&after).await.num_rows(), 0);
    assert_eq!(
        NativeMemoryStore::resolve_lexical_index(ctx.snapshot(), &write2, &result.recovery_key)
            .await
            .unwrap(),
        DeltaResolution::Applied {
            version: result.generation.sdk_version
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_publication_preserves_history_rows_and_real_key_reobservation() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    let a = NativeMemoryStore::create(ctx.snapshot(), &write, input("a"), write_limits())
        .await
        .unwrap();
    let b = NativeMemoryStore::create(ctx.snapshot(), &write, input("b"), write_limits())
        .await
        .unwrap();
    NativeMemoryStore::update(
        ctx.snapshot(),
        &write,
        a.id,
        UpdateMemory {
            annotation: Default::default(),
            extension: Default::default(),
            title: Some("Updated title".into()),
            body: None,
            classification: None,
            mandatory: None,
            important: None,
            tags: None,
            references: None,
        },
        write_limits(),
    )
    .await
    .unwrap();
    let original = sdk::pin(&f).await;
    let rows = sdk::all(&original).await;
    let history = NativeMemoryStore::history(ctx.snapshot(), &read, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    let result = publication(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Refresh,
            write_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(result.generation.sdk_version, original.version() + 1);
    assert_eq!(result.recovery_key.base_version(), original.version());
    assert!(!result.recovery_key.transaction_id().is_empty());
    assert_eq!(result.recovery_key.physical_branch(), None);
    let after = sdk::pin(&f).await;
    assert_eq!(sdk::all(&after).await, rows);
    assert_eq!(
        original.json_fts_index_state("payload").await.unwrap(),
        JsonFtsIndexState::Ready
    );
    assert_eq!(
        after.json_fts_index_state("payload").await.unwrap(),
        JsonFtsIndexState::Ready
    );
    let current = NativeMemoryStore::history(ctx.snapshot(), &read, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.current, history.current);
    assert_eq!(current.creation, history.creation);
    assert_eq!(current.revisions, history.revisions);
    let query = MatchQuery::new("body,str,Literal".into())
        .with_column(Some("payload".into()))
        .with_operator(Operator::Or);
    let mut scan = after.scan();
    scan.project(&["row_key"]).unwrap();
    scan.full_text_search(FullTextSearchQuery::new_query(FtsQuery::Match(query)).limit(None))
        .unwrap();
    let batches: Vec<_> = scan
        .try_into_stream()
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    let hits: std::collections::BTreeSet<_> = batches
        .iter()
        .flat_map(|batch| {
            batch
                .column(0)
                .as_any()
                .downcast_ref::<arrow_array::StringArray>()
                .unwrap()
                .iter()
                .flatten()
        })
        .collect();
    assert_eq!(
        hits,
        std::collections::BTreeSet::from([format!("head/{}", a.id), format!("head/{}", b.id)])
            .iter()
            .map(String::as_str)
            .collect()
    );
    let repeat = NativeMemoryStore::maintain_lexical_index(
        ctx.snapshot(),
        &write,
        MemoryLexicalIndexOperation::Ensure,
        write_limits(),
    )
    .await
    .unwrap();
    assert!(
        matches!(repeat, MemoryLexicalIndexOutcome::Ready(generation)
        if generation.sdk_version == after.version())
    );
    assert_eq!(sdk::pin(&f).await.version(), after.version());
    let fresh = request(&cancel);
    let freshwrite = write.clone();
    assert_eq!(
        NativeMemoryStore::resolve_lexical_index(
            fresh.snapshot(),
            &freshwrite,
            &result.recovery_key
        )
        .await
        .unwrap(),
        DeltaResolution::Applied {
            version: result.generation.sdk_version
        }
    );
    assert_eq!(sdk::pin(&f).await.version(), after.version());
    let foreign = Fixture::new_for(&ctx, "main", "01KSH1CRFFG8Z74B5ZS78WW809");
    let issuer2 = foreign.issuer();
    let write2 = foreign.principal(&issuer2);
    assert!(matches!(
        NativeMemoryStore::resolve_lexical_index(ctx.snapshot(), &write2, &result.recovery_key)
            .await,
        Err(MemoryStoreError::Branch(BranchError::RecoveryBinding))
    ));
    assert!(!foreign.project.runtime_root().join("memory").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_inherited_validation_then_named_publication_isolated_from_main() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    let a = NativeMemoryStore::create(ctx.snapshot(), &write, input("main"), write_limits())
        .await
        .unwrap();
    let main = sdk::pin(&f).await;
    let rows = sdk::all(&main).await;
    let version = VersionContext::select(
        &graphit_core::project_paths::ProjectPaths::at(
            &f.root,
            &graphit_core::project_paths::InstallationPaths::resolve(
                f.installation.brand().clone(),
                &f.root,
                None,
                Some(f.installation.owner_root()),
            )
            .unwrap(),
        )
        .unwrap(),
        Checkout::NonGit,
        "feature",
        None,
        "",
    )
    .unwrap();
    let featurewrite = issuer
        .installation_principal()
        .with_project(graphit_auth::ProjectSelection {
            scope: &f.project,
            version: &version,
        })
        .unwrap();
    let featureread = featurewrite.clone();
    let inherited = NativeMemoryStore::get(ctx.snapshot(), &featureread, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(inherited.generation.inherited_target.is_some());
    let uri = url::Url::from_file_path(f.project.runtime_root().join("memory/index.lance"))
        .unwrap()
        .to_string();
    assert!(matches!(
        lance::Dataset::open(&uri)
            .await
            .unwrap()
            .branches()
            .get(&version.lance_branch())
            .await,
        Err(lance::Error::RefNotFound { .. })
    ));
    let result = publication(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &featurewrite,
            MemoryLexicalIndexOperation::Refresh,
            write_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(result.generation.inherited_target, None);
    assert_eq!(
        result.generation.physical_branch.as_deref(),
        Some(version.lance_branch().as_str())
    );
    assert_eq!(
        NativeMemoryStore::resolve_lexical_index(
            ctx.snapshot(),
            &featurewrite,
            &result.recovery_key
        )
        .await
        .unwrap(),
        DeltaResolution::Applied {
            version: result.generation.sdk_version
        }
    );
    assert!(matches!(
        NativeMemoryStore::resolve_lexical_index(ctx.snapshot(), &write, &result.recovery_key)
            .await,
        Err(MemoryStoreError::Branch(BranchError::RecoveryBinding))
    ));
    assert_eq!(sdk::pin(&f).await.version(), main.version());
    assert_eq!(sdk::all(&main).await, rows);
    let current = NativeMemoryStore::get(ctx.snapshot(), &read, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.memory, a);
    let physical = result.recovery_key.physical_branch().unwrap();
    let dataset = lance::Dataset::open(&uri).await.unwrap();
    dataset.branches().delete(physical, false).await.unwrap();
    let fresh = request(&cancel);
    let freshwrite = featurewrite.clone();
    assert_eq!(
        NativeMemoryStore::resolve_lexical_index(
            fresh.snapshot(),
            &freshwrite,
            &result.recovery_key
        )
        .await
        .unwrap(),
        DeltaResolution::Unresolved
    );
    assert!(matches!(
        dataset.branches().get(physical).await,
        Err(lance::Error::RefNotFound { .. })
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_global_caps_and_late_chain_corruption_precede_index_build() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    NativeMemoryStore::create(ctx.snapshot(), &write, input("a"), write_limits())
        .await
        .unwrap();
    NativeMemoryStore::create(ctx.snapshot(), &write, input("b"), write_limits())
        .await
        .unwrap();
    let original = sdk::pin(&f).await;
    let batch = sdk::all(&original).await;
    let mut values = (0..batch.num_rows())
        .map(|r| sdk::string(&batch, 17, r).to_owned())
        .collect::<Vec<_>>();
    let last = values.len() - 1;
    values[last] = "{broken".into();
    sdk::replace(&original, sdk::text_column(&batch, 17, values)).await;
    let corrupt = sdk::pin(&f).await;
    let version = corrupt.version();
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await,
        Err(MemoryStoreError::Json(_))
    ));
    assert_eq!(sdk::pin(&f).await.version(), version);
    assert_eq!(
        corrupt.json_fts_index_state("payload").await.unwrap(),
        JsonFtsIndexState::Ready
    );
    sdk::replace(&corrupt, batch).await;
    let uri = url::Url::from_file_path(f.project.runtime_root().join("memory/index.lance"))
        .unwrap()
        .to_string();
    let mut dataset = lance::Dataset::open(&uri).await.unwrap();
    dataset.delete("kind = 'head'").await.unwrap();
    let incomplete = sdk::pin(&f).await;
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await,
        Err(MemoryStoreError::IncompleteCorpus)
    ));
    assert_eq!(sdk::pin(&f).await.version(), incomplete.version());
    assert_eq!(
        incomplete.json_fts_index_state("payload").await.unwrap(),
        JsonFtsIndexState::Ready
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_incomplete_chain_is_rejected_before_materializing_inherited_branch() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "feature");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    sdk::empty_with_schema(&f, &ctx, sdk::schema()).await;
    let mainuri = url::Url::from_file_path(f.project.runtime_root().join("memory/index.lance"))
        .unwrap()
        .to_string();
    let store = LanceBranchStore::open(&mainuri, sdk::schema(), None)
        .await
        .unwrap();
    assert!(
        store
            .capture_target(Some(f.version.lance_branch().as_str()))
            .await
            .unwrap()
            .inherited_target()
            .is_some()
    );
    // A schema-invalid existing corpus must fail before any named branch birth.
    let bad = sdk::schema()
        .as_ref()
        .clone()
        .with_metadata(std::collections::HashMap::new());
    let badfixture = Fixture::new(&ctx, "branch-bad");
    let issuer2 = badfixture.issuer();
    let write2 = badfixture.principal(&issuer2);
    sdk::empty_with_schema(&badfixture, &ctx, Arc::new(bad)).await;
    assert!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write2,
            MemoryLexicalIndexOperation::Ensure,
            write_limits()
        )
        .await
        .is_err()
    );
    let uri =
        url::Url::from_file_path(badfixture.project.runtime_root().join("memory/index.lance"))
            .unwrap()
            .to_string();
    let dataset = lance::Dataset::open(&uri).await.unwrap();
    assert!(matches!(
        dataset
            .branches()
            .get(&badfixture.version.lance_branch())
            .await,
        Err(lance::Error::RefNotFound { .. })
    ));
    // Empty typed corpus is valid and explicit Writer may materialize it.
    let published = publication(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Ensure,
            write_limits(),
        )
        .await
        .unwrap(),
    );
    assert!(published.generation.physical_branch.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_complete_eof_preserves_all_rows() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    NativeMemoryStore::create(ctx.snapshot(), &write, input("a"), write_limits())
        .await
        .unwrap();
    NativeMemoryStore::create(ctx.snapshot(), &write, input("b"), write_limits())
        .await
        .unwrap();
    let pin = sdk::pin(&f).await;
    let rows = sdk::all(&pin).await;
    let result = publication(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Refresh,
            write_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(result.generation.sdk_version, pin.version() + 1);
    assert_eq!(sdk::all(&sdk::pin(&f).await).await, rows);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_index_read_only_cancel_and_deadline_gate_without_publication() {
    use graphit_auth::Permission;
    use graphit_core::module_settings::Module;
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    NativeMemoryStore::create(ctx.snapshot(), &write, input("a"), write_limits())
        .await
        .unwrap();
    let version = sdk::pin(&f).await.version();
    let fresh_cancel = Cancellation::default();
    let fresh = request(&fresh_cancel);
    let freshwrite = write.clone();
    fresh_cancel.cancel();
    assert!(
        NativeMemoryStore::maintain_lexical_index(
            fresh.snapshot(),
            &freshwrite,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await
        .is_err()
    );
    let expired_cancel = Cancellation::default();
    let expired = request_until(&expired_cancel, Instant::now() + Duration::from_secs(5));
    let expiredwrite = write.clone();
    tokio::time::sleep_until(expired.snapshot().deadline().unwrap().into()).await;
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            expired.snapshot(),
            &expiredwrite,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await,
        Err(MemoryStoreError::Request(error)) if error.kind() == std::io::ErrorKind::TimedOut
    ));
    assert_eq!(sdk::pin(&f).await.version(), version);
    let readfixture = Fixture::new(&ctx, "main");
    let readissuer = readfixture.issuer();
    let readonly = readfixture.role(
        &readissuer,
        graphit_hub::native::Role::Coordinator,
        &[Permission::Read(Module::Memory)],
    );
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &readonly,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await,
        Err(MemoryStoreError::Auth(graphit_auth::AuthError::Denied))
    ));
    assert!(!readfixture.project.runtime_root().join("memory").exists());
}
