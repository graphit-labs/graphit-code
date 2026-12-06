---
title: "AI models"
description: "Semantic search, reranking, remote embedding APIs, GPU selection and the agent CLI used for Knowledge Ask and Dream."
---

# AI models

Graphit uses models for three separate jobs. None is required: lexical search, graph queries and
source reads work without any model.

| Job | Used for | Default |
|---|---|---|
| **Embedding** | semantic and hybrid search over code, docs, memory and tasks | local EmbeddingGemma, downloaded by the daemon |
| **Rerank** | optional second pass over code and docs search results | off |
| **Completion** | Knowledge Ask, Live search, helper agents, Dream | the agent CLI you already use |

## Local models download by themselves

Whenever the local provider becomes active, the daemon downloads the models it runs on this
machine, in the background:

- a fresh `graphit init` without `--broker` (the daemon makes the local provider active when it
  starts, also when `auth.json` has no provider);
- removing the Broker (`graphit provider remove --yes`), which brings the local provider back;
- configuring a local provider (`graphit provider add … --type local`) or changing its services
  to `local` mode.

Each service in `local` mode gets its model: EmbeddingGemma for embedding (about 558 MB) and the
BGE reranker for rerank (about 1.16 GB), downloaded one after the other from their pinned sources
and checked against their pinned SHA-256 before they are installed and selected. The files are the
same for CPU and GPU (the provider's device decides where they run). Models already installed and
selected are not downloaded again; neither is anything when `daemon.models` is explicitly
`{"slots":[]}`. Commands return at once and say the download started:

```bash
graphit models          # {"daemon":"running","download":{"state":"downloading","received_bytes":…},"selected":[…]}
graphit daemon status   # the daemon status carries the same "local_models" member
graphit index status    # embeddings: "no_model" with reason "downloading_local_models" meanwhile
```

The web UI shows it under **Status → Models**. Until the models are ready, search answers with
text matching (`"semantic": {"state": "none", …}`); when they are, the model server starts and the
indexes are embedded in the background, with search progressive throughout. A failed attempt
(network down, disk full, checksum mismatch) is reported with its error and retried with backoff
(30 seconds, doubling up to 30 minutes); a Broker is never used instead. When a Broker replaces
the local provider mid-download, the download stops and its partial files are removed.

On an offline machine, turn it off and install from files you downloaded elsewhere:

```bash
graphit config --global set models.auto_download false
graphit models install embeddinggemma2 --file <path>
graphit models install bge-reranker-v2-m3 --file <path>
```

The daemon computes vectors in the background; search uses the vectors that already exist.
Each text is sent once: a code entity embeds its own text (its doc comments and body, with each
nested entity reduced to its doc summary and first line, since that entity has its own vector),
and members, single-line nested entities and data leaves stay in their container's text. A Knowledge
page embeds one text per heading section. A text longer than the model window (8192 bytes, or
less when the Broker's `max_input_bytes` or its model's `max_input_tokens` is smaller) is split
at line and paragraph breaks into windows that are stored with the same entity or section, and
a hit is the entity or page ranked by its best window. Vectors are reused by content: the same
text in the same embedding space, at any path or after a rename, is not sent again.

```bash
graphit ast search "retry on timeout" --mode hybrid
graphit knowledge search "retry on timeout" --mode semantic
```

Modes: `fts` (lexical, no model), `semantic`, `hybrid`. `ast search` defaults to `semantic`;
Knowledge, Memory and Task search default to `fts`. Turn vector work off with
`graphit config --global set modules.embedding false`.

## Reranking

```bash
graphit config --global set search.rerank true
```

The local provider downloads the reranker with the embedding model; that does not enable it,
`search.rerank` does (globally or per project). In the
web UI, **Code → Advanced** offers *Use configuration / On / Off*. **Status** shows each configured
model, whether its last call worked, and the device (CPU, Vulkan or Metal) it ran on.

Local models load on first use and unload after `models.idle_timeout_seconds` (default 300) idle.

## CPU, GPU and remote services

Model execution is configured on the installation's one **provider** (see
[Remote sharing](remote-sharing.md#providers-and-accounts)). A fresh installation runs the local
provider on CPU, active, with no login. To choose devices, configure a local provider; it replaces
the current one and is active at once:

```bash
graphit provider add workstation --type local \
  --embedding-mode local --embedding-device cpu \
  --rerank-mode local --rerank-device vulkan --rerank-device-id 0
```

Devices: `cpu`, `vulkan` (Linux, Windows), `metal` (macOS) or `auto`. On Linux and Windows the CPU
backend matching the host's instruction set loads at startup, and `vulkan` uses any GPU with a
Vulkan driver (NVIDIA, AMD, Intel); `auto` uses the CPU on a host without a Vulkan loader or
device. Each service has a mode: `local` (this machine), `direct` (a remote API: OpenAI,
OpenAI-compatible, Cohere, Voyage, Google Gemini, Jina), `broker` (your Graphit Broker) or
`disabled`. A new local configuration (another model, device or remote
API) replaces the previous one; when it changes the embedding space, the indexes re-embed.

A remote OpenAI-compatible embedding endpoint:

```bash
graphit provider add remote-ai --type local \
  --embedding-mode direct --embedding-protocol openai-compatible \
  --embedding-endpoint https://ai.example.com/v1/embeddings \
  --embedding-model my-embedding-model --embedding-model-revision 2026-10 \
  --embedding-recipe retrieval-v1 --embedding-dimensions 768 \
  --rerank-mode disabled
graphit login --provider remote-ai --profile remote-ai --username me \
  --embedding-api-key "$EMBEDDING_API_KEY"   # stores the key on the provider's sign-in
```

The endpoint is the full request URL. Revision and recipe are labels you choose; change them when
the remote model changes so old and new vectors are not mixed.

## Which provider runs the models

- **Broker.** When a Broker is configured (it is then the installation's one provider), every
  embedding and rerank call goes to the Broker's `/v1/embeddings` and `/v1/rerank`, for indexing
  and for search, across code, Knowledge, Memory, Tasks, installed contexts and Live, and so do
  the calls of web UI users and remote MCP clients signed in through it. The local provider is
  disabled: the local model server is not started and no model is downloaded, even before the
  installation signs in. The Docker image and the Compose server and workers run this way.
- **Local provider.** With no Broker, the local provider is the active one. Graphit runs the
  models itself in `graphit-model-server`, for each service in `local` mode, and downloads them
  when the provider becomes active (see above). A local provider may also use `direct` mode per
  service; nothing is downloaded for those.
- **No fallback.** Under a Broker, Graphit never falls back to local or direct models. If the
  Broker does not offer embeddings, there are no vectors: indexing finishes without them (code,
  Knowledge, Memory and Tasks; `graphit index status` shows `embeddings` `no_model` with reason
  `no_embeddings_service`, and an indexing worker's job reports `embeddings: none`). With no model at all (no Broker
  embeddings, no local model installed), semantic search answers with lexical ranking and
  reports `"semantic": {"state": "none", …}`, in every module. If the Broker does not offer
  rerank, there is no rerank.

Vectors carry the identity of the space that made them (the Broker's `space_id`, or the local or
direct model and revision). A query is embedded by the same provider, and vectors from another
space are never compared with it.

## Signing in, signing out and switching provider

The installation has one provider and one embedding space: the one of its active sign-in.
Configuring a provider (a Broker replacing the local provider or another Broker, the local provider
replacing the Broker, a new local configuration), signing in to a Broker (`graphit login`,
`graphit init --broker`), signing out, removing the Broker and `graphit provider update` change
it, and the running daemon follows at once, without a restart:

1. **Invalidation.** Vectors of another space are no longer used. Vectors already in the new
   space (the same Broker `space_id`, or the same local model) are kept.
2. **Re-embedding.** The background services re-embed, through the new provider, everything that
   is pending or was in another space: code, Knowledge, Memory and Tasks. Removing the Broker
   makes the local provider active again: it re-embeds with the local models, downloading them
   first when they are not installed (no vectors until then). Signing out of a Broker that
   stays configured leaves no active provider, and no vectors are made until the next sign-in.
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

A browser user or MCP client signs in through the installation's Broker, the only one it has,
and uses it for every call it makes, including the embedding of its search queries and rerank.
The indexes are the installation's, embedded through the same Broker, so the session searches
them fully (`semantic` `complete` once they are embedded). A shared server stays signed in with a
Broker **service credential** (`graphit login --service-credential-file`, or
`graphit init --broker … --service-credential-file`), which never needs a browser or a refresh
([shared server](remote-sharing.md#run-a-shared-server-in-a-container)). While the installation
itself is not signed in, its indexes have no vectors in the Broker's space: semantic search then
reports `none` and answers with lexical ranking. Graphit keeps one index per project, in one
space. Replacing or removing the Broker ends the web sessions and MCP tokens of the old one at
once; people sign in again through the new Broker, without a daemon restart.

## Start with a Broker

```bash
graphit init --broker https://broker.example.com            # opens the browser to sign in
graphit init --broker https://broker.example.com --device   # code sign-in, no browser
graphit init --broker https://broker.example.com \
  --service-credential-file /etc/graphit/credential         # a server: a service credential
```

`--broker` configures the Broker as the installation's one provider (named `broker`, or
`--broker-provider <name>`) with the Broker's embedding and rerank, replacing the provider
configured before and saying which, signs in and makes it active before the daemon starts. No
local model is used or downloaded. Without a Broker, the installation starts with the local
provider active and downloads its models.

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
