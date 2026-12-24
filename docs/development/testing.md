# Testing

## Layout

- Unit tests live next to the code (`#[cfg(test)]`, often in `*_tests.rs` or `tests.rs` modules).
- Crates keep integration tests in `tests/`. `graphit-ai`, `graphit-app` and `graphit-data`
  compose theirs into a **single target** (`tests/integration.rs` declaring each suite as a
  module), so Cargo links one executable; filter by module prefix. Other crates use one target
  per file (`--test <file>`).

  ```sh
  cargo xtask cargo test --locked -p graphit-ai --test integration cli_codex::
  cargo xtask cargo test --locked -p graphit-app --test integration -- --list
  ```

- `graphit-app` also builds fixture binaries (`kiro-knowledge-fixture`,
  `opencode-knowledge-fixture`, `app-runtime-fixture`) and the `graphit` CLI before its tests;
  `xtask/src/test_fixtures.rs` builds them and exports their paths as
  `GRAPHIT_TEST_<BIN_NAME>` (e.g. `GRAPHIT_TEST_GRAPHIT_BIN`). On Windows it also stages the
  runtime DLLs next to them.
- Tests own their temporary global directories, loopback listeners and process hosts; there is
  no shared global state or suite-wide lock. Agent CLIs and external services are replaced by
  fixture processes and local HTTP peers.
- Tests are self-contained: they never build, download or start code from Graphit Broker or
  graphit-scip. The Broker is replaced by small in-process axum fakes that serve the endpoints a
  test calls (for example discovery, JWKS, project access, inventory, presence, S3 credentials and
  embeddings). SCIP indexers are replaced by a fake `docker` script; the argv tests pin the image
  contract. Broker-side behaviour is tested in the Broker repository.

## Running

| Command | Runs |
|---|---|
| `cargo xtask tests` / `make test` | `cargo nextest run --workspace --locked --offline --no-fail-fast --retries=0`, then all doctests |
| `cargo xtask test <label>...` / `make test TEST=<label>` | registered focused suites from `REGISTERED_TESTS` in `xtask/src/main.rs`, in catalogue order, with plain `cargo test` |
| `cargo xtask cargo test -p <crate> [--test <target>] [filter]` | any Cargo selection, with native deps prepared |
| `cargo xtask gate` | `check` + clippy + `tests` |

Labels have the form `<package>/<selector>`, e.g. `graphit-app/git_hooks_executable`,
`graphit-app/ast-generic-main-native-nn`, `graphit-data/lance_module_creation`. Unknown or duplicate
labels are rejected.

`cargo xtask` sets `RUST_MIN_STACK=8388608` for tests. `cargo xtask tests` needs
`cargo-nextest` 0.9.151 and a prior `cargo fetch` (it runs offline).

UI: `make ui-test` (Vitest, jsdom) and `make ui-lint`. Packaging scripts:
`make native-test` (`scripts/test-native-packaging.mjs`) and
`node scripts/test-package-platform-runtime.mjs`.

## Model downloads in tests

The daemon downloads the local provider's models by itself (`models.auto_download`), but not in
development builds unless the key is set, so tests and `cargo run` never fetch real models. The
download tests in `graphit-app` serve fake payloads from a loopback source registered for their
installation (`model_provision::test_source`), through the real download, checksum, publication
and selection. To try the real download with a development build, set
`GRAPHIT_MODELS__AUTO_DOWNLOAD=true` (or the key) for the daemon.

## Real-model tests

Tests that need real model weights or a model-server binary are `#[ignore]`d and read their inputs
from the environment:

| Variable | Meaning |
|---|---|
| `GRAPHIT_EMBEDDINGGEMMA2_MODEL` | path to `embeddinggemma-2-BF16.gguf` |
| `GRAPHIT_BGE_RERANKER_V2_M3_MODEL` | path to `bge-reranker-v2-m3-F16.gguf` |
| `GRAPHIT_BGE_RERANKER_REFERENCE` | F32 reference scores for the rerank comparison test |
| `GRAPHIT_TEST_MODEL_SERVER` | path to a built `graphit-model-server` |

`cargo xtask qualify` (Linux only) requires the model variables and runs the AST generic NN and
BGE rerank journeys with `--ignored`.
Example single test:

```sh
export GRAPHIT_BGE_RERANKER_V2_M3_MODEL=/path/to/bge-reranker-v2-m3-F16.gguf
cargo xtask cargo test --locked -p graphit-ai --lib \
  gguf_rerank::tests::actual_v2_m3_f16_cpu_pairs -- --ignored --exact --nocapture
```

The release workflow downloads the pinned model files (checked by size and SHA-256) and runs
`qualify` on Linux.

## End-to-end scripts

`scripts/verify-daemon-multiproject.py` drives an installed build through a multi-project daemon
over HTTP, and `scripts/test-record-storage-s3.py` exercises Task/Memory on an S3-compatible
endpoint. They are not part of `cargo xtask tests`. The web UI is tested with Vitest and Testing
Library against the mock API (`make ui-test`).

`scripts/check-answers-broker.sh` checks Answers over Broker storage on one machine: MinIO (with
STS) in a `gt-ans-minio` container, a real Broker (SQLite, project access, presence and a fake
OpenAI-compatible embeddings upstream) and a daemon in Broker mode with web sign-in and
`live_search`. Three people sign in through the Broker's login page: one saves a private Answer
(rows land under `v1/installations/<installation>/users/<namespace>/corpora/answer`) and shares
it (rows under `v1/projects/<project>/corpora/answer`, the private copy tombstoned), one with
`answer:read` reads it and finds it with `/api/search`, one without is refused (and the search
reports the Answer leg skipped for permission), and the sharer unshares it back. It removes what
it created; `MINIO_IMAGE` reuses a local image with `minio` and `mc` instead of building one:

```bash
BROKER_BIN=…/graphit-broker GRAPHIT_BIN=target/debug/graphit scripts/check-answers-broker.sh
```

`scripts/check-ai-credentials-broker.sh` checks each person's own AI credential: MinIO and Dex
(the company IdP) in `gt-aic-*` containers, a Broker that signs people in through Dex, a daemon
with no AI credential at all (scratch HOME, every AI variable removed) and the real `claude` and
`codex` from PATH. alice saves a Claude subscription token and bob a Codex login file; with
Claude Code configured alice's Answer refinement runs with her token and nothing else, bob's is
refused with `ai_credential_unusable`, and with Codex the reverse, bob's login file sitting in a
0700 per-run directory that is gone after the run. It reads each agent process's environment
while it runs, checks the sandbox (`NoNewPrivs`), and that no credential reaches a log, the disk,
a browser response or the Broker's database in clear. Real credentials prove a subscription
answers; without them a synthetic credential of the same shape is refused by the provider (a 401),
which still proves whose credential each run used:

```bash
BROKER_BIN=…/graphit-broker GRAPHIT_BIN=target/debug/graphit \
  ALICE_CLAUDE_TOKEN="$(cat claude-token)" BOB_CODEX_AUTH=…/auth.json scripts/check-ai-credentials-broker.sh
```

## Updating generated files

- MCP schemas: `GRAPHIT_UPDATE_MCP_SCHEMAS=1` with the
  `root_serves_the_catalogue_and_admin_the_cli_operations` test (graphit-app) rewrites
  `docs/reference/mcp-input-schemas.json`.
- UI assets: `make ui` (CI fails on a diff).
