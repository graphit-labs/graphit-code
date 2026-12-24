//! The one agent registry: every supported host and CLI is declared once here.
//!
//! Formats follow the vendors' current documentation (checked 2026-11-30). Where a vendor
//! does not document a detail, the entry picks the safest option and says so in a comment.
pub mod apply;
pub mod files;
pub mod global;

use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// Declares the binding enum, the shared-adapter enum and their names from one list.
macro_rules! agents {
    ($($variant:ident = $id:literal / $adapter:literal => $spec:ident,)*) => {
        /// A supported agent. Serialized names are stable configuration values.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, PartialOrd, Ord, Serialize)]
        pub enum NativeBinding {
            $(#[serde(rename = $id)] $variant,)*
        }
        /// The host surface shared by Hub artifacts that are not engine specific.
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
        pub enum AdapterId {
            $(#[serde(rename = $adapter)] $variant,)*
        }
        const COUNT: usize = [$($id),*].len();
        impl NativeBinding {
            pub const ALL: [Self; COUNT] = [$(Self::$variant,)*];
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $id,)* }
            }
            pub const fn adapter(self) -> AdapterId {
                match self { $(Self::$variant => AdapterId::$variant,)* }
            }
            pub const fn spec(self) -> &'static AgentSpec {
                match self { $(Self::$variant => &$spec,)* }
            }
        }
        impl AdapterId {
            pub const ALL: [Self; COUNT] = [$(Self::$variant,)*];
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $adapter,)* }
            }
            pub const fn binding(self) -> NativeBinding {
                match self { $(Self::$variant => NativeBinding::$variant,)* }
            }
        }
    };
}

agents! {
    Antigravity = "antigravity" / "antigravity" => ANTIGRAVITY,
    Claude = "claude" / "claude" => CLAUDE,
    Codex = "codex" / "codex" => CODEX,
    Cursor = "cursor" / "cursor" => CURSOR,
    KiroV3 = "kiro-v3" / "kiro" => KIRO,
    OpenCode = "opencode" / "opencode" => OPENCODE,
    Qwen = "qwen" / "qwen" => QWEN,
    Kimi = "kimi" / "kimi" => KIMI,
    Copilot = "copilot" / "copilot" => COPILOT,
    Droid = "droid" / "droid" => DROID,
    Devin = "devin" / "devin" => DEVIN,
    Grok = "grok" / "grok" => GROK,
    Cline = "cline" / "cline" => CLINE,
    Kilo = "kilo" / "kilo" => KILO,
    Vibe = "vibe" / "vibe" => VIBE,
    Auggie = "auggie" / "auggie" => AUGGIE,
    Junie = "junie" / "junie" => JUNIE,
    Amp = "amp" / "amp" => AMP,
    Goose = "goose" / "goose" => GOOSE,
    Pi = "pi" / "pi" => PI,
    Hermes = "hermes" / "hermes" => HERMES,
    Qoder = "qoder" / "qoder" => QODER,
    CodeBuddy = "codebuddy" / "codebuddy" => CODEBUDDY,
    Zed = "zed" / "zed" => ZED,
    Warp = "warp" / "warp" => WARP,
    Crush = "crush" / "crush" => CRUSH,
    JetBrains = "jetbrains" / "jetbrains" => JETBRAINS,
}

/// What Graphit can install for the agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier {
    /// MCP, instructions, skills, subagents and context hooks or their best substitute.
    Full,
    /// AGENTS.md, MCP and skills only: no hooks or no custom subagents.
    Instructions,
}

/// The file that carries Graphit's mandates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Instructions {
    /// The managed block in AGENTS.md.
    AgentsMd,
    /// AGENTS.md, plus a managed `@AGENTS.md` import in the user's existing CLAUDE.md (or
    /// `.claude/CLAUDE.md`, CLAUDE.local.md): Claude Code reads AGENTS.md natively only
    /// when none of those exists. No Claude file is ever created for the import.
    ClaudeImport,
}

/// How the Graphit MCP server entry is spelled in the agent's project config.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpShape {
    /// The project config is global or not file based; see the agent's trust steps.
    None,
    /// `{"mcpServers": {"graphit": {"type"?, "command", "args"}}}`.
    Servers { stdio_type: Option<&'static str> },
    /// TOML `[mcp_servers.graphit] command, args`.
    TomlServers,
    /// OpenCode 2: `{"mcp": {"servers": {"graphit": {"type": "local", "command": [...]}}}}`.
    OpenCode,
    /// Kilo: `{"mcp": {"graphit": {"type": "local", "command": [...]}}}`.
    Kilo,
    /// Vibe TOML `[[mcp_servers]] name = "graphit", transport = "stdio"`.
    Vibe,
    /// Amp: `{"amp.mcpServers": {"graphit": {"command", "args"}}}`.
    Amp,
    /// Zed: `{"context_servers": {"graphit": {"command", "args"}}}`.
    Zed,
    /// Crush legacy JSON: `{"mcp": {"graphit": {"type": "stdio", "command", "args"}}}`.
    Crush,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mcp {
    pub file: &'static str,
    pub shape: McpShape,
}

/// Native subagent file family, or which existing pipeline writes the helper roles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubagentFormat {
    /// The Hub role pipeline (`native::render`) writes these hosts' roles.
    Hub,
    /// Markdown with `name`/`description` frontmatter plus agent-specific fields.
    Markdown,
    /// Vibe TOML agent files.
    VibeToml,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Subagents {
    /// Project directory, `None` when the agent has no custom subagent files.
    pub dir: Option<&'static str>,
    pub extension: &'static str,
    pub format: SubagentFormat,
    /// Whether a subagent can call Graphit's MCP tools. When false, the role text says so
    /// and keeps the role read-only by instruction.
    pub mcp: bool,
}

/// Semantic hook events. Each agent maps the ones it supports to its native spelling.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    SubagentStart,
    PostToolUse,
    PreInvocation,
    PostInvocation,
    Stop,
    SessionEnd,
    SystemTransform,
    SessionCompacting,
}
impl HookEvent {
    pub const ALL: [Self; 10] = [
        Self::SessionStart,
        Self::UserPromptSubmit,
        Self::SubagentStart,
        Self::PostToolUse,
        Self::PreInvocation,
        Self::PostInvocation,
        Self::Stop,
        Self::SessionEnd,
        Self::SystemTransform,
        Self::SessionCompacting,
    ];
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::SubagentStart => "SubagentStart",
            Self::PostToolUse => "PostToolUse",
            Self::PreInvocation => "PreInvocation",
            Self::PostInvocation => "PostInvocation",
            Self::Stop => "Stop",
            Self::SessionEnd => "SessionEnd",
            Self::SystemTransform => "SystemTransform",
            Self::SessionCompacting => "SessionCompacting",
        }
    }
}
impl HookEvent {
    /// The agent's native spelling of this event.
    pub fn native_name(self, binding: NativeBinding) -> Result<&'static str, ParseError> {
        Ok(self.binding(binding)?.native)
    }
    /// Whether the agent delivers this event's output to the model.
    pub fn accepts_context(self, binding: NativeBinding) -> Result<bool, ParseError> {
        Ok(self.binding(binding)?.wire.injects())
    }
    pub fn binding(self, binding: NativeBinding) -> Result<&'static HookBinding, ParseError> {
        binding
            .spec()
            .hook(self)
            .ok_or(ParseError("hook event unsupported by this agent"))
    }
}
impl FromStr for HookEvent {
    type Err = ParseError;
    fn from_str(value: &str) -> Result<Self, ParseError> {
        Self::ALL
            .into_iter()
            .find(|event| event.as_str() == value)
            .ok_or(ParseError("unknown hook event"))
    }
}

