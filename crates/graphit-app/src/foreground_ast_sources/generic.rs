//! Native model composition while every parent/child parse owner remains alive.
//! Models are prepared once per profile and reused by every FILE of a job.
use crate::ast_parser_resources::AstParserResources;
use graphit_ast::{
    antlr_engine::{
        generic_model::ParsedGenericAntlrDocument,
        model::ParsedAntlrDocument,
        preprocessing::{detect_cobol_format, prepare_cobol},
    },
    catalog::{EffectiveProfile, ModelKind},
    native_nn::NativeNnSource,
    prepared_input::{OriginPiece, OriginalProjection, PreparedInput},
    semantic_graph::{
        AstGraphAntlrInput, AstGraphEmbeddedComposition, AstGraphError, AstGraphGenericInput,
        AstGraphJsonInput, AstGraphTsInput, AstSemanticGraphBatch,
        antlr_generic::{AstGraphAntlrGenericInput, assemble_graph_antlr_generic},
        assemble_graph_antlr, assemble_graph_generic, assemble_graph_json, assemble_graph_ts,
        bind_graph_generic_embedded_host, merge_graph_embedded, observe_graph_embedded,
        oracle::{AstOracleGraphRows, collect_oracle_graph_rows},
    },
    semantic_model::ParsedJsonDocument,
    symbols::IdentityLimits,
    tree_sitter_context::PreparedTreeSitterContexts,
    tree_sitter_engine::ParseControl,
    tree_sitter_generic_model::{
        GenericEmbeddedBlock, GenericEmbeddedLanguage, GenericModelError, GenericSemanticDocument,
        ParsedGenericTreeSitterDocument, PreparedGenericTreeSitterModel,
    },
    tree_sitter_model::ParsedTreeSitterDocument,
    tree_sitter_profile::PreparedTreeSitterProfile,
};
use graphit_core::file_io::SnapshotContext;
use serde_json::json;
use std::{collections::HashMap, io, sync::Arc};

use super::GenericNnFile;

