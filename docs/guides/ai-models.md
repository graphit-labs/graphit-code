---
title: "AI models"
description: "Semantic search, reranking, remote embedding APIs, GPU selection and the agent CLI used for Knowledge Ask and Dream."
---

# AI models

Graphit uses models for three separate jobs. None is required: lexical search, graph queries and
source reads work without any model.

| Job | Used for | Default |
|---|---|---|
| **Embedding** | semantic and hybrid search over code, docs, memory and tasks | local EmbeddingGemma, once installed |
| **Rerank** | optional second pass over code and docs search results | off |
| **Completion** | Knowledge Ask, Live search, helper agents, Dream | the agent CLI you already use |

## Local embedding

```bash
graphit models install embeddinggemma2                 # ~558 MB, verified download
graphit models install embeddinggemma2 --file <path>   # offline: a file you downloaded elsewhere
```

The daemon computes vectors in the background; search uses the vectors that already exist.

```bash
graphit ast search "retry on timeout" --mode hybrid
graphit knowledge search "retry on timeout" --mode semantic
```

Modes: `fts` (lexical, no model), `semantic`, `hybrid`. `ast search` defaults to `semantic`;
Knowledge, Memory and Task search default to `fts`. Turn vector work off with
`graphit config --global set modules.embedding false`.

## Reranking

```bash
graphit models install bge-reranker-v2-m3
graphit config --global set search.rerank true
```

Installing the reranker does not enable it; `search.rerank` does (globally or per project). In the
web UI, **Code → Advanced** offers *Use configuration / On / Off*. **Status** shows each configured
model, whether its last call worked, and the device (CPU, CUDA or Metal) it ran on.

Local models load on first use and unload after `models.idle_timeout_seconds` (default 300) idle.

## CPU, GPU and remote services

Model execution is configured on the **provider** (see [Remote sharing](remote-sharing.md)). A
fresh installation runs a local provider on CPU. To choose devices, add a local provider and log in:

```bash
graphit provider add workstation --type local \
  --embedding-mode local --embedding-device cpu \
  --rerank-mode local --rerank-device cuda --rerank-device-id 0
graphit login --provider workstation --profile workstation --username me
```

Devices: `cpu`, `cuda`, `metal` (macOS) or `auto`. Each service has a mode: `local` (this machine),
`direct` (a remote API: OpenAI, OpenAI-compatible, Cohere, Voyage, Google Gemini, Jina), `broker`
(your Graphit Broker) or `disabled`. After `provider update`, log in again.

A remote OpenAI-compatible embedding endpoint:

```bash
graphit provider add remote-ai --type local \
  --embedding-mode direct --embedding-protocol openai-compatible \
  --embedding-endpoint https://ai.example.com/v1/embeddings \
  --embedding-model my-embedding-model --embedding-model-revision 2026-10 \
  --embedding-recipe retrieval-v1 --embedding-dimensions 768 \
  --rerank-mode disabled
graphit login --provider remote-ai --profile remote-ai --username me \
  --embedding-api-key "$EMBEDDING_API_KEY"
```

The endpoint is the full request URL. Revision and recipe are labels you choose; change them when
the remote model changes so old and new vectors are not mixed. A Broker provider never falls back
to local or direct models.

## Completion: Knowledge Ask

Graphit does not call LLM APIs itself; it runs the agent CLI of your selected agent, or the one in
`ai.cli`, with that CLI's own account:

```bash
graphit config --global set ai.cli claude
graphit daemon restart
graphit knowledge ask "How are refunds retried?" --model <model>
```

Supported CLIs: `claude`, `codex`, `cursor-agent`, `opencode`, `kiro-cli`, `agy` (Antigravity),
`qwen`, `kimi`, `copilot`, `grok`. `--model` is passed to the CLI as is.

## Dream

Dream is an opt-in background job that consolidates Memory while you are away. It needs
`modules.dream=true`, `dream.enabled=true`, `dream.program`, `dream.model` and `dream.agent` (a Hub
agent artifact). Timing settings are in the [key reference](../reference/configuration-keys.md#dream).