/// How a hook's stdout reaches the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wire {
    /// `{"hookSpecificOutput": {"hookEventName", "additionalContext"}}` (Claude family).
    HookSpecific,
    /// `{"additional_context": "…"}` (Cursor).
    SnakeContext,
    /// `{"additionalContext": "…"}` (Copilot).
    CamelContext,
    /// Plain stdout text.
    Text,
    /// `{"injectSteps": [{"systemMessage": "…"}]}` (Antigravity).
    InjectSteps,
    /// `{"context": "…"}` (Cline file hooks).
    ClineContext,
    /// `{"hook_specific_output": {"additional_context": "…"}}`. Vibe documents
    /// `additional_context` without the exact envelope; this is the safest reading.
    VibeContext,
    /// The event cannot inject context; Graphit only observes it (rescans).
    Observe,
}
impl Wire {
    pub const fn injects(self) -> bool {
        !matches!(self, Self::Observe)
    }
}

/// When the same context must not be injected twice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dedupe {
    /// Skip a second identical hook within seconds: catches two configs firing together.
    Window,
    /// Inject once per host session (tool hooks used as a session-start substitute).
    Session,
    /// Inject once per value of this payload field (for example Cursor's `generation_id`).
    Turn(&'static str),
    /// Inject only when the content changed: the host keeps injected steps in history.
    Content,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HookBinding {
    pub event: HookEvent,
    pub native: &'static str,
    pub wire: Wire,
    pub dedupe: Dedupe,
}
const fn hook(event: HookEvent, native: &'static str, wire: Wire) -> HookBinding {
    HookBinding {
        event,
        native,
        wire,
        dedupe: Dedupe::Window,
    }
}
const fn hook_once(
    event: HookEvent,
    native: &'static str,
    wire: Wire,
    dedupe: Dedupe,
) -> HookBinding {
    HookBinding {
        event,
        native,
        wire,
        dedupe,
    }
}

/// The file family that carries the hook commands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HookFamily {
    None,
    /// Claude-style groups: `{"hooks": {"Event": [{"matcher": "", "hooks": [{...}]}]}}`.
    /// `wrapped: false` means the file itself is the `hooks` object (Devin).
    Grouped {
        file: &'static str,
        wrapped: bool,
        timeout_ms: bool,
        /// Graphit owns the whole file instead of entries inside a shared settings file.
        owned: bool,
    },
    /// Cursor: `{"version": 1, "hooks": {"event": [{"type": "command", "command", "timeout"}]}}`.
    Cursor {
        file: &'static str,
    },
    /// Copilot: `{"version": 1, "hooks": {"event": [{"type": "command", "bash", "timeoutSec"}]}}`.
    Copilot {
        file: &'static str,
    },
    /// Antigravity: `{"graphit-context": {"enabled": true, "Event": [{"type", "command"}]}}`.
    Antigravity {
        file: &'static str,
    },
    /// Kiro V3: hooks embedded in the Graphit coordinator agent profile.
    KiroProfile,
    /// TOML `[[hooks]] event, command, timeout` in the agent's global config (Kimi).
    KimiToml {
        file: &'static str,
    },
    /// TOML `[[hooks]] name, type, command, timeout` (Vibe).
    VibeToml {
        file: &'static str,
    },
    /// One executable script per event, named after the event (Cline).
    Scripts {
        dir: &'static str,
    },
    /// A TypeScript or JavaScript plugin that runs the hook command.
    Plugin {
        kind: PluginKind,
        file: &'static str,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginKind {
    /// OpenCode 2 `Plugin.define` with `session.hook("context")`.
    OpenCode,
    /// Kilo (OpenCode 1 plugin API): `experimental.chat.system.transform`.
    Kilo,
    /// Amp plugin: `agent.start` returns a hidden message.
    Amp,
    /// Pi extension: `before_agent_start` adds a message.
    Pi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hooks {
    pub family: HookFamily,
    pub events: &'static [HookBinding],
}

/// How Graphit drives the agent headless.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protocol {
    /// Agent Client Protocol over stdio: one generic driver for every agent that has it.
    Acp,
    /// Claude Code `-p --output-format stream-json`; Amp's `--stream-json` is the same format.
    ClaudeStream,
    /// `codex exec --json`.
    CodexJson,
    /// Pi `-p --mode json` (Pi has no ACP mode).
    PiJson,
}

/// Where the model choices for an agent come from. Models are never typed by the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelList {
    /// The `model` config option of the ACP `session/new` response.
    Acp,
    /// A listing command and its output format.
    Command(&'static [&'static str], ModelFormat),
    /// No listing exists: a short documented list. The agent's own default is always offered.
    Defaults(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelFormat {
    /// `{"models":[{"slug","display_name","visibility"}]}` (or a bare array).
    CodexJson,
    /// One model id per line.
    Lines,
    /// A padded table with a header row; columns are provider and model.
    PiTable,
}

/// A provider or agent account whose credential a person may bring for their own runs.
#[derive(Debug, Eq, PartialEq)]
pub struct AiProvider {
    pub id: &'static str,
    pub name: &'static str,
    /// The variables agents read its API key or token from. A run with a person's own
    /// credential gets none of the server's.
    pub variables: &'static [&'static str],
}
pub static AI_PROVIDERS: &[AiProvider] = &[
    ai("anthropic", "Anthropic", &["ANTHROPIC_API_KEY"]),
    // `codex exec` signs in with CODEX_API_KEY only.
    ai("openai", "OpenAI", &["OPENAI_API_KEY", "CODEX_API_KEY"]),
    ai(
        "google",
        "Google Gemini",
        &[
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_GENERATIVE_AI_API_KEY",
        ],
    ),
    ai("openrouter", "OpenRouter", &["OPENROUTER_API_KEY"]),
    ai("mistral", "Mistral", &["MISTRAL_API_KEY"]),
    ai("groq", "Groq", &["GROQ_API_KEY"]),
    ai("xai", "xAI", &["XAI_API_KEY"]),
    ai("deepseek", "DeepSeek", &["DEEPSEEK_API_KEY"]),
    ai("github", "GitHub Copilot", &["COPILOT_GITHUB_TOKEN"]),
    ai("kiro", "Kiro", &["KIRO_API_KEY"]),
    ai("factory", "Factory", &["FACTORY_API_KEY"]),
    ai("augment", "Augment", &["AUGMENT_SESSION_AUTH"]),
    ai("junie", "JetBrains Junie", &["JUNIE_API_KEY"]),
    ai("amp", "Amp", &["AMP_API_KEY"]),
    ai("qoder", "Qoder", &["QODER_PERSONAL_ACCESS_TOKEN"]),
    ai("devin", "Devin", &["WINDSURF_API_KEY"]),
];
const fn ai(
    id: &'static str,
    name: &'static str,
    variables: &'static [&'static str],
) -> AiProvider {
    AiProvider {
        id,
        name,
        variables,
    }
}

/// What a person's credential is. The Broker stores it with the credential
/// (`ai_credentials.kind`); each agent says which kinds it takes and where.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Ord, PartialOrd, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    /// A provider's pay-per-use API key.
    ApiKey,
    /// A token tied to the person's subscription or account with the agent's maker
    /// (`claude setup-token`, a GitHub token with Copilot Requests, a Kiro API key).
    SubscriptionToken,
    /// The JSON login an agent keeps after its owner signs in (Codex's `auth.json`), or the
    /// session it prints (`auggie token print`).
    AuthFile,
}
impl CredentialKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::SubscriptionToken => "subscription_token",
            Self::AuthFile => "auth_file",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        [Self::ApiKey, Self::SubscriptionToken, Self::AuthFile]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }
}

