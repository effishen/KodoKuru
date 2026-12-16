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
use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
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
    // Older indexes have only whole seconds. Rehash those files on first use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<(i64, i64, i64, u64)>,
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
        let rd = match std::fs::read_dir(self.index_dir()) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e.into()),
        };
        // Pruning must not discard objects referenced by an index it
        // could not read. Ignore only non-index files such as a pending write.
        for entry in rd {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let id = path.file_stem().and_then(|s| s.to_str()).context("bad checkpoint name")?;
            out.push(self.get(id)?);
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
        let c: Checkpoint = serde_json::from_str(&t)
            .with_context(|| format!("cannot read checkpoint {id}"))?;
        anyhow::ensure!(c.id == id, "checkpoint ID does not match its file");
        Ok(c)
    }

    /// Snapshot `files_dir` now.
    pub fn create(
        &self,
        files_dir: &Path,
        label: &str,
        seq: i64,
        auto: bool,
    ) -> Result<Checkpoint> {
        anyhow::ensure!(files_dir.symlink_metadata()?.is_dir(), "invalid workspace directory");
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
                .to_str()
                .context("cannot checkpoint a non-UTF-8 path")?
                .to_owned();
            let meta = e.path().symlink_metadata()?;
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(e.path())?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid symlink target for {rel}"))?;
                files.push(FileEntry {
                    path: rel,
                    sha256: None,
                    symlink: Some(target),
                    size: 0,
                    mode: 0o777,
                    mtime: meta.mtime(),
                    stamp: None,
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
            let stamp = Some((meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec(), meta.ino()));
            // Recheck files with coarse timestamps or changes in the current second.
            // Two same-length edits can have the same timestamp on a busy disk.
            let sha = match prev.get(&rel) {
                Some(p)
                    if p.size == size
                        && p.mtime == mtime
                        && p.stamp == stamp
                        && meta.ctime_nsec() != 0
                        && meta.ctime() < kk_core::now().timestamp()
                        && p.sha256.as_ref().is_some_and(|s| {
                            valid_hash(s) && self.object(s).is_file()
                        }) =>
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
                stamp,
            });
        }
        let c = Checkpoint {
            id: format!("cp-{}", uuid::Uuid::new_v4()),
            label: label.chars().take(120).collect(),
            created: kk_core::now(),
            seq,
            auto,
            files,
            skipped,
        };
        std::fs::create_dir_all(self.index_dir())?;
        let index = self.index_dir().join(format!("{}.json", c.id));
        let tmp = index.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&c)?)?;
        std::fs::rename(tmp, index)?;
        Ok(c)
    }

    /// Make `files_dir` exactly match checkpoint `id`. The caller should
    /// checkpoint the current state first, so this can be undone.
    pub fn restore(&self, id: &str, files_dir: &Path) -> Result<()> {
        let c = self.get(id)?;
        anyhow::ensure!(files_dir.symlink_metadata()?.is_dir(), "invalid workspace directory");
        // Validate the entire target before touching the live files. The undo
        // checkpoint cannot recover a large file that it had to skip.
        let mut wanted = HashSet::new();
        let mut parents = HashSet::new();
        let mut verified = HashSet::new();
        for rel in c.files.iter().map(|f| &f.path).chain(&c.skipped) {
            kk_core_safe_join(files_dir, rel)?;
            anyhow::ensure!(wanted.insert(rel.as_str()), "duplicate checkpoint path: {rel}");
            parents.extend(Path::new(rel).ancestors().skip(1));
        }
        for rel in &wanted {
            anyhow::ensure!(!parents.contains(Path::new(rel)), "conflicting checkpoint path: {rel}");
        }
        for f in &c.files {
            match (&f.symlink, &f.sha256) {
                (Some(target), None) if !target.is_empty() && !target.contains('\0') => {}
                (None, Some(sha)) if valid_hash(sha) => {
                    if verified.insert(sha) {
                        let obj = self.object(sha);
                        anyhow::ensure!(
                            obj.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE)
                                && file_hash(&obj)? == *sha,
                            "Checkpoint {id} has missing or damaged data for {}. No files changed.",
                            f.path
                        );
                    }
                }
                _ => bail!("invalid checkpoint entry for {}", f.path),
            }
        }
        let skipped: HashSet<&str> = c.skipped.iter().map(String::as_str).collect();
        let mut remove = Vec::new();
        for e in walkdir::WalkDir::new(files_dir)
            .follow_links(false)
            .contents_first(true)
            .min_depth(1)
        {
            let e = e?;
            let path = e.path();
            let relative = path.strip_prefix(files_dir)?;
            let rel = relative.to_str().context("cannot rewind a non-UTF-8 path")?;
            let meta = path.symlink_metadata()?;
            if skipped.contains(rel) {
                anyhow::ensure!(meta.is_file(), "A skipped file changed type: {rel}");
                continue;
            }
            if meta.is_dir() {
                if !parents.contains(relative) {
                    remove.push((path.to_owned(), true));
                }
            } else {
                anyhow::ensure!(
                    !meta.is_file() || meta.len() <= MAX_FILE,
                    "Rewind would change {rel}, which exceeds the 256 MiB checkpoint limit. Move it to a safe location first."
                );
                anyhow::ensure!(
                    meta.is_file() || meta.is_symlink(),
                    "Rewind cannot restore a special file: {rel}"
                );
                if !wanted.contains(rel) || meta.is_symlink() || meta.nlink() > 1 {
                    remove.push((path.to_owned(), false));
                }
            }
        }
        for (path, directory) in remove {
            if directory {
                std::fs::remove_dir(path)?;
            } else {
                std::fs::remove_file(path)?;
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
            if !dest.is_file() || file_hash(&dest)? != sha {
                std::fs::copy(self.object(sha), &dest)?;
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

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn file_hash(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex::encode(hash.finalize()));
        }
        hash.update(&buf[..n]);
    }
}

fn kk_core_safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        !rel.contains('\0') && !rel.split('/').any(|c| matches!(c, "" | "." | "..")),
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
