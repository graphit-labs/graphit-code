//! Own-text projections: each embedded entity sends only text no other vector holds.
//!
//! A FILE's prepared rows carry each entity's full extent. Nested entities would
//! repeat their text in every ancestor's vector, so the projection of an embedded
//! entity becomes its extent minus the extents of its embedded descendants, each
//! replaced by a stub: the child's doc summary (first line of its leading doc
//! comment, or a Python docstring) and the child's first line. Leading doc
//! comments and attributes directly above an entity belong to that entity.
//! Members (fields, variables, enum members), single-line nested entities,
//! children that start before their parent's name ends (`typedef enum {…} T;`)
//! and data-format leaves stay inline in their parent and get no vector of their own;
//! top-level comments and data-format leaves that no entity covers are merged
//! into one vector per contiguous run. Entities sharing one extent (several
//! labels or data keys of the same code) share one input, which the embedding
//! request sends once. The result depends only on the FILE text and the entity
//! extents, so identical text always yields identical inputs.

use super::*;
use arrow_array::BooleanArray;

/// One entity of a FILE: byte extent, end of its name, graph label and profile
/// language.
#[derive(Clone, Copy, Debug)]
pub struct OwnTextEntity<'a> {
    pub start: usize,
    pub end: usize,
    /// End of the entity's name (at most `end`). The text up to it stays verbatim
    /// in the entity's input, so a child that starts before it stays inline.
    pub name_end: usize,
    pub kind: &'a str,
    pub language: &'a str,
}

/// Labels that describe a member of their container rather than a unit of code.
/// Nested members stay inline in the container's text.
const MEMBERS: &[&str] = &[
    "Arg",
    "Attribute",
    "Column",
    "Comment",
    "Condition",
    "Constant",
    "Constraint",
    "Cursor",
    "EnumMember",
    "EnumValue",
    "EnvVar",
    "Exception",
    "Field",
    "FileDescription",
    "GraphQLField",
    "Index",
    "Instruction",
    "Local",
    "MessageField",
    "Oneof",
    "Output",
    "Prop",
    "Property",
    "Sequence",
    "Slot",
    "Synonym",
    "TypeSignature",
    "Val",
    "Var",
    "Variable",
];

fn data_like(entity: &OwnTextEntity<'_>) -> bool {
    matches!(entity.language, "json" | "yaml" | "toml" | "xml" | "html")
        || matches!(entity.kind, "Element" | "Text")
}

/// Line prefixes that attach a comment or attribute line to the entity below it.
fn attachment_markers(language: &str) -> &'static [&'static str] {
    match language {
        "rust" => &["//", "/*", "*", "#[", "#!["],
        "python" => &["#", "@"],
        "javascript" | "typescript" | "tsx" | "java" | "kotlin" | "scala" | "dart" | "groovy"
        | "swift" | "svelte" | "vue" => &["//", "/*", "*", "@"],
        "php" => &["//", "/*", "*", "#"],
        "csharp" => &["//", "/*", "*", "["],
        "c" | "cpp" | "objc" | "go" | "zig" | "protobuf" | "css" => &["//", "/*", "*"],
        "ruby" | "bash" | "r" | "elixir" | "julia" | "yaml" | "toml" | "dockerfile" | "graphql" => {
            &["#"]
        }
        "hcl" => &["#", "//", "/*", "*"],
        "sql" | "plsql" | "postgresql" | "tsql" | "db2" | "plpgsql" | "lua" => &["--", "/*", "*"],
        "haskell" => &["--", "{-"],
        "clojure" => &[";"],
        "xml" | "html" => &["<!--"],
        "cobol85" => &["*>"],
        _ => &["//", "#", "--", "/*", "*", ";"],
    }
}

fn attachment_line(line: &str, language: &str) -> bool {
    let line = line.trim();
    !line.is_empty()
        && (attachment_markers(language)
            .iter()
            .any(|marker| line.starts_with(marker))
            || line.ends_with("*/")
            || line.ends_with("-->"))
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |index| at + index)
}

