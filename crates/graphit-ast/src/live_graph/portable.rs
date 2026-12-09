//! FILE catalogue and rebuildable disk indexes. Only Parquet and its manifest persist.
use super::*;
use graphit_data::graph_writer::{
    FileNodeShard, visit_fact_rows, visit_node_shard, write_csr_shard, write_empty_node_shard,
    write_fact_rows, write_file_nodes,
};
use rusqlite::{Connection, params};
use std::io::Write;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct NodePart {
    pub shard: FileNodeShard,
    pub row_base: u64,
    #[serde(default)]
    pub row_offset: u64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct FileRecord {
    pub observation: LiveFileObservation,
    pub facts: String,
    #[serde(default)]
    pub facts_row: u64,
    pub nodes: Vec<NodePart>,
    pub relationships: Vec<Value>,
    pub pending_compiler: bool,
    pub scip_document: bool,
}
/// The writer's FILE catalogue. Readers never need it, so the manifest keeps only its
/// header; the FILE records live in bucket files beside the shards, and a publication
/// rewrites only the buckets whose records changed.
#[derive(Clone, Debug)]
pub(super) struct Catalog {
    pub namespace: [u8; 32],
    pub schema: LiveGraphSchema,
    pub next_rows: BTreeMap<String, u64>,
    pub files: BTreeMap<String, FileRecord>,
    pub externals: BTreeMap<String, String>,
    /// The published bucket files of `files`, by bucket name.
    pub buckets: BTreeMap<String, CatalogBucket>,
    /// SHA-256 of the manifest bytes this catalogue was read from or published as: the
    /// stamp that ties the persisted lookup index to one graph revision.
    pub manifest_sha256: [u8; 32],
}
/// One immutable file of FILE records, all of whose paths hash to `bucket`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CatalogBucket {
    pub bucket: String,
    pub file: String,
    pub files: u64,
    /// Lowercase hex SHA-256 of the bucket file's bytes.
    pub sha256: String,
}
/// The manifest's `live` object.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CatalogHeader {
    pub namespace: [u8; 32],
    pub schema: LiveGraphSchema,
    pub next_rows: BTreeMap<String, u64>,
    pub externals: BTreeMap<String, String>,
    pub buckets: Vec<CatalogBucket>,
}
/// The bucket of a FILE path: the first byte of its SHA-256, so buckets stay balanced
/// and one FILE's change rewrites about 1/256 of the catalogue.
fn bucket_of(path: &str) -> String {
    format!("{:02x}", Sha256::digest(path.as_bytes())[0])
}
impl Catalog {
    pub fn new(namespace: [u8; 32]) -> Self {
        Self {
            namespace,
            schema: LiveGraphSchema::default(),
            next_rows: BTreeMap::new(),
            files: BTreeMap::new(),
            externals: BTreeMap::new(),
            buckets: BTreeMap::new(),
            manifest_sha256: [0; 32],
        }
    }
    /// Read the catalogue a manifest header names, verifying every bucket's digest,
    /// count and membership.
    pub fn load(
        root: &Path,
        header: CatalogHeader,
        manifest_sha256: [u8; 32],
        original: &Arc<SnapshotContext>,
    ) -> io::Result<Self> {
        let mut catalog = Self {
            namespace: header.namespace,
            schema: header.schema,
            next_rows: header.next_rows,
            files: BTreeMap::new(),
            externals: header.externals,
            buckets: BTreeMap::new(),
            manifest_sha256,
        };
        for bucket in header.buckets {
            original.check()?;
            let bytes = std::fs::read(owned_path(root, &bucket.file)?)?;
            if hex::encode(Sha256::digest(&bytes)) != bucket.sha256 {
                return Err(invalid("FILE catalogue bucket digest mismatch"));
            }
            let records: BTreeMap<String, FileRecord> =
                serde_json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?;
            if records.len() as u64 != bucket.files || records.is_empty() {
                return Err(invalid("FILE catalogue bucket count mismatch"));
            }
            for (path, record) in records {
                if bucket_of(&path) != bucket.bucket {
                    return Err(invalid("FILE catalogue bucket membership mismatch"));
                }
                catalog.files.insert(path, record);
            }
            if catalog
                .buckets
                .insert(bucket.bucket.clone(), bucket)
                .is_some()
            {
                return Err(invalid("duplicate FILE catalogue bucket"));
            }
        }
        Ok(catalog)
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct FileFacts {
    pub parser_edges: Vec<GraphEdge>,
    pub edges: Vec<GraphEdge>,
    pub scip_edges: BTreeMap<String, Vec<GraphEdge>>,
    pub oracle_edges: BTreeMap<String, Vec<GraphEdge>>,
    pub definitions: Vec<crate::semantic_graph::scip_document::AstScipDocumentDefinition>,
    pub references: Vec<crate::semantic_graph::scip_document::AstScipDocumentReference>,
    pub oracle: Vec<crate::semantic_graph::oracle::AstOracleGraphRows>,
    pub oracle_file: Option<crate::semantic_graph::AstGraphNode>,
    pub pending_compiler: Option<String>,
    pub scip_document: Option<String>,
}
pub(super) struct State {
    pub catalog: Catalog,
    pub index: Option<Index>,
}
impl State {
    pub fn ensure_index(&mut self, root: &Path, original: &Arc<SnapshotContext>) -> io::Result<()> {
        if self.index.is_none() {
            self.index = Some(Index::open(root, &self.catalog, original)?);
        }
        Ok(())
    }
    /// After a publication that leaves every FILE's nodes and facts as they were
    /// (shard maintenance, SCIP externals), move the persisted index's stamp from the
    /// `previous` manifest to the current one, so the next open reuses it. On any
    /// failure the stamp stays behind and the next open rebuilds instead.
    pub fn restamp(&mut self, root: &Path, previous: [u8; 32]) {
        let next = self.catalog.manifest_sha256;
        let advanced = match self.index.as_mut() {
            Some(index) => index.restamp(&previous, &next),
            None => match Connection::open_with_flags(
                Index::path(root),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
            ) {
                Ok(database) => Index::restamp_database(&database, &previous, &next),
                Err(_) => Ok(()),
            },
        };
        if advanced.is_err() {
            // The in-memory index is still current; only its stamp on disk is stale.
            tracing::debug!("live graph lookup index stamp not advanced");
        }
    }
    pub fn index(&self) -> io::Result<&Index> {
        self.index
            .as_ref()
            .ok_or_else(|| invalid("FILE lookup index is not initialized"))
    }
    pub fn index_mut(&mut self) -> io::Result<&mut Index> {
        self.index
            .as_mut()
            .ok_or_else(|| invalid("FILE lookup index is not initialized"))
    }
}
/// The writer's lookup index (entity addresses, SCIP and oracle definitions and
/// references, edge targets by FILE). It is persisted at `writer/locators.sqlite`,
/// outside `shards/`, stamped with the SHA-256 of the manifest it describes: an open
/// whose manifest matches the stamp reuses it, and anything else rebuilds it.
pub(super) struct Index {
    pub database: Connection,
}
/// The persisted index's layout; a different value is rebuilt.
const INDEX_FORMAT: i32 = 1;
fn sql(error: rusqlite::Error) -> io::Error {
    io::Error::other(error)
}
/// The catalogue's own invariants, checked on every open whether the index is reused
/// or rebuilt: each FILE owns its path, and its node rows are allocated and disjoint.
fn validate_ranges(catalog: &Catalog, original: &SnapshotContext) -> io::Result<()> {
    let mut ranges = BTreeMap::<&str, Vec<(u64, u64)>>::new();
    for (path, file) in &catalog.files {
        original.check()?;
        if path.is_empty() || path.contains('\0') || file.observation.path != *path {
            return Err(invalid("invalid FILE catalogue ownership"));
        }
        for part in &file.nodes {
            let end = part
                .row_base
                .checked_add(part.shard.rows)
                .ok_or_else(|| invalid("FILE range overflow"))?;
            if end
                > catalog
                    .next_rows
                    .get(&part.shard.label)
                    .copied()
                    .unwrap_or(0)
            {
                return Err(invalid("FILE range exceeds allocated rows"));
            }
            ranges
                .entry(part.shard.label.as_str())
                .or_default()
                .push((part.row_base, end));
        }
    }
    for ranges in ranges.values_mut() {
        ranges.sort();
        for pair in ranges.windows(2) {
            if pair[0].1 > pair[1].0 {
                return Err(invalid("overlapping FILE node ranges"));
            }
        }
    }
    Ok(())
}
impl Index {
    pub(super) fn path(root: &Path) -> PathBuf {
        root.join("writer").join("locators.sqlite")
    }
    /// Reuse the persisted index when it describes this catalogue's manifest, or build it.
    pub fn open(
        root: &Path,
        catalog: &Catalog,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<Self> {
        original.check()?;
        let path = Self::path(root);
        if let Ok(database) =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        {
            let stamp = database
                .busy_timeout(std::time::Duration::from_secs(5))
                .and_then(|()| database.pragma_query_value(None, "user_version", |row| row.get(0)))
                .and_then(|format: i32| {
                    if format != INDEX_FORMAT {
                        return Ok(None);
                    }
                    database
                        .query_row("SELECT stamp FROM meta", [], |row| row.get::<_, Vec<u8>>(0))
                        .map(Some)
                });
            if matches!(stamp, Ok(Some(stamp)) if stamp[..] == catalog.manifest_sha256[..]) {
                validate_ranges(catalog, original)?;
                let mut index = Self { database };
                index.set_context(original)?;
                return Ok(index);
            }
        }
        Self::rebuild(root, catalog, original)
    }
    fn rebuild(
        root: &Path,
        catalog: &Catalog,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<Self> {
        #[cfg(test)]
        INDEX_REBUILDS.with(|count| count.set(count.get() + 1));
        let path = Self::path(root);
        std::fs::create_dir_all(path.parent().ok_or_else(|| invalid("index directory"))?)?;
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut file = path.clone().into_os_string();
            file.push(suffix);
            match std::fs::remove_file(&file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        let mut database = Connection::open(&path).map_err(sql)?;
        database
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(sql)?;
        database.execute_batch("PRAGMA temp_store=FILE;
            CREATE TABLE meta(stamp BLOB NOT NULL);
            CREATE TABLE entities(key TEXT PRIMARY KEY,label TEXT NOT NULL,path TEXT NOT NULL,row_base INTEGER NOT NULL,local_row INTEGER NOT NULL,shard_rows INTEGER NOT NULL);
            CREATE INDEX entity_owner ON entities(path);
            CREATE TABLE scip_def(symbol TEXT NOT NULL,path TEXT NOT NULL,entity TEXT NOT NULL,payload TEXT NOT NULL,digest BLOB NOT NULL,UNIQUE(symbol,path,entity,digest));
            CREATE INDEX scip_definition_symbol ON scip_def(symbol);
            CREATE TABLE scip_ref(symbol TEXT NOT NULL,path TEXT NOT NULL,UNIQUE(symbol,path));
            CREATE INDEX scip_reference_symbol ON scip_ref(symbol);
            CREATE TABLE oracle_def(lookup TEXT NOT NULL,path TEXT NOT NULL,entity TEXT NOT NULL,payload TEXT NOT NULL,digest BLOB NOT NULL,UNIQUE(lookup,path,entity,digest));
            CREATE INDEX oracle_definition_lookup ON oracle_def(lookup);
            CREATE TABLE oracle_ref(lookup TEXT NOT NULL,path TEXT NOT NULL,UNIQUE(lookup,path));
            CREATE INDEX oracle_reference_lookup ON oracle_ref(lookup);
            CREATE TABLE edge_ref(key TEXT NOT NULL,path TEXT NOT NULL);
            CREATE INDEX edge_reference_key ON edge_ref(key);").map_err(sql)?;
        let cancellation = Arc::clone(original);
        database
            .progress_handler(1024, Some(move || cancellation.check().is_err()))
            .map_err(sql)?;
        let result = Self { database };
        result.database.execute_batch("BEGIN").map_err(sql)?;
        validate_ranges(catalog, original)?;
        let mut bundles = BTreeMap::<&str, Vec<(&String, &FileRecord)>>::new();
        for (path, file) in &catalog.files {
            original.check()?;
            bundles
                .entry(file.facts.as_str())
                .or_default()
                .push((path, file));
        }
        // FILEs consolidated together share their Parquet files: read each physical file
        // once per bundle, not once per FILE, so a rebuild is linear in the graph's size.
        for members in bundles.into_values() {
            original.check()?;
            let mut shards = BTreeMap::<&str, Vec<GraphNode>>::new();
            let mut facts_rows = BTreeMap::<u64, FileFacts>::new();
            let wanted = members
                .iter()
                .map(|(_, file)| file.facts_row)
                .collect::<BTreeSet<_>>();
            let mut row = 0u64;
            visit_fact_rows(
                &owned_path(root, &members[0].1.facts)?,
                ..,
                original,
                |payload| {
                    if wanted.contains(&row) {
                        facts_rows.insert(row, decoded(payload)?);
                    }
                    row = row
                        .checked_add(1)
                        .ok_or_else(|| invalid("FILE fact row overflow"))?;
                    Ok(())
                },
            )?;
            for (path, file) in members {
                original.check()?;
                let mut nodes = Vec::new();
                for part in &file.nodes {
                    if !shards.contains_key(part.shard.file.as_str()) {
                        let mut rows = Vec::new();
                        visit_node_shard(
                            &owned_path(root, &part.shard.file)?,
                            &part.shard.label,
                            ..,
                            original,
                            |node| {
                                rows.push(node);
                                Ok(())
                            },
                        )?;
                        shards.insert(part.shard.file.as_str(), rows);
                    }
                    let start = usize::try_from(part.row_offset)
                        .map_err(|_| invalid("FILE physical range overflow"))?;
                    let slice = usize::try_from(part.shard.rows)
                        .ok()
                        .and_then(|rows| start.checked_add(rows))
                        .and_then(|end| shards[part.shard.file.as_str()].get(start..end))
                        .ok_or_else(|| invalid("FILE node rows differ from manifest"))?;
                    for (row, node) in slice.iter().enumerate() {
                        result.insert_node(
                            path,
                            node,
                            part.row_base,
                            row as u64,
                            part.shard.rows,
                        )?;
                        nodes.push(node.clone());
                    }
                }
                let facts = facts_rows
                    .get(&file.facts_row)
                    .cloned()
                    .ok_or_else(|| invalid("missing FILE fact row"))?;
                if file.pending_compiler != facts.pending_compiler.is_some()
                    || file.scip_document != facts.scip_document.is_some()
                {
                    return Err(invalid("FILE payload membership differs from catalogue"));
                }
                let mut actual_schema = LiveGraphSchema::default();
                validate_nodes(&mut actual_schema, &nodes)?;
                for (label, columns) in actual_schema.nodes {
                    for (name, kind) in columns {
                        if catalog
                            .schema
                            .nodes
                            .get(&label)
                            .and_then(|columns| columns.get(&name))
                            != Some(&kind)
                        {
                            return Err(invalid("FILE schema differs from catalogue"));
                        }
                    }
                }
                scip::validate(
                    &LiveFileInput {
                        path,
                        source_sha256: file.observation.source_sha256,
                        raw_version: file.observation.raw_version,
                        nodes: &nodes,
                        edges: &facts.parser_edges,
                        definitions: &facts.definitions,
                        references: &facts.references,
                        scip_document: None,
                        oracle: &facts.oracle,
                        oracle_file: facts.oracle_file.as_ref(),
                        pending_compiler: facts.pending_compiler.as_deref(),
                        scip_compiler: file.observation.scip_compiler.as_deref(),
                    },
                    original,
                )?;
                result.index_facts(path, &facts)?;
            }
        }
        // The stamp and format land with the rows: an interrupted rebuild leaves no stamp.
        result
            .database
            .execute(
                "INSERT INTO meta VALUES (?1)",
                [&catalog.manifest_sha256[..]],
            )
            .map_err(sql)?;
        result
            .database
            .pragma_update(None, "user_version", INDEX_FORMAT)
            .map_err(sql)?;
        result.database.execute_batch("COMMIT").map_err(sql)?;
        Ok(result)
    }
    fn restamp(&mut self, previous: &[u8; 32], next: &[u8; 32]) -> io::Result<()> {
        self.database
            .progress_handler(0, None::<fn() -> bool>)
            .map_err(sql)?;
        Self::restamp_database(&self.database, previous, next)
    }
    fn restamp_database(
        database: &Connection,
        previous: &[u8; 32],
        next: &[u8; 32],
    ) -> io::Result<()> {
        database
            .execute(
                "UPDATE meta SET stamp=?2 WHERE stamp=?1",
                [&previous[..], &next[..]],
            )
            .map(|_| ())
            .map_err(sql)
    }
    fn insert_node(
        &self,
        path: &str,
        node: &GraphNode,
        base: u64,
        row: u64,
        rows: u64,
    ) -> io::Result<()> {
        self.database
            .execute(
                "INSERT INTO entities VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    node.key,
                    node.label,
                    path,
                    i64::try_from(base).map_err(|_| invalid("node row base overflow"))?,
                    i64::try_from(row).map_err(|_| invalid("node row offset overflow"))?,
                    i64::try_from(rows).map_err(|_| invalid("node row count overflow"))?
                ],
            )
            .map_err(sql)?;
        Ok(())
    }
    pub fn index_facts(&self, path: &str, facts: &FileFacts) -> io::Result<()> {
        // Duplicates are dropped by the payload's digest, so the unique index holds 32
        // bytes per definition instead of a second copy of every payload.
        let digest = |payload: &str| Sha256::digest(payload.as_bytes()).to_vec();
        for definition in &facts.definitions {
            let payload = encoded(definition)?;
            self.database
                .execute(
                    "INSERT OR IGNORE INTO scip_def VALUES (?1,?2,?3,?4,?5)",
                    params![
                        scip::symbol_key(path, &definition.symbol)?,
                        path,
                        definition.entity_key,
                        payload,
                        digest(&payload)
                    ],
                )
                .map_err(sql)?;
        }
        for reference in &facts.references {
            if reference.kind.is_some() && reference.source_key.is_some() {
                self.database
                    .execute(
                        "INSERT OR IGNORE INTO scip_ref VALUES (?1,?2)",
                        params![scip::symbol_key(path, &reference.symbol)?, path],
                    )
                    .map_err(sql)?;
            }
        }
        for rows in &facts.oracle {
            for endpoint in rows.endpoints() {
                let payload = encoded(endpoint)?;
                self.database
                    .execute(
                        "INSERT OR IGNORE INTO oracle_def VALUES (?1,?2,?3,?4,?5)",
                        params![
                            endpoint.lookup_key(),
                            path,
                            endpoint.key(),
                            payload,
                            digest(&payload)
                        ],
                    )
                    .map_err(sql)?;
            }
            for reference in rows.references() {
                if let Some(key) = reference.lookup_key() {
                    self.database
                        .execute(
                            "INSERT OR IGNORE INTO oracle_ref VALUES (?1,?2)",
                            params![key, path],
                        )
                        .map_err(sql)?;
                }
            }
        }
        for edge in &facts.edges {
            for key in [&edge.source_key, &edge.target_key] {
                self.database
                    .execute("INSERT INTO edge_ref VALUES (?1,?2)", params![key, path])
                    .map_err(sql)?;
            }
        }
        Ok(())
    }
    pub(super) fn set_context(&mut self, original: &Arc<SnapshotContext>) -> io::Result<()> {
        let cancellation = Arc::clone(original);
        self.database
            .progress_handler(1024, Some(move || cancellation.check().is_err()))
            .map_err(sql)
    }
    fn remove_file(&self, path: &str) -> io::Result<()> {
        for table in [
            "entities",
            "scip_def",
            "scip_ref",
            "oracle_def",
            "oracle_ref",
            "edge_ref",
        ] {
            self.database
                .execute(&format!("DELETE FROM {table} WHERE path=?1"), [path])
                .map_err(sql)?;
        }
        Ok(())
    }
    fn replace_edges(&self, path: &str, edges: &[GraphEdge]) -> io::Result<()> {
        self.database
            .execute("DELETE FROM edge_ref WHERE path=?1", [path])
            .map_err(sql)?;
        for edge in edges {
            for key in [&edge.source_key, &edge.target_key] {
                self.database
                    .execute("INSERT INTO edge_ref VALUES (?1,?2)", params![key, path])
                    .map_err(sql)?;
            }
        }
        Ok(())
    }
    pub fn candidates<T: serde::de::DeserializeOwned>(
        &self,
        table: &str,
        column: &str,
        key: &str,
    ) -> io::Result<Vec<T>> {
        let query = format!(
            "SELECT d.payload FROM {table} d JOIN entities e ON e.key=d.entity WHERE d.{column}=?1 ORDER BY d.entity"
        );
        let mut statement = self.database.prepare(&query).map_err(sql)?;
        let rows = statement
            .query_map([key], |row| row.get::<_, String>(0))
            .map_err(sql)?;
        rows.map(|row| decoded(&row.map_err(sql)?)).collect()
    }
    fn affected(
        &self,
        table: &str,
        column: &str,
        keys: &BTreeSet<String>,
    ) -> io::Result<BTreeSet<String>> {
        let mut paths = BTreeSet::new();
        let mut statement = self
            .database
            .prepare(&format!(
                "SELECT DISTINCT path FROM {table} WHERE {column}=?1"
            ))
            .map_err(sql)?;
        for key in keys {
            for row in statement
                .query_map([key], |row| row.get::<_, String>(0))
                .map_err(sql)?
            {
                paths.insert(row.map_err(sql)?);
            }
        }
        Ok(paths)
    }
    pub fn address(&self, key: &str) -> io::Result<Option<(String, u64, u64, u64)>> {
        use rusqlite::OptionalExtension;
        let address = self
            .database
            .query_row(
                "SELECT label,row_base,local_row,shard_rows FROM entities WHERE key=?1",
                [key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(sql)?;
        address
            .map(|(label, base, row, rows)| {
                Ok((
                    label,
                    u64::try_from(base).map_err(|_| invalid("negative node row base"))?,
                    u64::try_from(row).map_err(|_| invalid("negative node row offset"))?,
                    u64::try_from(rows).map_err(|_| invalid("negative node row count"))?,
                ))
            })
            .transpose()
    }
}
pub(super) fn read_facts(
    root: &Path,
    file: &str,
    row: u64,
    original: &SnapshotContext,
) -> io::Result<FileFacts> {
    let mut result = None;
    visit_fact_rows(
        &owned_path(root, file)?,
        row..row
            .checked_add(1)
            .ok_or_else(|| invalid("FILE fact range overflow"))?,
        original,
        |payload| {
            if result.is_some() {
                return Err(invalid("duplicate FILE fact row"));
            }
            result = Some(decoded(payload)?);
            Ok(())
        },
    )?;
    result.ok_or_else(|| invalid("missing FILE fact row"))
}
pub(super) fn read_nodes(
    root: &Path,
    file: &FileRecord,
    original: &SnapshotContext,
) -> io::Result<Vec<GraphNode>> {
    let mut result = Vec::new();
    for part in &file.nodes {
        visit_node_shard(
            &owned_path(root, &part.shard.file)?,
            &part.shard.label,
            part.row_offset
                ..part
                    .row_offset
                    .checked_add(part.shard.rows)
                    .ok_or_else(|| invalid("FILE physical range overflow"))?,
            original,
            |node| {
                result.push(node);
                Ok(())
            },
        )?;
    }
    Ok(result)
}
fn changed_keys(nodes: &[GraphNode]) -> BTreeSet<String> {
    nodes.iter().map(|node| node.key.clone()).collect()
}
fn symbols(facts: &FileFacts, path: &str) -> io::Result<BTreeSet<String>> {
    facts
        .definitions
        .iter()
        .map(|definition| scip::symbol_key(path, &definition.symbol))
        .chain(
            facts
                .references
                .iter()
                .map(|reference| scip::symbol_key(path, &reference.symbol)),
        )
        .collect()
}
fn lookups(facts: &FileFacts) -> BTreeSet<String> {
    facts
        .oracle
        .iter()
        .flat_map(|rows| {
            rows.endpoints()
                .iter()
                .map(|endpoint| endpoint.lookup_key().to_owned())
                .chain(
                    rows.references()
                        .iter()
                        .filter_map(|reference| reference.lookup_key().map(str::to_owned)),
                )
        })
        .collect()
}
fn validate_nodes(schema: &mut LiveGraphSchema, nodes: &[GraphNode]) -> io::Result<()> {
    let mut seen = BTreeSet::new();
    for node in nodes {
        ident(&node.label)?;
        if node.key.is_empty() || node.key.contains('\0') || !seen.insert(&node.key) {
            return Err(invalid("invalid or duplicate FILE entity key"));
        }
        let columns = schema.nodes.entry(node.label.clone()).or_default();
        for (name, value) in &node.properties {
            ident(name)?;
            if name == "entity_key" {
                return Err(invalid("graph primary key is supplied separately"));
            }
            let kind = match value {
                GraphValue::String(_) => "STRING",
                GraphValue::Int64(_) => "INT64",
                GraphValue::Bool(_) => "BOOL",
            };
            if columns
                .insert(name.clone(), kind.into())
                .is_some_and(|previous| previous != kind)
            {
                return Err(invalid("inconsistent graph column type"));
            }
        }
    }
    Ok(())
}
fn allocate(
    index: &Index,
    catalog: &mut Catalog,
    path: &str,
    nodes: &[GraphNode],
) -> io::Result<()> {
    index
        .database
        .execute("DELETE FROM entities WHERE path=?1", [path])
        .map_err(sql)?;
    let mut counts = BTreeMap::<String, u64>::new();
    for node in nodes {
        *counts.entry(node.label.clone()).or_default() += 1;
    }
    let mut bases = BTreeMap::new();
    for (label, count) in &counts {
        let base = catalog.next_rows.entry(label.clone()).or_default();
        bases.insert(label.clone(), *base);
        *base = base
            .checked_add(*count)
            .filter(|end| *end <= i64::MAX as u64)
            .ok_or_else(|| invalid("graph row allocation overflow"))?;
    }
    let mut rows = BTreeMap::<String, u64>::new();
    for node in nodes {
        let row = rows.entry(node.label.clone()).or_default();
        index.insert_node(path, node, bases[&node.label], *row, counts[&node.label])?;
        *row += 1;
    }
    Ok(())
}
pub(super) fn stage_directory(root: &Path) -> io::Result<(PathBuf, String)> {
    let shards = root.join("shards");
    std::fs::create_dir_all(&shards)?;
    let temporary = tempfile::Builder::new()
        .prefix("file-")
        .tempdir_in(&shards)?;
    let name = temporary
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("invalid shard directory"))?
        .to_owned();
    let bucket = format!("{:02x}", Sha256::digest(name.as_bytes())[0]);
    let parent = shards.join(&bucket);
    std::fs::create_dir_all(&parent)?;
    let directory = parent.join(&name);
    std::fs::rename(temporary.path(), &directory)?;
    let relative = format!("shards/{bucket}/{name}");
    Ok((directory, relative))
}
fn stage_nodes(
    root: &Path,
    index: &Index,
    nodes: &[GraphNode],
    original: &Arc<SnapshotContext>,
) -> io::Result<Vec<NodePart>> {
    if nodes.is_empty() {
        original.check()?;
        return Ok(Vec::new());
    }
    let (directory, relative) = stage_directory(root)?;
    let mut parts = Vec::new();
    for mut shard in write_file_nodes(&directory, nodes, original)? {
        let key = nodes
            .iter()
            .find(|node| node.label == shard.label)
            .ok_or_else(|| invalid("missing allocated node shard"))?
            .key
            .as_str();
        let (_, row_base, _, rows) = index
            .address(key)?
            .ok_or_else(|| invalid("allocated node disappeared"))?;
        if rows != shard.rows {
            return Err(invalid("allocated FILE row count differs"));
        }
        shard.file = format!("{relative}/{}", shard.file);
        parts.push(NodePart {
            shard,
            row_base,
            row_offset: 0,
        });
    }
    Ok(parts)
}
fn stage_facts(
    root: &Path,
    facts: &FileFacts,
    original: &Arc<SnapshotContext>,
) -> io::Result<String> {
    let (directory, relative) = stage_directory(root)?;
    write_fact_rows(&directory.join("facts.parquet"), [encoded(facts)], original)?;
    Ok(format!("{relative}/facts.parquet"))
}
fn stage_relationships(
    root: &Path,
    index: &Index,
    catalog: &mut Catalog,
    edges: &[GraphEdge],
    original: &Arc<SnapshotContext>,
) -> io::Result<Vec<Value>> {
    let mut groups =
        BTreeMap::<(String, String, u64, u64, String, u64, u64), Vec<(u64, u64, String)>>::new();
    let mut uids = BTreeSet::new();
    for edge in edges {
        original.check()?;
        ident(&edge.kind)?;
        if edge.uid.is_empty() || edge.uid.contains('\0') || !uids.insert(&edge.uid) {
            return Err(invalid("invalid or duplicate FILE edge identity"));
        }
        let (
            Some((from, source_base, source, source_rows)),
            Some((to, target_base, target, target_rows)),
        ) = (
            index.address(&edge.source_key)?,
            index.address(&edge.target_key)?,
        )
        else {
            continue;
        };
        groups
            .entry((
                edge.kind.clone(),
                from,
                source_base,
                source_rows,
                to,
                target_base,
                target_rows,
            ))
            .or_default()
            .push((source, target, edge.uid.clone()));
    }
    let mut result = Vec::new();
    for ((kind, from, source_row_base, source_rows, to, target_row_base, target_rows), rows) in
        groups
    {
        let (directory, relative) = stage_directory(root)?;
        let edge_count = rows.len();
        write_csr_shard(
            &directory,
            source_rows,
            target_rows,
            rows.into_iter().map(Ok),
            original,
        )?;
        catalog
            .schema
            .relationships
            .entry(kind.clone())
            .or_default()
            .insert((from.clone(), to.clone()));
        result.push(json!({"kind":kind,"from":from,"to":to,"table":relative,"indices":format!("{relative}/edges.indices"),"indptr":format!("{relative}/edges.indptr"),"rows":edge_count,"source_row_base":source_row_base,"source_rows":source_rows,"target_row_base":target_row_base,"target_rows":target_rows}));
    }
    Ok(result)
}

pub(super) fn mutate(
    graph: &LiveGraph,
    path: &str,
    replacement: Option<LiveFileInput<'_>>,
    expected: Option<u64>,
    original: &Arc<SnapshotContext>,
) -> io::Result<u64> {
    original.check()?;
    if path.is_empty() || path.contains('\0') {
        return Err(invalid("invalid FILE path"));
    }
    let mut state = graph
        .state
        .lock()
        .map_err(|_| invalid("graph writer poisoned"))?;
    let old = state.catalog.files.get(path).cloned();
    if replacement.is_none() && old.is_none() {
        return Ok(state.catalog.schema.revision);
    }
    if let Some(expected) = expected {
        let current = old.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "FILE disappeared before compiler enrichment",
            )
        })?;
        let input = replacement
            .as_ref()
            .ok_or_else(|| invalid("enrichment lacks replacement"))?;
        if current.observation.file_revision != expected
            || current.observation.source_sha256 != input.source_sha256
            || current.observation.scip_compiler.as_deref() != input.scip_compiler
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "FILE changed before compiler enrichment",
            ));
        }
    }
    state.ensure_index(&graph.directory, original)?;
    state.index_mut()?.set_context(original)?;
    state
        .index()?
        .database
        .execute_batch("BEGIN")
        .map_err(sql)?;
    let mut committed = false;
    let result = (|| {
        let mut next = state.catalog.clone();
        next.schema.revision = next
            .schema
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("graph revision overflow"))?;
        let mut keys = BTreeSet::new();
        let mut changed_symbols = BTreeSet::new();
        let mut changed_lookups = BTreeSet::new();
        if let Some(file) = &old {
            let nodes = read_nodes(&graph.directory, file, original)?;
            keys.extend(changed_keys(&nodes));
            let facts = read_facts(&graph.directory, &file.facts, file.facts_row, original)?;
            changed_symbols.extend(symbols(&facts, path)?);
            changed_lookups.extend(lookups(&facts));
        }
        let mut edge_owners = state.index()?.affected("edge_ref", "key", &keys)?;
        let mut semantic_owners =
            state
                .index()?
                .affected("scip_ref", "symbol", &changed_symbols)?;
        semantic_owners.extend(state.index()?.affected(
            "oracle_ref",
            "lookup",
            &changed_lookups,
        )?);
        state.index()?.remove_file(path)?;
        next.files.remove(path);
        let mut current = None;
        if let Some(input) = replacement {
            validate_nodes(&mut next.schema, input.nodes)?;
            let facts = FileFacts::from_input(&input, original)?;
            keys.extend(changed_keys(input.nodes));
            changed_symbols.extend(symbols(&facts, path)?);
            changed_lookups.extend(lookups(&facts));
            allocate(state.index()?, &mut next, path, input.nodes)?;
            state.index()?.index_facts(path, &facts)?;
            let record = FileRecord {
                observation: LiveFileObservation {
                    path: path.into(),
                    source_sha256: input.source_sha256,
                    file_revision: expected.unwrap_or(next.schema.revision),
                    raw_version: input.raw_version,
                    scip_compiler: input.scip_compiler.map(str::to_owned),
                },
                facts: String::new(),
                facts_row: 0,
                nodes: Vec::new(),
                relationships: Vec::new(),
                pending_compiler: input.pending_compiler.is_some(),
                scip_document: input.scip_document.is_some(),
            };
            next.files.insert(path.into(), record);
            current = Some((input.nodes.to_vec(), facts));
            semantic_owners.insert(path.into());
        }
        semantic_owners.extend(
            state
                .index()?
                .affected("scip_ref", "symbol", &changed_symbols)?,
        );
        semantic_owners.extend(state.index()?.affected(
            "oracle_ref",
            "lookup",
            &changed_lookups,
        )?);
        edge_owners.extend(state.index()?.affected("edge_ref", "key", &keys)?);
        for owner in semantic_owners {
            original.check()?;
            let Some(record) = next.files.get(&owner).cloned() else {
                continue;
            };
            let (mut nodes, mut facts) = if owner == path {
                current
                    .take()
                    .ok_or_else(|| invalid("replacement FILE facts missing"))?
            } else {
                (
                    read_nodes(&graph.directory, &record, original)?,
                    read_facts(&graph.directory, &record.facts, record.facts_row, original)?,
                )
            };
            let before = nodes.clone();
            let before_facts = facts.clone();
            oracle::resolve(
                state.index()?,
                &mut nodes,
                &mut facts,
                if owner == path {
                    None
                } else {
                    Some(&changed_lookups)
                },
                original,
            )?;
            scip::resolve(
                state.index()?,
                &mut nodes,
                &mut facts,
                if owner == path {
                    None
                } else {
                    Some(&changed_symbols)
                },
                original,
            )?;
            facts.rebuild_edges()?;
            let nodes_changed = owner == path || nodes != before;
            let node_parts = if nodes_changed {
                if owner != path {
                    allocate(state.index()?, &mut next, &owner, &nodes)?;
                }
                keys.extend(changed_keys(&nodes));
                stage_nodes(&graph.directory, state.index()?, &nodes, original)?
            } else {
                record.nodes
            };
            let edges_changed = owner == path || facts.edges != before_facts.edges;
            if edges_changed {
                state.index()?.replace_edges(&owner, &facts.edges)?;
            }
            let facts_path = if owner == path || facts != before_facts {
                stage_facts(&graph.directory, &facts, original)?
            } else {
                record.facts
            };
            let selected = next
                .files
                .get_mut(&owner)
                .ok_or_else(|| invalid("affected FILE disappeared"))?;
            selected.nodes = node_parts;
            selected.facts = facts_path;
            if owner == path || facts != before_facts {
                selected.facts_row = 0;
            }
            if nodes_changed || edges_changed {
                edge_owners.insert(owner);
            }
        }
        edge_owners.extend(state.index()?.affected("edge_ref", "key", &keys)?);
        for owner in edge_owners {
            original.check()?;
            let Some(record) = next.files.get(&owner) else {
                continue;
            };
            let facts = read_facts(&graph.directory, &record.facts, record.facts_row, original)?;
            let relationships = stage_relationships(
                &graph.directory,
                state.index()?,
                &mut next,
                &facts.edges,
                original,
            )?;
            next.files
                .get_mut(&owner)
                .ok_or_else(|| invalid("edge owner disappeared"))?
                .relationships = relationships;
        }
        if let Some(previous) = old
            .as_ref()
            .and_then(|file| file.observation.scip_compiler.as_ref())
        {
            // An external-symbol group belongs to its exact compiler image.
            // Keep it while another FILE still uses that producer. New groups
            // staged before their first FILE are untouched by this retirement.
            if !next
                .files
                .values()
                .any(|file| file.observation.scip_compiler.as_ref() == Some(previous))
            {
                next.externals.remove(previous);
            }
        }
        original.check()?;
        publish(&graph.directory, Some(&state.catalog), &mut next, original)?;
        // The atomic manifest replacement is the effect; acknowledge before post-commit cancellation.
        state.catalog = next;
        committed = true;
        state
            .index_mut()?
            .database
            .progress_handler(0, None::<fn() -> bool>)
            .map_err(sql)?;
        // The index now describes the published manifest: its stamp moves in the same
        // transaction, so a crash before COMMIT leaves the old stamp and a rebuild.
        let stamp = state.catalog.manifest_sha256;
        let database = &state.index()?.database;
        if let Err(error) = database
            .execute("UPDATE meta SET stamp=?1", [&stamp[..]])
            .and_then(|_| database.execute_batch("COMMIT"))
        {
            state.index = None;
            return Err(io::Error::other(format!(
                "FILE committed at graph revision {}; lookup checkpoint failed: {error}",
                state.catalog.schema.revision
            )));
        }
        original.check().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "FILE committed at graph revision {}; {error}",
                    state.catalog.schema.revision
                ),
            )
        })?;
        Ok(state.catalog.schema.revision)
    })();
    if result.is_err()
        && let Some(index) = &state.index
    {
        let _ = index.database.execute_batch("ROLLBACK");
    }
    result.map_err(|cause| {
        let cause = if committed {
            cause
        } else {
            original.check().err().unwrap_or(cause)
        };
        io::Error::new(
            cause.kind(),
            FileMutationError {
                path: path.to_owned(),
                cause,
            },
        )
    })
}

