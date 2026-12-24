//! Generic writers, one per format family. They render the files Graphit installs for an
//! agent; `apply` merges them into the project without touching foreign content.
use super::{
    AgentSpec, HookBinding, HookEvent, HookFamily, Instructions, McpShape, PluginKind,
    SubagentFormat, Wire,
};
use serde_json::{Value, json};
use std::path::PathBuf;

/// Inputs the host files are rendered from. Nothing here is read from the environment.
pub struct Context<'a> {
    /// Server name and marker, e.g. `graphit`.
    pub brand: &'a str,
    /// The MCP server program and arguments.
    pub mcp_command: &'a str,
    pub mcp_args: &'a [String],
    /// Variables Codex passes through to the MCP server (`env_vars`).
    pub mcp_env_vars: &'a [String],
    /// The hook argv for one agent and event, program first.
    pub hook_argv: &'a dyn Fn(HookEvent) -> Vec<String>,
    /// Text of the managed AGENTS.md block.
    pub mandates: &'a str,
    pub roles: &'a [Role],
    pub timeout_secs: u64,
    /// Kimi Code's global configuration directory (`$KIMI_CODE_HOME`), when known.
    pub kimi_home: Option<PathBuf>,
    /// The user's Claude instruction file that gets the `@AGENTS.md` import, if any
    /// (see [`claude_import_target`]).
    pub claude_import: Option<PathBuf>,
}

/// Claude Code reads AGENTS.md natively, but only when no CLAUDE.md, `.claude/CLAUDE.md` or
/// CLAUDE.local.md exists. The first of those that exists gets the managed `@AGENTS.md` import.
pub fn claude_import_target(root: &std::path::Path) -> Option<PathBuf> {
    ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| root.join(path).is_file())
}

/// A helper subagent rendered from Graphit's role templates.
pub struct Role {
    pub name: String,
    pub description: String,
    pub body: String,
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Json,
    Toml,
}

/// One managed piece of a file. Absolute paths are global; others are project relative.
#[derive(Clone, Debug, PartialEq)]
pub enum HostFile {
    /// A marked Markdown block inside a shared text file.
    Block { path: PathBuf, body: String },
    /// Keys owned by Graphit inside a structured file, plus defaults set only when absent.
    Keys {
        path: PathBuf,
        format: Format,
        keys: Vec<(Vec<String>, Value)>,
        defaults: Vec<(Vec<String>, Value)>,
    },
    /// Array entries Graphit owns, recognised by `marker`. Every array under `parent` is
    /// swept for old entries, then `entries` are appended under their keys.
    Entries {
        path: PathBuf,
        format: Format,
        parent: Vec<String>,
        marker: String,
        entries: Vec<(String, Value)>,
        defaults: Vec<(Vec<String>, Value)>,
    },
    /// A whole file Graphit owns.
    File {
        path: PathBuf,
        content: String,
        executable: bool,
    },
}
impl HostFile {
    /// The same piece in another file.
    pub fn with_path(mut self, to: PathBuf) -> Self {
        match &mut self {
            Self::Block { path, .. }
            | Self::Keys { path, .. }
            | Self::Entries { path, .. }
            | Self::File { path, .. } => *path = to,
        }
        self
    }
    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::Block { path, .. }
            | Self::Keys { path, .. }
            | Self::Entries { path, .. }
            | Self::File { path, .. } => path,
        }
    }
}

/// The marker that identifies Graphit's hook entries inside shared hook arrays.
pub const HOOK_MARKER: &str = "_session-hook";

/// Render every file Graphit installs for one agent, in a stable order.
pub fn render(spec: &AgentSpec, ctx: &Context<'_>) -> Vec<HostFile> {
    let mut files = vec![HostFile::Block {
        path: "AGENTS.md".into(),
        body: ctx.mandates.trim().to_owned(),
    }];
    if spec.instructions == Instructions::ClaudeImport
        && let Some(path) = &ctx.claude_import
    {
        files.push(HostFile::Block {
            path: path.clone(),
            body: "@AGENTS.md".into(),
        });
    }
    files.extend(mcp(spec, ctx));
    files.extend(hooks(spec, ctx));
    files.extend(subagents(spec, ctx));
    files
}

