# Components and interaction patterns

[Design system](../design_system.md) · [Foundations](foundations.md)

Rules for new and changed UI, with the Code components that implement them. Paths are relative
to `ui/src/components/` unless stated otherwise.

## Information architecture

Code navigation is grouped by purpose:

| Group | Destinations |
|---|---|
| Engineering | Workspace, sessions, tasks (Gantt, explorer), Live investigation when enabled |
| Project context | Code (AST), Knowledge, project Memory, personal Memory |
| Shared ecosystem | Hub installed libraries, registry, project artifacts, upload |
| Operations | Ecosystem (projects), daemon, Dream |

- `AppShell` owns global navigation and the header. Its `WorkspaceSelectors` group is the
  **only** place for the global Project, Version and Agent controls on every route, including
  mobile. Pages add local domain context only; no page adds another sidebar or repeats global
  selectors.
- Project, version and agent are independent: changing one never silently changes another. The
  version is remembered per project.
- Each domain (Task, AST, Knowledge, Memory, Now, Hub) loads its own authorized project
  inventory; a selection preference may carry across modules but access never does. If the
  preferred project/version is unavailable, show that state instead of switching. Project labels
  come from the inventory's configured name (falling back to the ID), never from a directory name.
- Record URLs carry `project_id` and `project_version`.

Broker groups Workspace, Identity & access and Operations; inventory comes before editing.
The site follows a content journey: proposition → approach → product roles → adoption →
install → docs.

## Page compositions

| Composition | Use when | Hierarchy | Narrow screens |
|---|---|---|---|
| Workspace overview | orientation and a starting action | purpose, job chooser, project metadata | stack sections |
| Catalogue / detail | select one record from many | scope, search, filters, bounded results → exact detail | catalogue then detail, with a return path |
| Code investigation | locate implementation and impact | search or Cypher → relationship map → source and typed relations | results, source and controls stack |
| Administrative editor | change access or identity | inventory, consequences, grouped fields, outcome | stack; focus the actual editor |
| Authentication | one server-defined identity step | brand bar, context, current form | one column |
| Editorial | evaluate or adopt Graphit | claim, model/evidence, action | reflow sections |

Use cards only for meaningful objects or sections; tables for comparison, lists for selection,
prose for explanation, source panels for exact text.

### Column roles

Shared tokens in `shared/engineering.css`:

| Token | Proportion | Use |
|---|---|---|
| `--work-columns-detail` | `1fr / 1.65fr` | catalogue → detail (contexts, inspectors, Live brief) |
| `--work-columns-support` | `1.65fr / 1fr` | content/form → supporting context (publication, dossiers, provenance) |

