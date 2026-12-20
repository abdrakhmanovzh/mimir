# Runic Mimir Design System

The source of truth for every Mimir interface: the GPUI desktop app and the built-in web app at `/`. Use tokens by role, never by raw hex.

## Palette

| Token | Dark: Basalt (default) | Light: Parchment (planned) | Role |
|---|---|---|---|
| `bg` | `#0E1113` | `#F3EFE6` | Window background |
| `surface` | `#15191C` | `#FBF8F1` | Inputs, kind-glyph tiles, image frames |
| `raised` | `#1C2125` | `#E9E3D6` | Hovered rows, hovered buttons, toasts |
| `active` | `#252C31` | `#DFD8C8` | Active rail row, selected list row |
| `line` | `#272D31` | `#D8D0C0` | 1px hairlines |
| `ink` | `#E8E3D8` | `#1E2224` | Primary text |
| `muted` | `#A29E94` | `#5C5A52` | Secondary text, kind glyphs |
| `faint` | `#8C897F` | `#5C5A52` | Metadata, placeholders |
| `bronze` | `#D4A254` | `#85591A` | The user: primary action, keyboard focus, user tags |
| `teal` | `#6FB3AE` | `#2A6E6A` | The Well: auto-tags, processing, Gardener proposals |
| `danger` | `#D9776A` | `#A33F33` | Errors, destructive actions |

Every text token has a contrast of at least 4.5:1 on `bg`, `surface`, `raised`, and `active`. `line` is for hairlines, not a background for text.

Active states stay dark and low-glare: the active rail row uses `active` fill with `ink` text while keeping its topic dot color; the selected list row uses `active` fill with an `ink` medium-weight title. No borders, rings, or bright fills mark selection.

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
- Browse has three fixed columns separated by subtle 1px vertical hairlines (`line` at 70% opacity), with no horizontal chrome dividers:

| Column | Width | Content |
|---|---|---|
| Topic rail | 200px | Starts directly with All (the vault total), Tags (top 16, each `#tag` with its dot and a right-aligned count from `GET /v1/facets`), and Collections (when present). Quiet Trash (with its count) and Settings at the bottom. There are no categories |
| List | 360px | Borderless top row with the full-width search box. Below it, a virtualized list of two-line rows |
| Reading pane | Remaining (about 640px) | The kind with its dot (click to filter `kind:<kind>`) and `Open ↗` on the right when the item has a link, a 21px title, the time (`Dec 20 · 18:12`) with a status pill while queued, processing, or failed, tags, a 360px full-resolution image, quiet inline note, summary, content, files, and borderless bottom actions, inside a 24px gutter. It stays as an empty pane when nothing is selected |

- Rail rows are 30px with a 6px radius and no per-row divider lines, grouped by whitespace. Rows lead with a topic dot (or 14px glyph for Trash/Settings) and end with a 12px tabular count. Selecting a tag replaces any other topic in the search box and keeps free text. Selecting the active topic clears it.
- The search box and the reading pane both start 16px from the top, level with All on the rail. Trash, Settings, Capture, and the `>` command list have no reading pane and fill everything right of the rail.
- List rows are 56px with a 6px radius, `raised` on hover and `active` when selected. Each row leads with a 36×36px, 4px-radius tile: the item's preview image cropped to cover, or a `surface` tile with a centered 15px `muted` kind glyph. Line one is a 13px truncated `ink` title (medium weight when selected) with a right-aligned 11px tabular `faint` age. Line two is the 11px `faint` domain (or a short excerpt when there is none), up to two compact tag pills, and a status pill while queued, processing, or failed.
- Up/Down and Ctrl+N/Ctrl+P move one row.
- Clicking the reading pane's image opens a lightbox over the whole overlay.

### Web app

The web app at `/` stays responsive:

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | Single column: the list, or the detail with Back. The rail is a drawer, or a bottom bar on mobile |

List rows have two lines: glyph, title, and age, then domain, up to two tags, and status. Detail content is at most 860px wide.
