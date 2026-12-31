//! The workspace file explorer: list, read, download (folders as .zip),
//! upload, save, new folder, rename/move and delete.
//!
//! Two roots per workspace: `files` (the agent's working files, `/workspace`
//! in VMs) and `inputs` (material the agent may read but not change,
//! `/inputs` in VMs). Every path goes through `kk_store::resolve_in`, so
//! `..`, absolute paths and symlinks out of the root are refused.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path as FsPath, PathBuf};
use std::time::UNIX_EPOCH;
use tokio::io::AsyncWriteExt;

use crate::api::{err, ws, ApiError, R};
use crate::auth::Authed;
use crate::AppState;

/// Files larger than this are shown as "too large to open here".
const MAX_TEXT: u64 = 2 << 20;

#[derive(Deserialize)]
pub struct FileQ {
    /// `files` (default) or `inputs`.
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    path: String,
    /// Download instead of showing in the browser.
    #[serde(default)]
    attachment: bool,
    /// Upload/save: replace an existing file.
    #[serde(default)]
    overwrite: bool,
    /// Save: refuse if the file changed since it was opened (ms since epoch).
    #[serde(default)]
    expect_mtime: Option<i64>,
}

fn root_dir(w: &kk_agent::Workspace, root: Option<&str>) -> Result<PathBuf, ApiError> {
    match root.unwrap_or("files") {
        "files" => Ok(w.files_dir()),
        "inputs" => {
            let d = w.inputs_dir();
            std::fs::create_dir_all(&d).map_err(anyhow::Error::from)?;
            Ok(d)
        }
        // The files of a referenced workspace (read-only; see writable_root).
        other if other.starts_with("ref:") => {
            let name = &other[4..];
            let (l, _) = w
                .linked_named(name)
                .map_err(|e| err(StatusCode::NOT_FOUND, format!("{e:#}")))?;
            Ok(l.files)
        }
        other => Err(err(
            StatusCode::BAD_REQUEST,
            format!("unknown root {other:?} (files or inputs)"),
        )),
    }
}

/// A root that the user may change: not a referenced workspace.
fn writable_root(w: &kk_agent::Workspace, root: Option<&str>) -> Result<PathBuf, ApiError> {
    if root.is_some_and(|r| r.starts_with("ref:")) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "a referenced workspace is read-only here; change it in its own workspace",
        ));
    }
    root_dir(w, root)
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve a path inside a root; `""` is the root itself.
fn resolve(root: &FsPath, rel: &str) -> Result<PathBuf, ApiError> {
    Ok(kk_store::resolve_in(root, rel)?)
}

fn not_root(rel: &str) -> Result<(), ApiError> {
    if rel.trim().trim_matches('/').is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "that's the top folder itself"));
    }
    Ok(())
}

/// A folder's entries, or a file's content (text up to 2 MiB).
pub async fn get_files(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Query(q): Query<FileQ>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    w.refresh_refs().await;
    let root = root_dir(&w, q.root.as_deref())?;
    let p = resolve(&root, &q.path)?;
    let meta = std::fs::metadata(&p).map_err(|_| err(StatusCode::NOT_FOUND, "not found"))?;
    if meta.is_dir() {
        let mut entries = Vec::new();
        for e in std::fs::read_dir(&p).map_err(anyhow::Error::from)? {
            let e = e.map_err(anyhow::Error::from)?;
            // Partial uploads stay hidden.
            if e.file_name().to_string_lossy().starts_with(".kk-upload-") {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            entries.push(json!({
                "name": e.file_name().to_string_lossy(),
                "dir": m.is_dir(),
                "size": m.len(),
                "mtime": mtime_ms(&m),
            }));
        }
        entries.sort_by(|a, b| {
            (
                !a["dir"].as_bool().unwrap_or(false),
                a["name"].as_str().unwrap_or("").to_lowercase(),
            )
                .cmp(&(
                    !b["dir"].as_bool().unwrap_or(false),
                    b["name"].as_str().unwrap_or("").to_lowercase(),
                ))
        });
        return Ok(Json(
            json!({"kind": "dir", "path": q.path, "entries": entries}),
        ));
    }
    let bytes = if meta.len() <= MAX_TEXT {
        std::fs::read(&p).map_err(anyhow::Error::from)?
    } else {
        vec![]
    };
    let too_large = meta.len() > MAX_TEXT;
    let binary = !too_large
        && (bytes.iter().take(8192).any(|b| *b == 0) || std::str::from_utf8(&bytes).is_err());
    Ok(Json(json!({
        "kind": "file",
        "path": q.path,
        "size": meta.len(),
        "mtime": mtime_ms(&meta),
        "binary": binary,
        "too_large": too_large,
        "mime": mime_guess::from_path(&p).first_or_octet_stream().to_string(),
        "content": if binary || too_large { Value::Null } else { Value::String(String::from_utf8_lossy(&bytes).into_owned()) },
    })))
}

fn file_stream(f: tokio::fs::File) -> impl futures::Stream<Item = std::io::Result<Vec<u8>>> {
    futures::stream::unfold(f, |mut f| async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), f))
            }
            Err(e) => Some((Err(e), f)),
        }
    })
}

