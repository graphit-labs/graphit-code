# Native dependencies

Graphit links four native code bases. None is forked or patched, and the workspace has no
`[patch]` section or git dependency on Graphit Broker or graphit-scip.

| Dependency | Source | Built by | Used in |
|---|---|---|---|
| Lance 14.0.2 (+ Arrow 58) | crates.io | Cargo | `graphit-data`, `graphit-ast`, `graphit-records`, `graphit-knowledge` |
| Ladybug (`lbug` 0.22.1) | crates.io | `cargo xtask` (CMake) | `graphit-ast` Cypher bridge |
| llama.cpp (`llama-cpp-sys-2`) | git `utilityai/llama-cpp-rs` @ pinned rev | Cargo (CMake via the crate) | `graphit-ai`, `graphit-model-server` |
| ANTLR 4.13.2 C++ runtime | vendored in `crates/graphit-ast/src/antlr_engine/cpp/vendor/antlr4` | `graphit-ast/build.rs` (CMake, C++17) | SQL/COBOL parsers |
| Tree-sitter 0.27 + 41 grammars | crates.io + vendored C in `crates/graphit-ast/grammars/tree_sitter/` | `tree_sitter_build.rs` (cc) | all other languages |

Other notable pins: `rusqlite` 0.40 (bundled SQLite, graph writer staging), `object_store` 0.14,
`rmcp` 3.5.1, `axum` 0.8.9, `tarpc` 0.38, `scip` 0.10, `cxx` 1.0.205. On Linux GNU the app
uses `tikv-jemallocator` 0.7 as global allocator (with background purging), because glibc
retained freed arenas after daemon background work.

## Ladybug

`xtask/src/ladybug.rs` builds the engine from the `lbug-src` directory inside the Cargo registry
copy of `lbug` 0.22.1 — nothing is downloaded:

- CMake Release, static engine (`BUILD_STATIC_LBUG=ON`), single-file header, PIC,
  `FETCHCONTENT_FULLY_DISCONNECTED=ON`. Output: `target/native/ladybug/<triple>/release/`, under a
  file lock; reused when inputs are unchanged.
- Exports `GRAPHIT_LBUG_SOURCE_DIR`, `LBUG_INCLUDE_DIR`, `LBUG_LIBRARY_DIR` and `CXX` to Cargo, so
  the official `lbug` binding and Graphit's `icebug_query.cpp` adapter (built by
  `crates/graphit-ast/icebug_query_build.rs`, C++20) link the same engine with the same compiler.
- Ladybug bundles its own ANTLR 4.13.1 and compression libraries. To link alongside Graphit's
  ANTLR 4.13.2 and Lance, the archive's conflicting private symbols are renamed (ELF: `nm` +
  `objcopy --redefine-syms`; COFF: zstd symbols via `llvm-nm`/`llvm-objcopy`). On macOS/Windows
  Graphit's ANTLR C++ namespaces are renamed instead.
- Rejected configurations: `LBUG_SHARED`, Cargo `--config` overrides, MSVC `+crt-static`, cross
  builds without `CMAKE_TOOLCHAIN_FILE`. Parallelism: `CMAKE_BUILD_PARALLEL_LEVEL`, then
  `CARGO_BUILD_JOBS`.
- `.cargo/config.toml` defines the `xtask` alias and sets `CMAKE_PLATFORM_NO_VERSIONED_SONAME=ON`.

To bump Ladybug: change the exact version in `graphit-ast/Cargo.toml` and in `ladybug.rs`, then
check the external-table hook header (`src/include/storage/table/external_table_hooks.h`) that
the adapter requires.

## llama.cpp

- `crates/graphit-ai/Cargo.toml`: `llama-cpp-sys-2` with `default-features = false`; `metal` on
  macOS; the `vulkan` feature (forwarded from `graphit-app/vulkan` and `graphit-daemon/vulkan`)
  enables `vulkan` + `dynamic-backends` (`GGML_BACKEND_DL`, `GGML_CPU_ALL_VARIANTS`).
- `graphit-ai/build.rs` compiles the embedding/rerank `cxx` bridge (C++17) against the ggml
  headers exposed by the crate (`DEP_LLAMA_GGML_CMAKE_DIR`). With `vulkan` it records the
  engine's backend directory (`DEP_LLAMA_BACKENDS_DIR`) for Cargo builds and tests.
- Linux and Windows releases build with `vulkan`: `libllama`/`libggml`/`libggml-base` are shared
  libraries and the model server loads, at startup and only from its package, the CPU variant
  that best fits the host plus the Vulkan backend. Without a Vulkan loader or device the CPU is
  used. The build needs the LunarG Vulkan SDK (`VULKAN_SDK`, `glslc`); without the feature the
  engine links one portable CPU backend statically. macOS links Metal statically. CPU, Vulkan
  and Metal use the same engine; device selection happens at runtime.
