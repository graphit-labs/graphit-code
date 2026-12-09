//! Prototype: the same published code graph as two Lance datasets (nodes and edges) with
//! scalar indexes, opened through an object store that counts requests and bytes, the way
//! an on-the-fly Hub read would open it. Compares with `live_graph::remote_bench` in
//! `graphit-ast`, which measures the current Icebug release. Ignored by default:
//! `GRAPHIT_EXPORT_BENCH=<exported icebug directory> cargo test -p graphit-data --test
//! integration lance_graph_bench -- --ignored --nocapture`. `GRAPHIT_BENCH_S3=<file of
//! GT_S3_ENDPOINT, GT_S3_KEY, GT_S3_SECRET and GT_S3_BUCKET lines>` also writes the datasets
//! to that bucket and reads them from there: local Lance reads bypass the object store, so
//! only S3 reads show requests and bytes. `GRAPHIT_BENCH_SLIM=1` moves the JSON payload
//! columns to a details table; `GRAPHIT_BENCH_ZSTD=1` adds zstd metadata to string columns.
//! See docs/architecture/ast_storage_study.md.
use arrow_array::{
    ArrayRef, BooleanArray, Int64Array, RecordBatch, RecordBatchIterator, StringArray, UInt64Array,
};
use arrow_schema::{DataType, Field, Schema};
use futures::{TryStreamExt, stream::BoxStream};
use lance::dataset::builder::DatasetBuilder;
use lance::dataset::{Dataset, WriteParams};
use lance::index::DatasetIndexExt;
use lance_index::IndexType;
use lance_index::scalar::ScalarIndexParams;
use lance_io::object_store::{ObjectStoreParams, WrappingObjectStore};
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, RenameOptions,
    list::PaginatedListStore, path::Path as ObjectPath,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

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
#[derive(Debug)]
struct Wrapper(Arc<Counters>);
impl WrappingObjectStore for Wrapper {
    fn wrap(&self, _: &str, original: Arc<dyn ObjectStore>) -> Arc<dyn ObjectStore> {
        Arc::new(CountingStore {
            inner: original,
            counters: Arc::clone(&self.0),
        })
    }
    fn wrap_paginated(
        &self,
        _: &str,
        _: Arc<dyn PaginatedListStore>,
    ) -> Option<Arc<dyn PaginatedListStore>> {
        None
    }
}

fn directory_bytes(root: &Path) -> u64 {
    let mut bytes = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let metadata = entry.metadata().unwrap();
        bytes += if metadata.is_dir() {
            directory_bytes(&entry.path())
        } else {
            metadata.len()
        };
    }
    bytes
}

/// One Parquet file's columns, rebuilt as Arrow 58 arrays for Lance.
fn read_parquet(path: &Path) -> Vec<(String, ArrayRef)> {
    use arrow_array_parquet::Array as _;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    let reader = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(path).unwrap())
        .unwrap()
        .with_batch_size(1 << 16)
        .build()
        .unwrap();
    let mut columns: BTreeMap<usize, (String, Vec<ArrayRef>)> = BTreeMap::new();
    for batch in reader {
        let batch = batch.unwrap();
        for (index, field) in batch.schema().fields().iter().enumerate() {
            let column = batch.column(index);
            let array: ArrayRef = match column.data_type() {
                arrow_schema_parquet::DataType::Utf8 => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::StringArray>()
                        .unwrap();
                    Arc::new(values.iter().collect::<StringArray>())
                }
                arrow_schema_parquet::DataType::LargeUtf8 => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::LargeStringArray>()
                        .unwrap();
                    Arc::new(values.iter().collect::<StringArray>())
                }
                arrow_schema_parquet::DataType::Utf8View => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::StringViewArray>()
                        .unwrap();
                    Arc::new(values.iter().collect::<StringArray>())
                }
                arrow_schema_parquet::DataType::Int64 => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::Int64Array>()
                        .unwrap();
                    Arc::new(values.iter().collect::<Int64Array>())
                }
                arrow_schema_parquet::DataType::UInt64 => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::UInt64Array>()
                        .unwrap();
                    Arc::new(values.iter().collect::<UInt64Array>())
                }
                arrow_schema_parquet::DataType::Boolean => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::BooleanArray>()
                        .unwrap();
                    Arc::new(values.iter().collect::<BooleanArray>())
                }
                arrow_schema_parquet::DataType::Binary => {
                    let values = column
                        .as_any()
                        .downcast_ref::<arrow_array_parquet::BinaryArray>()
                        .unwrap();
                    Arc::new(
                        values
                            .iter()
                            .map(|value| {
                                value.map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                            })
                            .collect::<StringArray>(),
                    )
                }
                other => panic!("unsupported column type {other:?} in {}", path.display()),
            };
            columns
                .entry(index)
                .or_insert_with(|| (field.name().clone(), Vec::new()))
                .1
                .push(array);
        }
    }
    columns
        .into_values()
        .map(|(name, parts)| {
            let parts = parts.iter().map(|part| part.as_ref()).collect::<Vec<_>>();
            (name, arrow_select::concat::concat(&parts).unwrap())
        })
        .collect()
}

