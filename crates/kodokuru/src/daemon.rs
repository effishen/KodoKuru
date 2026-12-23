//! Process management: run in the foreground, or detach into the
//! background (surviving the terminal closing), plus stop/status/logs.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, IsTerminal, Seek};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{setup, update, Locations, StartOpts};

/// println! that ignores a closed stdout (e.g. `kodokuru status | head -1`).
macro_rules! say {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}

#[derive(Serialize, Deserialize)]
struct RunInfo {
    pid: u32,
    version: String,
    url: String,
    started_at: chrono::DateTime<chrono::Utc>,
    tls: bool,
    #[serde(default)]
    fingerprint: String,
    /// What it was started with, so a restart keeps it.
    #[serde(default)]
    bind: String,
    #[serde(default)]
    port: u16,
}

fn info_path(home: &Path) -> PathBuf {
    home.join("run").join("info.json")
}

fn read_info(home: &Path) -> Option<RunInfo> {
    serde_json::from_str(&std::fs::read_to_string(info_path(home)).ok()?).ok()
}

fn running(home: &kk_home::Home) -> Result<bool> {
    Ok(home.lock()?.is_none())
}

fn url(bind: &str, port: u16, tls: bool) -> String {
    let host = if bind == "0.0.0.0" || bind == "::" {
        kk_server::tls::primary_ip()
            .map(|i| i.to_string())
            .unwrap_or_else(|| "localhost".into())
    } else {
        bind.to_string()
    };
    format!("{}://{host}:{port}", if tls { "https" } else { "http" })
}

fn print_banner(home: &kk_home::Home, info: &RunInfo) {
    say!("KodoKuru {} is running (pid {})", info.version, info.pid);
    say!("  Open:  {}", info.url);
    if info.tls && !info.fingerprint.is_empty() {
        say!(
            "  TLS:   self-signed certificate, SHA-256 {}",
            info.fingerprint
        );
    }
    say!("  Home:  {}", home.root.display());
    if let Ok(code) = std::fs::read_to_string(home.run_dir().join("setup-code")) {
        if !kk_home::vault::exists(&home.vault_path()) {
            say!("\n  First-time setup code: {}", code.trim());
            say!("  Open the page above and enter this code to choose your password.");
        }
    } else if kk_home::vault::exists(&home.vault_path())
        && read_activity(&home.root).is_none_or(|a| a.locked)
    {
        say!("  Log in on the page to unlock; queued agent work resumes after that.");
    }
}

/// Move a stopped home in one operation. A plain rename could replace a
/// directory created between confirmation and the move, even if empty.
#[cfg(target_os = "linux")]
fn move_home(old: &Path, target: &Path) -> Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from = CString::new(old.as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: both paths are valid, NUL-terminated strings for this call.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!(
            "Cannot move {} to {} in one step. The original is unchanged. Use --home DIR to open it.",
            old.display(), target.display()
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn offer_home_move(loc: &Locations) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    if loc.explicit_home().is_some() {
        return Ok(());
    }
    let old = loc.home_root()?;
    if old != kk_home::legacy_home_root() || old.is_symlink() {
        return Ok(());
    }
    let target = kk_home::default_home_root();
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        say!(
            "[{}] KEEP Using {}. Start in a terminal to move it.",
            chrono::Utc::now().timestamp(),
            old.display()
        );
        return Ok(());
    }
    let dir = std::fs::File::open(&old)?;
    if is_running(loc)? {
        return Ok(());
    }
    let seconds = || chrono::Utc::now().timestamp();
    say!(
        "[{}] CHECK Stop any separate monitoring receiver before you move the data home.",
        seconds()
    );
    if !ask_yes(&format!(
        "[{}] ACTION REQUIRED Move {} to {}? Press Enter to keep the current folder.",
        seconds(),
        old.display(),
        target.display()
    )) {
        say!("[{}] KEEP Using {}.", seconds(), old.display());
        return Ok(());
    }
    // Recheck after the prompt. The receiver uses a shared lock on this
    // directory. The daemon holds its own lock for its full lifetime.
    dir.try_lock()
        .context("Stop the monitoring receiver and try again.")?;
    let before = dir.metadata()?;
    let current = std::fs::symlink_metadata(&old)?;
    if (before.dev(), before.ino()) != (current.dev(), current.ino())
        || !old.join("kodokuru.toml").is_file()
    {
        bail!(
            "The original home changed. Check {} and retry.",
            old.display()
        );
    }
    let _lock = kk_home::try_lock(&old.join("run/kodokuru.lock"))?
        .context("KodoKuru is running. Stop it before moving the home.")?;
    say!(
        "[{}] MOVE {} to {}",
        seconds(),
        old.display(),
        target.display()
    );
    move_home(&old, &target)?;
    say!(
        "[{}] DONE Moved the data home to {}",
        seconds(),
        target.display()
    );
    Ok(())
}

