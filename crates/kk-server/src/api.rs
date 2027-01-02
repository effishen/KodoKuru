//! JSON API handlers.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use kk_agent::Workspace;
use kk_core::Skill;
use kk_core::*;
use kk_home::vault::{KdfParams, UnlockError, UnlockedVault};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::auth::{clear_cookie, set_cookie, Admin, Authed};
use crate::AppState;

pub struct ApiError(pub(crate) StatusCode, pub(crate) String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}

pub(crate) type R<T = Json<Value>> = Result<T, ApiError>;

pub(crate) fn err(code: StatusCode, msg: impl Into<String>) -> ApiError {
    ApiError(code, msg.into())
}

/// A workspace this user may access. Someone else's workspace is "not
/// found" for a member, so ids reveal nothing.
pub(crate) async fn ws(st: &AppState, a: &Authed, id: &str) -> Result<Arc<Workspace>, ApiError> {
    st.rt
        .workspace(id)
        .await
        .filter(|w| a.can_access(&w.owner()))
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such workspace"))
}

fn logged_in(st: &AppState, token: String, extra: Value) -> Response {
    let mut res = Json(extra).into_response();
    res.headers_mut().insert(
        header::SET_COOKIE,
        set_cookie(&token, st.tls).parse().unwrap(),
    );
    let _ = st;
    res
}

// ------------------------------------------------------------------ auth

pub async fn get_state(
    State(st): State<AppState>,
    headers: HeaderMap,
    tls: Option<axum::Extension<crate::tls::TlsInfo>>,
) -> Json<Value> {
    static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let user = st
        .sessions
        .check(&headers)
        .and_then(|(_, uid)| st.rt.user(&uid));
    Json(json!({
        "version": VERSION,
        "instance": INSTANCE.get_or_init(|| hex::encode(rand::random::<[u8; 16]>())),
        "setup_required": !st.rt.vault_exists(),
        "locked": st.rt.is_locked().await,
        "authenticated": user.is_some(),
        "user": user,
        "home": st.rt.home.root,
        "home_label": (st.rt.home.root == kk_home::default_home_root()).then_some("~/KodoKuruData"),
        "machine": st.rt.home.machine.hostname,
        "terminal": crate::terminals_enabled(&st) && user.as_ref().is_some_and(|u| u.is_admin()),
        "vm_checked": st.rt.vm_check_result().map(|r| r.ok),
        // This browser connection: null when serving plain HTTP (--no-tls).
        "tls": tls.map(|t| t.0),
    }))
}

fn default_admin_name() -> String {
    "admin".into()
}

#[derive(Deserialize)]
pub struct SetupReq {
    code: String,
    #[serde(default = "default_admin_name")]
    name: String,
    password: String,
}

pub async fn setup(
    State(st): State<AppState>,
    Json(r): Json<SetupReq>,
) -> Result<Response, ApiError> {
    if st.rt.vault_exists() {
        return Err(err(StatusCode::CONFLICT, "already set up"));
    }
    kk_home::vault::validate_user_name(&r.name)?;
    kk_home::vault::validate_password(&r.password)?;
    if !st.sessions.take_setup_code(&r.code) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "wrong setup code (see the terminal where KodoKuru was started)",
        ));
    }
    let path = st.rt.home.vault_path();
    let (v, recovery) = tokio::task::spawn_blocking(move || {
        UnlockedVault::create(&path, &r.name, &r.password, KdfParams::DEFAULT)
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    let admin = v.users()[0].id.clone();
    st.rt.unlock(v).await;
    // Workspaces made before accounts existed belong to the first admin.
    adopt_unowned(&st, &admin).await;
    let _ = std::fs::remove_file(st.rt.home.run_dir().join("setup-code"));
    let token = st.sessions.create(&admin);
    Ok(logged_in(&st, token, json!({"recovery_key": recovery})))
}

/// Give workspaces with no owner to `admin` (after setup or migration).
async fn adopt_unowned(st: &AppState, admin: &str) {
    for w in st.rt.workspaces().await {
        if w.owner().is_empty() && !w.is_standing() {
            let _ = w.update_manifest(|m| m.owner = admin.to_string());
        }
    }
}

#[derive(Deserialize)]
pub struct LoginReq {
    #[serde(default = "default_admin_name")]
    name: String,
    password: String,
}

pub async fn login(
    State(st): State<AppState>,
    Json(r): Json<LoginReq>,
) -> Result<Response, ApiError> {
    if !st.rt.vault_exists() {
        return Err(err(StatusCode::CONFLICT, "not set up yet"));
    }
    tokio::time::sleep(st.sessions.backoff()).await;
    let user = if st.rt.is_locked().await {
        let path = st.rt.home.vault_path();
        let (name, pw) = (r.name.clone(), r.password.clone());
        match tokio::task::spawn_blocking(move || UnlockedVault::unlock_login(&path, &name, &pw))
            .await
        {
            Ok(Ok((v, who))) => {
                st.rt.unlock(v).await;
                // An upgraded single-user vault: its workspaces are the admin's.
                if st.rt.users().len() == 1 {
                    adopt_unowned(&st, &who.id).await;
                }
                Some(who)
            }
            Ok(Err(UnlockError::WrongCredentials)) => None,
            Ok(Err(UnlockError::CannotUnlock)) => {
                st.sessions.record(true);
                return Err(err(
                    StatusCode::LOCKED,
                    UnlockError::CannotUnlock.to_string(),
                ));
            }
            Ok(Err(UnlockError::Other(e))) => return Err(e.into()),
            Err(e) => return Err(err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
        }
    } else {
        let (name, pw) = (r.name.clone(), r.password.clone());
        st.rt.with_users(|v| v.login(&name, &pw)).await?
    };
    st.sessions.record(user.is_some());
    let Some(user) = user else {
        return Err(err(StatusCode::UNAUTHORIZED, "wrong name or password"));
    };
    let token = st.sessions.create(&user.id);
    Ok(logged_in(&st, token, json!({"ok": true, "user": user})))
}

#[derive(Deserialize)]
pub struct RecoverReq {
    #[serde(default = "default_admin_name")]
    name: String,
    recovery_key: String,
    new_password: String,
}

/// The recovery key sets a new password for an admin.
pub async fn recover(
    State(st): State<AppState>,
    Json(r): Json<RecoverReq>,
) -> Result<Response, ApiError> {
    kk_home::vault::validate_password(&r.new_password)?;
    tokio::time::sleep(st.sessions.backoff()).await;
    let path = st.rt.home.vault_path();
    let res = tokio::task::spawn_blocking(move || -> Result<(UnlockedVault, String), UnlockError> {
        let mut v = UnlockedVault::unlock_recovery(&path, &r.recovery_key)?;
        let name = r.name.trim().to_ascii_lowercase();
        let Some(u) = v.users().into_iter().find(|u| u.name == name) else {
            return Err(UnlockError::Other(anyhow::anyhow!("there is no user called {name}")));
        };
        if !u.is_admin() {
            return Err(UnlockError::Other(anyhow::anyhow!(
                "{name} isn't an admin; the recovery key resets an admin's password (an admin can reset a member's)"
            )));
        }
        v.set_password(&u.id, &r.new_password)?;
        Ok((v, u.id))
    })
    .await
    .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match res {
        Ok((v, uid)) => {
            st.sessions.record(true);
            st.sessions.clear_user(&uid, None);
            st.rt.unlock(v).await;
            let token = st.sessions.create(&uid);
            Ok(logged_in(&st, token, json!({"ok": true})))
        }
        Err(UnlockError::WrongCredentials) => {
            st.sessions.record(false);
            Err(err(StatusCode::UNAUTHORIZED, "wrong recovery key"))
        }
        Err(UnlockError::CannotUnlock) => Err(err(
            StatusCode::LOCKED,
            UnlockError::CannotUnlock.to_string(),
        )),
        Err(UnlockError::Other(e)) => Err(e.into()),
    }
}

pub async fn logout(State(st): State<AppState>, a: Authed) -> Response {
    st.sessions.remove(&a.token);
    let mut res = Json(json!({"ok": true})).into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, clear_cookie(st.tls).parse().unwrap());
    res
}

#[derive(Deserialize)]
pub struct PasswordReq {
    current: String,
    new: String,
}

/// Change your own password. Your other sessions end.
pub async fn change_password(
    State(st): State<AppState>,
    a: Authed,
    Json(r): Json<PasswordReq>,
) -> R {
    let id = a.user.id.clone();
    st.rt
        .with_users(|v| {
            if !v.verify(&id, &r.current)? {
                anyhow::bail!("current password is wrong");
            }
            v.set_password(&id, &r.new)
        })
        .await?;
    st.sessions.clear_user(&a.user.id, Some(&a.token));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct PasswordCheck {
    password: String,
}

pub async fn rotate_recovery(
    State(st): State<AppState>,
    Admin(a): Admin,
    Json(r): Json<PasswordCheck>,
) -> R {
    let id = a.user.id.clone();
    let key = st
        .rt
        .with_users(|v| {
            if !v.verify(&id, &r.password)? {
                anyhow::bail!("wrong password");
            }
            v.rotate_recovery()
        })
        .await?;
    Ok(Json(json!({"recovery_key": key})))
}

// ------------------------------------------------------------------ users

fn user_view(
    st_users: &[kk_home::vault::UserInfo],
    counts: &std::collections::HashMap<String, usize>,
) -> Vec<Value> {
    st_users
        .iter()
        .map(|u| {
            let mut v = serde_json::to_value(u).unwrap_or_default();
            v["workspaces"] = json!(counts.get(&u.id).copied().unwrap_or(0));
            v
        })
        .collect()
}

pub async fn list_users(State(st): State<AppState>, _a: Admin) -> R {
    let mut counts = std::collections::HashMap::new();
    for w in st.rt.workspaces().await {
        *counts.entry(w.owner()).or_insert(0usize) += 1;
    }
    Ok(Json(json!({"users": user_view(&st.rt.users(), &counts)})))
}

#[derive(Deserialize)]
pub struct NewUser {
    name: String,
    role: kk_home::vault::Role,
    password: String,
}

pub async fn add_user(State(st): State<AppState>, _a: Admin, Json(r): Json<NewUser>) -> R {
    let u = st
        .rt
        .with_users(|v| v.add_user(&r.name, r.role, &r.password))
        .await?;
    st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    Ok(Json(json!({"user": u})))
}

#[derive(Deserialize)]
pub struct UserChange {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    role: Option<kk_home::vault::Role>,
    /// A new password (an admin's reset).
    #[serde(default)]
    password: Option<String>,
}

/// A role or owner change can remove a folder from a running VM. Check
/// only readers that would lose access, before committing the change.
async fn check_owner_change(
    st: &AppState, owner: &str, workspace: Option<&str>, next: Option<&str>,
) -> Result<(), ApiError> {
    let all = st.rt.workspaces().await;
    let affected = |w: &Workspace| workspace.map_or_else(|| w.owner() == owner, |id| w.id() == id);
    let next_admin = next.and_then(|id| st.rt.user(id)).is_some_and(|u| u.is_admin());
    for reader in &all {
        let loses = affected(reader) && (workspace.is_some() || reader.admin_owned())
            || all.iter().any(|target| {
                affected(target) && reader.reads(target) && (
                    reader.manifest().reference_scope == ReferenceScope::Admins && !next_admin
                    || reader.owned_by_member() && next != Some(reader.owner().as_str())
                )
            });
        if loses && !reader.is_standing() {
            reader.check_reference_removal().await
                .map_err(|e| err(StatusCode::CONFLICT, e.to_string()))?;
        }
    }
    Ok(())
}

pub async fn update_user(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(id): Path<String>,
    Json(r): Json<UserChange>,
) -> R {
    if id == a.user.id && r.role == Some(kk_home::vault::Role::Member) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "you can't take away your own admin role; another admin can",
        ));
    }
    let _access = st.rt.reference_guard.lock().await;
    let _skills = st.rt.skill_guard.lock().await;
    if r.role == Some(kk_home::vault::Role::Member) && st.rt.user(&id).is_some_and(|u| u.is_admin()) {
        check_owner_change(&st, &id, None, None).await?;
    }
    let u = st
        .rt
        .with_users(|v| {
            if let Some(pw) = &r.password {
                v.set_password(&id, pw)?;
            }
            v.update_user(&id, r.name.as_deref(), r.role)
        })
        .await?;
    if r.role.is_some() {
        st.rt.refresh_access_held().await?;
    }
    if r.password.is_some() {
        st.sessions.clear_user(&id, Some(&a.token));
    }
    st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    Ok(Json(json!({"user": u})))
}

