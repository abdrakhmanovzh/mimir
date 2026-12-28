# Mimir CLI, search, and MCP reference

Contents: [global options](#global-options) · [items](#items) · [collections](#collections) · [trash and facets](#trash-and-facets) · [plugins](#plugins) · [AI classifier](#ai-classifier) · [gardener](#gardener) · [profiles](#profiles) · [other commands](#other-commands) · [search filters](#search-filters) · [MCP tools](#mcp-tools) · [bundled plugins](#bundled-plugins)

## Global options

| Option | Works with |
|---|---|
| `--json` | `ai`, `garden`, `item`, `trash`, `plugins`, `facets`, `skill`, and `collection list`, `create`, `rename`. Not `item blob`, `skill print`, or `collection delete`, `add`, `remove` |
| `--profile <name>` | Every vault, `ai`, `garden`, `mcp`, and launcher command |
| `--config <path>` | Every command except `skill`: use this desktop config file |

Flags may come before or after the command and may be written `--flag value` or `--flag=value`. Use `--flag=value` when the value starts with `--`. Exit codes: `0` success, `1` failure, `2` invalid arguments. Errors go to standard error.

## Items

| Command | Flags |
|---|---|
| `item add [text or URL]` (`new`, `create`) | `--url`, `--text`, `--stdin`, `--file <path>` (repeatable), `--note`, `--tag <list>` (repeatable) |
| `item list [query]` (`ls`, `search`) | `--collection <name-or-id>`, `--limit <1..200>` (default 20) |
| `item show <item-id>` (`get`) | |
| `item edit <item-id>` | `--title` or `--clear-title`, `--note` or `--clear-note`, `--add-tag <list>`, `--remove-tag <list>` |
| `item blob <item-id> [blob-id]` | `--out <file-or-folder>` (default: the current folder) |
| `item reprocess <item-id>` | `--plugin <plugin-id>` |
| `item reprocess --query <query>` or `--all` | `--plugin`, `--collection`, `--limit <1..200>` (default 200) |
| `item delete <item-id>` (`rm`) | `--hard` deletes permanently |

- Tag lists are split on commas and spaces, lowercased, and stripped of a leading `#`.
- `--text` always saves text, even when it is a URL. `--stdin` and positional text turn a lone `http` or `https` URL into a link. `--text` and `--stdin` exclude each other.
- Files are limited to 50 MiB in total per item by default.
- `item list --json` prints an array of items without a cursor. To read past 200 items, narrow the query with `before:` and `after:`, or use the `next_cursor` of the MCP tool.
- `item blob` picks the original, then the preview, then the first blob, unless a blob ID is given.
- `--plugin` must name an enabled plugin.

## Collections

| Command | Effect |
|---|---|
| `collection list` (`ls`) | List manual and smart collections |
| `collection create <name>` | Create a manual collection |
| `collection create <name> --smart <query>` | Create a collection that follows a search |
| `collection rename <collection> <new-name>` | Rename |
| `collection delete <collection>` (`rm`) | Delete the collection and keep its items |
| `collection add <collection> <item-id>` | Add an item to a manual collection |
| `collection remove <collection> <item-id>` (`rm-item`) | Take an item out of a manual collection |

`<collection>` is an ID or a name in any case. When several collections share a name, use the ID. Quote names with spaces.

## Trash and facets

| Command | Effect |
|---|---|
| `trash list` (`ls`) | Deleted items, most recently deleted first |
| `trash restore <item-id>` | Put an item back |
| `trash purge <item-id>` | Permanently delete one item that is in the trash |
| `trash empty` | Permanently delete everything in the trash |
| `facets` | `total`, `trash`, and the counts of `kinds`, `categories`, and `tags` |

## Plugins

| Command | Effect |
|---|---|
| `plugins list` (`ls`, or bare `plugins`) | Plugins with `enabled`, `hooks`, `permissions`, `config_schema`, `config`, and `configured_secrets` |
| `plugins enable <plugin-id>`, `plugins disable <plugin-id>` | Turn a plugin on or off. The active auth plugin cannot be disabled |
| `plugins set <plugin-id> <key=value>... [--unset <key>]...` | Change settings. `--unset` restores the default |
| `plugins run <plugin-id> <action> [--input <json>]` | Run an action. Prints its result, or the whole response with `--json` |

Changes apply live and are saved on the server. `plugins set` reads each value by its type in `config_schema`:

| Type | Example |
|---|---|
| `string` | `model=gemini-2.5-flash` |
| `number` | `tag_threshold=0.85` |
| `boolean` | `learn_from_feedback=false` |
| `string_array` | `tags=rust,ai,linux` (replaces the whole list) |
| `object` | `tag_thresholds='{"web":0.9}'` (replaces the whole object) |

## AI classifier

`ai status`, `ai enable`, `ai disable`, and `ai configure` manage the `classifier-system1` plugin. Settings for `ai configure`:

`--enable`, `--disable`, `--protocol <systemone|gemini|openai|custom>`, `--url`, `--model`, `--api-key <secret>`, `--api-key-stdin`, `--api-key-env <variable>`, `--clear-api-key`, `--tags <list>`, `--reset-tags`, `--tag-threshold <0..1>`

`--tags` replaces the whole tag list, and `--tags=` turns tagging off. Changing `--url` to another server forgets the saved key. `--api-key-env` names a variable that the server reads from its own environment.

## Gardener

`garden status`, `garden enable`, `garden disable`, `garden configure`, and `garden run` manage the `taxonomy-gardener` plugin. Settings for `garden configure`:

`--enable`, `--disable`, `--url`, `--model`, `--api-key`, `--api-key-stdin`, `--api-key-env`, `--clear-api-key`, `--llm-plugin <plugin-id>`, `--max-items <1..100>`

- `--llm-plugin llm-openai` asks the model of that plugin instead of `--url`; enable the plugin too. `--llm-plugin=` goes back to `--url`.
- `garden run` reviews recent items and prints a proposal without changing anything.
- `garden run --apply` runs a review and accepts every suggestion.
- `garden run --apply --reprocess` also classifies the matching items again.
- `--json` prints `{ "proposal": ..., "applied": ... }`, where `applied` is `null` when nothing was applied.

To accept only some suggestions, make the changes yourself. Create the chosen collections and file items with `collection create` and `collection add`. For tags, read the current `tags` and `tag_descriptions` of `classifier-system1`, merge the chosen ones, and write both back with `plugins set`.

## Profiles

| Command | Flags |
|---|---|
| `profile list` (`ls`) | `*` marks the active profile |
| `profile add <name>` | `--url <url>` or `--local` is required |
| `profile edit <name>` | At least one setting |
| `profile use <name>`, `profile remove <name>` (`rm`), `profile test [name]` | |

Settings for `add` and `edit`:

- Remote: `--url`, and one of `--token`, `--token-stdin`, `--token-env <variable>`, `--header-env <header:variable>`, `--auth-none`
- Local: `--local`, `--bind <address>`, `--data-dir <dir>`
- Both: `--use` makes the profile active

## Other commands

- `mcp` serves the vault over MCP on standard input and output. It accepts `--config` and `--profile`.
- `skill list`, `skill print [name]`, `skill install`, and `skill uninstall` manage the agent skills bundled with the CLI. They work offline.
- `update` installs the latest release over the current one and restarts the desktop app if it is running. `update --check` only tells whether there is one. Both accept `--json`. Ask the user before installing.
- `start`, `toggle`, `show`, `hide`, `capture`, `capture-screenshot`, and `quit` control the desktop app and need `mimir-desktop`. Bare `mimir` is `show`, so do not run it to look for help; use `mimir --help`.

## Search filters

| Filter | Rule |
|---|---|
| `kind:<kind>` | Exact kind, such as `article`, `snippet`, `note`, `image`, `screenshot`, `file`, `bookmark`, `reference`. `unknown` until a plugin sets one |
| `tag:<tag>` | Exact tag, set by the user or a plugin |
| `category:<category>` | Exact category |
| `domain:<host>` | The host and its subdomains |
| `status:<status>` | `pending`, `processing`, `ready`, or `failed` |
| `is:untagged` | No tags at all, neither yours nor automatic |
| `has:note`, `has:blob` | A non-blank note, at least one file |
| `after:<date>`, `before:<date>` | Creation time from the date on, and before it. Takes `YYYY-MM-DD` (midnight UTC), RFC 3339, or Unix milliseconds |

- All terms must match. There is no OR and no wildcard.
- `-` negates a filter, as in `-kind:image`. It has no effect on free text.
- Names and values ignore ASCII case.
- Quote values with spaces: `category:"side projects"`. Quote phrases: `"local first"`.
- An unknown filter, such as `foo:bar` or `is:starred`, is searched as plain text and usually matches nothing.
- Results are sorted newest first.

## MCP tools

| CLI | MCP tool |
|---|---|
| `item list` | `search_items` (`query`, `collection`, `limit`, `cursor`, `deleted`) |
| `item show` | `get_item` (`item_id`) |
| `item blob` | `get_blob` (`item_id`, `blob_id`, `save_to`); shows images and small text inline |
| `item add` | `save_item` (`source_url`, `raw_text`, `user_note`, `user_tags`, `file_paths`) |
| `item edit` | `update_item` (`item_id`, `user_title`, `user_note`, `add_tags`, `remove_tags`); `null` clears a field |
| `item delete`, `trash purge` | `delete_item` (`item_id`, `hard`) |
| `item reprocess` | `reprocess_items` (`item_id`, or `query` and/or `collection`; `plugin_id`, `limit`) |
| `trash list` | `search_items` with `deleted: true` |
| `trash restore` | `restore_item` (`item_id`) |
| `trash empty` | `empty_trash` |
| `facets` | `list_facets` |
| `collection list` | `list_collections` |
| `collection create` | `create_collection` (`name`, `query`) |
| `collection rename` | `update_collection` (`collection`, `name`, `query`); can also change the query of a smart collection |
| `collection delete` | `delete_collection` (`collection`) |
| `collection add`, `collection remove` | `add_to_collection`, `remove_from_collection` (`collection`, `item_id`) |
| `plugins list` | `list_plugins` |
| `plugins enable`, `disable`, `set` | `update_plugin` (`plugin_id`, `enabled`, `config`); `null` resets a setting |
| `plugins run` | `run_plugin_action` (`plugin_id`, `action`, `input`) |

`profile`, `ai`, and `garden` have no tool of their own. Use `update_plugin` and `run_plugin_action` on `classifier-system1` and `taxonomy-gardener` instead. The profile is fixed when the MCP server starts.

## Bundled plugins

| Plugin | On by default | Role |
|---|---|---|
| `auth-none` | Yes | Signs in every request as the local owner |
| `auth-token` | No | Requires the bearer token in the variable named by `token_env` |
| `extractor-web` | Yes | Fetches links and reads titles, summaries, text, and previews |
| `classifier-system1` | No | Sets the kind and tags, and files items into matching manual collections |
| `taxonomy-gardener` | No | Proposes better tags and collections on demand |
| `llm-openai` | No | Answers prompts from other plugins through an OpenAI-compatible endpoint |

### Actions

**`classifier-system1` `feedback_status`** takes no input. It returns `learn_from_feedback`, `default_threshold`, `manual_thresholds`, `learned_thresholds`, the `tp`, `fp`, and `fn` counts per tag in `stats`, and the latest corrections in `recent`.

**`classifier-system1` `reset_feedback`** takes `{"tag":"web"}` to forget one tag, or no input to forget everything. It returns `{"reset":"web"}` or `{"reset":"all"}`.

**`taxonomy-gardener` `propose`** takes the current `{"tags":[...],"tag_descriptions":{...}}` of the classifier. It returns `analyzed_count`, `untagged_count`, `model`, `new_tags`, `improved_tags`, and `new_collections`, and changes nothing. Prefer `mimir garden run`, which fills in the input.

**`llm-openai` `complete`** takes `{"prompt":"..."}` and optional `system`, `model`, `temperature`, and `json`. It returns `text` and `model`.

An action only runs while its plugin is enabled.

### Classifier thresholds

A tag is applied when its score reaches its threshold: a pin in `tag_thresholds`, else the threshold learned from tag edits, else `tag_threshold` (0.8). Pin a noisy tag with:

```sh
mimir plugins set classifier-system1 tag_thresholds='{"web":0.9}'
```
