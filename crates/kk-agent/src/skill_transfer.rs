//! Portable skill definitions. Imports never open paths from the uploaded file.
use crate::{Live, Runtime};
use anyhow::{ensure, Context, Result};
use kk_core::{Skill, SkillActivation, SkillRules};
use kk_home::Source;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const FORMAT: &str = "kodokuru-skills";
const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    format: String,
    version: u32,
    skills: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    description: String,
    tools: Vec<String>,
    body: String,
    activation: SkillActivation,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Merge,
    Replace,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    mode: Mode,
    bundle: Bundle,
    /// Omit to preview. Send the returned value to apply that exact preview.
    expected: Option<String>,
}

#[derive(Default, Serialize)]
pub struct Preview {
    revision: String,
    added: Vec<String>,
    updated: Vec<String>,
    unchanged: Vec<String>,
    removed: Vec<String>,
    disabled_builtins: Vec<String>,
    applied: bool,
}

type Catalog = BTreeMap<String, (Skill, Source)>;

// Normal discovery skips unreadable files. A bulk transfer must never silently
// omit a broken definition or overwrite a file that the admin could not see.
fn catalog(rt: &Runtime) -> Result<Catalog> {
    let root = rt.home.skills_dir();
    ensure!(!root.is_symlink(), "Check the skill library for links.");
    let mut disk = BTreeSet::new();
    for item in fs::read_dir(&root)? {
        let item = item?;
        let path = item.path();
        let file = path.join("SKILL.md");
        ensure!(!path.is_symlink(), "Check the skill folders for links.");
        if !item.file_type()?.is_dir() {
            continue;
        }
        ensure!(!file.is_symlink(), "Check the skill files for links.");
        if file.try_exists()? {
            ensure!(file.is_file(), "Expected a regular SKILL.md file.");
            disk.insert(item.file_name());
        }
    }
    let mut all = BTreeMap::new();
    for (skill, source) in rt.home.skills()? {
        if source != Source::Builtin {
            disk.remove(std::ffi::OsStr::new(&skill.name));
        }
        all.insert(skill.name.clone(), (skill, source));
    }
    ensure!(
        disk.is_empty(),
        "Repair unreadable or misnamed skill files before transfer."
    );
    Ok(all)
}

impl Runtime {
    pub async fn export_skills(&self) -> Result<Vec<u8>> {
        let _guard = self.skill_guard.lock().await;
        let rules = self.rules();
        let mut skills = Vec::new();
        for (skill, _) in catalog(self)?.into_values() {
            self.check_library_skill(&skill)
                .await
                .with_context(|| format!("Check skill {}", skill.name))?;
            skills.push(Entry {
                activation: rules.activation(&skill.name),
                name: skill.name,
                description: skill.description,
                tools: skill.tools,
                body: skill.body,
            });
        }
        let data = serde_json::to_vec_pretty(&Bundle {
            format: FORMAT.into(),
            version: VERSION,
            skills,
        })?;
        ensure!(data.len() <= MAX_BYTES, "The skill library exceeds 16 MiB.");
        Ok(data)
    }

