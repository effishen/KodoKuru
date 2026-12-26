//! The KodoKuru home folder (portable: copy it to migrate), the cache folder
//! (disposable), per-machine settings and the secret vault.
//!
//! ```text
//! kodokuru-home/
//!   kodokuru.toml        global settings + schema version
//!   engines.toml         engine catalog
//!   vault.json           encrypted secrets
//!   skills/<name>/       skill library: SKILL.md (+ evals/) — overrides built-ins
//!   evals/               your eval cases (*.toml) and results/
//!   templates/           user templates (override built-ins by id)
//!   machines/<id>.toml   per-machine settings, picked automatically
//!   machines/<id>/tls/   per-machine TLS certificate
//!   workspaces/          one folder per workspace
//!   logs/  run/
//! ```

pub mod fsutil;
pub mod vault;

use anyhow::{bail, Context, Result};
use kk_core::{
    EnginesFile, EvalCase, HomeSettings, MachineSettings, Skill, Template, HOME_SCHEMA_VERSION,
};
use std::path::{Path, PathBuf};

pub use fsutil::{try_lock, write_atomic, FileLock};

/// Where a role or template definition came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Builtin,
    Library,
    /// A library entry that replaces a built-in with the same id.
    Override,
}

#[derive(Debug, Clone)]
pub struct Home {
    pub root: PathBuf,
    pub cache: PathBuf,
    pub settings: HomeSettings,
    pub machine: MachineSettings,
}

const ENGINES_TEMPLATE: &str = r#"# KodoKuru engine catalog. Agents pick engines from this list.
# Edit here or in Settings → Engines. API keys are stored in the vault and
# referenced as "secret:<name>".
default_chat = ""

# [[engine]]
# id = "omlx"
# kind = "chat"
# base_url = "http://192.168.1.50:8000/v1"
# model = "Qwen3-Coder-30B-A3B-Instruct-4bit"
# api_key = "secret:omlx"
# context_window = 65536
# max_output_tokens = 8192
# max_concurrent = 1
# notes = "Local coding model on the Mac. Good tool use."
# cost = "local"
"#;

pub fn default_home_root() -> PathBuf {
    home_dir().join("KodoKuruData")
}

/// Previous default. Existing installations keep using this until the user moves them.
pub fn legacy_home_root() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("kodokuru")
}

pub fn default_cache_root() -> PathBuf {
    if let Ok(h) = std::env::var("KODOKURU_CACHE") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    base.join("kodokuru")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// Stable id of this machine, derived from /etc/machine-id when available so
/// it survives reinstalling KodoKuru; otherwise generated once into the cache.
pub fn machine_id(cache: &Path) -> String {
    use sha2::{Digest, Sha256};
    for p in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Ok(s) = std::fs::read_to_string(p) {
            let s = s.trim();
            if !s.is_empty() {
                let h = Sha256::digest(format!("kodokuru:{s}").as_bytes());
                return hex::encode(&h[..8]);
            }
        }
    }
    let path = cache.join("machine-id");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    let id = hex::encode(&uuid::Uuid::new_v4().as_bytes()[..8]);
    let _ = write_atomic(&path, id.as_bytes());
    id
}

pub fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "unknown".into())
}

