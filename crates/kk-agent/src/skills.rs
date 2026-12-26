//! The skill doctor: usage, size and overlap of skills, so the library
//! stays small, distinct and useful.

use anyhow::Result;
use kk_core::skill::description_overlap;
use kk_core::{Skill, SkillActivation, SkillRules};
use kk_home::Source;
use serde::Serialize;
use std::collections::HashMap;

use crate::runtime::Runtime;

/// Skills larger than this many tokens get flagged.
pub const LARGE_TOKENS: usize = 900;
/// Description overlap at or above this is flagged.
pub const OVERLAP: f32 = 0.5;

#[derive(Debug, Clone, Serialize)]
pub struct SkillReport {
    pub skill: Skill,
    pub revision: String,
    pub library_revision: Option<String>,
    pub source: Option<Source>,
    pub tokens: usize,
    pub uses: u64,
    pub last_used: Option<String>,
    /// Workspaces that contain this skill.
    pub workspaces: u32,
    pub evals: u32,
    pub flags: Vec<String>,
}

fn flags(skill: &Skill, uses: u64, evals: u32, others: &[&Skill]) -> Vec<String> {
    let mut f = Vec::new();
    if uses == 0 {
        f.push("never used".to_string());
    }
    if skill.approx_tokens() > LARGE_TOKENS {
        f.push(format!("large (~{} tokens)", skill.approx_tokens()));
    }
    for o in others {
        if o.name != skill.name
            && description_overlap(&skill.description, &o.description) >= OVERLAP
        {
            f.push(format!("overlaps `{}`", o.name));
        }
    }
    if evals == 0 {
        f.push("no evals".to_string());
    }
    f
}

/// Library view: every built-in and library skill with usage across all
/// workspaces.
pub async fn library_report(rt: &Runtime) -> Result<Vec<SkillReport>> {
    let skills = rt.home.skills()?;
    let evals = rt.home.evals()?;
    let mut uses: HashMap<String, (u64, Option<String>)> = HashMap::new();
    let mut present: HashMap<String, u32> = HashMap::new();
    for w in rt.workspaces().await {
        for (name, n, last) in w.store().skill_usage().unwrap_or_default() {
            let e = uses.entry(name).or_default();
            e.0 += n;
            if e.1.as_deref().is_none_or(|l| l < last.as_str()) {
                e.1 = Some(last);
            }
        }
        for s in w.skills().unwrap_or_default() {
            *present.entry(s.name).or_default() += 1;
        }
    }
    let all: Vec<&Skill> = skills.iter().map(|(s, _)| s).collect();
    Ok(skills
        .iter()
        .map(|(s, src)| {
            let (n, last) = uses.get(&s.name).cloned().unwrap_or_default();
            let ev = evals
                .iter()
                .filter(|(e, _)| e.skill.as_deref() == Some(s.name.as_str()))
                .count() as u32;
            SkillReport {
                skill: s.clone(),
                revision: revision(s),
                library_revision: Some(revision(s)),
                source: Some(*src),
                tokens: s.approx_tokens(),
                uses: n,
                last_used: last,
                workspaces: present.get(&s.name).copied().unwrap_or(0),
                evals: ev,
                flags: flags(s, n, ev, &all),
            }
        })
        .collect())
}

/// Workspace view: the skills in one workspace with their use there.
pub fn workspace_report(rt: &Runtime, w: &crate::Workspace) -> Result<Vec<SkillReport>> {
    // Keep disabled or shadowed local copies manageable in the UI.
    let skills = w.dir().skills()?;
    let library = rt.home.skills()?;
    let evals = rt.home.evals()?;
    let usage = w.store().skill_usage()?;
    let all: Vec<&Skill> = skills.iter().collect();
    Ok(skills
        .iter()
        .map(|s| {
            let (n, last) = usage
                .iter()
                .find(|(k, _, _)| k == &s.name)
                .map(|(_, n, l)| (*n, Some(l.clone())))
                .unwrap_or((0, None));
            let lib = library.iter().find(|(l, _)| l.name == s.name);
            let ev = evals
                .iter()
                .filter(|(e, _)| e.skill.as_deref() == Some(s.name.as_str()))
                .count() as u32;
            let mut f = flags(s, n, ev, &all);
            match rt.activation(&s.name) {
                SkillActivation::Disabled => f.push("disabled globally".into()),
                SkillActivation::Always => f.push("always uses library instructions".into()),
                SkillActivation::OnDemand => {}
            }
            match lib {
                None => f.push("only in this workspace".into()),
                Some((l, _)) if l != s => f.push("differs from library".into()),
                _ => {}
            }
            SkillReport {
                skill: s.clone(),
                revision: revision(s),
                library_revision: lib.map(|(l, _)| revision(l)),
                source: lib.map(|(_, src)| *src),
                tokens: s.approx_tokens(),
                uses: n,
                last_used: last,
                workspaces: 1,
                evals: ev,
                flags: f,
            }
        })
        .collect())
}

