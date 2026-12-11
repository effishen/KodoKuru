//! Checkpoints of the workspace files, for rewind.
//!
//! Files are stored content-addressed under `checkpoints/objects/` (each
//! distinct content once, however many checkpoints contain it), with one
//! small index per checkpoint. Unchanged files are recognised by size and
//! modification time, so a checkpoint of a large, mostly unchanged
//! workspace is quick. Restoring makes `files/` exactly match the
//! checkpoint (symlinks included). Lives inside the workspace, so it
//! travels with it.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Files larger than this are left out (and listed as skipped).
pub const MAX_FILE: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink: Option<String>,
    pub size: u64,
    pub mode: u32,
    pub mtime: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: String,
    pub label: String,
    pub created: kk_core::Timestamp,
    /// Event seq when it was taken (rewinding the conversation goes back here).
    pub seq: i64,
    pub auto: bool,
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub skipped: Vec<String>,
}

impl Checkpoint {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

pub struct Checkpoints {
    root: PathBuf,
}

impl Checkpoints {
    pub fn new(workspace_root: &Path) -> Self {
        Self {
            root: workspace_root.join("checkpoints"),
        }
    }

    fn index_dir(&self) -> PathBuf {
        self.root.join("index")
    }

    fn object(&self, sha: &str) -> PathBuf {
        self.root.join("objects").join(&sha[..2]).join(&sha[2..])
    }

