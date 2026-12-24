#[cfg(target_os = "linux")]
mod daemon_limits;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use graphit_core::{
    config::{ConfigDocument, ConfigKey, ConfigSnapshot, ConfigSource, ConfigStore},
    file_lock::Cancellation,
    project_inventory::{GlobalProjectInventory, ProjectInventorySnapshot},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::NativeBinding;
use graphit_hub::policy::{HubResourcePolicy, RESOURCE_LIMITS, ResourceSetting};
use std::io::Write as _;
use std::{
    collections::BTreeMap, ffi::OsString, io, path::PathBuf, process::ExitCode, time::Instant,
};

use crate::{build_metadata::Metadata, package, presentation, version};
use graphit_app::{
    auth_active, auth_cli, auth_entry,
    cli_catalog::{self, Call, Mount},
    foreground_source::ForegroundSource,
    service_entry::ServiceCommand,
    source_entry,
};

#[derive(Parser)]
struct Arguments {
    /// Print structured JSON for scripts instead of human-readable text.
    #[arg(long, global = true, help_heading = "Global options")]
    json: bool,
    /// Print the compiled build version.
    #[arg(short = 'V', long, exclusive = true)]
    version: bool,
    /// Override a configuration value; repeat for different keys (the last value wins).
    #[arg(short = 'c', long = "config", global = true, help_heading = "Global options", value_name = "KEY=VALUE", value_parser = parse_inline)]
    config: Vec<(ConfigKey, serde_json::Value)>,
    /// Run without interactive prompts.
    #[arg(long, global = true, help_heading = "Global options")]
    non_interactive: bool,
    /// Select the retained version of the current project.
    #[arg(long, global = true, help_heading = "Global options")]
    project_version: Option<String>,
    /// Override the installation directory (otherwise BRAND_GLOBAL_DIR or the home directory).
    #[arg(long, global = true, help_heading = "Global options")]
    global_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Prepare the installation and synchronize the current project.
    Init(crate::setup::InitArguments),
    /// Remove the Graphit project document and integrations, or withdraw one agent.
    Remove(crate::lifecycle::RemoveArguments),
    /// Stop and remove this user's Graphit installation and its local data.
    Uninstall,
    /// Reconcile installed Hub artifacts, native skills/agents, Git/agent hooks and MCP.
    Sync(graphit_app::sync_entry::Arguments),
    /// Reconcile maintained module skills independently.
    Skills(graphit_app::sync_entry::SkillsArguments),
    /// Inspect or persist the current Rust configuration.
    Config(graphit_app::config_entry::Arguments),
    /// Install the latest verified release and resume this installation's active daemon.
    SelfUpdate,
    /// Open the configured Browser served by the active daemon.
    Ui(graphit_app::ui_entry::Arguments),
    /// Control this installation from the Linux desktop tray.
    #[cfg(target_os = "linux")]
    Tray,
    /// Discover local projects or maintain their checkout inventory.
    Projects(graphit_app::foreground_project_control::client::Arguments),
    /// Follow the live Broker Now view for an explicitly selected project.
    Now(graphit_app::now_entry::Arguments),
    #[command(name = "_session-hook", hide = true)]
    SessionHook(graphit_app::session_hook_entry::Arguments),
    /// Search, read, list or export project Knowledge.
    Knowledge(KnowledgeArguments),
    /// Search, read, save, delete or index Memory records.
    Memory(MemoryArguments),
    /// List, search, read, save, delete and share Answers.
    Answer(AnswerArguments),
    /// Explore the service mesh and declare relations code does not show.
    Mesh(MeshArguments),
    /// Manage authentication providers in the private installation.
    Provider(Box<auth_cli::ProviderArguments>),
    /// List, inspect or select local profiles.
    Account(auth_cli::AccountArguments),
    /// Log in through a configured Local or Broker provider.
    Login(Box<auth_cli::LoginArguments>),
    /// Remove a stored profile.
    Logout(auth_cli::LogoutArguments),
    /// Refresh the active native Broker profile.
    Refresh(auth_cli::RefreshArguments),
    /// Export, inspect or import native packages.
    Package(package::Arguments),
    /// Install or synchronize three managed roles on the active daemon.
    Roles(graphit_app::managed_roles::client::Arguments),
    /// Install PROJECT context hooks on the active daemon.
    Hooks(graphit_app::project_hook_install::client::Arguments),
    /// Publish captured native SDK artifacts to an authorized Hub provider.
    Hub(graphit_app::hub_publish::Arguments),
    /// Publish the product Coordinator and PROJECT context hooks.
    Coordinator(graphit_app::project_coordinator_install::client::Arguments),
    /// Install or select local embedding models.
    Models(ModelsArguments),
    /// Find, read, save, note and export tasks and sessions.
    Task(TaskArguments),
    /// Search tasks, sessions, Memory, Answers, Knowledge and code at once.
    Search(cli_catalog::Search),
    /// List references from or to a task, session or Knowledge page.
    References(cli_catalog::References),
    /// Inspect indexes or request project reprocessing.
    Index(graphit_app::index_entry::Arguments),
    /// Configure Git hooks and bind native Task/Memory state to commits and merges.
    Git(graphit_app::git_records::Arguments),
    /// Run a `.md` Git hook of this project with the default agent.
    Hook(graphit_app::hook_run::Arguments),
    /// Search, query and read the code graph.
    Ast(AstArguments),
    /// Serve the MCP client transport over standard input/output.
    Mcp(McpArguments),
    /// Run or manage the authenticated local Source service.
    Daemon(DaemonArguments),
}
#[derive(clap::Args)]
struct KnowledgeArguments {
    #[command(subcommand)]
    command: KnowledgeCommand,
}
#[derive(Subcommand)]
enum KnowledgeCommand {
    #[command(flatten)]
    Records(cli_catalog::KnowledgeCommand),
    /// Freeze the current Knowledge snapshots and export an installable native package.
    Export(graphit_app::knowledge_export_entry::Arguments),
}
#[derive(clap::Args)]
struct MemoryArguments {
    #[command(subcommand)]
    command: MemoryCommand,
}
#[derive(Subcommand)]
enum MemoryCommand {
    #[command(flatten)]
    Records(cli_catalog::MemoryCommand),
    /// Ensure or explicitly refresh lexical indexes and configured embeddings.
    Index(graphit_app::memory_index_entry::Arguments),
}
#[derive(clap::Args)]
struct AnswerArguments {
    #[command(subcommand)]
    command: cli_catalog::AnswerCommand,
}
#[derive(clap::Args)]
struct MeshArguments {
    #[command(subcommand)]
    command: cli_catalog::MeshCommand,
}
#[derive(clap::Args)]
struct AstArguments {
    #[command(subcommand)]
    command: AstCommand,
}
#[derive(Subcommand)]
enum AstCommand {
    #[command(flatten)]
    Graph(cli_catalog::AstCommand),
    /// Export a published PROJECT graph or an installed AST context.
    Export(graphit_app::ast_export_entry::Arguments),
}
#[derive(clap::Args)]
struct TaskArguments {
    #[command(subcommand)]
    command: cli_catalog::TaskCommand,
}
#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
struct McpArguments {
    #[command(subcommand)]
    command: Option<McpCommand>,
    /// Explicit spelling of the default stdio transport.
    #[arg(long, hide = true)]
    stdio: bool,
    /// Forward only the transient credential of an owned managed-role run.
    #[arg(long)]
    role: bool,
    /// Use only the process-bound Web credentials of an owned Live turn.
    #[arg(long, conflicts_with_all = ["role", "project_dir"])]
    live_user: bool,
    /// Default PROJECT locator for the authenticated Root Source consumer.
    #[arg(long, conflicts_with_all = ["role", "live_user"])]
    project_dir: Option<PathBuf>,
}
/// MCP server artifacts: a Python server in `.graphit/mcp/<name>/`, run through uv.
#[derive(Subcommand)]
enum McpCommand {
    /// Start the MCP server artifact <name> over stdio through uv (what agents run).
    Run {
        /// The server's folder name.
        name: String,
    },
    /// Write `graphit mcp run <name>` into the MCP config of this project's agents.
    Add {
        /// The server's folder name.
        name: String,
    },
}
#[derive(clap::Args)]
struct DaemonArguments {
    /// Run the registered daemon from the installation's maintained inventory.
    #[arg(long, conflicts_with = "detached")]
    managed: bool,
    /// Run a Linux detached daemon from the maintained inventory.
    #[arg(long, hide = true, conflicts_with = "managed")]
    detached: bool,
    /// Run only Broker indexing jobs: no listener, UI or MCP (`daemon.mode: worker`).
    #[arg(long, conflicts_with_all = ["managed", "detached"])]
    worker: bool,
    #[command(subcommand)]
    command: Option<DaemonCommand>,
}
#[derive(Subcommand)]
enum DaemonCommand {
    /// Run until SIGINT or SIGTERM, then join jobs and remove owned discovery/key.
    Foreground,
    #[command(flatten)]
    Control(ServiceCommand),
}
#[derive(clap::Args)]
struct ModelsArguments {
    #[command(flatten)]
    operation: graphit_app::models::Arguments,
    /// Maximum operation duration in seconds.
    #[arg(long, global = true, default_value = "3600")]
    timeout: std::num::NonZeroU64,
}

fn style_help(command: clap::Command) -> clap::Command {
    style_command_help(command, "")
}

fn style_command_help(mut command: clap::Command, family: &str) -> clap::Command {
    if command.get_about().is_none() {
        let subject = match family {
            "provider" => "authentication providers",
            "account" => "stored account profiles",
            "coordinator" => "the Graphit Coordinator",
            "hooks" => "agent context hooks",
            "roles" => "managed roles",
            "skills" => "module skills",
            "daemon" => "the local daemon",
            "hub" => "Hub artifacts",
            "git" => "the project's Git integration",
            "hook" => "the project's Git hooks",
            "models" => "local models",
            "package" => "native packages",
            "task" => "Task and Session records",
            "ast" => "the code graph",
            "knowledge" => "project documentation",
            "memory" => "Memory records",
            "projects" => "local projects",
            "index" => "project indexes",
            "references" => "record and document references",
            _ => "the selected resource",
        };
        let action = match command.get_name() {
            "list" => "List",
            "show" => "Inspect",
            "add" => "Add",
            "update" => "Update",
            "remove" => "Remove",
            "use" => "Select",
            "install" => "Install",
            "sync" => "Synchronize",
            "enable" => "Enable",
            "disable" => "Disable",
            _ => "Manage",
        };
        command = command.about(format!("{action} {subject}."));
    }
    command = command
        .term_width(88)
        .help_template("{about-with-newline}\nUsage: {usage}\n\n{all-args}{after-help}");
    let names = command
        .get_arguments()
        .filter_map(|a| {
            let name = match a.get_long()? {
                "project-dir" | "global-dir" | "source-dir" | "source-project" => "DIRECTORY",
                "limit" | "page-size" => "COUNT",
                "agent" => "AGENT",
                "project-id" | "target-id" | "target-project-id" | "target-user-id" | "task"
                | "session" => "ID",
                "expected-revision" => "REVISION",
                "cursor" | "outgoing-cursor" | "incoming-cursor" => "CURSOR",
                "body-file" => "FILE",
                _ => return None,
            };
            Some((a.get_id().clone(), name))
        })
        .collect::<Vec<_>>();
    for (id, name) in names {
        command = command.mut_arg(id, |arg| arg.value_name(name));
    }
    let descriptions = command
        .get_arguments()
        .filter(|a| a.get_help().is_none())
        .filter_map(|a| {
            let help = match a.get_long()? {
                "id" => "Exact identifier returned by the corresponding list or search command.",
                "project-id" => "Exact project identifier; selection does not grant access.",
                "page-size" => "Maximum entries in this page.",
                "online" => "Filter local availability; use --online=false for offline entries.",
                "no-paths" => "Omit local checkout paths from the result.",
                "cursor" => "Continuation cursor returned by the previous page.",
                "expected-revision" => "Current record revision; a mismatch rejects the change.",
                "classification" => "Classification of the Memory record.",
                "mandatory" => "Include this record in mandatory project or user context.",
                "important" => "Mark this record as important.",
                "provider" => "Configured provider name.",
                "producer" => "Project ID that owns the artifact.",
                "profile" => "Stored account profile name.",
                "title" => "Title of the record.",
                "description" => "Description of the requested work.",
                "name" => "Name of the selected item.",
                "input" => "Source package file.",
                "output" => "Destination file or directory.",
                "project-dir" => {
                    "Select a project directory; relative paths use the working directory."
                }
                "agent" => "Native agent integration to configure.",
                "head" => "Return the first N lines.",
                "tail" => "Return the last N lines.",
                "start" => "First line to include (1-based).",
                "end" => "Last line to include (inclusive).",
                "before" => "Context lines before each match.",
                "after" => "Context lines after each match.",
                "pattern" => "Text to match in the selected source.",
                "regex" => "Treat the pattern as a regular expression.",
                "line-numbers" => "Include original line numbers.",
                _ => return None,
            };
            Some((a.get_id().clone(), help))
        })
        .collect::<Vec<_>>();
    for (id, help) in descriptions {
        command = command.mut_arg(id, |arg| arg.help(help));
    }
    command.mut_subcommands(|child| {
        let child_family = if family.is_empty() {
            child.get_name().to_owned()
        } else {
            family.to_owned()
        };
        style_command_help(child, &child_family)
    })
}

#[cfg(test)]
mod presentation_tests {
    use super::*;

    fn paths(command: &clap::Command, prefix: Vec<String>, result: &mut Vec<Vec<String>>) {
        result.push(prefix.clone());
        for child in command.get_subcommands().filter(|c| !c.is_hide_set()) {
            if child.get_name() == "help" {
                continue;
            }
            let mut path = prefix.clone();
            path.push(child.get_name().into());
            paths(child, path, result);
        }
    }

    #[test]
    fn every_public_command_has_consistent_help_and_global_output_option() {
        let mut parser = style_help(Arguments::command().name("graphit"));
        parser.build();
        parser.clone().debug_assert();
        let mut inventory = Vec::new();
        paths(&parser, vec!["graphit".into()], &mut inventory);
        assert!(
            inventory.len() >= 113,
            "incomplete inventory: {}",
            inventory.len()
        );
        for path in inventory {
            for global_first in [true, false] {
                let mut args = path.clone();
                if global_first {
                    args.insert(1, "--json".into());
                } else {
                    args.push("--json".into());
                }
                args.push("--help".into());
                let error = parser.clone().try_get_matches_from(args).unwrap_err();
                assert_eq!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp,
                    "{path:?}: {error}"
                );
                let help = error.to_string();
                assert!(help.contains("Usage:"), "{path:?}");
                assert!(help.contains("--json"), "{path:?}");
                assert!(!help.contains('\u{1b}'), "{path:?}");
            }
        }
    }

    #[test]
    fn agent_and_search_options_accept_only_current_names() {
        let parser = style_help(Arguments::command().name("graphit"));
        for (flag, accepted) in [("--agent", true), ("--binding", false)] {
            assert_eq!(
                parser
                    .clone()
                    .try_get_matches_from(["graphit", "coordinator", "install", flag, "codex"])
                    .is_ok(),
                accepted
            );
        }
        assert!(
            parser
                .clone()
                .try_get_matches_from(["graphit", "ast", "search", "test", "--limit", "5"])
                .is_ok()
        );
        assert!(
            parser
                .clone()
                .try_get_matches_from(["graphit", "memory", "list"])
                .is_err()
        );
        for (flag, accepted) in [("--project-id", true), ("--project", false)] {
            assert_eq!(
                parser
                    .clone()
                    .try_get_matches_from([
                        "graphit",
                        "now",
                        flag,
                        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
                        "--provider",
                        "native"
                    ])
                    .is_ok(),
                accepted
            );
        }
    }
}

