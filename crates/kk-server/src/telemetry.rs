//! Read-only Linux checks. No workspace paths, environment strings, IPs,
//! log text or file contents cross the sampling boundary.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, time::Duration};
use tokio::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub cpu: Option<u8>,
    pub memory_mib: Option<[u64; 2]>,
    pub disk_mib: Option<[u64; 2]>,
    pub net_bytes: Option<[u64; 2]>,
    pub uptime: Option<u64>,
    pub updates: Option<u32>,
    pub reboot: bool,
    pub failed_units: Option<u32>,
    pub failed_logins: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_sudo: Option<u32>,
    pub services: [Option<bool>; 4],
    pub tcp_listeners: Option<usize>,
    // SHA-256 digests only. The receiver supplies every human-readable label.
    pub accounts: Option<String>,
    pub ssh: Option<String>,
    pub ports: Option<String>,
    pub packages: Option<String>,
}
impl Reading {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.cpu.unwrap_or(0) <= 100, "invalid CPU reading");
        for [used, total] in [self.memory_mib, self.disk_mib].into_iter().flatten() {
            ensure!(
                used <= total && total > 0 && total <= 1 << 44,
                "invalid capacity"
            );
        }
        for value in [&self.accounts, &self.ssh, &self.ports, &self.packages]
            .into_iter()
            .flatten()
        {
            ensure!(
                value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid digest"
            );
        }
        Ok(())
    }
    pub fn warnings(&self, base: Option<&Self>) -> Vec<&'static str> {
        let mut out = vec![];
        if self.cpu.is_some_and(|p| p >= 95) {
            out.push("CPU use is at least 95%")
        }
        if self
            .memory_mib
            .is_some_and(|[u, t]| u.saturating_mul(100) >= t.saturating_mul(95))
        {
            out.push("Memory use is at least 95%")
        }
        if self
            .disk_mib
            .is_some_and(|[u, t]| u.saturating_mul(100) >= t.saturating_mul(90))
        {
            out.push("Disk use is at least 90%")
        }
        if self.failed_units.unwrap_or(0) > 0 {
            out.push("A system service failed")
        }
        if self.failed_logins.unwrap_or(0) >= 5 {
            out.push("Repeated SSH login failures in the last 5 minutes")
        }
        if self.failed_sudo.unwrap_or(0) >= 5 {
            out.push("Repeated sudo failures in the last 5 minutes")
        }
        if self.reboot {
            out.push("Ubuntu requests a restart")
        }
        if self.memory_mib.is_none() || self.disk_mib.is_none() || self.cpu.is_none() {
            out.push("Some resource checks are unavailable")
        }
        if let Some(old) = base {
            for (was, is, message) in [
                (
                    &old.accounts,
                    &self.accounts,
                    "User or group records changed",
                ),
                (&old.ssh, &self.ssh, "SSH configuration changed"),
                (&old.ports, &self.ports, "Listening TCP ports changed"),
                (&old.packages, &self.packages, "Installed packages changed"),
            ] {
                if was != is {
                    out.push(message);
                }
            }
            if old.services != self.services {
                out.push("Service status changed")
            }
        }
        out
    }
}

fn cpu() -> Option<(u64, u64)> {
    let line = fs::read_to_string("/proc/stat").ok()?;
    let n: Vec<u64> = line
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    Some((n.iter().sum(), n.get(3)? + n.get(4)?))
}
fn memory() -> Option<[u64; 2]> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = field("MemTotal:")?;
    Some([
        total.saturating_sub(field("MemAvailable:")?) / 1024,
        total / 1024,
    ])
}
#[cfg(target_os = "linux")]
fn disk() -> Option<[u64; 2]> {
    let mut buf = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: an initialized, NUL-terminated path and a writable struct.
    // statvfs initializes the struct on success.
    let info = unsafe {
        if libc::statvfs(c"/".as_ptr(), buf.as_mut_ptr()) != 0 {
            return None;
        }
        buf.assume_init()
    };
    let mib = |n: u64| n.saturating_mul(info.f_frsize as u64) / 1048576;
    Some([
        mib(info.f_blocks.saturating_sub(info.f_bfree) as u64),
        mib(info.f_blocks as u64),
    ])
}
#[cfg(not(target_os = "linux"))]
fn disk() -> Option<[u64; 2]> {
    None
}
fn network() -> Option<[u64; 2]> {
    let text = fs::read_to_string("/proc/net/dev").ok()?;
    let mut n = [0u64; 2];
    for l in text.lines().skip(2) {
        let (name, line) = l.split_once(':')?;
        if name.trim() == "lo" {
            continue;
        }
        let mut it = line.split_whitespace();
        n[0] = n[0].saturating_add(it.next()?.parse().ok()?);
        n[1] = n[1].saturating_add(it.nth(7)?.parse().ok()?);
    }
    Some(n)
}
fn ports() -> Option<(usize, String)> {
    let mut ports = std::collections::BTreeSet::new();
    let mut found = false;
    for p in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(text) = fs::read_to_string(p) else {
            continue;
        };
        found = true;
        for l in text.lines().skip(1) {
            let mut it = l.split_whitespace().skip(1);
            let bind = it.next()?;
            if it.nth(1) == Some("0A") {
                ports.insert(bind.to_owned());
            }
        }
    }
    let mut h = Sha256::new();
    for p in &ports {
        h.update(p.as_bytes());
        h.update([0]);
    }
    found.then(|| (ports.len(), hex::encode(h.finalize())))
}
fn digest(paths: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut hash = Sha256::new();
    for name in paths {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(name)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
            return None;
        }
        hash.update(meta.len().to_be_bytes());
        let mut r = file.take(meta.len());
        let mut buf = [0u8; 16384];
        loop {
            let n = r.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
        }
    }
    Some(hex::encode(hash.finalize()))
}

