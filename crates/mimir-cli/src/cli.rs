use std::ffi::{OsStr, OsString};
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use mimir_platform::{DEFAULT_AI_TAGS, RemoteAuth, normalize_labels};
use mimir_protocol::PatchField;
use serde_json::Value;

use crate::capture::{parse_tags, single_url};
use crate::skill::{SKILLS, Skill, VAULT_SKILL};

pub const USAGE: &str = "Usage: mimir [command] [options]

Commands:
  start              Start the launcher in the background without showing it
  toggle             Show or focus the launcher, or hide it when it is focused
  show               Show the launcher (default)
  hide               Hide the launcher and keep it running
  capture            Save the clipboard in the background
  capture-screenshot Select a screen region and save it in the background
  quit               Stop the launcher and the server it manages
  profile            Manage the servers Mimir connects to
  ai                 Set up the System 1 classifier of the server
  garden             Let a System 2 model improve your tags and collections
  collection         Create collections and choose what is in them
  item               Save, list, search, inspect, edit, reprocess, or delete items
  trash              Restore deleted items or remove them for good
  plugins            List, enable, disable, configure, or run the plugins of the server
  facets             Count the items, kinds, and tags in the vault
  mcp                Serve the vault to AI agents over MCP on standard input and output
  skill              Install the Mimir skills for AI agents such as Claude Code or Codex
  update             Update Mimir to the latest release and restart the launcher

The launcher commands, start to quit, wake the running mimir-desktop or start it;
every other command works without a display.

Profile commands:
  profile list                   List profiles; * marks the active one (alias: ls)
  profile add <name> [settings]  Add a profile with --url or --local
  profile edit <name> [settings] Change the given settings of a profile
  profile use <name>             Make a profile active
  profile remove <name>          Remove a profile (alias: rm)
  profile test [name]            Check that a profile can connect

Profile settings:
  --url <url>                    Connect to a remote server
  --token <secret>               Sign in with this access token
  --token-stdin                  Sign in with a token read from standard input
  --token-env <variable>         Sign in with a token from an environment variable
  --header-env <header:variable> Send a header from an environment variable
  --auth-none                    Connect without signing in
  --local                        Run a server on this computer
  --bind <address>               Address of the local server, e.g. 127.0.0.1:7420
  --data-dir <dir>               Where the local server stores its data
  --use                          Make the profile active

AI commands:
  ai status                      Show the classifier settings
  ai enable                      Classify, tag, and file new items automatically
  ai disable                     Stop classifying, but remember the settings
  ai configure [settings]        Change the given classifier settings

AI settings:
  --enable, --disable            Turn the classifier on or off
  --protocol <protocol>          Wire format: systemone, gemini, openai, or your plugin's own
  --url <url>                    Decision endpoint, e.g. https://api.typesafe.ai/v1
  --model <model>                Decision model, e.g. jev-latest or gemini-decision-2
  --api-key <secret>             Save this API key
  --api-key-stdin                Save an API key read from standard input
  --api-key-env <variable>       Read the API key from an environment variable
  --clear-api-key                Forget the API key
  --tags <list>                  Tags to pick from, e.g. rust,ai,linux; \"\" turns tagging off
  --reset-tags                   Go back to the default tags
  --tag-threshold <0..1>         How sure the model must be to add a tag, e.g. 0.85

Garden commands:
  garden status                  Show the gardener settings
  garden enable                  Let the gardener review the vault when you ask for it
  garden disable                 Turn the gardener off, but remember the settings
  garden configure [settings]    Change the given gardener settings
  garden run                     Suggest better tags and new collections
  garden run --apply             Suggest and accept every suggestion

Garden settings:
  --enable, --disable            Turn the gardener on or off
  --llm-plugin <plugin-id>       Ask the model of this plugin, e.g. llm-openai, instead of --url;
                                 \"\" goes back to --url
  --url <url>                    OpenAI-compatible endpoint, e.g. https://api.openai.com/v1
  --model <model>                Reasoning model, e.g. gemini-2.5-flash
  --api-key, --api-key-stdin, --api-key-env, --clear-api-key
                                 Same as for the AI settings
  --max-items <1..100>           How many recent items to review in one run
  --reprocess                    Classify the matching items again (garden run --apply)

Collection commands (<collection> is an ID or a name):
  collection list                List collections (alias: ls)
  collection create <name>       Create a collection you fill yourself
  collection create <name> --smart <query>
                                 Create a collection that follows a search, e.g. tag:rust
  collection rename <collection> <new-name>
  collection delete <collection> Delete a collection but keep its items (alias: rm)
  collection add <collection> <item-id>
  collection remove <collection> <item-id>
                                 Take an item out of a collection (alias: rm-item)

Item commands:
  item add [text or URL]         Save text, a link, or files (aliases: new, create)
  item list [query]              List items, newest first (aliases: ls, search)
  item show <item-id>            Show an item with its blobs and enrichments (alias: get)
  item edit <item-id>            Change the title, note, or tags of an item
  item blob <item-id> [blob-id]  Download a file of an item, the original by default
  item reprocess <item-id>       Run the plugins on an item again
  item reprocess --query <query> Run the plugins again on every matching item
  item reprocess --all           Run the plugins again on the newest items
  item delete <item-id>          Move an item to the trash (alias: rm)
  item delete <item-id> --hard   Delete an item permanently, skipping the trash

Item settings:
  --url <url>                    Save this link (item add)
  --text <text>                  Save this text (item add)
  --stdin                        Save the text read from standard input (item add)
  --file <path>                  Upload this file; repeat it for more (item add)
  --note <note>                  Add a note (item add, edit)
  --tag <tags>                   Add tags, e.g. rust,cli; repeat it for more (item add)
  --title <title>, --clear-title Set or forget the title (item edit)
  --clear-note                   Forget the note (item edit)
  --add-tag <tags>               Add tags, e.g. rust,cli (item edit)
  --remove-tag <tags>            Remove tags, including automatic ones (item edit)
  --out <path>                   File or folder to save the download in (item blob)
  --collection <collection>      Only use items in this collection (item list, reprocess)
  --limit <1..200>               How many items to use (item list, reprocess), default 20
  --plugin <plugin-id>           Run only this plugin again (item reprocess)
  --hard                         Delete permanently instead of moving to the trash (item delete)

Trash commands:
  trash list                     List deleted items, most recently deleted first (alias: ls)
  trash restore <item-id>        Put a deleted item back
  trash purge <item-id>          Delete an item in the trash permanently
  trash empty                    Delete every item in the trash permanently

Plugin commands:
  plugins list                   List the plugins of the server (default, alias: ls)
  plugins enable <plugin-id>     Turn a plugin on
  plugins disable <plugin-id>    Turn a plugin off
  plugins set <plugin-id> <key=value>... [--unset <key>]...
                                 Change plugin settings, e.g. model=gpt-5 tags=rust,ai
  plugins run <plugin-id> <action> [--input <json>]
                                 Run a plugin action and print its JSON result,
                                 e.g. taxonomy-gardener propose --input '{\"tags\":[\"rust\"]}'

Skill commands ([name] is mimir, the default, or mimir-plugins):
  skill list                     List the bundled skills (default, alias: ls)
  skill print [name]             Print the SKILL.md of a skill
  skill install [name | --all] <target>...
                                 Install or update a skill, e.g. skill install --claude --codex
  skill uninstall [name | --all] <target>...
                                 Remove an installed skill

Skill targets:
  --claude                       ~/.claude/skills
  --codex                        ~/.codex/skills
  --cursor                       ~/.cursor/skills
  --opencode                     ~/.config/opencode/skills
  --agents                       ~/.agents/skills
  --path <dir>                   Any other skills folder
  --project                      Use the folders of the current project instead, e.g.
                                 ./.claude/skills; does not change --path

Update settings:
  --check                        Only tell whether a newer release exists

Options:
  --note             Open the form to add a note before saving (capture commands)
  --json             Print JSON instead (ai, garden, collection, item, trash, plugins, facets,
                     skill, update)
  --config <path>    Use this desktop config file
  --profile <name>   Use this profile instead of the configured one
  --socket <path>    Use this IPC socket
  -h, --help         Print this help";

const LAUNCH_FLAGS: [&str; 4] = ["--config", "--profile", "--socket", "--note"];
const PROFILE_FLAGS: [&str; 2] = ["--config", "--socket"];
const PROFILE_SETTING_FLAGS: [&str; 12] = [
    "--config",
    "--socket",
    "--url",
    "--token",
    "--token-stdin",
    "--token-env",
    "--header-env",
    "--auth-none",
    "--local",
    "--bind",
    "--data-dir",
    "--use",
];

const AI_FLAGS: [&str; 3] = ["--config", "--profile", "--json"];
const AI_SETTING_FLAGS: [&str; 15] = [
    "--config",
    "--profile",
    "--json",
    "--enable",
    "--disable",
    "--protocol",
    "--url",
    "--model",
    "--api-key",
    "--api-key-stdin",
    "--api-key-env",
    "--clear-api-key",
    "--tags",
    "--reset-tags",
    "--tag-threshold",
];

const GARDEN_FLAGS: [&str; 3] = ["--config", "--profile", "--json"];
const GARDEN_RUN_FLAGS: [&str; 5] = ["--config", "--profile", "--json", "--apply", "--reprocess"];
const GARDEN_SETTING_FLAGS: [&str; 13] = [
    "--config",
    "--profile",
    "--json",
    "--enable",
    "--disable",
    "--url",
    "--model",
    "--api-key",
    "--api-key-stdin",
    "--api-key-env",
    "--clear-api-key",
    "--llm-plugin",
    "--max-items",
];

