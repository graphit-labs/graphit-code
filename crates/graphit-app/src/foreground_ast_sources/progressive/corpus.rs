//! FILE publication into the project's single branch-aware search corpus.
use super::*;
use futures_util::TryStreamExt;
use graphit_ast::corpus;
use graphit_ast::live_graph::LiveGraphMaintenance;
use graphit_data::lance_branch_store::{AST_INDEX_BATCH, cleanup_ast_corpus};

pub(crate) struct ProgressivePublication<'a> {
    observations: Option<(
        Arc<crate::index_control::IndexControl>,
        graphit_daemon::supervisor::SupervisionKey,
    )>,
    cohort: CapturedCohort,
    project: graphit_auth::ProjectSelection<'a>,
    original: Arc<SnapshotContext>,
    path: PathBuf,
    files_since_maintenance: usize,
    /// The corpus before this run's first deletion: a renamed or moved entity
    /// takes its vectors from there by text, whatever its old path.
    reuse_base: Option<BranchSnapshot>,
}

impl<'a> ProgressivePublication<'a> {
    pub(crate) fn observe_indices(
        &mut self,
        indices: Option<Arc<crate::index_control::IndexControl>>,
        key: graphit_daemon::supervisor::SupervisionKey,
    ) {
        self.observations = indices.map(|indices| (indices, key));
    }
    pub async fn open(
        project: graphit_auth::ProjectSelection<'a>,
        original: Arc<SnapshotContext>,
        registry: Arc<LiveAstRegistry>,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<Self> {
        recheck()?;
        let cohort = registry
            .capture_cohort(project, &original, true)?
            .ok_or(io::ErrorKind::NotFound)?;
        let fence = write_fence(&cohort.slot.fence, &original).await?;
        let path = project
            .scope
            .runtime_root()
            .join("ast")
            .join(corpus::DIRECTORY);
        let directory = path.parent().ok_or(io::ErrorKind::InvalidData)?;
        std::fs::create_dir_all(directory)?;
        original.check()?;
        if !path.try_exists()? {
            let stage = tempfile::Builder::new()
                .prefix(".corpus-create-")
                .tempdir_in(directory)?;
            let prepared = LanceModuleStore::prepare_create(
                stage.path().to_str().ok_or(io::ErrorKind::InvalidData)?,
                corpus::schema(),
                vec![RecordBatch::new_empty(corpus::schema())],
            )
            .await
            .map_err(err)?;
            #[cfg(test)]
            {
                let gate = registry.1.lock().unwrap().clone();
                if let Some(gate) = gate {
                    gate.wait().await;
                }
            }
            recheck()?;

            prepared.commit().await.map_err(err)?;
            let initial = BranchSnapshot::capture_observed(
                stage.path().to_str().ok_or(io::ErrorKind::InvalidData)?,
                None,
                None,
            )
            .await
            .map_err(err)?;
            if let Some(indices) = initial.prepare_ast_indices().await? {
                recheck()?;
                indices.commit().await.map_err(err)?;
            }
            recheck()?;

            match graphit_fs::rename_exclusive(stage.path(), &path) {
                Ok(()) => (),
                // Another version may have installed the same empty Main while
                // this version held only its own graph fence. Reopen and validate
                // that actual winner below; no schema/path fallback is accepted.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
        let mut search = snapshot(&path, project, &original).await?;
        if search.inherited_target().is_some() {
            recheck()?;
            search = search.materialize().await.map_err(err)?;
        }
        drop(search);
        drop(fence);
        Ok(Self {
            observations: None,
            cohort,
            project,
            original,
            path,
            files_since_maintenance: 0,
            reuse_base: None,
        })
    }

    pub(in crate::foreground_ast_sources) async fn capture_index(
        &self,
    ) -> io::Result<Arc<LiveIndex>> {
        self.cohort
            .capture_index(&self.original, true)
            .await?
            .ok_or(io::ErrorKind::NotFound.into())
    }

    async fn capture_search(&self) -> io::Result<BranchSnapshot> {
        snapshot(&self.path, self.project, &self.original).await
    }

    pub async fn retain_paths(
        &mut self,
        retained: &BTreeSet<&str>,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let _fence = write_fence(&self.cohort.slot.fence, &self.original).await?;
        let search = self.capture_search().await?;
        let deleted = if retained.is_empty() {
            lit(true)
        } else {
            col("path").in_list(retained.iter().map(|path| lit(*path)).collect(), true)
        };
        let mut scan = search.scan();
        scan.project(&["path"]).map_err(err)?;
        scan.filter_expr(deleted.clone());
        scan.limit(Some(1), None).map_err(err)?;
        let mut stream = scan.try_into_stream().await.map_err(err)?;
        let present = stream
            .try_next()
            .await
            .map_err(err)?
            .is_some_and(|batch| batch.num_rows() != 0);
        drop(stream);
        if present {
            self.reuse_base.get_or_insert_with(|| search.clone());
            let prepared = search.prepare_delete_expr(deleted).await.map_err(err)?;
            recheck()?;

            drop(prepared.commit().await.map_err(err)?);
            recheck()?;
        }
        Ok(())
    }

    pub async fn publish_file(
        &mut self,
        file: FilePublication,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<u64> {
        let _fence = write_fence(&self.cohort.slot.fence, &self.original).await?;
        recheck()?;
        let search = self.capture_search().await?;
        let previous = corpus::promote_identities(
            &file_rows(&search, &file.path, &self.original).await?,
            &file.identity_changes,
            &self.original,
        )?;
        let projections = corpus::promote_identities(
            &concat(
                graphit_ast::native_nn::native_nn_projection_schema(),
                file.projections.clone(),
            )?,
            &file.identity_changes,
            &self.original,
        )?;
        let moved = moved_rows(
            self.reuse_base.as_ref().unwrap_or(&search),
            &search,
            &file.path,
            &previous,
            &projections,
            &self.original,
        )
        .await?;
        let previous = concat(previous.schema(), vec![previous, moved])?;
        let rows = corpus::encode_file(
            Arc::new(search.schema().clone()),
            concat(graphit_ast::entity_search::schema(), file.search.clone())?,
            projections,
            Some(&previous),
            &self.original,
        )?;
        let prepared = prepare_file(&search, &file.path, rows).await?;
        recheck()?;

        drop(prepared.commit().await.map_err(err)?);
        // Text becomes queryable before the independent graph publication.
        let index = self.capture_index().await?;
        let revision = index.graph.replace_file(input(&file), &self.original)?;
        drop(index);
        recheck()?;

        drop(search);
        drop(_fence);
        self.after_file(recheck).await?;
        Ok(revision)
    }

    pub async fn enrich_file(
        &mut self,
        file: FilePublication,
        expected_revision: u64,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<Option<u64>> {
        let _fence = write_fence(&self.cohort.slot.fence, &self.original).await?;
        recheck()?;

        let index = self.capture_index().await?;
        if !index
            .graph
            .file_observation(&file.path, &self.original)?
            .is_some_and(|row| {
                row.file_revision == expected_revision && row.source_sha256 == file.source_sha256
            })
        {
            return Ok(None);
        }
        let search = self.capture_search().await?;
        let previous = corpus::promote_identities(
            &file_rows(&search, &file.path, &self.original).await?,
            &file.identity_changes,
            &self.original,
        )?;
        let old_lexical = lexical(&previous)?;
        let lexical = union(
            old_lexical,
            concat(graphit_ast::entity_search::schema(), file.search.clone())?,
        )?;
        let prepared = union(
            corpus::projections(&previous, &self.original)?,
            corpus::promote_identities(
                &concat(
                    graphit_ast::native_nn::native_nn_projection_schema(),
                    file.projections.clone(),
                )?,
                &file.identity_changes,
                &self.original,
            )?,
        )?;
        let rows = corpus::encode_file(
            Arc::new(search.schema().clone()),
            lexical,
            prepared,
            Some(&previous),
            &self.original,
        )?;
        let prepared = prepare_file(&search, &file.path, rows).await?;
        let revision =
            match index
                .graph
                .enrich_file(input(&file), expected_revision, &self.original)
            {
                Ok(version) => version,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) => return Err(error),
            };
        drop(index);
        recheck()?;

        drop(prepared.commit().await.map_err(err)?);
        recheck()?;

        drop(search);
        drop(_fence);
        self.after_file(recheck).await?;
        Ok(Some(revision))
    }

    pub async fn remove_file(
        &mut self,
        path: &str,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<u64> {
        let _fence = write_fence(&self.cohort.slot.fence, &self.original).await?;
        recheck()?;
        let search = self.capture_search().await?;
        self.reuse_base.get_or_insert_with(|| search.clone());
        let prepared = search
            .prepare_delete_expr(col("path").eq(lit(path)))
            .await
            .map_err(err)?;
        recheck()?;

        drop(prepared.commit().await.map_err(err)?);
        let index = self.capture_index().await?;
        let revision = index.graph.remove_file(path, &self.original)?;
        drop(index);
        recheck()?;

        drop(search);
        drop(_fence);
        self.after_file(recheck).await?;
        Ok(revision)
    }

    async fn after_file(&mut self, recheck: &impl Fn() -> io::Result<()>) -> io::Result<()> {
        self.files_since_maintenance += 1;
        if self.files_since_maintenance >= AST_INDEX_BATCH {
            self.maintain_indices(recheck).await?;
        }
        Ok(())
    }

    pub(crate) async fn maintain_indices(
        &mut self,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let _fence = write_fence(&self.cohort.slot.fence, &self.original).await?;
        let search = self.capture_search().await?;
        let check = || {
            recheck()?;
            self.original.check()
        };
        if let Some((indices, key)) = &self.observations {
            indices.observe(key, "ast.lexical", "running", None, None);
        }
        match search.maintain_ast_indices(&self.original, &check).await {
            Ok(_) => {
                if let Some((indices, key)) = &self.observations {
                    indices.observe(
                        key,
                        "ast.lexical",
                        "completed",
                        Some(search.version()),
                        None,
                    );
                }
            }
            Err(error) => {
                if let Some((indices, key)) = &self.observations {
                    indices.observe(key, "ast.lexical", "failed", None, Some(error.to_string()));
                }
                check()?;
                tracing::warn!(%error,"AST index maintenance deferred");
            }
        }
        self.files_since_maintenance = 0;
        Ok(())
    }

    pub(crate) async fn maintain_shards_batch(
        &self,
        recheck: &impl Fn() -> io::Result<()>,
        source_preemption: Option<&Cancellation>,
    ) -> io::Result<Option<LiveGraphMaintenance>> {
        recheck()?;
        let fence = match source_preemption {
            Some(source_preemption) => tokio::select! {
                biased;
                () = source_preemption.cancelled() => {
                    recheck()?;
                    return Ok(None);
                },
                fence = write_fence(&self.cohort.slot.fence, &self.original) => fence?,
            },
            None => write_fence(&self.cohort.slot.fence, &self.original).await?,
        };

        let Some(index) = self.cohort.capture_index(&self.original, false).await? else {
            return Ok(None);
        };
        recheck()?;
        if source_preemption.is_some_and(Cancellation::is_cancelled) {
            return Ok(None);
        }
        let original = Arc::clone(&self.original);
        let report = tokio::task::spawn_blocking(move || {
            // Keep the same publication fence owned until native maintenance
            // returns, even if the composing future is interrupted.
            let _fence = fence;
            index.graph.maintain_shards(&original)
        })
        .await
        .map_err(err)??;
        recheck()?;

        Ok(Some(report))
    }

    pub(crate) async fn finish_maintenance(
        &mut self,
        recheck: &impl Fn() -> io::Result<()>,
        source_preemption: Option<&Cancellation>,
    ) -> io::Result<()> {
        recheck()?;
        if source_preemption.is_some_and(Cancellation::is_cancelled) {
            return Ok(());
        }
        let mut more = self
            .maintain_shards_batch(recheck, source_preemption)
            .await?
            .is_some_and(|report| report.more);
        while more {
            // Source deltas take over between bounded atomic batches. The next
            // real maintenance cadence rediscovers the durable remaining work.
            tokio::task::yield_now().await;
            recheck()?;
            if source_preemption.is_some_and(Cancellation::is_cancelled) {
                return Ok(());
            }
            more = self
                .maintain_shards_batch(recheck, source_preemption)
                .await?
                .is_some_and(|report| report.more);
        }
        recheck()?;
        if source_preemption.is_some_and(Cancellation::is_cancelled) {
            return Ok(());
        }
        // Independent Lance maintenance must not gate physical graph batches.
        self.maintain_indices(recheck).await
    }

    pub(crate) async fn clean_history(
        self,
        recheck: &impl Fn() -> io::Result<()>,
    ) -> io::Result<()> {
        let search = self.capture_search().await?;
        clean_corpus_history(&self.path, search, &self.original, recheck).await
    }
}

pub(crate) async fn clean_corpus_history(
    path: &Path,
    search: BranchSnapshot,
    original: &SnapshotContext,
    recheck: &impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    let due = search.ast_history_due().await;
    drop(search);
    recheck()?;

    let result = match due {
        Ok(true) => cleanup_ast_corpus(path, original).await.map(|_| ()),
        Ok(false) => Ok(()),
        Err(error) => Err(error),
    };
    if let Err(error) = result {
        recheck()?;
        tracing::warn!(%error, "AST obsolete version cleanup deferred");
    }
    recheck()
}

fn input(file: &FilePublication) -> graphit_ast::live_graph::LiveFileInput<'_> {
    graphit_ast::live_graph::LiveFileInput {
        path: &file.path,
        source_sha256: file.source_sha256,
        raw_version: file.raw_version,
        nodes: &file.nodes,
        edges: &file.edges,
        definitions: &file.definitions,
        references: &file.references,
        scip_document: file.scip_document.as_deref(),
        pending_compiler: file.pending_compiler.as_deref(),
        scip_compiler: file.scip_compiler.as_deref(),
        oracle: &file.oracle,
        oracle_file: file.oracle_file.as_ref(),
    }
}

pub(crate) async fn snapshot(
    path: &Path,
    project: graphit_auth::ProjectSelection<'_>,
    original: &SnapshotContext,
) -> io::Result<BranchSnapshot> {
    original.check()?;

    let branch = project.version.lance_branch();
    let observed = BranchSnapshot::capture_ast_corpus(
        path,
        (!branch.is_empty()).then_some(branch.as_str()),
        original,
    )
    .await?;

    original.check()?;
    corpus::validate_schema(observed.schema())?;
    Ok(observed)
}

/// Embedded rows of other paths in `base` whose text this FILE now projects
/// and its own rows do not embed: one row per text.
async fn moved_rows(
    base: &BranchSnapshot,
    current: &BranchSnapshot,
    path: &str,
    previous: &RecordBatch,
    projections: &RecordBatch,
    original: &SnapshotContext,
) -> io::Result<RecordBatch> {
    use arrow_array::{Array, FixedSizeBinaryArray};
    use lance::deps::datafusion::common::ScalarValue;
    let empty = || RecordBatch::new_empty(previous.schema());
    if base.schema() != current.schema()
        || base.schema().field_with_name("vector").is_err()
        || corpus::model(base.schema())?.is_none()
    {
        return Ok(empty());
    }
    // `embedded`: only rows that already carry vectors.
    let hashes = |batch: &RecordBatch, embedded: bool| -> io::Result<BTreeSet<Vec<u8>>> {
        let Some(column) = batch.column_by_name("projection_sha256") else {
            return Ok(BTreeSet::new());
        };
        let column = column
            .as_any()
            .downcast_ref::<FixedSizeBinaryArray>()
            .ok_or(io::ErrorKind::InvalidData)?;
        let vectors = batch.column_by_name("vector").filter(|_| embedded);
        Ok((0..batch.num_rows())
            .filter(|row| column.is_valid(*row) && vectors.is_none_or(|v| v.is_valid(*row)))
            .map(|row| column.value(row).to_vec())
            .collect())
    };
    let own = hashes(previous, true)?;
    let wanted = hashes(projections, false)?
        .into_iter()
        .filter(|hash| !own.contains(hash))
        .collect::<Vec<_>>();
    let mut found = BTreeSet::new();
    let mut rows = Vec::new();
    for chunk in wanted.chunks(256) {
        original.check()?;
        let mut scan = base.scan();
        scan.filter_expr(
            col("projection_sha256")
                .in_list(
                    chunk
                        .iter()
                        .map(|hash| lit(ScalarValue::FixedSizeBinary(32, Some(hash.clone()))))
                        .collect(),
                    false,
                )
                .and(col("path").not_eq(lit(path)))
                .and(col("vector").is_not_null()),
        );
        let mut stream = scan.try_into_stream().await.map_err(err)?;
        while let Some(batch) = stream.try_next().await.map_err(err)? {
            original.check()?;
            let column = batch
                .column_by_name("projection_sha256")
                .and_then(|column| column.as_any().downcast_ref::<FixedSizeBinaryArray>())
                .ok_or(io::ErrorKind::InvalidData)?;
            let first = arrow_array::BooleanArray::from(
                (0..batch.num_rows())
                    .map(|row| found.insert(column.value(row).to_vec()))
                    .collect::<Vec<_>>(),
            );
            rows.push(arrow_select::filter::filter_record_batch(&batch, &first).map_err(err)?);
        }
    }
    concat(previous.schema(), rows)
}

pub(crate) async fn file_rows(
    snapshot: &BranchSnapshot,
    path: &str,
    original: &SnapshotContext,
) -> io::Result<RecordBatch> {
    let mut scan = snapshot.scan();
    scan.filter_expr(col("path").eq(lit(path)));
    let mut stream = scan.try_into_stream().await.map_err(err)?;
    let mut rows = Vec::new();
    while let Some(batch) = stream.try_next().await.map_err(err)? {
        original.check()?;
        rows.push(batch);
    }
    concat(Arc::new(snapshot.schema().clone()), rows)
}

async fn prepare_file(
    snapshot: &BranchSnapshot,
    path: &str,
    batch: RecordBatch,
) -> io::Result<graphit_data::lance_branch_store::PreparedDelta> {
    let stream = Box::pin(RecordBatchStreamAdapter::new(
        batch.schema(),
        tokio_stream::iter([Ok(batch)]),
    ));
    snapshot
        .prepare_replace_paths_stream(
            &[path.to_owned()],
            stream,
            vec!["uid".into(), "data_key".into()],
        )
        .await
        .map_err(err)
}

fn lexical(batch: &RecordBatch) -> io::Result<RecordBatch> {
    let schema = graphit_ast::entity_search::schema();
    let arrays = schema
        .fields()
        .iter()
        .map(|field| {
            batch
                .column_by_name(field.name())
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        })
        .collect::<io::Result<Vec<_>>>()?;
    RecordBatch::try_new(schema, arrays).map_err(err)
}

fn union(old: RecordBatch, new: RecordBatch) -> io::Result<RecordBatch> {
    use arrow_array::{Array, BooleanArray};
    let keys = |batch: &RecordBatch| -> io::Result<Vec<(String, String)>> {
        let col = |name| {
            batch
                .column_by_name(name)
                .and_then(|a| a.as_any().downcast_ref::<StringArray>())
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        };
        let (uid, key) = (col("uid")?, col("data_key")?);
        if uid.null_count() != 0 || key.null_count() != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((0..batch.num_rows())
            .map(|row| (uid.value(row).to_owned(), key.value(row).to_owned()))
            .collect())
    };
    let present = keys(&new)?.into_iter().collect::<BTreeSet<_>>();
    let mask = BooleanArray::from(
        keys(&old)?
            .iter()
            .map(|key| !present.contains(key))
            .collect::<Vec<_>>(),
    );
    let old = arrow_select::filter::filter_record_batch(&old, &mask).map_err(err)?;
    concat(new.schema(), vec![old, new])
}

fn concat(schema: Arc<arrow_schema::Schema>, batches: Vec<RecordBatch>) -> io::Result<RecordBatch> {
    if batches.is_empty() {
        return Ok(RecordBatch::new_empty(schema));
    }
    arrow_select::concat::concat_batches(&schema, &batches).map_err(err)
}
