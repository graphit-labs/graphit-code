# Components and patterns

## Shell

| Width | Navigation |
|---|---|
| ≥ 1024 px | Left rail with labels, collapsible to icons; top bar |
| 768–1023 px | Rail collapsed to icons; top bar |
| < 768 px | Top bar; bottom tab bar (Now, Work, Code, Memory, More); *More* opens a sheet with the rest |

The top bar holds the **project switcher** (the one project context of the app: every area reads
it), the **command palette** trigger (<kbd>Ctrl</kbd>/<kbd>⌘</kbd>+<kbd>K</kbd>: areas, projects,
sessions, symbols, memories, docs pages, theme), *Preferences* (theme, language) and the account
menu. Areas that the daemon does not offer (`/api/capabilities`) are not in the navigation and
their routes show "not found".

With a Broker account and no session, a **sign-in page** replaces the shell: the product mark, one
sentence, and one button per Broker provider (`components/shell/SignIn.tsx`).

## Page layouts

- **Page** (`components/page.tsx`): centred column with a `PageHeader` (title, description,
  metadata, actions). Now and Status use it, with a two-column grid on wide screens.
- **List and detail** (Work, Memory, Docs): the list is a fixed-width pane, the detail fills the
  rest; on narrow screens the detail is its own route with a `BackLink`. Selection is the URL, so
  every record has a link.
- **Conversation** (Live search): searches in the list pane; the detail is the new-search form or a
  transcript. Questions are right-aligned bubbles, agent steps are collapsed one-line rows ("Searched
  code for “retry”") that open to the arguments and result, answers are markdown whose `graphit:`
  citations open the cited record in its area and project. The follow-up box sits under the
  transcript; *Stop* and *Close search* are in the header.
- **Catalogue and in-place reader** (Hub): one search over everything shared, with kind and
  publisher filters, as a list; the picked item opens beside it (its own view with a `BackLink` on
  narrow screens). What can be read is read right there (`features/hub/ContextReader.tsx`: search,
  then a source or page view with *Back to results*), and the install action sits next to it, so
  reading never requires installing.
- **Search and result** (Code): one search box, results list, then the symbol view (source next to
  callers, calls and impact; stacked on narrow screens). Rarely used settings sit under
  *Advanced*.

Grid and flex children that hold long mono text get `min-w-0` or a `minmax(0,1fr)` track so the
text truncates or wraps instead of widening the page.

## Primitives (`components/ui/`)

shadcn-style components on Radix primitives:

| Component | Notes |
|---|---|
| `Button` | variants primary, secondary, ghost, soft, danger, link; sizes sm, md, icon, icon-sm; 44 px tall on coarse pointers |
| `Input`, `Textarea`, `Field`, `Label` | `Field` wires label, hint and error to the control |
| `Select`, `Segmented`, `Switch`/`Checkbox` | segmented for 2–4 view or filter choices, select for more |
| `Dialog`, `Sheet`, `ConfirmDialog` | `ConfirmDialog` (alert dialog) states the impact in plain words |
| `DropdownMenu`, `Popover`, `Tooltip` | menus for actions and choices; tooltips only repeat visible meaning |
| `Tabs` | for sections of one page that link (Hub) |
| `Toast` | outcome of an action, with an optional action (Undo) |
| `Badge`, `StatusDot`, `Progress`, `Kbd` | tones match the semantic colours |
| `Card`, `Separator`, `Skeleton`, `SkeletonList` | |
| `EmptyState`, `ErrorState` | the designed empty and error states |
| `CopyButton`, `RelativeTime` | "Copied" confirmation in place; relative time with the exact time in a tooltip |
| `Command` | `cmdk` palette |

Domain pieces (`components/domain.tsx`): `StatusBadge`/`StatusIcon` for task status,
`FlagBadge`, `BlockedBadge`, and `Actor`, which shows a name and an icon for a person, an agent or
an unknown actor from the `actors` map the daemon sends with each reply.

`Markdown` (`components/markdown.tsx`) renders docs and memories with react-markdown and GFM.
Raw HTML is never rendered and links are sanitised; links to other indexed pages stay inside the
app, other links open in a new tab; fenced code uses the source view without line numbers.

## States

- **Loading:** skeletons shaped like the content, labelled for screen readers.
- **Empty:** says what fills the view and how (an agent saving a memory, `graphit init`, a
  publisher sharing artifacts); a filtered-empty list offers *Clear filters*.
- **Error:** in place of the content it belongs to, with the reason in words (`lib/errors.ts`
  maps server codes) and *Retry*. A section that fails does not hide the others.
- **Pending:** the triggering control is disabled and shows progress; lists keep the previous
  result while a new query loads (`aria-busy`).

## Actions and forms

- Changes that are easy to reverse apply at once and confirm with a toast; status changes offer
  *Undo*.
- Destructive or broad changes (cancel a task, delete a memory, remove an installed artifact) use
  `ConfirmDialog`, naming the record and its impact ("agents will stop receiving it").
- Forms are real `<form>`s: Enter submits, required fields say so after the first attempt, errors
  sit under their field and are announced.

## Accessibility

Landmarks and headings on every page; one `h1` per view. Focus is visible (2 px `ring`), never
trapped outside dialogs, and returns to the trigger when a dialog closes. Lists of links use
`aria-current` for the open record. Colour never carries meaning alone: statuses also have an
icon and a word. Touch targets are at least 44 px on coarse pointers.

## Language

Every string is in `i18n/locales/en.json` and `pt-BR.json`; a test fails when the key sets differ.
Technical terms (rerank, embeddings, Hub, MCP, Cypher) stay in English in Portuguese text. Plurals
use i18next `_one`/`_other` keys; dates and relative times use `Intl` with the current language.
