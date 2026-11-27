---
title: "AI models"
description: "Semantic search, reranking, remote embedding APIs, GPU selection and the agent CLI used for Knowledge Ask."
---

# AI models

Graphit uses models for three separate jobs. None is required: lexical search, graph queries and
source reads work without any model.

| Job | Used for | Default |
|---|---|---|
| **Embedding** | semantic and hybrid search over code, docs, memory and tasks | local EmbeddingGemma, once installed |
| **Rerank** | optional second pass that reorders code and docs search results | off |
| **Completion** | Knowledge Ask, conversations, Dream | the agent CLI you already use |

## Local embedding

```bash
graphit models install embeddinggemma2
```

Downloads and verifies a pinned model (about 558 MB, GGUF BF16) and selects it if no embedding
model is selected yet. The daemon picks up the change and computes vectors in the background;
search uses whatever vectors already exist while it works.

```bash
graphit ast search "retry on timeout" --mode hybrid
graphit knowledge search "retry on timeout" --mode semantic
```

Search modes: `fts` (lexical, no model), `semantic` (vectors), `hybrid` (both, fused). `ast search`
defaults to `semantic`; Knowledge, Memory and Task search default to `fts`.

To turn embedding work off entirely: `graphit config --global set modules.embedding false`.

For offline machines, download the file elsewhere and install it with
`graphit models install embeddinggemma2 --file <path>`; the digest must match.

## Reranking

```bash
graphit models install bge-reranker-v2-m3
graphit config --global set search.rerank true
```

Installing a reranker does not enable it; `search.rerank` does (globally or per project). Override
per query with `--rerank=true` or `--rerank=false`. In the web UI, the search box offers
*Use configuration / Off / On*.

## Idle unloading

Local models load on first use and unload after `models.idle_timeout_seconds` (default 300) without
work. Installed files and computed vectors stay.

## CPU, GPU and remote services

Model execution is configured on the **provider** (see [Remote sharing](remote-sharing.md) for what
providers and accounts are). A fresh installation uses a local provider on CPU. To choose devices,
create a local provider and log in to it:

```bash
graphit provider add workstation --type local \
  --embedding-mode local --embedding-device cpu --embedding-device-id 0 \
  --rerank-mode local --rerank-device cuda --rerank-device-id 0
graphit login --provider workstation --profile workstation --username me
```

Devices: `cpu`, `cuda`, `metal` (macOS) or `auto` (uses an accelerator when available, otherwise CPU).
Embedding and rerank are configured independently. After `provider update`, log in again.

Each service has a mode:

| Mode | Runs on |
|---|---|
| `local` | this machine, using the installed model |
| `direct` | a remote API you configure (OpenAI, OpenAI-compatible, Cohere, Voyage, Google Gemini, Jina) |
| `broker` | your organization's Graphit Broker |
| `disabled` | nowhere |

Example: a remote OpenAI-compatible embedding endpoint, reranking disabled:

```bash
graphit provider add remote-ai --type local \
  --embedding-mode direct --embedding-protocol openai-compatible \
  --embedding-endpoint https://ai.example.com/v1/embeddings \
  --embedding-model my-embedding-model \
  --embedding-model-revision 2026-10 --embedding-recipe retrieval-v1 \
  --embedding-dimensions 768 \
  --rerank-mode disabled
graphit login --provider remote-ai --profile remote-ai --username me \
  --embedding-api-key "$EMBEDDING_API_KEY"
```

The endpoint is the full request URL. Model revision and recipe are labels you choose; change them
when the remote model changes so old and new vectors are not mixed. Direct reranking supports
Cohere, Voyage and Jina (`--rerank-protocol`, `--rerank-dimensions 0`).

A **Broker** provider routes embedding and rerank through the Broker only; it never falls back to
local or direct models.

## Completion: Knowledge Ask and conversations

Knowledge Ask sends selected wiki pages to an agent CLI and returns its answer. Graphit uses the CLI
of your selected agent, or the one set in `ai.cli`:

```bash
graphit config --global set ai.cli claude
graphit daemon restart
graphit knowledge ask --query "How are refunds retried?" --retrieval fts --top-k 5 --model <model>
```

Supported CLIs: `claude`, `codex`, `cursor-agent`, `opencode`, `kiro-cli`, `agy` (Antigravity),
`qwen`, `kimi`, `copilot`, `grok`. The CLI uses its own account and model access; `--model` is
passed to it as is.

## Dream

Dream is an opt-in background job that reviews and consolidates Memory while you are away. It
needs `modules.dream=true`, `dream.enabled=true`, and `dream.program`, `dream.model` and
`dream.agent` (a Hub agent artifact). Timing settings are listed in the
[key reference](../reference/configuration-keys.md#dream).
