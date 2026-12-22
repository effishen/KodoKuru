//! Service discovery is observation only. No unit or package from a
//! reading, preference or remote peer becomes a command argument.
use crate::telemetry::query;
use anyhow::{ensure, Result};
use kk_core::host::Action;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const LIMIT: usize = 160;
pub const LEGACY: [&str; 4] = ["ssh", "tailscaled", "nginx", "unattended-upgrades"];

// Name on the machine, display label, optional Debian package. Common
// services are watched automatically. Other system services are opt-in.
const KNOWN: &[(&str, &str, &str)] = &[
    ("ssh", "SSH", "openssh-server"),
    ("tailscaled", "Tailscale", "tailscale"),
    ("nginx", "Nginx", "nginx"),
    (
        "unattended-upgrades",
        "Ubuntu auto-updates",
        "unattended-upgrades",
    ),
    ("kodokuru", "KodoKuru", ""),
    ("kodokuru-host", "KodoKuru Host Management", ""),
    ("docker", "Docker", "docker.io"),
    ("postgresql", "PostgreSQL", "postgresql"),
    ("fail2ban", "Fail2ban", "fail2ban"),
    ("apache2", "Apache", "apache2"),
    ("mysql", "MySQL", "mysql-server"),
    ("mariadb", "MariaDB", "mariadb-server"),
    ("redis-server", "Redis", "redis-server"),
    ("caddy", "Caddy", "caddy"),
    ("ufw", "UFW", "ufw"),
    ("containerd", "containerd", "containerd"),
    ("crowdsec", "CrowdSec", "crowdsec"),
    ("haproxy", "HAProxy", "haproxy"),
    ("traefik", "Traefik", "traefik"),
];

pub fn label(key: &str) -> Option<&'static str> {
    KNOWN.iter().find(|e| e.0 == key).map(|e| e.1)
}

// Exclude instances, escaped identifiers, session units and paths. Never
// include descriptions, command lines, usernames or raw unit file contents.
pub fn valid_key(key: &str) -> bool {
    key.len() <= 48
        && key.starts_with(|c: char| c.is_ascii_lowercase())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        && !["systemd-", "user-", "session-", "dbus-", "run-"]
            .iter()
            .any(|prefix| key.starts_with(prefix))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    Inactive,
    Disabled,
    Failed,
    Unknown,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    // Only a complete scan can confirm a disappearance.
    pub complete: bool,
    pub units: BTreeMap<String, State>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub updates: BTreeSet<String>,
    #[serde(default)]
    pub security_updater: bool,
}

impl Inventory {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.units.len() <= LIMIT && self.units.keys().all(|k| valid_key(k)),
            "Invalid service inventory"
        );
        ensure!(
            self.updates
                .iter()
                .all(|k| self.units.contains_key(k) && label(k).is_some()),
            "Unknown service update"
        );
        Ok(())
    }
    pub fn legacy(values: [Option<bool>; 4]) -> Self {
        let mut out = Self::default();
        for (key, reading) in LEGACY.into_iter().zip(values) {
            if let Some(active) = reading {
                out.units.insert(
                    key.to_owned(),
                    if active {
                        State::Active
                    } else {
                        State::Inactive
                    },
                );
            }
        }
        out
    }
    pub fn legacy_values(&self) -> [Option<bool>; 4] {
        LEGACY.map(|k| match self.units.get(k) {
            None | Some(State::Unknown) => None,
            Some(s) => Some(*s == State::Active),
        })
    }
    pub fn allows(&self, action: Action) -> bool {
        match action {
            Action::UpdateTailscale => self.updates.contains("tailscaled"),
            Action::RestartTailscale => self.units.get("tailscaled") == Some(&State::Active),
            Action::RestartNginx => self.units.get("nginx") == Some(&State::Active),
            Action::SecurityUpdates => self.security_updater,
            Action::Dependencies | Action::VmDependencies => true,
        }
    }
}

fn key(unit: &str) -> Option<&str> {
    match unit {
        "ssh.socket" | "sshd.socket" | "sshd.service" => Some("ssh"),
        _ => unit.strip_suffix(".service").filter(|k| valid_key(k)),
    }
}

struct Unit<'a> {
    file: Option<&'a str>,
    active: Option<&'a str>,
}