const VAULT_FLAGS: [&str; 2] = ["--config", "--profile"];
const VAULT_JSON_FLAGS: [&str; 3] = ["--config", "--profile", "--json"];
const COLLECTION_CREATE_FLAGS: [&str; 4] = ["--config", "--profile", "--json", "--smart"];
const ITEM_LIST_FLAGS: [&str; 5] = ["--config", "--profile", "--collection", "--limit", "--json"];
const ITEM_ADD_FLAGS: [&str; 9] = [
    "--config",
    "--profile",
    "--json",
    "--url",
    "--text",
    "--stdin",
    "--file",
    "--note",
    "--tag",
];
const ITEM_EDIT_FLAGS: [&str; 9] = [
    "--config",
    "--profile",
    "--json",
    "--title",
    "--clear-title",
    "--note",
    "--clear-note",
    "--add-tag",
    "--remove-tag",
];
const ITEM_BLOB_FLAGS: [&str; 3] = ["--config", "--profile", "--out"];
const ITEM_REPROCESS_FLAGS: [&str; 8] = [
    "--config",
    "--profile",
    "--json",
    "--plugin",
    "--query",
    "--all",
    "--collection",
    "--limit",
];
const PLUGINS_SET_FLAGS: [&str; 4] = ["--config", "--profile", "--json", "--unset"];
const PLUGINS_RUN_FLAGS: [&str; 4] = ["--config", "--profile", "--json", "--input"];
const ITEM_DELETE_FLAGS: [&str; 4] = ["--config", "--profile", "--json", "--hard"];
const SKILL_LIST_FLAGS: [&str; 1] = ["--json"];
const SKILL_PLACEMENT_FLAGS: [&str; 9] = [
    "--json",
    "--all",
    "--project",
    "--claude",
    "--codex",
    "--cursor",
    "--opencode",
    "--agents",
    "--path",
];
const UPDATE_FLAGS: [&str; 2] = ["--check", "--json"];
const TITLE_FLAGS: &str = "either --title or --clear-title";
const NOTE_FLAGS: &str = "either --note or --clear-note";
const DEFAULT_ITEM_LIMIT: u32 = 20;
const MAX_ITEM_LIMIT: u32 = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Action {
    Start,
    Toggle,
    #[default]
    Show,
    Hide,
    Capture,
    CaptureWithNote,
    CaptureScreenshot,
    CaptureScreenshotWithNote,
    Quit,
}

