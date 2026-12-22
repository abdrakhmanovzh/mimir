use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mimir_platform::paths::{expand_home, home_dir};
use serde::Serialize;

use crate::cli::{SkillCommand, SkillOptions, SkillPlacement, SkillScope, SkillTarget};
use crate::error::{MimirError, MimirResult};
use crate::vault::to_json;

const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFile {
    pub path: &'static str,
    pub contents: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Skill {
    pub name: &'static str,
    pub description: &'static str,
    pub instructions: &'static str,
    pub references: &'static [SkillFile],
}

macro_rules! bundled {
    ($name:literal, $description:literal, [$($reference:literal),*]) => {
        Skill {
            name: $name,
            description: $description,
            instructions: include_str!(concat!("../../../skills/", $name, "/SKILL.md")),
            references: &[$(SkillFile {
                path: $reference,
                contents: include_str!(concat!("../../../skills/", $name, "/", $reference)),
            }),*],
        }
    };
}

pub static VAULT_SKILL: Skill = bundled!(
    "mimir",
    "Save, search, organize, and maintain items in a Mimir vault",
    ["references/cli-and-search.md"]
);

pub static PLUGINS_SKILL: Skill = bundled!(
    "mimir-plugins",
    "Write, validate, and debug Luau plugins for Mimir",
    ["references/plugin-sdk.md"]
);

pub static SKILLS: [&Skill; 2] = [&VAULT_SKILL, &PLUGINS_SKILL];

impl Skill {
    #[must_use]
    pub fn find(name: &str) -> Option<&'static Self> {
        SKILLS.into_iter().find(|skill| skill.name == name)
    }

    pub fn files(&self) -> impl Iterator<Item = SkillFile> {
        let instructions = SkillFile {
            path: SKILL_FILE,
            contents: self.instructions,
        };
        std::iter::once(instructions).chain(self.references.iter().copied())
    }
}

#[derive(Serialize)]
struct ListedSkill {
    name: &'static str,
    description: &'static str,
}

#[derive(Serialize)]
struct InstalledSkill {
    name: &'static str,
    path: PathBuf,
}

#[derive(Serialize)]
struct UninstalledSkill {
    name: &'static str,
    path: PathBuf,
    removed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occupant {
    Nothing,
    Skill,
    Other,
}

pub fn run_skill_command(options: SkillOptions) -> MimirResult<String> {
    let SkillOptions { command, json } = options;
    match command {
        SkillCommand::List => list(json),
        SkillCommand::Print(skill) => Ok(skill.instructions.to_string()),
        SkillCommand::Install(placement) => install(&placement, json),
        SkillCommand::Uninstall(placement) => uninstall(&placement, json),
    }
}

fn list(json: bool) -> MimirResult<String> {
    if json {
        return to_json(&SKILLS.map(|skill| ListedSkill {
            name: skill.name,
            description: skill.description,
        }));
    }
    let width = SKILLS.map(|skill| skill.name.len()).into_iter().max();
    let width = width.unwrap_or_default();
    Ok(lines(SKILLS.iter().map(|skill| {
        format!("{:<width$}  {}", skill.name, skill.description)
    })))
}

fn install(placement: &SkillPlacement, json: bool) -> MimirResult<String> {
    let places = placement.places()?;
    for (_, dir) in &places {
        if occupant(dir)? == Occupant::Other {
            return Err(MimirError::Rejected(format!(
                "{} already exists and is not a skill (it has no {SKILL_FILE}); nothing was installed",
                dir.display()
            )));
        }
    }
    let mut installed = Vec::with_capacity(places.len());
    for (skill, path) in places {
        for file in skill.files() {
            write(&path.join(file.path), file.contents)?;
        }
        installed.push(InstalledSkill {
            name: skill.name,
            path,
        });
    }
    if json {
        return to_json(&installed);
    }
    Ok(lines(installed.iter().map(|skill| {
        format!("Installed {} to {}", skill.name, skill.path.display())
    })))
}

fn uninstall(placement: &SkillPlacement, json: bool) -> MimirResult<String> {
    let mut found = Vec::new();
    for (skill, dir) in placement.places()? {
        let occupant = occupant(&dir)?;
        if occupant == Occupant::Other {
            return Err(MimirError::Rejected(format!(
                "{} is not a skill (it has no {SKILL_FILE}); nothing was removed",
                dir.display()
            )));
        }
        found.push((skill, dir, occupant == Occupant::Skill));
    }
    let mut uninstalled = Vec::with_capacity(found.len());
    for (skill, path, removed) in found {
        if removed {
            fs::remove_dir_all(&path).map_err(|source| MimirError::RemoveDir {
                path: path.clone(),
                source,
            })?;
        }
        uninstalled.push(UninstalledSkill {
            name: skill.name,
            path,
            removed,
        });
    }
    if json {
        return to_json(&uninstalled);
    }
    Ok(lines(uninstalled.iter().map(|skill| {
        let UninstalledSkill {
            name,
            path,
            removed,
        } = skill;
        if *removed {
            format!("Removed {name} from {}", path.display())
        } else {
            format!("{name} is not installed in {}", path.display())
        }
    })))
}

impl SkillPlacement {
    fn places(&self) -> MimirResult<Vec<(&'static Skill, PathBuf)>> {
        let mut places = Vec::new();
        for target in &self.targets {
            let root = target.root(self.scope)?;
            for skill in &self.skills {
                let place = (*skill, root.join(skill.name));
                if !places.contains(&place) {
                    places.push(place);
                }
            }
        }
        Ok(places)
    }
}

impl SkillTarget {
    fn root(&self, scope: SkillScope) -> MimirResult<PathBuf> {
        let home = home_dir();
        let (user, project) = match self {
            Self::Path(root) => return Ok(expand_home(root, home.as_deref())),
            Self::Claude => (".claude/skills", ".claude/skills"),
            Self::Codex => (".codex/skills", ".codex/skills"),
            Self::Cursor => (".cursor/skills", ".cursor/skills"),
            Self::Opencode => (".config/opencode/skills", ".opencode/skills"),
            Self::Agents => (".agents/skills", ".agents/skills"),
        };
        match scope {
            SkillScope::Project => Ok(PathBuf::from(project)),
            SkillScope::User => home.map(|home| home.join(user)).ok_or_else(|| {
                MimirError::Rejected(
                    "your home directory is unknown; pass --path <dir> or --project".to_string(),
                )
            }),
        }
    }
}

fn occupant(dir: &Path) -> MimirResult<Occupant> {
    if dir.join(SKILL_FILE).is_file() {
        return Ok(Occupant::Skill);
    }
    match fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries
            .next()
            .map_or(Occupant::Nothing, |_| Occupant::Other)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Occupant::Nothing),
        Err(err) => Err(MimirError::Rejected(format!(
            "{} could not be read: {err}",
            dir.display()
        ))),
    }
}

fn write(path: &Path, contents: &str) -> MimirResult<()> {
    path.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(path, contents))
        .map_err(|source| MimirError::WriteFile {
            path: path.to_path_buf(),
            source,
        })
}

fn lines(lines: impl Iterator<Item = String>) -> String {
    lines.collect::<Vec<_>>().join("\n")
}
