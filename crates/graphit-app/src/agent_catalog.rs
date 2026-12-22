//! The one agent tool catalogue. Root, Role and Live serve subsets of these entries;
//! each surface keeps its own handlers and admission.
use graphit_auth::{Permission, Principal};
use graphit_core::{
    brand::Brand, module_settings::Module, project_identity::ProjectId,
    project_identity::ProjectIdentityStore, project_paths::ProjectPaths,
    version_context::VersionContext,
};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::Value;
use std::path::Path;

/// What a caller must hold to see and call an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    Read(Module),
    /// Any module read (projects, references, module skills).
    AnyRead,
    WriteMemory,
    /// Save, delete and share Answers (`MutateModule(Answer)`; USER ones also need
    /// `MutateUser`, checked by the operation).
    WriteAnswer,
    WriteTask,
    NoteTask,
    WriteHub,
    /// Record service mesh relations in the checkout (`MutateModule(Ast)`).
    WriteMesh,
    InspectGit,
}

const READ_MODULES: [Module; 6] = [
    Module::Task,
    Module::Memory,
    Module::Ast,
    Module::Knowledge,
    Module::Hub,
    Module::Answer,
];

impl Need {
    /// The module whose enablement gates this entry on Root.
    pub(crate) fn module(self) -> Option<Module> {
        match self {
            Self::Read(module) => Some(module),
            Self::WriteMemory => Some(Module::Memory),
            Self::WriteAnswer => Some(Module::Answer),
            Self::WriteTask | Self::NoteTask => Some(Module::Task),
            Self::WriteHub => Some(Module::Hub),
            Self::WriteMesh => Some(Module::Ast),
            Self::AnyRead | Self::InspectGit => None,
        }
    }

    pub(crate) fn granted(self, principal: &Principal) -> bool {
        self.allowed(|permission| principal.has(permission))
    }