pub(crate) fn run(
    arguments: impl IntoIterator<Item = OsString>,
    metadata: &Metadata<'_>,
) -> ExitCode {
    let raw_arguments: Vec<_> = arguments.into_iter().collect();
    let mut parser = style_help(
        Arguments::command()
            .name(metadata.brand().binary_name().to_owned())
            .about("Graphit Code: Manage project context, agents, knowledge and work.")
            .arg_required_else_help(true),
    );
    if raw_arguments
        .iter()
        .any(|argument| argument.to_str().is_none())
    {
        let error = parser.error(
            clap::error::ErrorKind::InvalidUtf8,
            "command arguments and paths must be valid Unicode",
        );
        return if error.print().is_ok() {
            ExitCode::from(2)
        } else {
            ExitCode::FAILURE
        };
    }
    let arguments = parser
        .try_get_matches_from_mut(
            std::iter::once(OsString::from(metadata.brand().binary_name()))
                .chain(raw_arguments.iter().cloned()),
        )
        .and_then(|matches| {
            let mut names = Vec::new();
            let mut current = &matches;
            while let Some((name, nested)) = current.subcommand() {
                names.push(name.to_owned());
                current = nested;
            }
            let arguments = Arguments::from_arg_matches(&matches)?;
            presentation::configure(arguments.json, names.join(" "));
            Ok(arguments)
        });
    let arguments = match arguments {
        Ok(arguments) => arguments,
        Err(error) => {
            let code = error.exit_code() as u8;
            return if error.print().is_ok() {
                ExitCode::from(code)
            } else {
                ExitCode::FAILURE
            };
        }
    };
    if arguments.version && arguments.command.is_some() {
        let error = parser.error(
            clap::error::ErrorKind::ArgumentConflict,
            "--version cannot be used with a command",
        );
        return if error.print().is_ok() {
            ExitCode::from(2)
        } else {
            ExitCode::FAILURE
        };
    }
    if arguments.version {
        return match version::render(metadata, io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = version::write_diagnostic(&error, io::stderr());
                ExitCode::FAILURE
            }
        };
    }
    let Some(mut command) = arguments.command else {
        return ExitCode::from(2);
    };
    if let (Some(version), Command::Projects(projects)) =
        (arguments.project_version.as_deref(), &mut command)
        && let Err(reason) = projects.command.apply_project_version(version)
    {
        let error = parser.error(clap::error::ErrorKind::ArgumentConflict, reason);
        return if error.print().is_ok() {
            ExitCode::from(2)
        } else {
            ExitCode::FAILURE
        };
    }
    if arguments.project_version.is_some() {
        let scope = match &command {
            Command::Init(_) => Some("init maintains the actual checkout"),
            Command::Remove(_) => Some("remove operates on the actual checkout"),
            Command::Uninstall => Some("uninstall operates on the user installation"),
            _ => None,
        };
        if let Some(scope) = scope {
            let error = parser.error(
                clap::error::ErrorKind::ArgumentConflict,
                format!("--project-version is unavailable because {scope}"),
            );
            return if error.print().is_ok() {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            };
        }
    }
    if arguments.project_version.is_some()
        && matches!(&command, Command::Package(args) if args.is_install())
    {
        let error = parser.error(
            clap::error::ErrorKind::ArgumentConflict,
            "--project-version cannot be used with package install",
        );
        return if error.print().is_ok() {
            ExitCode::from(2)
        } else {
            ExitCode::FAILURE
        };
    }
    if let Command::Daemon(arguments) = &command
        && if arguments.managed || arguments.detached || arguments.worker {
            arguments.command.is_some()
        } else {
            arguments.command.is_none()
        }
    {
        let error = parser.error(
            clap::error::ErrorKind::ArgumentConflict,
            "daemon requires one execution mode or a control subcommand",
        );
        return if error.print().is_ok() {
            ExitCode::from(2)
        } else {
            ExitCode::FAILURE
        };
    }
    // Parsed arguments own their data. The full command/help tree is no longer
    // needed while a long-running MCP, daemon or service command is dispatched.
    drop(parser);
    let result = dispatch(
        command,
        arguments.config,
        arguments.project_version,
        arguments.global_dir,
        arguments.non_interactive,
        metadata,
    );
    match result {
        Ok(code) => code,
        Err(error) => {
            diagnostic(metadata.brand().binary_name(), error.as_ref());
            if let Some(code) =
                graphit_app::remote_file_install::lifecycle::cli_exit_code(error.as_ref())
            {
                return ExitCode::from(code);
            }
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::Interrupted)
            {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

/// A tool's own `{error:{code,message}}` anywhere in the error chain.
fn tool_error<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a cli_catalog::ToolError> {
    let mut cause = Some(error);
    while let Some(error) = cause {
        let inner = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .map(|inner| inner as &(dyn std::error::Error + 'static));
        if let Some(tool) = inner
            .unwrap_or(error)
            .downcast_ref::<cli_catalog::ToolError>()
        {
            return Some(tool);
        }
        cause = error.source();
    }
    None
}

/// Errors go to stderr: `{error:{code,message}}` with `--json`, otherwise readable lines.
fn diagnostic(prefix: &str, error: &(dyn std::error::Error + 'static)) {
    use io::Write;
    let mut output = io::stderr().lock();
    let tool = tool_error(error);
    if presentation::format() == graphit_app::cli_output::Format::Json {
        let (code, message) = match tool {
            Some(tool) => (tool.code.clone(), tool.message.clone()),
            None => {
                let mut message = error.to_string();
                let mut cause = error.source();
                while let Some(error) = cause {
                    message.push_str(": ");
                    message.push_str(&error.to_string());
                    cause = error.source();
                }
                ("failed".to_owned(), message)
            }
        };
        let _ = writeln!(
            output,
            "{}",
            serde_json::json!({"error":{"code":code,"message":message}})
        );
        return;
    }
    if let Some(tool) = tool {
        let message = graphit_app::cli_output::diagnostic(&tool.message);
        let _ = writeln!(output, "error: {prefix}: {message}");
        return;
    }
    let _ = write!(
        output,
        "error: {prefix}: {}",
        graphit_app::cli_output::diagnostic(&error.to_string())
    );
    let mut cause = error.source();
    while let Some(error) = cause {
        let message = graphit_app::cli_output::diagnostic(&error.to_string());
        let _ = write!(output, "\n  Cause: {message}");
        cause = error.source();
    }
    let _ = writeln!(output);
}
fn cancellation() -> Result<Cancellation, ctrlc::Error> {
    let cancellation = Cancellation::default();
    let interrupted = cancellation.clone();
    ctrlc::set_handler(move || interrupted.cancel())?;
    Ok(cancellation)
}
fn parse_inline(argument: &str) -> io::Result<(ConfigKey, serde_json::Value)> {
    let (key, value) = argument.split_once('=').ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "--config requires KEY=VALUE")
    })?;
    let key = ConfigKey::new(key)?;
    let value = key.parse_value(value)?;
    Ok((key, value))
}
fn command_config(
    brand: &graphit_core::brand::Brand,
    arguments: Vec<(ConfigKey, serde_json::Value)>,
) -> io::Result<ConfigDocument> {
    ConfigDocument::new(
        brand,
        ConfigSource::Command,
        arguments.into_iter().collect::<BTreeMap<_, _>>(),
    )
}

fn command_project(
    command: &mut Command,
    cwd: &std::path::Path,
    installation: &InstallationPaths,
) -> io::Result<ProjectPaths> {
    let explicit_project = match &mut *command {
        Command::Roles(arguments) => arguments.command.source_project(),
        Command::Sync(arguments) => arguments.project_dir.as_deref(),
        Command::Skills(graphit_app::sync_entry::SkillsArguments {
            command: graphit_app::sync_entry::SkillsCommand::Sync(selection),
        }) => selection.source_project.as_deref(),
        Command::SessionHook(arguments) => arguments.project_dir.as_deref(),
        Command::Hub(arguments) => arguments.command.project_dir(),
        Command::Memory(MemoryArguments {
            command: MemoryCommand::Index(arguments),
        }) => arguments.project_dir.as_deref(),
        Command::Mcp(arguments) if !arguments.role => arguments.project_dir.as_deref(),
        Command::Knowledge(KnowledgeArguments {
            command: KnowledgeCommand::Export(arguments),
        }) => arguments.project_dir.as_deref(),
        Command::Ast(ast) => match &mut ast.command {
            AstCommand::Export(arguments) => arguments.project_dir.as_deref(),
            AstCommand::Graph(_) => None,
        },
        _ => None,
    };
    let directory = explicit_project.map_or_else(|| cwd.to_owned(), |path| cwd.join(path));
    let project = ProjectPaths::discover(directory, installation)?;
    if let Command::Ast(ast) = command
        && let AstCommand::Export(arguments) = &mut ast.command
        && arguments.project_dir.is_some()
    {
        arguments.project_dir = Some(project.root().to_owned());
    }
    Ok(project)
}

fn dispatch(
    command: Command,
    inline: Vec<(ConfigKey, serde_json::Value)>,
    selected_version: Option<String>,
    global_dir: Option<PathBuf>,
    non_interactive: bool,
    metadata: &Metadata<'_>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if matches!(&command, Command::Daemon(arguments)
        if !matches!(arguments.command, Some(DaemonCommand::Control(_))))
    {
        daemon_limits::raise_nofile_soft_limit()?;
    }
    enum Route {
        Standard(Box<Command>),
        Install(package::InstallArguments),
    }
    let command = match command {
        Command::Package(arguments) => match arguments.classify() {
            package::Operation::Install(arguments) => Route::Install(arguments),
            package::Operation::Physical(command) => {
                let config = ConfigSnapshot::new(
                    metadata.brand(),
                    [
                        HubResourcePolicy::distribution_defaults(metadata.brand())?,
                        command_config(metadata.brand(), inline)?,
                    ],
                )?;
                return Ok(package::run(
                    command,
                    &config,
                    &cancellation()?,
                    &mut presentation::stdout(),
                ));
            }
        },
        command => Route::Standard(Box::new(command)),
    };
    // Bootstrap inputs are observed once. Config readers do not discover environment or create data.
    let cwd = std::env::current_dir()?;
    let home = std::env::home_dir();
    let variables: Vec<_> = std::env::vars_os().collect();
    let variable = metadata.brand().environment_variable("GLOBAL_DIR")?;
    let global_dir = global_dir.or_else(|| {
        variables
            .iter()
            .find(|(key, _)| key == std::ffi::OsStr::new(&variable))
            .map(|(_, value)| PathBuf::from(value))
    });
    let installation = InstallationPaths::resolve(
        metadata.brand().clone(),
        &cwd,
        home.as_deref(),
        global_dir.as_deref(),
    )?;
    let command = match command {
        Route::Install(arguments) => {
            return install_dispatch(arguments, &installation, &cwd, variables, inline);
        }
        Route::Standard(command) => *command,
    };
    if let Command::Mcp(McpArguments {
        command: Some(command),
        ..
    }) = command
    {
        return mcp_server_dispatch(command, &installation, &cwd, &variables, inline);
    }
    let command = match command {
        Command::Config(arguments) => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "config operates on the current checkout, not a retained project version",
                )
                .into());
            }
            let cancellation = cancellation()?;
            let restart = graphit_app::config_entry::run(
                arguments,
                &installation,
                &cwd,
                &variables,
                inline.clone(),
                environment_keys()?,
                &cancellation,
                &mut presentation::stdout(),
            )?;
            // The setting is saved either way; a daemon that cannot be reached or restarted
            // picks it up at its next start.
            if restart
                && let Err(error) =
                    restart_running_daemon(&installation, &variables, inline, &cancellation)
            {
                writeln!(
                    io::stderr().lock(),
                    "warning: the setting is saved, but a running daemon could not be restarted \
                     ({error}); run `graphit daemon restart`."
                )?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(target_os = "linux")]
        Command::Tray => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "tray does not select a project version",
                )
                .into());
            }
            return tray_dispatch(&installation, &variables, inline);
        }
        Command::Ui(arguments) => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "ui does not select a project version",
                )
                .into());
            }
            return ui_dispatch(arguments, &installation, &variables, inline);
        }
        Command::SelfUpdate => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "self-update does not select a project version",
                )
                .into());
            }
            return self_update_dispatch(&installation, &variables, inline, metadata.version());
        }
        Command::Init(arguments) => {
            return init_dispatch(arguments, &installation, variables, inline, non_interactive);
        }
        Command::Remove(arguments) => {
            return lifecycle_dispatch(Some(arguments), &installation, &variables, inline);
        }
        Command::Uninstall => {
            return lifecycle_dispatch(None, &installation, &variables, inline);
        }
        Command::Models(arguments) => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "model installation does not select a project version",
                )
                .into());
            }
            if matches!(
                arguments.operation.command,
                None | Some(graphit_app::models::ModelCommand::Status)
            ) {
                return models_status_dispatch(&installation, &variables, inline);
            }
            let deadline = Instant::now()
                .checked_add(std::time::Duration::from_secs(arguments.timeout.get()))
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
            let original = std::sync::Arc::new(graphit_core::file_io::SnapshotContext::new(
                deadline,
                cancellation()?,
            ));
            return Ok(graphit_app::models::run_with_output(
                arguments.operation,
                &installation,
                original,
                &mut presentation::stdout(),
            ));
        }
        command => command,
    };
    if matches!(&command, Command::Daemon(arguments) if arguments.managed || arguments.detached || arguments.worker)
    {
        if selected_version.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "managed daemon selects versions from the maintained inventory",
            )
            .into());
        }
        let detached = matches!(&command, Command::Daemon(arguments) if arguments.detached);
        let mut inline = inline;
        if matches!(&command, Command::Daemon(arguments) if arguments.worker) {
            inline.push((ConfigKey::new("daemon.mode")?, serde_json::json!("worker")));
        }
        return managed_daemon_dispatch(&installation, variables, inline, detached);
    }
    let mut command = match command {
        Command::Daemon(DaemonArguments {
            command: Some(DaemonCommand::Control(command)),
            ..
        }) => {
            if selected_version.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "daemon control does not select a project version",
                )
                .into());
            }
            return daemon_service_dispatch(command, &installation, variables, inline);
        }
        Command::Provider(arguments) => {
            return auth_dispatch(
                auth_cli::Command::Provider(arguments),
                &installation,
                variables,
                inline,
                non_interactive,
            );
        }
        // Inventory and labels go through the daemon's MCP calls below.
        Command::Projects(arguments)
            if !matches!(
                arguments.command,
                graphit_app::foreground_project_control::client::Command::List(_)
                    | graphit_app::foreground_project_control::client::Command::LabelSet { .. }
                    | graphit_app::foreground_project_control::client::Command::LabelUnset { .. }
            ) =>
        {
            let keys = environment_keys()?;
            let config = ConfigSnapshot::new(
                metadata.brand(),
                [
                    HubResourcePolicy::distribution_defaults(metadata.brand())?,
                    ConfigStore::global(&installation)?.load()?,
                    ConfigSnapshot::capture_environment(
                        metadata.brand(),
                        &keys,
                        variables.iter().cloned(),
                    )?,
                    command_config(metadata.brand(), inline)?,
                ],
            )?;
            let policy = HubResourcePolicy::resolve(&config)?;
            let cancel = cancellation()?;
            let original = policy.request_context(Instant::now(), &cancel)?;
            if let graphit_app::foreground_project_control::client::Command::Forget {
                project,
                yes,
            } = &arguments.command
            {
                let outcome = graphit_app::project_forget::forget(
                    &installation,
                    policy.content().max_input_bytes,
                    &original,
                    project,
                    *yes,
                )?;
                let mut output = presentation::stdout();
                serde_json::to_writer(&mut output, &outcome)?;
                writeln!(output)?;
                output.flush()?;
                return Ok(ExitCode::SUCCESS);
            }
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let prepared =
                graphit_app::foreground_project_control::client::prepare(arguments, &installation)?;
            if matches!(
                &prepared,
                graphit_app::foreground_project_control::ProjectCommand::MaintainCheckout { .. }
            ) {
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    None,
                ))?;
            }
            let mut output = presentation::stdout();
            return runtime
                .block_on(graphit_app::foreground_project_control::client::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut output,
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>);
        }
        Command::Now(arguments) => {
            use std::io::IsTerminal as _;
            let execute = || -> Result<ExitCode, Box<dyn std::error::Error>> {
                let keys = environment_keys()?;
                let config = ConfigSnapshot::new(
                    installation.brand(),
                    [
                        HubResourcePolicy::distribution_defaults(installation.brand())?,
                        ConfigStore::global(&installation)?.load()?,
                        ConfigSnapshot::capture_environment(
                            installation.brand(),
                            &keys,
                            variables.iter().cloned(),
                        )?,
                        command_config(installation.brand(), inline)?,
                    ],
                )?;
                let policy = HubResourcePolicy::resolve(&config)?;
                let cancellation = cancellation()?;
                let original =
                    graphit_hub::policy::RequestContext::service(policy.content(), &cancellation)?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?;
                let startup = policy.request_context(Instant::now(), &cancellation)?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &startup,
                    None,
                ))?;
                let output = io::stdout();
                let terminal = output.is_terminal();
                let result = if terminal
                    && presentation::format() == graphit_app::cli_output::Format::Text
                {
                    runtime.block_on(graphit_app::now_entry::run_terminal(
                        &installation,
                        &client,
                        arguments,
                        policy.content(),
                        &original,
                        &mut output.lock(),
                    ))
                } else {
                    runtime.block_on(graphit_app::now_entry::run_pipe_with_format(
                        &installation,
                        &client,
                        arguments,
                        policy.content(),
                        &original,
                        &output,
                        presentation::format(),
                    ))
                };
                if cancellation.is_cancelled() {
                    return Ok(ExitCode::from(130));
                }
                match result {
                    Ok(()) => Ok(ExitCode::SUCCESS),
                    Err(error) if error.broken_pipe() => Ok(ExitCode::SUCCESS),
                    Err(error) => {
                        eprintln!("error: {error}");
                        Ok(ExitCode::FAILURE)
                    }
                }
            };
            return match execute() {
                Ok(code) => Ok(code),
                Err(_) => {
                    eprintln!("error: Now configuration or installation unavailable");
                    Ok(ExitCode::FAILURE)
                }
            };
        }
        Command::Account(arguments) => {
            return auth_dispatch(
                auth_cli::Command::Account(arguments),
                &installation,
                variables,
                inline,
                non_interactive,
            );
        }
        Command::Login(arguments) => {
            return auth_dispatch(
                auth_cli::Command::Login(arguments),
                &installation,
                variables,
                inline,
                non_interactive,
            );
        }
        Command::Logout(arguments) => {
            return auth_dispatch(
                auth_cli::Command::Logout(arguments),
                &installation,
                variables,
                inline,
                non_interactive,
            );
        }
        Command::Refresh(arguments) => {
            return auth_dispatch(
                auth_cli::Command::Refresh(arguments),
                &installation,
                variables,
                inline,
                non_interactive,
            );
        }
        command => command,
    };
    if let Some((call, export)) = catalog_call(&mut command, &installation)? {
        return catalog_dispatch(
            call,
            export,
            &installation,
            &cwd,
            &variables,
            inline,
            selected_version,
            metadata,
        );
    }
    if let Command::Mcp(arguments) = &mut command
        && (arguments.role
            || variables
                .iter()
                .any(|(key, _)| key.as_encoded_bytes().starts_with(b"GRAPHIT_ROLE_")))
    {
        if arguments.live_user || arguments.project_dir.is_some() || selected_version.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "managed-role MCP cannot override its captured transport or project",
            )
            .into());
        }
        if !["GRAPHIT_ROLE_BEARER", "GRAPHIT_ROLE_REFERENCE"]
            .into_iter()
            .all(|name| {
                variables
                    .iter()
                    .any(|(key, value)| key == std::ffi::OsStr::new(name) && !value.is_empty())
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "managed-role MCP requires its private credential pair",
            )
            .into());
        }
        arguments.role = true;
    }
    let root_mcp =
        matches!(&command, Command::Mcp(arguments) if !arguments.role && !arguments.live_user);
    let installation_selection = match &mut command {
        Command::Hub(arguments) => arguments.command.global(),
        Command::Mcp(arguments) if arguments.live_user => true,
        Command::Ast(ast) => match &mut ast.command {
            AstCommand::Export(arguments) => arguments.context.is_some(),
            AstCommand::Graph(_) => false,
        },
        Command::Knowledge(KnowledgeArguments {
            command: KnowledgeCommand::Export(arguments),
        }) => arguments.artifact_id.is_some(),
        Command::Memory(MemoryArguments {
            command: MemoryCommand::Index(arguments),
        }) => arguments.scope == graphit_app::memory_index_entry::Scope::User,
        _ => false,
    };
    let default_root_mcp = matches!(
        &command,
        Command::Mcp(arguments) if root_mcp && arguments.project_dir.is_none()
    );
    let global_hook =
        matches!(&command, Command::SessionHook(arguments) if arguments.project_dir.is_none());
    let project = if installation_selection
        || global_hook
        || (default_root_mcp && cwd == installation.root())
    {
        None
    } else {
        match command_project(&mut command, &cwd, &installation) {
            Ok(project)
                if default_root_mcp
                    && graphit_core::project_identity::ProjectIdentityStore::at(&project)
                        .load()?
                        .is_none() =>
            {
                None
            }
            Ok(project) => Some(project),
            Err(error) if default_root_mcp && error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        }
    };
    let Some(project) = project else {
        let version_variable = metadata.brand().environment_variable("PROJECT_VERSION")?;
        if (selected_version.is_some() && !global_hook)
            || (root_mcp
                && variables
                    .iter()
                    .any(|(key, _)| key == std::ffi::OsStr::new(&version_variable)))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "project version requires a project",
            )
            .into());
        }
        let keys = environment_keys()?;
        let config = ConfigSnapshot::new(
            metadata.brand(),
            [
                HubResourcePolicy::distribution_defaults(metadata.brand())?,
                ConfigStore::global(&installation)?.load()?,
                ConfigSnapshot::capture_environment(
                    metadata.brand(),
                    &keys,
                    variables.iter().cloned(),
                )?,
                command_config(metadata.brand(), inline)?,
            ],
        )?;
        let policy = HubResourcePolicy::resolve(&config)?;
        let cancel = cancellation()?;
        let original = policy.request_context(Instant::now(), &cancel)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        match command {
            Command::SessionHook(arguments) => {
                return runtime.block_on(run_session_hook(
                    &installation,
                    &variables,
                    &policy,
                    &original,
                    arguments,
                    selected_version.as_deref(),
                    &cwd,
                ));
            }
            Command::Hub(arguments) => {
                if selected_version.is_some()
                    && !matches!(
                        &arguments.command,
                        graphit_app::hub_publish::Command::InstallNative(_)
                    )
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "global FILE commands do not accept a project version",
                    )
                    .into());
                }
                let prepared = arguments.command.prepare(None, &policy, &original)?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    None,
                ))?;
                runtime.block_on(graphit_app::hub_publish::call(
                    &installation,
                    prepared,
                    &original,
                    &mut presentation::stdout(),
                ))?;
            }
            Command::Mcp(arguments) if arguments.live_user => {
                runtime.block_on(graphit_app::mcp_source::serve_live_user_stdio(
                    policy.content(),
                    std::time::Duration::from_millis(
                        policy.limit(ResourceSetting::RequestDeadlineMs).value,
                    ),
                    &cancel,
                ))?;
            }
            Command::Mcp(_) => {
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    None,
                ))?;
                runtime.block_on(async {
                    source_entry::stdio(
                        &installation,
                        &client,
                        (
                            policy.content(),
                            std::time::Duration::from_millis(
                                policy.limit(ResourceSetting::RequestDeadlineMs).value,
                            ),
                        ),
                        None,
                        &original,
                        &cancel,
                        tokio::io::stdin(),
                        graphit_app::mcp_source::stdio_stdout(),
                    )
                    .await
                })?;
            }
            Command::Ast(ast) => {
                let mut output = presentation::stdout();
                match ast.command {
                    AstCommand::Graph(_) => unreachable!("catalogue command"),
                    AstCommand::Export(arguments) => {
                        let prepared =
                            graphit_app::ast_export_entry::prepare(&arguments, None, &original)?;
                        runtime.block_on(ensure_source(
                            &installation,
                            &variables,
                            policy.content(),
                            &original,
                            None,
                        ))?;
                        runtime.block_on(graphit_app::ast_export_entry::call(
                            &installation,
                            prepared,
                            &original,
                            &mut output,
                        ))?
                    }
                }
                output.flush()?;
            }
            Command::Memory(MemoryArguments {
                command: MemoryCommand::Index(arguments),
            }) => {
                let mut output = presentation::stdout();
                let prepared = graphit_app::memory_index_entry::prepare(
                    &arguments,
                    selected_version.as_deref(),
                    &original,
                )?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    None,
                ))?;
                runtime.block_on(graphit_app::memory_index_entry::call(
                    &installation,
                    prepared,
                    &original,
                    &mut output,
                ))?;
            }
            Command::Knowledge(KnowledgeArguments {
                command: KnowledgeCommand::Export(arguments),
            }) => {
                let mut output = presentation::stdout();
                let prepared =
                    graphit_app::knowledge_export_entry::prepare(&arguments, None, &original)?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    None,
                ))?;
                runtime.block_on(graphit_app::knowledge_export_entry::call(
                    &installation,
                    prepared,
                    &original,
                    &mut output,
                ))?;
            }
            _ => return Err(io::Error::from(io::ErrorKind::InvalidInput).into()),
        }
        return Ok(ExitCode::SUCCESS);
    };
    let keys = environment_keys()?;
    let config = ConfigSnapshot::new(
        metadata.brand(),
        [
            HubResourcePolicy::distribution_defaults(metadata.brand())?,
            ConfigStore::global(&installation)?.load()?,
            ConfigStore::project(&project)?.load()?,
            ConfigSnapshot::capture_environment(
                metadata.brand(),
                &keys,
                variables.iter().cloned(),
            )?,
            command_config(metadata.brand(), inline)?,
        ],
    )?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let version_variable = metadata.brand().environment_variable("PROJECT_VERSION")?;
    let environment_version = variables
        .iter()
        .find(|(key, _)| key == std::ffi::OsStr::new(&version_variable))
        .map(|(_, value)| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
        })
        .transpose()?;
    let current_version = selected_version.clone().or(environment_version);

    if current_version
        .as_ref()
        .is_some_and(|version| version.is_empty() || version.contains('\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "project version must be nonempty",
        )
        .into());
    }
    let runtime = match &command {
        Command::Daemon(_) => daemon_runtime()?,
        _ => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?,
    };

    match command {
        Command::Sync(arguments) => {
            for (agent, result) in
                graphit_app::global_install::refresh(&installation, original.snapshot())?
            {
                match result {
                    Err(error) => eprintln!("graphit: global {agent} integration: {error}"),
                    Ok(outcome) if !outcome.conflicts.is_empty() => eprintln!(
                        "graphit: global {agent} integration: edited files left alone: {:?}",
                        outcome.conflicts
                    ),
                    Ok(_) => (),
                }
            }
            let prepared = graphit_app::sync_entry::prepare(
                arguments,
                &config,
                &project,
                current_version.clone(),
                &original,
            )?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            runtime
                .block_on(graphit_app::sync_entry::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut presentation::stdout(),
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
        }
        Command::Skills(graphit_app::sync_entry::SkillsArguments {
            command: graphit_app::sync_entry::SkillsCommand::Sync(selection),
        }) => {
            let prepared = graphit_app::managed_roles::client::prepare_skills(
                selection,
                &project,
                current_version.clone(),
                &policy,
                &original,
            )?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            runtime
                .block_on(graphit_app::managed_roles::client::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut presentation::stdout(),
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
        }
        Command::SessionHook(arguments) => runtime.block_on(run_session_hook(
            &installation,
            &variables,
            &policy,
            &original,
            arguments,
            current_version.as_deref(),
            project.root(),
        )),
        Command::Hub(arguments) => {
            let version = current_version.as_deref();
            let prepared =
                arguments
                    .command
                    .prepare(Some((project.root(), version)), &policy, &original)?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            runtime.block_on(graphit_app::hub_publish::call(
                &installation,
                prepared,
                &original,
                &mut presentation::stdout(),
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Knowledge(arguments) => match arguments.command {
            KnowledgeCommand::Records(_) => unreachable!("catalogue command"),
            KnowledgeCommand::Export(mut arguments) => {
                arguments.project_dir = Some(project.root().to_owned());
                let mut output = presentation::stdout();
                let prepared = graphit_app::knowledge_export_entry::prepare(
                    &arguments,
                    current_version.as_deref(),
                    &original,
                )?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    arguments.project_dir.as_deref(),
                ))?;
                runtime.block_on(graphit_app::knowledge_export_entry::call(
                    &installation,
                    prepared,
                    &original,
                    &mut output,
                ))?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Memory(MemoryArguments {
            command: MemoryCommand::Index(mut arguments),
        }) => {
            arguments.project_dir = Some(project.root().to_owned());
            let version = current_version.as_deref();
            let mut output = presentation::stdout();
            let prepared =
                graphit_app::memory_index_entry::prepare(&arguments, version, &original)?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            runtime.block_on(graphit_app::memory_index_entry::call(
                &installation,
                prepared,
                &original,
                &mut output,
            ))?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Roles(arguments) => {
            let prepared = graphit_app::managed_roles::client::prepare(
                arguments,
                &project,
                current_version.clone(),
                &policy,
                &original,
            )?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            let mut output = presentation::stdout();
            runtime
                .block_on(graphit_app::managed_roles::client::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut output,
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
        }
        Command::Hooks(arguments) => {
            let prepared = graphit_app::project_hook_install::client::prepare(
                arguments,
                &project,
                current_version.clone(),
                &policy,
                &original,
            )?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            let mut output = presentation::stdout();
            runtime
                .block_on(graphit_app::project_hook_install::client::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut output,
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
        }
        Command::Coordinator(arguments) => {
            let prepared = graphit_app::project_coordinator_install::client::prepare(
                arguments,
                &project,
                current_version.clone(),
                &policy,
                &original,
            )?;
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                Some(project.root()),
            ))?;
            let mut output = presentation::stdout();
            runtime
                .block_on(graphit_app::project_coordinator_install::client::run(
                    prepared,
                    &installation,
                    &policy,
                    &original,
                    &mut output,
                ))
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error>)
        }
        Command::Hook(graphit_app::hook_run::Arguments {
            command: graphit_app::hook_run::Command::Run { name, arguments },
        }) => Ok(runtime.block_on(graphit_app::hook_run::run(
            graphit_app::hook_run::Context {
                project: &project,
                config: &config,
                policy: &policy,
                environment: &variables,
                cancellation: &cancellation,
            },
            &name,
            &arguments,
        ))),
        Command::Git(arguments) => {
            use std::io::Seek;
            let configured = graphit_app::git_hook_commands::configured(&config)?;
            let hook = match &arguments.command {
                graphit_app::git_records::Command::Hook { event, arguments } => Some((
                    event.parse::<graphit_core::git_hooks::Event>()?,
                    arguments.clone(),
                )),
                _ => None,
            };
            let commands = hook
                .as_ref()
                .and_then(|(event, _)| configured.get(event))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let records = graphit_app::git_records::requires_source(&arguments, &config)?;
            let mut input = match &hook {
                Some((event, _)) if records || !commands.is_empty() => {
                    runtime.block_on(graphit_app::git_hook_commands::capture_input(
                        *event,
                        &cwd,
                        &variables,
                        &policy,
                        &cancellation,
                    ))?
                }
                _ => None,
            };
            let records = if records && hook.is_some() {
                let mut empty = io::empty();
                let reader: &mut dyn io::Read = match input.as_mut() {
                    Some(file) => {
                        file.rewind()?;
                        file
                    }
                    None => &mut empty,
                };
                graphit_app::git_records::notification_changes_records(
                    &arguments,
                    reader,
                    policy.content().max_input_bytes,
                )?
            } else {
                records
            };
            if records || hook.is_none() {
                // A local quality command may run longer than an RPC. Native
                // notifications get a fresh finite authenticated request.
                let request = policy.request_context(Instant::now(), &cancellation)?;
                let hook_event = match &arguments.command {
                    graphit_app::git_records::Command::Hook { event, .. } => Some(event.clone()),
                    _ => None,
                };
                let result = (|| -> Result<ExitCode, Box<dyn std::error::Error>> {
                    if records {
                        runtime.block_on(ensure_source(
                            &installation,
                            &variables,
                            policy.content(),
                            &request,
                            None,
                        ))?;
                    }
                    let mut empty = io::empty();
                    let reader: &mut dyn io::Read = match input.as_mut() {
                        Some(file) => {
                            file.rewind()?;
                            file
                        }
                        None => &mut empty,
                    };
                    let mut stdout = presentation::stdout();
                    let mut stderr = io::stderr();
                    let output: &mut dyn io::Write = if hook.is_some() {
                        &mut stderr
                    } else {
                        &mut stdout
                    };
                    Ok(runtime.block_on(graphit_app::git_records::run(
                        arguments,
                        &project,
                        &installation,
                        &policy,
                        &request,
                        &config,
                        reader,
                        output,
                    ))?)
                })();
                match (result, &hook_event) {
                    (Ok(status), _) if status != ExitCode::SUCCESS => return Ok(status),
                    (Ok(_), _) => {}
                    // A record hook reports in one line and lets Git and the configured
                    // commands go on: Git cannot undo what the hook reports on.
                    (Err(error), Some(event)) => eprintln!(
                        "{}",
                        graphit_app::git_records::hook_failure(
                            installation.brand().binary_name(),
                            event,
                            &error
                        )
                    ),
                    (Err(error), None) => return Err(error),
                }
            }
            match hook {
                Some((event, arguments)) => runtime
                    .block_on(graphit_app::git_hook_commands::execute(
                        commands,
                        event,
                        &arguments,
                        &cwd,
                        &variables,
                        input.as_mut(),
                        &policy,
                        &cancellation,
                    ))
                    .map_err(|error| Box::new(error) as Box<dyn std::error::Error>),
                None => Ok(ExitCode::SUCCESS),
            }
        }
        Command::Ast(ast) => match ast.command {
            AstCommand::Graph(_) => unreachable!("catalogue command"),
            AstCommand::Export(mut arguments) => {
                if arguments.project_dir.is_none() {
                    arguments.project_dir = Some(project.root().to_owned());
                }
                let version = if arguments.project_dir.as_deref() == Some(project.root()) {
                    current_version.as_deref()
                } else {
                    selected_version.as_deref()
                };
                let mut output = presentation::stdout();
                let prepared =
                    graphit_app::ast_export_entry::prepare(&arguments, version, &original)?;
                runtime.block_on(ensure_source(
                    &installation,
                    &variables,
                    policy.content(),
                    &original,
                    arguments.project_dir.as_deref(),
                ))?;
                runtime.block_on(graphit_app::ast_export_entry::call(
                    &installation,
                    prepared,
                    &original,
                    &mut output,
                ))?;
                output.flush()?;
                Ok(ExitCode::SUCCESS)
            }
        },
        Command::Mcp(arguments) if arguments.role => {
            let captured_paths = installation.clone();
            let max_discovery_bytes = policy.content().max_input_bytes;
            let snapshot = original.snapshot().clone();
            let discovery = runtime
                .block_on(async move {
                    tokio::task::spawn_blocking(move || {
                        graphit_daemon::source_discovery::read_discovery(
                            &captured_paths,
                            max_discovery_bytes,
                            &snapshot,
                        )
                    })
                    .await
                })?
                .map_err(io::Error::other)?
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "Role MCP requires the active daemon",
                    )
                })?;
            runtime.block_on(async {
                let proxy = graphit_app::role_proxy::RoleProxy::from_environment(
                    discovery.address(),
                    reqwest::Client::new(),
                    policy.content(),
                    policy.projection(),
                    std::time::Duration::from_millis(
                        policy.limit(ResourceSetting::RequestDeadlineMs).value,
                    ),
                    &original,
                )
                .await?;
                let serve =
                    proxy.serve_stream(tokio::io::stdin(), graphit_app::mcp_source::stdio_stdout());
                tokio::pin!(serve);
                tokio::select! {
                    result = &mut serve => result,
                    () = cancellation.cancelled() => { proxy.shutdown().await?; serve.await }
                }
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Mcp(_) => {
            runtime.block_on(ensure_source(
                &installation,
                &variables,
                policy.content(),
                &original,
                None,
            ))?;
            let current = Some((project.root(), current_version.as_deref()));
            runtime.block_on(async {
                source_entry::stdio(
                    &installation,
                    &reqwest::Client::new(),
                    (
                        policy.content(),
                        std::time::Duration::from_millis(
                            policy.limit(ResourceSetting::RequestDeadlineMs).value,
                        ),
                    ),
                    current,
                    &original,
                    &cancellation,
                    tokio::io::stdin(),
                    graphit_app::mcp_source::stdio_stdout(),
                )
                .await
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Daemon(_) => {
            let inventory = GlobalProjectInventory::at(
                &installation,
                usize::try_from(policy.limit(ResourceSetting::ContentInputBytes).value)?,
            )?
            .load(original.snapshot())?;
            let resolved_current = if let Some(version) = current_version.as_deref() {
                version.to_owned()
            } else {
                let checkout = graphit_core::git_checkout::GitCheckout::inspect(
                    project.root(),
                    original
                        .snapshot()
                        .required_deadline()?
                        .saturating_duration_since(std::time::Instant::now()),
                    &cancellation,
                )?;
                original.snapshot().check()?;
                graphit_core::version_context::VersionContext::select(
                    &project,
                    checkout.as_checkout(),
                    "",
                    None,
                    "",
                )?
                .version()
                .to_owned()
            };
            let selections = daemon_selections(
                &installation,
                Some((&project, &resolved_current)),
                &inventory,
            )?;
            run_foreground_daemon(
                &installation,
                &config,
                selections,
                variables,
                &original,
                true,
                &runtime,
            )
            .map(|exit| {
                if cancellation.is_cancelled() {
                    ExitCode::from(130)
                } else {
                    exit
                }
            })
        }
        _ => unreachable!("package/models dispatched before async commands"),
    }
}

fn environment_keys() -> io::Result<Vec<ConfigKey>> {
    RESOURCE_LIMITS
        .iter()
        .map(|spec| ConfigKey::new(spec.key))
        .chain(graphit_core::module_settings::Module::ALL.map(|module| Ok(module.key())))
        .chain(
            [
                "agent",
                "ai.cli",
                "mcp.host",
                "mcp.port",
                "ui.host",
                "ui.port",
                graphit_data::LocalGraphPolicy::CONFIG_KEY,
                "task.browser",
                "ast.scip.enabled",
                "ast.scip.image_repository",
                graphit_app::local_model_downloads::AUTO_DOWNLOAD,
                "ast.scip.parsers",
                "ast.scip.version",
                graphit_app::git_hook_commands::CONFIG_KEY,
            ]
            .map(ConfigKey::new),
        )
        .chain(
            graphit_app::indexing_worker::CONFIG_KEYS
                .iter()
                .map(|key| ConfigKey::new(key)),
        )
        .chain(graphit_app::scip_command_keys())
        .collect()
}

fn install_dispatch(
    arguments: package::InstallArguments,
    installation: &InstallationPaths,
    cwd: &std::path::Path,
    variables: Vec<(OsString, OsString)>,
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use graphit_app::{
        native_install::{FailureCategory, InstallRequest},
        native_install_client, native_install_entry,
        native_install_http::NativeInstallPolicy,
    };
    let keys = RESOURCE_LIMITS
        .iter()
        .map(|spec| ConfigKey::new(spec.key))
        .chain(std::iter::once(ConfigKey::new(
            graphit_data::LocalGraphPolicy::CONFIG_KEY,
        )))
        .collect::<io::Result<Vec<_>>>()?;
    let config = ConfigSnapshot::new(
        installation.brand(),
        [
            HubResourcePolicy::distribution_defaults(installation.brand())?,
            ConfigStore::global(installation)?.load()?,
            ConfigSnapshot::capture_environment(installation.brand(), &keys, variables)?,
            command_config(installation.brand(), inline)?,
        ],
    )?;
    let hub = HubResourcePolicy::resolve(&config)?;
    let invalid = (|| -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        graphit_hub::ArtifactId::new(&arguments.id, hub.projection())?;
        graphit_hub::ConcreteVersion::new(&arguments.version, hub.projection())?;
        let absolute = if arguments.input.is_absolute() {
            arguments.input.clone()
        } else {
            cwd.join(&arguments.input)
        };
        let mut normal = PathBuf::new();
        for component in absolute.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    if !normal.pop() {
                        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
                    }
                }
                component => normal.push(component.as_os_str()),
            }
        }
        if !normal.is_absolute() || normal.file_name().is_none() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        graphit_core::native_path::NativePath::new(normal.clone())?;
        Ok(normal)
    })();
    let input = match invalid {
        Ok(input) => input,
        Err(error) => {
            diagnostic("package install arguments", error.as_ref());
            return Ok(ExitCode::from(2));
        }
    };
    let request = InstallRequest {
        input,
        producer: arguments.producer,
        id: arguments.id,
        version: arguments.version,
        kind: arguments.kind,
    };
    let cancel = cancellation()?;
    let original = hub.request_context(Instant::now(), &cancel)?;
    let policy = NativeInstallPolicy::capture(&config, original.snapshot())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let active = match runtime.block_on(native_install_client::execute_if_active(
        installation,
        &request,
        &policy.hub,
        &original,
    )) {
        Ok(active) => active,
        Err(error) => {
            diagnostic("package install client", &error);
            return Ok(if cancel.is_cancelled() {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            });
        }
    };
    let outcome = match active {
        Some(outcome) => outcome,
        None => match runtime.block_on(native_install_entry::execute(
            installation,
            &request,
            &policy,
            &original,
        )) {
            Ok(execution) => {
                if let Some(cause) = &execution.cause {
                    diagnostic("package install", cause);
                }
                execution.outcome
            }
            Err(failure) => {
                diagnostic("package install offline", &failure);
                return Ok(if cancel.is_cancelled() {
                    ExitCode::from(130)
                } else {
                    ExitCode::FAILURE
                });
            }
        },
    };
    if let Err(error) = native_install_entry::write_outcome(
        &outcome,
        hub.content().max_output_bytes,
        &original,
        &mut presentation::stdout(),
    ) {
        diagnostic("package install delivery", &error);
        return Ok(if cancel.is_cancelled() {
            ExitCode::from(130)
        } else {
            ExitCode::FAILURE
        });
    }
    Ok(if outcome.succeeded() {
        ExitCode::SUCCESS
    } else if outcome
        .failure
        .as_ref()
        .is_some_and(|e| e.category == FailureCategory::Cancelled)
    {
        ExitCode::from(130)
    } else {
        ExitCode::FAILURE
    })
}

fn auth_dispatch(
    command: auth_cli::Command,
    installation: &InstallationPaths,
    variables: Vec<(OsString, OsString)>,
    inline: Vec<(ConfigKey, serde_json::Value)>,
    non_interactive: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let keys = RESOURCE_LIMITS
        .iter()
        .map(|spec| ConfigKey::new(spec.key))
        .collect::<io::Result<Vec<_>>>()?;
    let (variables_for_notice, inline_for_notice) = (variables.clone(), inline.clone());
    let config = ConfigSnapshot::new(
        installation.brand(),
        [
            HubResourcePolicy::distribution_defaults(installation.brand())?,
            ConfigStore::global(installation)?.load()?,
            ConfigSnapshot::capture_environment(installation.brand(), &keys, variables)?,
            command_config(installation.brand(), inline)?,
        ],
    )?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    // Configuring, removing or signing in to a provider can make the local provider active.
    let activates = match &command {
        auth_cli::Command::Provider(arguments) => {
            !matches!(arguments.command, auth_cli::ProviderCommand::Show)
        }
        auth_cli::Command::Login(_) => true,
        _ => false,
    };
    let status = auth_execute(
        command,
        installation,
        &policy,
        &original,
        non_interactive,
        &mut presentation::stdout(),
    )?;
    if activates && status == ExitCode::SUCCESS {
        let config = daemon_global_config(installation, &variables_for_notice, inline_for_notice)?;
        let pending = graphit_app::local_model_downloads::pending(installation, &config);
        if let Some(notice) = graphit_app::local_model_downloads::notice(&pending) {
            writeln!(io::stderr().lock(), "{notice}")?;
        }
    }
    Ok(status)
}

/// Run one auth command against the daemon that owns the installation, or locally when none
/// runs; its JSON result goes to `output`.
fn auth_execute(
    command: auth_cli::Command,
    installation: &InstallationPaths,
    policy: &HubResourcePolicy,
    original: &graphit_hub::policy::RequestContext<'_>,
    non_interactive: bool,
    output: &mut dyn io::Write,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut announce = |url: &str| {
        writeln!(io::stderr().lock(), "Authorize native Broker login: {url}")?;
        if !non_interactive {
            open::that_detached(url)?;
        }
        Ok(())
    };
    let active = runtime.block_on(auth_active::run_if_active(
        &command,
        installation,
        &client,
        policy.content().max_input_bytes,
        policy.content().max_output_bytes,
        original,
        &mut *output,
        &mut io::stderr().lock(),
        &mut announce,
    ))?;
    if let Some(code) = active {
        return Ok(code);
    }
    match auth_entry::run(
        command,
        installation,
        policy,
        original,
        output,
        &mut io::stderr().lock(),
        &mut announce,
    ) {
        Ok(code) => Ok(code),
        Err(error) => {
            let interrupted = error.kind() == io::ErrorKind::Interrupted;
            diagnostic("authentication", &error);
            Ok(if interrupted {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            })
        }
    }
}

/// `graphit mcp run|add`: local, without the daemon.
fn mcp_server_dispatch(
    command: McpCommand,
    installation: &InstallationPaths,
    cwd: &std::path::Path,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match command {
        McpCommand::Run { name } => Ok(graphit_app::mcp_server::run(&name, cwd, installation)?),
        McpCommand::Add { name } => {
            let project = ProjectPaths::discover(cwd, installation)?;
            let config = daemon_global_config(installation, variables, inline)?;
            let agent = graphit_app::daemon_launcher::configured_agent(
                &onboarding_project_config(&config, &project)?,
            )?;
            let report = graphit_app::mcp_server::add(&name, &project, installation, agent)?;
            let mut output = presentation::stdout();
            serde_json::to_writer(&mut output, &report)?;
            writeln!(output)?;
            output.flush()?;
            Ok(
                if report["conflicts"].as_array().is_some_and(Vec::is_empty) {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                },
            )
        }
    }
}

fn init_dispatch(
    input: crate::setup::InitArguments,
    installation: &InstallationPaths,
    variables: Vec<(OsString, OsString)>,
    inline: Vec<(ConfigKey, serde_json::Value)>,
    non_interactive: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if variables
        .iter()
        .any(|(key, _)| key.as_encoded_bytes().starts_with(b"GRAPHIT_ROLE_"))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "init is unavailable in a managed-role transport context",
        )
        .into());
    }
    let config = daemon_global_config(installation, &variables, inline.clone())?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancel = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancel)?;
    if input.global {
        return init_global(input.agent, installation, &config, &original);
    }
    let requested = installation.start_directory().join(&input.project_dir);
    let project = if input.project_dir == std::path::Path::new(".") {
        ProjectPaths::discover(requested, installation)?
    } else {
        ProjectPaths::at(requested, installation)?
    };
    let key = ConfigKey::new("agent")?;
    // Omitted, the agent is the configured one, else OpenCode. With none configured globally,
    // the chosen agent becomes the user's default.
    let agent = match input.agent {
        Some(agent) => agent,
        None => graphit_app::daemon_launcher::configured_agent(&onboarding_project_config(
            &config, &project,
        )?)?,
    };
    let persist_agent = ConfigStore::global(installation)?
        .load()?
        .get::<String>(&key)?
        .is_none();
    let broker = input.broker.clone().map(|endpoint| {
        (
            input.broker_provider.clone(),
            endpoint,
            input.device,
            input.service_credential.clone(),
        )
    });
    let arguments = crate::setup::Arguments {
        agent,
        project_dir: project.root().to_owned(),
        project_id: input.project_id,
        name: input.name,
    };
    let configured = crate::setup::initialize(arguments, installation, original.snapshot())?;
    let (project, identity) = &configured.project;
    let mut outcome = serde_json::json!({
        "status": "error",
        "operation": "init",
        "installation": installation.root(),
        "agent": configured.agent.as_str(),
        "git_records": null,
        "project": {"directory": project.root(), "identity": identity},
    });
    let result = (|| -> Result<ExitCode, Box<dyn std::error::Error>> {
        if persist_agent {
            outcome["failed_step"] = "agent_configuration".into();
            crate::setup::persist_agent(&configured, installation, original.snapshot())?;
        }
        let config = daemon_global_config(installation, &variables, inline)?;
        if let Some((name, endpoint, device, credential)) = &broker {
            // The Broker becomes the installation's one provider before the daemon starts:
            // it replaces the provider configured before (the local one, or another Broker)
            // and no local model is used. With a daemon already running, signing in switches
            // its embedding space and it re-embeds.
            outcome["failed_step"] = "broker_provider".into();
            let mut quiet = Vec::new();
            let status = auth_execute(
                crate::setup::broker_provider(name, endpoint),
                installation,
                &policy,
                &original,
                non_interactive,
                &mut quiet,
            )?;
            if status != ExitCode::SUCCESS {
                return Ok(status);
            }
            let replaced = serde_json::from_slice::<serde_json::Value>(&quiet)
                .ok()
                .and_then(|added| added["replaced"].as_str().map(str::to_owned))
                .filter(|replaced| replaced != name);
            if let Some(replaced) = &replaced {
                writeln!(
                    io::stderr().lock(),
                    "The Broker {endpoint} replaces the provider '{replaced}' and its sign-in."
                )?;
            }
            outcome["failed_step"] = "broker_login".into();
            quiet.clear();
            let status = auth_execute(
                crate::setup::broker_login(name, *device, credential.clone()),
                installation,
                &policy,
                &original,
                non_interactive,
                &mut quiet,
            )?;
            outcome["broker"] = serde_json::json!({
                "provider": name, "endpoint": endpoint, "signed_in": status == ExitCode::SUCCESS,
                "replaced": replaced, "service_credential": credential.is_some(),
            });
            if status != ExitCode::SUCCESS {
                return Ok(status);
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        outcome["failed_step"] = "daemon".into();
        runtime.block_on(ensure_source(
            installation,
            &variables,
            policy.content(),
            &original,
            Some(project.root()),
        ))?;
        // Without a Broker the daemon has made the local provider active and downloads its
        // models in the background; `init` does not wait for them.
        let pending = graphit_app::local_model_downloads::pending(installation, &config);
        if let Some(notice) = graphit_app::local_model_downloads::notice(&pending) {
            writeln!(io::stderr().lock(), "{notice}")?;
            outcome["local_models"] = serde_json::json!({
                "download": "background",
                "models": pending.iter().map(|model| model.id()).collect::<Vec<_>>(),
                "watch": "graphit models",
            });
        }
        outcome["failed_step"] = "git_records".into();
        let mut result = Vec::new();
        let project_config = onboarding_project_config(&config, project)?;
        let status = runtime.block_on(graphit_app::git_records::run(
            graphit_app::git_records::Arguments {
                command: graphit_app::git_records::Command::Install,
            },
            project,
            installation,
            &policy,
            &original,
            &project_config,
            &mut io::empty(),
            &mut result,
        ))?;
        outcome["git_records"] = serde_json::from_slice(&result)?;
        if status != ExitCode::SUCCESS {
            return Ok(status);
        }
        let checkout = graphit_core::git_checkout::GitCheckout::inspect(
            project.root(),
            original
                .snapshot()
                .required_deadline()?
                .saturating_duration_since(Instant::now()),
            original.snapshot().cancellation(),
        )?;
        let version = Some(
            graphit_core::version_context::VersionContext::select(
                project,
                checkout.as_checkout(),
                "",
                None,
                "",
            )?
            .version()
            .to_owned(),
        );
        outcome["failed_step"] = "sync".into();
        let prepared = graphit_app::sync_entry::prepare(
            graphit_app::sync_entry::Arguments {
                agent: Some(configured.agent),
                project_dir: Some(project.root().to_owned()),
                project_version: None,
            },
            &config,
            project,
            version,
            &original,
        )?;
        let mut sync = Vec::new();
        let delivery = runtime.block_on(graphit_app::sync_entry::run(
            prepared,
            installation,
            &policy,
            &original,
            &mut sync,
        ));
        if !sync.is_empty() {
            outcome["sync"] = serde_json::from_slice(&sync)?;
        }
        match delivery {
            Ok(status) => {
                outcome["global"] = global_refresh(installation, original.snapshot());
                outcome["status"] = "ok".into();
                let spec = configured.agent.spec();
                // One-time steps only the user can take: trust prompts, approvals, logins.
                outcome["next_steps"] = serde_json::json!(spec.trust);
                outcome["limits"] = serde_json::json!(spec.limits);
                outcome
                    .as_object_mut()
                    .expect("onboarding outcome")
                    .remove("failed_step");
                Ok(status)
            }
            Err(error) => Err(error.into()),
        }
    })();
    let mut output = presentation::stdout();
    serde_json::to_writer(&mut output, &outcome)?;
    writeln!(output)?;
    output.flush()?;
    result
}

/// `init --global`: install the agent's integration in the user's configuration. With no
/// default agent configured yet, this agent becomes it.
fn init_global(
    agent: Option<NativeBinding>,
    installation: &InstallationPaths,
    config: &ConfigSnapshot,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let agent = match agent {
        Some(agent) => agent,
        None => graphit_app::daemon_launcher::configured_agent(config)?,
    };
    let key = ConfigKey::new("agent")?;
    let store = ConfigStore::global(installation)?;
    if store.load()?.get::<String>(&key)?.is_none() {
        store.set(
            key,
            serde_json::Value::String(agent.as_str().into()),
            original
                .remaining()?
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
            original.cancellation(),
        )?;
    }
    let result = graphit_app::global_install::install(installation, agent, original.snapshot());
    let outcome = match &result {
        Ok(installed) => serde_json::json!({
            "status": if installed.conflicts.is_empty() { "ok" } else { "conflicts" },
            "operation": "init",
            "scope": "global",
            "agent": agent.as_str(),
            "global": installed,
            "next_steps": global_next_steps(agent),
        }),
        Err(error) => serde_json::json!({
            "status": "error",
            "operation": "init",
            "scope": "global",
            "agent": agent.as_str(),
            "error": error.to_string(),
        }),
    };
    let mut output = presentation::stdout();
    serde_json::to_writer(&mut output, &outcome)?;
    writeln!(output)?;
    output.flush()?;
    result?;
    Ok(ExitCode::SUCCESS)
}

/// One-time steps a global install still needs; project trust steps do not apply.
fn global_next_steps(agent: NativeBinding) -> Vec<&'static str> {
    match agent {
        NativeBinding::Codex => vec!["Trust the Graphit hooks once in Codex's /hooks."],
        NativeBinding::CodeBuddy => vec!["Review the Graphit hooks once in CodeBuddy's /hooks."],
        NativeBinding::Cursor | NativeBinding::Antigravity => {
            vec!["Approve the graphit MCP tools the first time the agent asks."]
        }
        _ => Vec::new(),
    }
}