/// Remove an account. Their workspaces stay, visible to admins, who can
/// give them to someone else.
pub async fn delete_user(State(st): State<AppState>, Admin(a): Admin, Path(id): Path<String>) -> R {
    if id == a.user.id {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "you can't remove your own account; another admin can",
        ));
    }
    let _access = st.rt.reference_guard.lock().await;
    let _skills = st.rt.skill_guard.lock().await;
    check_owner_change(&st, &id, None, None).await?;
    st.rt.with_users(|v| v.remove_user(&id)).await?;
    st.rt.refresh_access_held().await?;
    st.sessions.clear_user(&id, None);
    st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct OwnerReq {
    owner: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameWorkspace {
    name: String,
    previous: String,
}

pub async fn rename_workspace(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(r): Json<RenameWorkspace>,
) -> R {
    // Serialize with owner changes and other renames. Folder and reference names stay fixed.
    let _access = st.rt.reference_guard.lock().await;
    let w = ws(&st, &a, &id).await?;
    if w.is_standing() {
        return Err(err(StatusCode::BAD_REQUEST, "Use Agent settings to rename an agent."));
    }
    let name = r.name.trim();
    if name.is_empty() || name.chars().count() > 120 || r.name.chars().any(char::is_control) {
        return Err(err(StatusCode::BAD_REQUEST, "Enter a name with 1 to 120 characters on one line."));
    }
    if w.name() != r.previous {
        return Err(err(StatusCode::CONFLICT, "The name changed. Cancel and edit the new name."));
    }
    if name != r.previous {
        w.update_manifest(|m| m.name = name.to_owned())?;
        st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    }
    Ok(Json(json!({"name": name})))
}

/// Give a workspace to another user (admins).
pub async fn set_owner(
    State(st): State<AppState>,
    Admin(a): Admin,
    Path(id): Path<String>,
    Json(r): Json<OwnerReq>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    if w.is_standing() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Agents are for administrators only",
        ));
    }
    let _access = st.rt.reference_guard.lock().await;
    if st.rt.user(&r.owner).is_none() {
        return Err(err(StatusCode::BAD_REQUEST, "no such user"));
    }
    let _guard = st.rt.skill_guard.lock().await;
    if w.owner() != r.owner {
        check_owner_change(&st, &w.owner(), Some(w.id()), Some(&r.owner)).await?;
        kk_agent::github::forget(&st.rt, w.id()).await?;
        kk_agent::remote::forget(&st.rt, w.id()).await?;
    }
    // The new owner's rules (engines, VM-only) apply to
    // the next run.
    w.update_manifest(|m| {
        if m.owner != r.owner {
            m.usage_guard = None;
            m.reference_scope = ReferenceScope::Selected;
            m.reference_exclusions.clear();
            m.references.clear();
            m.skill_publishing_on.clear();
            m.settings.skill_publishing = SkillPublishing::Disabled;
        }
        m.owner = r.owner.clone();
    })?;
    st.rt.refresh_access_held().await?;
    st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    Ok(Json(json!({"ok": true})))
}

// ---------------------------------------------------- engines & secrets

/// Admins get the whole configuration. Members get only the engines shared
/// with them, without keys or addresses.
pub async fn get_engines(State(st): State<AppState>, a: Authed) -> R {
    if a.user.is_admin() {
        return Ok(Json(json!({
            "raw": st.rt.home.engines_raw()?,
            "engines": st.rt.engines().await,
            "health": st.rt.health().await,
        })));
    }
    let f = st.rt.engines().await;
    let shared: Vec<&EngineConfig> = f.engines.iter().filter(|e| e.shared).collect();
    let ids: std::collections::HashSet<&str> = shared.iter().map(|e| e.id.as_str()).collect();
    let engines: Vec<Value> = shared
        .iter()
        .map(|e| json!({"id": e.id, "kind": e.kind, "backend": e.backend, "model": e.model, "reasoning_effort": e.reasoning_effort, "supported_efforts": e.supported_efforts, "notes": e.notes, "cost": e.cost, "shared": true}))
        .collect();
    let default_chat = if ids.contains(f.default_chat.as_str()) {
        f.default_chat.clone()
    } else {
        String::new()
    };
    let health: Vec<_> = st
        .rt
        .health()
        .await
        .into_iter()
        .filter(|h| ids.contains(h.id.as_str()))
        .collect();
    Ok(Json(json!({
        "raw": null,
        "engines": {"engines": engines, "default_chat": default_chat},
        "health": health,
    })))
}

#[derive(Deserialize)]
pub struct RawReq {
    raw: String,
}

pub async fn put_engines(State(st): State<AppState>, _a: Admin, Json(r): Json<RawReq>) -> R {
    st.rt.set_engines(&r.raw).await?;
    Ok(Json(json!({"engines": st.rt.engines().await})))
}

pub async fn check_engines(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.check_health().await;
    Ok(Json(json!({"health": st.rt.health().await})))
}

#[derive(Deserialize)]
pub struct EngineEntryReq {
    /// The keys the form sets (`null` removes one).
    engine: serde_json::Map<String, Value>,
    /// An API key to store in the vault for this engine.
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    make_default: bool,
}

pub async fn upsert_engine(
    State(st): State<AppState>,
    _a: Admin,
    Json(r): Json<EngineEntryReq>,
) -> R {
    st.rt.upsert_engine(r.engine, r.key, r.make_default).await?;
    Ok(Json(
        json!({"engines": st.rt.engines().await, "raw": st.rt.home.engines_raw()?}),
    ))
}

#[derive(Deserialize)]
pub struct ModelsReq {
    #[serde(default)]
    backend: EngineBackend,
    #[serde(default)]
    base_url: String,
    /// A key typed into the form (not stored yet).
    #[serde(default)]
    key: Option<String>,
    /// An engine being edited. Never accept an executable from the browser.
    #[serde(default)]
    engine: Option<String>,
}

/// The same admin-only model picker for new and saved engines.
pub async fn list_models(State(st): State<AppState>, _a: Admin, Json(r): Json<ModelsReq>) -> R {
    let url = r.base_url.trim().trim_end_matches('/');
    let saved = match r.engine.as_deref() {
        None => None,
        Some(id) => Some(
            st.rt
                .engine(id)
                .await
                .filter(|e| e.backend == r.backend)
                .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Check the selected engine."))?,
        ),
    };
    let key = match r.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) if r.backend != EngineBackend::Codex => Some(key.to_owned()),
        _ => match &saved {
            Some(e) if !e.api_key.is_empty() => {
                if r.backend == EngineBackend::Openai
                    && e.base_url.trim().trim_end_matches('/') != url
                {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "Enter a key for the new server address.",
                    ));
                }
                st.rt.resolve_key(&e.api_key).await?
            }
            _ => None,
        },
    };
    let root = &st.rt.home.root;
    let lookup = async {
        match r.backend {
            EngineBackend::Codex => {
                let engine = match saved {
                    Some(e) => e,
                    None => st.rt.codex_engine().await,
                };
                kk_agent::catalog::codex_models(root, &engine, key.as_deref())
                    .await
                    .map_err(|_| {
                        "Cannot read the Codex model list. Check the installation and sign-in."
                            .to_owned()
                    })
            }
            EngineBackend::ClaudeCode if key.is_none() => {
                let engine = match saved {
                    Some(e) => e,
                    None => {
                        let mut defaults = st.rt.claude_engine().await;
                        defaults.base_url.clear();
                        defaults
                    }
                };
                kk_agent::catalog::claude_models(root, &engine).await
                    .map_err(|_| "Cannot read the Claude Code model list. Check the installation and sign-in.".to_owned())
            }
            backend => {
                let anthropic = backend == EngineBackend::ClaudeCode;
                let base = if anthropic {
                    saved
                        .as_ref()
                        .map(|e| e.base_url.trim())
                        .filter(|u| !u.is_empty())
                        .unwrap_or("https://api.anthropic.com")
                } else {
                    url
                };
                st.rt
                    .client
                    .list_models(base, key.as_deref(), anthropic)
                    .await
                    .map_err(|e| e.to_string())
            }
        }
    };
    let models = tokio::time::timeout(std::time::Duration::from_secs(15), lookup)
        .await
        .map_err(|_| {
            err(
                StatusCode::GATEWAY_TIMEOUT,
                "The model list took too long. Try again.",
            )
        })?
        .map_err(|e| err(StatusCode::BAD_GATEWAY, e))?;
    Ok(Json(json!({"models":models})))
}

pub async fn delete_engine(State(st): State<AppState>, _a: Admin, Path(id): Path<String>) -> R {
    st.rt.remove_engine(&id).await?;
    Ok(Json(
        json!({"engines": st.rt.engines().await, "raw": st.rt.home.engines_raw()?}),
    ))
}

/// Claude Code on this machine: installed version, install job, sign-in.
pub async fn claude_status(State(st): State<AppState>, _a: Admin) -> R {
    let root = &st.rt.home.root;
    let engine = st.rt.claude_engine().await;
    let program = kk_agent::claude::program(&engine, root).ok();
    let auth = match &program {
        Some(_) => kk_agent::claude::auth_status(root, &engine, false)
            .await
            .unwrap_or_else(|e| json!({"error": format!("{e:#}")})),
        None => Value::Null,
    };
    Ok(Json(json!({
        "installed": program.as_ref().map(|p| json!({
            "path": p.path.display().to_string(),
            "managed": kk_agent::claude_setup::managed_program(root).is_some_and(|m| m.canonicalize().ok().as_ref() == Some(&p.path)),
            "version": auth["version"],
        })),
        "bubblewrap": std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("bwrap").is_file())),
        "job": st.rt.claude.job(),
        "auth": auth,
        "login_pending": st.rt.claude.pending_login().await,
    })))
}