impl Action {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "start" => Some(Self::Start),
            "toggle" => Some(Self::Toggle),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            "capture" => Some(Self::Capture),
            "capture-screenshot" => Some(Self::CaptureScreenshot),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }

    const fn with_note(self) -> Option<Self> {
        match self {
            Self::Capture => Some(Self::CaptureWithNote),
            Self::CaptureScreenshot => Some(Self::CaptureScreenshotWithNote),
            _ => None,
        }
    }

    pub(crate) const fn command(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Toggle => "toggle",
            Self::Show => "show",
            Self::Hide => "hide",
            Self::Capture | Self::CaptureWithNote => "capture",
            Self::CaptureScreenshot | Self::CaptureScreenshotWithNote => "capture-screenshot",
            Self::Quit => "quit",
        }
    }

    const fn has_note(self) -> bool {
        matches!(
            self,
            Self::CaptureWithNote | Self::CaptureScreenshotWithNote
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchOptions {
    pub action: Action,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
    pub socket: Option<PathBuf>,
}

impl LaunchOptions {
    #[must_use]
    pub fn to_args(&self) -> Vec<OsString> {
        let mut args = vec![OsString::from(self.action.command())];
        if self.action.has_note() {
            args.push("--note".into());
        }
        let settings = [
            ("--config", self.config.as_deref().map(OsStr::new)),
            ("--profile", self.profile.as_deref().map(OsStr::new)),
            ("--socket", self.socket.as_deref().map(OsStr::new)),
        ];
        for (flag, value) in settings {
            if let Some(value) = value {
                let mut arg = OsString::from(flag);
                arg.push("=");
                arg.push(value);
                args.push(arg);
            }
        }
        args
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthSource {
    Given(RemoteAuth),
    TokenStdin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileChange {
    Keep,
    Remote {
        url: Option<String>,
        auth: Option<AuthSource>,
    },
    Local {
        converts: bool,
        bind: Option<SocketAddr>,
        data_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileCommand {
    List,
    Add {
        name: String,
        change: ProfileChange,
        activate: bool,
    },
    Edit {
        name: String,
        change: ProfileChange,
        activate: bool,
    },
    Use(String),
    Remove(String),
    Test(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileOptions {
    pub command: ProfileCommand,
    pub config: Option<PathBuf>,
    pub socket: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum ApiKeySource {
    Given(String),
    Stdin,
    Env(String),
    Clear,
}

impl fmt::Debug for ApiKeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Given(_) => f.write_str("Given(<redacted>)"),
            Self::Stdin => f.write_str("Stdin"),
            Self::Env(env) => f.debug_tuple("Env").field(env).finish(),
            Self::Clear => f.write_str("Clear"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiChange {
    pub enabled: Option<bool>,
    pub protocol: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<ApiKeySource>,
    pub tags: Option<Vec<String>>,
    pub tag_threshold: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AiCommand {
    Status,
    Configure(AiChange),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiOptions {
    pub command: AiCommand,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GardenChange {
    pub enabled: Option<bool>,
    pub llm_plugin: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<ApiKeySource>,
    pub max_items: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GardenCommand {
    Status,
    Configure(GardenChange),
    Run { applies: bool, reprocesses: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GardenOptions {
    pub command: GardenCommand,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionCommand {
    List,
    Create { name: String, query: Option<String> },
    Rename { collection: String, name: String },
    Delete(String),
    Add { collection: String, item_id: String },
    Remove { collection: String, item_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashCommand {
    List,
    Restore(String),
    Purge(String),
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemText {
    Given(String),
    Stdin,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemDraft {
    pub url: Option<String>,
    pub text: Option<ItemText>,
    pub files: Vec<PathBuf>,
    pub note: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemEdit {
    pub title: PatchField<String>,
    pub note: PatchField<String>,
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
}

impl ItemEdit {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemCommand {
    List {
        query: Option<String>,
        collection: Option<String>,
        limit: u32,
    },
    Show(String),
    Add(ItemDraft),
    Edit {
        id: String,
        edit: ItemEdit,
    },
    Blob {
        id: String,
        blob_id: Option<String>,
        out: Option<PathBuf>,
    },
    Reprocess {
        id: String,
        plugin_id: Option<String>,
    },
    ReprocessMany {
        query: Option<String>,
        collection: Option<String>,
        limit: Option<u32>,
        plugin_id: Option<String>,
    },
    Delete {
        id: String,
        hard: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginsCommand {
    List,
    Enable(String),
    Disable(String),
    Set {
        id: String,
        values: Vec<(String, String)>,
        unset: Vec<String>,
    },
    Run {
        id: String,
        action: String,
        input: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultCommand {
    Collection(CollectionCommand),
    Item(ItemCommand),
    Trash(TrashCommand),
    Plugins(PluginsCommand),
    Facets,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultOptions {
    pub command: VaultCommand,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpOptions {
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillTarget {
    Claude,
    Codex,
    Cursor,
    Opencode,
    Agents,
    Path(PathBuf),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SkillScope {
    #[default]
    User,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPlacement {
    pub skills: Vec<&'static Skill>,
    pub targets: Vec<SkillTarget>,
    pub scope: SkillScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillCommand {
    List,
    Print(&'static Skill),
    Install(SkillPlacement),
    Uninstall(SkillPlacement),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillOptions {
    pub command: SkillCommand,
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateOptions {
    pub check_only: bool,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Invocation {
    Help,
    Run(LaunchOptions),
    Profile(ProfileOptions),
    Ai(AiOptions),
    Garden(GardenOptions),
    Vault(VaultOptions),
    Mcp(McpOptions),
    Skill(SkillOptions),
    Update(UpdateOptions),
}

#[derive(Default)]
struct GardenArguments {
    llm_plugin: Option<String>,
    max_items: Option<u32>,
    applies: bool,
    reprocesses: bool,
}

#[derive(Default)]
struct ItemArguments {
    collection: Option<String>,
    limit: Option<u32>,
    plugin_id: Option<String>,
    url: Option<String>,
    text: Option<String>,
    reads_stdin: bool,
    files: Vec<PathBuf>,
    note: PatchField<String>,
    tags: Vec<String>,
    title: PatchField<String>,
    add_tags: Vec<String>,
    remove_tags: Vec<String>,
    out: Option<PathBuf>,
    query: Option<String>,
    takes_all: bool,
    removal: Removal,
    json: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Removal {
    #[default]
    Trash,
    Permanent,
}

#[derive(Default)]
struct Arguments {
    words: Vec<String>,
    flags: Vec<String>,
    config: Option<PathBuf>,
    profile: Option<String>,
    socket: Option<PathBuf>,
    url: Option<String>,
    auth: Option<AuthSource>,
    is_local: bool,
    bind: Option<SocketAddr>,
    data_dir: Option<PathBuf>,
    activate: bool,
    has_note: bool,
    ai: AiChange,
    garden: GardenArguments,
    smart_query: Option<String>,
    item: ItemArguments,
    unset: Vec<String>,
    action_input: Option<String>,
    skill_targets: Vec<SkillTarget>,
    skill_scope: SkillScope,
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut args = args.into_iter().peekable();
    let mut parsed = Arguments::default();

    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            parsed.words.push(arg);
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        if matches!(flag, "--help" | "-h") {
            return Ok(Invocation::Help);
        }
        if parsed.set_switch(flag)? {
            if inline.is_some() {
                return Err(format!("{flag} does not take a value"));
            }
        } else {
            let value = inline
                .or_else(|| args.next_if(|next| !next.starts_with("--")))
                .filter(|value| matches!(flag, "--tags" | "--llm-plugin") || !value.is_empty());
            parsed.set_value(flag, value)?;
        }
        parsed.flags.push(flag.to_string());
    }

    match parsed.words.split_first() {
        Some((command, rest)) if command == "profile" => {
            let rest = rest.to_vec();
            parsed.into_profile_options(&rest).map(Invocation::Profile)
        }
        Some((command, rest)) if command == "ai" => {
            let rest = rest.to_vec();
            parsed.into_ai_options(&rest).map(Invocation::Ai)
        }
        Some((command, rest)) if command == "garden" => {
            let rest = rest.to_vec();
            parsed.into_garden_options(&rest).map(Invocation::Garden)
        }
        Some((command, rest)) if command == "mcp" => {
            let rest = rest.to_vec();
            parsed.into_mcp_options(&rest).map(Invocation::Mcp)
        }
        Some((command, rest)) if command == "skill" => {
            let rest = rest.to_vec();
            parsed.into_skill_options(&rest).map(Invocation::Skill)
        }
        Some((command, rest)) if command == "update" => {
            let rest = rest.to_vec();
            parsed.into_update_options(&rest).map(Invocation::Update)
        }
        Some((command, rest))
            if matches!(
                command.as_str(),
                "collection" | "item" | "trash" | "plugins" | "facets"
            ) =>
        {
            let (command, rest) = (command.clone(), rest.to_vec());
            parsed
                .into_vault_options(&command, &rest)
                .map(Invocation::Vault)
        }
        _ => parsed.into_launch_options().map(Invocation::Run),
    }
}

impl Arguments {
    fn set_switch(&mut self, flag: &str) -> Result<bool, String> {
        match flag {
            "--token-stdin" => self.set_auth(AuthSource::TokenStdin)?,
            "--auth-none" => self.set_auth(AuthSource::Given(RemoteAuth::None))?,
            "--local" => self.is_local = true,
            "--use" => self.activate = true,
            "--note" if !self.is_item_command() => self.has_note = true,
            "--apply" => self.garden.applies = true,
            "--reprocess" => self.garden.reprocesses = true,
            "--json" => self.item.json = true,
            "--stdin" => self.item.reads_stdin = true,
            "--clear-title" => set_patch(&mut self.item.title, PatchField::Null, TITLE_FLAGS)?,
            "--clear-note" => set_patch(&mut self.item.note, PatchField::Null, NOTE_FLAGS)?,
            "--all" => self.item.takes_all = true,
            "--hard" => self.item.removal = Removal::Permanent,
            "--enable" => self.set_enabled(true)?,
            "--disable" => self.set_enabled(false)?,
            "--api-key-stdin" => self.set_api_key(ApiKeySource::Stdin)?,
            "--clear-api-key" => self.set_api_key(ApiKeySource::Clear)?,
            "--reset-tags" => self.set_tags(normalize_labels(DEFAULT_AI_TAGS))?,
            "--claude" => self.skill_targets.push(SkillTarget::Claude),
            "--codex" => self.skill_targets.push(SkillTarget::Codex),
            "--cursor" => self.skill_targets.push(SkillTarget::Cursor),
            "--opencode" => self.skill_targets.push(SkillTarget::Opencode),
            "--agents" => self.skill_targets.push(SkillTarget::Agents),
            "--check" => {}
            "--project" => self.skill_scope = SkillScope::Project,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn set_value(&mut self, flag: &str, value: Option<String>) -> Result<(), String> {
        let is_known = [
            LAUNCH_FLAGS.as_slice(),
            PROFILE_SETTING_FLAGS.as_slice(),
            AI_SETTING_FLAGS.as_slice(),
            GARDEN_SETTING_FLAGS.as_slice(),
            COLLECTION_CREATE_FLAGS.as_slice(),
            ITEM_LIST_FLAGS.as_slice(),
            ITEM_ADD_FLAGS.as_slice(),
            ITEM_EDIT_FLAGS.as_slice(),
            ITEM_BLOB_FLAGS.as_slice(),
            ITEM_REPROCESS_FLAGS.as_slice(),
            PLUGINS_SET_FLAGS.as_slice(),
            PLUGINS_RUN_FLAGS.as_slice(),
            SKILL_PLACEMENT_FLAGS.as_slice(),
        ]
        .iter()
        .any(|flags| flags.contains(&flag));
        if !is_known {
            return Err(format!("unknown argument: {flag}"));
        }
        let value = value.ok_or_else(|| format!("missing value for {flag}"))?;
        match flag {
            "--config" => self.config = Some(value.into()),
            "--profile" => self.profile = Some(value),
            "--socket" => self.socket = Some(value.into()),
            "--smart" => self.smart_query = Some(value),
            "--collection" => self.item.collection = Some(value),
            "--plugin" => self.item.plugin_id = Some(value),
            "--text" => self.item.text = Some(value),
            "--file" => self.item.files.push(value.into()),
            "--note" => set_patch(&mut self.item.note, PatchField::Value(value), NOTE_FLAGS)?,
            "--tag" => extend_tags(&mut self.item.tags, &value),
            "--title" => set_patch(&mut self.item.title, PatchField::Value(value), TITLE_FLAGS)?,
            "--add-tag" => extend_tags(&mut self.item.add_tags, &value),
            "--remove-tag" => extend_tags(&mut self.item.remove_tags, &value),
            "--out" => self.item.out = Some(value.into()),
            "--query" => self.item.query = Some(value),
            "--unset" => self.unset.push(value),
            "--input" => self.action_input = Some(value),
            "--path" => self.skill_targets.push(SkillTarget::Path(value.into())),
            "--limit" => {
                let limit = value
                    .parse()
                    .ok()
                    .filter(|limit| (1..=MAX_ITEM_LIMIT).contains(limit))
                    .ok_or_else(|| {
                        format!("{value:?} is not a number from 1 to {MAX_ITEM_LIMIT}, e.g. 50")
                    })?;
                self.item.limit = Some(limit);
            }
            "--url" => self.url = Some(value),
            "--token" => self.set_auth(AuthSource::Given(RemoteAuth::Bearer { token: value }))?,
            "--token-env" => {
                self.set_auth(AuthSource::Given(RemoteAuth::BearerEnv { env: value }))?;
            }
            "--header-env" => {
                let (name, env) = value
                    .split_once(':')
                    .filter(|(name, env)| !name.is_empty() && !env.is_empty())
                    .ok_or("--header-env needs a header and a variable, e.g. x-api-key:API_KEY")?;
                self.set_auth(AuthSource::Given(RemoteAuth::HeaderEnv {
                    name: name.to_string(),
                    env: env.to_string(),
                }))?;
            }
            "--bind" => {
                let bind = value
                    .parse()
                    .map_err(|_| format!("{value:?} is not a bind address, e.g. 127.0.0.1:7420"))?;
                self.bind = Some(bind);
            }
            "--data-dir" => self.data_dir = Some(value.into()),
            "--protocol" => self.ai.protocol = Some(value),
            "--model" => self.ai.model = Some(value),
            "--api-key" => self.set_api_key(ApiKeySource::Given(value))?,
            "--api-key-env" => self.set_api_key(ApiKeySource::Env(value))?,
            "--tags" => self.set_tags(normalize_labels(value.split(',')))?,
            "--tag-threshold" => {
                let threshold = value
                    .parse()
                    .map_err(|_| format!("{value:?} is not a number from 0 to 1, e.g. 0.85"))?;
                self.ai.tag_threshold = Some(threshold);
            }
            "--llm-plugin" => self.garden.llm_plugin = Some(value.trim().to_string()),
            "--max-items" => {
                let max_items = value
                    .parse()
                    .map_err(|_| format!("{value:?} is not a number from 1 to 100, e.g. 40"))?;
                self.garden.max_items = Some(max_items);
            }
            _ => return Err(format!("unknown argument: {flag}")),
        }
        Ok(())
    }

    fn is_item_command(&self) -> bool {
        self.words.first().is_some_and(|word| word == "item")
    }

    fn set_auth(&mut self, auth: AuthSource) -> Result<(), String> {
        if self.auth.replace(auth).is_some() {
            return Err("only one way to sign in is allowed".to_string());
        }
        Ok(())
    }

    fn set_enabled(&mut self, enabled: bool) -> Result<(), String> {
        if self.ai.enabled.replace(enabled).is_some() {
            return Err("pass either --enable or --disable once".to_string());
        }
        Ok(())
    }

    fn set_api_key(&mut self, api_key: ApiKeySource) -> Result<(), String> {
        if self.ai.api_key.replace(api_key).is_some() {
            return Err("only one way to set the API key is allowed".to_string());
        }
        Ok(())
    }

    fn set_tags(&mut self, tags: Vec<String>) -> Result<(), String> {
        if self.ai.tags.replace(tags).is_some() {
            return Err("pass either --tags or --reset-tags once".to_string());
        }
        Ok(())
    }

    fn allow_flags(&self, allowed: &[&str]) -> Result<(), String> {
        self.flags
            .iter()
            .find(|flag| !allowed.contains(&flag.as_str()))
            .map_or(Ok(()), |flag| {
                Err(format!("{flag} cannot be used with this command"))
            })
    }

    fn into_launch_options(self) -> Result<LaunchOptions, String> {
        let action = match self.words.as_slice() {
            [] => Action::default(),
            [word] => Action::parse(word).ok_or_else(|| format!("unknown argument: {word}"))?,
            [_, extra, ..] => {
                return Err(format!("only one command is allowed, got extra {extra:?}"));
            }
        };
        self.allow_flags(&LAUNCH_FLAGS)?;
        let action = if self.has_note {
            action
                .with_note()
                .ok_or("--note only works with capture and capture-screenshot")?
        } else {
            action
        };
        Ok(LaunchOptions {
            action,
            config: self.config,
            profile: self.profile,
            socket: self.socket,
        })
    }

    fn into_profile_options(self, words: &[String]) -> Result<ProfileOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        let takes_settings = matches!(words.first(), Some(&("add" | "edit")));
        self.allow_flags(if takes_settings {
            &PROFILE_SETTING_FLAGS
        } else {
            &PROFILE_FLAGS
        })?;

        let command = match words.as_slice() {
            ["list" | "ls"] => ProfileCommand::List,
            ["add", name] => ProfileCommand::Add {
                name: (*name).to_string(),
                change: self.new_profile()?,
                activate: self.activate,
            },
            ["edit", name] => {
                let change = self.change()?;
                if change == ProfileChange::Keep && !self.activate {
                    return Err("nothing to change; pass at least one setting".to_string());
                }
                ProfileCommand::Edit {
                    name: (*name).to_string(),
                    change,
                    activate: self.activate,
                }
            }
            ["use", name] => ProfileCommand::Use((*name).to_string()),
            ["remove" | "rm", name] => ProfileCommand::Remove((*name).to_string()),
            ["test"] => ProfileCommand::Test(None),
            ["test", name] => ProfileCommand::Test(Some((*name).to_string())),
            [command @ ("add" | "edit" | "use" | "remove" | "rm")] => {
                return Err(format!("profile {command} needs a profile name"));
            }
            [
                "list" | "ls" | "add" | "edit" | "use" | "remove" | "rm" | "test",
                ..,
                extra,
            ] => return Err(format!("unexpected argument: {extra}")),
            [other, ..] => return Err(format!("unknown profile command: {other}")),
            [] => {
                return Err(
                    "profile needs a command: list, add, edit, use, remove, or test".to_string(),
                );
            }
        };
        Ok(ProfileOptions {
            command,
            config: self.config,
            socket: self.socket,
        })
    }

    fn into_ai_options(self, words: &[String]) -> Result<AiOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        self.allow_flags(if words.first() == Some(&"configure") {
            &AI_SETTING_FLAGS
        } else {
            &AI_FLAGS
        })?;
        let toggled = |enabled| {
            AiCommand::Configure(AiChange {
                enabled: Some(enabled),
                ..AiChange::default()
            })
        };
        let command = match words.as_slice() {
            ["status"] => AiCommand::Status,
            ["enable"] => toggled(true),
            ["disable"] => toggled(false),
            ["configure"] => {
                let change = AiChange {
                    base_url: self.url,
                    ..self.ai
                };
                if change == AiChange::default() {
                    return Err("nothing to change; pass at least one setting".to_string());
                }
                AiCommand::Configure(change)
            }
            ["status" | "enable" | "disable" | "configure", extra, ..] => {
                return Err(format!("unexpected argument: {extra}"));
            }
            [other, ..] => return Err(format!("unknown ai command: {other}")),
            [] => {
                return Err("ai needs a command: status, configure, enable, or disable".to_string());
            }
        };
        Ok(AiOptions {
            command,
            config: self.config,
            profile: self.profile,
            json: self.item.json,
        })
    }

    fn into_garden_options(self, words: &[String]) -> Result<GardenOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        self.allow_flags(match words.first() {
            Some(&"configure") => &GARDEN_SETTING_FLAGS,
            Some(&"run") => &GARDEN_RUN_FLAGS,
            _ => &GARDEN_FLAGS,
        })?;
        let toggled = |enabled| {
            GardenCommand::Configure(GardenChange {
                enabled: Some(enabled),
                ..GardenChange::default()
            })
        };
        let command = match words.as_slice() {
            ["status"] => GardenCommand::Status,
            ["enable"] => toggled(true),
            ["disable"] => toggled(false),
            ["configure"] => {
                let change = GardenChange {
                    enabled: self.ai.enabled,
                    llm_plugin: self.garden.llm_plugin,
                    base_url: self.url,
                    model: self.ai.model,
                    api_key: self.ai.api_key,
                    max_items: self.garden.max_items,
                };
                if change == GardenChange::default() {
                    return Err("nothing to change; pass at least one setting".to_string());
                }
                GardenCommand::Configure(change)
            }
            ["run"] if self.garden.reprocesses && !self.garden.applies => {
                return Err("--reprocess only works together with --apply".to_string());
            }
            ["run"] => GardenCommand::Run {
                applies: self.garden.applies,
                reprocesses: self.garden.reprocesses,
            },
            [
                "status" | "enable" | "disable" | "configure" | "run",
                extra,
                ..,
            ] => return Err(format!("unexpected argument: {extra}")),
            [other, ..] => return Err(format!("unknown garden command: {other}")),
            [] => {
                return Err(
                    "garden needs a command: status, configure, enable, disable, or run"
                        .to_string(),
                );
            }
        };
        Ok(GardenOptions {
            command,
            config: self.config,
            profile: self.profile,
            json: self.item.json,
        })
    }

    fn into_vault_options(self, command: &str, words: &[String]) -> Result<VaultOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        self.allow_flags(match (command, words.first()) {
            ("collection", Some(&"create")) => &COLLECTION_CREATE_FLAGS,
            ("plugins", Some(&"set")) => &PLUGINS_SET_FLAGS,
            ("plugins", Some(&"run")) => &PLUGINS_RUN_FLAGS,
            ("item", Some(&("delete" | "rm"))) => &ITEM_DELETE_FLAGS,
            ("collection", Some(&("list" | "ls" | "rename")))
            | ("item", Some(&("show" | "get")))
            | ("trash", Some(&("list" | "ls" | "restore" | "purge" | "empty")))
            | ("plugins" | "facets", _) => &VAULT_JSON_FLAGS,
            ("item", Some(&("list" | "ls" | "search"))) => &ITEM_LIST_FLAGS,
            ("item", Some(&("add" | "new" | "create"))) => &ITEM_ADD_FLAGS,
            ("item", Some(&"edit")) => &ITEM_EDIT_FLAGS,
            ("item", Some(&"blob")) => &ITEM_BLOB_FLAGS,
            ("item", Some(&"reprocess")) => &ITEM_REPROCESS_FLAGS,
            _ => &VAULT_FLAGS,
        })?;
        let json = self.item.json;
        let item = ItemArguments {
            url: self.url,
            ..self.item
        };
        let command = match command {
            "collection" => VaultCommand::Collection(collection_command(&words, self.smart_query)?),
            "item" => VaultCommand::Item(item_command(&words, item)?),
            "trash" => VaultCommand::Trash(trash_command(&words)?),
            "facets" => match words.first() {
                None => VaultCommand::Facets,
                Some(extra) => return Err(format!("unexpected argument: {extra}")),
            },
            _ => VaultCommand::Plugins(plugins_command(
                &words,
                self.unset,
                self.action_input.as_deref(),
            )?),
        };
        Ok(VaultOptions {
            command,
            config: self.config,
            profile: self.profile,
            json,
        })
    }

    fn into_mcp_options(self, words: &[String]) -> Result<McpOptions, String> {
        self.allow_flags(&VAULT_FLAGS)?;
        if let Some(extra) = words.first() {
            return Err(format!("unexpected argument: {extra}"));
        }
        Ok(McpOptions {
            config: self.config,
            profile: self.profile,
        })
    }

    fn into_update_options(self, words: &[String]) -> Result<UpdateOptions, String> {
        self.allow_flags(&UPDATE_FLAGS)?;
        if let Some(extra) = words.first() {
            return Err(format!("unexpected argument: {extra}"));
        }
        Ok(UpdateOptions {
            check_only: self.flags.iter().any(|flag| flag == "--check"),
            json: self.item.json,
        })
    }

    fn into_skill_options(self, words: &[String]) -> Result<SkillOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        self.allow_flags(match words.first() {
            Some(&("install" | "uninstall")) => &SKILL_PLACEMENT_FLAGS,
            Some(&"print") => &[],
            _ => &SKILL_LIST_FLAGS,
        })?;
        let json = self.item.json;
        let command = match words.as_slice() {
            [] | ["list" | "ls"] => SkillCommand::List,
            ["print"] => SkillCommand::Print(&VAULT_SKILL),
            ["print", name] => SkillCommand::Print(find_skill(name)?),
            ["install"] => SkillCommand::Install(self.into_skill_placement(None)?),
            ["install", name] => SkillCommand::Install(self.into_skill_placement(Some(name))?),
            ["uninstall"] => SkillCommand::Uninstall(self.into_skill_placement(None)?),
            ["uninstall", name] => SkillCommand::Uninstall(self.into_skill_placement(Some(name))?),
            ["list" | "ls" | "print" | "install" | "uninstall", .., extra] => {
                return Err(format!("unexpected argument: {extra}"));
            }
            [other, ..] => return Err(format!("unknown skill command: {other}")),
        };
        Ok(SkillOptions { command, json })
    }

    fn into_skill_placement(self, name: Option<&str>) -> Result<SkillPlacement, String> {
        let skills = match name {
            Some(_) if self.item.takes_all => {
                return Err("pass either a skill name or --all".to_string());
            }
            Some(name) => vec![find_skill(name)?],
            None if self.item.takes_all => SKILLS.to_vec(),
            None => vec![&VAULT_SKILL],
        };
        let targets = self.skill_targets;
        if targets.is_empty() {
            return Err(
                "choose where the skill goes: --claude, --codex, --cursor, --opencode, --agents, or --path <dir>"
                    .to_string(),
            );
        }
        let is_project = self.skill_scope == SkillScope::Project;
        if is_project
            && targets
                .iter()
                .all(|target| matches!(target, SkillTarget::Path(_)))
        {
            return Err(
                "--project does not change --path; pass an agent such as --claude".to_string(),
            );
        }
        Ok(SkillPlacement {
            skills,
            targets,
            scope: self.skill_scope,
        })
    }

    fn new_profile(&self) -> Result<ProfileChange, String> {
        match self.change()? {
            ProfileChange::Local {
                converts: false, ..
            } => Err("--bind and --data-dir need --local".to_string()),
            ProfileChange::Keep | ProfileChange::Remote { url: None, .. } => {
                Err("a new profile needs --url <url> or --local".to_string())
            }
            change => Ok(change),
        }
    }

    fn change(&self) -> Result<ProfileChange, String> {
        let is_remote = self.url.is_some() || self.auth.is_some();
        let is_local = self.is_local || self.bind.is_some() || self.data_dir.is_some();
        match (is_remote, is_local) {
            (true, true) => Err("remote settings (--url, sign-in) cannot be combined with local ones (--local, --bind, --data-dir)".to_string()),
            (true, false) => Ok(ProfileChange::Remote {
                url: self.url.clone(),
                auth: self.auth.clone(),
            }),
            (false, true) => Ok(ProfileChange::Local {
                converts: self.is_local,
                bind: self.bind,
                data_dir: self.data_dir.clone(),
            }),
            (false, false) => Ok(ProfileChange::Keep),
        }
    }
}

fn find_skill(name: &str) -> Result<&'static Skill, String> {
    Skill::find(name).ok_or_else(|| {
        let names = SKILLS.map(|skill| skill.name).join(", ");
        format!("unknown skill: {name}; available skills: {names}")
    })
}

fn collection_command(words: &[&str], query: Option<String>) -> Result<CollectionCommand, String> {
    Ok(match *words {
        ["list" | "ls"] => CollectionCommand::List,
        ["create", name] => CollectionCommand::Create {
            name: name.to_string(),
            query,
        },
        ["rename", collection, name] => CollectionCommand::Rename {
            collection: collection.to_string(),
            name: name.to_string(),
        },
        ["delete" | "rm", collection] => CollectionCommand::Delete(collection.to_string()),
        ["add", collection, item_id] => CollectionCommand::Add {
            collection: collection.to_string(),
            item_id: item_id.to_string(),
        },
        ["remove" | "rm-item", collection, item_id] => CollectionCommand::Remove {
            collection: collection.to_string(),
            item_id: item_id.to_string(),
        },
        ["create"] => return Err("collection create needs a name".to_string()),
        ["delete" | "rm"] => {
            return Err("collection delete needs a collection name or ID".to_string());
        }
        ["rename"] | ["rename", _] => {
            return Err("collection rename needs a collection and its new name".to_string());
        }
        [command @ ("add" | "remove" | "rm-item")]
        | [command @ ("add" | "remove" | "rm-item"), _] => {
            return Err(format!(
                "collection {command} needs a collection and an item ID"
            ));
        }
        [
            "list" | "ls" | "create" | "rename" | "delete" | "rm" | "add" | "remove" | "rm-item",
            ..,
            extra,
        ] => {
            return Err(format!(
                "unexpected argument: {extra}; put names with spaces in quotes"
            ));
        }
        [other, ..] => return Err(format!("unknown collection command: {other}")),
        [] => {
            return Err(
                "collection needs a command: list, create, rename, delete, add, or remove"
                    .to_string(),
            );
        }
    })
}

fn item_command(words: &[&str], settings: ItemArguments) -> Result<ItemCommand, String> {
    Ok(match *words {
        ["list" | "ls" | "search", ref query @ ..] => {
            let query = query.join(" ").trim().to_string();
            ItemCommand::List {
                query: (!query.is_empty()).then_some(query),
                collection: settings.collection,
                limit: settings.limit.unwrap_or(DEFAULT_ITEM_LIMIT),
            }
        }
        ["add" | "new" | "create", ref words @ ..] => {
            ItemCommand::Add(item_draft(words, settings)?)
        }
        ["show" | "get", id] => ItemCommand::Show(id.to_string()),
        ["edit", id] => ItemCommand::Edit {
            id: id.to_string(),
            edit: item_edit(settings)?,
        },
        ["blob", id] | ["blob", id, _] => ItemCommand::Blob {
            id: id.to_string(),
            blob_id: words.get(2).map(|blob_id| (*blob_id).to_string()),
            out: settings.out,
        },
        ["reprocess", ref ids @ ..] => reprocess_command(ids, settings)?,
        ["delete" | "rm", id] => ItemCommand::Delete {
            id: id.to_string(),
            hard: settings.removal == Removal::Permanent,
        },
        [command @ ("show" | "get" | "edit" | "blob" | "delete" | "rm")] => {
            return Err(format!("item {command} needs an item ID"));
        }
        [
            "show" | "get" | "edit" | "blob" | "delete" | "rm",
            ..,
            extra,
        ] => {
            return Err(format!("unexpected argument: {extra}"));
        }
        [other, ..] => return Err(format!("unknown item command: {other}")),
        [] => {
            return Err(
                "item needs a command: add, list, show, edit, blob, reprocess, or delete"
                    .to_string(),
            );
        }
    })
}

fn item_draft(words: &[&str], settings: ItemArguments) -> Result<ItemDraft, String> {
    let ItemArguments {
        url,
        text,
        reads_stdin,
        files,
        note,
        tags,
        ..
    } = settings;
    if text.is_some() && reads_stdin {
        return Err("pass either --text or --stdin".to_string());
    }
    let given = url.is_some() || text.is_some() || reads_stdin;
    let (url, text) = match words {
        [] => (
            url,
            text.map(ItemText::Given)
                .or(reads_stdin.then_some(ItemText::Stdin)),
        ),
        [extra, ..] if given => {
            return Err(format!(
                "unexpected argument: {extra}; put text in quotes or pass it with --text"
            ));
        }
        words => {
            let joined = words.join(" ");
            match single_url(&joined) {
                Some(found) => (Some(found.to_string()), None),
                None => (None, Some(ItemText::Given(joined))),
            }
        }
    };
    if url.is_none() && text.is_none() && files.is_empty() {
        return Err("item add needs text, a URL, --stdin, or --file <path>".to_string());
    }
    let note = match note {
        PatchField::Value(note) => Some(note),
        PatchField::Missing | PatchField::Null => None,
    };
    Ok(ItemDraft {
        url,
        text,
        files,
        note,
        tags,
    })
}

fn item_edit(settings: ItemArguments) -> Result<ItemEdit, String> {
    let edit = ItemEdit {
        title: settings.title,
        note: settings.note,
        add_tags: settings.add_tags,
        remove_tags: settings.remove_tags,
    };
    if let Some(tag) = edit
        .add_tags
        .iter()
        .find(|tag| edit.remove_tags.contains(tag))
    {
        return Err(format!("#{tag} cannot be both added and removed"));
    }
    if edit.is_empty() {
        return Err(
            "nothing to change; pass --title, --clear-title, --note, --clear-note, --add-tag, or --remove-tag"
                .to_string(),
        );
    }
    Ok(edit)
}

fn set_patch(
    field: &mut PatchField<String>,
    value: PatchField<String>,
    flags: &str,
) -> Result<(), String> {
    if !field.is_missing() {
        return Err(format!("pass {flags} once"));
    }
    *field = value;
    Ok(())
}

fn reprocess_command(ids: &[&str], settings: ItemArguments) -> Result<ItemCommand, String> {
    let ItemArguments {
        collection,
        limit,
        plugin_id,
        query,
        takes_all,
        ..
    } = settings;
    let is_bulk = query.is_some() || takes_all;
    Ok(match ids {
        [_, ..] if is_bulk => {
            return Err("pass either an item ID or --query/--all, not both".to_string());
        }
        [_, ..] if collection.is_some() || limit.is_some() => {
            return Err("--collection and --limit only work with --query or --all".to_string());
        }
        [id] => ItemCommand::Reprocess {
            id: (*id).to_string(),
            plugin_id,
        },
        [_, extra, ..] => return Err(format!("unexpected argument: {extra}")),
        [] if query.is_some() && takes_all => {
            return Err("pass either --query or --all".to_string());
        }
        [] if is_bulk => ItemCommand::ReprocessMany {
            query,
            collection,
            limit,
            plugin_id,
        },
        [] => return Err("item reprocess needs an item ID, --query <query>, or --all".to_string()),
    })
}

fn extend_tags(tags: &mut Vec<String>, value: &str) {
    for tag in parse_tags(value) {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
}

fn trash_command(words: &[&str]) -> Result<TrashCommand, String> {
    Ok(match *words {
        ["list" | "ls"] => TrashCommand::List,
        ["restore", item_id] => TrashCommand::Restore(item_id.to_string()),
        ["purge", item_id] => TrashCommand::Purge(item_id.to_string()),
        ["empty"] => TrashCommand::Empty,
        [command @ ("restore" | "purge")] => {
            return Err(format!("trash {command} needs an item ID"));
        }
        ["list" | "ls" | "restore" | "purge" | "empty", .., extra] => {
            return Err(format!("unexpected argument: {extra}"));
        }
        [other, ..] => return Err(format!("unknown trash command: {other}")),
        [] => return Err("trash needs a command: list, restore, purge, or empty".to_string()),
    })
}

fn plugins_command(
    words: &[&str],
    unset: Vec<String>,
    input: Option<&str>,
) -> Result<PluginsCommand, String> {
    Ok(match *words {
        [] | ["list" | "ls"] => PluginsCommand::List,
        ["enable", id] => PluginsCommand::Enable(id.to_string()),
        ["disable", id] => PluginsCommand::Disable(id.to_string()),
        ["set", id, ref settings @ ..] => {
            let values = settings
                .iter()
                .map(|setting| plugin_setting(setting))
                .collect::<Result<Vec<_>, _>>()?;
            if values.is_empty() && unset.is_empty() {
                return Err("plugins set needs at least one key=value or --unset <key>".to_string());
            }
            PluginsCommand::Set {
                id: id.to_string(),
                values,
                unset,
            }
        }
        ["run", id, action] => PluginsCommand::Run {
            id: id.to_string(),
            action: action.to_string(),
            input: action_input(input)?,
        },
        [command @ ("enable" | "disable" | "set")] => {
            return Err(format!("plugins {command} needs a plugin ID"));
        }
        ["run"] | ["run", _] => {
            return Err("plugins run needs a plugin ID and an action".to_string());
        }
        ["list" | "ls" | "enable" | "disable", .., extra] | ["run", _, _, extra, ..] => {
            return Err(format!("unexpected argument: {extra}"));
        }
        [other, ..] => return Err(format!("unknown plugins command: {other}")),
    })
}

fn action_input(raw: Option<&str>) -> Result<Value, String> {
    raw.map_or(Ok(Value::Null), |raw| {
        serde_json::from_str(raw)
            .map_err(|err| format!("--input needs JSON, e.g. '{{\"tags\":[\"rust\"]}}': {err}"))
    })
}

fn plugin_setting(setting: &str) -> Result<(String, String), String> {
    setting
        .split_once('=')
        .map(|(key, value)| (key.trim(), value))
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .ok_or_else(|| format!("{setting:?} is not a setting; write it as key=value, e.g. model=m"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill::PLUGINS_SKILL;

    fn parse(line: &str) -> Result<Invocation, String> {
        parse_args(line.split(' ').filter(|s| !s.is_empty()).map(String::from))
    }

    #[test]
    fn accepts_one_command_and_options_in_any_order() {
        let full = LaunchOptions {
            action: Action::Toggle,
            config: Some("/etc/d.toml".into()),
            profile: Some("vps".into()),
            socket: Some("/run/s.sock".into()),
        };
        let cases = [
            ("", LaunchOptions::default()),
            (
                "quit",
                LaunchOptions {
                    action: Action::Quit,
                    ..LaunchOptions::default()
                },
            ),
            (
                "start",
                LaunchOptions {
                    action: Action::Start,
                    ..LaunchOptions::default()
                },
            ),
            (
                "capture",
                LaunchOptions {
                    action: Action::Capture,
                    ..LaunchOptions::default()
                },
            ),
            (
                "--profile vps capture-screenshot",
                LaunchOptions {
                    action: Action::CaptureScreenshot,
                    profile: Some("vps".into()),
                    ..LaunchOptions::default()
                },
            ),
            (
                "capture --note",
                LaunchOptions {
                    action: Action::CaptureWithNote,
                    ..LaunchOptions::default()
                },
            ),
            (
                "--note capture-screenshot",
                LaunchOptions {
                    action: Action::CaptureScreenshotWithNote,
                    ..LaunchOptions::default()
                },
            ),
            (
                "toggle --config /etc/d.toml --profile vps --socket /run/s.sock",
                full.clone(),
            ),
            (
                "--socket=/run/s.sock --profile=vps toggle --config=/etc/d.toml",
                full,
            ),
        ];

        for (line, expected) in cases {
            assert_eq!(parse(line), Ok(Invocation::Run(expected)), "{line:?}");
        }
        assert_eq!(parse("toggle --help"), Ok(Invocation::Help));
    }

    #[test]
    fn launch_options_survive_forwarding_to_the_desktop_launcher() {
        let actions = [
            Action::Start,
            Action::Toggle,
            Action::Show,
            Action::Hide,
            Action::Capture,
            Action::CaptureWithNote,
            Action::CaptureScreenshot,
            Action::CaptureScreenshotWithNote,
            Action::Quit,
        ];
        for action in actions {
            let bare = LaunchOptions {
                action,
                ..LaunchOptions::default()
            };
            let full = LaunchOptions {
                action,
                config: Some("/etc/mimir dir/d.toml".into()),
                profile: Some("--vps=1".into()),
                socket: Some("/run/s.sock".into()),
            };
            for options in [bare, full] {
                let args = options.to_args().into_iter().map(|arg| {
                    arg.into_string()
                        .unwrap_or_else(|arg| panic!("{arg:?} is not UTF-8"))
                });
                assert_eq!(parse_args(args), Ok(Invocation::Run(options)));
            }
        }
    }

    fn parse_profile(line: &str) -> ProfileCommand {
        let parsed = parse(&format!("--config /d.toml profile {line} --socket=/s.sock"));
        let Ok(Invocation::Profile(options)) = parsed else {
            panic!("{line:?}: {parsed:?}");
        };
        assert_eq!(options.config, Some("/d.toml".into()), "{line:?}");
        assert_eq!(options.socket, Some("/s.sock".into()), "{line:?}");
        options.command
    }

    #[test]
    fn profile_commands_accept_aliases_and_a_shared_config_and_socket() {
        let cases = [
            ("list", ProfileCommand::List),
            ("ls", ProfileCommand::List),
            ("use vps", ProfileCommand::Use("vps".into())),
            ("remove vps", ProfileCommand::Remove("vps".into())),
            ("rm vps", ProfileCommand::Remove("vps".into())),
            ("test", ProfileCommand::Test(None)),
            ("test vps", ProfileCommand::Test(Some("vps".into()))),
            (
                "add --use vps --local",
                ProfileCommand::Add {
                    name: "vps".into(),
                    change: ProfileChange::Local {
                        converts: true,
                        bind: None,
                        data_dir: None,
                    },
                    activate: true,
                },
            ),
            (
                "edit vps --use",
                ProfileCommand::Edit {
                    name: "vps".into(),
                    change: ProfileChange::Keep,
                    activate: true,
                },
            ),
        ];
        for (line, expected) in cases {
            assert_eq!(parse_profile(line), expected, "{line:?}");
        }
        assert_eq!(parse("profile add --help"), Ok(Invocation::Help));
    }

    #[test]
    fn profile_settings_describe_only_what_changes() {
        let remote = |url: Option<&str>, auth| ProfileChange::Remote {
            url: url.map(str::to_string),
            auth,
        };
        let given = |auth| remote(None, Some(AuthSource::Given(auth)));
        let bearer = |token: &str| RemoteAuth::Bearer {
            token: token.into(),
        };
        let cases = [
            ("--url https://a.b", remote(Some("https://a.b"), None)),
            (
                "--url=https://a.b --token-stdin",
                remote(Some("https://a.b"), Some(AuthSource::TokenStdin)),
            ),
            ("--token -s=1", given(bearer("-s=1"))),
            ("--token=--s", given(bearer("--s"))),
            ("--auth-none", given(RemoteAuth::None)),
            (
                "--token-env TOKEN",
                given(RemoteAuth::BearerEnv {
                    env: "TOKEN".into(),
                }),
            ),
            (
                "--header-env x-key:KEY",
                given(RemoteAuth::HeaderEnv {
                    name: "x-key".into(),
                    env: "KEY".into(),
                }),
            ),
            (
                "--local --bind 127.0.0.1:9",
                ProfileChange::Local {
                    converts: true,
                    bind: Some(SocketAddr::from(([127, 0, 0, 1], 9))),
                    data_dir: None,
                },
            ),
            (
                "--data-dir=/srv",
                ProfileChange::Local {
                    converts: false,
                    bind: None,
                    data_dir: Some("/srv".into()),
                },
            ),
        ];
        for (settings, expected) in cases {
            let ProfileCommand::Edit { change, .. } =
                parse_profile(&format!("edit vps {settings}"))
            else {
                panic!("{settings:?} is not an edit");
            };
            assert_eq!(change, expected, "{settings:?}");
        }
    }

    #[test]
    fn ai_commands_describe_only_what_changes() {
        let change = AiChange::default();
        let api_key = |source| AiChange {
            api_key: Some(source),
            ..change.clone()
        };
        let toggled = |enabled| AiChange {
            enabled: Some(enabled),
            ..change.clone()
        };
        let cases = [
            ("status", AiCommand::Status),
            ("enable", AiCommand::Configure(toggled(true))),
            ("disable", AiCommand::Configure(toggled(false))),
            (
                "configure --enable --protocol in-house-v2 --url http://a.b/v1 --model m --api-key=--k --tags=Rust,ai,rust --tag-threshold 0.85",
                AiCommand::Configure(AiChange {
                    enabled: Some(true),
                    protocol: Some("in-house-v2".into()),
                    base_url: Some("http://a.b/v1".into()),
                    model: Some("m".into()),
                    api_key: Some(ApiKeySource::Given("--k".into())),
                    tags: Some(vec!["rust".into(), "ai".into()]),
                    tag_threshold: Some(0.85),
                }),
            ),
            (
                "configure --tags=",
                AiCommand::Configure(AiChange {
                    tags: Some(Vec::new()),
                    ..change.clone()
                }),
            ),
            (
                "configure --reset-tags",
                AiCommand::Configure(AiChange {
                    tags: Some(normalize_labels(DEFAULT_AI_TAGS)),
                    ..change.clone()
                }),
            ),
            (
                "configure --api-key-stdin",
                AiCommand::Configure(api_key(ApiKeySource::Stdin)),
            ),
            (
                "configure --api-key-env KEY",
                AiCommand::Configure(api_key(ApiKeySource::Env("KEY".into()))),
            ),
            (
                "configure --clear-api-key",
                AiCommand::Configure(api_key(ApiKeySource::Clear)),
            ),
        ];
        for (line, command) in cases {
            let expected = AiOptions {
                command,
                config: Some("/d.toml".into()),
                profile: Some("vps".into()),
                json: true,
            };
            assert_eq!(
                parse(&format!("--config /d.toml ai {line} --profile=vps --json")),
                Ok(Invocation::Ai(expected)),
                "{line:?}"
            );
        }
        assert!(parse("ai status --socket /s.sock").is_err());
        let secret = parse("ai configure --api-key sk-secret");
        assert!(!format!("{secret:?}").contains("sk-secret"));
    }

    #[test]
    fn garden_commands_describe_only_what_changes() {
        let change = GardenChange::default();
        let toggled = |enabled| {
            GardenCommand::Configure(GardenChange {
                enabled: Some(enabled),
                ..change.clone()
            })
        };
        let delegated = |plugin: &str| {
            GardenCommand::Configure(GardenChange {
                llm_plugin: Some(plugin.into()),
                ..change.clone()
            })
        };
        let run = |applies, reprocesses| GardenCommand::Run {
            applies,
            reprocesses,
        };
        let cases = [
            ("status", GardenCommand::Status),
            ("enable", toggled(true)),
            ("disable", toggled(false)),
            ("configure --disable", toggled(false)),
            (
                "configure --enable --url http://a.b/v1 --model m --api-key-env KEY --max-items=12",
                GardenCommand::Configure(GardenChange {
                    enabled: Some(true),
                    llm_plugin: None,
                    base_url: Some("http://a.b/v1".into()),
                    model: Some("m".into()),
                    api_key: Some(ApiKeySource::Env("KEY".into())),
                    max_items: Some(12),
                }),
            ),
            ("configure --llm-plugin llm-openai", delegated("llm-openai")),
            ("configure --llm-plugin=", delegated("")),
            ("run", run(false, false)),
            ("run --apply", run(true, false)),
            ("run --reprocess --apply", run(true, true)),
        ];
        for (line, command) in cases {
            let expected = GardenOptions {
                command,
                config: Some("/d.toml".into()),
                profile: Some("vps".into()),
                json: true,
            };
            assert_eq!(
                parse(&format!(
                    "--config /d.toml garden {line} --profile vps --json"
                )),
                Ok(Invocation::Garden(expected)),
                "{line:?}"
            );
        }
    }

    #[test]
    fn vault_commands_accept_aliases_a_config_and_a_profile() {
        let collection = VaultCommand::Collection;
        let create = |query: Option<&str>| {
            collection(CollectionCommand::Create {
                name: "Kitchen".into(),
                query: query.map(str::to_string),
            })
        };
        let remove = collection(CollectionCommand::Remove {
            collection: "kitchen".into(),
            item_id: "item-1".into(),
        });
        let cases = [
            ("collection list", collection(CollectionCommand::List)),
            ("collection ls", collection(CollectionCommand::List)),
            ("collection create Kitchen", create(None)),
            (
                "collection create --smart -tag:archive Kitchen",
                create(Some("-tag:archive")),
            ),
            (
                "collection rename kitchen Garage",
                collection(CollectionCommand::Rename {
                    collection: "kitchen".into(),
                    name: "Garage".into(),
                }),
            ),
            (
                "collection delete kitchen",
                collection(CollectionCommand::Delete("kitchen".into())),
            ),
            (
                "collection rm kitchen",
                collection(CollectionCommand::Delete("kitchen".into())),
            ),
            (
                "collection add kitchen item-1",
                collection(CollectionCommand::Add {
                    collection: "kitchen".into(),
                    item_id: "item-1".into(),
                }),
            ),
            ("collection remove kitchen item-1", remove.clone()),
            ("collection rm-item kitchen item-1", remove),
            ("trash list", VaultCommand::Trash(TrashCommand::List)),
            ("trash ls", VaultCommand::Trash(TrashCommand::List)),
            (
                "trash restore item-1",
                VaultCommand::Trash(TrashCommand::Restore("item-1".into())),
            ),
            (
                "trash purge item-1",
                VaultCommand::Trash(TrashCommand::Purge("item-1".into())),
            ),
            ("trash empty", VaultCommand::Trash(TrashCommand::Empty)),
            ("facets", VaultCommand::Facets),
            ("plugins", VaultCommand::Plugins(PluginsCommand::List)),
            ("plugins list", VaultCommand::Plugins(PluginsCommand::List)),
            (
                "plugins enable taxonomy-gardener",
                VaultCommand::Plugins(PluginsCommand::Enable("taxonomy-gardener".into())),
            ),
            (
                "plugins disable taxonomy-gardener",
                VaultCommand::Plugins(PluginsCommand::Disable("taxonomy-gardener".into())),
            ),
            (
                "plugins set gardener model=m tags=rust,ai empty= --unset api_key --unset=url",
                VaultCommand::Plugins(PluginsCommand::Set {
                    id: "gardener".into(),
                    values: vec![
                        ("model".into(), "m".into()),
                        ("tags".into(), "rust,ai".into()),
                        ("empty".into(), String::new()),
                    ],
                    unset: vec!["api_key".into(), "url".into()],
                }),
            ),
            (
                "plugins set gardener --unset api_key",
                VaultCommand::Plugins(PluginsCommand::Set {
                    id: "gardener".into(),
                    values: Vec::new(),
                    unset: vec!["api_key".into()],
                }),
            ),
        ];
        for (line, command) in cases {
            assert_eq!(parse_vault(line), (command, false), "{line:?}");
        }
    }

    #[test]
    fn plugins_run_takes_an_action_and_optional_json_input() {
        let run = |input| {
            VaultCommand::Plugins(PluginsCommand::Run {
                id: "taxonomy-gardener".into(),
                action: "propose".into(),
                input,
            })
        };
        let cases = [
            ("plugins run taxonomy-gardener propose", Value::Null, false),
            (
                r#"plugins run taxonomy-gardener propose --input={"tags":["rust"],"limit":2} --json"#,
                serde_json::json!({ "tags": ["rust"], "limit": 2 }),
                true,
            ),
            (
                "plugins run taxonomy-gardener propose --input [1,2]",
                serde_json::json!([1, 2]),
                false,
            ),
        ];
        for (line, input, json) in cases {
            assert_eq!(parse_vault(line), (run(input), json), "{line:?}");
        }
    }

    #[test]
    fn vault_commands_print_json_when_asked() {
        for line in [
            "collection list",
            "collection create Kitchen",
            "collection rename kitchen Garage",
            "trash list",
            "trash restore item-1",
            "trash purge item-1",
            "trash empty",
            "facets",
            "plugins",
            "plugins enable p",
            "plugins set p a=b",
            "plugins run p go",
            "item delete item-1",
            "item delete item-1 --hard",
        ] {
            let (_, json) = parse_vault(&format!("{line} --json"));
            assert!(json, "{line:?}");
        }
        assert_eq!(
            parse("mcp --config /d.toml --profile vps"),
            Ok(Invocation::Mcp(McpOptions {
                config: Some("/d.toml".into()),
                profile: Some("vps".into()),
            }))
        );
    }

    fn parse_vault(line: &str) -> (VaultCommand, bool) {
        let parsed = parse(&format!("--config /d.toml {line} --profile=vps"));
        let Ok(Invocation::Vault(options)) = parsed else {
            panic!("{line:?}: {parsed:?}");
        };
        assert_eq!(options.config, Some("/d.toml".into()), "{line:?}");
        assert_eq!(options.profile, Some("vps".into()), "{line:?}");
        (options.command, options.json)
    }

    #[test]
    fn item_commands_accept_aliases_and_their_settings() {
        let item = VaultCommand::Item;
        let list = |query: Option<&str>, collection: Option<&str>, limit| {
            item(ItemCommand::List {
                query: query.map(str::to_string),
                collection: collection.map(str::to_string),
                limit,
            })
        };
        let reprocess = |plugin_id: Option<&str>| {
            item(ItemCommand::Reprocess {
                id: "item-1".into(),
                plugin_id: plugin_id.map(str::to_string),
            })
        };
        let many = |query: Option<&str>, collection: Option<&str>, limit| {
            item(ItemCommand::ReprocessMany {
                query: query.map(str::to_string),
                collection: collection.map(str::to_string),
                limit,
                plugin_id: Some("p".into()),
            })
        };
        let blob = |blob_id: Option<&str>, out: Option<&str>| {
            item(ItemCommand::Blob {
                id: "item-1".into(),
                blob_id: blob_id.map(str::to_string),
                out: out.map(PathBuf::from),
            })
        };
        let delete = |hard| {
            item(ItemCommand::Delete {
                id: "item-1".into(),
                hard,
            })
        };
        let cases = [
            ("item list", list(None, None, 20), false),
            ("item ls --limit 200", list(None, None, 200), false),
            (
                "item search tag:rust kind:article --collection=Kitchen --limit=5 --json",
                list(Some("tag:rust kind:article"), Some("Kitchen"), 5),
                true,
            ),
            (
                "item show item-1",
                item(ItemCommand::Show("item-1".into())),
                false,
            ),
            (
                "item get item-1 --json",
                item(ItemCommand::Show("item-1".into())),
                true,
            ),
            ("item reprocess item-1", reprocess(None), false),
            (
                "item reprocess item-1 --plugin extractor-web --json",
                reprocess(Some("extractor-web")),
                true,
            ),
            (
                "item reprocess --query -tag:rust --collection Kitchen --limit 50 --plugin p",
                many(Some("-tag:rust"), Some("Kitchen"), Some(50)),
                false,
            ),
            (
                "item reprocess --all --plugin p --json",
                many(None, None, None),
                true,
            ),
            ("item blob item-1", blob(None, None), false),
            (
                "item blob item-1 blob-2 --out /tmp/x",
                blob(Some("blob-2"), Some("/tmp/x")),
                false,
            ),
            ("item delete item-1", delete(false), false),
            ("item rm item-1 --json", delete(false), true),
            ("item delete item-1 --hard", delete(true), false),
            ("item rm --hard item-1 --json", delete(true), true),
        ];
        for (line, command, json) in cases {
            assert_eq!(parse_vault(line), (command, json), "{line:?}");
        }
    }

    #[test]
    fn item_add_tells_links_from_text_and_collects_files_and_tags() {
        let draft = |url: Option<&str>, text: Option<ItemText>| ItemDraft {
            url: url.map(str::to_string),
            text,
            ..ItemDraft::default()
        };
        let given = |text: &str| Some(ItemText::Given(text.into()));
        let cases = [
            (
                "item add https://a.dev/x",
                draft(Some("https://a.dev/x"), None),
            ),
            (
                "item new sourdough starter",
                draft(None, given("sourdough starter")),
            ),
            (
                "item create https://a.dev more",
                draft(None, given("https://a.dev more")),
            ),
            (
                "item add --text=https://a.dev",
                draft(None, given("https://a.dev")),
            ),
            (
                "item add --url https://a.dev",
                draft(Some("https://a.dev"), None),
            ),
            (
                "item add --url https://a.dev --text body",
                draft(Some("https://a.dev"), given("body")),
            ),
            ("item add --stdin", draft(None, Some(ItemText::Stdin))),
            (
                "item add --file /a.png --file=/b.pdf --note=later --tag Rust,cli --tag #rust --tag ai --json",
                ItemDraft {
                    files: vec!["/a.png".into(), "/b.pdf".into()],
                    note: Some("later".into()),
                    tags: vec!["rust".into(), "cli".into(), "ai".into()],
                    ..ItemDraft::default()
                },
            ),
        ];
        for (line, expected) in cases {
            let (command, _) = parse_vault(line);
            assert_eq!(
                command,
                VaultCommand::Item(ItemCommand::Add(expected)),
                "{line:?}"
            );
        }
    }

    #[test]
    fn item_edit_describes_only_what_changes() {
        let cases = [
            (
                "--title Bread --note=later",
                ItemEdit {
                    title: PatchField::Value("Bread".into()),
                    note: PatchField::Value("later".into()),
                    ..ItemEdit::default()
                },
            ),
            (
                "--clear-title --clear-note",
                ItemEdit {
                    title: PatchField::Null,
                    note: PatchField::Null,
                    ..ItemEdit::default()
                },
            ),
            (
                "--add-tag Rust,cli --add-tag ai --remove-tag=todo",
                ItemEdit {
                    add_tags: vec!["rust".into(), "cli".into(), "ai".into()],
                    remove_tags: vec!["todo".into()],
                    ..ItemEdit::default()
                },
            ),
        ];
        for (settings, edit) in cases {
            let expected = ItemCommand::Edit {
                id: "item-1".into(),
                edit,
            };
            let (command, _) = parse_vault(&format!("item edit item-1 {settings}"));
            assert_eq!(command, VaultCommand::Item(expected), "{settings:?}");
        }
    }

    #[test]
    fn rejects_ambiguous_or_incomplete_input() {
        for line in [
            "launch",
            "--nope",
            "show hide",
            "show show",
            "capture capture-screenshot",
            "capture screenshot",
            "--config",
            "--profile=",
            "hide=now",
            "show --url https://a.b",
            "toggle --use",
            "profile",
            "profile nope",
            "profile list vps",
            "profile list --use",
            "profile list --profile vps",
            "profile use",
            "profile rm a b",
            "profile test vps --token x",
            "profile add",
            "profile add vps",
            "profile add vps --token x",
            "profile add vps --bind 127.0.0.1:9",
            "profile add vps --url https://a.b --local",
            "profile add vps --url https://a.b --data-dir /srv",
            "profile add vps --url https://a.b --token x --token-env Y",
            "profile add vps --url https://a.b --token-stdin --auth-none",
            "profile add vps --url https://a.b --token --use",
            "profile add vps --url https://a.b --header-env x-key",
            "profile add vps --url",
            "profile add vps --local=yes",
            "profile add vps --local --bind localhost",
            "profile edit vps",
            "show --note",
            "capture --note=yes",
            "capture --model m",
            "profile list --note",
            "ai",
            "ai nope",
            "ai status extra",
            "ai status --model m",
            "ai enable --enable",
            "ai configure",
            "ai configure --enable --disable",
            "ai configure --protocol",
            "ai configure --protocol=",
            "ai enable --protocol gemini",
            "ai configure --api-key",
            "ai configure --api-key k --clear-api-key",
            "ai configure --token k",
            "ai configure --categories work",
            "ai configure --tags",
            "ai configure --tags rust --reset-tags",
            "ai configure --reset-categories",
            "ai configure --tag-threshold high",
            "ai enable --reset-tags",
            "ai configure --max-items 5",
            "garden",
            "garden nope",
            "garden run now",
            "garden run --reprocess",
            "garden run --apply=yes",
            "garden run --model m",
            "garden status --apply",
            "garden enable --max-items 5",
            "garden configure",
            "garden configure --apply",
            "garden configure --llm-plugin",
            "garden enable --llm-plugin llm-openai",
            "garden configure --max-items",
            "garden configure --max-items -1",
            "garden configure --protocol openai",
            "garden configure --api-key k --api-key-env K",
            "show --apply",
            "start --note",
            "collection",
            "collection nope",
            "collection list extra",
            "collection create",
            "collection create My list",
            "collection create list --smart",
            "collection rename list",
            "collection rename my list other",
            "collection rename list other --smart tag:rust",
            "collection delete",
            "collection add list",
            "collection remove list",
            "collection list --socket /s.sock",
            "trash",
            "trash nope",
            "trash list extra",
            "trash restore",
            "trash purge a b",
            "trash purge a --smart tag:rust",
            "plugins nope",
            "plugins --apply",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn skill_commands_choose_skills_targets_and_a_scope() {
        use SkillScope::{Project, User};
        use SkillTarget::{Agents, Claude, Codex, Cursor, Opencode, Path};
        let (vault, plugins) = (&VAULT_SKILL, &PLUGINS_SKILL);
        let place = |skills: &[&'static Skill], targets: &[SkillTarget], scope| SkillPlacement {
            skills: skills.to_vec(),
            targets: targets.to_vec(),
            scope,
        };
        let every_agent = [Claude, Codex, Cursor, Opencode, Agents];
        let mut cases = vec![
            ("skill".to_string(), SkillCommand::List, false),
            ("skill --json".to_string(), SkillCommand::List, true),
            ("skill list".to_string(), SkillCommand::List, false),
            ("skill ls --json".to_string(), SkillCommand::List, true),
            ("skill print".to_string(), SkillCommand::Print(vault), false),
            (
                "skill print mimir-plugins".to_string(),
                SkillCommand::Print(plugins),
                false,
            ),
        ];
        for (settings, placement, json) in [
            ("--claude", place(&[vault], &[Claude], User), false),
            ("--codex", place(&[vault], &[Codex], User), false),
            ("--cursor", place(&[vault], &[Cursor], User), false),
            ("--opencode", place(&[vault], &[Opencode], User), false),
            ("--agents", place(&[vault], &[Agents], User), false),
            (
                "mimir-plugins --path /skills --json",
                place(&[plugins], &[Path("/skills".into())], User),
                true,
            ),
            (
                "--all --claude --codex --cursor --opencode --agents --project",
                place(&[vault, plugins], &every_agent, Project),
                false,
            ),
            (
                "--project mimir --path=/skills --claude",
                place(&[vault], &[Path("/skills".into()), Claude], Project),
                false,
            ),
        ] {
            cases.push((
                format!("skill install {settings}"),
                SkillCommand::Install(placement.clone()),
                json,
            ));
            cases.push((
                format!("skill uninstall {settings}"),
                SkillCommand::Uninstall(placement),
                json,
            ));
        }
        for (line, command, json) in cases {
            assert_eq!(
                parse(&line),
                Ok(Invocation::Skill(SkillOptions { command, json })),
                "{line:?}"
            );
        }
    }

    #[test]
    fn rejects_incomplete_or_misplaced_skill_input() {
        for line in [
            "skill nope",
            "skill list extra",
            "skill list --claude",
            "skill --all",
            "skill print nope",
            "skill print mimir mimir-plugins",
            "skill print --json",
            "skill install",
            "skill install mimir",
            "skill install --all",
            "skill install --project",
            "skill install nope --claude",
            "skill install mimir mimir-plugins --claude",
            "skill install mimir --all --claude",
            "skill install --claude=yes",
            "skill install --path",
            "skill install --path --claude",
            "skill install --path /skills --project",
            "skill install --claude --nope",
            "skill install --claude --profile vps",
            "skill uninstall",
            "skill uninstall nope --claude",
            "skill uninstall --all --path /skills --project",
            "item list --claude",
            "item list --path /skills",
            "plugins --project",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn rejects_incomplete_plugin_facet_mcp_and_update_input() {
        for line in [
            "plugins list extra",
            "plugins enable",
            "plugins enable a b",
            "plugins disable --unset x",
            "plugins set",
            "plugins set p",
            "plugins set p model",
            "plugins set p =m",
            "plugins set p --unset",
            "plugins run",
            "plugins run p",
            "plugins run p go extra",
            "plugins run p go --input",
            "plugins run p go --input {nope",
            "plugins run p go --unset x",
            "plugins list --input 1",
            "plugins set p a=b --input 1",
            "facets extra",
            "update now",
            "update --check=yes",
            "update --socket /s.sock",
            "show --check",
            "facets --limit 5",
            "trash empty now",
            "trash empty --unset x",
            "mcp extra",
            "mcp --json",
            "mcp --socket /s.sock",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn rejects_incomplete_or_misplaced_item_input() {
        for line in [
            "item",
            "item nope",
            "item show",
            "item get a b",
            "item reprocess",
            "item delete",
            "item rm a b",
            "item list --limit",
            "item list --limit 0",
            "item list --limit 201",
            "item list --limit ten",
            "item list --limit -1",
            "item list --json=yes",
            "item list --collection",
            "item list --plugin p",
            "item show a --limit 5",
            "item show a --collection c",
            "item reprocess a --plugin",
            "item reprocess a --limit 5",
            "item delete a --hard=yes",
            "item show a --hard",
            "item list --hard",
            "collection delete a --json",
            "item add",
            "item add --note later",
            "item add --tag rust",
            "item add --text a --stdin",
            "item add --text a more",
            "item add --url https://a.dev more",
            "item add --stdin more",
            "item add --text",
            "item add --file",
            "item add --title t",
            "item add text --plugin p",
            "item edit",
            "item edit a",
            "item edit a b --title t",
            "item edit a --title t --clear-title",
            "item edit a --note n --clear-note",
            "item edit a --add-tag rust --remove-tag rust",
            "item edit a --tag rust",
            "item edit a --clear-title=yes",
            "item blob",
            "item blob a b c",
            "item blob a --json",
            "item blob a --out",
            "item reprocess --plugin p",
            "item reprocess a --query q",
            "item reprocess a --all",
            "item reprocess a --collection c",
            "item reprocess --query q --all",
            "item reprocess a b",
            "item reprocess --all --out x",
            "item list --stdin",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }
}
