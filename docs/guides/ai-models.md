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
the remote model changes so old and new vectors are not mixed.

## Which provider runs the models

- **Broker.** When a Broker is associated (the active provider is `--type broker`, or the caller
  signed in through a Broker: web UI users and remote MCP clients), every embedding and rerank
  call goes to the Broker's `/v1/embeddings` and `/v1/rerank`, for indexing and for search,
  across code, Knowledge, Memory, Tasks, installed contexts and Live. Under a Broker provider
  the local model server is not started and no model is downloaded.
- **Local provider.** Graphit runs the models itself in `graphit-model-server`, and only once
  they are installed (`graphit models install`) and the provider selects `local` mode. A local
  provider may also use `direct` or `broker` mode per service.
- **No fallback.** Under a Broker, Graphit never falls back to local or direct models. If the
  Broker does not offer embeddings, there are no vectors: semantic search reports the model as
  unavailable and `--mode fts` still works. If it does not offer rerank, there is no rerank.

Vectors carry the identity of the space that made them (the Broker's `space_id`, or the local or
direct model and revision). A query is embedded by the same provider, and vectors from another
space are never compared with it.

## Signing in, signing out and switching provider

The installation has one embedding space: the one of its active profile. Signing in to a Broker
(`graphit login`, `graphit init --broker`), signing out, `graphit account use` and
`graphit provider update` change it, and the running daemon follows at once, without a restart:

1. **Invalidation.** Vectors of another space are no longer used. Vectors already in the new
   space (the same Broker `space_id`, or the same local model) are kept.
2. **Re-embedding.** The background services re-embed, through the new provider, everything that
   is pending or was in another space: code, Knowledge, Memory and Tasks. Signing out, or
   switching back to a local provider, re-embeds with the local models when they are installed
   and selected; when they are not, there are no vectors.
3. **Progressive search.** Semantic search keeps working while this runs. It ranks what already
   has a vector in the new space, lexical ranking covers the rest (a `semantic` query is then
   answered as `hybrid`), and the answer says so:

   ```json
   "semantic": {"state": "partial", "embedded": 1840, "total": 2412}
   ```

   `state` is `complete`, `partial` or `none`. Spaces are never mixed.

Progress shows in `graphit index status` (the `embeddings` member: the space's model and
`space_id`, `state` `reembedding` or `complete`, and per module `embedded` of `total`) and in the
web UI under **Status → Indexing**.

### Web UI users and remote MCP clients

A browser user or MCP client signed in through a Broker uses that Broker for every call it makes,
including the embedding of its search queries and rerank. The indexes are the installation's, in
the installation's space. When the installation is signed in to the same Broker, which is the
normal setup (`graphit init --broker`, or `graphit login` before `graphit ui`), the session
searches the indexes fully. When the installation runs another provider, for example a server
that lists the Broker only for web sign-in, the session's queries are in another space: semantic
search reports `none` and answers with lexical ranking. Sign the installation in to that Broker
to give those users semantic search. Graphit keeps one index per project, in one space.

## Start with a Broker

```bash
graphit init --broker https://broker.example.com            # opens the browser to sign in
graphit init --broker https://broker.example.com --device   # code sign-in, no browser
```

`--broker` adds a Broker provider (named `broker`, or `--broker-provider <name>`) with the
Broker's embedding and rerank, signs in and makes it the active provider before the daemon starts.
No local provider or model is set up. Without a Broker, the installation starts with the local
provider.

## Completion: Knowledge Ask

Graphit does not call LLM APIs itself; it runs your default agent headless, with that agent's own
account. `ai.cli` may name another executable for the same agent:

```bash
graphit config --global set ai.cli /opt/claude/bin/claude
graphit daemon restart
graphit knowledge ask "How are refunds retried?"
```

Every agent with ACP or a JSON headless mode works; the drivers, their flags and where models come
from are in [Agent integration](agents-integration.md#headless-runs-live-search-ask-dream-and-role-runs).
`--model` takes a model the agent lists; without it the agent uses its own default.

## Dream

Dream is an opt-in background job that consolidates Memory while you are away. It needs
`modules.dream=true`, `dream.enabled=true` and `dream.agent` (a Hub agent artifact installed for
your default agent). It runs the default agent read-only on the project's memories; `dream.model`
picks one of its models and `dream.program` another executable. An agent connected over MCP can
dream itself with the `dream` prompt and `graphit_dream_apply`. Timing settings are in the [key reference](../reference/configuration-keys.md#dream).
