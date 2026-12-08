//! Hub MCP server artifacts: a Python server run through uv. Its folder `<brand>/mcp/<name>/`
//! (or `mcp/<name>/` in the installation directory) holds only `server.py`, which carries a
//! PEP 723 inline-metadata block, and `server.py.lock` (`uv lock --script server.py`). Agents
//! start it with `<binary> mcp run <name>` over stdio; that entry, in each agent's own config,
//! is the only thing that marks an MCP name as a server artifact.
use crate::agents::{
    Mcp, McpShape, NativeBinding, apply,
    files::{Format, HostFile, server_entry},
};
use serde_json::{Map, Value, json};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

/// The folder of server artifacts under the project's brand directory or the installation.
pub const DIRECTORY: &str = "mcp";
pub const SCRIPT: &str = "server.py";
pub const LOCK: &str = "server.py.lock";
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
pub const MAX_LOCK_BYTES: u64 = 4 * 1024 * 1024;
/// The longest server name.
pub const MAX_NAME_BYTES: usize = 64;
/// The longest description taken from the module docstring.
pub const MAX_DESCRIPTION_BYTES: usize = 1024;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// A server name is one safe path segment: ASCII letters, digits, `_`, `-` and `.`, starting
/// with a letter or digit, at most 64 bytes, and no Windows device name.
pub fn validate_name(name: &str) -> io::Result<()> {
    let refused = || {
        invalid(format!(
            "{name:?} is not a valid MCP server name: use 1 to {MAX_NAME_BYTES} ASCII letters, digits, \
             '_', '-' or '.', starting with a letter or digit"
        ))
    };
    if name.is_empty()
        || name.len() > MAX_NAME_BYTES
        || !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        || name.contains("..")
    {
        return Err(refused());
    }
    crate::projection::validate_name(name).map_err(|_| refused())
}

/// The arguments after the program in every agent entry: `mcp run <name>`.
pub fn arguments(name: &str) -> Vec<String> {
    vec!["mcp".into(), "run".into(), name.into()]
}

/// The owner recorded for an entry this artifact wrote in an agent's config. It never parses
/// as an agent, so it does not count as an initialised agent.
pub fn owner(binding: NativeBinding, name: &str) -> String {
    format!("mcp-server:{name}:{}", binding.as_str())
}

/// Where the agent keeps project MCP servers. Kiro's file is written by the Hub's shared
/// document writer for Graphit itself; server artifacts use its `mcpServers` object directly.
fn config(binding: NativeBinding) -> Option<(&'static str, McpShape)> {
    let spec = binding.spec();
    match (binding, spec.mcp.shape) {
        (NativeBinding::KiroV3, _) => Some((spec.mcp.file, McpShape::Servers { stdio_type: None })),
        (_, McpShape::None) => None,
        (_, shape) => Some((spec.mcp.file, shape)),
    }
}

/// The entry `<program> mcp run <name>` in the agent's project config, in its own spelling;
/// `None` when the agent keeps no project MCP file.
pub fn entry(binding: NativeBinding, name: &str, program: &str) -> Option<HostFile> {
    let (file, shape) = config(binding)?;
    server_entry(
        binding,
        Mcp { file, shape },
        name,
        program,
        &arguments(name),
        &[],
    )
}

/// What one agent's config holds under an MCP server name.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// Exactly `<program> mcp run <name>` over stdio.
    Server,
    /// `<program> mcp run <name>` with extra arguments, environment or options.
    ServerWithOptions,
    /// Any other server, normalized so the spellings of different agents compare equal.
    Config(Value),
}