fn parse(
    files: Option<&str>,
    live: Option<&str>,
    deb: Option<&str>,
    apt: Option<&str>,
) -> Inventory {
    let live_ok = live.is_some_and(|s| s.contains(".service"));
    let mut out = Inventory {
        complete: files.is_some_and(|s| s.contains(".service"))
            && live_ok
            && (!std::path::Path::new("/var/lib/dpkg/status").exists()
                || deb.is_some_and(|s| s.contains("\tinstalled"))),
        ..Default::default()
    };
    let mut system = BTreeMap::new();
    for line in files.unwrap_or_default().lines() {
        let mut cols = line.split_ascii_whitespace();
        let (Some(name), Some(state)) = (cols.next().and_then(key), cols.next()) else {
            continue;
        };
        if matches!(state, "alias" | "transient" | "generated") {
            continue;
        }
        if !matches!(
            state,
            "enabled"
                | "enabled-runtime"
                | "disabled"
                | "masked"
                | "masked-runtime"
                | "linked"
                | "linked-runtime"
        ) && label(name).is_none()
        {
            continue;
        }
        let u = system.entry(name).or_insert(Unit {
            file: None,
            active: None,
        });
        if u.file != Some("enabled") {
            u.file = Some(state);
        }
    }
    for line in live.unwrap_or_default().lines() {
        let mut cols = line.split_ascii_whitespace();
        let (Some(name), Some(load), Some(state), Some(_)) = (
            cols.next().and_then(key),
            cols.next(),
            cols.next(),
            cols.next(),
        ) else {
            continue;
        };
        if load == "not-found" || (!system.contains_key(name) && label(name).is_none()) {
            continue;
        }
        // A unit can remain active after its process exits. Keep its
        // systemd state so an exited unit never looks uninstalled.
        let u = system.entry(name).or_insert(Unit {
            file: None,
            active: None,
        });
        if u.active != Some("active") {
            u.active = Some(state);
        }
    }
    let packages: BTreeSet<_> = deb
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.strip_suffix("\tinstalled"))
        .collect();
    let upgrades: BTreeSet<_> = apt
        .unwrap_or_default()
        .lines()
        .filter(|s| s.contains("[upgradable from:"))
        .filter_map(|s| s.split_once('/').map(|(k, _)| k))
        .collect();
    for &(name, _, package) in KNOWN {
        if package.is_empty() || !packages.contains(package) {
            continue;
        }
        system.entry(name).or_insert(Unit {
            file: None,
            active: None,
        });
        if upgrades.contains(package) {
            out.updates.insert(name.to_owned());
        }
    }
    out.security_updater = packages.contains("unattended-upgrades")
        && std::fs::read_to_string("/etc/os-release").is_ok_and(|s| {
            s.lines()
                .any(|l| matches!(l, "ID=ubuntu" | "ID=\"ubuntu\""))
        });
    // Keep recognized services even on unusually large installations.
    for known in [true, false] {
        for (&name, unit) in &system {
            if label(name).is_some() != known {
                continue;
            }
            if out.units.len() >= LIMIT - 1 {
                out.complete = false;
                break;
            }
            let state = match (unit.active, unit.file) {
                (Some("active" | "reloading"), _) => State::Active,
                (Some("failed"), _) => State::Failed,
                (Some("activating" | "deactivating" | "maintenance"), _) => State::Unknown,
                (_, Some("disabled" | "masked" | "masked-runtime")) => State::Disabled,
                (Some("inactive"), _) => State::Inactive,
                (None, Some(_)) if live_ok => State::Inactive,
                _ => State::Unknown,
            };
            out.units.insert(name.to_owned(), state);
        }
    }
    out
}

/// No refresh, sudo or installation. The package list comes from the local cache.
pub async fn scan() -> (Inventory, Option<u32>) {
    let common = [
        "--type=service,socket",
        "--no-legend",
        "--no-pager",
        "--plain",
        "--full",
    ];
    let mut files = vec!["list-unit-files"];
    files.extend(common);
    let mut live = vec!["list-units", "--all"];
    live.extend(common);
    let (installed, running, packages, upgrades) = tokio::join!(
        query("/usr/bin/systemctl", &files),
        query("/usr/bin/systemctl", &live),
        query(
            "/usr/bin/dpkg-query",
            &["-W", "-f=${Package}\\t${db:Status-Status}\\n"]
        ),
        query("/usr/bin/apt", &["list", "--upgradable"]),
    );
    let states = parse(
        installed.as_deref(),
        running.as_deref(),
        packages.as_deref(),
        upgrades.as_deref(),
    );
    let count = upgrades.map(|p| {
        p.lines()
            .filter(|l| l.contains("[upgradable from:"))
            .count() as u32
    });
    (states, count)
}