impl FileFacts {
    fn rebuild_edges(&mut self) -> io::Result<()> {
        let mut edges = BTreeMap::new();
        for edge in self
            .parser_edges
            .iter()
            .chain(self.scip_edges.values().flatten())
            .chain(self.oracle_edges.values().flatten())
        {
            if let Some(previous) = edges.insert(edge.uid.clone(), edge.clone())
                && previous != *edge
            {
                return Err(invalid("derived edge UID conflicts"));
            }
        }
        self.edges = edges.into_values().collect();
        Ok(())
    }
    fn from_input(input: &LiveFileInput<'_>, original: &Arc<SnapshotContext>) -> io::Result<Self> {
        scip::validate(input, original)?;
        oracle::validate(input, original)?;
        scip_export::validate_document(input, original)?;
        let mut seen = BTreeSet::new();
        for edge in input.edges {
            ident(&edge.kind)?;
            if edge.uid.is_empty()
                || edge.uid.contains('\0')
                || edge.source_key.is_empty()
                || edge.target_key.is_empty()
                || edge.source_key.contains('\0')
                || edge.target_key.contains('\0')
                || !seen.insert(&edge.uid)
            {
                return Err(invalid("invalid graph edge identity"));
            }
        }
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        Ok(Self {
            parser_edges: input.edges.to_vec(),
            edges: input.edges.to_vec(),
            scip_edges: BTreeMap::new(),
            oracle_edges: BTreeMap::new(),
            definitions: input.definitions.to_vec(),
            references: input.references.to_vec(),
            oracle: input.oracle.to_vec(),
            oracle_file: input.oracle_file.cloned(),
            pending_compiler: input.pending_compiler.map(str::to_owned),
            scip_document: input.scip_document.map(|bytes| STANDARD.encode(bytes)),
        })
    }
}

