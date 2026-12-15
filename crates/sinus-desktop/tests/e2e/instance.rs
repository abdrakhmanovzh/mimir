use sinus_client_sdk::SinusClient;
use sinus_desktop::cli::Action;
use sinus_desktop::error::DesktopError;
use sinus_desktop::instance::{Wake, wake};
use sinus_desktop::profile::ServerTarget;
use sinus_desktop::recall::recall;
use sinus_desktop::services::{Services, WindowCommand, WindowRequests};
use sinus_platform::{IpcCommand, IpcResponse, send_command};
use std::time::Duration;

const ROUTES: [(Action, WindowCommand, Wake); 4] = [
    (Action::Toggle, WindowCommand::Toggle, Wake::LaunchRequired),
    (Action::Show, WindowCommand::Show, Wake::LaunchRequired),
    (Action::Hide, WindowCommand::Hide, Wake::NothingRunning),
    (Action::Quit, WindowCommand::Quit, Wake::NothingRunning),
];

#[test]
fn running_instance_receives_commands_until_its_services_stop() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("sinus.sock");
    let client = SinusClient::from_url("http://127.0.0.1:9/").unwrap();
    let (_recall, driver) = recall();
    let (requests, mut inbox) = WindowRequests::channel();
    let services =
        Services::start(&socket, ServerTarget::Remote(client), driver, requests).unwrap();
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

        let capture = send_command(&socket, IpcCommand::Capture, Duration::from_secs(2)).await;
        assert!(matches!(capture, Ok(IpcResponse::Error { .. })));
    });

    services.join();
    runtime.block_on(async {
        for (action, _, expected) in ROUTES {
            assert_eq!(wake(&socket, action).await.unwrap(), expected, "{action:?}");
        }
    });
}
