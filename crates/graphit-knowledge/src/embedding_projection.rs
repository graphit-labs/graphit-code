//! Canonical Document inputs derived from one captured Knowledge corpus.
//!
//! These observations do not authorize Models, reads, writes or publication.
//! The caller keeps the original admissions and consumes the same Data capture.

use graphit_core::file_io::SnapshotContext;
use graphit_data::knowledge_embeddings::{
    KnowledgeEmbeddingCapture, KnowledgeEmbeddingIdentity, KnowledgeEmbeddingInput,
};
use graphit_data::knowledge_index::KnowledgeDocument;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::TryReserveError,
    error::Error,
    fmt,
    io::{self, Write},
    num::NonZeroU32,
};

/// One vector per section chunk: a document is never one oversized input.
pub const KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE: &str = "knowledge-section-chunks-v1";

/// Bytes per chunk text. Below every provider window Graphit uses (8192 bytes
/// or the Broker's `max_input_bytes`); a smaller window splits a chunk and pools
/// its vectors, so chunks and their anchors do not depend on the provider.
pub const KNOWLEDGE_CHUNK_BYTES: usize = 4096;

/// Bytes of the "title › heading" context line that opens a chunk.
const CONTEXT_BYTES: usize = 256;

#[derive(Debug)]
pub enum KnowledgeEmbeddingProjectionError {
    Request(io::Error),
    Serialization(serde_json::Error),
    Document(crate::document::DocumentParseError),
    InvalidDimensions,
    InvalidRecipe,
    ConstructionOverflow,
    Allocation(TryReserveError),
}
impl fmt::Display for KnowledgeEmbeddingProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions => f.write_str("invalid Knowledge embedding dimensions"),
            Self::InvalidRecipe => f.write_str("invalid Knowledge document embedding recipe"),
            Self::ConstructionOverflow => f.write_str("Knowledge embedding input length overflow"),
            _ => f.write_str("Knowledge embedding projection failed"),
        }
    }
}
impl Error for KnowledgeEmbeddingProjectionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Request(error) => Some(error),
            Self::Serialization(error) => Some(error),
            Self::Document(error) => Some(error),
            Self::Allocation(error) => Some(error),
            _ => None,
        }
    }
}
impl From<io::Error> for KnowledgeEmbeddingProjectionError {
    fn from(error: io::Error) -> Self {
        Self::Request(error)
    }
}
impl From<serde_json::Error> for KnowledgeEmbeddingProjectionError {
    fn from(error: serde_json::Error) -> Self {
        Self::Serialization(error)
    }
}
impl From<TryReserveError> for KnowledgeEmbeddingProjectionError {
    fn from(error: TryReserveError) -> Self {
        Self::Allocation(error)
    }
}

/// One embedding input of a document: a section, or a paragraph-aligned part of
/// a long one, opened by its document context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnowledgeChunk {
    /// Anchor of the section heading (GitHub style), `None` before the first heading.
    pub anchor: Option<String>,
    pub text: String,
}

pub struct ProjectedKnowledgeDocument<'a> {
    slug: &'a str,
    chunks: Vec<KnowledgeChunk>,
    input_fingerprint: [u8; 32],
    pending: bool,
}
impl ProjectedKnowledgeDocument<'_> {
    pub fn slug(&self) -> &str {
        self.slug
    }
    pub fn chunks(&self) -> &[KnowledgeChunk] {
        &self.chunks
    }
    pub fn input_fingerprint(&self) -> [u8; 32] {
        self.input_fingerprint
    }
    pub fn is_pending(&self) -> bool {
        self.pending
    }
    /// Consume the projected inputs so the caller can move them into Models.
    pub fn into_chunks(self) -> Vec<KnowledgeChunk> {
        self.chunks
    }
}
impl fmt::Debug for ProjectedKnowledgeDocument<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectedKnowledgeDocument")
            .field("chunks", &self.chunks.len())
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

