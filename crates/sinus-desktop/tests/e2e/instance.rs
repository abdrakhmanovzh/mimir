use std::sync::Arc;

use sinus_desktop::cli::Action;
use sinus_desktop::error::DesktopError;
use sinus_desktop::instance::{Wake, wake};
use sinus_desktop::palette::palette;
use sinus_desktop::plugins::ClientPlugins;
use sinus_desktop::profile::ProfileStore;
use sinus_desktop::recall::recall;
use sinus_desktop::services::{Services, WindowCommand, WindowRequests};

use crate::common::FakeClipboard;

const ROUTES: [(Action, WindowCommand, Wake); 6] = [
    (Action::Toggle, WindowCommand::Toggle, Wake::LaunchRequired),
    (Action::Show, WindowCommand::Show, Wake::LaunchRequired),
    (
        Action::Capture,
        WindowCommand::Capture,
        Wake::LaunchRequired,
    ),
    (
        Action::CaptureScreenshot,
        WindowCommand::CaptureScreenshot,
        Wake::LaunchRequired,
    ),
    (Action::Hide, WindowCommand::Hide, Wake::NothingRunning),
    (Action::Quit, WindowCommand::Quit, Wake::NothingRunning),
];

#[test]
fn running_instance_receives_commands_until_its_services_stop() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("sinus.sock");
    let config = dir.path().join("desktop.toml");
    std::fs::write(
        &config,
        "[profiles.local]\nmode = \"remote\"\nbase_url = \"http://127.0.0.1:9/\"\n",
    )
    .unwrap();
    let profiles = ProfileStore::load(Some(config), None).unwrap();
    let clipboard = Arc::new(FakeClipboard::default());
    let (_recall, recall) = recall(Arc::clone(&clipboard) as _, ClientPlugins::default());
    let (_palette, palette) = palette(clipboard, ClientPlugins::default());
    let (requests, mut inbox) = WindowRequests::channel();
    let services =
        Services::start_without_tray(&socket, profiles, recall, palette, requests).unwrap();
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
    });
}