/// Where an agent reads one credential.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Takes {
    /// The provider's [`AiProvider::variables`].
    ProviderVariables,
    /// This variable holds the secret.
    Variable(&'static str),
    /// The secret is the file `name` in a directory made for the run alone, which the
    /// variable `directory` names. The directory lives in memory where the system has a place
    /// for it and is deleted when the run ends; what the agent rewrote in the file (a refreshed
    /// login) is saved back to the person's Broker first.
    File {
        directory: &'static str,
        name: &'static str,
        /// Subdirectories the agent keeps between runs (its sessions), linked to the person's
        /// own lasting directory so a later turn can resume.
        keep: &'static [&'static str],
        /// A file written beside it, such as settings that make the agent use the file.
        config: Option<(&'static str, &'static str)>,
    },
}

/// One kind of credential from one provider an agent takes, and where.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Accepts {
    /// An [`AI_PROVIDERS`] id.
    pub provider: &'static str,
    pub kind: CredentialKind,
    pub takes: Takes,
}
const fn api(provider: &'static str) -> Accepts {
    Accepts {
        provider,
        kind: CredentialKind::ApiKey,
        takes: Takes::ProviderVariables,
    }
}
const fn token(provider: &'static str, variable: &'static str) -> Accepts {
    Accepts {
        provider,
        kind: CredentialKind::SubscriptionToken,
        takes: Takes::Variable(variable),
    }
}

/// How an agent takes a person's own credentials so that they win over what the server has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeySupport {
    /// What it takes; empty when it documents no way to be given a credential headless.
    pub accepts: &'static [Accepts],
    /// Set with a person's credential, so nothing the server stored or configured wins over it.
    pub env: &'static [(&'static str, &'static str)],
    pub login: StoredLogin,
}
impl KeySupport {
    /// Where the agent takes `kind` from `provider`, if it does.
    pub fn takes(&self, provider: &str, kind: CredentialKind) -> Option<Takes> {
        self.accepts
            .iter()
            .find(|accepts| accepts.provider == provider && accepts.kind == kind)
            .map(|accepts| accepts.takes)
    }
}
/// What the agent does with a login stored on the server while a person's credential is set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StoredLogin {
    /// The credential wins.
    Loses,
    /// The login wins, and lives in the directory this variable moves.
    Directory(&'static str),
    /// The login wins unless this variable carries `{"<provider>":{"type":"api","key":…}}`
    /// (API keys only).
    Json(&'static str),
}
const NO_KEYS: KeySupport = KeySupport {
    accepts: &[],
    env: &[],
    login: StoredLogin::Loses,
};
const fn keys(accepts: &'static [Accepts]) -> KeySupport {
    KeySupport { accepts, ..NO_KEYS }
}
/// API keys of the providers agents with a provider choice read under the same variable names.
const ANY_PROVIDER: &[Accepts] = &[
    api("anthropic"),
    api("openai"),
    api("google"),
    api("openrouter"),
    api("mistral"),
    api("groq"),
    api("xai"),
    api("deepseek"),
];

/// Variables that carry or select a credential for an AI provider. A run with a person's own
/// key gets none of the server's. Endpoints (`*_BASE_URL`) stay: they are where the
/// administrator sends requests, not who pays for them.
const SERVER_CREDENTIALS: &[&str] = &[
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_OAUTH_TOKEN",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_TOKEN",
    "AZURE_API_KEY",
    "BAILIAN_CODING_PLAN_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "CEREBRAS_API_KEY",
    "CLINE_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "CODEBUDDY_API_KEY",
    "CODEBUDDY_AUTH_TOKEN",
    "COHERE_API_KEY",
    "COPILOT_PROVIDERS_CONFIG",
    "CURSOR_API_KEY",
    "CURSOR_AUTH_TOKEN",
    "CURSOR_REFRESH_TOKEN",
    "CURSOR_TOKEN_COMMAND",
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "HF_TOKEN",
    "HYPER_API_KEY",
    "JUNIE_SERVICE_ACCOUNT_ID",
    "JUNIE_SERVICE_ACCOUNT_SECRET",
    "KILO_API_KEY",
    "KILO_AUTH_CONTENT",
    "KIMI_MODEL_API_KEY",
    "MOONSHOT_API_KEY",
    "OPENAI_CUSTOM_HEADERS",
    "OPENAI_FEDERATION_RULE_ID",
    "OPENAI_ORGANIZATION",
    "OPENAI_PROJECT",
    "OPENAI_WORKLOAD_IDENTITY_CONTEXT",
    "OPENCODE_API_KEY",
    "PERPLEXITY_API_KEY",
    "QODER_SERVICE_ACCOUNT_KEY",
    "TOGETHER_API_KEY",
    "WARP_API_KEY",
    "ZAI_API_KEY",
];
const SERVER_CREDENTIAL_PREFIXES: &[&str] = &[
    "AWS_",
    "CLAUDE_CODE_OAUTH_",
    "CLAUDE_CODE_USE_",
    "COPILOT_PROVIDER_",
    "OPENAI_IDENTITY_TOKEN_",
    "OPENAI_SPIFFE_",
];
/// Whether `name` is an AI credential of the server, or a choice of one.
pub fn server_credential(name: &str) -> bool {
    // Windows variables ignore case.
    let name = name.to_ascii_uppercase();
    SERVER_CREDENTIALS.contains(&name.as_str())
        || SERVER_CREDENTIAL_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || AI_PROVIDERS
            .iter()
            .any(|provider| provider.variables.contains(&name.as_str()))
}

/// Headless driver facts. The per-protocol driver turns them into a command line; native
/// drivers (Claude, Codex, Amp, Pi) add their own permission and MCP flags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Driver {
    pub protocol: Option<Protocol>,
    /// The executable when it differs from the agent's own (`vibe-acp`).
    pub program: Option<&'static str>,
    /// Arguments that start the ACP server or the headless JSON mode.
    pub argv: &'static [&'static str],
    /// Global trust options every headless run passes, before `argv`.
    pub trust: &'static [&'static str],
    /// Environment every headless run sets.
    pub env: &'static [(&'static str, &'static str)],
    pub models: ModelList,
    /// The agent mounts filesystems to build its own command sandbox.
    pub mounts: bool,
    /// The keys a person may bring for their own runs.
    pub keys: KeySupport,
}

/// Everything Graphit knows about one agent.
#[derive(Debug)]
pub struct AgentSpec {
    pub binding: NativeBinding,
    pub name: &'static str,
    /// Executable names, preferred first.
    pub executables: &'static [&'static str],
    pub tier: Tier,
    /// The agent's project configuration directory, used for Hub artifacts.
    pub root: &'static str,
    /// Hub command artifacts, where the agent still reads command files.
    pub commands: Option<&'static str>,
    pub instructions: Instructions,
    pub mcp: Mcp,
    /// Project skill directory; `.agents/skills` wherever the agent reads it.
    pub skills: Option<&'static str>,
    pub subagents: Subagents,
    pub hooks: Hooks,
    /// One-time trust or approval steps the user performs.
    pub trust: &'static [&'static str],
    /// Known limits worth telling the user.
    pub limits: &'static [&'static str],
    pub driver: Driver,
}