impl Home {
    /// Open a home folder, creating it on first use and upgrading older
    /// layouts (with a backup). Refuses folders written by a newer version.
    pub fn open(root: &Path, cache: &Path) -> Result<Home> {
        // Only folders KodoKuru owns get their permissions tightened below,
        // never a shared one someone pointed --cache or --home at.
        let ours = [
            !root.exists() || root.join("kodokuru.toml").exists(),
            !cache.exists(),
        ];
        std::fs::create_dir_all(root).with_context(|| format!("create home {}", root.display()))?;
        std::fs::create_dir_all(cache)
            .with_context(|| format!("create cache {}", cache.display()))?;
        let root = root.canonicalize()?;
        let cache = cache.canonicalize()?;
        // Workspace data isn't encrypted at rest (see DESIGN.md), so at least
        // keep other local users out of the home and cache.
        #[cfg(unix)]
        for (d, ours) in [(&root, ours[0]), (&cache, ours[1])] {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(m) = std::fs::metadata(d) {
                // Never a sticky shared folder such as /tmp.
                if ours
                    && m.permissions().mode() & 0o1077 != 0
                    && m.permissions().mode() & 0o1000 == 0
                {
                    let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
                }
            }
        }
        for d in [
            "skills",
            "templates",
            "evals/results",
            "machines",
            "workspaces",
            "logs",
            "run",
        ] {
            std::fs::create_dir_all(root.join(d))?;
        }
        let settings_path = root.join("kodokuru.toml");
        let settings: HomeSettings = if settings_path.exists() {
            let s: HomeSettings = fsutil::read_toml(&settings_path)?;
            if s.schema_version > HOME_SCHEMA_VERSION {
                bail!(
                    "this home folder was written by a newer KodoKuru (schema {} > {}); update KodoKuru",
                    s.schema_version,
                    HOME_SCHEMA_VERSION
                );
            }
            if s.schema_version < HOME_SCHEMA_VERSION {
                backup_home_config(&root, s.schema_version)?;
                // No layout changes yet between versions; record the upgrade.
                let mut s = s;
                s.schema_version = HOME_SCHEMA_VERSION;
                fsutil::write_toml(&settings_path, &s)?;
                s
            } else {
                s
            }
        } else {
            let s: HomeSettings = toml::from_str(&format!(
                "schema_version = {HOME_SCHEMA_VERSION}\nhome_id = \"{}\"",
                uuid::Uuid::new_v4()
            ))?;
            fsutil::write_toml(&settings_path, &s)?;
            s
        };
        let engines = root.join("engines.toml");
        if !engines.exists() {
            write_atomic(&engines, ENGINES_TEMPLATE.as_bytes())?;
        }

        let mid = machine_id(&cache);
        let mpath = root.join("machines").join(format!("{mid}.toml"));
        let mut machine: MachineSettings = if mpath.exists() {
            fsutil::read_toml(&mpath)?
        } else {
            let cpus = std::thread::available_parallelism()
                .map(|n| n.get() as u32)
                .unwrap_or(2);
            toml::from_str(&format!(
                "machine_id = \"{mid}\"\nhostname = \"{}\"\nmax_vm_cpus = {cpus}",
                hostname().replace('"', "")
            ))?
        };
        machine.hostname = hostname();
        machine.last_seen = Some(kk_core::now());
        fsutil::write_toml(&mpath, &machine)?;

        Ok(Home {
            root,
            cache,
            settings,
            machine,
        })
    }

    pub fn settings_path(&self) -> PathBuf {
        self.root.join("kodokuru.toml")
    }
    pub fn engines_path(&self) -> PathBuf {
        self.root.join("engines.toml")
    }
    pub fn vault_path(&self) -> PathBuf {
        self.root.join("vault.json")
    }
    pub fn workspaces_dir(&self) -> PathBuf {
        self.root.join("workspaces")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }
    pub fn machine_dir(&self) -> PathBuf {
        self.root.join("machines").join(&self.machine.machine_id)
    }
    pub fn tls_dir(&self) -> PathBuf {
        self.machine_dir().join("tls")
    }

    pub fn port(&self) -> u16 {
        if self.machine.port != 0 {
            self.machine.port
        } else {
            self.settings.port
        }
    }

    /// One running KodoKuru per home folder.
    pub fn lock(&self) -> Result<Option<FileLock>> {
        try_lock(&self.run_dir().join("kodokuru.lock"))
    }

