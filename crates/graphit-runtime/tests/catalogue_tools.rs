//! Every tool a template names must exist in the agent catalogue.
use graphit_core::{brand::Brand, file_io::SnapshotContext, file_lock::Cancellation};
use graphit_runtime::{
    AGENT_TOOLS, InstructionModule, ManagedRole, compose_role,
    instructions::{
        CapturedInstruction, InstructionLimits, InstructionValue, InstructionVariable,
        render_instruction,
    },
    policy_instructions::append_coordinator_mandates,
    skill_instructions::skill_templates,
};
use std::{
    fs,
    num::{NonZeroU64, NonZeroUsize},
    path::Path,
    time::{Duration, Instant},
};

fn request() -> SnapshotContext {
    SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    )
}
fn limits() -> InstructionLimits {
    InstructionLimits {
        max_templates: NonZeroUsize::new(32).unwrap(),
        max_template_bytes: NonZeroUsize::new(262144).unwrap(),
        max_values: NonZeroUsize::new(256).unwrap(),
        max_variable_bytes: NonZeroUsize::new(65536).unwrap(),
        max_output_bytes: NonZeroUsize::new(262144).unwrap(),
        fuel: NonZeroU64::new(1_000_000).unwrap(),
        recursion: NonZeroUsize::new(32).unwrap(),
    }
}

/// The names following `prefix` in `text`, up to the first character outside `[a-z_]`.
fn names_after<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    text.match_indices(prefix)
        .filter(|(at, _)| {
            !text[..*at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(|(at, _)| {
            let rest = &text[at + prefix.len()..];
            let end = rest
                .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
                .unwrap_or(rest.len());
            rest[..end].trim_end_matches('_')
        })
        .collect()
}

fn markdown_files(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push((
                path.display().to_string(),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

#[test]
fn every_template_placeholder_names_a_catalogue_tool() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let mut files = Vec::new();
    markdown_files(&root, &mut files);
    assert!(
        files.len() > 50,
        "templates not found under {}",
        root.display()
    );
    for (path, text) in &files {
        for name in names_after(text, "mcp_tool_") {
            assert!(AGENT_TOOLS.contains(&name), "{path}: mcp_tool_{name}");
        }
    }
}

fn check_rendered(what: &str, text: &str) {
    for name in names_after(text, "graphit_") {
        assert!(AGENT_TOOLS.contains(&name), "{what}: graphit_{name}");
    }
}

#[test]
fn rendered_skills_mandates_and_roles_name_only_catalogue_tools() {
    let brand = Brand::default();
    let original = request();
    for module in InstructionModule::ALL {
        let set = skill_templates(module);
        let mut slots = Vec::new();
        for candidate in set.candidates() {
            for name in names_after(candidate.markdown, "mcp_tool_") {
                let parts: Vec<_> = name.split('_').collect();
                slots.push((
                    format!("mcp_tool_{name}"),
                    brand.mcp_tool_name(&parts).unwrap(),
                ));
            }
            for name in names_after(candidate.markdown, "skill_name_") {
                slots.push((
                    format!("skill_name_{name}"),
                    brand.skill_name(name).unwrap(),
                ));
            }
        }
        slots.sort();
        slots.dedup();
        let mut variables: Vec<_> = slots
            .iter()
            .map(|(name, value)| InstructionVariable {
                name,
                value: InstructionValue::Text(value),
            })
            .collect();
        for (name, value) in [
            ("brand", brand.key()),
            ("brand_display", brand.key()),
            ("docs_dir", "docs"),
        ] {
            variables.push(InstructionVariable {
                name,
                value: InstructionValue::Text(value),
            });
        }
        let entries = std::iter::once(set.body_entry())
            .chain(set.references().iter().map(|reference| reference.entry));
        for entry in entries {
            let candidates: Vec<_> = set
                .candidates()
                .iter()
                .map(|c| CapturedInstruction {
                    name: c.name,
                    origin: c.origin,
                    markdown: c.markdown,
                })
                .collect();
            let body = render_instruction(entry, &candidates, &variables, limits(), &original)
                .unwrap()
                .into_body();
            check_rendered(entry, &body);
        }
    }
    let mandates = append_coordinator_mandates(String::new(), &brand, limits(), &original).unwrap();
    check_rendered("coordinator mandates", &mandates);
    for role in [
        ManagedRole::Scout,
        ManagedRole::Tracker,
        ManagedRole::Scribe,
    ] {
        let composed = compose_role(role, &brand, &original).unwrap();
        check_rendered(composed.name(), composed.body());
    }
}

#[test]
fn the_check_rejects_a_deleted_tool_name() {
    assert_eq!(
        names_after("use `graphit_task_session_create`", "graphit_"),
        ["task_session_create"]
    );
    assert!(!AGENT_TOOLS.contains(&"task_session_create"));
    assert_eq!(
        names_after("x{{ mcp_tool_wiki_source }}", "mcp_tool_"),
        ["wiki_source"]
    );
}
