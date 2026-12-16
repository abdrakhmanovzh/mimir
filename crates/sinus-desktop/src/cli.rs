use std::net::SocketAddr;
use std::path::PathBuf;

use sinus_platform::RemoteAuth;

pub const USAGE: &str = "Usage: sinus [command] [options]

Commands:
  toggle             Show the launcher, or hide it when it is visible
  show               Show the launcher (default)
  hide               Hide the launcher and keep it running
  capture            Save the clipboard, a link, or a note
  capture-screenshot Select a screen region and save it
  quit               Stop the launcher and the server it manages
  profile            Manage the servers Sinus connects to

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

Options:
  --config <path>    Use this desktop config file
  --profile <name>   Use this profile instead of the configured one
  --socket <path>    Use this IPC socket
  -h, --help         Print this help";

const LAUNCH_FLAGS: [&str; 3] = ["--config", "--profile", "--socket"];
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Action {
    Toggle,
    #[default]
    Show,
    Hide,
    Capture,
    CaptureScreenshot,
    Quit,
}

impl Action {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "toggle" => Some(Self::Toggle),
            "show" => Some(Self::Show),
            "hide" => Some(Self::Hide),
            "capture" => Some(Self::Capture),
            "capture-screenshot" => Some(Self::CaptureScreenshot),
            "quit" => Some(Self::Quit),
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    Help,
    Run(LaunchOptions),
    Profile(ProfileOptions),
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
                .filter(|value| !value.is_empty());
            parsed.set_value(flag, value)?;
        }
        parsed.flags.push(flag.to_string());
    }

    match parsed.words.split_first() {
        Some((command, rest)) if command == "profile" => {
            let rest = rest.to_vec();
            parsed.into_profile_options(&rest).map(Invocation::Profile)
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
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn set_value(&mut self, flag: &str, value: Option<String>) -> Result<(), String> {
        let is_known = LAUNCH_FLAGS.contains(&flag) || PROFILE_SETTING_FLAGS.contains(&flag);
        if !is_known {
            return Err(format!("unknown argument: {flag}"));
        }
        let value = value.ok_or_else(|| format!("missing value for {flag}"))?;
        match flag {
            "--config" => self.config = Some(value.into()),
            "--profile" => self.profile = Some(value),
            "--socket" => self.socket = Some(value.into()),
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
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }
}
