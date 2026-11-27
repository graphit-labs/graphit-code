//! Graph output from the same retained FILE models used by NativeNN.
use super::*;
use graphit_ast::semantic_graph::{AstGraphNode, AstGraphValue, AstSemanticGraphBatch};

mod scip_index;
use graphit_data::graph_writer::{GraphEdge, GraphNode, GraphValue, IcebugWriter};
pub(super) use scip_index::ScipIndex;

type OracleRows = graphit_ast::semantic_graph::oracle::AstOracleGraphRows;

/// Publish syntax from the current FILE without waiting for a compiler index.
/// Only a FILE awaiting a compiler stages its parser rows for later enrichment.
#[allow(clippy::too_many_arguments)]
pub(super) fn append(
    writer: &IcebugWriter,
    batch: AstSemanticGraphBatch,
    rows: Option<OracleRows>,
    stage: bool,
    index: &ScipIndex,
    text: &str,
    live: &mut super::progressive::FilePublication,
    original: &Arc<SnapshotContext>,
) -> io::Result<()> {
    if stage {
        index.stage(writer, &batch, rows.as_ref(), original)?;
    }
    // Only this parser profile owns its deferred Oracle outcomes.
    let oracle_outcomes = rows
        .as_ref()
        .into_iter()
        .flat_map(|rows| rows.references())
        .map(|reference| {
            let outcome = reference.outcome();
            (
                Some(outcome.relation_index()),
                outcome.source_index(),
                outcome.capture_index(),
            )
        })
        .collect::<BTreeSet<_>>();
    push_oracle(oracle_file(&batch, rows.as_ref()), rows, live);
    let (consumed, document) = index.syntax(batch.into_parts(), text, original)?;
    live.scip_document = Some(document);
    live.identity_changes.extend(consumed.identity_changes);
    live.definitions.extend(consumed.definitions);
    live.references
        .extend(consumed.references.into_iter().filter(|reference| {
            !oracle_outcomes.contains(&(
                reference.relation_index,
                reference.source_index,
                reference.capture_index,
            ))
        }));
    push_parts(consumed.parts, text, live, original)
}

/// Materialize the original parser rows once, after compiler observations are ready.
/// The SQLite staging retains their original node order and Source association.
#[allow(clippy::too_many_arguments)]
pub(super) fn materialize(
    writer: &IcebugWriter,
    batch: AstSemanticGraphBatch,
    rows: Option<OracleRows>,
    index: &ScipIndex,
    text: &str,
    nn_source: Option<(
        graphit_ast::native_nn::NativeNnSource<'_>,
        graphit_ast::symbols::IdentityLimits,
    )>,
    live: &mut super::progressive::FilePublication,
    original: &Arc<SnapshotContext>,
) -> io::Result<()> {
    let oracle_file = oracle_file(&batch, rows.as_ref());
    let parts = index.consume(
        writer,
        batch.into_parts(),
        text,
        nn_source,
        rows.as_ref(),
        live,
        original,
    )?;
    push_oracle(oracle_file, rows, live);
    push_parts(parts, text, live, original)
}

/// The FILE observation that Oracle references resolve against, when any exist.
fn oracle_file(batch: &AstSemanticGraphBatch, rows: Option<&OracleRows>) -> Option<AstGraphNode> {
    rows.filter(|rows| !rows.references().is_empty())
        .map(|_| batch.file_observation().clone())
}

fn push_oracle(
    file: Option<AstGraphNode>,
    rows: Option<OracleRows>,
    live: &mut super::progressive::FilePublication,
) {
    if file.is_some() {
        live.oracle_file = file;
    }
    if let Some(rows) =
        rows.filter(|rows| !rows.references().is_empty() || !rows.endpoints().is_empty())
    {
        live.oracle.push(rows);
    }
}

fn push_parts(
    parts: graphit_ast::semantic_graph::AstGraphParts,
    text: &str,
    live: &mut super::progressive::FilePublication,
    original: &Arc<SnapshotContext>,
) -> io::Result<()> {
    if parts.association.path() != live.path
        || parts.association.source_sha256() != &live.source_sha256
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    live.search.push(graphit_ast::entity_search::encode_file(
        &parts, text, original,
    )?);
    live.nodes.extend(parts.nodes.into_iter().map(node));
    live.edges.extend(parts.edges.into_iter().map(|edge| {
        let (kind, source_key, target_key, uid) = edge.into_parts();
        GraphEdge {
            kind,
            source_key,
            target_key,
            uid,
        }
    }));
    live.nodes.push(node(parts.file_observation));
    Ok(())
}

pub(super) fn node(node: AstGraphNode) -> GraphNode {
    let (label, key, properties) = node.into_parts();
    GraphNode {
        label,
        key,
        properties: properties
            .into_iter()
            .map(|(name, value)| {
                let value = match value {
                    AstGraphValue::String(value) => GraphValue::String(value),
                    AstGraphValue::Int64(value) => GraphValue::Int64(value),
                    AstGraphValue::Bool(value) => GraphValue::Bool(value),
                };
                (name, value)
            })
            .collect(),
    }
}