enum Model<'profile> {
    TreeSitter(PreparedTreeSitterContexts<'profile>),
    Json(PreparedTreeSitterContexts<'profile>),
    Generic(PreparedGenericTreeSitterModel<'profile>),
    Antlr(&'profile EffectiveProfile),
    GenericAntlr {
        profile: &'profile EffectiveProfile,
        postgresql_body: Option<PreparedTreeSitterProfile<'profile>>,
    },
}

#[derive(Clone, Eq, PartialEq)]
struct CycleKey {
    profile_index: usize,
    original_intervals: Vec<(usize, usize)>,
}

pub(in crate::foreground_ast_sources) struct Models<'profile> {
    parsers: &'profile AstParserResources,
    profiles: &'profile [EffectiveProfile],
    prepared: HashMap<usize, Model<'profile>>,
}

fn intervals(projection: &OriginalProjection<'_>) -> Option<Vec<(usize, usize)>> {
    match projection {
        OriginalProjection::Exact(range) => Some(vec![(range.start(), range.end())]),
        OriginalProjection::Compound(pieces) => {
            let mut ranges = Vec::new();
            for piece in pieces {
                match piece {
                    OriginPiece::Original(range) => ranges.push((range.start(), range.end())),
                    OriginPiece::Synthetic(_) => (),
                    OriginPiece::Unmappable(_) => return None,
                }
            }
            (!ranges.is_empty()).then_some(ranges)
        }
        _ => None,
    }
}

impl<'profile> Models<'profile> {
    pub fn new(
        parsers: &'profile AstParserResources,
        profiles: &'profile [EffectiveProfile],
    ) -> Self {
        Self {
            parsers,
            profiles,
            prepared: HashMap::new(),
        }
    }

    fn prepare(
        &mut self,
        index: usize,
        original: &SnapshotContext,
    ) -> Result<&Model<'profile>, AstGraphError> {
        if !self.prepared.contains_key(&index) {
            original.check()?;
            let profile = self
                .profiles
                .get(index)
                .ok_or(AstGraphError::NativeContract("foreign profile index"))?;
            let model = match profile.model_kind() {
                ModelKind::TreeSitter => {
                    Model::TreeSitter(self.parsers.contexts(profile, original)?)
                }
                ModelKind::Json => Model::Json(self.parsers.contexts(profile, original)?),
                ModelKind::GenericTreeSitter => {
                    Model::Generic(PreparedGenericTreeSitterModel::prepare(
                        profile,
                        self.parsers.contexts(profile, original)?,
                        original,
                    )?)
                }
                ModelKind::Antlr => Model::Antlr(profile),
                ModelKind::GenericAntlr => {
                    let postgresql_body = if profile.grammar().value() == "antlr-postgresql" {
                        let body = self
                            .profiles
                            .iter()
                            .find(|candidate| candidate.language().value() == "plpgsql")
                            .ok_or_else(|| {
                                io::Error::new(
                                    io::ErrorKind::InvalidData,
                                    "PostgreSQL requires its shipped PL/pgSQL body profile",
                                )
                            })?;
                        Some(self.parsers.profile(body, original)?)
                    } else {
                        None
                    };
                    Model::GenericAntlr {
                        profile,
                        postgresql_body,
                    }
                }
            };
            self.prepared.insert(index, model);
        }
        self.prepared
            .get(&index)
            .ok_or(AstGraphError::NativeContract("prepared model disappeared"))
    }

    /// Parse one top-level FILE with its profile's prepared model, composing
    /// embedded generic blocks. Oracle rows are produced only for ANTLR models.
    #[allow(clippy::too_many_arguments)]
    pub fn file<'o, 'request>(
        &mut self,
        profile: &'profile EffectiveProfile,
        input: &PreparedInput<'o, 'o, '_, 'request>,
        source: NativeNnSource<'_>,
        components: &'o [&'o str],
        limits: IdentityLimits,
        original: &Arc<SnapshotContext>,
        nn: &mut GenericNnFile<'_>,
    ) -> Result<(AstSemanticGraphBatch, Option<AstOracleGraphRows>), AstGraphError>
    where
        'profile: 'o,
    {
        let profile_index = self
            .profiles
            .iter()
            .position(|candidate| std::ptr::eq(candidate, profile))
            .ok_or(AstGraphError::NativeContract(
                "profile is outside the loaded inventory",
            ))?;
        let mut chain = vec![CycleKey {
            profile_index,
            original_intervals: vec![(0, input.original_text().len())],
        }];
        self.parse(
            profile_index,
            input,
            components,
            limits,
            source,
            original,
            &mut chain,
            None,
            Some(nn),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn append_embedded<'o, 'v, 'request>(
        &mut self,
        parsed: &ParsedGenericTreeSitterDocument<'_, 'profile, 'o, 'v, '_, 'request>,
        document: &GenericSemanticDocument<'_, 'profile, 'o, 'v, 'request>,
        mut batch: AstGraphEmbeddedComposition,
        source: NativeNnSource<'_>,
        components: &'o [&'o str],
        limits: IdentityLimits,
        original: &Arc<SnapshotContext>,
        chain: &mut Vec<CycleKey>,
        mut nn: Option<&mut GenericNnFile<'_>>,
    ) -> Result<AstSemanticGraphBatch, AstGraphError>
    where
        'profile: 'o,
    {
        for (block_index, block) in parsed.embedded_blocks()?.iter().enumerate() {
            original.check()?;
            let metadata = json!({"embedded_index":block.embedded_index,"match_index":block.match_index,"body_slot":block.body_slot,"language":format!("{:?}",block.language),"body_start":block.body.prepared.start(),"body_end":block.body.prepared.end()});
            let GenericEmbeddedLanguage::Selected(language) = &block.language else {
                observe_graph_embedded(
                    &mut batch,
                    json!({"state":"LanguageUnavailable","selection":metadata}),
                    original,
                )?;
                continue;
            };
            let candidates: Vec<_> = self
                .profiles
                .iter()
                .enumerate()
                .filter(|(_, profile)| {
                    profile.language().value() == language || profile.grammar().value() == language
                })
                .map(|(index, _)| index)
                .collect();
            let [profile_index] = candidates.as_slice() else {
                observe_graph_embedded(
                    &mut batch,
                    json!({"state":if candidates.is_empty(){"ProfileNotFound"}else{"ProfileAmbiguous"},"selection":metadata,"profile_indices":candidates}),
                    original,
                )?;
                continue;
            };
            let Some(original_intervals) = intervals(&block.body.original) else {
                observe_graph_embedded(
                    &mut batch,
                    json!({"state":"NoProvableOriginalProgress","selection":metadata}),
                    original,
                )?;
                continue;
            };
            let key = CycleKey {
                profile_index: *profile_index,
                original_intervals,
            };
            if chain.contains(&key) {
                observe_graph_embedded(
                    &mut batch,
                    json!({"state":"NoProgressCycle","selection":metadata}),
                    original,
                )?;
                continue;
            }
            let prepared = match parsed.prepare_embedded(block_index)? {
                Ok(prepared) => prepared,
                Err(issue) => {
                    observe_graph_embedded(
                        &mut batch,
                        json!({"state":"PreparationUnavailable","reason":format!("{issue:?}"),"selection":metadata}),
                        original,
                    )?;
                    continue;
                }
            };
            chain.push(key);
            let child = prepared.with_input(|input| {
                let result = self.parse(
                    *profile_index,
                    input,
                    components,
                    limits,
                    source,
                    original,
                    chain,
                    Some((document, block)),
                    nn.as_deref_mut(),
                );
                input
                    .original_context()
                    .check()
                    .map_err(GenericModelError::from)?;
                result
            });
            chain.pop();
            let (child, _) = child?;
            merge_graph_embedded(
                &mut batch,
                child,
                json!({"selection":metadata,"transform_diagnostics":format!("{:?}",prepared.diagnostics)}),
                original,
            )?;
        }
        batch.finish(original)
    }

    #[allow(clippy::too_many_arguments)]
    fn parse<'o, 'v, 'p, 'request>(
        &mut self,
        profile_index: usize,
        input: &PreparedInput<'o, 'v, 'p, 'request>,
        components: &'o [&'o str],
        limits: IdentityLimits,
        source: NativeNnSource<'_>,
        original: &Arc<SnapshotContext>,
        chain: &mut Vec<CycleKey>,
        host: Option<(
            &GenericSemanticDocument<'_, '_, '_, '_, '_>,
            &GenericEmbeddedBlock<'_, '_, '_>,
        )>,
        mut nn: Option<&mut GenericNnFile<'_>>,
    ) -> Result<(AstSemanticGraphBatch, Option<AstOracleGraphRows>), AstGraphError>
    where
        'profile: 'o,
    {
        let batch = match self.prepare(profile_index, original)? {
            Model::TreeSitter(factory) => {
                let parsed = ParsedTreeSitterDocument::collect(factory, input, components, limits)?;
                let document = parsed.assemble()?;
                if let Some(nn) = nn.as_deref_mut() {
                    nn.ts_document(&document, source)?;
                }
                assemble_graph_ts(
                    AstGraphTsInput {
                        document: &document,
                        source,
                    },
                    original,
                )?
            }
            Model::Json(factory) => {
                let parsed = ParsedJsonDocument::collect(factory, input, components, limits)
                    .map_err(io::Error::other)?;
                let document = parsed.assemble().map_err(io::Error::other)?;
                if let Some(nn) = nn.as_deref_mut() {
                    nn.json_document(&document, source)?;
                }
                assemble_graph_json(
                    AstGraphJsonInput {
                        document: &document,
                        source,
                    },
                    original,
                )?
            }
            Model::Antlr(profile) => {
                let parsed = ParsedAntlrDocument::collect(profile, input, components, limits)?;
                let document = parsed.assemble()?;
                if let Some(nn) = nn.as_deref_mut() {
                    nn.antlr_document(&document, source)?;
                }
                let batch = assemble_graph_antlr(
                    AstGraphAntlrInput {
                        document: &document,
                        source,
                    },
                    original,
                )?;
                // Oracle references resolve across FILEs; embedded bodies keep only local rows.
                if host.is_none() {
                    let rows = collect_oracle_graph_rows(&document, &batch, original)?;
                    return Ok((batch, Some(rows)));
                }
                batch
            }
            Model::GenericAntlr {
                profile,
                postgresql_body,
            } => {
                if host.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!(
                            "embedded native semantic model unavailable for {}",
                            profile.grammar().value()
                        ),
                    )
                    .into());
                }
                // COBOL parses its prepared text; the document borrows it.
                let prepared;
                let document = if profile.grammar().value() == "antlr-cobol85" {
                    let text = input.original_text();
                    prepared = prepare_cobol(text, detect_cobol_format(text), original)
                        .map_err(io::Error::other)?;
                    prepared.with_origin_plan(|plan| {
                        let input = PreparedInput::new(
                            text.as_bytes(),
                            prepared.text().as_bytes(),
                            plan,
                            original,
                        )
                        .map_err(io::Error::other)?;
                        ParsedGenericAntlrDocument::collect(profile, &input, components, limits)
                            .map_err(io::Error::other)
                    })?
                } else if let Some(body) = postgresql_body {
                    ParsedGenericAntlrDocument::collect_postgresql(
                        profile,
                        body,
                        input,
                        components,
                        limits,
                        ParseControl {
                            cancellation: None,
                            deadline: original.deadline(),
                        },
                    )
                    .map_err(io::Error::other)?
                } else {
                    ParsedGenericAntlrDocument::collect(profile, input, components, limits)
                        .map_err(io::Error::other)?
                };
                let batch = assemble_graph_antlr_generic(
                    AstGraphAntlrGenericInput {
                        document: &document,
                        source,
                    },
                    original,
                )?;
                if let Some(nn) = nn.as_deref_mut() {
                    nn.antlr_generic_document(&document, source)?;
                }
                batch
            }
            Model::Generic(factory) => {
                let parsed = factory.collect(input, components, limits)?;
                let document = parsed.assemble()?;
                if let Some(nn) = nn.as_deref_mut() {
                    nn.generic_document(&document, source)?;
                }
                let batch = assemble_graph_generic(
                    AstGraphGenericInput {
                        document: &document,
                        source,
                    },
                    original,
                )?;
                let mut batch = AstGraphEmbeddedComposition::new(batch, original)?;
                if let Some((host, block)) = host {
                    bind_graph_generic_embedded_host(host, block, &document, &mut batch, original)?;
                }
                self.append_embedded(
                    &parsed, &document, batch, source, components, limits, original, chain, nn,
                )?
            }
        };
        Ok((batch, None))
    }
}
