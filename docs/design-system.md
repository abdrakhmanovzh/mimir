# Mímir desktop design system

Mímir is a personal archive. What was saved is the interface: pictures, words and code fill the window, and the controls stay out of the way until they are needed.

## Visual language

The engraved branch of the world ash is the only ornament. It stands in the middle of the toolbar, pale gold in Dark and antique bronze in Light. The app shows no name, no logo and no runes. The app and tray icon is a small sprig of it, `packaging/mimir.svg`; the macOS menu bar uses the same shape, `icons::MARK`, in one colour. Appearance in the More menu cycles through System, Dark and Light.

| Role | Dark | Light |
|---|---|---|
| `bg`, window and toolbar | `#090909` | `#F6F3EE` |
| `surface`, cards, search field and dialogs | `#181818` | `#E9E6E1` |
| `raised`, menus, form fields and toasts | `#212121` | `#FCFAF6` |
| `stage`, behind a picture | `#131313` | `#E3DFD9` |
| `ink`, `soft`, `faint` text | `#F2EEE8`, `#B4B1AC`, `#93908B` | `#171614`, `#53504B`, `#66625C` |
| `accent` | `#E2C791` | `#855B28` |

The roles live in `crates/mimir-desktop/src/ui/theme.rs`. Views never name a colour themselves.

- Gold is for the branch, the keyboard selection and focus ring, an active filter or tab, and the text caret. Primary buttons are ink.
- Tell a card from the window by its fill alone, without borders or shadows. Keep shadows on menus, dialogs and toasts. Use a rule only for a list row or the start of a settings part.
- Nothing moves when a state changes. A selected tab, segment or menu entry keeps its weight, and a message takes room that was already there.
- Text keeps the same distance to every edge of its card or panel, counted from its capitals and baseline, not from its line box. Icons and text buttons at the end of a row line up with the rule by their ink.
- Radii: 8px for controls, 10px for cards, 13px for menus and dialogs.
- Use the bundled Geist family for the interface and prose. Use Geist Mono for code and measurements. Titles are medium weight and never larger than 24px on a page. Both fonts live under `crates/mimir-desktop/assets/fonts` with their shared SIL Open Font License.
- Keep motion reduced. Only essential loaders animate. Moving between saves, opening and closing land in one frame: call `tx.instant()`, show what the summary already holds before the details arrive, and keep the thumbnail under a full picture until it has decoded. Confirm destructive actions in place.

## Window shell

The toolbar is 56px high and has the same ground as the page, without a line under it. Search and Filter are at the left, Save and More at the right, and the branch, 160px wide at every window size, is centered on the window. The outer icons line up with the edges of the cards. The icons are bare outlines in 40px targets; a fill appears on hover and press, a gold ring on keyboard focus. Names and shortcuts are in the tooltips. Trash and Settings show Back in place of Filter. Menus live in `ui/menus.rs`.

- **Search** takes the place of the branch when it is clicked, on `/` or Ctrl+K, or when typing starts while browsing. Esc clears it and brings the branch back; so does leaving it empty. The result count is at its right end. Never repeat the query on the page, never show a spinner while typing and keep the previous results until new ones arrive. `Searching…` appears only after 600ms. Type `>` first to open the command palette, as the empty field says. A command shows its shortcut or its plugin at the right, and is named as its page or menu entry is.
- **Filter** opens one panel with a column each for types, tags and collections. It stays open while filters are combined, keeps its size and never moves the page. While a filter is active the icon is gold with a dot under it, and its tooltip names the filters.
- **More** holds the profile with its connection dot, region capture, Trash, Settings and the appearance. When there is a newer release it has a dot under it, like Filter, and offers `Update to v0.4.0` below the profile, which reads `Updating…` while it is installed.

When there is nothing to show, a short headline and one line of help stand in the middle: `Nothing matches`, `Nothing saved yet`, `Not connected`, `Trash is empty`.

## The wall

Browse is a masonry of saves, newest first. Columns are about 300px wide: three at 860px, four at 1280px and 1440px, six at 1920px. Gutters are 16px, as is the space inside a card, and the sides are 20px. Card titles are 15px and text is 12px to 14px. There are no dates, headings or captions on it.

`ui/masonry.rs` is the pure layout, `ui/cards.rs` measures and draws a card, and `ui/wall.rs` ties them to scrolling. A save keeps its column while pages load, thumbnails arrive or items change; only a different search, filter or column count places everything again. Text is measured before layout, so a card never changes its height once it is drawn. Only the cards near the window are built, and at most 160 thumbnails stay decoded.

`ui/content.rs` picks the words for a card. Never fetch remote artwork from a view.