/// Point `next.buckets` at a file for every bucket of `next.files`: a bucket whose records
/// equal `previous`'s keeps its published file; any other is written to `directory`.
fn stage_catalog(
    directory: &Path,
    relative: &str,
    previous: Option<&Catalog>,
    next: &mut Catalog,
    original: &Arc<SnapshotContext>,
) -> io::Result<()> {
    let mut groups = BTreeMap::<String, Vec<(&String, &FileRecord)>>::new();
    for (path, record) in &next.files {
        groups
            .entry(bucket_of(path))
            .or_default()
            .push((path, record));
    }
    let mut buckets = BTreeMap::new();
    for (bucket, records) in groups {
        original.check()?;
        // Equal counts and every path present with an equal record mean an equal set.
        let kept = previous.and_then(|previous| {
            let published = previous.buckets.get(&bucket)?;
            (published.files == records.len() as u64
                && records
                    .iter()
                    .all(|(path, record)| previous.files.get(*path) == Some(*record)))
            .then(|| published.clone())
        });
        let published = match kept {
            Some(published) => published,
            None => {
                let bytes =
                    serde_json::to_vec(&records.iter().copied().collect::<BTreeMap<_, _>>())
                        .map_err(io::Error::other)?;
                let filename = format!("catalog-{bucket}.json");
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(directory.join(&filename))?;
                file.write_all(&bytes)?;
                file.sync_all()?;
                CatalogBucket {
                    bucket: bucket.clone(),
                    file: format!("{relative}/{filename}"),
                    files: records.len() as u64,
                    sha256: hex::encode(Sha256::digest(&bytes)),
                }
            }
        };
        buckets.insert(bucket, published);
    }
    next.buckets = buckets;
    Ok(())
}