/// Refresh every global install; failures are reported, not fatal.
fn global_refresh(
    installation: &InstallationPaths,
    original: &graphit_core::file_io::SnapshotContext,
) -> serde_json::Value {
    match graphit_app::global_install::refresh(installation, original) {
        Ok(results) => serde_json::Value::Array(
            results
                .into_iter()
                .map(|(agent, result)| match result {
                    Ok(outcome) => serde_json::json!(outcome),
                    Err(error) => {
                        serde_json::json!({"agent": agent.as_str(), "error": error.to_string()})
                    }
                })
                .collect(),
        ),
        Err(error) => serde_json::json!({"error": error.to_string()}),
    }
}

fn lifecycle_dispatch(
    removal: Option<crate::lifecycle::RemoveArguments>,
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if variables
        .iter()
        .any(|(key, _)| key.as_encoded_bytes().starts_with(b"GRAPHIT_ROLE_"))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "installation lifecycle commands require the local owner",
        )
        .into());
    }
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancel = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancel)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut outcome = serde_json::json!({
        "operation": if removal.is_some() { "remove" } else { "uninstall" },
        "status": "error",
    });
    let context = crate::lifecycle::Context {
        installation,
        variables,
        config: &config,
        policy: &policy,
        original: &original,
    };
    let result = match removal {
        Some(arguments) => runtime.block_on(context.remove(arguments, &mut outcome)),
        None => runtime.block_on(context.uninstall(&mut outcome)),
    };
    if result.is_ok() {
        outcome["status"] = "ok".into();
        outcome
            .as_object_mut()
            .expect("lifecycle receipt")
            .remove("failed_step");
    }
    let mut output = presentation::stdout();
    serde_json::to_writer(&mut output, &outcome)?;
    writeln!(output)?;
    output.flush()?;
    result.map(|()| ExitCode::SUCCESS)
}