- `scripts/package-release.sh` checks the resolved `llama-cpp-sys-2` version when packaging.

## ANTLR

The runtime is built statically by `graphit-ast/build.rs` (`build_support.rs`), which checks the
vendored `VERSION`. Parsers for PL/SQL, PostgreSQL, Db2, T-SQL and COBOL-85 are generated C++
committed under `antlr_engine/cpp/generated/`, wrapped by a `cxx` bridge (`bridge.rs`,
`build_bridge.rs`). Regenerate after editing a `.g4`:

```sh
cmake -DANTLR_TOOL_JAR=/path/to/antlr-4.13.2-complete.jar -P crates/graphit-ast/src/antlr_engine/scripts/generate.cmake
```

(Java 11+.) `make grammars` only rebuilds the crate.

## Tree-sitter grammars

39 grammars are vendored as generated C sources (parser, scanner, headers, license) under
`crates/graphit-ast/grammars/tree_sitter/<lang>/`; Rust (0.24.2) and JSON (0.24.8) come from
their crates. `tree_sitter_build.rs` lists them in `GRAMMARS`. Vendored files are kept byte-exact
with upstream except where noted.

| Grammar | Upstream | Pin | License |
|---|---|---|---|
| bash, c, c-sharp, cpp, css, go, haskell, html, java, javascript, json, julia, php, python, ruby, rust, scala, typescript, tsx | `github.com/tree-sitter/tree-sitter-<lang>` | bash 0.25.1, c 0.24.2, c-sharp 0.23.5, cpp 0.23.4, css 0.25.0, go 0.25.0, haskell 0.23.1, html 0.23.2, java 0.23.5, javascript 0.25.0, json 0.24.8, julia 0.25.0, php 0.24.2, python 0.25.0, ruby 0.23.1, rust 0.24.2, scala 0.26.0, typescript/tsx 0.23.2 | MIT |
| hcl, lua, toml, xml, yaml, zig | `github.com/tree-sitter-grammars/tree-sitter-<lang>` | hcl 1.2.0, lua 0.5.0, toml 0.7.0, xml 0.7.0, yaml 0.7.2, zig 1.1.2 | MIT (hcl: Apache-2.0) |
| markdown (block), svelte, vue, objc | `tree-sitter-grammars/tree-sitter-{markdown,svelte,vue,objc}` | `a0a00f8`, `ae5199d`, `ce8011a`, `7d5b173` | MIT |
| clojure | `sogaiu/tree-sitter-clojure` | `e43eff8` | CC0 (plus a local MIT file) |
| dart | `nielsenko/tree-sitter-dart` | `b57d734` | MIT |
| dockerfile | `camdencheek/tree-sitter-dockerfile` | `439c3e7` | MIT |
| elixir | `elixir-lang/tree-sitter-elixir` | `4b0c711` | Apache-2.0 + NOTICE |
| graphql | `bkegley/tree-sitter-graphql` | `5e66e96` | MIT |
| groovy | `murtaza64/tree-sitter-groovy` | `2a6ddd5` | MIT |
| kotlin | `fwcd/tree-sitter-kotlin` | `0ef8789` | MIT |
| proto | `coder3101/tree-sitter-proto` | `f0e7676` | MIT |
| r | `r-lib/tree-sitter-r` | `daa26a2` | MIT |
| sql | `DerekStride/tree-sitter-sql` | `1156b55` | MIT |
| swift | `alex-pinkus/tree-sitter-swift` | `28fe3a8` | MIT |
| plpgsql | `gmr/tree-sitter-postgres` (`plpgsql/`) | `733cf21` | BSD-3-Clause |

Local customizations: Kotlin scanner (exit → abort), Objective-C include directive and license
attribution, PL/pgSQL parser metadata version fields. Notes: profile `csharp` uses grammar
`c-sharp`; profile `protobuf` uses grammar `proto`; YAML uses the core schema; Markdown is linked
but not used by a stock profile; PL/pgSQL is used for function bodies embedded in PostgreSQL.

When adding or updating a grammar, vendor the generated sources with their license files, add
the row above, and update `THIRD_PARTY_LICENSES.md`.

## Toolchains per platform

| Platform | CI runner | Extra packages |
|---|---|---|
| linux-amd64 | ubuntu-22.04 | gcc-13, cmake, clang, llvm, libclang-dev, libssl-dev, pkg-config, protobuf-compiler, patchelf; LunarG Vulkan SDK for release |
| darwin-arm64 | macos-15 | cmake, openssl@3, protobuf, pkg-config, llvm |
| windows-amd64 | windows-2022 | MSVC 2022, protoc, llvm, ninja, unzip, vcpkg `openssl:x64-windows` + `pkgconf`; LunarG Vulkan SDK for release |