    /// Change just the skill rules in the portable home, preserving other
    /// settings, comments and edits from outside the UI.
    pub fn save_skill_rules(
        &self,
        previous: &kk_core::SkillRules,
        next: &kk_core::SkillRules,
    ) -> Result<()> {
        let path = self.settings_path();
        let raw = std::fs::read_to_string(&path)?;
        let current: HomeSettings = toml::from_str(&raw)?;
        anyhow::ensure!(
            &current.skill_rules == previous,
            "The rules changed on disk. Reload KodoKuru before editing them."
        );
        let mut doc: toml_edit::DocumentMut = raw.parse()?;
        let rules: toml_edit::DocumentMut = toml::to_string(next)?.parse()?;
        doc["skill_rules"] = toml_edit::Item::Table(rules.into_table());
        let updated = doc.to_string();
        let parsed: HomeSettings = toml::from_str(&updated)?;
        anyhow::ensure!(&parsed.skill_rules == next, "Could not save the skill rules.");
        write_atomic(&path, updated.as_bytes())
    }

    pub fn save_settings(&self) -> Result<()> {
        fsutil::write_toml(&self.settings_path(), &self.settings)
    }

    // ------------------------------------------------------------ engines

    pub fn load_engines(&self) -> Result<EnginesFile> {
        let f: EnginesFile = fsutil::read_toml(&self.engines_path())?;
        f.validate()?;
        Ok(f)
    }

    pub fn engines_raw(&self) -> Result<String> {
        Ok(std::fs::read_to_string(self.engines_path())?)
    }

    /// Replace engines.toml with validated text (keeps the user's comments).
    pub fn save_engines_raw(&self, text: &str) -> Result<EnginesFile> {
        let f: EnginesFile = toml::from_str(text).context("engines.toml is not valid TOML")?;
        f.validate()?;
        write_atomic(&self.engines_path(), text.as_bytes())?;
        Ok(f)
    }

    /// Add or change one engine from the settings form, keeping the rest of
    /// engines.toml (comments, other engines, hand-written keys) as it is.
    /// `fields` are the keys the form sets; `null` removes a key. With
    /// `make_default`, or when there is no default yet, it becomes the
    /// default chat engine.
    pub fn upsert_engine(
        &self,
        fields: &serde_json::Map<String, serde_json::Value>,
        make_default: bool,
    ) -> Result<EnginesFile> {
        let id = fields
            .get("id")
            .and_then(|v| v.as_str())
            .context("engine id is required")?
            .to_string();
        anyhow::ensure!(
            kk_core::valid_ident(&id),
            "engine id may use letters, digits, '-', '_' and '.'"
        );
        let raw = self.engines_raw().unwrap_or_default();
        let mut doc: toml_edit::DocumentMut =
            raw.parse().context("engines.toml is not valid TOML")?;
        let arr = doc
            .entry("engine")
            .or_insert(toml_edit::Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .context("`engine` in engines.toml must be [[engine]] tables")?;
        let pos = arr
            .iter()
            .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(id.as_str()));
        let table = match pos {
            Some(i) => arr.get_mut(i).expect("index"),
            None => {
                arr.push(toml_edit::Table::new());
                arr.get_mut(arr.len() - 1).expect("pushed")
            }
        };
        // `id` first, so new entries read naturally.
        let mut keys: Vec<&String> = fields.keys().collect();
        keys.sort_by_key(|k| k.as_str() != "id");
        for k in keys {
            let v = &fields[k];
            if v.is_null() {
                table.remove(k);
                continue;
            }
            let mut new = json_to_toml(v).with_context(|| format!("engine field `{k}`"))?;
            // Keep a trailing comment on the line.
            if let Some(old) = table.get(k).and_then(|i| i.as_value()) {
                *new.decor_mut() = old.decor().clone();
            }
            table[k.as_str()] = toml_edit::Item::Value(new);
        }
        let is_chat = table.get("kind").and_then(|v| v.as_str()).unwrap_or("chat") == "chat";
        let no_default = doc
            .get("default_chat")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .is_empty();
        if is_chat && (make_default || no_default) {
            doc["default_chat"] = toml_edit::value(id);
        }
        self.save_engines_raw(&doc.to_string())
    }

