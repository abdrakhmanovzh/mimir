# Runic Mimir Design System

The source of truth for every Mimir interface: the GPUI desktop app and the built-in web app at `/`. Use tokens by role, never by raw hex.

## Palette

| Token | Dark: Basalt (default) | Light: Parchment (planned) | Role |
|---|---|---|---|
| `bg` | `#0E1113` | `#F3EFE6` | Window background |
| `surface` | `#15191C` | `#FBF8F1` | Inputs, cards, hovered rows |
| `raised` | `#1C2125` | `#E9E3D6` | Cards, hovered rows, hovered buttons |
| `active` | `#252C31` | `#DFD8C8` | Active rail row, selected text card |
| `line` | `#272D31` | `#D8D0C0` | 1px hairlines |
| `ink` | `#E8E3D8` | `#1E2224` | Primary text |
| `muted` | `#A29E94` | `#5C5A52` | Secondary text, kind glyphs |
| `faint` | `#8C897F` | `#5C5A52` | Metadata, placeholders |
| `bronze` | `#D4A254` | `#85591A` | The user: primary action, keyboard focus, user tags |
| `teal` | `#6FB3AE` | `#2A6E6A` | The Well: auto-tags, processing, Gardener proposals |
| `danger` | `#D9776A` | `#A33F33` | Errors, destructive actions |

Every text token has a contrast of at least 4.5:1 on `bg`, `surface`, `raised`, and `active`. `line` is for hairlines, not a background for text.

Active states stay dark and low-glare: the active rail row uses `active` fill with `ink` text while keeping its topic dot color; selected text cards use `active` fill with a `bronze` border; selected image cards show a 2px inset `bronze` ring.

Topic dots are 8×8px squares with a 2px radius. Each category, tag, or collection keeps one color, picked by hashing its lowercased name into this set:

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
2. **No left-edge accent bars** on active items in rails, lists, or grids. Use `active` fills, `ink` text, and a crisp `bronze` ring on the selected grid card.
3. **Minimal text and chrome.** No helper subtitles, parenthetical instructions, or redundant labels. Let items, glyphs, and whitespace breathe.

## Layout

- No modal dialogs. Every view is a route: `Route { Browse, Trash, Settings(Section) }`. The Gardener lives in `Settings → Gardener`, both its form and its review.

### Desktop overlay

- The desktop app is a floating, centered 1200×720 overlay with a 10px radius and a `line` border. It is a layer-shell overlay with on-demand keyboard focus on Linux (clicking outside refocuses other windows) and a pop-up window elsewhere, falling back to a normal window when neither is available. It never resizes.
- Toggling shows or hides it at once. Esc steps back one level at a time and, at the top of Browse with an empty search, closes it to the tray. Quick capture with a note uses a 440×500 overlay while the main overlay is closed.
- Browse has three fixed borderless columns floating on `bg` that never collapse or jump:

| Column | Width | Content |
|---|---|---|
| Topic rail | 212px | Starts directly with All, Categories, Tags (top 10), and Collections (when present), each with a count from `GET /v1/facets`. Quiet Trash (with its count) and Settings at the bottom |
| Grid | Remaining | Borderless top row with the search box and zoom pill (`−` · `1×` · `+`). Below it, a virtualized card grid |
| Reading pane | 400px | Category or kind, `Open ↗`, a 21px title, time and kind, tags, a 260px image, quiet inline note, summary, content, files, and borderless bottom actions. It stays as an empty pane when nothing is selected |

- Rail rows are 34px with a 6px radius and whisper-subtle bottom hairlines on inactive rows. Rows lead with a topic dot (or 14px glyph for Trash/Settings) and end with a 12px tabular count. Selecting a category or tag replaces any other topic in the search box and keeps free text. Selecting the active topic clears it.
- Grid zoom has three steps: 0.75× (4 columns, 136px cards), 1× (3 columns, 176px cards, the default), and 1.5× (2 columns, 220px cards). Cards are 8px apart.
- Image cards fill edge-to-edge with the item's preview image, cropped to cover. Generic capture filenames (`screenshot.png`, `clipboard.png`) render with no caption bar; titled items (such as articles with cover images or user-titled images) show a one-line caption bar (`#000` at 68%). Other cards are `raised` with a 13px semibold title and a 12px excerpt. Up and Down move a row, Left and Right (outside text fields) and Ctrl+N/Ctrl+P move one card.
- Clicking the reading pane's image opens a lightbox over the whole overlay.

### Web app

The web app at `/` stays responsive:

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | Single column: the list, or the detail with Back. The rail is a drawer, or a bottom bar on mobile |

List rows have two lines: glyph, title, and age, then domain, up to two tags, and status. Detail content is at most 860px wide.
