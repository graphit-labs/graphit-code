# Foundations

Every colour, radius, shadow and type step is a CSS variable in `ui/src/styles/index.css`. Light
values sit on `:root`, dark values on `.dark`. Tailwind utilities map to these names in `@theme`
(`bg-surface`, `text-fg-muted`, `border-border-strong`, …); components never use raw colours.

## Colour

Neutral greys, one accent (Graphit blue) and four semantic colours. Each colour that carries text
has a `-soft` background and a foreground that passes WCAG AA on it.

| Role | Tokens | Use |
|---|---|---|
| Page and surfaces | `bg`, `surface`, `surface-2`, `surface-3`, `overlay` | page, cards and panes, hover and wells, pressed, dialog scrim |
| Lines | `border`, `border-strong`, `border-input` | dividers, hovered cards, form controls (3:1) |
| Text | `fg`, `fg-muted`, `fg-subtle` | body, secondary, hints and placeholders |
| Accent | `accent`, `accent-hover`, `accent-fg`, `accent-soft`, `accent-soft-fg` | primary actions, links, selection, focus |
| Success | `success`, `success-soft` | done, healthy |
| Warning | `warning`, `warning-soft` | flagged, needs a model, important |
| Danger | `danger`, `danger-hover`, `danger-fg`, `danger-soft` | errors, blocked, destructive actions |
| Info | `info`, `info-soft` | neutral notices |
| Focus | `ring` | the 2 px focus outline |
| Code | `code-bg`, `code-line`, `code-highlight`, `syn-*` | source views and syntax colours |

`styles/tokens.test.ts` checks every text pair (4.5:1) and control boundary (3:1) in both themes.

## Type

Inter (sans) and JetBrains Mono (mono), variable fonts self-hosted from `@fontsource-variable`.
Only the Latin and Latin Extended subsets are embedded; other scripts fall back to system fonts.
The UI makes no font or network request of its own.

| Step | Size / line | Use |
|---|---|---|
| `text-xs` | 12 / 16 | badges, captions |
| `text-sm` | 13 / 20 | secondary text, metadata |
| `text-base` | 14 / 22 | body (inputs use 16 px on touch screens) |
| `text-md` | 16 / 24 | section and dialog titles, prose |
| `text-lg` | 20 / 28 | symbol names, prose h2 |
| `text-xl` | 24 / 32 | page titles |

Numbers in lists and tables use `tabular`. Identifiers, paths, keys and code use the mono family.
Section labels are small caps (`text-sm font-semibold uppercase tracking-wide text-fg-muted`).

## Space, radius, elevation

Spacing follows Tailwind's 4 px grid. Radii: `sm` 4, `md` 6 (controls), `lg` 8 (cards, panes),
`xl` 12 (dialogs). Shadows `sm`, `md`, `lg` for cards, popovers and dialogs; dark mode uses darker
shadows and relies on borders for separation.

## Motion

Short and functional: fades and pops of 140 ms for popovers and dialogs, slides of about 200 ms
for sheets, a shimmer for skeletons. `prefers-reduced-motion` reduces all of it to a single frame.

## Icons

`lucide-react`, 16 px in controls and lists (14 px in dense rows), stroke matching the text
colour. Icons next to text are `aria-hidden`; icon-only buttons carry an `aria-label` and a
tooltip.

## Themes and language

The theme follows the system by default; *Preferences* overrides it (`localStorage
graphit.theme`). An inline script in `index.html` sets `.dark` before the first paint, so the
wrong theme never flashes. The language follows the browser (any Portuguese locale gets
Brazilian Portuguese) and can be switched in *Preferences* (`graphit.lang`); `<html lang>`
follows it.