fn strings(values: &[String]) -> Value {
    json!(values)
}
fn keys(path: &str, format: Format, entry: &[&str], value: Value) -> HostFile {
    HostFile::Keys {
        path: path.into(),
        format,
        keys: vec![(entry.iter().map(|k| (*k).to_owned()).collect(), value)],
        defaults: Vec::new(),
    }
}

fn mcp(spec: &AgentSpec, ctx: &Context<'_>) -> Option<HostFile> {
    server_entry(
        spec.binding,
        spec.mcp,
        ctx.brand,
        ctx.mcp_command,
        ctx.mcp_args,
        ctx.mcp_env_vars,
    )
}

/// The stdio MCP server entry `name` → `command args…` in the agent's project config, in its
/// own spelling; `None` when the agent has no project MCP file. `env_vars` (variables passed
/// through to the server) apply to Codex only.
pub fn server_entry(
    binding: super::NativeBinding,
    mcp: super::Mcp,
    name: &str,
    command: &str,
    args: &[String],
    env_vars: &[String],
) -> Option<HostFile> {
    let file = mcp.file;
    let argv = || {
        let mut argv = vec![command.to_owned()];
        argv.extend(args.iter().cloned());
        json!(argv)
    };
    let stdio = |kind: Option<&str>| {
        let mut entry = json!({"command": command, "args": strings(args)});
        if let Some(kind) = kind {
            entry["type"] = kind.into();
        }
        entry
    };
    Some(match mcp.shape {
        McpShape::None => return None,
        McpShape::Servers { stdio_type } => {
            keys(file, Format::Json, &["mcpServers", name], stdio(stdio_type))
        }
        McpShape::TomlServers => {
            let mut entry = stdio(None);
            if !env_vars.is_empty() && binding == super::NativeBinding::Codex {
                entry["env_vars"] = strings(env_vars);
            }
            keys(file, Format::Toml, &["mcp_servers", name], entry)
        }
        McpShape::OpenCode => keys(
            file,
            Format::Json,
            &["mcp", "servers", name],
            json!({"type": "local", "command": argv()}),
        ),
        McpShape::Kilo => keys(
            file,
            Format::Json,
            &["mcp", name],
            json!({"type": "local", "command": argv()}),
        ),
        McpShape::Amp => keys(file, Format::Json, &["amp.mcpServers", name], stdio(None)),
        McpShape::Zed => keys(file, Format::Json, &["context_servers", name], stdio(None)),
        McpShape::Crush => keys(file, Format::Json, &["mcp", name], stdio(Some("stdio"))),
        McpShape::Vibe => {
            let mut entry = json!({"name": name, "transport": "stdio"});
            entry["command"] = command.into();
            entry["args"] = strings(args);
            HostFile::Entries {
                path: file.into(),
                format: Format::Toml,
                parent: Vec::new(),
                marker: format!("name = \"{name}\""),
                entries: vec![("mcp_servers".into(), entry)],
                defaults: Vec::new(),
            }
        }
    })
}

/// Hook timeout in seconds; session-end hooks must finish within the hosts' short budgets.
fn timeout(hook: &HookBinding, ctx: &Context<'_>) -> u64 {
    if hook.event == HookEvent::SessionEnd {
        ctx.timeout_secs.min(3)
    } else {
        ctx.timeout_secs
    }
}
fn shell(argv: &[String]) -> String {
    shlex::try_join(argv.iter().map(String::as_str)).unwrap_or_else(|_| argv.join(" "))
}
fn command(hook: &HookBinding, ctx: &Context<'_>) -> String {
    shell(&(ctx.hook_argv)(hook.event))
}

