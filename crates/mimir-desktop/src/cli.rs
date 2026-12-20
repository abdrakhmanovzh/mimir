use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use mimir_platform::{DEFAULT_AI_CATEGORIES, DEFAULT_AI_TAGS, RemoteAuth, normalize_labels};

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
  ai                 Set up the System 1 classifier on the local server
  garden             Let a System 2 model improve your tags and collections
  collection         Create collections and choose what is in them
  item               List, search, inspect, reprocess, or delete items
  trash              Restore deleted items or remove them for good
  plugins            List the plugins of the server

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
  --categories <list>            Categories to choose from, e.g. engineering,research,other
  --reset-categories             Go back to the default categories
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
  item list [query]              List items, newest first (aliases: ls, search)
  item show <item-id>            Show an item with its blobs and enrichments (alias: get)
  item reprocess <item-id>       Run the plugins on an item again
  item delete <item-id>          Move an item to the trash (alias: rm)

Item settings:
  --collection <collection>      Only list items in this collection (item list)
  --limit <1..200>               How many items to list (item list), default 20
  --plugin <plugin-id>           Run only this plugin again (item reprocess)
  --json                         Print JSON instead (item list, show, reprocess)

Trash commands:
  trash list                     List deleted items, most recently deleted first (alias: ls)
  trash restore <item-id>        Put a deleted item back
  trash purge <item-id>          Delete an item in the trash permanently

Options:
  --note             Open the form to add a note before saving (capture commands)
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

const AI_FLAGS: [&str; 2] = ["--config", "--socket"];
const AI_SETTING_FLAGS: [&str; 16] = [
    "--config",
    "--socket",
    "--enable",
    "--disable",
    "--protocol",
    "--url",
    "--model",
    "--api-key",
    "--api-key-stdin",
    "--api-key-env",
    "--clear-api-key",
    "--categories",
    "--reset-categories",
    "--tags",
    "--reset-tags",
    "--tag-threshold",
];

const GARDEN_FLAGS: [&str; 2] = ["--config", "--socket"];
const GARDEN_RUN_FLAGS: [&str; 4] = ["--config", "--socket", "--apply", "--reprocess"];
const GARDEN_SETTING_FLAGS: [&str; 11] = [
    "--config",
    "--socket",
    "--enable",
    "--disable",
    "--url",
    "--model",
    "--api-key",
    "--api-key-stdin",
    "--api-key-env",
    "--clear-api-key",
    "--max-items",
];