    /// None means the submitted preview is stale. All writers use skill_guard.
    pub async fn import_skills(&self, request: Import) -> Result<Option<Preview>> {
        let Import {
            mode,
            bundle,
            expected,
        } = request;
        ensure!(
            bundle.format == FORMAT && bundle.version == VERSION,
            "Choose a KodoKuru skills file (version 1)."
        );
        ensure!(!bundle.skills.is_empty(), "The skill file is empty.");
        ensure!(
            serde_json::to_vec_pretty(&bundle)?.len() <= MAX_BYTES,
            "The skill file exceeds 16 MiB."
        );

        let _guard = self.skill_guard.lock().await;
        let current = catalog(self)?;
        let before = self.rules();
        let revision = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(mode, &bundle, &current, &before))?)
        );
        if expected.as_ref().is_some_and(|v| v != &revision) {
            return Ok(None);
        }
        let mut preview = Preview {
            revision,
            ..Default::default()
        };
        let mut next = before.clone();
        let mut desired = BTreeMap::new();
        if mode == Mode::Replace {
            next.modes.clear();
        }
        let defaults: BTreeMap<_, _> = kk_core::builtin::skills()
            .into_iter()
            .map(|skill| (skill.name.clone(), skill))
            .collect();
        for entry in bundle.skills {
            let skill = Skill {
                name: entry.name,
                description: entry.description,
                body: entry.body,
                tools: entry.tools,
            };
            skill.validate()?;
            let name = skill.name.clone();
            ensure!(
                !desired.contains_key(&name),
                "Duplicate skill name: {name}."
            );
            ensure!(
                !skill.body.trim().is_empty() && !skill.body.contains('\0'),
                "Check the instructions for {name}."
            );
            self.check_library_skill(&skill)
                .await
                .with_context(|| format!("Check skill {name}"))?;
            // Apply the same whitespace rules as the on-disk format.
            let normalized = Skill::parse(&skill.to_markdown())?;
            ensure!(
                normalized.description == skill.description.trim()
                    && normalized.body.trim() == skill.body.trim(),
                "Check the description and instructions for {name}."
            );
            let source = match defaults.get(&name) {
                Some(default) if default == &normalized => Source::Builtin,
                Some(_) => Source::Override,
                None => Source::Library,
            };
            let value = (normalized, source);
            match current.get(&name) {
                None => preview.added.push(name.clone()),
                Some(old) if old == &value && before.activation(&name) == entry.activation => {
                    preview.unchanged.push(name.clone());
                }
                _ => preview.updated.push(name.clone()),
            }
            if entry.activation == SkillActivation::OnDemand {
                next.modes.remove(&name);
            } else {
                next.modes.insert(name.clone(), entry.activation);
            }
            desired.insert(name, value);
        }
        for (name, old) in &current {
            if desired.contains_key(name) {
                continue;
            }
            if mode == Mode::Merge {
                desired.insert(name.clone(), old.clone());
            } else if let Some(default) = defaults.get(name) {
                // Compiled definitions cannot be deleted. Remove any override.
                preview.disabled_builtins.push(name.clone());
                next.modes.insert(name.clone(), SkillActivation::Disabled);
                desired.insert(name.clone(), (default.clone(), Source::Builtin));
            } else {
                preview.removed.push(name.clone());
            }
        }
        let mut total = next.instructions.len();
        for (name, (skill, _)) in &desired {
            if next.activation(name) == SkillActivation::Always {
                total += skill.to_markdown().len();
            }
        }
        ensure!(
            total <= 65536,
            "Keep global instructions and always-active skills under 64 KiB in total."
        );
        if expected.is_some() {
            if current != desired || before != next {
                self.install_skills(&current, &desired, &before, next)?;
            }
            preview.applied = true;
        }
        Ok(Some(preview))
    }

    fn install_skills(
        &self,
        current: &Catalog,
        desired: &Catalog,
        before: &SkillRules,
        next: SkillRules,
    ) -> Result<()> {
        let root = self.home.skills_dir();
        let stage = tempfile::Builder::new()
            .prefix(".skill-import-")
            .tempdir_in(&self.home.root)?;
        // Keep other files, including evals, out of the transfer. Copy them
        // unchanged into staging. Never follow a link outside the library.
        for file in walkdir::WalkDir::new(&root)
            .min_depth(1)
            .follow_root_links(false)
        {
            let file = file?;
            let target = stage.path().join(file.path().strip_prefix(&root)?);
            if file.file_type().is_dir() {
                fs::create_dir(target)?;
            } else {
                ensure!(
                    file.file_type().is_file(),
                    "Remove links and special files from the library before import."
                );
                fs::copy(file.path(), target)?;
            }
        }
        for name in current.keys().filter(|n| !desired.contains_key(*n)) {
            let dir = stage.path().join(name);
            fs::remove_file(dir.join("SKILL.md"))?;
            if dir.join("history").is_dir() {
                fs::remove_dir_all(dir.join("history"))?;
            }
            if fs::read_dir(&dir)?.next().is_none() {
                fs::remove_dir(dir)?;
            }
        }
        for (name, value) in desired {
            if current.get(name) == Some(value) {
                continue;
            }
            // Keep earlier versions for edits, as in the single-skill editor.
            kk_home::save_skill_to(stage.path(), &value.0)?;
            if value.1 == Source::Builtin {
                fs::remove_file(stage.path().join(name).join("SKILL.md"))?;
            }
        }
        let staged = kk_home::load_skill_dir(stage.path())?;
        ensure!(
            staged.iter().eq(desired
                .values()
                .filter(|(_, source)| *source != Source::Builtin)
                .map(|(s, _)| s)),
            "Could not verify the staged skill library."
        );
        ensure!(
            catalog(self)? == *current,
            "The skill files changed. Review the import again."
        );
        let mut rules = self.skill_rules.write().unwrap();
        ensure!(
            *rules == *before,
            "The skill rules changed. Review the import again."
        );
        exchange(stage.path(), &root)?;
        if let Err(error) = self.home.save_skill_rules(before, &next) {
            if let Err(rollback) = exchange(stage.path(), &root) {
                let backup = stage.keep();
                anyhow::bail!("Cannot restore skill settings: {error}. Original skills remain in {}: {rollback}", backup.display());
            }
            return Err(error);
        }
        *rules = next;
        drop(rules);
        self.publish(None, Live::SkillsChanged);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn exchange(staged: &Path, root: &Path) -> Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    renameat_with(CWD, staged, CWD, root, RenameFlags::EXCHANGE)
        .context("The filesystem cannot exchange skill folders safely")?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn exchange(_: &Path, _: &Path) -> Result<()> {
    anyhow::bail!("Skill import requires a Linux server.")
}