fn onboarding_project_config(
    config: &ConfigSnapshot,
    project: &ProjectPaths,
) -> io::Result<ConfigSnapshot> {
    ConfigSnapshot::new(
        config.brand(),
        [ConfigStore::project(project)?.load()?].into_iter().chain(
            [
                ConfigSource::Command,
                ConfigSource::Environment,
                ConfigSource::Global,
                ConfigSource::Distribution,
            ]
            .into_iter()
            .filter_map(|source| config.layer(source).cloned()),
        ),
    )
}

fn ui_dispatch(
    arguments: graphit_app::ui_entry::Arguments,
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let url = runtime.block_on(ui_request(installation, variables, arguments, &original))?;
    let mut output = presentation::stdout();
    serde_json::to_writer(&mut output, &serde_json::json!({"url":url}))?;
    writeln!(output)?;
    Ok(ExitCode::SUCCESS)
}

/// A cancelled invocation reports Interrupted, so the CLI exits with 130.
fn cancelled_or<E: std::error::Error + 'static>(
    original: &graphit_hub::policy::RequestContext<'_>,
    error: E,
) -> Box<dyn std::error::Error> {
    if original.cancellation().is_cancelled() {
        io::Error::from(io::ErrorKind::Interrupted).into()
    } else {
        Box::new(error)
    }
}