const SHARED_SKILLS: Option<&str> = Some(".agents/skills");
const NO_MCP: Mcp = Mcp {
    file: "",
    shape: McpShape::None,
};
const NO_HOOKS: Hooks = Hooks {
    family: HookFamily::None,
    events: &[],
};
const NO_SUBAGENTS: Subagents = Subagents {
    dir: None,
    extension: "md",
    format: SubagentFormat::Markdown,
    mcp: false,
};
const NO_DRIVER: Driver = Driver {
    protocol: None,
    program: None,
    argv: &[],
    trust: &[],
    env: &[],
    models: ModelList::Acp,
    mounts: false,
    keys: NO_KEYS,
};
/// An ACP driver: `argv` starts the agent's stdio server.
const fn acp(argv: &'static [&'static str]) -> Driver {
    Driver {
        protocol: Some(Protocol::Acp),
        argv,
        ..NO_DRIVER
    }
}
const fn servers(file: &'static str, stdio_type: Option<&'static str>) -> Mcp {
    Mcp {
        file,
        shape: McpShape::Servers { stdio_type },
    }
}
const fn hub_subagents(dir: &'static str, extension: &'static str, mcp: bool) -> Subagents {
    Subagents {
        dir: Some(dir),
        extension,
        format: SubagentFormat::Hub,
        mcp,
    }
}
const fn markdown_subagents(dir: &'static str, mcp: bool) -> Subagents {
    Subagents {
        dir: Some(dir),
        extension: "md",
        format: SubagentFormat::Markdown,
        mcp,
    }
}
const fn grouped(file: &'static str) -> HookFamily {
    HookFamily::Grouped {
        file,
        wrapped: true,
        timeout_ms: false,
        owned: false,
    }
}
const fn grouped_file(file: &'static str) -> HookFamily {
    HookFamily::Grouped {
        file,
        wrapped: true,
        timeout_ms: false,
        owned: true,
    }
}

use HookEvent as E;
use Wire as W;

/// Claude-shaped hooks that inject on SessionStart and every prompt.
const CLAUDE_EVENTS: &[HookBinding] = &[
    hook(E::SessionStart, "SessionStart", W::HookSpecific),
    hook(E::UserPromptSubmit, "UserPromptSubmit", W::HookSpecific),
    hook(E::Stop, "Stop", W::Observe),
    hook(E::SessionEnd, "SessionEnd", W::Observe),
];

pub static CLAUDE: AgentSpec = AgentSpec {
    binding: NativeBinding::Claude,
    name: "Claude Code",
    executables: &["claude"],
    tier: Tier::Full,
    root: ".claude",
    commands: Some(".claude/commands"),
    instructions: Instructions::ClaudeImport,
    mcp: servers(".mcp.json", Some("stdio")),
    skills: Some(".claude/skills"),
    subagents: hub_subagents(".claude/agents", "md", true),
    hooks: Hooks {
        family: grouped(".claude/settings.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[
        "Accept the workspace trust dialog and approve the `graphit` server from `.mcp.json` on first start.",
    ],
    limits: &["Hook context is capped at 10,000 characters per hook."],
    driver: Driver {
        protocol: Some(Protocol::ClaudeStream),
        argv: &["-p", "--output-format", "stream-json", "--verbose"],
        // No listing command: Claude Code accepts these aliases for its current models.
        models: ModelList::Defaults(&["sonnet", "opus", "haiku"]),
        keys: KeySupport {
            // Keeps provider variables in settings files from replacing the key or sending it
            // to another host.
            env: &[("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1")],
            // `claude setup-token` prints a one-year token for the person's Claude plan.
            ..keys(&[
                api("anthropic"),
                token("anthropic", "CLAUDE_CODE_OAUTH_TOKEN"),
            ])
        },
        ..NO_DRIVER
    },
};

pub static CODEX: AgentSpec = AgentSpec {
    binding: NativeBinding::Codex,
    name: "OpenAI Codex",
    executables: &["codex"],
    tier: Tier::Full,
    root: ".codex",
    // Hub command artifacts; the agent itself now prefers skills.
    commands: Some(".codex/commands"),
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: ".codex/config.toml",
        shape: McpShape::TomlServers,
    },
    skills: SHARED_SKILLS,
    // Codex TOML agents inherit the parent session's MCP servers, so they call Graphit's tools;
    // they cannot declare their own servers, restrict tools or set their own sandbox.
    subagents: hub_subagents(".codex/agents", "toml", true),
    hooks: Hooks {
        family: grouped(".codex/hooks.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[
        "Trust the project (`codex` asks on first start, or set `projects.\"<path>\".trust_level = \"trusted\"`): untrusted projects ignore `.codex/config.toml` and `.codex/hooks.json`.",
        "Review and trust the Graphit hooks in `/hooks`. Codex asks again only when a hook command changes, and Graphit rewrites hooks only when their content changes.",
    ],
    limits: &["AGENTS.md files over 32 KiB in total are dropped; nothing reloads mid-session."],
    driver: Driver {
        protocol: Some(Protocol::CodexJson),
        argv: &["exec", "--json", "--skip-git-repo-check"],
        models: ModelList::Command(&["debug", "models"], ModelFormat::CodexJson),
        mounts: true,
        keys: keys(&[
            api("openai"),
            // A ChatGPT Business or Enterprise access token.
            token("openai", "CODEX_ACCESS_TOKEN"),
            // The `auth.json` of a ChatGPT sign-in (`codex login`). Codex refreshes it and
            // rotates its refresh token, so the run's copy is saved back.
            Accepts {
                provider: "openai",
                kind: CredentialKind::AuthFile,
                takes: Takes::File {
                    directory: "CODEX_HOME",
                    name: "auth.json",
                    keep: &["sessions"],
                    config: Some((
                        "config.toml",
                        "cli_auth_credentials_store = \"file\"\nforced_login_method = \"chatgpt\"\n",
                    )),
                },
            },
        ]),
        ..NO_DRIVER
    },
};

pub static COPILOT: AgentSpec = AgentSpec {
    binding: NativeBinding::Copilot,
    name: "GitHub Copilot",
    executables: &["copilot"],
    tier: Tier::Full,
    root: ".github",
    commands: None,
    instructions: Instructions::AgentsMd,
    // The Copilot harness reads the workspace `.mcp.json`, the same file as Claude Code,
    // so both agents resolve one `graphit` server.
    mcp: servers(".mcp.json", Some("stdio")),
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".github/agents", true),
    hooks: Hooks {
        family: HookFamily::Copilot {
            file: ".github/hooks/graphit.json",
        },
        // `userPromptSubmitted` output is dropped for config-file hooks.
        events: &[
            hook(E::SessionStart, "sessionStart", W::CamelContext),
            hook(E::SubagentStart, "subagentStart", W::CamelContext),
            hook(E::Stop, "agentStop", W::Observe),
            hook(E::SessionEnd, "sessionEnd", W::Observe),
        ],
    },
    trust: &[
        "Trust the folder when Copilot asks: workspace `.mcp.json` and repository hooks run only in trusted folders (`--trust-folder` for one headless run).",
    ],
    limits: &[
        "Context is injected at session and subagent start only; Copilot drops per-prompt hook output.",
    ],
    driver: Driver {
        // A fine-grained token with Copilot Requests, or one from `copilot login`.
        keys: keys(&[token("github", "COPILOT_GITHUB_TOKEN")]),
        ..acp(&["--acp"])
    },
};

