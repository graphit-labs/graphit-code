use arrow_array::{FixedSizeListArray, Float32Array, RecordBatch, StringArray, types::Float32Type};
use arrow_schema::{DataType, Field, Schema};
use graphit_core::file_io::SnapshotContext;
use graphit_data::{
    lance_branch_store::{
        AST_INDEX_BATCH, AST_VECTOR_INDEX, BranchSnapshot, ast_vector_index_params,
        cleanup_ast_corpus, col, lit,
    },
    lance_module_store::LanceModuleStore,
};
use lance_index::scalar::FullTextSearchQuery;
use std::{collections::BTreeSet, error::Error, sync::Arc};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn rows(path: &str, text: &str, embedding: Option<[f32; 2]>) -> RecordBatch {
    let vector = FixedSizeListArray::from_iter_primitive::<Float32Type, _, _>(
        [embedding.map(|values| values.map(Some))],
        2,
    );
    let schema = Arc::new(Schema::new(
        ["path", "uid", "data_key", "name", "content"]
            .map(|field| Field::new(field, DataType::Utf8, false))
            .into_iter()
            .chain([Field::new(
                "vector",
                DataType::FixedSizeList(Arc::new(Field::new("item", DataType::Float32, true)), 2),
                true,
            )])
            .collect::<Vec<_>>(),
    ));
    let column = |s: &str| Arc::new(StringArray::from(vec![s]));
    RecordBatch::try_new(
        schema,
        vec![
            column(path),
            column(path),
            column(path),
            column(text),
            column(text),
            Arc::new(vector),
        ],
    )
    .unwrap()
}

async fn publish(
    snapshot: &BranchSnapshot,
    path: &str,
    text: &str,
    embedding: Option<[f32; 2]>,
) -> TestResult<BranchSnapshot> {
    let next = snapshot
        .prepare_merge(vec![rows(path, text, embedding)], vec!["path".into()])
        .await?
        .commit()
        .await?;
    assert_eq!(next.version(), snapshot.version() + 1);
    Ok(next)
}

async fn fts(
    snapshot: &BranchSnapshot,
    query: &str,
    window: Option<(i64, i64)>,
) -> TestResult<Vec<String>> {
    let mut scan = snapshot.scan();
    scan.project(&["path", "_score"])?;
    let query = FullTextSearchQuery::new(query.into())
        .with_columns(&["name".into(), "content".into()])?
        .limit(window.map(|(limit, offset)| limit + offset));
    scan.full_text_search(query)?;
    if let Some((limit, offset)) = window {
        scan.limit(Some(limit), Some(offset))?;
    }
    let batch = scan.try_into_batch().await?;
    let scores = batch
        .column(1)
        .as_any()
        .downcast_ref::<Float32Array>()
        .unwrap();
    assert!(scores.values().windows(2).all(|pair| pair[0] >= pair[1]));
    Ok(batch
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
        .iter()
        .flatten()
        .map(str::to_owned)
        .collect())
}

async fn hits(snapshot: &BranchSnapshot, query: &str) -> TestResult<BTreeSet<String>> {
    let ordered = fts(snapshot, query, None).await?;
    let count = ordered.len();
    let unique = ordered.into_iter().collect::<BTreeSet<_>>();
    assert_eq!(
        unique.len(),
        count,
        "indexed and residual fragments must not duplicate hits"
    );
    Ok(unique)
}

async fn nearest(snapshot: &BranchSnapshot) -> TestResult<String> {
    let mut scan = snapshot.scan();
    scan.project(&["path"])?;
    scan.nearest("vector", &Float32Array::from(vec![1., 0.]), 1)?;
    let batch = scan.try_into_batch().await?;
    Ok(batch
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
        .value(0)
        .into())
}