`WorkPage` defines the `work-surface` container; two-column compositions stack at ≤ 900 px of
available content width (the memory editor's `work-dialog` container stacks at 760 px). Tables
and code scroll inside their region; the page never scrolls horizontally. AST search results keep
a bounded 220–300 px list so source has room.

## Shared primitives

`shared/EngineeringUI.tsx` and `shared/engineering.css`:

| Primitive | Responsibility |
|---|---|
| `WorkPage` | scrollable work surface, one per page |
| `WorkHeader` | `title`, `description`, optional local `context` and `actions` (never global selectors) |
| `WorkSection` | one decision or evidence region; stable `id` for dossier navigation |
| `WorkSearch` | labelled controlled search input |
| `WorkTabs` | peer views with roving focus (arrows, Home, End) |
| `FactList` | definition list; empty → em dash, zero stays zero |
| `RecordLink` | selectable record row with metadata |
| `WorkNotice` | contextual message; `error` tone uses `role="alert"` |
| `WorkEmpty` | explains an empty region with an optional recovery action |
| `WorkBadge`, `WorkStatusBadge` | metadata and status badges |
| `SessionTaskProgress` | completed/total linked tasks; text is authoritative, `No tasks` at zero |

CSS structures: `.work-button` (+ `primary` / `danger`), `.work-toolbar`, `.work-table-wrap`,
`.work-table`, `.work-panel`, `.work-field`, `.work-form`, `.work-form-grid`, and for records
`.work-dossier`, `.dossier-nav`, `.dossier-layout`, `.dossier-content`, `.dossier-context`.

```tsx
<WorkPage>
  <WorkHeader title="Review delivery" description="Inspect the contract and its evidence." />
  <WorkSection title="Acceptance evidence" id="evidence">
    <FactList items={[["Revision", task.revision], ["Owner", task.owner]]} />
  </WorkSection>
</WorkPage>
```

## Component contracts

### Navigation and selects

- Links for destinations, buttons for actions. Expose current destination and expanded state.
- Mobile navigation is a modal `<dialog>`: focus contained, background inert, Escape closes and
  restores focus. The site's menu is non-modal.
- Project and Agent use themed Radix selects (portaled, keyboard and type-ahead, check on the
  selected item). Hub-sourced projects are grouped separately and show their immutable ID.
- All single-choice domain controls use `shared/StyledSelect.tsx`, including inside modals: the
  first Escape closes the select, the next closes the modal.

### Refresh

`WorkspaceRefreshProvider` owns the single Refresh button in the header. It reloads the global
catalogue, then every loader registered with `usePageRefresh` for the active route, waiting for
all of them. Pages do not add their own generic Refresh buttons. Drafts survive refresh.

### Async scope

Changing project, agent or document scope clears only data owned by that scope; drafts, view
preferences and an active Live investigation persist where their contract says so. Effects own
requests and cleanup: abort where possible, invalidate old request generations, reject late
responses. Never update parent state or write refs during render.

### Actions

| Kind | Use |
|---|---|
| Primary | the main next step of a decision region (verb + object, cobalt fill) |
| Secondary | related alternative (neutral/outlined) |
| Tertiary / link | navigation or lower emphasis |
| Destructive | irreversible or consequential change; names the target and uses `ConfirmModal` |
| Icon-only | familiar compact actions in dense tools; accessible name and visible focus required |

Prevent duplicate submission while pending; explain disabled controls when not obvious; never
use a disabled look to hide an authorization failure. Mobile hit areas are ≥ 44 px.

### Forms

1. Name purpose and scope before fields; labels are persistent (placeholders are examples).
2. Group fields by decision; keep help text next to its group.
3. Keep entered values on validation or network failure; attach errors to fields.
4. Confirm success only after the authoritative response; on conflict, explain that state
   changed and ask to review before retrying.
5. Preserve server validation, CSRF/revision protections and confirmations.

Broker authentication field names, form actions and template branches are protocol surfaces and
must survive visual changes.

### Lists, tables, badges

- Keep scope and filters visible; distinguish "no records yet" from "no matches".
- A loaded page is not a total; show pagination honestly.
- IDs and paths in monospace with a wrapping or contained-scroll strategy.
- `WorkBadge`: 4 px radius, 11 px medium text, normal casing, thin border. Tones: `neutral`
  (types/tags), `info` (active work, policy such as Mandatory), `warning` (attention, Important),
  `success` (confirmed), `danger` (failure). `WorkStatusBadge` maps open/cancelled → neutral,
  in progress → info, completed/passed → success, failed → danger, blocked → warning.
- "Claimed" or "in progress" is not success. Toasts are transient, not an audit record.

### Dialogs

`shared/ModalPortal.tsx` portals to `document.body`, makes `#root` inert, locks scroll, handles
Escape, loops focus and restores it. Work dialogs combine `.work-modal-backdrop`, `.work-dialog`,
header, scrolling `.work-dialog-body` and footer, so actions stay reachable. Avoid nested modals
(no stack manager). Do not fix overlay issues with z-index inside isolated explorers; use the
portal or the native top layer.

### Markdown

Task/session prose, memory bodies, Knowledge documents, Live answers and artifact/project
descriptions use the shared Markdown renderer (`MarkdownContent`, `.markdown-preview` for compact
contexts). Titles, IDs, statuses, dates, commands, Cypher, source, JSON/YAML and CLI output are
rendered literally. Choose the viewer from the producer's content type, not by sniffing syntax.
Never put rich content inside a record-selection button. Raw/edit/copy/export keep the source.

### Investigation (AST)

`ast/ExplorerPage.tsx`, `QueryBar.tsx`, `CodePanel.tsx`, `RelationshipExplorer.tsx`.

- Search first; Search and Run query open the relationship map with visible progress.
- Resolve one indexed identity before traversal; ambiguous or missing identities stay explicit.
  Renderer node IDs are presentation-only.
- AI-generated Cypher is an editable draft: generation and execution are separate actions with
  separate states.
- Bounded lists and samples are labelled as bounded; result tables never become invented edges.
- Source shows immediately; supporting observations load on demand in a disclosure and are
  cancelled when it closes or scope changes.

### Records and reading

- Knowledge: library, reader and search results are peer views; generated answers are separate
  from maintained documents and cite sources.
- Memory: current-record catalogue and revision dossier; historical content is labelled; editing
  puts title/body first, then type, importance and mandatory policy.
- Record readers show outgoing references and incoming backlinks from the relationship API;
  unresolved targets stay visible without a link.

### Agent execution

Knowledge answers, Live investigations and AI Cypher drafts share `shared/AgentExecution.tsx`:

- One current status line, announced through a polite status region; animated dots only while
  running and disabled under `prefers-reduced-motion`.
- Execution details (progress, tool activity, stdout/stderr) are collapsed by default; tool call
  and result share one timeline item keyed by `tool_call_id`.
- Callers report real completion, failure and cancellation; stopping a spinner is not success.
- In Live, cited sources open as closable tabs beside the answer and activity (never modals),
  scoped to the investigation's installed contexts.

## State model

Every feature distinguishes: no selection, loading, not initialized, filtered empty, ready,
editing, submitting, success, validation failure, network/server failure (an uncertain mutation
is not a definite failure), permission/session failure, and stale/conflicting data. Do not reuse
one "No data" message for all of them.

## Accessibility and content

- Logical headings, landmarks, labels and accessible names; keyboard access to every operation;
  visible focus.
- Contrast ≥ 4.5:1 for text, 3:1 for large text and control boundaries, in both themes.
- Never rely on color, hover, animation or icons alone.
- Support zoom, long content, font fallback and reduced motion; scroll horizontally only inside
  content that needs it.
- Relationship views expose names, directions and types as readable, keyboard-operable content.
- Copy is direct and concrete ("Open sessions", "No projects match this filter"); avoid vague
  errors and claims the data does not support.