async fn ui_request(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    arguments: graphit_app::ui_entry::Arguments,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> Result<String, Box<dyn std::error::Error>> {
    use graphit_app::{daemon_launcher, ui_entry};
    use std::time::Duration;
    let executable = std::env::current_exe()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    original.check()?;
    ui_entry::execute(
        daemon_launcher::Inputs {
            installation,
            executable: &executable,
            environment: variables,
            client: &client,
            termination_grace: Duration::from_secs(1),
            cleanup: Duration::from_secs(3),
        },
        original,
        arguments,
    )
    .await
    .map_err(|error| cancelled_or(original, error))
}

#[cfg(target_os = "linux")]
fn tray_dispatch(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use std::time::Duration;
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let executable = std::env::current_exe()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        original.check()?;
        graphit_app::tray_entry::execute(
            graphit_app::daemon_launcher::Inputs {
                installation,
                executable: &executable,
                environment: variables,
                client: &client,
                termination_grace: Duration::from_secs(1),
                cleanup: Duration::from_secs(3),
            },
            &policy,
            &cancellation,
        )
        .await?;
        Ok(if cancellation.is_cancelled() {
            ExitCode::from(130)
        } else {
            ExitCode::SUCCESS
        })
    })
}

fn self_update_dispatch(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
    current_version: &str,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use graphit_app::self_update::Outcome;
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(self_update_request(
        installation,
        variables,
        &policy,
        current_version,
        &original,
    ))?;
    let mut output = presentation::stdout();
    let value = match outcome {
        Outcome::Development => {
            serde_json::json!({"status":"development build; self-update is unavailable"})
        }
        Outcome::Current => serde_json::json!({"status":"current"}),
        Outcome::Installed { tag, daemon } => {
            use graphit_app::self_update::DaemonEffect;
            let (state, pid) = match daemon {
                DaemonEffect::Untouched => ("unchanged", None),
                DaemonEffect::Inactive => ("inactive", None),
                DaemonEffect::StopRequested => ("stop requested", None),
                DaemonEffect::Stopped => ("stopped", None),
                DaemonEffect::RestartRequested => ("restart requested", None),
                DaemonEffect::Restarted { pid } => ("restarted", Some(pid)),
            };
            serde_json::json!({"status":"installed","version":tag,"daemon":state,"pid":pid})
        }
    };
    serde_json::to_writer(&mut output, &value)?;
    writeln!(output)?;
    Ok(ExitCode::SUCCESS)
}