const VAULT_FLAGS: [&str; 2] = ["--config", "--profile"];
const COLLECTION_CREATE_FLAGS: [&str; 3] = ["--config", "--profile", "--smart"];
const ITEM_LIST_FLAGS: [&str; 5] = ["--config", "--profile", "--collection", "--limit", "--json"];
const ITEM_SHOW_FLAGS: [&str; 3] = ["--config", "--profile", "--json"];
const ITEM_REPROCESS_FLAGS: [&str; 4] = ["--config", "--profile", "--plugin", "--json"];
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchOptions {
    pub action: Action,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
    pub socket: Option<PathBuf>,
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
    pub categories: Option<Vec<String>>,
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
    pub socket: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GardenChange {
    pub enabled: Option<bool>,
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
    pub socket: Option<PathBuf>,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemCommand {
    List {
        query: Option<String>,
        collection: Option<String>,
        limit: u32,
        json: bool,
    },
    Show {
        id: String,
        json: bool,
    },
    Reprocess {
        id: String,
        plugin_id: Option<String>,
        json: bool,
    },
    Delete(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultCommand {
    Collection(CollectionCommand),
    Item(ItemCommand),
    Trash(TrashCommand),
    Plugins,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultOptions {
    pub command: VaultCommand,
    pub config: Option<PathBuf>,
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Invocation {
    Help,
    Run(LaunchOptions),
    Profile(ProfileOptions),
    Ai(AiOptions),
    Garden(GardenOptions),
    Vault(VaultOptions),
}

#[derive(Default)]
struct GardenArguments {
    max_items: Option<u32>,
    applies: bool,
    reprocesses: bool,
}

#[derive(Default)]
struct ItemArguments {
    collection: Option<String>,
    limit: Option<u32>,
    plugin_id: Option<String>,
    json: bool,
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
                .filter(|value| flag == "--tags" || !value.is_empty());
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
        Some((command, rest))
            if matches!(
                command.as_str(),
                "collection" | "item" | "trash" | "plugins"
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
            "--note" => self.has_note = true,
            "--apply" => self.garden.applies = true,
            "--reprocess" => self.garden.reprocesses = true,
            "--json" => self.item.json = true,
            "--enable" => self.set_enabled(true)?,
            "--disable" => self.set_enabled(false)?,
            "--api-key-stdin" => self.set_api_key(ApiKeySource::Stdin)?,
            "--clear-api-key" => self.set_api_key(ApiKeySource::Clear)?,
            "--reset-categories" => self.set_categories(normalize_labels(DEFAULT_AI_CATEGORIES))?,
            "--reset-tags" => self.set_tags(normalize_labels(DEFAULT_AI_TAGS))?,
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
            ITEM_REPROCESS_FLAGS.as_slice(),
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
            "--categories" => self.set_categories(normalize_labels(value.split(',')))?,
            "--tags" => self.set_tags(normalize_labels(value.split(',')))?,
            "--tag-threshold" => {
                let threshold = value
                    .parse()
                    .map_err(|_| format!("{value:?} is not a number from 0 to 1, e.g. 0.85"))?;
                self.ai.tag_threshold = Some(threshold);
            }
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

    fn set_categories(&mut self, categories: Vec<String>) -> Result<(), String> {
        if self.ai.categories.replace(categories).is_some() {
            return Err("pass either --categories or --reset-categories once".to_string());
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
            socket: self.socket,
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
            socket: self.socket,
        })
    }

    fn into_vault_options(self, command: &str, words: &[String]) -> Result<VaultOptions, String> {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        self.allow_flags(match (command, words.first()) {
            ("collection", Some(&"create")) => &COLLECTION_CREATE_FLAGS,
            ("item", Some(&("list" | "ls" | "search"))) => &ITEM_LIST_FLAGS,
            ("item", Some(&("show" | "get"))) => &ITEM_SHOW_FLAGS,
            ("item", Some(&"reprocess")) => &ITEM_REPROCESS_FLAGS,
            _ => &VAULT_FLAGS,
        })?;
        let command = match command {
            "collection" => VaultCommand::Collection(collection_command(&words, self.smart_query)?),
            "item" => VaultCommand::Item(item_command(&words, self.item)?),
            "trash" => VaultCommand::Trash(trash_command(&words)?),
            _ => match words.as_slice() {
                [] | ["list" | "ls"] => VaultCommand::Plugins,
                ["list" | "ls", extra, ..] => return Err(format!("unexpected argument: {extra}")),
                [other, ..] => return Err(format!("unknown plugins command: {other}")),
            },
        };
        Ok(VaultOptions {
            command,
            config: self.config,
            profile: self.profile,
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
    let ItemArguments {
        collection,
        limit,
        plugin_id,
        json,
    } = settings;
    Ok(match *words {
        ["list" | "ls" | "search", ref query @ ..] => {
            let query = query.join(" ").trim().to_string();
            ItemCommand::List {
                query: (!query.is_empty()).then_some(query),
                collection,
                limit: limit.unwrap_or(DEFAULT_ITEM_LIMIT),
                json,
            }
        }
        ["show" | "get", id] => ItemCommand::Show {
            id: id.to_string(),
            json,
        },
        ["reprocess", id] => ItemCommand::Reprocess {
            id: id.to_string(),
            plugin_id,
            json,
        },
        ["delete" | "rm", id] => ItemCommand::Delete(id.to_string()),
        [command @ ("show" | "get" | "reprocess" | "delete" | "rm")] => {
            return Err(format!("item {command} needs an item ID"));
        }
        ["show" | "get" | "reprocess" | "delete" | "rm", .., extra] => {
            return Err(format!("unexpected argument: {extra}"));
        }
        [other, ..] => return Err(format!("unknown item command: {other}")),
        [] => return Err("item needs a command: list, show, reprocess, or delete".to_string()),
    })
}

fn trash_command(words: &[&str]) -> Result<TrashCommand, String> {
    Ok(match *words {
        ["list" | "ls"] => TrashCommand::List,
        ["restore", item_id] => TrashCommand::Restore(item_id.to_string()),
        ["purge", item_id] => TrashCommand::Purge(item_id.to_string()),
        [command @ ("restore" | "purge")] => {
            return Err(format!("trash {command} needs an item ID"));
        }
        ["list" | "ls" | "restore" | "purge", .., extra] => {
            return Err(format!("unexpected argument: {extra}"));
        }
        [other, ..] => return Err(format!("unknown trash command: {other}")),
        [] => return Err("trash needs a command: list, restore, or purge".to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
                "configure --enable --protocol in-house-v2 --url http://a.b/v1 --model m --api-key=--k --categories Work,,other --tags=Rust,ai,rust --tag-threshold 0.85",
                AiCommand::Configure(AiChange {
                    enabled: Some(true),
                    protocol: Some("in-house-v2".into()),
                    base_url: Some("http://a.b/v1".into()),
                    model: Some("m".into()),
                    api_key: Some(ApiKeySource::Given("--k".into())),
                    categories: Some(vec!["work".into(), "other".into()]),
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
                "configure --reset-categories --reset-tags",
                AiCommand::Configure(AiChange {
                    categories: Some(normalize_labels(DEFAULT_AI_CATEGORIES)),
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
                socket: Some("/s.sock".into()),
            };
            assert_eq!(
                parse(&format!("--config /d.toml ai {line} --socket=/s.sock")),
                Ok(Invocation::Ai(expected)),
                "{line:?}"
            );
        }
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
                    base_url: Some("http://a.b/v1".into()),
                    model: Some("m".into()),
                    api_key: Some(ApiKeySource::Env("KEY".into())),
                    max_items: Some(12),
                }),
            ),
            ("run", run(false, false)),
            ("run --apply", run(true, false)),
            ("run --reprocess --apply", run(true, true)),
        ];
        for (line, command) in cases {
            let expected = GardenOptions {
                command,
                config: Some("/d.toml".into()),
                socket: Some("/s.sock".into()),
            };
            assert_eq!(
                parse(&format!("--config /d.toml garden {line} --socket=/s.sock")),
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
            ("plugins", VaultCommand::Plugins),
            ("plugins list", VaultCommand::Plugins),
        ];
        for (line, command) in cases {
            assert_eq!(parse_vault(line), command, "{line:?}");
        }
    }

    fn parse_vault(line: &str) -> VaultCommand {
        let parsed = parse(&format!("--config /d.toml {line} --profile=vps"));
        let Ok(Invocation::Vault(options)) = parsed else {
            panic!("{line:?}: {parsed:?}");
        };
        assert_eq!(options.config, Some("/d.toml".into()), "{line:?}");
        assert_eq!(options.profile, Some("vps".into()), "{line:?}");
        options.command
    }

    #[test]
    fn item_commands_accept_aliases_and_their_settings() {
        let list = |query: Option<&str>, collection: Option<&str>, limit, json| {
            VaultCommand::Item(ItemCommand::List {
                query: query.map(str::to_string),
                collection: collection.map(str::to_string),
                limit,
                json,
            })
        };
        let show = |json| {
            VaultCommand::Item(ItemCommand::Show {
                id: "item-1".into(),
                json,
            })
        };
        let reprocess = |plugin_id: Option<&str>, json| {
            VaultCommand::Item(ItemCommand::Reprocess {
                id: "item-1".into(),
                plugin_id: plugin_id.map(str::to_string),
                json,
            })
        };
        let cases = [
            ("item list", list(None, None, 20, false)),
            ("item ls --limit 200", list(None, None, 200, false)),
            (
                "item search tag:rust kind:article --collection=Kitchen --limit=5 --json",
                list(Some("tag:rust kind:article"), Some("Kitchen"), 5, true),
            ),
            ("item show item-1", show(false)),
            ("item get item-1 --json", show(true)),
            ("item reprocess item-1", reprocess(None, false)),
            (
                "item reprocess item-1 --plugin extractor-web --json",
                reprocess(Some("extractor-web"), true),
            ),
            (
                "item delete item-1",
                VaultCommand::Item(ItemCommand::Delete("item-1".into())),
            ),
            (
                "item rm item-1",
                VaultCommand::Item(ItemCommand::Delete("item-1".into())),
            ),
        ];
        for (line, command) in cases {
            assert_eq!(parse_vault(line), command, "{line:?}");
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
            "ai configure --categories=",
            "ai configure --tags",
            "ai configure --tags rust --reset-tags",
            "ai configure --categories work --reset-categories",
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
    fn rejects_incomplete_or_misplaced_item_input() {
        for line in [
            "plugins --json",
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
            "item delete a --json",
            "collection list --json",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }
}