fn content_disposition(attachment: bool, name: &str) -> String {
    let safe: String = name
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\')
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    format!(
        "{}; filename=\"{safe}\"; filename*=UTF-8''{encoded}",
        if attachment { "attachment" } else { "inline" }
    )
}

/// A file, or a folder as a .zip.
pub async fn download(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Query(q): Query<FileQ>,
) -> Result<Response, ApiError> {
    let w = ws(&st, &a, &id).await?;
    w.refresh_refs().await;
    let root = root_dir(&w, q.root.as_deref())?;
    let p = resolve(&root, &q.path)?;
    if p.is_dir() {
        let base = if q.path.trim_matches('/').is_empty() {
            w.name()
        } else {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let dir = p.clone();
        let tmp = tokio::task::spawn_blocking(move || zip_dir(&dir))
            .await
            .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
        let f = tokio::fs::File::from_std(tmp.reopen().map_err(anyhow::Error::from)?);
        // The temp file is already unlinked-on-drop; keep it alive with the stream.
        let stream = file_stream(f).map(move |c| {
            let _keep = &tmp;
            c
        });
        return Ok((
            [
                (header::CONTENT_TYPE, "application/zip".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    content_disposition(true, &format!("{base}.zip")),
                ),
            ],
            Body::from_stream(stream),
        )
            .into_response());
    }
    if !p.is_file() {
        return Err(err(StatusCode::NOT_FOUND, "not found"));
    }
    let f = tokio::fs::File::open(&p)
        .await
        .map_err(anyhow::Error::from)?;
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let mime = mime_guess::from_path(&p).first_or_octet_stream();
    // Never let a workspace file run as a page on KodoKuru's own origin.
    let inline_ok = !q.attachment
        && !matches!(
            mime.subtype().as_str(),
            "html" | "xhtml+xml" | "svg+xml" | "xml"
        );
    Ok((
        [
            (header::CONTENT_TYPE, if inline_ok { mime.to_string() } else { "application/octet-stream".into() }),
            (header::CONTENT_DISPOSITION, content_disposition(!inline_ok, &name)),
            (header::HeaderName::from_static("content-security-policy"), "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'".to_string()),
        ],
        Body::from_stream(file_stream(f)),
    )
        .into_response())
}

fn zip_dir(dir: &FsPath) -> anyhow::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    let tmp = tempfile::NamedTempFile::new()?;
    let mut z = zip::ZipWriter::new(tmp.reopen()?);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(".kk-upload-") {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let ft = e.file_type()?;
            // Symlinks are skipped: they could point outside the workspace.
            if ft.is_dir() {
                z.add_directory(format!("{rel}/"), opts)?;
                stack.push((e.path(), rel));
            } else if ft.is_file() {
                z.start_file(rel, opts)?;
                let mut f = std::fs::File::open(e.path())?;
                std::io::copy(&mut f, &mut z)?;
            }
        }
    }
    z.finish()?.flush()?;
    Ok(tmp)
}

