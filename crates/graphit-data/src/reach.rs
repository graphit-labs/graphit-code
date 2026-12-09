//! What reaches a node, or what it reaches, within a few hops of chosen relationships
//! (callers, callees and the impact of a change), answered from memory.
//!
//! A capture is immutable, so its adjacency for a set of relationships is built once,
//! on first use, and shared by every later read of the capture.
//! Only the selected nodes' properties are decoded per request.
use super::*;
use crate::neighborhood::query_decode_limits;
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::Mutex,
};

/// Rows decoded per batch while building the in-memory structures.
const BUILD_BATCH: usize = 4096;

pub struct GraphReachRequest<'a> {
    /// The anchor's label when known; without it the key is looked up in every table.
    pub anchor_label: Option<&'a str>,
    pub anchor_key: &'a str,
    /// Relationship kinds to follow, for example `CALLS` and `REFERENCES`.
    pub relationships: &'a [&'a str],
    /// Incoming: what reaches the anchor. Outgoing: what the anchor reaches.
    pub direction: GraphDirection,
    /// Hops to follow, at least 1.
    pub depth: u8,
    /// Nodes to return, nearest first.
    pub limit: usize,
    /// Properties to return for each node, when its table has them.
    pub properties: &'a [&'a str],
}
pub struct GraphReachNode {
    pub label: String,
    /// Hops from the anchor; the anchor itself is 0.
    pub distance: u8,
    pub properties: Vec<GraphProperty>,
}
pub struct GraphReach {
    pub anchor: GraphReachNode,
    /// Nearest first, then by table and row.
    pub nodes: Vec<GraphReachNode>,
    /// More nodes were reachable than `limit`.
    pub truncated: bool,
    /// The graph has at least one of the requested relationships; without any, no
    /// node can be reached whatever the anchor.
    pub related: bool,
}

/// Directed edges of some relationship kinds between node ordinals.
pub(crate) struct Adjacency {
    forward: HashMap<NodeId, Vec<NodeId>>,
    backward: HashMap<NodeId, Vec<NodeId>>,
    /// CSR members of the requested kinds the graph has.
    pub(crate) members: usize,
}
#[derive(Default)]
pub(crate) struct ReachCache {
    adjacency: Mutex<HashMap<Vec<String>, Arc<Adjacency>>>,
}