pub static CURSOR: AgentSpec = AgentSpec {
    binding: NativeBinding::Cursor,
    name: "Cursor",
    executables: &["cursor-agent", "agent"],
    tier: Tier::Full,
    root: ".cursor",
    // Hub command artifacts; the agent itself now prefers skills.
    commands: Some(".cursor/commands"),
    instructions: Instructions::AgentsMd,
    mcp: servers(".cursor/mcp.json", Some("stdio")),
    skills: SHARED_SKILLS,
    // Cursor subagents have no tool allowlist and inherit the parent's tools, MCP included.
    subagents: hub_subagents(".cursor/agents", "md", true),
    hooks: Hooks {
        family: HookFamily::Cursor {
            file: ".cursor/hooks.json",
        },
        // `beforeSubmitPrompt` cannot inject; `postToolUse` injects once per prompt.
        events: &[
            hook(E::SessionStart, "sessionStart", W::SnakeContext),
            hook_once(
                E::PostToolUse,
                "postToolUse",
                W::SnakeContext,
                Dedupe::Turn("generation_id"),
            ),
            hook(E::Stop, "stop", W::Observe),
            hook(E::SessionEnd, "sessionEnd", W::Observe),
        ],
    },
    trust: &[
        "Trust the workspace: project hooks and `.cursor/mcp.json` load only in trusted workspaces. Headless runs need `--trust --approve-mcps`.",
    ],
    limits: &["Cloud agents do not run sessionStart hooks."],
    // `--trust` and `--approve-mcps` apply to `-p` only: ACP permissions go through the client,
    // and MCP servers passed in `session/new` need no approval file.
    driver: acp(&["acp"]),
};

pub static ANTIGRAVITY: AgentSpec = AgentSpec {
    binding: NativeBinding::Antigravity,
    name: "Google Antigravity",
    executables: &["agy"],
    tier: Tier::Full,
    root: ".agents",
    // Hub command artifacts; the agent itself now prefers skills.
    commands: Some(".agents/workflows"),
    instructions: Instructions::AgentsMd,
    mcp: servers(".agents/mcp_config.json", None),
    skills: SHARED_SKILLS,
    subagents: hub_subagents(".agents/agents", "md", true),
    hooks: Hooks {
        family: HookFamily::Antigravity {
            file: ".agents/hooks.json",
        },
        // Injected steps persist in history, so each one is sent only when it changed.
        events: &[
            hook_once(
                E::SessionStart,
                "SessionStart",
                W::InjectSteps,
                Dedupe::Content,
            ),
            hook_once(
                E::PreInvocation,
                "PreInvocation",
                W::InjectSteps,
                Dedupe::Content,
            ),
            hook_once(
                E::PostInvocation,
                "PostInvocation",
                W::InjectSteps,
                Dedupe::Content,
            ),
            hook(E::Stop, "Stop", W::Observe),
        ],
    },
    trust: &["Sign in once interactively (`agy`); headless runs need cached credentials."],
    limits: &["There is no per-prompt event; PreInvocation stands in for it."],
    driver: acp(&["acp"]),
};

pub static KIRO: AgentSpec = AgentSpec {
    binding: NativeBinding::KiroV3,
    name: "Kiro",
    executables: &["kiro-cli"],
    tier: Tier::Full,
    root: ".kiro",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Written by the coordinator-profile installer with the profile's inline MCP entry and
    // hooks, not by the generic writer.
    mcp: Mcp {
        file: ".kiro/settings/mcp.json",
        shape: McpShape::None,
    },
    skills: Some(".kiro/skills"),
    subagents: hub_subagents(".kiro/agents", "md", true),
    hooks: Hooks {
        family: HookFamily::KiroProfile,
        events: &[
            hook(E::SessionStart, "SessionStart", W::Text),
            hook(E::UserPromptSubmit, "UserPromptSubmit", W::Text),
            hook(E::PostToolUse, "PostToolUse", W::Text),
            hook(E::Stop, "Stop", W::Observe),
            hook(E::SessionEnd, "SessionEnd", W::Observe),
        ],
    },
    trust: &[
        "Trust the workspace: workspace agents load only in trusted workspaces. Select the `graphit-coordinator` agent (`/agent` or `chat.defaultAgent`).",
    ],
    limits: &[
        "Hooks run in the Graphit coordinator profile; the default agent gets AGENTS.md only.",
    ],
    // `--v3` is for interactive sessions; ACP takes the engine option. V3 rejects `--agent`,
    // `--model` and the trust options on `acp`: model and consent go through ACP itself.
    driver: Driver {
        // A Kiro API key draws on the person's Kiro plan. A login stored on the server would
        // win over it, so their runs keep Kiro's data (its login and sessions) apart.
        keys: KeySupport {
            login: StoredLogin::Directory("XDG_DATA_HOME"),
            ..keys(&[token("kiro", "KIRO_API_KEY")])
        },
        ..acp(&["acp", "--agent-engine=v3"])
    },
};

pub static OPENCODE: AgentSpec = AgentSpec {
    binding: NativeBinding::OpenCode,
    name: "OpenCode",
    executables: &["opencode"],
    tier: Tier::Full,
    root: ".opencode",
    commands: Some(".opencode/commands"),
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: "opencode.json",
        shape: McpShape::OpenCode,
    },
    skills: SHARED_SKILLS,
    subagents: hub_subagents(".opencode/agents", "md", true),
    hooks: Hooks {
        family: HookFamily::Plugin {
            kind: PluginKind::OpenCode,
            file: ".opencode/plugins/graphit.js",
        },
        events: &[
            hook(E::SystemTransform, "context", W::Text),
            hook(E::SessionCompacting, "compaction", W::Text),
        ],
    },
    trust: &[],
    limits: &["Requires OpenCode 2: OpenCode 1 reads the same files in another shape."],
    driver: Driver {
        models: ModelList::Command(&["models"], ModelFormat::Lines),
        keys: KeySupport {
            login: StoredLogin::Directory("XDG_DATA_HOME"),
            ..keys(ANY_PROVIDER)
        },
        ..acp(&["acp"])
    },
};

pub static QWEN: AgentSpec = AgentSpec {
    binding: NativeBinding::Qwen,
    name: "Qwen Code",
    executables: &["qwen"],
    tier: Tier::Full,
    root: ".qwen",
    commands: Some(".qwen/commands"),
    instructions: Instructions::AgentsMd,
    mcp: servers(".qwen/settings.json", None),
    skills: SHARED_SKILLS,
    subagents: hub_subagents(".qwen/agents", "md", true),
    hooks: Hooks {
        family: grouped(".qwen/settings.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[
        "Trust the folder (`security.folderTrust`) or approve the project hooks when Qwen asks.",
    ],
    limits: &[],
    driver: acp(&["--acp"]),
};

pub static KIMI: AgentSpec = AgentSpec {
    binding: NativeBinding::Kimi,
    name: "Kimi Code",
    executables: &["kimi"],
    tier: Tier::Full,
    root: ".kimi-code",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".kimi-code/mcp.json", None),
    skills: SHARED_SKILLS,
    subagents: hub_subagents(".kimi-code/agents", "md", true),
    hooks: Hooks {
        // Kimi Code has no project hook file; hooks live in the global config.toml.
        family: HookFamily::KimiToml {
            file: "config.toml",
        },
        events: &[
            hook(E::UserPromptSubmit, "UserPromptSubmit", W::Text),
            hook(E::Stop, "Stop", W::Observe),
            hook(E::SessionEnd, "SessionEnd", W::Observe),
        ],
    },
    trust: &[
        "Approve the project `.kimi-code/mcp.json` when Kimi asks; `kimi -p` needs `KIMI_CODE_TRUST_WORKSPACE=1`.",
    ],
    limits: &[
        "Hooks are global (`$KIMI_CODE_HOME/config.toml`) and stay installed while any project uses them.",
    ],
    driver: Driver {
        // Project MCP and trust need this in every non-interactive mode.
        env: &[("KIMI_CODE_TRUST_WORKSPACE", "1")],
        ..acp(&["acp"])
    },
};

