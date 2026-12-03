//! CLI commands over the agent catalogue. Each command serializes to one catalogue input and
//! is called on `/mcp` with JSON delivery; CLI-only operations use `/admin/mcp`.
use crate::agent_catalog::input::{
    AstMode, Classification, Direction, ListView, NoteKind, RecordKind, ReferenceKind, Scope,
    Status, TextMode,
};
use clap::{Args, Subcommand, builder::TypedValueParser};
use graphit_core::project_paths::InstallationPaths;
use graphit_hub::ArtifactType;
use graphit_hub::policy::RequestContext;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{io, path::PathBuf, sync::Arc, time::Instant};

/// The daemon surface that serves a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mount {
    /// The agent catalogue on `/mcp`.
    Catalog,
    /// CLI-only operations on the hidden `/admin/mcp`.
    Admin,
}

/// One prepared tool call. `tool` is unbranded (`task_find`, `projects_labels_set`).
#[derive(Clone)]
pub struct Call {
    pub mount: Mount,
    pub tool: &'static str,
    pub args: Map<String, Value>,
    /// The call reads or writes a project: an omitted `project` becomes the current checkout.
    pub scoped: bool,
}
impl Call {
    /// A catalogue call from raw arguments, for in-process callers and tests.
    pub fn new(tool: &'static str, args: Value) -> Self {
        let Value::Object(args) = args else {
            panic!("catalogue arguments are an object");
        };
        Self {
            mount: Mount::Catalog,
            tool,
            args,
            scoped: false,
        }
    }
    fn catalog(tool: &'static str, input: impl Serialize) -> io::Result<Self> {
        let Value::Object(args) = serde_json::to_value(input).map_err(io::Error::other)? else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        Ok(Self {
            mount: Mount::Catalog,
            tool,
            args,
            scoped: true,
        })
    }
    /// Insert an argument the command line does not spell directly.
    fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.args.insert(key.into(), value.into());
        self
    }
    /// The project selector this call carries, if any.
    pub fn project(&self) -> Option<&str> {
        self.args.get("project").and_then(Value::as_str)
    }
    pub fn set_project(&mut self, project: Option<String>) {
        match project {
            Some(project) => self.args.insert("project".into(), project.into()),
            None => self.args.remove("project"),
        };
    }
}

/// `--project`: a project id, name, directory or installed context `id@version`.
#[derive(Args, Serialize, Default, Clone)]
pub struct Project {
    /// Project id, name, directory, or installed context `id@version` (default: current checkout).
    #[arg(long, value_name = "PROJECT")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// An optional `--start`/`--end` line window.
#[derive(Args, Serialize, Default)]
pub struct Lines {
    /// First line (1-based).
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<u64>,
    /// Last line, inclusive.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
}
impl Lines {
    fn is_empty(&self) -> bool {
        self.start.is_none() && self.end.is_none()
    }
}

/// A reference written `TYPE:ID:RELATION`.
fn reference(text: &str) -> Result<Value, String> {
    let mut parts = text.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(kind), Some(id), Some(relation))
            if [kind, id, relation].iter().all(|part| !part.is_empty()) =>
        {
            Ok(json!({"target":{"type":kind,"id":id},"relation":relation}))
        }
        _ => Err("expected TYPE:ID:RELATION".into()),
    }
}

// ---------------------------------------------------------------- task

