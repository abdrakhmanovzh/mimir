# Writing Mimir Plugins

Mimir plugins are small Luau programs that authenticate requests, rewrite captures, enrich saved items, and extend the desktop launcher. Each plugin is a directory with a JSON manifest and an entry script. The script returns a table of hook functions and talks to the host through one injected global, `mimir`.

Sections 1 to 6 describe server plugins, which run in `mimir-server`. Plugins that run in Mimir Desktop share the same format and sandbox; [section 7](#7-client-plugins-mimir-desktop) lists what differs. For the system around it, see [architecture.md](architecture.md).

## 1. Directory Layout & Quick Start

```text
plugins/reading-time/
├── mimir-plugin.json
├── init.luau
└── mimir.luau
```

| File | Required | Purpose |
|---|---|---|
| `mimir-plugin.json` | yes | Manifest: identity, hooks, permissions, config schema |
| `init.luau` | yes | Entry script (rename it with `entry`) |
| `mimir.luau` | no | Generated type reference for people, editors, and coding agents |

### Generate the SDK types

```bash
mimir-server --emit-sdk ./plugins/reading-time/mimir.luau
```

From a source checkout, use `cargo run -p mimir-server -- --emit-sdk ./plugins/reading-time/mimir.luau`. The command expands a leading `~/`, creates missing parent directories, overwrites an existing file, and exits without reading `mimir.toml`, opening the database, or starting the server. Run it again after upgrading Mimir.

The runtime never loads `mimir.luau`. **Do not write `require("mimir")`**: `require` is `nil` in the sandbox and `mimir` is already a global. To stop Luau tooling from reporting an unknown global, put this `.luaurc` next to your plugin:

```json
{ "globals": ["mimir"] }
```

### Discovery and overriding

- `[plugins].dirs` defaults to `["./plugins", "~/.config/mimir/plugins"]`. Relative paths resolve against the server's working directory, and missing directories are skipped.
- Each direct subdirectory containing `mimir-plugin.json` is a plugin. Its identity is the manifest `id`, not the directory name.
- Directories are scanned in the listed order, and subdirectories in sorted order. When two plugins share an `id`, **the last one found wins** and replaces the earlier one completely, including its permissions and defaults. The built-in plugins are embedded in `mimir-server` and load before any directory. To override one, put a plugin with the same `id` in any listed directory.
- An invalid manifest stops the server from starting, even if that plugin is not enabled.
- Plugins load at startup. With `plugins.hot_reload = true`, the server checks `mimir-plugin.json` and `*.luau` files under `[plugins].dirs` every second and reloads every plugin when one changes. If the reload fails, the server logs a warning and keeps the previous plugins running. Without it, restart the server after every change.
- Run `mimir-server --check-plugin <dir>` to validate one plugin directory without starting the server. It checks the manifest, compiles the entry script, runs its top level, and fails when a hook listed in `hooks` is not a function in the returned table. Required config keys without a default get an empty placeholder of their type.

### Enable and configure

```toml
[auth]
plugin = "auth-none"

[plugins]
dirs = ["./plugins", "~/.config/mimir/plugins"]
enabled = ["auth-none", "extractor-web", "classifier-system1", "reading-time"]

[plugins.config.reading-time]
words_per_minute = 200
```

- When `enabled` is **omitted**, only the configured auth plugin and `extractor-web` are enabled. Everything else, including the bundled `classifier-system1`, `taxonomy-gardener`, and `llm-openai` and your own plugins, is opt-in.
- When `enabled` is **present**, it is the complete list. Include the auth plugin, or the server refuses to start.
- An `enabled` entry that matches no discovered plugin is silently ignored. Check `GET /v1/plugins`, which lists every discovered plugin with its `enabled` flag, hooks, and permissions.
- Keys under `[plugins.config.<id>]` must exist in that plugin's `config_schema`.

`PATCH /v1/plugins/{id}` changes these settings on a running server. Only owners may call it. The body takes `enabled` and a `config` object of keys to set; a `null` value removes that key so its default applies again. The server validates the change, reloads the plugins, writes `[plugins].enabled` and `[plugins.config.<id>]` to its `mimir.toml` (the `--config` path, else `./mimir.toml` when it exists, else `~/.config/mimir/mimir.toml`, saved with mode `0600`), and returns the updated plugin. Other sections of the file are kept, but its comments are not. The active auth plugin cannot be disabled.

## 2. Manifest Schema (`mimir-plugin.json`)

```json
{
  "id": "reading-time",
  "name": "Reading Time",
  "version": "0.1.0",
  "target": "server",
  "entry": "init.luau",
  "priority": 90,
  "hooks": ["item.post"],
  "permissions": ["items.read", "items.enrich"],
  "allowed_hosts": [],
  "config_schema": {
    "words_per_minute": { "type": "number", "default": 220 }
  }
}
```

| Field | Type | Default | Rules |
|---|---|---|---|
| `id` | string | required | `^[a-z0-9][a-z0-9-]{1,39}$`: 2–40 lowercase ASCII letters, digits, or dashes, not starting with a dash |
| `name` | string | required | Not blank |
| `version` | string | required | Not blank; the format is not checked |
| `target` | string | required | `server`, `client`, or `both`. `mimir-server` skips `client` plugins, and Mimir Desktop skips `server` plugins |
| `entry` | string | `"init.luau"` | Relative path inside the plugin directory. No `./` prefix, `..`, backslashes, absolute paths, or symlinks that leave the directory |
| `priority` | integer | `100` | **Lower number = higher precedence** |
| `hooks` | string[] | `[]` | Names from [section 3](#3-hook-lifecycle--contracts). Unknown names are rejected |
| `permissions` | string[] | `[]` | Names from [section 4](#4-permissions--sandbox-model). Unknown names are rejected |
| `allowed_hosts` | string[] | `[]` | Outbound host allowlist for `mimir.http`. Empty means no host restriction |
| `config_schema` | object | `{}` | Config keys mapped to field specs |

Unknown top-level fields are ignored, so check spelling: a misspelled `permissions` grants nothing and reports nothing.

Hooks have two permission requirements, checked at load: `auth.resolve` needs `auth.provide`, and `item.extract` or `item.classify` needs `items.enrich`. A `client` plugin that declares `plugin.action` is rejected.

### Priority

Priority sets the order in which plugins run within a hook and which plugin wins when several set the same item field. Ties are broken by `id`, ascending.

| Plugin | Priority |
|---|---|
| `auth-none`, `auth-token` | 10 |
| `classifier-system1` | 50 |
| `taxonomy-gardener`, `llm-openai` | 60 |
| `extractor-web` | 80 |
| Unspecified | 100 |

For example, a kind from `classifier-system1` (50) beats one from `extractor-web` (80). To beat both, use a number below 50. Priority never moves a plugin across stages: all `item.extract` hooks run before any `item.classify` hook.

### `allowed_hosts` matching

| Pattern | Matches | Does not match |
|---|---|---|
| `example.com` | `example.com` and every subdomain | `evilexample.com` |
| `*.example.com` or `.example.com` | Subdomains at any depth | `example.com` |
| `10.0.0.5`, `[::1]` | That exact IP address | Anything else |

Matching ignores case and port. Patterns are bare hosts, so an entry with a scheme, port, or path never matches. `*` alone is not a wildcard for every host. `mimir.http` checks the list again on every redirect.

### `config_schema`

```json
{
  "endpoint": { "type": "string", "required": true },
  "limit": { "type": "number", "default": 10 },
  "dry_run": { "type": "boolean", "default": false },
  "labels": { "type": "string_array", "default": ["inbox"] },
  "aliases": { "type": "object", "default": {} }
}
```

| Property | Meaning |
|---|---|
| `type` | `string`, `number`, `boolean`, `string_array`, or `object` |
| `default` | Used when `mimir.toml` does not set the key. Must match `type` |
| `required` | Defaults to `false`. With no configured value and no `default`, loading fails |
| `secret` | Defaults to `false`. Secret values are never returned by `GET /v1/plugins` |

An `object` value is a TOML table. Only the outer type is checked, so validate its contents in the plugin.

Resolved values are available as `mimir.config.<key>`. An optional key with neither a value nor a default is `nil`. For an enabled plugin, an unknown key, a wrong type, or a missing required key stops the server from starting. Disabled plugins are not config-checked.

A key is also treated as secret when its lowercase name contains `secret`, `password`, `token`, or `api_key` and does not end in `_env`. `GET /v1/plugins` returns each plugin's `config_schema` with these flags, its effective `config` without secret keys, and `configured_secrets`, the secret keys that currently have a value.

Prefer not to put secrets in config. Store the *name* of an environment variable, as `auth-token` does with `token_env`, and read it with `mimir.env.get`. `classifier-system1`, `taxonomy-gardener`, and `llm-openai` also accept a literal `api_key`: `mimir ai configure`, `mimir garden configure`, and the desktop settings forms send it with `PATCH /v1/plugins/{id}`, the server keeps it in a `mimir.toml` that only its owner can read, and `GET /v1/plugins` lists it in `configured_secrets` without ever returning it. Setting a literal key clears `api_key_env`, and setting `api_key_env` clears the literal key. Any field marked `secret` works the same way in the desktop's generic plugin form (`Settings → Plugins → Configure`), which leaves a saved secret alone unless you type a new one or choose Clear.

## 3. Hook Lifecycle & Contracts

The entry script must return a table whose keys are hook names:

```lua
return {
	["item.classify"] = function(ctx)
		return { detected_kind = "note" }
	end,
}
```

A hook runs only if it is **both** listed in the manifest and present in the table. A mismatch in either direction is silently skipped.

| Hook | Runs | Time limit | Returns | On error |
|---|---|---|---|---|
| `auth.resolve` | Every authenticated API request | 200 ms | `Actor` or `nil` | HTTP 500 |
| `item.ingest.before` | Before a new item is saved | 200 ms | `IngestDraft` or `nil` | Capture rejected |
| `item.extract` | Background stage 1 | 30 s | `EnrichmentOutput` or `nil` | Recorded and retried |
| `item.classify` | Background stage 2 | 30 s | `EnrichmentOutput` or `nil` | Recorded and retried |
| `item.post` | Background stage 3 | 30 s | `EnrichmentOutput` or `nil` | Recorded and retried |
| `item.updated` | After a user edit to an item | 30 s | Ignored | Logged only |
| `item.deleted` | After an item is deleted | 30 s | Ignored | Logged only |
| `plugin.action` | On `POST /v1/plugins/{id}/actions/{action}` or a call from [another plugin](#mimirplugins) | 90 s | Any JSON value or `nil` | HTTP 500 |

The `ui.commands` and `ui.preview` hooks run only in Mimir Desktop. See [section 7](#7-client-plugins-mimir-desktop).

### Execution model

Every invocation creates a fresh VM and runs the entry script again, and that time counts toward the limit. This has three consequences:

- Globals and upvalues do not survive between calls. Persist state with `mimir.kv`.
- Top-level code also runs once at startup to validate the plugin, under the 200 ms limit. Keep it to constants and function definitions.
- `mimir.kv`, `mimir.http`, `mimir.html`, `mimir.image`, `mimir.blobs`, `mimir.items`, and `mimir.plugins` are asynchronous. Call them like normal functions from inside a hook. They fail at the top level of the script and do not work inside coroutines you create yourself. `pcall` around them works.

Absent optional fields are `nil`, not a null value. The exception is a JSON `null` nested inside `data`, a stored KV value, or the result of `mimir.json.decode`, which arrives as a non-`nil` userdata sentinel. Check `type(value) == "string"` there rather than `value ~= nil`.

### `auth.resolve`

```lua
type AuthRequest = {
	method: string,
	path: string,
	headers: { [string]: string },
}

type Actor = {
	id: string,
	role: "owner" | "member",
}
```

- Only the plugin named by `[auth].plugin` is called, even if other auth plugins are enabled.
- Header names are lowercase, repeated headers are joined with `", "`, and headers that are not plain visible text are omitted. `path` has no query string.
- `Actor.id` becomes the `owner_id` for all data the request touches.
- `nil` gives HTTP 401. An error, timeout, or malformed actor gives HTTP 500.
- There is no owner yet, so `mimir.kv`, `mimir.blobs`, `mimir.items`, and `mimir.plugins` raise an error here.
- Compare secrets with `mimir.crypto.constant_time_eq`, never `==`.

### `item.ingest.before`

```lua
type IngestDraft = {
	owner_id: string,
	source_url: string?,
	raw_text: string?,
	user_note: string?,
	user_tags: { string },
	visibility: "private" | "unlisted" | "public",
}
```

- Plugins run in priority order, each receiving the previous plugin's draft.
- Return the **whole** draft. `owner_id`, `user_tags`, and `visibility` are mandatory, and an omitted optional field is cleared. Changing the table without returning it has no effect. `nil` keeps the draft as it was.
- **`owner_id` cannot be changed.** Returning a different value fails the capture.
- To reject a capture, call `error("reason")`. The client gets HTTP 400 with code `ingest_rejected`. A timeout, missing permission, or malformed draft gives HTTP 500 with code `plugin_error`. Nothing is saved in either case, so wrap optional work in `pcall`.
- Uploaded files are not visible in the draft. The item does not exist yet, so `mimir.blobs.write` raises an error.
- The server validates `source_url` after this hook. Editing an existing item does not run it.

```lua
return {
	["item.ingest.before"] = function(draft)
		if draft.source_url ~= nil then
			draft.source_url = string.gsub(draft.source_url, "#.*$", "")
		end
		return draft
	end,
}
```

### `item.extract`, `item.classify`, `item.post`

All three stages receive the same `HookContext` and return the same `EnrichmentOutput`:

```lua
type HookContext = {
	item: ItemSummary,
	blobs: { BlobSummary },
	enrichments: { EnrichmentRecord },
	collections: { CollectionSummary },
}

type ItemSummary = {
	id: string,
	owner_id: string,
	source_url: string?,
	raw_text: string?,
	user_note: string?,
	user_title: string?,
	user_category: string?,
	user_tags: { string },
	removed_tags: { string },
	visibility: string,
	status: string,
	resolved_kind: string,
	resolved_title: string?,
	resolved_summary: string?,
	resolved_category: string?,
	resolved_tags: { string },
	preview_blob_id: string?,
	preview_width: number?,
	preview_height: number?,
	created_at: number,
	updated_at: number,
}

type BlobSummary = {
	id: string,
	item_id: string,
	role: "original" | "preview" | "archive" | "attachment",
	mime_type: string,
	byte_size: number,
	sha256: string,
	filename: string?,
	width: number?,
	height: number?,
	created_at: number,
}

type CollectionSummary = {
	id: string,
	owner_id: string,
	name: string,
	kind: "manual" | "smart",
	query: string?,
	visibility: "private" | "unlisted" | "public",
	created_at: number,
	updated_at: number,
}

type EnrichmentRecord = {
	item_id: string,
	plugin_id: string,
	stage: "extract" | "classify" | "post",
	detected_kind: string?,
	title: string?,
	summary: string?,
	extracted_text: string?,
	category: string?,
	auto_tags: { string },
	confidence: number?,
	data: any,
	error: string?,
	updated_at: number,
}

type EnrichmentOutput = {
	detected_kind: string?,
	title: string?,
	summary: string?,
	extracted_text: string?,
	category: string?,
	auto_tags: { string }?,
	collection_ids: { string }?,
	confidence: number?,
	data: any?,
}
```

Timestamps are Unix milliseconds. `status` is `pending`, `processing`, `ready`, or `failed`. `resolved_kind` is `"unknown"` until a plugin sets a kind.

Use each stage for its purpose: `item.extract` fetches and reads content, `item.classify` labels it, and `item.post` does follow-up work such as archiving or notifying.

**Reading earlier output.** Extracted text is on `ctx.enrichments`, not on `ctx.item`. Skip records whose `error` is set. Plugins in the same stage share one snapshot and cannot see each other's output from that stage; later stages can.

**Filing into collections.** `ctx.collections` lists all of the owner's collections. Return the ids of `manual` collections in `collection_ids` to add the item to them. Ids of smart, deleted, or unknown collections are ignored. Filing only ever adds: leaving an id out does not remove the item, and reprocessing an item adds it again if the user had removed it.

**How output is stored.**

- There is one record per item, plugin, and stage. A new result replaces the whole record.
- Text fields must be valid UTF-8, and `data` must be JSON-compatible. Binary strings cause an invalid output error. Store bytes with `mimir.blobs.write`.
- Unknown output fields are dropped without warning. Put custom values in `data`.
- Plugins never overwrite what the user entered.

**How records become the item view.** Successful records are ordered by plugin priority. The first non-blank `detected_kind`, `title`, `summary`, and `category` win, with kind and category lowercased. A `user_title` or `user_category` set by the user beats every plugin. User tags come first, followed by every plugin's `auto_tags`, trimmed, lowercased, and deduplicated. Plugin tags listed in `removed_tags` are left out, also after reprocessing. All `extracted_text` is indexed for search. `confidence` is stored but does not affect ranking.

**Errors and retries.**

- An error, timeout, or invalid output replaces the plugin's record for that stage with one containing only `error`. Other plugins in the stage still run and keep their results.
- The stage is attempted up to `worker.max_attempts` times (default 3). The delay starts at `worker.base_backoff_ms` (default 2000), doubles each time, and is capped at 15 minutes. The next stage waits for these attempts.
- A retry skips plugins that already have a successful record for the stage. A plugin that returned `nil` has no record, so **it runs again**. Make external side effects idempotent.
- After the last attempt the server emits a `job.failed` event for each failed plugin and continues with the next stage. An item with any remaining error ends as `failed`; otherwise it ends as `ready`.
- Return `nil` when the plugin does not apply to an item. Raise an error only when a retry could help or the user should see the failure.

To run the pipeline again for one item, send `POST /v1/items/{id}/reprocess`. Add `{"plugin_id": "reading-time"}` to rerun a single plugin.

### `item.updated`

```lua
type ItemUpdatedPrevious = {
	user_title: string?,
	user_note: string?,
	user_category: string?,
	user_tags: { string },
	removed_tags: { string },
	visibility: "private" | "unlisted" | "public",
}

type ItemUpdatedContext = {
	item: ItemSummary,
	previous: ItemUpdatedPrevious,
	enrichments: { EnrichmentRecord },
}
```

Runs in the background, once and without retries, after a person or client changes an item: `PATCH /v1/items/{id}`, a capture of a URL that is already saved (which merges its note and tags), and `mimir.items.update` from a plugin. `item` and `enrichments` are the state after the change and `previous` holds the user-editable fields before it, so a plugin can compute exactly what the person changed. Status changes made by the background pipeline do not trigger it. The server only reads the previous state when at least one enabled plugin declares this hook. Use it to learn from corrections, sync edits elsewhere, or keep an audit log.

### `item.deleted`

```lua
type DeletedPayload = {
	item_id: string,
	owner_id: string,
}
```

Runs in the background after a soft or hard delete, once and without retries. The item is already gone: `mimir.blobs.read` returns `nil` for its blobs and `mimir.blobs.write` raises an error. Use this hook to clean up `mimir.kv` keys or external copies.

### `plugin.action`

```lua
type PluginActionContext = {
	action: string,
	input: any?,
	collections: { CollectionSummary },
}
```

Runs when a client calls `POST /v1/plugins/{id}/actions/{action}`. Use it for work the user starts, such as a report over the whole vault. The client waits for the result. Another plugin can run the same action with [`mimir.plugins.action`](#mimirplugins).

This example needs `"hooks": ["plugin.action"]` and `"permissions": ["items.read"]` in the manifest of a plugin with the id `librarian`:

```lua
return {
	["plugin.action"] = function(ctx)
		if ctx.action ~= "count" then
			error(`unknown action {ctx.action}`)
		end
		local count = 0
		local cursor = nil
		repeat
			local page = mimir.items.search({ q = ctx.input and ctx.input.q, limit = 100, cursor = cursor })
			count += #page.items
			cursor = page.next_cursor
		until cursor == nil
		return { count = count }
	end,
}
```

```bash
curl -s http://127.0.0.1:7420/v1/plugins/librarian/actions/count \
  -H 'content-type: application/json' \
  -d '{"input": {"q": "tag:rust"}}'
```

```json
{ "plugin_id": "librarian", "action": "count", "result": { "count": 12 } }
```

- `action` is the decoded path segment. The host does not know which actions a plugin supports, so raise an error for unknown names.
- `input` is the `input` field of the request body. It is `nil` when the body is empty, or when the field is missing or `null`. Validate it, because it comes from the client.
- `collections` lists all collections of the calling user. It is empty when another plugin makes the call.
- The returned value becomes `result`, and `nil` becomes `null`. An empty table becomes `{}`, so return `mimir.json.decode("[]")` where the client needs an empty array.
- A blank action or an invalid body gives HTTP 400. A plugin that is unknown, disabled, or does not declare the hook gives HTTP 404. An error, timeout, or missing permission gives HTTP 500 with code `plugin_error` and the error text. Nothing is retried.
- There is no current item, so `mimir.blobs.write` raises an error.

## 4. Permissions & Sandbox Model

### Permissions

| Permission | Effect |
|---|---|
| `auth.provide` | Required to declare `auth.resolve` |
| `items.enrich` | Required to declare `item.extract` or `item.classify` |
| `env.read` | `mimir.env.get` for **any** server environment variable |
| `kv` | `mimir.kv.*` |
| `network` | `mimir.http.*` to public addresses |
| `network.local` | `mimir.http.*` to public, loopback, and private addresses |
| `blobs.read` | `mimir.blobs.read` |
| `blobs.write` | `mimir.blobs.write` |
| `items.read` | `mimir.items.*`. Pipeline hooks receive `ctx` without it |
| `items.write` | `mimir.items.create`, `mimir.items.update`, and `mimir.items.reprocess` |
| `plugins.call` | `mimir.plugins.action`, for **any** enabled plugin |
| `ui.commands`, `ui.preview` | Required to run the [client hook](#7-client-plugins-mimir-desktop) of the same name. No effect in `mimir-server` |

`mimir.plugin_id`, `mimir.config`, `mimir.log`, `mimir.crypto`, `mimir.json`, `mimir.base64`, `mimir.html`, and `mimir.image` need no permission.

Permissions are checked when a function is called. Without `pcall`, a missing permission fails the hook with `permission denied for plugin <id>: missing <permission>`. Request only what you call. As a convention, also declare `items.read` when you read `ctx`, and `items.enrich` when `item.post` returns output.

### Limits

| Limit | Value |
|---|---|
| VM memory per invocation | 32 MiB, including HTTP bodies, blob bytes, and their JSON or base64 copies held as strings |
| Startup load, `auth.resolve`, `item.ingest.before`, `ui.commands`, `ui.preview` | 200 ms wall clock, including all host calls |
| `item.extract`, `item.classify`, `item.post`, `item.updated`, `item.deleted` | 30 s wall clock, including all host calls |
| `plugin.action` | 90 s wall clock, including all host calls. When another plugin makes the call, at most the time that caller has left |
| `mimir.plugins.action` | 4 plugins in one chain of calls, and no plugin twice |

These are not configurable in `mimir.toml`. Running past a limit fails the hook, and `pcall` cannot be used to keep running after a timeout.

### Luau environment

- The entry script is loaded as text (`ChunkMode::Text`). Precompiled bytecode is rejected.
- `require`, `io`, `os.execute`, `dofile`, `loadfile`, and `package` do not exist. A plugin is a single script.
- `os` has only `clock`, `date`, `difftime`, and `time`.
- The standard Lua `debug` library is not available. Luau's introspection-only `debug.info` and `debug.traceback` remain; do not depend on them.
- Standard libraries and the top level of `mimir` are read-only.

### Network access

| | `network` | `network.local` |
|---|---|---|
| Public addresses | Allowed | Allowed |
| Loopback, LAN, and other private or reserved addresses | **Blocked** | **Allowed** |
| `allowed_hosts` | Enforced on every hop | Enforced on every hop |
| Redirects | Up to 5, or none with `follow_redirects = false` | Same |
| Schemes | `http`, `https` | `http`, `https` |
| Proxy environment variables | Ignored | Ignored |

`mimir.http` needs either permission, and `network.local` covers everything `network` does. Without `network.local`, the host resolves the name, rejects the request if **any** address is loopback, private, link-local, or otherwise reserved, and then connects only to the addresses it checked. Listing a private host in `allowed_hosts` does not lift this block.

Redirects to another origin drop the `Authorization`, `Cookie`, and `Proxy-Authorization` headers. Custom headers such as `X-Api-Key` and the request body **are forwarded**, so set `follow_redirects = false` on every request that carries a secret or private content.

> **Security: treat `network.local` as a powerful permission.** It lets a plugin reach services that trust your machine or network, such as admin pages and cloud metadata endpoints. With `env.read`, a plugin with either network permission and an empty `allowed_hosts` can send any server environment variable to any host it can reach. Pin `allowed_hosts` when the hosts are known, for example `["api.typesafe.ai"]` or `["localhost"]`, and review these permissions first when installing someone else's plugin. The bundled `classifier-system1` leaves `allowed_hosts` empty because its `base_url` is user-configurable.

### Host-bound scope

The host fixes `owner_id` and the current item for each invocation. No API accepts an owner as an argument, and `mimir.blobs.write` always writes to the current item.

| Hook | `mimir.kv` | `mimir.items` | `mimir.blobs.read` | `mimir.blobs.write` |
|---|---|---|---|---|
| `auth.resolve` | Error | Error | Error | Error |
| `item.ingest.before` | Owner | Owner | Owner | Error |
| `item.extract`, `item.classify`, `item.post` | Owner | Owner | Owner | Current item |
| `item.updated` | Owner | Owner | Owner | Error |
| `item.deleted` | Owner | Owner | Owner | Error |
| `plugin.action` | Calling user | Calling user | Calling user | Error |

KV data is separate for each plugin and owner. Item and blob reads can reach everything the owner has, not only the current item, and never another owner's data.

## 5. Host API Reference (`mimir` global)

`mimir-server --emit-sdk` writes these signatures as Luau types. Failures raise errors rather than returning them, so use `pcall` for work that may fail:

```lua
local ok, result = pcall(mimir.http.get, "https://example.com/feed.json")
if not ok then
	mimir.log.warn(`feed unavailable: {tostring(result)}`)
	return nil
end
```

Caught errors may be userdata, so convert them with `tostring`.

### Identity and config

```lua
mimir.plugin_id: string
mimir.config: { [string]: any }
```

### `mimir.log`

```lua
mimir.log.debug(message: string) -> ()
mimir.log.info(message: string) -> ()
mimir.log.warn(message: string) -> ()
mimir.log.error(message: string) -> ()
```

Writes to the server log, tagged with the plugin id. The default level is `info`; start the server with `RUST_LOG=debug` to see debug messages. Never log secrets.

### `mimir.env`

```lua
mimir.env.get(name: string) -> string?
```

Requires `env.read`. Returns `nil` when the variable is unset.

### `mimir.crypto`

```lua
mimir.crypto.constant_time_eq(a: string, b: string) -> boolean
```

Both arguments must be valid UTF-8.

### `mimir.kv`

```lua
mimir.kv.get(key: string) -> any?
mimir.kv.set(key: string, value: any) -> ()
mimir.kv.delete(key: string) -> ()
```

Requires `kv` and an owner scope. Values are any JSON-compatible value and persist across restarts. `get` returns `nil` for a missing key. Use `delete` to remove a key instead of setting it to `nil`.

### `mimir.http`

```lua
mimir.http.get(url: string, options: HttpOptions?) -> HttpResponse
mimir.http.head(url: string, options: HttpOptions?) -> HttpResponse
mimir.http.request(options: HttpRequestOptions) -> HttpResponse

type HttpOptions = {
	headers: { [string]: string }?,
	timeout_ms: number?,
	max_bytes: number?,
	follow_redirects: boolean?,
}

type HttpRequestOptions = {
	url: string,
	method: string?,
	headers: { [string]: string }?,
	body: string?,
	timeout_ms: number?,
	max_bytes: number?,
	follow_redirects: boolean?,
}

type HttpResponse = {
	status: number,
	url: string,
	headers: { [string]: string },
	body: string,
}
```

Requires `network` or `network.local`. See [network access](#network-access).

- **Any HTTP status is a normal return, including 404 and 500.** Check `response.status`. Only transport, policy, and limit failures raise errors.
- `method` defaults to `GET` and may be `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`, or `OPTIONS`.
- `timeout_ms` is capped at 15000, or at 90000 in `plugin.action`. It defaults to the cap, and never exceeds the hook's remaining time.
- `max_bytes` defaults to and is capped at 10485760 (10 MiB). A larger body raises an error; it is not truncated.
- `response.url` is the final URL after redirects. Response header names are lowercase, and repeated headers are joined with `", "`.
- `Host`, `Connection`, `Content-Length`, `TE`, `Trailer`, `Transfer-Encoding`, and `Upgrade` are managed by the host, and setting one raises an error.
- With `follow_redirects = false`, a redirect response raises an error and nothing is sent to its target. The default is `true`.

```lua
local response = mimir.http.request({
	method = "POST",
	url = "https://api.example.com/v1/labels",
	headers = {
		["Content-Type"] = "application/json",
		["X-Api-Key"] = mimir.env.get("EXAMPLE_API_KEY"),
	},
	body = mimir.json.encode({ text = text }),
	follow_redirects = false,
})
if response.status ~= 200 then
	error(`labels failed with HTTP {response.status}`)
end
local labels = mimir.json.decode(response.body).labels
```

### `mimir.json`

```lua
mimir.json.encode(value: any) -> string
mimir.json.decode(text: string) -> any
```

- `encode` writes compact JSON with sorted object keys. Functions, recursive tables, and strings that are not valid UTF-8 raise an error. NaN and infinity become `null`.
- A table with list items becomes an array, and any named keys next to them are dropped. Any other table becomes an object, including `{}`.
- Arrays from `decode` stay arrays when encoded again, even when empty, so use `mimir.json.decode("[]")` where an API needs an empty array.
- `decode` raises an error that starts with `invalid json` for malformed text. Wrap it in `pcall` for text you do not control. JSON `null` arrives as the userdata sentinel described in the [execution model](#execution-model).

### `mimir.base64`

```lua
mimir.base64.encode(bytes: string) -> string
mimir.base64.decode(text: string) -> string
```

Uses the standard alphabet with padding. The decoded side can be any binary string. `decode` raises an error that starts with `invalid base64` for anything else, including whitespace and the URL-safe alphabet.

### `mimir.html`

```lua
mimir.html.extract(html: string, base_url: string?) -> HtmlExtract

type HtmlExtract = {
	title: string?,
	description: string?,
	canonical_url: string?,
	og_image: string?,
	site_name: string?,
	author: string?,
	text: string,
}
```

`text` is the readable content of the longest suitable `<article>`, then `<main>`, then the whole body, without scripts, navigation, headers, footers, and asides. It may be empty. With `base_url`, relative `canonical_url` and `og_image` values become absolute. Pass `response.url`, not the URL you requested. Documents that take longer than 5 seconds to parse raise an error.

### `mimir.image`

```lua
mimir.image.inspect(bytes: string) -> ImageInfo
mimir.image.thumbnail(bytes: string, options: ThumbnailOptions?) -> Thumbnail

type ImageInfo = {
	format: "png" | "jpeg" | "webp" | "gif",
	mime_type: string,
	width: number,
	height: number,
}

type ThumbnailOptions = {
	max_width: number?,
	max_height: number?,
	format: ("png" | "jpeg" | "webp")?,
}

type Thumbnail = {
	bytes: string,
	format: "png" | "jpeg" | "webp",
	mime_type: string,
	width: number,
	height: number,
}
```

Input may be PNG, JPEG, WebP, or GIF, up to 16384 pixels per side and 64 MiB of decode memory. Thumbnails keep the aspect ratio, apply EXIF orientation, and are never enlarged. `max_width` and `max_height` default to 512 and are clamped to 1–4096. `format` defaults to `"png"`; `"jpg"` is not accepted. JPEG output places transparent pixels on white.

### `mimir.blobs`

```lua
mimir.blobs.read(blob_id: string) -> BlobData?
mimir.blobs.write(options: BlobWriteOptions) -> BlobSummary

type BlobData = BlobSummary & {
	bytes: string,
}

type BlobWriteOptions = {
	role: ("preview" | "archive" | "attachment")?,
	mime_type: string,
	bytes: string,
	filename: string?,
	width: number?,
	height: number?,
}
```

- `read` requires `blobs.read`. It returns `nil` if the blob is missing or belongs to another owner. Check `byte_size` before reading, because the bytes count toward the 32 MiB limit.
- `write` requires `blobs.write` and attaches the blob to the current item. `role` defaults to `"preview"`, and `"original"` is rejected.
- Writing a `preview` also sets the item's `preview_blob_id`, so the last preview written is the one shown.

```lua
local thumbnail = mimir.image.thumbnail(bytes, { max_width = 320, format = "webp" })
local preview = mimir.blobs.write({
	role = "preview",
	mime_type = thumbnail.mime_type,
	bytes = thumbnail.bytes,
	width = thumbnail.width,
	height = thumbnail.height,
})
```

### `mimir.items`

```lua
mimir.items.search(options: ItemsSearchOptions?) -> ItemsPage
mimir.items.get(id: string) -> ItemDetail?
mimir.items.create(options: ItemCreateOptions) -> ItemSummary
mimir.items.update(id: string, patch: ItemUpdateOptions) -> ItemSummary
mimir.items.reprocess(id: string, plugin_id: string?) -> ItemSummary

type ItemCreateOptions = {
	source_url: string?,
	raw_text: string?,
	user_note: string?,
	user_tags: { string }?,
	visibility: ("private" | "unlisted" | "public")?,
}

type ItemUpdateOptions = {
	user_note: string?,
	user_title: string?,
	user_category: string?,
	user_tags: { string }?,
	removed_tags: { string }?,
}

type ItemsSearchOptions = {
	q: string?,
	limit: number?,
	cursor: string?,
}

type ItemsPage = {
	items: { ItemSummary },
	next_cursor: string?,
}

type ItemDetail = ItemSummary & {
	blobs: { BlobSummary },
	enrichments: { EnrichmentRecord },
}
```

Requires `items.read` and an owner scope. Deleted items are never returned.

- `q` uses the same [search grammar](architecture.md#structured-search-query-grammar) as `GET /v1/items`. Without it, `search` lists all items, newest first.
- `limit` defaults to 50 and is clamped to 1–100. Pass `next_cursor` back as `cursor` to read the next page. It is `nil` on the last page.
- `get` returns `nil` if the item is missing or belongs to another owner.
- Items count toward the 32 MiB limit, so keep only the fields you need when you read many pages.

`create`, `update`, and `reprocess` require `items.write` and an owner scope, and act only on the owner's items.

- `create` needs `source_url` or `raw_text`. A `source_url` that the owner already saved is merged into that item, as with `POST /v1/items`. `item.ingest.before` hooks do not run. The new item enters the pipeline like any capture.
- `update` changes only the fields you pass. An empty string or a JSON `null` (for example from `ctx.input`) clears `user_note`, `user_title`, or `user_category`. Resolved fields are recomputed right away.
- `reprocess` drops existing enrichments and queues the pipeline again, for every plugin or only `plugin_id`.
- Each call publishes the same events as the HTTP API and wakes the worker.

### `mimir.plugins`

```lua
mimir.plugins.action(plugin_id: string, action: string, input: any?) -> any?
```

Runs the `plugin.action` hook of another plugin and returns its result. Requires `plugins.call` and an owner scope, so it raises an error in `auth.resolve`.

```lua
local reply = mimir.plugins.action("llm-openai", "complete", { prompt = "Name three herbs" })
mimir.log.info(reply.text)
```

- The target must be installed, enabled, and declare `plugin.action`. It runs in its own VM with **its own** permissions, config, and `mimir.kv`, for the same owner. The caller needs no permission that the target uses, such as `network`.
- The target receives `{ action, input, collections }`. `collections` is always empty, and there is no current item.
- `input` and the result are copied as JSON values, so functions cannot be passed. A `nil` or `null` result arrives as `nil`.
- The time counts toward the caller's limit. The target gets the time the caller has left, at most 90 s, and its HTTP requests may use all of it. From `item.ingest.before` that is less than 200 ms.
- A call to a plugin that is already in the chain, including the caller itself, raises `plugin call cycle: a -> b -> a`. A chain holds at most 4 plugins, counting the first one.
- An error in the target is raised in the caller with the target's id and message, and `pcall` can catch it. Running out of the caller's own time cannot be caught.

> **Security:** `plugins.call` reaches every enabled plugin, so a plugin that has it can use what those plugins expose, such as an LLM account. If your actions do something sensitive, validate `input` as you would for a client.

### LLM provider plugins

An LLM provider is a server plugin that handles the `complete` action. Its `id` starts with `llm-`, which is how the desktop app finds it. Feature plugins call it with `mimir.plugins.action` and do not need to know the service, its protocol, or its sign-in.

| Input | Type | Meaning |
|---|---|---|
| `prompt` | `string` | Required and not blank |
| `system` | `string?` | Instructions for the model |
| `model` | `string?` | Replaces the model in the provider's config |
| `temperature` | `number?` | A provider may ignore it |
| `json` | `boolean?` | `true` asks for a single JSON object |

The result is `{ text: string, model: string }`: the answer and the model that wrote it. A provider raises an error when the request fails or the answer is empty, without its key or token in the message. Models do not always follow `json`, so check `text` before you use it.

The bundled [`llm-openai`](../plugins/llm-openai/init.luau) sends `POST <base_url>/chat/completions` to any OpenAI-compatible server. It takes `base_url`, `model`, `api_key`, `api_key_env`, and `timeout_ms`, with the same defaults as `taxonomy-gardener`:

```bash
mimir plugins set llm-openai base_url=http://localhost:11434/v1 model=qwen3:8b
mimir plugins enable llm-openai
mimir plugins run llm-openai complete --input '{"prompt":"Say hi"}'
mimir garden configure --llm-plugin llm-openai
```

To support another service, write a plugin such as `llm-acme` that handles `complete`, and enable it.

### Calling AI models

There is no AI function in the host. A plugin that calls a model builds the provider's request itself with `mimir.json`, `mimir.base64`, and `mimir.http`, so a new provider or wire format never needs a change to Mimir.

[`classifier-system1`](../plugins/classifier-system1/init.luau) is the reference. It asks a System 1 decision model every question about an item in one request. Such models return choices and probabilities and do not write text.

| `protocol` | Request | API key header | Images |
|---|---|---|---|
| `systemone` (default) | `POST <base_url>/systemone` | `Authorization: Bearer <key>` | `assets`, with `TypeSafe-Danger-Zone-Images: true` |
| `gemini` | `POST <base_url>/decisions` | `x-goog-api-key: <key>` | `image` blocks in `input` |
| `openai` | `POST <base_url>/decisions` | `Authorization: Bearer <key>` | `input_image` blocks in `input` |

- `base_url` includes the version prefix, such as `https://api.typesafe.ai/v1`, `https://generativelanguage.googleapis.com/v1beta`, or `http://localhost:11434/v1`. A `base_url` that already ends with the request path is used as is.
- `api_key` is used when it is set. Otherwise the key is read from the environment variable named by `api_key_env`, and an unset or blank variable is an error. With neither, no key is sent.
- `timeout_ms` is capped at 15000, like every `mimir.http` request in an item hook.
- If the server answers an image with HTTP 400, 415, or 422, the plugin asks again with text only.
- Each default tag has its own true and false descriptions, which separate the subject of an item from the app or website it was captured in. Tags you add get a general description.
- `tag_descriptions` replaces or adds tag descriptions without editing the plugin. Keys are tags in lowercase. A missing or blank field keeps the default text. An entry only describes a tag, so also list new tags in `tags`.

  ```toml
  [plugins.config.classifier-system1.tag_descriptions.gardening]
  true_description = "The subject matter is growing plants or caring for a garden"
  false_description = "The item merely shows plants or mentions a garden in passing"
  ```

- A tag is kept when its probability reaches its threshold. Set `tags` and `tag_threshold` with `mimir ai configure` or in the launcher's settings. `categories` is empty by default, so no category is asked for; list categories in `mimir.toml` only if your own plugins still need one.
- `kind_descriptions` replaces the description of a kind in the `taxonomy` question, for example `{ bookmark = "A product homepage or tool saved to open later" }`. Keys are matched in lowercase and a blank value keeps the built-in text.
- `send_url_preview_image` (default `true`) also sends the cover image of a saved web page, such as its `og:image` preview, with the text. Set it to `false` to classify pages from text only. Images and screenshots are always sent.

Every tag has a threshold, chosen in this order:

1. `tag_thresholds`, a table of manual pins such as `{ web = 0.9 }`. A pin always wins.
2. The threshold learned from your corrections, when `learn_from_feedback` is `true` (the default).
3. `tag_threshold`, 0.8 by default.

The classifier learns through the `item.updated` hook, and only from tag edits on items it scored: editing a title or a note changes nothing.

| Correction | Recorded as | Effect on the learned threshold |
|---|---|---|
| You remove a tag the classifier applied or scored | `fp` | Raised to just above that item's score, plus `learning_rate` |
| You add a tag the classifier scored below its threshold | `fn` | Lowered to just below that item's score, minus `learning_rate` |
| You add a tag the classifier had already applied | `tp` | Moved down by half of `learning_rate`, never below that item's score |

`learning_rate` (0.06 by default, clamped to 0.005–0.25) sets the step. Learned thresholds stay between `min_learned_threshold` (0.45) and `max_learned_threshold` (0.95). The state lives in the plugin's `mimir.kv` under `feedback_v1`, separately for each owner, and two actions inspect and reset it:

```sh
curl -X POST "$MIMIR/v1/plugins/classifier-system1/actions/feedback_status"
curl -X POST "$MIMIR/v1/plugins/classifier-system1/actions/reset_feedback" -d '{"input":{"tag":"web"}}'
curl -X POST "$MIMIR/v1/plugins/classifier-system1/actions/reset_feedback"
```

`feedback_status` returns `learn_from_feedback`, `default_threshold`, `manual_thresholds`, `learned_thresholds`, the `tp`, `fp`, and `fn` counts per tag in `stats`, and the last 40 corrections in `recent`. `reset_feedback` forgets one tag when the input names it, or everything otherwise.

To add a protocol, copy the plugin directory to `~/.config/mimir/plugins`, keep its `id`, and add an entry to the `PROTOCOLS` table in `init.luau`. Then select it with `mimir ai configure --protocol <name>` or the **Protocol** field in the launcher's settings.

[`taxonomy-gardener`](../plugins/taxonomy-gardener/init.luau) is the example of a slower model that writes text. It runs only on demand, as a `plugin.action` hook, and never changes anything itself:

- `POST /v1/plugins/taxonomy-gardener/actions/propose` sends the latest `max_items` items (1 to 100, 40 by default) to `POST <base_url>/chat/completions` in JSON mode. Any OpenAI-compatible server works.
- When `llm_plugin` names an [LLM provider plugin](#llm-provider-plugins), the prompt goes to its `complete` action instead, and `base_url`, `model`, `api_key`, `api_key_env`, and `timeout_ms` are not used. Set it with `mimir garden configure --llm-plugin <id>` or `LLM source` in the desktop settings, and enable that plugin too. `--llm-plugin ""` goes back to the direct endpoint. It is empty by default.
- The optional input is `{ tags, tag_descriptions }`, the current settings of `classifier-system1`. A plugin cannot read another plugin's config, so the caller passes them.
- Each item in the prompt carries its `user_tags` and `removed_tags`. For up to 25 corrected items per run, the plugin reads the item with `mimir.items.get` and adds the classifier's `auto_tags`, the `missed_tags` you added by hand, the `rejected_auto_tags` you removed, and their `correction_scores`. A top-level `corrections` object counts `false_positives`, `false_negatives`, and `confirmed` per tag, and the instructions ask the model to tighten or broaden the descriptions of those tags first and to propose tags you keep adding by hand.
- The result holds `analyzed_count`, `untagged_count`, `model`, and three lists: `new_tags`, `improved_tags`, and `new_collections`. The plugin drops suggestions that repeat an existing name, and item IDs that were not in the batch. An empty vault returns empty lists without a request.
- `mimir garden run` and the launcher (Ctrl+Shift+G) show the result and apply what you accept. Accepted tags go into `tags` and `tag_descriptions` of `classifier-system1` through `PATCH /v1/plugins/classifier-system1`, so the next classification uses them without a restart, on local and remote servers alike.
- `api_key` and `api_key_env` work as in `classifier-system1`. `timeout_ms` is 60000 by default.

When you write your own:

- Set `follow_redirects = false`, so the key and the content only go to the configured server.
- Remove the key from any text you pass to `error` or `mimir.log`, because servers can echo it. Plugin errors are stored on the item.
- Captured content is untrusted. Keep it apart from your instructions, and check that a returned choice is one you offered.
- Resize images with `mimir.image.thumbnail` first. The base64 text and the encoded body are further copies that count toward the 32 MiB limit.

## 6. Minimal End-to-End Example

`reading-time` estimates how long an item takes to read and tags long ones.

`plugins/reading-time/mimir-plugin.json`:

```json
{
  "id": "reading-time",
  "name": "Reading Time",
  "version": "0.1.0",
  "target": "server",
  "entry": "init.luau",
  "priority": 90,
  "hooks": ["item.post"],
  "permissions": ["items.read", "items.enrich"],
  "config_schema": {
    "words_per_minute": { "type": "number", "default": 220 },
    "long_read_minutes": { "type": "number", "default": 10 }
  }
}
```

`plugins/reading-time/init.luau`:

```lua
local function find_text(ctx)
	for _, enrichment in ctx.enrichments do
		if enrichment.error == nil and enrichment.extracted_text ~= nil then
			return enrichment.extracted_text
		end
	end
	return ctx.item.raw_text
end

local function count_words(text)
	local _, count = string.gsub(text, "%S+", "")
	return count
end

return {
	["item.post"] = function(ctx)
		local text = find_text(ctx)
		if text == nil then
			return nil
		end

		local words = count_words(text)
		local minutes = math.ceil(words / mimir.config.words_per_minute)
		local tags = {}
		if minutes >= mimir.config.long_read_minutes then
			table.insert(tags, "long-read")
		end

		return {
			auto_tags = tags,
			data = { words = words, minutes = minutes },
		}
	end,
}
```

`mimir.toml`:

```toml
[plugins]
enabled = ["auth-none", "extractor-web", "reading-time"]

[plugins.config.reading-time]
words_per_minute = 2
long_read_minutes = 3
```

The low thresholds make a short note count as a long read. Start the server, save a note, and read it back using the `id` from the first response:

```bash
mimir-server --config mimir.toml
```

```bash
curl -s http://127.0.0.1:7420/v1/items \
  -H 'content-type: application/json' \
  -d '{"raw_text": "one two three four five six"}'

curl -s http://127.0.0.1:7420/v1/items/ITEM_ID
```

Once `status` is `ready`, `resolved_tags` contains `long-read`, and `enrichments` has a `reading-time` record with `"data": {"minutes": 3, "words": 6}`.

### Checklist for coding agents

1. Run `mimir-server --emit-sdk <plugin-dir>/mimir.luau` and use only the functions it lists.
2. Use the `mimir` global. Never call `require`.
3. Keep the plugin in one script, with only constants and functions at the top level.
4. Make the manifest `hooks` match the keys of the returned table exactly.
5. Declare every permission you use, and set `allowed_hosts` whenever you use `network` or `network.local` with known hosts.
6. Remember that a lower `priority` number wins, and choose it relative to 50 (`classifier-system1`) and 80 (`extractor-web`).
7. Read extracted text from `ctx.enrichments`, and skip records with an `error`.
8. Return `nil` for items that do not apply. Return the full draft from `item.ingest.before`.
9. Check `response.status`, and wrap optional host calls in `pcall`.
10. Make external side effects idempotent, because stages can be retried.
11. Keep returned text valid UTF-8, and store binary data with `mimir.blobs.write`.
12. Run `mimir-server --check-plugin <plugin-dir>` and fix every error it reports.
13. Add the plugin to `[plugins].enabled` alongside the auth plugin (or enable it with `PATCH /v1/plugins/{id}`), restart the server unless `plugins.hot_reload` is on, and confirm it in `GET /v1/plugins`.

## 7. Client Plugins (Mimir Desktop)

Client plugins set `"target": "client"` in the manifest. They add commands to the launcher and draw custom previews from declarative blocks.

```json
{
  "id": "recipes",
  "name": "Recipes",
  "version": "0.1.0",
  "target": "client",
  "hooks": ["ui.commands", "ui.preview"],
  "permissions": ["ui.commands", "ui.preview"],
  "config_schema": {
    "servings": { "type": "number", "default": 2 }
  }
}
```

Each hook needs the permission of the same name.

### Install and configure

Mimir Desktop looks in `~/.config/mimir/plugins`. To change that, edit `~/.config/mimir/desktop.toml` and restart the app:

```toml
[plugins]
dirs = ["~/.config/mimir/plugins"]
enabled = ["recipes"]

[plugins.config.recipes]
servings = 4
```

- When `enabled` is **omitted**, every `client` and `both` plugin found is enabled. When present, it is the complete list.
- Keys under `[plugins.config.<id>]` must exist in that plugin's `config_schema`.
- A plugin that fails to load is logged and named in a notice. The app and the other plugins still start.

### `ui.commands`

Runs each time the text after `>` in the search box changes, and again when the selected item changes. It receives that text as `ctx.query` and the selected item, if any, as `ctx.selected_item`. Return a list of commands, or `nil` for none.

```lua
return {
	["ui.commands"] = function(ctx)
		local commands = {
			{
				id = "find",
				title = "Find Recipes",
				subtitle = "Search the vault",
				action = { type = "set_query", query = "tag:recipe" },
			},
		}
		if ctx.query ~= "" then
			table.insert(commands, {
				id = "save",
				title = "Save Recipe: " .. ctx.query,
				action = { type = "capture", text = ctx.query, tags = { "recipe" } },
			})
		end
		return commands
	end,
}
```

| Action | Fields | Effect |
|---|---|---|
| `copy` | `text` | Copies the text |
| `open_url` | `url` | Opens an `http` or `https` URL in the browser |
| `set_query` | `query` | Replaces the search text |
| `capture` | `text?`, `note?`, `tags?` | Opens the capture form with these values. Nothing is saved until the user confirms |
| `notify` | `message` | Shows a short notice |

- The launcher shows only commands whose `title` or `subtitle` contains the typed text. Include `ctx.query` in the title of a command that uses it as input, as above.
- Every command needs a non-empty `title` and an `id` that is unique within the plugin. One invalid command discards the plugin's whole list.

### `ui.preview`

Runs when an item is selected and receives its `ItemDetail`. Return `nil` or an empty `blocks` list to pass. The first plugin by priority that returns blocks wins, and the built-in preview is used when none does.

```lua
return {
	["ui.preview"] = function(item)
		local servings = tostring(mimir.config.servings)
		if not table.find(item.resolved_tags, "recipe") then
			return nil
		end
		return {
			title = "Recipe",
			blocks = {
				{ type = "badge", label = "vegetarian", tone = "success" },
				{ type = "key_value", pairs = { { key = "Servings", value = servings } } },
				{ type = "divider" },
				{ type = "text", text = item.raw_text or "" },
			},
		}
	end,
}
```

| Block | Fields |
|---|---|
| `heading` | `text` |
| `text` | `text` |
| `code` | `text`, `language?` |
| `key_value` | `pairs`: a list of `{ key, value }` |
| `badge` | `label`, `tone?`: `neutral`, `accent`, `success`, `warning`, or `danger` |
| `divider` | None |

- Text fields must be strings, so convert numbers with `tostring`.
- A preview shows at most 100 blocks, 100 pairs per `key_value` block, and 20,000 characters per text field.

### Differences from server plugins

- Both hooks have a 200 ms limit, including any `mimir.http` call. An error is logged, and the plugin contributes nothing to that view.
- `mimir.kv`, `mimir.blobs`, and `mimir.items` raise an error, even with the permission. `mimir.plugins` cannot reach the plugins of the server.
- `mimir.env` reads the environment of the desktop app, not the server.
