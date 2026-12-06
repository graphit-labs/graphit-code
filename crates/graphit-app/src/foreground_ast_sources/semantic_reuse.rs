//! Reuse embeddings by content: the corpus's vectors for the same projection text.
//!
//! The model input is the projection text verbatim with the CodeDocument role, so
//! within one vector space the sha256 of the projection identifies the input. A
//! moved, renamed or duplicated entity, or an unchanged one in an edited FILE,
//! reuses the vectors of any row with that text, whatever its path or identity.
use super::*;
use graphit_data::lance_branch_store::Expr;
use lance::deps::datafusion::common::ScalarValue;

#[derive(Clone)]
pub(super) struct FileEmbedding {
    pub generation: Option<u64>,
    /// One vector per window of the projection.
    pub vectors: Vec<Vec<f32>>,
}

pub(super) type ContentKey = [u8; 32];

/// Hashes per corpus predicate; a FILE rarely has more pending projections.
const HASHES_PER_SCAN: usize = 256;

/// Vectors in `model`'s space for any of `wanted` projection hashes.
pub(super) async fn content_embeddings(
    snapshot: &BranchSnapshot,
    wanted: &BTreeSet<ContentKey>,
    model: &graphit_ast::native_nn::NativeNnModel<'_>,
    original: &Arc<SnapshotContext>,
) -> io::Result<HashMap<ContentKey, FileEmbedding>> {
    let mut found = HashMap::new();
    // A new model/config is a fresh inference, not a conversion of old vectors.
    let fields = graphit_ast::corpus::vector_fields(model)?;
    if wanted.is_empty()
        || snapshot.schema().field_with_name("vector").ok() != Some(fields.field(0))
    {
        return Ok(found);
    }
    let wanted = wanted.iter().collect::<Vec<_>>();
    for hashes in wanted.chunks(HASHES_PER_SCAN) {
        original.check()?;
        let list = hashes
            .iter()
            .map(|hash| lit(ScalarValue::FixedSizeBinary(32, Some(hash.to_vec()))))
            .collect::<Vec<Expr>>();
        let mut scanner = snapshot.scan();
        scanner.filter_expr(
            col("projection_sha256")
                .in_list(list, false)
                .and(graphit_ast::corpus::vector_filter(model)),
        );
        let mut stream = scanner.try_into_stream().await.map_err(err)?;
        while let Some(batch) = stream.try_next().await.map_err(err)? {
            original.check()?;
            let batch = graphit_ast::corpus::vectors(&batch, model, original)?;
            let column = |name: &str| batch.column_by_name(name).ok_or(io::ErrorKind::InvalidData);
            let hash = column("projection_sha256")?
                .as_any()
                .downcast_ref::<FixedSizeBinaryArray>()
                .ok_or(io::ErrorKind::InvalidData)?;
            let generation = column("model_generation")?
                .as_any()
                .downcast_ref::<UInt64Array>()
                .ok_or(io::ErrorKind::InvalidData)?;
            let lists = column("vector")?
                .as_any()
                .downcast_ref::<ListArray>()
                .ok_or(io::ErrorKind::InvalidData)?;
            for row in 0..batch.num_rows() {
                original.check()?;
                let key: ContentKey = hash.value(row).try_into().map_err(err)?;
                if found.contains_key(&key) {
                    continue;
                }
                let windows = lists.value(row);
                let windows = windows
                    .as_any()
                    .downcast_ref::<FixedSizeListArray>()
                    .ok_or(io::ErrorKind::InvalidData)?;
                let mut vectors = Vec::with_capacity(windows.len());
                for window in 0..windows.len() {
                    let values = windows.value(window);
                    let values = values
                        .as_any()
                        .downcast_ref::<Float32Array>()
                        .ok_or(io::ErrorKind::InvalidData)?;
                    vectors.push(values.values().to_vec());
                }
                found.insert(
                    key,
                    FileEmbedding {
                        generation: (!generation.is_null(row)).then(|| generation.value(row)),
                        vectors,
                    },
                );
            }
        }
    }
    original.check()?;
    Ok(found)
}
