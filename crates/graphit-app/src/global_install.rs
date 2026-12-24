//! One agent's Graphit integration in the user's own configuration, so every session of that
//! agent, in any folder, gets the mandates, the MCP server, the context hooks or plugin, the
//! helper roles and the skills. `graphit init --global` installs it, every `init`, `sync` and
//! `self-update` refreshes it, and `graphit remove --global` takes it away. The installation's
//! `hosts.json` records what Graphit wrote, owned by `<agent>@global`, so files the user edited
//! are reported as conflicts and left alone, and shared files keep everything else.
use graphit_core::{brand::Brand, file_io::SnapshotContext, project_paths::InstallationPaths};
use graphit_hub::agents::{
    HookEvent, NativeBinding,
    apply::{self, Report, State},
    files::{self, Context, HostFile, Skill},
    global::{self, Global, Plugin},
};
use graphit_runtime::{InstructionModule, skill_instructions::skill_templates};
use serde::Serialize;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// What one global install, refresh or removal did.
#[derive(Debug, Serialize)]
pub struct Outcome {
    pub agent: NativeBinding,
    /// The agent's configuration directory (Graphit's plugin directory for Claude Code).
    pub root: PathBuf,
    pub changed: Vec<PathBuf>,
    pub unchanged: Vec<PathBuf>,
    pub conflicts: Vec<PathBuf>,
    /// The agent CLI steps that registered or withdrew a plugin.
    pub plugin: Vec<String>,
    /// What this agent's global install does not cover.
    pub limits: &'static [&'static str],
}

/// How long an agent waits for a Graphit hook, as in a project install.
const HOOK_TIMEOUT: Duration = Duration::from_secs(30);

fn owner(binding: NativeBinding) -> String {
    format!("{}@global", binding.as_str())
}
fn state_file(installation: &InstallationPaths) -> PathBuf {
    installation.root().join("hosts.json")
}
fn layout(binding: NativeBinding) -> io::Result<Global> {
    global::global(binding).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "{} documents no user-level configuration Graphit can install into",
                binding.spec().name
            ),
        )
    })
}
fn home(installation: &InstallationPaths) -> io::Result<PathBuf> {
    installation
        .home_directory()
        .map(Path::to_owned)
        .or_else(std::env::home_dir)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home directory"))
}
fn environment(key: &str) -> Option<OsString> {
    std::env::var_os(key)
}
fn root(installation: &InstallationPaths, binding: NativeBinding) -> io::Result<PathBuf> {
    let root = layout(binding)?.resolve_root(
        &environment,
        &home(installation)?,
        &installation.root().join("agents").join(binding.as_str()),
    );
    if !root.is_absolute()
        || root
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} configuration directory must be absolute",
                binding.spec().name
            ),
        ));
    }
    Ok(root)
}

/// The agents installed globally, in registry order.
pub fn installed(installation: &InstallationPaths) -> io::Result<Vec<NativeBinding>> {
    let owners = State::load(&state_file(installation))?.owners();
    Ok(NativeBinding::ALL
        .into_iter()
        .filter(|binding| owners.contains(&owner(*binding)))
        .collect())
}

/// Install or refresh `binding`'s global integration.
pub fn install(
    installation: &InstallationPaths,
    binding: NativeBinding,
    original: &SnapshotContext,
) -> io::Result<Outcome> {
    let global = layout(binding)?;
    let root = root(installation, binding)?;
    let files = render(installation, binding, &global, &root, original)?;
    let report = write(installation, binding, |states, owners| {
        apply::install(&root, installation.brand().key(), owners, &files, states)
    })?;
    let plugin = match global.plugin {
        Some(Plugin::Claude) => claude_plugin(installation.brand(), &root, true)?,
        None => Vec::new(),
    };
    Ok(outcome(binding, root, report, plugin, &global))
}