pub fn start(loc: &Locations, o: StartOpts) -> Result<()> {
    #[cfg(target_os = "linux")]
    if !o.detached_child {
        offer_home_move(loc)?;
    }
    let home = loc.open()?;
    if running(&home)? {
        // Never restart behind the user's back: say what is running and
        // how to restart or update.
        match read_info(&home.root) {
            Some(i) => {
                print_banner(&home, &i);
                print_activity(&home, &i);
            }
            None => say!("KodoKuru is already running."),
        }
        print_hints();
        return Ok(());
    }
    if !o.detached_child {
        let rt = tokio::runtime::Runtime::new()?;
        // 1. Check for an update and offer it; never install unasked.
        if !loc.no_update
            && home.settings.auto_update
            && std::env::var_os("KODOKURU_UPDATED").is_none()
        {
            match rt.block_on(update::check_and_install(
                &home.root,
                &home.settings.update_repo,
                false,
                false,
            )) {
                Ok(update::Outcome::Available(v)) => {
                    println!(
                        "An update is available: KodoKuru {v} (you have {}).",
                        kk_core::VERSION
                    );
                    if ask_yes("Update now?") {
                        match rt.block_on(update::check_and_install(
                            &home.root,
                            &home.settings.update_repo,
                            false,
                            true,
                        )) {
                            Ok(update::Outcome::Updated(v)) => {
                                println!("Updated KodoKuru to {v}; starting it…");
                                update::reexec()?;
                            }
                            Ok(_) => {
                                println!("Nothing was installed; starting the current version.")
                            }
                            Err(e) => {
                                println!("The update failed ({e:#}); starting the current version.")
                            }
                        }
                    } else {
                        println!("Not updating. To update later: kodokuru update");
                    }
                }
                // Through kodokuru.sh the script did the (git) check already.
                Ok(update::Outcome::Skipped(_))
                    if std::env::var_os("KODOKURU_LAUNCHER").is_some() => {}
                Ok(update::Outcome::Skipped(why)) => {
                    tracing_free_note(&format!("update check skipped: {why}"))
                }
                Ok(update::Outcome::UpToDate | update::Outcome::Updated(_)) => {}
                Err(e) => tracing_free_note(&format!("update check failed: {e:#}")),
            }
        }
        // 2. Prerequisites (interactive fixes need a terminal, so do them here).
        if !loc.no_doctor {
            let mode = if std::io::stdin().is_terminal() {
                setup::Mode::Interactive
            } else {
                setup::Mode::Auto
            };
            rt.block_on(setup::doctor(&home, mode))?;
        }
        drop(rt);
    }
    if o.foreground || o.detached_child {
        return run_server(home, o);
    }
    spawn_detached(&home, &o)
}

/// Ask a yes/no question on the terminal; no terminal means no.
fn ask_yes(question: &str) -> bool {
    use std::io::Write;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        println!("(no terminal to ask, so not updating)");
        return false;
    }
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_lowercase().as_str(), "y" | "yes")
}

fn tracing_free_note(s: &str) {
    eprintln!("note: {s}");
}

fn spawn_detached(home: &kk_home::Home, o: &StartOpts) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe()?;
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.logs_dir().join("kodokuru.out"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--home")
        .arg(&home.root)
        .arg("--cache")
        .arg(&home.cache)
        .arg("start")
        .arg("--detached-child");
    if let Some(p) = o.port {
        cmd.arg("--port").arg(p.to_string());
    }
    if let Some(b) = &o.bind {
        cmd.arg("--bind").arg(b);
    }
    if o.no_tls {
        cmd.arg("--no-tls");
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = cmd.spawn().context("start background process")?;
    let pid = child.id();
    println!("Starting KodoKuru in the background…");
    let deadline = Instant::now() + Duration::from_secs(240);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        if let Some(i) = read_info(&home.root) {
            if i.pid == pid {
                // Wait until the port accepts connections.
                if let Some(port) = i.url.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) {
                    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
                    if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300))
                        .is_ok()
                    {
                        print_banner(home, &i);
                        return Ok(());
                    }
                }
            }
        }
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            bail!(
                "KodoKuru exited during startup; see `kodokuru logs`\n{}",
                tail_file(&home.logs_dir().join("kodokuru.out"), 15)
            );
        }
    }
    bail!("KodoKuru did not become ready within 30s; see `kodokuru logs`")
}