async fn self_update_request(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    policy: &HubResourcePolicy,
    current_version: &str,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> Result<graphit_app::self_update::Outcome, Box<dyn std::error::Error>> {
    use graphit_app::{daemon_launcher, self_update, self_update_release};
    use std::time::Duration;
    let executable = std::env::current_exe()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let bytes = policy.copy().total_file_bytes_limit();
    let limits = self_update_release::Limits {
        http: graphit_http::client::Limits {
            request_body_bytes: policy.content().max_input_bytes,
            response_body_bytes: usize::try_from(bytes)?,
            url_bytes: 8192,
            header_bytes: 65536,
            header_count: 32,
            max_in_flight: 1,
            max_idle_per_host: 1,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 8,
            max_certificate_bytes: 65536,
        },
        tree: policy.copy(),
        metadata_bytes: policy.content().max_input_bytes,
        decoded_archive_bytes: bytes,
        redirects: 5,
    };
    original.check()?;
    self_update::execute(
        self_update::Inputs {
            launcher: daemon_launcher::Inputs {
                installation,
                executable: &executable,
                environment: variables,
                client: &client,
                termination_grace: Duration::from_secs(1),
                cleanup: Duration::from_secs(3),
            },
            current_version,
            limits,
        },
        original,
    )
    .await
    .map_err(|error| cancelled_or(original, error))
}

fn daemon_global_config(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> io::Result<ConfigSnapshot> {
    ConfigSnapshot::new(
        installation.brand(),
        [
            ConfigStore::global(installation)?.load()?,
            ConfigSnapshot::capture_environment(
                installation.brand(),
                &environment_keys()?,
                variables.iter().cloned(),
            )?,
            command_config(installation.brand(), inline)?,
        ],
    )
}

pub(crate) async fn daemon_service_request(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    original: &graphit_hub::policy::RequestContext<'_>,
    command: &ServiceCommand,
) -> Result<graphit_app::daemon_launcher::Outcome, Box<dyn std::error::Error>> {
    let _package = if matches!(
        command,
        ServiceCommand::Start
            | ServiceCommand::Restart
            | ServiceCommand::Install { .. }
            | ServiceCommand::Login {
                action: graphit_app::service_entry::LoginAction::Enable
            }
    ) {
        crate::lifecycle::installed_package::bind(installation, original)?
    } else {
        None
    };
    daemon_service_request_with_guard(installation, variables, original, command, None).await
}

pub(crate) async fn daemon_service_request_with_guard(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    original: &graphit_hub::policy::RequestContext<'_>,
    command: &ServiceCommand,
    guard: Option<&graphit_core::file_lock::FileLock>,
) -> Result<graphit_app::daemon_launcher::Outcome, Box<dyn std::error::Error>> {
    use graphit_app::daemon_launcher::Inputs;
    use std::time::Duration;
    let executable = std::env::current_exe()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    original.check()?;
    let inputs = Inputs {
        installation,
        executable: &executable,
        environment: variables,
        client: &client,
        termination_grace: Duration::from_secs(1),
        cleanup: Duration::from_secs(3),
    };
    match guard {
        Some(guard) => {
            graphit_app::daemon_launcher::execute_locked(inputs, original, command, guard).await
        }
        None => graphit_app::daemon_launcher::execute(inputs, original, command).await,
    }
    .map_err(|error| cancelled_or(original, error))
}

async fn run_session_hook(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    policy: &HubResourcePolicy,
    original: &graphit_hub::policy::RequestContext<'_>,
    mut arguments: graphit_app::session_hook_entry::Arguments,
    version: Option<&str>,
    cwd: &std::path::Path,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    // A global install's hook names no project: it takes the session's folder, which may be
    // no Graphit project at all.
    let global = arguments.project_dir.is_none();
    if let Some(selected) = arguments.project_dir.as_deref()
        && !selected.is_absolute()
    {
        original.check()?;
        arguments.project_dir = Some(
            ProjectPaths::discover(selected, installation)?
                .root()
                .to_owned(),
        );
    }
    graphit_app::session_hook_entry::read_host_stdin(&mut arguments, original).await?;
    if arguments.host.skip {
        // The host cannot deliver this event's output.
        return Ok(ExitCode::SUCCESS);
    }
    let project = match ProjectPaths::discover(
        arguments.project_dir.as_deref().unwrap_or(cwd),
        installation,
    )
    .and_then(|project| {
        // A folder Graphit never initialized has no project identity.
        match graphit_core::project_identity::ProjectIdentityStore::at(&project).load()? {
            Some(_) => Ok(project),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }) {
        Ok(project) => Some(project),
        Err(error) if global && error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    // Claims follow the project root, whichever config's hook runs in it; outside a project
    // the mandates go once per session, whatever folder it is in.
    arguments.host.scope(
        project
            .as_ref()
            .map_or(std::path::Path::new(""), |project| project.root()),
    );
    if !graphit_app::session_hook_entry::admitted(installation, &arguments) {
        // Another config already injected this context, or the host drops this event.
        return Ok(ExitCode::SUCCESS);
    }
    let Some(project) = project else {
        graphit_app::session_hook_entry::outside_project(
            installation,
            &arguments,
            policy,
            original,
            &mut io::stdout().lock(),
        )?;
        return Ok(ExitCode::SUCCESS);
    };
    arguments.project_dir = Some(project.root().to_owned());
    // Hook files carry no version: a role hook takes the one its run pinned, other hooks
    // resolve it from the current checkout, as other commands do.
    let pinned = (arguments.recipient == graphit_app::session_hook_entry::Recipient::Role)
        .then(|| {
            graphit_app::session_hook_entry::role_version(
                std::env::var_os("GRAPHIT_ROLE_SELECTION").as_deref(),
            )
        })
        .flatten();
    let version = match version.map(str::to_owned).or(pinned) {
        Some(version) => version,
        None => {
            graphit_app::cli_catalog::checkout_version(installation, project.root(), original)
                .await?
        }
    };
    let prepared = graphit_app::session_hook_entry::prepare(
        installation,
        &arguments,
        Some(&version),
        original,
    )?;
    if arguments.recipient == graphit_app::session_hook_entry::Recipient::Coordinator {
        ensure_source(
            installation,
            variables,
            policy.content(),
            original,
            Some(project.root()),
        )
        .await?;
    }
    graphit_app::session_hook_entry::call(
        installation,
        &arguments.host,
        arguments.recipient,
        prepared,
        policy,
        original,
        &mut io::stdout().lock(),
    )
    .await?;
    Ok(ExitCode::SUCCESS)
}

/// Largest Memory body file read before the service applies its own input limit.
const BODY_FILE_LIMIT: usize = 16 << 20;

/// The tool call of a command served by the catalogue or the CLI-only admin mount.
/// `Some(Some(file))`/`Some(None)` marks `task export` to a file or standard output.
type Export = Option<Option<PathBuf>>;
fn catalog_call(
    command: &mut Command,
    installation: &InstallationPaths,
) -> io::Result<Option<(Call, Export)>> {
    let call = match command {
        Command::Task(arguments) => {
            let export = match &arguments.command {
                cli_catalog::TaskCommand::Export(export) => Some(export.output.clone()),
                _ => None,
            };
            return Ok(Some((arguments.command.call()?, export)));
        }
        Command::Memory(MemoryArguments {
            command: MemoryCommand::Records(records),
        }) => records.call(BODY_FILE_LIMIT)?,
        Command::Answer(answer) => answer.command.call(BODY_FILE_LIMIT)?,
        Command::Mesh(mesh) => mesh.command.call()?,
        Command::References(references) => references.call()?,
        Command::Search(search) => search.call()?,
        Command::Knowledge(KnowledgeArguments {
            command: KnowledgeCommand::Records(records),
        }) => records.call()?,
        Command::Ast(AstArguments {
            command: AstCommand::Graph(graph),
        }) => graph.call()?,
        Command::Index(index) => index.command.call(),
        Command::Projects(projects) => match graphit_app::foreground_project_control::client::call(
            &projects.command,
            installation,
        )? {
            Some(call) => call,
            None => return Ok(None),
        },
        Command::Hub(hub) => match hub.command.catalog_call() {
            Some(call) => call?,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some((call, None)))
}

/// Resolve `--project` (default: the current checkout at its current version), start the
/// service when needed, make the one call and print its JSON (or text) result.
#[allow(clippy::too_many_arguments)]
fn catalog_dispatch(
    mut call: Call,
    export: Export,
    installation: &InstallationPaths,
    cwd: &std::path::Path,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
    selected_version: Option<String>,
    metadata: &Metadata<'_>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let version_variable = metadata.brand().environment_variable("PROJECT_VERSION")?;
    let pinned = match selected_version {
        Some(version) => Some(version),
        None => variables
            .iter()
            .find(|(key, _)| key == std::ffi::OsStr::new(&version_variable))
            .map(|(_, value)| value.to_str().map(str::to_owned))
            .map(|value| value.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput)))
            .transpose()?,
    };
    let checkout = if call.scoped {
        match call.project() {
            None => match ProjectPaths::discover(cwd, installation) {
                Ok(paths) => Some(paths),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            },
            Some(selector) if cwd.join(selector).is_dir() => {
                Some(ProjectPaths::discover(cwd.join(selector), installation)?)
            }
            Some(_) => None,
        }
    } else {
        None
    };
    let keys = environment_keys()?;
    let mut layers = vec![
        HubResourcePolicy::distribution_defaults(metadata.brand())?,
        ConfigStore::global(installation)?.load()?,
    ];
    if let Some(paths) = &checkout {
        layers.push(ConfigStore::project(paths)?.load()?);
    }
    layers.push(ConfigSnapshot::capture_environment(
        metadata.brand(),
        &keys,
        variables.iter().cloned(),
    )?);
    layers.push(command_config(metadata.brand(), inline)?);
    let config = ConfigSnapshot::new(metadata.brand(), layers)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancel = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancel)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let selector = call.project().map(str::to_owned);
    if let Some(paths) = &checkout {
        let version = match &pinned {
            Some(version) => version.clone(),
            None => runtime.block_on(cli_catalog::checkout_version(
                installation,
                paths.root(),
                &original,
            ))?,
        };
        if call.mount == Mount::Admin {
            let dir = graphit_core::native_path::NativePath::new(paths.root().to_owned())?;
            call.set_project(None);
            call.args.insert(
                "selection".into(),
                serde_json::json!({"project_dir":dir,"project_version":version}),
            );
        } else {
            let root = paths
                .root()
                .to_str()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
            call.set_project(Some(format!("{root}@{version}")));
        }
    } else if call.scoped {
        let selector = match (selector, &pinned) {
            (Some(selector), Some(version)) if !selector.contains('@') => {
                Some(format!("{selector}@{version}"))
            }
            (selector, _) => selector,
        };
        // Admin record tools resolve `project` like every catalogue call.
        if call.mount == Mount::Admin && selector.is_none() {
            call.args.insert("selection".into(), serde_json::json!({}));
        }
        call.set_project(selector);
    }
    runtime.block_on(ensure_source(
        installation,
        variables,
        policy.content(),
        &original,
        checkout.as_ref().map(ProjectPaths::root),
    ))?;
    let value = match export {
        Some(file) => {
            let dump = runtime.block_on(async {
                let client =
                    cli_catalog::Client::connect(installation, Mount::Catalog, &original).await?;
                let dump = cli_catalog::export(&client, call.project()).await;
                client.close().await;
                dump
            })?;
            match file {
                Some(file) => {
                    std::fs::write(file, serde_json::to_vec(&dump)?)?;
                    return Ok(ExitCode::SUCCESS);
                }
                None => dump,
            }
        }
        // `answer refine` waits in rounds of half a request: a refinement still running is
        // asked for again by its turn id until it finishes.
        None if call.tool == "answer_refine" => runtime.block_on(async {
            let mut value = cli_catalog::call(installation, call.clone(), &original).await?;
            while value["timed_out"] == true {
                let round = policy.request_context(Instant::now(), &cancel)?;
                value = cli_catalog::call(installation, call.clone(), &round).await?;
            }
            Ok::<_, Box<dyn std::error::Error>>(value)
        })?,
        None => runtime.block_on(cli_catalog::call(installation, call, &original))?,
    };
    let mut output = presentation::stdout();
    cli_catalog::write(&mut output, &value)?;
    output.flush()?;
    // `index run`: a wait that timed out exits 3, a failed run exits 1.
    Ok(if value["timed_out"] == true {
        ExitCode::from(3)
    } else if value["outcome"] == "failed" {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

pub(crate) async fn ensure_source(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    limits: graphit_hub::native::ContentLimits,
    original: &graphit_hub::policy::RequestContext<'_>,
    checkout: Option<&std::path::Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    ensure_source_with_package(installation, variables, limits, original, checkout, true).await
}

pub(crate) async fn ensure_source_with_package(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    limits: graphit_hub::native::ContentLimits,
    original: &graphit_hub::policy::RequestContext<'_>,
    checkout: Option<&std::path::Path>,
    bind_package: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // Keep the service bootstrap future off every synchronous dispatch frame.
    // The original request still owns its cancellation and absolute deadline.
    Box::pin(async {
        if variables
            .iter()
            .any(|(key, _)| key.as_encoded_bytes().starts_with(b"GRAPHIT_ROLE_"))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Root Source startup is unavailable in a managed-role transport context",
            )
            .into());
        }
        original.check()?;
        // Resolve the physical root before service effects. Requested read versions
        // belong to the RPC; automatic maintenance observes the actual checkout.
        let checkout = checkout
            .map(|root| ProjectPaths::at(root, installation))
            .transpose()?;
        let _package = if bind_package {
            crate::lifecycle::installed_package::bind(installation, original)?
        } else {
            None
        };
        match daemon_service_request_with_guard(
            installation,
            variables,
            original,
            &ServiceCommand::Start,
            None,
        )
        .await?
        {
            graphit_app::daemon_launcher::Outcome::Running(reply) => {
                // The daemon reads the default agent when it starts; one changed since (by
                // `init`, or by hand in the configuration) takes effect after a restart.
                let configured = daemon_global_config(installation, variables, Vec::new())
                    .and_then(|config| graphit_app::daemon_launcher::configured_agent(&config));
                if let (Some(running), Ok(configured)) = (reply.agent.as_deref(), configured)
                    && running != configured.as_str()
                    && let Err(error) = daemon_service_request_with_guard(
                        installation,
                        variables,
                        original,
                        &ServiceCommand::Restart,
                        None,
                    )
                    .await
                {
                    writeln!(
                        io::stderr().lock(),
                        "The daemon runs the agent {running}, not the configured {}, and could \
                         not restart ({error}); run `graphit daemon restart`.",
                        configured.as_str()
                    )?;
                }
            }
            _ => {
                return Err(
                    io::Error::other("daemon Start did not acknowledge a running service").into(),
                );
            }
        }
        if let Some(project) = checkout {
            let address = source_entry::address(installation, original).await?;
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()?;
            source_entry::maintain_checkout(
                installation,
                address,
                &client,
                &project,
                limits,
                original,
            )
            .await?;
        }
        Ok(())
    })
    .await
}

/// Restart the daemon when it runs, so it captures a changed default agent; a stopped daemon
/// reads the configuration when it starts.
fn restart_running_daemon(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
    cancellation: &Cancellation,
) -> Result<(), Box<dyn std::error::Error>> {
    use graphit_app::daemon_launcher::Outcome;
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let original = policy.request_context(Instant::now(), cancellation)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let status =
            daemon_service_request(installation, variables, &original, &ServiceCommand::Status)
                .await?;
        if matches!(status, Outcome::Running(_)) {
            daemon_service_request(installation, variables, &original, &ServiceCommand::Restart)
                .await?;
            writeln!(
                io::stderr().lock(),
                "The daemon restarted to use the new agent setting."
            )?;
        }
        Ok(())
    })
}

