//! Where each agent reads its user-level (global) configuration, so one install serves every
//! session of that agent in any folder. Paths follow the vendors' current documentation
//! (checked 2026-12-24); a piece the vendor does not document globally is left out, and
//! [`Global::limits`] says what the agent then lacks.
use super::{McpShape, NativeBinding};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// The directory an agent reads its user configuration from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Root {
    /// A directory under the home directory, replaced by `env` when it is set.
    Home {
        dir: &'static str,
        env: Option<&'static str>,
    },
    /// A directory under `$XDG_CONFIG_HOME` (default `~/.config`).
    XdgConfig { dir: &'static str },
    /// Graphit's own directory for the agent's plugin, which the agent then installs
    /// (Claude Code's local marketplace).
    Plugin,
}

/// How helper roles are written where the project install leaves them to the Hub pipeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Roles {
    /// Markdown with `name` and `description` frontmatter.
    Markdown,
    /// OpenCode: Markdown with `mode: subagent`.
    OpenCode,
    /// Codex TOML with `name`, `description` and `developer_instructions`.
    CodexToml,
}

/// An agent plugin Graphit writes and then asks the agent's CLI to install.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plugin {
    /// A Claude Code plugin in a local marketplace, installed at user scope.
    Claude,
}

#[derive(Clone, Copy, Debug)]
pub struct Global {
    pub root: Root,
    /// Where the Graphit instructions block goes, relative to the root (`~/` for the home
    /// directory). `None` when the agent has no global instruction file; its hooks and the
    /// MCP server instructions then carry the mandates.
    pub instructions: Option<&'static str>,
    /// The MCP config file, relative to the root, and its shape when it differs from the
    /// project one. `None` when the agent keeps no global MCP file Graphit can edit.
    pub mcp: Option<(&'static str, Option<McpShape>)>,
    /// Project hook, plugin and subagent paths (a trailing `/` maps a directory) and where
    /// they go relative to the root. A project file without a mapping is not installed.
    pub map: &'static [(&'static str, &'static str)],
    /// Skill directory, relative to the root or `~/`.
    pub skills: Option<&'static str>,
    /// Helper roles for agents whose project roles come from the Hub pipeline:
    /// the directory relative to the root and the format.
    pub roles: Option<(&'static str, Roles)>,
    pub plugin: Option<Plugin>,
    /// What a global install of this agent does not cover.
    pub limits: &'static [&'static str],
}

impl Global {
    /// The agent's configuration root. `home` is the user's home directory; `plugin_dir` is
    /// Graphit's directory for this agent's plugin.
    pub fn resolve_root(
        &self,
        env: &dyn Fn(&str) -> Option<OsString>,
        home: &Path,
        plugin_dir: &Path,
    ) -> PathBuf {
        let set = |key: &str| {
            env(key)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        match self.root {
            Root::Home { dir, env } => env.and_then(set).unwrap_or_else(|| home.join(dir)),
            Root::XdgConfig { dir } => set("XDG_CONFIG_HOME")
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join(dir),
            Root::Plugin => plugin_dir.to_owned(),
        }
    }
    /// `path` under the root, or under `home` when it starts with `~/`.
    pub fn place(root: &Path, home: &Path, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => root.join(path),
        }
    }
    /// Where a project-relative file goes, if this agent takes it globally.
    pub fn map_path(&self, root: &Path, home: &Path, project: &Path) -> Option<PathBuf> {
        let text = project.to_str()?;
        self.map.iter().find_map(|(from, to)| {
            if let Some(dir) = from.strip_suffix('/') {
                let rest = text.strip_prefix(dir)?.strip_prefix('/')?;
                Some(Self::place(root, home, to).join(rest))
            } else {
                (text == *from).then(|| Self::place(root, home, to))
            }
        })
    }
}

const fn home(dir: &'static str, env: Option<&'static str>) -> Root {
    Root::Home { dir, env }
}
const NONE: Global = Global {
    root: Root::Plugin,
    instructions: None,
    mcp: None,
    map: &[],
    skills: None,
    roles: None,
    plugin: None,
    limits: &[],
};

/// The agent's global layout, `None` when it documents no user-level configuration Graphit
/// can write.
pub fn global(binding: NativeBinding) -> Option<Global> {
    use NativeBinding as B;
    Some(match binding {
        B::Claude => Global {
            root: Root::Plugin,
            mcp: Some(("graphit/.mcp.json", None)),
            map: &[(".claude/settings.json", "graphit/hooks/hooks.json")],
            skills: Some("graphit/skills"),
            roles: Some(("graphit/agents", Roles::Markdown)),
            plugin: Some(Plugin::Claude),
            limits: &[
                "A plugin carries no CLAUDE.md: the session-start hook and the MCP server instructions carry the mandates.",
            ],
            ..NONE
        },
        B::Codex => Global {
            root: home(".codex", Some("CODEX_HOME")),
            instructions: Some("AGENTS.md"),
            mcp: Some(("config.toml", None)),
            map: &[(".codex/hooks.json", "hooks.json")],
            skills: Some("~/.agents/skills"),
            roles: Some(("agents", Roles::CodexToml)),
            limits: &["Codex asks you to trust the Graphit hooks once in /hooks."],
            ..NONE
        },
        B::Copilot => Global {
            root: home(".copilot", Some("COPILOT_HOME")),
            instructions: Some("copilot-instructions.md"),
            mcp: Some((
                "mcp-config.json",
                Some(McpShape::Servers {
                    stdio_type: Some("local"),
                }),
            )),
            map: &[
                (".github/hooks/graphit.json", "hooks/graphit.json"),
                (".github/agents/", "agents/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::Cursor => Global {
            root: home(".cursor", None),
            mcp: Some(("mcp.json", None)),
            map: &[(".cursor/hooks.json", "hooks.json")],
            skills: Some("skills"),
            roles: Some(("agents", Roles::Markdown)),
            limits: &[
                "Cursor keeps user rules in its settings only: the session-start hook and the MCP server instructions carry the mandates.",
            ],
            ..NONE
        },
        B::Antigravity => Global {
            root: home(".gemini", None),
            instructions: Some("AGENTS.md"),
            mcp: Some(("config/mcp_config.json", None)),
            map: &[(".agents/hooks.json", "config/hooks.json")],
            skills: Some("config/skills"),
            roles: Some(("config/agents", Roles::Markdown)),
            ..NONE
        },
        B::KiroV3 => Global {
            root: home(".kiro", Some("KIRO_HOME")),
            instructions: Some("steering/AGENTS.md"),
            mcp: Some((
                "settings/mcp.json",
                Some(McpShape::Servers { stdio_type: None }),
            )),
            skills: Some("skills"),
            limits: &[
                "Kiro runs Graphit's hooks only in the project's graphit-coordinator agent; a global install adds the steering, the MCP server and the skills.",
            ],
            ..NONE
        },
        B::OpenCode => Global {
            root: Root::XdgConfig { dir: "opencode" },
            instructions: Some("AGENTS.md"),
            mcp: Some(("opencode.json", None)),
            map: &[(".opencode/plugins/graphit.js", "plugins/graphit.js")],
            skills: Some("skills"),
            roles: Some(("agents", Roles::OpenCode)),
            ..NONE
        },
        B::Qwen => Global {
            root: home(".qwen", Some("QWEN_HOME")),
            instructions: Some("QWEN.md"),
            mcp: Some(("settings.json", None)),
            map: &[(".qwen/settings.json", "settings.json")],
            skills: Some("skills"),
            roles: Some(("agents", Roles::Markdown)),
            ..NONE
        },
        B::Kimi => Global {
            root: home(".kimi-code", Some("KIMI_CODE_HOME")),
            instructions: Some("AGENTS.md"),
            mcp: Some(("mcp.json", None)),
            skills: Some("skills"),
            ..NONE
        },
        B::Droid => Global {
            root: home(".factory", None),
            instructions: Some("AGENTS.md"),
            mcp: Some(("mcp.json", None)),
            map: &[
                (".factory/settings.json", "settings.json"),
                (".factory/droids/", "droids/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::Devin => Global {
            root: Root::XdgConfig { dir: "devin" },
            instructions: Some("AGENTS.md"),
            mcp: Some(("mcp_config.json", None)),
            map: &[(".devin/agents/", "agents/")],
            skills: Some("skills"),
            limits: &[
                "Devin documents no global hooks file Graphit owns: AGENTS.md and the MCP server instructions carry the mandates.",
            ],
            ..NONE
        },
        B::Grok => Global {
            root: home(".grok", Some("GROK_HOME")),
            mcp: Some(("config.toml", None)),
            map: &[
                (".grok/hooks/graphit.json", "hooks/graphit.json"),
                (".grok/agents/", "agents/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::Cline => Global {
            root: home(".cline", Some("CLINE_DIR")),
            instructions: Some("rules/graphit.md"),
            mcp: Some((
                "data/settings/cline_mcp_settings.json",
                Some(McpShape::Servers { stdio_type: None }),
            )),
            map: &[(".cline/hooks/", "hooks/"), (".cline/agents/", "agents/")],
            skills: Some("skills"),
            ..NONE
        },
        B::Kilo => Global {
            root: Root::XdgConfig { dir: "kilo" },
            mcp: Some(("kilo.json", None)),
            map: &[
                (".kilo/plugin/graphit.js", "plugin/graphit.js"),
                (".kilo/agents/", "agents/"),
            ],
            skills: Some("~/.kilo/skills"),
            limits: &[
                "Kilo keeps global instructions in a config list: its plugin and the MCP server instructions carry the mandates.",
            ],
            ..NONE
        },
        B::Vibe => Global {
            root: home(".vibe", Some("VIBE_HOME")),
            instructions: Some("AGENTS.md"),
            mcp: Some(("config.toml", None)),
            map: &[
                (".vibe/hooks.toml", "hooks.toml"),
                (".vibe/agents/", "agents/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::Auggie => Global {
            root: home(".augment", None),
            instructions: Some("rules/graphit.md"),
            mcp: Some(("settings.json", None)),
            map: &[
                (".augment/settings.json", "settings.json"),
                (".augment/agents/", "agents/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::Junie => Global {
            root: home(".junie", Some("JUNIE_HOME")),
            instructions: Some("AGENTS.md"),
            mcp: Some(("mcp/mcp.json", None)),
            map: &[(".junie/agents/", "agents/")],
            skills: Some("skills"),
            ..NONE
        },
        B::Amp => Global {
            root: Root::XdgConfig { dir: "amp" },
            instructions: Some("AGENTS.md"),
            mcp: Some(("settings.json", None)),
            map: &[(".amp/plugins/graphit.ts", "plugins/graphit.ts")],
            skills: Some("skills"),
            ..NONE
        },
        B::Goose => Global {
            root: Root::XdgConfig { dir: "goose" },
            instructions: Some("AGENTS.md"),
            map: &[(".agents/plugins/graphit/", "~/.agents/plugins/graphit/")],
            skills: Some("~/.agents/skills"),
            limits: &[
                "goose keeps MCP extensions in config.yaml: add the extension once with `goose configure` (command `graphit mcp --stdio`).",
            ],
            ..NONE
        },
        B::Pi => Global {
            root: home(".pi/agent", Some("PI_CODING_AGENT_DIR")),
            instructions: Some("AGENTS.md"),
            mcp: Some(("mcp.json", None)),
            map: &[(".pi/extensions/graphit.ts", "extensions/graphit.ts")],
            skills: Some("skills"),
            ..NONE
        },
        B::Qoder => Global {
            root: home(".qoder", Some("QODER_CONFIG_DIR")),
            instructions: Some("AGENTS.md"),
            mcp: Some((
                "settings.json",
                Some(McpShape::Servers { stdio_type: None }),
            )),
            map: &[
                (".qoder/settings.json", "settings.json"),
                (".qoder/agents/", "agents/"),
            ],
            skills: Some("skills"),
            ..NONE
        },
        B::CodeBuddy => Global {
            root: home(".codebuddy", None),
            instructions: Some("CODEBUDDY.md"),
            mcp: Some((".mcp.json", None)),
            map: &[
                (".codebuddy/settings.json", "settings.json"),
                (".codebuddy/agents/", "agents/"),
            ],
            skills: Some("skills"),
            limits: &["CodeBuddy asks you to review changed hooks once in /hooks."],
            ..NONE
        },
        B::Zed => Global {
            root: Root::XdgConfig { dir: "zed" },
            instructions: Some("AGENTS.md"),
            mcp: Some(("settings.json", None)),
            skills: Some("~/.agents/skills"),
            ..NONE
        },
        B::Warp => Global {
            root: home(".warp", None),
            instructions: Some("~/.agents/AGENTS.md"),
            mcp: Some((".mcp.json", None)),
            skills: Some("~/.agents/skills"),
            limits: &[
                "The Warp CLI reads only its own MCP file; this install covers the Warp app.",
            ],
            ..NONE
        },
        B::Crush => Global {
            root: Root::XdgConfig { dir: "crush" },
            instructions: Some("CRUSH.md"),
            mcp: Some(("crush.json", None)),
            skills: Some("skills"),
            ..NONE
        },
        B::JetBrains => Global {
            root: home(".jetbrains", None),
            mcp: Some(("mcp/mcp.json", Some(McpShape::Servers { stdio_type: None }))),
            limits: &[
                "JetBrains documents only the Air MCP file globally: AI Assistant still needs the server added in its settings.",
            ],
            ..NONE
        },
        // No documented global instruction file, and MCP lives in YAML.
        B::Hermes => return None,
    })
}
