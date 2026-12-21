use std::process::ExitCode;
use std::sync::Arc;

use mimir_desktop::ai::commands::run_ai_command;
use mimir_desktop::cli::{
    Action, AiOptions, GardenOptions, Invocation, LaunchOptions, McpOptions, ProfileOptions, USAGE,
    VaultOptions, parse_args,
};
use mimir_desktop::error::{DesktopError, DesktopResult};
use mimir_desktop::garden::commands::run_garden_command;
use mimir_desktop::instance::{Wake, wake};
use mimir_desktop::mcp::run_mcp_command;
use mimir_desktop::palette::palette;
use mimir_desktop::plugins::ClientPlugins;
use mimir_desktop::profile::ProfileStore;
use mimir_desktop::profile::commands::run_profile_command;
use mimir_desktop::recall::recall;
use mimir_desktop::services::{
    CaptureDevices, InstantCapture, Services, WindowCommand, WindowRequests,
};
use mimir_desktop::ui::{self, LauncherSession};
use mimir_desktop::vault::run_vault_command;
use mimir_platform::{
    Clipboard, Notifier, SystemClipboard, SystemNotifier, SystemScreenshot, paths,
};
use tokio::runtime::{Builder, Runtime};
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn,mimir=info,mimir_desktop=info";
const MCP_WORKER_THREADS: usize = 2;

fn main() -> ExitCode {
    let invocation = match parse_args(std::env::args().skip(1)) {
        Ok(invocation) => invocation,
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if matches!(invocation, Invocation::Run(_)) {
        mimir_desktop::gpu::prefer_active_igpu();
    }

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .init();

    let outcome = match invocation {
        Invocation::Run(options) => run(options),
        Invocation::Profile(options) => manage_profiles(options),
        Invocation::Ai(options) => manage_ai(options),
        Invocation::Garden(options) => manage_garden(options),
        Invocation::Vault(options) => manage_vault(options),
        Invocation::Mcp(options) => serve_mcp(options),
        Invocation::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
    };

    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn client_runtime() -> DesktopResult<Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(DesktopError::Runtime)
}

fn manage_profiles(options: ProfileOptions) -> DesktopResult<()> {
    let report =
        client_runtime()?.block_on(run_profile_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_ai(options: AiOptions) -> DesktopResult<()> {
    let report =
        client_runtime()?.block_on(run_ai_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_garden(options: GardenOptions) -> DesktopResult<()> {
    let report =
        client_runtime()?.block_on(run_garden_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn manage_vault(options: VaultOptions) -> DesktopResult<()> {
    let report =
        client_runtime()?.block_on(run_vault_command(options, &mut std::io::stdin().lock()))?;
    println!("{report}");
    Ok(())
}

fn serve_mcp(options: McpOptions) -> DesktopResult<()> {
    Builder::new_multi_thread()
        .worker_threads(MCP_WORKER_THREADS)
        .enable_all()
        .build()
        .map_err(DesktopError::Runtime)?
        .block_on(run_mcp_command(options))
}

const fn instant_capture(action: Action) -> Option<InstantCapture> {
    match action {
        Action::Capture => Some(InstantCapture::Clipboard),
        Action::CaptureScreenshot => Some(InstantCapture::Screenshot),
        _ => None,
    }
}

const fn initial_window(action: Action) -> Option<WindowCommand> {
    match action {
        Action::Start | Action::Capture | Action::CaptureScreenshot => None,
        Action::CaptureWithNote => Some(WindowCommand::Capture),
        Action::CaptureScreenshotWithNote => Some(WindowCommand::CaptureScreenshot),
        Action::Toggle | Action::Show | Action::Hide | Action::Quit => Some(WindowCommand::Show),
    }
}

fn run(options: LaunchOptions) -> DesktopResult<()> {
    let instant = instant_capture(options.action);
    let outcome = launch(options);
    if let (Some(capture), Err(err)) = (instant, &outcome) {
        client_runtime()?
            .block_on(SystemNotifier.notify(capture.failure_title(), &err.to_string()));
    }
    outcome
}

fn launch(options: LaunchOptions) -> DesktopResult<()> {
    let socket = options
        .socket
        .unwrap_or_else(paths::default_ipc_socket_path);
    let wake_runtime = client_runtime()?;
    if wake_runtime.block_on(wake(&socket, options.action))? != Wake::LaunchRequired {
        return Ok(());
    }

    let profiles = ProfileStore::load(options.config, options.profile)?;
    let clipboard: Arc<dyn Clipboard> = Arc::new(SystemClipboard);
    let plugins = ClientPlugins::load(profiles.plugins());
    let startup_warning = plugins.startup_warning();
    let client_plugins = plugins.statuses();
    let (recall, recall_driver) = recall(Arc::clone(&clipboard), plugins.clone());
    let (palette, palette_driver) = palette(Arc::clone(&clipboard), plugins);
    let devices = CaptureDevices {
        clipboard,
        screenshots: Arc::new(SystemScreenshot),
        notifier: Arc::new(SystemNotifier),
    };
    let (requests, inbox) = WindowRequests::channel();
    let services = match Services::start(
        &socket,
        profiles,
        (recall.clone(), recall_driver),
        palette_driver,
        requests.clone(),
        devices,
    ) {
        Ok(services) => services,
        Err(err) => {
            let woken = wake_runtime.block_on(wake(&socket, options.action));
            return match woken {
                Ok(Wake::Delivered) => Ok(()),
                _ => Err(err),
            };
        }
    };

    if let Some(capture) = instant_capture(options.action) {
        services.save_instantly(capture);
    }
    let outcome = ui::run(LauncherSession {
        initial: initial_window(options.action),
        recall,
        palette,
        startup_warning,
        client_plugins,
        profiles: services.profiles(),
        sources: services.capture_sources(),
        requests,
        inbox,
        shutdown: services.shutdown_handle(),
    });
    services.join();
    outcome
}
