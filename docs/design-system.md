# Mimir Design System

The source of truth for every Mimir interface: the Rune desktop app and the built-in web app at `/`. Use tokens by role, never by raw hex.

Mímir keeps the well of memory. The app is a private library of everything you have saved, so it should feel like a quiet room: warm charcoal in the dark, warm stone in the light, and the saved things themselves as the brightest objects in it. Words stay plain and never borrow from the myth.

## The idea in one line

**One card, one geometry, many contents.** Every saved thing sits on the same surface, with the same radius, border, hover, selection and focus. What changes is the fill and what is inside: a picture runs to the edge, a note is a warmer sheet, code is a sunken block in a monospace face.

## Principles

1. **One surface for every kind.** Pictures, notes, code and links share `CARD_RADIUS`, a 1px border and one set of states. The kind shows in the fill (`card`, `note`, `code`) and in the content.
2. **One sans, upright.** The whole interface is set in the installed sans. There are no serifs and no italics anywhere, including quotes, notes, placeholders and empty states. The monospace face is for code only.
3. **No stray lines.** Nothing is separated by a hairline: no rule above a card, no divider between toolbar buttons, no line under a header or above a footer. Surfaces, space and weight carry the structure. The one exception is a divider block that a plugin asks for.
4. **Radii are derived, never picked.** An inner corner is always the outer corner minus the inset between them. See [Concentric radii](#concentric-radii).
5. **The accent is a detail.** The warm brass of the rune's gem appears on focus rings, the selection ring, focused field borders, the caret, switches, checked boxes, the check in an active menu row and the tint of an active filter. The primary button is `ink`, never the accent.
6. **No eyebrows, no dot chains.** No all-caps labels. Metadata is set as separate words with space between them, never joined with `·`.
7. **Words help the reader.** Sentence case, plain verbs, active voice. Empty and failed states say what to do next.
8. **Destructive actions take two steps in place.** The control becomes `Cancel` and a quiet `danger` confirmation. There are no confirmation dialogs.
9. **Crisp, not floaty.** `cx.reduced_motion(true)` is always on: no press scaling and no easing. Only loaders move, and they are marked `essential`.

## Palette

The tokens live in `crates/mimir-desktop/src/ui/theme.rs` as `Theme::dark()` and `Theme::light()`. The app follows the system by default (`Appearance::System`); the appearance button in the top bar cycles System, Dark, Light.

Every neutral leans slightly red-yellow, so nothing reads as blue-gray or olive. The dark theme is charcoal rather than black, and the light theme is stone rather than white.

| Token | Dark | Light | Role |
|---|---|---|---|
| `bg` | `#1F1B18` | `#ECE9E5` | Window and canvas |
| `raised` | `#2E2925` | `#FBFAF8` | Sheets, menus, palette, toasts |
| `sunken` | `#181512` | `#E3DFDA` | Segmented tracks, thumbnail placeholders |
| `field` | `#1C1815` | `#F3F1EE` | Text fields |
| `stage` | `#191613` | `#E8E4DF` | Behind a picture in a sheet |
| `ink` | `#EDE8E2` | `#2B2723` | Primary text, primary button fill, rune strokes |
| `soft` | `#B8B0A7` | `#5E574F` | Secondary text, inactive tabs, glyphs |
| `faint` | `#999188` | `#716A61` | Metadata, counts, placeholders |
| `line` | `#3B3530` | `#DCD7D1` | Quiet borders |
| `line_strong` | `#504840` | `#C6C0B8` | Field, sheet and secondary button borders |
| `hover` | `#35302B` | `#E4E0DA` | Hovered controls and rows |
| `selected` | `#403932` | `#D7D1C9` | Active tab, menu row, icon button, your own tags |
| `accent` | `#DFB981` | `#8F5C1F` | Principle 5; `ring()` is the accent, `tint()` is the accent at 14% |
| `on_accent` | `#241C12` | `#FFFDFA` | Glyphs on an accent fill |
| `danger` | `#EA9084` | `#A5392B` | Errors, destructive confirmations |
| `warning` | `#E5A062` | `#9B550F` | Queued, processing, reconnecting |
| `success` | `#9FC191` | `#496E3C` | Connected, running, saved |
| `scrim` | `#0C0B0A` at 68% | `#2B2723` at 34% | Behind a sheet |
| `shadow` | `#050404` at 50% | `#2B2723` at 18% | Floating surfaces only, never on the wall |

`danger`, `warning` and `success` appear as a 6px dot beside neutral text, as a tinted banner, or as the text and border of a confirmation button. They are never a large solid fill.

### Card materials

Each is a `Material { fill, hover, edge, ink, soft }`:

| Material | Theme | Fill | Hover | Edge | Ink | Soft |
|---|---|---|---|---|---|---|
| `card` | Dark | `#2A2522` | `#322C28` | `#3B3430` | `ink` | `soft` |
| `card` | Light | `#FAF9F7` | `#FFFFFF` | `#DCD7D1` | `ink` | `soft` |
| `note` | Dark | `#38302B` | `#403631` | `#493E38` | `#F1EAE0` | `#BDB1A2` |
| `note` | Light | `#F6EFE3` | `#FAF4EA` | `#E2D8C8` | `ink` | `#675D50` |
| `code` | Dark | `#171411` | `#1C1815` | `#3B3430` | `#E4DED6` | `#A9A197` |
| `code` | Light | `#E1DDD7` | `#E6E2DD` | `#D0CAC2` | `ink` | `#575048` |

`Theme::kit()` seeds rune-kit with `bg`, `ink` and `accent`, and draws switches with the flat look: no sheen and no shadow on the knob.

## Type

Set app-wide through `AppSpec::families`:

- **Sans** (`theme::SANS_FAMILIES`): `Inter Variable, Adwaita Sans, Noto Sans, Inter, sans-serif`. Everything that is not code.
- **Mono** (`theme::MONO_FAMILIES`): `Fira Code, Adwaita Mono, monospace`. Code only, never ids, URLs or labels.

Hierarchy comes from size, weight and the `ink`, `soft`, `faint` steps. Larger text is tracked slightly tighter.

| Style | Spec | Use |
|---|---|---|
| `display(size)` | 640, leading 1.22, tracking −1.5% | Page titles and the drop veil (28), the title in the detail sheet (30, or 23 beside a picture), sub-pages, empty states and the search phrase (20), the capture sheet (18) |
| `title(size)` | 600, leading 1.38, tracking −1.1% | Card titles (15.5), section titles (15), list rows (14.5), picture captions (14) |
| `note(size)` | 400, leading 1.55, tracking −0.6% | Notes and quotes (14.5), page blurbs (14.5), drafts (15), summaries in the sheet |
| `prose()` | 16/27 | Long bodies in the detail sheet, at most 600px wide |
| `ui(size, weight)` | Leading 1.45, tracking −0.4% | Controls, labels and explanations |
| `meta()` | 450, 12/17 | Domains, kinds, sizes, ids, tags on the wall |
| `wordmark(size)` | 650, tracking −1.8% | `Mímir` beside the mark (17) |
| `mono(size)` | 400, leading 1.6 | Code |

## Concentric radii

Two nested corners look right only when their arcs share a center. That fixes the relationship:

```
outer = inner + inset
inner = max(outer - inset, 0)
```

`inset` is measured from the outer edge of the parent to the outer edge of the child. A Rune `border` is painted inside the box and takes no layout space, so padding alone is the inset.

`theme.rs` states this once, as `around(inner, inset)` and `inside(outer, inset)`, and derives every radius from `CONTROL_RADIUS`:

| Token | Derivation | Value |
|---|---|---|
| `CONTROL_RADIUS` | The base | 9 |
| `KEY_RADIUS` | `inside(CONTROL_RADIUS, KEY_INSET 5)` | 4 |
| `SEGMENT_RADIUS` | `inside(CONTROL_RADIUS, SEGMENT_INSET 3)` | 6 |
| `CARD_RADIUS`, `MENU_RADIUS` | `around(CONTROL_RADIUS, MENU_INSET 5)` | 14 |
| `THUMB_RADIUS` | `inside(CARD_RADIUS, THUMB_INSET 10)` | 4 |
| `SHEET_RADIUS` | `around(CARD_RADIUS, STAGE_INSET 8)` | 22 |
| `SHEET_INSET` | `SHEET_RADIUS - CONTROL_RADIUS` | 13 |

Heights follow from the same insets, so a child is equally far from the top, bottom and side: `KEY_HEIGHT` is 34 − 2·5 = 24, `SEGMENT_HEIGHT` is 34 − 2·3 = 28, `CHIP_BUTTON` is 28 − 2·3 = 22, and `SHEET_BAR` is 34 + 2·13 = 60.

Every nested pair:

| Outer | Inset | Inner |
|---|---|---|
| Search field 9 | 5 | Key cap or clear button 4 |
| Highlighted palette row 9 | 5 | `Enter` key cap 4 |
| Segmented track 9 | 3 | Segment 6 |
| Tag chip or active filter 9 | 3 | Its `✓` and `×` buttons 6 |
| Menu or palette 14 | 5 | Row 9 |
| File row 14 | 5 | Open and save buttons 9 |
| Trash or profile card 14 | 10 | Thumbnail 4 |
| Detail sheet 22 | 8 | Picture stage 14 |
| Sheet or settings panel 22 | 13 | Fields, segmented controls and buttons 9 |
| Card 14 | 0 | Picture, hover caption and selection ring 14 |

When the inset is larger than the outer radius the inner corner is square, which is why a picture inside a stage has no rounding.

Rings follow the same rule outward. A ring drawn at `offset` has an inner edge of `radius + offset`, and an outer edge of `radius + offset + RING_WIDTH`. Rune's `outline` and `focus_ring` do this arithmetic. Do not put a ring on an element that also uses `clip_rounded`, because the clip cuts the ring off: put it on an unclipped wrapper with the same radius.

Never pass a literal to `radius` or `clip_rounded`; the one computed case is a dot, at half its size. If a new pair needs a new value, add an inset and derive it.

## Sizes

| Token | Value | Use |
|---|---|---|
| `BAR_HEIGHT` | 66px | Top bar (`CONTROL_HEIGHT` + 2×16px vertical padding) |
| `STRIP_HEIGHT` | 28px | Filter strip (`COMPACT_HEIGHT`, 16px below header controls and 16px above the wall) |
| `GUTTER` | 20px | Shared outer horizontal margin for top bar, filter strip, and canvas |
| `CONTROL_HEIGHT` | 34px | Search, Capture, buttons, icon buttons, menu rows |
| `FIELD_HEIGHT` | 38px | Minimum height of a text field |
| `COMPACT_HEIGHT` | 28px | Tag chips, filter menus, inline actions |
| `PAGE_WIDTH` | 880px | Trash and Settings column |
| `LEDGER_WIDTH` | 212px | Left column of a Settings section |
| `RING_WIDTH` | 2px | Selection and focus rings |

## Surfaces

`widgets.rs` has three ways to group things on a page:

- `surfaced(element, material)`: a card, with `CARD_RADIUS`, the material's fill and a 1px edge.
- `shelf(rows)`: a stack of cards 8px apart, for lists such as Trash, Profiles and Plugins.
- `panel(content)`: a form container with `SHEET_RADIUS` and `SHEET_INSET` padding.

## Card states

Every card on the wall has the same five states, whatever it holds:

| State | Treatment |
|---|---|
| Rest | Fill and a 1px `edge` |
| Hover | The material's `hover` fill and a `line_strong` border; a picture also shows its caption over a gradient, clipped to the card radius |
| Selected | A 2px accent ring flush with the card's edge, and the card's own border turns `bg` |
| Keyboard focus | The same ring and seam as selected |
| Failed or processing | A word at the end of the meta line, `failed` in `danger` |

The `bg` border is what keeps the ring crisp on any picture: there is always a thin seam of canvas color between the image and the accent.

## Mark and glyphs

The mark is the Mannaz rune `ᛗ` from `packaging/mimir.svg`, drawn by `widgets::mark(ink, gem, size)` as two stacked icons on a 24px grid:

- `icons::MARK`: two verticals at x 5 and 19 from y 4 to 20, each running into a diagonal to the opposite side at y 12.5, so the crossing sits at (12, 8.25). One 2px stroke per side with butt caps and mitered tops, so the shoulders come to carved points.
- `icons::MARK_GEM`: a filled diamond under the crossing, (12, 13.5) to (12, 19.7), 4.8 wide.

In the top bar it is 22px with `ink` strokes and an accent gem beside `Mímir`. The active profile shows it the same way in its tile; other profiles show it in `faint`. The empty library shows it at 32px in `faint` with the gem at 70% accent.

The app's own glyphs (`ui/icons.rs`) are 24px single-weight icons cut to match the rune: 1.6 stroke, square caps, mitered joins, straight segments and octagons rather than round curves. They are drawn in `soft` or `faint` and turn `ink` on hover.

## Layout

Every view is a route: `Route { Browse, Trash, Settings(Section) }`. There is no sidebar. The window is one full-bleed column:

| Part | Height | Content |
|---|---|---|
| Top bar | 66px | Integrated client-side titlebar (`.window_drag()`, 16px top/bottom padding, 20px outer side margin; hides OS caption buttons on Linux tiling compositors). Left: the mark and `Mímir` (back to the library), then, only when there are several profiles or no connection, the profile name with a 6px connection dot. Center: the search field, at most 560px. Right: screenshot, Trash, Settings and appearance icon buttons (6px gap), then `Capture` |
| Filter strip | 28px, Browse only | Type tabs with live counts, scrolling sideways when narrow (counts hide below 1180px). At the right, quiet bordered `Tags ⌄` and `Collections ⌄` controls aligned flush with the 20px right margin |
| Canvas | The rest | The wall, Trash or Settings |

The bar and the strip share the canvas color and have no line under them.

- **Capture** is a quiet control: the search field's height, radius, fill and border, with a small `+` and 13px medium text. Below 1040px it shows only the `+`.
- **Tabs** are pills with `CONTROL_RADIUS`. The active one has the `selected` fill and `ink` text at 600. Settings uses the same tabs.
- **Filter menus** open under the button that opened them and share its right edge. An active filter replaces its button with an accent-tinted `#tag ×`.

### The wall

A masonry gallery: as many columns of at least 248px as fit, up to six (four at 1280px), with 16px between cards in both directions. Each item goes into the shortest column by an estimate of its height, so `browse::estimated_height` must follow any change to a card's type or padding.

| Kind | Content |
|---|---|
| Pictures (images, screenshots, anything with a preview) | The image alone, cropped to cover, filling the card to its edge |
| Notes and quotes without a link | `note` material, an optional title, the text up to 9 lines, then tags |
| Snippets and code | `code` material, the title, up to 9 unwrapped monospace lines, then tags |
| Everything else (articles, bookmarks, references, files) | `card` material, the kind glyph and domain, a title up to 3 lines, a summary up to 3 lines, then tags |

Text cards have 18px of padding. Tags are up to three separate `meta` words. A search shows the phrase as a 20px display line with the result count beside it.

The command palette opens when the search starts with `>`: a menu under the search field with a glyph, title, faint subtitle and plugin id per row. The highlighted row has the `selected` fill and an `Enter` key cap.

### Detail sheet

Opening an item lays a centered sheet over the dimmed canvas: 40px from the window edges, at most 1240px wide for pictures and 820px for text. Esc, `×`, or a click outside closes it; arrows keep moving through the wall underneath.

- **Header** (60px): kind glyph, the kind in `ink` 600, then `Saved 21 December at 19:18` (the year appears only when it is not this year). Status as a dot when not ready. At the right: open source, copy, reprocess, move to Trash, then a wider gap and close. Move to Trash turns into a two-step confirmation in place.
- **Pictures**: the image sits on a `stage` 8px inside the sheet (click for the lightbox), with a reading column at the right.
- **Text**: one centered reading column at most 600px wide.
- **The reading column**, with no section labels: the title as an inline field; the source link; the summary; the tag chips; your note in a `note` field; the body in `prose` (code on a `code` surface); attached files as cards with open and save buttons; `ui.preview` plugin blocks in a panel with the block title and `from plugin-id`.
- **Tags**: 28px chips. Yours have the `selected` fill and `×`; suggested ones are outlined with `✓` to keep and `×` to drop. `Add tag` takes comma-separated names.
- **The lightbox** covers the window in near-black warm charcoal: the title, pixel size, `Actual size` or `Fit`, and `Close`.

### Capture

A centered 600px sheet titled `Save to your library`. Everything in the body is 13px from the sheet's edge. Files show the picture on a `stage` with file rows; drafts and notes are written in a `note` field; tags are a plain field. The footer has `Ctrl Enter to save`, `Cancel` and `Save`. Dropping files anywhere shows a veil with an accent ring: `Drop to save`.

### Trash

A centered 880px column: `Trash` with the count beside it, a line of explanation, and `Empty trash` (then `Cancel` and `Delete all N forever`). Items are a shelf of cards: a 44px thumbnail or kind glyph, the title, the source, and `Restore` and `Delete`.

### Settings

A centered 880px column: `Settings`, the tabs (`Auto-tagging`, `Profiles`, `Gardener`, `Plugins`), then a sentence saying what the tab is for.

Long pages are built from `settings::part`: the section title and an optional explanation in a 212px left column, and its controls in a panel or a shelf at the right.

- **Auto-tagging**: `When it runs` (the switch), `Model` (provider, address, protocol and model, API key), `Vocabulary` (allowed tags, threshold), then the save bar.
- **Gardener**: `Review` (run it, then the suggestions as cards with a checkbox, name, kind, item count, reason, `Fits when` and `Not when`; then `Run again`, `Apply`, `Apply and reprocess`), then `Model`.
- **Plugins**: `On the server` and `In this app`, each a shelf: the name, id and version as separate words, `Runs on` and `May use` lines, then `Configure` and a switch, or a status dot.
- **Profiles**: a shelf of profiles with the mark in a tile, the name, `Remote` or `On this machine`, the address and sign-in, and `Use`, `Edit`, delete (two steps). The active one shows a `success` dot and `In use`.

Choices are segmented controls. Forms end with their actions under the panel (`Cancel` ghost, `Save` ink).

### Toasts and banners

Toasts are a small raised card at the bottom center with a 6px tone dot and plain text: `Saved`, `Switching to work…`. Banners inside pages are a rounded strip tinted with the tone, with the same dot.

### Keyboard

| Keys | Action |
|---|---|
| `/` or Ctrl+K | Focus the search field |
| Arrows, Ctrl+N / Ctrl+P | Move the selection (or the highlighted command), also while the detail sheet is open |
| Enter | Open the detail sheet; run the highlighted command; save the title; add the typed tag |
| Ctrl+E | Open the sheet and edit the title |
| Ctrl+C, Ctrl+O, Ctrl+R | Copy, open the link, reprocess |
| Ctrl+D or Delete, twice | Move to Trash |
| Ctrl+Shift+V or Ctrl+Shift+N, Ctrl+Shift+S | Capture the clipboard, capture a screen region |
| Ctrl+Enter | Save the capture form or the open settings form |
| Ctrl+, or Ctrl+Shift+A, Ctrl+Shift+P, Ctrl+Shift+G | Auto-tagging, Profiles, Gardener |
| Esc | Step back once: lightbox, filter popover, capture form, sub-form, pending delete, focused field, detail sheet, other route, search, then the filters |
| Ctrl+W, Ctrl+Q | Hide to the tray, quit |

Tooltips name the shortcut in parentheses: `Copy (Ctrl+C)`.

### Previews

`mimir-desktop preview` renders any screen without a display, from the sample library in `ui/sample.rs`:

```
mimir-desktop preview --list-scenes
mimir-desktop preview --snap /tmp/mimir-rune-preview/browse.png --scene browse --size 1280x820
```

Scenes: `browse`, `browse-light`, `detail`, `detail-light`, `lightbox`, `palette`, `filters`, `capture`, `trash`, `settings`, `settings-light`, `gardener`, `profiles`, `plugins`, `plugin-form`. Look at the PNG after every visual change, in both appearances. If neither Inter Variable nor Fira Code is installed, the previews silently use the next family in the list, so check the rendered faces too.

### Web app

The web app at `/` stays responsive:

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | Single column: the list, or the detail with Back. The rail is a drawer, or a bottom bar on mobile |

List rows have two lines: glyph, title and age, then domain, up to two tags, and status. Detail content is at most 860px wide.
