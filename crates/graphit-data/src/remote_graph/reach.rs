//! Reach over a remote graph pin: the same answer as the local capture's, with the
//! adjacency of each relationship set read once over object storage and kept with
//! the pin, so later reads of a cached pin only decode the selected nodes.
use super::{Member, RemoteIcebugGraph, Result, uint, wait};
use crate::{
    DataReadError, GraphAnchorKey, GraphReach, GraphReachNode, GraphReachRequest, NodeId, bounded,
    neighborhood::query_decode_limits,
    parquet::{Scalar, Work},
    reach::{Adjacency, assemble},
};
use futures::StreamExt;
use graphit_core::file_io::SnapshotContext;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

/// Rows decoded per batch while reading pointers, targets and node properties.
const BATCH: usize = 4096;
/// CSR members read at once while building an adjacency.
const CONCURRENT_MEMBERS: usize = 16;

impl RemoteIcebugGraph {
    pub async fn reach(
        &self,
        request: GraphReachRequest<'_>,
        original: Arc<SnapshotContext>,
    ) -> Result<GraphReach> {
        original.check()?;
        request.validate()?;
        let anchor = self
            .reach_anchor(request.anchor_label, request.anchor_key, &original)
            .await?;
        let adjacency = self.reach_adjacency(request.kinds(), &original).await?;
        let (found, truncated) = adjacency.walk(
            anchor,
            request.direction,
            request.depth,
            request.limit,
            || original.check().map_err(Into::into),
        )?;
        let mut selected = found.clone();
        selected.push((0, anchor));
        let properties = self
            .reach_properties(&selected, request.properties, &original)
            .await?;
        Ok(assemble(
            anchor,
            &found,
            truncated,
            adjacency.members != 0,
            properties,
        )?)
    }

    /// The node keyed `key` in the label's table, or in whichever table holds it.
    async fn reach_anchor(
        &self,
        label: Option<&str>,
        key: &str,
        original: &Arc<SnapshotContext>,
    ) -> Result<NodeId> {
        let labels = match label {
            Some(label) => vec![label],
            None => self
                .manifest
                .node_tables
                .iter()
                .zip(&self.nodes)
                .filter(|(descriptor, table)| {
                    table.fields.iter().any(|(name, kind)| {
                        *name == descriptor.primary_key && matches!(kind, Scalar::String)
                    })
                })
                .map(|(descriptor, _)| descriptor.label.as_str())
                .collect(),
        };
        let mut found = None;
        for label in labels {
            let node = self
                .resolve_query_node(
                    label,
                    GraphAnchorKey::String(key),
                    BATCH,
                    Arc::clone(original),
                )
                .await?;
            if let Some(node) = node
                && found.replace(node.id()).is_some()
            {
                return Err(DataReadError::DuplicatePrimaryKey.into());
            }
        }
        Ok(found.ok_or(DataReadError::AnchorNotFound)?)
    }

    async fn reach_adjacency(
        &self,
        kinds: Vec<String>,
        original: &Arc<SnapshotContext>,
    ) -> Result<Arc<Adjacency>> {
        if let Some(adjacency) = self.pin.reach_cache.get(&kinds)? {
            return Ok(adjacency);
        }
        let mut reads = futures::stream::iter(
            self.members
                .iter()
                .filter(|member| kinds.contains(&member.relationship))
                .map(|member| self.member_edges(member, original)),
        )
        .buffer_unordered(CONCURRENT_MEMBERS);
        let mut adjacency = Adjacency::new();
        adjacency.members = self
            .members
            .iter()
            .filter(|member| kinds.contains(&member.relationship))
            .count();
        while let Some(edges) = reads.next().await {
            for (from, to) in edges? {
                adjacency.push(from, to);
            }
            original.check()?;
        }
        drop(reads);
        Ok(self.pin.reach_cache.insert(kinds, adjacency)?)
    }

