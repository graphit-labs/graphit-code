# Development

How to build, test and change Graphit. For how the system fits together, start with the
[architecture overview](../architecture/README.md).

## Repository layout

```text
crates/      Rust workspace (crate map in the architecture overview)
ui/          React app; its build is committed to crates/graphit-app/assets/ui/
templates/   agent instruction templates compiled into the binary
xtask/       build wrapper, test runner, source safety audit
scripts/     UI build, release packaging, packaging tests, browser/E2E helpers
docs/        guides, reference, architecture, development, design system, site/
```

## Prerequisites

| Tool | Notes |
|---|---|
| Rust | pinned in `rust-toolchain.toml` (with clippy, rustfmt) |
| C/C++ | Linux GCC 13 or Clang; macOS Xcode CLT; Windows MSVC 2022 |
| CMake, LLVM tools, protoc | native builds (Ladybug, ANTLR, llama.cpp) |
| OpenSSL dev, pkg-config | Linux `libssl-dev`; macOS `openssl@3`; Windows vcpkg |
| Node 22 | UI work and packaging scripts only |
| cargo-nextest | `cargo xtask tests` |
| Git ≥ 2.54 | config-based hooks |
| Docker | optional, for SCIP indexers |

## Build

Always build through **`cargo xtask`**: it prepares the native Ladybug engine and passes the right
paths and compiler to Cargo ([native dependencies](native-dependencies.md)). Plain `cargo build` of
`graphit-ast` or `graphit-app` fails with a message pointing to xtask.

```sh
make build                 # debug graphit + graphit-model-server
make run ARGS="--version"  # run the debug binary
make check                 # cargo xtask cargo check --locked --workspace
make release               # release build + package into .build/dist
make install               # release + install into ~/.local/bin
```

| `cargo xtask …` | Does |
|---|---|
| `cargo <build\|check\|clippy\|test\|nextest run\|…> …` | run Cargo with native dependencies prepared |
| `vulkan <build\|…\|nextest run> …` | the same, inside the Vulkan SDK container (`docker/vulkan`), with `/dev/dri` and software Vulkan for tests |
| `native` | prepare Ladybug only |
| `check` | source safety audit + `cargo fmt --check` |
| `tests` | full test suite (nextest + doctests) |
| `test <label>…` | registered focused suites |
| `gate` | check + clippy (`-D warnings`) + tests |
| `qualify` | Linux real-model and Broker/S3 journeys ([Testing](testing.md)) |

The workspace forbids `unsafe_code`; the few required unsafe calls are in `graphit-fs` and
`graphit-core` and are allow-listed by `xtask/src/safety.rs`.
`GRAPHIT_BUILD_BRAND` and `GRAPHIT_BUILD_VERSION` are compiled in by `graphit-app/build.rs`;
Linux and Windows releases add `--features graphit-app/vulkan`.

The Vulkan feature needs the LunarG Vulkan SDK (glslc, headers, SPIRV-Headers). Hosts without it
build through the container, which needs only Docker; output goes to `target/vulkan`. Tests in the
container see the host's `/dev/dri` and Mesa's software Vulkan (lavapipe, listed after the GPUs;
select it with `GGML_VK_VISIBLE_DEVICES`). `GRAPHIT_*`, `CMAKE_*`, `RUST_*` and `GGML_VK_*`
variables are passed through, and `UBUNTU_MIRROR` picks the apt mirror for the image.

```sh
cargo xtask vulkan test -p graphit-ai --features vulkan --lib
cargo xtask vulkan build --release -p graphit-app --features graphit-app/vulkan
```

The same container builds the Linux release for the container image on hosts with a newer
glibc ([release packaging](native-runtime-packaging.md#container-image)).

## Test, lint, format

```sh
make test                                   # cargo xtask tests
make test TEST=<label>                      # cargo xtask test <label>
cargo xtask cargo test --locked -p graphit-records --test task_store
cargo fmt --all
make clippy                                 # workspace clippy, -D warnings
make ui-test ui-lint                        # Vitest, ESLint
```

Details: [Testing](testing.md).

## UI development

`ui/` is a React 19 + Vite + TypeScript app (Tailwind, Radix, React Query, zod, react-i18next).

```sh
npm --prefix ui ci
make ui-dev                                   # Vite on :5173 with the mock API (no daemon needed)
GRAPHIT_MCP__PORT=8100 graphit daemon foreground
GRAPHIT_MCP__PORT=8100 make ui-dev            # Vite on :5173, /api and /auth proxied to that daemon
make ui-lint ui-test                          # ESLint, Vitest (with the mock API)
make ui                                       # type-check, build one HTML file, copy into graphit-app
```

The mock API (`ui/src/mocks`, MSW) answers with the daemon's real paths and shapes; it serves the
dev server and the tests and never reaches the built file. In mock mode the account menu has a
*Mock server* switch for Local/Broker mode and normal, empty, error and no-model data.

Every user-facing string goes into both `ui/src/i18n/locales/en.json` and `pt-BR.json` (a test
compares the key sets). `make ui` writes the single self-contained
`crates/graphit-app/assets/ui/index.html` (plus the logo and favicon); commit it with any UI
change, CI rebuilds it and fails on a difference. Visual rules: [design
system](../specs/design_system.md).

The screenshots in `docs/site/assets` (the site, the README and the guides use them) come from the
invented Aster Delivery project: `scripts/docs-screenshots.py demo <dir>` writes it, `seed <dir>` adds
its session, tasks and memories through the `graphit` CLI, `teammate <dir>` adds a second person's
session, and `capture --code <url> [--live <url>] [--broker <url>]` takes them at 1600×1100 with
Playwright. The Now, Hub and Repositories shots need a Broker with storage, a teammate's installation
and an indexing worker; Live search needs a default agent CLI on the daemon's `PATH`. The script's
header lists what each shot needs. Run every daemon with a scratch `HOME` and
`DBUS_SESSION_BUS_ADDRESS` pointing nowhere, so your own Graphit data and services stay out of them.

## Repository Git hooks

The repository's own checks are in `.graphit/project.json` (`githooks`) and run once you have run
`graphit git install` in your clone: pre-commit runs `git diff --cached --check`, `actionlint` and
`cargo xtask check`; pre-push adds clippy and focused test suites.

## CI and releases

`.github/workflows/ci.yml` runs xtask check, clippy and tests on Linux, macOS and Windows, plus UI
build/lint/tests, packaging script tests and actionlint. `release.yml` builds and publishes
releases and the container image; `pages.yml` deploys `docs/site/`. See
[release packaging](native-runtime-packaging.md).

## Where to start a change

| Change | Start in |
|---|---|
| CLI command, agent tool, HTTP route | [Servers and CLI](../architecture/servers-and-cli.md#adding-things) |
| Language or parser | `crates/graphit-ast` profiles and grammars, [native dependencies](native-dependencies.md) |
| Agent CLI provider | `graphit-ai/src/cli_provider.rs` and a `cli_<name>.rs` driver |
| Embedding or rerank provider | `graphit-ai/src/direct_embedding.rs`, `direct_native_rerank.rs` |
| Agent host | `graphit-hub/src/adapter.rs`, `native/binding.rs`, `graphit-runtime/src/output.rs` |
| Instruction text | `templates/agent-instructions/` |
| Config key | `graphit-core/src/config/`, then [configuration keys](../reference/configuration-keys.md) |
