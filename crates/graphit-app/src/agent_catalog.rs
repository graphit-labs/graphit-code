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
pub(crate) const KNOWLEDGE_SEARCH: &str = "knowledge_search";
pub(crate) const KNOWLEDGE_GET: &str = "knowledge_get";
pub(crate) const KNOWLEDGE_LIST: &str = "knowledge_list";
pub(crate) const KNOWLEDGE_ASK: &str = "knowledge_ask";
pub(crate) const MEMORY_SEARCH: &str = "memory_search";
pub(crate) const MEMORY_GET: &str = "memory_get";
pub(crate) const MEMORY_SAVE: &str = "memory_save";
pub(crate) const MEMORY_DELETE: &str = "memory_delete";
pub(crate) const DREAM_APPLY: &str = "dream_apply";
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
        name: KNOWLEDGE_ASK,
        need: Need::Read(Module::Knowledge),
        read_only: true,
        schema: schema::<input::KnowledgeAsk>,
        parse: parse::<input::KnowledgeAsk>,
        description: "Answer a question from Knowledge pages.",
        surfaces: ROOT,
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
        description: "Read a module skill (task, memory, ast, hub, knowledge) or one of its references.",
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
    #[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, clap::ValueEnum)]
    #[schemars(crate = "rmcp::schemars")]
    #[serde(rename_all = "snake_case")]
    #[value(rename_all = "snake_case")]
    pub(crate) enum TextMode {
        Fts,
        Semantic,
        Hybrid,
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
    pub(crate) struct KnowledgeAsk {
        pub question: String,
        /// A model the default agent lists; omitted: the agent's own default.
        #[serde(default)]
        pub model: String,
        pub slugs: Option<Vec<String>>,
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
                "dream_apply",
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
