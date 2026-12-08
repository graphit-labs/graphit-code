---
title: "Answers"
description: "Saved explanations: every Live search answer is kept, can be fixed, searched and shared with a project."
---

# Answers

An Answer is an explanation worth keeping: the question, its Markdown answer, and every revision
since. Each completed [Live search](ai-models.md) turn is saved as the asker's Answer, so a good
explanation is never lost in a chat history. Agents and people save more, fix them, and share the
useful ones with the project.

## Two scopes

| Scope | Holds | Shared with |
|---|---|---|
| `user` (default) | your Answers: every Live search answer you got, and those you saved | only you |
| `project` | Answers someone shared with the project | everyone who can read the project |

Shared Answers follow the project version, like project memory: each branch has its own view, and
with Git hooks installed they are snapshotted with commits. Your own Answers ignore projects and
branches.

## What an Answer keeps

- the **question** and the **document** (Markdown), with a title taken from the question unless
  you give one;
- where it came from: a Live search turn (session, project, agent and model), an agent, the CLI or
  the web UI;
- every **revision**, with a note on why it changed; deleted Answers keep their history;
- optional **references** to tasks, sessions, memories, Knowledge pages or other Answers, shown in
  the reference explorer like any other record.

A Live search turn is saved once: retrying the same turn returns the Answer it already made. If
saving fails, the turn still completes and reports that its Answer was not saved.

## Fixing an Answer

Change the whole document, or replace one quoted passage of it. The passage must occur exactly
once in the current document; otherwise the change is refused (`quote_ambiguous`). Every change
may carry the revision you read: when someone changed the Answer since, the change is refused
(`answer_changed`), so read it again and retry. Without a revision, the current one is used.

## Refining an Answer

Select a passage of an Answer (or nothing, for the whole of it) and ask to **correct**,
**clarify** or **expand** it, or **ask** a question about it. Graphit's default agent (the one
Live search uses) works on it once, read-only: locally it may look the claims up in the code and
docs through Graphit's tools, from the selected project's checkout. For a user signed in to the
web UI through a Broker it reads with the same tools web Live search has (the selected project's
Knowledge, that user's Answers and search), each call admitted again by the Broker as that user,
and only while the refinement runs. It returns a reply and the passage's new text (or, without a
selection, the whole new document); a question may leave the Answer as it is.

The result becomes the Answer's next revision, and the request with its reply joins the Answer's
thread (`answer get --thread`). Nothing is written when:

- the agent's output does not have the requested form (`invalid_output`);
- the Answer changed while the agent worked and the change no longer applies (`answer_changed`).
  A passage change is placed on the latest revision when the passage is still there; a whole new
  document is never merged.

One refinement runs per Answer at a time (`answer_busy`). In the web UI the progress streams as
the agent works; from the CLI, `graphit answer refine` waits and prints the reply and the new
revision:

```bash
graphit answer refine 01JG… "It is five retries, not three" --intent correct --quote "three times"
graphit answer refine 01JG… "Why does it back off?" --intent ask
```

## Sharing

Sharing moves one of your Answers into the project, with its whole history; it leaves your own
list (`answer shares` still shows it, as shared). Only the person who shared an Answer can unshare
it, which moves it back to their own Answers. Signed-in web users share into a project only when
the Broker lets them write that project's Answers.

## In the web UI

**Answers** in the UI's navigation lists your own Answers (*Mine*) and the ones shared with the
selected project (*Shared*), each with its origin, revision count and last change; the search box
searches them by words and meaning. Opening one (`/answers/user/<id>` or `/answers/project/<id>`)
shows:

- **Document**: the Answer rendered as markdown. Select a passage and a small menu offers
  *Correct*, *Clarify*, *Expand* and *Ask*; the panel beside it takes your instruction and sends
  the passage as it is in the markdown source. Without a selection the request is about the whole
  Answer. The agent's steps stream in as it works, and its result is saved as the next revision.
  Refining appears when your default agent can run here.
- **Conversation**: the question the Answer started from (with a link back to its Live search),
  every refinement with its reply and the revision it made, and every share.
- **History**: every revision, newest first, with who made it, when and why, and a word diff
  against the revision before it.

*Share* (on your own Answers), *Unshare* (on a shared Answer, only for the person who shared it)
and *Delete* each say what changes for whom before they act. When the Answer changed since you
opened it, or a refinement is still writing it, they say so and offer to read it again. An Answer
that was shared, unshared or deleted while you had its link open says which, and links to where
it went.

When a Live search answer is saved, the transcript shows *Saved as Answer* with a link to it.

## How agents use them

Agents search Answers before researching a question again, and save or fix one when you ask them
to keep or correct an explanation ("keep this explanation", "fix that answer: it is five retries").
They share only when you ask. The helper roles read project Answers; the Scribe role may also save
them, and no role shares. Live search agents read your Answers but never change them.

The tools are `graphit_answer_search`, `graphit_answer_get`, `graphit_answer_save`,
`graphit_answer_delete` and `graphit_answer_share`; see the [MCP tools](mcp_tools_reference.md#answers).

## From the CLI

```bash
graphit answer save --question "How are refunds retried?" --document-file refunds.md
graphit answer search "refund retries"
graphit answer get 01JG… --thread
graphit answer save --id 01JG… --replace "three times" --with "five times" --note "retry count"
graphit answer share 01JG…
graphit answer shares --state shared
graphit answer list --scope project
```

Every command is listed in the [CLI reference](../reference/cli.md#answers).

## Search

Answers are indexed like memories: text search always works, and meaning search uses the
configured embedding model (through the Broker when one is associated). Without a model, search
falls back to text and says so. `graphit memory index` builds or refreshes the Answers index too.

New and changed Answers are embedded in the background: project Answers when they are saved, and
your own Answers after each save, Live search turn or refinement, with your own embedding
service (a signed-in web user's goes through the Broker). Your own Answers are embedded only when
that service uses the installation's embedding space; otherwise, and after a failed pass, they
stay searchable by text until the next save or `graphit memory index --scope user`.

## Turning it off

`modules.answer: false` turns the module off for a project; when no project enables it, agents no
longer see the Answer tools. See [Configuration](configuration.md#modules).
