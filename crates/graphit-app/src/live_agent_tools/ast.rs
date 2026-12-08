//! Per-call AST reads for Live. The capture lives until the read joins.
use super::{CallContext, Error, invalid};
use crate::{
    ast_source::SourceParameters,
    graph_server::{QueryData, search::Input},
    knowledge_live::{ArtifactSelection, ReadContextsSnapshot},
    live_agent_ast::{self, CapturedAstContext},
    reference_explorer,
};
use graphit_auth::{Permission, ProjectSelection};
use graphit_core::{artifact_store::PublicationScope, module_settings::Module};
use serde_json::Value;
use std::io;

pub(super) const SOURCE: &str = "graphit_ast_source";
pub(super) const SCHEMA: &str = "graphit_ast_schema";
pub(super) const QUERY: &str = "graphit_ast_query";
pub(super) const SEARCH: &str = "graphit_ast_search";

pub(crate) fn is_tool(name: &str) -> bool {
    matches!(name, SOURCE | SCHEMA | QUERY | SEARCH)
}
/// Map a lean Live AST call onto the handler input with its exact selected context.
pub(super) fn legacy_input(
    name: &str,
    selection: ArtifactSelection,
    mut args: serde_json::Map<String, Value>,
) -> Result<Value, Error> {
    let mut out = serde_json::Map::new();
    out.insert("context".into(), serde_json::to_value(selection)?);
    let mut rename = |from: &str, to: &str, args: &mut serde_json::Map<String, Value>| {
        if let Some(value) = args.remove(from).filter(|value| !value.is_null()) {
            out.insert(to.into(), value);
        }
    };
    match name {
        SOURCE => {
            for key in ["path", "entity", "pattern"] {
                rename(key, key, &mut args);
            }
            if let Some(lines) = args.remove("lines") {
                for (from, to) in [("start", "start_line"), ("end", "end_line")] {
                    if let Some(value) = lines.get(from) {
                        out.insert(to.into(), value.clone());
                    }
                }
            }
        }
        SCHEMA => {
            if args.remove("sample") == Some(Value::Bool(true)) {
                return Err(invalid("sample_unavailable"));
            }
        }
        QUERY => {
            rename("cypher", "query", &mut args);
            rename("params", "parameters", &mut args);
        }
        SEARCH => {
            rename("query", "query", &mut args);
            rename("mode", "mode", &mut args);
            rename("limit", "k", &mut args);
        }
        _ => return Err(invalid("invalid_arguments")),
    }
    if !args.is_empty() {
        return Err(invalid("invalid_arguments"));
    }
    Ok(Value::Object(out))
}
enum Command {
    Source(SourceParameters),
    Schema,
    Query(QueryData),
    Search(Input),
}
fn parse(name: &str, mut input: Value) -> Result<(ArtifactSelection, Command), Error> {
    let object = input
        .as_object_mut()
        .ok_or_else(|| invalid("invalid_arguments"))?;
    let selected = object
        .remove("context")
        .ok_or_else(|| invalid("context_required"))?;
    let selected: ArtifactSelection =
        serde_json::from_value(selected).map_err(|_| invalid("invalid_arguments"))?;
    let command = match name {
        SOURCE => {
            let source: SourceParameters =
                serde_json::from_value(input).map_err(|_| invalid("invalid_arguments"))?;
            source
                .validate()
                .map_err(|_| invalid("invalid_arguments"))?;
            Command::Source(source)
        }
        SCHEMA if object.is_empty() => Command::Schema,
        QUERY => {
            Command::Query(serde_json::from_value(input).map_err(|_| invalid("invalid_arguments"))?)
        }
        SEARCH => Command::Search(
            serde_json::from_value(input).map_err(|_| invalid("invalid_arguments"))?,
        ),
        _ => return Err(invalid("invalid_arguments")),
    };
    Ok((selected, command))
}
async fn captured(
    context: &CallContext<'_>,
    capture: &CapturedAstContext<'_>,
    command: Command,
) -> Result<Value, Error> {
    context.check_io()?;
    capture.recheck()?;
    let value = match command {
        Command::Source(input) => serde_json::to_value(capture.source(&input).await?)?,
        Command::Schema => capture.schema().await?,
        Command::Query(input) => capture.query(input).await?,
        Command::Search(input) => capture.search(input).await?,
    };
    capture.recheck()?;
    context.check_io()?;
    Ok(value)
}

