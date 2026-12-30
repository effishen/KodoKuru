//! Process-wide state: the home folder, engine catalog, vault, inference
//! scheduling, engine health, and the open workspaces.

use anyhow::{bail, Context, Result};
use kk_core::*;
use kk_home::vault::{UnlockedVault, UserInfo};
use kk_home::Home;
use kk_llm::Client;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, RwLock, Semaphore};

use crate::workspace::Workspace;
use crate::{Live, LiveMsg};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct EngineHealth {
    pub id: String,
    pub kind: String,
    /// `online`, `offline`, `unknown`, `locked` (key in vault, vault locked)
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub models: Vec<String>,
    pub busy: u32,
    /// A limit applies only if every caller uses the shared slots.
    pub capacity: Option<u32>,
    pub checked_at: Option<Timestamp>,
    /// Context size the server reported for the model, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_context: Option<u32>,
    /// What KodoKuru actually uses for this engine (chat engines).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<EngineLimits>,
    /// How traffic to the engine is protected: `tls` (post-quantum hybrid
    /// key exchange when the server supports it), `local` (plain HTTP to this
    /// machine) or `plain` (plain HTTP over the network: readable on the way).
    pub transport: String,
    /// Which shared allowance this engine uses, without any account data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowance: Option<&'static str>,
    /// Claude Code and Codex engines: version and sign-in state (no
    /// account details).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude: Option<serde_json::Value>,
}

fn slot_capacity(e: &EngineConfig) -> Option<u32> {
    // Program runs and media tools can overlap outside the inference queue.
    (matches!(e.kind, EngineKind::Chat | EngineKind::Stt) && !e.backend.is_agent_program())
        .then_some(e.max_concurrent)
}

/// See [`EngineHealth::transport`].
pub fn engine_transport(base_url: &str) -> &'static str {
    let u = base_url.trim().to_ascii_lowercase();
    if u.starts_with("https://") {
        return "tls";
    }
    let rest = u.strip_prefix("http://").unwrap_or(&u);
    let authority = rest.split('/').next().unwrap_or("");
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let local = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if local {
        "local"
    } else {
        "plain"
    }
}

/// One step of a running VM check.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VmCheckLiveStep {
    pub name: String,
    /// running | ok | failed
    pub state: String,
    pub detail: String,
    /// Unix ms.
    pub started: i64,
    pub ms: Option<u64>,
}

pub struct Runtime {
    pub home: Home,
    /// Supplied by the server. The tool is read-only and takes no machine ID.
    pub monitor_read: std::sync::OnceLock<fn(&Workspace) -> Result<serde_json::Value>>,
    pub agent_guard: tokio::sync::Mutex<()>,
    /// Serialise the final version check and library write across all workspaces.
    pub skill_guard: tokio::sync::Mutex<()>,
    pub(crate) skill_rules: std::sync::RwLock<SkillRules>,
    pub reference_guard: tokio::sync::Mutex<()>,
    pub(crate) github_logins: tokio::sync::Mutex<HashMap<String, crate::github::Login>>,
    pub(crate) github_refresh: tokio::sync::Mutex<()>,
    pub client: Client,
    engines: RwLock<EnginesFile>,
    vault: RwLock<Option<UnlockedVault>>,
    slots: std::sync::Mutex<HashMap<String, (u32, Arc<Semaphore>)>>,
    health: RwLock<Vec<EngineHealth>>,
    active: std::sync::Mutex<HashMap<String, u32>>,
    workspaces: RwLock<HashMap<String, Arc<Workspace>>>,
    pub live: broadcast::Sender<LiveMsg>,
    vm_check: std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>,
    /// Recent VM check output, for pages that poll instead of streaming.
    vm_check_log: std::sync::Mutex<Vec<String>>,
    /// The VM check's steps so far (from its progress markers), for a live
    /// step list that doesn't depend on the capped log.
    vm_check_steps: std::sync::Mutex<(Option<i64>, Vec<VmCheckLiveStep>)>,
    /// KodoKuru's MCP server for Claude Code runs.
    pub mcp: crate::mcp::Registry,
    /// Installing and signing in Claude Code from the web interface.
    pub claude: Arc<crate::claude_setup::Setup>,
    /// Installing and signing in Codex from the web interface.
    pub codex: Arc<crate::codex_setup::Setup>,
    pub usage: crate::usage::Meter,
    /// User accounts (names and roles; no secrets), for ownership checks.
    users: std::sync::RwLock<Vec<UserInfo>>,
}

/// A request holds this guard during inference. Errors and cancellation also release it.
#[must_use]
pub struct EngineActivity<'a> {
    rt: &'a Runtime,
    id: &'a str,
}