- **Pictures and screenshots** fill the card at their natural ratio, without a caption. Very tall ones are cut at the bottom.
- **Links** show their preview, the title and the domain. Without a preview they show an excerpt instead. An untitled link is named by its path. A save that failed or is still processing says so beside the domain.
- **Notes** show their own words. A title appears only when it is not already the start of the text. Short `name: value` lines with numbers are set in Geist Mono.
- **Snippets** show up to 14 highlighted lines with their indentation. Long lines fade at the edge. `ui/highlight.rs` colours keywords, values, strings and comments.
- **Files** show a preview if there is one, otherwise the name, the type and the summary.

Tags, notes and times are left to Focus Mode.

The arrow keys move to the neighbor in that direction and scroll only as far as needed. The selection is a 2px gold outline; it appears with the keyboard and goes away when the pointer moves. When it is hidden, the first arrow or item shortcut shows it and does nothing else. A click or Enter opens Focus Mode; Esc returns to the same scroll position.

### Focus Mode

An opened save takes the whole window under the same toolbar as the wall: nothing in it moves when a save opens. Left and Right, or the arrows in the toolbar, step to the next one.

- **Toolbar**: Back, Previous and Next at the left, the branch in the middle, then Open for links or Enlarge for pictures, Copy and `•••` (add a note, reprocess, Move to Trash) at the right. Previous and Next are dimmed at the ends. Move to Trash turns the right side into `Cancel` and `Move to Trash`.
- **Pictures and files with a preview**: the picture as large as fits, with the corners of a card, level with a rail of 300px to 400px that holds the title and the rest. Below 820px everything is one column. A picture under 400px is enlarged at most twice. Without a recorded size the shape comes from the thumbnail. Clicking the picture opens the lightbox.
- **Notes**: a centered column up to 700px wide, with the text at 16px with 26px leading. Leave out a first line that repeats the title.
- **Snippets**: up to 860px wide, with the whole code highlighted on a card. When the title is only the first line of the code, show `Add a title` instead.
- **Links**, articles or not: the same column as notes, with the preview above the title when there is one, never wider than its own pixels, then the address and the summary.
- **Files**: the attached files come straight after the title, as cards with open and save buttons. A file named like the page shows its type instead of the name again.

The title is an inline field on every page. A save that is not ready says so under it, unless a problem is already explained there. A note is an inline field behind a 2px rule and appears only when it has text or is being added. `ui.preview` blocks come last under a rule, without a box. Every page ends with one faint line: the kind, the date and time, for pictures the pixel size, format and file size, and `Saving…` while edits are sent. Enter opens the link, enlarges the picture, opens the file or copies the text.

- **Tags**: quiet `#` words. Suggested ones are fainter; clicking one keeps it. `×` appears on hover. `Add tag` takes comma-separated names.
- **The lightbox** covers the window in near-black warm charcoal: the title, pixel size, `Actual size` or `Fit`, and `Close`.

### Capture

A 640px dialog over the dimmed wall, without a heading: what is being saved comes first. Text is written straight onto the dialog at 15px. A picture stands at its natural shape with the corners of a card, up to a third of the window high, with the files as rows under it. `Note` and `Tags` are ruled lines with their names at the left, then the footer with `Ctrl Enter to save`, `Cancel` and `Save`. Only the content and a long note scroll; everything else stays put. After an edit a click outside does nothing and Esc asks once more, `Press Esc again to discard this`. Dropping files anywhere shows a veil with an accent ring: `Drop to save`.

### Trash

A centered page up to 880px wide: `Trash` with the count beside it, a line of explanation, and `Empty trash` (then `Cancel` and `Delete all N forever`). Items are ruled rows: a 44px thumbnail or kind glyph, the title, the source, and `Restore` and `Delete`, which become `Cancel` and `Delete forever` without moving the row.

### Settings

A centered page up to 880px wide: `Settings` with the tabs (`Auto-tagging`, `Profiles`, `Gardener`, `Plugins`) at the right of the same line, then a sentence saying what the tab is for.

Long pages are built from `settings::part`: the section title and an optional explanation in a 200px left column, and its controls or ruled rows at the right, under a full-width rule. The profile and plugin forms use `settings::field_row`: names in the same left column, fields at the right.