#[derive(Deserialize)]
pub struct ChannelQ {
    #[serde(default)]
    channel: Option<String>,
}

pub async fn claude_latest(_st: State<AppState>, _a: Admin, Query(q): Query<ChannelQ>) -> R {
    let version =
        kk_agent::claude_setup::latest_version(q.channel.as_deref().unwrap_or("latest")).await?;
    Ok(Json(json!({"version": version})))
}

pub async fn claude_install(State(st): State<AppState>, _a: Admin, Json(q): Json<ChannelQ>) -> R {
    st.rt.claude.start_install(
        st.rt.home.root.clone(),
        q.channel.unwrap_or_else(|| "latest".into()),
    )?;
    Ok(Json(json!({"job": st.rt.claude.job()})))
}

#[derive(Deserialize)]
pub struct ClaudeLoginReq {
    #[serde(default)]
    console: bool,
}

pub async fn claude_login(
    State(st): State<AppState>,
    _a: Admin,
    Json(r): Json<ClaudeLoginReq>,
) -> R {
    let engine = st.rt.claude_engine().await;
    let url = st
        .rt
        .claude
        .start_login(&st.rt.home.root, &engine, r.console)
        .await?;
    Ok(Json(json!({"url": url})))
}

#[derive(Deserialize)]
pub struct ClaudeCodeReq {
    code: String,
}

pub async fn claude_login_code(
    State(st): State<AppState>,
    _a: Admin,
    Json(r): Json<ClaudeCodeReq>,
) -> R {
    let message = st.rt.claude.finish_login(&r.code).await?;
    let rt = st.rt.clone();
    tokio::spawn(async move { rt.check_health().await });
    Ok(Json(json!({"ok": true, "message": message})))
}

pub async fn claude_login_cancel(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.claude.cancel_login().await;
    Ok(Json(json!({"ok": true})))
}

pub async fn claude_logout(State(st): State<AppState>, _a: Admin) -> R {
    let engine = st.rt.claude_engine().await;
    kk_agent::claude_setup::logout(&st.rt.home.root, &engine)?;
    let rt = st.rt.clone();
    tokio::spawn(async move { rt.check_health().await });
    Ok(Json(json!({"ok": true})))
}

/// Codex on this machine: installed version, install job, sign-in.
pub async fn codex_status(State(st): State<AppState>, _a: Admin) -> R {
    let root = &st.rt.home.root;
    let engine = st.rt.codex_engine().await;
    let program = kk_agent::codex::program(&engine, root).ok();
    let managed = program
        .as_ref()
        .is_some_and(|p| kk_agent::codex_setup::is_managed(root, &p.path));
    let auth = match &program {
        Some(_) => kk_agent::codex::auth_status(root, &engine, false)
            .await
            .unwrap_or_else(|e| json!({"error": format!("{e:#}")})),
        None => Value::Null,
    };
    Ok(Json(json!({
        "installed": program.as_ref().map(|p| json!({
            "path": p.path.display().to_string(),
            "managed": managed,
            "direct_tools": managed && !kk_agent::codex_setup::has_code_mode_host(&p.path),
            "version": auth["version"],
        })),
        "bubblewrap": std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("bwrap").is_file())),
        "job": st.rt.codex.job(),
        "auth": auth,
        "login": st.rt.codex.login_state(),
    })))
}

pub async fn codex_latest(_st: State<AppState>, _a: Admin) -> R {
    Ok(Json(
        json!({"version": kk_agent::codex_setup::latest_version().await?}),
    ))
}

pub async fn codex_install(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.codex.start_install(st.rt.home.root.clone())?;
    Ok(Json(json!({"job": st.rt.codex.job()})))
}

/// Repair only the selected managed installation. Never replace a custom command.
pub async fn codex_repair(State(st): State<AppState>, _a: Admin) -> R {
    let root = &st.rt.home.root;
    let engine = st.rt.codex_engine().await;
    if !kk_agent::codex::program(&engine, root)
        .is_ok_and(|p| kk_agent::codex_setup::is_managed(root, &p.path))
    {
        return Err(err(StatusCode::CONFLICT, "Select a managed Codex installation to repair."));
    }
    st.rt.codex.start_repair(root.clone())?;
    Ok(Json(json!({"job": st.rt.codex.job()})))
}

/// Start a device-code sign-in: the link and code to show the user.
pub async fn codex_login(State(st): State<AppState>, _a: Admin) -> R {
    let engine = st.rt.codex_engine().await;
    st.rt.usage.clear().await;
    let login = st.rt.codex.start_login(&st.rt.home.root, &engine).await?;
    let rt = st.rt.clone();
    // Recheck engines once the sign-in has had time to finish.
    tokio::spawn(async move {
        for _ in 0..90 {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            if rt.codex.login_state().state != "waiting" {
                rt.usage.clear().await;
                rt.check_health().await;
                break;
            }
        }
    });
    Ok(Json(json!({"login": login})))
}

pub async fn codex_login_cancel(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.codex.cancel_login().await;
    Ok(Json(json!({"ok": true})))
}

pub async fn codex_logout(State(st): State<AppState>, _a: Admin) -> R {
    let engine = st.rt.codex_engine().await;
    kk_agent::codex_setup::logout(&st.rt.home.root, &engine)?;
    st.rt.usage.clear().await;
    let rt = st.rt.clone();
    tokio::spawn(async move { rt.check_health().await });
    Ok(Json(json!({"ok": true})))
}

// GitHub grants are managed by admins only. Never return a vault record.
pub async fn github_connections(State(st): State<AppState>, Admin(a): Admin) -> R {
    Ok(Json(kk_agent::github::settings(&st.rt, &a.user.id).await?))
}

pub async fn connect_github(
    State(st): State<AppState>, Admin(a): Admin, Json(r): Json<kk_agent::github::Connect>,
) -> R {
    Ok(Json(kk_agent::github::connect(&st.rt, &a.user.id, r).await?))
}

pub async fn begin_github(
    State(st): State<AppState>, Admin(a): Admin, Json(r): Json<kk_agent::github::Device>,
) -> R {
    Ok(Json(kk_agent::github::begin(&st.rt, &a.user.id, r).await?))
}

pub async fn poll_github(
    State(st): State<AppState>, Admin(a): Admin, Path(id): Path<String>,
) -> R {
    Ok(Json(kk_agent::github::poll(&st.rt, &a.user.id, &id).await?))
}

pub async fn cancel_github(
    State(st): State<AppState>, Admin(a): Admin, Path(id): Path<String>,
) -> R {
    kk_agent::github::cancel(&st.rt, &a.user.id, &id).await;
    Ok(Json(json!({"ok":true})))
}

pub async fn github_repositories(
    State(st): State<AppState>, Admin(a): Admin, Path(revision): Path<String>,
) -> R {
    Ok(Json(kk_agent::github::repositories(&st.rt, &a.user.id, &revision).await?))
}

pub async fn assign_github(
    State(st): State<AppState>, Admin(a): Admin, Path(revision): Path<String>,
    Json(r): Json<kk_agent::github::Access>,
) -> R {
    Ok(Json(kk_agent::github::assign(&st.rt, &a.user.id, &revision, r).await?))
}

pub async fn test_github(
    State(st): State<AppState>, Admin(a): Admin, Path(revision): Path<String>,
) -> R {
    Ok(Json(kk_agent::github::test(&st.rt, &a.user.id, &revision).await?))
}

pub async fn disconnect_github(
    State(st): State<AppState>, _a: Admin, Path(revision): Path<String>,
) -> R {
    kk_agent::github::disconnect(&st.rt, &revision).await?;
    Ok(Json(json!({"ok":true})))
}

pub async fn list_secrets(State(st): State<AppState>, _a: Admin) -> R {
    let names = st.rt.with_vault(|v| Ok(v.names())).await?;
    Ok(Json(json!({"names": names})))
}

#[derive(Deserialize)]
pub struct SecretReq {
    value: String,
}

pub async fn put_secret(
    State(st): State<AppState>,
    _a: Admin,
    Path(name): Path<String>,
    Json(r): Json<SecretReq>,
) -> R {
    st.rt.with_vault(|v| v.set(&name, &r.value)).await?;
    let rt = st.rt.clone();
    tokio::spawn(async move { rt.check_health().await });
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_secret(State(st): State<AppState>, _a: Admin, Path(name): Path<String>) -> R {
    let had = st.rt.with_vault(|v| v.remove(&name)).await?;
    Ok(Json(json!({"deleted": had})))
}

// ------------------------------------------------- skills & templates

pub async fn export_skills(State(st): State<AppState>, _a: Admin) -> R<Response> {
    let data = st.rt.export_skills().await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"kodokuru-skills.json\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        data,
    )
        .into_response())
}

pub async fn import_skills(
    State(st): State<AppState>,
    _a: Admin,
    Json(request): Json<kk_agent::skill_transfer::Import>,
) -> R<Json<kk_agent::skill_transfer::Preview>> {
    let preview = st.rt.import_skills(request).await?.ok_or_else(|| {
        err(
            StatusCode::CONFLICT,
            "The library or file changed. Preview the import again.",
        )
    })?;
    Ok(Json(preview))
}