/// Remove `binding`'s global integration: what Graphit wrote and nothing else.
pub fn remove(installation: &InstallationPaths, binding: NativeBinding) -> io::Result<Outcome> {
    let global = layout(binding)?;
    let root = root(installation, binding)?;
    let plugin = match global.plugin {
        Some(Plugin::Claude) => claude_plugin(installation.brand(), &root, false)?,
        None => Vec::new(),
    };
    let report = write(installation, binding, |states, owners| {
        apply::remove(&root, installation.brand().key(), owners, states)
    })?;
    Ok(outcome(binding, root, report, plugin, &global))
}

/// Refresh every global install, as `init`, `sync` and `self-update` do. One agent's failure
/// does not stop the others.
pub fn refresh(
    installation: &InstallationPaths,
    original: &SnapshotContext,
) -> io::Result<Vec<(NativeBinding, io::Result<Outcome>)>> {
    Ok(installed(installation)?
        .into_iter()
        .map(|binding| (binding, install(installation, binding, original)))
        .collect())
}

fn write(
    installation: &InstallationPaths,
    binding: NativeBinding,
    step: impl FnOnce(&mut [&mut State; 2], [&str; 2]) -> io::Result<Report>,
) -> io::Result<Report> {
    // Global pieces are absolute, so they go to the second (installation) state.
    let mut unused = State::default();
    let mut state = State::load(&state_file(installation))?;
    let owner = owner(binding);
    let report = step(&mut [&mut unused, &mut state], [binding.as_str(), &owner])?;
    state.save()?;
    Ok(report)
}

fn outcome(
    agent: NativeBinding,
    root: PathBuf,
    report: Report,
    plugin: Vec<String>,
    global: &Global,
) -> Outcome {
    Outcome {
        agent,
        root,
        changed: report.changed,
        unchanged: report.unchanged,
        conflicts: report.conflicts,
        plugin,
        limits: global.limits,
    }
}

