//! File tools, confined to the workspace `files/` folder (also reachable as
//! `/workspace/...`, as in the VMs). The read tools can also read the
//! workspace's read-only `inputs/` folder as `/inputs/...`.

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

use super::{opt_b, opt_s, opt_u, s, Tool, ToolCtx};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "__pycache__",
    "dist",
    "build",
];

pub fn tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListFiles),
        Arc::new(ReadFile),
        Arc::new(WriteFile),
        Arc::new(EditFile),
        Arc::new(SearchText),
        Arc::new(MovePath),
        Arc::new(DeletePath),
        Arc::new(AttachFile),
    ]
}

/// Total size of the files under a folder (bounded walk).
fn dir_size(p: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > 100_000 {
                return total;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => total += e.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    total
}

/// Put a result file in front of the user, as a card in the conversation.
struct AttachFile;
#[async_trait]
impl Tool for AttachFile {
    fn name(&self) -> &'static str {
        "attach_file"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Show a file (or folder) to the user as a card in the conversation, which they can open, preview or download. Use it for the results they asked for — a report, a document, an image, a build, a dataset — usually once the work is done and checked, just before your final report; not for scratch or intermediate files. A folder is offered as a .zip. Give a one-line caption when it helps (what it is, or what to look at first).".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["path"], "properties": {
            "path": {"type": "string", "description": "File or folder in the workspace files"},
            "caption": {"type": "string", "description": "Optional one-line note shown with it"}
        }})
    }
    async fn available(&self, ctx: &ToolCtx) -> bool {
        ctx.agent.is_main()
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let raw = s(&a, "path")?;
        if let Some((name, ..)) = readonly_root(ctx, raw) {
            bail!("{name} can't be attached; copy what the user should get into the workspace files and attach that");
        }
        let (root, base, rest) = ("files", ctx.ws.files_dir(), raw.to_string());
        let p = kk_store::resolve_in(&base, &rest)?;
        let meta =
            std::fs::metadata(&p).with_context(|| format!("no such file or folder: {raw}"))?;
        let base = base.canonicalize().unwrap_or(base);
        let rel = p
            .canonicalize()
            .unwrap_or(p.clone())
            .strip_prefix(&base)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_default();
        anyhow::ensure!(
            !rel.is_empty(),
            "attach a file or a folder inside the workspace, not the whole workspace"
        );
        let caption = opt_s(&a, "caption").unwrap_or_default();
        let size = if meta.is_dir() {
            dir_size(&p)
        } else {
            meta.len()
        };
        ctx.ws.emit(
            Some(&ctx.agent.id),
            kk_core::EventKind::Attachment {
                root: root.into(),
                path: rel.clone(),
                caption: kk_llm::truncate(caption.trim(), 300),
                is_dir: meta.is_dir(),
                size,
            },
        )?;
        Ok(format!(
            "Attached {rel} ({}) to the conversation; the user sees it as a card they can open or download.",
            human(size)
        ))
    }
}

/// Read-only roots: `/inputs` (the user's material), `/outputs` (full
/// tool output that was too long for the context), and the folders of the
/// referenced workspaces (`/refs/<name>/files`, `.../inputs`, `.../outputs`).
fn roots(ctx: &ToolCtx) -> Vec<(String, std::path::PathBuf)> {
    let mut v = vec![
        ("/inputs".to_string(), ctx.ws.inputs_dir()),
        ("/outputs".to_string(), ctx.ws.outputs_dir()),
    ];
    for l in ctx.ws.linked() {
        v.extend(l.roots());
    }
    v
}

fn readonly_root<'a>(ctx: &ToolCtx, p: &'a str) -> Option<(String, std::path::PathBuf, &'a str)> {
    let p = p.trim();
    for (name, dir) in roots(ctx) {
        if p == name || p == format!("{name}/") {
            return Some((name, dir, ""));
        }
        if let Some(r) = p
            .strip_prefix(name.as_str())
            .and_then(|r| r.strip_prefix('/'))
        {
            return Some((name, dir, r));
        }
    }
    None
}