pub struct KnowledgeEmbeddingProjection<'a> {
    capture: &'a KnowledgeEmbeddingCapture,
    identity: KnowledgeEmbeddingIdentity,
    documents: Vec<ProjectedKnowledgeDocument<'a>>,
}
impl<'a> KnowledgeEmbeddingProjection<'a> {
    pub fn capture(&self) -> &'a KnowledgeEmbeddingCapture {
        self.capture
    }
    pub fn identity(&self) -> &KnowledgeEmbeddingIdentity {
        &self.identity
    }
    pub fn documents(&self) -> &[ProjectedKnowledgeDocument<'a>] {
        &self.documents
    }
    pub fn into_documents(self) -> Vec<ProjectedKnowledgeDocument<'a>> {
        self.documents
    }
    pub fn pending_documents(&self) -> impl Iterator<Item = &ProjectedKnowledgeDocument<'a>> {
        self.documents.iter().filter(|document| document.pending)
    }
    pub fn current_inputs(&self) -> impl Iterator<Item = KnowledgeEmbeddingInput<'_>> {
        self.documents
            .iter()
            .map(|document| KnowledgeEmbeddingInput {
                slug: document.slug,
                input_fingerprint: document.input_fingerprint,
            })
    }
}
impl fmt::Debug for KnowledgeEmbeddingProjection<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnowledgeEmbeddingProjection")
            .field("dimensions", &self.identity.dimensions())
            .field("documents", &self.documents.len())
            .finish_non_exhaustive()
    }
}

#[derive(Serialize)]
struct DocumentText<'a> {
    recipe: &'static str,
    title: &'a str,
    kind: &'a str,
    description: Option<&'a str>,
    summary: &'a str,
}

/// Split one document into its embedding chunks.
///
/// The body (without navigation) is cut at its headings; a heading with no text
/// of its own joins the next section. A section longer than a chunk is split at
/// paragraph, otherwise line, boundaries. Each chunk opens with its context: the
/// first with the document header (title, kind, description, summary), the rest
/// with "title › heading". Chunks depend only on the document's text.
pub fn document_chunks(
    original: &SnapshotContext,
    document: &KnowledgeDocument,
) -> Result<Vec<KnowledgeChunk>, KnowledgeEmbeddingProjectionError> {
    let body = crate::document::without_document_navigation(original, &document.body)
        .map_err(KnowledgeEmbeddingProjectionError::Document)?;
    let header = serde_json::to_string(&DocumentText {
        recipe: KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE,
        title: &document.title,
        kind: &document.kind,
        description: document.description.as_deref(),
        summary: &document.summary,
    })?;
    original.check()?;
    let mut chunks = Vec::new();
    let mut first = Some(header);
    if first
        .as_ref()
        .is_some_and(|header| header.len() + 1 > KNOWLEDGE_CHUNK_BYTES / 2)
    {
        // A long header is its own chunks rather than crowding the first section.
        let header = first.take().unwrap_or_default();
        for window in graphit_core::embedding_windows::windows(&header, KNOWLEDGE_CHUNK_BYTES) {
            chunks.push(KnowledgeChunk {
                anchor: None,
                text: window.to_owned(),
            });
        }
    }
    for section in sections(&body) {
        original.check()?;
        let text = &body[section.range.clone()];
        let context = |opening: &mut Option<String>| {
            opening.take().unwrap_or_else(|| {
                let mut context = match &section.heading {
                    Some(heading) => format!("{} › {heading}", document.title),
                    None => document.title.clone(),
                };
                truncate(&mut context, CONTEXT_BYTES);
                context
            })
        };
        let opening = context(&mut first);
        let budget = KNOWLEDGE_CHUNK_BYTES - opening.len().max(CONTEXT_BYTES) - 1;
        let mut opening = Some(opening);
        for window in graphit_core::embedding_windows::windows(text, budget) {
            let mut chunk = context(&mut opening);
            chunk.try_reserve_exact(window.len() + 1)?;
            chunk.push('\n');
            chunk.push_str(window);
            chunks.push(KnowledgeChunk {
                anchor: section.anchor.clone(),
                text: chunk,
            });
        }
    }
    if let Some(header) = first {
        chunks.push(KnowledgeChunk {
            anchor: None,
            text: header,
        });
    }
    original.check()?;
    Ok(chunks)
}

/// The anchor of a document's chunk, as a search hit's `best_chunk` names it.
pub fn chunk_anchor(
    original: &SnapshotContext,
    document: &KnowledgeDocument,
    chunk: usize,
) -> Result<Option<String>, KnowledgeEmbeddingProjectionError> {
    Ok(document_chunks(original, document)?
        .into_iter()
        .nth(chunk)
        .and_then(|chunk| chunk.anchor))
}