/// `graphit models`: the selected local models and, from the daemon, their automatic download.
fn models_status_dispatch(
    installation: &InstallationPaths,
    variables: &[(OsString, OsString)],
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use graphit_app::{daemon_launcher::Outcome, local_model_downloads};
    let config = daemon_global_config(installation, variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(daemon_service_request(
        installation,
        variables,
        &original,
        &ServiceCommand::Status,
    ))?;
    let mut answer = serde_json::json!({
        "selected": graphit_app::models::selected(installation)?,
        "auto_download": local_model_downloads::enabled(&config)?,
    });
    match outcome {
        Outcome::Running(reply) => {
            answer["daemon"] = "running".into();
            answer["download"] = reply.local_models.map(|value| *value).unwrap_or_default();
        }
        _ => {
            answer["daemon"] = "not_running".into();
            // The daemon downloads these when it starts.
            let pending = local_model_downloads::pending(installation, &config);
            answer["pending"] = pending.iter().map(|model| model.id()).collect();
        }
    }
    let mut output = presentation::stdout();
    serde_json::to_writer(&mut output, &answer)?;
    writeln!(output)?;
    Ok(ExitCode::SUCCESS)
}

fn daemon_service_dispatch(
    command: ServiceCommand,
    installation: &InstallationPaths,
    variables: Vec<(OsString, OsString)>,
    inline: Vec<(ConfigKey, serde_json::Value)>,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use graphit_app::daemon_launcher::Outcome;
    let config = daemon_global_config(installation, &variables, inline)?;
    // Status also reports the indexing worker: its last contact with the Broker.
    let worker = if matches!(command, ServiceCommand::Status) {
        let home = variables
            .iter()
            .find(|(name, _)| name == "HOME")
            .map(|(_, value)| std::path::PathBuf::from(value))
            .unwrap_or_else(|| installation.root().to_owned());
        graphit_app::indexing_worker::health(&config, installation, &home)?
    } else {
        None
    };
    if let Some(worker) = &worker
        && graphit_app::indexing_worker::worker_mode(&config, false)?
    {
        // A dedicated worker has no listener: its health is the whole status.
        let healthy = worker["healthy"].as_bool().unwrap_or(false);
        let mut output = presentation::stdout();
        serde_json::to_writer(
            &mut output,
            &serde_json::json!({
                "state": if healthy { "running" } else { "stale" },
                "mode": "worker",
                "indexing_worker": worker,
            }),
        )?;
        writeln!(output)?;
        return Ok(if healthy {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(daemon_service_request(
        installation,
        &variables,
        &original,
        &command,
    ))?;
    let exit = match outcome {
        Outcome::Completed => {
            writeln!(presentation::stdout(), "{{\"status\":\"completed\"}}")?;
            ExitCode::SUCCESS
        }
        Outcome::Running(reply) => {
            let mut output = presentation::stdout();
            let mut reply = serde_json::to_value(&reply)?;
            if let (Some(worker), Some(fields)) = (worker, reply.as_object_mut()) {
                fields.insert("indexing_worker".into(), worker);
            }
            serde_json::to_writer(&mut output, &reply)?;
            writeln!(output)?;
            ExitCode::SUCCESS
        }
        Outcome::Stopped => {
            writeln!(presentation::stdout(), "{{\"state\":\"stopped\"}}")?;
            ExitCode::SUCCESS
        }
        Outcome::Absent => {
            writeln!(presentation::stdout(), "{{\"state\":\"absent\"}}")?;
            ExitCode::FAILURE
        }
        Outcome::NativeStatus(outcome) => {
            if let Some(transcript) = &outcome.transcript {
                let details = String::from_utf8_lossy(transcript.stdout())
                    .replace('●', "[active]")
                    .replace('○', "[inactive]")
                    .replace('×', "[failed]");
                let mut output = presentation::stdout();
                serde_json::to_writer(
                    &mut output,
                    &serde_json::json!({
                        "status":"native service status", "exit_code":outcome.status.code(), "details":details,
                    }),
                )?;
                writeln!(output)?;
                if !transcript.stderr().is_empty() {
                    writeln!(
                        io::stderr(),
                        "{}",
                        graphit_app::cli_output::diagnostic(&String::from_utf8_lossy(
                            transcript.stderr()
                        ))
                    )?;
                }
            }
            outcome
                .status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .map_or(ExitCode::FAILURE, ExitCode::from)
        }
    };
    Ok(if cancellation.is_cancelled() {
        ExitCode::from(130)
    } else {
        exit
    })
}

/// Stack of each daemon worker thread. A web request runs its whole call chain on one worker
/// (Broker admission, the record stores, Lance and the S3 client), which overflowed Tokio's
/// default 2 MiB in debug builds on a USER Answer save; the main thread's 8 MiB leaves room.
const DAEMON_THREAD_STACK_BYTES: usize = 8 << 20;

/// The daemon's multi-thread runtime.
fn daemon_runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(DAEMON_THREAD_STACK_BYTES)
        .enable_all()
        .build()
}

fn managed_daemon_dispatch(
    installation: &InstallationPaths,
    variables: Vec<(OsString, OsString)>,
    inline: Vec<(ConfigKey, serde_json::Value)>,
    detached: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if detached && !cfg!(target_os = "linux") {
        return Err(
            io::Error::new(io::ErrorKind::Unsupported, "detached daemon requires Linux").into(),
        );
    }
    let config = daemon_global_config(installation, &variables, inline)?;
    let policy = HubResourcePolicy::resolve(&config)?;
    let cancellation = cancellation()?;
    let original = policy.request_context(Instant::now(), &cancellation)?;
    let inventory = GlobalProjectInventory::at(
        installation,
        usize::try_from(policy.limit(ResourceSetting::ContentInputBytes).value)?,
    )?
    .load(original.snapshot())?;
    let selections = daemon_selections(installation, None, &inventory)?;
    // A new release refreshes what global installs carry (the plugin version, the mandates).
    if let Ok(results) = graphit_app::global_install::refresh(installation, original.snapshot()) {
        for (agent, result) in results {
            match result {
                Err(error) => eprintln!("Graphit daemon: global {agent} integration: {error}"),
                Ok(outcome) if !outcome.conflicts.is_empty() => eprintln!(
                    "Graphit daemon: global {agent} integration: edited files left alone: {:?}",
                    outcome.conflicts
                ),
                Ok(_) => (),
            }
        }
    }
    let runtime = daemon_runtime()?;
    match run_foreground_daemon(
        installation,
        &config,
        selections,
        variables,
        &original,
        false,
        &runtime,
    ) {
        // Every service manager restarts a failed daemon (systemd every 2 seconds, without a
        // limit), and a restart cannot correct an invalid agent. Exiting successfully leaves the
        // service stopped until the next start.
        Err(error) if error.is::<AgentUnavailable>() => {
            eprintln!(
                "Graphit daemon: not started: {error}; `graphit config --global set agent <name>` \
                 corrects it"
            );
            Ok(ExitCode::SUCCESS)
        }
        outcome => outcome,
    }
}

/// The default agent: the configured one, or OpenCode when none is configured.
fn default_agent(config: &ConfigSnapshot) -> Result<graphit_hub::NativeBinding, AgentUnavailable> {
    graphit_app::daemon_launcher::configured_agent(config)
        .map_err(|error| AgentUnavailable(error.to_string()))
}

/// The configured agent is not a known agent, so the daemon cannot start.
#[derive(Debug)]
struct AgentUnavailable(String);

impl std::fmt::Display for AgentUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AgentUnavailable {}

fn run_foreground_daemon(
    installation: &InstallationPaths,
    config: &ConfigSnapshot,
    selections: Vec<(ProjectPaths, String)>,
    environment: Vec<(OsString, OsString)>,
    original: &graphit_hub::policy::RequestContext<'_>,
    direct: bool,
    runtime: &tokio::runtime::Runtime,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use graphit_app::indexing_worker::{Worker, WorkerSettings, worker_mode};
    let home = environment
        .iter()
        .find(|(name, _)| name == "HOME")
        .map(|(_, value)| std::path::PathBuf::from(value))
        .unwrap_or_else(|| installation.root().to_owned());
    let jobs = WorkerSettings::read(config, installation, &home)?;
    if worker_mode(config, false)? {
        // A dedicated worker: indexing jobs only, no listener, UI, MCP, Now or inventory.
        let settings = jobs.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "worker mode needs the Broker as the provider, signed in with a service \
                 credential (graphit login --service-credential-file), and indexing.run_jobs",
            )
        })?;
        let worker = Worker::start(settings, environment, home)?;
        eprintln!("indexing worker {} started", worker.id());
        runtime.block_on(std::sync::Arc::new(worker).run(original.cancellation().clone()))?;
        return Ok(ExitCode::SUCCESS);
    }
    // The default agent runs headless work (Live search, Dream, hooks, roles); none configured
    // means OpenCode, so the daemon always starts.
    let binding = default_agent(config)?;
    graphit_app::daemon_control::report_configured_agent(binding);
    // A daemon with indexing.run_jobs and a service sign-in also runs jobs, in installations
    // isolated from its own.
    let jobs = jobs
        .map(|settings| Worker::start(settings, environment.clone(), home))
        .transpose()?
        .map(|worker| {
            runtime.spawn(std::sync::Arc::new(worker).run(original.cancellation().clone()))
        });
    let inputs: Vec<_> = selections
        .iter()
        .map(
            |(project, version)| graphit_daemon::project_bootstrap::ProjectBootstrapInput {
                project,
                explicit_version: version,
                pin: None,
                detached_base: "",
            },
        )
        .collect();
    let owner = runtime.block_on(async {
        let (_package, _guard) = if direct {
            let package = crate::lifecycle::installed_package::bind(installation, original)?;
            let guard =
                graphit_app::daemon_launcher::lifecycle_lock(installation, original).await?;
            (package, Some(guard))
        } else {
            (None, None)
        };
        Ok::<_, io::Error>(
            ForegroundSource::start_and_publish(
                installation,
                &inputs,
                0,
                config,
                binding,
                environment,
                original,
            )
            .await,
        )
    })?;
    drop(inputs);
    drop(selections);
    match owner {
        Ok(owner) => {
            let ran = runtime.block_on(owner.run(original.cancellation()));
            if let Some(jobs) = jobs {
                original.cancellation().cancel();
                let _ = runtime.block_on(jobs);
            }
            ran.map_err(|failure| Box::new(failure) as Box<dyn std::error::Error>)?
        }
        Err(failure) => {
            diagnostic("daemon startup", &failure);
            cleanup_startup(failure, runtime);
            return Ok(if original.cancellation().is_cancelled() {
                ExitCode::from(130)
            } else {
                ExitCode::FAILURE
            });
        }
    };
    Ok(ExitCode::SUCCESS)
}

fn daemon_selections(
    installation: &InstallationPaths,
    current: Option<(&ProjectPaths, &str)>,
    inventory: &ProjectInventorySnapshot,
) -> io::Result<Vec<(ProjectPaths, String)>> {
    let mut selections = current
        .map(|(project, version)| vec![(project.clone(), version.to_owned())])
        .unwrap_or_default();
    for entry in inventory.projects() {
        for checkout in entry.checkouts() {
            // A registered checkout that was deleted, moved or stripped of its project files must
            // not keep the daemon down: the others are still served, and the checkout is picked up
            // again once its directory is back.
            let identity = |project: &ProjectPaths| {
                match graphit_core::project_identity::ProjectIdentityStore::at(project).load()? {
                    Some(identity) if identity.id() == entry.identity().id() => Ok(()),
                    Some(_) => Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the directory now holds another project",
                    )),
                    None => Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "its project identity is absent (graphit init restores it)",
                    )),
                }
            };
            let project = match ProjectPaths::at(checkout.path(), installation)
                .and_then(|project| identity(&project).map(|()| project))
            {
                Ok(project) => project,
                Err(error) => {
                    eprintln!(
                        "Graphit daemon: skipped unavailable checkout {}: {error}",
                        checkout.path().display()
                    );
                    continue;
                }
            };
            // Retained versions describe history, not additional source trees.
            let selected = checkout.selected_version();
            if !selections
                .iter()
                .any(|(p, v)| p.root() == project.root() && v == selected)
            {
                selections.push((project, selected.to_owned()));
            }
        }
    }
    Ok(selections)
}

