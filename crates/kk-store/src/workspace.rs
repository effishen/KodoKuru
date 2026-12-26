//! A workspace folder on disk. Self-contained and portable: copy the folder
//! (with KodoKuru stopped) and open it on another machine.
//!
//! ```text
//! <workspace>/
//!   workspace.toml     id, name, template, schema version, settings
//!   kodokuru.db        event log + projections
//!   files/             the project's files (mounted into VMs at /workspace)
//!   skills/<name>/     skills this workspace uses (copied in, so it works anywhere)
//!   envs/<name>/       env.toml recipe (+ VM disk when kept)
//!   attachments/
//!   .lock              held while open, so two machines can't share it
//! ```

use anyhow::{bail, Context, Result};
use kk_core::*;
use kk_home::{fsutil, FileLock};
use std::path::{Component, Path, PathBuf};

use crate::db::Store;

// An older app must skip an agent instead of opening it as an ordinary
// workspace without its access checks. The database layout stays unchanged.
const AGENT_MANIFEST_VERSION: u32 = 3;

pub struct WorkspaceDir {
    pub root: PathBuf,
    pub manifest: WorkspaceManifest,
    pub store: Store,
    _lock: FileLock,
}

impl std::fmt::Debug for WorkspaceDir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceDir")
            .field("root", &self.root)
            .field("id", &self.manifest.id)
            .finish()
    }
}

impl WorkspaceDir {
    /// Create a new workspace folder from a template. Skills named by the
    /// template are copied in so the workspace works without the library.
    pub fn create(
        parent: &Path,
        name: &str,
        template: &Template,
        skills: &[Skill],
    ) -> Result<WorkspaceDir> {
        Self::create_in_folder(parent, name, template, skills, None, None)
    }

    pub fn create_with_agent(
        parent: &Path,
        name: &str,
        template: &Template,
        skills: &[Skill],
        standing: Option<StandingAgent>,
    ) -> Result<WorkspaceDir> {
        Self::create_in_folder(parent, name, template, skills, standing, None)
    }