/// The entry the agent's project config holds under `name`, `None` when there is none.
pub fn read(
    root: &Path,
    binding: NativeBinding,
    name: &str,
    program: &str,
) -> io::Result<Option<Entry>> {
    let Some((file, shape)) = config(binding) else {
        return Ok(None);
    };
    let key = |path: &[&str]| {
        path.iter()
            .map(|part| (*part).to_owned())
            .collect::<Vec<_>>()
    };
    let (format, path) = match shape {
        McpShape::None => return Ok(None),
        McpShape::Servers { .. } => (Format::Json, key(&["mcpServers", name])),
        McpShape::TomlServers => (Format::Toml, key(&["mcp_servers", name])),
        McpShape::OpenCode => (Format::Json, key(&["mcp", "servers", name])),
        McpShape::Kilo | McpShape::Crush => (Format::Json, key(&["mcp", name])),
        McpShape::Amp => (Format::Json, key(&["amp.mcpServers", name])),
        McpShape::Zed => (Format::Json, key(&["context_servers", name])),
        McpShape::Vibe => (Format::Toml, key(&["mcp_servers"])),
    };
    let value = apply::read(root, Path::new(file), format, &path)
        .map_err(|error| io::Error::new(error.kind(), format!("{file}: {error}")))?;
    let value = match (shape, value) {
        (_, None) => return Ok(None),
        (McpShape::Vibe, Some(Value::Array(servers))) => {
            let mut matching = servers
                .into_iter()
                .filter(|server| server.get("name").and_then(Value::as_str) == Some(name));
            match (matching.next(), matching.next()) {
                (None, _) => return Ok(None),
                (Some(server), None) => server,
                (Some(_), Some(_)) => {
                    return Err(invalid_data(format!(
                        "{file} declares the MCP server {name:?} more than once"
                    )));
                }
            }
        }
        (McpShape::Vibe, Some(_)) => return Ok(None),
        (_, Some(value)) => value,
    };
    Ok(Some(classify(normalize(value), name, program)))
}

/// One spelling for every agent: `{"argv", "env", "options"}` for a local server,
/// `{"url", "options"}` for a remote one, the value itself otherwise.
fn normalize(value: Value) -> Value {
    let Value::Object(mut fields) = value else {
        return value;
    };
    // Spellings of the transport and the server's own name carry nothing to compare.
    fields.remove("name");
    if fields
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| matches!(kind, "stdio" | "local"))
    {
        fields.remove("type");
    }
    if fields.get("transport").and_then(Value::as_str) == Some("stdio") {
        fields.remove("transport");
    }
    let env = fields
        .remove("env")
        .or_else(|| fields.remove("environment"))
        .unwrap_or_else(|| json!({}));
    match fields.remove("command") {
        Some(Value::String(command)) => {
            let mut argv = vec![Value::String(command)];
            match fields.remove("args") {
                Some(Value::Array(args)) => argv.extend(args),
                Some(other) => {
                    fields.insert("args".into(), other);
                }
                None => {}
            }
            json!({"argv": argv, "env": env, "options": fields})
        }
        Some(Value::Array(argv)) => json!({"argv": argv, "env": env, "options": fields}),
        Some(other) => {
            fields.insert("command".into(), other);
            fields.insert("env".into(), env);
            Value::Object(fields)
        }
        None => {
            if env != json!({}) {
                fields.insert("env".into(), env);
            }
            let url = ["url", "httpUrl", "serverUrl"]
                .into_iter()
                .find_map(|key| fields.remove(key));
            match url {
                Some(url) => {
                    for kind in ["http", "remote", "streamable-http", "sse"] {
                        if fields.get("type").and_then(Value::as_str) == Some(kind) {
                            fields.remove("type");
                        }
                    }
                    json!({"url": url, "options": fields})
                }
                None => Value::Object(fields),
            }
        }
    }
}

fn classify(normalized: Value, name: &str, program: &str) -> Entry {
    let server = json!([program, "mcp", "run", name]);
    let Some(argv) = normalized.get("argv").and_then(Value::as_array) else {
        return Entry::Config(normalized);
    };
    if argv.len() >= 4 && argv[..4] == server.as_array().expect("argv")[..] {
        let clean = argv.len() == 4
            && normalized["env"] == json!({})
            && normalized["options"] == Value::Object(Map::new());
        return if clean {
            Entry::Server
        } else {
            Entry::ServerWithOptions
        };
    }
    Entry::Config(normalized)
}