#[tokio::test]
async fn progressive_files_and_native_branch_survive_batched_maintenance() -> TestResult {
    eprintln!("ast corpus maintenance phase=seed");
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("corpus.lance");
    let original = SnapshotContext::service(Default::default());
    let schema = rows("", "", None).schema();
    LanceModuleStore::create(
        path.to_str().unwrap(),
        schema.clone(),
        vec![RecordBatch::new_empty(schema)],
    )
    .await?;
    let mut root = BranchSnapshot::capture_ast_corpus(&path, None, &original).await?;
    root = root.prepare_ast_indices().await?.unwrap().commit().await?;
    let first = publish(&root, "keep", "original_snake_case", Some([1., 0.])).await?;
    drop(root);
    assert_eq!(
        hits(&first, "original_snake_case").await?,
        BTreeSet::from(["keep".into()])
    );
    assert!(hits(&first, "snake").await?.is_empty());
    eprintln!("ast corpus maintenance phase=child");
    let mut child = BranchSnapshot::capture_ast_corpus(&path, Some("feature"), &original)
        .await?
        .materialize()
        .await?;
    child = publish(&child, "child", "childonly", None).await?;
    eprintln!("ast corpus maintenance phase=update");
    let mut current = publish(&first, "keep", "newroot", Some([1., 0.])).await?;
    for number in 0..AST_INDEX_BATCH {
        current = publish(&current, &format!("file{number}"), "commonword", None).await?;
    }
    current = current
        .prepare_delete_expr(col("path").eq(lit("file0")))
        .await?
        .commit()
        .await?;
    let expected = hits(&current, "commonword").await?;
    assert_eq!(expected.len(), AST_INDEX_BATCH - 1);
    assert!(!expected.contains("file0"));
    assert_eq!(nearest(&current).await?, "keep");
    assert!(hits(&current, "childonly").await?.is_empty());
    assert!(hits(&current, "original_snake_case").await?.is_empty());
    let before_head = current.version();
    eprintln!("ast corpus maintenance phase=maintenance");
    assert!(current.maintain_ast_indices(&original, &|| Ok(())).await?);
    let latest = BranchSnapshot::capture_ast_corpus(&path, None, &original).await?;
    assert!(
        latest.version() > before_head,
        "maintenance publishes a newer snapshot"
    );
    assert_eq!(hits(&latest, "commonword").await?, expected);
    assert_eq!(nearest(&latest).await?, "keep");
    eprintln!("ast corpus maintenance phase=mixed");
    let mixed = publish(&latest, "new", "commonword incoming", None).await?;
    let expected_root_head = mixed.version();
    let expected_child_head = child.version();
    assert_eq!(hits(&mixed, "commonword").await?.len(), expected.len() + 1);
    assert_eq!(
        hits(&mixed, "incoming").await?,
        BTreeSet::from(["new".into()])
    );
    assert_eq!(fts(&mixed, "commonword", Some((3, 0))).await?.len(), 3);
    assert_eq!(fts(&mixed, "commonword", Some((3, 3))).await?.len(), 3);
    drop(mixed);
    eprintln!("ast corpus maintenance phase=old-pin");
    assert_eq!(
        hits(&first, "original_snake_case").await?,
        BTreeSet::from(["keep".into()])
    );
    assert!(cleanup_ast_corpus(&path, &original).await?.is_none());

    drop((first, current, child, latest));
    eprintln!("ast corpus maintenance phase=cleanup");
    let report = cleanup_ast_corpus(&path, &original).await?.unwrap();
    let (root_before, root_after) = report
        .iter()
        .find(|(before, _)| before.branch.is_none())
        .unwrap();
    assert!(root_before.manifests > AST_INDEX_BATCH as u64);
    assert!(
        root_after.manifests >= 1 && root_after.manifests < root_before.manifests,
        "cleanup trims obsolete versions while retaining the current head"
    );
    assert_eq!(report.len(), 2);
    for (before, after) in &report {
        assert_eq!(before.branch, after.branch);
        assert_eq!(before.head, after.head);
        assert_eq!(before.rows, after.rows);
    }
    assert!(root_after.fragments < AST_INDEX_BATCH / 2);
    assert!(root_after.index_segments >= 5);

    eprintln!("ast corpus maintenance phase=reopen");
    let root = BranchSnapshot::capture_ast_corpus(&path, None, &original).await?;
    let child = BranchSnapshot::capture_ast_corpus(&path, Some("feature"), &original).await?;
    assert_eq!(root.version(), expected_root_head);
    assert_eq!(child.version(), expected_child_head);
    assert_eq!(child.physical_branch(), Some("feature"));
    let mut expected = expected;
    expected.insert("new".into());
    assert_eq!(hits(&root, "commonword").await?, expected);
    assert_eq!(
        hits(&child, "original_snake_case").await?,
        BTreeSet::from(["keep".into()])
    );
    assert_eq!(
        hits(&child, "childonly").await?,
        BTreeSet::from(["child".into()])
    );
    assert!(hits(&child, "newroot").await?.is_empty());
    assert_eq!(nearest(&root).await?, "keep");
    assert_eq!(nearest(&child).await?, "keep");
    Ok(())
}

