use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use mimir_cli::ai::commands::run_ai_command;
use mimir_cli::cli::{
    AiOptions, GardenOptions, Invocation, LaunchOptions, McpOptions, ProfileOptions, SkillOptions,
    USAGE, UpdateOptions, VaultOptions, parse_args,
};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::garden::commands::run_garden_command;
use mimir_cli::instance::{Wake, wake};
use mimir_cli::mcp::run_mcp_command;
use mimir_cli::profile::commands::run_profile_command;
use mimir_cli::skill::run_skill_command;
use mimir_cli::update::run_update_command;
use mimir_cli::vault::run_vault_command;
use mimir_platform::paths;
use tokio::runtime::{Builder, Runtime};
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn,mimir=info,mimir_cli=info";
const MCP_WORKER_THREADS: usize = 2;
const DESKTOP_BIN_ENV: &str = "MIMIR_DESKTOP_BIN";
const DESKTOP_BIN: &str = "mimir-desktop";

fn main() -> ExitCode {
    let invocation = match parse_args(std::env::args().skip(1)) {
        Ok(invocation) => invocation,
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .init();

    let outcome = match invocation {
        Invocation::Run(options) => launch(&options),
        Invocation::Profile(options) => manage_profiles(options).map(|()| ExitCode::SUCCESS),
        Invocation::Ai(options) => manage_ai(options).map(|()| ExitCode::SUCCESS),
        Invocation::Garden(options) => manage_garden(options).map(|()| ExitCode::SUCCESS),
        Invocation::Vault(options) => manage_vault(options).map(|()| ExitCode::SUCCESS),
        Invocation::Mcp(options) => serve_mcp(options).map(|()| ExitCode::SUCCESS),
        Invocation::Skill(options) => manage_skills(options).map(|()| ExitCode::SUCCESS),
        Invocation::Update(options) => update(options).map(|()| ExitCode::SUCCESS),
        Invocation::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
    };

    outcome.unwrap_or_else(|err| {
        eprintln!("error: {err}");
        ExitCode::FAILURE
    })
}

fn client_runtime() -> MimirResult<Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(MimirError::Runtime)
}

fn manage_profiles(options: ProfileOptions) -> MimirResult<()> {
    let report =
        client_runtime()?.block_on(run_profile_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_ai(options: AiOptions) -> MimirResult<()> {
    let report =
        client_runtime()?.block_on(run_ai_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_garden(options: GardenOptions) -> MimirResult<()> {
    let report =
        client_runtime()?.block_on(run_garden_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_vault(options: VaultOptions) -> MimirResult<()> {
    let report =
        client_runtime()?.block_on(run_vault_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn update(options: UpdateOptions) -> MimirResult<()> {
    let report = client_runtime()?.block_on(run_update_command(options))?;
    println!("{report}");
    Ok(())
}

fn serve_mcp(options: McpOptions) -> MimirResult<()> {
    Builder::new_multi_thread()
        .worker_threads(MCP_WORKER_THREADS)
        .enable_all()
        .build()
        .map_err(MimirError::Runtime)?
        .block_on(run_mcp_command(options))
}

fn manage_skills(options: SkillOptions) -> MimirResult<()> {
    let mut report = run_skill_command(options)?;
    if !report.ends_with('\n') {
        report.push('\n');
    }
    match io::stdout().lock().write_all(report.as_bytes()) {
        Err(err) if err.kind() != io::ErrorKind::BrokenPipe => Err(MimirError::Output(err)),
        _ => Ok(()),
    }
}

fn launch(options: &LaunchOptions) -> MimirResult<ExitCode> {
    let socket = options
        .socket
        .clone()
        .unwrap_or_else(paths::default_ipc_socket_path);
    if client_runtime()?.block_on(wake(&socket, options.action))? != Wake::LaunchRequired {
        return Ok(ExitCode::SUCCESS);
    }
    let desktop = desktop_bin();
    let mut command = Command::new(&desktop);
    command.args(options.to_args());
    hand_over(command).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => MimirError::DesktopMissing,
        _ => MimirError::DesktopLaunch {
            path: desktop,
            source,
        },
    })
}

fn desktop_bin() -> PathBuf {
    if let Some(bin) = std::env::var_os(DESKTOP_BIN_ENV).filter(|bin| !bin.is_empty()) {
        return bin.into();
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            Some(
                exe.parent()?
                    .join(DESKTOP_BIN)
                    .with_extension(std::env::consts::EXE_EXTENSION),
            )
        })
        .filter(|sibling| sibling.is_file())
        .unwrap_or_else(|| DESKTOP_BIN.into())
}

#[cfg(unix)]
fn hand_over(mut command: Command) -> io::Result<ExitCode> {
    use std::os::unix::process::CommandExt;

    Err(command.exec())
}

#[cfg(not(unix))]
fn hand_over(mut command: Command) -> io::Result<ExitCode> {
    let status = command.status()?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}
