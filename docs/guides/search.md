---
title: "Search"
description: "One ranked search over tasks, sessions, memories, Answers, Knowledge and code, with date filters and a timeline."
---

# Search

`graphit search` (the `graphit_search` tool for agents, and `POST /api/search` for the web UI) asks
one question of everything Graphit keeps about a project at once:

| Kind | What it searches |
|---|---|
| `task`, `session` | [Tasks](tasks.md): the work, its plans and progress |
| `memory` | [Memory](memory.md): the project's memories and your personal ones |
| `answer` | [Answers](answers.md): your saved explanations and those shared with the project |
| `knowledge` | [Knowledge](knowledge.md): the project's documentation pages |
| `ast` | [Code](code-investigation.md): symbols in the code graph |

Each module ranks its own records; Graphit merges the rankings into one list with reciprocal rank
fusion, so an item ranked high by its module ranks high overall, whatever the module's own scores
look like. Open a hit with its module's tools (`task get`, `memory get`, `answer get`,
`knowledge get`, `ast source`).

Agents are told to start here: one call recalls the decisions, past work, explanations, docs and
code about a request, instead of five.

## Asking

```bash
graphit search "webhook retries"
graphit search "webhook retries" --kind memory,answer --since 30d --sort recent
graphit search "billing" --sort timeline --period week --since 2026-10-01
```

| Option | Meaning |
|---|---|
| `text` | what to look for (required) |
| `--mode` | `hybrid` (default), `fts` (words) or `semantic` (meaning) |
| `--kind` | only these kinds; repeat or comma-separate. Default: every kind |
| `--scope` | `project`, `user` (only your personal memories and Answers) or `all` (default) |
| `--since`, `--until` | only hits updated in this window: an RFC 3339 time, a date (`2026-11-30`; as `--until` it includes the whole day) or a span back from now (`7d`, `2w`) |
| `--sort` | `relevance` (default), `recent` (newest first) or `timeline` (oldest first, in buckets) |
| `--period` | timeline bucket: `day`, `week` (ISO, Monday to Sunday) or `month`. Default: chosen from the hits' span |
| `--limit` | at most 100 hits (default 20) |
| `--project` | the project to search (default: the current checkout) |

The agent tool takes the same fields: `text`, `mode`, `kinds`, `scope`, `since`, `until`, `sort`,
`period`, `limit`, `project`.

```json
{"text": "webhook retries", "kinds": ["memory", "answer"], "since": "30d", "sort": "recent"}
```

## The result

```json
{
  "mode": "hybrid", "sort": "relevance", "total": 3,
  "hits": [
    {"kind": "memory", "id": "01J…", "scope": "project", "title": "Webhooks are retried by the queue",
     "snippet": "The handler must stay idempotent…", "score": 0.0325,
     "created_at": "2026-11-02T10:04:11Z", "updated_at": "2026-11-20T08:15:00Z", "version": "main"},
    {"kind": "ast", "id": "src/webhooks.rs::retry", "scope": "project", "title": "retry",
     "score": 0.0164, "created_at": null, "updated_at": null, "version": "main"}
  ],
  "legs": [
    {"kind": "task", "scope": "project", "status": "ok", "count": 0},
    {"kind": "memory", "scope": "user", "status": "skipped", "reason": "permission", "count": 0},
    {"kind": "knowledge", "scope": "project", "status": "degraded", "reason": "model_unavailable", "count": 1}
  ]
}
```

- **`hits`** carry the kind, the record's `id`, whose it is (`scope`), a title and snippet, the
  fused `score` and the record's dates. Project hits name the project `version` they were read
  from. Code has no dates.
- **`total`** counts the merged hits before `limit`.
- **`legs`** say what was searched. A module is searched once per scope (project and user memories
  and Answers are separate legs):
  - `ok`: searched;
  - `degraded`: searched by words only, because no embedding model is available for meaning
    search (`reason`), or the module returned only part of its results;
  - `skipped`: not searched, with the `reason`: `disabled` (the module is turned off),
    `permission` (you may not read it), or `unavailable` (not served here, for example personal
    records in a role, or task records of an installed context);
  - `failed`: the module answered with an error (`code`), or did not answer in time
    (`deadline`). The other modules' hits are still returned.

A search never reads more than you could read with the module's own tools: each module is asked
with your own access, and your personal memories and Answers are only ever yours.

## When things happened

`since` and `until` keep only hits updated in that window, so code hits (undated) are left out.
`--sort recent` lists the newest first. `--sort timeline` lists the hits oldest first and groups
them into buckets:

```json
"timeline": {
  "period": "week",
  "buckets": [
    {"key": "2026-W45", "start": "2026-11-02", "end": "2026-11-08", "count": 2,
     "kinds": {"session": 1, "task": 1}, "ids": ["session:01J…", "task:01J…"]}
  ],
  "undated": {"count": 1, "kinds": {"ast": 1}, "ids": ["ast:src/webhooks.rs::retry"]}
}
```

Buckets follow UTC: days are `YYYY-MM-DD`, weeks are ISO weeks (`YYYY-Www`, Monday to Sunday;
the first days of January can belong to the last week of the year before) and months are
`YYYY-MM`. Without `--period`, a span of up to a month is bucketed by day, up to six months by
week, and longer by month. Hits without a date are counted under `undated`.

## In the web UI

The **Search** page (`/search`, also *Search everything for “…”* in the
<kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>K</kbd> palette) runs the same search for the selected project
and for you:

- kind chips narrow it to tasks, sessions, memories, Answers, docs or code (none picked means
  all); *All*, *This project* and *Personal* pick whose records;
- *Period* limits it to the last 7, 30, 90 or 365 days, or to two dates; *Order* sorts by best
  match, most recent, or lays the matches out on a timeline grouped by day, week or month
  (*Group by*, automatic by default), each period with its count per kind and code under
  *Undated*; *Matching* picks words, meaning, or both;
- *Sources* shows each leg with its count, or why it was skipped, answered by words only
  (`degraded`) or failed;
- each match opens its page: the task or session, the memory, the Answer, the docs page or the
  symbol.

The filters live in the page's address, so a search can be bookmarked or shared.

## Where it is available

| Surface | Searches |
|---|---|
| `graphit search`, the `graphit_search` tool of `graphit mcp` and `/mcp` | every kind, project and personal |
| Helper agents (Scout, Tracker, Scribe) | the kinds their role may read, in the run's project only |
| Live search with a Broker account | the selected project's Knowledge, your Answers and the shared ones, and the selected code (the service mesh through `graphit_mesh`) |
| `POST /api/search` of the web UI, local and Broker | every kind you may read |

## Search modes and models

`hybrid` and `semantic` need an embedding model (see [AI models](ai-models.md)). Without one, each
module falls back to words (`fts`) and its leg is reported as `degraded`; the search still
answers. With a [Broker](remote-sharing.md) associated, the Broker serves the models.
