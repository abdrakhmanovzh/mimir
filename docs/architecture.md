# Sinus Architecture

Sinus is a self-hostable, extendable personal capture vault for saving anything encountered during research—links, screenshots, images, snippets, and files—through an OS-level launcher and organizing it automatically via a plugin pipeline.

## 1. Design Principles

1. **OS-level capture first**: The primary client is a native GPU-rendered desktop launcher (Raycast-style overlay) built in Rust with GPUI—no Electron, no WebView wrappers.
2. **Strict server/client decoupling**: The desktop client and server never share internal state or database access. Everything communicates through a versioned HTTP/SSE protocol (`sinus-protocol` + `sinus-client-sdk`), so anyone can fork the client or build new ones (TUI, mobile, web, CLI).
3. **Small fixed primitives, infinite semantic types**: Core stores only three raw input primitives—URL, text, and binary blobs. Semantic kinds (`article`, `image`, `screenshot`, `arxiv-paper`, etc.) are open strings owned by plugins.
4. **Everything policy-driven is a plugin**: Authentication, content extraction, System 1 AI classification, archival, and custom UI previews are Luau plugins. Cloning and running Sinus defaults to zero-auth local mode (`auth-none`).
5. **Agent-friendly Luau plugin ecosystem**: Plugins run in a sandboxed Luau runtime (`mlua`) backed by fast native Rust primitives, explicit capability permissions, a typed `sinus.luau` SDK, and hot-reload.
6. **Zero-config local, abstract for scale**: Storage sits behind Rust traits in `sinus-core`. Default backends are SQLite (FTS5) + local filesystem; PostgreSQL + S3/R2 swap in via configuration without changing core or client code.

---

## 2. Workspace Layout

Sinus is organized as a Cargo workspace with strict dependency boundaries:

```text
sinus/
├── Cargo.toml
├── crates/
│   ├── sinus-protocol/     (Pure DTOs, domain types, query AST, SSE event envelopes)
│   ├── sinus-core/         (Business logic, storage/queue traits, enrichment merger)
│   ├── sinus-storage/      (SQLite+FTS5 & LocalFS defaults; Postgres & S3 adapters)
│   ├── sinus-plugin-rt/    (mlua Luau sandbox, manifests, permissions, host primitives)
│   ├── sinus-server/       (Axum HTTP/SSE server, background worker, CLI binary)
│   ├── sinus-client-sdk/   (Typed async Rust client for the public API)
│   ├── sinus-platform/     (OS global hotkeys, IPC wake, screen capture, clipboard, tray)
│   └── sinus-desktop/      (GPUI native launcher, vault browser, client plugin host)
├── plugins/
│   ├── auth-none/          (Default single-owner local auth)
│   ├── auth-token/         (Bearer token auth for personal VPS hosting)
│   ├── extractor-web/      (URL sniffer, readability extraction, media metadata, thumbnails)
│   └── classifier-llm/     (System 1 OpenAI-compatible structured classifier)
└── docs/
    ├── architecture.md
    └── plugins.md
```

### Dependency Rules

```mermaid
flowchart TD
    proto[sinus-protocol]
    core[sinus-core]
    storage[sinus-storage]
    rt[sinus-plugin-rt]
    server[sinus-server]
    sdk[sinus-client-sdk]
    platform[sinus-platform]
    desktop[sinus-desktop]

    core --> proto
    storage --> core
    rt --> proto
    server --> core
    server --> storage
    server --> rt
    sdk --> proto
    desktop --> proto
    desktop --> sdk
    desktop --> rt
    desktop --> platform
```

- `sinus-desktop` **never** depends on `sinus-core`, `sinus-storage`, or `sinus-server`.
- `sinus-core` **never** depends on SQLite, Postgres, S3, Axum, or GPUI.

---

## 3. Domain & Data Model

### Raw Capture vs. Plugin Enrichment

Every saved `Item` separates immutable **user capture data** from re-runnable **plugin enrichments**:

- **Raw Capture (user truth)**: `source_url`, `raw_text`, attached `original` blobs, `user_note`, `user_tags`, `owner_id`. Plugins never overwrite user-authored fields.
- **Per-Plugin Enrichments (`item_enrichments`)**: Each plugin writes its own namespaced record (`detected_kind`, `title`, `summary`, `extracted_text`, `auto_tags`, `category`, `confidence`, arbitrary JSON `data`).
- **Resolved View**: `sinus-core` projects the active enrichments (ordered by plugin priority) onto the `Item` response and full-text search index. Swapping or disabling a classifier plugin and triggering reprocess cleanly replaces only that plugin's output.

### Core Entities

| Entity | Purpose |
|---|---|
| `Item` | Universal saved unit with raw primitives (`source_url`, `raw_text`, blobs), user metadata (`user_note`, `user_tags`, `visibility`), processing status, and merged enrichment fields. |
| `Blob` | Binary object metadata (`sha256`, `mime_type`, `byte_size`, `role`: `original \| preview \| archive \| attachment`, optional `width`/`height`). Deduplicated per owner by SHA-256. |
| `ItemEnrichment` | Output from one plugin for one item, including structured fields, `data` JSON, execution timestamp, and error state. |
| `Collection` | Either a manual set of items (`kind = "manual"`) or a dynamic smart view backed by a saved search query (`kind = "smart"`). |
| `Job` | Durable background task (`extract`, `classify`, `post`, `reprocess`) stored in the database with retry/backoff semantics so self-hosting requires no external broker. |
| `PluginKv` | Isolated key-value storage scoped per `(plugin_id, owner_id)` for plugin state and cursors. |

### SQLite Reference Schema (Phase 1 Default)

Identifiers use ULIDs (lexicographically sortable by creation time). PostgreSQL mirrors the same tables using `JSONB`, `TIMESTAMPTZ`, and `tsvector`.

```sql
CREATE TABLE items (
    id              TEXT PRIMARY KEY,
    owner_id        TEXT NOT NULL,
    source_url      TEXT,
    raw_text        TEXT,
    user_note       TEXT,
    user_tags_json  TEXT NOT NULL DEFAULT '[]',
    visibility      TEXT NOT NULL DEFAULT 'private',
    status          TEXT NOT NULL DEFAULT 'pending',
    resolved_kind   TEXT NOT NULL DEFAULT 'unknown',
    resolved_title  TEXT,
    resolved_summary TEXT,
    resolved_category TEXT,
    resolved_tags_json TEXT NOT NULL DEFAULT '[]',
    preview_blob_id TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    deleted_at      INTEGER
);

CREATE INDEX idx_items_owner_created ON items (owner_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_items_owner_kind ON items (owner_id, resolved_kind) WHERE deleted_at IS NULL;

CREATE TABLE blobs (
    id          TEXT PRIMARY KEY,
    owner_id    TEXT NOT NULL,
    item_id     TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    role        TEXT NOT NULL,
    mime_type   TEXT NOT NULL,
    byte_size   INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    filename    TEXT,
    width       INTEGER,
    height      INTEGER,
    storage_key TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);

CREATE INDEX idx_blobs_item ON blobs (item_id);
CREATE INDEX idx_blobs_owner_sha ON blobs (owner_id, sha256);

CREATE TABLE item_enrichments (
    item_id         TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    plugin_id       TEXT NOT NULL,
    stage           TEXT NOT NULL,
    detected_kind   TEXT,
    title           TEXT,
    summary         TEXT,
    extracted_text  TEXT,
    category        TEXT,
    auto_tags_json  TEXT NOT NULL DEFAULT '[]',
    confidence      REAL,
    data_json       TEXT NOT NULL DEFAULT '{}',
    error           TEXT,
    updated_at      INTEGER NOT NULL,
    PRIMARY KEY (item_id, plugin_id)
);

CREATE TABLE collections (
    id          TEXT PRIMARY KEY,
    owner_id    TEXT NOT NULL,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    query       TEXT,
    visibility  TEXT NOT NULL DEFAULT 'private',
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

CREATE TABLE collection_items (
    collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    item_id       TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    added_at      INTEGER NOT NULL,
    PRIMARY KEY (collection_id, item_id)
);

CREATE TABLE jobs (
    id           TEXT PRIMARY KEY,
    owner_id     TEXT NOT NULL,
    item_id      TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    stage        TEXT NOT NULL,
    plugin_id    TEXT,
    status       TEXT NOT NULL DEFAULT 'queued',
    attempts     INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    run_after    INTEGER NOT NULL,
    last_error   TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE INDEX idx_jobs_poll ON jobs (status, run_after);

CREATE TABLE plugin_kv (
    plugin_id  TEXT NOT NULL,
    owner_id   TEXT NOT NULL,
    key        TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, owner_id, key)
);

CREATE VIRTUAL TABLE items_fts USING fts5 (
    item_id UNINDEXED,
    owner_id UNINDEXED,
    title,
    summary,
    user_note,
    raw_text,
    extracted_text,
    tags,
    source_url,
    tokenize = 'unicode61 remove_diacritics 2'
);
```