    fn allowed(self, has: impl Fn(Permission) -> bool) -> bool {
        match self {
            Self::Read(module) => has(Permission::Read(module)),
            Self::AnyRead => READ_MODULES
                .iter()
                .any(|module| has(Permission::Read(*module))),
            Self::WriteMemory => has(Permission::WriteMemory),
            Self::WriteAnswer => has(Permission::MutateModule(Module::Answer)),
            Self::WriteTask => has(Permission::WriteTask) || has(Permission::CoordinateTask),
            Self::NoteTask => has(Permission::WriteOwnTask) || has(Permission::WriteTask),
            Self::WriteHub => has(Permission::MutateModule(Module::Hub)),
            Self::WriteMesh => has(Permission::MutateModule(Module::Ast)),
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
    pub parse: fn(&serde_json::Map<String, Value>) -> Result<(), serde_json::Error>,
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
    /// Reject unknown, missing or mistyped arguments before any handler runs.
    pub(crate) fn check(&self, args: &serde_json::Map<String, Value>) -> Result<(), &'static str> {
        (self.parse)(args).map_err(|_| "invalid_arguments")
    }
}

pub(crate) const AST_SEARCH: &str = "ast_search";
pub(crate) const AST_QUERY: &str = "ast_query";
pub(crate) const AST_SCHEMA: &str = "ast_schema";
pub(crate) const AST_SOURCE: &str = "ast_source";
pub(crate) const AST_NEIGHBORHOOD: &str = "ast_neighborhood";
pub(crate) const AST_REACH: &str = "ast_reach";
pub(crate) const MESH: &str = "mesh";
pub(crate) const MESH_SAVE: &str = "mesh_save";
pub(crate) const MESH_DELETE: &str = "mesh_delete";
pub(crate) const KNOWLEDGE_SEARCH: &str = "knowledge_search";
pub(crate) const KNOWLEDGE_GET: &str = "knowledge_get";
pub(crate) const KNOWLEDGE_LIST: &str = "knowledge_list";
pub(crate) const MEMORY_SEARCH: &str = "memory_search";
pub(crate) const MEMORY_GET: &str = "memory_get";
pub(crate) const MEMORY_SAVE: &str = "memory_save";
pub(crate) const MEMORY_DELETE: &str = "memory_delete";
pub(crate) const DREAM_APPLY: &str = "dream_apply";
pub(crate) const ANSWER_SEARCH: &str = "answer_search";
pub(crate) const ANSWER_GET: &str = "answer_get";
pub(crate) const ANSWER_SAVE: &str = "answer_save";
pub(crate) const ANSWER_DELETE: &str = "answer_delete";
pub(crate) const ANSWER_SHARE: &str = "answer_share";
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
pub(crate) const SEARCH: &str = "search";

use Surface::{Live, Role, Root};
const ALL: &[Surface] = &[Root, Role, Live];
const AGENTS: &[Surface] = &[Root, Role];
const ROOT: &[Surface] = &[Root];
const ROLE: &[Surface] = &[Role];
const ROOT_LIVE: &[Surface] = &[Root, Live];

pub(crate) static ENTRIES: &[Entry] = &[
    Entry {
        name: SEARCH,
        need: Need::AnyRead,
        read_only: true,
        schema: schema::<input::Search>,
        parse: parse::<input::Search>,
        description: "Search everything at once: tasks, sessions, project and personal memories and Answers, Knowledge and code. Hits carry their dates; since/until narrow them, sort recent or timeline (with day, week or month buckets) shows how things evolved. Start recall here.",
        surfaces: ALL,
    },
    Entry {
        name: AST_SEARCH,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstSearch>,
        parse: parse::<input::AstSearch>,
        description: "Search code entities by text or meaning.",
        surfaces: ALL,
    },
    Entry {
        name: AST_QUERY,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstQuery>,
        parse: parse::<input::AstQuery>,
        description: "Run readonly Cypher on the code graph.",
        surfaces: ALL,
    },
    Entry {
        name: AST_SCHEMA,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstSchema>,
        parse: parse::<input::AstSchema>,
        description: "Read the code graph labels and relations; sample adds example rows.",
        surfaces: ALL,
    },
    Entry {
        name: AST_SOURCE,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstSource>,
        parse: parse::<input::AstSource>,
        description: "Read source text by path or entity name, optionally a line range or pattern.",
        surfaces: ALL,
    },
    Entry {
        name: AST_NEIGHBORHOOD,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstNeighborhood>,
        parse: parse::<input::AstNeighborhood>,
        description: "List graph neighbours of one entity.",
        surfaces: AGENTS,
    },
    Entry {
        name: AST_REACH,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::AstReach>,
        parse: parse::<input::AstReach>,
        description: "Callers, callees or impact of one entity: what reaches it (incoming) or what it reaches (outgoing) within depth hops of calls and references, nearest first.",
        surfaces: ALL,
    },
    Entry {
        name: MESH,
        need: Need::Read(Module::Ast),
        read_only: true,
        schema: schema::<input::Mesh>,
        parse: parse::<input::Mesh>,
        description: "Service mesh, which you keep current: how this system and the others depend on each other across projects and versions (HTTP, gRPC, GraphQL, topics, internal packages, tables and resources: databases, caches, search, object stores, brokers). lookup (registered systems a name, alias, host or id may mean: run it before naming a system), file (this checkout's .graphit/mesh.yaml), graph (every system, resource, outside system and edge), system (one system's interfaces, dependencies and edges), consumers and providers (inbound and outbound edges, narrowed by kind and identity), impact (systems that break if an interface changes, transitively, with where each consumer uses it), outage (systems down or degraded if a system, resource or outside system becomes unavailable) and drift (dependencies whose target does not list them, or whose target's mesh is not here). Every change is kept as a revision, so the past can be read too: history (a system's revisions with what each added, changed and removed), compare (what changed between two revisions), search (entries of any revision, with when they appeared and were removed) and `at` or `revision` on the other reads; without them the latest answers. Check impact before changing an interface another system uses, and outage before taking a system or resource down.",
        surfaces: ALL,
    },
    Entry {
        name: MESH_SAVE,
        need: Need::WriteMesh,
        read_only: false,
        schema: schema::<input::MeshSave>,
        parse: parse::<input::MeshSave>,
        description: "Keep this system's mesh (.graphit/mesh.yaml) current in the same change as the code: record an interface it provides, a dependency it consumes (target: the registered system it uses, by id, name or alias; never a new name for a known system), a resource it uses or owns (kind resource, no target), an outside system it uses (side external: id, name, hosts as aliases), an alias other systems call it by, or its description. Save whenever you write, edit or find code that provides or uses something across a system boundary; evidence points at that code. A name a lookup finds similar to a registered system is refused with the candidates: use one, or confirm it is distinct.",
        surfaces: ROOT,
    },
    Entry {
        name: MESH_DELETE,
        need: Need::WriteMesh,
        read_only: false,
        schema: schema::<input::MeshDelete>,
        parse: parse::<input::MeshDelete>,
        description: "Remove from this system's mesh an interface or dependency the code no longer has (target narrows to one), an alias, an outside system nothing uses any more, or the description.",
        surfaces: ROOT,
    },
    Entry {
        name: KNOWLEDGE_SEARCH,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: schema::<input::KnowledgeSearch>,
        parse: parse::<input::KnowledgeSearch>,
        description: "Search Knowledge pages.",
        surfaces: ALL,
    },
    Entry {
        name: KNOWLEDGE_GET,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: schema::<input::KnowledgeGet>,
        parse: parse::<input::KnowledgeGet>,
        description: "Read one Knowledge page by slug or by its source path.",
        surfaces: ALL,
    },
    Entry {
        name: KNOWLEDGE_LIST,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: schema::<input::KnowledgeList>,
        parse: parse::<input::KnowledgeList>,
        description: "List Knowledge pages (heads), lint findings or the sync log.",
        surfaces: ALL,
    },
    Entry {
        name: MEMORY_SEARCH,
        need: Need::Read(Module::Memory),
        read_only: true,
        schema: schema::<input::MemorySearch>,
        parse: parse::<input::MemorySearch>,
        description: "Search memories by text, or list them with filters when text is omitted.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_GET,
        need: Need::Read(Module::Memory),
        read_only: true,
        schema: schema::<input::MemoryGet>,
        parse: parse::<input::MemoryGet>,
        description: "Read one memory, optionally with its history.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_SAVE,
        need: Need::WriteMemory,
        read_only: false,
        schema: schema::<input::MemorySave>,
        parse: parse::<input::MemorySave>,
        description: "Create a memory (no id) or update one (id); absent fields are kept.",
        surfaces: AGENTS,
    },
    Entry {
        name: MEMORY_DELETE,
        need: Need::WriteMemory,
        read_only: false,
        schema: schema::<input::MemoryDelete>,
        parse: parse::<input::MemoryDelete>,
        description: "Delete one memory.",
        surfaces: AGENTS,
    },
    Entry {
        name: DREAM_APPLY,
        need: Need::WriteMemory,
        read_only: false,
        schema: schema::<input::DreamApply>,
        parse: parse::<input::DreamApply>,
        description: "Apply a Dream consolidation of the project's memories (the `dream` prompt): folds and deletions checked against current revisions; any invalid action rejects the whole proposal.",
        surfaces: ROOT,
    },
    Entry {
        name: ANSWER_SEARCH,
        need: Need::Read(Module::Answer),
        read_only: true,
        schema: schema::<input::AnswerSearch>,
        parse: parse::<input::AnswerSearch>,
        description: "Search saved Answers (explanations kept from Live search or saved by agents) by text, or list the newest when text is omitted. Scope user (default on Root) is your private Answers, project the shared ones.",
        surfaces: ALL,
    },
    Entry {
        name: ANSWER_GET,
        need: Need::Read(Module::Answer),
        read_only: true,
        schema: schema::<input::AnswerGet>,
        parse: parse::<input::AnswerGet>,
        description: "Read one Answer's document, optionally with its revisions (history) and its question-and-refinement thread.",
        surfaces: ALL,
    },
    Entry {
        name: ANSWER_SAVE,
        need: Need::WriteAnswer,
        read_only: false,
        schema: schema::<input::AnswerSave>,
        parse: parse::<input::AnswerSave>,
        description: "Create an Answer (no id: question and markdown document) or revise one (id: the whole document, or a replacement of one quoted passage). revision is the one you read; a changed Answer is refused.",
        surfaces: AGENTS,
    },
    Entry {
        name: ANSWER_DELETE,
        need: Need::WriteAnswer,
        read_only: false,
        schema: schema::<input::AnswerDelete>,
        parse: parse::<input::AnswerDelete>,
        description: "Delete one Answer; its history stays readable.",
        surfaces: AGENTS,
    },
    Entry {
        name: ANSWER_SHARE,
        need: Need::WriteAnswer,
        read_only: false,
        schema: schema::<input::AnswerShare>,
        parse: parse::<input::AnswerShare>,
        description: "List your Answers with their share state and the project's shared ones (list), share a private Answer with the project (share), or take back one you shared (unshare).",
        surfaces: ROOT,
    },
    Entry {
        name: TASK_FIND,
        need: Need::Read(Module::Task),
        read_only: true,
        schema: schema::<input::TaskFind>,
        parse: parse::<input::TaskFind>,
        description: "List or search tasks (default) or sessions; text switches to ranked search.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_GET,
        need: Need::Read(Module::Task),
        read_only: true,
        schema: schema::<input::TaskGet>,
        parse: parse::<input::TaskGet>,
        description: "Read one task or session; a session includes its task heads.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_SAVE,
        need: Need::WriteTask,
        read_only: false,
        schema: schema::<input::TaskSave>,
        parse: parse::<input::TaskSave>,
        description: "Create (kind, no id) or update (id) a task or session; absent fields are kept.",
        surfaces: AGENTS,
    },
    Entry {
        name: TASK_NOTE,
        need: Need::NoteTask,
        read_only: false,
        schema: schema::<input::TaskNote>,
        parse: parse::<input::TaskNote>,
        description: "Record progress (default; overwrites) or add a comment to a task or session.",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_SEARCH,
        need: Need::Read(Module::Hub),
        read_only: true,
        schema: schema::<input::HubSearch>,
        parse: parse::<input::HubSearch>,
        description: "List installed Hub artifacts, or search a remote producer (remote).",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_READ,
        need: Need::Read(Module::Hub),
        read_only: true,
        schema: schema::<input::HubRead>,
        parse: parse::<input::HubRead>,
        description: "Read an installed artifact's manifest, or one of its files (path).",
        surfaces: AGENTS,
    },
    Entry {
        name: HUB_INSTALL,
        need: Need::WriteHub,
        read_only: false,
        schema: schema::<input::HubInstall>,
        parse: parse::<input::HubInstall>,
        description: "Install, update or remove a Hub artifact.",
        surfaces: ROOT,
    },
    Entry {
        name: PROJECTS,
        need: Need::AnyRead,
        read_only: true,
        schema: schema::<input::Projects>,
        parse: parse::<input::Projects>,
        description: "List known projects with their versions and checkouts.",
        surfaces: ROOT_LIVE,
    },
    Entry {
        name: REFERENCES,
        need: Need::AnyRead,
        read_only: true,
        schema: schema::<input::References>,
        parse: parse::<input::References>,
        description: "List references from and to a task, session or Knowledge page.",
        surfaces: AGENTS,
    },
    Entry {
        name: MODULE_SKILL,
        need: Need::AnyRead,
        read_only: true,
        schema: schema::<input::ModuleSkill>,
        parse: parse::<input::ModuleSkill>,
        description: "Read a module skill (task, memory, ast, hub, knowledge, mesh) or one of its references.",
        surfaces: AGENTS,
    },
    Entry {
        name: GIT,
        need: Need::InspectGit,
        read_only: true,
        schema: schema::<input::Git>,
        parse: parse::<input::Git>,
        description: "Read git status, or the worktree or staged diff when diff is set.",
        surfaces: ROLE,
    },
];

/// Entries a surface serves, in catalogue order.
pub(crate) fn surface(surface: Surface) -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(move |entry| entry.on(surface))
}

