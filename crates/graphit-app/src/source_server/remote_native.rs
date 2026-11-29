//! Installed remote readers keep the principal's service and SDK generation together.
pub(crate) mod semantic;

use crate::{
    native_storage_credentials::{BrokerStorage, broker_credentials},
    remote_native_mount::{ErrorKind, Mount, Selection},
};
use graphit_ast::{
    indexed_source::read_indexed_source,
    source_inspection::{IndexedSource, SourceInspection, inspect_source},
};
use graphit_auth::{Principal, Service, ServicePurpose};
use graphit_core::text_slice;
use graphit_data::{
    knowledge_index::{
        KnowledgeGeneration, KnowledgeHeadRead, KnowledgeHeadReadLimits, KnowledgeIndexError,
        KnowledgeIndexReadLimits,
    },
    knowledge_search::{KnowledgeLexicalQuery, KnowledgeSearchLimits},
    knowledge_snapshot::{
        KnowledgeSnapshotPage, read_knowledge_heads_snapshot_guarded,
        read_knowledge_snapshot_guarded, search_knowledge_snapshot_guarded,
    },
};
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, policy::RequestContext,
    remote_metadata::MetadataLimits,
};
use graphit_knowledge::preview::MarkdownPreviewLimits;
use std::sync::Arc;

pub(crate) struct Opened<'a> {
    pub(crate) selection: Selection<'a>,
    pub(crate) mount: Mount,
    storage: BrokerStorage,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn search_admitted(
    state: &super::State,
    principal: &Principal,
    original: &RequestContext<'_>,
    id: &ArtifactId,
    version: &ConcreteVersion,
    input: &crate::foreground_knowledge::search::Input,
    limits: KnowledgeSearchLimits,
    session: &str,
) -> Result<Option<crate::foreground_knowledge::search::SearchOutcome>, ErrorKind> {
    use crate::foreground_knowledge::search;
    let Some(selection) = Selection::capture(
        principal,
        ArtifactType::Knowledge,
        original,
        &state.policy.registry,
        id,
        version,
    )?
    else {
        return Ok(None);
    };
    let service = state.auth.issuer().provider_service(
        principal,
        ServicePurpose::HubRead,
        selection.record().provider_name(),
    )?;
    let metadata = crate::native_publication::metadata_limits(
        state.policy.content,
        state.policy.registry.limits().projection(),
    );
    let opened = open(
        selection,
        &service,
        &state.native_http,
        state.native_allow_loopback_http,
        metadata,
    )
    .await?;
    let preview = search::preview_limits(state.policy.content).map_err(ErrorKind::Knowledge)?;
    let rerank = crate::foreground_knowledge::imported_search::ImportedRerankContext {
        auth: &state.auth,
        owner: crate::foreground_knowledge::imported_search::ImportedRerankOwner::Source {
            hook: state.hook.as_deref(),
            installation: &state.policy.installation,
            local_models: &state.local_models,
        },
        verifiers: state.native_verifiers.as_deref(),
    };
    let outcome = if input.mode == search::Mode::Fts {
        opened
            .search(
                &service,
                input.native(session),
                limits,
                preview,
                principal,
                input,
                &rerank,
            )
            .await?
    } else {
        let resources = state.semantic_model()?;
        let binding = serde_json::to_string(&(session, input.mode, input.metric))
            .map_err(|error| ErrorKind::Operation(std::io::Error::other(error)))?;
        semantic::query(
            &opened,
            &service,
            principal,
            resources.as_deref(),
            &rerank,
            input,
            crate::knowledge_semantic::KnowledgeSemanticSearchOptions {
                page: input.native(&binding),
                mode: input.vector_mode(),
                metric: input.metric.native(),
                limits,
                preview,
            },
        )
        .await?
    };
    opened.check(&service)?;
    Ok(Some(outcome))
}

