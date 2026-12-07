# Graphit design system

The visual and interaction rules of the Graphit Code web UI (`ui/`). Use it when you design a
screen, change a component or review UI work. The Graphit Broker administration UI uses the same
system, copied into its own repository; there is no shared package, so a change to a token or a
component is made in both.

- [Foundations](design_system/foundations.md): colour, type, spacing, radius, elevation, motion,
  icons, themes.
- [Components and patterns](design_system/patterns.md): the shell, page layouts, primitives,
  states, forms and dialogs, accessibility, language.
- App structure, routes and the API it calls: [Servers and CLI → Web UI](../architecture/servers-and-cli.md#web-ui).

## What the UI is for

Developers who run coding agents use Graphit Code for long stretches, mostly to see what their
agents produced and to steer them. The areas follow those jobs, not the server's modules:

| Area | Job |
|---|---|
| Now | See what agents are doing in this project and what needs a person |
| Work | Read sessions and tasks; change status, flag, leave a note or a progress update |
| Code | Find code and read a symbol with its callers, calls and impact |
| Memory | Recall and curate what agents remember, for the project and for you |
| Docs | Read and search the project's documentation; ask about it in Live search |
| Live search | Ask an agent about one or more systems; follow its steps and open what it cites |
| Hub | Install and maintain context your organisation shares (Broker) |
| Status | Check the daemon, indexing, models and Dream; connect an agent |

The UI shows only what the daemon says is available (`GET /api/capabilities`): a feature that is
off is absent, never a page that fails.

## Principles

1. **Calm and precise.** Neutral greys, one accent colour, four semantic colours. Hierarchy comes
   from type, spacing and alignment, not from boxes and colour.
2. **Start from the decision.** Each screen answers one question first (what is running, what
   changed, what calls this); details sit one step away.
3. **Plain words.** No raw JSON, internal identifiers or jargon ("revision", "native",
   "admitted"). Identifiers, paths and code are shown in mono, and only when they help.
4. **Every view has its states.** Loading (skeletons), empty (what fills it and how), error
   (what happened, next to the content, with Retry).
5. **Actions say what they change.** Destructive or hard-to-undo actions confirm and state their
   impact; others apply at once, confirm next to the action or in a toast, and offer Undo when
   the server can undo.
6. **One layout from phone to wide desktop.** No horizontal page scroll from 360 px; long content
   scrolls inside its own region.
7. **Keyboard and screen reader first-class.** Every action is reachable by keyboard, focus is
   always visible, controls are labelled.

## Brand

The mark is a pair of opposing brackets ("bounded context") in a rounded tile:
`ui/public/logo.svg` and `ui/public/favicon.svg`. Use the files; do not redraw the mark. Naming:
"Graphit" for the umbrella, "Graphit Code" and "Graphit Broker" for the products.

## Where things live

| Concern | Source (`ui/src/`) |
|---|---|
| Tokens, theme variables, base styles, markdown prose | `styles/index.css` (contrast checked by `styles/tokens.test.ts`) |
| Fonts (self-hosted, Latin subsets) | `styles/fonts.css` |
| Primitives | `components/ui/*` |
| Shell: rail, top bar, tabs, palette, switcher | `components/shell/*` |
| Page header, back link, section title | `components/page.tsx` |
| Domain pieces: status, flag, actor | `components/domain.tsx` |
| Markdown renderer | `components/markdown.tsx` |
| Areas | `features/<area>/*` |
| Routes, capability gate, project and palette state | `app/*` |
| API client, schemas (zod), hooks (React Query) | `api/*` |
| Strings (English and Brazilian Portuguese) | `i18n/locales/{en,pt-BR}.json` |
| Mock API for development and tests | `mocks/*` (never in the built file) |

## Changing the system

1. Reuse a component or pattern before adding one; a new one gets a reason in its doc comment.
2. Check both themes, both languages, keyboard use, and 375, 900 and 1440 px widths, with long
   names and long paths.
3. A token change keeps the contrast test green and is mirrored in the Broker UI.
4. Update the tables in these pages in the same change.