/// Find the entry a branded tool name refers to on one surface.
/// The relationships `ast_reach` follows unless told otherwise.
pub(crate) const REACH_RELATIONSHIPS: [&str; 2] = ["CALLS", "REFERENCES"];
/// The entity properties a reach returns.
pub(crate) const REACH_PROPERTIES: [&str; 6] = [
    "entity_key",
    "name",
    "path",
    "start_line",
    "end_line",
    "lang",
];
/// Move `ast_reach` arguments into the graph server's reach input.
pub(crate) fn reach_input(
    args: &mut serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if let Some(key) = args.remove("key") {
        out.insert("anchor_key".into(), key);
    }
    if let Some(label) = args.remove("label").filter(|label| !label.is_null()) {
        out.insert("anchor_label".into(), label);
    }
    let take = |args: &mut serde_json::Map<String, Value>, key: &str, default: Value| {
        args.remove(key)
            .filter(|value| !value.is_null())
            .unwrap_or(default)
    };
    out.insert(
        "direction".into(),
        take(args, "direction", Value::from("incoming")),
    );
    out.insert("depth".into(), take(args, "depth", Value::from(1)));
    out.insert(
        "relationships".into(),
        take(
            args,
            "relationships",
            Value::from(REACH_RELATIONSHIPS.to_vec()),
        ),
    );
    out.insert("limit".into(), take(args, "limit", Value::from(50)));
    out.insert("properties".into(), Value::from(REACH_PROPERTIES.to_vec()));
    out
}
pub(crate) fn find(brand: &Brand, surface: Surface, name: &str) -> Option<&'static Entry> {
    let suffix = name.strip_prefix(brand.key())?.strip_prefix('_')?;
    ENTRIES
        .iter()
        .find(|entry| entry.name == suffix && entry.on(surface))
}

