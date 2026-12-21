//! Monitoring is opt-in per installation. All agents read the same samples,
//! but each agent can see only its assigned machines.
use crate::{
    services::{self, Inventory, Service},
    telemetry::Reading,
};
use anyhow::{bail, ensure, Context, Result};
use kk_agent::{Runtime, Workspace};
use kk_core::AgentPlan;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub fn local(mid: &str) -> String {
    format!("host-{mid}")
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Switches {
    pub host: bool,
    pub remote: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub enabled: bool,
}
#[derive(Debug, Serialize)]
pub struct Status {
    pub machine: Machine,
    pub last: Option<i64>,
    pub reading: Option<Reading>,
    pub services: Vec<Service>,
    pub discovery: &'static str,
    pub warnings: Vec<String>,
    pub alert_since: i64,
    pub state: &'static str,
    pub pending: bool,
    pub baseline: Option<i64>,
    pub history: Vec<Value>,
}
pub struct Db {
    pub conn: Connection,
    mid: String,
}

impl Db {
    pub fn open(home: &Path, mid: &str, create: bool) -> Result<Option<Self>> {
        let path = home.join("machines/monitoring.sqlite3");
        if !path.try_exists()? {
            if !create {
                return Ok(None);
            }
            use std::os::unix::fs::OpenOptionsExt;
            let f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path);
            if let Err(e) = f {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e.into());
                }
            }
            tracing::info!("create monitoring database {}", path.display());
        }
        let mut c = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        c.busy_timeout(Duration::from_secs(3))?;
        if create {
            c.execute_batch("BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS switches(mid TEXT PRIMARY KEY, host INTEGER NOT NULL, remote INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS machines(
              id TEXT PRIMARY KEY, name TEXT NOT NULL, local INTEGER NOT NULL,
              enrolled INTEGER NOT NULL, approved INTEGER NOT NULL DEFAULT 1,
              baseline TEXT, baseline_at INTEGER, requested INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS samples(
              id TEXT NOT NULL, ts INTEGER NOT NULL, reading TEXT NOT NULL,
              warnings TEXT NOT NULL, since INTEGER NOT NULL, PRIMARY KEY(id,ts));
            CREATE TABLE IF NOT EXISTS actions(id TEXT NOT NULL, ts INTEGER NOT NULL, what TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS by_machine ON actions(id,ts);
            COMMIT;")?;
        }
        // Upgrade the existing database in place. Only a service actually
        // reported by the old sampler can count as previously installed.
        let initialized: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='service_watch')",
            [], |r| r.get(0),
        )?;
        if !initialized {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS service_watch(
                 id TEXT NOT NULL, unit TEXT NOT NULL, enabled INTEGER NOT NULL,
                 expected INTEGER NOT NULL, PRIMARY KEY(id, unit))",
            )?;
            let ids = tx
                .prepare("SELECT id FROM machines")?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for id in ids {
                if let Some((_, last)) = Self::latest(&tx, &id)? {
                    services::observe(&tx, &id, &last.discovered())?;
                }
            }
            tx.commit()?;
        }
        Ok(Some(Self {
            conn: c,
            mid: mid.into(),
        }))
    }
    pub fn switches(&self) -> Result<Switches> {
        Ok(self
            .conn
            .query_row(
                "SELECT host,remote FROM switches WHERE mid=?1",
                [&self.mid],
                |r| {
                    Ok(Switches {
                        host: r.get(0)?,
                        remote: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }
    pub fn configure(&mut self, s: Switches, name: &str) -> Result<()> {
        let id = local(&self.mid);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO switches VALUES(?1,?2,?3)",
            params![self.mid, s.host, s.remote],
        )?;
        if s.host {
            tx.execute("INSERT INTO machines(id,name,local,enrolled) VALUES(?1,?2,1,?3) ON CONFLICT(id) DO UPDATE SET name=excluded.name",params![id,name,now()])?;
        }
        tx.execute(
            "UPDATE machines SET requested=0 WHERE (local=1 AND ?1=0) OR (local=0 AND ?2=0)",
            params![s.host, s.remote],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn enroll(&self, id: &str, name: &str, approved: bool) -> Result<()> {
        ensure!(self.switches()?.remote, "Enable remote monitoring first");
        ensure!(
            id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
            "Enter the SHA-256 fingerprint of the client certificate"
        );
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || " -_.".contains(c)),
            "Enter a short machine name"
        );
        self.conn.execute("INSERT INTO machines(id,name,local,enrolled,approved) VALUES(?1,?2,0,?3,?4) ON CONFLICT(id) DO UPDATE SET name=excluded.name,approved=excluded.approved,requested=0",params![id,name,now(),approved])?;
        Ok(())
    }
    pub fn machines(&self) -> Result<Vec<Machine>> {
        let s = self.switches()?;
        let mut st = self
            .conn
            .prepare("SELECT id,name,local,approved FROM machines ORDER BY local DESC,name")?;
        let list = st
            .query_map([], |r| {
                let id: String = r.get(0)?;
                let is_host: bool = r.get(2)?;
                let enabled = if is_host {
                    s.host && id == local(&self.mid)
                } else {
                    s.remote && r.get::<_, bool>(3)?
                };
                Ok(Machine {
                    id,
                    name: r.get(1)?,
                    local: is_host,
                    enabled,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(list)
    }
    pub fn active(&self, id: &str) -> Result<Machine> {
        self.machines()?
            .into_iter()
            .find(|m| m.enabled && m.id == id)
            .context("Monitoring is disabled or the machine is unknown")
    }
    fn baseline(&self, id: &str) -> Result<Option<(Reading, i64)>> {
        let row = self
            .conn
            .query_row(
                "SELECT baseline,baseline_at FROM machines WHERE id=?1 AND baseline IS NOT NULL",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        row.map(|(data, at)| Ok((serde_json::from_str(&data)?, at)))
            .transpose()
    }
    pub fn request(&self, id: &str, baseline: bool, observed_at: Option<i64>) -> Result<()> {
        self.active(id)?;
        let at = now();
        let tx = self.conn.unchecked_transaction()?;
        if baseline {
            // Never approve a different reading if one arrived while the dialog was open.
            let n=tx.execute("UPDATE machines SET baseline=(SELECT reading FROM samples WHERE id=?1 AND ts=?3), baseline_at=?3
             WHERE id=?1 AND ?3>?2 AND ?3=(SELECT max(ts) FROM samples WHERE id=?1)",params![id,at-180,observed_at])?;
            ensure!(
                n == 1,
                "Review the latest reading before approving the baseline"
            );
        }
        tx.execute(
            "UPDATE machines SET requested=?1 WHERE id=?2",
            params![at, id],
        )?;
        tx.execute(
            "INSERT INTO actions VALUES(?1,?2,?3)",
            params![
                id,
                at,
                if baseline {
                    "Baseline approved"
                } else {
                    "Fresh checks requested"
                }
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    fn latest(conn: &Connection, id: &str) -> Result<Option<(i64, Reading)>> {
        let row = conn
            .query_row(
                "SELECT ts,reading FROM samples WHERE id=?1 ORDER BY ts DESC LIMIT 1",
                [id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(ts, raw)| Ok((ts, serde_json::from_str(&raw)?)))
            .transpose()
    }

    pub fn host_inventory(&self) -> Result<Inventory> {
        let id = local(&self.mid);
        Ok(Self::latest(&self.conn, &id)?
            .filter(|(ts, _)| (0..180).contains(&(now() - ts)))
            .and_then(|(_, reading)| reading.inventory)
            .unwrap_or_default())
    }

    pub fn set_watch(&mut self, id: &str, service: &str, watch: bool) -> Result<()> {
        self.active(id)?;
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (_, reading) = Self::latest(&tx, id)?.context("Wait for the first service reading")?;
        services::set_watch(&tx, id, &reading.discovered(), service, watch)?;
        tx.execute(
            "INSERT INTO actions VALUES(?1,?2,?3)",
            params![
                id,
                now(),
                format!(
                    "{} monitoring for {}",
                    if watch { "Enabled" } else { "Disabled" },
                    services::label(service).unwrap_or(service)
                )
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn requested(&self, id: &str) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT requested FROM machines WHERE id=?1", [id], |r| {
                r.get(0)
            })?)
    }
    pub fn record(&mut self, id: &str, r: &Reading, requested: i64) -> Result<()> {
        r.validate()?;
        let at = now();
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Recheck the install switch and device authorization at commit time.
        let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM machines m JOIN switches s ON s.mid=?2
          WHERE m.id=?1 AND m.approved AND ((m.local AND m.id=?3 AND s.host) OR (NOT m.local AND s.remote)))",
          params![id,self.mid,local(&self.mid)], |r|r.get(0))?;
        ensure!(allowed, "Machine has no permission to submit a reading");
        let base: Option<String> =
            tx.query_row("SELECT baseline FROM machines WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        let inventory = r.discovered();
        services::observe(&tx, id, &inventory)?;
        let base = base.as_deref().map(serde_json::from_str).transpose()?;
        let mut alerts: Vec<String> = r
            .warnings(base.as_ref())
            .into_iter()
            .map(str::to_owned)
            .collect();
        alerts.extend(
            services::list(&tx, id, &inventory)?
                .into_iter()
                .filter_map(|s| s.alert),
        );
        let warnings = serde_json::to_string(&alerts)?;
        let prior = tx
            .query_row(
                "SELECT ts,warnings,since FROM samples WHERE id=?1 ORDER BY ts DESC LIMIT 1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let mut since = if warnings == "[]" { 0 } else { at };
        if let Some((last, prev, started)) = prior {
            ensure!(
                last < at && (at - last >= 15 || requested > 0),
                "Please wait before submitting another reading"
            );
            if prev == warnings && at - last < 180 {
                since = started;
            }
            if at - last >= 180 {
                tx.execute(
                    "INSERT INTO actions VALUES(?1,?2,'Reporting resumed after a gap')",
                    params![id, at],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO samples VALUES(?1,?2,?3,?4,?5)",
            params![id, at, serde_json::to_string(r)?, warnings, since],
        )?;
        tx.execute(
            "UPDATE machines SET requested=0 WHERE id=?1 AND requested=?2",
            params![id, requested],
        )?;
        for sql in [
            "DELETE FROM samples WHERE id=?1 AND ts<?2",
            "DELETE FROM actions WHERE id=?1 AND ts<?2",
        ] {
            tx.execute(sql, params![id, at - 7 * 86400])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn view(&self, targets: &[String], details: bool) -> Result<Vec<Status>> {
        let mut states = Vec::new();
        for machine in self
            .machines()?
            .into_iter()
            .filter(|m| targets.contains(&m.id))
        {
            let id = &machine.id;
            let initial: i64 =
                self.conn
                    .query_row("SELECT enrolled FROM machines WHERE id=?1", [id], |r| {
                        r.get(0)
                    })?;
            let last=self.conn.query_row("SELECT ts,reading,warnings,since FROM samples WHERE id=?1 ORDER BY ts DESC LIMIT 1",[id],|r|
                Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?))).optional()?;
            let (ts, mut reading, mut warnings, mut since) = match last {
                Some((ts, data, w, a)) => (
                    Some(ts),
                    Some(serde_json::from_str::<Reading>(&data)?),
                    serde_json::from_str::<Vec<String>>(&w)?,
                    a,
                ),
                None => (None, None, vec![], 0),
            };
            let (services, discovery) = if let Some(r) = &mut reading {
                let mode = match &r.inventory {
                    Some(v) if v.complete => "complete",
                    Some(_) => "partial",
                    None => "legacy",
                };
                let services = services::list(&self.conn, id, &r.discovered())?;
                // Only expose the normalized view. Apply current preferences
                // to live alerts without rewriting the historical samples.
                r.inventory = None;
                warnings.retain(|w| !w.starts_with("Service "));
                warnings.extend(services.iter().filter_map(|s| s.alert.clone()));
                if warnings.is_empty() {
                    since = 0;
                } else if since == 0 {
                    since = ts.unwrap_or_default();
                }
                (services, mode)
            } else {
                (Vec::new(), "waiting")
            };
            let deadline = ts.unwrap_or(initial) + 180;
            let state = if !machine.enabled {
                warnings.clear();
                since = 0;
                "disabled"
            } else if now() >= deadline {
                warnings.insert(0, "No report for 3 minutes".into());
                since = deadline;
                "stale"
            } else if ts.is_none() {
                "waiting"
            } else if warnings.is_empty() {
                "online"
            } else {
                "warning"
            };
            let mut history = vec![];
            if details {
                let mut q = self.conn.prepare(
                    "SELECT ts,reading,warnings FROM samples WHERE id=?1 ORDER BY ts DESC LIMIT 60",
                )?;
                let mut rows = q.query([id])?;
                while let Some(row) = rows.next()? {
                    // Avoid allocating a full service list for each chart point.
                    #[derive(Deserialize)]
                    struct Point {
                        cpu: Option<u8>,
                        memory_mib: Option<[u64; 2]>,
                    }
                    let r: Point = serde_json::from_str(&row.get::<_, String>(1)?)?;
                    let w: Vec<String> = serde_json::from_str(&row.get::<_, String>(2)?)?;
                    history.push(json!({"at":row.get::<_,i64>(0)?,"cpu":r.cpu,"memory":r.memory_mib,"warnings":w}));
                }
                let mut q = self
                    .conn
                    .prepare("SELECT ts,what FROM actions WHERE id=?1 ORDER BY ts DESC LIMIT 25")?;
                let mut rows = q.query([id])?;
                while let Some(row) = rows.next()? {
                    history
                        .push(json!({"at":row.get::<_,i64>(0)?,"action":row.get::<_,String>(1)?}));
                }
                history.sort_by_key(|v| std::cmp::Reverse(v["at"].as_i64().unwrap_or_default()));
            }
            let pending = self.requested(id)? > 0;
            let baseline = self.baseline(id)?.map(|(_, ts)| ts);
            states.push(Status {
                machine,
                services,
                discovery,
                last: ts,
                reading,
                warnings,
                alert_since: since,
                state,
                pending,
                baseline,
                history,
            });
        }
        Ok(states)
    }
}

pub fn db(rt: &Runtime, create: bool) -> Result<Option<Db>> {
    Db::open(&rt.home.root, &rt.home.machine.machine_id, create)
}
pub fn views(w: &Workspace, details: bool) -> Result<Vec<Status>> {
    let a = w.manifest().standing.context("No agent")?;
    ensure!(w.monitors(), "This agent does not monitor machines");
    let Some(store) = db(&w.rt, false)? else {
        return Ok(Vec::new());
    };
    store.view(&a.plan.targets, details)
}
pub fn model_view(w: &Workspace) -> Result<Value> {
    ensure!(w.armed_here() && w.monitors(), "Agent is paused");
    let mut out = vec![];
    for s in views(w, false)? {
        if !s.machine.enabled {
            continue;
        }
        let mut r = serde_json::to_value(s.reading)?;
        if let Some(fields) = r.as_object_mut() {
            for f in ["accounts", "ssh", "ports", "packages"] {
                fields.remove(f);
            }
            let watched: Vec<_> = s.services.iter().filter(|v| v.watched).collect();
            fields.insert("services".into(), json!(watched));
        }
        out.push(
            json!({"machine":s.machine.name,"state":s.state,"observed_at":s.last,
            "baseline":s.baseline,"alerts":s.warnings,"readings":r}),
        );
    }
    Ok(json!({"machines":out}))
}

pub fn host_enabled(rt: &Runtime) -> Result<bool> {
    Ok(match db(rt, false)? {
        Some(store) => store.switches()?.host,
        None => false,
    })
}

pub async fn collect(rt: &Runtime) -> Result<()> {
    // Serialize this pulse with Disable so a late heartbeat cannot re-arm
    // the host service after the administrator turns monitoring off.
    let guard = rt.agent_guard.lock().await;
    let Some(store) = db(rt, false)? else {
        return Ok(());
    };
    if !store.switches()?.host {
        return Ok(());
    }
    let id = local(&rt.home.machine.machine_id);
    let request = store.requested(&id)?;
    let last: Option<i64> =
        store
            .conn
            .query_row("SELECT max(ts) FROM samples WHERE id=?1", [&id], |r| {
                r.get(0)
            })?;
    drop(store);
    // Losing the optional companion must not stop ordinary host checks.
    let _ = crate::host_link::exchange(kk_core::host::Request::Pulse {}).await;
    drop(guard);
    if request == 0 && last.is_some_and(|v| now() - v < 60) {
        return Ok(());
    }
    let mut reading = crate::telemetry::sample().await?;
    // The sampler here runs inside the local application. A remote
    // sender alone is not proof that the KodoKuru server is running.
    if let Some(inv) = reading.inventory.as_mut() {
        inv.units
            .insert("kodokuru".to_owned(), services::State::Active);
    }
    if let Ok(kk_core::host::Reply::Counts(c)) =
        crate::host_link::exchange(kk_core::host::Request::Counts {}).await
    {
        reading.failed_logins = c.failed_ssh.or(reading.failed_logins);
        reading.failed_sudo = c.failed_sudo;
    }
    if let Some(mut store) = db(rt, false)? {
        store.record(&id, &reading, request)?
    }
    Ok(())
}

pub fn validate_plan(rt: &Arc<Runtime>, p: &AgentPlan, old: Option<&AgentPlan>) -> Result<()> {
    ensure!(
        p.minutes == 0 || (5..=43200).contains(&p.minutes),
        "Use a schedule of 5 minutes to 30 days, or 0 for manual runs"
    );
    ensure!(
        p.instructions.len() <= 8192 && !p.instructions.trim().is_empty(),
        "Supply instructions of up to 8192 bytes"
    );
    ensure!(
        p.targets.len() <= 32 && p.refresh.len() <= p.targets.len(),
        "Too many targets"
    );
    if p.duty != kk_core::Duty::Monitoring && (!p.targets.is_empty() || p.investigate) {
        bail!("Only monitoring agents can inspect machines")
    }
    if p.targets.is_empty() {
        ensure!(p.refresh.is_empty(), "No selected machines");
        return Ok(());
    }
    let machines = db(rt, false)?
        .context("Enable monitoring in Settings")?
        .machines()?;
    for (i, id) in p.targets.iter().enumerate() {
        ensure!(
            !p.targets[..i].contains(id)
                && machines
                    .iter()
                    .any(|m| &m.id == id
                        && (m.enabled || old.is_some_and(|o| o.targets.contains(id)))),
            "Unknown, duplicate or disabled target"
        );
    }
    ensure!(
        p.refresh.iter().all(|id| p.targets.contains(id)),
        "Select a machine before granting checks"
    );
    Ok(())
}
