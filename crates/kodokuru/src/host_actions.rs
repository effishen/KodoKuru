//! This code runs only in the administrator's local approval process.
//! The service cannot supply executable paths, package names, unit names,
//! arguments, environment variables or working directories.
use super::log;
use anyhow::{bail, ensure, Context, Result};
use kk_core::host::Action;
use std::process::{Command, Output, Stdio};

const BASE: &[&str] = &[
    "curl",
    "git",
    "ca-certificates",
    "build-essential",
    "tar",
    "gzip",
    "bubblewrap",
];
const VM: &[&str] = &[
    if cfg!(target_arch = "aarch64") {
        "qemu-system-arm"
    } else {
        "qemu-system-x86"
    },
    "qemu-utils",
    "openssh-client",
    "openssh-sftp-server",
];
const APT: &str = "/usr/bin/apt-get";
const SYSTEMCTL: &str = "/usr/bin/systemctl";

fn program(file: &str) -> Command {
    let mut cmd = Command::new(file);
    cmd.env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LANG", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("NEEDRESTART_MODE", "l")
        .env("SYSTEMD_PAGER", "cat");
    cmd
}

fn read(file: &str, args: &[&str]) -> Result<Output> {
    log(&format!("CHECK {file} {}", args.join(" ")));
    program(file)
        .args(args)
        .output()
        .with_context(|| format!("Cannot run {file}"))
}

fn run(file: &str, args: &[&str]) -> Result<()> {
    log(&format!("RUN {file} {}", args.join(" ")));
    let status = program(file)
        .args(args)
        .status()
        .with_context(|| format!("Cannot run {file}"))?;
    ensure!(
        status.success(),
        "{file} failed ({status}). Check the host before retrying."
    );
    Ok(())
}

fn installed(name: &str) -> Result<bool> {
    let out = read("/usr/bin/dpkg-query", &["-W", "-f=${Status}", name])?;
    ensure!(
        matches!(out.status.code(), Some(0 | 1)),
        "Cannot read package status for {name}"
    );
    Ok(out.status.success() && out.stdout == b"install ok installed")
}

fn refresh() -> Result<()> {
    run(APT, &["--error-on=any", "update"])
}

fn dependencies(names: &[&str]) -> Result<()> {
    let mut missing = vec![];
    for p in names {
        if !installed(p)? {
            missing.push(*p)
        }
    }
    if missing.is_empty() {
        log("VERIFY All required packages are installed");
        return Ok(());
    }
    refresh()?;
    let mut args = vec!["install", "--no-remove", "--no-upgrade", "--yes"];
    args.extend(missing);
    run(APT, &args)?;
    for p in names {
        ensure!(installed(p)?, "Package {p} is missing after installation");
    }
    log("VERIFY All required packages are installed");
    Ok(())
}

fn tailscale() -> Result<()> {
    ensure!(
        installed("tailscale")?,
        "Install Tailscale from a trusted APT source first"
    );
    refresh()?;
    run(
        APT,
        &[
            "install",
            "--only-upgrade",
            "--no-remove",
            "--yes",
            "tailscale",
        ],
    )?;
    let result = read("/usr/bin/apt-cache", &["policy", "tailscale"])?;
    let text = std::str::from_utf8(&result.stdout)?;
    let field = |label: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(label))
            .map(str::trim)
    };
    let version = field("Installed:").context("Cannot verify the installed Tailscale version")?;
    ensure!(
        result.status.success()
            && !version.is_empty()
            && version != "(none)"
            && Some(version) == field("Candidate:"),
        "The Tailscale version does not match the APT candidate"
    );
    log(&format!(
        "VERIFY Installed Tailscale {version} matches the APT candidate"
    ));
    Ok(())
}

// Ubuntu's default security policy includes the original release and ESM.
// Do not silently run a site's broader unattended upgrade policy or reboot it.
fn security_policy(text: &str) -> Result<()> {
    let mut enabled = false;
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(' ') else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        let Some(option) = key.strip_prefix("unattended-upgrade::") else {
            continue;
        };
        let value = value.trim().trim_end_matches(';').trim_matches('"');
        if value.is_empty() {
            continue;
        }
        if option.starts_with("origins-pattern") {
            bail!("Custom unattended upgrade origins need manual review");
        }
        if option.starts_with("allowed-origins") {
            match value {
                "${distro_id}:${distro_codename}" => (),
                "${distro_id}:${distro_codename}-security" => enabled = true,
                "${distro_id}ESMApps:${distro_codename}-apps-security"
                | "${distro_id}ESM:${distro_codename}-infra-security" => (),
                _ => bail!("Only Ubuntu's default security origins are supported"),
            }
        }
        if matches!(
            option,
            "automatic-reboot"
                | "remove-unused-dependencies"
                | "remove-new-unused-dependencies"
                | "remove-unused-kernel-packages"
        ) && !matches!(
            value.to_ascii_lowercase().as_str(),
            "no" | "false" | "0" | "off"
        ) {
            bail!("Disable automatic reboot and package removal before using this action");
        }
    }
    ensure!(enabled,"Cannot confirm the Ubuntu security origin. Check /etc/apt/apt.conf.d/50unattended-upgrades");
    Ok(())
}

fn security() -> Result<()> {
    log("READ /etc/os-release");
    ensure!(
        std::fs::read_to_string("/etc/os-release")?
            .lines()
            .any(|s| matches!(s, "ID=ubuntu" | "ID=\"ubuntu\"")),
        "This action requires Ubuntu"
    );
    ensure!(
        installed("unattended-upgrades")?,
        "An administrator must install unattended-upgrades first"
    );
    let settings = read("/usr/bin/apt-config", &["dump"])?;
    ensure!(
        settings.status.success(),
        "Cannot verify the host's APT policy"
    );
    security_policy(std::str::from_utf8(&settings.stdout)?)?;
    refresh()?;
    run("/usr/bin/unattended-upgrade", &["--dry-run"])?;
    run("/usr/bin/unattended-upgrade", &[])?;
    run(APT, &["check"])?;
    log("VERIFY Ubuntu's security updater finished and the package dependency check passed");
    if std::path::Path::new("/run/reboot-required").exists() {
        log("ACTION REQUIRED Ubuntu requests a restart. Schedule it separately.")
    }
    Ok(())
}

fn restart(unit: &str) -> Result<()> {
    run(SYSTEMCTL, &["is-active", "--quiet", unit])?;
    run(SYSTEMCTL, &["restart", unit])?;
    run(SYSTEMCTL, &["is-active", "--quiet", unit])?;
    log(&format!("VERIFY {unit} is active"));
    Ok(())
}

pub fn execute(action: Action) -> Result<()> {
    match action {
        Action::Dependencies => dependencies(BASE),
        Action::VmDependencies => dependencies(VM),
        Action::UpdateTailscale => tailscale(),
        Action::SecurityUpdates => security(),
        Action::RestartNginx => restart("nginx.service"),
        Action::RestartTailscale => restart("tailscaled.service"),
    }
}
