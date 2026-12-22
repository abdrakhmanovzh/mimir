---
name: mimir-plugins
description: Write, debug, test, and validate custom Luau plugins for Mimir, the self-hosted capture vault. Use when creating or editing a `mimir-plugin.json` manifest or its `init.luau`; when adding server hooks that authenticate requests, rewrite captures, extract, classify, tag, or react to items, or run on-demand actions; when adding desktop commands or previews; when calling `mimir.http`, `mimir.kv`, `mimir.items`, or other host functions; or when using `mimir-server --emit-sdk` or `mimir-server --check-plugin`.
---

# Mimir plugins

A plugin is a directory with a JSON manifest and one Luau script. The script returns a table of hook functions and reaches the host only through the global `mimir`.

Read [references/plugin-sdk.md](references/plugin-sdk.md) before you write the manifest or call a host function. It has the manifest schema, permissions, hook contracts, limits, host API, and secret rules.

## 1. Pick the hooks

| Goal | Hook | Extra permission |
|---|---|---|
| Decide who a request belongs to | `auth.resolve` | `auth.provide` (required) |
| Change or reject a capture before it is saved | `item.ingest.before` | |
| Fetch or read content | `item.extract` | `items.enrich` (required) |
| Set the kind, category, or tags | `item.classify` | `items.enrich` (required) |
| Follow up on extracted and classified items | `item.post` | `items.enrich` (by convention) |
| React to a user edit | `item.updated` | |
| Clean up after a delete | `item.deleted` | |
| Run a job on demand | `plugin.action` | |
| Add commands to the desktop palette | `ui.commands` | `ui.commands` (required) |
| Draw a custom desktop preview | `ui.preview` | `ui.preview` (required) |

`ui.*` hooks run in Mimir Desktop (`"target": "client"`). All others run in `mimir-server` (`"target": "server"`). Unknown hook names are rejected.

## 2. Scaffold

Work outside the live plugin directories until the plugin passes its check, because an invalid manifest there stops the server from starting.

```sh
mkdir -p reading-time
mimir-server --emit-sdk reading-time/mimir.luau
```

`mimir.luau` is a type reference for you and the editor. The runtime never loads it. Use only the functions it lists.

`reading-time/mimir-plugin.json`:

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
    "long_read_words": { "type": "number", "default": 2000 }
  }
}
```

`reading-time/init.luau`:

```lua
local function find_text(ctx)
	for _, enrichment in ctx.enrichments do
		if enrichment.error == nil and enrichment.extracted_text ~= nil then
			return enrichment.extracted_text
		end
	end
	return ctx.item.raw_text
end

return {
	["item.post"] = function(ctx)
		local text = find_text(ctx)
		if text == nil then
			return nil
		end
		local _, words = string.gsub(text, "%S+", "")
		return {
			auto_tags = if words >= mimir.config.long_read_words then { "long-read" } else {},
			data = { words = words },
		}
	end,
}
```

## 3. Implement

- `mimir` is a global. `require` does not exist, and a plugin is a single script.
- Keep the top level to constants and functions. It runs on every call in a fresh VM, so state survives only in `mimir.kv`.
- List each hook in the manifest and return it from the script. A hook missing from either side never runs.
- Declare every permission you use, and nothing more. Set `allowed_hosts` when the hosts are known.
- Return `nil` for items that do not apply. Raise an error only when a retry could help or the user should see it.
- Read extracted text from `ctx.enrichments`, not `ctx.item`, and skip records with an `error`.
- `item.extract`, `item.classify`, and `item.post` are retried on failure, so make side effects idempotent.
- A lower `priority` number wins. `classifier-system1` is 50 and `extractor-web` is 80.
- HTTP errors such as 404 are normal returns. Check `response.status`, and wrap optional calls in `pcall`.
- Treat captured content as untrusted, especially in model prompts.

## 4. Validate

```sh
mimir-server --check-plugin reading-time
```

This checks the manifest, compiles the script, runs its top level, and confirms that each declared hook is returned. It does not call the hooks, so also try the plugin on a real item. Fix every error before installing.

## 5. Install and enable

Copy the directory into one of the server's `[plugins].dirs`, which default to `./plugins` and `~/.config/mimir/plugins`. The server finds new plugins when it starts, or within about a second when `plugins.hot_reload = true` is set in `mimir.toml`. Otherwise restart it.

```sh
mimir plugins list --json
mimir plugins set reading-time long_read_words=1500
mimir plugins enable reading-time
```

Set required config before you enable the plugin. `set`, `enable`, and `disable` apply live. Edits to the plugin's files need hot reload or a restart.

Client plugins go into `~/.config/mimir/plugins` on the desktop computer and load when Mimir Desktop starts. They do not appear in `mimir plugins list`.

## 6. Try it and debug

```sh
mimir item add --text "one two three" --json
mimir item reprocess <item-id> --plugin reading-time --json
mimir item show <item-id> --json
mimir plugins run <plugin-id> <action> --input '{"key":"value"}'
```

- Look in `enrichments` for a record with your `plugin_id`. Its `error` holds the failure.
- No record means the hook returned `nil`, the plugin is off, or the hook is missing from the manifest or the script.
- `permission denied for plugin <id>: missing <permission>` names the permission to add.
- `mimir.log.info` writes to the server log. `debug` messages need `RUST_LOG=debug`.
- When a hot reload fails, the server logs a warning and keeps the previous plugins.

## Secrets

Never hardcode, log, or return a secret, and remove it from error text. Prefer a config key that holds the *name* of an environment variable, such as `api_key_env`, read with `mimir.env.get`. For a stored secret, mark the field `"secret": true`. Set `follow_redirects = false` on requests that carry one.