fn hooks(spec: &AgentSpec, ctx: &Context<'_>) -> Vec<HostFile> {
    let events = spec.hooks.events;
    let entries = |entry: &dyn Fn(&HookBinding) -> Value| {
        events
            .iter()
            .map(|hook| (hook.native.to_owned(), entry(hook)))
            .collect::<Vec<_>>()
    };
    match spec.hooks.family {
        HookFamily::None | HookFamily::KiroProfile => Vec::new(),
        HookFamily::Grouped {
            file,
            wrapped,
            timeout_ms,
            owned,
        } => {
            let entries = entries(&|hook| {
                let seconds = timeout(hook, ctx);
                let timeout = if timeout_ms { seconds * 1000 } else { seconds };
                // An explicit empty matcher: Cursor skips Claude entries without one.
                json!({"matcher": "", "hooks": [
                    {"type": "command", "command": command(hook, ctx), "timeout": timeout}
                ]})
            });
            if owned {
                let mut hooks = serde_json::Map::new();
                for (event, entry) in entries {
                    hooks
                        .entry(event)
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .expect("hook array")
                        .push(entry);
                }
                let document = if wrapped {
                    json!({"hooks": hooks})
                } else {
                    Value::Object(hooks)
                };
                vec![owned_json(file, &document)]
            } else {
                vec![HostFile::Entries {
                    path: file.into(),
                    format: Format::Json,
                    parent: if wrapped { vec!["hooks".into()] } else { Vec::new() },
                    marker: HOOK_MARKER.into(),
                    entries,
                    defaults: Vec::new(),
                }]
            }
        }
        HookFamily::Cursor { file } => vec![HostFile::Entries {
            path: file.into(),
            format: Format::Json,
            parent: vec!["hooks".into()],
            marker: HOOK_MARKER.into(),
            entries: entries(&|hook| {
                json!({"type": "command", "command": command(hook, ctx), "timeout": timeout(hook, ctx)})
            }),
            defaults: vec![(vec!["version".into()], json!(1))],
        }],
        HookFamily::Copilot { file } => {
            let mut hooks = serde_json::Map::new();
            for (event, entry) in entries(&|hook| {
                json!({"type": "command", "bash": command(hook, ctx), "timeoutSec": timeout(hook, ctx)})
            }) {
                hooks.insert(event, json!([entry]));
            }
            vec![owned_json(file, &json!({"version": 1, "hooks": hooks}))]
        }
        HookFamily::Antigravity { file } => {
            let mut group = serde_json::Map::from_iter([("enabled".to_owned(), json!(true))]);
            for (event, entry) in entries(&|hook| {
                json!({"type": "command", "command": command(hook, ctx), "timeout": timeout(hook, ctx)})
            }) {
                group.insert(event, json!([entry]));
            }
            vec![keys(
                file,
                Format::Json,
                &[&format!("{}-context", ctx.brand)],
                Value::Object(group),
            )]
        }
        HookFamily::KimiToml { file } => {
            let Some(home) = &ctx.kimi_home else {
                return Vec::new();
            };
            vec![HostFile::Entries {
                path: home.join(file),
                format: Format::Toml,
                parent: Vec::new(),
                marker: HOOK_MARKER.into(),
                entries: events
                    .iter()
                    .map(|hook| {
                        let entry = json!({"event": hook.native, "command": command(hook, ctx), "timeout": timeout(hook, ctx)});
                        ("hooks".to_owned(), entry)
                    })
                    .collect(),
                defaults: Vec::new(),
            }]
        }
        HookFamily::VibeToml { file } => vec![HostFile::Entries {
            path: file.into(),
            format: Format::Toml,
            parent: Vec::new(),
            marker: HOOK_MARKER.into(),
            entries: events
                .iter()
                .map(|hook| {
                    let entry = json!({
                        "name": format!("{}-{}", ctx.brand, hook.native.replace('_', "-")),
                        "type": hook.native,
                        "command": command(hook, ctx),
                        "timeout": timeout(hook, ctx),
                    });
                    ("hooks".to_owned(), entry)
                })
                .collect(),
            defaults: Vec::new(),
        }],
        HookFamily::Scripts { dir } => events
            .iter()
            .map(|hook| HostFile::File {
                path: PathBuf::from(dir).join(hook.native),
                content: format!(
                    "#!/bin/sh\n# Managed by {brand}: runs the {brand} context hook.\nexec {command}\n",
                    brand = ctx.brand,
                    command = command(hook, ctx),
                ),
                executable: true,
            })
            .collect(),
        HookFamily::Plugin { kind, file } => vec![HostFile::File {
            path: file.into(),
            content: plugin(kind, spec, ctx),
            executable: false,
        }],
    }
}

