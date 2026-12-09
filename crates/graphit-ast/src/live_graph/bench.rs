//! Read-latency benchmark over a real local graph copy. Ignored by default:
//! `GRAPHIT_LIVE_BENCH=<graph directory> cargo test -p graphit-ast --lib live_graph::bench -- --ignored --nocapture`
use super::*;
use crate::icebug_query::QueryCatalog;
use graphit_core::file_lock::Cancellation;
use std::time::Instant;

#[test]
#[ignore = "needs GRAPHIT_LIVE_BENCH=<graph directory>"]
fn live_read_latency() {
    let Ok(directory) = std::env::var("GRAPHIT_LIVE_BENCH") else {
        return;
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let original = Arc::new(SnapshotContext::service(Cancellation::default()));
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(Path::new(&directory).join("icebug.json")).unwrap())
            .unwrap();
    let namespace: [u8; 32] =
        serde_json::from_value(manifest["live"]["namespace"].clone()).unwrap();
    let started = Instant::now();
    let graph =
        LiveGraph::open_path_owned(directory.clone().into(), &original, namespace, false).unwrap();
    eprintln!(
        "writer open (catalogue loaded): {:.1} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    let options = QueryOptions {
        buffer_pool_bytes: 256 * 1024 * 1024,
        query_threads: 4,
        max_rows: 1000,
        max_bytes: 4 * 1024 * 1024,
        max_depth: 32,
    };
    let catalog = QueryCatalog::new();
    let handle = runtime.handle().clone();
    // The most called function, so callers and impact return rows.
    let key = graph
        .with_graph(&original, |captured| {
            catalog.execute(
                captured,
                &original,
                &handle,
                "MATCH (n)-[:CALLS]->(a:Function) RETURN a.entity_key, count(n) AS c ORDER BY c DESC LIMIT 1",
                &BTreeMap::new(),
                options,
            )
        })
        .unwrap()
        .unwrap()
        .rows[0][0]["value"]
        .as_str()
        .unwrap()
        .to_owned();
    let queries = [
        "RETURN 1".to_owned(),
        "MATCH (n:Function) RETURN count(n)".to_owned(),
        format!("MATCH (n:Function) WHERE n.entity_key = '{key}' RETURN n.name"),
        format!("MATCH (n) WHERE n.entity_key = '{key}' RETURN n.name LIMIT 1"),
        format!(
            "MATCH (n)-[:CALLS]->(a:Function) WHERE a.entity_key = '{key}' RETURN n.name LIMIT 100"
        ),
        format!(
            "MATCH (n)-[r:CALLS|REFERENCES*1..2]->(a) WHERE a.entity_key = '{key}' \
             RETURN n.name, min(length(r)) AS d LIMIT 100"
        ),
    ];
    let limits =
        graphit_data::GraphNeighborhoodLimits::new(1 << 20, 64, 100_000, 1 << 22, 1 << 30, 1024)
            .unwrap();
    for round in 0..3 {
        for direction in [
            graphit_data::GraphDirection::Incoming,
            graphit_data::GraphDirection::Outgoing,
        ] {
            let started = Instant::now();
            let edges = graph
                .with_graph(&original, |captured| {
                    let anchor = captured
                        .resolve_node(
                            "Function",
                            graphit_data::GraphAnchorKey::String(&key),
                            limits,
                        )
                        .unwrap();
                    let resolved = started.elapsed().as_secs_f64() * 1000.0;
                    let page = captured
                        .neighborhood_graph_at(
                            &anchor,
                            graphit_data::GraphNeighborhoodRequest {
                                anchor_label: "Function",
                                anchor_key: graphit_data::GraphAnchorKey::String(&key),
                                relationship: Some("CALLS"),
                                other_label: None,
                                direction: Some(direction),
                                limit: 200,
                                cursor: None,
                            },
                            limits,
                        )
                        .unwrap();
                    (resolved, page.edges().len())
                })
                .unwrap();
            eprintln!(
                "round {round} neighborhood {direction:?}: resolve {:.1} ms total {:.1} ms edges {}",
                edges.0,
                started.elapsed().as_secs_f64() * 1000.0,
                edges.1
            );
        }
    }
    for round in 0..3 {
        for (label, depth, direction) in [
            (Some("Function"), 1, graphit_data::GraphDirection::Incoming),
            (None, 1, graphit_data::GraphDirection::Incoming),
            (None, 1, graphit_data::GraphDirection::Outgoing),
            (None, 3, graphit_data::GraphDirection::Incoming),
        ] {
            let started = Instant::now();
            let reached = graph
                .with_graph(&original, |captured| {
                    captured.reach(graphit_data::GraphReachRequest {
                        anchor_label: label,
                        anchor_key: &key,
                        relationships: &["CALLS", "REFERENCES"],
                        direction,
                        depth,
                        limit: 200,
                        properties: &["name", "file_path", "start_line"],
                    })
                })
                .unwrap()
                .unwrap();
            eprintln!(
                "round {round} reach {label:?} depth {depth} {direction:?}: {:.1} ms nodes {} truncated {}",
                started.elapsed().as_secs_f64() * 1000.0,
                reached.nodes.len(),
                reached.truncated
            );
        }
    }
    // Successive revisions of an incrementally written graph: each capture after the first
    // takes the footers and CSRs it already read from the carry.
    let carry = Arc::new(graphit_data::CaptureCarry::default());
    for round in 0..3 {
        let started = Instant::now();
        let config =
            graphit_core::config::ConfigSnapshot::new(&graphit_core::brand::Brand::default(), [])
                .unwrap();
        let policy = graphit_data::LocalGraphPolicy::resolve(&config, &original).unwrap();
        let captured = graphit_data::CapturedLocalGraph::capture_generated_carrying(
            Path::new(&directory),
            Arc::clone(&original),
            policy,
            &carry,
        )
        .unwrap();
        let capture = started.elapsed().as_secs_f64() * 1000.0;
        let reached = captured
            .reach(graphit_data::GraphReachRequest {
                anchor_label: Some("Function"),
                anchor_key: &key,
                relationships: &["CALLS", "REFERENCES"],
                direction: graphit_data::GraphDirection::Incoming,
                depth: 3,
                limit: 200,
                properties: &["name", "file_path", "start_line"],
            })
            .unwrap();
        eprintln!(
            "revision {round}: capture {capture:.1} ms, first reach {:.1} ms, nodes {}",
            started.elapsed().as_secs_f64() * 1000.0 - capture,
            reached.nodes.len()
        );
    }
    // One incremental write: the publication rewrites one catalogue bucket, and the next
    // capture parses the readers' manifest only.
    // The first write after open also builds the writer's lookup index; later ones do not.
    for write in 0..3 {
        let removed = graph.files(&original).unwrap().pop().unwrap().path;
        let started = Instant::now();
        graph.remove_file(&removed, &original).unwrap();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        graph.with_graph(&original, |_| ()).unwrap();
        eprintln!(
            "incremental write {write}: {elapsed:.1} ms, next capture {:.1} ms, manifest {} bytes",
            started.elapsed().as_secs_f64() * 1000.0,
            std::fs::metadata(Path::new(&directory).join("icebug.json"))
                .unwrap()
                .len()
        );
    }
    for round in 0..2 {
        for query in &queries {
            let started = Instant::now();
            let mut capture = 0.0;
            let rows = graph
                .with_graph(&original, |captured| {
                    capture = started.elapsed().as_secs_f64() * 1000.0;
                    catalog.execute(
                        captured,
                        &original,
                        &handle,
                        query,
                        &BTreeMap::new(),
                        options,
                    )
                })
                .unwrap()
                .map(|result| result.rows.len());
            eprintln!(
                "round {round} capture {capture:8.1} ms total {:8.1} ms rows {rows:?}  {}",
                started.elapsed().as_secs_f64() * 1000.0,
                &query[..query.len().min(70)]
            );
        }
    }
}