pub async fn list_skills(State(st): State<AppState>, a: Authed) -> R {
    let report = kk_agent::skills::library_report(&st.rt).await?;
    Ok(Json(
        json!({"skills": report, "groups": kk_agent::tools::GROUPS,
            "rules": a.user.is_admin().then(|| st.rt.rules())}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRules {
    expected: SkillRules,
    rules: SkillRules,
    revisions: std::collections::BTreeMap<String, String>,
}

pub async fn put_skill_rules(
    State(st): State<AppState>,
    _a: Admin,
    Json(mut req): Json<ChangeRules>,
) -> R {
    req.rules.instructions = req.rules.instructions.trim().to_string();
    req.rules.modes.retain(|_, m| *m != SkillActivation::OnDemand);
    let text = &req.rules.instructions;
    if text.len() > 8192 || text.contains('\0') {
        return Err(err(StatusCode::BAD_REQUEST, "Use up to 8 KiB of plain text."));
    }
    if st.rt.is_locked().await || st.rt.contains_credential(text).await? {
        return Err(err(StatusCode::BAD_REQUEST, "Unlock KodoKuru and remove credentials before sharing instructions."));
    }
    let _guard = st.rt.skill_guard.lock().await;
    if st.rt.rules() != req.expected {
        return Err(err(StatusCode::CONFLICT, "Another admin changed the rules. Reload and review them."));
    }
    let catalog = st.rt.home.skills()?;
    let mut size = text.len();
    for (name, mode) in &req.rules.modes {
        let (skill, _) = catalog.iter().find(|(s, _)| s.name == *name)
            .ok_or_else(|| err(StatusCode::CONFLICT, "The skill list changed. Reload it."))?;
        if req.revisions.get(name) != Some(&kk_agent::skills::revision(skill)) {
            return Err(err(StatusCode::CONFLICT, "A skill changed. Review the current instructions."));
        }
        if *mode == SkillActivation::Always {
            st.rt.check_library_skill(skill).await?;
            size += skill.to_markdown().len();
        }
    }
    if size > 65536 {
        return Err(err(StatusCode::BAD_REQUEST, "Keep global instructions and always-active skills under 64 KiB in total."));
    }
    st.rt.save_rules(&req.expected, req.rules.clone())?;
    Ok(Json(json!({"rules": req.rules})))
}

#[derive(Deserialize)]
pub struct SkillReq {
    #[serde(default)]
    expected: Option<String>,
    description: String,
    body: String,
    #[serde(default)]
    tools: Vec<String>,
}

fn check_skill_revision(expected: Option<&str>, skill: Option<&Skill>) -> Result<(), ApiError> {
    if expected.is_some_and(|v| v != skill.map(kk_agent::skills::revision).unwrap_or_default()) {
        return Err(err(
            StatusCode::CONFLICT,
            "The skill changed. Open it again and review the latest version.",
        ));
    }
    Ok(())
}

pub async fn put_skill(
    State(st): State<AppState>,
    _a: Admin,
    Path(name): Path<String>,
    Json(r): Json<SkillReq>,
) -> R {
    let skill = Skill {
        name,
        description: r.description,
        tools: r.tools,
        body: r.body,
    };
    let current = st.rt.home.skill(&skill.name)?;
    check_skill_revision(r.expected.as_deref(), current.as_ref())?;
    st.rt.check_library_skill(&skill).await?;
    let _guard = st.rt.skill_guard.lock().await;
    st.rt.write_library_skill(&skill, current.as_ref())?;
    Ok(Json(json!({"skill": skill})))
}

pub async fn delete_skill(State(st): State<AppState>, _a: Admin, Path(name): Path<String>) -> R {
    let _guard = st.rt.skill_guard.lock().await;
    let Some(current) = st.rt.home.skill(&name)? else {
        return Ok(Json(json!({"deleted": false})));
    };
    if !st.rt.home.skills_dir().join(&name).join("SKILL.md").is_file() {
        return Ok(Json(json!({"deleted": false})));
    }
    st.rt.change_library_entry(&current, None)?;
    Ok(Json(json!({"deleted": true})))
}

pub async fn workspace_skills(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let report = kk_agent::skills::workspace_report(&st.rt, &w)?;
    let library: Vec<Value> = st
        .rt
        .home
        .skills()?
        .into_iter()
        .filter(|(s, _)| w.activation(&s.name) == SkillActivation::OnDemand
            && !report.iter().any(|r| r.skill.name == s.name))
        .map(|(s, src)| json!({"name": s.name, "description": s.description, "source": src, "revision": kk_agent::skills::revision(&s)}))
        .collect();
    Ok(Json(json!({"skills": report, "available": library})))
}

#[derive(Default, Deserialize)]
pub struct SkillVersions {
    local: Option<String>,
    library: Option<String>,
}

/// add: copy from the library into the workspace · remove · promote: copy
/// the workspace's version into the library.
pub async fn workspace_skill_action(
    State(st): State<AppState>,
    a: Authed,
    Path((id, name, action)): Path<(String, String, String)>,
    versions: Option<Json<SkillVersions>>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let versions = versions.map(|v| v.0).unwrap_or_default();
    // The skill library is shared by everyone.
    if action.contains("promote") && !a.user.is_admin() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "only admins can add skills to the shared library",
        ));
    }
    let local = w.dir().skill(&name)?;
    let current = st.rt.home.skill(&name)?;
    check_skill_revision(versions.local.as_deref(), local.as_ref())?;
    check_skill_revision(versions.library.as_deref(), current.as_ref())?;
    match action.as_str() {
        "add" => {
            if w.activation(&name) == SkillActivation::Disabled {
                return Err(err(StatusCode::CONFLICT, "An admin disabled this skill."));
            }
            let s = current
                .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill in the library"))?;
            if local.is_some() && versions.local.is_none() {
                return Err(err(
                    StatusCode::CONFLICT,
                    "Review your local copy before replacing it.",
                ));
            }
            w.save_skill(&s, Sender::User)?;
        }
        "remove" => {
            w.delete_skill(&name)?;
        }
        "promote" | "evaluate-promote" => {
            let s = local
                .ok_or_else(|| err(StatusCode::NOT_FOUND, "no such skill in this workspace"))?;
            st.rt.check_library_skill(&s).await?;
            if action == "promote" {
                let _guard = st.rt.skill_guard.lock().await;
                st.rt.write_library_skill(&s, current.as_ref())?;
                return Ok(Json(json!({"ok":true})));
            }
            if st.rt.is_locked().await {
                return Err(err(StatusCode::CONFLICT, "KodoKuru is locked"));
            }
            let token = {
                let mut g = st.evals.lock().unwrap();
                if g.is_some() {
                    return Err(err(
                        StatusCode::CONFLICT,
                        "an eval run is already in progress",
                    ));
                }
                let t = tokio_util::sync::CancellationToken::new();
                *g = Some(t.clone());
                t
            };
            let rt = st.rt.clone();
            let slot = st.evals.clone();
            let w2 = w.clone();
            tokio::spawn(async move {
                let rt2 = rt.clone();
                let progress = move |rep: &kk_core::eval::EvalReport| {
                    rt2.publish(
                        None,
                        kk_agent::Live::Eval {
                            report: Box::new(rep.clone()),
                        },
                    )
                };
                let msg = match kk_agent::evals::compare_skill(
                    rt.clone(),
                    s.clone(),
                    0,
                    token,
                    progress,
                )
                .await
                {
                    Ok((base, cand)) => {
                        let (b, c) = (
                            kk_agent::evals::overall_pass_rate(&base),
                            kk_agent::evals::overall_pass_rate(&cand),
                        );
                        let pct = |x: Option<f32>| {
                            x.map(|v| format!("{:.0}%", v * 100.0))
                                .unwrap_or_else(|| "n/a".into())
                        };
                        match (b, c) {
                            (Some(b), Some(c)) if c >= b => match async {
                                rt.check_library_skill(&s).await?;
                                let _guard = rt.skill_guard.lock().await;
                                rt.write_library_skill(&s, current.as_ref())
                            }.await {
                                Ok(()) => (format!("Promoted skill `{}` to the library: candidate {} vs baseline {} on its evals (reports {} / {}).", s.name, pct(Some(c)), pct(Some(b)), cand.id, base.id), "info"),
                                Err(e) => (format!("Evaluation passed but promoting `{}` failed: {e:#}", s.name), "error"),
                            },
                            _ => (format!("Not promoted: skill `{}` scored {} against the library version's {} (reports {} / {}). Promote anyway from the skills panel if you're sure.", s.name, pct(c), pct(b), cand.id, base.id), "warn"),
                        }
                    }
                    Err(e) => (
                        format!("Could not evaluate skill `{}`: {e:#}", s.name),
                        "warn",
                    ),
                };
                if let Ok(main) = w2.main_agent() {
                    w2.notice(Some(&main.id), msg.1, msg.0);
                }
                *slot.lock().unwrap() = None;
            });
            return Ok(Json(json!({"ok": true, "started": true})));
        }
        _ => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "action must be add, remove, promote or evaluate-promote",
            ))
        }
    }
    Ok(Json(json!({"ok": true})))
}

// ----------------------------------------------------------------- evals

