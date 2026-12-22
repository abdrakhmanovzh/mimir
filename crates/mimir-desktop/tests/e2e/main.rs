mod actions;
#[cfg(unix)]
mod ai;
mod capture;
mod collections;
mod common;
#[cfg(unix)]
mod garden;
mod instance;
mod instant;
mod plugins;
mod preview;
mod profiles;
mod recall;

#[cfg(unix)]
#[tokio::test]
#[ignore = "helper process launched by mimir-testkit/fixtures/managed-server.sh"]
async fn managed_server_process() {
    mimir_testkit::serve_managed_from_env().await;
}