    /// Every edge of one CSR member, validated as the local capture validates it.
    async fn member_edges(
        &self,
        member: &Member,
        original: &Arc<SnapshotContext>,
    ) -> Result<Vec<(NodeId, NodeId)>> {
        let input = self.input_limits();
        let work = Work::new(query_decode_limits(input, BATCH)?);
        let pointers = self
            .read_column(&member.indptr, "ptr", &work, original)
            .await?;
        let targets = self
            .read_column(&member.indices, "target", &work, original)
            .await?;
        if pointers.len() as u64 != member.source_rows + 1
            || targets.len() as u64 != member.indices.rows
            || pointers.first() != Some(&0)
            || pointers.last() != Some(&member.indices.rows)
            || pointers.windows(2).any(|pair| pair[0] > pair[1])
            || targets.iter().any(|target| *target >= member.target_rows)
        {
            return Err(DataReadError::InvalidCsr("row pointer").into());
        }
        let mut edges = Vec::with_capacity(targets.len());
        for (source, range) in pointers.windows(2).enumerate() {
            let from = self.node_id(member.from, member.source_row_base + source as u64);
            for target in &targets[range[0] as usize..range[1] as usize] {
                edges.push((
                    from,
                    self.node_id(member.to, member.target_row_base + target),
                ));
            }
        }
        Ok(edges)
    }

    async fn read_column(
        &self,
        table: &super::Table,
        name: &str,
        work: &Arc<Work>,
        original: &Arc<SnapshotContext>,
    ) -> Result<Vec<u64>> {
        let mut values = Vec::new();
        let mut stream = table.stream(
            &[name],
            None,
            self.policy.0,
            BATCH,
            Arc::clone(work),
            Arc::clone(original),
        )?;
        while let Some(batch) = wait(original, async {
            stream.next().await.transpose().map_err(Into::into)
        })
        .await?
        {
            work.rows(batch.num_rows())?;
            for row in 0..batch.num_rows() {
                values.push(uint(&batch, name, row)?);
            }
            original.check()?;
        }
        Ok(values)
    }

    /// The selected nodes' label, distance and requested properties, per node.
    async fn reach_properties(
        &self,
        nodes: &[(u8, NodeId)],
        names: &[&str],
        original: &Arc<SnapshotContext>,
    ) -> Result<HashMap<NodeId, GraphReachNode>> {
        let input = self.input_limits();
        let work = Work::new(query_decode_limits(input, BATCH)?);
        let mut tables = BTreeMap::<u32, Vec<(u64, u8)>>::new();
        for (distance, node) in nodes {
            tables
                .entry(node.table)
                .or_default()
                .push((node.row, *distance));
        }
        let mut result = HashMap::new();
        for (table, mut rows) in tables {
            rows.sort_unstable();
            rows.dedup_by_key(|(row, _)| *row);
            let index = table as usize;
            let descriptor = &self.manifest.node_tables[index];
            let nodes = &self.nodes[index];
            let columns = names
                .iter()
                .copied()
                .chain([descriptor.primary_key.as_str()])
                .filter(|name| nodes.fields.iter().any(|(field, _)| field == name))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            bounded(columns.len(), input.max_columns, "columns")?;
            let selected = rows.iter().map(|(row, _)| *row).collect::<Vec<_>>();
            let mut stream = nodes.stream(
                &columns,
                Some(nodes.select_rows(&selected)?),
                self.policy.0,
                BATCH,
                Arc::clone(&work),
                Arc::clone(original),
            )?;
            let mut next = 0;
            while let Some(batch) = wait(original, async {
                stream.next().await.transpose().map_err(Into::into)
            })
            .await?
            {
                work.rows(batch.num_rows())?;
                for offset in 0..batch.num_rows() {
                    let (row, distance) = *rows
                        .get(next)
                        .ok_or(DataReadError::InvalidParquet("selected node count"))?;
                    result.insert(
                        self.node_id(index, row),
                        GraphReachNode {
                            label: descriptor.label.clone(),
                            distance,
                            properties: super::neighborhood::query_properties(
                                &batch,
                                &columns,
                                offset,
                                input.max_chunk_bytes,
                            )?,
                        },
                    );
                    next += 1;
                }
                original.check()?;
            }
            if next != rows.len() {
                return Err(DataReadError::InvalidParquet("selected node count").into());
            }
        }
        Ok(result)
    }
}