/// Fill each hit's section anchor from its best chunk in `documents`.
pub fn resolve_section_anchors(
    original: &SnapshotContext,
    hits: &mut [graphit_data::knowledge_search::KnowledgeVectorSearchHit],
    documents: &[KnowledgeDocument],
) -> Result<(), KnowledgeEmbeddingProjectionError> {
    for hit in hits {
        let Some(chunk) = hit.best_chunk else {
            continue;
        };
        if let Some(document) = documents.iter().find(|document| document.slug == hit.slug) {
            hit.section_anchor = chunk_anchor(original, document, chunk)?;
        }
    }
    Ok(())
}

struct Section {
    anchor: Option<String>,
    heading: Option<String>,
    range: std::ops::Range<usize>,
}

/// Body sections at ATX and setext headings, outside code blocks.
fn sections(body: &str) -> Vec<Section> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    let mut open: Option<(usize, usize, String)> = None;
    for (event, range) in
        Parser::new_ext(body, Options::ENABLE_TABLES | Options::ENABLE_WIKILINKS).into_offset_iter()
    {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                open = Some((range.start, range.end, String::new()))
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, _, heading)) = &mut open {
                    heading.push_str(&text);
                }
            }
            Event::End(TagEnd::Heading(_)) => headings.extend(open.take()),
            _ => {}
        }
    }
    let mut used = std::collections::BTreeMap::<String, usize>::new();
    let mut sections = Vec::with_capacity(headings.len() + 1);
    let first = headings.first().map_or(body.len(), |(start, _, _)| *start);
    // Text before the first heading is a section of its own when it says
    // something; markup alone (a rule, blank lines) opens the first heading's.
    let mut lead = 0;
    let says = |text: &str| text.chars().any(char::is_alphanumeric);
    if says(&body[..first]) || (headings.is_empty() && !body.trim().is_empty()) {
        sections.push(Section {
            anchor: None,
            heading: None,
            range: 0..first,
        });
        lead = first;
    }
    let mut pending: Option<Section> = None;
    for (index, (start, end, heading)) in headings.iter().enumerate() {
        let next = headings
            .get(index + 1)
            .map_or(body.len(), |(start, _, _)| *start);
        let anchor = {
            let base = slug(heading);
            let seen = used.entry(base.clone()).or_default();
            let anchor = if *seen == 0 {
                base
            } else {
                format!("{base}-{seen}")
            };
            *seen += 1;
            anchor
        };
        let section = match pending.take() {
            // A heading with no text of its own opens the next section.
            Some(parent) => Section {
                range: parent.range.start..next,
                ..parent
            },
            None => Section {
                anchor: Some(anchor),
                heading: Some(heading.trim().to_owned()),
                range: if index == 0 { lead } else { *start }..next,
            },
        };
        if body[(*end).min(next)..next].trim().is_empty() && index + 1 < headings.len() {
            pending = Some(section);
        } else {
            sections.push(section);
        }
    }
    sections
}

/// GitHub's heading anchor: lowercase, spaces to '-', other punctuation dropped.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .chars()
        .filter_map(|c| match c {
            c if c.is_alphanumeric() || c == '_' || c == '-' => Some(c.to_lowercase().collect()),
            c if c.is_whitespace() => Some("-".to_owned()),
            _ => None,
        })
        .collect::<Vec<String>>()
        .concat()
}

fn truncate(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

/// The Data replacement passes its actual observed old/new bodies under CAS.
/// Only navigation entries are excluded; this never calls Models or a service.
pub fn equivalent_body(
    original: &SnapshotContext,
    old: &str,
    new: &str,
) -> Result<bool, graphit_data::knowledge_index::KnowledgeIndexError> {
    original.check()?;
    if old == new {
        return Ok(true);
    }
    let old = crate::document::without_document_navigation(original, old)
        .map_err(graphit_data::knowledge_index::KnowledgeIndexError::from)?;
    let new = crate::document::without_document_navigation(original, new)
        .map_err(graphit_data::knowledge_index::KnowledgeIndexError::from)?;
    original.check()?;
    Ok(old == new)
}

#[derive(Serialize)]
struct Fingerprint<'a> {
    recipe: &'static str,
    role: &'static str,
    vector_id: [u8; 32],
    dimensions: u32,
    chunks: Vec<&'a str>,
}
struct DigestWriter<'a>(&'a mut Sha256);
impl Write for DigestWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// The fingerprint of one document's current chunks.
pub fn document_fingerprint(
    original: &SnapshotContext,
    document: &KnowledgeDocument,
    identity: &KnowledgeEmbeddingIdentity,
) -> Result<[u8; 32], KnowledgeEmbeddingProjectionError> {
    fingerprint(&document_chunks(original, document)?, identity)
}