/// Native CLI/MCP Source entry. Only a local backend returns `None`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn inspect_with_auth(
    state: &super::State,
    id: &ArtifactId,
    version: &ConcreteVersion,
    source: &crate::ast_source::SourceParameters,
    fallback: Option<graphit_auth::ProjectSelection<'_>>,
    request: &graphit_hub::policy::RequestContext<'_>,
    credential: &str,
    local: bool,
) -> Result<Option<SourceInspection>, ErrorKind> {
    let issuer = state.auth.issuer();
    let caller = if local {
        issuer.authenticate_local(credential)
    } else {
        issuer.authenticate_runtime(credential)
    }
    .map_err(ErrorKind::Auth)?;
    let Some(selection) = Selection::capture(
        &caller,
        ArtifactType::Ast,
        request,
        &state.policy.registry,
        id,
        version,
    )?
    else {
        return Ok(None);
    };
    let service = issuer.provider_service(
        &caller,
        ServicePurpose::HubRead,
        selection.record().provider_name(),
    )?;
    let limits = crate::native_publication::metadata_limits(
        state.policy.content,
        state.policy.registry.limits().projection(),
    );
    let opened = open(
        selection,
        &service,
        &state.native_http,
        state.native_allow_loopback_http,
        limits,
    )
    .await?;
    let selectors = source.selection();
    let result = if source.has_entity() {
        opened
            .entity(
                &service,
                source,
                &selectors,
                state.policy.native_install.graph,
                state.policy.graph_query,
            )
            .await?
    } else if let Some(result) = opened.source(&service, &source.path, &selectors).await? {
        result
    } else {
        use graphit_core::artifact_store::{CapturedSourceReader, StoreOwner};
        let project = fallback.ok_or_else(|| {
            ErrorKind::Inspection(
                graphit_ast::source_inspection::SourceInspectionError::PhysicalUnavailable,
            )
        })?;
        if !matches!(project.scope.owner(), StoreOwner::Project { project_id } if *project_id == opened.selection.source().producer())
        {
            return Err(ErrorKind::InvalidBinding);
        }
        let project_read = caller.with_project(project).map_err(ErrorKind::Auth)?;
        graphit_auth::authorize(
            &project_read,
            graphit_auth::Permission::Read(graphit_core::module_settings::Module::Ast),
        )
        .map_err(ErrorKind::Auth)?;
        let physical = CapturedSourceReader::capture_project(
            project.scope,
            std::path::Path::new(&source.path),
            graphit_fs::NodeKind::File,
            &state.policy.file,
            state.policy.read,
            request.snapshot(),
        )?;
        inspect_source(
            IndexedSource::Missing,
            Some(graphit_ast::source_inspection::PhysicalSource {
                reader: &physical,
                relative: std::path::Path::new(""),
            }),
            &selectors,
            request.snapshot(),
        )
        .map_err(ErrorKind::Inspection)?
    };
    opened.check(&service)?;
    Ok(Some(result))
}

/// Open the exact remote selection captured before acquiring its credentials.
pub(crate) async fn open<'a>(
    selection: Selection<'a>,
    service: &Service,
    client: &reqwest::Client,
    allow_loopback_http: bool,
    limits: MetadataLimits,
) -> Result<Opened<'a>, ErrorKind> {
    selection.check(service)?;
    let storage = broker_credentials(
        service,
        selection.request(),
        selection.source().producer(),
        client,
        allow_loopback_http,
    )
    .await
    .map_err(ErrorKind::Credentials)?;
    selection.check(service)?;
    let record = selection.record();
    if record.bucket() != storage.bucket
        || record.region() != storage.region
        || record.prefix() != storage.prefix
        || record.endpoint().map(|value| value.trim_end_matches('/'))
            != storage
                .endpoint
                .as_deref()
                .map(|value| value.trim_end_matches('/'))
    {
        return Err(ErrorKind::InvalidBinding);
    }
    let mount = Mount::open(&selection, service, storage.store.clone(), limits).await?;
    let opened = Opened {
        selection,
        mount,
        storage,
    };
    opened.check(service)?;
    Ok(opened)
}