pub static DROID: AgentSpec = AgentSpec {
    binding: NativeBinding::Droid,
    name: "Factory Droid",
    executables: &["droid"],
    tier: Tier::Full,
    root: ".factory",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".factory/mcp.json", Some("stdio")),
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".factory/droids", true),
    hooks: Hooks {
        family: grouped(".factory/settings.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[
        "Trust the folder when the Droid TUI asks; `droid exec` runs project hooks without asking.",
    ],
    limits: &[],
    driver: Driver {
        // A Factory API key wins over a stored login and uses the person's Factory plan.
        keys: keys(&[token("factory", "FACTORY_API_KEY")]),
        ..acp(&["exec", "--output-format", "acp"])
    },
};

pub static DEVIN: AgentSpec = AgentSpec {
    binding: NativeBinding::Devin,
    name: "Devin (Desktop and CLI)",
    executables: &["devin"],
    tier: Tier::Full,
    root: ".devin",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".devin/mcp_config.json", None),
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".devin/agents", true),
    hooks: Hooks {
        family: HookFamily::Grouped {
            file: ".devin/hooks.v1.json",
            wrapped: false,
            timeout_ms: false,
            owned: false,
        },
        events: CLAUDE_EVENTS,
    },
    trust: &[
        "Trust the workspace: Restricted Mode disables hooks and agents. `devin -p` in an untrusted folder needs `--respect-workspace-trust false`.",
    ],
    limits: &[],
    driver: Driver {
        // A global option: `-p` and ACP fail in an untrusted directory without it.
        trust: &["--respect-workspace-trust", "false"],
        keys: keys(&[token("devin", "WINDSURF_API_KEY")]),
        ..acp(&["acp"])
    },
};

pub static GROK: AgentSpec = AgentSpec {
    binding: NativeBinding::Grok,
    name: "Grok Build",
    executables: &["grok"],
    tier: Tier::Full,
    root: ".grok",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: ".grok/config.toml",
        shape: McpShape::TomlServers,
    },
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".grok/agents", true),
    hooks: Hooks {
        family: grouped_file(".grok/hooks/graphit.json"),
        // Grok discards SessionStart and UserPromptSubmit output; only tool hooks inject.
        events: &[
            hook_once(
                E::PostToolUse,
                "PostToolUse",
                W::HookSpecific,
                Dedupe::Session,
            ),
            hook(E::Stop, "Stop", W::Observe),
        ],
    },
    trust: &[
        "Trust the folder with `/hooks-trust` or `--trust`: untrusted folders skip project instructions, skills, MCP and hooks.",
    ],
    limits: &["Context arrives after the first tool call of a session, not at session start."],
    // `--always-approve` is documented for headless runs only; ACP asks the client instead.
    driver: acp(&["agent", "stdio", "--no-auto-update"]),
};

pub static CLINE: AgentSpec = AgentSpec {
    binding: NativeBinding::Cline,
    name: "Cline",
    executables: &["cline"],
    tier: Tier::Full,
    root: ".cline",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Cline reads MCP servers only from its global settings file.
    mcp: NO_MCP,
    skills: SHARED_SKILLS,
    // Cline subagents get the mode's built-in tools, never MCP tools.
    subagents: markdown_subagents(".cline/agents", false),
    hooks: Hooks {
        family: HookFamily::Scripts {
            dir: ".cline/hooks",
        },
        events: &[
            hook(E::SessionStart, "TaskStart", W::ClineContext),
            hook(E::UserPromptSubmit, "UserPromptSubmit", W::ClineContext),
            hook(E::Stop, "TaskComplete", W::Observe),
        ],
    },
    trust: &[
        "Add the MCP server once: `cline mcp add graphit --yes -- graphit mcp --stdio`.",
        "In the VS Code extension, turn on Settings → Features → Enable Hooks.",
    ],
    limits: &[
        "The CLI runs start and prompt hooks asynchronously, so their context may arrive late; AGENTS.md covers the gap.",
        "Hook scripts are POSIX shell scripts.",
    ],
    driver: acp(&["--acp"]),
};

pub static KILO: AgentSpec = AgentSpec {
    binding: NativeBinding::Kilo,
    name: "Kilo Code",
    executables: &["kilo"],
    tier: Tier::Full,
    root: ".kilo",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: "kilo.json",
        shape: McpShape::Kilo,
    },
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".kilo/agents", true),
    hooks: Hooks {
        family: HookFamily::Plugin {
            kind: PluginKind::Kilo,
            file: ".kilo/plugin/graphit.js",
        },
        events: &[
            hook(
                E::SystemTransform,
                "experimental.chat.system.transform",
                W::Text,
            ),
            hook(
                E::SessionCompacting,
                "experimental.session.compacting",
                W::Text,
            ),
        ],
    },
    trust: &[],
    limits: &["The plugin uses Kilo's experimental system-prompt hook."],
    driver: Driver {
        models: ModelList::Command(&["models"], ModelFormat::Lines),
        keys: KeySupport {
            login: StoredLogin::Json("KILO_AUTH_CONTENT"),
            ..keys(ANY_PROVIDER)
        },
        ..acp(&["acp"])
    },
};

pub static VIBE: AgentSpec = AgentSpec {
    binding: NativeBinding::Vibe,
    name: "Mistral Vibe",
    executables: &["vibe", "vibe-acp"],
    tier: Tier::Full,
    root: ".vibe",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: ".vibe/config.toml",
        shape: McpShape::Vibe,
    },
    skills: SHARED_SKILLS,
    // Vibe subagents get only built-in tools, never MCP tools.
    subagents: Subagents {
        dir: Some(".vibe/agents"),
        extension: "toml",
        format: SubagentFormat::VibeToml,
        mcp: false,
    },
    hooks: Hooks {
        family: HookFamily::VibeToml {
            file: ".vibe/hooks.toml",
        },
        events: &[
            hook(E::SessionStart, "session_start", W::VibeContext),
            hook(E::UserPromptSubmit, "pre_agent", W::VibeContext),
            hook(E::Stop, "post_agent", W::Observe),
        ],
    },
    trust: &[
        "Trust the folder: Vibe loads project config, hooks, skills, agents and MCP only in trusted folders (`vibe -p --trust` for one run).",
    ],
    limits: &[],
    driver: Driver {
        program: Some("vibe-acp"),
        keys: KeySupport {
            env: &[("VIBE_AUTH_MECHANISM", "api_key")],
            // A Vibe CLI key from Le Chat uses the person's Mistral plan.
            ..keys(&[api("mistral"), token("mistral", "MISTRAL_API_KEY")])
        },
        ..acp(&[])
    },
};

