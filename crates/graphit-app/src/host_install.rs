//! Install Graphit's baseline for one agent: the AGENTS.md block (and the CLAUDE.md import),
//! the MCP entry, context hooks or plugins, and helper subagents where the Hub role
//! pipeline does not write them. Formats come from the agent registry.
use graphit_core::{
    brand::Brand,
    file_io::SnapshotContext,
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::agents::{
    HookEvent, HookFamily, NativeBinding, SubagentFormat,
    apply::{self, Report, State},
    files::{self, Context, HostFile, Role},
};
use graphit_runtime::{
    ManagedRole,
    instructions::InstructionLimits,
    policy_instructions::append_coordinator_mandates,
    role_instructions::{RoleAliases, render_role, role_templates},
};
use std::{
    io,
    num::{NonZeroU64, NonZeroUsize},
    path::PathBuf,
    time::Duration,
};

/// Files earlier Graphit versions wrote that the baseline replaces.
const LEGACY: &[&str] = &[
    ".opencode/plugins/graphit-runtime-context.js",
    ".cursor/rules/graphit-workflow.mdc",
];

pub(crate) struct Target<'a> {
    pub installation: &'a InstallationPaths,
    pub project: &'a ProjectPaths,
    pub binding: NativeBinding,
    pub timeout: Duration,
    /// Kimi Code's global configuration directory, for its global hooks.
    pub kimi_home: Option<PathBuf>,
}

fn states(target: &Target<'_>) -> io::Result<[State; 2]> {
    Ok([
        State::load(&target.project.brand_directory().join("hosts.json"))?,
        State::load(&target.installation.root().join("hosts.json"))?,
    ])
}
fn owners(target: &Target<'_>) -> [String; 2] {
    let agent = target.binding.as_str();
    [
        agent.to_owned(),
        format!("{agent}@{}", target.project.root().display()),
    ]
}

/// Install or refresh the agent's baseline. Unchanged files are not rewritten, so hosts
/// that re-approve changed hooks (Codex) ask only when the content changed.
pub(crate) fn sync(target: &Target<'_>, original: &SnapshotContext) -> io::Result<Report> {
    let files = render(target, original)?;
    let [mut project, mut global] = states(target)?;
    let [owner, global_owner] = owners(target);
    let report = apply::install(
        target.project.root(),
        target.project.brand().key(),
        [&owner, &global_owner],
        &files,
        &mut [&mut project, &mut global],
    )?;
    project.save()?;
    global.save()?;
    if target.binding != NativeBinding::KiroV3 {
        remove_legacy(target);
    }
    Ok(report)
}

/// Remove what this agent installed and no other installed agent still uses.
pub(crate) fn remove(target: &Target<'_>) -> io::Result<Report> {
    let [mut project, mut global] = states(target)?;
    let [owner, global_owner] = owners(target);
    let report = apply::remove(
        target.project.root(),
        target.project.brand().key(),
        [&owner, &global_owner],
        &mut [&mut project, &mut global],
    )?;
    project.save()?;
    global.save()?;
    Ok(report)
}

fn remove_legacy(target: &Target<'_>) {
    let root = target.project.root();
    let spec = target.binding.spec();
    let mut paths: Vec<PathBuf> = LEGACY.iter().map(|path| root.join(path)).collect();
    // The shared-document journal now only serves Kiro's profile.
    for file in [spec.mcp.file, spec.root] {
        if let Some(parent) = root.join(file).parent() {
            paths.push(parent.join(".graphit-shared-documents"));
        }
    }
    paths.push(root.join(spec.root).join(".graphit-shared-documents"));
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
    if let Some(home) = target
        .kimi_home
        .as_deref()
        .filter(|_| target.binding == NativeBinding::Kimi)
    {
        remove_kimi_global_mcp(home, target.project.brand().key());
    }
}