pub async fn list_evals(State(st): State<AppState>, _a: Admin) -> R {
    let templates = st.rt.home.templates()?;
    let config = st.rt.engines().await;
    let chat: Vec<_> = config
        .engines
        .iter()
        .filter(|e| e.kind == EngineKind::Chat)
        .collect();
    let engines: Vec<_> = chat
        .iter()
        .map(|e| json!({"id": e.id, "can_judge": !e.backend.is_agent_program()}))
        .collect();
    let mut cases = vec![];
    for (case, source) in st.rt.home.evals()? {
        let mut default_engine = None;
        let mut allowed = vec![];
        if let Some((t, _)) = templates.iter().find(|(t, _)| t.id == case.template) {
            default_engine = st
                .rt
                .chat_engine(&t.settings, None)
                .await
                .ok()
                .map(|e| e.id);
            allowed.extend(
                chat.iter()
                    .filter(|e| t.settings.engine_allowed(e))
                    .map(|e| &e.id),
            );
        }
        let skip_reason = kk_agent::evals::skip_reason(&st.rt, &case);
        cases.push(json!({"case": case, "source": source, "default_engine": default_engine, "allowed": allowed, "skip_reason":skip_reason}));
    }
    let reports = kk_agent::evals::list_reports(&st.rt)?;
    let running = st.evals.lock().unwrap().is_some();
    Ok(Json(
        json!({"cases": cases, "engines": engines, "reports": reports, "running": running}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteReports {
    ids: Vec<String>,
}

/// Only the reports in the confirmation are eligible. Do not rescan for
/// "all", or trust the workspace paths saved by another machine.
pub async fn delete_reports(
    State(st): State<AppState>,
    _a: Admin,
    Json(req): Json<DeleteReports>,
) -> R {
    let ids: std::collections::BTreeSet<_> = req.ids.into_iter().collect();
    if ids.is_empty() || ids.iter().any(|id| !valid_ident(id)) {
        return Err(err(StatusCode::BAD_REQUEST, "Select valid eval results."));
    }
    let deleted = tokio::task::spawn_blocking(move || -> Result<usize, ApiError> {
        let unsafe_path = || err(StatusCode::CONFLICT, "Check the eval folders. KodoKuru cannot delete a linked result.");
        let missing = || err(StatusCode::CONFLICT, "The results changed. Review the list and try again.");
        let runs = st.rt.home.evals_dir().join("runs");
        for folder in [st.rt.home.evals_dir(), st.rt.home.eval_results_dir(), runs.clone()] {
            match folder.symlink_metadata() {
                Ok(m) if m.is_dir() => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                _ => return Err(unsafe_path()),
            }
        }
        let mut targets = Vec::new();
        for id in ids {
            let path = kk_agent::evals::results_path(&st.rt, &id);
            if !path.symlink_metadata().map_err(|_| missing())?.is_file() {
                return Err(unsafe_path());
            }
            let report: eval::EvalReport = serde_json::from_slice(
                &std::fs::read(&path).map_err(|_| missing())?,
            ).map_err(|_| missing())?;
            if report.id != id {
                return Err(missing());
            }
            // An interrupted run can still say "running" after a restart.
            if report.status == "running" && st.evals.lock().unwrap().is_some() {
                return Err(err(StatusCode::CONFLICT, "This eval is still running."));
            }
            let dir = runs.join(&id);
            let workspace = match dir.symlink_metadata() {
                Ok(m) if m.is_dir() => Some(dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                _ => return Err(unsafe_path()),
            };
            targets.push((path, workspace));
        }
        // Keep the report if its temporary workspace could not be removed.
        let failed = |_| err(StatusCode::INTERNAL_SERVER_ERROR, "Could not delete all selected results. Check folder permissions and try again.");
        for (path, workspace) in &targets {
            if let Some(dir) = workspace {
                std::fs::remove_dir_all(dir).map_err(failed)?;
            }
            std::fs::remove_file(path).map_err(failed)?;
        }
        Ok(targets.len())
    }).await.map_err(anyhow::Error::from)??;
    Ok(Json(json!({"deleted": deleted})))
}

/// Resolve a run under the current home, even after a move. Never open the
/// absolute path from a report. A long case name can have a numbered suffix.
fn eval_db(
    root: &std::path::Path,
    case: &str,
    run: &eval::RunResult,
) -> anyhow::Result<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    let folder = std::path::Path::new(&run.workspace)
        .file_name()
        .and_then(|f| f.to_str())
        .ok_or_else(|| anyhow::anyhow!("Missing run folder."))?;
    let base = slugify(&format!("{case}-{}", run.run));
    anyhow::ensure!(
        valid_ident(case)
            && (folder == base
                || folder
                    .strip_prefix(&base)
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))),
        "Invalid run folder."
    );
    let path = root.join(case).join(folder).join("kodokuru.db");
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

/// Read only the selected main answer. Keep replies out of the report list,
/// progress broadcasts and logs. Older reports used the last eligible event.
pub async fn eval_reply(
    State(st): State<AppState>,
    _a: Admin,
    Path((id, case, number)): Path<(String, String, u32)>,
) -> R<Response> {
    use rusqlite::OptionalExtension;
    if !valid_ident(&id) || !valid_ident(&case) || number == 0 {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid eval run."));
    }
    let path = kk_agent::evals::results_path(&st.rt, &id);
    let root = st.rt.home.evals_dir().join("runs").join(&id);
    let unavailable = || {
        err(
            StatusCode::NOT_FOUND,
            "The saved reply is unavailable for this run.",
        )
    };
    let (reply, code_mode_blocked) = tokio::task::spawn_blocking(move || -> anyhow::Result<(Option<String>, bool)> {
        let report: eval::EvalReport = serde_json::from_slice(&std::fs::read(path)?)?;
        anyhow::ensure!(report.id == id, "Report ID mismatch.");
        let run = report.cases.iter().find(|c| c.id == case)
            .and_then(|c| c.runs.iter().find(|r| r.run == number && r.skipped.is_none()))
            .ok_or_else(|| anyhow::anyhow!("No such run."))?;
        let db = eval_db(&root, &case, run)?;
        // Return a specific signal for earlier runs, never raw notices,
        // install paths, reasoning, or tool output.
        let blocked = db.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM events e JOIN agents a ON e.agent_id = a.id
                WHERE e.type = 'notice' AND json_extract(a.data, '$.kind') = 'main'
                AND json_extract(e.data, '$.text') LIKE 'Codex: Code Mode is unavailable%fail closed%'
            )", [], |row| row.get::<_, bool>(0),
        )?;
        if run.reply_seq == Some(0) {
            return Ok((None, blocked));
        }
        let reply = db.query_row(
            "SELECT json_extract(e.data, '$.content')
             FROM events e JOIN agents a ON e.agent_id = a.id
             WHERE (?1 IS NULL OR e.seq = ?1) AND e.type = 'assistant'
               AND json_extract(a.data, '$.kind') = 'main'
               AND coalesce(json_array_length(e.data, '$.tool_calls'), 0) = 0
               AND json_extract(e.data, '$.cut_off') IS NULL
             ORDER BY e.seq DESC LIMIT 1",
            [run.reply_seq],
            |row| row.get::<_, String>(0),
        ).optional()?;
        anyhow::ensure!(reply.is_some() || run.reply_seq.is_none(), "Missing reply event.");
        Ok((reply, blocked))
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    if let Some(text) = &reply {
        if st.rt.contains_credential(text).await.unwrap_or(true) {
            return Err(err(
                StatusCode::FORBIDDEN,
                "Reply hidden. It may contain a password or key.",
            ));
        }
    }
    let mut body = json!({"reply": reply});
    if code_mode_blocked {
        body["code_mode_blocked"] = json!(true);
    }
    let mut response = Json(body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(response)
}

/// Older reports have only a tool-call total. Inspect their saved events
/// on demand, without opening a workspace or trusting an absolute path.
pub async fn eval_actions(State(st): State<AppState>, _a: Admin, Path(id): Path<String>) -> R {
    if !valid_ident(&id) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid report ID."));
    }
    let path = kk_agent::evals::results_path(&st.rt, &id);
    let root = st.rt.home.evals_dir().join("runs").join(&id);
    let actions = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let report: eval::EvalReport = serde_json::from_slice(&std::fs::read(path)?)?;
        anyhow::ensure!(report.id == id, "Report ID mismatch.");
        let mut results = vec![];
        for case in report.cases {
            if !valid_ident(&case.id) {
                continue;
            }
            for run in case.runs {
                if run.workspace.is_empty() || run.actions.is_some() {
                    continue;
                }
                if let Ok(actions) = eval_db(&root, &case.id, &run).and_then(saved_actions) {
                    results.push(json!({"id": case.id, "run": run.run, "actions": actions}));
                }
            }
        }
        Ok(results)
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(Json(json!(actions)))
}

fn saved_actions(db: rusqlite::Connection) -> anyhow::Result<eval::EvalActions> {
    let mut stmt = db.prepare(
        "SELECT json_extract(data, '$.name'), json_extract(data, '$.is_error'),
                substr(json_extract(data, '$.output'), 1, 256)
         FROM events WHERE type = 'tool_result'",
    )?;
    let mut rows = stmt.query([])?;
    let mut actions = eval::EvalActions::new();
    while let Some(row) = rows.next()? {
        eval::record_action(
            &mut actions,
            &row.get::<_, String>(0)?,
            row.get(1)?,
            &row.get::<_, String>(2)?,
        );
    }
    Ok(actions)
}

/// One eval case as TOML, for the editor.
pub async fn get_eval(State(st): State<AppState>, _a: Admin, Path(id): Path<String>) -> R {
    if let Some(p) = st.rt.home.eval_file(&id) {
        let toml = std::fs::read_to_string(&p).map_err(anyhow::Error::from)?;
        let builtin = kk_core::builtin::eval_text(&id).is_some();
        return Ok(Json(json!({
            "toml": toml,
            "source": if builtin { "override" } else { "library" },
            "path": p,
        })));
    }
    match kk_core::builtin::eval_text(&id) {
        Some(t) => Ok(Json(json!({"toml": t, "source": "builtin"}))),
        None => Err(err(StatusCode::NOT_FOUND, format!("no eval case {id}"))),
    }
}

#[derive(Deserialize)]
pub struct EvalPut {
    toml: String,
}

/// Save an eval case. The id comes from the text; it must match the path.
/// A built-in case gets a file in `evals/` that overrides it.
pub async fn put_eval(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
    Json(r): Json<EvalPut>,
) -> R {
    let case: kk_core::EvalCase = toml::from_str(&r.toml).map_err(|e| {
        err(
            StatusCode::BAD_REQUEST,
            format!("not valid TOML for an eval case: {e}"),
        )
    })?;
    if case.id != id {
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!(
                "the id in the text is {:?}, but this case is {id:?}",
                case.id
            ),
        ));
    }
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "the id can contain only letters, digits, - and _",
        ));
    }
    case.validate()
        .map_err(|e| err(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let path = st
        .rt
        .home
        .eval_file(&id)
        .unwrap_or_else(|| st.rt.home.evals_dir().join(format!("{id}.toml")));
    std::fs::create_dir_all(path.parent().unwrap()).map_err(anyhow::Error::from)?;
    kk_home::fsutil::write_atomic(&path, r.toml.as_bytes())?;
    Ok(Json(json!({"ok": true, "path": path})))
}

/// Delete a user eval case. For a built-in case, this removes the file
/// that overrides it, and the built-in case is used again.
pub async fn delete_eval(State(st): State<AppState>, _a: Admin, Path(id): Path<String>) -> R {
    match st.rt.home.eval_file(&id) {
        Some(p) => {
            std::fs::remove_file(&p).map_err(anyhow::Error::from)?;
            let builtin = kk_core::builtin::eval_text(&id).is_some();
            Ok(Json(json!({"ok": true, "reverted_to_builtin": builtin})))
        }
        None if kk_core::builtin::eval_text(&id).is_some() => Err(err(
            StatusCode::BAD_REQUEST,
            "a built-in case cannot be deleted; KodoKuru has it in the program",
        )),
        None => Err(err(StatusCode::NOT_FOUND, format!("no eval case {id}"))),
    }
}

pub async fn run_evals(
    State(st): State<AppState>,
    _a: Admin,
    Json(opts): Json<kk_core::eval::EvalOptions>,
) -> R {
    if st.rt.is_locked().await {
        return Err(err(StatusCode::CONFLICT, "KodoKuru is locked"));
    }
    let suite = kk_agent::evals::prepare_suite(&st.rt, opts)
        .await
        .map_err(|e| err(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let token = {
        let mut g = st.evals.lock().unwrap();
        if g.is_some() {
            return Err(err(
                StatusCode::CONFLICT,
                "an eval run is already in progress",
            ));
        }
        let t = tokio_util::sync::CancellationToken::new();
        *g = Some(t.clone());
        t
    };
    let rt = st.rt.clone();
    let slot = st.evals.clone();
    tokio::spawn(async move {
        let rt2 = rt.clone();
        let r = kk_agent::evals::run_prepared(rt.clone(), suite, token, move |rep| {
            rt2.publish(
                None,
                kk_agent::Live::Eval {
                    report: Box::new(rep.clone()),
                },
            );
        })
        .await;
        *slot.lock().unwrap() = None;
        if let Err(e) = r {
            tracing::warn!("eval run failed: {e:#}");
            rt.publish(None, kk_agent::Live::EvalFailed);
        }
    });
    Ok(Json(json!({"ok": true})))
}

pub async fn cancel_evals(State(st): State<AppState>, _a: Admin) -> R {
    if let Some(t) = st.evals.lock().unwrap().as_ref() {
        t.cancel();
    }
    Ok(Json(json!({"ok": true})))
}

pub async fn list_templates(State(st): State<AppState>, _a: Authed) -> R {
    let t: Vec<Value> = st
        .rt
        .home
        .templates()?
        .into_iter()
        .map(|(t, s)| json!({"template": t, "source": s}))
        .collect();
    Ok(Json(json!({"templates": t})))
}

pub async fn doctor(State(st): State<AppState>, _a: Authed) -> R {
    let report = kk_env::doctor::check(&st.rt.home.cache);
    Ok(Json(
        json!({"report": report, "vm_ready": report.vm_ready()}),
    ))
}

pub async fn get_vm_check(State(st): State<AppState>, _a: Authed) -> R {
    Ok(Json(json!({
        "running": st.rt.vm_check_running(),
        "result": st.rt.vm_check_result(),
        "log": st.rt.vm_check_log(),
        "steps": st.rt.vm_check_steps().1,
        "started": st.rt.vm_check_steps().0,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "memory_gib": kk_env::host_memory_gib(),
    })))
}

pub async fn start_vm_check(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.start_vm_check()?;
    Ok(Json(json!({"ok": true})))
}

pub async fn cancel_vm_check(State(st): State<AppState>, _a: Admin) -> R {
    st.rt.cancel_vm_check();
    Ok(Json(json!({"ok": true})))
}

// ----------------------------------------------------------- workspaces

async fn agent_views(w: &Workspace) -> anyhow::Result<Vec<Value>> {
    // Main agent first, then helpers newest first.
    let mut out = Vec::new();
    for a in w.agents()? {
        let st = w.store().run_state(&a.id)?.unwrap_or(RunState::Idle);
        out.push(json!({
            "agent": a,
            "run_state": st,
            "running": w.is_running(&a.id),
            "checklist": w.store().checklist(&a.id)?,
        }));
    }
    Ok(out)
}

/// What a workspace is doing, for the sidebar: `approval` (needs you),
/// `working` (an agent is being processed), `queued` (waiting for a free
/// engine slot), `waiting` (engine offline or at a usage limit), `paused`,
/// `error` or `idle`. A main agent that is only waiting for its helpers
/// takes their state.
fn workspace_status(w: &kk_agent::Workspace, agents: &[AgentInfo]) -> serde_json::Value {
    if !w.pending_approvals().is_empty() {
        return json!({"state": "approval"});
    }
    let state = |a: &AgentInfo| {
        w.store()
            .run_state(&a.id)
            .ok()
            .flatten()
            .unwrap_or(RunState::Idle)
    };
    let helpers_busy = agents.iter().any(|a| !a.is_main() && w.is_running(&a.id));
    let busy: Vec<(&AgentInfo, RunState)> = agents
        .iter()
        .filter(|a| w.is_running(&a.id) && !(a.is_main() && helpers_busy))
        .map(|a| (a, state(a)))
        .collect();
    let working = busy
        .iter()
        .filter(|(_, s)| matches!(s, RunState::Running))
        .count();
    if working > 0 {
        return json!({"state": "working", "agents": working});
    }
    if let Some((_, RunState::WaitingEngine { engine, reason, .. })) = busy
        .iter()
        .find(|(_, s)| matches!(s, RunState::WaitingEngine { queued: true, .. }))
    {
        return json!({"state": "queued", "engine": engine, "detail": reason});
    }
    if let Some((_, RunState::WaitingEngine { engine, reason, .. })) = busy
        .iter()
        .find(|(_, s)| matches!(s, RunState::WaitingEngine { .. }))
    {
        return json!({"state": "waiting", "engine": engine, "detail": reason});
    }
    if !busy.is_empty() || helpers_busy {
        return json!({"state": "working", "agents": busy.len().max(1)});
    }
    match agents.iter().find(|a| a.is_main()).map(state) {
        Some(RunState::Paused { reason }) => json!({"state": "paused", "detail": reason}),
        Some(RunState::Error { message }) => json!({"state": "error", "detail": message}),
        _ => json!({"state": "idle"}),
    }
}

pub async fn mark_reply_read(
    State(st): State<AppState>,
    a: Authed,
    Path((id, seq)): Path<(String, i64)>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let read = w.store().mark_reply_read(&a.user.id, seq)?;
    Ok(Json(json!({"read": read})))
}

pub async fn list_workspaces(State(st): State<AppState>, a: Authed) -> R {
    let mut out = Vec::new();
    let all = st.rt.workspaces().await;
    for w in &all {
        let owner = w.owner();
        if !a.can_access(&owner) {
            continue;
        }
        let agents = w.agents()?;
        let running = agents.iter().filter(|a| w.is_running(&a.id)).count();
        let status = workspace_status(&w, &agents);
        let mut references = Vec::new();
        let manifest = w.manifest();
        for r in w.effective_references(&all) {
            let other = st.rt.workspace(&r.workspace).await;
            let available = other.as_ref().is_some_and(|o| w.reads(o) && a.can_access(&o.owner()));
            if !available && !a.user.is_admin() {
                continue;
            }
            references.push(json!({
                "workspace": r.workspace,
                "name": r.name,
                "role": r.role,
                "title": other.map(|o| o.name()),
                "available": available,
            }));
        }
        let read_by: Vec<Value> = all.iter()
            .filter(|reader| a.can_access(&reader.owner()) && reader.reads(w))
            .map(|reader| json!({"id": reader.id(), "name": reader.name()}))
            .collect();
        out.push(json!({
            "references": references,
            "admin_owned": w.admin_owned(),
            "reference_scope": manifest.reference_scope,
            "reference_exclusions": manifest.reference_exclusions,
            "read_by": read_by,
            "unread_reply": w.store().unread_reply(&a.user.id)?,
            "status": status,
            "id": w.id(),
            "name": w.name(),
            "template": w.manifest().template,
            "standing": w.manifest().standing,
            "agent_engine": w.is_standing().then(|| w.settings().default_engine),
            "skill_publishing": w.skill_publishing(),
            "skill_policy": w.settings().skill_policy,
            "created_at": w.created_at(),
            "agents": agents.len(),
            "running": running,
            "approvals": w.pending_approvals().len(),
            "owner": owner,
            "owner_name": st.rt.user(&owner).map(|u| u.name),
        }));
    }
    Ok(Json(json!({"workspaces": out})))
}

#[derive(Deserialize)]
pub struct CreateWs {
    name: String,
    template: String,
    /// Leave this out to choose a unique folder from the display name.
    folder: Option<String>,
    /// The agent's engine (empty = the global default).
    #[serde(default)]
    engine: Option<String>,
    #[serde(flatten)]
    access: RefsReq,
}

#[derive(Deserialize)]
pub struct RefReq {
    workspace: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
}

#[derive(Deserialize)]
pub struct RefsReq {
    #[serde(default)]
    references: Vec<RefReq>,
    #[serde(default)]
    reference_scope: ReferenceScope,
    #[serde(default)]
    reference_exclusions: Vec<String>,
}

/// Check and build a reference list for `w`: each workspace exists, the
/// user can open it, and `w` may read it; names are valid and unique.
async fn build_refs(
    st: &AppState,
    a: &Authed,
    w: &Workspace,
    req: Vec<RefReq>,
) -> Result<Vec<WorkspaceRef>, ApiError> {
    let old = w.manifest().references;
    let mut out: Vec<WorkspaceRef> = Vec::new();
    for r in req {
        let other = st
            .rt
            .workspace(&r.workspace)
            .await
            .filter(|o| a.can_access(&o.owner()))
            .ok_or_else(|| {
                err(
                    StatusCode::NOT_FOUND,
                    format!("no workspace {}", r.workspace),
                )
            })?;
        if other.id() == w.id() {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "a workspace cannot read itself",
            ));
        }
        if !w.may_read(&other) {
            return Err(err(
                StatusCode::FORBIDDEN,
                format!("this workspace may not read \"{}\"", other.name()),
            ));
        }
        let name = if r.name.trim().is_empty() {
            WorkspaceRef::name_from(&other.name())
        } else {
            r.name.trim().to_string()
        };
        if !WorkspaceRef::valid_name(&name) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!("the name {name:?} is not valid: use lowercase letters, digits and -"),
            ));
        }
        if out
            .iter()
            .any(|x| x.name == name || x.workspace == r.workspace)
        {
            return Err(err(
                StatusCode::BAD_REQUEST,
                format!("the name {name:?} or the workspace is in the list two times"),
            ));
        }
        let seen = old
            .iter()
            .find(|o| o.workspace == r.workspace)
            .map(|o| o.seen)
            .unwrap_or(0);
        out.push(WorkspaceRef {
            workspace: r.workspace,
            name,
            role: r.role.trim().to_string(),
            seen,
        });
    }
    Ok(out)
}