    pub fn list(&self) -> Result<Vec<Checkpoint>> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.index_dir()) else {
            return Ok(out);
        };
        for e in rd.flatten() {
            if let Ok(t) = std::fs::read_to_string(e.path()) {
                if let Ok(c) = serde_json::from_str::<Checkpoint>(&t) {
                    out.push(c);
                }
            }
        }
        out.sort_by_key(|c| c.created);
        Ok(out)
    }

    pub fn get(&self, id: &str) -> Result<Checkpoint> {
        anyhow::ensure!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "bad checkpoint id"
        );
        let t = std::fs::read_to_string(self.index_dir().join(format!("{id}.json")))
            .with_context(|| format!("no checkpoint {id}"))?;
        Ok(serde_json::from_str(&t)?)
    }

    /// Snapshot `files_dir` now.
    pub fn create(
        &self,
        files_dir: &Path,
        label: &str,
        seq: i64,
        auto: bool,
    ) -> Result<Checkpoint> {
        let prev: std::collections::HashMap<String, FileEntry> = self
            .list()?
            .into_iter()
            .last()
            .map(|c| c.files.into_iter().map(|f| (f.path.clone(), f)).collect())
            .unwrap_or_default();
        let mut files = Vec::new();
        let mut skipped = Vec::new();
        for e in walkdir::WalkDir::new(files_dir)
            .follow_links(false)
            .sort_by_file_name()
        {
            let e = e?;
            if e.depth() == 0 {
                continue;
            }
            let rel = e
                .path()
                .strip_prefix(files_dir)?
                .to_string_lossy()
                .into_owned();
            let meta = e.path().symlink_metadata()?;
            use std::os::unix::fs::MetadataExt;
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(e.path())?.to_string_lossy().into_owned();
                files.push(FileEntry {
                    path: rel,
                    sha256: None,
                    symlink: Some(target),
                    size: 0,
                    mode: 0o777,
                    mtime: meta.mtime(),
                });
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            if meta.len() > MAX_FILE {
                skipped.push(rel);
                continue;
            }
            let (size, mtime, mode) = (meta.len(), meta.mtime(), meta.mode() & 0o7777);
            // Unchanged since the previous checkpoint: reuse its hash.
            let sha = match prev.get(&rel) {
                Some(p)
                    if p.size == size
                        && p.mtime == mtime
                        && p.sha256.as_ref().is_some_and(|s| self.object(s).exists()) =>
                {
                    p.sha256.clone().unwrap()
                }
                _ => {
                    let bytes = std::fs::read(e.path())?;
                    let sha = hex::encode(Sha256::digest(&bytes));
                    let obj = self.object(&sha);
                    if !obj.exists() {
                        std::fs::create_dir_all(obj.parent().unwrap())?;
                        let tmp = obj.with_extension("tmp");
                        std::fs::write(&tmp, &bytes)?;
                        std::fs::rename(&tmp, &obj)?;
                    }
                    sha
                }
            };
            files.push(FileEntry {
                path: rel,
                sha256: Some(sha),
                symlink: None,
                size,
                mode,
                mtime,
            });
        }
        let n = self.list()?.len() + 1;
        let c = Checkpoint {
            id: format!("cp-{n}-{}", kk_core::now().format("%Y%m%d%H%M%S")),
            label: label.chars().take(120).collect(),
            created: kk_core::now(),
            seq,
            auto,
            files,
            skipped,
        };
        std::fs::create_dir_all(self.index_dir())?;
        std::fs::write(
            self.index_dir().join(format!("{}.json", c.id)),
            serde_json::to_vec_pretty(&c)?,
        )?;
        Ok(c)
    }

    /// Make `files_dir` exactly match checkpoint `id`. The caller should
    /// checkpoint the current state first, so this can be undone.
    pub fn restore(&self, id: &str, files_dir: &Path) -> Result<()> {
        let c = self.get(id)?;
        let wanted: std::collections::HashSet<&str> =
            c.files.iter().map(|f| f.path.as_str()).collect();
        let skipped: std::collections::HashSet<&str> =
            c.skipped.iter().map(String::as_str).collect();
        // Remove what the checkpoint doesn't have (deepest first).
        let mut present: Vec<PathBuf> = walkdir::WalkDir::new(files_dir)
            .follow_links(false)
            .contents_first(true)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.depth() > 0)
            .map(|e| e.into_path())
            .collect();
        present.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for p in present {
            let rel = p.strip_prefix(files_dir)?.to_string_lossy().into_owned();
            let meta = p.symlink_metadata()?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                if !c
                    .files
                    .iter()
                    .any(|f| f.path.starts_with(&format!("{rel}/")))
                {
                    let _ = std::fs::remove_dir(&p);
                }
            } else if !wanted.contains(rel.as_str()) && !skipped.contains(rel.as_str()) {
                std::fs::remove_file(&p)?;
            }
        }
        for f in &c.files {
            let dest = kk_core_safe_join(files_dir, &f.path)?;
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if let Some(target) = &f.symlink {
                if std::fs::read_link(&dest).ok().as_deref() != Some(Path::new(target)) {
                    let _ = std::fs::remove_file(&dest);
                    std::os::unix::fs::symlink(target, &dest)?;
                }
                continue;
            }
            let sha = f.sha256.as_deref().context("entry without content")?;
            let same = std::fs::read(&dest)
                .map(|b| hex::encode(Sha256::digest(&b)) == sha)
                .unwrap_or(false);
            if !same {
                if dest
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_symlink())
                {
                    std::fs::remove_file(&dest)?;
                }
                let obj = self.object(sha);
                if !obj.exists() {
                    bail!(
                        "checkpoint {id} is damaged: content of {} is missing",
                        f.path
                    );
                }
                std::fs::copy(&obj, &dest)?;
            }
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(f.mode))?;
        }
        Ok(())
    }

    /// Keep the newest `keep` automatic checkpoints (manual ones stay), and
    /// remove content no checkpoint refers to any more.
    pub fn prune(&self, keep: usize) -> Result<()> {
        let all = self.list()?;
        let autos: Vec<&Checkpoint> = all.iter().filter(|c| c.auto).collect();
        let drop: Vec<&Checkpoint> = autos
            .iter()
            .take(autos.len().saturating_sub(keep))
            .copied()
            .collect();
        if drop.is_empty() {
            return Ok(());
        }
        for c in &drop {
            let _ = std::fs::remove_file(self.index_dir().join(format!("{}.json", c.id)));
        }
        let live: std::collections::HashSet<String> = self
            .list()?
            .into_iter()
            .flat_map(|c| c.files.into_iter().filter_map(|f| f.sha256))
            .collect();
        for e in walkdir::WalkDir::new(self.root.join("objects"))
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let p = e.path();
            let name = format!(
                "{}{}",
                p.parent()
                    .and_then(|d| d.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            if !live.contains(&name) {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(())
    }
}

fn kk_core_safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        !rel.starts_with('/') && !rel.split('/').any(|c| c == ".."),
        "bad path in checkpoint: {rel}"
    );
    Ok(root.join(rel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_and_restore_exactly() {
        let tmp = tempfile::tempdir().unwrap();
        let files = tmp.path().join("files");
        std::fs::create_dir_all(files.join("src")).unwrap();
        std::fs::write(files.join("src/a.rs"), "fn a() {}").unwrap();
        std::fs::write(files.join("README.md"), "hello").unwrap();
        std::os::unix::fs::symlink("/var/lib/kodokuru-local/target", files.join("target")).unwrap();
        let cps = Checkpoints::new(tmp.path());
        let c1 = cps.create(&files, "before", 10, true).unwrap();
        assert_eq!(c1.files.len(), 3);
        // Change, add, delete.
        std::fs::write(files.join("src/a.rs"), "fn a() { broken }").unwrap();
        std::fs::create_dir_all(files.join("new")).unwrap();
        std::fs::write(files.join("new/b.rs"), "x").unwrap();
        std::fs::remove_file(files.join("README.md")).unwrap();
        let c2 = cps.create(&files, "after", 20, true).unwrap();
        cps.restore(&c1.id, &files).unwrap();
        assert_eq!(
            std::fs::read_to_string(files.join("src/a.rs")).unwrap(),
            "fn a() {}"
        );
        assert_eq!(
            std::fs::read_to_string(files.join("README.md")).unwrap(),
            "hello"
        );
        assert!(
            !files.join("new").exists(),
            "files and folders added later are gone"
        );
        assert_eq!(
            std::fs::read_link(files.join("target")).unwrap(),
            Path::new("/var/lib/kodokuru-local/target")
        );
        // And forward again.
        cps.restore(&c2.id, &files).unwrap();
        assert_eq!(
            std::fs::read_to_string(files.join("new/b.rs")).unwrap(),
            "x"
        );
        assert!(!files.join("README.md").exists());
        // Content is stored once.
        let objects = walkdir::WalkDir::new(tmp.path().join("checkpoints/objects"))
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .count();
        assert_eq!(objects, 4, "a.rs twice, README, b.rs");
        // Pruning keeps what live checkpoints need.
        cps.prune(1).unwrap();
        assert_eq!(cps.list().unwrap().len(), 1);
        cps.restore(&c2.id, &files).unwrap();
    }
}
