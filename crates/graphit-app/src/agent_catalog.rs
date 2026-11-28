//! The one agent tool catalogue. Root, Role and Live serve subsets of these entries;
//! each surface keeps its own handlers and admission.
use graphit_auth::{Permission, VerifiedRoleGrant};
use graphit_core::{
    brand::Brand, module_settings::Module, project_identity::ProjectId,
    project_identity::ProjectIdentityStore, project_paths::ProjectPaths,
    version_context::VersionContext,
};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Value, json};
use std::path::Path;

/// What a caller must hold to see and call an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    Read(Module),
    /// Any module read (projects, references, module skills).
    AnyRead,
    WriteMemory,
    WriteTask,
    NoteTask,
    WriteHub,
    InspectGit,
}

const READ_MODULES: [Module; 5] = [
    Module::Task,
    Module::Memory,
    Module::Ast,
    Module::Knowledge,
    Module::Hub,
];

impl Need {
    /// The module whose enablement gates this entry on Root.
    pub(crate) fn module(self) -> Option<Module> {
        match self {
            Self::Read(module) => Some(module),
            Self::WriteMemory => Some(Module::Memory),
            Self::WriteTask | Self::NoteTask => Some(Module::Task),
            Self::WriteHub => Some(Module::Hub),
            Self::AnyRead | Self::InspectGit => None,
        }
    }

    pub(crate) fn granted(self, grant: &VerifiedRoleGrant<'_>) -> bool {
        self.allowed(|permission| grant.authorize(permission).is_ok())
    }