/// What the agents' configs say about one MCP server name.
#[derive(Clone, Debug, PartialEq)]
pub enum Identity {
    /// No agent config names it.
    Absent,
    /// Every entry runs the server artifact; these agents carry it.
    Server(Vec<NativeBinding>),
    /// A plain MCP server configured in each agent; these agents carry it.
    Config(Vec<NativeBinding>),
}

/// Entries under one name that do not agree across agents, or that misuse the server command.
#[derive(Debug)]
pub struct Conflict {
    pub name: String,
    pub message: String,
}
impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Conflict {}
impl From<Conflict> for io::Error {
    fn from(conflict: Conflict) -> Self {
        io::Error::new(io::ErrorKind::InvalidInput, conflict)
    }
}

/// Read every agent's project config for `name`: the same name across agents is one
/// artifact, and entries that diverge are a conflict.
pub fn identify(root: &Path, name: &str, program: &str) -> io::Result<Identity> {
    let mut found: Vec<(NativeBinding, Entry)> = Vec::new();
    for binding in NativeBinding::ALL {
        if let Some(entry) = read(root, binding, name, program)? {
            found.push((binding, entry));
        }
    }
    resolve(name, program, found).map_err(Into::into)
}

fn resolve(
    name: &str,
    program: &str,
    found: Vec<(NativeBinding, Entry)>,
) -> Result<Identity, Conflict> {
    let agents = |filter: &dyn Fn(&Entry) -> bool| {
        found
            .iter()
            .filter(|(_, entry)| filter(entry))
            .map(|(binding, _)| binding.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if found
        .iter()
        .any(|(_, entry)| *entry == Entry::ServerWithOptions)
    {
        return Err(Conflict {
            name: name.into(),
            message: format!(
                "the MCP server {name:?} must be exactly `{program} mcp run {name}` over stdio, \
                 with no other arguments, environment or options ({})",
                agents(&|entry| *entry == Entry::ServerWithOptions)
            ),
        });
    }
    let Some((_, first)) = found.first() else {
        return Ok(Identity::Absent);
    };
    if found.iter().any(|(_, entry)| entry != first) {
        return Err(Conflict {
            name: name.into(),
            message: if found.iter().any(|(_, entry)| *entry == Entry::Server) {
                format!(
                    "the MCP server {name:?} runs the server artifact for {} but is configured \
                     otherwise for {}; make every agent's entry agree",
                    agents(&|entry| *entry == Entry::Server),
                    agents(&|entry| *entry != Entry::Server)
                )
            } else {
                format!(
                    "the MCP server {name:?} is configured differently across agents ({}); make \
                     every agent's entry agree",
                    agents(&|_| true)
                )
            },
        });
    }
    let bindings = found.iter().map(|(binding, _)| *binding).collect();
    Ok(if *first == Entry::Server {
        Identity::Server(bindings)
    } else {
        Identity::Config(bindings)
    })
}

/// A checked server artifact folder.
#[derive(Clone, Debug)]
pub struct Folder {
    pub script: PathBuf,
    pub lock: PathBuf,
    /// The first paragraph of the module docstring.
    pub description: String,
}

/// Check a server artifact folder: only `server.py` and `server.py.lock`, both regular files
/// within their size caps and not executable, a PEP 723 block and a module docstring.
pub fn inspect(directory: &Path) -> io::Result<Folder> {
    let metadata = fs::symlink_metadata(directory).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no MCP server folder at {}", directory.display()),
            )
        } else {
            error
        }
    })?;
    if !metadata.is_dir() {
        return Err(invalid_data(format!(
            "{} is not a directory",
            directory.display()
        )));
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name != SCRIPT && name != LOCK {
            return Err(invalid_data(format!(
                "{} holds {name:?}: an MCP server artifact holds only {SCRIPT} and {LOCK}",
                directory.display()
            )));
        }
        names.push(name.into_owned());
    }
    let script = directory.join(SCRIPT);
    let lock = directory.join(LOCK);
    if !names.iter().any(|name| name == SCRIPT) {
        return Err(invalid_data(format!(
            "{} has no {SCRIPT}",
            directory.display()
        )));
    }
    if !names.iter().any(|name| name == LOCK) {
        return Err(invalid_data(format!(
            "{} has no {LOCK}: run `uv lock --script {SCRIPT}` in that folder",
            directory.display()
        )));
    }
    for (path, cap) in [(&script, MAX_SCRIPT_BYTES), (&lock, MAX_LOCK_BYTES)] {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(invalid_data(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        if metadata.len() > cap {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!("{} is larger than {cap} bytes", path.display()),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 != 0 {
                return Err(invalid_data(format!(
                    "{} is executable; an MCP server artifact holds no executables (chmod -x it)",
                    path.display()
                )));
            }
        }
    }
    let text = fs::read_to_string(&script).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not UTF-8 text: {error}", script.display()),
        )
    })?;
    script_metadata(&text).map_err(|message| invalid_data(format!("{SCRIPT}: {message}")))?;
    let description = docstring(&text).ok_or_else(|| {
        invalid_data(format!(
            "{SCRIPT} has no module docstring: its first paragraph is the artifact's description"
        ))
    })?;
    Ok(Folder {
        script,
        lock,
        description,
    })
}