/// Fingerprint a document's chunk texts against the selected embedding identity.
pub fn fingerprint(
    chunks: &[KnowledgeChunk],
    identity: &KnowledgeEmbeddingIdentity,
) -> Result<[u8; 32], KnowledgeEmbeddingProjectionError> {
    let mut hash = Sha256::new();
    serde_json::to_writer(
        DigestWriter(&mut hash),
        &Fingerprint {
            recipe: KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE,
            role: "Document",
            vector_id: identity.vector_id(),
            dimensions: identity.dimensions().get(),
            chunks: chunks.iter().map(|chunk| chunk.text.as_str()).collect(),
        },
    )?;
    Ok(hash.finalize().into())
}

/// Project one supplied document batch, keeping the producer capture borrowed.
///
/// The document DTOs are ordinary caller input. The borrow and its lifetime do
/// not prove that those DTOs came from the pin or passed Data's read limits.
/// This pure helper grants no authority and checks no document provenance.
/// The productive consumer supplies batches from Data's authorized private
/// cursor. Context checks do not replace Data's admission, same-Arc, pin, EOF
/// or publication checks. Dimensions and portable vector identity must come from Models.
pub fn prepare_knowledge_embedding_projection<'a>(
    original: &SnapshotContext,
    capture: &'a KnowledgeEmbeddingCapture,
    documents: &'a [KnowledgeDocument],
    vector_id: [u8; 32],
    dimensions: u64,
) -> Result<KnowledgeEmbeddingProjection<'a>, KnowledgeEmbeddingProjectionError> {
    original.check()?;
    let dimensions = u32::try_from(dimensions)
        .ok()
        .filter(|value| i32::try_from(*value).is_ok())
        .and_then(NonZeroU32::new)
        .ok_or(KnowledgeEmbeddingProjectionError::InvalidDimensions)?;
    let identity = KnowledgeEmbeddingIdentity::new(
        vector_id,
        dimensions,
        KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE.to_owned(),
    )
    .map_err(|_| KnowledgeEmbeddingProjectionError::InvalidDimensions)?;
    let mut projected = Vec::new();
    projected.try_reserve_exact(documents.len())?;
    for document in documents {
        projected.push(prepare_knowledge_embedding_document(
            original, capture, document, &identity,
        )?);
    }
    original.check()?;
    Ok(KnowledgeEmbeddingProjection {
        capture,
        identity,
        documents: projected,
    })
}

