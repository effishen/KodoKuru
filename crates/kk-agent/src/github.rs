//! GitHub.com connections. Only the host sends a credential, and only to
//! GitHub's fixed API origin. A workspace manifest cannot grant access.

use crate::{Runtime, Workspace};
use anyhow::{bail, ensure, Context, Result};
use kk_home::vault::GitHubLink;
use reqwest::{Client, Method, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    workspace: String,
    repository: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    write: bool,
    #[serde(default)]
    merge: bool,
    #[serde(default)]
    revision: String,
}

fn eligible(w: &Workspace) -> bool {
    w.eval_mode.is_none() && !w.monitors() && w.armed_here()
        && (w.admin_owned() || w.is_standing())
}

fn bound(w: &Workspace, g: &GitHubLink) -> bool {
    eligible(w) && w.id() == g.workspace && w.created_at() == g.created
        && w.owner() == g.owner && w.rt.user(&g.admin).is_some_and(|u| u.is_admin())
}

fn active(w: &Workspace, g: &GitHubLink) -> bool {
    bound(w, g) && w.rt.home.machine.machine_id == g.machine
}

async fn links(rt: &Runtime) -> Result<Vec<GitHubLink>> {
    rt.with_vault(|v| v.github_links()).await
}

pub(crate) async fn grants(w: &Workspace) -> Result<Vec<GitHubLink>> {
    if !eligible(w) {
        return Ok(Vec::new());
    }
    Ok(links(&w.rt).await?.into_iter().filter(|g| active(w, g)).collect())
}

pub(crate) async fn current(w: &Workspace, g: &GitHubLink) -> Result<()> {
    ensure!(active(w, g)
        && w.rt.workspace(w.id()).await.is_some_and(|live| std::ptr::eq(live.as_ref(), w))
        && grants(w).await?.iter().any(|live| live.revision == g.revision),
        "GitHub access changed. Check Settings → GitHub and try again.");
    Ok(())
}

// Return an explicit list of safe fields. The token never goes back to the browser.
pub async fn settings(rt: &Runtime) -> Result<Value> {
    let all = rt.workspaces().await;
    let choices: Vec<_> = all.iter().filter(|w| eligible(w)).map(|w| {
        let readers: Vec<_> = all.iter().filter(|r| r.reads(w)).map(|r| r.name()).collect();
        json!({"id": w.id(), "name": w.name(), "agent": w.is_standing(), "readers": readers})
    }).collect();
    let connections: Vec<_> = links(rt).await?.iter().map(|g| {
        let w = all.iter().find(|w| w.id() == g.workspace);
        json!({
            "revision":g.revision, "workspace":g.workspace, "name":w.map(|w| w.name()),
            "repository":g.repository, "private":g.private, "account":g.account,
            "write":g.write, "merge":g.merge, "active":w.is_some_and(|w| active(w, g)),
            "editable":w.is_some_and(|w| bound(w, g)),
        })
    }).collect();
    Ok(json!({"choices": choices, "connections": connections}))
}

pub async fn disconnect(rt: &Runtime, revision: &str) -> Result<()> {
    let _guard = rt.reference_guard.lock().await;
    rt.with_vault(|v| {
        let mut all = v.github_links()?;
        let before = all.len();
        all.retain(|g| g.revision != revision);
        ensure!(before != all.len(), "This GitHub connection changed. Refresh the list.");
        v.save_github_links(&all)
    }).await
}

/// The caller holds reference_guard across workspace removal or transfer.
pub async fn forget(rt: &Runtime, workspace: &str) -> Result<()> {
    rt.with_vault(|v| {
        let mut all = v.github_links()?;
        let before = all.len();
        all.retain(|g| workspace != g.workspace);
        if before != all.len() {
            v.save_github_links(&all)?;
        }
        Ok(())
    }).await
}