/// Optimistic concurrency token for the exact skill displayed in the UI.
pub fn revision(s: &Skill) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(s.to_markdown()))
}

/// Snapshot used by the admin review. The target and the local copies
/// must still be the same when the admin responds.
#[derive(PartialEq)]
pub struct SharedChange {
    pub skill: Skill,
    pub new_name: Option<String>,
    pub copies: Vec<(String, String)>,
    pub history: usize,
    pub activation: SkillActivation,
}

impl Runtime {
    pub async fn review_shared_change(&self, name: &str, new: Option<&str>) -> Result<SharedChange> {
        use anyhow::ensure;
        ensure!(kk_core::valid_ident(name) && !name.contains('.'), "Invalid skill name.");
        let (skill, source) = self.home.skills()?.into_iter()
            .find(|(s, _)| s.name == name)
            .ok_or_else(|| anyhow::anyhow!("No shared skill with that name."))?;
        ensure!(source == Source::Library, "Only custom shared skills can be changed this way. Manage built-ins in Settings.");
        let root = self.home.skills_dir();
        let folder = root.join(name);
        ensure!(!root.is_symlink() && !folder.is_symlink()
            && !folder.join("SKILL.md").is_symlink() && !folder.join("history").is_symlink(),
            "Check the shared skill folder for links.");
        if let Some(next) = new {
            ensure!(kk_core::valid_ident(next) && next.bytes().all(|b|
                b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'),
                "Use lowercase letters, digits, hyphens or underscores.");
            ensure!(self.home.skill(next)?.is_none() && !root.join(next).is_symlink()
                && !root.join(next).try_exists()? && !self.rules().modes.contains_key(next),
                "That name is already in use. Choose another name.");
        } else {
            for item in std::fs::read_dir(&folder)? {
                let item = item?;
                ensure!((item.file_name() == "SKILL.md" && item.file_type()?.is_file())
                    || (item.file_name() == "history" && item.file_type()?.is_dir()),
                    "This skill has additional files. Review them before deleting it in Settings.");
            }
        }
        let mut copies = Vec::new();
        for w in self.workspaces().await {
            if w.skills_dir().join(name).join("SKILL.md").is_file() {
                copies.push((w.id().to_owned(), w.name()));
            }
        }
        copies.sort();
        Ok(SharedChange {
            skill,
            new_name: new.map(str::to_owned),
            copies,
            history: kk_home::skill_history(&root, name).len(),
            activation: self.activation(name),
        })
    }

    /// Caller holds skill_guard. Move activation with a rename. On deletion
    /// clear the rule so a future skill cannot inherit automatic activation.
    pub fn change_library_entry(&self, skill: &Skill, new: Option<&str>) -> Result<()> {
        use anyhow::ensure;
        let name = &skill.name;
        ensure!(self.home.skill(name)?.as_ref() == Some(skill), "The skill changed. Review it again.");
        let before = self.rules();
        let mut next = before.clone();
        if let Some(mode) = next.modes.remove(name) {
            if let Some(dest) = new {
                next.modes.insert(dest.to_owned(), mode);
            }
        }
        if next != before {
            self.home.save_skill_rules(&before, &next)?;
        }
        let changed = if let Some(dest) = new {
            self.home.rename_skill(skill, dest)
        } else {
            self.home.delete_skill(name).and_then(|deleted| {
                ensure!(deleted, "The shared skill is no longer available.");
                Ok(())
            })
        };
        if let Err(e) = changed {
            if next != before {
                self.home.save_skill_rules(&next, &before)?;
            }
            return Err(e);
        }
        *self.skill_rules.write().unwrap() = next;
        self.publish(None, crate::Live::SkillsChanged);
        Ok(())
    }
}

// A shared skill is visible to every account and may reach another engine.
// Apply the same check to proposals, promotions, edits and eval winners.
impl Runtime {
    pub fn activation(&self, name: &str) -> SkillActivation {
        self.skill_rules.read().unwrap().activation(name)
    }

    pub fn rules(&self) -> SkillRules {
        self.skill_rules.read().unwrap().clone()
    }

