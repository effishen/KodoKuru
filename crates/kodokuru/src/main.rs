//! `kodokuru` — start, stop and inspect the KodoKuru engine.

mod daemon;
mod setup;
mod update;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use kk_home::Home;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "kodokuru", version, about = "A local LLM harness: one capable agent with skills, in isolated, portable workspaces")]
struct Cli {
    #[command(flatten)]
    loc: Locations,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Args, Clone)]
pub struct Locations {
    /// Home folder (settings, vault, workspaces). Default: $KODOKURU_HOME or ~/.local/share/kodokuru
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
    pub fn home_root(&self) -> PathBuf {
        self.home.clone().unwrap_or_else(kk_home::default_home_root)
    }
    pub fn cache_root(&self) -> PathBuf {
        self.cache.clone().unwrap_or_else(kk_home::default_cache_root)
    }
    pub fn open(&self) -> Result<Home> {
        Home::open(&self.home_root(), &self.cache_root())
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
    /// Address to bind (default from settings: 0.0.0.0)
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
    /// Start KodoKuru (in the background unless --foreground)
    Start(StartOpts),
    /// Stop the running KodoKuru (agent runs resume on next start)
    Stop,
    /// Stop, then start
    Restart(StartOpts),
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
    // Post-quantum-preferring TLS for everything this process does.
    kk_core::crypto::install();
    let cli = Cli::parse();
    let loc = cli.loc.clone();
    match cli.cmd.unwrap_or(Cmd::Start(StartOpts::default())) {
        Cmd::Start(o) => daemon::start(&loc, o),
        Cmd::Restart(o) => {
            daemon::stop(&loc)?;
            daemon::start(&loc, o)
        }
        Cmd::Stop => daemon::stop(&loc),
        Cmd::Status => daemon::status(&loc),
        Cmd::Logs { follow, lines } => daemon::logs(&loc, follow, lines),
        Cmd::Doctor { fix } => {
            let home = loc.open()?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(setup::doctor(&home, if fix { setup::Mode::Fix } else { setup::Mode::Report }))
        }
        Cmd::Update => {
            let home = loc.open()?;
            let rt = tokio::runtime::Runtime::new()?;
            match rt.block_on(update::check_and_install(&home.root, &home.settings.update_repo, true))? {
                update::Outcome::Updated(v) => println!("Updated to {v}. Restart KodoKuru to use it: kodokuru restart"),
                update::Outcome::UpToDate => println!("KodoKuru {} is up to date.", kk_core::VERSION),
                update::Outcome::Skipped(why) => println!("Update skipped: {why}"),
            }
            Ok(())
        }
        Cmd::Release(r) => release_cmd(r),
    }
    .context("kodokuru")
}

fn release_cmd(r: ReleaseCmd) -> Result<()> {
    use kk_core::release::{self, SigningKey};
    match r {
        ReleaseCmd::Keygen { id, out } => {
            anyhow::ensure!(!out.exists(), "{} already exists", out.display());
            let k = SigningKey::generate(&id)?;
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&out)?;
            f.write_all(k.to_private_json()?.as_bytes())?;
            println!("Private key written to {} (keep it secret, e.g. as the KODOKURU_RELEASE_KEY repository secret).", out.display());
            println!("Public key (add to assets/release-keys.json):");
            println!("{}", serde_json::to_string_pretty(&k.public())?);
            Ok(())
        }
        ReleaseCmd::Sign { key, version, out, files } => {
            anyhow::ensure!(!files.is_empty(), "give the release archives to sign");
            let k = SigningKey::from_private_json(&std::fs::read_to_string(&key)?)?;
            let m = release::manifest_for(&version, &files)?;
            let bytes = serde_json::to_vec_pretty(&m)?;
            let sig = k.sign(&bytes)?;
            std::fs::create_dir_all(&out)?;
            std::fs::write(out.join("release-manifest.json"), &bytes)?;
            std::fs::write(out.join("release-manifest.sig.json"), serde_json::to_vec_pretty(&sig)?)?;
            println!("Signed {} artifact(s) for {} with key {} (Ed25519 + ML-DSA-65).", m.artifacts.len(), m.version, k.id);
            Ok(())
        }
        ReleaseCmd::Verify { dir, public_key } => {
            let bytes = std::fs::read(dir.join("release-manifest.json"))?;
            let sig: release::Signature = serde_json::from_slice(&std::fs::read(dir.join("release-manifest.sig.json"))?)?;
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
            println!("Manifest for {} verified (Ed25519 + ML-DSA-65, key {}).", m.version, sig.key_id);
            Ok(())
        }
    }
}
