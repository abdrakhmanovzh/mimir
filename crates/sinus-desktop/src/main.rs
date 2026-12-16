use std::process::ExitCode;
use std::sync::Arc;

use sinus_desktop::cli::{Action, Invocation, LaunchOptions, USAGE, parse_args};
use sinus_desktop::error::{DesktopError, DesktopResult};
use sinus_desktop::instance::{Wake, wake};
use sinus_desktop::profile::ProfileStore;
use sinus_desktop::recall::recall;
use sinus_desktop::services::{Services, WindowCommand, WindowRequests};
use sinus_desktop::ui::{self, LauncherSession};
use sinus_platform::{Clipboard, SystemClipboard, SystemScreenshot, paths};
use tokio::runtime::Builder;
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "warn,sinus=info,sinus_desktop=info";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)),
        )
        .init();

    let options = match parse_args(std::env::args().skip(1)) {
        Ok(Invocation::Run(options)) => options,
        Ok(Invocation::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("error: {err}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: LaunchOptions) -> DesktopResult<()> {
    let socket = options
        .socket
        .unwrap_or_else(paths::default_ipc_socket_path);
    let wake_runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(DesktopError::Runtime)?;
    if wake_runtime.block_on(wake(&socket, options.action))? != Wake::LaunchRequired {
        return Ok(());
    }

    let profiles = ProfileStore::load(options.config, options.profile)?;
    let clipboard: Arc<dyn Clipboard> = Arc::new(SystemClipboard);
    let (handle, driver) = recall(Arc::clone(&clipboard));
    let (requests, inbox) = WindowRequests::channel();
    let services = match Services::start(&socket, profiles, driver, requests.clone()) {
        Ok(services) => services,
        Err(err) => {
            let woken = wake_runtime.block_on(wake(&socket, options.action));
            return match woken {
                Ok(Wake::Delivered) => Ok(()),
                _ => Err(err),
            };
        }
    };

    let outcome = ui::run(LauncherSession {
        initial: match options.action {
            Action::Capture => WindowCommand::Capture,
            Action::CaptureScreenshot => WindowCommand::CaptureScreenshot,
            Action::Toggle | Action::Show | Action::Hide | Action::Quit => WindowCommand::Show,
        },
        recall: handle,
        profiles: services.profiles(),
        sources: services.capture_sources(clipboard, Arc::new(SystemScreenshot)),
        requests,
        inbox,
        shutdown: services.shutdown_handle(),
    });
    services.join();
    outcome
}
