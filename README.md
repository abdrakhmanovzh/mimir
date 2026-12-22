<p align="center">
  <img src="packaging/mimir.svg" alt="Mímir" width="56" />
</p>

<h1 align="center">Mímir</h1>

<p align="center">
  Self-hostable personal capture and recall vault in native Rust.<br />
  SQLite + FTS5 storage, sandboxed Luau plugins, headless CLI &amp; MCP server, and a native Rune desktop gallery.
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/browse-light.png" />
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/browse-dark.png" />
    <img src="docs/assets/browse-dark.png" alt="Mímir desktop gallery" width="100%" />
  </picture>
</p>

## What it is

Mímir is a local-first, self-hostable vault for saving links, notes, code snippets, screenshots, images, and files — and finding them back fast.

It splits cleanly into **three independent binaries** so you only install what you need:

| Binary | Crate | Purpose |
|---|---|---|
| `mimir-server` | `crates/mimir-server` | Self-hostable HTTP/SSE vault server (SQLite + FTS5, ref-counted blob storage, concurrent pipeline worker, Luau plugin runtime). |
| `mimir` | `crates/mimir-cli` | Headless CLI + built-in stdio MCP server (`mimir mcp`). Zero GUI, Wayland, X11, or D-Bus dependencies. |
| `mimir-desktop` | `crates/mimir-desktop` | Optional native desktop gallery built on [Rune](https://github.com/anomalyco/rune) (GPU rendering with automatic CPU fallback, system tray, clipboard & screenshot capture). |

All content extraction, preview generation, auto-tagging, and taxonomy maintenance run as **sandboxed Luau plugins** (`plugins/`), not hardcoded vendor integrations in Rust:

- `extractor-web` — fetches links and extracts titles, summaries, and cover images.
- `preview-image` — generates thumbnails for uploaded images and screenshots.
- `classifier-system1` — optional AI classifier that tags incoming items and adapts per-tag thresholds from your tag edits (`item.updated`).
- `taxonomy-gardener` — optional on-demand review that inspects your vault and corrections to propose cleaner tags and smart collections.

<details>
<summary>Detail sheet preview</summary>
<br />
<img src="docs/assets/detail-dark.png" alt="Mímir detail view" width="100%" />
</details>

## Install

Requires a recent Rust toolchain (`edition = "2024"`) and a C/C++ compiler (for bundled SQLite and Luau).

### Headless (server + CLI + MCP)

Works on any Linux machine (including servers/containers), macOS, and Windows with no display libraries:

```sh
cargo install --path crates/mimir-server --locked
cargo install --path crates/mimir-cli --locked
```

### Desktop app (optional)

```sh
cargo install --path crates/mimir-desktop --locked
```

On Linux, `mimir-desktop` loads `libxkbcommon.so.0` and `libwayland-client.so.0` at runtime (no `-dev` headers needed to build) and falls back to CPU rendering automatically if no Vulkan driver is present:

- **Debian / Ubuntu:** `sudo apt install libxkbcommon0 libwayland-client0`
- **Fedora:** `sudo dnf install libxkbcommon wayland-client`
- **Arch:** `sudo pacman -S libxkbcommon wayland`

Optional on Linux for interactive region screenshots: `xdg-desktop-portal` (or `grim` + `slurp` on Wayland).

## Quickstart

### Desktop

```sh
mimir start
mimir toggle
```

`mimir start` starts `mimir-desktop` in the background and automatically manages a local `mimir-server` on `127.0.0.1:7420` unless you switch to a remote profile. Bind your window manager shortcut to `mimir toggle`, `mimir capture`, or `mimir capture-screenshot`.

### CLI

Every vault command works headlessly and supports `--json`:

```sh
mimir item add https://www.inkandswitch.com/local-first/ --tag reading,software
mimir item add "Packing list for Friday" --note "Bring headlamp" --tag travel
mimir item add --file ./diagram.png --tag architecture
mimir item list "kind:article tag:reading"
mimir item show <item-id>
mimir item edit <item-id> --add-tag favorites --title "Local-first software"
mimir facets
mimir collection create Reading --smart "kind:article"
```

### Self-hosting & remote profiles

Run the server anywhere:

```sh
mimir-server --bind 0.0.0.0:7420 --data-dir /var/lib/mimir
```

Point any client at it:

```sh
mimir profile add home --url https://mimir.example.com --token-env MIMIR_TOKEN --use
mimir profile test
```

### AI auto-tagging & gardener (optional)

Configure any OpenAI-compatible, Gemini, or System 1 endpoint live on the server without restarting:

```sh
mimir ai configure --protocol openai --url https://api.openai.com/v1 --model gpt-4o-mini --api-key-stdin --enable
mimir garden configure --url https://api.openai.com/v1 --model gpt-4o --api-key-stdin --enable
mimir garden run
```

## MCP server

`mimir mcp` exposes your vault over Model Context Protocol (`2025-11-25`, negotiating down to `2024-11-05`) on stdio with 19 tools covering search, item CRUD, file uploads, image blob retrieval, tags, collections, trash, facets, reprocessing, and plugin management/actions.

Add to your MCP client configuration:

```json
{
  "mcpServers": {
    "mimir": {
      "command": "mimir",
      "args": ["mcp"]
    }
  }
}
```

Pass `["mcp", "--profile", "home"]` to target a specific remote server profile.

## Platform support

| Component | Linux | macOS | Windows |
|---|---|---|---|
| `mimir-server` | Supported | Supported | Supported |
| `mimir` (CLI + MCP) | Supported | Supported | Supported |
| `mimir-desktop` (UI, tray, clipboard, notifications, file open) | Primary | Supported (via Rune) | Supported (via Rune) |
| Interactive region screenshots | Portal / `grim`+`slurp` | `screencapture -i` | Unsupported (paste/drop works) |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
```

Render headless UI preview snapshots without opening a window:

```sh
cargo run -p mimir-desktop -- preview --scene browse --snap /tmp/browse.png
```

Validate a Luau plugin directory:

```sh
cargo run -p mimir-server -- --check-plugin plugins/classifier-system1
```

## Documentation

- [Architecture](docs/architecture.md) — workspace crates, server API, search syntax, pipeline, CLI/MCP, and desktop architecture.
- [Plugins](docs/plugins.md) — Luau sandbox, hooks, host primitives, manifest schema, and bundled plugins.
- [Design System](docs/design-system.md) — palette, typography, concentric radius scale, layout, and keyboard shortcuts.

## License

[MIT](LICENSE)
