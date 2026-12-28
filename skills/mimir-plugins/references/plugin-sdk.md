# Mimir plugin SDK reference

Contents: [manifest](#manifest) · [config schema and secrets](#config-schema-and-secrets) · [permissions](#permissions) · [hooks](#hooks) · [hook data](#hook-data) · [host API](#host-api) · [sandbox and limits](#sandbox-and-limits) · [network](#network) · [client plugins](#client-plugins)

`mimir-server --emit-sdk <path>` writes the exact Luau types for the installed version. When this page and that file disagree, trust the file.

## Manifest

`mimir-plugin.json`:

| Field | Default | Rules |
|---|---|---|
| `id` | required | 2 to 40 lowercase ASCII letters, digits, or dashes, not starting with a dash. This is the identity, not the directory name |
| `name`, `version` | required | Not blank |
| `target` | required | `server`, `client`, or `both` |
| `entry` | `init.luau` | Relative path inside the directory, without `./` or `..` |
| `priority` | `100` | Lower wins. Ties are broken by `id` |
| `hooks` | `[]` | Unknown names are rejected |
| `permissions` | `[]` | Unknown names are rejected |
| `allowed_hosts` | `[]` | Hosts `mimir.http` may reach. Empty means any |
| `config_schema` | `{}` | Config keys mapped to field specs |

- Unknown top-level fields are ignored without a warning, so check the spelling.
- When two plugins share an `id`, the last one found wins. A plugin on disk replaces a bundled one completely.
- Bundled priorities: `auth-none` and `auth-token` 10, `classifier-system1` 50, `taxonomy-gardener` and `llm-openai` 60, `extractor-web` 80.
- `allowed_hosts` takes bare hosts. `example.com` also covers its subdomains, `*.example.com` covers only subdomains, and an IP address matches exactly. Entries with a scheme, port, or path never match.

## Config schema and secrets

```json
{
  "endpoint": { "type": "string", "required": true },
  "limit": { "type": "number", "default": 10 },
  "dry_run": { "type": "boolean", "default": false },
  "labels": { "type": "string_array", "default": ["inbox"] },
  "aliases": { "type": "object", "default": {} },
  "api_key_env": { "type": "string", "default": "" },
  "api_key": { "type": "string", "default": "", "secret": true }
}
```

- `type` is `string`, `number`, `boolean`, `string_array`, or `object`. A `default` must match it.
- Read values from `mimir.config.<key>`. An optional key without a value or default is `nil`.
- An enabled plugin fails to load on an unknown key, a wrong type, or a missing `required` key without a default.
- Values come from `[plugins.config.<id>]` in `mimir.toml`, `mimir plugins set`, or the desktop settings.

A key is secret when its spec has `"secret": true`, or when its lowercase name contains `secret`, `password`, `token`, or `api_key` and does not end in `_env`. The API never returns the value of a secret key. It only lists keys that have a value in `configured_secrets`. This also applies to harmless names such as `max_tokens`, so pick another name for a setting that should stay visible.

Prefer an `_env` key that names an environment variable of the server. It needs `env.read`:

```lua
local function api_key()
	local name = mimir.config.api_key_env
	if name == nil or name == "" then
		return nil
	end
	return mimir.env.get(name) or error(`environment variable {name} is not set`, 0)
end
```

## Permissions

| Permission | Allows |
|---|---|
| `auth.provide` | Declaring `auth.resolve` |
| `items.enrich` | Declaring `item.extract` or `item.classify` |
| `items.read` | `mimir.items.search` and `mimir.items.get` |
| `items.write` | `mimir.items.create`, `update`, and `reprocess` |
| `blobs.read`, `blobs.write` | `mimir.blobs.read`, `mimir.blobs.write` |
| `kv` | `mimir.kv` |
| `plugins.call` | `mimir.plugins.action` for any enabled plugin |
| `env.read` | `mimir.env.get` for any variable |
| `network` | `mimir.http` to public addresses |
| `network.local` | `mimir.http` to public, loopback, and private addresses |
| `ui.commands`, `ui.preview` | The client hook of the same name |

`mimir.config`, `log`, `crypto`, `json`, `base64`, `html`, and `image` need none. By convention, also declare `items.read` when you read `ctx`, and `items.enrich` when `item.post` returns output. `env.read` with a network permission can leak any server variable, so pin `allowed_hosts`.

## Hooks

| Hook | Receives | Returns | Limit | On error |
|---|---|---|---|---|
| `auth.resolve` | `AuthRequest` | `Actor` or `nil` (401) | 200 ms | HTTP 500 |
| `item.ingest.before` | `IngestDraft` | `IngestDraft` or `nil` | 200 ms | Capture rejected |
| `item.extract` | `HookContext` | `EnrichmentOutput` or `nil` | 30 s | Recorded, retried |
| `item.classify` | `HookContext` | `EnrichmentOutput` or `nil` | 30 s | Recorded, retried |
| `item.post` | `HookContext` | `EnrichmentOutput` or `nil` | 30 s | Recorded, retried |
| `item.updated` | `ItemUpdatedContext` | Ignored | 30 s | Logged |
| `item.deleted` | `DeletedPayload` | Ignored | 30 s | Logged |
| `plugin.action` | `PluginActionContext` | Any JSON value or `nil` | 90 s | HTTP 500 |
| `ui.commands` | `ClientCommandsContext` | List of commands or `nil` | 200 ms | Logged |
| `ui.preview` | `ItemDetail` | `ClientPreviewOutput` or `nil` | 200 ms | Logged |

- **`auth.resolve`**: only the plugin named by `[auth].plugin` is called. Header names are lowercase. Compare secrets with `mimir.crypto.constant_time_eq`. `mimir.kv`, `blobs`, `items`, and `plugins` are not available.
- **`item.ingest.before`**: return the whole draft; an omitted optional field is cleared. `owner_id` cannot change. `error("reason")` rejects the capture. `nil` keeps the draft.
- **Stages** run in the order extract, classify, post. Plugins in one stage cannot see each other's output from that stage; later stages can. A failed stage is tried 3 times by default. A plugin that returned `nil` runs again on a retry.
- **`item.updated`** runs after a person, a client, or `mimir.items.update` changes an item, not after pipeline work. `previous` has the editable fields before the change.
- **`item.deleted`** runs after a soft or permanent delete. Use it to clean up `mimir.kv`.
- **`plugin.action`** runs on `mimir plugins run <plugin-id> <action>`, the MCP tool `run_plugin_action`, or `POST /v1/plugins/{id}/actions/{action}`. Raise an error for unknown actions and validate `input`. Client plugins cannot declare it.

## Hook data

```lua
type AuthRequest = { method: string, path: string, headers: { [string]: string } }
type Actor = { id: string, role: "owner" | "member" }

type IngestDraft = {
	owner_id: string,
	source_url: string?,
	raw_text: string?,
	user_note: string?,
	user_tags: { string },
	visibility: "private" | "unlisted" | "public",
}

type HookContext = {
	item: ItemSummary,
	blobs: { BlobSummary },
	enrichments: { EnrichmentRecord },
	collections: { CollectionSummary },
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

type ItemUpdatedContext = {
	item: ItemSummary,
	previous: ItemUpdatedPrevious,
	enrichments: { EnrichmentRecord },
}

type DeletedPayload = { item_id: string, owner_id: string }
type PluginActionContext = { action: string, input: any?, collections: { CollectionSummary } }
```

- `ItemSummary`: `id`, `owner_id`, `source_url`, `raw_text`, `user_note`, `user_title`, `user_category`, `user_tags`, `removed_tags`, `visibility`, `status`, `resolved_kind`, `resolved_title`, `resolved_summary`, `resolved_category`, `resolved_tags`, `preview_blob_id`, `preview_width`, `preview_height`, `created_at`, `updated_at`.
- `EnrichmentRecord`: the output fields plus `item_id`, `plugin_id`, `stage`, `error`, and `updated_at`, without `collection_ids`.
- `BlobSummary`: `id`, `item_id`, `role` (`original`, `preview`, `archive`, `attachment`), `mime_type`, `byte_size`, `sha256`, `filename`, `width`, `height`, `created_at`.
- `CollectionSummary`: `id`, `owner_id`, `name`, `kind` (`manual`, `smart`), `query`, `visibility`, `created_at`, `updated_at`.
- `ItemUpdatedPrevious`: `user_title`, `user_note`, `user_category`, `user_tags`, `removed_tags`, `visibility`.
- `ItemDetail`: `ItemSummary` plus `blobs` and `enrichments`.

Rules for output:

- Each plugin has one record per item and stage. A new result replaces all of it.
- The first non-blank `detected_kind`, `title`, `summary`, and `category` by priority win. User values beat plugins. `auto_tags` from all plugins are combined, minus the user's `removed_tags`.
- `collection_ids` adds the item to manual collections and never removes it.
- Unknown fields are dropped without a warning. Put custom values in `data`.
- Text must be valid UTF-8. Store bytes with `mimir.blobs.write`.
- Timestamps are Unix milliseconds.

## Host API

```lua
mimir.plugin_id: string
mimir.config: { [string]: any }

mimir.log.debug | info | warn | error (message: string)
mimir.env.get(name: string) -> string?
mimir.crypto.constant_time_eq(a: string, b: string) -> boolean

mimir.kv.get(key: string) -> any?
mimir.kv.set(key: string, value: any)
mimir.kv.delete(key: string)

mimir.http.get(url: string, options: HttpOptions?) -> HttpResponse
mimir.http.head(url: string, options: HttpOptions?) -> HttpResponse
mimir.http.request(options: HttpRequestOptions) -> HttpResponse

mimir.json.encode(value: any) -> string
mimir.json.decode(text: string) -> any
mimir.base64.encode(bytes: string) -> string
mimir.base64.decode(text: string) -> string
mimir.html.extract(html: string, base_url: string?) -> HtmlExtract

mimir.image.inspect(bytes: string) -> ImageInfo
mimir.image.thumbnail(bytes: string, options: ThumbnailOptions?) -> Thumbnail
mimir.blobs.read(blob_id: string) -> BlobData?
mimir.blobs.write(options: BlobWriteOptions) -> BlobSummary

mimir.items.search(options: { q: string?, limit: number?, cursor: string? }?) -> ItemsPage
mimir.items.get(id: string) -> ItemDetail?
mimir.items.create(options: ItemCreateOptions) -> ItemSummary
mimir.items.update(id: string, patch: ItemUpdateOptions) -> ItemSummary
mimir.items.reprocess(id: string, plugin_id: string?) -> ItemSummary

mimir.plugins.action(plugin_id: string, action: string, input: any?) -> any?
```

- Failures raise errors. Use `pcall`, and convert a caught error with `tostring`.
- **kv**: separate for each plugin and owner, and persistent.
- **http**: `HttpOptions` has `headers`, `timeout_ms`, `max_bytes`, and `follow_redirects`; `HttpRequestOptions` adds `url`, `method`, and `body`. The response has `status`, `url` (after redirects), `headers` (lowercase names), and `body`. `timeout_ms` is at most 15000, or 90000 in `plugin.action`. `max_bytes` is at most 10 MiB, and a larger body raises an error.
- **json**: `{}` encodes as an object. Use `mimir.json.decode("[]")` for an empty array. A decoded `null` is a userdata sentinel, not `nil`, so test `type(value) == "string"`.
- **html**: returns `title`, `description`, `canonical_url`, `og_image`, `site_name`, `author`, and `text`. Pass `response.url` as `base_url`.
- **image**: reads PNG, JPEG, WebP, and GIF. `thumbnail` takes `max_width`, `max_height` (default 512), and `format` (`png` by default, `jpeg`, or `webp`), and returns `bytes`, `format`, `mime_type`, `width`, and `height`.
- **blobs**: `write` takes `mime_type`, `bytes`, and optional `role` (`preview` by default, `archive`, or `attachment`), `filename`, `width`, and `height`. It works only in `item.extract`, `item.classify`, and `item.post`. Check `byte_size` before `read`.
- **items**: `search` takes the search syntax of the vault. `limit` is 50 by default and at most 100. `create` needs `source_url` or `raw_text`. `update` takes `user_note`, `user_title`, `user_category`, `user_tags`, and `removed_tags`, and changes only the fields you pass.
- **plugins**: runs `plugin.action` of another enabled plugin for the same owner, with that plugin's own permissions and config, an empty `collections`, and the time the caller has left. Cycles and chains of more than 4 plugins raise an error. To ask a language model, call `complete` on an `llm-*` plugin such as `llm-openai` with `{ prompt, system?, model?, temperature?, json? }`; it returns `{ text, model }`.

`mimir.kv`, `http`, `html`, `image`, `blobs`, `items`, and `plugins` are asynchronous. Call them like normal functions inside a hook. They fail at the top level of the script and in coroutines you create.

## Sandbox and limits

- 32 MiB of memory per call, including HTTP bodies, blobs, and their copies.
- Loading the script has a 200 ms limit. Time limits include all host calls, and `pcall` cannot extend them.
- `require`, `io`, `package`, `dofile`, and `loadfile` do not exist. `os` has only `clock`, `date`, `difftime`, and `time`.
- Globals do not survive between calls.
- The host fixes the owner. A plugin never sees another owner's items, blobs, or `kv` data.

## Network

- Only `http` and `https`. Proxy variables are ignored.
- Without `network.local`, a request is blocked when any address of the host is loopback, private, or reserved, even if `allowed_hosts` lists it.
- Up to 5 redirects are followed, and `allowed_hosts` is checked on each. Redirects to another origin drop `Authorization`, `Cookie`, and `Proxy-Authorization`, but forward custom headers and the body.
- Set `follow_redirects = false` when a request carries a secret or private content. A redirect then raises an error.

## Client plugins

Set `"target": "client"` and declare `ui.commands` or `ui.preview` as both hook and permission. Mimir Desktop loads them from `~/.config/mimir/plugins` and enables all of them unless `[plugins].enabled` in `~/.config/mimir/desktop.toml` lists some. `mimir.kv`, `blobs`, and `items` are not available, and `mimir.plugins` cannot reach server plugins.

```lua
return {
	["ui.commands"] = function(ctx)
		return {
			{
				id = "save",
				title = "Save recipe: " .. ctx.query,
				action = { type = "capture", text = ctx.query, tags = { "recipe" } },
			},
		}
	end,
	["ui.preview"] = function(item)
		if not table.find(item.resolved_tags, "recipe") then
			return nil
		end
		return {
			title = "Recipe",
			blocks = { { type = "text", text = item.raw_text or "" } },
		}
	end,
}
```

- `ui.commands` receives `query`, the text after `>`, and `selected_item`. Each command needs a unique `id`, a `title`, and an `action`; `subtitle` is optional. The palette shows only commands whose title or subtitle contains the typed text.
- Actions: `copy` (`text`), `open_url` (`url`), `set_query` (`query`), `capture` (`text?`, `note?`, `tags?`), `notify` (`message`).
- Preview blocks: `heading` (`text`), `text` (`text`), `code` (`text`, `language?`), `key_value` (`pairs` of `key` and `value`), `badge` (`label`, `tone?`), `divider`. Text fields must be strings.
- Tones: `neutral`, `accent`, `success`, `warning`, `danger`.
