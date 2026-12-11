//! The skill doctor: usage, size and overlap of skills, so the library
//! stays small, distinct and useful.

use anyhow::Result;
use kk_core::skill::description_overlap;
use kk_core::Skill;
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
    let skills = w.skills()?;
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
            match lib {
                None => f.push("only in this workspace".into()),
                Some((l, _)) if l != s => f.push("differs from library".into()),
                _ => {}
            }
            SkillReport {
                skill: s.clone(),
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
