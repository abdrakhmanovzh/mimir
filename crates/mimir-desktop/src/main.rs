use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mimir_cli::cli::{Action, Invocation, LaunchOptions, parse_args};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::instance::{Wake, wake};
use mimir_cli::profile::ProfileStore;
use mimir_desktop::palette::palette;
use mimir_desktop::platform::{RuneClipboard, RuneNotifier};
use mimir_desktop::plugins::ClientPlugins;
use mimir_desktop::recall::recall;
use mimir_desktop::services::{
    CaptureDevices, InstantCapture, Services, WindowCommand, WindowRequests,
};
use mimir_desktop::ui::{self, LauncherSession};
use mimir_platform::{Clipboard, Notifier, SystemScreenshot, Updater, paths};
use tokio::runtime::{Builder, Runtime};
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn,mimir_desktop=info,mimir_cli=info";
const PREVIEW_COMMAND: &str = "preview";
const USAGE: &str = "Usage: mimir-desktop [command] [options]

Runs the Mimir desktop app. Use mimir for every other command.

Commands:
  start              Start the launcher in the background without showing it
  toggle             Show or focus the launcher, or hide it when it is focused
  show               Show the launcher (default)
  hide               Hide the launcher and keep it running
  capture            Save the clipboard in the background
  capture-screenshot Select a screen region and save it in the background
  quit               Stop the launcher and the server it manages
  preview            Render sample scenes headlessly, e.g.
                     preview --snap out.png --scene browse [--theme dark]

Options:
  --note             Open the form to add a note before saving (capture commands)
  --config <path>    Use this desktop config file
  --profile <name>   Use this profile instead of the configured one
  --socket <path>    Use this IPC socket
  -h, --help         Print this help";

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments
        .next_if(|argument| argument == PREVIEW_COMMAND)
        .is_some()
    {
        return match ui::preview(arguments.collect()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let options = match parse_args(arguments) {
        Ok(Invocation::Run(options)) => options,
        Ok(Invocation::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(_) => {
            eprintln!(
                "error: mimir-desktop only runs the launcher; run this command with mimir\n\n{USAGE}"
            );
            return ExitCode::from(2);
        }
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    mimir_desktop::gpu::prefer_active_igpu();

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .init();

    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn client_runtime() -> MimirResult<Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(MimirError::Runtime)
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

fn run(options: LaunchOptions) -> MimirResult<()> {
    let instant = instant_capture(options.action);
    let outcome = launch(options);
    if let (Some(capture), Err(err)) = (instant, &outcome) {
        client_runtime()?.block_on(RuneNotifier.notify(capture.failure_title(), &err.to_string()));
    }
    outcome
}

fn launch(options: LaunchOptions) -> MimirResult<()> {
    let relaunch = LaunchOptions {
        action: Action::Show,
        ..options.clone()
    };
    let socket = options
        .socket
        .unwrap_or_else(paths::default_ipc_socket_path);
    let wake_runtime = client_runtime()?;
    if wake_runtime.block_on(wake(&socket, options.action))? != Wake::LaunchRequired {
        return Ok(());
    }

    let profiles = ProfileStore::load(options.config, options.profile)?;
    let clipboard: Arc<dyn Clipboard> = Arc::new(RuneClipboard);
    let plugins = ClientPlugins::load(profiles.plugins());
    let startup_warning = plugins.startup_warning();
    let client_plugins = plugins.statuses();
    let (recall, recall_driver) = recall(Arc::clone(&clipboard), plugins.clone());
    let (palette, palette_driver) = palette(Arc::clone(&clipboard), plugins);
    let devices = CaptureDevices {
        clipboard,
        screenshots: Arc::new(SystemScreenshot),
        notifier: Arc::new(RuneNotifier),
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
    let restarts = Arc::new(AtomicBool::new(false));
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
        restarts: Arc::clone(&restarts),
        runtime: services.runtime(),
    });
    services.join();
    if restarts.load(Ordering::Relaxed) {
        Updater::from_env()?.launch_desktop(relaunch.to_args())?;
    }
    outcome
}