    /// Remove one engine; if it was the default, the next chat engine
    /// becomes the default.
    pub fn remove_engine(&self, id: &str) -> Result<EnginesFile> {
        let raw = self.engines_raw().unwrap_or_default();
        let mut doc: toml_edit::DocumentMut =
            raw.parse().context("engines.toml is not valid TOML")?;
        if let Some(arr) = doc
            .get_mut("engine")
            .and_then(|i| i.as_array_of_tables_mut())
        {
            arr.retain(|t| t.get("id").and_then(|v| v.as_str()) != Some(id));
        }
        if doc.get("default_chat").and_then(|v| v.as_str()) == Some(id) {
            let next = doc
                .get("engine")
                .and_then(|i| i.as_array_of_tables())
                .and_then(|a| {
                    a.iter().find(|t| {
                        t.get("kind").and_then(|v| v.as_str()).unwrap_or("chat") == "chat"
                    })
                })
                .and_then(|t| t.get("id").and_then(|v| v.as_str()).map(str::to_string));
            match next {
                Some(n) => doc["default_chat"] = toml_edit::value(n),
                None => {
                    doc.remove("default_chat");
                }
            }
        }
        self.save_engines_raw(&doc.to_string())
    }

    // ----------------------------------------------- skills & templates

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }
    pub fn evals_dir(&self) -> PathBuf {
        self.root.join("evals")
    }
    pub fn eval_results_dir(&self) -> PathBuf {
        self.root.join("evals").join("results")
    }

    /// Built-in skills merged with the library (library wins by name).
    pub fn skills(&self) -> Result<Vec<(Skill, Source)>> {
        let mut out: Vec<(Skill, Source)> = kk_core::builtin::skills()
            .into_iter()
            .map(|s| (s, Source::Builtin))
            .collect();
        for s in load_skill_dir(&self.skills_dir())? {
            if let Some(slot) = out.iter_mut().find(|(b, _)| b.name == s.name) {
                *slot = (s, Source::Override);
            } else {
                out.push((s, Source::Library));
            }
        }
        out.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        Ok(out)
    }

    pub fn skill(&self, name: &str) -> Result<Option<Skill>> {
        Ok(self
            .skills()?
            .into_iter()
            .find(|(s, _)| s.name == name)
            .map(|(s, _)| s))
    }

    pub fn save_skill(&self, skill: &Skill) -> Result<()> {
        save_skill_to(&self.skills_dir(), skill)
    }

    /// Move the existing directory (including history), changing only its
    /// front matter. Never overwrite a destination or follow a skill link.
    pub fn rename_skill(&self, previous: &Skill, new_name: &str) -> Result<()> {
        use std::fs;
        let name = &previous.name;
        let mut next = previous.clone();
        next.name = new_name.into();
        previous.validate()?;
        next.validate()?;
        let root = self.skills_dir();
        let from = root.join(name);
        let to = root.join(new_name);
        let file = from.join("SKILL.md");
        anyhow::ensure!(!root.is_symlink() && !from.is_symlink() && !file.is_symlink()
            && !to.is_symlink() && !to.try_exists()? && self.skill(new_name)?.is_none(),
            "Choose an unused skill name and check the skill folders.");
        let raw = fs::read_to_string(&file)?;
        anyhow::ensure!(Skill::parse(&raw)? == *previous, "The skill changed. Review it again.");
        let mut renamed = String::new();
        let mut found = false;
        for line in raw.split_inclusive('\n') {
            if !found && line.trim_start().starts_with("name:") {
                renamed.push_str(&format!("name: {new_name}"));
                renamed.push_str(if line.ends_with("\r\n") { "\r\n" } else { "\n" });
                found = true;
            } else {
                renamed.push_str(line);
            }
        }
        anyhow::ensure!(found && Skill::parse(&renamed)? == next, "Check the skill name in SKILL.md.");
        fs::rename(&from, &to)?;
        if let Err(e) = write_atomic(&to.join("SKILL.md"), renamed.as_bytes()) {
            fs::rename(&to, &from).context("Could not restore the original skill folder")?;
            return Err(e);
        }
        Ok(())
    }

    /// Delete a library skill (deleting an override restores the built-in).
    pub fn delete_skill(&self, name: &str) -> Result<bool> {
        anyhow::ensure!(kk_core::valid_ident(name), "invalid skill name");
        let dir = self.skills_dir().join(name);
        anyhow::ensure!(!self.skills_dir().is_symlink() && !dir.is_symlink()
            && !dir.join("SKILL.md").is_symlink(), "Check the skill folder for links.");
        if dir.join("SKILL.md").is_file() {
            std::fs::remove_dir_all(dir)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// All eval cases: built-in, `evals/*.toml`, and `skills/*/evals/*.toml`.
    /// The file of a user eval case: in the library (`evals/`) or in a
    /// skill (`skills/<name>/evals/`). None for a built-in case that has no
    /// file that overrides it.
    pub fn eval_file(&self, id: &str) -> Option<PathBuf> {
        let mut dirs = vec![self.evals_dir()];
        if let Ok(rd) = std::fs::read_dir(self.skills_dir()) {
            dirs.extend(rd.flatten().map(|d| d.path().join("evals")));
        }
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for f in rd.flatten() {
                let p = f.path();
                if p.extension().is_some_and(|x| x == "toml")
                    && std::fs::read_to_string(&p)
                        .ok()
                        .and_then(|t| toml::from_str::<EvalCase>(&t).ok())
                        .is_some_and(|e| e.id == id)
                {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn evals(&self) -> Result<Vec<(EvalCase, Source)>> {
        let mut out: Vec<(EvalCase, Source)> = kk_core::builtin::evals()
            .into_iter()
            .map(|e| (e, Source::Builtin))
            .collect();
        let add = |e: EvalCase, out: &mut Vec<(EvalCase, Source)>| {
            if let Err(err) = e.validate() {
                tracing::warn!("skipping eval {}: {err:#}", e.id);
                return;
            }
            if let Some(slot) = out.iter_mut().find(|(b, _)| b.id == e.id) {
                *slot = (e, Source::Override);
            } else {
                out.push((e, Source::Library));
            }
        };
        for e in load_dir::<EvalCase>(&self.evals_dir())? {
            add(e, &mut out);
        }
        if let Ok(rd) = std::fs::read_dir(self.skills_dir()) {
            for d in rd.flatten() {
                let name = d.file_name().to_string_lossy().to_string();
                for mut e in load_dir::<EvalCase>(&d.path().join("evals"))? {
                    e.skill.get_or_insert(name.clone());
                    add(e, &mut out);
                }
            }
        }
        Ok(out)
    }

    pub fn templates(&self) -> Result<Vec<(Template, Source)>> {
        let mut out: Vec<(Template, Source)> = kk_core::builtin::templates()
            .into_iter()
            .map(|t| (t, Source::Builtin))
            .collect();
        for t in load_dir::<Template>(&self.root.join("templates"))? {
            if let Some(slot) = out.iter_mut().find(|(b, _)| b.id == t.id) {
                *slot = (t, Source::Override);
            } else {
                out.push((t, Source::Library));
            }
        }
        Ok(out)
    }
}

/// Load every `*.toml` in a directory, skipping (and logging) broken files so
/// one bad edit does not take the whole library down.
fn load_dir<T: serde::de::DeserializeOwned>(dir: &Path) -> Result<Vec<T>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    for p in paths {
        match fsutil::read_toml::<T>(&p) {
            Ok(v) => out.push(v),
            Err(e) => tracing::warn!("skipping {}: {e:#}", p.display()),
        }
    }
    Ok(out)
}

/// Load every `<dir>/<name>/SKILL.md`, skipping broken ones.
pub fn load_skill_dir(dir: &Path) -> Result<Vec<Skill>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path().join("SKILL.md")))
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    for p in paths {
        match std::fs::read_to_string(&p)
            .map_err(anyhow::Error::from)
            .and_then(|t| Skill::parse(&t))
        {
            Ok(s) => {
                let folder = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if s.name != folder {
                    tracing::warn!(
                        "skipping {}: name {:?} doesn't match its folder",
                        p.display(),
                        s.name
                    );
                    continue;
                }
                out.push(s)
            }
            Err(e) => tracing::warn!("skipping {}: {e:#}", p.display()),
        }
    }
    Ok(out)
}