fn init_logging(
    home: &kk_home::Home,
    to_stdout: bool,
) -> tracing_appender::non_blocking::WorkerGuard {
    use tracing_subscriber::prelude::*;
    let file = tracing_appender::rolling::never(home.logs_dir(), "kodokuru.log");
    let (nb, guard) = tracing_appender::non_blocking(file);
    let filter = tracing_subscriber::EnvFilter::try_from_env("KODOKURU_LOG").unwrap_or_else(|_| {
        tracing_subscriber::EnvFilter::new("info,hyper=warn,reqwest=warn,rustls=warn")
    });
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(nb)
        .with_ansi(false);
    let stdout_layer = to_stdout.then(|| tracing_subscriber::fmt::layer().with_target(false));
    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stdout_layer)
        .init();
    guard
}

fn run_server(home: kk_home::Home, o: StartOpts) -> Result<()> {
    let _lock = home
        .lock()?
        .context("another KodoKuru is already using this home folder")?;
    rotate_log(&home.logs_dir().join("kodokuru.log"));
    let _guard = init_logging(&home, o.foreground && !o.detached_child);
    let tls = home.settings.tls && !o.no_tls;
    let bind = o.bind.clone().unwrap_or_else(|| {
        if matches!(home.settings.bind.as_str(), "0.0.0.0" | "::" | "[::]")
            && kk_server::host_link::is_service_account()
        {
            "127.0.0.1".to_owned()
        } else {
            home.settings.bind.clone()
        }
    });
    let port = o.port.unwrap_or_else(|| home.port());
    let addr: SocketAddr = format!("{bind}:{port}")
        .parse()
        .or_else(|_| format!("[{bind}]:{port}").parse())
        .with_context(|| format!("invalid bind address {bind}"))?;

    let setup_code = if kk_home::vault::exists(&home.vault_path()) {
        let _ = std::fs::remove_file(home.run_dir().join("setup-code"));
        None
    } else {
        use rand::Rng;
        let n: u32 = rand::thread_rng().gen_range(0..100_000_000);
        let code = format!("{:04}-{:04}", n / 10_000, n % 10_000);
        kk_home::fsutil::write_atomic_mode(
            &home.run_dir().join("setup-code"),
            code.as_bytes(),
            Some(0o600),
        )?;
        Some(code)
    };
    let fingerprint = if tls {
        kk_server::tls::ensure(&home.tls_dir())?.fingerprint
    } else {
        String::new()
    };
    let info = RunInfo {
        pid: std::process::id(),
        version: kk_core::VERSION.into(),
        url: url(&bind, port, tls),
        started_at: chrono::Utc::now(),
        tls,
        fingerprint,
        bind: bind.clone(),
        port,
    };
    kk_home::fsutil::write_atomic(
        &info_path(&home.root),
        serde_json::to_string_pretty(&info)?.as_bytes(),
    )?;
    if o.foreground && !o.detached_child {
        print_banner(&home, &info);
    }
    tracing::info!(
        "KodoKuru {} starting on {} (home {})",
        kk_core::VERSION,
        info.url,
        home.root.display()
    );

    let info_file = info_path(&home.root);
    let rt = tokio::runtime::Runtime::new()?;
    let res = rt.block_on(async move {
        let runtime = kk_agent::Runtime::new(home.clone())?;
        runtime.open_all().await?;
        runtime.spawn_health_loop();
        kk_server::serve(
            runtime,
            kk_server::ServeOpts {
                addr,
                tls,
                setup_code,
            },
        )
        .await
    });
    let _ = std::fs::remove_file(info_file);
    res
}

fn rotate_log(p: &Path) {
    if p.metadata().map(|m| m.len() > 20 << 20).unwrap_or(false) {
        let _ = std::fs::rename(p, p.with_extension("log.1"));
    }
}

pub fn stop(loc: &Locations) -> Result<()> {
    let home = loc.open()?;
    if !running(&home)? {
        println!("KodoKuru is not running.");
        return Ok(());
    }
    let info = read_info(&home.root)
        .context("KodoKuru is running but run/info.json is missing; stop it manually")?;
    unsafe {
        libc::kill(info.pid as i32, libc::SIGTERM);
    }
    println!("Stopping KodoKuru (running VMs are shut down cleanly; this can take a minute)…");
    // Long enough for VMs to shut down; Lima itself gives up after ~3 min.
    let deadline = Instant::now() + Duration::from_secs(240);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        if !running(&home)? {
            let _ = std::fs::remove_file(info_path(&home.root));
            println!("KodoKuru stopped. Agent work resumes on the next start.");
            return Ok(());
        }
    }
    unsafe {
        libc::kill(info.pid as i32, libc::SIGKILL);
    }
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_file(info_path(&home.root));
    println!("KodoKuru did not stop in 4 minutes and was killed. Check `limactl list` for VMs left running.");
    Ok(())
}