pub static AUGGIE: AgentSpec = AgentSpec {
    binding: NativeBinding::Auggie,
    name: "Augment Auggie",
    executables: &["auggie"],
    tier: Tier::Full,
    root: ".augment",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".augment/settings.json", None),
    skills: SHARED_SKILLS,
    // A `tools` allowlist strips MCP tools, so read-only roles use `disabled_tools`.
    subagents: markdown_subagents(".augment/agents", true),
    hooks: Hooks {
        family: HookFamily::Grouped {
            file: ".augment/settings.json",
            wrapped: true,
            timeout_ms: true,
            owned: false,
        },
        // SessionStart and PromptSubmit run in the background; only PostToolUse injects.
        events: &[
            hook_once(
                E::PostToolUse,
                "PostToolUse",
                W::HookSpecific,
                Dedupe::Session,
            ),
            hook(E::Stop, "Stop", W::Observe),
            hook(E::SessionEnd, "SessionEnd", W::Observe),
        ],
    },
    trust: &["Allow indexing on first run (`--allow-indexing` in automation)."],
    limits: &[
        "Context arrives after the first tool call of a session. Project settings apply to the CLI only, not the IDE extension.",
    ],
    driver: Driver {
        // The session JSON `auggie token print` shows.
        keys: keys(&[Accepts {
            provider: "augment",
            kind: CredentialKind::AuthFile,
            takes: Takes::Variable("AUGMENT_SESSION_AUTH"),
        }]),
        ..acp(&["--acp"])
    },
};

pub static JUNIE: AgentSpec = AgentSpec {
    binding: NativeBinding::Junie,
    name: "JetBrains Junie",
    executables: &["junie"],
    tier: Tier::Full,
    root: ".junie",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".junie/mcp/mcp.json", None),
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".junie/agents", true),
    // Junie hooks are early access and project hooks are ignored by default.
    hooks: NO_HOOKS,
    trust: &[
        "Approve the project MCP server (\"Approval required\"); headless runs need `--trust-project`.",
    ],
    limits: &[
        "No context hooks: AGENTS.md tells Junie to load Graphit context. A `.junie/AGENTS.md` file hides the root AGENTS.md.",
    ],
    driver: Driver {
        // A Junie key from junie.jetbrains.com/cli, billed by use.
        keys: keys(&[Accepts {
            provider: "junie",
            kind: CredentialKind::ApiKey,
            takes: Takes::Variable("JUNIE_API_KEY"),
        }]),
        ..acp(&["--acp", "true"])
    },
};

pub static AMP: AgentSpec = AgentSpec {
    binding: NativeBinding::Amp,
    name: "Amp",
    executables: &["amp"],
    tier: Tier::Full,
    root: ".amp",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: ".amp/settings.json",
        shape: McpShape::Amp,
    },
    skills: SHARED_SKILLS,
    // Amp custom agents exist only as plugins; the built-in Task subagent remains.
    subagents: NO_SUBAGENTS,
    hooks: Hooks {
        family: HookFamily::Plugin {
            kind: PluginKind::Amp,
            file: ".amp/plugins/graphit.ts",
        },
        events: &[hook(E::UserPromptSubmit, "agent.start", W::Text)],
    },
    trust: &["Approve the workspace MCP server once: `amp mcp approve graphit`."],
    limits: &["No custom subagent files."],
    driver: Driver {
        protocol: Some(Protocol::ClaudeStream),
        argv: &["-x", "--stream-json"],
        // No listing command is documented; the agent's own default is always offered.
        models: ModelList::Defaults(&[]),
        keys: keys(&[token("amp", "AMP_API_KEY")]),
        ..NO_DRIVER
    },
};

pub static GOOSE: AgentSpec = AgentSpec {
    binding: NativeBinding::Goose,
    name: "goose",
    executables: &["goose"],
    tier: Tier::Full,
    root: ".goose",
    commands: None,
    instructions: Instructions::AgentsMd,
    // goose reads extensions only from its global config.yaml.
    mcp: NO_MCP,
    skills: SHARED_SKILLS,
    subagents: markdown_subagents(".goose/agents", true),
    hooks: Hooks {
        family: grouped_file(".agents/plugins/graphit/hooks/hooks.json"),
        // goose does not document context injection from hooks.
        events: &[hook(E::Stop, "Stop", W::Observe)],
    },
    trust: &[
        "Add the MCP extension once: `goose configure` → Add Extension → command `graphit mcp --stdio`.",
    ],
    limits: &[
        "No context hooks: AGENTS.md tells goose to load Graphit context. Subagents are disabled in approval modes.",
    ],
    driver: Driver {
        keys: keys(ANY_PROVIDER),
        ..acp(&["acp"])
    },
};

pub static PI: AgentSpec = AgentSpec {
    binding: NativeBinding::Pi,
    name: "Pi",
    executables: &["pi"],
    tier: Tier::Full,
    root: ".pi",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: servers(".pi/mcp.json", None),
    skills: SHARED_SKILLS,
    subagents: NO_SUBAGENTS,
    hooks: Hooks {
        family: HookFamily::Plugin {
            kind: PluginKind::Pi,
            file: ".pi/extensions/graphit.ts",
        },
        events: &[hook(E::UserPromptSubmit, "before_agent_start", W::Text)],
    },
    trust: &["Trust the project: Pi reads `.pi/mcp.json` only after project trust."],
    limits: &["No subagents."],
    driver: Driver {
        protocol: Some(Protocol::PiJson),
        argv: &["-p", "--mode", "json"],
        models: ModelList::Command(&["--list-models"], ModelFormat::PiTable),
        ..NO_DRIVER
    },
};

pub static HERMES: AgentSpec = AgentSpec {
    binding: NativeBinding::Hermes,
    name: "Hermes Agent",
    executables: &["hermes"],
    tier: Tier::Instructions,
    root: ".hermes",
    commands: None,
    instructions: Instructions::AgentsMd,
    // The researched docs do not give a project MCP or hook file format.
    mcp: NO_MCP,
    skills: None,
    subagents: NO_SUBAGENTS,
    hooks: NO_HOOKS,
    trust: &["Add the MCP server in Hermes' config: command `graphit`, args `mcp --stdio`."],
    limits: &["AGENTS.md only; skills are agent-created in Hermes."],
    driver: acp(&["acp"]),
};

