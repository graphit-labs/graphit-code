# AI: completion, embeddings, rerank

`crates/graphit-ai` contains three independent concerns: running agent CLIs for completions,
producing embeddings, and reranking. They are configured separately; none requires another.

## Completion through agent CLIs

Graphit does not call LLM APIs for completions. Features that need generation (Knowledge Ask
and conversations, Live investigations, managed roles, Dream) launch an installed agent CLI as a
child process through `graphit-process` and decode its streaming output.

`cli_provider.rs` (`CliCompletionProvider`):

| Provider | Executable | Protocol | Adapter |
|---|---|---|---|
| antigravity | `agy` | stdin / NDJSON | `cli_antigravity*.rs` |
| claude | `claude` | print mode JSONL | `cli_claude*.rs` |
| codex | `codex` | `exec --json` JSONL | `cli_codex*.rs`, `codex_completion.rs` |
| copilot | `copilot` | prompt mode JSONL | `cli_copilot.rs` |
| cursor | `cursor-agent` | print NDJSON | `cli_cursor*.rs` |
| grok | `grok` | streaming JSON | `cli_grok*.rs` |
| kimi | `kimi` | one-shot / print JSONL | `cli_kimi*.rs` |
| kiro-v3 | `kiro-cli` | ACP | `cli_kiro*.rs` |
| opencode | `opencode` | ACP v1 | `cli_opencode*.rs` |
| qwen | `qwen` | headless JSONL | `cli_qwen*.rs` |

Each adapter is a process driver (`cli_<x>.rs`) plus a wire decoder (`cli_<x>_wire.rs`). ACP
adapters use the `agent-client-protocol` crate; the ACP child process management lives in
`graphit-app/src/acp_process.rs`. `InferenceContext{cancellation, deadline}` (`context.rs`) is
threaded through every call.

**Adding a provider**: add a variant in `cli_provider.rs`, a driver + wire decoder pair, and the
corresponding launch handling in `graphit-app` (`knowledge_ask*`, `source_server/knowledge_ask/`,
`managed_role_run/native/`).

## Embeddings

The service mode is chosen per provider in `auth.json` (`AiService`, see
[Auth](auth-and-broker.md#authjson)) and dispatched by `graphit-app/src/embedding_service.rs`:

| Mode | Implementation |
|---|---|
| `Local` | EmbeddingGemma 2 (GGUF) in `graphit-model-server` (`native_embedding/`) |
| `Direct` | HTTP to a provider (`direct_embedding.rs`): `openai`, `openai-compatible`, `cohere`/`cohere-v2`, `voyage`/`voyage-v1`, `google-gemini-1`/`-2` |
| `Broker` | Broker `graphit-embeddings-v1` API (`graphit_embedding.rs`) |
| `Disabled` | no vectors; lexical search only |

Inputs are typed by role (`Query`, `Document`, `CodeQuery`, `CodeDocument`) so models with
asymmetric prompts get the right prefix. `embedding_wire.rs` decodes vectors with bounds. Vector
identity (model id, revision, recipe, dimensions) is stored with each vector; see
[Storage](storage_layout.md#text-first-vectors-later).

## Rerank

Same modes: local BGE reranker v2-m3 GGUF (`gguf_rerank.rs`, `native_rerank.rs`), direct
Cohere / Voyage / Jina (`direct_native_rerank.rs`, `*_rerank.rs`, `rerank_wire.rs`), Broker
`graphit-rerank-v1` (`graphit_rerank.rs`). Rerank is applied only to an already selected result
page and only when `search.rerank = true`. `ranking.rs` holds pure ranking helpers.

## Local models

- llama.cpp comes from the `llama-cpp-sys-2` crate (git dependency on `utilityai/llama-cpp-rs`,
  pinned rev); Metal on macOS, optional `cuda` feature. `graphit-ai/build.rs` compiles a small
  `cxx` bridge (`native_embedding/bridge.rs` + `native.cpp`, C++17) against the ggml headers.
  See [native dependencies](../development/native-dependencies.md#llamacpp).
- `model_manifest.rs`: schema `graphit-model/v1`; backends `gguf-embeddinggemma2` and
  `gguf-bge-reranker-v2-m3`; `model_bindings.rs` verifies hashes; `model_artifact.rs` streams
  verified reads.
- `local_execution.rs`: device `Auto | CPU | CUDA | Metal` with fallback reporting.
- `graphit models install|select` (`graphit-app/src/model_provision.rs`) downloads pinned files
  from Hugging Face (`embeddinggemma-2-BF16.gguf`, `bge-reranker-v2-m3-F16.gguf`) with size and
  SHA-256 checks into `<global>/models`.

Inference itself runs in the separate `graphit-model-server` process; see
[Process and daemon](process-and-daemon.md#local-model-server).
