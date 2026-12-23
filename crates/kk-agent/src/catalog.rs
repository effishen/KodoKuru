//! Read the installed programs' own model pickers. No prompt, workspace,
//! credentials file, or model turn is needed for these control requests.
use crate::{claude, codex};
use anyhow::{ensure, Context, Result};
use kk_core::EngineConfig;
use kk_llm::ModelInfo;
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// A short-lived, bounded stdio session. Also used by the Codex usage meter.
pub(crate) struct Probe {
    child: tokio::process::Child,
    output: BufReader<tokio::io::Take<tokio::process::ChildStdout>>,
}

impl Probe {
    fn start(command: std::process::Command) -> Result<Self> {
        let mut child = tokio::process::Command::from(command)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .expect("piped output")
                .take(2 * 1024 * 1024),
        );
        Ok(Self { child, output })
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        self.child
            .stdin
            .as_mut()
            .expect("piped input")
            .write_all(format!("{message}\n").as_bytes())
            .await?;
        Ok(())
    }

    async fn next(&mut self) -> Result<Value> {
        let mut line = String::new();
        ensure!(
            self.output.read_line(&mut line).await? > 0,
            "program disconnected"
        );
        Ok(serde_json::from_str(&line)?)
    }

    pub(crate) async fn finish(mut self) {
        drop(self.child.stdin.take());
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
    }

    pub(crate) async fn codex(
        home: &Path,
        engine: &EngineConfig,
        key: Option<&str>,
    ) -> Result<Self> {
        let mut cmd = codex::plain_command(home, engine)?;
        cmd.args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "check_for_update_on_startup=false",
            "-c",
            "cli_auth_credentials_store=\"file\"",
            "-c",
            "analytics.enabled=false",
        ])
        .current_dir(codex::config_dir(home));
        if let Some(key) = key {
            cmd.env("CODEX_API_KEY", key);
        }
        let mut server = Self::start(cmd)?;
        server
            .call(
                1,
                "initialize",
                json!({"clientInfo":{"name":"kodokuru","version":env!("CARGO_PKG_VERSION")}}),
            )
            .await?;
        server
            .send(json!({"method":"initialized","params":{}}))
            .await?;
        Ok(server)
    }

    pub(crate) async fn call(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))
            .await?;
        loop {
            let mut reply = self.next().await?;
            if reply["id"] == id && reply.get("method").is_none() {
                ensure!(reply["result"].is_object(), "No Codex result");
                return Ok(reply["result"].take());
            }
        }
    }
}

pub async fn codex_models(
    home: &Path,
    engine: &EngineConfig,
    key: Option<&str>,
) -> Result<Vec<ModelInfo>> {
    let mut server = Probe::codex(home, engine, key).await?;
    let mut cursor = None;
    let mut seen = HashSet::new();
    let mut models = vec![];
    for id in 2..22 {
        let page = server
            .call(
                id,
                "model/list",
                json!({"limit":100,"includeHidden":false,"cursor":cursor}),
            )
            .await?;
        let rows = page["data"].as_array().context("missing Codex models")?;
        for row in rows {
            // Codex accepts the model slug, which can differ from the picker ID.
            let slug = row["model"].as_str().or_else(|| row["id"].as_str());
            if let Some(m) = slug.and_then(|id| ModelInfo::with_id(row, id)) {
                if seen.insert(m.id.clone()) {
                    models.push(m);
                }
            }
        }
        let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
            server.finish().await;
            return Ok(models);
        };
        ensure!(cursor.as_deref() != Some(next), "repeated cursor");
        cursor = Some(next.to_owned());
    }
    anyhow::bail!("too many Codex pages")
}

pub async fn claude_models(home: &Path, engine: &EngineConfig) -> Result<Vec<ModelInfo>> {
    let mut cmd = claude::plain_command(home, engine)?;
    cmd.current_dir(claude::config_dir(home))
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .args([
            "-p",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--safe-mode",
            "--restricted",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--tools",
            "",
            "--setting-sources",
            "",
            "--disable-slash-commands",
        ]);
    if !engine.base_url.is_empty() {
        cmd.env("ANTHROPIC_BASE_URL", &engine.base_url);
    }
    let mut cli = Probe::start(cmd)?;
    cli.send(
        json!({"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}),
    )
    .await?;
    loop {
        let event = cli.next().await?;
        let reply = &event["response"];
        if event["type"] == "control_response" && reply["request_id"] == "models" {
            let rows = reply["response"]["models"]
                .as_array()
                .context("missing Claude models")?;
            let mut models = vec![];
            let mut seen = HashSet::new();
            for row in rows {
                let Some(alias) = row["value"].as_str() else {
                    continue;
                };
                let is_default = alias == "default";
                let id = if is_default {
                    row["resolvedModel"].as_str().unwrap_or(alias)
                } else {
                    alias
                };
                if let Some(mut m) = ModelInfo::with_id(row, id) {
                    m.is_default |= is_default;
                    if seen.insert(m.id.clone()) {
                        models.push(m);
                    }
                }
            }
            cli.finish().await;
            return Ok(models);
        }
    }
}