    /// Caller holds skill_guard. Compare the form, memory and portable settings.
    pub fn save_rules(&self, expected: &SkillRules, next: SkillRules) -> Result<()> {
        anyhow::ensure!(&self.rules() == expected, "Skill settings changed. Open Settings again.");
        self.home.save_skill_rules(expected, &next)?;
        *self.skill_rules.write().unwrap() = next;
        self.publish(None, crate::Live::SkillsChanged);
        Ok(())
    }

    pub async fn check_library_skill(&self, s: &Skill) -> Result<()> {
        use anyhow::ensure;
        s.validate()?;
        ensure!(
            !self.is_locked().await,
            "Unlock KodoKuru before sharing a skill."
        );
        ensure!(
            s.tools
                .iter()
                .all(|t| crate::tools::GROUPS.iter().any(|(g, _)| g == t)),
            "Remove unknown tool groups before sharing."
        );
        ensure!(
            !s.description.contains(['\n', '\r']) && !s.description.chars().any(char::is_control),
            "Use a single line for the skill description."
        );
        let text = s.to_markdown();
        ensure!(text.len() <= 65536, "Keep shared skills under 64 KiB.");
        ensure!(
            !self.contains_credential(&text).await?,
            "Sharing stopped. Remove credentials and use placeholders, then try again."
        );
        Ok(())
    }

    /// Check before sharing a skill or displaying a saved eval reply.
    pub async fn contains_credential(&self, text: &str) -> Result<bool> {
        use std::sync::LazyLock;
        static CREDENTIAL: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
            r#"(?ix)
            -----BEGIN[^\r\n]*PRIVATE\x20KEY----- |
            \bbearer\s+[a-z0-9_./+=-]{8,} |
            \b(?:sk-(?:proj-)?|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|AIza|AKIA|ASIA)[a-z0-9_-]{12,} |
            \beyJ[a-z0-9_-]{8,}\.[a-z0-9_-]{6,}\.[a-z0-9_-]+ |
            ://[^/\s:@]+:[^/\s@]+@ |
            \b(?:api[_-]?key|access[_-]?key|password|passwd|secret|client[_-]?secret|token|authorization|cookie)["']?\s*[:=]\s*["']?[a-z0-9_./+=%~-]{4,}
            "#).expect("credential patterns")
        });
        let has_value = |v: &str| {
            !v.is_empty()
                && if v.len() >= 6 {
                    text.contains(v)
                } else {
                    text.split(|ch: char| ch.is_whitespace() || "=:,;\"'".contains(ch))
                        .any(|word| word == v)
                }
        };
        let contains_secret = self
            .with_vault(|v| {
                Ok(v.names()
                    .iter()
                    .any(|name| v.get(name).is_some_and(&has_value)))
            })
            .await?;
        let contains_key = self.engines().await.engines.iter().any(|e| {
            if let Some(var) = e.api_key.strip_prefix("env:") {
                std::env::var(var).ok().as_deref().is_some_and(&has_value)
            } else {
                !e.api_key.starts_with("secret:") && has_value(&e.api_key)
            }
        });
        Ok(CREDENTIAL.is_match(text) || contains_secret || contains_key)
    }

    /// Caller holds skill_guard. Do not replace a different or unreadable file
    /// that appeared after review. Home keeps the previous version on edit.
    pub fn write_library_skill(&self, next: &Skill, expected: Option<&Skill>) -> Result<()> {
        let dir = self.home.skills_dir().join(&next.name);
        let file = dir.join("SKILL.md");
        anyhow::ensure!(
            !dir.is_symlink() && !file.is_symlink() && !dir.join("history").is_symlink(),
            "Choose a skill folder without links."
        );
        let current = self.home.skill(&next.name)?;
        anyhow::ensure!(
            current.as_ref() == expected,
            "The shared skill changed. Review the current version and try again."
        );
        if file.try_exists()? {
            let disk = Skill::parse(&std::fs::read_to_string(file)?)?;
            anyhow::ensure!(
                Some(&disk) == expected,
                "Check the existing skill file before replacing it."
            );
        }
        if self.activation(&next.name) == SkillActivation::Always {
            let rules = self.rules();
            let other: usize = self.home.skills()?.iter()
                .filter(|(s, _)| s.name != next.name && rules.activation(&s.name) == SkillActivation::Always)
                .map(|(s, _)| s.to_markdown().len()).sum();
            anyhow::ensure!(rules.instructions.len() + other + next.to_markdown().len() <= 65536,
                "Shorten the always-active skills or switch some to Load when relevant.");
        }
        self.home.save_skill(next)?;
        self.publish(None, crate::Live::SkillsChanged);
        Ok(())
    }
}