fn owned_json(file: &str, document: &Value) -> HostFile {
    let mut content = serde_json::to_string_pretty(document).expect("JSON value");
    content.push('\n');
    HostFile::File {
        path: file.into(),
        content,
        executable: false,
    }
}

/// The hook commands a plugin runs, keyed by native event name.
fn plugin_commands(spec: &AgentSpec, ctx: &Context<'_>) -> String {
    let commands = spec
        .hooks
        .events
        .iter()
        .filter(|hook| hook.wire != Wire::Observe)
        .map(|hook| (hook.native.to_owned(), json!((ctx.hook_argv)(hook.event))))
        .collect::<serde_json::Map<_, _>>();
    serde_json::to_string_pretty(&commands).expect("JSON value")
}

const PLUGIN_RUNNER: &str = r#"
// Runs one Graphit hook command and returns its text, or "" on any failure.
function graphitContext(event, cwd) {
  const argv = COMMANDS[event];
  if (!argv) return Promise.resolve("");
  return new Promise((resolve) => {
    const child = execFile(argv[0], argv.slice(1), { cwd, timeout: TIMEOUT_MS, maxBuffer: 1 << 20, windowsHide: true },
      (error, stdout) => resolve(error ? "" : String(stdout).trim()));
    // The hook reads a payload until end of input; a plugin sends none.
    child.stdin?.end();
  });
}
"#;

fn plugin(kind: PluginKind, spec: &AgentSpec, ctx: &Context<'_>) -> String {
    let header = format!(
        "// Managed by {brand}. Edits are reported as conflicts by `{brand} sync`.\nimport {{ execFile }} from \"node:child_process\";\n\nconst COMMANDS = {commands};\nconst TIMEOUT_MS = {timeout};\n{runner}",
        brand = ctx.brand,
        commands = plugin_commands(spec, ctx),
        timeout = ctx.timeout_secs * 1000,
        runner = PLUGIN_RUNNER,
    );
    let body = match kind {
        // OpenCode 2 rebuilds the system prompt before every model call, so the text is
        // cached per session for a few seconds instead of calling Graphit each time.
        PluginKind::OpenCode => {
            r#"
const cache = new Map();
async function cached(event, session, cwd) {
  const key = `${event}:${session}`;
  const hit = cache.get(key);
  if (hit && Date.now() - hit.at < 30000) return hit.text;
  const text = await graphitContext(event, cwd);
  cache.set(key, { at: Date.now(), text });
  return text;
}

export default {
  id: "graphit",
  async setup(ctx) {
    const cwd = ctx.location?.directory ?? process.cwd();
    const push = (event) => async (input) => {
      const text = await cached(event, input.sessionID, cwd);
      if (text && Array.isArray(input.system)) input.system.push({ type: "text", text });
    };
    const registrations = [
      await ctx.session.hook("context", push("context")),
      await ctx.session.hook("compaction", push("compaction")),
    ];
    return async () => { await Promise.all(registrations.map((r) => r.dispose())); };
  },
};
"#
        }
        PluginKind::Kilo => {
            r#"
export const GraphitPlugin = async ({ directory }) => ({
  "experimental.chat.system.transform": async (_input, output) => {
    const text = await graphitContext("experimental.chat.system.transform", directory);
    if (text && Array.isArray(output.system)) output.system.push(text);
  },
  "experimental.session.compacting": async (_input, output) => {
    const text = await graphitContext("experimental.session.compacting", directory);
    if (text && Array.isArray(output.context)) output.context.push(text);
  },
});
export default GraphitPlugin;
"#
        }
        PluginKind::Amp => {
            r#"
export default function (amp) {
  amp.on("agent.start", async (event) => {
    const text = await graphitContext("agent.start", event?.cwd ?? process.cwd());
    return text ? { message: text } : undefined;
  });
}
"#
        }
        PluginKind::Pi => {
            r#"
export default function (pi) {
  pi.on("before_agent_start", async (_event, ctx) => {
    const text = await graphitContext("before_agent_start", ctx?.cwd ?? process.cwd());
    return text ? { message: { customType: "graphit", content: text, display: false } } : undefined;
  });
}
"#
        }
    };
    format!("{header}{body}")
}