/// Local preferences belong to a machine, not to an agent or sender.
/// Track when a watched service was running, even across reporting gaps.
#[derive(Clone, Copy)]
struct Watch {
    enabled: bool,
    expected: bool,
}

#[derive(Debug, Serialize)]
pub struct Service {
    pub key: String,
    pub name: String,
    pub known: bool,
    pub watched: bool,
    pub state: &'static str,
    pub update: bool,
    pub alert: Option<String>,
}

fn preferences(db: &rusqlite::Connection, id: &str) -> Result<BTreeMap<String, Watch>> {
    let mut stmt =
        db.prepare("SELECT unit,enabled,expected FROM service_watch WHERE id=?1 ORDER BY unit")?;
    let rows = stmt.query_map([id], |r| {
        Ok((
            r.get(0)?,
            Watch {
                enabled: r.get(1)?,
                expected: r.get(2)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn observe(db: &rusqlite::Transaction<'_>, id: &str, inv: &Inventory) -> Result<()> {
    let mut save=db.prepare("INSERT INTO service_watch(id,unit,enabled,expected) VALUES(?1,?2,1,?3)
        ON CONFLICT(id,unit) DO UPDATE SET expected=excluded.expected WHERE enabled=1 AND expected!=excluded.expected")?;
    let prefs = preferences(db, id)?;
    for (key, state) in &inv.units {
        let previous = prefs.get(key);
        if !previous.map_or_else(|| label(key).is_some(), |p| p.enabled) {
            continue;
        }
        let expected = match state {
            State::Active => true,
            State::Disabled => false,
            _ => previous.is_some_and(|p| p.expected),
        };
        save.execute(rusqlite::params![id, key, expected])?;
    }
    Ok(())
}

pub fn list(db: &rusqlite::Connection, id: &str, inv: &Inventory) -> Result<Vec<Service>> {
    let prefs = preferences(db, id)?;
    // An unchecked, uninstalled service disappears. Retain its preference
    // so a subsequent install cannot silently switch monitoring back on.
    let mut units = inv.units.clone();
    for (key, watch) in &prefs {
        if watch.enabled {
            units.entry(key.clone()).or_insert(State::Unknown);
        }
    }
    let mut rows = Vec::with_capacity(units.len());
    for (key, observed) in units {
        let display = label(&key);
        let name = display.unwrap_or(&key).to_owned();
        let watch = prefs.get(&key).copied().unwrap_or(Watch {
            enabled: display.is_some(),
            expected: false,
        });
        let (state, issue) = if inv.complete && !inv.units.contains_key(&key) {
            ("missing", Some("is missing"))
        } else {
            match observed {
                State::Active => ("active", None),
                State::Disabled => ("disabled", None),
                State::Failed => ("failed", Some("failed")),
                State::Inactive if watch.expected => ("stopped", Some("stopped")),
                State::Inactive => ("inactive", None),
                State::Unknown => ("unknown", None),
            }
        };
        let alert = issue
            .filter(|_| watch.enabled)
            .map(|v| format!("Service {name} {v}"));
        rows.push(Service {
            update: inv.updates.contains(&key),
            key,
            name,
            known: display.is_some(),
            state,
            watched: watch.enabled,
            alert,
        });
    }
    rows.sort_by_cached_key(|s| (!s.known, s.name.to_ascii_lowercase()));
    Ok(rows)
}

pub fn set_watch(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    inv: &Inventory,
    key: &str,
    watch: bool,
) -> Result<()> {
    ensure!(valid_key(key), "Invalid service");
    let prefs = preferences(tx, id)?;
    ensure!(
        inv.units.contains_key(key) || (!watch && prefs.contains_key(key)),
        "The service is not in the latest inventory"
    );
    ensure!(
        label(key).is_some() || prefs.contains_key(key) || prefs.len() < LIMIT * 2,
        "Too many service preferences"
    );
    let expected = inv.units.get(key) == Some(&State::Active);
    tx.execute("INSERT INTO service_watch(id,unit,enabled,expected) VALUES(?1,?2,?3,?4)
        ON CONFLICT(id,unit) DO UPDATE SET enabled=excluded.enabled,expected=excluded.expected WHERE enabled!=excluded.enabled",
        rusqlite::params![id,key,watch,expected])?;
    Ok(())
}
