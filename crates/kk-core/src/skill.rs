//! Skills: packaged know-how an agent loads on demand (progressive
//! disclosure). The agent always sees each skill's one-line description;
//! the body is loaded with `use_skill` only when relevant, and loading a
//! skill can unlock extra tool groups.
//!
//! On disk a skill is a folder with `SKILL.md`:
//!
//! ```text
//! ---
//! name: debugging
//! description: Use when something fails or behaves unexpectedly …
//! tools: [env]
//! ---
//! # Body in Markdown …
//! ```
//!
//! plus optional `evals/*.toml` (see [`crate::eval`]) and other files.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// Tool groups unlocked while this skill is loaded.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Markdown instructions.
    pub body: String,
}

impl Skill {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::valid_ident(&self.name) && !self.name.contains('.'),
            "skill name {:?} must be lowercase letters, digits, - or _",
            self.name
        );
        anyhow::ensure!(
            !self.description.trim().is_empty(),
            "skill {} needs a description",
            self.name
        );
        anyhow::ensure!(
            self.description.len() <= 400,
            "skill {}: keep the description under 400 characters",
            self.name
        );
        anyhow::ensure!(
            !self.body.trim().is_empty(),
            "skill {} has no instructions",
            self.name
        );
        Ok(())
    }

    /// Rough token count of the body (≈3.5 chars/token).
    pub fn approx_tokens(&self) -> usize {
        self.body.len() * 2 / 7
    }

    pub fn parse(src: &str) -> anyhow::Result<Skill> {
        let src = src.trim_start_matches('\u{feff}');
        let rest = src
            .strip_prefix("---")
            .ok_or_else(|| anyhow::anyhow!("SKILL.md must start with a --- frontmatter block"))?;
        let end = rest
            .find("\n---")
            .ok_or_else(|| anyhow::anyhow!("unterminated frontmatter"))?;
        let (front, body) = (&rest[..end], &rest[end + 4..]);
        let body = body
            .trim_start_matches(['-', '\r'])
            .trim_start_matches('\n');
        let mut name = String::new();
        let mut description = String::new();
        let mut tools = Vec::new();
        for line in front.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "name" => name = unquote(v),
                "description" => description = unquote(v),
                "tools" => tools = parse_list(v),
                _ => {}
            }
        }
        let s = Skill {
            name,
            description,
            tools,
            body: body.trim().to_string() + "\n",
        };
        s.validate()?;
        Ok(s)
    }

    pub fn to_markdown(&self) -> String {
        let mut s = format!(
            "---\nname: {}\ndescription: {}\n",
            self.name,
            self.description.replace('\n', " ")
        );
        if !self.tools.is_empty() {
            s.push_str(&format!("tools: [{}]\n", self.tools.join(", ")));
        }
        s.push_str("---\n\n");
        s.push_str(self.body.trim());
        s.push('\n');
        s
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

fn parse_list(v: &str) -> Vec<String> {
    v.trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|s| unquote(s.trim()))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Words that carry meaning in a description (for overlap detection).
pub fn description_words(d: &str) -> std::collections::BTreeSet<String> {
    const STOP: &[&str] = &[
        "the", "a", "an", "and", "or", "to", "of", "for", "in", "on", "with", "when", "use", "is",
        "it", "this", "that", "be", "as", "by", "any", "from", "at", "are", "you", "your", "into",
        "about", "not",
    ];
    d.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// Jaccard similarity of two descriptions' meaningful words.
pub fn description_overlap(a: &str, b: &str) -> f32 {
    let (wa, wb) = (description_words(a), description_words(b));
    if wa.is_empty() || wb.is_empty() {
        return 0.0;
    }
    let inter = wa.intersection(&wb).count() as f32;
    inter / (wa.len() + wb.len()) as f32 * 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let src = "---\nname: debugging\ndescription: \"Use when tests fail\"\ntools: [env, state]\n---\n\n# Debugging\nReproduce first.\n";
        let s = Skill::parse(src).unwrap();
        assert_eq!(s.name, "debugging");
        assert_eq!(s.description, "Use when tests fail");
        assert_eq!(s.tools, vec!["env", "state"]);
        assert!(s.body.starts_with("# Debugging"));
        assert_eq!(Skill::parse(&s.to_markdown()).unwrap(), s);
    }

    #[test]
    fn rejects_bad() {
        assert!(Skill::parse("no frontmatter").is_err());
        assert!(Skill::parse("---\nname: x\n---\nbody").is_err()); // no description
        assert!(Skill::parse("---\nname: Bad Name\ndescription: d\n---\nbody").is_err());
    }

    #[test]
    fn overlap() {
        assert!(
            description_overlap(
                "Review code changes for bugs",
                "Review code changes and find bugs"
            ) > 0.6
        );
        assert!(description_overlap("Write reports", "Run a tabletop game") < 0.2);
    }
}