/// `/refs` and `/refs/<name>`: the folders that a reference has.
fn refs_listing(ctx: &ToolCtx, p: &str) -> Option<String> {
    let p = p.trim().trim_end_matches('/');
    let linked = ctx.ws.linked();
    if p == "/refs" {
        if linked.is_empty() {
            return Some("This workspace has no referenced workspaces.".into());
        }
        return Some(
            linked
                .iter()
                .map(|l| format!("/refs/{}/ (files/, inputs/, outputs/)", l.r.name))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    let name = p.strip_prefix("/refs/")?;
    linked
        .iter()
        .find(|l| l.r.name == name)
        .map(|l| {
            format!(
                "/refs/{n}/files/ (its workspace files)\n/refs/{n}/inputs/ (its attachments)\n/refs/{n}/outputs/ (full output of its long commands)",
                n = l.r.name
            )
        })
}

/// A path the agent may change: inside the workspace files only.
fn resolve(ctx: &ToolCtx, p: &str) -> Result<std::path::PathBuf> {
    if let Some((name, _, _)) = readonly_root(ctx, p) {
        bail!("{name} is read-only; write your results under the workspace files instead");
    }
    if p.trim().starts_with("/refs") {
        bail!("{p} is in a referenced workspace, which is read-only; write your results under the workspace files instead");
    }
    kk_store::resolve_in(&ctx.ws.files_dir(), p)
}

/// A path the agent may read: workspace files, `/inputs/...` or `/outputs/...`.
fn resolve_read(ctx: &ToolCtx, p: &str) -> Result<std::path::PathBuf> {
    match readonly_root(ctx, p) {
        Some((_, dir, r)) => kk_store::resolve_in(&dir, r),
        None => kk_store::resolve_in(&ctx.ws.files_dir(), p),
    }
}

/// Path as the agent should write it back: relative for files, `/inputs/…`
/// or `/outputs/…` for the read-only roots.
fn display(ctx: &ToolCtx, p: &std::path::Path) -> String {
    for (name, dir) in roots(ctx) {
        let dir = dir.canonicalize().unwrap_or(dir);
        if let Ok(r) = p.strip_prefix(&dir) {
            return format!("{name}/{}", r.to_string_lossy())
                .trim_end_matches('/')
                .to_string();
        }
    }
    rel(ctx, p)
}

fn rel(ctx: &ToolCtx, p: &std::path::Path) -> String {
    let root = ctx
        .ws
        .files_dir()
        .canonicalize()
        .unwrap_or_else(|_| ctx.ws.files_dir());
    p.strip_prefix(&root)
        .unwrap_or(p)
        .to_string_lossy()
        .into_owned()
}

fn human(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1}G", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1}M", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1}K", n as f64 / 1024.0),
        n => format!("{n}B"),
    }
}

struct ListFiles;
#[async_trait]
impl Tool for ListFiles {
    fn name(&self) -> &'static str {
        "list_files"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "List files and folders as a tree with sizes. Large dependency folders (.git, node_modules, target…) are shown but not expanded.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {
            "path": {"type": "string", "description": "Folder relative to the workspace files (default: root), or /inputs for the read-only inputs"},
            "depth": {"type": "integer", "description": "How many levels to descend (default 3, max 8)"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let path = opt_s(&a, "path").unwrap_or(".");
        let depth = opt_u(&a, "depth").unwrap_or(3).clamp(1, 8) as usize;
        if let Some(l) = refs_listing(ctx, path) {
            return Ok(l);
        }
        let root = resolve_read(ctx, path)?;
        if !root.is_dir() {
            bail!("{path:?} is not a folder");
        }
        let mut out = Vec::new();
        let mut count = 0;
        let mut it = walkdir::WalkDir::new(&root)
            .min_depth(1)
            .max_depth(depth)
            .sort_by_file_name()
            .into_iter();
        while let Some(e) = it.next() {
            let Ok(e) = e else { continue };
            count += 1;
            if count > 500 {
                out.push("… (truncated at 500 entries; list a subfolder)".to_string());
                break;
            }
            let indent = "  ".repeat(e.depth() - 1);
            let name = e.file_name().to_string_lossy();
            if e.file_type().is_symlink() && !e.path().exists() {
                out.push(format!("{indent}{name}  (on the VM's own disk)"));
            } else if e.file_type().is_dir() {
                let skip = SKIP_DIRS.contains(&name.as_ref());
                out.push(format!(
                    "{indent}{name}/{}",
                    if skip { " (not expanded)" } else { "" }
                ));
                if skip {
                    it.skip_current_dir();
                }
            } else {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(format!("{indent}{name}  {}", human(size)));
            }
        }
        if out.is_empty() {
            return Ok(format!("{path} is empty"));
        }
        Ok(out.join("\n"))
    }
}