---

## 4. Storage Trait Boundaries

`sinus-core` defines four async traits implemented by `sinus-storage`:

```rust
#[async_trait]
pub trait ItemStore: Send + Sync {
    async fn create_item(&self, item: NewItem) -> CoreResult<ItemRecord>;
    async fn get_item(&self, owner_id: &str, id: &str) -> CoreResult<Option<ItemDetail>>;
    async fn update_item(&self, owner_id: &str, id: &str, patch: ItemPatch) -> CoreResult<ItemRecord>;
    async fn delete_item(&self, owner_id: &str, id: &str) -> CoreResult<bool>;
    async fn upsert_enrichment(&self, enrichment: EnrichmentInput) -> CoreResult<()>;
    async fn delete_enrichments(&self, item_id: &str, plugin_id: Option<&str>) -> CoreResult<()>;
    async fn recompute_resolved(&self, item_id: &str, plugin_priority: &[String]) -> CoreResult<ItemRecord>;
    async fn search(&self, owner_id: &str, query: SearchQuery) -> CoreResult<Page<ItemSummary>>;
    async fn create_blob_meta(&self, blob: NewBlob) -> CoreResult<BlobRecord>;
    async fn get_blob_meta(&self, owner_id: &str, id: &str) -> CoreResult<Option<BlobRecord>>;
}

#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn put(&self, key: &str, bytes: Bytes) -> CoreResult<()>;
    async fn get(&self, key: &str) -> CoreResult<Option<Bytes>>;
    async fn delete(&self, key: &str) -> CoreResult<()>;
    async fn exists(&self, key: &str) -> CoreResult<bool>;
}

#[async_trait]
pub trait JobStore: Send + Sync {
    async fn enqueue(&self, job: NewJob) -> CoreResult<String>;
    async fn claim_next(&self, now_ms: i64) -> CoreResult<Option<JobRecord>>;
    async fn complete(&self, id: &str) -> CoreResult<()>;
    async fn fail(&self, id: &str, err: &str, next_run_after_ms: Option<i64>) -> CoreResult<()>;
}

#[async_trait]
pub trait PluginKvStore: Send + Sync {
    async fn get(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<Option<Value>>;
    async fn set(&self, plugin_id: &str, owner_id: &str, key: &str, value: Value) -> CoreResult<()>;
    async fn delete(&self, plugin_id: &str, owner_id: &str, key: &str) -> CoreResult<()>;
}
```

### Backends

