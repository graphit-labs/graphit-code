# Native runtime packaging and release

This page describes the release archive and how it is produced. It is also shipped inside every
archive as `graphit-runtime/NATIVE-RUNTIME.md` (copied by `scripts/package-release.sh`).

## Archive layout

`graphit-linux-amd64.tar.xz`, `graphit-darwin-arm64.tar.xz` and `graphit-windows-amd64.tar.gz`
(each with a `.sha256`). xz (`-9e`) halves the Linux package against gzip; Windows keeps gzip
because its `tar.exe`, which `install.ps1` uses, reads no xz:

```text
graphit-<platform>/
├── graphit[.exe]                    CLI, daemon, MCP proxy, hooks
├── graphit-model-server[.exe]       local GGUF inference child
├── *.dll                            Windows: llama.cpp engine and backends, OpenSSL, VC++ runtime
└── graphit-runtime/
    ├── LICENSE, NATIVE-RUNTIME.md
    ├── build.json                   platform, Cargo.lock SHA-256, native source versions
    ├── licenses/                    Cargo, grammar, ANTLR and platform notices
    ├── installed-files.json         SHA-256 of every file in the archive
    └── lib/                         Linux: shared libraries (below)
        + linux-libraries.json | macos-libraries.json | windows-libraries.json
```

Keep `graphit-runtime/` next to the executables: they locate their shared libraries and assets
relative to themselves. Copying only the `graphit` binary is not a working installation.

### Shared libraries

- **Linux** — `graphit-runtime/lib/` holds llama.cpp/ggml (`libllama`, `libggml`,
  `libggml-base`), the engine's runtime-loaded backends (`libggml-cpu-<variant>.so`,
  `libggml-vulkan.so`) and redistributable `libstdc++`, `libgcc_s`, OpenSSL 3 (`libssl`,
  `libcrypto`), `libz`, `libzstd`. Libraries get RUNPATH `$ORIGIN`; executables get
  `$ORIGIN/graphit-runtime/lib` (`patchelf`). glibc, libm, the dynamic loader and, for GPU use,
  the Vulkan loader (`libvulkan.so.1`) and driver come from the host. `linux-libraries.json`
  records package provenance, the backends and the minimum glibc symbol versions.
- **macOS** — only OpenSSL dylibs are bundled; install names are rewritten to `@loader_path` and
  the binaries are ad-hoc signed (`scripts/package-platform-runtime.mjs`). The engine is linked
  into the model server with Metal for GPU.
- **Windows** — the engine (`llama.dll`, `ggml.dll`, `ggml-base.dll`), its backends
  (`ggml-cpu-<variant>.dll`, `ggml-vulkan.dll`), OpenSSL DLLs and the VC++ runtime (`msvcp140*`,
  `vcruntime140*`, `concrt140`) are staged beside the executables, found with `dumpbin`. The
  Vulkan loader (`vulkan-1.dll`) comes with the GPU driver.

### Model engine backends

On Linux and Windows the model server loads its backends at startup from the package (never from
the working directory): the CPU build that best matches the host's instruction set (from plain
x86-64 up to AVX-512/AMX variants) and Vulkan. A host without a Vulkan loader, driver or device
keeps the CPU without error; the model status reports the device each model runs on (`CPU`,
`Vulkan` or `Metal`). Nothing from a GPU vendor is bundled.

Packaging inspects the real dependency closure and fails on unresolved, unexpected or ambiguous
libraries rather than shipping a partial runtime.

## Building a package

```sh
GRAPHIT_BUILD_VERSION=v1.2.3 make release      # build + package into .build/dist
```

which runs:

```sh
cargo xtask cargo build --locked --release -p graphit-app -p graphit-daemon \
  --bin graphit --bin graphit-model-server --message-format=json-render-diagnostics \
  > target/release-artifacts.jsonl
bash scripts/package-release.sh <platform> target/release-artifacts.jsonl .build/dist
```

`package-release.sh` takes the executables from Cargo's JSON message stream (exactly one
optimized, non-test artifact each) — never from an arbitrary directory. Linux packaging needs
`patchelf`, `ldd`, `readelf` and `dpkg-query`; macOS/Windows packaging needs Node 22 plus
`otool`/`install_name_tool` or MSVC `dumpbin` with `OPENSSL_DIR` and `VCToolsRedistDir`.
`GRAPHIT_BUILD_VERSION` sets the product version (`dev` otherwise); the Cargo package version is
not the product version. Linux and Windows releases add `--features graphit-app/vulkan`, which
needs the [LunarG Vulkan SDK](https://vulkan.lunarg.com/sdk/home) (`VULKAN_SDK`, `glslc` on
`PATH`) or the `docker/vulkan` container.

On Windows enable `git config --global core.longpaths true` before Cargo fetches git
dependencies, and build the Vulkan feature with `CMAKE_GENERATOR=Ninja` and a short
`CARGO_TARGET_DIR` (the release uses `C:\t`, a junction to `target`): ggml's Vulkan shader
generator is a nested CMake project whose install step races its configure step under MSBuild and
whose files exceed `MAX_PATH` under a deep `target\release\build`.

## Installation

- `install.sh` / `install.ps1` download the platform archive from GitHub Releases (latest
  or `--version TAG`; on Linux `install.sh` needs `xz`, from xz-utils), verify the `.sha256`, and install into `~/.local/bin` (or `--dir`).
  `--archive PATH` installs a local archive (requires the adjacent `.sha256`).
- `graphit self-update` fetches the latest GitHub release, verifies the checksum, extracts under
  size/layout limits, then replaces files atomically in order: `graphit-runtime/**`, root assets,
  `graphit-model-server`, `graphit`; a running daemon is stopped and restarted. A partial failure
  is reported (`PackageState::Partial`); there is no rollback. Development builds (`dev`) do not
  self-update.
