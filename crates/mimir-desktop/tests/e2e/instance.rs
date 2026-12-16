use mimir_desktop::cli::Action;
use mimir_desktop::error::DesktopError;
use mimir_desktop::instance::{Wake, wake};
use mimir_desktop::profile::ProfileStore;
use mimir_desktop::services::WindowCommand;

use crate::common::{Launched, idle_devices, launch};

const ROUTES: [(Action, WindowCommand, Wake); 6] = [
    (Action::Toggle, WindowCommand::Toggle, Wake::LaunchRequired),
    (Action::Show, WindowCommand::Show, Wake::LaunchRequired),
    (
        Action::CaptureWithNote,
        WindowCommand::Capture,
        Wake::LaunchRequired,
    ),
    (
        Action::CaptureScreenshotWithNote,
        WindowCommand::CaptureScreenshot,
        Wake::LaunchRequired,
    ),
    (Action::Hide, WindowCommand::Hide, Wake::NothingRunning),
    (Action::Quit, WindowCommand::Quit, Wake::NothingRunning),
];

#[test]
fn running_instance_receives_commands_until_its_services_stop() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("mimir.sock");
    let config = dir.path().join("desktop.toml");
    std::fs::write(
        &config,
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"http://127.0.0.1:9/\"\n",
    )
    .unwrap();
    let profiles = ProfileStore::load(Some(config), None).unwrap();
    let Launched {
        services,
        windows: mut inbox,
        ..
    } = launch(&socket, profiles, idle_devices());
    let runtime = tokio::runtime::Runtime::new().unwrap();

    runtime.block_on(async {
        for (action, expected, _) in ROUTES {
            let (woken, received) = tokio::join!(wake(&socket, action), async {
                let request = inbox.recv().await.unwrap();
                let command = request.command;
                request.complete(Ok(()));
                command
            });
            assert_eq!(woken.unwrap(), Wake::Delivered, "{action:?}");
            assert_eq!(received, expected, "{action:?}");
        }

        let started = wake(&socket, Action::Start).await.unwrap();
        assert_eq!(started, Wake::Delivered);
        assert!(inbox.try_recv().is_err(), "start reached the window");

        let (rejected, ()) = tokio::join!(wake(&socket, Action::Show), async {
            let request = inbox.recv().await.unwrap();
            request.complete(Err("no display".to_string()));
        });
        assert!(
            matches!(rejected, Err(DesktopError::Rejected(message)) if message == "no display")
        );
    });

    services.join();
    runtime.block_on(async {
        for (action, _, expected) in ROUTES {
            assert_eq!(wake(&socket, action).await.unwrap(), expected, "{action:?}");
        }
        let started = wake(&socket, Action::Start).await.unwrap();
        assert_eq!(started, Wake::LaunchRequired);
    });
}