impl Opened<'_> {
    pub(crate) fn check(&self, service: &Service) -> Result<(), ErrorKind> {
        self.selection.check(service)?;
        self.storage.check().map_err(ErrorKind::Credentials)
    }
    fn data_check(&self, service: &Service) -> Result<(), KnowledgeIndexError> {
        self.check(service)
            .map_err(|error| KnowledgeIndexError::Request(std::io::Error::other(error)))
    }
    /// An explicit source miss permits the caller's separately admitted disk fallback.
    pub(crate) async fn source(
        &self,
        service: &Service,
        path: &str,
        selectors: &text_slice::Request,
    ) -> Result<Option<SourceInspection>, ErrorKind> {
        self.check(service)?;
        let Some(snapshot) = self.mount.source(&self.selection, service).await? else {
            return Ok(None);
        };
        let original = self.selection.request().snapshot();
        let source = read_indexed_source(&snapshot, path, original)
            .await
            .map_err(ErrorKind::Indexed)?;
        self.check(service)?;
        let indexed = source.source(original).map_err(ErrorKind::Indexed)?;
        if matches!(indexed, IndexedSource::Missing) {
            return Ok(None);
        }
        let inspected =
            inspect_source(indexed, None, selectors, original).map_err(ErrorKind::Inspection)?;
        self.check(service)?;
        Ok(Some(inspected))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn entity(
        &self,
        service: &Service,
        source: &crate::ast_source::SourceParameters,
        selectors: &text_slice::Request,
        graph_policy: graphit_data::LocalGraphPolicy,
        options: graphit_ast::icebug_query::QueryOptions,
    ) -> Result<SourceInspection, ErrorKind> {
        self.check(service)?;
        let graph = self
            .mount
            .graph(&self.selection, service, graph_policy)
            .await?;
        let original = Arc::clone(self.selection.request().snapshot());
        let runtime = tokio::runtime::Handle::current();
        let input = source.clone();
        let query_original = Arc::clone(&original);
        // Always join the owned query. Its native interrupt observes this Original;
        // dropping the consumer does not detach a blocking query onto remote storage.
        let window = tokio::task::spawn_blocking(move || {
            input.resolve_remote_window(&graph, &query_original, &runtime, options)
        })
        .await
        .map_err(|error| ErrorKind::Operation(std::io::Error::other(error)))?
        .map_err(ErrorKind::Entity)?;
        self.check(service)?;
        self.entity_at(service, &source.path, selectors, window)
            .await
    }
    /// Apply an extent resolved from this mount's exact graph on its owned query job.
    pub(crate) async fn entity_at(
        &self,
        service: &Service,
        path: &str,
        selectors: &text_slice::Request,
        window: (usize, usize),
    ) -> Result<SourceInspection, ErrorKind> {
        self.check(service)?;
        let original = Arc::clone(self.selection.request().snapshot());
        let snapshot = self
            .mount
            .source(&self.selection, service)
            .await?
            .ok_or_else(|| {
                ErrorKind::Entity(graphit_ast::imported_graph::EntitySourceError::Unavailable)
            })?;
        let indexed = read_indexed_source(&snapshot, path, &original)
            .await
            .map_err(ErrorKind::Indexed)?;
        self.check(service)?;
        let IndexedSource::Available(text) =
            indexed.source(&original).map_err(ErrorKind::Indexed)?
        else {
            return Err(ErrorKind::Entity(
                graphit_ast::imported_graph::EntitySourceError::Unavailable,
            ));
        };
        let selection = graphit_ast::entity_source::select_entity_source(
            text, window.0, window.1, selectors, &original,
        )
        .map_err(ErrorKind::Inspection)?;
        self.check(service)?;
        Ok(SourceInspection {
            origin: graphit_ast::source_inspection::SourceOrigin::Indexed,
            selection,
        })
    }
    pub(crate) async fn page(
        &self,
        service: &Service,
        slug: &str,
        limits: KnowledgeIndexReadLimits,
    ) -> Result<KnowledgeSnapshotPage, ErrorKind> {
        self.check(service)?;
        let snapshot = self.mount.wiki(&self.selection, service).await?;
        let page = read_knowledge_snapshot_guarded(
            self.selection.request().snapshot(),
            &snapshot,
            slug,
            limits,
            || self.data_check(service),
        )
        .await
        .map_err(ErrorKind::Knowledge)?;
        self.check(service)?;
        Ok(page)
    }
    pub(crate) async fn head_by_slug(
        &self,
        service: &Service,
        slug: &str,
        limits: graphit_data::knowledge_index::KnowledgeHeadReadLimits,
    ) -> Result<Option<graphit_data::knowledge_index::KnowledgeHead>, ErrorKind> {
        self.check(service)?;
        let snapshot = self.mount.wiki(&self.selection, service).await?;
        let mut failure = None;
        let result =
            graphit_data::knowledge_snapshot::read_knowledge_head_by_slug_snapshot_guarded(
                self.selection.request().snapshot(),
                &snapshot,
                slug,
                limits,
                || match self.check(service) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        failure = Some(error);
                        Err(KnowledgeIndexError::InvalidField("external_guard"))
                    }
                },
            )
            .await;
        if let Some(error) = failure {
            return Err(error);
        }
        let result = result.map_err(ErrorKind::Knowledge)?;
        self.check(service)?;
        Ok(result)
    }

    pub(crate) async fn head_by_source_path(
        &self,
        service: &Service,
        source_path: &str,
        limits: graphit_data::knowledge_index::KnowledgeHeadReadLimits,
    ) -> Result<Option<graphit_data::knowledge_index::KnowledgeHead>, ErrorKind> {
        self.check(service)?;
        let snapshot = self.mount.wiki(&self.selection, service).await?;
        let mut failure = None;
        let result =
            graphit_data::knowledge_snapshot::read_knowledge_head_by_source_path_snapshot_guarded(
                self.selection.request().snapshot(),
                &snapshot,
                source_path,
                limits,
                || match self.check(service) {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        failure = Some(error);
                        Err(KnowledgeIndexError::InvalidField("external_guard"))
                    }
                },
            )
            .await;
        if let Some(error) = failure {
            return Err(error);
        }
        let result = result.map_err(ErrorKind::Knowledge)?;
        self.check(service)?;
        Ok(result)
    }

    pub(crate) async fn heads(
        &self,
        service: &Service,
        limits: KnowledgeHeadReadLimits,
    ) -> Result<KnowledgeHeadRead, ErrorKind> {
        self.check(service)?;
        let snapshot = self.mount.wiki(&self.selection, service).await?;
        let heads = read_knowledge_heads_snapshot_guarded(
            self.selection.request().snapshot(),
            &snapshot,
            limits,
            || self.data_check(service),
        )
        .await
        .map_err(ErrorKind::Knowledge)?;
        self.check(service)?;
        Ok(KnowledgeHeadRead::Published {
            generation: generation(&snapshot, self.selection.request().snapshot()).await?,
            heads,
        })
    }
    fn search_binding(
        &self,
        caller_binding: &str,
        limits: KnowledgeSearchLimits,
        preview: MarkdownPreviewLimits,
    ) -> Result<String, ErrorKind> {
        if caller_binding.len() > limits.max_query_bytes.get() {
            return Err(ErrorKind::Search(
                graphit_data::knowledge_search::KnowledgeSearchError::InvalidQuery("query_bytes"),
            ));
        }
        let source = self.selection.source();
        let binding = serde_json::to_string(&(
            source.producer(),
            source.id().as_str(),
            source.version().as_str(),
            self.selection.record(),
            caller_binding,
        ))
        .map_err(|error| ErrorKind::Operation(std::io::Error::other(error)))?;
        Ok(graphit_knowledge::search::preview_binding(
            &binding, preview,
        ))
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "service, principal, pinned query and rerank context remain explicit"
    )]
    pub(crate) async fn search(
        &self,
        service: &Service,
        query: KnowledgeLexicalQuery<'_>,
        limits: KnowledgeSearchLimits,
        preview: MarkdownPreviewLimits,
        principal: &Principal,
        input: &crate::foreground_knowledge::search::Input,
        rerank: &crate::foreground_knowledge::imported_search::ImportedRerankContext<'_>,
    ) -> Result<crate::foreground_knowledge::search::SearchOutcome, ErrorKind> {
        self.check(service)?;
        let snapshot = self.mount.wiki(&self.selection, service).await?;
        let binding = self.search_binding(query.caller_binding, limits, preview)?;
        let query = KnowledgeLexicalQuery {
            caller_binding: &binding,
            ..query
        };
        let original = self.selection.request().snapshot();
        let page = search_knowledge_snapshot_guarded(
            original,
            &snapshot,
            &generation(&snapshot, self.selection.request().snapshot()).await?,
            query,
            limits,
            || self.data_check(service),
            |body, summary, remaining| {
                graphit_knowledge::search::render_preview(
                    original, body, summary, preview, remaining,
                )
            },
        )
        .await
        .map_err(ErrorKind::Search)?;
        self.check(service)?;
        let outcome = crate::foreground_knowledge::search::SearchOutcome::Lexical(page);
        // Disabled/empty pages must not capture or validate an embedding cursor.
        let Some((generation, slugs)) = outcome.rerank_selection() else {
            return Ok(outcome);
        };
        let Some(config) = rerank
            .configuration(original, input, slugs.len())
            .map_err(|error| ErrorKind::Semantic(Box::new(error)))?
        else {
            return Ok(outcome);
        };
        let guard = || {
            self.data_check(service)
                .map_err(graphit_data::knowledge_embeddings::KnowledgeEmbeddingError::from)
        };
        let capture =
            graphit_data::knowledge_embeddings::capture_knowledge_embedding_snapshots_guarded(
                original,
                snapshot,
                None,
                limits.read,
                guard,
            )
            .await
            .map_err(|error| ErrorKind::Embedding(Box::new(error)))?;
        let selected = capture
            .read_selected_documents_guarded(original, &slugs, guard)
            .await
            .map_err(ErrorKind::Search)?;
        let result = rerank
            .score(
                original, principal, &config, input, generation, &slugs, &selected,
            )
            .await;
        capture
            .recheck_guarded(original, guard)
            .map_err(|error| ErrorKind::Embedding(Box::new(error)))?;
        self.check(service)?;
        let scores = result.map_err(|error| ErrorKind::Semantic(Box::new(error)))?;
        Ok(crate::foreground_knowledge::search::SearchOutcome::Reranked(Box::new(outcome), scores))
    }
}

async fn generation(
    snapshot: &graphit_data::lance_module_store::ModuleSnapshot,
    original: &graphit_core::file_io::SnapshotContext,
) -> Result<KnowledgeGeneration, ErrorKind> {
    let observed = snapshot.native_metadata(original).await?;
    Ok(KnowledgeGeneration {
        corpus_uri: observed.uri().to_owned(),
        version: snapshot.version(),
        physical_branch: None,
        inherited_target: None,
    })
}

#[cfg(test)]
mod tests;
