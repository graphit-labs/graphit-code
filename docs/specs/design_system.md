# Graphit design system

Shared visual and interaction reference for **Graphit Code** (the `ui/` app), **Graphit Broker**
(administration and sign-in, separate repository) and the **public site** (`docs/site/`). Use it
when designing a screen, changing a component or reviewing UI work.

- [Foundations and tokens](design_system/foundations.md) — color, typography, spacing, layout, motion, icons.
- [Components and patterns](design_system/patterns.md) — navigation, page compositions, shared primitives, forms, dialogs, states, accessibility.
- Code routes and app structure: [UI architecture](../architecture/ui.md).

There is no shared component package: each surface implements the rules locally, using the same
semantic roles.

## Product frame

Graphit surrounds a probabilistic model with an engineering layer: source-backed context,
durable decisions, explicit ownership and resumable work. The UI follows that sequence:

| Stage | Question for the user | Evidence shown |
|---|---|---|
| Context | What code, knowledge and prior decisions apply here? | AST/source, Knowledge pages, project/personal Memory |
| Execution | What are we delivering, who owns it, what's next? | Sessions, tasks, ownership, next actions |
| Evidence | Why is this work considered complete? | Checks, lifecycle history, linked records |

| Surface | Job | Composition |
|---|---|---|
| Code | inspect and coordinate engineering work | persistent navigation and project context, catalogues, reading dossiers, investigation tools |
| Broker admin | govern identity, access and shared services | authorized inventory first, then scoped editors |
| Broker sign-in | complete one identity step | brand bar, transaction context, one server-rendered form |
| Site | explain value and adoption | editorial sections, install and docs links |

## Design rules

1. **Start from the work.** Define the user's decision, source of truth and next action before
   choosing a layout.
2. **Keep context visible.** Project, version, scope and identity stay visible where they affect
   an operation. Display names never replace exact identifiers in exact operations.
3. **Show evidence, not implied confidence.** Statuses, counts and completion come from domain
   data; illustrative content is labelled.
4. **Make continuity inspectable.** Intent, owner, next step, decisions and checks are readable
   across sessions; a chat transcript is not the information architecture.
5. **Manage density with hierarchy.** Navigation → page purpose → context → primary work →
   supporting detail. Prefer spacing, alignment and type over extra colors or cards.
6. **Make state changes legible.** Distinguish selection, editing, pending, confirmed and failed.
   The backend stays authoritative for permissions and lifecycle.
7. **One visual language, adapted to the job.** Code is dense, Broker deliberate, the site
   spacious; roles, mark and interaction rules are shared.
8. **Preserve access.** Responsive layouts may recompose but keep core actions, readable content
   and keyboard access.

## Brand

Calm, precise, editorial: navy structure (`#142449`), cobalt action (`#3155D9`), cool neutral
surfaces (`#F3F6FC`), ink text (`#202D45`), teal success (`#16806A`). No ornamental gradients,
glows, glass effects or stock AI imagery.

The mark is a pair of opposing brackets ("bounded context"). Use the supplied assets; do not
redraw it. Product chrome uses a 34 px tile with 8 px radius.

| Asset | Source |
|---|---|
| Code logo / favicon | `ui/public/logo.svg`, `ui/public/favicon.svg` |
| Site logo | `docs/site/assets/logo.svg` |
| Broker favicon | Broker `crates/broker-server/assets/favicon.svg` |

Naming: "Graphit" for the umbrella, "Graphit Code" and "Graphit Broker" for products.

## Source ownership

| Concern | Source |
|---|---|
| Code tokens and global CSS | `ui/src/index.css`, `ui/tailwind.config.js` |
| Code shell and routes | `ui/src/App.tsx`, `components/layout/{AppShell,Sidebar,WorkspaceSelectors,WorkspaceRefresh}.tsx` |
| Code work-surface primitives | `components/shared/EngineeringUI.tsx`, `engineering.css` |
| Code dialogs, toasts, selects | `components/shared/ModalPortal.tsx`, `Toast.tsx`, `StyledSelect.tsx` |
| Code theme | `ui/src/hooks/useTheme.ts` |
| Site | `docs/site/index.html`, `styles.css`, `site.js` |
| Broker admin | Broker `crates/broker-presence/assets/admin/index.html` |
| Broker sign-in | Broker `crates/broker-presence/src/templates/oauth/` |

`components/` paths are relative to `ui/src/`.

## Themes

| Surface | Selector | Persistence |
|---|---|---|
| Code | `.dark` / `.light` on the root element | `localStorage['graphit-theme']`, then system preference; `graphit-theme-change` event syncs controls |
| Broker admin | `body.dark` | `graphit-broker-theme`, default light |
| Site | `html[data-theme="dark"]` | `graphit-site-theme`, default light |
| Broker sign-in | light only | — |

Theme preferences are not shared across surfaces.

## Screen brief

Before implementing a new screen, answer:

```text
User and goal:
Starting state and prerequisites:
Project / identity / resource scope:
Authoritative data and allowed actions:
Primary action and observable completion:
Supporting information and progressive disclosure:
Loading / empty / filtered-empty / error / forbidden / stale states:
Keyboard, narrow-screen and long-content behavior:
Existing pattern to reuse; any justified exception:
```

## Changing the system

1. Reuse an existing pattern's semantic role and behavior; add a new pattern only when none fits.
2. Specify keyboard, focus, narrow-screen, both themes, pending/empty/error and long content.
3. A token or mark change is reviewed on every consuming surface (Code, Broker admin, Broker
   sign-in, site) and both themes.
4. Update the token tables and patterns here in the same change as the code.
