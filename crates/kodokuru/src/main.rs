//! `kodokuru` — start, stop and inspect the KodoKuru engine.

mod daemon;
mod setup;
mod update;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use kk_home::Home;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "kodokuru",
    version,
    about = "A local LLM harness: one capable agent with skills, in isolated, portable workspaces"
)]
struct Cli {
    #[command(flatten)]
    loc: Locations,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Args, Clone)]
pub struct Locations {
    /// Home folder (settings, vault, workspaces). Default: $KODOKURU_HOME or ~/KodoKuruData
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// Cache folder (VM images, downloads). Default: $KODOKURU_CACHE or ~/.cache/kodokuru
    #[arg(long, global = true)]
    cache: Option<PathBuf>,
    /// Skip update checks (GitHub release for the binary; git pull in kodokuru.sh)
    #[arg(long, global = true)]
    pub no_update: bool,
    /// Skip prerequisite checks and installation (here and in kodokuru.sh)
    #[arg(long, global = true)]
    pub no_doctor: bool,
}

impl Locations {
    fn explicit_home(&self) -> Option<PathBuf> {
        self.home.clone().or_else(|| {
            std::env::var_os("KODOKURU_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
    }
    pub fn home_root(&self) -> Result<PathBuf> {
        if let Some(path) = self.explicit_home() {
            return Ok(path);
        }
        let target = kk_home::default_home_root();
        let old = kk_home::legacy_home_root();
        if old.join("kodokuru.toml").try_exists()? {
            if target.is_symlink() || target.try_exists()? {
                anyhow::bail!(
                    "Found {} and {}. Use --home DIR to choose one. No folders were combined.",
                    old.display(),
                    target.display()
                );
            }
            return Ok(old);
        }
        if target.is_symlink()
            || (target.try_exists()?
                && !target.join("kodokuru.toml").try_exists()?
                && !Self::empty_or_installed(&target)?)
        {
            anyhow::bail!(
                "Cannot initialise {}. Check the folder or choose another with --home DIR.",
                target.display()
            );
        }
        Ok(target)
    }

    // The launcher installs the executable before the first start. Do not
    // initialise an unrelated non-empty home, even if it contains releases.
    fn empty_or_installed(target: &std::path::Path) -> Result<bool> {
        let mut entries = std::fs::read_dir(target)?;
        let Some(first) = entries.next() else {
            return Ok(true);
        };
        let dir = first?;
        if dir.file_name() != "releases" || !dir.file_type()?.is_dir() || entries.next().is_some() {
            return Ok(false);
        }
        let binary = dir.path().join("kodokuru");
        Ok(binary.is_file()
            && !binary.is_symlink()
            && dir.path().join("SOURCE").is_file()
            && dir.path().join("VERSION").is_file()
            && std::env::current_exe()? == binary.canonicalize()?)
    }
    pub fn cache_root(&self) -> PathBuf {
        self.cache
            .clone()
            .unwrap_or_else(kk_home::default_cache_root)
    }
    pub fn open(&self) -> Result<Home> {
        Home::open(&self.home_root()?, &self.cache_root())
    }
}

#[derive(Args, Clone, Default)]
pub struct StartOpts {
    /// Stay in the foreground (development, or under systemd)
    #[arg(long)]
    foreground: bool,
    /// Port to listen on (overrides settings)
    #[arg(long)]
    port: Option<u16>,
    /// Address to bind (the dedicated kodokuru user defaults to loopback)
    #[arg(long)]
    bind: Option<String>,
    /// Serve plain HTTP (only behind a TLS reverse proxy or on localhost)
    #[arg(long)]
    no_tls: bool,
    /// Internal: this process is the detached server
    #[arg(long, hide = true)]
    detached_child: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Separate, local process for a confirmed update.
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    WebUpdateWorker { job: String },
    /// Start KodoKuru (in the background unless --foreground)
    Start(StartOpts),
    /// Send or receive monitoring data over a private, mutually authenticated link.
    Monitor {
        /// Connect to the receiver. Does not start the server or create a home.
        #[arg(long, conflicts_with = "listen", required_unless_present = "listen")]
        send: Option<std::net::SocketAddr>,
        /// Receive device reports for this installation on a private IP.
        #[arg(long, conflicts_with = "send", required_unless_present = "send")]
        listen: Option<std::net::SocketAddr>,
        /// Send a single reading and exit.
        #[arg(long, requires = "send")]
        once: bool,
        /// PEM certificate chain for this endpoint.
        #[arg(long)]
        cert: PathBuf,
        /// PEM private key for this endpoint.
        #[arg(long)]
        key: PathBuf,
        /// PEM CA used to authenticate the other endpoint.
        #[arg(long)]
        ca: PathBuf,
    },
    /// Stop the running KodoKuru (agent runs resume on next start)
    Stop,
    /// Stop, then start (says what it interrupts first)
    Restart(StartOpts),
    /// Internal: exit 0 if KodoKuru is running, 1 if not (for kodokuru.sh)
    #[command(hide = true)]
    Running,
    /// Show whether KodoKuru is running and where
    Status,
    /// Show the log
    Logs {
        /// Keep following the log
        #[arg(short, long)]
        follow: bool,
        /// Lines to show
        #[arg(short = 'n', long, default_value_t = 60)]
        lines: usize,
    },
    /// Check (and with --fix, install) prerequisites for VM environments
    Doctor {
        #[arg(long)]
        fix: bool,
    },
    /// Check for and install a newer release now
    Update,
    /// Release signing (for maintainers): keys, signing, verification
    #[command(subcommand)]
    Release(ReleaseCmd),
    /// Claude Code engine: sign in with your Claude subscription, check, sign out
    #[command(subcommand)]
    Claude(ClaudeCmd),
    /// Internal: relays Claude Code's MCP connection to KodoKuru
    #[command(hide = true)]
    McpBridge { socket: PathBuf },
}

#[derive(Subcommand)]
enum ClaudeCmd {
    /// Sign in to Claude Code with your Claude subscription (Anthropic's own
    /// sign-in flow; KodoKuru never sees your credentials)
    Login {
        /// Sign in with an Anthropic Console account (API billing) instead
        #[arg(long)]
        console: bool,
    },
    /// Show whether Claude Code is signed in
    Status,
    /// Sign Claude Code out
    Logout,
}

#[derive(Subcommand)]
enum ReleaseCmd {
    /// Create a release-signing key pair (Ed25519 + ML-DSA-65). Keep the
    /// private file secret; add the printed public key to assets/release-keys.json.
    Keygen {
        #[arg(long)]
        id: String,
        /// Private key file to write (created with mode 0600)
        #[arg(long)]
        out: PathBuf,
    },
    /// Write release-manifest.json and its signature for the given archives
    Sign {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        version: String,
        #[arg(long, default_value = ".")]
        out: PathBuf,
        files: Vec<PathBuf>,
    },
    /// Verify a signed manifest (and the archives next to it) against the
    /// keys built into this binary, or a given public key file
    Verify {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// Public key JSON (as printed by keygen) to trust in addition
        #[arg(long)]
        public_key: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    kk_agent::remote::run_askpass();
    // Post-quantum-preferring TLS for everything this process does.
    kk_core::crypto::install();
    let cli = Cli::parse();
    let loc = cli.loc.clone();
    match cli.cmd.unwrap_or(Cmd::Start(StartOpts::default())) {
        #[cfg(target_os = "linux")]
        Cmd::WebUpdateWorker { job } => {
            kk_server::web_update::worker(&loc.home_root()?, &loc.cache_root(), &job)
        }
        Cmd::Start(o) => daemon::start(&loc, o),
        Cmd::Restart(o) => daemon::restart(&loc, o),
        Cmd::Running => std::process::exit(if daemon::is_running(&loc)? { 0 } else { 1 }),
        Cmd::Monitor {
            send,
            listen,
            once,
            cert,
            key,
            ca,
        } => {
            use kk_server::monitor_link;
            let identity = monitor_link::identity(
                &cert.canonicalize()?,
                &key.canonicalize()?,
                &ca.canonicalize()?,
            )?;
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            if let Some(addr) = send {
                rt.block_on(monitor_link::send(addr, identity, once))
            } else {
                let root = loc.home_root()?.canonicalize()?;
                // A receiver can outlive the daemon. Hold a shared directory
                // lock so an interactive move cannot strand its database.
                let guard = std::fs::File::open(&root)?;
                guard
                    .try_lock_shared()
                    .context("The data home is moving. Try again after the move.")?;
                rt.block_on(monitor_link::receive(
                    root,
                    kk_home::machine_id(&loc.cache_root()),
                    listen.context("Missing listener")?,
                    identity,
                ))
            }
        }
        Cmd::Stop => daemon::stop(&loc),
        Cmd::Status => daemon::status(&loc),
        Cmd::Logs { follow, lines } => daemon::logs(&loc, follow, lines),
        Cmd::Doctor { fix } => {
            let home = loc.open()?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(setup::doctor(
                &home,
                if fix {
                    setup::Mode::Fix
                } else {
                    setup::Mode::Report
                },
            ))
        }
        Cmd::Update => {
            let home = loc.open()?;
            let rt = tokio::runtime::Runtime::new()?;
            match rt.block_on(update::check_and_install(
                &home.root,
                &home.settings.update_repo,
                true,
                true,
            ))? {
                update::Outcome::Updated(v) => {
                    println!("Updated to {v}. Restart KodoKuru to use it: kodokuru restart")
                }
                update::Outcome::Available(v) => println!("KodoKuru {v} is available."),
                update::Outcome::UpToDate => {
                    println!("KodoKuru {} is up to date.", kk_core::VERSION)
                }
                update::Outcome::Skipped(why) => println!("Update skipped: {why}"),
            }
            Ok(())
        }
        Cmd::Release(r) => release_cmd(r),
        Cmd::Claude(c) => claude_cmd(&loc, c),
        Cmd::McpBridge { socket } => mcp_bridge(&socket),
    }
    .context("kodokuru")
}

/// The first Claude Code engine in engines.toml (for its `command`), or the
/// defaults.
fn claude_engine(home: &Home) -> kk_core::EngineConfig {
    home.load_engines()
        .ok()
        .and_then(|f| {
            f.engines
                .into_iter()
                .find(|e| e.backend == kk_core::EngineBackend::ClaudeCode)
        })
        .unwrap_or_else(|| {
            toml::from_str("id = \"claude\"\nbackend = \"claude_code\"").expect("default engine")
        })
}

fn claude_cmd(loc: &Locations, c: ClaudeCmd) -> Result<()> {
    let home = loc.open()?;
    let engine = claude_engine(&home);
    let run = |args: &[&str]| -> Result<()> {
        let status = kk_agent::claude::plain_command(&home.root, &engine)?
            .args(args)
            .status()?;
        anyhow::ensure!(status.success(), "claude {} failed", args.join(" "));
        Ok(())
    };
    match c {
        ClaudeCmd::Login { console } => {
            println!(
                "Signing Claude Code in for KodoKuru (settings in {}).",
                kk_agent::claude::config_dir(&home.root).display()
            );
            println!("Follow Anthropic's sign-in below; on a machine without a browser, open the link it prints on any device.\n");
            run(&[
                "auth",
                "login",
                if console { "--console" } else { "--claudeai" },
            ])?;
            println!("\nDone. Choose a Claude Code engine for a workspace in Settings (engine with backend = \"claude_code\").");
            Ok(())
        }
        ClaudeCmd::Logout => run(&["auth", "logout"]),
        ClaudeCmd::Status => {
            let rt = tokio::runtime::Runtime::new()?;
            let v = rt.block_on(kk_agent::claude::auth_status(&home.root, &engine, false))?;
            println!("{}", serde_json::to_string_pretty(&v)?);
            Ok(())
        }
    }
}

/// Claude Code's MCP server for KodoKuru: relays stdin/stdout to the
/// daemon's socket after sending this run's token (from the environment
/// Claude Code gives it). Nothing is interpreted here.
fn mcp_bridge(socket: &std::path::Path) -> Result<()> {
    use std::io::{Read, Write};
    let token = std::env::var("KODOKURU_MCP_TOKEN").context("KODOKURU_MCP_TOKEN is not set")?;
    let mut sock = std::os::unix::net::UnixStream::connect(socket)
        .with_context(|| format!("connecting to {}", socket.display()))?;
    sock.write_all(format!("{{\"token\":\"{}\"}}\n", token.trim()).as_bytes())?;
    let mut to_sock = sock.try_clone()?;
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 65536];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if to_sock.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = to_sock.shutdown(std::net::Shutdown::Write);
    });
    let mut stdout = std::io::stdout().lock();
    let mut buf = [0u8; 65536];
    loop {
        match sock.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                stdout.write_all(&buf[..n])?;
                stdout.flush()?;
            }
        }
    }
    Ok(())
}