- Model weights are not in the archive; the daemon downloads them while the local provider is
  active (see [AI models](../guides/ai-models.md)). The container image runs under a Broker, so it
  never downloads them.

## Container image

The root `Dockerfile` packages an extracted `linux-amd64` archive; it does not compile Graphit.
The release workflow extracts the archive into `.build/release/` (the only build context
`.dockerignore` lets through) and builds on `debian:trixie-slim`, pinned by digest. Debian 13
has glibc 2.41, newer than the Ubuntu 22.04 release build (2.35) and the `docker/vulkan` build
container (2.39); the archive brings its other libraries in `graphit-runtime/lib`. The image adds
the Vulkan loader (`libvulkan1`) so a GPU passed in with its driver (see
[Remote sharing](../guides/remote-sharing.md)) can run the models. Native Git
hooks need Git 2.54 or newer and Debian 13 ships 2.47, so a build stage compiles the upstream
Git release (version and SHA-256 pinned in the `Dockerfile`, without Rust, Perl, Python or Tcl);
the runtime adds `ca-certificates`, `libcurl4t64`, `libexpat1`, `tzdata` and `docker-cli` (an
indexing worker runs the SCIP images through it when the host's Docker socket is mounted).

- User `graphit` (UID/GID 10001), `HOME=/home/graphit`, `VOLUME /home/graphit/.graphit`,
  working directory `/workspace` (mount repositories under it), ports 8080 (web UI) and 8081
  (MCP and the CLI), both answering `/healthz` and `/readyz`.
- Environment: `GRAPHIT_GLOBAL_DIR=/home/graphit/.graphit`, `GRAPHIT_AGENT=codex` (the daemon
  needs a configured agent), `GRAPHIT_MCP__HOST=0.0.0.0`,
  `GRAPHIT_MCP__PORT=8081`, `GRAPHIT_UI__PORT=8080`, `GRAPHIT_MODULES__AGENT=false`, `GRAPHIT_MODULES__DREAM=false`,
  `GRAPHIT_MODULES__DAEMON_UI=true`, `GRAPHIT_ENTRYPOINT_HOOKS_DIR=/docker-entrypoint.d`.
- Entrypoint `scripts/graphit-entrypoint.sh`: checks the state directory, runs the executables
  in `/docker-entrypoint.d` in name order, then
  `exec graphit --non-interactive daemon --managed "$@"`. A first argument that is not a flag
  runs that command instead (`docker run … graphit provider list`). Health check:
  `graphit --non-interactive daemon status`.

To build the image on a host with glibc newer than 2.41 or without the Vulkan SDK, build and
package the release in the `docker/vulkan` container (Ubuntu 24.04 with the LunarG SDK, also used
by `cargo xtask vulkan`); packaging copies the build environment's `libstdc++` and OpenSSL, so it
runs there too:

```sh
docker build -t graphit-vulkan:1.4.363.1 docker/vulkan
box() { docker run --rm --user "$(id -u):$(id -g)" -v "$HOME:$HOME" -w "$PWD" -e HOME \
  -e PATH="$HOME/.cargo/bin:/opt/vulkan-sdk/x86_64/bin:/usr/bin:/bin" \
  -e CARGO_TARGET_DIR="$PWD/target/vulkan" graphit-vulkan:1.4.363.1 "$@"; }
box cargo xtask cargo build --locked --release -p graphit-app -p graphit-daemon \
  --bin graphit --bin graphit-model-server --features graphit-app/vulkan \
  --message-format=json-render-diagnostics > target/vulkan/release-artifacts.jsonl
box bash scripts/package-release.sh linux-amd64 target/vulkan/release-artifacts.jsonl .build/dist
mkdir -p .build/release && tar -xJf .build/dist/graphit-linux-amd64.tar.xz -C .build/release
docker build -t graphit-code:dev .
```

On an Ubuntu 22.04 to 24.04 or Debian 13 host with the Vulkan SDK, `make release` builds and
packages directly.

Running the image, configuring it and the Compose example are in
[Remote sharing](../guides/remote-sharing.md#run-a-shared-server-in-a-container).

## Release workflow

`.github/workflows/release.yml` runs on `v*.*.*` tags or manual dispatch (`platform`,
`native_integrations`):

1. **build** (ubuntu-22.04 and windows-2022 with the LunarG Vulkan SDK, macos-15): build the
   UI, prepare Ladybug, release build with `GRAPHIT_BUILD_VERSION=<tag>`, package, upload the
   archive.
2. Install smoke tests with `install.sh --archive` / `install.ps1` (`graphit --version`, model
   server start). On macOS/Windows, the `graphit-daemon` `model_child` tests run against the
   installed model server.
3. On Linux for tags (or `native_integrations=true`): download the pinned GGUF models (size +
   SHA-256) and run `cargo xtask qualify` against the installed model server, whose engine loads
   its CPU backend at runtime (the runner has no Vulkan device).
4. **publish** (tags): combined `checksums.sha256`, GitHub Release marked latest.
5. **publish-image** (tags): build the container from the Linux archive, verify health, uid,
   `daemon status` and that unauthenticated `/admin/daemon` is rejected, across a restart, then
   push to `ghcr.io/<repo>` with semver tags and `latest`.

Manual dispatch builds and uploads packages without publishing a release or image; use
`-f platform=<platform>` to rebuild one platform:

```sh
gh workflow run release.yml --ref main -f platform=windows-amd64
```

`pages.yml` deploys `docs/site/` to GitHub Pages on pushes to `main` and on releases.
