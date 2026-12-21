use std::process::Command;

#[test]
fn launcher_commands_name_the_missing_desktop_app() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("ipc.sock");
    let run = |action: &str| {
        Command::new(env!("CARGO_BIN_EXE_mimir"))
            .arg(action)
            .arg("--socket")
            .arg(&socket)
            .env(
                "MIMIR_DESKTOP_BIN",
                dir.path().join("missing").join("mimir-desktop"),
            )
            .output()
            .unwrap()
    };

    let toggled = run("toggle");
    let stderr = String::from_utf8_lossy(&toggled.stderr);
    assert_eq!(toggled.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("mimir-desktop is not installed")
            && stderr.contains("mimir item list")
            && stderr.contains("mimir mcp"),
        "{stderr}"
    );

    for idle in ["hide", "quit"] {
        let outcome = run(idle);
        assert!(outcome.status.success(), "{idle}: {outcome:?}");
    }
}
