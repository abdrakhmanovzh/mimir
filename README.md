<p align="center">
  <img src="packaging/mimir.svg" alt="Mímir" width="56" />
</p>

<h1 align="center">Mímir</h1>

<p align="center">
  Self-hostable personal capture and recall vault in native Rust.<br />
  SQLite + FTS5 storage, sandboxed Luau plugins, headless CLI &amp; MCP server, and a native Rune desktop gallery.
</p>

<p align="center">
  <a href="https://mimir.iuvenne.workers.dev">Website</a> ·
  <a href="https://github.com/abdrakhmanovzh/mimir/releases">Download</a> ·
  <a href="docs/architecture.md">Docs</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/browse-light.webp" />
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/browse-dark.webp" />
    <img src="docs/assets/browse-dark.webp" alt="Mímir desktop gallery" width="100%" />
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

- `extractor-web` — fetches links, extracts titles/summaries/cover images, and generates image thumbnails.
- `classifier-system1` — optional AI classifier that tags incoming items and adapts per-tag thresholds from your tag edits (`item.updated`).
- `taxonomy-gardener` — optional on-demand review that inspects your vault and corrections to propose cleaner tags and smart collections.
- `llm-openai` — optional LLM provider for OpenAI-compatible endpoints that other plugins, such as `taxonomy-gardener`, can call.
- `auth-none` / `auth-token` — pluggable request authentication (`auth-none` for local use, `auth-token` for self-hosted servers).

<details>
<summary>An opened save</summary>
<br />
<img src="docs/assets/detail-dark.webp" alt="A saved photograph opened in Mímir, with its title, tags and note beside it" width="100%" />
</details>

## Install

### With your coding agent

Paste this into Claude Code, Codex, Cursor, or another agent that can run commands:

```text
Read https://mimir.iuvenne.workers.dev/install.md and install Mímir on this computer.
```

### Prebuilt binaries

Download a release archive from [GitHub Releases](https://github.com/abdrakhmanovzh/mimir/releases):

- `mimir-<tag>-<target>` — headless bundle (`mimir` + `mimir-server`)
- `mimir-desktop-<tag>-<target>` — full bundle (`mimir` + `mimir-server` + `mimir-desktop`)

Update an installed release with `mimir update`. It downloads the matching archive, checks it against `SHA256SUMS.txt`, replaces the binaries next to `mimir`, and restarts the desktop app if it was running:

```sh
mimir update --check
mimir update
```

The desktop app also asks GitHub for a newer release when it starts, at most once a day, and offers it in the More menu. Set `MIMIR_NO_UPDATE_CHECK=1` to turn that off.

### Build from source

Requires Rust (`edition = "2024"`) and a C/C++ compiler.

```sh
git clone https://github.com/abdrakhmanovzh/mimir.git
cd mimir

cargo install --path crates/mimir-server --locked
cargo install --path crates/mimir-cli --locked
```

Add the desktop app if you want the GUI:

```sh
cargo install --path crates/mimir-desktop --locked
```

No GTK, Qt, Electron, or system `-dev` packages are required — Rune renders directly on Linux, macOS, and Windows and falls back to CPU rendering automatically when no GPU is available.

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

Run the binary directly:

```sh
mimir-server --bind 0.0.0.0:7420 --data-dir /var/lib/mimir
```

Or with Docker (`compose.yaml` pulls `ghcr.io/abdrakhmanovzh/mimir:latest` or builds locally):

```sh
docker compose up -d
```

For token authentication on an exposed server, copy [packaging/mimir.toml.example](packaging/mimir.toml.example) into your config directory (or `/etc/mimir/mimir.toml` with [packaging/mimir-server.service](packaging/mimir-server.service)) and set `MIMIR_API_TOKEN`.

Point any client at the server:

```sh
mimir profile add home --url https://mimir.example.com --token-env MIMIR_API_TOKEN --use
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

## Agent skills

The CLI bundles two [Agent Skills](https://agentskills.io): `mimir` teaches a coding agent to save, find, and organize items in your vault, and `mimir-plugins` teaches it to write Luau plugins. Install them offline from the `mimir` binary:

```sh
mimir skill install --claude
mimir skill install --codex --cursor
mimir skill install --opencode --agents
mimir skill install --all --claude --project
mimir skill install mimir-plugins --path ./my-agent/skills
```

`mimir` is installed unless you name `mimir-plugins` or pass `--all`. `--project` installs into the current project instead of your home directory. Run the same command again after updating Mímir, or `mimir skill uninstall` with the same targets to remove a skill. `mimir skill list` and `mimir skill print` show what is bundled.

You can also install them from this repository, with the `skills` CLI:

```sh
npx skills add abdrakhmanovzh/mimir
```

or as Claude Code plugins:

```text
/plugin marketplace add abdrakhmanovzh/mimir
/plugin install mimir@mimir
/plugin install mimir-plugins@mimir
```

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

Work on the website in `site/` (Astro, Node 22.23 or newer), and publish it to Cloudflare with `pnpm run deploy`:

```sh
cd site
pnpm install
pnpm dev
```

## Documentation

- [Architecture](docs/architecture.md) — workspace crates, server API, search syntax, pipeline, CLI/MCP, and desktop architecture.
- [Plugins](docs/plugins.md) — Luau sandbox, hooks, host primitives, manifest schema, and bundled plugins.
- [Design System](docs/design-system.md) — palette, typography, layout, accessibility, and keyboard shortcuts.

## License

[MIT](LICENSE)