/// Upload or save a file: the request body is the content. Missing parent
/// folders are created. Written to a temporary file first, so a broken
/// upload never leaves half a file.
pub async fn put_content(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Query(q): Query<FileQ>,
    body: Body,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let root = writable_root(&w, q.root.as_deref())?;
    not_root(&q.path)?;
    let p = resolve(&root, &q.path)?;
    if p.is_dir() {
        return Err(err(StatusCode::CONFLICT, "a folder with that name exists"));
    }
    if let Ok(m) = std::fs::metadata(&p) {
        if !q.overwrite {
            return Err(err(StatusCode::CONFLICT, "a file with that name exists"));
        }
        if let Some(expect) = q.expect_mtime {
            if mtime_ms(&m) != expect {
                return Err(err(StatusCode::CONFLICT, "the file changed since you opened it (the agent may have edited it); reload it first"));
            }
        }
    }
    let parent = p
        .parent()
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "bad path"))?
        .to_path_buf();
    tokio::fs::create_dir_all(&parent)
        .await
        .map_err(anyhow::Error::from)?;
    // Created folders must still be inside the root (no symlink tricks).
    resolve(&root, &q.path)?;
    let tmp = parent.join(format!(".kk-upload-{}", uuid_like()));
    let mut f = tokio::fs::File::create(&tmp)
        .await
        .map_err(anyhow::Error::from)?;
    let mut stream = body.into_data_stream();
    let mut size: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                drop(f);
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    format!("upload interrupted: {e}"),
                ));
            }
        };
        size += chunk.len() as u64;
        if let Err(e) = f.write_all(&chunk).await {
            drop(f);
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(anyhow::Error::from(e).into());
        }
    }
    f.flush().await.map_err(anyhow::Error::from)?;
    drop(f);
    tokio::fs::rename(&tmp, &p)
        .await
        .map_err(anyhow::Error::from)?;
    let m = std::fs::metadata(&p).map_err(anyhow::Error::from)?;
    Ok(Json(
        json!({"ok": true, "path": q.path, "size": size, "mtime": mtime_ms(&m)}),
    ))
}

fn uuid_like() -> String {
    use rand::RngCore;
    let mut b = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

#[derive(Deserialize)]
struct FileVersion {
    size: u64,
    mtime: i64,
}

impl FileVersion {
    fn matches(&self, m: &std::fs::Metadata) -> bool {
        m.is_file() && self.size == m.len() && self.mtime == mtime_ms(m)
    }
}

#[derive(Deserialize)]
pub(crate) struct DraftAttachment {
    path: String,
    #[serde(flatten)]
    version: FileVersion,
}

impl DraftAttachment {
    pub(crate) fn check(&self, w: &kk_agent::Workspace) -> Result<(), ApiError> {
        let path = resolve(&w.inputs_dir(), &self.path)?;
        if !std::fs::symlink_metadata(path).is_ok_and(|m| self.version.matches(&m)) {
            return Err(err(
                StatusCode::CONFLICT,
                format!(
                    "The attachment “{}” changed or is missing. Remove it from the draft and attach it again.",
                    self.path
                ),
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct OpReq {
    #[serde(default)]
    root: Option<String>,
    /// `mkdir`, `rename` (also moves) or `delete`.
    op: String,
    path: String,
    /// New path for `rename`.
    #[serde(default)]
    to: Option<String>,
    /// A draft can remove only its own unchanged upload.
    expect: Option<FileVersion>,
}

pub async fn file_op(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(r): Json<OpReq>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let root = writable_root(&w, r.root.as_deref())?;
    not_root(&r.path)?;
    let p = resolve(&root, &r.path)?;
    match r.op.as_str() {
        "mkdir" => {
            if p.exists() {
                return Err(err(StatusCode::CONFLICT, "something with that name exists"));
            }
            std::fs::create_dir_all(&p).map_err(anyhow::Error::from)?;
            resolve(&root, &r.path)?;
        }
        "rename" => {
            let to =
                r.to.as_deref()
                    .ok_or_else(|| err(StatusCode::BAD_REQUEST, "rename needs `to`"))?;
            not_root(to)?;
            let dest = resolve(&root, to)?;
            if std::fs::symlink_metadata(&p).is_err() {
                return Err(err(StatusCode::NOT_FOUND, "not found"));
            }
            if dest.exists() {
                return Err(err(StatusCode::CONFLICT, "something with that name exists"));
            }
            if dest.starts_with(&p) {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "can't move a folder into itself",
                ));
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
            }
            std::fs::rename(&p, &dest).map_err(anyhow::Error::from)?;
        }
        "delete" => {
            let m = std::fs::symlink_metadata(&p)
                .map_err(|_| err(StatusCode::NOT_FOUND, "not found"))?;
            if r.expect.is_some_and(|v| !v.matches(&m)) {
                return Err(err(StatusCode::CONFLICT, "the attachment changed"));
            }
            if m.is_dir() {
                std::fs::remove_dir_all(&p).map_err(anyhow::Error::from)?;
            } else {
                std::fs::remove_file(&p).map_err(anyhow::Error::from)?;
            }
        }
        other => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!("unknown operation {other:?}"),
            ))
        }
    }
    Ok(Json(json!({"ok": true})))
}
