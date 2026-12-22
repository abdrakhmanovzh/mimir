use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

const SKILLS: [&str; 2] = ["mimir", "mimir-plugins"];

fn mimir(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mimir"))
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .output()
        .unwrap()
}

fn succeed(home: &Path, args: &[&str]) -> String {
    let output = mimir(home, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    String::from_utf8(output.stdout).unwrap()
}

fn succeed_json(home: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&succeed(home, args)).unwrap()
}

fn fail(home: &Path, args: &[&str]) -> String {
    let output = mimir(home, args);
    assert_eq!(output.status.code(), Some(1), "{args:?}");
    String::from_utf8(output.stderr).unwrap()
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_path_buf();
                found.insert(name, fs::read(path).unwrap());
            }
        }
    }
    found
}

fn source(skill: &str) -> BTreeMap<PathBuf, Vec<u8>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills")
        .join(skill);
    let mut found = files(&root);
    found.retain(|path, _| !path.starts_with(".claude-plugin"));
    found
}

fn assert_frontmatter(skill: &str, instructions: &str) {
    let mut lines = instructions.lines();
    assert_eq!(lines.next(), Some("---"), "{skill}");
    let fields: BTreeMap<_, _> = lines
        .by_ref()
        .take_while(|line| *line != "---")
        .map(|line| line.split_once(": ").unwrap())
        .collect();
    assert_eq!(fields.keys().collect::<Vec<_>>(), [&"description", &"name"]);
    assert_eq!(fields["name"], skill);
    let description = fields["description"];
    assert!((1..=1024).contains(&description.chars().count()), "{skill}");
    assert!(
        !description.contains(": ") && !description.contains(" #"),
        "{skill}: the description is not a plain YAML scalar"
    );
    assert!(lines.any(|line| line.starts_with("# ")), "{skill}");
}

#[test]
fn bundled_skills_are_listed_printed_installed_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let root = home.join("agent").join("skills");
    let path = root.to_str().unwrap();

    let listed = succeed_json(home, &["skill", "list", "--json"]);
    let names: Vec<_> = listed.as_array().unwrap().iter().collect();
    assert_eq!(names.len(), SKILLS.len());
    for (listed, skill) in names.into_iter().zip(SKILLS) {
        assert_eq!(listed["name"], skill);
        assert_ne!(listed["description"], "");
        let printed = succeed(home, &["skill", "print", skill]);
        assert_eq!(printed.as_bytes(), source(skill)[Path::new("SKILL.md")]);
        assert_frontmatter(skill, &printed);
    }
    assert_eq!(
        succeed(home, &["skill", "print"]),
        succeed(home, &["skill", "print", "mimir"])
    );

    let install = ["skill", "install", "--all", "--path", path, "--json"];
    let expected = json!(SKILLS.map(|name| json!({ "name": name, "path": root.join(name) })));
    assert_eq!(succeed_json(home, &install), expected);
    for skill in SKILLS {
        assert_eq!(files(&root.join(skill)), source(skill));
    }
    fs::write(root.join("mimir").join("SKILL.md"), "outdated").unwrap();
    assert_eq!(succeed_json(home, &install), expected);
    for skill in SKILLS {
        assert_eq!(files(&root.join(skill)), source(skill));
    }

    let uninstall = ["skill", "uninstall", "--all", "--path", path, "--json"];
    for removed in [true, false] {
        let expected = SKILLS.map(|name| {
            let path = root.join(name);
            json!({ "name": name, "path": path, "removed": removed })
        });
        assert_eq!(succeed_json(home, &uninstall), json!(expected));
        assert_eq!(files(&root), BTreeMap::new());
    }
}

#[test]
fn unrelated_directories_are_never_written_to_or_removed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let root = home.join("code");
    let path = root.to_str().unwrap();
    succeed(home, &["skill", "install", "--path", path]);
    let unrelated = root.join("mimir-plugins");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("main.rs"), "fn main() {}").unwrap();
    let before = files(&root);

    for command in ["install", "uninstall"] {
        let refused = fail(home, &["skill", command, "--all", "--path", path]);
        assert!(refused.contains("no SKILL.md"), "{command}: {refused}");
        assert_eq!(files(&root), before, "{command}");
    }
}

#[test]
fn agent_targets_resolve_to_the_home_or_project_skill_folders() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir(&home).unwrap();
    let agents = ["--claude", "--codex", "--cursor", "--opencode", "--agents"];
    let cases: [(&[&str], [&str; 5]); 2] = [
        (
            &[],
            [
                ".claude/skills",
                ".codex/skills",
                ".cursor/skills",
                ".config/opencode/skills",
                ".agents/skills",
            ],
        ),
        (
            &["--project"],
            [
                ".claude/skills",
                ".codex/skills",
                ".cursor/skills",
                ".opencode/skills",
                ".agents/skills",
            ],
        ),
    ];
    for (scope, roots) in cases {
        let project = dir.path().join("project");
        fs::create_dir_all(&project).unwrap();
        let base = if scope.is_empty() { &home } else { &project };
        let run = |command: &str| {
            let output = Command::new(env!("CARGO_BIN_EXE_mimir"))
                .args(["skill", command])
                .args(agents)
                .args(scope)
                .current_dir(&project)
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .output()
                .unwrap();
            assert!(output.status.success(), "{command} {scope:?}: {output:?}");
        };
        run("install");
        for root in roots {
            assert_eq!(files(&base.join(root).join("mimir")), source("mimir"));
        }
        assert_eq!(
            files(dir.path()).len(),
            roots.len() * source("mimir").len(),
            "{scope:?}"
        );
        run("uninstall");
        assert_eq!(files(dir.path()), BTreeMap::new(), "{scope:?}");
    }
}
