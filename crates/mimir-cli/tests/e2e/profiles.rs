use std::path::Path;

use mimir_cli::cli::{Invocation, parse_args};
use mimir_cli::error::{MimirError, MimirResult};
use mimir_cli::profile::commands::run_profile_command;
use mimir_testkit::LiveServer;

const TOKEN: &str = "s3cret-token";

async fn mimir(config: &Path, socket: &Path, command: &str, input: &str) -> MimirResult<String> {
    let line = format!(
        "profile {command} --config {} --socket {}",
        config.display(),
        socket.display()
    );
    match parse_args(line.split(' ').map(str::to_string)) {
        Ok(Invocation::Profile(options)) => {
            run_profile_command(options, &mut input.as_bytes()).await
        }
        parsed => panic!("{command:?} is not a profile command: {parsed:?}"),
    }
}

#[tokio::test]
async fn cli_manages_profiles_without_hand_editing_the_config() {
    let vault = LiveServer::start_with_token(TOKEN).await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("desktop.toml");
    let socket = dir.path().join("ipc.sock");
    let run = async |command: &str, input: &str| mimir(&config, &socket, command, input).await;
    let url = vault.url.trim_end_matches('/');

    assert!(run("list", "").await.is_err(), "missing config is reported");
    let add = format!("add vault --url {url} --token-stdin --use");
    assert!(matches!(
        run(&add, "\n").await,
        Err(MimirError::SecretInput(_))
    ));
    run(&add, &format!(" {TOKEN} \n")).await.unwrap();
    let duplicate = run(&add, TOKEN).await.unwrap_err().to_string();
    assert!(duplicate.contains("profile edit vault"), "{duplicate}");
    let tested = run("test", "").await.unwrap();
    assert_eq!(
        tested,
        format!(
            "ok: vault ({url}) — mimir-server {}, auth=auth-token, actor=local",
            env!("CARGO_PKG_VERSION")
        )
    );

    run("edit vault --token wrong", "").await.unwrap();
    for command in ["test vault", "edit vault --auth-none", "test vault"] {
        let outcome = run(command, "").await;
        if command.starts_with("test") {
            assert!(
                matches!(outcome, Err(MimirError::Unauthorized { .. })),
                "{outcome:?}"
            );
        }
    }
    run(&format!("edit vault --token {TOKEN}"), "")
        .await
        .unwrap();
    run("add down --url http://me:hunter2@127.0.0.1:9", "")
        .await
        .unwrap();
    let down = run("test down", "").await;
    assert!(
        matches!(&down, Err(MimirError::Unreachable { reason, .. }) if reason.contains("refused")),
        "{down:?}"
    );
    let listed = run("ls", "").await.unwrap();
    let lines: Vec<Vec<_>> = listed
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines,
        [
            vec!["down", "remote", "http://me:***@127.0.0.1:9/", "no", "auth"],
            vec!["local", "local", "http://127.0.0.1:7420", "no", "auth"],
            vec!["*", "vault", "remote", url, "saved", "token"],
        ]
    );

    let saved = std::fs::read_to_string(&config).unwrap();
    for rejected in [
        "add other --url ftp://example.com",
        "add other --url https://example.com?q=1",
        "add other --local --bind 127.0.0.1:0",
        "edit vault --header-env bad@name:KEY",
        "edit vault --bind 127.0.0.1:9",
        "edit local --token x",
        "edit nope --use",
        "use nope",
        "rm nope",
        "test nope",
    ] {
        assert!(run(rejected, "").await.is_err(), "{rejected}");
    }
    assert_eq!(std::fs::read_to_string(&config).unwrap(), saved);

    run("edit local --data-dir /srv/vault", "").await.unwrap();
    run("edit down --local --bind 127.0.0.1:9", "")
        .await
        .unwrap();
    run("rm vault", "").await.unwrap();
    let listed = run("list", "").await.unwrap();
    assert!(listed.starts_with("* down"), "{listed}");
    run("use local", "").await.unwrap();
    run("rm down", "").await.unwrap();
    let last = run("rm local", "").await;
    assert!(matches!(last, Err(MimirError::LastProfile(_))));
}
