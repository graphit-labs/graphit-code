//! Entity extents and Source association observed from a confirmed PROJECT graph.
//! The caller retains authorization, graph and Source captures through delivery.
use crate::{
    icebug_query::{QueryCatalog, QueryOptions},
    imported_graph::EntitySourceError,
};
use graphit_core::file_io::SnapshotContext;
use graphit_data::{
    CapturedLocalGraph, GraphAnchorKey, GraphPropertyNode, GraphPropertyValueRef, GraphSchema,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io, sync::Arc};
use tokio::runtime::Handle;

/// Observed metadata, not authorization or a Source capture.
pub struct ProjectEntitySource {
    pub(crate) start: usize,
    pub(crate) end: usize,
    hash: [u8; 32],
}
impl ProjectEntitySource {
    pub(crate) fn matches_text(&self, text: &str) -> bool {
        Sha256::digest(text.as_bytes()).as_slice() == self.hash
    }
}
fn scalar<'a>(cell: &'a Value, kind: &str) -> Result<&'a str, EntitySourceError> {
    let object = cell.as_object().ok_or(EntitySourceError::InvalidExtent)?;
    if object.len() != 2 || object.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(EntitySourceError::InvalidExtent);
    }
    object
        .get("value")
        .and_then(Value::as_str)
        .ok_or(EntitySourceError::InvalidExtent)
}
fn binding(row: &[Value]) -> Result<ProjectEntitySource, EntitySourceError> {
    if row.len() != 3 {
        return Err(EntitySourceError::InvalidExtent);
    }
    let start = scalar(&row[0], "INT64")?
        .parse::<usize>()
        .map_err(|_| EntitySourceError::InvalidExtent)?;
    let end = scalar(&row[1], "INT64")?
        .parse::<usize>()
        .map_err(|_| EntitySourceError::InvalidExtent)?;
    binding_values(start, end, scalar(&row[2], "STRING")?)
}
fn binding_values(
    start: usize,
    end: usize,
    digest: &str,
) -> Result<ProjectEntitySource, EntitySourceError> {
    if start == 0 || end < start {
        return Err(EntitySourceError::InvalidExtent);
    }
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(EntitySourceError::InvalidExtent);
    }
    let mut hash = [0; 32];
    for (i, pair) in digest.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        hash[i] = u8::from_str_radix(
            std::str::from_utf8(pair).map_err(|_| EntitySourceError::InvalidExtent)?,
            16,
        )
        .map_err(|_| EntitySourceError::InvalidExtent)?;
    }
    Ok(ProjectEntitySource { start, end, hash })
}