impl Drop for EngineActivity<'_> {
    fn drop(&mut self) {
        self.rt.change_activity(self.id, false);
    }
}

impl Runtime {
    pub fn new(home: Home) -> Result<Arc<Runtime>> {
        let engines = home.load_engines().unwrap_or_else(|e| {
            tracing::error!("engines.toml: {e:#}");
            EnginesFile::default()
        });
        let (live, _) = broadcast::channel(4096);
        let users = if kk_home::vault::exists(&home.vault_path()) {
            kk_home::vault::users(&home.vault_path()).unwrap_or_else(|e| {
                tracing::error!("vault.json: {e:#}");
                Vec::new()
            })
        } else {
            Vec::new()
        };
        Ok(Arc::new(Runtime {
            skill_rules: std::sync::RwLock::new(home.settings.skill_rules.clone()),
            reference_guard: Default::default(),
            github_logins: Default::default(),
            github_refresh: Default::default(),
            home,
            monitor_read: Default::default(),
            agent_guard: Default::default(),
            skill_guard: Default::default(),
            client: Client::new(),
            engines: RwLock::new(engines),
            vault: RwLock::new(None),
            slots: Default::default(),
            active: Default::default(),
            health: RwLock::new(Vec::new()),
            workspaces: RwLock::new(HashMap::new()),
            live,
            vm_check: Default::default(),
            vm_check_log: Default::default(),
            vm_check_steps: Default::default(),
            mcp: Default::default(),
            claude: Default::default(),
            codex: Default::default(),
            usage: Default::default(),
            users: std::sync::RwLock::new(users),
        }))
    }

    pub fn publish(&self, workspace_id: Option<&str>, body: Live) {
        let _ = self.live.send(LiveMsg {
            workspace_id: workspace_id.map(str::to_string),
            body,
        });
    }

    // ------------------------------------------------------------- vault

    pub fn vault_exists(&self) -> bool {
        kk_home::vault::exists(&self.home.vault_path())
    }

    /// All user accounts.
    pub fn users(&self) -> Vec<UserInfo> {
        self.users.read().unwrap().clone()
    }

    pub fn user(&self, id: &str) -> Option<UserInfo> {
        self.users
            .read()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
    }

    /// Change user accounts through the vault, then refresh the list.
    pub async fn with_users<T>(
        &self,
        f: impl FnOnce(&mut UnlockedVault) -> Result<T>,
    ) -> Result<T> {
        let mut g = self.vault.write().await;
        let v = g.as_mut().context("KodoKuru is locked")?;
        let out = f(v);
        *self.users.write().unwrap() = v.users();
        out
    }

    pub async fn is_locked(&self) -> bool {
        self.vault.read().await.is_none()
    }

    /// Install an unlocked vault and resume every workspace's agents.
    pub async fn unlock(self: &Arc<Self>, v: UnlockedVault) {
        *self.users.write().unwrap() = v.users();
        *self.vault.write().await = Some(v);
        self.publish(None, Live::Lock { locked: false });
        let ws: Vec<_> = self.workspaces.read().await.values().cloned().collect();
        for w in ws {
            if w.armed_here() {
                w.resume().await;
            }
        }
        let me = self.clone();
        tokio::spawn(async move { me.check_health().await });
    }

    pub async fn with_vault<T>(
        &self,
        f: impl FnOnce(&mut UnlockedVault) -> Result<T>,
    ) -> Result<T> {
        let mut g = self.vault.write().await;
        let v = g.as_mut().context("KodoKuru is locked")?;
        f(v)
    }

    /// Resolve `secret:<name>`, `env:<VAR>` or a literal key.
    /// Every secret's (name, value), to scrub them out of exports. Empty
    /// while locked.
    pub async fn secret_values(&self) -> Vec<(String, String)> {
        let g = self.vault.read().await;
        let Some(v) = g.as_ref() else { return vec![] };
        let mut entries: Vec<_> = v.names()
            .into_iter()
            .filter_map(|n| v.get(&n).map(|x| (n.clone(), x.to_string())))
            .collect();
        entries.extend(crate::remote::secrets(v));
        for account in v.github_accounts().unwrap_or_default() {
            for token in [&account.token, &account.refresh_token] {
                if !token.is_empty() {
                    entries.push(("GitHub".into(), token.clone()));
                }
            }
        }
        entries
    }

    pub async fn resolve_key(&self, spec: &str) -> Result<Option<String>> {
        if spec.is_empty() {
            return Ok(None);
        }
        if let Some(name) = spec.strip_prefix("secret:") {
            let g = self.vault.read().await;
            let v = g
                .as_ref()
                .context("KodoKuru is locked; log in to unlock secrets")?;
            return Ok(Some(
                v.get(name)
                    .with_context(|| format!("secret {name:?} is not in the vault"))?
                    .to_string(),
            ));
        }
        if let Some(var) = spec.strip_prefix("env:") {
            return Ok(std::env::var(var).ok());
        }
        Ok(Some(spec.to_string()))
    }