struct ReadFile;
#[async_trait]
impl Tool for ReadFile {
    fn name(&self) -> &'static str {
        "read_file"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Read a text file with line numbers, any size: use offset/limit to page through it (the result says which lines you got and whether more follow). For files with very long lines (minified, logs, dumps) use byte_offset/byte_limit instead. Also reads /inputs/... and /outputs/... (full output of earlier long commands).".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["path"], "properties": {
            "path": {"type": "string"},
            "offset": {"type": "integer", "description": "First line to show, 1-based (default 1)"},
            "limit": {"type": "integer", "description": "Max lines (default 400, max 4000)"},
            "byte_offset": {"type": "integer", "description": "Read raw text from this byte position instead of by lines"},
            "byte_limit": {"type": "integer", "description": "Bytes to read in byte mode (default 20000)"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let path = s(&a, "path")?;
        let p = resolve_read(ctx, path)?;
        let meta = std::fs::metadata(&p).with_context(|| format!("{path}: not found"))?;
        if meta.is_dir() {
            bail!("{path} is a folder; use list_files");
        }
        let budget = (ctx.ws.settings().tool_output_limit as usize).max(4000) * 9 / 10;
        let size = meta.len();
        let a2 = a.clone();
        let path2 = path.to_string();
        tokio::task::spawn_blocking(move || read_paged(&p, &path2, size, &a2, budget)).await?
    }
}

/// Line or byte window of a file, streamed (no size limit), with exact
/// position information so nothing is silently skipped.
fn read_paged(
    p: &std::path::Path,
    path: &str,
    size: u64,
    a: &Value,
    budget: usize,
) -> Result<String> {
    use std::io::{BufRead, Read, Seek};
    let mut f = std::io::BufReader::with_capacity(256 * 1024, std::fs::File::open(p)?);
    let mut head = vec![0u8; 8192.min(size as usize)];
    f.read_exact(&mut head)?;
    if head.contains(&0) {
        bail!(
            "{path} looks binary ({size} bytes); inspect it with shell tools (file, xxd, strings)"
        );
    }
    f.rewind()?;
    if let Some(bo) = opt_u(a, "byte_offset") {
        let want = opt_u(a, "byte_limit")
            .unwrap_or(20_000)
            .clamp(1, budget as u64);
        anyhow::ensure!(
            bo < size.max(1),
            "byte_offset {bo} is past the end ({size} bytes)"
        );
        f.seek(std::io::SeekFrom::Start(bo))?;
        let mut buf = Vec::new();
        f.take(want).read_to_end(&mut buf)?;
        let end = bo + buf.len() as u64;
        let mut out = String::from_utf8_lossy(&buf).into_owned();
        out.push_str(&if end < size {
            format!("\n… bytes {bo}-{end} of {size}; next: byte_offset={end}")
        } else {
            format!("\n… bytes {bo}-{end} of {size} [end of file]")
        });
        return Ok(out);
    }
    const LINE_CHARS: usize = 2000;
    let offset = opt_u(a, "offset").unwrap_or(1).max(1);
    let limit = opt_u(a, "limit").unwrap_or(400).clamp(1, 4000);
    let mut out = String::new();
    let mut line_no = 0u64;
    let mut pos = 0u64;
    let mut last_shown = 0u64;
    let mut cut_lines = 0u32;
    let mut stopped_for_budget = false;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = f.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        line_no += 1;
        let start = pos;
        pos += n as u64;
        if line_no < offset {
            continue;
        }
        if line_no >= offset + limit || stopped_for_budget {
            // Past the window: just keep counting so the total is exact,
            // unless the file is huge (then report position instead).
            if size > 512 * 1024 * 1024 {
                line_no -= 1;
                pos = start;
                break;
            }
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim_end_matches(['\n', '\r']);
        let shown = if text.chars().count() > LINE_CHARS {
            cut_lines += 1;
            format!(
                "{}… [line has {} chars; read it whole with byte_offset={start}]",
                text.chars().take(LINE_CHARS).collect::<String>(),
                text.chars().count()
            )
        } else {
            text.to_string()
        };
        let entry = format!("{line_no:>6}│ {shown}\n");
        if out.len() + entry.len() > budget && last_shown > 0 {
            stopped_for_budget = true;
            continue;
        }
        out.push_str(&entry);
        last_shown = line_no;
    }
    if line_no == 0 {
        return Ok(format!("{path} is empty"));
    }
    anyhow::ensure!(
        offset <= line_no,
        "offset {offset} is past the end ({line_no} lines)"
    );
    let total = if pos < size {
        format!("{line_no}+ (stopped counting at byte {pos} of {size})")
    } else {
        line_no.to_string()
    };
    if last_shown < line_no || pos < size {
        out.push_str(&format!(
            "… lines {offset}-{last_shown} of {total}; next: offset={}",
            last_shown + 1
        ));
        if stopped_for_budget {
            out.push_str(" (stopped early to fit the output budget)");
        }
    } else {
        out.push_str(&format!(
            "… lines {offset}-{last_shown} of {total} [end of file]"
        ));
    }
    if cut_lines > 0 {
        out.push_str(&format!("; {cut_lines} long line(s) shortened"));
    }
    out.push('\n');
    Ok(out)
}