    fn allowed(self, has: impl Fn(Permission) -> bool) -> bool {
        match self {
            Self::Read(module) => has(Permission::Read(module)),
            Self::AnyRead => READ_MODULES
                .iter()
                .any(|module| has(Permission::Read(*module))),
            Self::WriteMemory => has(Permission::WriteMemory),
            Self::WriteTask => has(Permission::WriteTask) || has(Permission::CoordinateTask),
            Self::NoteTask => has(Permission::WriteOwnTask) || has(Permission::WriteTask),
            Self::WriteHub => has(Permission::MutateModule(Module::Hub)),
            Self::InspectGit => has(Permission::InspectGit),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Surface {
    Root,
    Role,
    Live,
}

pub(crate) struct Entry {
    pub name: &'static str,
    pub need: Need,
    pub read_only: bool,
    pub schema: fn() -> Value,
    pub description: &'static str,
    pub surfaces: &'static [Surface],
}

impl Entry {
    pub(crate) fn tool(&self, brand: &Brand) -> Tool {
        let schema = (self.schema)();
        let tool = Tool::new(
            brand
                .mcp_tool_name(&[self.name])
                .expect("closed catalogue name"),
            self.description,
            schema.as_object().expect("object schema").clone(),
        );
        tool.with_annotations(ToolAnnotations::new().read_only(self.read_only))
    }
    pub(crate) fn on(&self, surface: Surface) -> bool {
        self.surfaces.contains(&surface)
    }
    /// Reject unknown or missing top-level arguments before any handler runs.
    pub(crate) fn check(&self, args: &serde_json::Map<String, Value>) -> Result<(), &'static str> {
        let schema = (self.schema)();
        let known = schema["properties"].as_object().expect("schema properties");
        let required = schema["required"].as_array().expect("schema required");
        if required
            .iter()
            .any(|key| !key.as_str().is_some_and(|key| args.contains_key(key)))
        {
            return Err("invalid_arguments");
        }
        for (key, value) in args {
            let property = known.get(key).ok_or("invalid_arguments")?;
            if !matches_type(property, value) {
                return Err("invalid_arguments");
            }
        }
        Ok(())
    }
}

/// Shallow type check of one top-level argument against its schema property.
fn matches_type(property: &Value, value: &Value) -> bool {
    if let Some(choices) = property.get("enum").and_then(Value::as_array) {
        return choices.contains(value);
    }
    match property.get("type").and_then(Value::as_str) {
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some("integer") => value.is_u64() || value.is_i64(),
        Some("array") => value.is_array(),
        Some("object") => value.is_object(),
        _ => true,
    }
}

pub(crate) const AST_SEARCH: &str = "ast_search";
pub(crate) const AST_QUERY: &str = "ast_query";
pub(crate) const AST_SCHEMA: &str = "ast_schema";
pub(crate) const AST_SOURCE: &str = "ast_source";
pub(crate) const AST_NEIGHBORHOOD: &str = "ast_neighborhood";
pub(crate) const KNOWLEDGE_SEARCH: &str = "knowledge_search";
pub(crate) const KNOWLEDGE_GET: &str = "knowledge_get";
pub(crate) const KNOWLEDGE_LIST: &str = "knowledge_list";
pub(crate) const KNOWLEDGE_ASK: &str = "knowledge_ask";
pub(crate) const MEMORY_SEARCH: &str = "memory_search";
pub(crate) const MEMORY_GET: &str = "memory_get";
pub(crate) const MEMORY_SAVE: &str = "memory_save";
pub(crate) const MEMORY_DELETE: &str = "memory_delete";
pub(crate) const TASK_FIND: &str = "task_find";
pub(crate) const TASK_GET: &str = "task_get";
pub(crate) const TASK_SAVE: &str = "task_save";
pub(crate) const TASK_NOTE: &str = "task_note";
pub(crate) const HUB_SEARCH: &str = "hub_search";
pub(crate) const HUB_READ: &str = "hub_read";
pub(crate) const HUB_INSTALL: &str = "hub_install";
pub(crate) const PROJECTS: &str = "projects";
pub(crate) const REFERENCES: &str = "references";
pub(crate) const MODULE_SKILL: &str = "module_skill";
pub(crate) const GIT: &str = "git";

use Surface::{Live, Role, Root};
const ALL: &[Surface] = &[Root, Role, Live];
const AGENTS: &[Surface] = &[Root, Role];
const ROOT: &[Surface] = &[Root];
const ROLE: &[Surface] = &[Role];
const ROOT_LIVE: &[Surface] = &[Root, Live];

pub(crate) static ENTRIES: &[Entry] = &[
    Entry {
        name: AST_SEARCH,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: ast_search,
        description: "Search code entities by text or meaning.",
        surfaces: ALL,
    },
    Entry {
        name: AST_QUERY,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: ast_query,
        description: "Run readonly Cypher on the code graph.",
        surfaces: ALL,
    },
    Entry {
        name: AST_SCHEMA,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: ast_schema,
        description: "Read the code graph labels and relations; sample adds example rows.",
        surfaces: ALL,
    },
    Entry {
        name: AST_SOURCE,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: ast_source,
        description: "Read source text by path or entity name, optionally a line range or pattern.",
        surfaces: ALL,
    },
    Entry {
        name: AST_NEIGHBORHOOD,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: ast_neighborhood,
        description: "List graph neighbours of one entity.",
        surfaces: AGENTS,
    },
    Entry {
        name: KNOWLEDGE_SEARCH,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: knowledge_search,
        description: "Search Knowledge pages.",
        surfaces: ALL,
    },
    Entry {
        name: KNOWLEDGE_GET,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: knowledge_get,
        description: "Read one Knowledge page by slug or by its source path.",
        surfaces: ALL,
    },
    Entry {
        name: KNOWLEDGE_LIST,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: knowledge_list,
        description: "List Knowledge pages (heads), lint findings or the sync log.",
        surfaces: ALL,
    },
    Entry {
        name: KNOWLEDGE_ASK,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: knowledge_ask,
        description: "Answer a question from Knowledge pages.",
        surfaces: ROOT,
    },
    Entry {
        name: MEMORY_SEARCH,
        need: Need::Read(Module::Memory),
        read_only: true,
        schema: memory_search,
        description: "Search memories by text, or list them with filters when text is omitted.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_GET,
        need: Need::Read(Module::Memory),
        read_only: true,
        schema: memory_get,
        description: "Read one memory, optionally with its history.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_SAVE,
        need: Need::WriteMemory,
        read_only: false,
        schema: memory_save,
        description: "Create a memory (no id) or update one (id); absent fields are kept.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_DELETE,
        need: Need::WriteMemory,
        read_only: false,
        schema: memory_delete,
        description: "Delete one memory.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_FIND,
        need: Need::Read(Module::Task),
        read_only: true,
        schema: task_find,
        description: "List or search tasks (default) or sessions; text switches to ranked search.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_GET,
        need: Need::Read(Module::Task),
        read_only: true,
        schema: task_get,
        description: "Read one task or session; a session includes its task heads.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_SAVE,
        need: Need::WriteTask,
        read_only: false,
        schema: task_save,
        description: "Create (kind, no id) or update (id) a task or session; absent fields are kept.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_NOTE,
        need: Need::NoteTask,
        read_only: false,
        schema: task_note,
        description: "Record progress (default; overwrites) or add a comment to a task or session.",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_SEARCH,
        need: Need::Read(Module::Hub),
        read_only: true,
        schema: hub_search,
        description: "List installed Hub artifacts, or search a remote producer (remote).",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_READ,
        need: Need::Read(Module::Hub),
        read_only: true,
        schema: hub_read,
        description: "Read an installed artifact's manifest, or one of its files (path).",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_INSTALL,
        need: Need::WriteHub,
        read_only: false,
        schema: hub_install,
        description: "Install, update or remove a Hub artifact.",
        surfaces: ROOT,
    },
    Entry {
        name: PROJECTS,
        need: Need::AnyRead,
        read_only: true,
        schema: projects,
        description: "List known projects with their versions and checkouts.",
        surfaces: ROOT_LIVE,
    },
    Entry {
        name: REFERENCES,
        need: Need::AnyRead,
        read_only: true,
        schema: references,
        description: "List references from and to a task, session or Knowledge page.",
        surfaces: AGENTS,
    },
    Entry {
        name: MODULE_SKILL,
        need: Need::AnyRead,
        read_only: true,
        schema: module_skill,
        description: "Read a module skill (task, memory, ast, hub, knowledge) or one of its references.",
        surfaces: AGENTS,
    },
    Entry {
        name: GIT,
        need: Need::InspectGit,
        read_only: true,
        schema: git,
        description: "Read git status and the worktree (default) or staged diff.",
        surfaces: ROLE,
    },
];

/// Entries a surface serves, in catalogue order.
pub(crate) fn surface(surface: Surface) -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(move |entry| entry.on(surface))
}

/// Find the entry a branded tool name refers to on one surface.
pub(crate) fn find(brand: &Brand, surface: Surface, name: &str) -> Option<&'static Entry> {
    let suffix = name.strip_prefix(brand.key())?.strip_prefix('_')?;
    ENTRIES
        .iter()
        .find(|entry| entry.name == suffix && entry.on(surface))
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn text() -> Value {
    json!({"type":"string"})
}
fn flag() -> Value {
    json!({"type":"boolean"})
}
fn limit() -> Value {
    json!({"type":"integer","minimum":1,"maximum":100,"default":20})
}
fn cursor() -> Value {
    json!({"type":"string","description":"Opaque cursor from the previous page."})
}
fn project() -> Value {
    json!({"type":"string","description":"Project id, name, absolute dir or id@version; omitted = current project."})
}
fn scope() -> Value {
    json!({"enum":["project","user"],"default":"project"})
}
fn lines() -> Value {
    object(
        json!({"start":{"type":"integer","minimum":1},"end":{"type":"integer","minimum":1}}),
        &[],
    )
}
fn id() -> Value {
    json!({"type":"string","pattern":"^[0-7][0-9A-HJKMNP-TV-Z]{25}$"})
}
fn array(items: Value) -> Value {
    json!({"type":"array","items":items})
}
fn hub_kind() -> Value {
    json!({"enum":graphit_hub::ArtifactType::ALL.iter().map(|kind| kind.as_str()).collect::<Vec<_>>()})
}
fn classification() -> Value {
    json!({"enum":["fact","skill","tension","decision","convention","correction"]})
}
fn references_input() -> Value {
    array(object(
        json!({
            "target":object(json!({
                "type":text(),"id":text(),"scope":text(),"scope_id":text(),"context":text()
            }), &["type", "id"]),
            "relation":text(),"field":text()
        }),
        &["target", "relation"],
    ))
}

fn ast_search() -> Value {
    object(
        json!({"query":text(),"mode":{"enum":["fts","semantic","vector","hybrid"],"default":"semantic"},"limit":limit(),"project":project()}),
        &["query"],
    )
}
fn ast_query() -> Value {
    object(
        json!({"cypher":text(),"params":{"type":"object"},"project":project()}),
        &["cypher"],
    )
}
fn ast_schema() -> Value {
    object(json!({"sample":flag(),"project":project()}), &[])
}
fn ast_source() -> Value {
    object(
        json!({"path":text(),"entity":text(),"lines":lines(),"pattern":text(),"project":project()}),
        &[],
    )
}
fn ast_neighborhood() -> Value {
    object(
        json!({"key":text(),"label":text(),"relationship":text(),"direction":{"enum":["outgoing","incoming"]},"limit":limit(),"cursor":cursor(),"project":project()}),
        &["key", "label"],
    )
}
fn knowledge_search() -> Value {
    object(
        json!({"query":text(),"mode":{"enum":["fts","semantic","hybrid"],"default":"fts"},"limit":limit(),"cursor":cursor(),"project":project()}),
        &["query"],
    )
}
fn knowledge_get() -> Value {
    object(
        json!({"slug":text(),"path":text(),"lines":lines(),"project":project()}),
        &[],
    )
}
fn knowledge_list() -> Value {
    object(
        json!({"view":{"enum":["heads","lint","log"],"default":"heads"},"limit":limit(),"cursor":cursor(),"project":project()}),
        &[],
    )
}
fn knowledge_ask() -> Value {
    object(
        json!({"question":text(),"model":text(),"slugs":array(text()),"project":project()}),
        &["question", "model"],
    )
}
fn memory_search() -> Value {
    object(
        json!({
            "text":text(),"mode":{"enum":["fts","semantic","hybrid"],"default":"fts"},
            "classification":classification(),"tag":text(),"mandatory":flag(),"important":flag(),
            "deleted":flag(),"limit":limit(),"scope":scope(),"project":project()
        }),
        &[],
    )
}
fn memory_get() -> Value {
    object(
        json!({"id":text(),"history":flag(),"scope":scope(),"project":project()}),
        &["id"],
    )
}
fn memory_save() -> Value {
    object(
        json!({
            "id":text(),"title":text(),"body":text(),"classification":classification(),
            "tags":array(text()),"mandatory":flag(),"important":flag(),
            "references":references_input(),"scope":scope(),"project":project()
        }),
        &[],
    )
}
fn memory_delete() -> Value {
    object(
        json!({"id":text(),"scope":scope(),"project":project()}),
        &["id"],
    )
}
fn status() -> Value {
    json!({"enum":["open","in_progress","completed","cancelled"]})
}
fn task_find() -> Value {
    object(
        json!({
            "kind":{"enum":["task","session"],"default":"task"},"text":text(),
            "mode":{"enum":["fts","semantic","hybrid"]},"status":status(),"session_id":id(),
            "blocked":flag(),"flagged":flag(),"limit":limit(),"cursor":cursor(),"project":project()
        }),
        &[],
    )
}
fn task_get() -> Value {
    object(
        json!({"id":id(),"history":flag(),"comments":flag(),"project":project()}),
        &["id"],
    )
}
fn task_save() -> Value {
    let day = json!({"type":"string","pattern":"^[0-9]{4}-[0-9]{2}-[0-9]{2}$"});
    object(
        json!({
            "id":id(),"kind":{"enum":["task","session"]},"title":text(),"description":text(),
            "strategy":text(),"session_id":id(),"parent_id":id(),"depends_on":array(id()),
            "task_type":text(),"priority":{"type":"integer","minimum":0,"maximum":4},
            "schedule":object(json!({"start_date":day,"end_date":day,"due_date":day}), &[]),
            "acceptance":array(text()),"flagged":flag(),
            "commit":{"type":"string","pattern":"^(?:[0-9a-f]{40}|[0-9a-f]{64})$"},
            "status":status(),"references":references_input(),"project":project()
        }),
        &[],
    )
}
fn task_note() -> Value {
    object(
        json!({
            "id":id(),"body":text(),
            "kind":{"enum":["progress","note","decision","problem","lesson","knowledge"],"default":"progress"},
            "next_step":text(),"references":references_input(),"project":project()
        }),
        &["id", "body"],
    )
}
fn hub_search() -> Value {
    object(
        json!({
            "query":text(),"producer":text(),"provider":text(),"type":hub_kind(),"id":text(),
            "remote":flag(),"limit":limit(),"cursor":cursor(),"project":project()
        }),
        &[],
    )
}
fn hub_read() -> Value {
    object(
        json!({"type":hub_kind(),"id":text(),"version":text(),"path":text(),"project":project()}),
        &["type", "id"],
    )
}
fn hub_install() -> Value {
    object(
        json!({
            "action":{"enum":["install","update","remove"]},"type":hub_kind(),"id":text(),
            "version":text(),"producer":text(),"provider":text(),"project":project()
        }),
        &["action", "type", "id"],
    )
}
fn projects() -> Value {
    object(json!({"query":text(),"cursor":cursor()}), &[])
}
fn references() -> Value {
    object(
        json!({
            "id":text(),"kind":{"enum":["task","session","knowledge"]},
            "direction":{"enum":["outgoing","incoming"]},"cursor":cursor(),"project":project()
        }),
        &["id", "kind"],
    )
}
fn module_skill() -> Value {
    object(
        json!({"module":{"enum":["task","memory","ast","hub","knowledge"]},"reference":text()}),
        &["module"],
    )
}
fn git() -> Value {
    object(
        json!({"diff":{"enum":["worktree","staged"],"default":"worktree"}}),
        &[],
    )
}

/// Agent cursors are opaque strings: replace structured continuation objects in a result.
pub(crate) fn encode_cursors(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if key.ends_with("cursor") && value.is_object() {
                    *value = Value::String(graphit_core::opaque_cursor::encode(value));
                } else {
                    encode_cursors(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(encode_cursors),
        _ => {}
    }
}

/// Decode an opaque agent cursor back into a handler's structured cursor.
pub(crate) fn decode_cursor(cursor: Option<Value>) -> Result<Option<Value>, &'static str> {
    match cursor {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => graphit_core::opaque_cursor::decode::<Value>(&text)
            .map(Some)
            .map_err(|_| "invalid_cursor"),
        Some(_) => Err("invalid_cursor"),
    }
}

/// A resolved `project` selector.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// Index into the retained project roster.
    Local(usize),
    /// An installed or imported context, `id@version`.
    Context { id: String, version: String },
}