pub static QODER: AgentSpec = AgentSpec {
    binding: NativeBinding::Qoder,
    name: "Qoder CLI",
    executables: &["qodercli"],
    tier: Tier::Full,
    root: ".qoder",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Not documented in detail: Qoder follows Claude Code's layout, so it shares `.mcp.json`.
    mcp: servers(".mcp.json", Some("stdio")),
    skills: Some(".qoder/skills"),
    subagents: markdown_subagents(".qoder/agents", true),
    hooks: Hooks {
        family: grouped(".qoder/settings.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[],
    limits: &["File locations follow Claude Code's layout; Qoder does not document every path."],
    driver: Driver {
        keys: keys(&[token("qoder", "QODER_PERSONAL_ACCESS_TOKEN")]),
        ..acp(&["--acp"])
    },
};

pub static CODEBUDDY: AgentSpec = AgentSpec {
    binding: NativeBinding::CodeBuddy,
    name: "CodeBuddy Code",
    executables: &["codebuddy"],
    tier: Tier::Full,
    root: ".codebuddy",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Not documented in detail: CodeBuddy is Claude Code compatible, so it shares `.mcp.json`.
    mcp: servers(".mcp.json", Some("stdio")),
    skills: Some(".codebuddy/skills"),
    subagents: markdown_subagents(".codebuddy/agents", true),
    hooks: Hooks {
        family: grouped(".codebuddy/settings.json"),
        events: CLAUDE_EVENTS,
    },
    trust: &[],
    limits: &[
        "File locations follow Claude Code's layout; CodeBuddy does not document every path.",
    ],
    driver: acp(&["--acp"]),
};

pub static ZED: AgentSpec = AgentSpec {
    binding: NativeBinding::Zed,
    name: "Zed",
    executables: &["zed"],
    tier: Tier::Instructions,
    root: ".zed",
    commands: None,
    instructions: Instructions::AgentsMd,
    mcp: Mcp {
        file: ".zed/settings.json",
        shape: McpShape::Zed,
    },
    skills: SHARED_SKILLS,
    subagents: NO_SUBAGENTS,
    hooks: NO_HOOKS,
    trust: &["Trust the worktree: Restricted Mode holds back project MCP servers and skills."],
    limits: &[
        "Zed reads only the first instruction file it finds: a `.rules`, `.cursorrules`, `.windsurfrules`, `.clinerules` or `.github/copilot-instructions.md` file hides AGENTS.md.",
    ],
    driver: NO_DRIVER,
};

pub static WARP: AgentSpec = AgentSpec {
    binding: NativeBinding::Warp,
    name: "Warp",
    executables: &["warp"],
    tier: Tier::Instructions,
    root: ".warp",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Warp reads Claude Code's `.mcp.json`, so the entry is shared.
    mcp: servers(".mcp.json", Some("stdio")),
    skills: SHARED_SKILLS,
    subagents: NO_SUBAGENTS,
    hooks: NO_HOOKS,
    trust: &["Approve the project MCP server; Warp asks again after every restart."],
    limits: &["No context hooks: AGENTS.md tells Warp's agent to load Graphit context."],
    driver: NO_DRIVER,
};

pub static CRUSH: AgentSpec = AgentSpec {
    binding: NativeBinding::Crush,
    name: "Crush",
    executables: &["crush"],
    tier: Tier::Instructions,
    root: ".crush",
    commands: None,
    instructions: Instructions::AgentsMd,
    // The legacy JSON file still loads; crushrc is a shell script Graphit does not edit.
    mcp: Mcp {
        file: ".crush.json",
        shape: McpShape::Crush,
    },
    skills: SHARED_SKILLS,
    subagents: NO_SUBAGENTS,
    hooks: NO_HOOKS,
    trust: &[],
    limits: &[
        "No context hooks: AGENTS.md tells Crush to load Graphit context. Crush also reads CLAUDE.md and GEMINI.md, so instructions may appear twice.",
    ],
    driver: NO_DRIVER,
};

pub static JETBRAINS: AgentSpec = AgentSpec {
    binding: NativeBinding::JetBrains,
    name: "JetBrains AI Assistant / Air",
    executables: &[],
    tier: Tier::Instructions,
    root: ".jetbrains",
    commands: None,
    instructions: Instructions::AgentsMd,
    // Air keeps MCP servers in the user's `~/.jetbrains/mcp/mcp.json`.
    mcp: NO_MCP,
    skills: SHARED_SKILLS,
    subagents: NO_SUBAGENTS,
    hooks: NO_HOOKS,
    trust: &[
        "Add the MCP server in the IDE (Settings → Tools → AI Assistant → MCP) or `~/.jetbrains/mcp/mcp.json`: command `graphit`, args `mcp --stdio`.",
    ],
    limits: &[
        "No context hooks: AGENTS.md carries the mandates. An agent picker: each ACP agent it runs uses its own Graphit integration.",
    ],
    driver: NO_DRIVER,
};

impl NativeBinding {
    /// Agents whose helper roles and coordinator profiles come from the Hub role pipeline
    /// (`native::render`); every other agent gets them from the baseline writers.
    pub const HUB_ROLE_AGENTS: [Self; 8] = [
        Self::Antigravity,
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::KiroV3,
        Self::OpenCode,
        Self::Qwen,
        Self::Kimi,
    ];
}

impl NativeBinding {
    /// Whether Graphit can drive this agent headless. Features that drive the user's default
    /// agent check this and, when it is false, name the agents for which it is true.
    pub fn has_driver(self) -> bool {
        self.spec().driver.protocol.is_some()
    }
    /// The agents Graphit can drive headless.
    pub fn with_driver() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|binding| binding.has_driver())
    }
}

impl AgentSpec {
    pub fn hook(&self, event: HookEvent) -> Option<&'static HookBinding> {
        self.hooks.events.iter().find(|hook| hook.event == event)
    }
}

impl NativeBinding {
    /// The executable Graphit's CLI drivers launch.
    pub fn executable(self) -> &'static str {
        self.spec().executables.first().copied().unwrap_or("")
    }
    /// Identify an agent from an executable basename such as `cursor-agent`.
    pub fn for_executable(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|binding| binding.spec().executables.contains(&name))
    }
    pub(crate) const fn agent_extension(self) -> &'static str {
        self.spec().subagents.extension
    }
    pub const fn schema(self) -> &'static str {
        match self {
            Self::Codex => "codex-agent-toml",
            _ => "agent-md",
        }
    }
    pub(crate) fn agent_path(self, name: &str) -> String {
        let spec = self.spec();
        let dir = spec.subagents.dir.unwrap_or(spec.root);
        format!("{dir}/{name}.{}", spec.subagents.extension)
    }
    /// The adapter namespace that owns this agent's project skills: every agent that reads
    /// `.agents/skills` shares the one whose root is `.agents`.
    pub fn skill_adapter(self) -> AdapterId {
        let dir = self.spec().skills.unwrap_or(".agents/skills");
        let root = dir.split('/').next().unwrap_or(dir);
        AdapterId::ALL
            .iter()
            .copied()
            .find(|adapter| adapter.binding().spec().root == root)
            .unwrap_or(self.adapter())
    }
    pub(crate) fn skill_path(self, name: &str) -> String {
        let spec = self.spec();
        let dir = spec.skills.unwrap_or(".agents/skills");
        format!("{dir}/{name}/SKILL.md")
    }
}

/// Relative host folders for Hub artifacts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub root: &'static str,
    pub commands: Option<&'static str>,
    pub skills: &'static str,
    pub agents: &'static str,
}
impl AdapterId {
    pub fn layout(self) -> Layout {
        let spec = self.binding().spec();
        Layout {
            root: spec.root,
            commands: spec.commands,
            skills: spec.skills.unwrap_or(".agents/skills"),
            agents: spec.subagents.dir.unwrap_or(spec.root),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParseError(&'static str);
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ParseError {}
pub type BindingParseError = ParseError;
pub type AdapterParseError = ParseError;

impl fmt::Display for NativeBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for NativeBinding {
    type Err = ParseError;
    fn from_str(value: &str) -> Result<Self, ParseError> {
        let value = value.to_ascii_lowercase();
        // `agy` is Antigravity's executable name.
        let value = match value.as_str() {
            "agy" => "antigravity",
            other => other,
        };
        Self::ALL
            .iter()
            .copied()
            .find(|binding| binding.as_str() == value)
            .ok_or(ParseError("unknown or empty agent name"))
    }
}
/// Accepts the same names as `FromStr`.
impl<'de> Deserialize<'de> for NativeBinding {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        name.parse().map_err(serde::de::Error::custom)
    }
}
impl fmt::Display for AdapterId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for AdapterId {
    type Err = ParseError;
    fn from_str(value: &str) -> Result<Self, ParseError> {
        Self::ALL
            .iter()
            .copied()
            .find(|id| value.eq_ignore_ascii_case(id.as_str()))
            .ok_or(ParseError("unknown or empty adapter name"))
    }
}

#[cfg(test)]
mod tests;