/// Tool input schemas (schemars) and strict parsing (serde) share these types.
#[allow(dead_code)] // Fields are read by serde validation and schemars; handlers map the raw arguments.
pub(crate) mod input {
    use rmcp::schemars::{self, JsonSchema};
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    /// Project id, name, absolute dir (optionally `dir@version`) or `id@version` of an
    /// installed or imported context. Omitted: the current project.
    type Project = Option<String>;
    /// Opaque cursor from the previous page.
    type Cursor = Option<String>;
    /// With `project` = `id@version`: read that release where it is published (a Broker
    /// provider and the producing project id) instead of an installed copy. Nothing is installed.
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Published {
        pub provider: String,
        pub producer: String,
    }

    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Lines {
        pub start: Option<u64>,
        pub end: Option<u64>,
    }

    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum AstMode {
        Fts,
        Semantic,
        Vector,
        Hybrid,
    }
    #[derive(
        Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema, clap::ValueEnum,
    )]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum TextMode {
        Fts,
        Semantic,
        Hybrid,
    }
    /// A record kind `search` covers.
    #[derive(
        Clone,
        Copy,
        Debug,
        PartialEq,
        Eq,
        Hash,
        PartialOrd,
        Ord,
        Deserialize,
        Serialize,
        JsonSchema,
        clap::ValueEnum,
    )]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum SearchKind {
        Task,
        Session,
        Memory,
        Answer,
        Knowledge,
        Ast,
    }
    #[derive(
        Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema, clap::ValueEnum,
    )]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum SearchScope {
        Project,
        User,
        All,
    }
    #[derive(
        Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema, clap::ValueEnum,
    )]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum SearchSort {
        Relevance,
        Recent,
        Timeline,
    }
    #[derive(
        Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema, clap::ValueEnum,
    )]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Period {
        Day,
        Week,
        Month,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Scope {
        Project,
        User,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum ShareOperation {
        List,
        Share,
        Unshare,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum ShareState {
        All,
        Private,
        Shared,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Direction {
        Outgoing,
        Incoming,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Classification {
        Fact,
        Skill,
        Tension,
        Decision,
        Convention,
        Correction,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum RecordKind {
        Task,
        Session,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Status {
        Open,
        InProgress,
        Completed,
        Cancelled,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum NoteKind {
        Progress,
        Note,
        Decision,
        Problem,
        Lesson,
        Knowledge,
    }
    /// The closed Hub artifact type list.
    fn hub_type(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::Schema::try_from(serde_json::json!({"enum":graphit_hub::ArtifactType::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()}))
        .expect("object schema")
    }
    fn optional_hub_type(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        hub_type(generator)
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum HubAction {
        Install,
        Update,
        Remove,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum ListView {
        Heads,
        Lint,
        Log,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum ReferenceKind {
        Task,
        Session,
        Knowledge,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum SkillModule {
        Task,
        Memory,
        Ast,
        Hub,
        Knowledge,
        Mesh,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum Diff {
        Worktree,
        Staged,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Target {
        #[serde(rename = "type")]
        pub kind: String,
        pub id: String,
        pub scope: Option<String>,
        pub scope_id: Option<String>,
        pub context: Option<String>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Reference {
        pub target: Target,
        pub relation: String,
        pub field: Option<String>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Schedule {
        pub start_date: Option<String>,
        pub end_date: Option<String>,
        pub due_date: Option<String>,
    }

    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Search {
        pub text: String,
        /// Default hybrid; without an embedding model each source falls back to fts.
        pub mode: Option<TextMode>,
        /// Omitted: every kind.
        pub kinds: Option<Vec<SearchKind>>,
        /// project, user (your personal memories and Answers) or all (default).
        pub scope: Option<SearchScope>,
        /// Only hits updated at or after this: an RFC 3339 time, a date (YYYY-MM-DD) or a
        /// span back from now (7d, 2w). Undated hits (code) are left out.
        pub since: Option<String>,
        /// Only hits updated at or before this (a date includes the whole day).
        pub until: Option<String>,
        /// relevance (default), recent (newest first) or timeline (oldest first, bucketed).
        pub sort: Option<SearchSort>,
        /// Timeline bucket size; omitted: chosen from the hits' span.
        pub period: Option<Period>,
        /// At most 100 (default 20).
        pub limit: Option<u32>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstSearch {
        pub query: String,
        pub mode: Option<AstMode>,
        pub limit: Option<u32>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstQuery {
        pub cypher: String,
        pub params: Option<serde_json::Map<String, Value>>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstSchema {
        /// Also return example rows.
        pub sample: Option<bool>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstSource {
        pub path: Option<String>,
        pub entity: Option<String>,
        pub lines: Option<Lines>,
        pub pattern: Option<String>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstNeighborhood {
        pub key: String,
        pub label: String,
        pub relationship: Option<String>,
        pub direction: Option<Direction>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AstReach {
        /// Entity key, from search or query results.
        pub key: String,
        /// The entity's label; narrows the lookup.
        pub label: Option<String>,
        /// incoming (default): callers and what depends on it; outgoing: what it calls or uses.
        pub direction: Option<Direction>,
        /// Hops to follow, 1 to 8 (default 1).
        pub depth: Option<u8>,
        /// Relationships to follow (default CALLS and REFERENCES).
        pub relationships: Option<Vec<String>>,
        /// Entities to return, at most 1000 (default 50).
        pub limit: Option<u32>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct KnowledgeSearch {
        pub query: String,
        pub mode: Option<TextMode>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct KnowledgeGet {
        pub slug: Option<String>,
        /// Source path; read instead of a slug.
        pub path: Option<String>,
        pub lines: Option<Lines>,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct KnowledgeList {
        pub view: Option<ListView>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
        pub published: Option<Published>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct DreamApply {
        /// Each `{"action":"fold",…}` or `{"action":"delete",…}` of the `dream` prompt's schema.
        pub actions: Vec<serde_json::Value>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MemorySearch {
        /// Omitted: list with the filters.
        pub text: Option<String>,
        pub mode: Option<TextMode>,
        pub classification: Option<Classification>,
        pub tag: Option<String>,
        pub mandatory: Option<bool>,
        pub important: Option<bool>,
        pub deleted: Option<bool>,
        pub limit: Option<u32>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MemoryGet {
        pub id: String,
        pub history: Option<bool>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MemorySave {
        /// Omitted: create.
        pub id: Option<String>,
        pub title: Option<String>,
        pub body: Option<String>,
        pub classification: Option<Classification>,
        pub tags: Option<Vec<String>>,
        pub mandatory: Option<bool>,
        pub important: Option<bool>,
        pub references: Option<Vec<Reference>>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MemoryDelete {
        pub id: String,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AnswerSearch {
        /// Omitted: list the most recently updated Answers.
        pub text: Option<String>,
        pub mode: Option<TextMode>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AnswerGet {
        pub id: String,
        /// Include every revision.
        pub history: Option<bool>,
        /// Include the question and refinement thread.
        pub thread: Option<bool>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    /// A passage of the current document; without start and end (byte offsets) its text must
    /// occur exactly once.
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Quote {
        pub text: String,
        pub start: Option<u64>,
        pub end: Option<u64>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Replacement {
        pub quote: Quote,
        /// Markdown that replaces the quoted passage.
        pub text: String,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AnswerSave {
        /// Omitted: create (`question` and `document` required).
        pub id: Option<String>,
        pub question: Option<String>,
        /// Markdown; on update it replaces the whole document.
        pub document: Option<String>,
        /// Omitted: derived from the question.
        pub title: Option<String>,
        pub replacement: Option<Replacement>,
        /// The revision you read; omitted: the current one.
        pub revision: Option<u64>,
        /// Why the Answer changed.
        pub note: Option<String>,
        pub references: Option<Vec<Reference>>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AnswerDelete {
        pub id: String,
        /// The revision you read; omitted: the current one.
        pub revision: Option<u64>,
        pub scope: Option<Scope>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct AnswerShare {
        pub operation: ShareOperation,
        /// share: your private Answer; unshare: the shared Answer.
        pub id: Option<String>,
        /// The revision you read; omitted: the current one.
        pub revision: Option<u64>,
        /// list: which of your Answers (default all).
        pub state: Option<ShareState>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct TaskFind {
        pub kind: Option<RecordKind>,
        /// Ranked search text.
        pub text: Option<String>,
        pub mode: Option<TextMode>,
        pub status: Option<Status>,
        pub session_id: Option<String>,
        pub blocked: Option<bool>,
        pub flagged: Option<bool>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct TaskGet {
        pub id: String,
        pub history: Option<bool>,
        pub comments: Option<bool>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct TaskSave {
        /// Omitted: create (`kind` required).
        pub id: Option<String>,
        pub kind: Option<RecordKind>,
        pub title: Option<String>,
        pub description: Option<String>,
        pub strategy: Option<String>,
        pub session_id: Option<String>,
        pub parent_id: Option<String>,
        pub depends_on: Option<Vec<String>>,
        pub task_type: Option<String>,
        pub priority: Option<u8>,
        pub schedule: Option<Schedule>,
        pub acceptance: Option<Vec<String>>,
        pub flagged: Option<bool>,
        /// Full lowercase Git object id.
        pub commit: Option<String>,
        pub status: Option<Status>,
        pub references: Option<Vec<Reference>>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct TaskNote {
        pub id: String,
        pub body: String,
        pub kind: Option<NoteKind>,
        pub next_step: Option<String>,
        pub references: Option<Vec<Reference>>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct HubSearch {
        pub query: Option<String>,
        pub producer: Option<String>,
        pub provider: Option<String>,
        #[serde(rename = "type")]
        #[schemars(schema_with = "optional_hub_type")]
        pub kind: Option<graphit_hub::ArtifactType>,
        pub id: Option<String>,
        /// Search a remote producer instead of installed artifacts.
        pub remote: Option<bool>,
        pub limit: Option<u32>,
        pub cursor: Cursor,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct HubRead {
        #[serde(rename = "type")]
        #[schemars(schema_with = "hub_type")]
        pub kind: graphit_hub::ArtifactType,
        pub id: String,
        pub version: Option<String>,
        /// A file of the artifact; omitted: its manifest.
        pub path: Option<String>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct HubInstall {
        pub action: HubAction,
        #[serde(rename = "type")]
        #[schemars(schema_with = "hub_type")]
        pub kind: graphit_hub::ArtifactType,
        pub id: String,
        pub version: Option<String>,
        pub producer: Option<String>,
        pub provider: Option<String>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Projects {
        pub query: Option<String>,
        pub cursor: Cursor,
        /// The session's project: its checkout is the one marked `current`.
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct References {
        pub id: String,
        pub kind: ReferenceKind,
        pub direction: Option<Direction>,
        pub cursor: Cursor,
        pub project: Project,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum MeshOperation {
        Graph,
        System,
        Consumers,
        Providers,
        Impact,
        Drift,
        Outage,
        Lookup,
        File,
        History,
        Compare,
        Search,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum MeshKind {
        Http,
        Grpc,
        Graphql,
        Topic,
        Package,
        /// A table.
        Database,
        /// A database server, cache, search engine, object store or message broker.
        Resource,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum MeshVersions {
        Default,
        All,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum MeshSide {
        Provides,
        Consumes,
        /// A host or service name other systems use for this one.
        Alias,
        /// A system outside Graphit this one uses (identity: its id, such as `stripe`).
        External,
        /// What this system is for, in one sentence (identity: the sentence).
        Description,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum MeshNode {
        Project,
        Resource,
        External,
    }
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum MeshRole {
        Serves,
        Publishes,
        Owns,
        Exports,
        Calls,
        Subscribes,
        Links,
        Reads,
        Writes,
        Uses,
    }
    #[derive(Deserialize, Serialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MeshEvidence {
        /// Repository-relative path.
        pub path: String,
        pub line: Option<u32>,
        pub end_line: Option<u32>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Mesh {
        pub operation: MeshOperation,
        /// A project id, name or alias; for outage also a resource or outside system id from the
        /// graph (`resource:postgres://orders-db`, `external:stripe`). Omitted: the current project;
        /// for search, every system.
        pub system: Option<String>,
        /// The system's version (branch); omitted: the current checkout's, or the system's default.
        pub version: Option<String>,
        /// impact: required; consumers, providers, drift, search: a filter.
        pub kind: Option<MeshKind>,
        /// `GET /orders/{}`, `shop.v1.OrderService/*`, `kafka:orders.created`, `npm:left-pad`,
        /// `sql:orders`, `query.order`, `postgres://orders-db/orders`. impact: omitted means
        /// every interface of `kind`.
        pub identity: Option<String>,
        /// impact: hops of consumers to follow (1 to 8, default 3); outage: 1 to 12, default 6.
        pub depth: Option<usize>,
        /// graph: each system's default version (default) or all versions.
        pub versions: Option<MeshVersions>,
        /// lookup: a name, alias, host or id; omitted lists every registered system. search:
        /// words of an identity, target, name, note or description, or a route in any style.
        pub query: Option<String>,
        /// lookup: only projects, resources or outside systems.
        pub node: Option<MeshNode>,
        /// Read the mesh as it was then: an RFC 3339 time, or a date for the end of that day
        /// (UTC). Omitted: the latest. Not for file, history and search.
        pub at: Option<String>,
        /// system, consumers, providers, impact: the system's revision to read, with the others
        /// as they were when it was recorded. compare: the older revision (default: the one
        /// before `to_revision`).
        pub revision: Option<u64>,
        /// compare: the newer revision (default: the latest).
        pub to_revision: Option<u64>,
        /// history: only revisions older than this one (the answer's `next`).
        pub before: Option<u64>,
        /// history: revisions to return (default 20, at most 100). search: entries (default 50,
        /// at most 200).
        pub limit: Option<usize>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MeshSave {
        pub side: MeshSide,
        /// provides and consumes: required.
        pub kind: Option<MeshKind>,
        /// The interface or dependency identity (`GET /orders/{}`, `kafka:orders.created`,
        /// `npm:@shop/client`, `sql:orders`, `postgres://orders-db/orders`); the alias; the
        /// outside system's id; the description.
        pub identity: String,
        /// Omitted: serves/calls, publishes/subscribes, exports/links, owns/reads (table) or
        /// owns/uses (resource) by side.
        pub role: Option<MeshRole>,
        /// A package version or version requirement.
        pub version: Option<String>,
        /// consumes (not a resource): required, the system it uses: a project id, name or alias,
        /// or `external:<id>`, as lookup shows it.
        pub target: Option<String>,
        /// The name of a project not installed here, named by its id (from Hub search).
        pub target_name: Option<String>,
        /// A provider version (branch) to bind to instead of its default.
        pub target_version: Option<String>,
        /// external: its display name.
        pub name: Option<String>,
        /// external: its hosts and other names.
        pub aliases: Option<Vec<String>>,
        /// provides and consumes: where the code provides or uses it (required for agents).
        pub evidence: Option<Vec<MeshEvidence>>,
        /// Why the relation exists, or what the outside system is.
        pub note: Option<String>,
        /// Ids a refused save offered as similar that you checked and are different systems.
        pub confirm_distinct: Option<Vec<String>>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct MeshDelete {
        pub side: MeshSide,
        pub kind: Option<MeshKind>,
        /// The interface or dependency identity, alias or outside system id; omitted for the
        /// description.
        pub identity: Option<String>,
        /// Only the dependency on this system (id, name or `external:<id>`).
        pub target: Option<String>,
        pub project: Project,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct ModuleSkill {
        pub module: SkillModule,
        pub reference: Option<String>,
    }
    #[derive(Deserialize, JsonSchema)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Git {
        /// Omitted: status only.
        pub diff: Option<Diff>,
        pub project: Project,
    }
}

/// The MCP input schema of one input type, without the type's title or dialect noise.
fn schema<T: rmcp::schemars::JsonSchema + std::any::Any>() -> Value {
    let mut schema = rmcp::handler::server::common::schema_for_type::<T>()
        .as_ref()
        .clone();
    schema.remove("title");
    schema.remove("$schema");
    Value::Object(schema)
}
/// Strict parse of one call's arguments into its input type.
fn parse<T: serde::de::DeserializeOwned>(
    args: &serde_json::Map<String, Value>,
) -> Result<(), serde_json::Error> {
    serde_json::from_value::<T>(Value::Object(args.clone())).map(drop)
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

/// The local project a web MCP caller's `project` argument names, or the current one.
/// Installed contexts are not offered to web MCP callers.
pub(crate) fn local_project(
    snapshot: &crate::live_project_selections::LiveProjectSnapshot,
    project: Option<Value>,
) -> Result<&(ProjectPaths, ProjectId, VersionContext), &'static str> {
    let index = match project {
        None => snapshot.current.ok_or("project_unavailable")?,
        Some(Value::String(project)) => {
            match resolve_project(&project, &snapshot.projects, snapshot.current)? {
                Target::Local(index) => index,
                Target::Context { .. } => return Err("project_context_unsupported"),
            }
        }
        Some(_) => return Err("invalid_project"),
    };
    Ok(&snapshot.projects[index])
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
        // `<checkout>@<version>`: the checkout is known, so the version may contain `/`.
        let split = projects.iter().find_map(|(paths, _, _)| {
            let rest = selector.strip_prefix(paths.root().to_str()?)?;
            let version = rest.strip_prefix('@').filter(|v| !v.is_empty())?;
            Some((paths.root(), version))
        });
        return match split {
            Some((root, version)) => crate::live_project_selections::select_project_version(
                projects,
                root,
                Some(version),
            )
            .map(Target::Local)
            .map_err(|code| match code {
                "selection_ambiguous" => "project_ambiguous",
                _ => "project_unavailable",
            }),
            None => whole,
        };
    }
    let (name, version) = match selector.rsplit_once('@') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => (name, Some(version)),
        // `@version`: the current project at that version.
        Some(("", version)) if !version.is_empty() => {
            let (root, _, _) = current
                .and_then(|index| projects.get(index))
                .ok_or("project_unavailable")?;
            return crate::live_project_selections::select_project_version(
                projects,
                root.root(),
                Some(version),
            )
            .map(Target::Local)
            .map_err(|_| "project_unavailable");
        }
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

/// The native record operation and input of one Memory tool call.
pub(crate) fn memory_input(
    name: &str,
    mut args: serde_json::Map<String, Value>,
) -> (&'static str, Value) {
    use serde_json::json;
    type Args = serde_json::Map<String, Value>;
    fn move_key(from: &mut Args, to: &mut Args, key: &str, renamed: &str) {
        if let Some(value) = from.remove(key) {
            to.insert(renamed.into(), value);
        }
    }
    let mut out = Args::new();
    match name {
        MEMORY_SEARCH => {
            let mut filter = Args::new();
            for key in ["classification", "tag", "mandatory", "important"] {
                move_key(&mut args, &mut filter, key, key);
            }
            let Some(text) = args.remove("text") else {
                return ("memory_list", Value::Object(filter));
            };
            out.insert("text".into(), text);
            out.insert(
                "top_k".into(),
                args.remove("limit").unwrap_or_else(|| json!(20)),
            );
            move_key(&mut args, &mut out, "mode", "mode");
            move_key(&mut args, &mut out, "deleted", "include_deleted_history");
            out.insert("filter".into(), Value::Object(filter));
            ("memory_search", Value::Object(out))
        }
        MEMORY_GET => {
            let history = args.remove("history") == Some(Value::Bool(true));
            move_key(&mut args, &mut out, "id", "id");
            let operation = if history {
                "memory_history"
            } else {
                "memory_get"
            };
            (operation, Value::Object(out))
        }
        MEMORY_DELETE => {
            move_key(&mut args, &mut out, "id", "id");
            ("memory_delete", Value::Object(out))
        }
        _ => {
            let operation = if args.contains_key("id") {
                "memory_update"
            } else {
                "memory_create"
            };
            (operation, Value::Object(args))
        }
    }
}

/// The Answer operation, its scope (`user` or `project`) and input of one Answer tool call.
/// `default_scope` applies when the call names none.
pub(crate) fn answer_input(
    name: &str,
    mut args: serde_json::Map<String, Value>,
    default_scope: &'static str,
) -> Result<(&'static str, &'static str, Value), &'static str> {
    type Args = serde_json::Map<String, Value>;
    fn move_key(from: &mut Args, to: &mut Args, key: &str, renamed: &str) {
        if let Some(value) = from.remove(key).filter(|value| !value.is_null()) {
            to.insert(renamed.into(), value);
        }
    }
    fn offset(args: &mut Args, out: &mut Args) -> Result<(), &'static str> {
        match args.remove("cursor") {
            None | Some(Value::Null) => Ok(()),
            Some(Value::String(cursor)) => {
                let offset: u64 = cursor.parse().map_err(|_| "invalid_cursor")?;
                out.insert("offset".into(), offset.into());
                Ok(())
            }
            Some(_) => Err("invalid_cursor"),
        }
    }
    let scope = match args.remove("scope").as_ref().and_then(Value::as_str) {
        Some("user") => "user",
        Some("project") => "project",
        Some(_) => return Err("invalid_scope"),
        None => default_scope,
    };
    let mut out = Args::new();
    let operation = match name {
        ANSWER_SEARCH => {
            move_key(&mut args, &mut out, "limit", "limit");
            if args.contains_key("text") {
                move_key(&mut args, &mut out, "text", "text");
                move_key(&mut args, &mut out, "mode", "mode");
                "answer_search"
            } else {
                offset(&mut args, &mut out)?;
                "answer_list"
            }
        }
        ANSWER_GET => {
            for key in ["id", "history", "thread"] {
                move_key(&mut args, &mut out, key, key);
            }
            "answer_get"
        }
        ANSWER_SAVE => {
            for key in [
                "id",
                "question",
                "document",
                "title",
                "replacement",
                "revision",
                "note",
                "references",
            ] {
                move_key(&mut args, &mut out, key, key);
            }
            "answer_save"
        }
        ANSWER_DELETE => {
            move_key(&mut args, &mut out, "id", "id");
            move_key(&mut args, &mut out, "revision", "revision");
            "answer_delete"
        }
        ANSWER_SHARE => {
            let operation = args.remove("operation");
            match operation.as_ref().and_then(Value::as_str) {
                Some("list") => {
                    move_key(&mut args, &mut out, "state", "state");
                    move_key(&mut args, &mut out, "limit", "limit");
                    offset(&mut args, &mut out)?;
                    return Ok(("answer_shares", "user", Value::Object(out)));
                }
                Some(operation @ ("share" | "unshare")) => {
                    if !args.contains_key("id") {
                        return Err("id_required");
                    }
                    move_key(&mut args, &mut out, "id", "id");
                    move_key(&mut args, &mut out, "revision", "revision");
                    return Ok(if operation == "share" {
                        ("answer_share", "user", Value::Object(out))
                    } else {
                        ("answer_unshare", "project", Value::Object(out))
                    });
                }
                _ => return Err("invalid_operation"),
            }
        }
        _ => return Err("unknown_tool"),
    };
    Ok((operation, scope, Value::Object(out)))
}

/// The native record operation of a mesh tool; its arguments (without `project`) are the input.
pub(crate) fn mesh_operation(name: &str) -> &'static str {
    match name {
        MESH_SAVE => "mesh_save",
        MESH_DELETE => "mesh_delete",
        _ => "mesh_read",
    }
}

/// The native record operation and input of one `references` call.
pub(crate) fn references_input(
    mut args: serde_json::Map<String, Value>,
) -> Result<(&'static str, Value), &'static str> {
    use serde_json::json;
    let take = |args: &mut serde_json::Map<String, Value>, key: &str| match args.remove(key) {
        Some(Value::String(value)) => Some(value),
        _ => None,
    };
    let id = args.remove("id").unwrap_or(Value::Null);
    let kind = take(&mut args, "kind");
    let incoming = take(&mut args, "direction").as_deref() == Some("incoming");
    let cursor_key = if incoming {
        "incoming_cursor"
    } else {
        "outgoing_cursor"
    };
    let mut input = serde_json::Map::new();
    input.insert("page_size".into(), json!(20));
    let operation = match kind.as_deref() {
        Some(kind @ ("task" | "session")) => {
            input.insert("focus".into(), json!({ kind: id }));
            if let Some(cursor) = args.remove("cursor") {
                input.insert(cursor_key.into(), cursor);
            }
            "task_references"
        }
        Some("knowledge") => {
            if incoming {
                input.insert(
                    "incoming".into(),
                    json!({"target_kind":"knowledge","id":id}),
                );
            } else {
                input.insert("outgoing".into(), id);
            }
            if let Some(cursor) = decode_cursor(args.remove("cursor"))? {
                input.insert(cursor_key.into(), cursor);
            }
            "knowledge_references"
        }
        _ => return Err("invalid_kind"),
    };
    Ok((operation, Value::Object(input)))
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
        // Templates may name exactly these tools (graphit-runtime checks them).
        assert_eq!(names(ENTRIES.iter()), graphit_runtime::AGENT_TOOLS);
        assert_eq!(
            names(surface(Surface::Root)),
            [
                "search",
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "ast_reach",
                "mesh",
                "mesh_save",
                "mesh_delete",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "memory_search",
                "memory_get",
                "memory_save",
                "memory_delete",
                "dream_apply",
                "answer_search",
                "answer_get",
                "answer_save",
                "answer_delete",
                "answer_share",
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
                "search",
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "ast_reach",
                "mesh",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "memory_search",
                "memory_get",
                "answer_search",
                "answer_get",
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
                "search",
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_neighborhood",
                "ast_reach",
                "mesh",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "answer_search",
                "answer_get",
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
                "search",
                "memory_search",
                "memory_get",
                "memory_save",
                "memory_delete",
                "answer_search",
                "answer_get",
                "answer_save",
                "answer_delete",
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
                "search",
                "ast_search",
                "ast_query",
                "ast_schema",
                "ast_source",
                "ast_reach",
                "mesh",
                "knowledge_search",
                "knowledge_get",
                "knowledge_list",
                "answer_search",
                "answer_get",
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