struct Node {
    parent: Option<usize>,
    /// Start of the entity's own span: its first attached leading line, or its start.
    lead: usize,
    embedded: bool,
}

/// Plan the model input of every entity of one FILE, in input order. `None`
/// means the entity has no vector: its text lives in another entity's input.
/// Extents must lie on character boundaries of `source`.
pub fn own_text_projections(source: &str, entities: &[OwnTextEntity<'_>]) -> Vec<Option<String>> {
    let valid = |e: &OwnTextEntity<'_>| {
        e.start < e.end
            && e.end <= source.len()
            && source.is_char_boundary(e.start)
            && source.is_char_boundary(e.end)
    };
    if !entities.iter().all(valid) {
        return entities
            .iter()
            .map(|e| source.get(e.start..e.end).map(str::to_owned))
            .collect();
    }
    // Outer entities first; equal extents keep input order.
    let mut order = (0..entities.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| {
        let (x, y) = (&entities[a], &entities[b]);
        x.start
            .cmp(&y.start)
            .then(y.end.cmp(&x.end))
            .then(a.cmp(&b))
    });
    let mut nodes = entities
        .iter()
        .map(|e| Node {
            parent: None,
            lead: e.start,
            embedded: false,
        })
        .collect::<Vec<_>>();
    let mut stack: Vec<usize> = Vec::new();
    for &index in &order {
        while let Some(&top) = stack.last() {
            if entities[index].end <= entities[top].end && entities[index].start < entities[top].end
            {
                break;
            }
            stack.pop();
        }
        nodes[index].parent = stack.last().copied();
        stack.push(index);
    }
    let mut has_children = vec![false; entities.len()];
    for (index, node) in nodes.iter().enumerate() {
        if let Some(parent) = node.parent
            && entities[index].kind != "Comment"
        {
            has_children[parent] = true;
        }
    }
    // Leading comments and attributes: whole lines directly above the entity,
    // after the end of any earlier non-comment entity and inside its parent.
    let mut ends = entities
        .iter()
        .filter(|e| e.kind != "Comment")
        .map(|e| e.end)
        .collect::<Vec<_>>();
    ends.sort_unstable();
    for (index, entity) in entities.iter().enumerate() {
        if entity.kind == "Comment" {
            continue;
        }
        let first = line_start(source, entity.start);
        if !source[first..entity.start].trim().is_empty() {
            continue;
        }
        let previous = ends.partition_point(|&end| end <= entity.start);
        let mut floor = if previous == 0 { 0 } else { ends[previous - 1] };
        if let Some(parent) = nodes[index].parent {
            floor = floor.max(entities[parent].start);
        }
        let mut cursor = first;
        while cursor > 0 {
            let above = line_start(source, cursor - 1);
            if above < floor || !attachment_line(&source[above..cursor - 1], entity.language) {
                break;
            }
            nodes[index].lead = above;
            cursor = above;
        }
    }
    // The latest name end among entities sharing an extent: their shared input
    // keeps the text up to every one of their names verbatim.
    let mut name_ends = HashMap::<(usize, usize), usize>::new();
    for entity in entities {
        let end = name_ends.entry((entity.start, entity.end)).or_default();
        *end = (*end).max(entity.name_end);
    }
    let name_end = |entity: &OwnTextEntity<'_>| name_ends[&(entity.start, entity.end)];
    let mut owner = vec![None; entities.len()];
    // An entity with its parent's exact extent (another label or data key of the
    // same code) shares the parent's input instead of nesting in it.
    let mut twin = vec![None; entities.len()];
    for &index in &order {
        let entity = &entities[index];
        let duplicate = nodes[index].parent.is_some_and(|parent| {
            entities[parent].start == entity.start && entities[parent].end == entity.end
        });
        if duplicate {
            twin[index] = nodes[index].parent;
        }
        owner[index] = nodes[index].parent.and_then(|parent| {
            if nodes[parent].embedded {
                Some(parent)
            } else {
                owner[parent]
            }
        });
        let nested = owner[index].is_some();
        let multiline = source[entity.start..entity.end].trim_end().contains('\n');
        let before_name =
            owner[index].is_some_and(|owner| entity.start < name_end(&entities[owner]));
        nodes[index].embedded = !duplicate
            && !before_name
            && entity.kind != "Comment"
            && (!nested || multiline)
            && if data_like(entity) {
                has_children[index]
            } else {
                !nested || !MEMBERS.contains(&entity.kind)
            };
    }
    // Comments inside an embedded entity or attached to one are already covered.
    let mut covered_ranges = nodes
        .iter()
        .zip(entities)
        .filter(|(node, _)| node.embedded)
        .map(|(node, entity)| (node.lead, entity.end))
        .collect::<Vec<_>>();
    covered_ranges.sort_unstable();
    // Embedded spans nest or are disjoint, so the latest span starting at or
    // before `start` that still reaches `end` decides; scan back over its siblings.
    let covered = |start: usize, end: usize| {
        let at = covered_ranges.partition_point(|&(lead, _)| lead <= start);
        covered_ranges[..at]
            .iter()
            .rev()
            .any(|&(_, stop)| end <= stop)
    };
    let mut result = vec![None; entities.len()];
    // Remaining top-level comments and data leaves form runs: the first entity of
    // a run carries everything from its start to the run's last end.
    let mut run: Option<(usize, usize)> = None;
    let finish = |run: Option<(usize, usize)>, result: &mut Vec<Option<String>>| {
        if let Some((carrier, end)) = run {
            result[carrier] = Some(source[entities[carrier].start..end].to_owned());
        }
    };
    for &index in &order {
        let entity = &entities[index];
        let candidate = !nodes[index].embedded
            && owner[index].is_none()
            && (entity.kind == "Comment" || data_like(entity))
            && !covered(entity.start, entity.end);
        if candidate {
            // Entities are visited by start, so an embedded entity between two
            // members has already closed the run.
            run = Some(match run {
                Some((carrier, end)) => (carrier, end.max(entity.end)),
                None => (index, entity.end),
            });
        } else if nodes[index].embedded {
            finish(run.take(), &mut result);
        }
    }
    finish(run, &mut result);
    let mut children = vec![Vec::new(); entities.len()];
    for (index, node) in nodes.iter().enumerate() {
        if node.embedded
            && let Some(parent) = owner[index]
        {
            children[parent].push(index);
        }
    }
    for (index, entity) in entities.iter().enumerate() {
        if !nodes[index].embedded {
            continue;
        }
        let children = &mut children[index];
        children.sort_by_key(|&child| nodes[child].lead);
        let mut text = String::new();
        let mut cursor = nodes[index].lead;
        for &child in children.iter() {
            let lead = nodes[child].lead.max(cursor);
            text.push_str(&source[cursor..lead]);
            text.push_str(&stub(source, &entities[child], nodes[child].lead));
            cursor = entities[child].end.max(cursor);
        }
        text.push_str(&source[cursor..entity.end]);
        result[index] = Some(text);
    }
    // Outer entities first, so a twin of a twin finds the text already shared.
    for &index in &order {
        if let Some(parent) = twin[index] {
            result[index] = result[parent].clone();
        }
    }
    result
}

