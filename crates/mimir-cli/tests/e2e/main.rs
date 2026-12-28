#[cfg(unix)]
mod garden;
mod launcher;
#[cfg(unix)]
mod mcp;
mod profiles;
mod skill;
#[cfg(unix)]
mod update;
#[cfg(unix)]
mod vault;

#[cfg(unix)]
#[tokio::test]
#[ignore = "helper process launched by mimir-testkit/fixtures/managed-server.sh"]
async fn managed_server_process() {
    mimir_testkit::serve_managed_from_env().await;
}
