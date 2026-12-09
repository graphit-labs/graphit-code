//! Storage and network cost of a published code graph. Ignored by default:
//! `GRAPHIT_LIVE_BENCH=<live graph directory> cargo test -p graphit-ast --lib
//! live_graph::remote_bench -- --ignored --nocapture`
//!
//! Exports the live graph as a Hub release is exported (one consolidated table per label),
//! then opens that export through an object store that counts requests and bytes, the way
//! an on-the-fly Hub read opens a release, and runs the reads agents make.
//! Set `GRAPHIT_EXPORT_KEEP=<directory>` to keep the export for other measurements,
//! `GRAPHIT_EXPORT_REUSE=<directory>` to measure a kept export without exporting again, and
//! `GRAPHIT_BENCH_S3=<file>` to read it from an S3 bucket (see the test) instead of the disk.
use super::*;
use crate::icebug_query::QueryCatalog;
use futures::stream::BoxStream;
use graphit_core::file_lock::Cancellation;
use graphit_data::{GraphDirection, GraphReachRequest, remote_graph::RemoteIcebugGraph};
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, RenameOptions, local::LocalFileSystem,
    path::Path as ObjectPath,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Requests and bytes served by the wrapped store.
#[derive(Debug, Default)]
struct Counters {
    requests: AtomicU64,
    bytes: AtomicU64,
}
#[derive(Debug)]
struct CountingStore {
    inner: Arc<dyn ObjectStore>,
    counters: Arc<Counters>,
}
impl std::fmt::Display for CountingStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "counting({})", self.inner)
    }
}
#[async_trait::async_trait]
impl ObjectStore for CountingStore {
    async fn put_opts(
        &self,
        path: &ObjectPath,
        payload: PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.inner.put_opts(path, payload, opts).await
    }
    async fn put_multipart_opts(
        &self,
        path: &ObjectPath,
        opts: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(path, opts).await
    }
    async fn get_opts(
        &self,
        path: &ObjectPath,
        opts: GetOptions,
    ) -> object_store::Result<GetResult> {
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        let head = opts.head;
        let result = self.inner.get_opts(path, opts).await?;
        // A HEAD reports the object's whole range but transfers no body.
        if !head {
            self.counters
                .bytes
                .fetch_add(result.range.end - result.range.start, Ordering::Relaxed);
        }
        Ok(result)
    }
    fn delete_stream(
        &self,
        paths: BoxStream<'static, object_store::Result<ObjectPath>>,
    ) -> BoxStream<'static, object_store::Result<ObjectPath>> {
        self.inner.delete_stream(paths)
    }
    fn list(
        &self,
        prefix: Option<&ObjectPath>,
    ) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        self.inner.list(prefix)
    }
    async fn list_with_delimiter(
        &self,
        prefix: Option<&ObjectPath>,
    ) -> object_store::Result<ListResult> {
        self.counters.requests.fetch_add(1, Ordering::Relaxed);
        self.inner.list_with_delimiter(prefix).await
    }
    async fn copy_opts(
        &self,
        from: &ObjectPath,
        to: &ObjectPath,
        opts: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, opts).await
    }
    async fn rename_opts(
        &self,
        from: &ObjectPath,
        to: &ObjectPath,
        opts: RenameOptions,
    ) -> object_store::Result<()> {
        self.inner.rename_opts(from, to, opts).await
    }
}

fn directory_bytes(root: &Path) -> (u64, u64) {
    let (mut bytes, mut files) = (0, 0);
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        if metadata.is_dir() {
            let (b, f) = directory_bytes(&entry.path());
            bytes += b;
            files += f;
        } else {
            bytes += metadata.len();
            files += 1;
        }
    }
    (bytes, files)
}