/// A child's place in its parent: its doc summary and its first line.
fn stub(source: &str, entity: &OwnTextEntity<'_>, lead: usize) -> String {
    let mut text = String::new();
    let line = line_start(source, entity.start);
    let indent = &source[line..entity.start];
    let indent = if indent.trim().is_empty() { indent } else { "" };
    if lead < entity.start {
        let summary = source[lead..line]
            .lines()
            .find(|line| line.chars().any(char::is_alphanumeric) && !attribute(line));
        if let Some(summary) = summary {
            text.push_str(summary);
            text.push('\n');
        }
        text.push_str(indent);
    }
    let first_end = line_end(source, entity.start).min(entity.end);
    text.push_str(&source[entity.start..first_end]);
    if first_end < entity.end {
        // A docstring opening the body summarizes the entity too (Python).
        let rest = &source[first_end..entity.end];
        if let Some(doc) = rest.lines().find(|line| !line.trim().is_empty())
            && ["\"\"\"", "'''", "r\"\"\""]
                .iter()
                .any(|quote| doc.trim_start().starts_with(quote))
        {
            text.push('\n');
            text.push_str(doc);
        }
        text.push_str(" …");
    }
    text
}

fn attribute(line: &str) -> bool {
    let line = line.trim_start();
    ["#[", "#![", "@", "["]
        .iter()
        .any(|prefix| line.starts_with(prefix))
}