/// Project a single ordinary document with the established Document recipe.
/// This checks request liveness, not provenance; the productive caller reads the
/// same Data capture and preserves its admissions, pin and complete cursor.
pub fn prepare_knowledge_embedding_document<'a>(
    original: &SnapshotContext,
    capture: &KnowledgeEmbeddingCapture,
    document: &'a KnowledgeDocument,
    identity: &KnowledgeEmbeddingIdentity,
) -> Result<ProjectedKnowledgeDocument<'a>, KnowledgeEmbeddingProjectionError> {
    original.check()?;
    if identity.projection_recipe() != KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE {
        return Err(KnowledgeEmbeddingProjectionError::InvalidRecipe);
    }
    let chunks = document_chunks(original, document)?;
    let input_fingerprint = fingerprint(&chunks, identity)?;
    let pending = !capture.stored_inputs().any(|(stored, stored_identity)| {
        stored.slug == document.slug
            && stored.input_fingerprint == input_fingerprint
            && stored_identity == identity
    });
    original.check()?;
    Ok(ProjectedKnowledgeDocument {
        slug: &document.slug,
        chunks,
        input_fingerprint,
        pending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::file_lock::Cancellation;
    use graphit_data::knowledge_document_projection::CompilationDigest32;
    use graphit_data::knowledge_index::KnowledgeRecipeParameters;

    fn document(title: &str, body: &str) -> KnowledgeDocument {
        KnowledgeDocument {
            slug: "guide".into(),
            title: title.into(),
            body: body.into(),
            kind: "page".into(),
            summary: "How the guide works".into(),
            description: None,
            summary_truncated: false,
            source_path: "docs/guide.md".into(),
            physical_digest: None,
            compilation_digest: CompilationDigest32::from_bytes([1; 32]),
            recipe: "authored-document-v1".into(),
            recipe_parameters: KnowledgeRecipeParameters {
                fallback_title: "guide".into(),
                kind_on_absent: "page".into(),
                max_summary_bytes: std::num::NonZeroUsize::new(128).unwrap(),
            },
            updated_at: None,
            stale_since: None,
            stale_after: None,
            resolved_wiki_targets: Vec::new(),
        }
    }

    fn chunks(title: &str, body: &str) -> Vec<KnowledgeChunk> {
        let original = SnapshotContext::service(Cancellation::default());
        document_chunks(&original, &document(title, body)).unwrap()
    }

    /// The body text of each chunk, without its context line.
    fn bodies(chunks: &[KnowledgeChunk]) -> Vec<&str> {
        chunks
            .iter()
            .map(|chunk| chunk.text.split_once('\n').unwrap().1)
            .collect()
    }

    #[test]
    fn sections_become_chunks_with_their_heading_anchors() {
        let body = "Intro paragraph.\n\n# Install Guide\n\nRun the installer.\n\n## Linux & macOS\n\nUse the script.\n\n```sh\n# not a heading\n```\n\n## Linux & macOS\n\nAgain.\n";
        let chunks = chunks("Guide", body);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.anchor.as_deref())
                .collect::<Vec<_>>(),
            [
                None,
                Some("install-guide"),
                Some("linux--macos"),
                Some("linux--macos-1")
            ]
        );
        assert!(
            chunks[0]
                .text
                .starts_with("{\"recipe\":\"knowledge-section-chunks-v1\"")
        );
        assert!(
            chunks[1]
                .text
                .starts_with("Guide › Install Guide\n# Install Guide\n")
        );
        assert!(
            chunks[2].text.contains("# not a heading"),
            "code stays in its section"
        );
        assert_eq!(
            bodies(&chunks).concat(),
            body,
            "every byte once, no overlap"
        );
    }

    #[test]
    fn a_heading_without_text_joins_the_next_section() {
        let chunks = chunks("Guide", "# Reference\n\n## Options\n\nThe options.\n");
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].anchor.as_deref(), Some("reference"));
        assert!(
            chunks[0]
                .text
                .ends_with("# Reference\n\n## Options\n\nThe options.\n")
        );
    }

    #[test]
    fn long_sections_split_at_paragraphs_within_the_chunk_size() {
        let paragraph = "A sentence about indexing that keeps going. ".repeat(20);
        let body = format!("# Long\n\n{}", format!("{paragraph}\n\n").repeat(30));
        let chunks = chunks("Guide", &body);
        assert!(chunks.len() > 3);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.text.len() <= KNOWLEDGE_CHUNK_BYTES)
        );
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.anchor.as_deref() == Some("long"))
        );
        for chunk in &chunks[..chunks.len() - 1] {
            assert!(chunk.text.ends_with("\n\n"), "paragraph aligned");
        }
        for chunk in &chunks[1..] {
            assert!(chunk.text.starts_with("Guide › Long\n"));
        }
        assert_eq!(bodies(&chunks).concat(), body);
        assert_eq!(
            super::tests::chunks("Guide", &body),
            chunks,
            "deterministic"
        );
    }

    #[test]
    fn an_empty_body_is_one_header_chunk_and_anchors_follow_the_best_chunk() {
        let empty = chunks("Guide", "");
        assert_eq!(empty.len(), 1);
        assert!(empty[0].text.starts_with('{'));
        let original = SnapshotContext::service(Cancellation::default());
        let document = document("Guide", "Intro.\n\n# Usage\n\nCall it.\n");
        assert_eq!(chunk_anchor(&original, &document, 0).unwrap(), None);
        assert_eq!(
            chunk_anchor(&original, &document, 1).unwrap().as_deref(),
            Some("usage")
        );
        let mut hits = vec![graphit_data::knowledge_search::KnowledgeVectorSearchHit {
            slug: "guide".into(),
            title: "Guide".into(),
            lexical_score: None,
            semantic_distance: Some(0.1),
            rrf_score: None,
            preview: None,
            best_chunk: Some(1),
            section_anchor: None,
        }];
        resolve_section_anchors(&original, &mut hits, std::slice::from_ref(&document)).unwrap();
        assert_eq!(hits[0].section_anchor.as_deref(), Some("usage"));
    }
}