#[derive(Subcommand)]
pub enum TaskCommand {
    /// Find tasks or sessions by text and filters.
    Find(TaskFind),
    /// Read one task or session.
    Get(TaskGet),
    /// Create (no --id) or change a task or session.
    Save(Box<TaskSave>),
    /// Add a progress note, decision, problem or lesson.
    Note(TaskNote),
    /// Write every session and task as one JSON document.
    Export(TaskExport),
}
#[derive(Args, Serialize)]
pub struct TaskFind {
    /// Ranked search text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<RecordKind>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<TextMode>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<Status>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flagged: Option<bool>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct TaskGet {
    pub id: String,
    /// Include the latest events.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// Include comments and notes.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub comments: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize, Default)]
pub struct Schedule {
    #[arg(long, value_name = "DATE")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[arg(long, value_name = "DATE")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[arg(long, value_name = "DATE")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
}
impl Schedule {
    fn is_empty(&self) -> bool {
        self.start_date.is_none() && self.end_date.is_none() && self.due_date.is_none()
    }
}
#[derive(Args, Serialize)]
pub struct TaskSave {
    /// Task or session to change; omitted creates one (--kind required).
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<RecordKind>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    /// Task this one waits for; repeat for each.
    #[arg(long, value_name = "TASK_ID")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[command(flatten)]
    #[serde(skip_serializing_if = "Schedule::is_empty")]
    pub schedule: Schedule,
    /// Acceptance criterion; repeat for each.
    #[arg(long)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acceptance: Vec<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flagged: Option<bool>,
    /// Full Git commit id.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<Status>,
    /// Reference written TYPE:ID:RELATION; repeat for each.
    #[arg(long = "reference", value_name = "TYPE:ID:RELATION", value_parser = reference)]
    #[serde(rename = "references", skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Value>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct TaskNote {
    pub id: String,
    pub body: String,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<NoteKind>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args)]
pub struct TaskExport {
    /// Write here instead of standard output.
    #[arg(long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub project: Project,
}
impl TaskCommand {
    pub fn call(&self) -> io::Result<Call> {
        match self {
            Self::Find(input) => Call::catalog("task_find", input),
            Self::Get(input) => Call::catalog("task_get", input),
            Self::Save(input) => Call::catalog("task_save", input),
            Self::Note(input) => Call::catalog("task_note", input),
            Self::Export(input) => Call::catalog("task_find", &input.project),
        }
    }
}

/// Page through `task_find`, then `task_get` each record with history and comments.
pub async fn export(client: &Client<'_>, project: Option<&str>) -> io::Result<Value> {
    let mut dump = json!({"sessions":[],"tasks":[]});
    for (kind, key) in [("session", "sessions"), ("task", "tasks")] {
        let mut cursor: Option<String> = None;
        loop {
            let mut args =
                Map::from_iter([("kind".into(), json!(kind)), ("limit".into(), json!(100))]);
            if let Some(project) = project {
                args.insert("project".into(), project.into());
            }
            if let Some(cursor) = cursor.take() {
                args.insert("cursor".into(), cursor.into());
            }
            let page = client.call("task_find", args).await?;
            for item in page["items"].as_array().into_iter().flatten() {
                let mut args = Map::from_iter([
                    ("id".into(), item["id"].clone()),
                    ("history".into(), true.into()),
                    ("comments".into(), true.into()),
                ]);
                if let Some(project) = project {
                    args.insert("project".into(), project.into());
                }
                let record = client.call("task_get", args).await?;
                dump[key].as_array_mut().expect("array").push(record);
            }
            match page["cursor"].as_str() {
                Some(next) => cursor = Some(next.to_owned()),
                None => break,
            }
        }
    }
    Ok(dump)
}