/// An unsigned or signed 64-bit column's values.
fn unsigned(array: &ArrayRef) -> Vec<u64> {
    if let Some(values) = array.as_any().downcast_ref::<UInt64Array>() {
        return values.values().to_vec();
    }
    array
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .values()
        .iter()
        .map(|value| *value as u64)
        .collect()
}
fn strings(array: &ArrayRef) -> &StringArray {
    array.as_any().downcast_ref::<StringArray>().unwrap()
}

async fn collect(
    dataset: &Dataset,
    filter: &str,
    columns: &[&str],
    limit: Option<i64>,
) -> Vec<RecordBatch> {
    let mut scan = dataset.scan();
    scan.filter(filter).unwrap();
    scan.project(columns).unwrap();
    if let Some(limit) = limit {
        scan.limit(Some(limit), None).unwrap();
    }
    scan.try_into_stream()
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap()
}
fn column_strings(batches: &[RecordBatch], column: &str) -> Vec<String> {
    batches
        .iter()
        .flat_map(|batch| {
            let array = batch.column_by_name(column).unwrap().clone();
            strings(&array)
                .iter()
                .map(|value| value.unwrap_or_default().to_owned())
                .collect::<Vec<_>>()
        })
        .collect()
}
fn quoted(keys: &BTreeSet<String>) -> String {
    keys.iter()
        .map(|key| format!("'{}'", key.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
#[ignore = "needs GRAPHIT_EXPORT_BENCH=<exported icebug directory>"]
fn lance_graph_storage_and_network() {
    let Ok(export) = std::env::var("GRAPHIT_EXPORT_BENCH") else {
        return;
    };
    let export = Path::new(&export);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(export.join("icebug.json")).unwrap()).unwrap();

    // Nodes: one table for every label, the union of their columns, plus `label`.
    let started = Instant::now();
    let mut tables = Vec::new();
    let mut fields: BTreeMap<String, DataType> = BTreeMap::new();
    let mut keys_by_label: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for table in manifest["node_tables"].as_array().unwrap() {
        let label = table["label"].as_str().unwrap().to_owned();
        let shards = table["shards"].as_array().unwrap();
        assert_eq!(shards.len(), 1, "an export has one shard per label");
        let columns = read_parquet(&export.join(shards[0]["file"].as_str().unwrap()));
        for (name, array) in &columns {
            fields.insert(name.clone(), array.data_type().clone());
        }
        let keys = columns
            .iter()
            .find(|(name, _)| name == "entity_key")
            .map(|(_, array)| {
                strings(array)
                    .iter()
                    .map(|value| value.unwrap().to_owned())
                    .collect()
            })
            .unwrap();
        keys_by_label.insert(label.clone(), keys);
        tables.push((label, columns));
    }
    let mut schema_fields = vec![Field::new("label", DataType::Utf8, false)];
    schema_fields.extend(
        fields
            .iter()
            .map(|(name, kind)| Field::new(name, kind.clone(), true)),
    );
    // GRAPHIT_BENCH_ZSTD=1: general compression on every string column.
    if std::env::var_os("GRAPHIT_BENCH_ZSTD").is_some() {
        schema_fields = schema_fields
            .into_iter()
            .map(|field| match field.data_type() {
                DataType::Utf8 => field.with_metadata(std::collections::HashMap::from([(
                    "lance-encoding:compression".to_owned(),
                    "zstd".to_owned(),
                )])),
                _ => field,
            })
            .collect();
    }
    let schema = Arc::new(Schema::new(schema_fields));
    let batches = tables
        .into_iter()
        .map(|(label, columns)| {
            let rows = columns[0].1.len();
            let by_name: BTreeMap<_, _> = columns.into_iter().collect();
            let mut arrays: Vec<ArrayRef> =
                vec![Arc::new(StringArray::from(vec![label.as_str(); rows]))];
            for (name, kind) in &fields {
                arrays.push(match by_name.get(name) {
                    Some(array) => Arc::clone(array),
                    None => arrow_array::new_null_array(kind, rows),
                });
            }
            RecordBatch::try_new(Arc::clone(&schema), arrays).unwrap()
        })
        .collect::<Vec<_>>();
    // GRAPHIT_BENCH_SLIM=1: the JSON payload columns move to a details table keyed by
    // entity_key, so the node table holds only what lookups and traversals read.
    let details_columns = fields
        .keys()
        .filter(|name| name.ends_with("_json"))
        .cloned()
        .collect::<Vec<_>>();
    let (batches, schema, details) = if std::env::var_os("GRAPHIT_BENCH_SLIM").is_some() {
        let keep = (0..schema.fields().len())
            .filter(|index| !details_columns.contains(schema.field(*index).name()))
            .collect::<Vec<_>>();
        let mut moved = vec![schema.index_of("entity_key").unwrap()];
        moved.extend(
            details_columns
                .iter()
                .map(|name| schema.index_of(name).unwrap()),
        );
        let nodes = batches
            .iter()
            .map(|batch| batch.project(&keep).unwrap())
            .collect::<Vec<_>>();
        let details = batches
            .iter()
            .map(|batch| batch.project(&moved).unwrap())
            .collect::<Vec<_>>();
        let schema = nodes[0].schema();
        let details_schema = details[0].schema();
        (nodes, schema, Some((details, details_schema)))
    } else {
        (batches, schema, None)
    };

    // Edges: the CSR members decoded to (kind, source key, target key).
    let mut kinds = Vec::new();
    let mut sources = Vec::new();
    let mut targets = Vec::new();
    for relationship in manifest["relationships"].as_array().unwrap() {
        let kind = relationship["type"].as_str().unwrap();
        for member in relationship["members"].as_array().unwrap() {
            let from = &keys_by_label[member["from"].as_str().unwrap()];
            let to = &keys_by_label[member["to"].as_str().unwrap()];
            let indptr = read_parquet(&export.join(member["indptr"].as_str().unwrap()));
            let indices = read_parquet(&export.join(member["indices"].as_str().unwrap()));
            let pointers = unsigned(&indptr[0].1);
            let rows = unsigned(&indices[0].1);
            for source in 0..pointers.len() - 1 {
                for edge in pointers[source]..pointers[source + 1] {
                    kinds.push(kind.to_owned());
                    sources.push(from[source].clone());
                    targets.push(to[rows[edge as usize] as usize].clone());
                }
            }
        }
    }
    let edge_schema = Arc::new(Schema::new(vec![
        Field::new("kind", DataType::Utf8, false),
        Field::new("source", DataType::Utf8, false),
        Field::new("target", DataType::Utf8, false),
    ]));
    let edges = RecordBatch::try_new(
        Arc::clone(&edge_schema),
        vec![
            Arc::new(StringArray::from(kinds)),
            Arc::new(StringArray::from(sources)),
            Arc::new(StringArray::from(targets)),
        ],
    )
    .unwrap();
    eprintln!(
        "decoded {} nodes and {} edges in {:.1} s",
        batches.iter().map(RecordBatch::num_rows).sum::<usize>(),
        edges.num_rows(),
        started.elapsed().as_secs_f64()
    );

    let mut raw = fields
        .keys()
        .map(|name| {
            let bytes: usize = batches
                .iter()
                .filter_map(|batch| {
                    batch
                        .column_by_name(name)
                        .map(|column| column.get_array_memory_size())
                })
                .sum();
            (bytes, name.clone())
        })
        .collect::<Vec<_>>();
    raw.sort_by(|a, b| b.cmp(a));
    eprintln!(
        "largest node columns in memory (MB): {}",
        raw.iter()
            .take(8)
            .map(|(bytes, name)| format!("{name} {:.1}", *bytes as f64 / 1048576.0))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let temporary = tempfile::tempdir().unwrap();
    let local = temporary.path().display().to_string();
    let s3 = std::env::var("GRAPHIT_BENCH_S3").ok().map(|path| {
        let values: BTreeMap<String, String> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        let options = std::collections::HashMap::from([
            ("aws_access_key_id".to_owned(), values["GT_S3_KEY"].clone()),
            (
                "aws_secret_access_key".to_owned(),
                values["GT_S3_SECRET"].clone(),
            ),
            ("aws_endpoint".to_owned(), values["GT_S3_ENDPOINT"].clone()),
            ("aws_region".to_owned(), "us-east-1".to_owned()),
            ("allow_http".to_owned(), "true".to_owned()),
        ]);
        let root = format!(
            "s3://{}/lance-{}",
            values["GT_S3_BUCKET"],
            std::process::id()
        );
        (root, options)
    });
    let counters = Arc::new(Counters::default());
    let store = |options: Option<&std::collections::HashMap<String, String>>| ObjectStoreParams {
        object_store_wrapper: Some(Arc::new(Wrapper(Arc::clone(&counters)))),
        storage_options_accessor: options.map(|options| {
            Arc::new(
                lance_io::object_store::StorageOptionsAccessor::with_static_options(
                    options.clone(),
                ),
            )
        }),
        ..Default::default()
    };
    let measure = |label: &str, started: Instant| {
        eprintln!(
            "{label:58} {:8.1} ms {:5} requests {:10.1} KB",
            started.elapsed().as_secs_f64() * 1000.0,
            counters.requests.swap(0, Ordering::Relaxed),
            counters.bytes.swap(0, Ordering::Relaxed) as f64 / 1024.0
        );
    };
    let write = |root: &str, options: Option<&std::collections::HashMap<String, String>>| {
        let nodes = batches.clone();
        let edges = edges.clone();
        let details = details.clone();
        let schema = Arc::clone(&schema);
        let edge_schema = Arc::clone(&edge_schema);
        let params = || WriteParams {
            store_params: Some(store(options)),
            ..Default::default()
        };
        let root = root.to_owned();
        runtime.block_on(async move {
            let started = Instant::now();
            let mut dataset = Dataset::write(
                RecordBatchIterator::new(nodes.into_iter().map(Ok), schema),
                &format!("{root}/nodes.lance"),
                Some(params()),
            )
            .await
            .unwrap();
            for (column, kind) in [
                ("entity_key", IndexType::BTree),
                ("name", IndexType::BTree),
                ("path", IndexType::BTree),
                ("label", IndexType::Bitmap),
            ] {
                dataset
                    .create_index(&[column], kind, None, &ScalarIndexParams::default(), true)
                    .await
                    .unwrap();
            }
            let mut dataset = Dataset::write(
                RecordBatchIterator::new([Ok(edges)], edge_schema),
                &format!("{root}/edges.lance"),
                Some(params()),
            )
            .await
            .unwrap();
            for (column, kind) in [
                ("source", IndexType::BTree),
                ("target", IndexType::BTree),
                ("kind", IndexType::Bitmap),
            ] {
                dataset
                    .create_index(&[column], kind, None, &ScalarIndexParams::default(), true)
                    .await
                    .unwrap();
            }
            if let Some((batches, schema)) = details {
                let mut dataset = Dataset::write(
                    RecordBatchIterator::new(batches.into_iter().map(Ok), schema),
                    &format!("{root}/details.lance"),
                    Some(params()),
                )
                .await
                .unwrap();
                dataset
                    .create_index(
                        &["entity_key"],
                        IndexType::BTree,
                        None,
                        &ScalarIndexParams::default(),
                        true,
                    )
                    .await
                    .unwrap();
            }
            started.elapsed()
        })
    };
    let elapsed = write(&local, None);
    counters.requests.store(0, Ordering::Relaxed);
    counters.bytes.store(0, Ordering::Relaxed);
    eprintln!(
        "lance write and index: {:.1} s (export {:.1} MB)",
        elapsed.as_secs_f64(),
        directory_bytes(export) as f64 / 1048576.0
    );
    for dataset in ["nodes.lance", "edges.lance"] {
        let root = temporary.path().join(dataset);
        let parts = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let bytes = if entry.metadata().unwrap().is_dir() {
                    directory_bytes(&entry.path())
                } else {
                    entry.metadata().unwrap().len()
                };
                format!(
                    "{} {:.1} MB",
                    entry.file_name().to_string_lossy(),
                    bytes as f64 / 1048576.0
                )
            })
            .collect::<Vec<_>>();
        eprintln!(
            "  {dataset}: {:.1} MB ({})",
            directory_bytes(&root) as f64 / 1048576.0,
            parts.join(", ")
        );
    }
    if details.is_some() {
        eprintln!(
            "  details.lance: {:.1} MB",
            directory_bytes(&temporary.path().join("details.lance")) as f64 / 1048576.0
        );
    }
    runtime.block_on(async {
        for name in ["nodes.lance", "edges.lance"] {
            let dataset = Dataset::open(&format!("{local}/{name}")).await.unwrap();
            let indices = dataset.load_indices().await.unwrap();
            let sizes = indices
                .iter()
                .map(|index| {
                    let path = temporary
                        .path()
                        .join(name)
                        .join("_indices")
                        .join(index.uuid.to_string());
                    format!(
                        "{} {:.1} MB",
                        index.name,
                        directory_bytes(&path) as f64 / 1048576.0
                    )
                })
                .collect::<Vec<_>>();
            eprintln!("  {name} indexes: {}", sizes.join(", "));
        }
    });
    let remote = s3.as_ref().map(|(root, options)| {
        let elapsed = write(root, Some(options));
        counters.requests.store(0, Ordering::Relaxed);
        counters.bytes.store(0, Ordering::Relaxed);
        eprintln!("s3 write and index: {:.1} s", elapsed.as_secs_f64());
        (root.clone(), options.clone())
    });

    let (root, options) = match &remote {
        Some((root, options)) => (root.clone(), Some(options.clone())),
        None => (local.clone(), None),
    };
    eprintln!(
        "== reads from {}",
        if remote.is_some() {
            "S3 (MinIO)"
        } else {
            "local disk"
        }
    );
    runtime.block_on(async {
        let started = Instant::now();
        let nodes = DatasetBuilder::from_uri(format!("{root}/nodes.lance"))
            .with_store_params(store(options.as_ref()))
            .load()
            .await
            .unwrap();
        let edges = DatasetBuilder::from_uri(format!("{root}/edges.lance"))
            .with_store_params(store(options.as_ref()))
            .load()
            .await
            .unwrap();
        measure("open nodes and edges", started);

        // The same anchor as the Icebug benchmark: the most called function.
        let started = Instant::now();
        let calls = collect(&edges, "kind = 'CALLS'", &["target"], None).await;
        let mut counts = BTreeMap::<String, usize>::new();
        for target in column_strings(&calls, "target") {
            *counts.entry(target).or_default() += 1;
        }
        let key = counts
            .into_iter()
            .max_by_key(|(key, count)| (*count, std::cmp::Reverse(key.clone())))
            .unwrap()
            .0;
        measure("most called function (CALLS scan, setup)", started);
        let name = column_strings(
            &collect(&nodes, &format!("entity_key = '{key}'"), &["name"], None).await,
            "name",
        )[0]
        .clone();
        counters.requests.store(0, Ordering::Relaxed);
        counters.bytes.store(0, Ordering::Relaxed);
        for round in 0..2 {
            eprintln!("-- round {round}");
            let started = Instant::now();
            let count = nodes
                .count_rows(Some("label = 'Function'".to_owned()))
                .await
                .unwrap();
            measure(&format!("count Function ({count})"), started);
            let started = Instant::now();
            let rows = collect(
                &nodes,
                &format!("entity_key = '{key}'"),
                &["name", "path", "start_line"],
                None,
            )
            .await;
            measure(
                &format!(
                    "definition by key ({} rows)",
                    rows.iter().map(RecordBatch::num_rows).sum::<usize>()
                ),
                started,
            );
            let started = Instant::now();
            let rows = collect(
                &nodes,
                &format!("label = 'Function' AND name = '{name}'"),
                &["entity_key", "path"],
                Some(20),
            )
            .await;
            measure(
                &format!(
                    "definition by name ({} rows)",
                    rows.iter().map(RecordBatch::num_rows).sum::<usize>()
                ),
                started,
            );
            let started = Instant::now();
            let callers = column_strings(
                &collect(
                    &edges,
                    &format!("target = '{key}' AND kind = 'CALLS'"),
                    &["source"],
                    None,
                )
                .await,
                "source",
            )
            .into_iter()
            .collect::<BTreeSet<_>>();
            let rows = collect(
                &nodes,
                &format!("entity_key IN ({})", quoted(&callers)),
                &["name", "path", "start_line"],
                None,
            )
            .await;
            measure(
                &format!(
                    "direct callers ({} rows)",
                    rows.iter().map(RecordBatch::num_rows).sum::<usize>()
                ),
                started,
            );
            let started = Instant::now();
            let mut seen = BTreeSet::from([key.clone()]);
            let mut frontier = BTreeSet::from([key.clone()]);
            for _ in 0..3 {
                let next = column_strings(
                    &collect(
                        &edges,
                        &format!(
                            "target IN ({}) AND kind IN ('CALLS','REFERENCES')",
                            quoted(&frontier)
                        ),
                        &["source"],
                        None,
                    )
                    .await,
                    "source",
                )
                .into_iter()
                .filter(|source| seen.insert(source.clone()))
                .collect::<BTreeSet<_>>();
                if next.is_empty() {
                    break;
                }
                frontier = next;
            }
            seen.remove(&key);
            let rows = collect(
                &nodes,
                &format!("entity_key IN ({})", quoted(&seen)),
                &["name", "path", "start_line"],
                None,
            )
            .await;
            measure(
                &format!(
                    "impact depth 3 ({} rows)",
                    rows.iter().map(RecordBatch::num_rows).sum::<usize>()
                ),
                started,
            );
        }
    });

    // Local incremental: one source file's nodes and edges replaced, the way a FILE write
    // replaces them, then the indexes brought up to date and the fragments compacted.
    runtime.block_on(async {
        let mut nodes = Dataset::open(&format!("{local}/nodes.lance")).await.unwrap();
        let mut edges = Dataset::open(&format!("{local}/edges.lance")).await.unwrap();
        let paths = collect(&nodes, "path IS NOT NULL", &["path"], None).await;
        let paths = column_strings(&paths, "path")
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let before = directory_bytes(&temporary.path().join("nodes.lance"))
            + directory_bytes(&temporary.path().join("edges.lance"));
        let mut total = std::time::Duration::ZERO;
        let rounds = 20;
        for path in paths.iter().step_by(paths.len() / rounds).take(rounds) {
            let filter = format!("path = '{}'", path.replace('\'', "''"));
            let rows: Vec<RecordBatch> = {
                let mut scan = nodes.scan();
                scan.filter(&filter).unwrap();
                scan.try_into_stream().await.unwrap().try_collect().await.unwrap()
            };
            let keys = column_strings(&rows, "entity_key").into_iter().collect::<BTreeSet<_>>();
            let edge_filter = format!("source IN ({})", quoted(&keys));
            let edge_rows: Vec<RecordBatch> = if keys.is_empty() {
                Vec::new()
            } else {
                let mut scan = edges.scan();
                scan.filter(&edge_filter).unwrap();
                scan.try_into_stream().await.unwrap().try_collect().await.unwrap()
            };
            let started = Instant::now();
            nodes.delete(&filter).await.unwrap();
            if !rows.is_empty() {
                let schema = rows[0].schema();
                nodes
                    .append(RecordBatchIterator::new(rows.into_iter().map(Ok), schema), None)
                    .await
                    .unwrap();
            }
            if !keys.is_empty() {
                edges.delete(&edge_filter).await.unwrap();
                if !edge_rows.is_empty() {
                    let schema = edge_rows[0].schema();
                    edges
                        .append(
                            RecordBatchIterator::new(edge_rows.into_iter().map(Ok), schema),
                            None,
                        )
                        .await
                        .unwrap();
                }
            }
            nodes
                .optimize_indices(&lance_index::optimize::OptimizeOptions::append())
                .await
                .unwrap();
            edges
                .optimize_indices(&lance_index::optimize::OptimizeOptions::append())
                .await
                .unwrap();
            total += started.elapsed();
        }
        let after = directory_bytes(&temporary.path().join("nodes.lance"))
            + directory_bytes(&temporary.path().join("edges.lance"));
        eprintln!(
            "incremental: {rounds} single-file replacements, {:.1} ms each (delete, append, delta index); +{:.1} MB on disk",
            total.as_secs_f64() * 1000.0 / rounds as f64,
            (after - before) as f64 / 1048576.0
        );
        let started = Instant::now();
        let key = column_strings(
            &collect(&nodes, "label = 'Function'", &["entity_key"], Some(1)).await,
            "entity_key",
        )[0]
        .clone();
        let _ = collect(&nodes, &format!("entity_key = '{key}'"), &["name"], None).await;
        eprintln!(
            "  key lookup after the replacements: {:.1} ms; fragments nodes {} edges {}",
            started.elapsed().as_secs_f64() * 1000.0,
            nodes.get_fragments().len(),
            edges.get_fragments().len()
        );
        let started = Instant::now();
        for dataset in [&mut nodes, &mut edges] {
            lance::dataset::optimize::compact_files(
                dataset,
                lance::dataset::optimize::CompactionOptions::default(),
                None,
            )
            .await
            .unwrap();
            dataset
                .optimize_indices(&lance_index::optimize::OptimizeOptions::default())
                .await
                .unwrap();
            dataset
                .cleanup_old_versions(chrono::TimeDelta::zero(), Some(true), None)
                .await
                .unwrap();
        }
        let compacted = directory_bytes(&temporary.path().join("nodes.lance"))
            + directory_bytes(&temporary.path().join("edges.lance"));
        eprintln!(
            "  compaction, index merge and cleanup: {:.1} s; {:.1} MB on disk (was {:.1} MB)",
            started.elapsed().as_secs_f64(),
            compacted as f64 / 1048576.0,
            before as f64 / 1048576.0
        );
    });
}