/// Save a skill. A different existing version is kept in the skill's
/// `history/` folder first (nothing is lost when a skill is edited,
/// promoted or replaced).
pub fn save_skill_to(dir: &Path, skill: &Skill) -> Result<()> {
    skill.validate()?;
    let path = dir.join(&skill.name).join("SKILL.md");
    let new = skill.to_markdown();
    if let Ok(old) = std::fs::read_to_string(&path) {
        if old == new {
            return Ok(());
        }
        let hist = dir.join(&skill.name).join("history");
        std::fs::create_dir_all(&hist)?;
        write_atomic(
            &hist.join(format!("{}.md", kk_core::now().format("%Y%m%d-%H%M%S%.3f"))),
            old.as_bytes(),
        )?;
    }
    write_atomic(&path, new.as_bytes())
}

/// Earlier versions of a skill, newest first: (file name, content).
pub fn skill_history(dir: &Path, name: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(dir.join(name).join("history"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            Some((
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(e.path()).ok()?,
            ))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

fn backup_home_config(root: &Path, from_version: u32) -> Result<()> {
    let dir = root.join("backups").join(format!(
        "schema-{from_version}-{}",
        kk_core::now().format("%Y%m%d-%H%M%S")
    ));
    std::fs::create_dir_all(&dir)?;
    for f in ["kodokuru.toml", "engines.toml", "vault.json"] {
        let p = root.join(f);
        if p.exists() {
            std::fs::copy(&p, dir.join(f))?;
        }
    }
    Ok(())
}

fn json_to_toml(v: &serde_json::Value) -> Result<toml_edit::Value> {
    use serde_json::Value as J;
    Ok(match v {
        J::String(s) => s.as_str().into(),
        J::Bool(b) => (*b).into(),
        J::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().context("number")?.into(),
        },
        J::Array(items) => {
            let mut a = toml_edit::Array::new();
            for i in items {
                a.push(json_to_toml(i)?);
            }
            a.into()
        }
        J::Object(map) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, v) in map {
                if !v.is_null() {
                    t.insert(k, json_to_toml(v)?);
                }
            }
            t.into()
        }
        J::Null => anyhow::bail!("null"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_are_edited_without_losing_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
        h.save_engines_raw("# my notes\ndefault_chat = \"local\"\n\n[[engine]]\nid = \"local\" # the Mac\nbase_url = \"http://10.0.0.2:8000/v1\"\ncontext_window = 65536\n").unwrap();
        let add = |j: serde_json::Value, def: bool| h.upsert_engine(j.as_object().unwrap(), def);
        let f = add(
            serde_json::json!({"id": "claude", "backend": "claude_code", "model": "opus"}),
            false,
        )
        .unwrap();
        assert_eq!(f.default_chat, "local", "an existing default stays");
        assert_eq!(f.engines.len(), 2);
        // Editing changes only the given keys; null removes one.
        let f = add(serde_json::json!({"id": "local", "model": "qwen", "notes": null, "extra": {"top_k": 20}}), true).unwrap();
        let local = f.engines.iter().find(|e| e.id == "local").unwrap();
        assert_eq!(
            (local.model.as_str(), local.context_window),
            ("qwen", 65536)
        );
        assert_eq!(
            local.extra.get("top_k").and_then(|v| v.as_integer()),
            Some(20)
        );
        let raw = h.engines_raw().unwrap();
        assert!(
            raw.contains("# my notes") && raw.contains("# the Mac"),
            "comments kept:\n{raw}"
        );
        // Invalid input is refused and nothing is written.
        assert!(add(
            serde_json::json!({"id": "bad", "backend": "claude_code", "temperature": 0.5}),
            false
        )
        .is_err());
        assert!(add(serde_json::json!({"id": "no spaces"}), false).is_err());
        assert_eq!(h.load_engines().unwrap().engines.len(), 2);
        // Removing the default picks the next chat engine.
        let f = h.remove_engine("local").unwrap();
        assert_eq!((f.default_chat.as_str(), f.engines.len()), ("claude", 1));
    }

    #[test]
    fn open_creates_layout_and_is_idempotent() {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
        assert!(h.engines_path().exists());
        assert!(h.load_engines().unwrap().engines.is_empty());
        let id = h.settings.home_id.clone();
        let h2 = Home::open(&h.root, &h.cache).unwrap();
        assert_eq!(h2.settings.home_id, id);
        assert!(h
            .root
            .join("machines")
            .join(format!("{}.toml", h.machine.machine_id))
            .exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&h.root).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&h.cache).unwrap().permissions().mode() & 0o777,
                0o700
            );
            // A shared folder that already existed is left alone.
            let shared = d.path().join("shared");
            std::fs::create_dir(&shared).unwrap();
            std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
            Home::open(&d.path().join("home2"), &shared).unwrap();
            assert_eq!(
                std::fs::metadata(&shared).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
    }

    #[test]
    fn library_skill_overrides_builtin() {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
        let mut s = h.skill("debugging").unwrap().unwrap();
        s.body = "custom".into();
        h.save_skill(&s).unwrap();
        let skills = h.skills().unwrap();
        let (dbg, src) = skills.iter().find(|(s, _)| s.name == "debugging").unwrap();
        assert_eq!(dbg.body.trim(), "custom");
        assert_eq!(*src, Source::Override);
        h.delete_skill("debugging").unwrap();
        assert_ne!(h.skill("debugging").unwrap().unwrap().body.trim(), "custom");
    }

    #[test]
    fn skill_evals_are_found() {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
        let n = h.evals().unwrap().len();
        let ev = h.skills_dir().join("debugging").join("evals");
        std::fs::create_dir_all(&ev).unwrap();
        std::fs::write(ev.join("x.toml"), "id = \"my-case\"\nprompt = \"p\"\n[[checks]]\nkind = \"reply_contains\"\npattern = \"x\"\n").unwrap();
        let all = h.evals().unwrap();
        assert_eq!(all.len(), n + 1);
        assert_eq!(
            all.iter()
                .find(|(e, _)| e.id == "my-case")
                .unwrap()
                .0
                .skill
                .as_deref(),
            Some("debugging")
        );
    }

    #[test]
    fn single_instance_lock() {
        let d = tempfile::tempdir().unwrap();
        let h = Home::open(&d.path().join("home"), &d.path().join("cache")).unwrap();
        let l = h.lock().unwrap();
        assert!(l.is_some());
        assert!(h.lock().unwrap().is_none());
        drop(l);
        assert!(h.lock().unwrap().is_some());
    }

    #[test]
    fn newer_schema_refused() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("home");
        let h = Home::open(&root, &d.path().join("cache")).unwrap();
        let mut s = h.settings.clone();
        s.schema_version = 99;
        fsutil::write_toml(&h.settings_path(), &s).unwrap();
        assert!(Home::open(&root, &d.path().join("cache")).is_err());
    }

    #[test]
    fn skill_versions_are_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let mk = |body: &str| {
            Skill::parse(&format!(
                "---\nname: demo\ndescription: Use when testing.\n---\n{body}\n"
            ))
            .unwrap()
        };
        save_skill_to(tmp.path(), &mk("v1")).unwrap();
        save_skill_to(tmp.path(), &mk("v1")).unwrap();
        assert!(
            skill_history(tmp.path(), "demo").is_empty(),
            "no new version for identical content"
        );
        save_skill_to(tmp.path(), &mk("v2")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        save_skill_to(tmp.path(), &mk("v3")).unwrap();
        let h = skill_history(tmp.path(), "demo");
        assert_eq!(h.len(), 2);
        assert!(
            h[0].1.contains("v2") && h[1].1.contains("v1"),
            "newest first"
        );
    }
}
