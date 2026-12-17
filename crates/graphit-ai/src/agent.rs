//! Headless agent CLI drivers: one API over every agent the registry can drive.
//!
//! [`run`] starts the agent, sends one prompt (resuming a native session when asked) and
//! streams [`Event`]s while it works. The protocol comes from the agent registry: ACP for
//! every agent that has it, and the native JSON modes of Claude Code (and Amp, which speaks
//! the same format), Codex and Pi. Every run gets Graphit's MCP server explicitly where the
//! agent accepts one, and read-only runs refuse edits and commands through the agent's own
//! permission options or, for ACP, through the client's permission answers.
mod acp;
mod jsonl;

use graphit_core::file_io::SnapshotContext;
use graphit_hub::{
    NativeBinding,
    agents::{ModelFormat, ModelList, Protocol},
};
use graphit_process::{Isolation, Limits};
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
    fmt,
    future::Future,
    io,
    path::{Path, PathBuf},
};

/// What a run may do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    /// Live, Dream and agent hooks: read files and Graphit records; edits and commands are
    /// refused.
    ReadOnly,
    /// Role runs: the role's own tools, including Graphit writes.
    Write,
}

/// Graphit's MCP server as the agent should start it.
#[derive(Clone, Debug, Default)]
pub struct McpServer {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}
impl McpServer {
    /// The server entry in the `mcpServers` JSON shape most agents read.
    fn json(&self) -> Value {
        let env: serde_json::Map<String, Value> = self
            .env
            .iter()
            .map(|(name, value)| (name.clone(), Value::String(value.clone())))
            .collect();
        serde_json::json!({"command": self.command, "args": self.args, "env": env})
    }
}

/// One headless run.
#[derive(Clone, Debug)]
pub struct Launch {
    pub binding: NativeBinding,
    /// The resolved executable (see [`resolve`]).
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
    pub access: Access,
    /// A model id from [`models`]; `None` keeps the agent's own default.
    pub model: Option<String>,
    /// A native session to continue.
    pub resume: Option<String>,
    /// Job instructions: a system prompt where the agent takes one, else the prompt's preface
    /// on the first turn.
    pub instructions: Option<String>,
    pub mcp: Option<McpServer>,
    /// The Graphit tools a read-only run may call (bare names such as `ast_search`). `None`
    /// allows every Graphit tool.
    pub tools: Option<Vec<String>>,
    /// A native agent profile or ACP mode to run (role runs).
    pub agent: Option<String>,
    /// Runs for one of several people on a shared server: the process cannot read what other
    /// runs or the daemon hold (see [`graphit_process::Isolation`]).
    pub isolated: bool,
    pub limits: Limits,
}

/// What the agent did, in the order it did it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The native session id, for a later resume.
    Session {
        id: String,
    },
    Text {
        text: String,
    },
    Thinking {
        text: String,
    },
    ToolCall {
        id: String,
        title: String,
        input: Value,
    },
    ToolResult {
        id: String,
        output: Value,
        is_error: bool,
    },
}

/// A finished turn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub session: Option<String>,
    pub answer: String,
}