/// Save a group as a rule. Its resolved list is only a cache for paths and roles.
async fn set_references(st: &AppState, a: &Authed, w: &Workspace, req: RefsReq) -> R {
    let _guard = st.rt.reference_guard.lock().await;
    let scope = req.reference_scope;
    if !a.can_access(&w.owner()) || w.is_standing()
        || (scope != ReferenceScope::Selected && (!a.user.is_admin() || !w.admin_owned()))
    {
        return Err(err(StatusCode::FORBIDDEN, "Only an admin-owned workspace can follow a group."));
    }
    let mut excluded = req.reference_exclusions;
    excluded.sort();
    excluded.dedup();
    if scope == ReferenceScope::Selected && !excluded.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Select a group before excluding workspaces."));
    }
    let all = st.rt.workspaces().await;
    for id in &excluded {
        if !all.iter().any(|o| o.id() == id && w.may_read(o) && a.can_access(&o.owner())) {
            return Err(err(StatusCode::BAD_REQUEST, "Review the excluded workspaces."));
        }
    }
    let refs = build_refs(st, a, w, req.references).await?;
    if refs.iter().any(|r| excluded.contains(&r.workspace) ||
        !all.iter().any(|o| o.id() == r.workspace && w.matches_scope(scope, o)))
    {
        return Err(err(StatusCode::CONFLICT, "The workspace list changed. Review the selection."));
    }
    if all.iter().any(|o| w.reads(o) && match scope {
        ReferenceScope::Selected => !refs.iter().any(|r| r.workspace == o.id()),
        _ => !w.matches_scope(scope, o) || excluded.iter().any(|id| id == o.id()),
    }) {
        w.check_reference_removal().await.map_err(|e| err(StatusCode::CONFLICT, e.to_string()))?;
    }
    w.update_manifest(|m| {
        m.references = refs;
        m.reference_scope = scope;
        m.reference_exclusions = excluded;
    })?;
    w.refresh_refs_held().await;
    st.rt.publish(None, kk_agent::Live::WorkspacesChanged);
    Ok(Json(json!({"ok": true})))
}

/// Replace the workspaces that this workspace reads.
pub async fn put_references(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(r): Json<RefsReq>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    set_references(&st, &a, &w, r).await
}

pub async fn create_workspace(State(st): State<AppState>, a: Authed, Json(r): Json<CreateWs>) -> R {
    if r.access.reference_scope != ReferenceScope::Selected && !a.user.is_admin() {
        return Err(err(StatusCode::FORBIDDEN, "Only admins can use workspace groups."));
    }
    if let Some(e) = r.engine.as_deref().filter(|e| !e.is_empty()) {
        let (template, _) = st
            .rt
            .home
            .templates()?
            .into_iter()
            .find(|(t, _)| t.id == r.template)
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Unknown template."))?;
        check_chat_choice(&a, &template.settings, &st.rt.engines().await, e)?;
    }
    let w = st
        .rt
        .create_workspace_with_folder(&r.name, &r.template, &a.user.id, r.folder.as_deref())
        .await?;
    if let Some(e) = r.engine.filter(|e| !e.is_empty()) {
        w.update_manifest(|m| m.settings.default_engine = e)?;
    }
    if !r.access.references.is_empty() || r.access.reference_scope != ReferenceScope::Selected {
        let _ = set_references(&st, &a, &w, r.access).await?;
    }
    Ok(Json(json!({"id": w.id()})))
}

/// Check the caller and the workspace owner, including an admin editing
/// a member's workspace. A tool engine is never a valid chat selection.
fn check_chat_choice(
    a: &Authed,
    s: &WorkspaceSettings,
    engines: &EnginesFile,
    id: &str,
) -> R<()> {
    let e = engines
        .get(id)
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Choose a configured chat engine."))?;
    if (!a.user.is_admin() && !e.shared) || !s.engine_allowed(e) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Choose an allowed engine in Workspace settings → Engines.",
        ));
    }
    if e.kind != EngineKind::Chat {
        return Err(err(StatusCode::BAD_REQUEST, "Choose a chat engine."));
    }
    Ok(())
}

