//! Web imports use installation AST authority, independently of PROJECT grants.
use super::*;
use graphit_ast::imported_graph::{installed_ast_contexts, open_imported_graph};
use graphit_ast::imported_source::{ImportedSourceInput, inspect_imported_source};
use graphit_auth::Principal;

/// An installed context, or with `published` a release read straight from its provider.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    id: String,
    version: String,
    #[serde(default)]
    published: Option<crate::remote_native_mount::published::Published>,
}
impl Source {
    fn check(&self, state: &Shared) -> Result<(), ReadFailure> {
        match &self.published {
            Some(published) if !published.is_valid(state.policy.content.max_scalar_bytes) => {
                Err(ReadFailure::BadInput)
            }
            _ => Ok(()),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    source: Source,
    query: Option<QueryData>,
    neighborhood: Option<NeighborhoodData>,
    #[serde(default)]
    reach: Option<ReachData>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRequest {
    source: Source,
    input: crate::ast_source::SourceParameters,
}
enum JobOutput {
    Graph(Vec<u8>),
    Extent((usize, usize)),
}

impl GraphServer {
    pub(super) async fn read_imported_broker<'a>(
        &'a self,
        body: Bytes,
        operation: BrowserOperation,
        read: &'a Principal,
        sources: &'a crate::source_server::SourceServer,
        original: &'a RequestContext<'a>,
    ) -> Result<Vec<u8>, ReadFailure> {
        let state = &self.0;
        original
            .snapshot()
            .check()
            .map_err(|_| ReadFailure::Context)?;
        if state.stop.is_cancelled() {
            return Err(ReadFailure::Context);
        }
        read.authorize_imported(graphit_core::module_settings::Module::Ast)
            .map_err(|e| ReadFailure::Imported(ImportedGraphError::Authentication(e)))?;
        if matches!(operation, BrowserOperation::Imports) {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Empty {}
            serde_json::from_slice::<Empty>(&body).map_err(|_| ReadFailure::BadInput)?;
            let imports = installed_ast_contexts(
                &state.policy.registry,
                read.installation(),
                original.snapshot(),
            )?;
            if imports.len() > state.policy.content.max_collection_entries {
                return Err(ReadFailure::BadInput);
            }
            let bytes = encode(
                &serde_json::json!({"imports":imports}),
                state.policy.content.max_output_bytes,
            )?;
            original
                .snapshot()
                .check()
                .map_err(|_| ReadFailure::Context)?;
            if state.stop.is_cancelled() {
                return Err(ReadFailure::Context);
            }
            return Ok(bytes);
        }
        if matches!(operation, BrowserOperation::ImportedSearch) {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct SearchRequest {
                source: Source,
                search: super::search::Input,
            }
            let input: SearchRequest =
                serde_json::from_slice(&body).map_err(|_| ReadFailure::BadInput)?;
            input.search.validate(&state.policy)?;
            input.source.check(state)?;
            let projection = state.policy.registry.limits().projection();
            let id =
                ArtifactId::new(&input.source.id, projection).map_err(|_| ReadFailure::BadInput)?;
            let version = ConcreteVersion::new(&input.source.version, projection)
                .map_err(|_| ReadFailure::BadInput)?;
            if let Some(result) = super::remote::search_admitted(
                state,
                sources,
                read,
                original,
                &id,
                &version,
                input.source.published.as_ref(),
                &input.search,
            )
            .await?
            {
                return encode(&result, state.policy.content.max_output_bytes);
            }
            let graph = open_imported_graph(
                read,
                ImportedGraphInput {
                    registry: &state.policy.registry,
                    id: &id,
                    version: &version,
                    file_policy: &state.policy.file,
                    read_limits: state.policy.read,
                    graph_policy: state.policy.native_install.graph,
                    request: original,
                },
            )?;
            let result =
                super::search::imported(sources, &graph, read, original, input.search).await?;
            graph.check_access()?;
            original.check().map_err(|_| ReadFailure::Context)?;
            if state.stop.is_cancelled() {
                return Err(ReadFailure::Context);
            }
            return encode(&result, state.policy.content.max_output_bytes);
        }
        let (selection, query, traversal, source) = match operation {
            BrowserOperation::Imported(op) => {
                let input: Request =
                    serde_json::from_slice(&body).map_err(|_| ReadFailure::BadInput)?;
                if !matches!(
                    (&op, &input.query, &input.neighborhood, &input.reach),
                    (Operation::Query, Some(_), None, None)
                        | (Operation::Neighborhood, None, Some(_), None)
                        | (Operation::Reach, None, None, Some(_))
                        | (Operation::Schema | Operation::Sample, None, None, None)
                ) {
                    return Err(ReadFailure::BadInput);
                }
                let traversal = input
                    .neighborhood
                    .map(|input| Traversal::Neighborhood(Box::new(input)))
                    .or(input.reach.map(Traversal::Reach));
                (input.source, input.query, traversal, None)
            }
            BrowserOperation::ImportedSource => {
                let input: SourceRequest =
                    serde_json::from_slice(&body).map_err(|_| ReadFailure::BadInput)?;
                input.input.validate().map_err(|_| ReadFailure::BadInput)?;
                (input.source, None, None, Some(input.input))
            }
            _ => return Err(ReadFailure::BadInput),
        };
        selection.check(state)?;
        let projection = state.policy.registry.limits().projection();
        let id = ArtifactId::new(&selection.id, projection).map_err(|_| ReadFailure::BadInput)?;
        let version = ConcreteVersion::new(&selection.version, projection)
            .map_err(|_| ReadFailure::BadInput)?;
        if let Some(bytes) = super::remote::read_admitted(
            state,
            read,
            original,
            &id,
            &version,
            selection.published.as_ref(),
            operation,
            query.clone(),
            traversal.clone(),
            source.as_ref(),
        )
        .await?
        {
            return Ok(bytes);
        }
        let needs_graph = source.as_ref().is_none_or(|source| source.has_entity());
        let graph = if needs_graph {
            Some(open_imported_graph(
                read,
                ImportedGraphInput {
                    registry: &state.policy.registry,
                    id: &id,
                    version: &version,
                    file_policy: &state.policy.file,
                    read_limits: state.policy.read,
                    graph_policy: state.policy.native_install.graph,
                    request: original,
                },
            )?)
        } else {
            None
        };
        let output = if let Some(graph) = &graph {
            let reader = Arc::clone(graph.reader()?);
            let scope = imported_scope(state, &id, &version)?;
            let snapshot = Arc::clone(original.snapshot());
            let owner = Arc::clone(state);
            let entity = source
                .as_ref()
                .filter(|source| source.has_entity())
                .cloned();
            let (send, receive) = oneshot::channel();
            let deadline = snapshot
                .required_deadline()
                .map_err(|_| ReadFailure::Context)?;
            {
                let mut jobs = tokio::select! {
                    jobs = state.jobs.lock() => jobs,
                    () = state.stop.cancelled() => return Err(ReadFailure::Context),
                    () = tokio::time::sleep_until(deadline.into()) => return Err(ReadFailure::Context),
                };
                while jobs.try_join_next().is_some() {}
                jobs.spawn_blocking(move || {
                    let result = if let Some(entity) = entity {
                        let runtime = tokio::runtime::Handle::current();
                        entity
                            .resolve_imported_window(
                                &reader,
                                &snapshot,
                                &runtime,
                                owner.policy.graph_query,
                            )
                            .map(JobOutput::Extent)
                            .map_err(ReadFailure::Entity)
                    } else if let BrowserOperation::Imported(op) = operation {
                        render_operation(
                            &owner,
                            &GraphView::WebInstalled(reader, snapshot),
                            &scope,
                            op,
                            query,
                            traversal,
                            owner.policy.native_install.graph,
                        )
                        .map(JobOutput::Graph)
                    } else {
                        Err(ReadFailure::BadInput)
                    };
                    let _ = send.send(result);
                });
            }
            let result = tokio::select! {
                result = receive => result.map_err(|_| ReadFailure::Context)??,
                () = state.stop.cancelled() => return Err(ReadFailure::Context),
                () = tokio::time::sleep_until(deadline.into()) => return Err(ReadFailure::Context),
            };
            graph.check_access()?;
            Some(result)
        } else {
            None
        };
        let bytes = if let Some(source) = source {
            let extent = match output {
                Some(JobOutput::Extent(extent)) => Some(extent),
                None => None,
                Some(JobOutput::Graph(_)) => return Err(ReadFailure::BadInput),
            };
            let selection = source.selection();
            let result = inspect_imported_source(
                read,
                ImportedSourceInput {
                    registry: &state.policy.registry,
                    id: &id,
                    version: &version,
                    fallback: None,
                    requested_relative: std::path::Path::new(&source.path),
                    selection: &selection,
                    file_policy: &state.policy.file,
                    read_limits: state.policy.read,
                    path_limits: state.policy.path,
                    request: original,
                },
                extent,
            )
            .await
            .map_err(ReadFailure::ImportedSource)?;
            if let Some(graph) = &graph {
                graph.check_access()?;
            }
            encode(&result, state.policy.content.max_output_bytes)?
        } else if let Some(JobOutput::Graph(bytes)) = output {
            bytes
        } else {
            return Err(ReadFailure::BadInput);
        };
        original
            .snapshot()
            .check()
            .map_err(|_| ReadFailure::Context)?;
        if state.stop.is_cancelled() {
            return Err(ReadFailure::Context);
        }
        Ok(bytes)
    }
}

impl GraphServer {
    /// The MCP caller (local or runtime credential) behind `headers`.
    pub(crate) fn mcp_caller(&self, headers: &HeaderMap) -> Result<Principal, ReadFailure> {
        let (raw, local) = credential(headers).map_err(|_| ReadFailure::Context)?;
        let issuer = self.0.auth.issuer();
        if local {
            issuer.authenticate_local(&raw)
        } else {
            issuer.authenticate_runtime(&raw)
        }
        .map_err(|error| ReadFailure::Imported(ImportedGraphError::Authentication(error)))
    }
    /// A catalogue AST read of a published release that is not installed: the same imported
    /// read the web UI makes (`/api/ast/imported/*` with `published`), for an MCP caller.
    pub(crate) async fn read_published(
        &self,
        headers: &HeaderMap,
        operation: BrowserOperation,
        body: serde_json::Value,
        sources: &crate::source_server::SourceServer,
        cancel: &Cancellation,
    ) -> Result<Vec<u8>, ReadFailure> {
        let caller = self.mcp_caller(headers)?;
        let deadline = Instant::now()
            .checked_add(self.0.policy.timeout)
            .ok_or(ReadFailure::Context)?;
        let original = RequestContext::new(self.0.policy.content, cancel, deadline)
            .map_err(|_| ReadFailure::Context)?;
        let body = serde_json::to_vec(&body).map_err(|_| ReadFailure::BadInput)?;
        self.read_imported_broker(body.into(), operation, &caller, sources, &original)
            .await
    }
}

#[cfg(test)]
mod published_tests {
    use super::*;

    #[test]
    fn imported_reads_accept_an_optional_published_location_only() {
        let producer = "01M8PTMSYF584ED3CWA6HPRMBD";
        let installed: SourceRequest = serde_json::from_value(serde_json::json!({
            "source": {"id": "payments-code", "version": "2026.11.1"},
            "input": {"path": "api/checkout.go"}
        }))
        .unwrap();
        assert!(installed.source.published.is_none());
        let published: Request = serde_json::from_value(serde_json::json!({
            "source": {"id": "payments-code", "version": "2026.11.1",
                "published": {"provider": "company", "producer": producer}},
            "query": null, "neighborhood": null
        }))
        .unwrap();
        let location = published.source.published.unwrap();
        assert_eq!(location.provider, "company");
        assert_eq!(location.producer.to_string(), producer);
        for source in [
            serde_json::json!({"id": "x", "version": "1", "provider": "company"}),
            serde_json::json!({"id": "x", "version": "1", "published": {"provider": "company"}}),
            serde_json::json!({"id": "x", "version": "1",
                "published": {"provider": "company", "producer": producer, "prefix": "other"}}),
        ] {
            assert!(
                serde_json::from_value::<SourceRequest>(
                    serde_json::json!({"source": source, "input": {"path": "a.go"}})
                )
                .is_err()
            );
        }
    }
}
