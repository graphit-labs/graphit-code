use super::*;
use std::collections::HashSet;

#[test]
fn every_agent_is_declared_once_with_consistent_names() {
    let mut names = HashSet::new();
    for binding in NativeBinding::ALL {
        let spec = binding.spec();
        assert_eq!(spec.binding, binding);
        assert!(names.insert(binding.as_str()));
        assert_eq!(binding.as_str().parse(), Ok(binding));
        assert_eq!(binding.adapter().binding(), binding);
        assert_eq!(binding.adapter().as_str().parse(), Ok(binding.adapter()));
        let json = serde_json::to_value(binding).unwrap();
        assert_eq!(json, binding.as_str());
        for name in spec.executables {
            assert_eq!(NativeBinding::for_executable(name), Some(binding));
        }
        if spec.tier == Tier::Instructions {
            assert_eq!(spec.hooks.family, HookFamily::None, "{binding}");
        }
    }
    assert_eq!(NativeBinding::ALL.len(), 27);
}

#[test]
fn current_and_executable_names_parse() {
    for (name, binding) in [
        ("kiro-v3", NativeBinding::KiroV3),
        ("agy", NativeBinding::Antigravity),
        ("CODEX", NativeBinding::Codex),
    ] {
        assert_eq!(name.parse(), Ok(binding));
    }
    assert_eq!(NativeBinding::KiroV3.adapter().as_str(), "kiro");
    for removed in [
        "kiro",
        "claude-code",
        "cursor-agent",
        "gemini",
        "windsurf",
        "roo",
        "continue",
        "aider",
        "",
    ] {
        assert!(removed.parse::<NativeBinding>().is_err());
    }
}

#[test]
fn hook_events_are_unique_and_injecting_hooks_name_a_native_event() {
    for binding in NativeBinding::ALL {
        let spec = binding.spec();
        let mut seen = HashSet::new();
        for hook in spec.hooks.events {
            assert!(seen.insert(hook.event), "{binding} {:?}", hook.event);
            assert!(!hook.native.is_empty());
            assert_eq!(hook.event.native_name(binding), Ok(hook.native));
            assert_eq!(hook.event.accepts_context(binding), Ok(hook.wire.injects()));
        }
        if spec.hooks.family == HookFamily::None {
            assert!(spec.hooks.events.is_empty(), "{binding}");
        }
        // Agents with hooks inject context through at least one event, or say why not.
        if !spec.hooks.events.iter().any(|hook| hook.wire.injects()) {
            assert!(
                spec.limits.iter().any(|limit| limit.contains("AGENTS.md")),
                "{binding} needs the AGENTS.md fallback documented"
            );
        }
    }
    assert!(HookEvent::SessionStart.native_name(NativeBinding::Copilot) == Ok("sessionStart"));
    assert!(
        HookEvent::UserPromptSubmit
            .native_name(NativeBinding::Copilot)
            .is_err()
    );
}

#[test]
fn subagents_without_mcp_and_shared_skills_follow_the_vendor_limits() {
    for binding in [NativeBinding::Cline, NativeBinding::Vibe] {
        assert!(!binding.spec().subagents.mcp, "{binding}");
    }
    // Codex subagents inherit the parent session's MCP servers.
    assert!(NativeBinding::Codex.spec().subagents.mcp);
    for binding in NativeBinding::ALL {
        let spec = binding.spec();
        if spec.skills == Some(".agents/skills") {
            assert_eq!(
                binding.skill_adapter(),
                NativeBinding::Antigravity.adapter()
            );
        }
    }
    assert_eq!(
        NativeBinding::Claude.skill_path("graphit-ast"),
        ".claude/skills/graphit-ast/SKILL.md"
    );
    assert_eq!(
        NativeBinding::Codex.skill_path("graphit-ast"),
        ".agents/skills/graphit-ast/SKILL.md"
    );
    assert_eq!(
        NativeBinding::Codex.agent_path("graphit-scout"),
        ".codex/agents/graphit-scout.toml"
    );
    assert_eq!(NativeBinding::KiroV3.adapter().layout().commands, None);
}

#[test]
fn the_integration_guide_lists_every_agent() {
    let guide = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/guides/agents-integration.md"),
    )
    .unwrap();
    for binding in NativeBinding::ALL {
        assert!(
            guide.contains(&format!("| `{}` |", binding.as_str())),
            "{binding} missing from the guide"
        );
    }
}

#[test]
fn hub_role_agents_are_exactly_the_hub_subagent_formats() {
    let hub: Vec<_> = NativeBinding::ALL
        .into_iter()
        .filter(|binding| binding.spec().subagents.format == SubagentFormat::Hub)
        .collect();
    assert_eq!(hub, NativeBinding::HUB_ROLE_AGENTS);
}

#[test]
fn driver_capability_names_the_agents_that_can_run_headless() {
    assert!(NativeBinding::Claude.has_driver());
    assert!(NativeBinding::Copilot.has_driver());
    assert!(!NativeBinding::Zed.has_driver());
    assert!(NativeBinding::with_driver().all(NativeBinding::has_driver));
    assert!(NativeBinding::with_driver().count() >= 15);
}

#[test]
fn credentials_agents_take_are_known_and_replace_the_servers() {
    for binding in NativeBinding::ALL {
        let support = binding.spec().driver.keys;
        let mut seen = HashSet::new();
        for accepts in support.accepts {
            let provider = AI_PROVIDERS
                .iter()
                .find(|provider| provider.id == accepts.provider)
                .unwrap_or_else(|| panic!("{binding:?}: {}", accepts.provider));
            assert!(seen.insert((accepts.provider, accepts.kind)), "{binding:?}");
            assert!(
                binding.has_driver(),
                "{binding:?} takes credentials but cannot run"
            );
            match accepts.takes {
                Takes::ProviderVariables => assert!(!provider.variables.is_empty()),
                // The server's own value of the variable never reaches a person's run.
                Takes::Variable(name) => assert!(server_credential(name), "{name}"),
                Takes::File {
                    directory, name, ..
                } => {
                    assert!(!directory.is_empty() && !name.contains('/'));
                    assert_eq!(accepts.kind, CredentialKind::AuthFile);
                }
            }
            assert_eq!(
                support.takes(accepts.provider, accepts.kind),
                Some(accepts.takes)
            );
        }
        if let StoredLogin::Json(_) = support.login {
            assert!(
                support
                    .accepts
                    .iter()
                    .all(|a| a.kind == CredentialKind::ApiKey)
            );
        }
    }
    for provider in AI_PROVIDERS {
        assert!(
            provider
                .variables
                .iter()
                .all(|name| server_credential(name))
        );
    }
    for kind in [
        CredentialKind::ApiKey,
        CredentialKind::SubscriptionToken,
        CredentialKind::AuthFile,
    ] {
        assert_eq!(CredentialKind::parse(kind.as_str()), Some(kind));
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
    }
    assert_eq!(CredentialKind::parse("password"), None);
    let claude = NativeBinding::Claude.spec().driver.keys;
    assert_eq!(
        claude.takes("anthropic", CredentialKind::SubscriptionToken),
        Some(Takes::Variable("CLAUDE_CODE_OAUTH_TOKEN"))
    );
    assert!(server_credential("CLAUDE_CODE_OAUTH_TOKEN"));
}