fn yaml_string(value: &str) -> String {
    // A JSON string is a valid double-quoted YAML scalar.
    serde_json::to_string(value).expect("JSON string")
}

fn role_body(role: &Role, mcp: bool, enforced_read_only: bool) -> String {
    let mut body = role.body.trim().to_owned();
    if !mcp {
        body.push_str("\n\nThis agent cannot give subagents Graphit's MCP tools. Use the files you can read, and report what needs a Graphit query back to the main agent.");
    }
    if role.read_only && !enforced_read_only {
        body.push_str("\n\nStay read-only: do not edit files or run commands that change them.");
    }
    body.push('\n');
    body
}

fn subagents(spec: &AgentSpec, ctx: &Context<'_>) -> Vec<HostFile> {
    let subagents = spec.subagents;
    let Some(dir) = subagents.dir else {
        return Vec::new();
    };
    if subagents.format == SubagentFormat::Hub {
        return Vec::new();
    }
    ctx.roles
        .iter()
        .map(|role| {
            let path = PathBuf::from(dir).join(format!("{}.{}", role.name, subagents.extension));
            let content = match subagents.format {
                SubagentFormat::VibeToml => {
                    let mut table = toml_edit::DocumentMut::new();
                    table["agent_type"] = toml_edit::value("subagent");
                    table["display_name"] = toml_edit::value(role.name.as_str());
                    table["description"] = toml_edit::value(role.description.as_str());
                    table["instructions"] = toml_edit::value(role_body(role, subagents.mcp, false));
                    format!("# Managed by {}.\n{table}", ctx.brand)
                }
                _ => {
                    let (fields, enforced) = markdown_fields(spec, role);
                    format!(
                        "---\n{fields}---\n\n{}",
                        role_body(role, subagents.mcp, enforced)
                    )
                }
            };
            HostFile::File {
                path,
                content,
                executable: false,
            }
        })
        .collect()
}

/// Frontmatter per agent, and whether it enforces read-only roles.
fn markdown_fields(spec: &AgentSpec, role: &Role) -> (String, bool) {
    use super::NativeBinding as B;
    let mut fields = String::new();
    if spec.binding != B::Kilo {
        fields.push_str(&format!("name: {}\n", role.name));
    }
    fields.push_str(&format!(
        "description: {}\n",
        yaml_string(&role.description)
    ));
    let mut enforced = false;
    match spec.binding {
        B::Droid => fields.push_str("model: inherit\n"),
        B::Grok => fields.push_str("mcpInheritance: all\n"),
        B::Kilo => {
            fields.push_str("mode: subagent\n");
            if role.read_only {
                fields.push_str("permission:\n  edit: deny\n  bash: deny\n");
                enforced = true;
            }
        }
        // A `tools` allowlist strips MCP tools in Auggie; a denylist keeps them.
        B::Auggie if role.read_only => {
            fields.push_str("disabled_tools: [edit, write]\n");
            enforced = true;
        }
        _ => {}
    }
    (fields, enforced)
}

#[cfg(test)]
pub(crate) mod tests;