impl GraphReachRequest<'_> {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.depth == 0 || self.limit == 0 || self.relationships.is_empty() {
            return Err(DataReadError::InvalidNeighborhoodRequest);
        }
        Ok(())
    }
    /// The requested kinds, sorted and unique: the adjacency cache key.
    pub(crate) fn kinds(&self) -> Vec<String> {
        let mut kinds = self
            .relationships
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect::<Vec<_>>();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }
}
impl Adjacency {
    pub(crate) fn new() -> Self {
        Self {
            forward: HashMap::new(),
            backward: HashMap::new(),
            members: 0,
        }
    }
    pub(crate) fn push(&mut self, from: NodeId, to: NodeId) {
        self.forward.entry(from).or_default().push(to);
        self.backward.entry(to).or_default().push(from);
    }
    /// Nodes within `depth` hops, each once at its shortest distance, nearest first
    /// and then by table and row, cut to `limit`; true when more were reachable.
    pub(crate) fn walk(
        &self,
        anchor: NodeId,
        direction: GraphDirection,
        depth: u8,
        limit: usize,
        check: impl Fn() -> Result<()>,
    ) -> Result<(Vec<(u8, NodeId)>, bool)> {
        let edges = match direction {
            GraphDirection::Incoming => &self.backward,
            GraphDirection::Outgoing => &self.forward,
        };
        let mut distance = HashMap::from([(anchor, 0u8)]);
        let mut queue = VecDeque::from([anchor]);
        let mut found = Vec::new();
        while let Some(node) = queue.pop_front() {
            let hops = distance[&node];
            if hops == depth {
                continue;
            }
            for next in edges.get(&node).into_iter().flatten() {
                if distance.contains_key(next) {
                    continue;
                }
                distance.insert(*next, hops + 1);
                found.push((hops + 1, *next));
                queue.push_back(*next);
            }
            check()?;
        }
        found.sort_unstable();
        let truncated = found.len() > limit;
        found.truncate(limit);
        Ok((found, truncated))
    }
}
impl ReachCache {
    pub(crate) fn get(&self, kinds: &[String]) -> Result<Option<Arc<Adjacency>>> {
        Ok(self
            .adjacency
            .lock()
            .map_err(|_| DataReadError::InvalidCsr("reach cache"))?
            .get(kinds)
            .cloned())
    }
    pub(crate) fn insert(
        &self,
        kinds: Vec<String>,
        adjacency: Adjacency,
    ) -> Result<Arc<Adjacency>> {
        let mut cache = self
            .adjacency
            .lock()
            .map_err(|_| DataReadError::InvalidCsr("reach cache"))?;
        Ok(Arc::clone(
            cache.entry(kinds).or_insert_with(|| Arc::new(adjacency)),
        ))
    }
}
/// The reached nodes in order, each taken from the decoded properties.
pub(crate) fn assemble(
    anchor: NodeId,
    found: &[(u8, NodeId)],
    truncated: bool,
    related: bool,
    mut properties: HashMap<NodeId, GraphReachNode>,
) -> Result<GraphReach> {
    let anchor = properties
        .remove(&anchor)
        .ok_or(DataReadError::AnchorNotFound)?;
    let nodes = found
        .iter()
        .map(|(_, node)| {
            properties
                .remove(node)
                .ok_or(DataReadError::InvalidCsr("reached node"))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(GraphReach {
        anchor,
        nodes,
        truncated,
        related,
    })
}

impl CapturedLocalGraph {
    pub fn reach(&self, request: GraphReachRequest<'_>) -> Result<GraphReach> {
        self.context.check()?;
        request.validate()?;
        let anchor = self.reach_anchor(request.anchor_label, request.anchor_key)?;
        let adjacency = self.adjacency(request.kinds())?;
        let (found, truncated) = adjacency.walk(
            anchor,
            request.direction,
            request.depth,
            request.limit,
            || self.context.check().map_err(Into::into),
        )?;
        let mut selected = found.clone();
        selected.push((0, anchor));
        let properties = self.node_properties(&selected, request.properties)?;
        assemble(
            anchor,
            &found,
            truncated,
            adjacency.members != 0,
            properties,
        )
    }

    /// The node whose primary key is `key`: in the label's table when one is given,
    /// otherwise in whichever table holds it. Each table's column statistics skip the
    /// row groups that cannot hold the key, so no index is built first.
    fn reach_anchor(&self, label: Option<&str>, key: &str) -> Result<NodeId> {
        let input = self.input_limits();
        bounded(key.len(), input.max_chunk_bytes, "anchor key")?;
        let tables = match label {
            Some(label) => vec![
                self.manifest
                    .node_tables
                    .iter()
                    .position(|table| table.label == label)
                    .ok_or(DataReadError::UnknownNodeLabel)?,
            ],
            None => (0..self.nodes.len())
                .filter(|index| {
                    let pk = &self.manifest.node_tables[*index].primary_key;
                    self.nodes[*index]
                        .fields
                        .iter()
                        .any(|(name, kind)| name == pk && matches!(kind, Scalar::String))
                })
                .collect(),
        };
        let mut found = None;
        for index in tables {
            let node = self.decode_with(|decode| {
                self.resolve_node_inner(
                    index,
                    GraphAnchorKey::String(key),
                    input.max_chunk_bytes,
                    decode,
                )
            });
            match node {
                Ok(node) if found.replace(node).is_some() => {
                    return Err(DataReadError::DuplicatePrimaryKey);
                }
                Ok(_) | Err(DataReadError::AnchorNotFound) => {}
                Err(error) => return Err(error),
            }
        }
        found.ok_or(DataReadError::AnchorNotFound)
    }

    /// Run one bounded decode with its own work counter.
    fn decode_with<T>(&self, read: impl FnOnce(&DecodeRequest<'_>) -> Result<T>) -> Result<T> {
        let input = self.input_limits();
        let limits = query_decode_limits(input, BUILD_BATCH)?;
        let work = Work::new(limits);
        read(&DecodeRequest {
            context: &self.context,
            limits: self.policy.0,
            decode: limits,
            work: &work,
        })
    }

    fn adjacency(&self, kinds: Vec<String>) -> Result<Arc<Adjacency>> {
        if let Some(adjacency) = self.reach_cache.get(&kinds)? {
            return Ok(adjacency);
        }
        let mut adjacency = Adjacency::new();
        for member in &self.members {
            if !kinds.contains(&member.kind) {
                continue;
            }
            adjacency.members += 1;
            self.context.check()?;
            let key = self.carry.as_ref().map(|_| member.csr_key()).transpose()?;
            let kept = match (&self.carry, &key) {
                (Some(carry), Some(key)) => carry.csr(key)?,
                _ => None,
            };
            let csr = match kept {
                Some(csr) => csr,
                None => {
                    let csr = self.read_csr(member)?;
                    match (&self.carry, key) {
                        (Some(carry), Some(key)) => carry.keep_csr(key, csr)?,
                        _ => Arc::new(csr),
                    }
                }
            };
            for (source, range) in csr.pointers.windows(2).enumerate() {
                let from = NodeId {
                    table: member.from as u32,
                    row: member.source_row_base + source as u64,
                };
                for target in &csr.targets[range[0] as usize..range[1] as usize] {
                    let to = NodeId {
                        table: member.to as u32,
                        row: member.target_row_base + target,
                    };
                    adjacency.push(from, to);
                }
            }
        }
        self.reach_cache.insert(kinds, adjacency)
    }

    /// One member's CSR, decoded and validated in its own coordinates.
    fn read_csr(&self, member: &MemberTable) -> Result<crate::carry::Csr> {
        let rows =
            usize::try_from(member.rows).map_err(|_| DataReadError::LimitExceeded("edge rows"))?;
        let sources = usize::try_from(member.source_rows)
            .map_err(|_| DataReadError::LimitExceeded("source rows"))?;
        let mut pointers = vec![u64::MAX; sources + 1];
        let mut targets = vec![u64::MAX; rows];
        {
            self.decode_with(|decode| {
                member.indptr.scan(decode, &["ptr"], |row, record| {
                    *pointers
                        .get_mut(row as usize)
                        .ok_or(DataReadError::InvalidCsr("pointer count"))? =
                        uint(field(record, "ptr")?)?;
                    Ok(())
                })?;
                member.indices.scan(decode, &["target"], |row, record| {
                    let target = uint(field(record, "target")?)?;
                    if target >= member.target_rows {
                        return Err(DataReadError::InvalidCsr("target shard bounds"));
                    }
                    *targets
                        .get_mut(row as usize)
                        .ok_or(DataReadError::InvalidCsr("edge count"))? = target;
                    Ok(())
                })
            })?;
            if pointers.first() != Some(&0)
                || pointers.last() != Some(&member.rows)
                || pointers.windows(2).any(|pair| pair[0] > pair[1])
                || targets.contains(&u64::MAX)
            {
                return Err(DataReadError::InvalidCsr("row pointer"));
            }
        }
        Ok(crate::carry::Csr { pointers, targets })
    }

    /// The selected nodes' label, distance and requested properties, per node.
    fn node_properties(
        &self,
        nodes: &[(u8, NodeId)],
        names: &[&str],
    ) -> Result<HashMap<NodeId, GraphReachNode>> {
        let input = self.input_limits();
        let mut tables = BTreeMap::<u32, Vec<(u64, u8)>>::new();
        for (distance, node) in nodes {
            tables
                .entry(node.table)
                .or_default()
                .push((node.row, *distance));
        }
        let mut result = HashMap::new();
        for (table, mut rows) in tables {
            self.context.check()?;
            rows.sort_unstable();
            rows.dedup_by_key(|(row, _)| *row);
            let index = table as usize;
            let schema = &self.manifest.node_tables[index];
            let columns = names
                .iter()
                .copied()
                .chain([schema.primary_key.as_str()])
                .filter(|name| {
                    self.nodes[index]
                        .fields
                        .iter()
                        .any(|(field, _)| field == name)
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            let distances = rows.iter().copied().collect::<HashMap<_, _>>();
            let selected = rows.iter().map(|(row, _)| *row).collect::<Vec<_>>();
            self.decode_with(|decode| {
                self.nodes[index].scan_selected(decode, &columns, &selected, |row, record| {
                    let properties = crate::neighborhood::row_properties(
                        record,
                        &columns,
                        input.max_chunk_bytes,
                    )?;
                    result.insert(
                        NodeId { table, row },
                        GraphReachNode {
                            label: schema.label.clone(),
                            distance: distances[&row],
                            properties,
                        },
                    );
                    Ok(())
                })
            })?;
        }
        Ok(result)
    }
}
