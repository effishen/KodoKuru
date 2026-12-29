//! Read-only, paged evidence for one administrator's current question.
use super::*;
use std::io::{Read, Seek, SeekFrom};

const PAGE: usize = 8192;

pub(super) fn requested(question: &str) -> bool {
    let q = question.to_lowercase();
    q.contains('#')
        || q.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "review"
                    | "check"
                    | "inspect"
                    | "examine"
                    | "audit"
                    | "explore"
                    | "assess"
                    | "browse"
                    | "show"
                    | "read"
                    | "open"
                    | "look"
                    | "list"
                    | "find"
                    | "compare"
                    | "file"
                    | "files"
                    | "folder"
                    | "folders"
                    | "directory"
                    | "directories"
                    | "code"
                    | "changes"
                    | "changed"
                    | "diff"
                    | "commands"
                    | "history"
                    | "tests"
                    | "test"
                    | "results"
                    | "evidence"
                    | "verify"
                    | "verification"
                    | "progress"
                    | "missing"
                    | "everything"
                    | "continue"
                    | "deeper"
                    | "next"
                    | "investigate"
                    | "did"
                    | "done"
            )
        })
}

#[derive(Default)]
pub(super) struct Review {
    pages: Vec<(String, Page)>,
    data: std::collections::VecDeque<Value>,
    size: usize,
}

impl Review {
    pub async fn fetch(
        &mut self,
        rt: &Arc<Runtime>,
        uid: &str,
        generation: u64,
        target: String,
        operation: &str,
        q: Query,
    ) -> Result<()> {
        let (page, data) = read(rt, uid, generation, target.clone(), operation, q).await?;
        self.size += data.to_string().len();
        self.pages.push((target, page));
        self.data.push_back(data);
        while self.data.len() > 1 && self.size > 48_000 {
            self.size -= self.data.pop_front().unwrap().to_string().len();
        }
        Ok(())
    }

    pub fn context(&self, context: &mut Value) {
        if !self.pages.is_empty() {
            context["review_pages"] = json!(self.data);
            context["earlier_page_count"] = json!(self.pages.len() - self.data.len());
        }
    }

