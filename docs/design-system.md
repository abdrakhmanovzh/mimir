# Runic Mimir Design System

The source of truth for every Mimir interface: the GPUI desktop app and the built-in web app at `/`. Use tokens by role, never by raw hex.

## Palette

| Token | Dark: Basalt (default) | Light: Parchment (planned) | Role |
|---|---|---|---|
| `bg` | `#0E1113` | `#F3EFE6` | Window background |
| `surface` | `#15191C` | `#FBF8F1` | Inputs, kind-glyph tiles, image frames |
| `raised` | `#1C2125` | `#E9E3D6` | Hovered rows, hovered buttons, toasts |
| `active` | `#252C31` | `#DFD8C8` | Active rail row |
| `line` | `#272D31` | `#D8D0C0` | 1px hairlines |
| `ink` | `#E8E3D8` | `#1E2224` | Primary text |
| `muted` | `#A29E94` | `#5C5A52` | Secondary text, kind glyphs |
| `faint` | `#8C897F` | `#5C5A52` | Metadata, placeholders |
| `bronze` | `#D4A254` | `#85591A` | The user: primary action, keyboard focus, user tags |
| `teal` | `#6FB3AE` | `#2A6E6A` | The Well: auto-tags, processing, Gardener proposals |
| `danger` | `#D9776A` | `#A33F33` | Errors, destructive actions |

Every text token has a contrast of at least 4.5:1 on `bg`, `surface`, `raised`, and `active`. `line` is for hairlines, not a background for text.

Active states stay dark and low-glare: the active rail row uses `active` fill with `ink` text while keeping its topic dot color. The selected masonry card keeps its own fill and gains a double-ring frame — a 2px `bronze` outer ring backed by a 2px `bg` inner seam — so selection stays crisp against both dark and bright-white images without shifting layout. No bright or white fills mark selection.

Topic dots are 8×8px squares with a 2px radius. Each kind, tag, or collection keeps one color, picked by hashing its lowercased name into this set:

| Dot | Hex |
|---|---|
| bronze | `#D4A254` |
| teal | `#6FB3AE` |
| sage | `#8FA37E` |
| terracotta | `#C07F62` |
| slate | `#788FB0` |
| ochre | `#C2A24E` |
| lavender | `#9A88B4` |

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
2. **No left-edge accent bars** on active items in rails or lists. Use `active` fills and `ink` text, with no per-row divider lines.
3. **Minimal text and chrome.** No helper subtitles, parenthetical instructions, or redundant labels. Let items, glyphs, and whitespace breathe.

## Layout

- No modal dialogs. Every view is a route: `Route { Browse, Trash, Settings(Section) }`. The Gardener lives in `Settings → Gardener`, both its form and its review.

### Desktop overlay

- The desktop app is a floating, centered 1200×720 overlay with a 10px radius and a `line` border. It is a layer-shell overlay with on-demand keyboard focus on Linux and a pop-up window elsewhere, falling back to a normal window when neither is available. It never resizes.
- Toggling shows or hides it at once. Clicking outside closes it to the tray on Browse and Trash (while keeping Settings and Capture forms open if you switch away to copy a key or text). Esc steps back one level at a time and, at the top of Browse with an empty search, closes it to the tray. Quick capture with a note uses a 440×500 overlay while the main overlay is closed.
- Browse has two columns, with no horizontal chrome dividers:

| Column | Width | Content |
|---|---|---|
| Rail | 200px | Starts directly with All (the vault total), Types (present kinds with carved 14px glyphs and counts), Tags (top 16, each tag with its dot and a right-aligned count from `GET /v1/facets`), and Collections (when present). Quiet Trash (with its count) and Settings at the bottom. There are no categories |
| Masonry wall | Remaining (about 1000px) | Borderless top row with the full-width search box. Below it, a 3-column, content-adaptive masonry wall of cards (about 314px per column) |

- Rail rows are 30px with a 6px radius and no per-row divider lines, grouped by whitespace. Rows lead with a 14px carved glyph (Types, Trash, Settings) or topic dot (All, Tags, Collections) and end with a 12px tabular count. Selecting a type or tag filters the wall without writing filter syntax into the search box, and a type and a tag can combine with each other and with typed search. Clicking an active type or tag clears it; clicking All clears every filter and the search box.
- The search box starts 16px from the top, level with All on the rail. Trash, Settings, Capture, and the `>` command list fill everything right of the rail.
- The masonry wall has 16px padding and 12px gaps. Each card goes, in order, into whichever column is currently shortest, using its exact image height or an estimate from its text, so the columns stay balanced with no empty space. Cards have an 8px radius, clip their content, and size strictly to it:

| Card | When | Look |
|---|---|---|
| Image | A screenshot or image with a preview and no title, note, or meaningful name of its own | Full-bleed image cropped to cover at its natural aspect (height at least 100px, at most 1.6× the width). No caption and no filename |
| Cover | Any other item with a preview, such as an article with an `og:image` or a titled image | Full-bleed image (height at least 110px, at most 0.85× the width), then a `raised` footer: a 2-line 13px semibold `ink` title, an 11px `faint` domain line, and tag pills when there are tags |
| Note | A note, or text with no link and no preview | `raised`, 12px padding. The text itself (13px `ink`, clamped at 9 lines with `…`), or the user's title above the text in `muted` when there is one. Tag or status pills only when present |
| Snippet | `snippet` or `code` | `surface` with a 1px `line` border; 12px mono text, clamped at 9 lines with `…`; an optional title, and tag or status pills only when present |
| Link | A link without a preview | `raised`: the carved kind glyph and a 2-line title, the domain with a status pill while queued, processing, or failed, an optional 3-line summary, and tag pills |
| File | A file or PDF without a preview | `raised`: the carved file glyph and the file name, then tag or status pills only when present |

- Tag pills never show a `#`. Images load in the background; until then, a `surface` block holds the exact image height, so nothing jumps.
- More results load as the wall scrolls near its end, with a quiet `Load more` button below the wall as a fallback.
- Up/Down/Left/Right (and Ctrl+N/Ctrl+P) move spatially across the masonry columns — Up/Down within a column, Left/Right to the vertically nearest card in the adjacent column — scrolling the selected card into view.
- Clicking a card, or Enter, opens the reading sheet: a 540px `bg` panel with a `line` left border over the right of the wall, beside a backdrop of black at 45% that dims the rest of the wall. The search box stays live above it. The sheet shows the kind with its carved glyph (click to filter `kind:<kind>`), `Open ↗` when the item has a link, and a quiet `×` close button, then a 21px title, the time (`Dec 20 · 18:12`) with a status pill while queued, processing, or failed, tags, a 360px full-resolution image, quiet inline note, summary (when distinct from the title), content (for notes, snippets, and uploaded files — scraped webpage text stays indexed for search and classification rather than dumped into the sheet), files, and borderless bottom actions, inside a 24px gutter. Clicking the backdrop, `×`, or Esc closes it.
- Clicking the reading sheet's image opens a lightbox over the whole overlay.

### Web app

The web app at `/` stays responsive:

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | Single column: the list, or the detail with Back. The rail is a drawer, or a bottom bar on mobile |

List rows have two lines: glyph, title, and age, then domain, up to two tags, and status. Detail content is at most 860px wide.