pub async fn get_workspace(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let envs: Vec<Value> = w
        .env_views()
        .await
        .into_iter()
        .map(|(r, s, revision)| json!({"recipe": r, "status": s, "revision": revision}))
        .collect();
    let mut manifest = w.manifest();
    manifest.settings.skill_publishing = w.skill_publishing();
    manifest.skill_publishing_on.clear();
    if !a.user.is_admin() {
        let all = st.rt.workspaces().await;
        manifest.references.retain(|r| all.iter().any(|o| o.id() == r.workspace && w.reads(o)));
        manifest.reference_exclusions.clear();
    }
    Ok(Json(json!({
        "manifest": manifest,
        // A member's workspace: only shared engines, commands only in VMs.
        "confined": w.owned_by_member(),
        "root": w.root(),
        "agents": agent_views(&w).await?,
        "tasks": w.store().tasks()?,
        "skills": w.skills()?.into_iter().map(|s| json!({"name": s.name, "description": s.description})).collect::<Vec<_>>(),
        "envs": envs,
        "approvals": w.pending_approvals(),
        "last_seq": w.store().last_seq()?,
    })))
}

async fn check_thinking(st: &AppState, w: &Workspace, s: &WorkspaceSettings) -> R<()> {
    if let Some(t) = s.thinking.as_deref().filter(|t| !t.is_empty()) {
        if !kk_core::THINKING_LEVELS.contains(&t) && s.thinking != w.settings().thinking {
            let engine = st.rt.chat_engine(s, None).await?;
            if !engine
                .supported_efforts
                .as_ref()
                .is_some_and(|list| list.iter().any(|v| v == t))
            {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "Choose a thinking level for this model.",
                ));
            }
        }
    }
    Ok(())
}

/// A quick change in chat can only touch the three composer controls.
/// Read the latest permissions under the same lock as the full editor.
pub async fn patch_settings(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(fields): Json<serde_json::Map<String, Value>>,
) -> R {
    let _guard = st.rt.skill_guard.lock().await;
    let w = ws(&st, &a, &id).await?;
    let mut s = w.settings();
    let invalid = || err(StatusCode::BAD_REQUEST, "Invalid chat setting.");
    if fields.is_empty() {
        return Err(invalid());
    }
    for (key, value) in fields {
        match key.as_str() {
            "default_engine" if !w.is_standing() => {
                let id = value.as_str().ok_or_else(invalid)?;
                check_chat_choice(&a, &s, &st.rt.engines().await, id)?;
                s.default_engine = id.to_owned();
            }
            "thinking" => s.thinking = serde_json::from_value(value).map_err(|_| invalid())?,
            "approval_mode" => {
                s.approval_mode = serde_json::from_value(value).map_err(|_| invalid())?;
            }
            _ => return Err(invalid()),
        }
    }
    check_thinking(&st, &w, &s).await?;
    w.update_manifest(|m| {
        m.settings.default_engine = s.default_engine;
        m.settings.thinking = s.thinking;
        m.settings.approval_mode = s.approval_mode;
    })?;
    st.rt.publish(Some(w.id()), kk_agent::Live::SettingsChanged);
    Ok(Json(json!({"settings": w.settings()})))
}

pub async fn put_settings(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(mut s): Json<WorkspaceSettings>,
) -> R {
    let _guard = st.rt.skill_guard.lock().await;
    let w = ws(&st, &a, &id).await?;
    s.confined = w.owned_by_member();
    if w.is_standing() && (!s.vm_only || s.default_engine != w.settings().default_engine) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "Change the model in Agent settings. Agents run commands only in VMs.",
        ));
    }
    if w.is_standing() {
        s.allowed_engines = vec![s.default_engine.clone()];
    }
    let engines = st.rt.engines().await;
    for e in [
        Some(&s.default_engine),
        s.helper_engine.as_ref(),
        s.reviewer_engine.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if e.is_empty() {
            continue;
        }
        check_chat_choice(&a, &s, &engines, e)?;
    }
    check_thinking(&st, &w, &s).await?;
    if !a.user.is_admin() || w.owned_by_member() || w.monitors() {
        if s.skill_publishing == SkillPublishing::Auto {
            return Err(err(
                StatusCode::FORBIDDEN,
                "This workspace cannot publish skills automatically.",
            ));
        }
        s.skill_publishing = SkillPublishing::Disabled;
    }
    w.update_manifest(|m| {
        m.set_skill_publishing(s.skill_publishing, &st.rt.home.machine.machine_id);
        m.settings = s;
    })?;
    st.rt.publish(Some(w.id()), kk_agent::Live::SettingsChanged);
    Ok(Json(json!({"settings": w.settings()})))
}

#[derive(Deserialize)]
pub struct EventsQ {
    #[serde(default)]
    latest: bool,
    #[serde(default)]
    chat: bool,
    before: Option<i64>,
    #[serde(default)]
    after: i64,
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    agent: Option<String>,
}

pub async fn get_events(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Query(q): Query<EventsQ>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    if q.latest || q.before.is_some() {
        if q.agent.is_some() || q.after != 0 || (q.latest && q.before.is_some()) {
            return Err(err(StatusCode::BAD_REQUEST, "Select one history range."));
        }
        let chat_agent = q.chat.then(|| w.main_agent()).transpose()?;
        let limit = if q.chat {
            q.limit.unwrap_or(2048).clamp(1, 2048)
        } else {
            q.limit.unwrap_or(80).clamp(1, 200)
        };
        let (events, next, requests) = w.store().history_before(
            q.before,
            limit as usize,
            chat_agent.as_ref().map(|a| a.id.as_str()),
        )?;
        let mut pending = Vec::new();
        if let (true, Some(boundary)) = (q.latest, next) {
            for item in w.pending_approvals() {
                let (Some(agent), Some(id)) =
                    (item["agent_id"].as_str(), item["approval_id"].as_str())
                else {
                    continue;
                };
                if let Some(event) = w.store().approval_request(agent, id)? {
                    if event.seq < boundary {
                        pending.push(event);
                    }
                }
            }
        }
        pending.sort_by_key(|e| e.seq);
        let attachments = match next {
            Some(boundary) => w
                .store()
                .attachments_before(&w.main_agent()?.id, boundary)?,
            None => Vec::new(),
        };
        return Ok(Json(json!({
            "events": events, "before": next, "pending": pending, "attachments": attachments,
            "requests": requests
        })));
    }
    let events = match q.agent {
        Some(a) => w.store().agent_events(&a, q.after)?,
        None => w
            .store()
            .events_after(q.after, q.limit.unwrap_or(5000).min(20000))?,
    };
    Ok(Json(json!({"events": events})))
}

#[derive(Deserialize)]
pub struct MessageReq {
    text: String,
    #[serde(default)]
    attachments: Vec<crate::files::DraftAttachment>,
}

pub async fn post_message(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(r): Json<MessageReq>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    if r.text.trim().is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "empty message"));
    }
    for attachment in &r.attachments {
        attachment.check(&w)?;
    }
    let ev = w.send_user_message(&r.text)?;
    let locked = st.rt.is_locked().await;
    Ok(Json(json!({"event": ev, "locked": locked})))
}

pub async fn stop_agent(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    w.stop(&w.main_agent()?.id);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct ApprovalReq {
    approved: bool,
    #[serde(default)]
    note: String,
    /// Edited arguments (for tools whose cards are editable).
    #[serde(default)]
    arguments: Option<Value>,
}

pub async fn resolve_approval(
    State(st): State<AppState>,
    a: Authed,
    Path((id, apid)): Path<(String, String)>,
    Json(r): Json<ApprovalReq>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    if !a.user.is_admin()
        && w.pending_approvals()
            .iter()
            .any(|p| p["approval_id"] == apid && matches!(p["tool"].as_str(),
                Some("publish_skill" | "rename_shared_skill" | "delete_shared_skill" | "github_write" | "github_import" | "ssh_exec")))
    {
        return Err(err(
            StatusCode::FORBIDDEN,
            "Only an admin can review this request.",
        ));
    }
    w.resolve_approval(&apid, r.approved, &r.note, r.arguments)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn get_world_state(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let entries: serde_json::Map<String, Value> = w.store().state("")?.into_iter().collect();
    Ok(Json(json!({"state": entries})))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VmConfirmation {
    confirm: String,
    revision: String,
}

pub async fn env_action(
    State(st): State<AppState>,
    a: Authed,
    Path((id, name, action)): Path<(String, String, String)>,
    body: Option<Json<VmConfirmation>>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    match action.as_str() {
        "start" => {
            let w2 = w.clone();
            // VM creation can take many minutes: run in the background; progress streams over the WebSocket.
            tokio::spawn(async move {
                if let Err(e) = w2.start_env(&name).await {
                    tracing::warn!("env start failed: {e:#}");
                }
            });
        }
        "stop" => w.stop_env(&name).await?,
        "screen-setup" => {
            if !a.user.is_admin() || !crate::terminals_enabled(&st) || st.rt.is_locked().await {
                return Err(err(StatusCode::FORBIDDEN, "Display setup needs admin access over HTTPS."));
            }
            let review = body.map(|Json(v)| v).unwrap_or_default();
            if review.confirm != name || review.revision.is_empty() {
                return Err(err(StatusCode::BAD_REQUEST, "Confirm the selected VM before setup."));
            }
            w.install_screen_tools(&name, &review.revision).await?;
        }
        "rebuild" | "remove" => {
            let review = body.map(|Json(v)| v).unwrap_or_default();
            if review.confirm != name || review.revision.is_empty() {
                return Err(err(StatusCode::BAD_REQUEST, "Review the VM and confirm its name."));
            }
            let change = if action == "rebuild" {
                kk_agent::VmAction::Rebuild
            } else {
                kk_agent::VmAction::Remove
            };
            let job = w.begin_vm_change(&name, change, &review.revision).await
                .map_err(|e| err(StatusCode::CONFLICT, e.to_string()))?;
            // A rebuild can take several minutes. Stream progress and the
            // final result to the VMs tab, even if the browser disconnects.
            tokio::spawn(async move {
                if let Err(e) = job.await {
                    tracing::error!("VM operation interrupted: {e}");
                }
            });
            return Ok(Json(json!({"accepted": true})));
        }
        _ => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "action must be start, stop, rebuild, remove or screen-setup",
            ))
        }
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct DeleteWsQ {
    /// The workspace name, as typed by the user (a guard against mistakes).
    #[serde(default)]
    confirm: String,
}

/// Delete a workspace for good (its owner or an admin).
pub async fn delete_workspace(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Query(q): Query<DeleteWsQ>,
) -> R {
    let _g = st.rt.agent_guard.lock().await;
    let w = ws(&st, &a, &id).await?;
    if q.confirm.trim() != w.name().trim() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "type the name of the workspace to confirm the delete",
        ));
    }
    drop(w);
    st.rt.delete_workspace(&id).await?;
    Ok(Json(json!({"ok": true})))
}

// ------------------------------------------------------ prompts & inspector

