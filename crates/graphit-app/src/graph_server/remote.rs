//! Native installed graph entry over explicit authenticated remote storage.
use super::*;
use crate::{
    remote_native_mount::{Selection as RemoteSelection, published::Published},
    source_server::remote_native,
};
use graphit_auth::{Principal, Service, ServicePurpose};

fn hub_service(
    state: &Shared,
    principal: &Principal,
    selection: &RemoteSelection<'_>,
) -> Result<Service, ReadFailure> {
    state
        .auth
        .issuer()
        .provider_service(
            principal,
            ServicePurpose::HubRead,
            selection.record().provider_name(),
        )
        .map_err(|error| ReadFailure::Remote(Box::new(error.into())))
}

/// The installed context, or the published release read straight from its provider. A
/// published selection never falls back to an installed or local context.
async fn select<'a>(
    state: &'a Shared,
    principal: &'a Principal,
    original: &'a RequestContext<'a>,
    id: &ArtifactId,
    version: &ConcreteVersion,
    published: Option<&Published>,
) -> Result<Option<RemoteSelection<'a>>, ReadFailure> {
    let remote = |error| ReadFailure::Remote(Box::new(error));
    let Some(published) = published else {
        return RemoteSelection::capture(
            principal,
            graphit_hub::ArtifactType::Ast,
            original,
            &state.policy.registry,
            id,
            version,
        )
        .map_err(remote);
    };
    let service = state
        .auth
        .issuer()
        .provider_service(principal, ServicePurpose::HubRead, &published.provider)
        .map_err(|error| remote(error.into()))?;
    RemoteSelection::resolve_published(
        principal,
        graphit_hub::ArtifactType::Ast,
        original,
        &state.policy.registry,
        published,
        id,
        version,
        &service,
        &state.native_http,
        state.native_allow_loopback_http,
        crate::native_publication::metadata_limits(
            state.policy.content,
            state.policy.registry.limits().projection(),
        ),
    )
    .await
    .map(Some)
    .map_err(remote)
}