struct WriteFile;
#[async_trait]
impl Tool for WriteFile {
    fn name(&self) -> &'static str {
        "write_file"
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Create or overwrite a file with the given content (parent folders are created). For small changes to an existing file prefer edit_file.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["path", "content"], "properties": {
            "path": {"type": "string"},
            "content": {"type": "string"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let path = s(&a, "path")?;
        let content = s(&a, "content")?;
        let p = resolve(ctx, path)?;
        if p.is_dir() {
            bail!("{path} is a folder");
        }
        let existed = p.exists();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, content)?;
        Ok(format!(
            "{} {path} ({} bytes, {} lines)",
            if existed { "Overwrote" } else { "Created" },
            content.len(),
            content.lines().count()
        ))
    }
}

struct EditFile;
#[async_trait]
impl Tool for EditFile {
    fn name(&self) -> &'static str {
        "edit_file"
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Replace an exact piece of text in a file. old_string must match exactly (including whitespace) and be unique unless replace_all is true. Read the file first.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["path", "old_string", "new_string"], "properties": {
            "path": {"type": "string"},
            "old_string": {"type": "string"},
            "new_string": {"type": "string"},
            "replace_all": {"type": "boolean"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let path = s(&a, "path")?;
        let old = s(&a, "old_string")?;
        let new = s(&a, "new_string")?;
        if old.is_empty() {
            bail!("old_string is empty; use write_file to create a file");
        }
        let p = resolve(ctx, path)?;
        let text = std::fs::read_to_string(&p).with_context(|| format!("{path}: cannot read"))?;
        let n = text.matches(old).count();
        let all = opt_b(&a, "replace_all").unwrap_or(false);
        if n == 0 {
            bail!("old_string was not found in {path}. Read the file and copy the text exactly.");
        }
        if n > 1 && !all {
            bail!("old_string occurs {n} times in {path}; include more surrounding text to make it unique, or set replace_all");
        }
        let out = if all {
            text.replace(old, new)
        } else {
            text.replacen(old, new, 1)
        };
        std::fs::write(&p, &out)?;
        let line = out
            .find(new)
            .map(|i| out[..i].lines().count() + 1)
            .unwrap_or(0);
        Ok(format!(
            "Replaced {} occurrence(s) in {path} (near line {line})",
            if all { n } else { 1 }
        ))
    }
}

struct SearchText;
#[async_trait]
impl Tool for SearchText {
    fn name(&self) -> &'static str {
        "search_text"
    }
    fn changes_things(&self) -> bool {
        false
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Search files for a regular expression. Returns file:line: text. Skips binary files and dependency folders.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["pattern"], "properties": {
            "pattern": {"type": "string", "description": "Rust regex syntax"},
            "path": {"type": "string", "description": "Folder or file to search (default root)"},
            "glob": {"type": "string", "description": "Only files matching this glob, e.g. **/*.rs"},
            "ignore_case": {"type": "boolean"},
            "max_results": {"type": "integer", "description": "default 100"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let pattern = s(&a, "pattern")?;
        let re = regex::RegexBuilder::new(pattern)
            .case_insensitive(opt_b(&a, "ignore_case").unwrap_or(false))
            .size_limit(1 << 20)
            .build()
            .context("invalid regex")?;
        let root = resolve_read(ctx, opt_s(&a, "path").unwrap_or("."))?;
        let glob = match opt_s(&a, "glob") {
            Some(g) => Some(
                globset::Glob::new(g)
                    .context("invalid glob")?
                    .compile_matcher(),
            ),
            None => None,
        };
        let max = opt_u(&a, "max_results").unwrap_or(100).clamp(1, 1000) as usize;
        let mut hits = Vec::new();
        let walker = walkdir::WalkDir::new(&root).into_iter().filter_entry(|e| {
            !(e.file_type().is_dir()
                && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref())
                && e.depth() > 0)
        });
        'files: for e in walker.flatten() {
            if !e.file_type().is_file() || e.metadata().map(|m| m.len() > 8 << 20).unwrap_or(true) {
                continue;
            }
            let shown = display(ctx, e.path());
            if let Some(g) = &glob {
                if !g.is_match(shown.trim_start_matches("/inputs/")) {
                    continue;
                }
            }
            let Ok(bytes) = std::fs::read(e.path()) else {
                continue;
            };
            if bytes.iter().take(4096).any(|b| *b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    hits.push(format!(
                        "{}:{}: {}",
                        shown,
                        i + 1,
                        kk_llm::truncate(line.trim(), 300)
                    ));
                    if hits.len() >= max {
                        hits.push(format!("… stopped at {max} results"));
                        break 'files;
                    }
                }
            }
        }
        if hits.is_empty() {
            return Ok("No matches.".into());
        }
        Ok(hits.join("\n"))
    }
}