pub async fn list_prompts(State(st): State<AppState>, _a: Authed) -> R {
    Ok(Json(json!({"profiles": st.rt.prompt_profiles()})))
}

#[derive(Deserialize)]
pub struct PromptBody {
    text: String,
}

pub async fn save_prompt(
    State(st): State<AppState>,
    _a: Admin,
    Path(name): Path<String>,
    Json(b): Json<PromptBody>,
) -> R {
    st.rt.save_prompt_profile(&name, &b.text)?;
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_prompt(State(st): State<AppState>, _a: Admin, Path(name): Path<String>) -> R {
    st.rt.delete_prompt_profile(&name)?;
    Ok(Json(json!({"ok": true})))
}

/// What the agent's next request looks like, plus recent model calls.
pub async fn inspector(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let mut v = kk_agent::agent::inspect(&w).await?;
    v["calls"] = json!(llm_calls(&w, 200)?);
    Ok(Json(v))
}

pub(crate) fn llm_calls(w: &kk_agent::Workspace, limit: usize) -> anyhow::Result<Vec<Value>> {
    let agents = w.agents()?;
    let mut calls: Vec<Value> = Vec::new();
    for a in &agents {
        for e in w.store().agent_events(&a.id, 0)? {
            if let EventKind::LlmCall { usage_scope, messages, context_window, .. } = &e.kind {
                let mut v = serde_json::to_value(&e.kind)?;
                // Old external runs have no reliable first-output time. Legacy
                // Codex reports can also include the whole thread.
                if usage_scope.is_none() && *context_window == 0 {
                    v["first_token_ms"] = Value::Null;
                    if *messages == 0 {
                        v["prompt_tokens"] = Value::Null;
                        v["completion_tokens"] = Value::Null;
                    }
                }
                v["seq"] = json!(e.seq);
                v["ts"] = json!(e.ts);
                v["agent"] = json!(a.name);
                calls.push(v);
            }
        }
    }
    calls.sort_by_key(|c| std::cmp::Reverse(c["seq"].as_i64().unwrap_or(0)));
    calls.truncate(limit);
    Ok(calls)
}

/// The inspector can display raw errors locally. A shared report gets
/// only known measurement fields. Server errors can quote the full prompt.
pub(crate) fn diagnostic_calls(w: &Workspace, limit: usize) -> anyhow::Result<Vec<Value>> {
    let mut calls = llm_calls(w, limit)?;
    for call in &mut calls {
        if let Some(fields) = call.as_object_mut() {
            fields.retain(|name, _| {
                matches!(
                    name.as_str(),
                    "type" | "seq" | "ts" | "purpose" | "engine" | "model" | "max_tokens"
                        | "temperature" | "messages" | "tools" | "prompt_chars" | "est_prompt_tokens"
                        | "context_window" | "prompt_tokens" | "completion_tokens" | "outcome"
                        | "first_token_ms" | "elapsed_ms" | "usage_scope" | "cached_input_tokens"
                )
            });
        }
    }
    Ok(calls)
}

pub(crate) async fn diagnostic_health(st: &AppState) -> Vec<Value> {
    st.rt
        .health()
        .await
        .into_iter()
        .map(|h| {
            json!({
                "id": h.id, "kind": h.kind, "status": h.status, "checked_at": h.checked_at,
                "transport": h.transport, "limits": h.limits, "busy": h.busy,
                "capacity": h.capacity, "backend_context": h.backend_context
            })
        })
        .collect()
}

pub(crate) fn diagnostic_settings(w: &Workspace) -> Value {
    let s = w.settings();
    json!({
        "default_engine": s.default_engine, "verification": s.verification,
        "approval_mode": s.approval_mode, "command_policy": s.command_policy,
        "vm_only": s.vm_only, "max_steps_per_run": s.max_steps_per_run,
        "max_parallel_helpers": s.max_parallel_helpers, "max_continuations": s.max_continuations,
        "max_self_checks": s.max_self_checks, "max_reviews": s.max_reviews,
        "require_checklist": s.require_checklist, "control_max_tokens": s.control_max_tokens,
        "engine_wait_minutes": s.engine_wait_minutes, "tool_output_limit": s.tool_output_limit,
        "compaction": s.compaction, "auto_checkpoints": s.auto_checkpoints,
        "keep_checkpoints": s.keep_checkpoints, "capture_requests": s.capture_requests
    })
}

/// Use the same limited fields as the diagnostics ZIP.
pub async fn diagnostics(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let calls = diagnostic_calls(&w, 1000)?;
    let engines = engines_info(&st).await;
    Ok(Json(json!({
        "kodokuru": env!("CARGO_PKG_VERSION"),
        "exported_at": kk_core::now(),
        "note": "No prompts, file contents, conversation text or secrets are included.",
        "engines": engines,
        "health": diagnostic_health(&st).await,
        "workspace_settings": diagnostic_settings(&w),
        "llm_calls": calls,
    })))
}

/// Engine settings without keys (whether one is configured, not its value).
pub(crate) async fn engines_info(st: &AppState) -> Vec<Value> {
    st
        .rt
        .engines()
        .await
        .engines
        .iter()
        .map(|e| {
            json!({"id": e.id, "kind": e.kind, "model": e.model, "limits": e.limits(None),
                   "api_key": if e.api_key.is_empty() { "none" } else { "configured" },
                   "temperature": e.temperature, "reasoning_effort": e.reasoning_effort, "extra_fields": e.extra.keys().collect::<Vec<_>>(),
                   "timeouts": {"connect": e.connect_timeout_secs, "first_token": e.first_token_timeout_secs, "idle": e.idle_timeout_secs},
                   "reasoning_history": e.reasoning_history, "tool_call_mode": e.tool_call_mode})
        })
        .collect()
}

// ------------------------------------------------- ledger, checkpoints, history

pub async fn get_ledger(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    Ok(Json(json!({"entries": w.store().ledger()?})))
}

#[derive(Deserialize)]
pub struct LedgerBody {
    #[serde(default)]
    id: String,
    kind: String,
    title: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    expect: Option<String>,
}

/// The user adds or edits a ledger entry.
pub async fn put_ledger(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(b): Json<LedgerBody>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let e = LedgerItem {
        id: b.id,
        kind: kk_agent::tools_ledger_kind(&b.kind)?,
        title: b.title,
        detail: b.detail,
        status: b.status.unwrap_or_else(|| "active".into()),
        supersedes: None,
        command: b.command.filter(|c| !c.trim().is_empty()),
        expect: b.expect.filter(|c| !c.trim().is_empty()),
        refs: vec![],
        by: Sender::User,
        updated: kk_core::now(),
    };
    let e = kk_agent::ledger_upsert(&w, e)?;
    Ok(Json(json!({"entry": e})))
}

pub async fn list_checkpoints(State(st): State<AppState>, a: Authed, Path(id): Path<String>) -> R {
    let w = ws(&st, &a, &id).await?;
    let list: Vec<Value> = w
        .checkpoints()
        .list()?
        .into_iter()
        .rev()
        .map(|c| {
            json!({"id": c.id, "label": c.label, "created": c.created, "seq": c.seq, "auto": c.auto,
                        "files": c.files.len(), "bytes": c.total_bytes(), "skipped": c.skipped})
        })
        .collect();
    Ok(Json(json!({"checkpoints": list})))
}

#[derive(Deserialize)]
pub struct CheckpointBody {
    #[serde(default)]
    label: String,
}

pub async fn create_checkpoint(
    State(st): State<AppState>,
    a: Authed,
    Path(id): Path<String>,
    Json(b): Json<CheckpointBody>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let label = if b.label.trim().is_empty() {
        "Manual checkpoint".to_string()
    } else {
        b.label
    };
    let c = w.create_checkpoint(&label, false).await?;
    Ok(Json(json!({"id": c.id})))
}

#[derive(Deserialize)]
pub struct RewindBody {
    #[serde(default)]
    conversation: bool,
}

pub async fn rewind(
    State(st): State<AppState>,
    a: Authed,
    Path((id, cp)): Path<(String, String)>,
    Json(b): Json<RewindBody>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    let undo = w.rewind(&cp, b.conversation).await?;
    Ok(Json(json!({"ok": true, "undo": undo})))
}

#[derive(Deserialize)]
pub struct MessageRewind {
    /// `remove`, or `edit` with the new `text`.
    action: String,
    #[serde(default)]
    text: String,
}

/// Edit or remove one of your messages: rewinds the conversation and files
/// to just before it (no undo), then sends the edited text.
pub async fn rewind_message(
    State(st): State<AppState>,
    a: Authed,
    Path((id, seq)): Path<(String, i64)>,
    Json(b): Json<MessageRewind>,
) -> R {
    let w = ws(&st, &a, &id).await?;
    if b.action == "edit" && b.text.trim().is_empty() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "the edited message is empty; remove it instead",
        ));
    }
    if !matches!(b.action.as_str(), "edit" | "remove") {
        return Err(err(StatusCode::BAD_REQUEST, "action is edit or remove"));
    }
    let restored = w.rewind_to_message(seq).await?;
    if b.action == "edit" {
        w.send_user_message(&b.text)?;
    }
    Ok(Json(json!({"ok": true, "files_restored": restored})))
}

pub async fn skill_history(State(st): State<AppState>, _a: Admin, Path(name): Path<String>) -> R {
    if !valid_ident(&name) || name.contains('.') {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid skill name."));
    }
    let h = kk_home::skill_history(&st.rt.home.skills_dir(), &name);
    Ok(Json(
        json!({"versions": h.into_iter().map(|(v, t)| json!({"version": v, "text": t, "skill": Skill::parse(&t).ok()})).collect::<Vec<_>>()}),
    ))
}

// ------------------------------------------------------------ UI prefs

#[derive(Deserialize)]
pub struct UiPrefsQ {
    user_id: String,
}

fn ui_prefs_path(st: &AppState, a: &Authed, q: UiPrefsQ) -> R<std::path::PathBuf> {
    // A second tab can change the session while this page still has a save in its queue.
    if q.user_id != a.user.id {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "The signed-in account changed.",
        ));
    }
    let safe: String = a
        .user
        .id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    Ok(st.rt.home.root.join("ui").join(format!("{safe}.json")))
}

/// The user's layout and appearance. Only the web UI reads this JSON.
pub async fn get_ui_prefs(State(st): State<AppState>, a: Authed, Query(q): Query<UiPrefsQ>) -> R {
    let p = ui_prefs_path(&st, &a, q)?;
    let v: Value = std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    Ok(Json(v))
}

pub async fn put_ui_prefs(
    State(st): State<AppState>,
    a: Authed,
    Query(q): Query<UiPrefsQ>,
    Json(v): Json<Value>,
) -> R {
    let p = ui_prefs_path(&st, &a, q)?;
    if !v.is_object() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "the layout must be a JSON object",
        ));
    }
    let text = serde_json::to_string_pretty(&v).map_err(anyhow::Error::from)?;
    if text.len() > 256 * 1024 {
        return Err(err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the layout is too large",
        ));
    }
    std::fs::create_dir_all(p.parent().unwrap()).map_err(anyhow::Error::from)?;
    kk_home::fsutil::write_atomic(&p, text.as_bytes())?;
    Ok(Json(json!({"ok": true})))
}