/// The one PEP 723 `script` block, parsed as TOML.
pub fn script_metadata(text: &str) -> Result<toml_edit::DocumentMut, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let Some(kind) = lines[index].strip_prefix("# /// ") else {
            index += 1;
            continue;
        };
        if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            index += 1;
            continue;
        }
        // The block runs to the last `# ///` of the comment lines that follow.
        let start = index + 1;
        let mut end = None;
        let mut cursor = start;
        while cursor < lines.len() && (lines[cursor] == "#" || lines[cursor].starts_with("# ")) {
            if lines[cursor] == "# ///" {
                end = Some(cursor);
            }
            cursor += 1;
        }
        let Some(end) = end else {
            return Err(format!(
                "the `# /// {kind}` block is not closed with `# ///`"
            ));
        };
        blocks.push((kind, &lines[start..end]));
        index = end + 1;
    }
    let mut scripts = blocks.iter().filter(|(kind, _)| *kind == "script");
    let Some((_, content)) = scripts.next() else {
        return Err(
            "no PEP 723 `# /// script` block: declare requires-python and dependencies there"
                .into(),
        );
    };
    if scripts.next().is_some() {
        return Err("more than one PEP 723 `# /// script` block".into());
    }
    let toml = content
        .iter()
        .map(|line| line.strip_prefix("# ").unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    toml.parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("the PEP 723 block is not valid TOML: {error}"))
}

/// The first paragraph of the module docstring, its whitespace collapsed.
pub fn docstring(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rest = text;
    loop {
        let trimmed = rest.trim_start();
        if let Some(comment) = trimmed.strip_prefix('#') {
            rest = comment.split_once('\n').map_or("", |(_, rest)| rest);
        } else {
            rest = trimmed;
            break;
        }
    }
    let rest = rest
        .strip_prefix(['r', 'R', 'u', 'U'])
        .filter(|rest| rest.starts_with(['"', '\'']))
        .unwrap_or(rest);
    let body = ["\"\"\"", "'''", "\"", "'"].into_iter().find_map(|quote| {
        let inner = rest.strip_prefix(quote)?;
        let mut escaped = false;
        for (at, c) in inner.char_indices() {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if inner[at..].starts_with(quote) {
                return Some(&inner[..at]);
            } else if quote.len() == 1 && c == '\n' {
                return None;
            }
        }
        None
    })?;
    let paragraph = body
        .trim()
        .lines()
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut description = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.len() > MAX_DESCRIPTION_BYTES {
        let mut cut = MAX_DESCRIPTION_BYTES;
        while !description.is_char_boundary(cut) {
            cut -= 1;
        }
        description.truncate(cut);
    }
    (!description.is_empty()).then_some(description)
}

#[cfg(test)]
mod tests;