    pub fn sources(self, updates: &[ProjectUpdate]) -> Vec<UpdateSource> {
        let mut sources: Vec<_> = updates.iter().map(ProjectUpdate::source).collect();
        for (id, page) in self.pages {
            if let Some(source) = sources.iter_mut().find(|s| s.id == id) {
                source.pages.push(page);
            }
        }
        sources
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    pub target: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    offset: usize,
    through: Option<i64>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Page {
    operation: String,
    path: String,
    offset: usize,
    count: usize,
    next: Option<usize>,
    through: Option<i64>,
    next_through: Option<i64>,
    error: Option<String>,
    pub records: Vec<SourceRef>,
}

pub(super) fn operations() -> Vec<ToolSpec> {
    [
        ("list_project_files", "List a project folder. Use an empty path for the project or /outputs for saved command logs. Continue with next as the entry offset."),
        ("read_project_file", "Read current UTF-8 project text, including files the agent never attached. Continue with next as the byte offset."),
        ("read_project_history", "Read public activity, tool calls, results, approvals and checks, newest first. Continue with next_through and next as through and offset. Use through for a cited event."),
    ].into_iter().map(|(name, description)| {
        let mut fields = json!({"target":{"type":"string","description":"ID from review_targets"},
            "offset":{"type":"integer","minimum":0}});
        if name == "read_project_history" {
            fields["through"] = json!({"type":"integer","minimum":1});
        } else {
            fields["path"] = json!({"type":"string","description":"Workspace-relative path or /outputs/name for a saved log"});
        }
        ToolSpec {name:name.into(),description:description.into(),parameters:json!({
            "type":"object","properties":fields,"required":["target"],"additionalProperties":false
        })}
    }).collect()
}

fn allowed(path: &str) -> bool {
    !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|name| {
            let name = name.to_ascii_lowercase();
            !matches!(
                name.as_str(),
                "" | "."
                    | ".."
                    | ".git"
                    | ".ssh"
                    | ".aws"
                    | ".gnupg"
                    | ".netrc"
                    | ".npmrc"
                    | ".pypirc"
                    | ".kube"
                    | ".docker"
                    | ".config"
                    | ".git-credentials"
            ) && ![
                ".env",
                "secret",
                "credential",
                "password",
                "private_key",
                "auth.json",
                "id_rsa",
                "id_ed25519",
                "id_ecdsa",
                ".pem",
                ".key",
                ".p12",
                ".pfx",
            ]
            .iter()
            .any(|p| name.contains(p))
        })
}

// Keep the parent open until we have opened the next component. Do not
// follow symlinks, even if a workspace replaces a path during a review.
#[cfg(target_os = "linux")]
fn open(w: &Workspace, path: &str, folder: bool) -> Result<std::fs::File> {
    use std::os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let (root, path) = if path == "/outputs" {
        (w.outputs_dir(), "")
    } else if let Some(name) = path.strip_prefix("/outputs/") {
        (w.outputs_dir(), name)
    } else {
        (w.files_dir(), path)
    };
    ensure!(
        (folder && path.is_empty()) || allowed(path),
        "Protected path"
    );
    let get = |p, dir| {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(
                libc::O_NOFOLLOW | libc::O_NONBLOCK | if dir { libc::O_DIRECTORY } else { 0 },
            )
            .open(p)
    };
    let mut file = get(root, true)?;
    if !path.is_empty() {
        let mut parts = path.split('/').peekable();
        while let Some(name) = parts.next() {
            let parent = std::path::PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
            file = get(parent.join(name), folder || parts.peek().is_some())?;
        }
    }
    let meta = file.metadata()?;
    ensure!(
        folder || (meta.is_file() && meta.nlink() == 1),
        "Unsupported file"
    );
    Ok(file)
}

#[cfg(target_os = "linux")]
fn directory(w: &Workspace, page: &mut Page) -> Result<Value> {
    use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
    let dir = open(w, &page.path, true)?;
    let mut entries = BTreeMap::new();
    let mut skipped = 0;
    for item in std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))? {
        let entry = item?;
        let Ok(name) = entry.file_name().into_string() else {
            skipped += 1;
            continue;
        };
        let meta = entry.metadata()?;
        if !allowed(&name) || !(meta.is_dir() || (meta.is_file() && meta.nlink() == 1)) {
            skipped += 1;
            continue;
        }
        entries.insert(name, (meta.is_dir(), meta.len()));
    }
    let total = entries.len();
    let items: Vec<_> = entries
        .into_iter()
        .skip(page.offset)
        .take(64)
        .map(|(name, (folder, bytes))| json!({"name":name,"folder":folder,"bytes":bytes}))
        .collect();
    page.count = items.len();
    let end = page.offset.saturating_add(items.len());
    page.next = (end < total).then_some(end);
    Ok(json!({"entries":items,"skipped":skipped,"total":total}))
}

#[cfg(target_os = "linux")]
fn file_text(w: &Workspace, page: &mut Page, secrets: &[(String, String)]) -> Result<Value> {
    let mut file = open(w, &page.path, false)?;
    let total = usize::try_from(file.metadata()?.len())?;
    ensure!(page.offset <= total, "Offset outside file");
    let mut header = vec![0; total.min(PAGE)];
    file.read_exact(&mut header)?;
    let head = String::from_utf8_lossy(&header);
    ensure!(
        !head.contains('\0') && !head.contains("PRIVATE KEY-----"),
        "Protected file"
    );
    // Include both sides of a page boundary when masking known secrets.
    let overlap = secrets
        .iter()
        .map(|(_, s)| s.len())
        .max()
        .unwrap_or(0)
        .max(32);
    let start = page.offset.saturating_sub(overlap);
    let end = page.offset.saturating_add(PAGE).min(total);
    let mut bytes = vec![0; end.saturating_add(overlap).min(total) - start];
    file.seek(SeekFrom::Start(start as u64))?;
    file.read_exact(&mut bytes)?;
    ensure!(
        !bytes.contains(&0) && !String::from_utf8_lossy(&bytes).contains("PRIVATE KEY-----"),
        "Protected file"
    );
    for (_, secret) in secrets.iter().filter(|(_, s)| !s.is_empty()) {
        let mut i = 0;
        while i + secret.len() <= bytes.len() {
            if bytes[i..].starts_with(secret.as_bytes()) {
                bytes[i..i + secret.len()].fill(b'*');
                i += secret.len();
            } else {
                i += 1;
            }
        }
    }
    let chunk = &bytes[page.offset - start..end - start];
    let text = match std::str::from_utf8(chunk) {
        Ok(text) => text,
        Err(e) if e.error_len().is_none() && end < total => {
            std::str::from_utf8(&chunk[..e.valid_up_to()])?
        }
        Err(e) => return Err(e.into()),
    };
    page.count = text.len();
    let at = page.offset + text.len();
    page.next = (at < total).then_some(at);
    Ok(json!({"text":text,"bytes":total}))
}

