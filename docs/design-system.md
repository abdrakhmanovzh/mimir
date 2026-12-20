# Runic Mimir Design System

The source of truth for every Mimir interface: the GPUI desktop app and the built-in web app at `/`. Use tokens by role, never by raw hex.

## Palette

| Token | Dark: Basalt (default) | Light: Parchment (planned) | Role |
|---|---|---|---|
| `bg` | `#0E1113` | `#F3EFE6` | Window background |
| `surface` | `#15191C` | `#FBF8F1` | Inputs, cards, hovered rows |
| `raised` | `#1C2125` | `#E9E3D6` | Selected rows, active nav, hovered buttons |
| `line` | `#272D31` | `#D8D0C0` | 1px hairlines |
| `ink` | `#E8E3D8` | `#1E2224` | Primary text |
| `muted` | `#A29E94` | `#5C5A52` | Secondary text, kind glyphs |
| `faint` | `#8C897F` | `#5C5A52` | Metadata, placeholders |
| `bronze` | `#D4A254` | `#85591A` | The user: primary action, keyboard focus, user tags |
| `teal` | `#6FB3AE` | `#2A6E6A` | The Well: auto-tags, processing, Gardener proposals |
| `danger` | `#D9776A` | `#A33F33` | Errors, destructive actions |

Every text token has a contrast of at least 4.5:1 on `bg`, `surface`, and `raised`. `line` is for hairlines, not a background for text.

## Mark

Both marks use a 24×24 grid with the same strokes:

- Staves: `x = 5` and `x = 19`, from `y = 3` to `y = 21`
- Diagonals: `(5,3)→(19,12)` and `(19,3)→(5,12)`

| Mark | Size | Form |
|---|---|---|
| Well Bindrune | 24px and up | The strokes plus a bronze diamond, 4.5×6, centered at `(12, 16.5)` |
| Mannaz | 16–22px, tray icon | The strokes alone |

Kind glyphs look carved: verticals and diagonals only, no horizontals. Never use faux-runic fonts for text.

## Taste Rules

These apply to every UI change.

1. **Quiet focus and selection.** No glowing outlines, and never several focus borders at once. Use `raised` fills and 1px hairlines. Reserve `bronze` for one primary action or the keyboard focus.
2. **No left-edge accent bars** on active items in rails or lists. Use a `raised` background and `ink` text.
3. **Minimal text and chrome.** No helper subtitles, parenthetical instructions, or redundant labels. Let items, glyphs, and whitespace breathe.

## Layout

- The app is a normal resizable, tileable window, not an overlay. Only quick capture with a note uses a small overlay, and only while the window is closed.
- No modal dialogs. Every view is a route: `Route { Browse, Trash, Settings(Section) }`. The Gardener lives in `Settings → Gardener`, both its form and its review.
- Browse is an always-visible split: a fixed-width item list beside a detail pane that fills the remaining width. From 720px the detail pane never hides, closes, or slides over the list, and it stays in place when nothing is selected.
- List rows have two lines: glyph, title, and age, then domain, up to two tags, and status. Detail content is at most 860px wide.

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | Single column: the list, or the detail with Back. The rail is a drawer on desktop and a bottom bar on mobile |