    // ----------------------------------------------------------- engines

    // ---------------------------------------------------- prompt profiles

    fn prompts_dir(&self) -> std::path::PathBuf {
        self.home.root.join("prompts")
    }

    /// Text of a prompt profile: `home/prompts/<name>.md` if present (an
    /// override or a custom profile), else the built-in one.
    pub fn prompt_profile(&self, name: &str) -> Option<String> {
        if crate::valid_profile_name(name) {
            if let Ok(t) = std::fs::read_to_string(self.prompts_dir().join(format!("{name}.md"))) {
                return Some(t);
            }
        }
        crate::prompt::builtin_profiles()
            .into_iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, _, t)| t.to_string())
    }

    /// All profiles: (name, description, text, source = builtin | custom | overridden).
    pub fn prompt_profiles(&self) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        let builtins = crate::prompt::builtin_profiles();
        for (n, d, t) in &builtins {
            let custom = std::fs::read_to_string(self.prompts_dir().join(format!("{n}.md"))).ok();
            out.push(serde_json::json!({"name": n, "description": d, "text": custom.clone().unwrap_or_else(|| t.to_string()),
                "builtin_text": t, "source": if custom.is_some() { "overridden" } else { "builtin" }}));
        }
        if let Ok(rd) = std::fs::read_dir(self.prompts_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                let Some(n) = p.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
                    continue;
                };
                if p.extension().and_then(|x| x.to_str()) != Some("md")
                    || builtins.iter().any(|(b, _, _)| *b == n)
                {
                    continue;
                }
                let t = std::fs::read_to_string(&p).unwrap_or_default();
                out.push(serde_json::json!({"name": n, "description": "Custom profile", "text": t, "source": "custom"}));
            }
        }
        out
    }

    pub fn save_prompt_profile(&self, name: &str, text: &str) -> Result<()> {
        anyhow::ensure!(
            crate::valid_profile_name(name),
            "profile names use a-z, 0-9 and -"
        );
        anyhow::ensure!(!text.trim().is_empty(), "the profile is empty");
        std::fs::create_dir_all(self.prompts_dir())?;
        kk_home::write_atomic(
            &self.prompts_dir().join(format!("{name}.md")),
            text.as_bytes(),
        )
    }

    /// Delete a custom profile, or reset an overridden built-in one.
    pub fn delete_prompt_profile(&self, name: &str) -> Result<()> {
        anyhow::ensure!(crate::valid_profile_name(name), "bad profile name");
        let p = self.prompts_dir().join(format!("{name}.md"));
        if p.exists() {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }

    /// The context size the server reported at the last health check (non-
    /// blocking; `None` while the health list is being updated).
    pub fn backend_context_now(&self, id: &str) -> Option<u32> {
        self.health
            .try_read()
            .ok()?
            .iter()
            .find(|h| h.id == id)
            .and_then(|h| h.backend_context)
    }

    /// The limits a run uses for an engine: its settings, narrowed by the
    /// context size the server reported at the last health check.
    pub async fn engine_limits(&self, e: &EngineConfig) -> EngineLimits {
        let backend = self
            .health
            .read()
            .await
            .iter()
            .find(|h| h.id == e.id)
            .and_then(|h| h.backend_context);
        e.limits(backend)
    }

    pub async fn engines(&self) -> EnginesFile {
        self.engines.read().await.clone()
    }

    pub async fn engine(&self, id: &str) -> Option<EngineConfig> {
        self.engines.read().await.get(id).cloned()
    }

    pub async fn set_engines(self: &Arc<Self>, text: &str) -> Result<()> {
        let f = self.home.save_engines_raw(text)?;
        *self.engines.write().await = f;
        self.publish(None, Live::EnginesChanged);
        let me = self.clone();
        tokio::spawn(async move { me.check_health().await });
        Ok(())
    }

    /// Add or change one engine from the settings form (`fields` are the
    /// keys it sets). An API key given with it goes into the vault as
    /// `engine-<id>` and the engine refers to it; the key never reaches
    /// engines.toml.
    pub async fn upsert_engine(
        self: &Arc<Self>,
        mut fields: serde_json::Map<String, serde_json::Value>,
        key: Option<String>,
        make_default: bool,
    ) -> Result<()> {
        let id = fields
            .get("id")
            .and_then(|v| v.as_str())
            .context("engine id is required")?
            .to_string();
        anyhow::ensure!(
            valid_ident(&id),
            "engine id may use letters, digits, '-', '_' and '.'"
        );
        if let Some(k) = key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
            let name = format!("engine-{id}");
            self.with_vault(|v| v.set(&name, &k)).await?;
            fields.insert(
                "api_key".into(),
                serde_json::Value::String(format!("secret:{name}")),
            );
        }
        let f = self.home.upsert_engine(&fields, make_default)?;
        *self.engines.write().await = f;
        self.publish(None, Live::EnginesChanged);
        let me = self.clone();
        tokio::spawn(async move { me.check_health().await });
        Ok(())
    }

    /// Remove an engine (and the key KodoKuru stored for it).
    pub async fn remove_engine(self: &Arc<Self>, id: &str) -> Result<()> {
        let f = self.home.remove_engine(id)?;
        *self.engines.write().await = f;
        self.publish(None, Live::EnginesChanged);
        let name = format!("engine-{id}");
        let _ = self.with_vault(|v| v.remove(&name).map(|_| ())).await;
        let me = self.clone();
        tokio::spawn(async move { me.check_health().await });
        Ok(())
    }

    /// The first Codex engine (for its `command`), or the defaults.
    pub async fn codex_engine(&self) -> EngineConfig {
        self.engines
            .read()
            .await
            .engines
            .iter()
            .find(|e| e.backend == EngineBackend::Codex)
            .cloned()
            .unwrap_or_else(|| {
                toml::from_str("id = \"codex\"\nbackend = \"codex\"").expect("default engine")
            })
    }

    /// The first Claude Code engine (for its `command`), or the defaults.
    pub async fn claude_engine(&self) -> EngineConfig {
        self.engines
            .read()
            .await
            .engines
            .iter()
            .find(|e| e.backend == EngineBackend::ClaudeCode)
            .cloned()
            .unwrap_or_else(|| {
                toml::from_str("id = \"claude\"\nbackend = \"claude_code\"")
                    .expect("default engine")
            })
    }

    /// The chat engine to use: an explicit override (helpers), else the
    /// workspace default, else the global default, else the first chat engine.
    pub async fn chat_engine(
        &self,
        settings: &WorkspaceSettings,
        override_id: Option<&str>,
    ) -> Result<EngineConfig> {
        let engines = self.engines.read().await;
        // Older workspaces can retain a default that Permissions now excludes.
        // Never redirect an explicit agent or tool override to another provider.
        if override_id.unwrap_or_default().is_empty() {
            if let Some(only) = settings.only_allowed_chat(&engines) {
                return Ok(only.clone());
            }
        }
        let candidates = [
            override_id.unwrap_or_default().to_string(),
            settings.default_engine.clone(),
            engines.default_chat.clone(),
        ];
        // The most specific configured choice wins; a bad one is an error, not
        // a fallback. The global default doesn't count when this workspace
        // may not use it (a member's workspace and an engine not shared).
        let skip_global = engines
            .get(&engines.default_chat)
            .is_some_and(|e| !settings.engine_allowed(e));
        let candidates = if skip_global {
            &candidates[..2]
        } else {
            &candidates[..]
        };
        if let Some(id) = candidates.iter().find(|s| !s.is_empty()) {
            return match engines.get(id) {
                Some(e) if e.kind == EngineKind::Chat => {
                    if !settings.engine_allowed(e) {
                        if settings.confined && !e.shared {
                            bail!("engine {:?} isn't shared with members; an admin can share it in Settings → Engines", e.id);
                        }
                        bail!(
                            "engine {:?} is not allowed in this workspace. Choose an allowed engine in Workspace settings → Engines.",
                            e.id
                        );
                    }
                    Ok(e.clone())
                }
                Some(_) => bail!("engine {id:?} is not a chat engine"),
                None => bail!("engine {id:?} is not defined in engines.toml"),
            };
        }
        engines
            .engines
            .iter()
            .find(|e| e.kind == EngineKind::Chat && settings.engine_allowed(e))
            .cloned()
            .context("No chat engine is available. Check Workspace settings → Permissions and Settings → Engines.")
    }

    /// Inference slot for an engine (limits concurrent requests).
    pub fn slot(&self, e: &EngineConfig) -> Arc<Semaphore> {
        let mut m = self.slots.lock().unwrap();
        match m.get(&e.id) {
            Some((n, s)) if *n == e.max_concurrent => s.clone(),
            _ => {
                let s = Arc::new(Semaphore::new(e.max_concurrent as usize));
                m.insert(e.id.clone(), (e.max_concurrent, s.clone()));
                s
            }
        }
    }

    pub fn engine_activity<'a>(&'a self, id: &'a str) -> EngineActivity<'a> {
        self.change_activity(id, true);
        EngineActivity { rt: self, id }
    }

    fn change_activity(&self, id: &str, start: bool) {
        // Publish under the lock so concurrent requests cannot reorder counts.
        let mut active = self.active.lock().unwrap();
        let count = active.entry(id.to_owned()).or_default();
        if start {
            *count += 1;
        } else {
            *count -= 1;
        }
        let busy = *count;
        if busy == 0 {
            active.remove(id);
        }
        self.publish(
            None,
            Live::EngineActivity {
                id: id.into(),
                busy,
            },
        );
    }

    pub async fn health(&self) -> Vec<EngineHealth> {
        let mut h = self.health.read().await.clone();
        let active = self.active.lock().unwrap();
        for e in &mut h {
            e.busy = active.get(&e.id).copied().unwrap_or_default();
        }
        h
    }

    pub async fn check_health(&self) {
        let engines = self.engines().await;
        let mut out = Vec::new();
        for e in &engines.engines {
            let mut h = EngineHealth {
                id: e.id.clone(),
                kind: e.kind.as_str().into(),
                status: "unknown".into(),
                detail: None,
                models: vec![],
                busy: 0,
                capacity: slot_capacity(e),
                checked_at: Some(now()),
                transport: engine_transport(&e.base_url).into(),
                backend_context: None,
                limits: None,
                allowance: (e.backend == EngineBackend::Codex && e.api_key.is_empty())
                    .then_some("chatgpt"),
                claude: None,
            };
            if e.backend == EngineBackend::ClaudeCode {
                // Anthropic's API over HTTPS unless a gateway is set.
                h.transport = if e.base_url.is_empty() {
                    "tls".into()
                } else {
                    engine_transport(&e.base_url).into()
                };
                let key = self.resolve_key(&e.api_key).await;
                match crate::claude::auth_status(&self.home.root, e, matches!(key, Ok(Some(_))))
                    .await
                {
                    Ok(v) => {
                        let signed_in = v["signed_in"].as_bool().unwrap_or(false);
                        h.status = if signed_in {
                            "online"
                        } else if key.is_err() {
                            "locked"
                        } else {
                            "offline"
                        }
                        .into();
                        if !signed_in {
                            h.detail = Some(if e.api_key.is_empty() {
                                "Claude Code is not signed in: Settings → Engines → Claude Code → Sign in".into()
                            } else {
                                "the API key is not available (vault locked or secret missing)"
                                    .into()
                            });
                        }
                        h.models = e
                            .model
                            .is_empty()
                            .then(Vec::new)
                            .unwrap_or_else(|| vec![e.model.clone()]);
                        h.claude = Some(v);
                    }
                    Err(err) => {
                        h.status = "offline".into();
                        h.detail = Some(format!("{err:#}"));
                    }
                }
                out.push(h);
                continue;
            }
            if e.backend == EngineBackend::Codex {
                h.transport = "tls".into();
                let key = self.resolve_key(&e.api_key).await;
                match crate::codex::auth_status(&self.home.root, e, matches!(key, Ok(Some(_))))
                    .await
                {
                    Ok(v) => {
                        let signed_in = v["signed_in"].as_bool().unwrap_or(false);
                        h.status = if signed_in {
                            "online"
                        } else if key.is_err() {
                            "locked"
                        } else {
                            "offline"
                        }
                        .into();
                        if !signed_in {
                            h.detail = Some(if e.api_key.is_empty() {
                                "Codex is not signed in: Settings → Engines → sign in with ChatGPT"
                                    .into()
                            } else {
                                "the API key is not available (vault locked or secret missing)"
                                    .into()
                            });
                        }
                        h.models = e
                            .model
                            .is_empty()
                            .then(Vec::new)
                            .unwrap_or_else(|| vec![e.model.clone()]);
                        // Codex itself can be signed in with an API key.
                        if v["method"] == "api_key" {
                            h.allowance = None;
                        }
                        h.claude = Some(v);
                    }
                    Err(err) => {
                        h.status = "offline".into();
                        h.detail = Some(format!("{err:#}"));
                    }
                }
                out.push(h);
                continue;
            }
            match self.resolve_key(&e.api_key).await {
                Err(err) => {
                    h.status = "locked".into();
                    h.detail = Some(format!("{err:#}"));
                }
                Ok(key) => match self.client.health(e, key.as_deref()).await {
                    Ok(info) => {
                        h.status = "online".into();
                        if !e.model.is_empty()
                            && !info.models.is_empty()
                            && !info.models.iter().any(|m| m == &e.model)
                        {
                            h.detail =
                                Some(format!("model {:?} not listed by the server", e.model));
                        }
                        h.models = info.models;
                        h.backend_context = info.context;
                    }
                    // Some servers don't implement /models; any HTTP answer means it's up.
                    Err(kk_llm::LlmError::Rejected(code, _)) if code == 404 || code == 405 => {
                        h.status = "online".into();
                        h.detail = Some("server has no /models endpoint".into());
                    }
                    Err(err) => {
                        h.status = "offline".into();
                        h.detail = Some(kk_llm::truncate(&err.to_string(), 200));
                    }
                },
            }
            if e.kind == EngineKind::Chat {
                h.limits = Some(e.limits(h.backend_context));
            }
            out.push(h);
        }
        let changed = *self.health.read().await != out;
        *self.health.write().await = out;
        if changed {
            let h = self.health().await;
            self.publish(None, Live::EngineHealth { health: h });
        }
    }

    pub fn spawn_health_loop(self: &Arc<Self>) {
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                me.check_health().await;
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        });
    }

    // -------------------------------------------------------- workspaces

    /// Open every workspace folder in the home.
    pub async fn open_all(self: &Arc<Self>) -> Result<()> {
        let dir = self.home.workspaces_dir();
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .collect();
        entries.sort();
        for p in entries {
            if !kk_store::WorkspaceDir::is_workspace(&p) {
                continue;
            }
            match kk_store::WorkspaceDir::open(&p) {
                Ok(d) => {
                    let w = Workspace::new(self.clone(), d);
                    self.workspaces.write().await.insert(w.id().to_string(), w);
                }
                Err(e) => tracing::error!("cannot open workspace {}: {e:#}", p.display()),
            }
        }
        // References need every workspace to be open first.
        for w in self.workspaces().await {
            w.refresh_refs().await;
        }
        Ok(())
    }

    /// Apply account/owner changes before announcing them. A demoted
    /// reader cannot retain a group or regain one through a later promotion.
    pub async fn refresh_access_held(&self) -> Result<()> {
        for w in self.workspaces().await {
            if !w.admin_owned() && w.manifest().reference_scope != ReferenceScope::Selected {
                w.update_manifest(|m| {
                    m.reference_scope = ReferenceScope::Selected;
                    m.reference_exclusions.clear();
                    m.references.clear();
                })?;
            }
            w.refresh_refs_held().await;
        }
        Ok(())
    }

    /// Delete a workspace for good: its agent stops, its VMs and their
    /// disks are deleted, then its folder. Other workspaces stop reading it.
    pub async fn delete_workspace(&self, id: &str) -> Result<()> {
        let w = self.workspace(id).await.context("no such workspace")?;
        w.erase().await?;
        let _guard = self.reference_guard.lock().await;
        if self.vault_exists() {
            crate::github::forget(self, id).await?;
            crate::remote::forget(self, id).await?;
        }
        self.workspaces.write().await.remove(id);
        for other in self.workspaces().await {
            let m = other.manifest();
            if m.references.iter().any(|r| r.workspace == id)
                || m.reference_exclusions.iter().any(|ex| ex == id)
            {
                other.update_manifest(|m| {
                    m.references.retain(|r| r.workspace != id);
                    m.reference_exclusions.retain(|ex| ex != id);
                })?;
                other.refresh_refs_held().await;
            }
        }
        let root = w.root().to_path_buf();
        drop(w);
        std::fs::remove_dir_all(&root)
            .with_context(|| format!("remove the folder {}", root.display()))?;
        self.publish(None, Live::WorkspacesChanged);
        Ok(())
    }

    pub async fn workspaces(&self) -> Vec<Arc<Workspace>> {
        let mut v: Vec<_> = self.workspaces.read().await.values().cloned().collect();
        v.sort_by_key(|w| std::cmp::Reverse(w.created_at()));
        v
    }

    pub async fn workspace(&self, id: &str) -> Option<Arc<Workspace>> {
        self.workspaces.read().await.get(id).cloned()
    }

    /// Create a workspace belonging to `owner` (a user id).
    pub async fn create_workspace(
        self: &Arc<Self>,
        name: &str,
        template_id: &str,
        owner: &str,
    ) -> Result<Arc<Workspace>> {
        self.create_workspace_with_folder(name, template_id, owner, None)
            .await
    }

    pub async fn create_workspace_with_folder(
        self: &Arc<Self>,
        name: &str,
        template_id: &str,
        owner: &str,
        folder: Option<&str>,
    ) -> Result<Arc<Workspace>> {
        let w = self
            .build_workspace(&self.home.workspaces_dir(), name, template_id, folder)
            .await?;
        if !owner.is_empty() {
            w.update_manifest(|m| m.owner = owner.to_string())?;
        }
        self.workspaces
            .write()
            .await
            .insert(w.id().to_string(), w.clone());
        {
            let _guard = self.reference_guard.lock().await;
            for reader in self.workspaces().await {
                if reader.manifest().reference_scope != ReferenceScope::Selected {
                    reader.refresh_refs_held().await;
                }
            }
        }
        self.publish(None, Live::WorkspacesChanged);
        Ok(w)
    }

    /// An Agent has an ordinary workspace on disk, but no transferable owner.
    /// Build from the bundled General template, never a home override.
    pub async fn new_agent(
        self: &Arc<Self>,
        name: &str,
        engine: &str,
        standing: StandingAgent,
        skill_policy: Policy,
        skill_publishing: SkillPublishing,
    ) -> Result<Arc<Workspace>> {
        let mut template = builtin::templates()
            .into_iter()
            .find(|t| t.id == "general")
            .context("missing General template")?;
        template.agent_name = "Agent".into();
        template.settings.default_engine = engine.to_owned();
        template.settings.allowed_engines = vec![engine.to_owned()];
        template.settings.command_policy = Policy::Ask;
        template.settings.vm_only = true;
        template.settings.skill_policy = skill_policy;
        let monitoring = standing.plan.duty == Duty::Monitoring;
        if monitoring {
            template.skills.clear();
            template.settings.verification = Verification::Off;
            template.settings.require_checklist = false;
            template.settings.prompt_profile = "minimal".into();
        }
        let skills = builtin::skills();
        let dir = kk_store::WorkspaceDir::create_with_agent(
            &self.home.workspaces_dir(),
            name,
            &template,
            &skills,
            Some(standing),
        )?;
        let w = Workspace::new(self.clone(), dir);
        if !monitoring {
            w.update_manifest(|m| {
                m.set_skill_publishing(skill_publishing, &self.home.machine.machine_id)
            })?;
        }
        w.initialize(&template).await?;
        self.workspaces
            .write()
            .await
            .insert(w.id().to_owned(), w.clone());
        self.publish(None, Live::WorkspacesChanged);
        Ok(w)
    }

    async fn build_workspace(
        self: &Arc<Self>,
        parent: &std::path::Path,
        name: &str,
        template_id: &str,
        folder: Option<&str>,
    ) -> Result<Arc<Workspace>> {
        anyhow::ensure!(!name.trim().is_empty(), "workspace needs a name");
        let (template, _) = self
            .home
            .templates()?
            .into_iter()
            .find(|(t, _)| t.id == template_id)
            .with_context(|| format!("unknown template {template_id:?}"))?;
        self.instantiate(parent, name, &template, folder, None)
            .await
    }

    /// Eval workspaces use the template checked at launch and stay out of the sidebar.
    pub(crate) async fn instantiate(
        self: &Arc<Self>,
        parent: &std::path::Path,
        name: &str,
        template: &Template,
        folder: Option<&str>,
        eval_mode: Option<kk_core::eval::EvalMode>,
    ) -> Result<Arc<Workspace>> {
        let skills: Vec<Skill> = self.home.skills()?.into_iter().map(|(s, _)| s).collect();
        let dir = kk_store::WorkspaceDir::create_in_folder(
            parent, name, template, &skills, None, folder,
        )?;
        let w = Workspace::with_mode(self.clone(), dir, eval_mode);
        w.initialize(template).await?;
        Ok(w)
    }

    // ----------------------------------------------------------- VM check

    fn vm_check_path(&self) -> std::path::PathBuf {
        self.home.machine_dir().join("vm-check.json")
    }

    /// Last VM check on this machine, if any (machine-specific: a home
    /// folder moved to another machine starts unchecked there).
    pub fn vm_check_result(&self) -> Option<kk_env::vmcheck::VmCheck> {
        let t = std::fs::read_to_string(self.vm_check_path()).ok()?;
        serde_json::from_str(&t).ok()
    }

    pub fn vm_check_log(&self) -> Vec<String> {
        self.vm_check_log.lock().unwrap().clone()
    }

    /// When the running check started (unix ms) and its steps so far.
    pub fn vm_check_steps(&self) -> (Option<i64>, Vec<VmCheckLiveStep>) {
        self.vm_check_steps.lock().unwrap().clone()
    }

    pub fn vm_check_running(&self) -> bool {
        self.vm_check.lock().unwrap().is_some()
    }

    /// Start the VM check in the background; progress goes out as
    /// `Live::VmCheck`.
    pub fn start_vm_check(self: &Arc<Self>) -> Result<()> {
        let cancel = {
            let mut g = self.vm_check.lock().unwrap();
            anyhow::ensure!(g.is_none(), "a VM check is already running");
            let c = tokio_util::sync::CancellationToken::new();
            *g = Some(c.clone());
            c
        };
        self.vm_check_log.lock().unwrap().clear();
        *self.vm_check_steps.lock().unwrap() =
            (Some(chrono::Utc::now().timestamp_millis()), Vec::new());
        let me = self.clone();
        tokio::spawn(async move {
            me.publish(
                None,
                Live::VmCheck {
                    running: true,
                    line: None,
                    result: None,
                },
            );
            let pub_rt = me.clone();
            let progress = move |line: String| {
                tracing::info!("vm check: {line}");
                {
                    // Step markers from kk_env::vmcheck: "▸ name", "  ok: …", "  failed: …".
                    let mut st = pub_rt.vm_check_steps.lock().unwrap();
                    if let Some(name) = line.strip_prefix("▸ ") {
                        st.1.push(VmCheckLiveStep {
                            name: name.trim().into(),
                            state: "running".into(),
                            detail: String::new(),
                            started: chrono::Utc::now().timestamp_millis(),
                            ms: None,
                        });
                    } else if let Some(last) = st.1.last_mut().filter(|s| s.state == "running") {
                        let done = |s: &mut VmCheckLiveStep, state: &str, d: &str| {
                            s.state = state.into();
                            s.detail = d.trim().into();
                            s.ms =
                                Some((chrono::Utc::now().timestamp_millis() - s.started).max(0)
                                    as u64);
                        };
                        if let Some(d) = line.strip_prefix("  ok: ") {
                            done(last, "ok", d);
                        } else if let Some(d) = line.strip_prefix("  failed: ") {
                            done(last, "failed", d);
                        }
                    }
                }
                {
                    let mut log = pub_rt.vm_check_log.lock().unwrap();
                    log.push(line.clone());
                    let n = log.len();
                    if n > 300 {
                        log.drain(..n - 300);
                    }
                }
                pub_rt.publish(
                    None,
                    Live::VmCheck {
                        running: true,
                        line: Some(line),
                        result: None,
                    },
                );
            };
            let r = kk_env::vmcheck::run(&me.home.cache, &progress, &cancel).await;
            let saved = std::fs::create_dir_all(me.home.machine_dir())
                .map_err(anyhow::Error::from)
                .and_then(|_| {
                    kk_home::write_atomic(
                        &me.vm_check_path(),
                        serde_json::to_string_pretty(&r)?.as_bytes(),
                    )
                });
            if let Err(e) = saved {
                tracing::error!("saving VM check result: {e:#}");
            }
            *me.vm_check.lock().unwrap() = None;
            me.publish(
                None,
                Live::VmCheck {
                    running: false,
                    line: None,
                    result: Some(Box::new(r)),
                },
            );
        });
        Ok(())
    }

    pub fn cancel_vm_check(&self) {
        if let Some(c) = self.vm_check.lock().unwrap().as_ref() {
            c.cancel();
        }
    }

    /// Stop all runs without marking them stopped, so they resume next start,
    /// then shut down VMs cleanly so the home folder can be copied as is.
    pub async fn shutdown(&self) {
        let ws: Vec<_> = self.workspaces.read().await.values().cloned().collect();
        for w in &ws {
            w.shutdown().await;
        }
        let stops = ws
            .iter()
            .map(|w| async move { (w.name(), w.stop_vms().await) });
        for (name, problems) in futures::future::join_all(stops).await {
            for p in problems {
                tracing::warn!("workspace {name}: VM did not stop cleanly: {p}");
            }
        }
        for w in &ws {
            let _ = w.store().checkpoint();
        }
    }
}

#[cfg(test)]
mod slot_capacity_tests {
    use super::*;

    #[test]
    fn only_shared_queues_report_a_limit() {
        for (setting, expected) in [
            ("backend = 'codex'", None),
            ("backend = 'claude_code'", None),
            ("kind = 'image'", None),
            ("kind = 'tts'", None),
            ("kind = 'stt'", Some(3)),
            ("kind = 'chat'", Some(3)),
        ] {
            let config = format!("id = 'demo'\nmax_concurrent = 3\n{setting}");
            let engine: EngineConfig = toml::from_str(&config).unwrap();
            assert_eq!(slot_capacity(&engine), expected, "{setting}");
        }
    }
}

#[cfg(test)]
mod transport_tests {
    #[test]
    fn classifies_engine_urls() {
        use super::engine_transport as t;
        assert_eq!(t("https://api.example.com/v1"), "tls");
        assert_eq!(t("http://127.0.0.1:8000/v1"), "local");
        assert_eq!(t("http://localhost:8000/v1"), "local");
        assert_eq!(t("http://[::1]:8000/v1"), "local");
        assert_eq!(t("http://192.168.1.50:8000/v1"), "plain");
        assert_eq!(t("http://mac.local:8000/v1"), "plain");
    }
}