pub fn status(loc: &Locations) -> Result<()> {
    let home = loc.open()?;
    if !running(&home)? {
        println!("KodoKuru is not running. Home: {}", home.root.display());
        return Ok(());
    }
    match read_info(&home.root) {
        Some(i) => {
            print_banner(&home, &i);
            print_activity(&home, &i);
        }
        None => println!("KodoKuru is running (no run info)."),
    }
    Ok(())
}

/// Exit code 0 when an instance is running, 1 when not (for kodokuru.sh).
pub fn is_running(loc: &Locations) -> Result<bool> {
    // A launcher probe must not create a blank home or change the old one.
    let path = loc.home_root()?.join("run/kodokuru.lock");
    if !path.try_exists()? {
        return Ok(false);
    }
    Ok(kk_home::try_lock(&path)?.is_none())
}

/// Stop the running instance (if any) and start again, after saying what
/// the restart interrupts.
pub fn restart(loc: &Locations, mut o: StartOpts) -> Result<()> {
    let home = loc.open()?;
    if running(&home)? {
        if let Some(info) = read_info(&home.root) {
            // Come back on the same address unless told otherwise.
            if o.port.is_none() && info.port != 0 {
                o.port = Some(info.port);
            }
            if o.bind.is_none() && !info.bind.is_empty() {
                o.bind = Some(info.bind.clone());
            }
            if !info.tls {
                o.no_tls = true;
            }
            let lines = activity_lines(read_activity(&home.root).as_ref(), chrono::Utc::now());
            if !lines.is_empty() {
                say!("Restarting interrupts:");
                for l in lines {
                    say!("  • {l}");
                }
                say!("  Agents carry on where they left off after the restart.");
            }
            if newer_build(&info) {
                say!("Switching to the newer build on disk.");
            }
        }
        stop(loc)?;
    }
    start(loc, o)
}

fn activity_path(home: &Path) -> PathBuf {
    home.join("run").join("activity.json")
}

fn read_activity(home: &Path) -> Option<kk_server::activity::Activity> {
    serde_json::from_str(&std::fs::read_to_string(activity_path(home)).ok()?).ok()
}

/// The running process's program was replaced by a newer build (cargo or
/// an update writes a new file; the old process keeps the deleted one).
fn newer_build(info: &RunInfo) -> bool {
    let Ok(target) = std::fs::read_link(format!("/proc/{}/exe", info.pid)) else {
        return false;
    };
    let t = target.to_string_lossy();
    if t.ends_with(" (deleted)") {
        return true;
    }
    // Same file, but modified after the process started.
    std::fs::metadata(&target)
        .and_then(|m| m.modified())
        .map(|m| {
            chrono::DateTime::<chrono::Utc>::from(m)
                > info.started_at + chrono::Duration::seconds(2)
        })
        .unwrap_or(false)
}

/// One line per thing a restart would interrupt (empty: nothing).
pub(crate) fn activity_lines(
    a: Option<&kk_server::activity::Activity>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    let Some(a) = a else {
        return vec!["(no activity report: this KodoKuru predates it, or has just started)".into()];
    };
    let mut out = Vec::new();
    if a.updated
        .is_some_and(|u| now - u > chrono::Duration::seconds(90))
    {
        out.push(format!(
            "(activity report is {} min old)",
            (now - a.updated.unwrap()).num_minutes()
        ));
    }
    if a.locked {
        out.push(
            "KodoKuru is locked: log in to the web page so queued agent work can continue".into(),
        );
    }
    for g in &a.agents {
        let who = format!("{} in workspace “{}”", g.agent, g.workspace);
        out.push(match g.state.as_str() {
            "working" => format!("{who} is working (engine {})", g.engine),
            "queued" => format!("{who} is queued for engine {} ({})", g.engine, g.detail),
            "waiting_engine" => format!("{who} is waiting for engine {}: {}", g.engine, g.detail),
            "waiting_approval" if g.detail.is_empty() => {
                format!("{who} is waiting for your approval")
            }
            "waiting_approval" => format!("{who} is waiting for your approval: {}", g.detail),
            "locked" => format!("{who} is waiting for you to log in"),
            "paused" => format!("{who} is paused: {}", g.detail),
            other => format!("{who}: {other}"),
        });
    }
    if a.evals_running {
        out.push("an eval run is in progress (Settings → Evals)".into());
    }
    if a.vm_check_running {
        out.push("the VM check is running".into());
    }
    if a.claude_install {
        out.push("Claude Code is being installed".into());
    }
    out
}