| Layer | Phase 1 Default | Phase 4 Hosted |
|---|---|---|
| `ItemStore` / `JobStore` / `PluginKvStore` | `SqliteStorage` (`sqlx` + WAL mode + FTS5) | `PostgresStorage` (`sqlx` + `tsvector` + `FOR UPDATE SKIP LOCKED`) |
| `BlobStore` | `LocalFsBlobStore` (sharded by SHA-256 prefix under `<data_dir>/blobs/ab/cd/...`) | `S3BlobStore` (`object_store` crate, compatible with S3 / R2 / MinIO) |

---

## 5. Luau Plugin System (`sinus-plugin-rt`)

### Plugin Package Structure

The built-in plugins are compiled into `sinus-server`, so the binary works from any directory. Every other plugin is a directory discovered from `[plugins].dirs`, and a directory with the same `id` as a built-in plugin replaces it:

```text
plugins/classifier-llm/
├── sinus-plugin.json
├── init.luau
└── sinus.luau
```

`sinus.luau` is generated/synced by Sinus so both humans and coding agents get exact type definitions for the host SDK.

### Manifest Schema (`sinus-plugin.json`)

```json
{
  "id": "classifier-llm",
  "name": "System 1 LLM Classifier",
  "version": "0.1.0",
  "target": "server",
  "entry": "init.luau",
  "priority": 50,
  "hooks": ["item.classify"],
  "permissions": [
    "items.read",
    "items.enrich",
    "ai.call",
    "blobs.read",
    "kv"
  ],
  "config_schema": {
    "base_url": { "type": "string", "default": "http://localhost:11434/v1" },
    "model": { "type": "string", "default": "qwen2.5vl:7b" },
    "api_key": { "type": "string", "default": "" },
    "api_key_env": { "type": "string", "default": "" },
    "taxonomy": {
      "type": "string_array",
      "default": ["article", "image", "screenshot", "code", "video", "paper", "tool", "design", "reference", "note"]
    }
  }
}
```

### Permission Model

Every host API call checks the calling plugin's manifest permissions at runtime. Undeclared capabilities are rejected immediately.

| Scope | Permission | Grants |
|---|---|---|
| Server | `auth.provide` | Register `auth.resolve` hook to authenticate HTTP requests |
| Server | `items.read` | Read item metadata, enrichments, and search within authorized owner scope |
| Server | `items.write` | Create/update item metadata or trigger reprocessing |
| Server | `items.enrich` | Write namespaced enrichment output for an item |
| Server | `blobs.read` | Read blob bytes (e.g., images for vision/OCR or thumbnailing) |
| Server | `blobs.write` | Store derived blobs (`preview`, `archive`) |
| Server | `network` | Outbound HTTP via `sinus.http` (supports optional `allowed_hosts` restriction) |
| Server | `ai.call` | Structured LLM calls via `sinus.ai.structured` |
| Server | `kv` | Per-plugin persistent key-value storage |
| Client | `ui.commands` | Register launcher commands and quick capture actions |
| Client | `ui.preview` | Register custom item preview renderers for specific `detected_kind` values |
| Client | `ui.slot` | Mount UI widgets into named GPUI layout slots |
| Client | `clipboard.read` / `clipboard.write` | Access system clipboard through `sinus-platform` |

### Server Hook Lifecycle

```mermaid
flowchart LR
    req[HTTP Request] --> auth[auth.resolve]
    auth --> before[item.ingest.before]
    before --> persist[(Persist Item + Blobs)]
    persist --> sse1[SSE item.created]
    persist --> q[(Enqueue Pipeline)]
    q --> s1[Stage 1: item.extract]
    s1 --> s2[Stage 2: item.classify]
    s2 --> s3[Stage 3: item.post]
    s3 --> resolve[Recompute Resolved View + FTS]
    resolve --> sse2[SSE item.updated]
```