#[test]
#[ignore = "needs GRAPHIT_LIVE_BENCH=<graph directory>"]
fn published_graph_storage_and_network() {
    let directory = std::env::var("GRAPHIT_LIVE_BENCH").ok();
    let reuse = std::env::var("GRAPHIT_EXPORT_REUSE").ok();
    if directory.is_none() && reuse.is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let original = Arc::new(SnapshotContext::service(Cancellation::default()));
    let (export, _output) = if let Some(reuse) = &reuse {
        (std::path::PathBuf::from(reuse), None)
    } else {
        let directory = directory.as_deref().unwrap();
        let manifest: Value = serde_json::from_slice(
            &std::fs::read(Path::new(directory).join("icebug.json")).unwrap(),
        )
        .unwrap();
        let namespace: [u8; 32] =
            serde_json::from_value(manifest["live"]["namespace"].clone()).unwrap();
        let graph =
            LiveGraph::open_path_owned(directory.into(), &original, namespace, false).unwrap();

        // The export a Hub release carries for the graph component.
        let started = Instant::now();
        let output = graph
            .write_snapshot(
                graphit_data::graph_writer::IcebugWriter::new(Arc::clone(&original)).unwrap(),
                &original,
            )
            .unwrap()
            .finish()
            .unwrap();
        let export = output.directory().to_path_buf();
        let (bytes, files) = directory_bytes(&export);
        eprintln!(
            "export: {:.1} s, {files} files, {:.1} MB",
            started.elapsed().as_secs_f64(),
            bytes as f64 / 1048576.0
        );
        (export, Some(output))
    };
    let manifest_bytes = std::fs::read(export.join("icebug.json")).unwrap();
    let exported: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    for table in exported["node_tables"].as_array().unwrap() {
        let size: u64 = table["shards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|shard| {
                std::fs::metadata(export.join(shard["file"].as_str().unwrap()))
                    .unwrap()
                    .len()
            })
            .sum();
        eprintln!(
            "  {:20} rows {:7} {:8.1} MB",
            table["label"].as_str().unwrap(),
            table["rows"],
            size as f64 / 1048576.0
        );
    }
    if let Ok(keep) = std::env::var("GRAPHIT_EXPORT_KEEP") {
        let status = std::process::Command::new("cp")
            .args(["-a", "--"])
            .arg(&export)
            .arg(&keep)
            .status()
            .unwrap();
        assert!(status.success());
    }

    let counters = Arc::new(Counters::default());
    // GRAPHIT_BENCH_S3=<file of GT_S3_ENDPOINT, GT_S3_KEY, GT_S3_SECRET, GT_S3_BUCKET lines>
    // reads the release from `icebug/` in that bucket instead of the local export.
    let (inner, prefix): (Arc<dyn ObjectStore>, ObjectPath) =
        match std::env::var("GRAPHIT_BENCH_S3") {
            Ok(path) => {
                let values: std::collections::BTreeMap<String, String> =
                    std::fs::read_to_string(path)
                        .unwrap()
                        .lines()
                        .filter_map(|line| line.split_once('='))
                        .map(|(key, value)| (key.to_owned(), value.to_owned()))
                        .collect();
                let store = object_store::aws::AmazonS3Builder::new()
                    .with_endpoint(&values["GT_S3_ENDPOINT"])
                    .with_bucket_name(&values["GT_S3_BUCKET"])
                    .with_access_key_id(&values["GT_S3_KEY"])
                    .with_secret_access_key(&values["GT_S3_SECRET"])
                    .with_region("us-east-1")
                    .with_allow_http(true)
                    .build()
                    .unwrap();
                eprintln!("== reads from S3 (MinIO)");
                (Arc::new(store), ObjectPath::from("icebug"))
            }
            Err(_) => (
                Arc::new(LocalFileSystem::new_with_prefix(&export).unwrap()),
                ObjectPath::from(""),
            ),
        };
    let store: Arc<dyn ObjectStore> = Arc::new(CountingStore {
        inner,
        counters: Arc::clone(&counters),
    });
    let measure = |label: &str, started: Instant| {
        eprintln!(
            "{label:58} {:8.1} ms {:5} requests {:10.1} KB",
            started.elapsed().as_secs_f64() * 1000.0,
            counters.requests.swap(0, Ordering::Relaxed),
            counters.bytes.swap(0, Ordering::Relaxed) as f64 / 1024.0
        );
    };
    let config =
        graphit_core::config::ConfigSnapshot::new(&graphit_core::brand::Brand::default(), [])
            .unwrap();
    let policy = graphit_data::LocalGraphPolicy::resolve(&config, &original).unwrap();
    let started = Instant::now();
    let remote = Arc::new(
        runtime
            .block_on(RemoteIcebugGraph::open(
                Arc::clone(&store),
                prefix,
                Sha256::digest(&manifest_bytes).into(),
                policy,
                Arc::clone(&original),
            ))
            .unwrap(),
    );
    measure("open release", started);

    let options = QueryOptions {
        buffer_pool_bytes: 256 * 1024 * 1024,
        query_threads: 4,
        max_rows: 1000,
        max_bytes: 4 * 1024 * 1024,
        max_depth: 32,
    };
    let catalog = QueryCatalog::new();
    let handle = runtime.handle().clone();
    let cypher = |query: &str| {
        catalog
            .execute_remote(
                &remote,
                &original,
                &handle,
                query,
                &BTreeMap::new(),
                options,
            )
            .unwrap()
    };
    let started = Instant::now();
    let key = cypher(
        "MATCH (n)-[:CALLS]->(a:Function) RETURN a.entity_key, count(n) AS c ORDER BY c DESC LIMIT 1",
    )
    .rows[0][0]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    measure("cypher: most called function (full CALLS scan)", started);
    let name = cypher(&format!(
        "MATCH (n:Function) WHERE n.entity_key = '{key}' RETURN n.name"
    ))
    .rows[0][0]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    for round in 0..2 {
        eprintln!("-- round {round}");
        let queries = [
            (
                "cypher: count Function",
                "MATCH (n:Function) RETURN count(n)".to_owned(),
            ),
            (
                "cypher: definition by key (labelled)",
                format!(
                    "MATCH (n:Function) WHERE n.entity_key = '{key}' RETURN n.name, n.path, n.start_line"
                ),
            ),
            (
                "cypher: definition by name (labelled)",
                format!(
                    "MATCH (n:Function) WHERE n.name = '{name}' RETURN n.entity_key, n.path LIMIT 20"
                ),
            ),
            (
                "cypher: definition by key (any label)",
                format!("MATCH (n) WHERE n.entity_key = '{key}' RETURN n.name LIMIT 1"),
            ),
            (
                "cypher: direct callers",
                format!(
                    "MATCH (n)-[:CALLS]->(a:Function) WHERE a.entity_key = '{key}' RETURN n.name LIMIT 100"
                ),
            ),
            (
                "cypher: 2-hop impact",
                format!(
                    "MATCH (n)-[r:CALLS|REFERENCES*1..2]->(a) WHERE a.entity_key = '{key}' RETURN n.name, min(length(r)) AS d LIMIT 100"
                ),
            ),
        ];
        for (label, query) in queries {
            let started = Instant::now();
            let rows = cypher(&query).rows.len();
            measure(&format!("{label} ({rows} rows)"), started);
        }
        for (label, anchor, depth, direction) in [
            (
                "reach: callers depth 1",
                Some("Function"),
                1,
                GraphDirection::Incoming,
            ),
            (
                "reach: callees depth 1",
                Some("Function"),
                1,
                GraphDirection::Outgoing,
            ),
            (
                "reach: impact depth 3",
                Some("Function"),
                3,
                GraphDirection::Incoming,
            ),
            (
                "reach: callers depth 1, label unknown",
                None,
                1,
                GraphDirection::Incoming,
            ),
        ] {
            let started = Instant::now();
            let reached = runtime
                .block_on(remote.reach(
                    GraphReachRequest {
                        anchor_label: anchor,
                        anchor_key: &key,
                        relationships: &["CALLS", "REFERENCES"],
                        direction,
                        depth,
                        limit: 200,
                        properties: &["name", "path", "start_line"],
                    },
                    Arc::clone(&original),
                ))
                .unwrap();
            measure(&format!("{label} ({} nodes)", reached.nodes.len()), started);
        }
    }
}