// ---------------------------------------------------------------- memory

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// Search records; without TEXT, list them.
    Search(MemorySearch),
    /// Read one record.
    Get(MemoryGet),
    /// Create (no --id) or change a record.
    Save(MemorySave),
    /// Delete a record; its history is kept.
    Delete(MemoryDelete),
}
#[derive(Args, Serialize, Default)]
pub struct MemoryScope {
    /// Project records (default) or the user's personal records.
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<Scope>,
}
impl MemoryScope {
    fn user(&self) -> bool {
        matches!(self.scope, Some(Scope::User))
    }
}
#[derive(Args, Serialize)]
pub struct MemorySearch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<TextMode>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    classification: Option<Classification>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mandatory: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub important: Option<bool>,
    /// Also search the history of deleted records.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[command(flatten)]
    #[serde(flatten)]
    pub scope: MemoryScope,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct MemoryGet {
    pub id: String,
    /// Include the revision history.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub scope: MemoryScope,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct MemorySave {
    /// Record to change; omitted creates one.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Markdown body.
    #[arg(long, conflicts_with = "body_file")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Read the body from a UTF-8 file, or `-` for standard input.
    #[arg(long, value_name = "FILE")]
    #[serde(skip)]
    pub body_file: Option<PathBuf>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    classification: Option<Classification>,
    /// Tag; repeat for each. Replaces the record's tags.
    #[arg(long = "tag", value_name = "TAG")]
    #[serde(rename = "tags", skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mandatory: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub important: Option<bool>,
    #[command(flatten)]
    #[serde(flatten)]
    pub scope: MemoryScope,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct MemoryDelete {
    pub id: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub scope: MemoryScope,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
impl MemoryCommand {
    pub fn call(&mut self, max_input_bytes: usize) -> io::Result<Call> {
        let (call, user) = match self {
            Self::Search(input) => (Call::catalog("memory_search", &*input)?, input.scope.user()),
            Self::Get(input) => (Call::catalog("memory_get", &*input)?, input.scope.user()),
            Self::Delete(input) => (Call::catalog("memory_delete", &*input)?, input.scope.user()),
            Self::Save(input) => {
                if let Some(path) = input.body_file.take() {
                    input.body = Some(read_body(&path, max_input_bytes)?);
                }
                (Call::catalog("memory_save", &*input)?, input.scope.user())
            }
        };
        Ok(Call {
            scoped: !user,
            ..call
        })
    }
}
fn read_body(path: &std::path::Path, maximum: usize) -> io::Result<String> {
    use io::Read;
    let reader: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(std::fs::File::open(path)?)
    };
    let mut bytes = Vec::new();
    reader
        .take(maximum.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "body exceeds the input limit",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "body must be UTF-8"))
}

// ---------------------------------------------------------------- references