- **Auto-tagging**: `When it runs` (the switch), `Model` (provider, address, protocol and model, API key), `Vocabulary` (allowed tags, threshold).
- **Gardener**: `Review` (run it, then the suggestions as ruled rows with a checkbox, name, kind, item count, reason, `Fits when` and `Not when`), then `Model` (the switch, `LLM source`, then the provider fields for `Direct` or a note about the chosen plugin). The bar at the bottom offers the one next step: `Run gardener` or `Try again`, `Run again`, `Apply` and `Apply and reprocess` for suggestions, or `Save` and `Save and run` while the settings have edits.
- **Plugins**: `On the server` and `In this app`, each a list of ruled rows: the name, what it may do in plain words, then `Configure` if there is anything to set and a switch, or a status dot. The id, version and hooks are in the tooltip. A plugin's settings are named in plain words, `blocked_hosts` as `Blocked hosts`. A saved secret has `Remove` in its field; typing a new one takes the removal back.
- **Profiles**: ruled rows of profiles with the name, `Remote` or `On this machine`, the address and sign-in, and `Use`, `Edit`, `Delete` (then `Cancel` and `Delete profile`). The active one has a `success` dot and `In use`.

Choices are segmented controls. A form's actions stand in a bar at the bottom of the window (`Cancel` ghost, `Save` ink). Progress, problems and `Not saved yet` appear at the left of that bar. `Save` turns ink once something has changed.

### Toasts and banners

Toasts are a small raised card at the bottom center, above a form's action bar and below dialogs, with a 6px tone dot and plain text: `Saved`, `Switching to work…`. Banners inside pages are a rounded strip tinted with the tone, with the same dot.

### Keyboard

| Keys | Action |
|---|---|
| `/` or Ctrl+K, or typing while browsing | Open search; `/` and Ctrl+K also leave Focus Mode |
| Arrows | Move around the wall. Left and Right step through saves in Focus Mode, Up and Down through the commands |
| Ctrl+N / Ctrl+P | Move to the next or previous save |
| Enter | Open Focus Mode and then the item itself, run the highlighted command, save the title or add the typed tag |
| Ctrl+E | Open Focus Mode and edit the title |
| Ctrl+C, Ctrl+O, Ctrl+R | Copy, open the link, reprocess |
| Ctrl+D or Delete, twice | Move to Trash |
| Ctrl+Shift+V or Ctrl+Shift+N, Ctrl+Shift+S | Capture the clipboard, capture a screen region |
| Ctrl+Enter | Save the capture form or the open settings form, or run the next step of the Gardener |
| Ctrl+, or Ctrl+Shift+A, Ctrl+Shift+P, Ctrl+Shift+G | Auto-tagging, Profiles, Gardener |
| Esc | Step back once: lightbox, filter popover, capture form, sub-form, pending delete, focused field, Focus Mode, other route, search, then the filters |
| Ctrl+W, Ctrl+Q | Hide to the tray, quit |

Tooltips name the shortcut in parentheses: `Copy (Ctrl+C)`.

### Accessibility

Every control has a role and a name for screen readers. `text_field` takes the name of its field, and `segments` the name of its choice. Tabs, choices, suggestions and filters report whether they are on, the marked save and command are reported as focused, and toasts and the messages in an action bar are announced. Text keeps a contrast of at least 4.5 to 1 on the ground it stands on; `faint` is too light for `selected`, so use `soft` there.

### Previews

`mimir-desktop preview` renders any screen without a display, from the sample library in `ui/sample.rs`:

```
mimir-desktop preview --list-scenes
mimir-desktop preview --snap /tmp/mimir-rune-preview/browse.png --scene browse --size 1280x820
```

Every screen has a `long-` scene, such as `long-capture`, filled with oversized text, unbroken strings and long lists. Check it at 860x560 whenever a layout changes. Use `links` and `links-light` to check long titles, links with and without thumbnails, bare URLs, incomplete metadata and retrieval failures. Compare `browse` and `browse-light` for mixed content; `search`, `nothing`, `palette`, `filters` and `menu` cover the toolbar. `detail`, `detail-light` and the `focus-*` scenes cover Focus Mode for each kind of save. Check the minimum 860 × 560 window as well as 1280 × 820. Use `--scale 1` to inspect logical sizes. The pictures in the README are the scenes `browse`, `browse-light` and `detail` at 1280x820 and `--scale 2`, saved as WebP. The photographs in `assets/samples` come from Unsplash through Lorem Picsum, under the Unsplash License.

## Planned web layout

The proposed web app at `/` uses a responsive list and detail layout.

| Width | Layout |
|---|---|
| ≥ 1280px | Full rail (208px, collapses to 56px), 320px list, wide detail |
| 720–1279px | Icon rail (56px, expands to 208px), 280px list, wide detail |
| < 720px | A single column shows either the list or the detail with Back. Navigation moves to a drawer or bottom bar. |

The first line of each row shows a glyph, title and age. The second shows the domain, up to two tags and status. Detail content is at most 860px wide.