// Consume only retained SDK resources from this failed startup; never unlink a key by path.
fn cleanup_startup(
    mut failure: graphit_app::foreground_source::ForegroundFailure,
    runtime: &tokio::runtime::Runtime,
) {
    if let Some(owner) = failure.owner.take()
        && let Err(error) = runtime.block_on(owner.shutdown())
    {
        diagnostic("daemon cleanup", &error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_parser_images_capture_environment_and_keep_command_precedence() {
        let brand = Brand::default();
        let key = ConfigKey::new("ast.scip.parsers").unwrap();
        let version = ConfigKey::new("ast.scip.version").unwrap();
        let environment = ConfigSnapshot::capture_environment(
            &brand,
            &environment_keys().unwrap(),
            [
                (
                    key.environment_variable(&brand).into(),
                    ".exm=registry.example/parser:1".into(),
                ),
                (version.environment_variable(&brand).into(), "v2".into()),
                (
                    "GRAPHIT_AST__SCIP__IMAGE_REPOSITORY".into(),
                    "mirror.example/scip".into(),
                ),
                ("GRAPHIT_AST__SCIP__ENABLED".into(), "false".into()),
            ],
        )
        .unwrap();
        let captured = ConfigSnapshot::new(&brand, [environment.clone()]).unwrap();
        // An indexing worker passes these to its jobs as a client daemon reads them.
        assert_eq!(
            captured
                .get::<String>(&ConfigKey::new("ast.scip.image_repository").unwrap())
                .unwrap()
                .as_deref(),
            Some("mirror.example/scip")
        );
        assert_eq!(
            captured
                .get::<bool>(&ConfigKey::new("ast.scip.enabled").unwrap())
                .unwrap(),
            Some(false)
        );
        assert_eq!(
            captured.get::<&str>(&key).unwrap(),
            Some(".exm=registry.example/parser:1")
        );
        assert_eq!(captured.get::<&str>(&version).unwrap(), Some("v2"));
        let explicit =
            command_config(&brand, vec![parse_inline("ast.scip.parsers=").unwrap()]).unwrap();
        let selected = ConfigSnapshot::new(&brand, [environment, explicit]).unwrap();
        assert_eq!(selected.get::<&str>(&key).unwrap(), Some(""));
        assert_eq!(
            selected.source(&key),
            Some(graphit_core::config::ConfigSource::Command)
        );
    }
    use graphit_core::{
        brand::Brand,
        module_settings::{Module, ModuleSettings},
    };

    fn project_selection_fixture() -> (tempfile::TempDir, InstallationPaths, PathBuf, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let current = directory.path().join("current");
        let sibling = directory.path().join("sibling");
        for project in [&current, &sibling] {
            std::fs::create_dir_all(project.join(".graphit")).unwrap();
            std::fs::create_dir_all(project.join(".git")).unwrap();
            std::fs::create_dir_all(project.join("src")).unwrap();
        }
        let installation = InstallationPaths::resolve(
            Brand::default(),
            &current,
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        for project in [&current, &sibling] {
            graphit_core::project_identity::ProjectIdentityStore::at(
                &ProjectPaths::at(project, &installation).unwrap(),
            )
            .writer(
                std::time::Duration::from_secs(5),
                &graphit_core::file_lock::Cancellation::default(),
            )
            .unwrap()
            .ensure_with_id(
                &graphit_core::project_identity::ProjectMetadata::new("example").unwrap(),
                "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap(),
            )
            .unwrap();
        }
        (directory, installation, current, sibling)
    }

    #[test]
    fn daemon_selections_use_each_checkout_version_without_expanding_retained_history() {
        use graphit_core::native_path::NativePath;
        let (_directory, installation, current, sibling) = project_selection_fixture();
        let current = ProjectPaths::at(&current, &installation).unwrap();
        let sibling = ProjectPaths::at(&sibling, &installation).unwrap();
        let inventory: ProjectInventorySnapshot = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "brand": installation.brand().key(),
            "projects": [{
                "identity": {
                    "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
                    "metadata": {"name": "example", "ephemeral": false}
                },
                "versions": ["main", "feature", "retained-without-checkout"],
                "checkouts": [{
                    "path": NativePath::new(current.root().to_owned()).unwrap(),
                    "selected_version": "main", "default_version": "main",
                    "source": "Checkout", "checkout": {"kind": "Branch", "name": "main"}
                }, {
                    "path": NativePath::new(sibling.root().to_owned()).unwrap(),
                    "selected_version": "feature", "default_version": "main",
                    "source": "Checkout", "checkout": {"kind": "Branch", "name": "feature"}
                }]
            }]
        }))
        .unwrap();
        let before = inventory.clone();
        for initial in [None, Some((&current, "main"))] {
            let selections = daemon_selections(&installation, initial, &inventory).unwrap();
            let pairs: Vec<_> = selections
                .iter()
                .map(|(p, version)| (p.root(), version.as_str()))
                .collect();
            assert_eq!(
                pairs,
                vec![(current.root(), "main"), (sibling.root(), "feature")]
            );
        }
        assert_eq!(inventory, before);
        assert_eq!(
            inventory
                .projects()
                .next()
                .unwrap()
                .versions()
                .collect::<Vec<_>>(),
            vec!["main", "feature", "retained-without-checkout"]
        );
    }

    #[test]
    fn daemon_selections_skip_checkouts_whose_directory_is_gone() {
        use graphit_core::native_path::NativePath;
        let (directory, installation, current, sibling) = project_selection_fixture();
        let current = ProjectPaths::at(&current, &installation).unwrap();
        let sibling_root = NativePath::new(sibling.clone()).unwrap();
        let deleted = NativePath::new(directory.path().join("deleted")).unwrap();
        let inventory: ProjectInventorySnapshot = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "brand": installation.brand().key(),
            "projects": [{
                "identity": {
                    "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV",
                    "metadata": {"name": "example", "ephemeral": false}
                },
                "versions": ["main", "feature"],
                "checkouts": [{
                    "path": deleted,
                    "selected_version": "feature", "default_version": "main",
                    "source": "Explicit", "checkout": {"kind": "Branch", "name": "feature"}
                }, {
                    "path": NativePath::new(current.root().to_owned()).unwrap(),
                    "selected_version": "main", "default_version": "main",
                    "source": "Checkout", "checkout": {"kind": "Branch", "name": "main"}
                }, {
                    "path": sibling_root,
                    "selected_version": "main", "default_version": "main",
                    "source": "Checkout", "checkout": {"kind": "Branch", "name": "main"}
                }]
            }]
        }))
        .unwrap();
        // The sibling loses its project files (its directory stays); only the current checkout
        // is left to serve.
        std::fs::remove_dir_all(sibling.join(".graphit")).unwrap();
        let selections = daemon_selections(&installation, None, &inventory).unwrap();
        let pairs: Vec<_> = selections
            .iter()
            .map(|(p, version)| (p.root(), version.as_str()))
            .collect();
        assert_eq!(pairs, vec![(current.root(), "main")]);
    }

    #[test]
    fn project_selection_normalizes_explicit_directories_and_rejects_missing_ones() {
        let (_directory, installation, current, sibling) = project_selection_fixture();
        let sibling_absolute = sibling.to_str().unwrap();
        for (selector, expected) in [
            (".", &current),
            ("src", &current),
            ("../sibling/src", &sibling),
            (sibling_absolute, &sibling),
        ] {
            let parsed = Arguments::try_parse_from([
                "graphit",
                "ast",
                "export",
                "--output",
                "graph.tar",
                "--project-dir",
                selector,
            ])
            .unwrap();
            let mut command = parsed.command.unwrap();
            let selected = command_project(&mut command, &current, &installation).unwrap();
            let expected = std::fs::canonicalize(expected).unwrap();
            assert_eq!(selected.root(), expected);
            let Command::Ast(AstArguments {
                command: AstCommand::Export(export),
            }) = command
            else {
                unreachable!()
            };
            assert_eq!(export.project_dir.as_deref(), Some(expected.as_path()));
        }
        std::fs::write(current.join("file"), b"not a directory").unwrap();
        std::fs::create_dir_all(installation.root()).unwrap();
        for selector in ["missing", "file", "../installation"] {
            let mut command = Arguments::try_parse_from([
                "graphit",
                "ast",
                "export",
                "--output",
                "graph.tar",
                "--project-dir",
                selector,
            ])
            .unwrap()
            .command
            .unwrap();
            assert!(command_project(&mut command, &current, &installation).is_err());
        }
    }

    #[test]
    fn catalogue_commands_become_one_call_each() {
        let (_directory, installation, _, _) = project_selection_fixture();
        for (args, mount, tool) in [
            (
                vec!["task", "find", "--status", "open"],
                Mount::Catalog,
                "task_find",
            ),
            (vec!["task", "export"], Mount::Catalog, "task_find"),
            (vec!["memory", "search"], Mount::Catalog, "memory_search"),
            (vec!["answer", "list"], Mount::Catalog, "answer_search"),
            (vec!["mesh", "graph"], Mount::Catalog, "mesh"),
            (
                vec!["mesh", "impact", "--kind", "http"],
                Mount::Catalog,
                "mesh",
            ),
            (
                vec!["mesh", "save", "alias", "orders-svc"],
                Mount::Catalog,
                "mesh_save",
            ),
            (
                vec!["mesh", "delete", "alias", "orders-svc"],
                Mount::Catalog,
                "mesh_delete",
            ),
            (vec!["answer", "shares"], Mount::Catalog, "answer_share"),
            (vec!["search", "retry"], Mount::Catalog, "search"),
            (
                vec!["references", "T1", "--kind", "task"],
                Mount::Catalog,
                "references",
            ),
            (
                vec!["knowledge", "list", "--view", "lint"],
                Mount::Catalog,
                "knowledge_list",
            ),
            (
                vec!["ast", "schema", "--sample"],
                Mount::Catalog,
                "ast_schema",
            ),
            (vec!["projects", "list"], Mount::Catalog, "projects"),
            (
                vec!["hub", "remove", "--type", "skill", "--id", "a/b"],
                Mount::Catalog,
                "hub_install",
            ),
            (vec!["index", "status"], Mount::Admin, "index_status"),
        ] {
            let mut command = Arguments::try_parse_from(std::iter::once("graphit").chain(args))
                .unwrap()
                .command
                .unwrap();
            let (call, _) = catalog_call(&mut command, &installation).unwrap().unwrap();
            assert_eq!((call.mount, call.tool), (mount, tool));
        }
        let mut sync = Arguments::try_parse_from(["graphit", "hub", "sync"])
            .unwrap()
            .command
            .unwrap();
        assert!(catalog_call(&mut sync, &installation).unwrap().is_none());
    }

    #[test]
    fn ui_selects_installation_without_a_project_or_desktop() {
        let parsed = Arguments::try_parse_from([
            "graphit",
            "--global-dir",
            "/private/installation",
            "ui",
            "--no-open",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            Some(Command::Ui(graphit_app::ui_entry::Arguments {
                no_open: true
            }))
        ));
    }

    #[test]
    fn daemon_manager_invocation_selects_installation_without_a_project() {
        let managed = Arguments::try_parse_from([
            "graphit",
            "--global-dir",
            "/private/installation",
            "daemon",
            "--managed",
        ])
        .unwrap();
        assert_eq!(
            managed.global_dir,
            Some(PathBuf::from("/private/installation"))
        );
        assert!(matches!(managed.command, Some(Command::Daemon(arguments))
            if arguments.managed && arguments.command.is_none()));
        let foreground = Arguments::try_parse_from(["graphit", "daemon", "foreground"]).unwrap();
        assert!(
            matches!(foreground.command, Some(Command::Daemon(arguments))
            if !arguments.managed && matches!(arguments.command, Some(DaemonCommand::Foreground)))
        );
    }

    #[test]
    fn daemon_detached_mode_uses_inventory_and_conflicts_with_managed() {
        let parsed = Arguments::try_parse_from(["graphit", "daemon", "--detached"]).unwrap();
        assert!(matches!(parsed.command, Some(Command::Daemon(arguments))
            if arguments.command.is_none() && arguments.detached && !arguments.managed));
        assert!(
            Arguments::try_parse_from(["graphit", "daemon", "--managed", "--detached"]).is_err()
        );
    }

    #[test]
    fn daemon_controls_are_direct_commands() {
        for command in ["start", "stop", "restart", "status", "install", "uninstall"] {
            let parsed = Arguments::try_parse_from([
                "graphit",
                "--global-dir",
                "/private/installation",
                "daemon",
                command,
            ])
            .unwrap();
            assert!(matches!(parsed.command, Some(Command::Daemon(arguments))
                if !arguments.managed && matches!(arguments.command, Some(DaemonCommand::Control(_)))));
        }
        let install =
            Arguments::try_parse_from(["graphit", "daemon", "install", "--login"]).unwrap();
        assert!(matches!(install.command, Some(Command::Daemon(arguments))
            if matches!(arguments.command, Some(DaemonCommand::Control(ServiceCommand::Install { login: true })))));
        for action in ["enable", "disable"] {
            let parsed = Arguments::try_parse_from(["graphit", "daemon", "login", action]).unwrap();
            assert!(matches!(parsed.command, Some(Command::Daemon(arguments))
                if matches!(arguments.command, Some(DaemonCommand::Control(ServiceCommand::Login { .. })))));
        }
        assert!(Arguments::try_parse_from(["graphit", "daemon", "service", "start"]).is_err());
        assert!(Arguments::try_parse_from(["graphit", "daemon", "login"]).is_err());
    }

    #[test]
    fn session_hook_parser_and_module_environment_capture() {
        let args = Arguments::try_parse_from([
            "graphit",
            "--project-version",
            "feature",
            "_session-hook",
            "--engine",
            "kiro-v3",
            "--event",
            "SessionStart",
        ])
        .unwrap();
        assert_eq!(args.project_version.as_deref(), Some("feature"));
        assert!(matches!(args.command, Some(Command::SessionHook(ref hook))
            if matches!(hook.event, graphit_hub::agents::HookEvent::SessionStart)));
        let prompt = Arguments::try_parse_from([
            "graphit",
            "_session-hook",
            "--engine",
            "kiro-v3",
            "--event",
            "UserPromptSubmit",
        ])
        .unwrap();
        assert!(
            matches!(prompt.command, Some(Command::SessionHook(ref hook))
            if matches!(hook.event, graphit_hub::agents::HookEvent::UserPromptSubmit))
        );
        for legacy in ["agentSpawn", "userPromptSubmit"] {
            assert!(
                Arguments::try_parse_from([
                    "graphit",
                    "_session-hook",
                    "--engine",
                    "kiro-v3",
                    "--event",
                    legacy,
                ])
                .is_err()
            );
        }
        assert!(
            Arguments::try_parse_from([
                "graphit",
                "_session-hook",
                "--engine",
                "kiro-v3",
                "--event",
                "SessionStart",
                "--v3",
            ])
            .is_err()
        );
        assert!(
            Arguments::try_parse_from([
                "graphit",
                "_session-hook",
                "--engine",
                "other",
                "--event",
                "SessionStart",
            ])
            .is_err()
        );
        let brand = Brand::default();
        let environment = ConfigSnapshot::capture_environment(
            &brand,
            &environment_keys().unwrap(),
            [Module::Hooks, Module::Memory]
                .map(|module| {
                    (
                        OsString::from(module.key().environment_variable(&brand)),
                        OsString::from("false"),
                    )
                })
                .into_iter()
                .chain(std::iter::once((
                    OsString::from(
                        ConfigKey::new("ai.cli")
                            .unwrap()
                            .environment_variable(&brand),
                    ),
                    OsString::from("custom/provider/copilot"),
                ))),
        )
        .unwrap();
        let snapshot = ConfigSnapshot::new(&brand, [environment]).unwrap();
        assert_eq!(
            snapshot
                .get::<String>(&ConfigKey::new("ai.cli").unwrap())
                .unwrap()
                .as_deref(),
            Some("custom/provider/copilot")
        );
        let modules = ModuleSettings::resolve(&snapshot).unwrap();
        assert!(!modules.enabled(Module::Hooks));
        assert!(!modules.enabled(Module::Memory));
        assert!(modules.enabled(Module::Ast));
    }

    #[test]
    fn daemon_global_policy_defaults_and_explicit_equal_value_keep_origin() {
        use graphit_core::brand::Brand;
        use graphit_hub::policy::LimitOrigin;
        let directory = tempfile::tempdir().unwrap();
        let installation = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(directory.path()),
        )
        .unwrap();
        let config = daemon_global_config(&installation, &[], Vec::new()).unwrap();
        let policy = HubResourcePolicy::resolve(&config).unwrap();
        for spec in RESOURCE_LIMITS {
            let actual = policy.limit(spec.setting);
            assert_eq!(actual.value, spec.default_value);
            assert_eq!(actual.origin, LimitOrigin::DistributionDefault);
        }
        let setting = ResourceSetting::RequestDeadlineMs.spec();
        let explicit = daemon_global_config(
            &installation,
            &[],
            vec![(
                ConfigKey::new(setting.key).unwrap(),
                serde_json::json!(setting.default_value),
            )],
        )
        .unwrap();
        let configured = HubResourcePolicy::resolve(&explicit)
            .unwrap()
            .limit(setting.setting);
        assert_eq!(configured.value, policy.limit(setting.setting).value);
        assert_eq!(
            configured.origin,
            LimitOrigin::Configuration(ConfigSource::Command)
        );
    }
}
