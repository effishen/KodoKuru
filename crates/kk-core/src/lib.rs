//! Shared domain types for KodoKuru: configuration files, the event model,
//! tasks, checklists and the built-in templates/roles shipped with the app.

pub mod builtin;
pub mod config;
pub mod eval;
pub mod event;
pub mod host;
pub mod release;
pub mod skill;
pub mod task;

pub use config::*;
pub use eval::{Check, EvalCase};
pub use event::*;
pub use kk_llm::{crypto, short_id, valid_ident};
pub use skill::Skill;
pub use task::*;

/// Current on-disk schema version of a home folder and of a workspace.
/// Bump when the layout or database schema changes and add a migration.
pub const HOME_SCHEMA_VERSION: u32 = 2;
pub const WORKSPACE_SCHEMA_VERSION: u32 = 2;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Timestamp = chrono::DateTime<chrono::Utc>;

pub fn now() -> Timestamp {
    chrono::Utc::now()
}

/// Turn a display name into a safe identifier / folder name.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "untitled".into()
    } else {
        out.chars().take(48).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_basic() {
        assert_eq!(slugify("My Cool Project!"), "my-cool-project");
        assert_eq!(slugify("  "), "untitled");
        assert_eq!(slugify("a//b"), "a-b");
    }

    #[test]
    fn idents() {
        assert!(valid_ident("qwen3-coder"));
        assert!(!valid_ident("../etc"));
        assert!(!valid_ident(""));
        assert!(!valid_ident(".hidden"));
    }
}