/// Replace a prepared FILE batch's projections with own-text inputs and drop the
/// rows that get no vector. The text is the FILE's Raw/physical Source.
pub(crate) fn apply(
    batch: RecordBatch,
    source: &str,
    original: &SnapshotContext,
) -> Result<RecordBatch, NativeNnError> {
    Ok(apply_with_mask(batch, source, original)?.0)
}

/// [`apply`], also returning which input rows were kept (`None`: all of them).
pub(crate) fn apply_with_mask(
    batch: RecordBatch,
    source: &str,
    original: &SnapshotContext,
) -> Result<(RecordBatch, Option<Vec<bool>>), NativeNnError> {
    check(original)?;
    if batch.num_rows() == 0 {
        return Ok((batch, None));
    }
    let kinds = column::<StringArray>(&batch, "kind")?;
    let languages = column::<StringArray>(&batch, "language")?;
    let extents = column::<StructArray>(&batch, "extent")?;
    let anchors = column::<StructArray>(&batch, "name_anchor")?;
    let projections = column::<StringArray>(&batch, "projection")?;
    let mut entities = Vec::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        let extent = read_extent(extents, row)?;
        let start = usize::try_from(extent.start).map_err(|_| NativeNnError::Representation)?;
        let end = usize::try_from(extent.end).map_err(|_| NativeNnError::Representation)?;
        if source.get(start..end) != Some(projections.value(row)) {
            // Extents are not in this Source's coordinates: keep the parser text.
            return Ok((batch, None));
        }
        let name = read_range(anchors, row)?;
        let name_end = usize::try_from(name.end)
            .map_err(|_| NativeNnError::Representation)?
            .clamp(start, end);
        entities.push(OwnTextEntity {
            start,
            end,
            name_end,
            kind: kinds.value(row),
            language: languages.value(row),
        });
    }
    check(original)?;
    let planned = own_text_projections(source, &entities);
    check(original)?;
    let mask = planned.iter().map(Option::is_some).collect::<Vec<_>>();
    let keep = BooleanArray::from(mask.clone());
    let texts = planned
        .iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut hashes = FixedSizeBinaryBuilder::with_capacity(texts.len(), 32);
    for text in &texts {
        hashes
            .append_value(digest(text.as_bytes(), original)?)
            .map_err(NativeNnError::Arrow)?;
    }
    let filtered =
        arrow_select::filter::filter_record_batch(&batch, &keep).map_err(NativeNnError::Arrow)?;
    let schema = filtered.schema();
    let mut columns = filtered.columns().to_vec();
    columns[schema
        .index_of("projection")
        .map_err(NativeNnError::Arrow)?] = Arc::new(StringArray::from(texts));
    columns[schema
        .index_of("projection_sha256")
        .map_err(NativeNnError::Arrow)?] = Arc::new(hashes.finish());
    let batch = RecordBatch::try_new(schema, columns).map_err(NativeNnError::Arrow)?;
    Ok((batch, Some(mask)))
}

#[cfg(test)]
#[path = "native_nn_own_text_tests.rs"]
mod tests;