pub(super) async fn read(
    context: &CallContext<'_>,
    stored: Option<&ReadContextsSnapshot>,
    name: &str,
    input: Value,
) -> Result<Value, Error> {
    let (wanted, command) = parse(name, input)?;
    let stored = match stored {
        Some(stored) if context.has_ast(Some(stored))? && wanted.artifact_type == "ast" => stored,
        _ => return Err(invalid("selected_context_unavailable")),
    };
    let mut prepared = context
        .ast
        .iter()
        .filter(|entry| entry.selection == &wanted);
    let prepared = prepared
        .next()
        .ok_or_else(|| invalid("context_not_selected"))?;
    if context
        .ast
        .iter()
        .filter(|entry| entry.selection == &wanted)
        .count()
        != 1
    {
        return Err(invalid("selected_context_ambiguous"));
    }
    let _selected = stored
        .contexts
        .selected
        .iter()
        .find(|entry| entry.selection == wanted)
        .ok_or(Error::ContextChanged)?;
    let source = context
        .source
        .ok_or_else(|| invalid("selected_context_unavailable"))?;
    if let Command::Search(input) = &command {
        input
            .validate(source.policy())
            .map_err(|_| invalid("invalid_arguments"))?;
    }
    context.check_io()?;
    let r = context.resources;
    let principal = context.principal;
    let issuer = r.auth.issuer();
    principal
        .authorize_imported(Module::Hub)
        .map_err(reference_explorer::Failure::from)?;
    let selectors =
        live_agent_ast::select_contexts(r, principal, source, std::iter::once(prepared.selection))?;
    let selected = selectors
        .first()
        .ok_or_else(|| invalid("selected_context_unavailable"))?;
    if selected.project_index != prepared.project_index || selected.imported != prepared.imported {
        return Err(Error::ContextChanged);
    }
    let server = source.graph_server();
    let value = if let Some(index) = selected.project_index {
        let project = r.projects.get(index).ok_or(Error::ContextChanged)?;
        r.require_active(project)?;
        let (paths, id, version) = project;
        let scope = PublicationScope::project(paths, *id)?;

        let read = issuer
            .broker_project(
                principal,
                context.backend,
                ProjectSelection {
                    scope: &scope,
                    version,
                },
                Permission::Read(Module::Ast),
                context.original,
            )
            .await
            .map_err(reference_explorer::Failure::from)?;
        context.check_io()?;
        let capture = live_agent_ast::capture_project(
            selected,
            project,
            &server,
            source,
            &read,
            r.auth.installation(),
            context.original,
        )
        .await?;
        let value = captured(context, &capture, command).await?;
        r.require_active(project)?;
        value
    } else {
        principal
            .authorize_imported(Module::Ast)
            .map_err(reference_explorer::Failure::from)?;
        let read = principal;
        let (id, version) = selected
            .imported
            .as_ref()
            .ok_or_else(|| invalid("selected_context_changed"))?;
        let registry = &source.policy().registry;
        let remote = crate::remote_native_mount::Selection::select(
            read,
            graphit_hub::ArtifactType::Ast,
            context.original,
            registry,
            id,
            version,
            selected.published.as_ref(),
            issuer,
            r.native_http,
            r.native_allow_loopback_http,
            crate::native_publication::metadata_limits(
                source.policy().content,
                registry.limits().projection(),
            ),
        )
        .await
        .map_err(io::Error::other)?;
        if let Some(remote) = remote {
            let lease = issuer
                .provider_service(
                    read,
                    graphit_auth::ServicePurpose::HubRead,
                    remote.record().provider_name(),
                )
                .map_err(io::Error::other)?;
            let opened = crate::source_server::remote_native::open(
                remote,
                &lease,
                r.native_http,
                r.native_allow_loopback_http,
                crate::native_publication::metadata_limits(
                    source.policy().content,
                    registry.limits().projection(),
                ),
            )
            .await
            .map_err(io::Error::other)?;
            context.check_io()?;
            let capture = live_agent_ast::capture_remote_imported(
                selected, &server, source, &opened, &lease, read,
            )
            .await?;
            captured(context, &capture, command).await?
        } else {
            context.check_io()?;
            let capture = live_agent_ast::capture_local_imported(
                selected,
                &server,
                source,
                read,
                context.original,
            )
            .await?;
            captured(context, &capture, command).await?
        }
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn context() -> Value {
        json!({"source":"project","project_id":"fixture-project","type":"ast","id":"fixture-project","version":"main"})
    }

    #[test]
    fn ast_wire_requires_explicit_context_and_reuses_strict_source_selectors() {
        assert!(parse(SOURCE, json!({"path":"a.rs"})).is_err());
        assert!(parse(SCHEMA, json!({"context":null})).is_err());
        assert!(parse(SOURCE, json!({"context":context(),"path":"../a.rs"})).is_err());
        assert!(
            parse(
                SOURCE,
                json!({"context":context(),"path":"a.rs","project_dir":"/other"})
            )
            .is_err()
        );
        assert!(
            parse(
                SCHEMA,
                json!({"context":context(),"query":"MATCH (n) RETURN n"})
            )
            .is_err()
        );
        let (_, Command::Source(source)) = parse(
            SOURCE,
            json!({
                "context":context(),"path":"a.unindexed","entity":"name","entity_type":"Function",
                "head":4,"tail":2,"start_line":1,"end_line":7,"pattern":"needle",
                "regex":true,"before":1,"after":2,"line_numbers":true
            }),
        )
        .unwrap() else {
            panic!("Source command");
        };
        assert_eq!(source.path, "a.unindexed");
        assert_eq!(source.entity.as_deref(), Some("name"));
        assert_eq!(source.entity_type.as_deref(), Some("Function"));
        assert_eq!(
            (source.head, source.tail, source.start_line, source.end_line),
            (Some(4), Some(2), Some(1), Some(7))
        );
        assert_eq!(
            (
                source.pattern.as_deref(),
                source.regex,
                source.before,
                source.after,
                source.line_numbers
            ),
            (Some("needle"), true, Some(1), Some(2), true)
        );
    }

    #[test]
    fn ast_query_and_search_reject_undeclared_scope_and_forward_existing_data() {
        assert!(
            parse(
                QUERY,
                json!({"context":context(),"query":"MATCH (n) RETURN n","project_version":"other"})
            )
            .is_err()
        );
        assert!(
            parse(
                SEARCH,
                json!({"context":context(),"query":"needle","scope":"global"})
            )
            .is_err()
        );
        let (_, Command::Query(query)) = parse(
            QUERY,
            json!({
                "context":context(),"query":"MATCH (n) WHERE n.name = $name RETURN n.name",
                "parameters":{"name":"needle"}
            }),
        )
        .unwrap() else {
            panic!("Query command");
        };
        assert_eq!(query.parameters["name"], "needle");
        let (_, Command::Search(search)) = parse(
            SEARCH,
            json!({
                "context":context(),"query":"needle","mode":"fts","k":3,"metric":"cosine"
            }),
        )
        .unwrap() else {
            panic!("Search command");
        };
        assert_eq!(search.k, Some(3));
        assert!(matches!(
            search.mode,
            crate::graph_server::search::Mode::Fts
        ));
    }
}
