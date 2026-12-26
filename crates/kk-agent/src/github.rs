//! GitHub.com connections. Only the host sends a credential, and only to
//! GitHub's fixed API and login endpoints. A workspace manifest cannot grant access.

use crate::{Runtime, Workspace};
use anyhow::{bail, ensure, Context, Result};
use kk_home::vault::{GitHubAccount, GitHubLink};
use reqwest::{Client, Method, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Connect {
    #[serde(default)]
    token: String,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    workspace: String,
    binding: String,
    write: bool,
    merge: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    repository: String,
    repo_id: u64,
    workspaces: Vec<Assignment>,
}

fn nonce() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn binding(w: &Workspace) -> String {
    json!([w.id(), w.created_at(), w.owner()]).to_string()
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

async fn accounts(rt: &Runtime) -> Result<Vec<GitHubAccount>> {
    rt.with_vault(|v| v.github_accounts()).await
}

fn owned(a: &GitHubAccount, rt: &Runtime, admin: &str) -> bool {
    a.admin == admin && a.machine == rt.home.machine.machine_id
        && rt.user(admin).is_some_and(|u| u.is_admin())
}

fn due(a: &GitHubAccount) -> bool {
    a.expires_at > 0 && a.expires_at <= kk_core::now().timestamp() + 120
}

const CHANGED: &str = "GitHub access changed. Refresh Settings → GitHub and try again.";

async fn account(rt: &Runtime, admin: &str, revision: &str) -> Result<GitHubAccount> {
    let a = accounts(rt).await?.into_iter().find(|a| a.revision == revision).context(CHANGED)?;
    ensure!(owned(&a, rt, admin), "The connecting admin must reconnect on this host.");
    if due(&a) { refresh(rt, admin, revision).await } else { Ok(a) }
}

// Tool discovery stays local. Refresh only for the connection actually used.
pub(crate) async fn grants(w: &Workspace) -> Result<Vec<GitHubLink>> {
    let mut out = Vec::new();
    if eligible(w) {
        for a in accounts(&w.rt).await? {
            if owned(&a, &w.rt, &a.admin) {
                for g in &a.grants {
                    if g.admin == a.admin && active(w, g) {
                        out.push(g.clone());
                    }
                }
            }
        }
    }
    Ok(out)
}

pub(crate) async fn authorize(w: &Workspace, g: &GitHubLink) -> Result<GitHubLink> {
    let owner = accounts(&w.rt).await?.into_iter().find(|a|
        a.grants.iter().any(|link| link.revision == g.revision)).context(CHANGED)?;
    let a = account(&w.rt, &g.admin, &owner.revision).await?;
    let mut link = a.grants.iter().find(|link| link.revision == g.revision).context(CHANGED)?.clone();
    current(w, &link).await?;
    link.token = a.token.clone();
    Ok(link)
}

pub(crate) async fn current(w: &Workspace, g: &GitHubLink) -> Result<()> {
    ensure!(active(w, g)
        && w.rt.workspace(w.id()).await.is_some_and(|live| std::ptr::eq(live.as_ref(), w))
        && grants(w).await?.iter().any(|live| live.revision == g.revision),
        "GitHub access changed. Check Settings → GitHub and try again.");
    Ok(())
}

// Explicit allow-list. The vault records and device credentials never leave the host.
pub async fn settings(rt: &Runtime, admin: &str) -> Result<Value> {
    let all = rt.workspaces().await;
    let choices: Vec<_> = all.iter().filter(|w| eligible(w)).map(|w| {
        let readers: Vec<_> = all.iter().filter(|r| r.reads(w)).map(|r| r.name()).collect();
        json!({"id":w.id(), "name":w.name(), "agent":w.is_standing(), "readers":readers, "binding":binding(w)})
    }).collect();
    let connections: Vec<_> = accounts(rt).await?.iter().map(|a| {
        let grants: Vec<_> = a.grants.iter().map(|g| {
            let w = all.iter().find(|w| w.id() == g.workspace);
            json!({
                "revision":g.revision, "workspace":g.workspace, "name":w.map(|w| w.name()),
                "repository":g.repository, "repo_id":g.repo_id, "private":g.private,
                "write":g.write, "merge":g.merge, "active":owned(a, rt, &a.admin) && w.is_some_and(|w| active(w, g)),
            })
        }).collect();
        let kind = if !a.client_id.is_empty() { "app" } else if a.token.is_empty() { "public" } else { "token" };
        json!({"revision":a.revision, "account":a.account, "kind":kind,
            "mine":a.admin == admin, "here":a.machine == rt.home.machine.machine_id,
            "client_id":if a.admin == admin { &a.client_id } else { "" }, "grants":grants})
    }).collect();
    Ok(json!({"choices":choices,"connections":connections}))
}

pub async fn disconnect(rt: &Runtime, revision: &str) -> Result<()> {
    let _guard = rt.reference_guard.lock().await;
    rt.with_vault(|v| {
        let mut all = v.github_accounts()?;
        let before = all.len();
        all.retain(|g| g.revision != revision);
        ensure!(before != all.len(), "This GitHub connection changed. Refresh the list.");
        v.save_github_accounts(&all)
    }).await
}

/// The caller holds reference_guard across workspace removal or transfer.
pub async fn forget(rt: &Runtime, workspace: &str) -> Result<()> {
    rt.with_vault(|v| {
        let mut all = v.github_accounts()?;
        let mut changed = false;
        for a in &mut all {
            let before = a.grants.len();
            a.grants.retain(|g| workspace != g.workspace);
            if before != a.grants.len() {
                a.touch();
                changed = true;
            }
        }
        if changed { v.save_github_accounts(&all)?; }
        Ok(())
    }).await
}

async fn identify(a: &mut GitHubAccount) -> Result<()> {
    if !a.token.is_empty() {
        let user = send(&client()?, &a.token, Method::GET, "user", &[], None).await?;
        a.user_id = user["id"].as_u64().context("Cannot verify the GitHub user.")?;
        a.account = user["login"].as_str().context("Cannot verify the GitHub login.")?.into();
    }
    Ok(())
}

pub async fn connect(rt: &Runtime, admin: &str, r: Connect) -> Result<Value> {
    let token = r.token.trim();
    ensure!((r.public && token.is_empty()) || (!r.public && token.starts_with("github_pat_")
        && token.len() <= 512 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
        "Use a fine-grained GitHub token or choose public read access.");
    let mut a = GitHubAccount::default();
    a.token = token.into();
    identify(&mut a).await?;
    save_connection(rt, admin, &r.revision, a).await
}

async fn save_connection(rt: &Runtime, admin: &str, old: &str, mut a: GitHubAccount) -> Result<Value> {
    a.touch();
    a.admin = admin.into();
    a.machine = rt.home.machine.machine_id.clone();
    let result = json!({"revision":a.revision, "account":a.account});
    let _guard = rt.reference_guard.lock().await;
    rt.with_vault(|v| {
        ensure!(v.user(admin).is_some_and(|u| u.is_admin()), "Admin access required.");
        let mut all = v.github_accounts()?;
        if !old.is_empty() {
            let prev = all.iter_mut().find(|p| p.revision == old && p.admin == admin).context(CHANGED)?;
            ensure!(prev.client_id == a.client_id && prev.token.is_empty() == a.token.is_empty()
                && (if prev.user_id == 0 { prev.account.eq_ignore_ascii_case(&a.account) }
                    else { prev.user_id == a.user_id }),
                "Reconnect with the same account and app, or add a separate connection.");
            // On a new host the old grants remain inactive until reviewed.
            a.grants = std::mem::take(&mut prev.grants);
            for g in &mut a.grants {
                g.revision = nonce();
                g.account = a.account.clone();
            }
        }
        ensure!(!all.iter().any(|p| p.revision != old && p.admin == admin && p.machine == a.machine &&
            (p.token == a.token || (!a.client_id.is_empty() && p.client_id == a.client_id && p.user_id == a.user_id))),
            "This connection already exists. Manage its access or reconnect.");
        all.retain(|p| p.revision != old);
        all.push(a);
        v.save_github_accounts(&all)
    }).await?;
    Ok(result)
}

// Ignore server-supplied next URLs and keep only the few fields used by the picker.
async fn pages(client: &Client, token: &str, route: &str, key: &str) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    for page in 1..=100 {
        let data = send(client, token, Method::GET, route,
            &[("per_page", "100"), ("page", &page.to_string())], None).await?;
        let list = if key.is_empty() { &data } else { &data[key] };
        let items = list.as_array().context("Cannot read the GitHub repository list.")?;
        for item in items {
            let id = item["id"].as_u64().context("Missing GitHub ID.")?;
            if key == "installations" {
                if item["suspended_at"].is_null() { out.push(json!(id)); }
            } else {
                let name = item["full_name"].as_str().context("Missing repository name.")?;
                validate_repo(name)?;
                out.push(json!({"id":id, "name":name, "private":item["private"].as_bool().unwrap_or(true),
                    "archived":item["archived"].as_bool().unwrap_or(true)}));
            }
        }
        if items.len() < 100 || data["total_count"].as_u64().is_some_and(|n| n <= page * 100) {
            return Ok(out);
        }
    }
    bail!("Too many repositories. Limit this connection on GitHub.")
}

async fn installed(client: &Client, token: &str, installation: u64) -> Result<Vec<Value>> {
    pages(client, token, &format!("user/installations/{installation}/repositories"), "repositories").await
}

async fn catalog(a: &GitHubAccount) -> Result<Vec<Value>> {
    if a.token.is_empty() { return Ok(Vec::new()); }
    let client = client()?;
    let mut repos = Vec::new();
    if a.client_id.is_empty() {
        repos = pages(&client, &a.token, "user/repos", "").await?;
    } else {
        let installs = pages(&client, &a.token, "user/installations", "installations").await?;
        ensure!(installs.len() <= 100, "Limit the number of installations for this GitHub App.");
        for id in installs {
            let id = id.as_u64().context("Missing GitHub installation ID.")?;
            for mut repo in installed(&client, &a.token, id).await? {
                repo["installation"] = json!(id);
                repos.push(repo);
            }
        }
    }
    repos.sort_by(|a,b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(repos)
}

pub async fn repositories(rt: &Runtime, admin: &str, revision: &str) -> Result<Value> {
    let a = account(rt, admin, revision).await?;
    let list = catalog(&a).await?;
    ensure!(accounts(rt).await?.iter().any(|p| p.revision == revision && owned(p, rt, admin)), CHANGED);
    Ok(json!({"repositories":list}))
}

fn same_repo(g: &GitHubLink, name: &str, id: u64) -> bool {
    g.repository.eq_ignore_ascii_case(name) || (id != 0 && g.repo_id == id)
}

pub async fn assign(rt: &Runtime, admin: &str, revision: &str, r: Access) -> Result<Value> {
    validate_repo(&r.repository)?;
    ensure!(r.workspaces.len() <= 1000, "Select fewer workspaces.");
    // Revocation must still work offline or with an expired token.
    if r.workspaces.is_empty() {
        let _guard = rt.reference_guard.lock().await;
        return rt.with_vault(|v| {
            let mut all = v.github_accounts()?;
            let a = all.iter_mut().find(|a| a.revision == revision).context(CHANGED)?;
            let before = a.grants.len();
            a.grants.retain(|g| !(g.repo_id == r.repo_id && g.repository.eq_ignore_ascii_case(&r.repository)));
            ensure!(before != a.grants.len(), CHANGED);
            a.touch();
            let result = json!({"revision":a.revision});
            v.save_github_accounts(&all)?;
            Ok(result)
        }).await;
    }

    let a = account(rt, admin, revision).await?;
    let old = a.grants.iter().find(|g| same_repo(g, &r.repository, r.repo_id));
    let mut repo_id = r.repo_id;
    if let Some(g) = old {
        ensure!(g.repository.eq_ignore_ascii_case(&r.repository) && (repo_id == 0 || g.repo_id == repo_id),
            "The repository changed. Remove its previous assignments first.");
        repo_id = g.repo_id;
    }
    let installation = if a.client_id.is_empty() {
        0
    } else {
        let repos = catalog(&a).await?;
        repos.iter().find(|p| p["id"] == repo_id
            && p["name"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(&r.repository)))
            .and_then(|p| p["installation"].as_u64()).context("Select this repository in the GitHub App first.")?
    };

    let mut links = Vec::new();
    for req in &r.workspaces {
        let w = rt.workspace(&req.workspace).await.context(CHANGED)?;
        ensure!(eligible(&w) && binding(&w) == req.binding, CHANGED);
        ensure!(!links.iter().any(|g: &GitHubLink| g.workspace == req.workspace),
            "Select each workspace once.");
        ensure!((!req.write || !a.token.is_empty()) && (!req.merge || req.write),
            "Check the requested write and merge permissions.");
        links.push(GitHubLink {
            revision:nonce(), workspace:w.id().into(), created:w.created_at(), owner:w.owner(),
            admin:admin.into(), machine:a.machine.clone(), repository:r.repository.clone(),
            repo_id, account:a.account.clone(), installation, private:false, token:String::new(),
            write:req.write, merge:req.merge,
        });
    }
    let mut probe = links[0].clone();
    probe.token = a.token.clone();
    // The installation was just verified against the fresh catalog above.
    probe.installation = 0;
    let api = Api::new(&probe)?;
    let info = api.info().await?;
    api.get("branches", &[("per_page", "1")]).await?;
    let _guard = rt.reference_guard.lock().await;
    for g in &mut links {
        ensure!(!g.write || !info.archived, "An archived repository is read-only.");
        g.private = info.private;
        g.repository = info.name.clone();
        g.repo_id = info.id;
        let w = rt.workspace(&g.workspace).await.context(CHANGED)?;
        ensure!(active(&w, g), CHANGED);
    }
    rt.with_vault(|v| {
        let mut all = v.github_accounts()?;
        ensure!(v.user(admin).is_some_and(|u| u.is_admin()), CHANGED);
        for other in all.iter().filter(|p| p.revision != revision) {
            ensure!(!other.grants.iter().any(|g| same_repo(g, &info.name, info.id)
                && links.iter().any(|new| new.workspace == g.workspace)),
                "Another connection already assigns this repository to a selected workspace. Remove that assignment first.");
        }
        let saved = all.iter_mut().find(|p| p.revision == revision && owned(p, rt, admin)).context(CHANGED)?;
        saved.grants.retain(|g| !same_repo(g, &info.name, info.id));
        saved.grants.extend(links);
        saved.touch();
        let result = json!({"revision":saved.revision, "branch":info.branch});
        v.save_github_accounts(&all)?;
        Ok(result)
    }).await
}

pub async fn test(rt: &Runtime, admin: &str, revision: &str) -> Result<Value> {
    let a = account(rt, admin, revision).await?;
    let mut checked = 0;
    for g in &a.grants {
        let Some(w) = rt.workspace(&g.workspace).await else { continue };
        if !active(&w, g) { continue; }
        let link = authorize(&w, g).await?;
        let api = Api::new(&link)?;
        let info = api.info().await?;
        ensure!(info.private == g.private, "Repository visibility changed. Review assignments.");
        api.get("branches", &[("per_page", "1")]).await?;
        current(&w, g).await?;
        checked += 1;
    }
    if checked == 0 {
        ensure!(!a.token.is_empty(), "Assign a public repository first.");
        let mut probe = a.clone();
        identify(&mut probe).await?;
    }
    Ok(json!({"checked":checked}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    client_id: String,
    #[serde(default)]
    revision: String,
}

pub(crate) struct Login {
    id: String,
    device: String,
    client: String,
    revision: String,
    expires: Instant,
    next: Instant,
    interval: u64,
}

// Credentials belong in the POST body. Never accept a caller-supplied URL,
// proxy a GitHub error description or return the device secret to the UI.
async fn oauth(start: bool, params: &[(&str, &str)]) -> Result<Value> {
    let endpoint = if start { "https://github.com/login/device/code" }
        else { "https://github.com/login/oauth/access_token" };
    let mut res = client()?.post(endpoint).header("Accept", "application/json").form(params)
        .send().await.map_err(|_| anyhow::anyhow!("Cannot reach GitHub sign-in."))?;
    ensure!(res.status().is_success() || res.status().is_client_error(), "GitHub sign-in is unavailable.");
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| anyhow::anyhow!("GitHub sign-in interrupted."))? {
        ensure!(bytes.len() + chunk.len() <= 65536, "Unexpected GitHub sign-in response.");
        bytes.extend_from_slice(&chunk);
    }
    let data: Value = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Unreadable GitHub sign-in response."))?;
    match data["error"].as_str() {
        Some("device_flow_disabled") => bail!("Enable Device Flow in your GitHub App settings."),
        Some("incorrect_client_credentials") => bail!("Check the GitHub App client ID."),
        Some("access_denied") => bail!("GitHub sign-in was declined."),
        Some("expired_token") => bail!("The GitHub code expired. Start sign-in again."),
        Some("authorization_pending" | "slow_down") | None if res.status().is_success() => Ok(data),
        _ => bail!("GitHub sign-in failed. Check the client ID and reconnect."),
    }
}

pub async fn begin(rt: &std::sync::Arc<Runtime>, admin: &str, r: Device) -> Result<Value> {
    let client = r.client_id.trim();
    ensure!((8..=100).contains(&client.len()) && client.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "Enter the public client ID of your GitHub App.");
    if !r.revision.is_empty() {
        ensure!(accounts(rt).await?.iter().any(|a| a.admin == admin && a.revision == r.revision
            && a.client_id == client), CHANGED);
    }
    let data = oauth(true, &[("client_id",client), ("scope","offline_access")]).await?;
    let code = data["user_code"].as_str().context("GitHub did not issue a sign-in code.")?;
    let device = data["device_code"].as_str().context("GitHub did not start sign-in.")?;
    let seconds = data["expires_in"].as_u64().unwrap_or(900).min(900);
    let interval = data["interval"].as_u64().unwrap_or(5).max(1);
    ensure!(interval < seconds && !code.is_empty() && !device.is_empty(), "Invalid GitHub sign-in response.");
    let now = Instant::now();
    let ttl = Duration::from_secs(seconds);
    let id = nonce();
    rt.github_logins.lock().await.insert(admin.into(), Login {
        id:id.clone(), device:device.into(), client:client.into(), revision:r.revision,
        expires:now + ttl, next:now + Duration::from_secs(interval), interval,
    });
    let weak = std::sync::Arc::downgrade(rt);
    let user = admin.to_owned();
    let pending = id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(ttl).await;
        if let Some(rt) = weak.upgrade() { cancel(&rt, &user, &pending).await; }
    });
    Ok(json!({"id":id,"code":code,"interval":interval,"expires_in":seconds}))
}

pub async fn cancel(rt: &Runtime, admin: &str, id: &str) {
    let mut logins = rt.github_logins.lock().await;
    if logins.get(admin).is_some_and(|l| l.id == id) { logins.remove(admin); }
}

fn apply_token(a: &mut GitHubAccount, data: &Value) -> Result<()> {
    let token = data["access_token"].as_str().filter(|s| s.starts_with("ghu_"))
        .context("Use a GitHub App with Device Flow enabled.")?;
    let refresh = data["refresh_token"].as_str().filter(|s| s.starts_with("ghr_"))
        .context("Enable expiring user tokens on the GitHub App and reconnect.")?;
    let lifetime = data["expires_in"].as_i64().context("Missing GitHub token lifetime.")?;
    ensure!((121..=86400).contains(&lifetime), "Unexpected GitHub token lifetime.");
    a.token = token.into();
    a.refresh_token = refresh.into();
    a.expires_at = kk_core::now().timestamp() + lifetime;
    Ok(())
}

pub async fn poll(rt: &Runtime, admin: &str, id: &str) -> Result<Value> {
    let (client, device) = {
        let mut logins = rt.github_logins.lock().await;
        let l = logins.get_mut(admin).filter(|l| l.id == id && Instant::now() < l.expires)
            .context("Sign-in expired or cancelled. Start again.")?;
        if Instant::now() < l.next { return Ok(json!({"interval":l.interval})); }
        // Reserve this poll until its response arrives.
        l.next = l.expires;
        (l.client.clone(), l.device.clone())
    };
    let result = oauth(false, &[("client_id",&client), ("device_code",&device),
        ("grant_type","urn:ietf:params:oauth:grant-type:device_code")]).await;
    let mut a = GitHubAccount::default();
    if let Ok(data) = &result {
        if data["error"].is_null() {
            a.client_id = client;
            if let Err(error) = apply_token(&mut a, data) {
                cancel(rt, admin, id).await;
                return Err(error);
            }
            if let Err(error) = identify(&mut a).await {
                cancel(rt, admin, id).await;
                return Err(error);
            }
        }
    }
    let mut logins = rt.github_logins.lock().await;
    let l = logins.get_mut(admin).filter(|l| l.id == id && Instant::now() < l.expires)
        .context("Sign-in expired or cancelled.")?;
    if let Ok(data) = &result {
        if !data["error"].is_null() {
            if data["error"] == "slow_down" { l.interval += 5; }
            l.next = Instant::now() + Duration::from_secs(l.interval);
            return Ok(json!({"interval":l.interval}));
        }
    }
    let revision = l.revision.clone();
    logins.remove(admin);
    result?;
    save_connection(rt, admin, &revision, a).await
}

// Refresh tokens are single use. Re-read after taking the lock and merge
// only the new credential so a concurrent revocation can never be undone.
async fn refresh(rt: &Runtime, admin: &str, revision: &str) -> Result<GitHubAccount> {
    let _guard = rt.github_refresh.lock().await;
    let a = accounts(rt).await?.into_iter().find(|p| p.revision == revision && owned(p, rt, admin))
        .context(CHANGED)?;
    if !due(&a) { return Ok(a); }
    ensure!(!a.refresh_token.is_empty(), "Reconnect the GitHub App.");
    let data = oauth(false, &[("client_id",&a.client_id), ("refresh_token",&a.refresh_token),
        ("grant_type","refresh_token")]).await?;
    rt.with_vault(|v| {
        let mut all = v.github_accounts()?;
        let saved = all.iter_mut().find(|p| owned(p, rt, admin) && p.client_id == a.client_id
            && p.user_id == a.user_id && p.refresh_token == a.refresh_token).context(CHANGED)?;
        apply_token(saved, &data)?;
        let updated = saved.clone();
        v.save_github_accounts(&all)?;
        ensure!(updated.revision == revision, CHANGED);
        Ok(updated)
    }).await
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

pub(crate) struct Api<'a> {
    client: Client,
    grant: &'a GitHubLink,
}

impl<'a> Api<'a> {
    pub fn new(grant: &'a GitHubLink) -> Result<Self> {
        validate_repo(&grant.repository)?;
        let client = client()?;
        Ok(Self { client, grant })
    }

    pub async fn info(&self) -> Result<Repo> {
        if self.grant.installation != 0 {
            // Even public repositories must remain selected in the installation.
            let repos = installed(&self.client, &self.grant.token, self.grant.installation).await?;
            ensure!(repos.iter().any(|r| r["id"] == self.grant.repo_id),
                "The GitHub App no longer has this repository. Review the installation.");
        }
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
        send(&self.client, &self.grant.token, method, &route, query, body).await
    }
}

fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .min_tls_version(reqwest::tls::Version::TLS_1_3)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("KodoKuru/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build().context("Cannot start the GitHub client.")
}

async fn send(client: &Client, token: &str, method: Method, route: &str,
    query: &[(&str, &str)], body: Option<&Value>) -> Result<Value>
{
    let mut url = Url::parse("https://api.github.com/")?;
    {
        let mut path = url.path_segments_mut().expect("fixed HTTPS origin");
        for segment in route.split('/') {
            ensure!(!matches!(segment, "" | "." | "..") && !segment.contains(['\\', '%'])
                && !segment.chars().any(char::is_control), "Invalid GitHub path.");
            path.push(segment);
        }
    }
    let mut request = client.request(method, url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2026-03-10")
        .query(query);
    if !token.is_empty() {
        request = request.bearer_auth(token);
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
        401 => bail!("GitHub rejected the credential. Reconnect in Settings → GitHub."),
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