pub async fn connect(rt: &Runtime, admin: &str, r: Connect) -> Result<Value> {
    let w = rt.workspace(&r.workspace).await.context("Choose a workspace.")?;
    ensure!(eligible(&w), "Choose an admin workspace or an active General Agent.");
    let repository = r.repository.trim();
    validate_repo(repository)?;
    let links = links(rt).await?;
    let old = links.iter().find(|g| g.workspace == r.workspace
        && g.repository.eq_ignore_ascii_case(repository));
    ensure!(old.map_or("", |g| g.revision.as_str()) == r.revision,
        "This connection exists or changed. Refresh the list and select Edit.");
    if let Some(g) = old {
        ensure!(bound(&w, g), "Access changed. Disconnect this repository first.");
    }
    let mut token = r.token.trim();
    if token.is_empty() {
        token = old.map_or("", |g| g.token.as_str());
    }
    ensure!(token.is_empty() || (token.starts_with("github_pat_") && token.len() <= 512
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
        "Use a fine-grained personal access token from GitHub.");
    ensure!((!r.write || !token.is_empty()) && (!r.merge || r.write),
        "For changes, supply a token and enable write requests.");
    let mut grant = GitHubLink {
        revision: format!("{:032x}", rand::random::<u128>()),
        workspace: w.id().into(), created: w.created_at(), owner: w.owner(),
        admin: admin.into(), machine: rt.home.machine.machine_id.clone(),
        repository: repository.into(), repo_id: old.map_or(0, |g| g.repo_id),
        account: String::new(), private: false, token: token.into(),
        write: r.write, merge: r.merge,
    };
    let (info, login) = probe(&grant).await?;
    grant.account = login;
    grant.repository = info.name;
    grant.repo_id = info.id;
    grant.private = info.private;
    ensure!(!grant.write || !info.archived, "An archived repository is read-only.");
    let _guard = rt.reference_guard.lock().await;
    ensure!(active(&w, &grant) && rt.workspace(w.id()).await.is_some_and(|live| std::sync::Arc::ptr_eq(&live, &w)),
        "Workspace access changed. Refresh the list.");
    rt.with_vault(|v| {
        let mut all = v.github_links()?;
        let same = |g: &GitHubLink| g.workspace == grant.workspace &&
            (g.repo_id == grant.repo_id || g.repository.eq_ignore_ascii_case(&grant.repository));
        ensure!(all.iter().find(|g| same(g)).map_or("", |g| g.revision.as_str()) == r.revision,
            "This GitHub connection changed. Refresh the list.");
        all.retain(|g| !same(g));
        all.push(grant);
        v.save_github_links(&all)
    }).await?;
    Ok(json!({"branch":info.branch}))
}

pub async fn test(rt: &Runtime, revision: &str) -> Result<Value> {
    let all = links(rt).await?;
    let g = all.iter().find(|g| g.revision == revision).context("Refresh the list.")?;
    let w = rt.workspace(&g.workspace).await.context("Workspace unavailable.")?;
    current(&w, g).await?;
    let (info, login) = probe(g).await?;
    ensure!(info.private == g.private, "Repository visibility changed. Choose Edit and save again.");
    current(&w, g).await?;
    Ok(json!({"repository":info.name, "account":login, "branch":info.branch}))
}

fn validate_repo(repo: &str) -> Result<()> {
    let (owner, name) = repo.split_once('/').context("Enter the repository as owner/name.")?;
    ensure!(!owner.is_empty() && owner.len() <= 100
        && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !matches!(name, "" | "." | "..") && name.len() <= 100
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "Enter the repository as owner/name.");
    Ok(())
}

pub(crate) struct Repo {
    pub name: String,
    pub id: u64,
    pub branch: String,
    pub private: bool,
    pub archived: bool,
    pub visibility: String,
}

async fn probe(g: &GitHubLink) -> Result<(Repo, String)> {
    let api = Api::new(g)?;
    let account = if g.token.is_empty() {
        String::new()
    } else {
        let user = api.send(Method::GET, "user", &[], None).await?;
        user["login"].as_str().context("Cannot verify the GitHub account.")?.to_string()
    };
    let info = api.info().await?;
    // Metadata alone works even without the Contents permission.
    api.get("branches", &[("per_page", "1")]).await?;
    Ok((info, account))
}

pub(crate) struct Api<'a> {
    client: Client,
    grant: &'a GitHubLink,
}