- **`auth.resolve(req)`**: Synchronous, runs on every API request. Exactly one auth plugin is active (configured in `sinus.toml`, defaults to `auth-none`). Returns `{ id = "...", role = "owner" | "member" }` or `nil` (HTTP 401).
- **`item.ingest.before(draft)`**: Synchronous, strict 200ms timeout. Allows lightweight URL normalization, deduplication hints, or validation before persistence.
- **`item.extract(ctx)`**: Async job stage. Fetches remote URLs, sniffs MIME/content types, extracts readable text, generates thumbnails.
- **`item.classify(ctx)`**: Async job stage. Runs after extraction so System 1 models receive clean extracted text, or the image itself for screenshots and pictures, and emit structured classification (`detected_kind`, `category`, `auto_tags`, `summary`, `confidence`).
- **`item.post(ctx)`**: Async job stage. Runs after classification for archivers, external sync, or notifications.
- **`item.deleted(ctx)`**: Async cleanup notification.

### Host Primitives (`sinus` Global in Luau)

Native Rust functions exposed to Luau scripts so plugins stay concise and fast:

```lua
local sinus = require("sinus")

return {
    ["item.classify"] = function(ctx)
        local item = ctx.item
        local content = item.extracted_text or item.raw_text or item.source_url or ""
        if content == "" then
            return nil
        end

        local result = sinus.ai.structured({
            base_url = sinus.config.base_url,
            model = sinus.config.model,
            api_key_env = sinus.config.api_key_env,
            system = "Classify the saved research item into the configured taxonomy.",
            prompt = content,
            schema = {
                detected_kind = "string",
                category = "string",
                title = "string",
                summary = "string",
                auto_tags = { "string" },
                confidence = "number",
            },
        })

        return {
            detected_kind = result.detected_kind,
            category = result.category,
            title = result.title,
            summary = result.summary,
            auto_tags = result.auto_tags,
            confidence = result.confidence,
        }
    end,
}
```

### Sandboxing & Failure Isolation

- Luau runs with standard `io`, `os.execute`, `debug`, and arbitrary file-loading stripped.
- Each hook invocation runs in a bounded VM execution context with configurable memory cap (default 32 MB) and wall-clock timeout (200 ms for sync hooks, 30 s for async stages).
- A panicking, timing-out, or misconfigured plugin records its error on `item_enrichments.error` and transitions only that job—raw item capture always succeeds.
- In development mode (`plugins.hot_reload = true`), file-system watching reloads modified plugin scripts without restarting `sinus-server`.

---

## 6. HTTP & Real-Time API (`sinus-server`)

All endpoints are mounted under `/v1` and speak JSON (with multipart/binary streaming for blobs).

### Endpoints

| Method & Path | Purpose |
|---|---|
| `GET /v1/health` | Server health, version, active auth mode, enabled plugins |
| `GET /v1/me` | Current resolved `Actor` from the active auth plugin |
| `POST /v1/items` | Create item (JSON or `multipart/form-data` with one or more files/screenshots); returns immediately with `status = "pending"` |
| `GET /v1/items` | List/filter items with cursor pagination (`q`, `kind`, `tag`, `collection`, `cursor`, `limit`) |
| `GET /v1/items/:id` | Full item detail including blobs and per-plugin enrichments |
| `PATCH /v1/items/:id` | Update user fields (`user_note`, `user_tags`, `visibility`) |
| `DELETE /v1/items/:id` | Soft-delete item (optional `?hard=true`) and emit `item.deleted` |
| `POST /v1/items/:id/reprocess` | Re-enqueue enrichment pipeline (all plugins or specific `plugin_id`) |
| `GET /v1/blobs/:id` | Stream raw or preview blob with `ETag`, `Cache-Control`, and `Content-Type` |
| `GET /v1/collections` / `POST /v1/collections` | List or create manual/smart collections |
| `PATCH /v1/collections/:id` / `DELETE /v1/collections/:id` | Update or remove a collection |
| `POST /v1/collections/:id/items` / `DELETE /v1/collections/:id/items/:item_id` | Add or remove manual collection membership |
| `GET /v1/plugins` | Inspect loaded plugins, status, permissions, and sanitized config |
| `GET /v1/events` | Server-Sent Events stream (`item.created`, `item.updated`, `item.deleted`, `job.failed`) scoped to the authenticated actor |