pub(crate) fn validate_key_request(
    path: &str,
    label: &str,
    batch: usize,
) -> Result<(), EntitySourceError> {
    if path.is_empty()
        || path.contains('\0')
        || label.is_empty()
        || label.contains('\0')
        || batch == 0
    {
        return Err(EntitySourceError::InvalidRequest);
    }
    Ok(())
}
/// Project only the association fields declared by this captured schema.
pub(crate) fn source_projection(
    schema: GraphSchema<'_>,
    label: &str,
    hash: bool,
) -> Result<Vec<&'static str>, EntitySourceError> {
    let table = schema
        .node_tables()
        .find(|table| table.label() == label)
        .ok_or(EntitySourceError::UnknownType)?;
    let fields: BTreeMap<_, _> = table.columns().collect();
    let mut columns = Vec::new();
    for (name, kind) in [
        ("path", "STRING"),
        ("start_line", "INT64"),
        ("end_line", "INT64"),
        ("available", "BOOL"),
        ("extent_status", "STRING"),
    ] {
        if fields.get(name) != Some(&kind) {
            return Err(EntitySourceError::InvalidExtent);
        }
        columns.push(name);
    }
    if hash {
        if fields.get("source_sha256") != Some(&"STRING") {
            return Err(EntitySourceError::InvalidExtent);
        }
        columns.push("source_sha256");
    }
    Ok(columns)
}
fn property<'a>(
    node: &'a GraphPropertyNode,
    name: &str,
) -> Result<GraphPropertyValueRef<'a>, EntitySourceError> {
    node.properties()
        .iter()
        .find(|property| property.name() == name)
        .map(|property| property.value())
        .ok_or(EntitySourceError::InvalidExtent)
}
pub(crate) fn resolved_window(
    node: &GraphPropertyNode,
    path: &str,
) -> Result<(usize, usize), EntitySourceError> {
    match property(node, "path")? {
        GraphPropertyValueRef::String(value) if value == path => (),
        GraphPropertyValueRef::String(_) | GraphPropertyValueRef::Null => {
            return Err(EntitySourceError::Unavailable);
        }
        _ => return Err(EntitySourceError::InvalidExtent),
    }
    match property(node, "available")? {
        GraphPropertyValueRef::Bool(true) => (),
        GraphPropertyValueRef::Bool(false) | GraphPropertyValueRef::Null => {
            return Err(EntitySourceError::Unavailable);
        }
        _ => return Err(EntitySourceError::InvalidExtent),
    }
    match property(node, "extent_status")? {
        GraphPropertyValueRef::String("Exact") => (),
        GraphPropertyValueRef::String(_) | GraphPropertyValueRef::Null => {
            return Err(EntitySourceError::Unavailable);
        }
        _ => return Err(EntitySourceError::InvalidExtent),
    }
    let line = |name| match property(node, name)? {
        GraphPropertyValueRef::Int64(value) => usize::try_from(value)
            .ok()
            .filter(|value| *value > 0)
            .ok_or(EntitySourceError::InvalidExtent),
        _ => Err(EntitySourceError::InvalidExtent),
    };
    let (start, end) = (line("start_line")?, line("end_line")?);
    if end < start {
        return Err(EntitySourceError::InvalidExtent);
    }
    Ok((start, end))
}
/// Resolve one typed PK within the current capture; no name query or physical ID crosses calls.
pub fn resolve_project_entity_source_by_key(
    graph: &Arc<CapturedLocalGraph>,
    original: &Arc<SnapshotContext>,
    path: &str,
    label: &str,
    key: GraphAnchorKey<'_>,
    row_batch_size: usize,
) -> Result<ProjectEntitySource, EntitySourceError> {
    validate_key_request(path, label, row_batch_size)?;
    original.check()?;
    let columns = source_projection(graph.schema()?, label, true)?;
    let resolved = graph
        .resolve_query_node(label, key, row_batch_size)?
        .ok_or(EntitySourceError::Unavailable)?;
    let node = graph.read_query_node(&resolved, &columns, row_batch_size)?;
    original.check()?;
    let (start, end) = resolved_window(&node, path)?;
    let GraphPropertyValueRef::String(digest) = property(&node, "source_sha256")? else {
        return Err(EntitySourceError::InvalidExtent);
    };
    binding_values(start, end, digest)
}
/// Keep the live operation's shard capture through typed lookup and association extraction.
pub fn resolve_live_project_entity_source_by_key(
    graph: &crate::live_graph::LiveGraph,
    original: &Arc<SnapshotContext>,
    path: &str,
    label: &str,
    key: GraphAnchorKey<'_>,
    row_batch_size: usize,
) -> Result<ProjectEntitySource, EntitySourceError> {
    graph.with_graph(original, |reader| {
        resolve_project_entity_source_by_key(reader, original, path, label, key, row_batch_size)
    })?
}

/// Resolve a real exact entity extent using the supplied captured PROJECT graph.
/// Query values remain parameters and only captured schema labels are quoted.
/// Call on the existing owned blocking job; no graph or authorization is opened here.
pub fn resolve_project_entity_source(
    graph: &Arc<CapturedLocalGraph>,
    original: &Arc<SnapshotContext>,
    runtime: &Handle,
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
) -> Result<ProjectEntitySource, EntitySourceError> {
    let schema = schema_fields(graph.schema().map_err(io::Error::other)?);
    let catalog = QueryCatalog::new();
    let result = resolve_named(
        schema,
        original,
        path,
        entity,
        entity_type,
        options,
        true,
        |query, parameters| catalog.execute(graph, original, runtime, query, parameters, options),
        binding,
    );
    graph.schema().map_err(io::Error::other)?;
    result
}

/// Resolve the same entity contract against the transactional native graph.
/// The composing caller retains its PROJECT admission and FILE read fence.
pub fn resolve_live_project_entity_source(
    graph: &crate::live_graph::LiveGraph,
    original: &Arc<SnapshotContext>,
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
) -> Result<ProjectEntitySource, EntitySourceError> {
    let schema: Vec<_> = graph.schema()?.nodes.into_iter().collect();
    let runtime = Handle::try_current().map_err(io::Error::other)?;
    // One capture and one native catalogue serve every label query.
    graph.with_graph(original, |captured| {
        let catalog = QueryCatalog::new();
        resolve_named(
            schema,
            original,
            path,
            entity,
            entity_type,
            options,
            true,
            |query, parameters| {
                catalog.execute(captured, original, &runtime, query, parameters, options)
            },
            binding,
        )
    })?
}