/// Why a run did not finish.
#[derive(Debug)]
pub enum Error {
    /// The agent has no headless driver, or the driver cannot do what was asked.
    Unsupported(&'static str),
    Spawn(io::Error),
    Cancelled,
    TimedOut,
    /// Output or prompt past a limit.
    Limit,
    /// The consumer refused an event.
    Sink(io::Error),
    /// The agent failed; the message is the agent's own (error text, stop reason, stderr).
    Agent(String),
}
impl Error {
    pub fn kind(&self) -> io::ErrorKind {
        match self {
            Self::Unsupported(_) => io::ErrorKind::Unsupported,
            Self::Spawn(error) | Self::Sink(error) => error.kind(),
            Self::Cancelled => io::ErrorKind::Interrupted,
            Self::TimedOut => io::ErrorKind::TimedOut,
            Self::Limit => io::ErrorKind::FileTooLarge,
            Self::Agent(_) => io::ErrorKind::Other,
        }
    }
    fn context(original: &SnapshotContext) -> Self {
        if original.cancellation().is_cancelled() {
            Self::Cancelled
        } else {
            Self::TimedOut
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "not supported: {what}"),
            Self::Spawn(error) => write!(f, "agent did not start: {error}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::TimedOut => f.write_str("timed out"),
            Self::Limit => f.write_str("output limit reached"),
            Self::Sink(error) => write!(f, "event delivery failed: {error}"),
            Self::Agent(message) => write!(f, "agent failed: {message}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        io::Error::new(error.kind(), error.to_string())
    }
}

/// Receives events while the agent works. Closures `FnMut(Event) -> io::Result<()>` qualify.
pub trait Sink: Send {
    fn event(&mut self, event: Event) -> impl Future<Output = io::Result<()>> + Send;
}
impl<F: FnMut(Event) -> io::Result<()> + Send> Sink for F {
    async fn event(&mut self, event: Event) -> io::Result<()> {
        self(event)
    }
}

/// Find the agent's driver executable on `PATH` (from `environment`), trying each name the
/// registry lists.
pub fn resolve(
    binding: NativeBinding,
    environment: &[(OsString, OsString)],
    cwd: &Path,
) -> Option<PathBuf> {
    let spec = binding.spec();
    spec.driver.protocol?;
    let path = environment
        .iter()
        .find(|(key, _)| key == OsStr::new("PATH"))
        .map(|(_, value)| value.clone());
    let names = match spec.driver.program {
        Some(program) => std::slice::from_ref(&program).to_vec(),
        None => spec.executables.to_vec(),
    };
    names
        .into_iter()
        .find_map(|name| which::which_in(name, path.as_ref(), cwd).ok())
}

/// The agents Graphit can drive headless, in registry order.
pub fn drivable() -> impl Iterator<Item = NativeBinding> {
    NativeBinding::with_driver()
}

/// The separation an isolated run of `binding` asks for.
pub fn isolation(binding: NativeBinding, isolated: bool) -> Isolation {
    if isolated {
        Isolation::Domain {
            mounts: binding.spec().driver.mounts,
        }
    } else {
        Isolation::None
    }
}

/// Run one prompt to the end of the agent's turn.
pub async fn run(
    launch: &Launch,
    prompt: &str,
    original: &SnapshotContext,
    sink: &mut impl Sink,
) -> Result<Outcome, Error> {
    original.check().map_err(|_| Error::context(original))?;
    if prompt.trim().is_empty() {
        return Err(Error::Unsupported("an empty prompt"));
    }
    match protocol(launch.binding)? {
        Protocol::Acp => acp::run(launch, prompt, original, sink).await,
        protocol => jsonl::run(protocol, launch, prompt, original, sink).await,
    }
}

/// The command line a run starts, and the prompt it writes to stdin (JSONL drivers). ACP
/// agents get their prompt over the protocol.
pub fn command(launch: &Launch, prompt: &str) -> Result<(Vec<OsString>, Option<String>), Error> {
    match protocol(launch.binding)? {
        Protocol::Acp => Ok((acp::command(launch.binding), None)),
        protocol => jsonl::command(protocol, launch, prompt),
    }
}

fn protocol(binding: NativeBinding) -> Result<Protocol, Error> {
    binding
        .spec()
        .driver
        .protocol
        .ok_or(Error::Unsupported("this agent has no headless mode"))
}

/// The prompt with the job instructions in front, for agents without a system prompt option.
/// A resumed session already has them.
fn prefaced(launch: &Launch, prompt: &str) -> String {
    match (&launch.instructions, &launch.resume) {
        (Some(instructions), None) => format!("{instructions}\n\n---\n\n{prompt}"),
        _ => prompt.to_owned(),
    }
}

/// Whether a tool name or title names one of the run's Graphit tools.
fn graphit_tool(launch: &Launch, name: &str) -> bool {
    let bare = name
        .rsplit(['/', '.'])
        .next()
        .unwrap_or(name)
        .trim_start_matches("mcp__graphit__");
    if !name.contains("graphit") {
        return false;
    }
    launch
        .tools
        .as_ref()
        .is_none_or(|tools| tools.iter().any(|tool| tool == bare))
}

/// A model an agent offers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Model {
    pub id: String,
    pub name: String,
}
impl Model {
    fn id(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: id.to_owned(),
        }
    }
}

/// The models the agent offers, from its listing command or its ACP session. An empty list
/// means only the agent's own default.
pub async fn models(
    binding: NativeBinding,
    program: &Path,
    cwd: &Path,
    environment: &[(OsString, OsString)],
    isolated: bool,
    limits: Limits,
    original: &SnapshotContext,
) -> io::Result<Vec<Model>> {
    let isolation = isolation(binding, isolated);
    match binding.spec().driver.models {
        ModelList::Defaults(ids) => Ok(ids.iter().map(|id| Model::id(id)).collect()),
        ModelList::Acp => {
            acp::models(
                binding,
                program,
                cwd,
                environment,
                isolation,
                limits,
                original,
            )
            .await
        }
        ModelList::Command(argv, format) => {
            let request = graphit_process::Request {
                program: program.to_owned(),
                args: argv.iter().map(OsString::from).collect(),
                cwd: cwd.to_owned(),
                environment: environment.to_vec(),
                stdin: None,
                limits,
            };
            let outcome = graphit_process::run_isolated(
                request,
                isolation,
                graphit_process::Retention::Full,
                &mut graphit_process::IgnoreChunks,
                original,
            )
            .await
            .map_err(io::Error::from)?;
            let stdout = outcome
                .transcript
                .as_ref()
                .map(|t| String::from_utf8_lossy(t.stdout()).into_owned())
                .unwrap_or_default();
            if !outcome.status.success() {
                return Err(io::Error::other(format!(
                    "model listing exited with {}",
                    outcome.status
                )));
            }
            Ok(parse_models(format, &stdout))
        }
    }
}

/// Parse a listing command's output.
pub fn parse_models(format: ModelFormat, output: &str) -> Vec<Model> {
    match format {
        ModelFormat::CodexJson => {
            let value: Value = serde_json::from_str(output.trim()).unwrap_or_default();
            let list = value.get("models").unwrap_or(&value);
            list.as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["visibility"].as_str().is_none_or(|v| v == "list"))
                .filter_map(|m| {
                    let id = m["slug"].as_str().or_else(|| m["id"].as_str())?;
                    Some(Model {
                        id: id.to_owned(),
                        name: m["display_name"].as_str().unwrap_or(id).to_owned(),
                    })
                })
                .collect()
        }
        ModelFormat::Lines => output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.contains(char::is_whitespace))
            .map(Model::id)
            .collect(),
        ModelFormat::PiTable => output
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut columns = line.split_whitespace();
                let provider = columns.next()?;
                let model = columns.next()?;
                Some(Model::id(&format!("{provider}/{model}")))
            })
            .collect(),
    }
}