### Structured Search Query Grammar

`sinus-protocol` parses search queries into a structured AST supported uniformly by SQLite FTS5 and PostgreSQL:

- Free text: `gpui shader bloom`
- Structured filters: `kind:screenshot`, `tag:rust`, `category:design`, `domain:github.com`, `has:blob`, `after:2026-01-01`, `before:2026-12-01`
- Negation: `-tag:archive`, `-kind:image`

---

## 7. Native Desktop Launcher (`sinus-desktop` & `sinus-platform`)

### Modes of Operation

`sinus-desktop` always communicates via `sinus-client-sdk`:

1. **Local Managed Mode (default)**: On startup, checks for a running local `sinus-server` (via Unix domain socket on Linux/macOS or localhost port on Windows). If absent, spawns `sinus-server` as a managed child process with `auth-none` and SQLite+LocalFS in the OS data directory.
2. **Remote Mode**: Points `sinus-client-sdk` at a remote `https://...` URL with the auth credentials expected by that server's auth plugin. Switching profiles requires no code changes.

### OS-Level Capture & Global Invocation (`sinus-platform`)

| Capability | Linux (Wayland / X11) | macOS | Windows |
|---|---|---|---|
| **Global Wake** | XDG Desktop Portal `GlobalShortcuts` + fast local IPC CLI (`sinus toggle`, `sinus capture`, `sinus capture-screenshot`) for compositor keybinds | Carbon / CGEvent hotkey + IPC CLI | `RegisterHotKey` + IPC CLI |
| **Region Screenshot** | XDG Desktop Portal `Screenshot` (with optional compositor backend) | ScreenCaptureKit / native capture | Windows Graphics Capture API |
| **Clipboard** | Wayland/X11 native clipboard (text, URL, PNG image) | `NSPasteboard` | Win32 Clipboard |
| **Background Presence** | StatusNotifierItem tray + daemonized GPUI window | Menu bar item | System tray icon |

### Launcher UX Flows (GPUI)

- **Summon (`sinus toggle`)**: Opens centered Raycast-style command/search bar immediately (<30ms wake).
- **Capture Mode**:
  - Paste URL/text/image directly into the bar → Enter saves immediately and dismisses.
  - `sinus capture`, `sinus capture-screenshot`, and the tray menu save instantly in the background and confirm with a desktop notification; the launcher never opens.
  - `--note`, or the shortcuts inside the bar, open the form instead → optional 1-line note/tag → Enter saves.
  - Drag & drop any file onto the overlay → saves as blob item.
- **Recall Mode**:
  - Type to live-search (`kind:screenshot rust`, free text, tags).
  - Split preview pane renders native GPUI views: GPU-decoded images/screenshots, formatted readable articles, syntax-aware snippets, metadata badges, and live enrichment status via SSE.
  - One-keystroke actions: copy content/image, open source URL, edit tags/note, re-classify, delete.

---

## 8. Built-In Official Plugins

All built-in plugins use the exact same `sinus-plugin-rt` interface as third-party plugins and can be disabled or replaced in `sinus.toml`.

| Plugin ID | Target | Phase | Responsibility |
|---|---|---|---|
| `auth-none` | Server | 1 | Default local owner (`id = "local"`), zero auth friction |
| `auth-token` | Server | 1 | Constant-time bearer token validation against env/config secret |
| `extractor-web` | Server | 2 | HEAD/GET content sniffing (direct image/PDF vs HTML), OpenGraph/oEmbed, readability extraction, thumbnail generation |
| `classifier-llm` | Server | 2 | OpenAI-compatible structured System 1 classification (Ollama, vLLM, llama.cpp, OpenRouter, OpenAI, Gemini, Anthropic). Sends images and screenshots to multimodal models and stores their visible text as searchable `extracted_text`, so no separate OCR plugin is needed |
| `auth-accounts` | Server | 4 | Multi-user accounts, password/passkey/OAuth sessions, JWT/cookie validation |
| `archiver-web` | Server | 4 | Stores local readable snapshot/assets to protect against link rot |
| `share-links` | Server | 4 | Public/unlisted share URLs and RSS/JSON feeds for shared items and collections |

