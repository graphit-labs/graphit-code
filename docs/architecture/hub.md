# Hub

The Hub (`crates/graphit-hub`, publication/installation entry points in `graphit-app`) moves
reusable agent material between projects and machines:

- **File artifacts** — skills, commands, workflows, agents, rules, MCP configs, powers —
  projected into each agent host's expected directory.
- **Native artifacts** — indexed AST and Knowledge contexts (and language profiles) that other
  projects can query in place without re-indexing the source.

## Artifact types

`ArtifactType` (`source.rs`): `skill`, `command`, `workflow`, `agent`, `rule`, `mcp`, `ast`,
`knowledge`, `language`, `power`. Models are not Hub artifacts (see [AI](ai.md#local-models)).

## Host adapters

`adapter.rs` / `native/binding.rs` describe where each agent host expects its files:

| Host (binding) | Project root | Skills / agents / commands | MCP config | Hooks |
|---|---|---|---|---|
| Claude Code (`claude`) | `.claude` | `skills/`, `agents/*.md`, `commands/` | `.mcp.json` | `.claude/settings.json` |
| Codex (`codex`) | `.codex` (skills in `.agents/`) | `agents/*.toml` | `.codex/config.toml` (`mcp_servers`) | `.codex/hooks.json` |
| Cursor (`cursor`) | `.cursor` | `skills/`, `agents/`, `commands/` | `.cursor/mcp.json` | `.cursor/hooks.json` |
| Antigravity (`antigravity`) | `.agents` | `skills/`, `agents/`, `workflows/` | `.agents/mcp_config.json` | `.agents/hooks.json` |
| Kiro (`kiro-v3`) | `.kiro` | `skills/`, `agents/`, `hooks/` | `.kiro/settings/mcp.json` | Kiro hooks |
| OpenCode (`opencode`) | `.opencode` | `skills/`, `agents/`, `commands/` | `opencode.json[c]` (`mcp`) | OpenCode plugin |
| Qwen (`qwen`) | `.qwen` | `skills/`, `agents/`, `commands/` | `.qwen/settings.json` | `.qwen/settings.json` |
| Kimi (`kimi`) | `.kimi-code` | `skills/`, `agents/` | global config | — |

Projection (`projection.rs`): skill → `<root>/skills/<name>/`; command/workflow →
`<root>/<commands>/<name>.md` (canonical `COMMAND.md`); agent → `<root>/agents/<name>.md|.toml`
(canonical `AGENT.md`); rule → dynamic rule (`RULE.md`); `ast`/`knowledge`/`language` →
native installation. Shared JSON/TOML configs are edited in place with compare-and-swap
(`native/shared_document*`), preserving unrelated user keys.

## Installation

Installation targets (`installation.rs`): `SharedAdapter{adapter}` (project files for a host),
`NativeBinding{binding}` (host-specific, e.g. agents), `GlobalCache` (installation-wide cache),
`GlobalNative` (installation-wide `ast`/`knowledge`/`language`).

The per-project registry `<global>/projects/<id>/hub.json` (`registry.rs`):

```text
{ format, brand, scope: Project{project_id} | Global{installation_id},
  agents: [NativeBinding],
  artifacts: { <type>: { <id>: [ { consumer, installations: [
      { target, original_source, alias?, display?, entry_name?,
        backend: Physical{mode, destination, ...} | DynamicContext | GlobalCache | Native
               | RemoteNative{provider_name, bucket, region, endpoint?, prefix, root_digest},
        payload: Original | Derived{source_policy, source_fingerprint, original_selection} } ] } ] } } }
```

Files written into the checkout are also recorded in the [artifact store](core-and-filesystem.md#artifact-store)
with their content hash, so updates detect and preserve user modifications.

`graphit sync` reconciles installed versions and Graphit's own bundled material (module skills,
Coordinator agent, hooks, MCP registration) for the selected hosts; it does not fetch new remote
versions. `graphit hub update` does. Agent selection (`selection.rs`) comes from a flag,
configuration, existing membership, or a default.

## Native packages

`native_package/`. A native package is a ZIP whose first entry is an uncompressed
`package.json` (`{"format":"graphit-native-package","v":1,"kind":"ast"|"knowledge"}`), followed
by the payload:

- AST: `graph.icebug/` (Icebug manifest + shards), `source.lance`, `corpus.lance`.
- Knowledge: the `index.lance` dataset (text + vectors).

`graphit package export|install|inspect` and `graphit ast export` / `knowledge export` produce
and consume them. Installed contexts are read in place by `imported_graph.rs`,
`imported_source.rs` and `imported_knowledge.rs`, selected by registry + artifact id + version
(+ optional alias).

## Remote layout

Remote publication writes to the S3 bucket authorized by the active provider
(`remote_storage.rs`, `project_metadata.rs`, `graphit-app/src/native_publication.rs`,
`file_publication.rs`):

```text
v1/projects/<ulid>/registry/<type>/<b64url(id)>.json                 catalogue: all versions of one artifact
v1/projects/<ulid>/artifacts/<type>/<b64url(id)>/<b64url(version)>/<sha256>/   immutable release
    payload.zip                       (file artifacts)
    native.json, graph/, source.lance/, corpus.lance/ | index.lance/   (native artifacts)
v1/projects/<ulid>/artifacts/staging/<ulid>                          upload staging
v1/projects/<ulid>/hub/metadata/project.json                         project metadata
```

Publication: multipart upload to staging → copy to the release prefix with create-only puts →
conditional catalogue update (`If-Match` ETag, or create-if-absent). A release prefix is never
overwritten. Readers (`remote_metadata.rs`, `remote_version.rs`) validate the catalogue and select
versions; remote native contexts are mounted without download (`remote_native.rs`, range reads).

## Limits

`policy.rs::HubResourcePolicy::resolve(config)` centralizes size/count/time limits and the
request context (deadline, cancellation) used by Hub and by most other crates for bounded IO.