/// Earlier versions wrote Kimi's `graphit` server to the global `mcp.json`; the project
/// `.kimi-code/mcp.json` replaces it. Only an entry that runs Graphit's own `mcp` command is
/// removed, and the file only when nothing else is left in it.
fn remove_kimi_global_mcp(home: &std::path::Path, brand: &str) {
    let path = home.join("mcp.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut config) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(servers) = config
        .get_mut("mcpServers")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let ours = servers.get(brand).is_some_and(|entry| {
        let command = entry["command"].as_str().unwrap_or_default();
        let program = std::path::Path::new(command)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        program == brand
            && entry["args"]
                .as_array()
                .is_some_and(|args| args.first().and_then(|a| a.as_str()) == Some("mcp"))
    });
    if !ours {
        return;
    }
    servers.remove(brand);
    let empty = servers.is_empty() && config.as_object().is_some_and(|object| object.len() == 1);
    let _ = if empty {
        std::fs::remove_file(&path)
    } else {
        serde_json::to_string_pretty(&config)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&path, text + "\n"))
    };
}

fn render(target: &Target<'_>, original: &SnapshotContext) -> io::Result<Vec<HostFile>> {
    let brand = target.project.brand();
    let spec = target.binding.spec();
    // Global hooks serve every project: they select the project from the hook's cwd.
    let global_hooks = matches!(spec.hooks.family, HookFamily::KimiToml { .. });
    let hook_argv = |event: HookEvent| -> Vec<String> {
        crate::project_hook_install::client::native_invocation(
            target.installation,
            (!global_hooks).then_some(target.project),
            target.binding,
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
    let roles = if spec.subagents.dir.is_some() && spec.subagents.format != SubagentFormat::Hub {
        roles(brand, original)?
    } else {
        Vec::new()
    };
    let mcp_args = ["mcp".to_owned(), "--stdio".to_owned()];
    let env_vars =
        crate::project_hook_install::client::mcp_environment_variables(brand, target.binding)?;
    let mandates = mandates(brand, original)?;
    let context = Context {
        brand: brand.key(),
        mcp_command: brand.binary_name(),
        mcp_args: &mcp_args,
        mcp_env_vars: &env_vars,
        hook_argv: &hook_argv,
        mandates: &mandates,
        roles: &roles,
        timeout_secs: target.timeout.as_secs().max(1),
        kimi_home: target.kimi_home.clone(),
        claude_import: files::claude_import_target(target.project.root(), brand.key()),
    };
    Ok(files::render(spec, &context))
}

fn limits() -> InstructionLimits {
    let n = |value| NonZeroUsize::new(value).expect("nonzero");
    InstructionLimits {
        max_templates: n(64),
        max_template_bytes: n(1 << 20),
        max_values: n(4096),
        max_variable_bytes: n(1 << 16),
        max_output_bytes: n(1 << 20),
        fuel: NonZeroU64::new(1 << 20).expect("nonzero"),
        recursion: n(64),
    }
}

/// The managed AGENTS.md block: the coordinator mandates and module routing.
pub(crate) fn mandates(brand: &Brand, original: &SnapshotContext) -> io::Result<String> {
    let name = brand.key();
    let header = format!(
        "# {name}\n\nThis project uses {name} through the `{name}` MCP server and the `{name}-*` skills. `{name} sync` manages this block; edit outside it.\n\nWhen this session received no {name} context at start (hosts without context hooks), begin each task by recalling project memory and the current task session with the {name} tools before other work.\n"
    );
    append_coordinator_mandates(header, brand, limits(), original).map_err(io::Error::other)
}

/// The MCP `initialize` instructions: the same mandates for any MCP client, local or web,
/// which may have no hooks, skills or instruction files. The bottom of the fallback chain.
pub(crate) fn mcp_instructions(brand: &Brand) -> io::Result<String> {
    let name = brand.key();
    let tool = |parts: &[&str]| brand.mcp_tool_name(parts);
    let header = format!(
        "# {name}\n\n{name} gives you the project's code graph (AST), documentation (Knowledge), durable memory, task sessions and Hub artifacts through these tools. No hooks, skills or instruction files are needed.\n\nFirst, in every session and before other work: call `{projects}` to see the selected project, then `{memory}` to recall project memory and `{task}` to find the open task session. Call `{skill}` to read a module's full guide when a task needs it.\n",
        projects = tool(&["projects"])?,
        memory = tool(&["memory", "search"])?,
        task = tool(&["task", "find"])?,
        skill = tool(&["module", "skill"])?,
    );
    let original = SnapshotContext::new(
        std::time::Instant::now() + Duration::from_secs(10),
        graphit_core::file_lock::Cancellation::default(),
    );
    append_coordinator_mandates(header, brand, limits(), &original)
        .map(|text| text + &crate::feature_prompts::summary(brand))
        .map_err(io::Error::other)
}

/// Graphit's helper roles rendered from the compiled role templates.
pub(crate) fn roles(brand: &Brand, original: &SnapshotContext) -> io::Result<Vec<Role>> {
    let module_skill = brand.mcp_tool_name(&["module", "skill"])?;
    [
        ManagedRole::Scout,
        ManagedRole::Tracker,
        ManagedRole::Scribe,
    ]
    .into_iter()
    .map(|role| {
        let skills = role
            .modules()
            .iter()
            .map(|module| brand.skill_name(module))
            .collect::<io::Result<Vec<_>>>()?;
        let skills: Vec<&str> = skills.iter().map(String::as_str).collect();
        let rendered = render_role(
            role,
            brand,
            role_templates(role).candidates(),
            RoleAliases {
                module_skill: &module_skill,
                skills: &skills,
            },
            limits(),
            original,
        )
        .map_err(io::Error::other)?;
        Ok(Role {
            name: rendered.name().to_owned(),
            description: rendered.summary().to_owned(),
            body: rendered.body().to_owned(),
            read_only: role.read_only(),
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legacy_global_kimi_entry_is_removed_and_others_are_kept() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("mcp.json");
        let graphit =
            serde_json::json!({"command": "/usr/local/bin/graphit", "args": ["mcp", "--stdio"]});
        let other = serde_json::json!({"command": "other", "args": []});
        std::fs::write(
            &path,
            serde_json::json!({"mcpServers": {"graphit": graphit, "other": other}}).to_string(),
        )
        .unwrap();
        remove_kimi_global_mcp(home.path(), "graphit");
        let kept: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(kept, serde_json::json!({"mcpServers": {"other": other}}));
        // A user's own `graphit` entry that does not run Graphit's MCP command stays.
        std::fs::write(
            &path,
            serde_json::json!({"mcpServers": {"graphit": other}}).to_string(),
        )
        .unwrap();
        remove_kimi_global_mcp(home.path(), "graphit");
        assert!(std::fs::read_to_string(&path).unwrap().contains("other"));
        std::fs::write(
            &path,
            serde_json::json!({"mcpServers": {"graphit": graphit}}).to_string(),
        )
        .unwrap();
        remove_kimi_global_mcp(home.path(), "graphit");
        assert!(!path.exists());
        remove_kimi_global_mcp(home.path(), "graphit");
    }

    #[test]
    fn mcp_instructions_lead_with_the_first_step_and_carry_the_mandates() {
        let brand = Brand::default();
        let text = mcp_instructions(&brand).unwrap();
        // ChatGPT shows the first 512 characters as the summary: the first step must fit.
        let head: String = text.chars().take(512).collect();
        assert!(head.contains("First, in every session"), "{head}");
        assert!(head.contains(&brand.mcp_tool_name(&["memory", "search"]).unwrap()));
        assert!(text.contains("Use the connected MCP tools for every Graphit operation"));
        for tag in ["task_rule", "mem_rule", "ast_rule", "hub_rule", "doc_rule"] {
            assert!(text.contains(&format!("<{tag}>")), "{tag}");
        }
        let original = SnapshotContext::new(
            std::time::Instant::now() + Duration::from_secs(10),
            graphit_core::file_lock::Cancellation::default(),
        );
        let block = mandates(&brand, &original).unwrap();
        assert!(block.contains("<task_rule>"));
    }
}