impl<'a> Api<'a> {
    pub fn new(grant: &'a GitHubLink) -> Result<Self> {
        validate_repo(&grant.repository)?;
        let client = Client::builder()
            .https_only(true)
            .min_tls_version(reqwest::tls::Version::TLS_1_3)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("KodoKuru/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build().context("Cannot start the GitHub client.")?;
        Ok(Self { client, grant })
    }

    pub async fn info(&self) -> Result<Repo> {
        let data = self.get("", &[]).await?;
        let name = data["full_name"].as_str().context("Missing repository name.")?;
        let id = data["id"].as_u64().context("Missing repository ID.")?;
        ensure!(name.eq_ignore_ascii_case(&self.grant.repository)
            && (self.grant.repo_id == 0 || self.grant.repo_id == id),
            "The GitHub repository changed. Disconnect it and check the owner.");
        let private = data["private"].as_bool().context("Missing repository visibility.")?;
        ensure!(!private || !self.grant.token.is_empty(), "This repository needs a token.");
        Ok(Repo {
            name: name.into(), id, private,
            branch: data["default_branch"].as_str().context("Missing default branch.")?.into(),
            archived: data["archived"].as_bool().unwrap_or(true),
            visibility: data["visibility"].as_str().unwrap_or(if private { "private" } else { "public" }).into(),
        })
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.repository(Method::GET, path, query, None).await
    }

    pub async fn write(&self, w: &Workspace, method: Method, path: &str, data: &Value) -> Result<Value> {
        ensure!(self.grant.write && !self.grant.token.is_empty(), "This connection is read-only.");
        current(w, self.grant).await?;
        self.repository(method, path, &[], Some(data)).await
    }

    async fn repository(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let mut route = format!("repos/{}", self.grant.repository);
        if !path.is_empty() {
            route.push('/');
            route.push_str(path);
        }
        self.send(method, &route, query, body).await
    }

    async fn send(&self, method: Method, route: &str, query: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let mut url = Url::parse("https://api.github.com/")?;
        {
            let mut path = url.path_segments_mut().expect("fixed HTTPS origin");
            for segment in route.split('/') {
                ensure!(!matches!(segment, "" | "." | "..") && !segment.contains(['\\', '%'])
                    && !segment.chars().any(char::is_control), "Invalid GitHub path.");
                path.push(segment);
            }
        }
        let mut request = self.client.request(method, url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2026-03-10")
            .query(query);
        if !self.grant.token.is_empty() {
            request = request.bearer_auth(&self.grant.token);
        }
        if let Some(data) = body {
            request = request.json(data);
        }
        let mut response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                anyhow::anyhow!("GitHub timed out. Check GitHub before retrying a change.")
            } else {
                anyhow::anyhow!("Cannot reach api.github.com. Check this server's network and TLS settings.")
            }
        })?;
        // Never copy a URL, error body, or request headers into an event.
        match response.status().as_u16() {
            200..=299 => {}
            301..=308 => bail!("GitHub redirected the request. Check the repository name and owner."),
            401 => bail!("GitHub rejected the token. Check its expiry and replace it in Settings → GitHub."),
            403 if response.headers().get("x-ratelimit-remaining").is_some_and(|v| v == "0") =>
                bail!("GitHub API limit reached. Wait for the limit to reset."),
            403 => bail!("GitHub denied access. Check token permissions, organisation approval and branch rules."),
            404 => bail!("GitHub cannot find this item. Check its name, the selected repositories and token permissions."),
            409 => bail!("GitHub reported a conflict. Check the branch and latest commit."),
            422 => bail!("GitHub rejected the change. Check the branch, pull request and permissions."),
            429 => bail!("GitHub rate limit reached. Wait before retrying."),
            code => bail!("GitHub returned HTTP {code}. Check GitHub before retrying a change."),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| anyhow::anyhow!("GitHub response interrupted."))? {
            ensure!(bytes.len() + chunk.len() <= 8 * 1024 * 1024, "GitHub response too large. Request a smaller selection.");
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("GitHub returned an unreadable response."))
    }
}