/// A module skill installed globally: it points the agent at the full guide, which the MCP
/// server renders for whatever project the session is in.
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// Every file Graphit installs for one agent in its user configuration (absolute paths), so
/// each session of the agent in any folder gets the instructions, the MCP server, the context
/// hooks or plugin, the helper roles and the skills.
pub fn render_global(
    spec: &AgentSpec,
    ctx: &Context<'_>,
    global: &super::global::Global,
    root: &std::path::Path,
    home: &std::path::Path,
    skills: &[Skill],
    version: &str,
) -> Vec<HostFile> {
    use super::global::{Global, Plugin, Roles};
    let place = |path: &str| Global::place(root, home, path);
    let mut files = Vec::new();
    if let Some(path) = global.instructions {
        files.push(HostFile::Block {
            path: place(path),
            body: ctx.mandates.trim().to_owned(),
        });
    }
    if let Some((file, shape)) = global.mcp {
        let mcp = super::Mcp {
            file: "",
            shape: shape.unwrap_or(spec.mcp.shape),
        };
        if let Some(entry) = server_entry(
            spec.binding,
            mcp,
            ctx.brand,
            ctx.mcp_command,
            ctx.mcp_args,
            ctx.mcp_env_vars,
        ) {
            files.push(entry.with_path(place(file)));
        }
    }
    for file in hooks(spec, ctx).into_iter().chain(subagents(spec, ctx)) {
        if file.path().is_absolute() {
            files.push(file);
        } else if let Some(path) = global.map_path(root, home, file.path()) {
            files.push(file.with_path(path));
        }
    }
    if let Some((dir, format)) = global.roles {
        for role in ctx.roles {
            let body = role_body(role, true, false);
            let (name, content) = match format {
                Roles::Markdown | Roles::OpenCode => {
                    let mut fields = format!(
                        "name: {}\ndescription: {}\n",
                        role.name,
                        yaml_string(&role.description)
                    );
                    if format == Roles::OpenCode {
                        fields.push_str("mode: subagent\n");
                    }
                    (
                        format!("{}.md", role.name),
                        format!("---\n{fields}---\n\n{body}"),
                    )
                }
                Roles::CodexToml => {
                    let mut table = toml_edit::DocumentMut::new();
                    table["name"] = toml_edit::value(role.name.as_str());
                    table["description"] = toml_edit::value(role.description.as_str());
                    table["developer_instructions"] = toml_edit::value(body);
                    (
                        format!("{}.toml", role.name),
                        format!("# Managed by {}.\n{table}", ctx.brand),
                    )
                }
            };
            files.push(HostFile::File {
                path: place(dir).join(name),
                content,
                executable: false,
            });
        }
    }
    if let Some(dir) = global.skills {
        for skill in skills {
            files.push(HostFile::File {
                path: place(dir).join(&skill.name).join("SKILL.md"),
                content: format!(
                    "---\nname: {}\ndescription: {}\n---\n\n{}\n",
                    skill.name,
                    yaml_string(&skill.description),
                    skill.body.trim()
                ),
                executable: false,
            });
        }
    }
    if global.plugin == Some(Plugin::Claude) {
        let description = format!(
            "{} code graph, service mesh, docs, memory, tasks and Hub in every session",
            ctx.brand
        );
        let pretty = |value: Value| {
            let mut text = serde_json::to_string_pretty(&value).expect("JSON value");
            text.push('\n');
            text
        };
        files.push(HostFile::File {
            path: root.join(".claude-plugin/marketplace.json"),
            content: pretty(json!({
                "name": ctx.brand,
                "owner": {"name": ctx.brand},
                "plugins": [{"name": ctx.brand, "source": format!("./{}", ctx.brand), "description": description}],
            })),
            executable: false,
        });
        files.push(HostFile::File {
            path: root.join(ctx.brand).join(".claude-plugin/plugin.json"),
            content: pretty(
                json!({"name": ctx.brand, "version": version, "description": description}),
            ),
            executable: false,
        });
    }
    files
}