fn render(
    installation: &InstallationPaths,
    binding: NativeBinding,
    global: &Global,
    root: &Path,
    original: &SnapshotContext,
) -> io::Result<Vec<HostFile>> {
    let brand = installation.brand();
    // No project directory: the hook selects the project from the session's folder.
    let hook_argv = |event: HookEvent| -> Vec<String> {
        crate::project_hook_install::client::native_invocation(
            installation,
            None,
            binding,
            event,
            crate::session_hook_entry::Recipient::Coordinator,
        )
        .map(|command| {
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(|part| part.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
    };
    let roles = crate::host_install::roles(brand, original)?;
    let mandates = mandates(brand, original)?;
    let mcp_args = ["mcp".to_owned(), "--stdio".to_owned()];
    let env_vars = crate::project_hook_install::client::mcp_environment_variables(brand, binding)?;
    let context = Context {
        brand: brand.key(),
        mcp_command: brand.binary_name(),
        mcp_args: &mcp_args,
        mcp_env_vars: &env_vars,
        hook_argv: &hook_argv,
        mandates: &mandates,
        roles: &roles,
        timeout_secs: HOOK_TIMEOUT.as_secs(),
        kimi_home: crate::project_hook_install::client::kimi_config_dir(binding)?,
        claude_import: None,
    };
    Ok(files::render_global(
        binding.spec(),
        &context,
        global,
        root,
        &home(installation)?,
        &skills(brand)?,
        env!("GRAPHIT_COMPILED_BUILD_VERSION"),
    ))
}

/// The instructions block of a global install: the coordinator mandates, for sessions in
/// any folder, with or without a Graphit project.
pub(crate) fn mandates(brand: &Brand, original: &SnapshotContext) -> io::Result<String> {
    let name = brand.key();
    let header = format!(
        "# {name}\n\n{name} (code graph, service mesh, docs, memory, tasks and Hub) is installed for every session of this agent, through the `{name}` MCP server and the `{name}-*` skills. `{name} sync` manages this block; edit outside it.\n\nIn a folder that is a {name} project, its tools answer for that project; elsewhere, pass `project` or ask `{projects}` which projects exist. When this session received no {name} context at start, begin each task by recalling memory and the current task session with the {name} tools before other work.\n",
        projects = brand.mcp_tool_name(&["projects"])?,
    );
    graphit_runtime::policy_instructions::append_coordinator_mandates(
        header,
        brand,
        crate::host_install::limits(),
        original,
    )
    .map_err(io::Error::other)
}

/// One light skill per module: its description, and the tool that renders the full guide
/// for the session's project (overrides and module settings included).
fn skills(brand: &Brand) -> io::Result<Vec<Skill>> {
    let tool = brand.mcp_tool_name(&["module", "skill"])?;
    InstructionModule::ALL
        .into_iter()
        .map(|module| {
            Ok(Skill {
                name: brand.skill_name(module.name())?,
                description: skill_templates(module).description().to_owned(),
                body: format!(
                    "Before using {brand} {module} tools in this session, call `{tool}` with `module: \"{module}\"` and follow the guide it returns: it is rendered for the project this session works in.",
                    brand = brand.key(),
                    module = module.name(),
                ),
            })
        })
        .collect()
}

/// Register (or withdraw) Graphit's local marketplace and plugin with Claude Code at user
/// scope. A local marketplace loads the plugin in place, so a refresh only rewrites files.
fn claude_plugin(brand: &Brand, root: &Path, install: bool) -> io::Result<Vec<String>> {
    let name = brand.key();
    let plugin = format!("{name}@{name}");
    let marketplace = root.to_string_lossy().into_owned();
    let installed = claude(&["plugin", "list", "--json"])
        .ok()
        .is_some_and(|out| listed(&out, &plugin));
    let mut steps = Vec::new();
    if install {
        if !installed {
            let known = claude(&["plugin", "marketplace", "list", "--json"])
                .ok()
                .is_some_and(|out| listed(&out, name));
            if !known {
                claude(&[
                    "plugin",
                    "marketplace",
                    "add",
                    &marketplace,
                    "--scope",
                    "user",
                ])?;
                steps.push(format!(
                    "claude plugin marketplace add {marketplace} --scope user"
                ));
            }
            claude(&["plugin", "install", &plugin, "--scope", "user"])?;
            steps.push(format!("claude plugin install {plugin} --scope user"));
        }
    } else {
        if installed {
            claude(&["plugin", "uninstall", &plugin, "--scope", "user"])?;
            steps.push(format!("claude plugin uninstall {plugin} --scope user"));
        }
        if claude(&["plugin", "marketplace", "list", "--json"])
            .ok()
            .is_some_and(|out| listed(&out, name))
        {
            claude(&["plugin", "marketplace", "remove", name])?;
            steps.push(format!("claude plugin marketplace remove {name}"));
        }
    }
    Ok(steps)
}

/// Whether a `--json` listing names `name` (an entry's `name` or `id`).
fn listed(output: &str, name: &str) -> bool {
    fn walk(value: &serde_json::Value, name: &str) -> bool {
        match value {
            serde_json::Value::Array(items) => items.iter().any(|item| walk(item, name)),
            serde_json::Value::Object(map) => {
                ["name", "id"]
                    .iter()
                    .any(|key| map.get(*key).and_then(|v| v.as_str()) == Some(name))
                    || map.values().any(|item| walk(item, name))
            }
            _ => false,
        }
    }
    serde_json::from_str::<serde_json::Value>(output).is_ok_and(|value| walk(&value, name))
}

fn claude(args: &[&str]) -> io::Result<String> {
    let program = NativeBinding::Claude.spec().executables[0];
    let output = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Claude Code ({program}) is needed to install the Graphit plugin: {error}"),
            )
        })?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_match_names_and_ids_anywhere() {
        assert!(listed(
            r#"[{"id":"graphit@graphit","enabled":true}]"#,
            "graphit@graphit"
        ));
        assert!(listed(
            r#"{"marketplaces":[{"name":"graphit"}]}"#,
            "graphit"
        ));
        assert!(!listed(r#"[{"name":"other"}]"#, "graphit"));
        assert!(!listed("not json", "graphit"));
    }
}
