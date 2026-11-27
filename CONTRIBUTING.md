# Contributing to Graphit Code

Graphit is a Rust workspace (CLI, daemon, storage, parsers) with an embedded React UI. Keep
changes focused, and keep the CLI, MCP tools, UI and documentation consistent when a feature
appears in more than one of them.

## Prerequisites

| Tool | Version |
|---|---|
| Rust | toolchain pinned in `rust-toolchain.toml` (with Clippy and rustfmt) |
| Node.js | 22+ (only for UI work) |
| Make, CMake, `pkg-config`, Protobuf compiler, C/C++20 compiler | current; GCC/libstdc++ 13+ on Linux |
| Git | 2.54+ |

Clone [graphit-broker](https://github.com/graphit-labs/graphit-broker) next to `graphit-code`; the
workspace uses a shared crate from it.

## Build and run

```bash
git clone https://github.com/<you>/graphit-code.git
git clone https://github.com/graphit-labs/graphit-broker.git
cd graphit-code
make build
make run ARGS="--help"
graphit git install        # repository pre-commit and pre-push checks
```

UI development:

```bash
cd ui && npm ci && npm run dev
```

After UI changes, run `make ui` from the root and commit the regenerated assets under
`crates/graphit-app/assets/ui/` with the source.

## Repository map

| Path | Contents |
|---|---|
| `crates/graphit-app/` | `graphit` CLI, MCP, HTTP and UI serving |
| `crates/graphit-core/`, `crates/graphit-fs/` | configuration, identity, filesystem |
| `crates/graphit-data/`, `crates/graphit-ast/` | storage, parsing, code graph, retrieval |
| `crates/graphit-knowledge/` | documentation wiki |
| `crates/graphit-records/` | Memory, Task, Dream |
| `crates/graphit-hub/`, `crates/graphit-auth/` | Hub artifacts, agent adapters, authentication |
| `crates/graphit-daemon/` | daemon, watchers, `graphit-model-server` |
| `crates/graphit-ai/`, `crates/graphit-runtime/`, `crates/graphit-process/` | models, agent instructions, process execution |
| `ui/` | React Observatory |
| `xtask/`, `scripts/` | checks, packaging |
| `docs/guides/`, `docs/reference/` | user documentation |
| `docs/architecture/`, `docs/specs/`, `docs/development/` | technical documentation |

## Test

```bash
make test TEST=graphit-ast/source_ranges   # one suite while iterating
make fmt-check
cargo fetch --locked && cargo --offline xtask gate   # full Rust checks, as in CI
make ui-lint && make ui-test                 # UI changes
```

CI runs the Rust checks on Linux, macOS and Windows plus the UI checks. More on test selectors,
native packaging and releases: [development docs](docs/development/README.md).

## Documentation

Documentation is in English. When a command, setting, default or behavior visible to users
changes, update the matching page in `docs/guides/` or `docs/reference/` (and the README if it
appears there) in the same pull request.

## Pull requests

Open a focused pull request against `main`. Describe what changes for the user, how you tested it,
and any configuration, security or documentation impact. Add screenshots for visible UI changes.
Conventional Commit prefixes (`feat`, `fix`, `docs`, …) are welcome.

Questions and design discussion:
[GitHub Discussions](https://github.com/graphit-labs/graphit-code/discussions). Bugs and proposals:
the repository's issue forms.