/// Publish `catalog` with one atomic manifest replacement. `previous` is the catalogue
/// last published, whose unchanged buckets are kept instead of rewritten.
pub(super) fn publish(
    root: &Path,
    previous: Option<&Catalog>,
    catalog: &mut Catalog,
    original: &Arc<SnapshotContext>,
) -> io::Result<()> {
    original.check()?;
    let (directory, relative) = stage_directory(root)?;
    stage_catalog(&directory, &relative, previous, catalog, original)?;
    let published = catalog;
    let catalog = &*published;
    let mut node_tables = Vec::new();
    let mut schema = String::new();
    for (label, columns) in &catalog.schema.nodes {
        let mut parts = catalog
            .files
            .values()
            .flat_map(|file| file.nodes.iter())
            .filter(|part| part.shard.label == *label)
            .collect::<Vec<_>>();
        parts.sort_by_key(|part| part.row_base);
        let mut rows = 0u64;
        let mut languages = BTreeMap::<String, u64>::new();
        let mut shards = Vec::new();
        for part in parts {
            rows = rows
                .checked_add(part.shard.rows)
                .ok_or_else(|| invalid("graph rows overflow"))?;
            shards.push(
                json!({"file":part.shard.file,"row_base":part.row_base,"row_offset":part.row_offset,"rows":part.shard.rows}),
            );
            for (language, count) in &part.shard.languages {
                let total = languages.entry(language.clone()).or_default();
                *total = total
                    .checked_add(*count)
                    .ok_or_else(|| invalid("language rows overflow"))?;
            }
        }
        if shards.is_empty() {
            let filename = format!("empty-{}.parquet", node_tables.len());
            write_empty_node_shard(&directory.join(&filename), columns, original)?;
            shards.push(json!({"file":format!("{relative}/{filename}"),"row_base":0,"rows":0}));
        }
        let mut all_columns = columns.clone();
        all_columns.insert("entity_key".into(), "STRING".into());
        node_tables.push(json!({"label":label,"shards":shards,"rows":rows,"primary_key":"entity_key","columns":all_columns.iter().map(|(name,kind)|json!({"name":name,"type":kind})).collect::<Vec<_>>(),"lang_counts":languages.into_iter().map(|(lang,rows)|json!({"lang":lang,"rows":rows})).collect::<Vec<_>>() }));
        schema.push_str(&format!(
            "CREATE NODE TABLE {} ({}, PRIMARY KEY (entity_key));\n",
            ident(label)?,
            all_columns
                .iter()
                .map(|(name, kind)| Ok(format!("{} {kind}", ident(name)?)))
                .collect::<io::Result<Vec<_>>>()?
                .join(", ")
        ));
    }
    let mut relationships = BTreeMap::<String, Vec<Value>>::new();
    let mut n_edges = 0u64;
    for file in catalog.files.values() {
        for member in &file.relationships {
            let mut member = member.clone();
            let kind = member
                .as_object_mut()
                .and_then(|fields| fields.remove("kind"))
                .and_then(|kind| kind.as_str().map(str::to_owned))
                .ok_or_else(|| invalid("invalid CSR kind"))?;
            n_edges = n_edges
                .checked_add(
                    member["rows"]
                        .as_u64()
                        .ok_or_else(|| invalid("invalid CSR row count"))?,
                )
                .ok_or_else(|| invalid("graph edges overflow"))?;
            relationships.entry(kind).or_default().push(member);
        }
    }
    for (kind, pairs) in &catalog.schema.relationships {
        for (from, to) in pairs {
            let present = relationships.get(kind).is_some_and(|members| {
                members.iter().any(|member| {
                    member["from"].as_str() == Some(from) && member["to"].as_str() == Some(to)
                })
            });
            if present {
                continue;
            }
            let source = node_tables
                .iter()
                .find(|table| table["label"].as_str() == Some(from))
                .and_then(|table| table["shards"].as_array())
                .and_then(|shards| shards.first())
                .ok_or_else(|| invalid("empty relationship source missing"))?;
            let target = node_tables
                .iter()
                .find(|table| table["label"].as_str() == Some(to))
                .and_then(|table| table["shards"].as_array())
                .and_then(|shards| shards.first())
                .ok_or_else(|| invalid("empty relationship target missing"))?;
            let source_rows = source["rows"]
                .as_u64()
                .ok_or_else(|| invalid("empty relationship source rows"))?;
            let target_rows = target["rows"]
                .as_u64()
                .ok_or_else(|| invalid("empty relationship target rows"))?;
            let name = format!(
                "empty-edge-{}",
                relationships.values().map(Vec::len).sum::<usize>()
            );
            std::fs::create_dir(directory.join(&name))?;
            write_csr_shard(
                &directory.join(&name),
                source_rows,
                target_rows,
                std::iter::empty(),
                original,
            )?;
            relationships.entry(kind.clone()).or_default().push(json!({"from":from,"to":to,"table":format!("{relative}/{name}"),"indices":format!("{relative}/{name}/edges.indices"),"indptr":format!("{relative}/{name}/edges.indptr"),"rows":0,"source_row_base":source["row_base"],"source_rows":source_rows,"target_row_base":target["row_base"],"target_rows":target_rows}));
        }
    }
    for (kind, pairs) in &catalog.schema.relationships {
        let endpoints = pairs
            .iter()
            .map(|(from, to)| Ok(format!("FROM {} TO {}", ident(from)?, ident(to)?)))
            .collect::<io::Result<Vec<_>>>()?
            .join(", ");
        schema.push_str(&format!(
            "CREATE REL TABLE GROUP {} ({endpoints}, uid STRING);\n",
            ident(kind)?
        ));
    }
    std::fs::write(directory.join("schema.cypher"), schema)?;
    let manifest = json!({"manifest_version":3,"format":"icebug-canonical","storage":"direct-parquet","finished":true,"add_reverse_edges":false,"schema_file":format!("{relative}/schema.cypher"),"node_tables":node_tables,"relationships":relationships.into_iter().map(|(kind,members)|json!({"type":kind,"members":members})).collect::<Vec<_>>(),"relation_uids":true,"n_edges":n_edges,"repaired_strings":0,"invariants":{"indptr_row_groups":1,"self_loops":"forward-once"},"live":CatalogHeader{namespace:catalog.namespace,schema:catalog.schema.clone(),next_rows:catalog.next_rows.clone(),externals:catalog.externals.clone(),buckets:catalog.buckets.values().cloned().collect()}});
    let mut temporary = tempfile::Builder::new().make_in(root, |path| {
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    })?;
    let manifest = serde_json::to_vec(&manifest).map_err(io::Error::other)?;
    let manifest_sha256: [u8; 32] = Sha256::digest(&manifest).into();
    temporary.write_all(&manifest)?;
    temporary.as_file().sync_all()?;
    #[cfg(test)]
    BEFORE_MANIFEST_REPLACE.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
    original.check()?;
    // Use the replacement semantics supported by the OS and filesystem.
    std::fs::rename(temporary.path(), root.join("icebug.json"))?;
    temporary.disable_cleanup(true);
    published.manifest_sha256 = manifest_sha256;
    #[cfg(test)]
    AFTER_MANIFEST_REPLACE.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
    Ok(())
}

