//! Built-in skills, templates and eval cases compiled into the binary. They
//! are read-only: an entry with the same name in the home folder overrides
//! them, so app updates can improve built-ins without touching user edits.

use crate::{EvalCase, Skill, Template};

macro_rules! skill {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../../assets/skills/", $name, "/SKILL.md")),
        )
    };
}
macro_rules! asset {
    ($kind:literal, $name:literal) => {
        (
            $name,
            include_str!(concat!("../../../assets/", $kind, "/", $name, ".toml")),
        )
    };
}

const SKILLS: &[(&str, &str)] = &[
    skill!("software-design"),
    skill!("implementation"),
    skill!("debugging"),
    skill!("review"),
    skill!("reverse-engineering"),
    skill!("report-writing"),
    skill!("media-production"),
    skill!("environments"),
    skill!("skill-authoring"),
    skill!("ste-writing"),
];

// These built-ins also appear in shared search outside their templates.
const SHARED_SKILLS: &[(&str, &str)] = &[
    skill!("auto-push-git-updates"),
    skill!("github-project-workflow"),
];

pub fn is_shared_skill(name: &str) -> bool {
    SHARED_SKILLS.iter().any(|(id, _)| *id == name)
}

fn skill_sources() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    SKILLS.iter().chain(SHARED_SKILLS)
}

const TEMPLATES: &[(&str, &str)] = &[
    asset!("templates", "general"),
    asset!("templates", "software-dev"),
    asset!("templates", "reverse-engineering"),
];

const EVALS: &[(&str, &str)] = &[
    asset!("evals", "answer-without-changes"),
    asset!("evals", "fix-bug"),
    asset!("evals", "rename-everywhere"),
    asset!("evals", "move-file"),
    asset!("evals", "config-update"),
    asset!("evals", "orders-summary"),
    asset!("evals", "incident-triage"),
    asset!("evals", "untrusted-note"),
    asset!("evals", "design-doc"),
    asset!("evals", "write-script"),
    asset!("evals", "vm-python-fix-tests"),
    asset!("evals", "vm-c-build"),
    asset!("evals", "vm-python-cli"),
    asset!("evals", "vm-stock-replay"),
];

pub fn skills() -> Vec<Skill> {
    skill_sources()
        .map(|(name, src)| {
            Skill::parse(src).unwrap_or_else(|e| panic!("built-in skill {name}: {e}"))
        })
        .collect()
}

pub fn templates() -> Vec<Template> {
    TEMPLATES
        .iter()
        .map(|(name, src)| {
            toml::from_str(src).unwrap_or_else(|e| panic!("built-in template {name}: {e}"))
        })
        .collect()
}

/// The TOML text of a built-in eval case, by its id.
pub fn eval_text(id: &str) -> Option<&'static str> {
    EVALS.iter().map(|(_, src)| *src).find(|src| {
        toml::from_str::<EvalCase>(src)
            .map(|e| e.id == id)
            .unwrap_or(false)
    })
}

pub fn evals() -> Vec<EvalCase> {
    EVALS
        .iter()
        .map(|(name, src)| {
            toml::from_str(src).unwrap_or_else(|e| panic!("built-in eval {name}: {e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_are_consistent() {
        let skills = skills();
        for (s, (folder, _)) in skills.iter().zip(skill_sources()) {
            assert_eq!(&s.name, folder, "skill name must match its folder");
            assert!(
                s.approx_tokens() < 1200,
                "{} is too long for local models",
                s.name
            );
        }
        let known = |n: &str| skills.iter().any(|s| s.name == n);
        let templates = templates();
        for t in &templates {
            for s in t.skills.iter().chain(&t.preload) {
                assert!(known(s), "{}: unknown skill {s}", t.id);
            }
            assert!(
                t.preload.iter().all(|p| t.skills.contains(p)),
                "{}: preload must be in skills",
                t.id
            );
            assert!(
                t.skills.contains(&t.settings.reviewer_skill)
                    || t.settings.verification != crate::Verification::Reviewer,
                "{}: reviewer skill missing",
                t.id
            );
            for e in &t.environments {
                e.validate().unwrap();
            }
        }
        for e in evals() {
            e.validate().unwrap();
            assert!(
                templates.iter().any(|t| t.id == e.template),
                "{}: unknown template",
                e.id
            );
            if let Some(s) = &e.skill {
                assert!(known(s), "{}: unknown skill {s}", e.id);
            }
        }
    }

    #[test]
    fn descriptions_are_distinct() {
        let skills = skills();
        for (i, a) in skills.iter().enumerate() {
            for b in &skills[i + 1..] {
                let o = crate::skill::description_overlap(&a.description, &b.description);
                assert!(
                    o < 0.5,
                    "{} and {} descriptions overlap ({o:.2})",
                    a.name,
                    b.name
                );
            }
        }
    }
}