pub(super) async fn search_admitted(
    state: &Shared,
    source: &crate::source_server::SourceServer,
    principal: &Principal,
    original: &RequestContext<'_>,
    id: &ArtifactId,
    version: &ConcreteVersion,
    published: Option<&Published>,
    input: &super::search::Input,
) -> Result<Option<serde_json::Value>, ReadFailure> {
    input.validate(&state.policy)?;
    let Some(selection) = select(state, principal, original, id, version, published).await? else {
        return Ok(None);
    };
    let service = hub_service(state, principal, &selection)?;
    let metadata = crate::native_publication::metadata_limits(
        state.policy.content,
        state.policy.registry.limits().projection(),
    );
    let opened = remote_native::open(
        selection,
        &service,
        &state.native_http,
        state.native_allow_loopback_http,
        metadata,
    )
    .await
    .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    let Some(lexical) = opened
        .mount
        .entity_search(&opened.selection, &service)
        .await
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?
    else {
        return Ok(Some(
            serde_json::json!({"status":"index_absent","results":[]}),
        ));
    };
    let pin = graphit_ast::entity_search::EntitySearch::from_corpus(
        lexical,
        Arc::clone(original.snapshot()),
    )
    .map_err(ReadFailure::Query)?;
    let value = super::search::copied(
        source.ast_search_context().map_err(ReadFailure::Query)?,
        &pin,
        super::search::Authority::Imported(principal),
        original,
        input.clone(),
    )
    .await?;
    opened
        .check(&service)
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    Ok(Some(value))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn read_admitted<'a>(
    state: &Arc<Shared>,
    principal: &'a Principal,
    original: &'a RequestContext<'a>,
    id: &ArtifactId,
    version: &ConcreteVersion,
    published: Option<&Published>,
    operation: BrowserOperation,
    query: Option<QueryData>,
    neighborhood: Option<NeighborhoodData>,
    source: Option<&crate::ast_source::SourceParameters>,
) -> Result<Option<Vec<u8>>, ReadFailure> {
    let Some(selection) = select(state, principal, original, id, version, published).await? else {
        return Ok(None);
    };
    let service = hub_service(state, principal, &selection)?;
    let limits = crate::native_publication::metadata_limits(
        state.policy.content,
        state.policy.registry.limits().projection(),
    );
    let opened = remote_native::open(
        selection,
        &service,
        &state.native_http,
        state.native_allow_loopback_http,
        limits,
    )
    .await
    .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    let bytes = if let Some(source) = source {
        let selectors = source.selection();
        let inspected = if source.has_entity() {
            let graph = opened
                .mount
                .graph(
                    &opened.selection,
                    &service,
                    state.policy.native_install.graph,
                )
                .await
                .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
            let input = source.clone();
            let original = Arc::clone(original.snapshot());
            let options = state.policy.graph_query;
            let runtime = tokio::runtime::Handle::current();
            let (send, receive) = oneshot::channel();
            {
                let mut jobs = state.jobs.lock().await;
                while jobs.try_join_next().is_some() {}
                jobs.spawn_blocking(move || {
                    let window = input.resolve_remote_window(&graph, &original, &runtime, options);
                    let _ = send.send(window);
                });
            }
            let window = receive
                .await
                .map_err(|_| ReadFailure::Context)?
                .map_err(ReadFailure::Entity)?;
            opened
                .entity_at(&service, &source.path, &selectors, window)
                .await
        } else {
            opened
                .source(&service, &source.path, &selectors)
                .await
                .and_then(|source| {
                    source.ok_or(crate::remote_native_mount::ErrorKind::Entity(
                        graphit_ast::imported_graph::EntitySourceError::Unavailable,
                    ))
                })
        }
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
        encode(&inspected, state.policy.content.max_output_bytes)?
    } else {
        let BrowserOperation::Imported(operation) = operation else {
            return Err(ReadFailure::BadInput);
        };
        let graph = opened
            .mount
            .graph(
                &opened.selection,
                &service,
                state.policy.native_install.graph,
            )
            .await
            .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
        let owner = Arc::clone(state);
        let scope = imported_scope(state, id, version)?;
        let original = Arc::clone(original.snapshot());
        let (send, receive) = oneshot::channel();
        {
            let mut jobs = state.jobs.lock().await;
            while jobs.try_join_next().is_some() {}
            jobs.spawn_blocking(move || {
                #[cfg(test)]
                {
                    let gate = owner.gate.lock().unwrap().take();
                    if let Some((started, release)) = gate {
                        started.send(original.cancellation().clone()).unwrap();
                        release.recv().unwrap();
                    }
                }
                let bytes = render_operation(
                    &owner,
                    &GraphView::Remote(graph, original),
                    &scope,
                    operation,
                    query,
                    neighborhood,
                    owner.policy.native_install.graph,
                );
                let _ = send.send(bytes);
            });
        }
        // The existing job set retains ownership if this subscriber disappears.
        // The shared Original interrupts native query/range work and shutdown joins it.
        receive.await.map_err(|_| ReadFailure::Context)??
    };
    opened
        .check(&service)
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    if state.stop.is_cancelled() {
        return Err(ReadFailure::Context);
    }
    Ok(Some(bytes))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read_with_auth(
    state: &Shared,
    credential: &str,
    local: bool,
    id: &ArtifactId,
    version: &ConcreteVersion,
    operation: Operation,
    query: Option<QueryData>,
    neighborhood: Option<NeighborhoodData>,
    request: &RequestContext<'_>,
) -> Result<Option<Vec<u8>>, ReadFailure> {
    let issuer = state.auth.issuer();
    let caller = if local {
        issuer.authenticate_local(credential)
    } else {
        issuer.authenticate_runtime(credential)
    }
    .map_err(|error| {
        ReadFailure::Remote(Box::new(crate::remote_native_mount::ErrorKind::Auth(error)))
    })?;
    let principal = &caller;
    let Some(selection) = RemoteSelection::capture(
        principal,
        graphit_hub::ArtifactType::Ast,
        request,
        &state.policy.registry,
        id,
        version,
    )
    .map_err(|error| ReadFailure::Remote(Box::new(error)))?
    else {
        return Ok(None);
    };
    let service = hub_service(state, principal, &selection)?;
    let runtime = tokio::runtime::Handle::current();
    let limits = crate::native_publication::metadata_limits(
        state.policy.content,
        state.policy.registry.limits().projection(),
    );
    let opened = runtime
        .block_on(remote_native::open(
            selection,
            &service,
            &state.native_http,
            state.native_allow_loopback_http,
            limits,
        ))
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    let graph = runtime
        .block_on(opened.mount.graph(
            &opened.selection,
            &service,
            state.policy.native_install.graph,
        ))
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    let bytes = render_operation(
        state,
        &GraphView::Remote(graph, Arc::clone(request.snapshot())),
        &imported_scope(state, id, version)?,
        operation,
        query,
        neighborhood,
        state.policy.native_install.graph,
    )?;
    opened
        .check(&service)
        .map_err(|error| ReadFailure::Remote(Box::new(error)))?;
    Ok(Some(bytes))
}