#[cfg(not(target_os = "linux"))]
fn directory(_: &Workspace, _: &mut Page) -> Result<Value> {
    anyhow::bail!("Unsupported platform")
}
#[cfg(not(target_os = "linux"))]
fn file_text(_: &Workspace, _: &mut Page, _: &[(String, String)]) -> Result<Value> {
    anyhow::bail!("Unsupported platform")
}

pub(super) fn excerpt(w: &Workspace, path: &str, secrets: &[(String, String)]) -> Option<String> {
    let mut page = Page::new(
        "read_project_file",
        Query {
            path: path.into(),
            ..Default::default()
        },
    );
    file_text(w, &mut page, secrets).ok()?["text"]
        .as_str()
        .map(String::from)
}

fn history(w: &Workspace, page: &mut Page, secrets: &[(String, String)]) -> Result<Value> {
    let mut rows = vec![];
    let mut space = PAGE;
    let through = page.through.unwrap_or(w.store().last_seq()?);
    let mut offset = page.offset;
    for event in w.store().review_page(through)? {
        let agent = event.agent_id.clone();
        let Some(record) = public_record(event) else {
            continue;
        };
        let text = redact_text(record.text, secrets);
        ensure!(text.is_char_boundary(offset), "Bad offset");
        let mut end = (offset + space).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        page.records.push(SourceRef {
            seq: record.seq,
            kind: record.kind.to_string(),
        });
        rows.push(json!({"seq":record.seq,"agent":agent,"kind":record.kind,"at":record.at,"offset":offset,"text":&text[offset..end]}));
        space -= end - offset;
        if end < text.len() {
            page.next_through = Some(record.seq);
            page.next = Some(end);
            break;
        }
        offset = 0;
        page.next_through = (record.seq > 1).then_some(record.seq - 1);
        page.next = page.next_through.map(|_| 0);
        if space < 100 {
            break;
        }
    }
    page.count = rows.len();
    Ok(json!({"records":rows}))
}

impl Page {
    fn new(operation: &str, q: Query) -> Self {
        Self {
            operation: operation.into(),
            path: q.path,
            offset: q.offset,
            through: q.through,
            count: 0,
            next: None,
            next_through: None,
            error: None,
            records: vec![],
        }
    }
}

pub(super) async fn read(
    rt: &Arc<Runtime>,
    uid: &str,
    generation: u64,
    target: String,
    operation: &str,
    q: Query,
) -> Result<(Page, Value)> {
    let uid = uid.to_owned();
    let check = move |rt: &Runtime, crew: &Crew| -> Result<Arc<Workspace>> {
        let desk = load(&db(rt)?, &uid)?;
        ensure!(
            rt.user(&uid).is_some_and(|u| u.is_admin())
                && desk.generation == generation
                && desk
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.review_model.is_some()),
            "Review access changed."
        );
        member(crew, &target).cloned()
    };
    let w = access(rt.clone(), check.clone()).await?;
    let selected = w.clone();
    let secrets = rt.secret_values().await;
    let mut page = Page::new(operation, q);
    let result = tokio::task::spawn_blocking(move || {
        let result = match page.operation.as_str() {
            "list_project_files" => directory(&w, &mut page),
            "read_project_file" => file_text(&w, &mut page, &secrets),
            _ => history(&w, &mut page, &secrets),
        };
        let value = match result {
            Ok(data) => data,
            Err(_) => {
                page.error = Some("Unavailable, protected, binary or outside this project.".into());
                page.records.clear();
                Value::Null
            }
        };
        let data = json!({"target":w.id(),"page":page,"data":value});
        (page, data)
    })
    .await?;
    access(rt.clone(), move |rt, crew| {
        ensure!(
            Arc::ptr_eq(&check(rt, crew)?, &selected),
            "The project changed."
        );
        Ok(result)
    })
    .await
}
