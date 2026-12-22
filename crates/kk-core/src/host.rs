//! Fixed local host protocol. There is no command, argument, filename,
//! package name, unit name, credential or remote target in a request.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Dependencies,
    VmDependencies,
    UpdateTailscale,
    SecurityUpdates,
    RestartNginx,
    RestartTailscale,
}

impl Action {
    pub const ALL: [Action; 6] = [
        Self::Dependencies,
        Self::VmDependencies,
        Self::UpdateTailscale,
        Self::SecurityUpdates,
        Self::RestartNginx,
        Self::RestartTailscale,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Dependencies => "dependencies",
            Self::VmDependencies => "vm-dependencies",
            Self::UpdateTailscale => "update-tailscale",
            Self::SecurityUpdates => "security-updates",
            Self::RestartNginx => "restart-nginx",
            Self::RestartTailscale => "restart-tailscale",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Dependencies => "Install missing KodoKuru build packages",
            Self::VmDependencies => "Install missing VM packages",
            Self::UpdateTailscale => "Update the installed Tailscale package",
            Self::SecurityUpdates => "Apply Ubuntu security updates",
            Self::RestartNginx => "Restart nginx.service",
            Self::RestartTailscale => "Restart tailscaled.service",
        }
    }
    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == key)
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Running,
    Succeeded,
    Failed,
    Rejected,
    Expired,
    Unknown,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub id: String,
    pub action: Action,
    pub state: Phase,
    pub expires_in: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub last_heartbeat_seconds: Option<u64>,
    pub ticket: Option<Ticket>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub failed_ssh: Option<u32>,
    pub failed_sudo: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status {},
    Pulse {},
    Disable {},
    Counts {},
    Request { action: Action },
    Claim { id: String, action: Action },
    Reject { id: String },
    Finish { id: String, success: bool },
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Status(Status),
    Counts(Counts),
    Ok,
    Denied,
    Busy,
    Obsolete,
}

pub const MAX_PACKET: u64 = 1024;
pub const HEARTBEAT_LIMIT: u64 = 90;
pub const APPROVAL_WINDOW: u64 = 600;