#[cfg(test)]
thread_local! {
    pub(super) static BEFORE_MANIFEST_REPLACE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    pub(super) static AFTER_MANIFEST_REPLACE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// Lookup index rebuilds on this thread.
    pub(super) static INDEX_REBUILDS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(super) fn owned_path(root: &Path, relative: &str) -> io::Result<PathBuf> {
    if relative.is_empty() {
        return Err(invalid("empty FILE shard path"));
    }
    let mut path = root.to_owned();
    for component in Path::new(relative).components() {
        let std::path::Component::Normal(component) = component else {
            return Err(invalid("FILE shard path escapes its graph"));
        };
        path.push(component);
    }
    Ok(path)
}

#[derive(Default)]
pub(super) struct Reclaimed {
    pub files: u64,
    pub directories: u64,
    pub bytes: u64,
}
pub(super) fn prune(
    root: &Path,
    catalog: &Catalog,
    original: &SnapshotContext,
) -> io::Result<Reclaimed> {
    // The caller holds the publication mutex. Retain concrete files and all their
    // ancestors, so a shared shard outlives every FILE that still references it.
    let mut retained = BTreeSet::new();
    let mut retain = |file: &str| -> io::Result<()> {
        original.check()?;
        let path = Path::new(file);
        if path.components().next()
            != Some(std::path::Component::Normal(std::ffi::OsStr::new("shards")))
        {
            return Err(invalid("FILE shard outside canonical directory"));
        }
        owned_path(root, file)?;
        for ancestor in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
            retained.insert(ancestor.to_owned());
        }
        Ok(())
    };
    for file in catalog.files.values() {
        retain(&file.facts)?;
        for part in &file.nodes {
            retain(&part.shard.file)?;
        }
        for member in &file.relationships {
            for field in ["indices", "indptr"] {
                retain(
                    member[field]
                        .as_str()
                        .ok_or_else(|| invalid("invalid CSR file"))?,
                )?;
            }
        }
    }
    for file in catalog.externals.values() {
        retain(file)?;
    }
    for bucket in catalog.buckets.values() {
        retain(&bucket.file)?;
    }
    let manifest: Value = serde_json::from_reader(std::fs::File::open(root.join("icebug.json"))?)
        .map_err(io::Error::other)?;
    retain(
        manifest["schema_file"]
            .as_str()
            .ok_or_else(|| invalid("missing graph schema file"))?,
    )?;
    for table in manifest["node_tables"]
        .as_array()
        .ok_or_else(|| invalid("missing node tables"))?
    {
        for shard in table["shards"]
            .as_array()
            .ok_or_else(|| invalid("missing node shards"))?
        {
            retain(
                shard["file"]
                    .as_str()
                    .ok_or_else(|| invalid("invalid node file"))?,
            )?;
        }
    }
    for relationship in manifest["relationships"]
        .as_array()
        .ok_or_else(|| invalid("missing relationships"))?
    {
        for member in relationship["members"]
            .as_array()
            .ok_or_else(|| invalid("missing CSR members"))?
        {
            for field in ["indices", "indptr"] {
                retain(
                    member[field]
                        .as_str()
                        .ok_or_else(|| invalid("invalid CSR file"))?,
                )?;
            }
        }
    }
    fn visit(
        root: &Path,
        relative: &Path,
        entries: &mut Vec<(PathBuf, bool, u64)>,
        retained: &BTreeSet<PathBuf>,
        original: &SnapshotContext,
    ) -> io::Result<bool> {
        let mut preserved = false;
        for entry in std::fs::read_dir(root.join(relative))? {
            original.check()?;
            let entry = entry?;
            let metadata = std::fs::symlink_metadata(entry.path())?;
            if metadata.is_symlink() || !(metadata.is_dir() || metadata.is_file()) {
                preserved = true;
                continue;
            }
            let path = relative.join(entry.file_name());
            let preserved_child =
                metadata.is_dir() && visit(root, &path, entries, retained, original)?;
            if retained.contains(&path) || preserved_child {
                preserved = true;
            } else {
                let bytes = if metadata.is_file() {
                    metadata.len()
                } else {
                    0
                };
                entries.push((path, metadata.is_dir(), bytes));
            }
        }
        Ok(preserved)
    }
    let mut entries = Vec::new();
    // Discovered links and their parents remain untouched. Cleanup operates on
    // regular generated entries without following those links to another tree.
    visit(root, Path::new("shards"), &mut entries, &retained, original)?;
    let mut reclaimed = Reclaimed::default();
    for (path, directory, bytes) in entries {
        original.check()?;
        if directory {
            std::fs::remove_dir(root.join(path))?;
            reclaimed.directories = reclaimed
                .directories
                .checked_add(1)
                .ok_or_else(|| invalid("reclaimed directory count overflow"))?;
        } else {
            std::fs::remove_file(root.join(path))?;
            reclaimed.files = reclaimed
                .files
                .checked_add(1)
                .ok_or_else(|| invalid("reclaimed file count overflow"))?;
            reclaimed.bytes = reclaimed
                .bytes
                .checked_add(bytes)
                .ok_or_else(|| invalid("reclaimed byte count overflow"))?;
        }
    }
    Ok(reclaimed)
}