    pub fn create_in_folder(
        parent: &Path,
        name: &str,
        template: &Template,
        skills: &[Skill],
        standing: Option<StandingAgent>,
        folder: Option<&str>,
    ) -> Result<WorkspaceDir> {
        if parent.is_symlink() {
            bail!("The workspace directory must be inside the data home.");
        }
        std::fs::create_dir_all(parent)?;
        let monitoring = standing
            .as_ref()
            .is_some_and(|a| a.plan.duty == Duty::Monitoring);
        let base = if let Some(folder) = folder {
            // A single directory name, never a path supplied by the browser.
            if folder.is_empty()
                || folder.len() > 128
                || folder.starts_with('.')
                || folder.trim() != folder
                || !folder
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
            {
                bail!("Enter one folder name. Use letters, numbers, spaces, dots, dashes or underscores. Do not start with a dot.");
            }
            folder.to_owned()
        } else if monitoring {
            "infrastructure".to_owned()
        } else {
            slugify(name)
        };
        let mut slug = base.clone();
        let mut root = parent.join(&slug);
        let mut n = 2;
        // Reserve the name before writing files. Concurrent requests must never share a root.
        loop {
            match std::fs::create_dir(&root) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if folder.is_some() {
                        bail!("That folder is in use. Choose a different folder name.");
                    }
                }
                Err(e) => return Err(e.into()),
            }
            slug = format!("{base}-{n}");
            root = parent.join(&slug);
            n += 1;
        }
        for d in [
            "files",
            "inputs",
            "outputs",
            "skills",
            "envs",
            "attachments",
        ] {
            std::fs::create_dir_all(root.join(d))?;
        }
        let manifest = WorkspaceManifest {
            skill_publishing_on: String::new(),
            usage_guard: None,
            schema_version: if standing.is_some() {
                AGENT_MANIFEST_VERSION
            } else {
                WORKSPACE_SCHEMA_VERSION
            },
            standing,
            id: uuid::Uuid::new_v4().to_string(),
            name: name.trim().to_string(),
            template: template.id.clone(),
            created_at: now(),
            agent_name: template.agent_name.clone(),
            preload: template.preload.clone(),
            workspace_prompt: template.workspace_prompt.clone(),
            settings: template.settings.clone(),
            owner: String::new(),
            references: Vec::new(),
            reference_scope: Default::default(),
            reference_exclusions: Vec::new(),
        };
        fsutil::write_toml(&root.join("workspace.toml"), &manifest)?;
        for name in &template.skills {
            let s = skills
                .iter()
                .find(|s| &s.name == name)
                .with_context(|| format!("template needs unknown skill {name:?}"))?;
            kk_home::save_skill_to(&root.join("skills"), s)?;
        }
        for env in &template.environments {
            std::fs::create_dir_all(root.join("envs").join(&env.name))?;
            fsutil::write_toml(&root.join("envs").join(&env.name).join("env.toml"), env)?;
        }
        Self::open(&root)
    }

    pub fn open(root: &Path) -> Result<WorkspaceDir> {
        let root = root
            .canonicalize()
            .with_context(|| format!("workspace {}", root.display()))?;
        let lock = kk_home::try_lock(&root.join(".lock"))?.with_context(|| {
            format!(
                "workspace {} is already open (by this or another KodoKuru)",
                root.display()
            )
        })?;
        let manifest: WorkspaceManifest = fsutil::read_toml(&root.join("workspace.toml"))?;
        if manifest.standing.is_some() {
            if manifest.schema_version != AGENT_MANIFEST_VERSION {
                bail!("Unsupported agent manifest version for {}", manifest.name);
            }
        } else if manifest.schema_version > WORKSPACE_SCHEMA_VERSION {
            bail!(
                "workspace {} was written by a newer KodoKuru",
                manifest.name
            );
        }
        for d in [
            "files",
            "inputs",
            "outputs",
            "skills",
            "envs",
            "attachments",
        ] {
            std::fs::create_dir_all(root.join(d))?;
        }
        let store = Store::open(&root.join("kodokuru.db"))?;
        Ok(WorkspaceDir {
            root,
            manifest,
            store,
            _lock: lock,
        })
    }

    pub fn is_workspace(path: &Path) -> bool {
        path.join("workspace.toml").is_file()
    }

    pub fn files_dir(&self) -> PathBuf {
        self.root.join("files")
    }
    /// Read-only material for the work (a binary to analyse, data, specs).
    /// Mounted read-only at `/inputs` in VMs.
    pub fn inputs_dir(&self) -> PathBuf {
        self.root.join("inputs")
    }
    /// Complete tool/command output that was too long for the context.
    /// Readable by the agent as `/outputs/...`.
    pub fn outputs_dir(&self) -> PathBuf {
        self.root.join("outputs")
    }
    /// Keep `outputs/` bounded: the newest 300 files and at most 2 GiB.
    pub fn prune_outputs(&self) {
        let Ok(rd) = std::fs::read_dir(self.outputs_dir()) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                m.is_file().then(|| {
                    (
                        m.modified().unwrap_or(std::time::UNIX_EPOCH),
                        m.len(),
                        e.path(),
                    )
                })
            })
            .collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        let mut total = 0u64;
        for (i, (_, len, p)) in files.into_iter().enumerate() {
            total += len;
            if i >= 300 || total > 2 << 30 {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    pub fn envs_dir(&self) -> PathBuf {
        self.root.join("envs")
    }

    pub fn save_manifest(&mut self) -> Result<()> {
        fsutil::write_toml(&self.root.join("workspace.toml"), &self.manifest)
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }

    pub fn skills(&self) -> Result<Vec<Skill>> {
        kk_home::load_skill_dir(&self.skills_dir())
    }

    pub fn skill(&self, name: &str) -> Result<Option<Skill>> {
        Ok(self.skills()?.into_iter().find(|s| s.name == name))
    }

    pub fn save_skill(&self, skill: &Skill) -> Result<()> {
        kk_home::save_skill_to(&self.skills_dir(), skill)
    }

    pub fn delete_skill(&self, name: &str) -> Result<bool> {
        anyhow::ensure!(valid_ident(name), "invalid skill name");
        let d = self.skills_dir().join(name);
        if d.join("SKILL.md").exists() {
            std::fs::remove_dir_all(d)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn env_path(&self, name: &str) -> Result<PathBuf> {
        anyhow::ensure!(valid_ident(name), "Invalid environment name.");
        let root = self.envs_dir();
        let dir = root.join(name);
        // Do not operate through links in imported workspaces.
        anyhow::ensure!(std::fs::symlink_metadata(&root)?.is_dir(), "Invalid environments folder.");
        if dir.try_exists()? || dir.is_symlink() {
            anyhow::ensure!(std::fs::symlink_metadata(&dir)?.is_dir(), "Invalid environment folder.");
        }
        let path = dir.join("env.toml");
        anyhow::ensure!(!path.is_symlink(), "Linked VM recipes are not supported.");
        Ok(path)
    }

    pub fn env_recipe(&self, name: &str) -> Result<EnvRecipe> {
        let path = self.env_path(name)?;
        anyhow::ensure!(path.is_file(), "No environment named {name:?}.");
        let r: EnvRecipe = fsutil::read_toml(&path)?;
        anyhow::ensure!(r.name == name, "VM name and recipe folder do not match.");
        r.validate()?;
        Ok(r)
    }

    pub fn env_recipes(&self) -> Result<Vec<EnvRecipe>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(self.envs_dir())? {
            let e = e?;
            if e.file_type()?.is_dir() && e.path().join("env.toml").is_file() {
                let name = e.file_name();
                match self.env_recipe(&name.to_string_lossy()) {
                    Ok(r) => out.push(r),
                    Err(e) => tracing::warn!("skipping env {name:?}: {e:#}"),
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn save_env_recipe(&self, recipe: &EnvRecipe) -> Result<()> {
        recipe.validate()?;
        let path = self.env_path(&recipe.name)?;
        std::fs::create_dir_all(self.envs_dir().join(&recipe.name))?;
        fsutil::write_toml(&path, recipe)
    }

    /// Delete the recipe only after Lima has released the disk. Preserve
    /// unrelated files, even if someone placed them beside the recipe.
    pub fn remove_vm_recipe(&self, name: &str) -> Result<()> {
        let r = self.env_recipe(name)?;
        anyhow::ensure!(r.kind == EnvKind::Lima, "Select a Lima VM.");
        std::fs::remove_file(self.env_path(name)?)?;
        let _ = std::fs::remove_dir(self.envs_dir().join(name));
        Ok(())
    }
}

/// Resolve a user/model-supplied path inside `root`, refusing anything that
/// escapes it (via `..`, absolute paths or symlinks). `/workspace/...` (the
/// path inside VMs) is accepted and mapped to the same file.
pub fn resolve_in(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.trim();
    let rel = rel
        .strip_prefix("/workspace/")
        .or_else(|| if rel == "/workspace" { Some("") } else { None })
        .unwrap_or(rel);
    let rel = rel.trim_start_matches("./");
    let p = Path::new(rel);
    if p.is_absolute() {
        bail!("absolute paths are not allowed; use a path relative to the workspace files (got {rel:?})");
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    bail!("path {rel:?} escapes the workspace");
                }
            }
            _ => bail!("invalid path {rel:?}"),
        }
    }
    let root = root.canonicalize()?;
    let full = root.join(&out);
    // Check the deepest existing ancestor resolves inside root (symlinks).
    let mut probe = full.clone();
    loop {
        if probe.exists() {
            let real = probe.canonicalize()?;
            if !real.starts_with(&root) {
                bail!("path {rel:?} resolves outside the workspace");
            }
            break;
        }
        if !probe.pop() {
            break;
        }
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("a")).unwrap();
        assert!(resolve_in(root, "a/b.txt").unwrap().ends_with("a/b.txt"));
        assert!(resolve_in(root, "/workspace/a/b.txt")
            .unwrap()
            .ends_with("a/b.txt"));
        assert!(resolve_in(root, "a/../b").is_ok());
        assert!(resolve_in(root, "../etc/passwd").is_err());
        assert!(resolve_in(root, "/etc/passwd").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", root.join("evil")).unwrap();
            assert!(resolve_in(root, "evil/passwd").is_err());
        }
    }

    #[test]
    fn create_from_template() {
        let d = tempfile::tempdir().unwrap();
        let t = kk_core::builtin::templates()
            .into_iter()
            .find(|t| t.id == "software-dev")
            .unwrap();
        let roles = kk_core::builtin::skills();
        let ws = WorkspaceDir::create(d.path(), "My App", &t, &roles).unwrap();
        assert!(ws.root.ends_with("my-app"));
        assert!(ws.skill("review").unwrap().is_some());
        assert_eq!(ws.skills().unwrap().len(), t.skills.len());
        // VMs are proposed by the agent and approved by the user, not predefined.
        assert!(ws.env_recipes().unwrap().is_empty());
        assert!(ws.manifest.settings.vm_only);
        assert!(ws.inputs_dir().is_dir() && ws.files_dir().is_dir());
        // Second open while held fails.
        assert!(WorkspaceDir::open(&ws.root).is_err());
        let ws2 = WorkspaceDir::create(d.path(), "My App", &t, &roles).unwrap();
        assert!(ws2.root.ends_with("my-app-2"));
    }
}
