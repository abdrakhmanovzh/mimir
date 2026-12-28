# Mimir Architecture

Mimir is a self-hostable, extendable personal capture vault for saving anything encountered during research—links, screenshots, images, snippets, and files—through an OS-level launcher and organizing it automatically via a plugin pipeline.

## 1. Design Principles

1. **OS-level capture first**: The primary client is a native GPU-rendered desktop app in an ordinary resizable window, built in Rust with [Rune](https://github.com/anomalyco/rune) and `rune-kit`—no Electron, no WebView wrappers.
2. **Strict server/client decoupling**: The desktop client and server never share internal state or database access. Everything communicates through a versioned HTTP/SSE protocol (`mimir-protocol` + `mimir-client-sdk`), so anyone can fork the client or build new ones (TUI, mobile, web, CLI).
3. **Small fixed primitives, infinite semantic types**: Core stores only three raw input primitives—URL, text, and binary blobs. Semantic kinds (`article`, `image`, `screenshot`, `arxiv-paper`, etc.) are open strings owned by plugins.
4. **Everything policy-driven is a plugin**: Authentication, content extraction, System 1 AI classification, archival, and custom UI previews are Luau plugins. Cloning and running Mimir defaults to zero-auth local mode (`auth-none`).
5. **Agent-friendly Luau plugin ecosystem**: Plugins run in a sandboxed Luau runtime (`mlua`) backed by fast native Rust primitives, explicit capability permissions, a typed `mimir.luau` SDK, and hot-reload.
6. **Zero-config local, abstract for scale**: Storage sits behind Rust traits in `mimir-core`. Default backends are SQLite (FTS5) + local filesystem; PostgreSQL + S3/R2 swap in via configuration without changing core or client code.

---

## 2. Workspace Layout

Mimir is organized as a Cargo workspace with strict dependency boundaries:

```text
mimir/
├── Cargo.toml
├── crates/
│   ├── mimir-protocol/     (Pure DTOs, domain types, query AST, SSE event envelopes)
│   ├── mimir-core/         (Business logic, storage/queue traits, enrichment merger)
│   ├── mimir-storage/      (SQLite+FTS5 & LocalFS defaults; Postgres & S3 adapters)
│   ├── mimir-plugin-rt/    (mlua Luau sandbox, manifests, permissions, host primitives)
│   ├── mimir-server/       (Axum HTTP/SSE server, background worker, CLI binary)
│   ├── mimir-client-sdk/   (Typed async Rust client for the public API)
│   ├── mimir-platform/     (Profiles, IPC wake, managed server; `desktop` feature: region screenshots, opening files and links, clipboard and notifier traits)
│   ├── mimir-cli/          (Headless `mimir` CLI, `mimir mcp`, and `mimir skill`, no GUI dependencies)
│   ├── mimir-desktop/      (Optional `mimir-desktop` Rune desktop app, tray, clipboard, notifications, vault browser, client plugin host)
│   └── mimir-testkit/      (Test-only: in-process server, managed-server fixture, fake model endpoints)
├── plugins/
│   ├── auth-none/          (Default single-owner local auth)
│   ├── auth-token/         (Bearer token auth for personal VPS hosting)
│   ├── extractor-web/      (URL sniffer, readability extraction, media metadata, thumbnails)
│   ├── classifier-system1/ (System 1 decision classifier: kind, tags, collections)
│   ├── taxonomy-gardener/  (System 2 gardener: proposes tags, descriptions, and collections)
│   └── llm-openai/         (LLM provider for OpenAI-compatible endpoints, called by other plugins)
└── docs/
    ├── architecture.md
    └── plugins.md
```

### Dependency Rules

```mermaid
flowchart TD
    proto[mimir-protocol]
    core[mimir-core]
    storage[mimir-storage]
    rt[mimir-plugin-rt]
    server[mimir-server]
    sdk[mimir-client-sdk]
    platform[mimir-platform]
    cli[mimir-cli]
    desktop[mimir-desktop]

    core --> proto
    storage --> core
    rt --> proto
    server --> core
    server --> storage
    server --> rt
    sdk --> proto
    cli --> proto
    cli --> sdk
    cli --> platform
    desktop --> cli
    desktop --> sdk
    desktop --> rt
    desktop -- "desktop feature" --> platform
```

The workspace builds three binaries:

| Binary | Crate | What it is |
|---|---|---|
| `mimir-server` | `mimir-server` | The headless HTTP/SSE server and job worker |
| `mimir` | `mimir-cli` | The headless CLI (`profile`, `ai`, `garden`, `collection`, `item`, `trash`, `plugins`, `facets`), the `mimir mcp` server for AI agents, the `mimir skill` installer for agent skills, and the `mimir update` self-updater |
| `mimir-desktop` | `mimir-desktop` | The optional Rune desktop window, tray, and instant capture |

- `mimir-server` and `mimir` are headless and cross-platform: neither links Rune, a display server, D-Bus, or a clipboard library, so both run on servers, in containers, and over SSH.
- `mimir-platform` never depends on Rune. Its `desktop` feature adds region screenshots, opening files and links, and the `Clipboard` and `Notifier` traits. Screenshots go through the XDG Desktop Portal on Linux, falling back to niri's own screenshot UI or `grim` + `slurp`, and through `screencapture -i` on macOS; Windows reports them as unsupported. Only `mimir-desktop` enables the feature; `mimir-cli` uses `mimir-platform` with `default-features = false`.
- `mimir-desktop` implements the tray, the clipboard, and notifications in `src/platform/` on Rune's cross-platform backends (`rune::Tray`, `rune::clipboard`, and `rune-notify`) for Linux, macOS, and Windows. The launcher keeps running without a tray icon or notifications when the desktop offers none.
- `mimir-cli` owns every client module that needs no display: argument parsing, profiles, plugin settings, the gardener, vault commands, MCP, presentation, and the shared `MimirError`. `mimir-desktop` reuses them and adds only the GUI, recall, palette, client plugins, and desktop services.
- The launcher commands of `mimir` (`start`, `toggle`, `show`, `hide`, `capture`, `capture-screenshot`, `quit`) first wake a running launcher over IPC. Only when none is running does `mimir` replace itself with `mimir-desktop`, found through `MIMIR_DESKTOP_BIN`, next to the `mimir` executable, or on `PATH`, forwarding the same command and options. Without `mimir-desktop` installed, those commands fail with a message pointing at the CLI; every other command works the same.
- `mimir-platform::update` is the self-updater behind `mimir update` and the desktop app. It needs no display.
  - **Check**: `GET <base>/latest` on the GitHub releases API, or on `MIMIR_UPDATE_URL`. Only a higher `X.Y.Z` counts; prerelease tags are ignored. The answer is kept in `update-check.json` in the config directory. The desktop app checks once when it starts and reuses an answer younger than 24 hours; `MIMIR_NO_UPDATE_CHECK=1` turns this check off, but not `mimir update` or `Check for updates`. Previews never check.
  - **Install**: the bundle is `mimir-desktop-<tag>-<target>` when `mimir-desktop` is next to the running program and `mimir-<tag>-<target>` otherwise. The archive (at most 256 MiB) must match its line in `SHA256SUMS.txt` and is unpacked into a temporary folder inside the install directory before any file is touched. Archives with absolute or `..` paths are rejected. Each binary is then renamed into place; on Windows the previous one is first moved to `.exe.old`. On Linux an existing `mimir.desktop` entry, whose `Exec` line is kept, and icon are refreshed too.
  - **Restart**: `mimir update` quits a running launcher over IPC and starts the new one with `mimir-desktop start`. The desktop app shuts down like `Quit` and then starts the new version with its own `--config`, `--profile`, and `--socket`. A `mimir-server` started by hand has to be restarted by hand.
- `mimir-desktop` and `mimir-cli` **never** depend on `mimir-core`, `mimir-storage`, or `mimir-server`.
- `mimir-core` **never** depends on SQLite, Postgres, S3, Axum, or Rune.

---

## 3. Domain & Data Model

### Raw Capture vs. Plugin Enrichment

Every saved `Item` separates immutable **user capture data** from re-runnable **plugin enrichments**:

- **Raw Capture (user truth)**: `source_url`, `raw_text`, attached `original` blobs, `user_note`, `user_tags`, `owner_id`. Plugins never overwrite user-authored fields.
- **User Overrides**: `user_title` and `user_category` replace the plugin values in the resolved view, and `removed_tags` hides plugin tags the user deleted. They survive reprocessing. A tag in both `user_tags` and `removed_tags` stays visible.
- **Per-Plugin Enrichments (`item_enrichments`)**: Each plugin writes its own namespaced record (`detected_kind`, `title`, `summary`, `extracted_text`, `auto_tags`, `category`, `confidence`, arbitrary JSON `data`).
- **Collection Filing**: A plugin can return `collection_ids` with its enrichment. `mimir-server` adds the item to those of the owner's manual collections. Smart, missing, and other owners' collections are ignored, and an item is never removed automatically.
- **Resolved View**: `mimir-core` projects the active enrichments (ordered by plugin priority) onto the `Item` response and full-text search index. Swapping or disabling a classifier plugin and triggering reprocess cleanly replaces only that plugin's output.

### Core Entities

| Entity | Purpose |
|---|---|
| `Item` | Universal saved unit with raw primitives (`source_url`, `raw_text`, blobs), user metadata (`user_note`, `user_title`, `user_category`, `user_tags`, `removed_tags`, `visibility`), processing status, and merged enrichment fields. |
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
    user_title      TEXT,
    user_category   TEXT,
    user_tags_json  TEXT NOT NULL DEFAULT '[]',
    removed_tags_json TEXT NOT NULL DEFAULT '[]',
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
CREATE INDEX idx_items_owner_url ON items (owner_id, source_url) WHERE deleted_at IS NULL AND source_url IS NOT NULL;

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

`mimir-core` defines four async traits implemented by `mimir-storage`:

```rust
#[async_trait]
pub trait ItemStore: Send + Sync {
    async fn create_item(&self, item: NewItem) -> CoreResult<ItemRecord>;
    async fn get_item(&self, owner_id: &str, id: &str) -> CoreResult<Option<ItemDetail>>;
    async fn update_item(&self, owner_id: &str, id: &str, patch: ItemPatch) -> CoreResult<ItemRecord>;
    async fn delete_item(&self, owner_id: &str, id: &str) -> CoreResult<bool>;
    async fn restore_item(&self, owner_id: &str, id: &str, now_ms: i64) -> CoreResult<Option<ItemSummary>>;
    async fn find_active_by_source_url(&self, owner_id: &str, source_url: &str) -> CoreResult<Option<ItemSummary>>;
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

## 5. Luau Plugin System (`mimir-plugin-rt`)

### Plugin Package Structure

The built-in plugins are compiled into `mimir-server`, so the binary works from any directory. Every other plugin is a directory discovered from `[plugins].dirs`, and a directory with the same `id` as a built-in plugin replaces it:

```text
plugins/classifier-system1/
├── mimir-plugin.json
├── init.luau
└── mimir.luau
```

`mimir.luau` is generated/synced by Mimir so both humans and coding agents get exact type definitions for the host SDK.

### Manifest Schema (`mimir-plugin.json`)

```json
{
  "id": "classifier-system1",
  "name": "System 1 Decision Classifier",
  "version": "0.1.0",
  "target": "server",
  "entry": "init.luau",
  "priority": 50,
  "hooks": ["item.classify", "item.updated", "plugin.action"],
  "permissions": ["items.enrich", "blobs.read", "env.read", "kv", "network", "network.local"],
  "config_schema": {
    "protocol": { "type": "string", "default": "systemone" },
    "base_url": { "type": "string", "default": "https://api.typesafe.ai/v1" },
    "model": { "type": "string", "default": "jev-latest" },
    "api_key": { "type": "string", "default": "" },
    "api_key_env": { "type": "string", "default": "" },
    "timeout_ms": { "type": "number", "default": 15000 },
    "max_prompt_chars": { "type": "number", "default": 16000 },
    "tag_threshold": { "type": "number", "default": 0.8 },
    "collection_threshold": { "type": "number", "default": 0.75 },
    "taxonomy": {
      "type": "string_array",
      "default": ["article", "snippet", "note", "image", "screenshot", "file", "bookmark", "reference"]
    },
    "categories": { "type": "string_array", "default": [] },
    "tags": {
      "type": "string_array",
      "default": ["rust", "ai", "web", "linux", "docs", "tutorial", "tool", "idea", "quote", "bug", "receipt", "todo", "design", "reading", "security", "database", "cli", "api", "ui", "video"]
    },
    "tag_descriptions": { "type": "object", "default": {} },
    "send_url_preview_image": { "type": "boolean", "default": true },
    "kind_descriptions": { "type": "object", "default": {} },
    "tag_thresholds": { "type": "object", "default": {} },
    "learn_from_feedback": { "type": "boolean", "default": true },
    "learning_rate": { "type": "number", "default": 0.06 },
    "min_learned_threshold": { "type": "number", "default": 0.45 },
    "max_learned_threshold": { "type": "number", "default": 0.95 }
  }
}
```

`config_schema` fields have the type `string`, `number`, `boolean`, `string_array`, or `object`. An `object` field holds a nested table: `tag_descriptions` maps a tag to its `true_description` and `false_description`, and overrides the descriptions built into the classifier field by field.

Tags are the only taxonomy Mimir shows. `categories` is empty by default and is not offered by `mimir ai` or the launcher, so the classifier asks no category question. It stays in the schema, and `category` stays in the storage and plugin protocol, so older databases and third-party plugins keep working. Saving the classifier settings removes a leftover `categories` list from `mimir.toml`.

### Permission Model

Every host API call checks the calling plugin's manifest permissions at runtime. Undeclared capabilities are rejected immediately.

| Scope | Permission | Grants |
|---|---|---|
| Server | `auth.provide` | Register `auth.resolve` hook to authenticate HTTP requests |
| Server | `items.read` | Read item metadata, enrichments, and search within authorized owner scope via `mimir.items.search` and `mimir.items.get` |
| Server | `items.write` | Create items, update user metadata, or trigger reprocessing within the owner scope via `mimir.items.create`, `mimir.items.update`, and `mimir.items.reprocess` |
| Server | `items.enrich` | Write namespaced enrichment output for an item |
| Server | `blobs.read` | Read blob bytes (e.g., images to classify or thumbnail) |
| Server | `blobs.write` | Store derived blobs (`preview`, `archive`) |
| Server | `network` | Outbound HTTP to public addresses via `mimir.http` (supports optional `allowed_hosts` restriction) |
| Server | `network.local` | Everything `network` grants, plus loopback, LAN, and other private addresses |
| Server | `kv` | Per-plugin persistent key-value storage |
| Server | `plugins.call` | Run the `plugin.action` hook of other enabled plugins via `mimir.plugins.action` |
| Client | `ui.commands` | Register launcher commands and quick capture actions |
| Client | `ui.preview` | Register custom item preview renderers for specific `detected_kind` values |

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

- **`auth.resolve(req)`**: Synchronous, runs on every API request. Exactly one auth plugin is active (configured in `mimir.toml`, defaults to `auth-none`). Returns `{ id = "...", role = "owner" | "member" }` or `nil` (HTTP 401).
- **`item.ingest.before(draft)`**: Synchronous, strict 200ms timeout. Allows lightweight URL normalization, deduplication hints, or validation before persistence.
- **`item.extract(ctx)`**: Async job stage. Fetches remote URLs, sniffs MIME/content types, extracts readable text, generates thumbnails.
- **`item.classify(ctx)`**: Async job stage. Runs after extraction so System 1 models receive clean extracted text, or the image itself for screenshots and pictures, and emit a classification (`detected_kind`, `category`, `auto_tags`, `collection_ids`, `confidence`).
- **`item.post(ctx)`**: Async job stage. Runs after classification for archivers, external sync, or notifications.
- **`item.updated(ctx)`**: Async notification after a user or client edit (`PATCH /v1/items/:id`, a merged duplicate-URL capture, or `mimir.items.update`). Receives the updated `item`, its `enrichments`, and the `previous` user-editable fields, so learners, sync plugins, and audit logs can react to exactly what changed. The server reads the previous state only when an enabled plugin declares the hook, and pipeline status changes never trigger it.
- **`item.deleted(ctx)`**: Async cleanup notification.
- **`plugin.action(ctx)`**: Runs on demand through `POST /v1/plugins/:id/actions/:action`, outside the item pipeline. Receives `{ action, input, collections }` in the calling actor's owner scope and returns any JSON value. Other plugins can run it through `mimir.plugins.action`. Server plugins only.

### Host Primitives (`mimir` Global in Luau)

Native Rust functions exposed to Luau scripts so plugins stay concise and fast. They are generic: HTTP, JSON, base64, HTML, images, blobs, item search, and key-value storage. No primitive knows about a specific service.

```lua
return {
    ["item.classify"] = function(ctx)
        local item = ctx.item
        local content = item.raw_text or item.source_url or ""
        if content == "" then
            return nil
        end

        local response = mimir.http.request({
            method = "POST",
            url = mimir.config.base_url .. "/systemone",
            headers = {
                ["Content-Type"] = "application/json",
                Authorization = "Bearer " .. mimir.env.get(mimir.config.api_key_env),
            },
            body = mimir.json.encode({
                model = mimir.config.model,
                state = content,
                questions = {
                    kind = {
                        type = "choice",
                        instructions = "What kind of item is this?",
                        criteria = {
                            article = "A written piece to read",
                            snippet = "A fragment of source code or a command",
                        },
                    },
                    rust = { type = "noul", instructions = "Is \"rust\" a main subject of this item's content?" },
                },
            }),
            follow_redirects = false,
        })
        if response.status ~= 200 then
            error(`decision endpoint returned HTTP {response.status}`)
        end

        local answers = mimir.json.decode(response.body).answers
        return {
            detected_kind = answers.kind.choice,
            confidence = answers.kind.confidence,
            auto_tags = if answers.rust.noul >= 0.8 then { "rust" } else {},
        }
    end,
}
```

### System 1 Decision Models

`classifier-system1` talks to decision models: non-autoregressive models that answer a fixed set of questions in a single pass with calibrated probabilities. They never generate text, so Mimir stores no AI-written titles, summaries, or transcriptions.

**All AI wire formats live in Luau.** No Rust crate builds a provider's request, parses its answers, or lists the valid protocols. `mimir ai` and the launcher's settings form store `protocol` as plain text, and the plugin interprets it. The bundled plugin supports three:

| Protocol | Endpoint | API key header | Servers |
|---|---|---|---|
| `systemone` | `POST <base_url>/systemone` | `Authorization: Bearer` | TypeSafe Jev, Ollama, `ollaya`, LocalAI, OpenRouter |
| `gemini` | `POST <base_url>/decisions` | `x-goog-api-key` | Google Gemini Decision |
| `openai` | `POST <base_url>/decisions` | `Authorization: Bearer` | OpenAI Decisions API |

The plugin builds each request with `mimir.json` and `mimir.base64`, sends it with `mimir.http`, and normalizes the answers. It asks for the kind, every configured tag, and every manual collection in one call, plus a category only when `categories` is set by hand. To support another provider, put a directory with the id `classifier-system1` in `~/.config/mimir/plugins`; it replaces the bundled plugin and can accept any `protocol` name. Rust does not need to be recompiled.

**Learning from corrections also lives in Luau.** The classifier declares `item.updated` and compares `previous` with the edited item. Removing a tag it applied raises that tag's threshold, adding a tag it scored too low lowers it, and re-adding a tag it applied confirms it. The learned thresholds are kept in the plugin's `mimir.kv` and read once per classification. Every knob is in `config_schema`: `learn_from_feedback`, `learning_rate`, `min_learned_threshold`, `max_learned_threshold`, manual `tag_thresholds` that always win, `kind_descriptions`, and `send_url_preview_image`, which also sends a saved page's cover image to the model. The `feedback_status` and `reset_feedback` actions inspect and clear what it learned.

### Plugin-to-Plugin Calls & LLM Providers

`mimir.plugins.action(plugin_id, action, input)` runs another plugin's `plugin.action` hook and returns its result, so a feature plugin can use a service without containing its protocol or credentials. `PluginRegistry` dispatches the call itself, on the same snapshot of loaded plugins as the caller, so it needs no host bridge and a reload never mixes versions within one call.

- The caller needs `plugins.call` and an owner scope. The target must be enabled and declare `plugin.action`, and runs in its own VM with its own permissions, config, and key-value storage.
- The target inherits the owner and the caller's remaining deadline, capped at the 90 s action limit. It gets no current item and no `collections`.
- The registry tracks the chain of calling plugins. It rejects a call to a plugin that is already in the chain, and chains of more than 4 plugins.

LLM providers build on this. A plugin whose id starts with `llm-` handles the action `complete`: it takes `{ prompt, system?, model?, temperature?, json? }` and returns `{ text, model }`. The bundled `llm-openai` does this for OpenAI-compatible endpoints, and a user plugin can do it for any other service or sign-in. The contract is described in `docs/plugins.md`.

### System 2 Taxonomy Gardener

The classifier can only pick from the tags it is given. `taxonomy-gardener` improves those tags: on request, it sends a batch of recent items to a reasoning model and proposes new tags, sharper descriptions for existing tags, and new manual collections. It is off by default and never runs in the item pipeline. The model is behind the plugin's own OpenAI-compatible `/chat/completions` endpoint, or behind the LLM provider plugin named by `llm_plugin`.

1. **Propose**: `mimir garden run` or the launcher's gardener (Ctrl+Shift+G) calls the plugin's `propose` action with the current tags and `tag_descriptions`. Items without tags are sent as `untagged_items`, so the model sees which subjects the tags miss. Items the person corrected also show the classifier's `auto_tags`, the `missed_tags` and `rejected_auto_tags`, and a `corrections` summary of false positives, false negatives, and confirmed tags, so the model sharpens the descriptions of the tags that misfire. The plugin validates the model's answer before it returns it.
2. **Review**: The launcher lists every suggestion with a checkbox. The CLI prints them and changes nothing without `--apply`.
3. **Apply**: The client writes accepted tags to `tags` and `tag_descriptions` of `classifier-system1` in the local `mimir.toml`, restarts the managed server, and then creates the accepted collections through the public API.
4. **Reprocess** (optional): The matching items run through `classifier-system1` again with the new taxonomy. If the classifier is not enabled, they run through the full pipeline.

Tags are a setting of the local server. With a remote profile active, proposals and collections use the remote server, but tag changes only reach the local `mimir.toml`.

### Sandboxing & Failure Isolation

- Luau runs with standard `io`, `os.execute`, `debug`, and arbitrary file-loading stripped.
- Each hook invocation runs in a bounded VM execution context with configurable memory cap (default 32 MB) and wall-clock timeout (200 ms for sync hooks, 30 s for async stages, and 90 s for `plugin.action`, whose HTTP requests may use the whole budget instead of 15 s).
- A panicking, timing-out, or misconfigured plugin records its error on `item_enrichments.error` and transitions only that job—raw item capture always succeeds.
- In development mode (`plugins.hot_reload = true`), a one-second polling watcher reloads all plugins when a `mimir-plugin.json` or `*.luau` file under `[plugins].dirs` changes, keeping the previous plugins if the reload fails.
- `PATCH /v1/plugins/{id}` enables, disables, or reconfigures a plugin on a running server, persists the result to `mimir.toml`, and swaps in the reloaded registry without a restart.
- Entry scripts are compiled to Luau bytecode once at load; each hook call loads that bytecode into a fresh sandboxed VM.

---

## 6. HTTP & Real-Time API (`mimir-server`)

All endpoints are mounted under `/v1` and speak JSON (with multipart/binary streaming for blobs).

### Endpoints

| Method & Path | Purpose |
|---|---|
| `GET /v1/health` | Server health, version, active auth mode, enabled plugins |
| `GET /v1/me` | Current resolved `Actor` from the active auth plugin |
| `POST /v1/items` | Create item (JSON or `multipart/form-data` with one or more files/screenshots); returns immediately with `201` and `status = "pending"`. A capture without files whose `source_url` is already saved returns `200` with the existing item instead: new tags are added, a new note is appended, and nothing is reprocessed |
| `GET /v1/items` | List/filter items with cursor pagination (`q`, `kind`, `tag`, `collection`, `cursor`, `limit`). `?deleted=true` lists the trash instead, most recently deleted first; free text in `q` matches nothing there because deleted items leave the search index |
| `GET /v1/items/:id` | Full item detail including blobs and per-plugin enrichments |
| `PATCH /v1/items/:id` | Update user fields (`user_note`, `user_title`, `user_category`, `user_tags`, `removed_tags`, `visibility`). `null` or a blank `user_title` / `user_category` restores the plugin value |
| `DELETE /v1/items/:id` | Soft-delete item (optional `?hard=true`) and emit `item.deleted` |
| `POST /v1/items/:id/restore` | Restore a soft-deleted item and emit `item.updated`; `404` if it is not in the trash. An item deleted before its enrichment finished is queued again |
| `POST /v1/items/:id/reprocess` | Re-enqueue enrichment pipeline (all plugins or specific `plugin_id`) |
| `POST /v1/items/reprocess` | Re-enqueue enrichment for every item matching `q` (search syntax) and `collection_id`, newest first up to `limit`, for all plugins or one `plugin_id`; returns the queued ids |
| `DELETE /v1/trash` | Permanently delete every item in the trash, emit `item.deleted` for each, and return how many were purged |
| `GET /v1/blobs/:id` | Stream raw or preview blob with `ETag`, `Cache-Control`, and `Content-Type` |
| `GET /v1/collections` / `POST /v1/collections` | List or create manual/smart collections |
| `PATCH /v1/collections/:id` / `DELETE /v1/collections/:id` | Update or remove a collection |
| `POST /v1/collections/:id/items` / `DELETE /v1/collections/:id/items/:item_id` | Add or remove manual collection membership |
| `GET /v1/facets` | Item and trash totals plus per-kind, per-tag, and per-category counts for the filter panel |
| `GET /v1/plugins` | Inspect loaded plugins, status, permissions, config schema, sanitized config, and which secrets are set |
| `PATCH /v1/plugins/:id` | Owner only. Enable, disable, or reconfigure a plugin (`{ "enabled": bool, "config": { key: value \| null } }`); reloads the registry live and persists to `mimir.toml` |
| `POST /v1/plugins/:id/actions/:action` | Run the `plugin.action` hook of an enabled plugin with an optional `{ "input": ... }` body and return `{ plugin_id, action, result }` |
| `GET /v1/events` | Server-Sent Events stream (`item.created`, `item.updated`, `item.deleted`, `job.failed`) scoped to the authenticated actor |

### Structured Search Query Grammar

`mimir-protocol` parses search queries into a structured AST supported uniformly by SQLite FTS5 and PostgreSQL:

- Free text: `gpui shader bloom`
- Structured filters: `kind:screenshot`, `tag:rust`, `category:design`, `domain:github.com`, `has:blob`, `has:note`, `is:untagged`, `status:failed` (any enrichment status, such as `pending` or `ready`), `after:2026-01-01`, `before:2026-12-01`
- Negation: `-tag:archive`, `-kind:image`

### Blob Lifecycle & Worker

- Blobs are reference-counted by storage key. Hard-deleting an item, purging it from the trash, or emptying the trash removes its blob rows in the same transaction, and the server deletes a stored file only once no remaining blob row refers to its key.
- The enrichment worker runs at most `[worker].concurrency` jobs at once (default 4, must be at least 1), alongside `poll_interval_ms`, `base_backoff_ms`, and `max_attempts`.

---

## 7. Native Desktop Launcher (`mimir-desktop` & `mimir-platform`)

### Modes of Operation

`mimir-desktop` and `mimir` always communicate via `mimir-client-sdk`:

1. **Local Managed Mode (default)**: On startup, checks for a running local `mimir-server` (via Unix domain socket on Linux/macOS or localhost port on Windows). If absent, spawns `mimir-server` as a managed child process with `auth-none` and SQLite+LocalFS in the OS data directory.
2. **Remote Mode**: Points `mimir-client-sdk` at a remote `https://...` URL with the auth credentials expected by that server's auth plugin. Switching profiles requires no code changes.

### OS-Level Capture & Global Invocation (`mimir-platform` & `mimir-desktop`)

| Capability | Linux (Wayland / X11) | macOS | Windows |
|---|---|---|---|
| **Global Wake** | XDG Desktop Portal `GlobalShortcuts` + fast local IPC CLI (`mimir toggle`, `mimir capture`, `mimir capture-screenshot`) for compositor keybinds; `mimir` starts `mimir-desktop` when no launcher is running | Carbon / CGEvent hotkey + IPC CLI | `RegisterHotKey` + IPC CLI |
| **Region Screenshot** | XDG Desktop Portal `Screenshot`, then niri's screenshot UI or `grim` + `slurp` | `screencapture -i` | Not available yet; reported as unsupported |
| **Clipboard** | `rune::clipboard`: Wayland/X11 (text, URL, PNG image) | `rune::clipboard`: `NSPasteboard` | `rune::clipboard`: Win32 clipboard (reads images offered as `PNG`, not bitmap-only ones) |
| **Background Presence** | `rune::Tray`: StatusNotifierItem | `rune::Tray`: menu bar item | `rune::Tray`: notification area icon |
| **Notifications** | `rune-notify`: `org.freedesktop.Notifications` | `rune-notify`: `UNUserNotificationCenter`, only from a bundled `.app` | `rune-notify`: toasts |

### Desktop UX Flows (Rune)

`mimir-desktop` is one process: a tokio runtime owns the services (`RecallHandle`, `PaletteHandle`, `ProfileSwitcher`, the tray, IPC, and the client plugin host), and the main thread runs the Rune event loop. The UI lives in `crates/mimir-desktop/src/ui/`:

| Module | Role |
|---|---|
| `app.rs` | Builds the Rune `App`, forwards recall, palette, and profile changes into the UI state through `AppHandle::update`, and serves `WindowRequest`s (toggle, show, hide, capture, screenshot, quit) |
| `state.rs` | `Ui`, the one state value every view reads: the latest `RecallState` and `PaletteState`, the route, the open forms, and the decoded images |
| `actions.rs` | Everything the keyboard and the pointer can do, as methods on `Ui` |
| `shell.rs`, `browse.rs`, `reading.rs`, `capture.rs`, `trash.rs`, `settings/` | Views: plain functions from `&Ui` to a Rune element tree |
| `wall.rs`, `masonry.rs`, `cards.rs`, `content.rs`, `highlight.rs` | The collection: scrolling, layout, cards, the words on them, and code colours |
| `theme.rs`, `widgets.rs`, `icons.rs` | Tokens, shared controls, and glyphs (see `docs/design-system.md`) |
| `sample.rs` | Sample data for `mimir-desktop preview`, which renders any screen to a PNG without a display |

The views are built from Rune's own elements with the tokens in `theme.rs`; `rune-kit` supplies the switches, spinners, and scroll bars. Images travel through the services as `Picture` (`src/picture.rs`): encoded bytes and their format, with no UI type attached. The UI decodes them with Rune's `ImageCache` when a card or Focus Mode needs them. Work that waits (saving, testing a profile, a gardener review) runs on the tokio runtime and posts its result back with `AppHandle::update`.

- **Start (`mimir start`)**: Starts the app in the tray without opening its window, e.g. from the desktop's autostart. It does nothing when the app is already running.
- **Summon (`mimir toggle`)**: Opens the window (1280×820, resizable, at least 860×560) when it is hidden or behind other windows, and hides it to the tray when it has focus. `mimir show` and `mimir hide` do one or the other. Ctrl+W and the window's close button also hide it to the tray; the state stays as it was. `mimir quit`, Ctrl+Q, or the tray menu ends the process after pending edits are saved.
- **Capture Mode**:
  - The plus icon, or Ctrl+Shift+V, opens the capture form with the clipboard contents. Pasting an image into the search box does the same.
  - `mimir capture`, `mimir capture-screenshot`, and the tray menu save instantly in the background and confirm with a desktop notification; the window never opens.
  - `--note`, or the shortcuts inside the window, open the form instead → optional note and tags → Ctrl+Enter saves. The form is a panel over the window, which is brought forward when it was hidden. `Capture a region` in the More menu, or Ctrl+Shift+S, hides the window before taking the screenshot and brings it back with the form.
  - Drag & drop any file onto the window → opens the form with the files attached.
- **Workspace**: A full-bleed window with a toolbar (Search, Filter, the branch, Save, and a More menu with the profile and its connection dot, region capture, Trash, Settings, appearance, and `Update to vX.Y.Z` when there is a newer release) and, on Browse, a filter panel that opens over the wall. There is no sidebar. Every view is a route: Browse, Trash, or Settings (Classifier, Profiles, Gardener, Plugins). Esc goes back one step at a time: lightbox, filter popover, capture form, a settings sub-form, pending delete, focused field, Focus Mode, other routes back to Browse, the search text, and finally the filters.
  - **Filters**: One panel with types and tags, counted by `GET /v1/facets`, and collections. Counts reload on connect, refresh, and every change to the vault. Picking a type, tag, or collection sets `active_kind`, `active_tag`, or `active_collection` in the recall state, tracked separately from the search box and combined with whatever is typed there; picking the same entry again clears it, the panel can clear them all, and the filter icon turns gold while one is active. The profile in the More menu opens `Settings → Profiles`.
  - **Search** (`/`, Ctrl+K, or typing while browsing): The field takes the place of the branch. Type to live-search (`kind:screenshot rust`, free text, tags). `>` lists the built-in commands and those of `ui.commands` plugins in a panel under the box; Up/Down moves and Enter runs.
  - **Wall** (`ui/wall.rs`, `ui/masonry.rs`, `ui/cards.rs`) shows API results newest first in columns. `masonry::place` gives every position, for drawing as well as for scrolling and arrow keys, and only the cards near the window are built. An item keeps its column across pages, updates, and thumbnail loads. `ui/content.rs` decides what a save is and which words describe it. `image_gpu_budget` keeps thumbnails on the GPU while the window is idle, because Rune otherwise drops them and the next frame draws without pictures. Thumbnails load in the background, six at a time, and are decoded when their card comes near the window. Nearing the end loads the next page. The arrow keys move to the neighbor in that direction, and Ctrl+N/Ctrl+P step through the results. A click or Enter opens Focus Mode. Ctrl+C copies, Ctrl+O opens the link, Ctrl+R reprocesses, and Ctrl+D or Delete twice moves the item to the trash, on the wall or in Focus Mode. The server event stream refreshes the wall in place.
  - **Focus Mode** (`ui/reading.rs`; the whole window; Ctrl+E opens it and edits the title): Esc or Back returns to the same place on the wall. Left and Right, or the arrows in the header, step through the saves. It shows the full-resolution original image, which opens in a lightbox over the whole window with `Fit` and `Actual size`. Title and note are inline fields that save when they lose focus or the window hides. Tags are bold `#` words and automatic tags are fainter; clicking an automatic tag accepts it and `×` removes a tag for good, also after reprocessing; `Add tag` takes comma-separated tags. The header opens the link and copies; its menu adds a note, reprocesses, and deletes in two steps. It also shows the source link, the summary, the content for notes, snippets, and uploaded files (scraped page text stays indexed but is not shown), the attached files, which open from a private runtime directory or save to a path chosen in the system file dialog, and the blocks of `ui.preview` plugins.
  - **Trash**: Restore an item, or click `Delete` and then `Delete forever`. `Empty trash` arms, then `Delete all N forever` deletes everything in the trash with `DELETE /v1/trash`; Esc or `Cancel` disarms it.
  - **Profiles** (`Settings → Profiles`, Ctrl+Shift+P): Every profile with its address and sign-in. `Use` switches, `Edit` and `Add profile` open a form for local or remote profiles with `Test connection` (Ctrl+T), and `Delete` removes a profile in two steps.
  - **Plugins** (`Settings → Plugins`, or `Plugins` in the command palette): The server's plugins from `GET /v1/plugins`, with their version, hooks, and permissions. Each plugin has an on/off switch (the server rejects disabling the active auth plugin). `Configure` opens the classifier or gardener settings, or, for any other plugin with a config schema, a form built from that schema: switches, text, numbers, comma-separated lists, and JSON objects. Secret fields stay masked, show "Saved (leave blank to keep)" when set, and have Keep / Remove. Only changed fields are sent, through `PATCH /v1/plugins/:id`, and apply live on local and remote profiles alike. Below them, the client plugins loaded by the desktop app, with their status and any load error.
- **Taxonomy Gardener (Ctrl+Shift+G, `Settings → Gardener`, or `Gardener` in the command palette)**:
  - One page holds the review card and, below it, the gardener's model settings. `Run gardener` saves any changes, enables the plugin if needed, and starts a review. The classifier and gardener forms read their settings from `GET /v1/plugins` and save them with `PATCH /v1/plugins/:id`, so they work on remote profiles and never restart the server. Applying a review updates the classifier's `tags` and `tag_descriptions` the same way.
  - `LLM source` picks `Direct`, with its own provider, address, model, and key, or an installed `llm-*` plugin. A chosen plugin replaces those fields with a note that says whether it is on, or a warning when it is off or missing; it is set up under `Settings → Plugins`.
  - Review: each suggestion has a checkbox. `Apply` applies the checked ones, `Apply and reprocess` (Ctrl+Enter) also reprocesses the matching items, and `Run again` (Ctrl+R) starts over.

---

## 8. Built-In Official Plugins

All built-in plugins use the exact same `mimir-plugin-rt` interface as third-party plugins and can be disabled or replaced in `mimir.toml`.

| Plugin ID | Target | Phase | Responsibility |
|---|---|---|---|
| `auth-none` | Server | 1 | Default local owner (`id = "local"`), zero auth friction |
| `auth-token` | Server | 1 | Constant-time bearer token validation against env/config secret |
| `extractor-web` | Server | 2 | HEAD/GET content sniffing (direct image/PDF vs HTML), OpenGraph, readability extraction, thumbnail generation. X, YouTube, and Reddit links are read through the site's oEmbed endpoint first and fall back to the page when that fails; `oembed_base_urls` (`twitter`, `youtube`, `reddit`) points them at other endpoints |
| `classifier-system1` | Server | 2 | System 1 classification in one decision call: kind, tags above a per-tag probability threshold, and filing into matching manual collections. Sends images, screenshots, and web page cover images to the model and falls back to text when it rejects them. Learns per-tag thresholds from the person's tag corrections. Generates no text, so titles and summaries come only from extractors |
| `taxonomy-gardener` | Server | 4 | On-demand System 2 review of recent items: proposes new tags, sharper tag descriptions, and new manual collections for a person to accept |
| `llm-openai` | Server | 4 | LLM provider for other plugins: answers the `complete` action through any OpenAI-compatible `/chat/completions` endpoint |
| `auth-accounts` | Server | 4 | Multi-user accounts, password/passkey/OAuth sessions, JWT/cookie validation |
| `archiver-web` | Server | 4 | Stores local readable snapshot/assets to protect against link rot |
| `share-links` | Server | 4 | Public/unlisted share URLs and RSS/JSON feeds for shared items and collections |

---

## 9. Configuration (`mimir.toml`)

Running `mimir-server` with no config file works out of the box using local defaults. When `[plugins].enabled` is omitted, only the configured auth plugin and `extractor-web` are enabled; every other plugin must be listed explicitly. When customization is desired, `mimir.toml` configures storage, server binding, and plugins:

```toml
[server]
bind = "127.0.0.1:7420"
data_dir = "~/.local/share/mimir"

[storage]
database = "sqlite"
blobs = "local_fs"

[auth]
plugin = "auth-none"

[plugins]
dirs = ["./plugins", "~/.config/mimir/plugins"]
enabled = ["auth-none", "extractor-web", "classifier-system1"]
hot_reload = false

[plugins.config.classifier-system1]
protocol = "systemone"
base_url = "https://api.typesafe.ai/v1"
model = "jev-latest"
api_key_env = "TYPESAFE_API_KEY"

[plugins.config.classifier-system1.tag_descriptions.gardening]
true_description = "The subject matter is growing plants or caring for a garden"
false_description = "The item merely shows plants or mentions a garden in passing"
```

To use the gardener, add `"taxonomy-gardener"` to `enabled` and set its endpoint. `mimir garden configure --enable` does both:

```toml
[plugins.config.taxonomy-gardener]
base_url = "https://generativelanguage.googleapis.com/v1beta/openai"
model = "gemini-2.5-flash"
api_key_env = "GEMINI_API_KEY"
max_items = 40
```

To use an LLM provider plugin instead, enable it as well and name it in `llm_plugin`. The gardener's own endpoint settings are then unused. `mimir garden configure --llm-plugin llm-openai` sets it, and `--llm-plugin ""` clears it:

```toml
[plugins.config.taxonomy-gardener]
llm_plugin = "llm-openai"

[plugins.config.llm-openai]
base_url = "https://api.openai.com/v1"
model = "gpt-4.1-mini"
api_key_env = "OPENAI_API_KEY"
```

---

## 10. Phased Delivery Plan

Each phase delivers complete, tested modules rather than shallow prototypes:

- **Phase 1 — Core Server, Storage & Plugin Engine**
  - Workspace setup, `mimir-protocol`, `mimir-core`, `mimir-storage` (complete SQLite + FTS5 + LocalFS), `mimir-plugin-rt` (Luau sandbox, manifest loader, permission enforcement, `mimir.luau` SDK generation, hot-reload), `mimir-server` (full `/v1` HTTP + SSE + durable job worker), `mimir-client-sdk`, plus `auth-none` and `auth-token` plugins.
  - Verified with end-to-end integration tests covering capture, blob streaming, search, auth plugins, job retries, and SSE updates.
- **Phase 2 — Built-In Extraction, System 1 Classification & Search**
  - Native Rust host primitives (`mimir.http`, `mimir.json`, `mimir.base64`, `mimir.html`, `mimir.image`).
  - Complete `extractor-web` and `classifier-system1` Luau plugins, structured search query parser, and `docs/plugins.md` agent authoring guide.
  - Verified against real URLs (direct images, articles, non-HTML files) and mock System 1 decision endpoints.
- **Phase 3 — Native Rune Desktop App**
  - `mimir-platform` (global shortcuts, IPC wake, and, behind its `desktop` feature, region screenshots), the headless `mimir` CLI in `mimir-cli`, and `mimir-desktop` (Rune window, tray, clipboard, notifications, capture flows, live search, rich native previews, local managed server + remote profile switching, client-side Luau plugin hooks).
- **Phase 4 — Personal Self-Hosting Polish, Web App & Power Plugins**
  - **No-TOML desktop UX**: manage profiles (add/edit/remove/test connection) and settings directly in the desktop app and via `mimir profile ...` CLI commands (`desktop.toml` remains internal storage).
  - **No-TOML AI setup**: `mimir ai status|enable|disable|configure` and the launcher's classifier settings edit the endpoint, key, tags, and tag threshold through `PATCH /v1/plugins/classifier-system1`. The change applies live on the server of the active profile, local or remote, or of the one given with `--profile`; the server persists it to its own `mimir.toml`. An API key is sent once and never shown again: `GET /v1/plugins` only reports that it is set. `--json` prints the plugin as the server returns it.
  - **Taxonomy gardener**: `mimir garden status|enable|disable|configure|run` and the desktop app's `Gardener` set up the System 2 endpoint through `PATCH /v1/plugins/taxonomy-gardener` and apply its suggestions to the classifier's taxonomy the same way. `mimir garden run` attaches to the local server, or starts one for the duration of the command; `--json` prints the proposal and what was applied.
  - **CLI control**: these work on the active profile, or on the one given with `--profile`, and attach to the local server or start one for the duration of the command. `--json` prints the API response instead.
    - `mimir item add [text or URL]` saves text, a link, or files; `mimir item list [query]` takes the search bar syntax plus `--collection` and `--limit`; `mimir item show` prints the item with its blobs and every enrichment, including extracted text and plugin errors; `mimir item edit` changes its title, note, or tags; `mimir item blob` downloads one of its files; `mimir item reprocess` takes an id, `--query`, or `--all`; `mimir item delete` moves it to the trash, and `mimir item delete --hard` deletes it permanently through `DELETE /v1/items/:id?hard=true` without passing through the trash.
    - `mimir collection list|create|rename|delete|add|remove` and `mimir facets`, which counts the items, kinds, and tags in the vault.
    - `mimir trash list|restore|purge|empty`. `purge` only accepts items that are already in the trash; `empty` deletes everything in it.
    - `mimir plugins list|enable|disable|set|run`, where `set <plugin-id> key=value... [--unset key]...` changes plugin config through `PATCH /v1/plugins/:id`, and `run <plugin-id> <action> [--input <json>]` calls `POST /v1/plugins/:id/actions/:action` with the given JSON input (`null` by default) and prints the action's `result`, or the whole response with `--json`.
    - `mimir mcp` serves the vault to AI agents over MCP (JSON-RPC 2.0, one message per line) on standard input and output.
      - **Protocol versions**: `2025-11-25`, `2025-06-18`, `2025-03-26`, and `2024-11-05`. `initialize` answers with the version the client asked for when it is one of these, and with `2025-11-25` otherwise. Its `instructions` explain the search syntax (`kind:`, `tag:`, `category:`, `domain:`, `status:`, `is:untagged`, `has:note`, `has:blob`, `after:`/`before:`, `-` negation) and the two-step trash.
      - **Tools** (19), each with a `title` and `annotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`):
        - Read-only: `search_items`, `get_item`, `get_blob`, `list_facets`, `list_collections`, `list_plugins`.
        - Mutating: `save_item` (`source_url`, `raw_text`, or local `file_paths` uploaded as multipart), `update_item`, `restore_item`, `create_collection` (manual, or smart with `query`), `update_collection`, `add_to_collection`, `remove_from_collection` (collections by name or ID), and `update_plugin` (`enabled` and `config`, where `null` resets a setting).
        - Open-world, because plugins may fetch links and call models: `reprocess_items` (one `item_id`, or a `query` and/or `collection`) and `run_plugin_action`.
        - Destructive: `delete_item` (to the trash, or permanently with `hard`), `empty_trash`, and `delete_collection`.
      - **Results**: a successful call returns the JSON as pretty-printed `text` content and as `structuredContent`, which is always an object: lists come wrapped as `{ "collections": [...] }` and `{ "plugins": [...] }`. Failures return `isError: true` with the message as text.
      - **Blobs**: `get_blob` picks `blob_id`, else the original, else the preview. PNG, JPEG, WebP, and GIF images up to 8 MiB come back as metadata text plus native `image` content (base64 `data` and `mimeType`); text blobs up to 256 KiB come back as UTF-8 text; anything else returns its metadata and a hint. `save_to` writes the exact bytes to a file, or into a folder under the blob's file name, instead.
  - **Agent skills**: `mimir skill list|print|install|uninstall` manages the two [Agent Skills](https://agentskills.io) in `skills/`, `mimir` and `mimir-plugins`.
    - The files are embedded in the binary at compile time, so `skills/` is their only source and the commands work offline, without a runtime or a server.
    - `install` writes `SKILL.md` and `references/` to `<target>/<name>` for each of `--claude`, `--codex`, `--cursor`, `--opencode`, `--agents`, and `--path <dir>`, in the home directory or, with `--project`, in the current one. Installing again overwrites the files.
    - `uninstall` only removes a directory that contains `SKILL.md`, and `install` refuses to write into a directory that has other files but no `SKILL.md`. Both check every target before they change one.
    - `.claude-plugin/marketplace.json` offers the same skills as Claude Code plugins. Keep its version and those in `skills/*/.claude-plugin/plugin.json` in step.
  - **Plugin checks**: `mimir-server --check-plugin <dir>` loads and compiles one plugin directory and prints its summary without reading `mimir.toml` or starting the server.
  - **Single-user personal hosting first**: self-hostable personal VPS with `auth-token` (plus SQLite + LocalFS, and optional `PostgresStorage` / `S3BlobStore`), keeping `owner_id` isolation and composable `auth.resolve` / `Actor` boundaries clean so multi-user `auth-accounts` can be added in a later version without core rewrites.
  - **Web App (phone & browser access)**: mobile-friendly web UI served over the same `/v1` HTTP + SSE API (frontend stack to be chosen before implementation).
  - **Power plugins**: `archiver-web` and `share-links` (`auth-accounts` deferred to a later multi-user iteration).