async fn lookup(snapshot: &BranchSnapshot, path: &str) -> TestResult<usize> {
    let mut scan = snapshot.scan();
    scan.project(&["path"])?;
    scan.filter_expr(col("path").eq(lit(path.to_owned())));
    Ok(scan.try_into_batch().await?.num_rows())
}

/// A new branch shares Main's index files through Lance's shallow clone until
/// its first compaction. Every later read, maintenance pass and cleanup on the
/// branch, on Main and on later branches must find each referenced file.
#[tokio::test]
async fn branch_maintenance_and_cleanup_keep_inherited_indices_readable() -> TestResult {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("corpus.lance");
    let context = Arc::new(SnapshotContext::service(Default::default()));
    let original = context.as_ref();
    let schema = rows("", "", None).schema();
    LanceModuleStore::create(
        path.to_str().unwrap(),
        schema.clone(),
        vec![RecordBatch::new_empty(schema)],
    )
    .await?;
    let mut main = BranchSnapshot::capture_ast_corpus(&path, None, original).await?;
    main = main.prepare_ast_indices().await?.unwrap().commit().await?;
    main = publish(&main, "keep", "mainword", Some([1., 0.])).await?;
    for number in 0..4 {
        main = publish(&main, &format!("main{number}"), "mainword", Some([0., 1.])).await?;
    }
    main = main
        .prepare_vector_index(
            "vector",
            AST_VECTOR_INDEX,
            &ast_vector_index_params(),
            &context,
        )
        .await?
        .unwrap()
        .commit()
        .await?;
    let main_head = main.version();
    drop(main);

    for branch in ["first", "second"] {
        eprintln!("branch maintenance phase={branch}");
        let mut child = BranchSnapshot::capture_ast_corpus(&path, Some(branch), original)
            .await?
            .materialize()
            .await?;
        assert_eq!(
            child.version(),
            main_head,
            "{branch} starts from Main's head"
        );
        for number in 0..AST_INDEX_BATCH {
            child = publish(&child, &format!("{branch}{number}"), "branchword", None).await?;
        }
        child = child
            .prepare_delete_expr(col("path").eq(lit("main0")))
            .await?
            .commit()
            .await?;
        assert!(child.maintain_ast_indices(original, &|| Ok(())).await?);
        drop(child);
        // Cleanup trims every branch and Main while the other branches stay live.
        assert!(cleanup_ast_corpus(&path, original).await?.is_some());

        let child = BranchSnapshot::capture_ast_corpus(&path, Some(branch), original).await?;
        assert_eq!(child.physical_branch(), Some(branch));
        let own = (0..AST_INDEX_BATCH)
            .map(|number| format!("{branch}{number}"))
            .collect::<BTreeSet<_>>();
        assert_eq!(hits(&child, "branchword").await?, own);
        let inherited = ["keep", "main1", "main2", "main3"].map(String::from).into();
        assert_eq!(hits(&child, "mainword").await?, inherited);
        assert_eq!(nearest(&child).await?, "keep");
        assert_eq!(lookup(&child, "main1").await?, 1);
        assert_eq!(lookup(&child, "main0").await?, 0);
        assert_eq!(lookup(&child, &format!("{branch}3")).await?, 1);
        // Later passes keep working on the branch's own segments.
        let child = publish(&child, "late", "branchword", None).await?;
        child.maintain_ast_indices(original, &|| Ok(())).await?;
        drop(child);

        let main = BranchSnapshot::capture_ast_corpus(&path, None, original).await?;
        assert_eq!(main.version(), main_head, "{branch} leaves Main unchanged");
        assert_eq!(hits(&main, "mainword").await?.len(), 5);
        assert!(hits(&main, "branchword").await?.is_empty());
        assert_eq!(nearest(&main).await?, "keep");
        assert_eq!(lookup(&main, "main0").await?, 1);
    }
    assert!(cleanup_ast_corpus(&path, original).await?.is_some());
    let first = BranchSnapshot::capture_ast_corpus(&path, Some("first"), original).await?;
    assert_eq!(hits(&first, "branchword").await?.len(), AST_INDEX_BATCH + 1);
    assert_eq!(lookup(&first, "late").await?, 1);
    assert_eq!(nearest(&first).await?, "keep");
    Ok(())
}