async fn query(path: &str, args: &[&str]) -> Option<String> {
    let res = tokio::time::timeout(
        Duration::from_secs(6),
        Command::new(path)
            .args(args)
            .env_clear()
            .env("LANG", "C")
            .env("PATH", "/usr/bin:/bin")
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    res.status
        .success()
        .then(|| String::from_utf8_lossy(&res.stdout).into_owned())
}
async fn service(name: &str) -> Option<bool> {
    let s = query(
        "/usr/bin/systemctl",
        &["show", "-p", "LoadState", "-p", "ActiveState", name],
    )
    .await?;
    if !s.lines().any(|l| l == "LoadState=loaded") {
        return None;
    }
    Some(s.lines().any(|l| l == "ActiveState=active"))
}

/// Sample on the machine being observed. Every external command and argument
/// comes from this binary. The model and remote peer cannot provide commands.
pub async fn sample() -> Result<Reading> {
    let first = cpu();
    let readings = tokio::task::spawn_blocking(|| {
        (
            memory(),
            disk(),
            network(),
            ports(),
            digest(&["/etc/passwd", "/etc/group"]),
            digest(&["/etc/ssh/sshd_config"]),
            digest(&["/var/lib/dpkg/status"]),
        )
    });
    let (failed, logins, packages, ssh, tail, web, update, _) = tokio::join!(
        query(
            "/usr/bin/systemctl",
            &["--failed", "--no-legend", "--plain", "--no-pager"]
        ),
        query(
            "/usr/bin/journalctl",
            &[
                "--unit=ssh.service",
                "--since=-5min",
                "--no-pager",
                "-n",
                "500",
                "-o",
                "cat",
                "-q"
            ]
        ),
        query("/usr/bin/apt", &["list", "--upgradable"]),
        service("ssh.service"),
        service("tailscaled.service"),
        service("nginx.service"),
        service("unattended-upgrades.service"),
        tokio::time::sleep(Duration::from_millis(300))
    );
    let cpu = first.zip(cpu()).and_then(|((a, b), (c, d))| {
        let elapsed = c.checked_sub(a)?;
        let active = elapsed.saturating_sub(d.checked_sub(b)?);
        (elapsed > 0).then(|| (100 * active / elapsed) as u8)
    });
    let (memory_mib, disk_mib, net_bytes, tcp, accounts, ssh_digest, packages_hash) =
        readings.await?;
    let r = Reading {
        cpu,
        memory_mib,
        disk_mib,
        net_bytes,
        uptime: fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split('.').next()?.parse().ok()),
        updates: packages.map(|p| {
            p.lines()
                .filter(|l| l.contains("[upgradable from:"))
                .count() as u32
        }),
        reboot: std::path::Path::new("/run/reboot-required").exists(),
        failed_units: failed.map(|f| f.lines().filter(|l| !l.trim().is_empty()).count() as u32),
        failed_sudo: None,
        failed_logins: logins.filter(|s| !s.is_empty()).map(|s| {
            s.lines()
                .filter(|l| l.contains("Failed password") || l.contains("Failed publickey"))
                .count() as u32
        }),
        services: [ssh, tail, web, update],
        tcp_listeners: tcp.as_ref().map(|p| p.0),
        accounts,
        ssh: ssh_digest,
        ports: tcp.map(|t| t.1),
        packages: packages_hash,
    };
    r.validate()?;
    Ok(r)
}