fn print_activity(home: &kk_home::Home, info: &RunInfo) {
    let since = info.started_at.with_timezone(&chrono::Local);
    let up = chrono::Utc::now() - info.started_at;
    say!(
        "  Up:    since {} ({})",
        since.format("%a %H:%M"),
        if up.num_hours() >= 24 {
            format!("{} d", up.num_days())
        } else if up.num_hours() >= 1 {
            format!("{} h {} min", up.num_hours(), up.num_minutes() % 60)
        } else {
            format!("{} min", up.num_minutes())
        }
    );
    let lines = activity_lines(read_activity(&home.root).as_ref(), chrono::Utc::now());
    if lines.is_empty() {
        say!("\nNothing is in progress: no agent is working or waiting.");
    } else {
        say!("\nIn progress:");
        for l in lines {
            say!("  • {l}");
        }
    }
    if newer_build(info) {
        say!("\nA newer build is on disk than the one running: restart to use it.");
    }
}

fn print_hints() {
    let cmd = std::env::var("KODOKURU_LAUNCHER_CMD")
        .ok()
        .filter(|c| !c.is_empty());
    say!("");
    match cmd {
        Some(c) => {
            say!("To restart now (stops agent work and VMs cleanly, then starts again; agents carry on where they left off):");
            say!("  {c} --force-restart");
            say!("To update first (pulls and builds while KodoKuru keeps running), then restart:");
            say!("  {c} --update");
            say!("  {c} --force-restart");
            say!("Or both in one go:  {c} --update --force-restart");
        }
        None => {
            say!("To restart now (stops agent work and VMs cleanly, then starts again):  kodokuru restart");
            say!("To update first:  kodokuru update, then kodokuru restart");
        }
    }
}

fn tail_file(p: &Path, n: usize) -> String {
    let Ok(s) = std::fs::read_to_string(p) else {
        return String::new();
    };
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

pub fn logs(loc: &Locations, follow: bool, n: usize) -> Result<()> {
    let home = loc.open()?;
    let p = home.logs_dir().join("kodokuru.log");
    println!("{}", tail_file(&p, n));
    if !follow {
        return Ok(());
    }
    let mut f = std::fs::File::open(&p)?;
    f.seek(std::io::SeekFrom::End(0))?;
    let mut r = std::io::BufReader::new(f);
    let mut line = String::new();
    loop {
        line.clear();
        if r.read_line(&mut line)? == 0 {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        print!("{line}");
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use kk_server::activity::{Activity, AgentActivity};

    #[test]
    fn activity_is_described_in_plain_words() {
        let now = chrono::Utc::now();
        let ag = |state: &str, detail: &str| AgentActivity {
            workspace: "router-fw".into(),
            agent: "Agent".into(),
            state: state.into(),
            engine: "claude".into(),
            detail: detail.into(),
        };
        let a = Activity {
            updated: Some(now),
            locked: false,
            agents: vec![
                ag("working", ""),
                ag("waiting_approval", "Create VM dev"),
                ag(
                    "waiting_engine",
                    "Claude usage limit reached; continuing at Thu 15:00 UTC",
                ),
            ],
            evals_running: true,
            vm_check_running: false,
            claude_install: true,
        };
        let l = activity_lines(Some(&a), now);
        assert_eq!(
            l[0],
            "Agent in workspace “router-fw” is working (engine claude)"
        );
        assert_eq!(
            l[1],
            "Agent in workspace “router-fw” is waiting for your approval: Create VM dev"
        );
        assert!(l[2].contains("waiting for engine claude: Claude usage limit"));
        assert!(
            l.iter().any(|x| x.contains("eval run"))
                && l.iter()
                    .any(|x| x.contains("Claude Code is being installed"))
        );
        // Nothing going on: no lines.
        assert!(activity_lines(
            Some(&Activity {
                updated: Some(now),
                ..Default::default()
            }),
            now
        )
        .is_empty());
        // A stale report says so; a missing one too.
        let old = Activity {
            updated: Some(now - chrono::Duration::minutes(5)),
            ..Default::default()
        };
        assert!(activity_lines(Some(&old), now)[0].contains("5 min old"));
        assert!(activity_lines(None, now)[0].contains("no activity report"));
        let locked = Activity {
            updated: Some(now),
            locked: true,
            ..Default::default()
        };
        assert!(activity_lines(Some(&locked), now)[0].contains("locked"));
    }
}