/// List references from (or, with --direction incoming, to) a record.
#[derive(Args, Serialize)]
pub struct References {
    pub id: String,
    #[arg(long, value_enum)]
    kind: ReferenceKind,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    direction: Option<Direction>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
impl References {
    pub fn call(&self) -> io::Result<Call> {
        Call::catalog("references", self)
    }
}

// ---------------------------------------------------------------- knowledge

#[derive(Subcommand)]
pub enum KnowledgeCommand {
    /// Search Knowledge pages.
    Search(KnowledgeSearch),
    /// Read one page by slug or source path.
    Get(KnowledgeGet),
    /// List pages (heads), lint findings or the change log.
    List(KnowledgeList),
    /// Answer a question from the pages with the configured model.
    Ask(KnowledgeAsk),
}
#[derive(Args, Serialize)]
pub struct KnowledgeSearch {
    pub query: String,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<TextMode>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
#[command(group(clap::ArgGroup::new("page").args(["slug", "path"]).required(true)))]
pub struct KnowledgeGet {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// Source path of the page instead of its slug.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[command(flatten)]
    #[serde(skip_serializing_if = "Lines::is_empty")]
    pub lines: Lines,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct KnowledgeList {
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<ListView>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct KnowledgeAsk {
    pub question: String,
    /// A model the default agent lists (`graphit agents models`); omitted: its own default.
    #[arg(long, default_value = "")]
    pub model: String,
    /// Answer from this page only; repeat for each.
    #[arg(long = "slug", value_name = "SLUG")]
    #[serde(rename = "slugs", skip_serializing_if = "Vec::is_empty")]
    pub slugs: Vec<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
impl KnowledgeCommand {
    pub fn call(&self) -> io::Result<Call> {
        match self {
            Self::Search(input) => Call::catalog("knowledge_search", input),
            Self::Get(input) => Call::catalog("knowledge_get", input),
            Self::List(input) => Call::catalog("knowledge_list", input),
            Self::Ask(input) => Call::catalog("knowledge_ask", input),
        }
    }
}

// ---------------------------------------------------------------- ast

#[derive(Subcommand)]
pub enum AstCommand {
    /// Search code entities by text or meaning.
    Search(AstSearch),
    /// Run readonly Cypher on the code graph.
    Query(AstQuery),
    /// Show graph labels and relations; --sample adds example rows.
    Schema(AstSchema),
    /// Read source by path or entity, optionally a line window or pattern.
    Source(AstSource),
    /// List graph neighbours of one entity.
    Neighborhood(AstNeighborhood),
}
#[derive(Args, Serialize)]
pub struct AstSearch {
    pub query: String,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<AstMode>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct AstQuery {
    pub cypher: String,
    /// Typed parameter NAME=JSON; repeat for each.
    #[arg(long = "param", value_name = "NAME=JSON", value_parser = json_parameter)]
    #[serde(skip)]
    pub parameters: Vec<(String, Value)>,
    /// Literal string parameter NAME=TEXT; repeat for each.
    #[arg(long = "param-string", value_name = "NAME=TEXT", value_parser = string_parameter)]
    #[serde(skip)]
    pub string_parameters: Vec<(String, Value)>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
fn parameter_parts(text: &str) -> Result<(&str, &str), String> {
    let (name, value) = text.split_once('=').ok_or("expected NAME=VALUE")?;
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err("parameter name must be nonempty, without whitespace or controls".into());
    }
    Ok((name, value))
}
fn json_parameter(text: &str) -> Result<(String, Value), String> {
    let (name, value) = parameter_parts(text)?;
    Ok((
        name.into(),
        serde_json::from_str(value).map_err(|e| e.to_string())?,
    ))
}
fn string_parameter(text: &str) -> Result<(String, Value), String> {
    let (name, value) = parameter_parts(text)?;
    Ok((name.into(), Value::String(value.into())))
}
#[derive(Args, Serialize)]
pub struct AstSchema {
    /// Also return example rows.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sample: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
#[command(group(clap::ArgGroup::new("target").args(["path", "entity"]).required(true)))]
pub struct AstSource {
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Entity name or key.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    #[command(flatten)]
    #[serde(skip_serializing_if = "Lines::is_empty")]
    pub lines: Lines,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct AstNeighborhood {
    /// Entity key.
    pub key: String,
    #[arg(long)]
    pub label: String,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relationship: Option<String>,
    #[arg(long, value_enum)]
    #[serde(skip_serializing_if = "Option::is_none")]
    direction: Option<Direction>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
impl AstCommand {
    pub fn call(&self) -> io::Result<Call> {
        match self {
            Self::Search(input) => Call::catalog("ast_search", input),
            Self::Query(input) => {
                let mut params = Map::new();
                for (name, value) in input.parameters.iter().chain(&input.string_parameters) {
                    if params.insert(name.clone(), value.clone()).is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("duplicate Cypher parameter: {name}"),
                        ));
                    }
                }
                let call = Call::catalog("ast_query", input)?;
                Ok(if params.is_empty() {
                    call
                } else {
                    call.with("params", params)
                })
            }
            Self::Schema(input) => Call::catalog("ast_schema", input),
            Self::Source(input) => Call::catalog("ast_source", input),
            Self::Neighborhood(input) => Call::catalog("ast_neighborhood", input),
        }
    }
}

// ---------------------------------------------------------------- projects and hub

/// Registered projects and their checkouts.
#[derive(Args, Serialize)]
pub struct ProjectList {
    /// Name filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}
impl ProjectList {
    pub fn call(&self) -> io::Result<Call> {
        Ok(Call {
            scoped: false,
            ..Call::catalog("projects", self)?
        })
    }
}

/// The CLI accepts exactly the catalogue's Hub artifact types.
pub(crate) fn hub_type() -> impl TypedValueParser<Value = ArtifactType> {
    clap::builder::PossibleValuesParser::new(ArtifactType::ALL.map(ArtifactType::as_str)).map(
        |name| {
            *ArtifactType::ALL
                .iter()
                .find(|kind| kind.as_str() == name)
                .expect("a listed Hub type")
        },
    )
}
#[derive(Args, Serialize)]
pub struct HubSearch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub producer: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[arg(long = "type", value_parser = hub_type())]
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<ArtifactType>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Search a remote provider instead of installed artifacts.
    #[arg(long)]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remote: bool,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct HubRead {
    #[arg(long = "type", value_parser = hub_type())]
    #[serde(rename = "type")]
    pub kind: ArtifactType,
    #[arg(long)]
    pub id: String,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// A file of the artifact; omitted reads its manifest.
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
#[derive(Args, Serialize)]
pub struct HubTarget {
    #[arg(long = "type", value_parser = hub_type())]
    #[serde(rename = "type")]
    pub kind: ArtifactType,
    #[arg(long)]
    pub id: String,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub producer: Option<String>,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: Project,
}
impl HubSearch {
    pub fn call(&self) -> io::Result<Call> {
        Call::catalog("hub_search", self)
    }
}
impl HubRead {
    pub fn call(&self) -> io::Result<Call> {
        Call::catalog("hub_read", self)
    }
}
impl HubTarget {
    /// `install`, `update` or `remove` through the one catalogue install tool.
    pub fn call(&self, action: &str) -> io::Result<Call> {
        Ok(Call::catalog("hub_install", self)?.with("action", action))
    }
}

// ---------------------------------------------------------------- transport

/// The tool's own failure, delivered as `{error:{code,message}}`.
#[derive(Debug)]
pub struct ToolError {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}
impl std::error::Error for ToolError {}
impl ToolError {
    fn from_result(result: &CallToolResult) -> Self {
        let body = result.structured_content.as_ref();
        let error = body
            .and_then(|value| value.get("error"))
            .unwrap_or(&Value::Null);
        let text = || {
            result
                .content
                .iter()
                .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Self {
            code: error["code"].as_str().unwrap_or("failed").to_owned(),
            message: error["message"].as_str().map_or_else(text, str::to_owned),
        }
    }
}

/// One authenticated connection to a daemon mount.
pub struct Client<'a> {
    installation: &'a InstallationPaths,
    original: &'a RequestContext<'a>,
    mount: Mount,
    connection: rmcp::service::RunningService<rmcp::RoleClient, ()>,
}
impl<'a> Client<'a> {
    pub async fn connect(
        installation: &'a InstallationPaths,
        mount: Mount,
        original: &'a RequestContext<'a>,
    ) -> io::Result<Self> {
        refuse_role_context()?;
        original.check()?;
        let address = crate::source_entry::address(installation, original).await?;
        let http = http_client()?;
        let connection = match mount {
            Mount::Catalog => {
                crate::ast_source::connect_catalog(installation, address, &http, original, ())
                    .await?
            }
            Mount::Admin => {
                crate::ast_source::connect_admin(installation, address, &http, original, ()).await?
            }
        };
        Ok(Self {
            installation,
            original,
            mount,
            connection,
        })
    }
    /// Call one tool; a tool failure becomes a [`ToolError`].
    pub async fn call(&self, tool: &str, args: Map<String, Value>) -> io::Result<Value> {
        let original = self.original;
        if serde_json::to_vec(&args)?.len() > original.content_limits().max_input_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "input exceeds the limit",
            ));
        }
        let name = match self.mount {
            Mount::Catalog => self
                .installation
                .brand()
                .mcp_tool_name(&[tool])
                .map_err(io::Error::other)?,
            Mount::Admin => format!("graphit_{tool}"),
        };
        let deadline = tokio::time::Instant::from_std(original.snapshot().required_deadline()?);
        let request = CallToolRequestParams::new(name).with_arguments(args);
        let result = tokio::select! {
            result = self.connection.peer().call_tool(request) => result.map_err(io::Error::other)?,
            () = original.cancellation().cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            () = tokio::time::sleep_until(deadline) => return Err(io::ErrorKind::TimedOut.into()),
        };
        if result.is_error == Some(true) {
            return Err(io::Error::other(ToolError::from_result(&result)));
        }
        Ok(result.structured_content.clone().unwrap_or_else(|| {
            Value::String(
                result
                    .content
                    .iter()
                    .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
                    .collect(),
            )
        }))
    }
    pub async fn close(self) {
        // A completed call stays completed even when the session close fails.
        let _ = self.connection.cancel().await;
    }
}

/// One handler call by name (`ast_query` reaches `graphit_ast_query`) on the route unit
/// tests compose with `source_server::Handlers::serve`.
#[cfg(test)]
pub(crate) async fn handler_call(
    installation: &InstallationPaths,
    tool: &str,
    args: Value,
    original: &RequestContext<'_>,
) -> io::Result<Value> {
    let Value::Object(args) = args else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let address = crate::source_entry::address(installation, original).await?;
    // The production client: the caller's Original bounds the call, as for `call`.
    let connection =
        crate::ast_source::connect_handlers(installation, address, &http_client()?, original, ())
            .await?;
    let client = Client {
        installation,
        original,
        mount: Mount::Admin,
        connection,
    };
    let result = client.call(tool, args).await;
    client.close().await;
    result
}

/// Loopback HTTP for Source calls; no timeout of its own, the caller's Original bounds each request.
fn http_client() -> io::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(io::Error::other)
}

/// One call on a fresh connection.
pub async fn call(
    installation: &InstallationPaths,
    call: Call,
    original: &RequestContext<'_>,
) -> io::Result<Value> {
    let client = Client::connect(installation, call.mount, original).await?;
    let result = client.call(call.tool, call.args).await;
    client.close().await;
    result
}

fn refuse_role_context() -> io::Result<()> {
    if [
        "GRAPHIT_ROLE_BEARER",
        "GRAPHIT_ROLE_REFERENCE",
        "GRAPHIT_ROLE_SELECTION",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "root CLI commands are unavailable in a managed-role context",
        ));
    }
    Ok(())
}

/// Text results print verbatim; anything else prints as one JSON line.
pub fn write(output: &mut impl io::Write, value: &Value) -> io::Result<()> {
    match value {
        Value::String(text) => {
            output.write_all(text.as_bytes())?;
            if !text.ends_with('\n') {
                output.write_all(b"\n")?;
            }
            Ok(())
        }
        value => {
            serde_json::to_writer(&mut *output, value)?;
            output.write_all(b"\n")
        }
    }
}

/// The checkout's current version (Git branch or the non-Git default) as the daemon names it.
pub async fn checkout_version(
    installation: &InstallationPaths,
    root: &std::path::Path,
    original: &RequestContext<'_>,
) -> io::Result<String> {
    original.check()?;
    let project = graphit_core::project_paths::ProjectPaths::at(root, installation)?;
    let snapshot = Arc::clone(original.snapshot());
    let version = tokio::task::spawn_blocking(move || {
        snapshot.check()?;
        let remaining = snapshot
            .required_deadline()?
            .checked_duration_since(Instant::now())
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
        let checkout = graphit_core::git_checkout::GitCheckout::inspect(
            project.root(),
            remaining,
            snapshot.cancellation(),
        )
        .map_err(io::Error::other)?;
        snapshot.check()?;
        let version = graphit_core::version_context::VersionContext::select(
            &project,
            checkout.as_checkout(),
            "",
            None,
            "",
        )?;
        Ok::<_, io::Error>(version.version().to_owned())
    })
    .await
    .map_err(io::Error::other)??;
    original.check()?;
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    enum Cli {
        #[command(subcommand)]
        Task(TaskCommand),
        #[command(subcommand)]
        Memory(MemoryCommand),
        #[command(subcommand)]
        Ast(AstCommand),
        #[command(subcommand)]
        Knowledge(KnowledgeCommand),
    }
    fn call(args: &[&str]) -> Call {
        match Cli::try_parse_from(std::iter::once("graphit").chain(args.iter().copied())).unwrap() {
            Cli::Task(command) => command.call(),
            Cli::Memory(mut command) => command.call(1 << 20),
            Cli::Ast(command) => command.call(),
            Cli::Knowledge(command) => command.call(),
        }
        .unwrap()
    }

    #[test]
    fn commands_serialize_to_catalogue_inputs_that_the_catalogue_accepts() {
        let cases: &[(&[&str], &str, Value)] = &[
            (
                &[
                    "task",
                    "find",
                    "needle",
                    "--kind",
                    "task",
                    "--status",
                    "in_progress",
                    "--blocked",
                ],
                "task_find",
                json!({"text":"needle","kind":"task","status":"in_progress","blocked":true}),
            ),
            (
                &["task", "get", "T1", "--history"],
                "task_get",
                json!({"id":"T1","history":true}),
            ),
            (
                &[
                    "task",
                    "save",
                    "--kind",
                    "task",
                    "--title",
                    "T",
                    "--session-id",
                    "S",
                    "--acceptance",
                    "works",
                    "--due-date",
                    "2026-12-01",
                    "--reference",
                    "knowledge:page:implements",
                    "--flagged",
                ],
                "task_save",
                json!({"kind":"task","title":"T","session_id":"S","acceptance":["works"],
                    "schedule":{"due_date":"2026-12-01"},"flagged":true,
                    "references":[{"target":{"type":"knowledge","id":"page"},"relation":"implements"}]}),
            ),
            (
                &[
                    "task",
                    "note",
                    "T1",
                    "done",
                    "--kind",
                    "decision",
                    "--project",
                    "p",
                ],
                "task_note",
                json!({"id":"T1","body":"done","kind":"decision","project":"p"}),
            ),
            (
                &["memory", "search", "--mandatory"],
                "memory_search",
                json!({"mandatory":true}),
            ),
            (
                &[
                    "memory",
                    "save",
                    "--title",
                    "T",
                    "--body",
                    "B",
                    "--tag",
                    "a",
                    "--important=false",
                    "--scope",
                    "user",
                ],
                "memory_save",
                json!({"title":"T","body":"B","tags":["a"],"important":false,"scope":"user"}),
            ),
            (
                &["ast", "query", "RETURN $x", "--param", "x=1"],
                "ast_query",
                json!({"cypher":"RETURN $x","params":{"x":1}}),
            ),
            (
                &["ast", "source", "--path", "src/lib.rs", "--start", "2"],
                "ast_source",
                json!({"path":"src/lib.rs","lines":{"start":2}}),
            ),
            (
                &["knowledge", "get", "intro"],
                "knowledge_get",
                json!({"slug":"intro"}),
            ),
        ];
        for (args, tool, expected) in cases {
            let call = call(args);
            assert_eq!(
                (call.tool, Value::Object(call.args.clone())),
                (*tool, expected.clone())
            );
            let entry = crate::agent_catalog::ENTRIES
                .iter()
                .find(|e| e.name == *tool)
                .unwrap();
            entry
                .check(&call.args)
                .unwrap_or_else(|e| panic!("{tool}: {e}"));
        }
        assert!(!call(&["memory", "get", "M", "--scope", "user"]).scoped);
        assert!(Cli::try_parse_from(["graphit", "task", "save", "--reference", "bad"]).is_err());
        assert!(Cli::try_parse_from(["graphit", "ast", "source"]).is_err());
    }

    #[test]
    fn hub_type_accepts_every_catalogue_type() {
        #[derive(Parser)]
        struct Search {
            #[command(flatten)]
            search: HubSearch,
        }
        for kind in graphit_hub::ArtifactType::ALL {
            let parsed = Search::try_parse_from(["hub", "--type", kind.as_str()]).unwrap();
            assert_eq!(parsed.search.kind, Some(kind));
        }
        assert!(Search::try_parse_from(["hub", "--type", "other"]).is_err());
    }
}
