use std::path::PathBuf;

pub const USAGE: &str = "Usage: sinus [command] [options]

Commands:
  toggle             Show the launcher, or hide it when it is visible
  show               Show the launcher (default)
  hide               Hide the launcher and keep it running
  capture            Save the clipboard, a link, or a note
  capture-screenshot Select a screen region and save it
  quit               Stop the launcher and the server it manages

Options:
  --config <path>    Use this desktop config file
  --profile <name>   Use this profile instead of the configured one
  --socket <path>    Use this IPC socket
  -h, --help         Print this help";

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
pub enum Invocation {
    Help,
    Run(LaunchOptions),
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let mut options = LaunchOptions::default();
    let mut action = None;

    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("missing value for {flag}"))
        };

        match flag {
            "--config" => options.config = Some(PathBuf::from(value()?)),
            "--profile" => options.profile = Some(value()?),
            "--socket" => options.socket = Some(PathBuf::from(value()?)),
            "--help" | "-h" => return Ok(Invocation::Help),
            other => {
                let parsed =
                    Action::parse(other).ok_or_else(|| format!("unknown argument: {arg}"))?;
                if action.replace(parsed).is_some() {
                    return Err(format!("only one command is allowed, got extra {other:?}"));
                }
            }
        }
    }

    options.action = action.unwrap_or_default();
    Ok(Invocation::Run(options))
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
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }
}