struct MovePath;
#[async_trait]
impl Tool for MovePath {
    fn name(&self) -> &'static str {
        "move_path"
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Move or rename a file or folder inside the workspace.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["from", "to"], "properties": {
            "from": {"type": "string"}, "to": {"type": "string"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let from = resolve(ctx, s(&a, "from")?)?;
        let to = resolve(ctx, s(&a, "to")?)?;
        if !from.exists() {
            bail!("{} does not exist", s(&a, "from")?);
        }
        if to.exists() {
            bail!("{} already exists", s(&a, "to")?);
        }
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::rename(&from, &to)?;
        Ok(format!("Moved {} → {}", rel(ctx, &from), rel(ctx, &to)))
    }
}

struct DeletePath;
#[async_trait]
impl Tool for DeletePath {
    fn name(&self) -> &'static str {
        "delete_path"
    }
    fn group(&self) -> &'static str {
        "fs"
    }
    fn description(&self) -> String {
        "Delete a file, or a folder with recursive=true. Cannot be undone.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type": "object", "required": ["path"], "properties": {
            "path": {"type": "string"}, "recursive": {"type": "boolean"}
        }})
    }
    async fn run(&self, ctx: &ToolCtx, a: Value) -> Result<String> {
        let path = s(&a, "path")?;
        let p = resolve(ctx, path)?;
        let root = ctx.ws.files_dir().canonicalize()?;
        if p == root {
            bail!("refusing to delete the workspace root");
        }
        if p.is_dir() {
            if !opt_b(&a, "recursive").unwrap_or(false) {
                bail!("{path} is a folder; set recursive=true to delete it and its contents");
            }
            std::fs::remove_dir_all(&p)?;
        } else {
            std::fs::remove_file(&p).with_context(|| format!("{path}: not found"))?;
        }
        Ok(format!("Deleted {path}"))
    }
}