fn release_cmd(r: ReleaseCmd) -> Result<()> {
    use kk_core::release::{self, SigningKey};
    match r {
        ReleaseCmd::Keygen { id, out } => {
            anyhow::ensure!(!out.exists(), "{} already exists", out.display());
            let k = SigningKey::generate(&id)?;
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&out)?;
            f.write_all(k.to_private_json()?.as_bytes())?;
            println!("Private key written to {} (keep it secret, e.g. as the KODOKURU_RELEASE_KEY repository secret).", out.display());
            println!("Public key (add to assets/release-keys.json):");
            println!("{}", serde_json::to_string_pretty(&k.public())?);
            Ok(())
        }
        ReleaseCmd::Sign {
            key,
            version,
            out,
            files,
        } => {
            anyhow::ensure!(!files.is_empty(), "give the release archives to sign");
            let k = SigningKey::from_private_json(&std::fs::read_to_string(&key)?)?;
            let m = release::manifest_for(&version, &files)?;
            let bytes = serde_json::to_vec_pretty(&m)?;
            let sig = k.sign(&bytes)?;
            std::fs::create_dir_all(&out)?;
            std::fs::write(out.join("release-manifest.json"), &bytes)?;
            std::fs::write(
                out.join("release-manifest.sig.json"),
                serde_json::to_vec_pretty(&sig)?,
            )?;
            println!(
                "Signed {} artifact(s) for {} with key {} (Ed25519 + ML-DSA-65).",
                m.artifacts.len(),
                m.version,
                k.id
            );
            Ok(())
        }
        ReleaseCmd::Verify { dir, public_key } => {
            let bytes = std::fs::read(dir.join("release-manifest.json"))?;
            let sig: release::Signature =
                serde_json::from_slice(&std::fs::read(dir.join("release-manifest.sig.json"))?)?;
            let mut trusted = release::builtin_keys();
            if let Some(p) = public_key {
                trusted.push(serde_json::from_str(&std::fs::read_to_string(p)?)?);
            }
            let m = release::verify(&bytes, &sig, &trusted, &[])?;
            for a in &m.artifacts {
                let p = dir.join(&a.name);
                if p.exists() {
                    release::check_artifact(&m, &a.name, &std::fs::read(&p)?)?;
                    println!("ok  {} ({} bytes)", a.name, a.size);
                } else {
                    println!("--  {} (not present here)", a.name);
                }
            }
            println!(
                "Manifest for {} verified (Ed25519 + ML-DSA-65, key {}).",
                m.version, sig.key_id
            );
            Ok(())
        }
    }
}