---

## 9. Configuration (`sinus.toml`)

Running `sinus-server` with no config file works out of the box using local defaults. When `[plugins].enabled` is omitted, only the configured auth plugin and `extractor-web` are enabled; every other plugin must be listed explicitly. When customization is desired, `sinus.toml` configures storage, server binding, and plugins:

```toml
[server]
bind = "127.0.0.1:7420"
data_dir = "~/.local/share/sinus"

[storage]
database = "sqlite"
blobs = "local_fs"

[auth]
plugin = "auth-none"

[plugins]
dirs = ["./plugins", "~/.config/sinus/plugins"]
enabled = ["auth-none", "extractor-web", "classifier-llm"]
hot_reload = false

[plugins.config.classifier-llm]
base_url = "http://localhost:11434/v1"
model = "qwen2.5vl:7b"
```

---

## 10. Phased Delivery Plan

Each phase delivers complete, tested modules rather than shallow prototypes:

- **Phase 1 — Core Server, Storage & Plugin Engine**
  - Workspace setup, `sinus-protocol`, `sinus-core`, `sinus-storage` (complete SQLite + FTS5 + LocalFS), `sinus-plugin-rt` (Luau sandbox, manifest loader, permission enforcement, `sinus.luau` SDK generation, hot-reload), `sinus-server` (full `/v1` HTTP + SSE + durable job worker), `sinus-client-sdk`, plus `auth-none` and `auth-token` plugins.
  - Verified with end-to-end integration tests covering capture, blob streaming, search, auth plugins, job retries, and SSE updates.
- **Phase 2 — Built-In Extraction, System 1 Classification & Search**
  - Native Rust host primitives (`sinus.http`, `sinus.html`, `sinus.image`, `sinus.ai.structured`).
  - Complete `extractor-web` and `classifier-llm` Luau plugins, structured search query parser, and `docs/plugins.md` agent authoring guide.
  - Verified against real URLs (direct images, articles, non-HTML files) and mock/local OpenAI-compatible endpoints.
- **Phase 3 — Native GPUI Desktop Launcher**
  - `sinus-platform` (global shortcuts, IPC wake CLI, region screenshots, clipboard, tray) and `sinus-desktop` (GPUI overlay, capture flows, live search, rich native previews, local managed server + remote profile switching, client-side Luau plugin hooks).
- **Phase 4 — Personal Self-Hosting Polish, Web App & Power Plugins**
  - **No-TOML desktop UX**: manage profiles (add/edit/remove/test connection) and settings directly in the GPUI app and via `sinus profile ...` CLI commands (`desktop.toml` remains internal storage).
  - **No-TOML AI setup**: `sinus ai ...` and the launcher's `AI Classifier Settings` edit the local managed server's `~/.config/sinus/sinus.toml` and restart it. Local profiles without a `config_path` use that file automatically.
  - **Single-user personal hosting first**: self-hostable personal VPS with `auth-token` (plus SQLite + LocalFS, and optional `PostgresStorage` / `S3BlobStore`), keeping `owner_id` isolation and composable `auth.resolve` / `Actor` boundaries clean so multi-user `auth-accounts` can be added in a later version without core rewrites.
  - **Web App (phone & browser access)**: mobile-friendly web UI served over the same `/v1` HTTP + SSE API (frontend stack to be chosen before implementation).
  - **Power plugins**: `archiver-web` and `share-links` (`auth-accounts` deferred to a later multi-user iteration).