pub(crate) fn schema_fields(schema: GraphSchema<'_>) -> Vec<(String, BTreeMap<String, String>)> {
    schema
        .node_tables()
        .map(|table| {
            (
                table.label().to_owned(),
                table
                    .columns()
                    .map(|(name, kind)| (name.to_owned(), kind.to_owned()))
                    .collect(),
            )
        })
        .collect()
}

pub(crate) fn validate_name_request(
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
) -> Result<(), EntitySourceError> {
    if path.is_empty()
        || path.contains('\0')
        || entity.is_empty()
        || entity.contains('\0')
        || entity_type.is_some_and(|s| s.is_empty() || s.contains('\0'))
        || options.max_rows < 2
    {
        return Err(EntitySourceError::InvalidRequest);
    }
    Ok(())
}

/// Resolve `entity` by name in every compatible label with one query per label.
/// An exact name wins over a case-folded one; more than one match is ambiguous.
/// With `hash`, rows also return the FILE association digest.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_named<T>(
    schema: impl IntoIterator<Item = (String, BTreeMap<String, String>)>,
    original: &SnapshotContext,
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
    hash: bool,
    mut run: impl FnMut(&str, &BTreeMap<String, Value>) -> io::Result<crate::icebug_query::QueryResult>,
    decode: impl Fn(&[Value]) -> Result<T, EntitySourceError>,
) -> Result<T, EntitySourceError> {
    original.check()?;
    validate_name_request(path, entity, entity_type, options)?;
    let required: &[(&str, &str)] = &[
        ("name", "STRING"),
        ("path", "STRING"),
        ("start_line", "INT64"),
        ("end_line", "INT64"),
        ("available", "BOOL"),
        ("extent_status", "STRING"),
        ("source_sha256", "STRING"),
    ];
    let required = if hash { required } else { &required[..6] };
    let mut tables = Vec::new();
    let mut known = false;
    for (label, fields) in schema {
        if entity_type.is_some_and(|kind| kind != label) {
            continue;
        }
        known = true;
        if required
            .iter()
            .all(|(name, kind)| fields.get(*name).map(String::as_str) == Some(*kind))
        {
            tables.push(label);
        } else if entity_type.is_some() {
            return Err(EntitySourceError::InvalidExtent);
        }
    }
    if entity_type.is_some() && !known {
        return Err(EntitySourceError::UnknownType);
    }
    let parameters = BTreeMap::from([
        ("path".into(), Value::String(path.into())),
        ("entity".into(), Value::String(entity.into())),
    ]);
    let (hash_column, columns): (&str, &[&str]) = if hash {
        (
            ", n.source_sha256 AS source_hash",
            &["source_start", "source_end", "source_hash", "exact"],
        )
    } else {
        ("", &["source_start", "source_end", "exact"])
    };
    let (mut exact, mut folded) = (Vec::new(), Vec::new());
    for label in tables {
        original.check()?;
        // Values are parameters; only captured schema identifiers are quoted.
        let label = label.replace('`', "``");
        let query = format!(
            "MATCH (n:`{label}`) WHERE n.path = $path AND lower(n.name) = lower($entity) AND n.available = true AND n.extent_status = 'Exact' RETURN n.start_line AS source_start, n.end_line AS source_end{hash_column}, n.name = $entity AS exact ORDER BY exact DESC LIMIT 2"
        );
        let result = run(&query, &parameters)?;
        if result.columns != columns || result.rows.len() > 2 {
            return Err(EntitySourceError::InvalidExtent);
        }
        for row in result.rows {
            let (last, values) = row.split_last().ok_or(EntitySourceError::InvalidExtent)?;
            let item = decode(values)?;
            match last.get("value") {
                Some(Value::Bool(true)) => exact.push(item),
                Some(Value::Bool(false)) => folded.push(item),
                _ => return Err(EntitySourceError::InvalidExtent),
            }
        }
    }
    original.check()?;
    let mut found = if exact.is_empty() { folded } else { exact };
    match found.len() {
        0 => Err(EntitySourceError::Unavailable),
        1 => Ok(found.remove(0)),
        _ => Err(EntitySourceError::Ambiguous),
    }
}