/// Resolve one `project` selector against the retained roster. Selectors grant no access.
pub(crate) fn resolve_project(
    selector: &str,
    projects: &[(ProjectPaths, ProjectId, VersionContext)],
    current: Option<usize>,
) -> Result<Target, &'static str> {
    if selector.is_empty() || selector.contains('\0') {
        return Err("invalid_project");
    }
    let prefer_current = |matches: Vec<usize>| match matches.as_slice() {
        [] => Err("project_unavailable"),
        [one] => Ok(Target::Local(*one)),
        many => current
            .filter(|current| many.contains(current))
            .map(Target::Local)
            .ok_or("project_ambiguous"),
    };
    let by_root = |root: &Path, version: Option<&str>| {
        prefer_current(
            projects
                .iter()
                .enumerate()
                .filter(|(_, (paths, _, retained))| {
                    paths.root() == root && version.is_none_or(|v| retained.version() == v)
                })
                .map(|(index, _)| index)
                .collect(),
        )
    };
    if Path::new(selector).is_absolute() {
        let whole = by_root(Path::new(selector), None);
        if whole.is_ok() {
            return whole;
        }
        return match selector.rsplit_once('@') {
            Some((root, version)) if !version.is_empty() && !version.contains(['/', '\\']) => {
                crate::live_project_selections::select_project_version(
                    projects,
                    Path::new(root),
                    Some(version),
                )
                .map(Target::Local)
                .map_err(|code| match code {
                    "selection_ambiguous" => "project_ambiguous",
                    _ => "project_unavailable",
                })
            }
            _ => whole,
        };
    }
    let (name, version) = match selector.rsplit_once('@') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => (name, Some(version)),
        Some(_) => return Err("invalid_project"),
        None => (selector, None),
    };
    let matches: Vec<usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, (paths, id, retained))| {
            version.is_none_or(|v| retained.version() == v)
                && (id.to_string() == name
                    || ProjectIdentityStore::at(paths)
                        .load()
                        .ok()
                        .flatten()
                        .is_some_and(|identity| identity.metadata().name == name))
        })
        .map(|(index, _)| index)
        .collect();
    match (matches.is_empty(), version) {
        (true, Some(version)) => Ok(Target::Context {
            id: name.to_owned(),
            version: version.to_owned(),
        }),
        _ => prefer_current(matches),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_roles::permissions;
    use graphit_runtime::ManagedRole;

    fn names<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<&'a str> {
        entries.map(|entry| entry.name).collect()
    }

    #[test]
    fn exact_tool_names_per_surface_and_lean_schemas() {
        assert_eq!(
            names(surface(Surface::Root)),
            [
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "knowledge_ask",
                "memory_search",
                "memory_get",
                "memory_save",
                "memory_delete",
                "task_find",
                "task_get",
                "task_save",
                "task_note",
                "hub_search",
                "hub_read",
                "hub_install",
                "projects",
                "references",
                "module_skill",
            ]
        );
        let role = |role| {
            let granted = permissions(role);
            names(
                surface(Surface::Role).filter(|entry| entry.need.allowed(|p| granted.contains(&p))),
            )
        };
        assert_eq!(
            role(ManagedRole::Scout),
            [
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "memory_search",
                "memory_get",
                "task_find",
                "task_get",
                "hub_search",
                "hub_read",
                "references",
                "module_skill",
            ]
        );
        assert_eq!(
            role(ManagedRole::Tracker),
            [
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "task_find",
                "task_get",
                "references",
                "module_skill",
                "git",
            ]
        );
        assert_eq!(
            role(ManagedRole::Scribe),
            [
                "memory_search",
                "memory_get",
                "memory_save",
                "memory_delete",
                "task_find",
                "task_get",
                "task_note",
                "references",
                "module_skill",
            ]
        );
        assert_eq!(
            names(surface(Surface::Live)),
            [
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "projects",
            ]
        );
        for entry in ENTRIES {
            let schema = (entry.schema)().to_string();
            for banned in [
                concat!("ai_", "optimized"),
                "selection",
                "idempotency_key",
                "lease_ms",
                "expected_revision",
                "\"reason\"",
            ] {
                assert!(!schema.contains(banned), "{} has {banned}", entry.name);
            }
        }
    }
}
