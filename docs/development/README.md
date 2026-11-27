# Development

How to build, test and change Graphit. For how the system works, start with the
[architecture overview](../architecture/README.md).

## Repository layout

```text
crates/          Rust workspace (see the crate map in the architecture overview)
ui/              React app; built output is committed to crates/graphit-app/assets/ui/
templates/       agent instruction templates compiled into the binary
xtask/           build wrapper, test runner, source safety audit
scripts/         UI build, release packaging, packaging tests, browser/E2E helpers
docs/            user guides, reference, architecture, development, design system, site/
.github/         CI, release and Pages workflows
```

## Prerequisites

| Tool | Version / notes |
|---|---|
| Rust | 1.98.0 via `rust-toolchain.toml` (clippy, rustfmt); edition 2024 |
| C/C++ | Linux: GCC 13 or Clang; macOS: Xcode CLT; Windows: MSVC 2022 |
| CMake, Ninja (Windows) | Ladybug, ANTLR runtime and llama.cpp builds |
| LLVM tools | `llvm-ar`, `llvm-ranlib`, `llvm-nm`, `llvm-objcopy` for the Ladybug archive |
| protoc | Protobuf compiler |
| OpenSSL dev, pkg-config | Linux `libssl-dev`; macOS `openssl@3`; Windows vcpkg `openssl:x64-windows` |
| Node 22 | only for UI work and packaging scripts |
| cargo-nextest 0.9.151 | `cargo xtask tests` |
| Git ≥ 2.54 | config-based hooks |
| Docker | optional, for compiler-aware SCIP indexers |

Linux CI installs: `gcc-13 g++-13 cmake clang llvm libclang-dev libssl-dev pkg-config
protobuf-compiler libprotobuf-dev patchelf`.

## Build

Always build through **`cargo xtask`**. The wrapper prepares the native Ladybug engine before
Cargo runs and passes the right include/library paths and compiler to the crates that need them
(see [native dependencies](native-dependencies.md)). Plain `cargo build` of `graphit-ast` or
`graphit-app` fails with a message pointing to xtask.

```sh
make build                 # cargo xtask cargo build --locked -p graphit-app -p graphit-daemon \
                           #   --bin graphit --bin graphit-model-server
make run ARGS="--version"  # run the debug binary with target/debug on PATH
make check                 # cargo xtask cargo check --locked --workspace
make release               # release build + scripts/package-release.sh into .build/dist
make install               # release + install.sh into ~/.local/bin
```

`cargo xtask` subcommands (`xtask/src/main.rs`):

| Command | Does |
|---|---|
| `cargo xtask cargo <build\|check\|clippy\|test\|rustc\|nextest run\|list> ...` | run Cargo with the native environment prepared |
| `cargo xtask native [--target] [--offline]` | prepare Ladybug only |
| `cargo xtask check` | source safety audit + `cargo fmt --check` |
| `cargo xtask safety` | source safety audit only |
| `cargo xtask tests` | full test suite (nextest + doctests) |
| `cargo xtask test <label>...` | selected registered test targets |
| `cargo xtask gate` | check + clippy (`-D warnings`) + tests |
| `cargo xtask qualify` | Linux real-model and Broker/S3 journeys (see [Testing](testing.md#real-model-and-broker-tests)) |

Build profiles: dev/test have `debug = 0`; release uses thin LTO, `codegen-units = 1` (16 for
`graphit-app`) and stripped symbols. The workspace forbids `unsafe_code`; the few required unsafe
calls live in `graphit-fs`/`graphit-core`/`graphit-process` and are checked by
`xtask/src/safety.rs` (exact allow-list of private functions).

Build-time variables: `GRAPHIT_BUILD_BRAND` (default `graphit`) and `GRAPHIT_BUILD_VERSION`
(default `dev`) are compiled in by `crates/graphit-app/build.rs`. The CUDA build uses
`--features graphit-app/cuda`.

## Test

```sh
make test                  # cargo xtask tests
make test TEST=<label>     # cargo xtask test <label>
cargo xtask cargo test -p graphit-records --test task_store
make ui-test ui-lint       # Vitest, ESLint
make native-test           # packaging script tests
```

Details, fixtures and test environment variables: [Testing](testing.md).

## Lint and format

```sh
cargo fmt --all
make clippy                # cargo xtask cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
make ui-lint
```

Clippy allows `too_many_arguments` and `type_complexity`; everything else is denied in CI.

## Git hooks

The repository's own hooks are declared in `.graphit/project.json` (`githooks`) and run by
`graphit git hook <event>` once you have run `graphit git install` in your clone:

- **pre-commit** — `git diff --cached --check`, `actionlint`, `cargo xtask check`.
- **pre-push** — `cargo xtask check`, workspace clippy, and a set of focused test filters
  (CLI, Task server, records, runtime templates, integration subsets, packaging, UI wiki tests).

## UI development

```sh
npm --prefix ui ci
GRAPHIT_MCP__PORT=8100 graphit daemon foreground   # daemon on the port the dev proxy expects
make ui-dev                                         # Vite on :5173, proxies /api to :8100
make ui                                             # rebuild and copy assets into graphit-app
```

Commit the regenerated `crates/graphit-app/assets/ui/*` with any UI change; CI checks they match.
See [UI architecture](../architecture/ui.md) and the [design system](../specs/design_system.md).

## CI

`.github/workflows/ci.yml` (push to main/develop/feature branches, PRs, manual):

| Job | Platforms | Runs |
|---|---|---|
| `rust-contracts` | Ubuntu 22.04, macOS 15, Windows 2022 | OpenCode plugin test, `xtask check`, `xtask native`, clippy, `xtask cargo test --no-run`, `xtask tests` |
| `ui-build` | Ubuntu | `npm ci`, UI build + committed-asset diff, lint, tests |
| `native-packaging` | Ubuntu | shellcheck on install/package scripts, packaging script tests |
| `workflow-lint` | Ubuntu | actionlint |
| `core-fs` (manual) | all | tests for `graphit-core`, `graphit-fs`, `graphit-process` |

Caches cover Cargo sources, `target/native/ladybug`, `target/debug` dependency artifacts and
vcpkg. `release.yml` and `pages.yml` are described in
[release packaging](native-runtime-packaging.md#release-workflow).

## Common changes

| Change | Where to start |
|---|---|
| New CLI command, MCP tool or HTTP route | [Servers and CLI](../architecture/servers-and-cli.md#adding-things) |
| New language or parser | [AST pipeline](../architecture/ast-pipeline.md#extension-points) |
| New agent CLI provider | [AI](../architecture/ai.md#completion-through-agent-clis) |
| New embedding/rerank provider | `graphit-ai/src/direct_embedding.rs` / `direct_native_rerank.rs`, `graphit-auth` `AiService` |
| New agent host | `graphit-hub/src/adapter.rs`, `native/binding.rs`, `graphit-runtime/src/output.rs` ([Hub](../architecture/hub.md#host-adapters)) |
| Instruction text | `templates/agent-instructions/` ([Runtime](../architecture/runtime-and-agents.md)) |
| Config key | `graphit-core/src/config/`, then document it in [configuration keys](../reference/configuration-keys.md) |
| Dependency bump with native code | [native dependencies](native-dependencies.md) |
