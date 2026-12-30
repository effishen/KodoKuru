//! Notification filters apply to the administrator's view. Capture each event
//! even while its type is hidden so the user can restore the original history.
use super::*;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AlertKind {
    ApprovalRequest,
    ApprovalHandled,
    NeedsInput,
    Error,
    Interrupted,
    CheckProblem,
    PausedOrStopped,
    Inactivity,
    AgentReply,
    Watch,
    TaskSent,
    TaskBlocked,
    #[default]
    Older,
}

impl AlertKind {
    pub(super) fn source(self) -> AlertSource {
        match self {
            Self::Watch | Self::TaskSent | Self::TaskBlocked => AlertSource::KuruCho,
            _ => AlertSource::Workspace,
        }
    }

    pub(super) fn read_on_open(self) -> bool {
        matches!(
            self,
            Self::AgentReply | Self::ApprovalHandled | Self::Watch | Self::TaskSent
        )
    }

    pub(super) fn from_signal(s: &Signal, known: bool) -> Option<Self> {
        if s.quiet {
            return Some(Self::Inactivity);
        }
        match s.state {
            "error" | "unavailable" => Some(Self::Error),
            "interrupted" => Some(Self::Interrupted),
            "needs input" => Some(Self::NeedsInput),
            "failed check" | "inconclusive" | "check unavailable" => Some(Self::CheckProblem),
            "stopped" | "paused" if known => Some(Self::PausedOrStopped),
            // Ordinary workspace replies use the per-user unread marker.
            "verified" | "replied" if known && s.agent => Some(Self::AgentReply),
            _ => None,
        }
    }

    // Only older records lack a type. Keep the original source, ID and read flag.
    pub(super) fn legacy(item: &Alert) -> Self {
        let text = item.text.as_str();
        if item.source == AlertSource::KuruCho {
            if [
                "I will approve all requests in ",
                "I stopped the approval watch for ",
                "Started an approval watch for ",
                "Stopped the approval watch for ",
                "The approval watch for ",
            ]
            .iter()
            .any(|prefix| text.starts_with(prefix))
            {
                return Self::Watch;
            }
            return match text.rsplit_once(" · ") {
                Some((_, "Sent to the main agent")) => Self::TaskSent,
                Some(_) => Self::TaskBlocked,
                None => Self::Older,
            };
        }
        if text.ends_with(" requested approval.") {
            return Self::ApprovalRequest;
        }
        if text.ends_with(" minutes.") && text.contains(" has had no recorded activity for ") {
            return Self::Inactivity;
        }
        let mut summary = text.trim_end_matches('.');
        if summary.ends_with(" checklist items open") {
            if let Some((head, _)) = summary.rsplit_once(" · ") {
                summary = head;
            }
        }
        let Some((_, status)) = summary.rsplit_once(" · ") else {
            return Self::Older;
        };
        match status {
            "waiting for your approval" => Self::ApprovalRequest,
            s if s.starts_with("KuruCho approved ") || s.starts_with("Approved ") => {
                Self::ApprovalHandled
            }
            "needs input" => Self::NeedsInput,
            "error" | "unavailable" => Self::Error,
            "interrupted, no final reply" => Self::Interrupted,
            "failed check" | "inconclusive" | "check unavailable" => Self::CheckProblem,
            "paused" | "stopped" => Self::PausedOrStopped,
            "replied, completion is unverified"
            | "the latest request passed verification"
            | "the latest request passed its own check"
            | "a reviewer passed the latest request" => Self::AgentReply,
            _ => Self::Older,
        }
    }
}

impl Desk {
    pub(super) fn trim_read_history(&mut self) {
        // Only sync_approvals can remove a live request. Otherwise the next
        // refresh would recreate a request that the user already read.
        let history = |item: &Alert| item.read && item.kind != AlertKind::ApprovalRequest;
        let mut excess = self
            .alerts
            .iter()
            .filter(|a| history(a))
            .count()
            .saturating_sub(100);
        self.alerts.retain(|item| {
            if excess > 0 && history(item) {
                excess -= 1;
                return false;
            }
            true
        });
    }

    pub(super) fn resolve_reminders(&mut self, s: &Signal, new_request: bool) {
        if s.state == "unavailable" {
            return;
        }
        for item in &mut self.alerts {
            if !item.read && item.workspace() == Some(&s.id) {
                item.read = match item.kind {
                    AlertKind::NeedsInput => new_request,
                    AlertKind::Inactivity => new_request || !s.quiet,
                    AlertKind::PausedOrStopped | AlertKind::Interrupted => {
                        new_request
                            || matches!(s.state, "working" | "queued" | "verified" | "replied")
                    }
                    _ => false,
                };
            }
        }
    }

    // A status transition cannot distinguish simultaneous requests. Keep one
    // notice per live card, even if its type is temporarily hidden.
    pub(super) fn sync_approvals(&mut self, crew: &Crew) -> bool {
        let mut pending = BTreeMap::new();
        for w in crew {
            for card in w.pending_approvals() {
                if let Some(id) = card["approval_id"].as_str() {
                    let tool = card["tool"].as_str().unwrap_or("request");
                    pending.insert(
                        (w.id().to_string(), id.to_string()),
                        format!("{} requested approval for {tool} ({id}).", w.name()),
                    );
                }
            }
        }
        let before = self.alerts.len();
        self.alerts.retain(|a| {
            if a.kind != AlertKind::ApprovalRequest {
                return true;
            }
            // Replace older unscoped requests with the current cards.
            a.approval_id
                .as_ref()
                .is_some_and(|id| pending.remove(&(a.target.clone(), id.clone())).is_some())
        });
        let changed = before != self.alerts.len() || !pending.is_empty();
        for ((target, id), message) in pending {
            alert(self, AlertKind::ApprovalRequest, &target, message).approval_id = Some(id);
        }
        changed
    }

    pub(super) fn visible_alerts(&self) -> impl Iterator<Item = &Alert> {
        self.alerts
            .iter()
            .filter(|item| !self.hidden_alerts.contains(&item.kind))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    kinds: std::collections::BTreeSet<AlertKind>,
    visible: bool,
}

pub(super) async fn update(
    State(st): State<AppState>,
    Admin(a): Admin,
    Json(selection): Json<Selection>,
) -> R {
    if selection.kinds.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Choose a notification type."));
    }
    // Change only the selected types. Leave active requests and approval watches alone.
    let _ = change(&st, a.user.id.clone(), move |d, _, _| {
        for kind in selection.kinds {
            if selection.visible {
                d.hidden_alerts.remove(&kind);
            } else {
                d.hidden_alerts.insert(kind);
            }
        }
        Ok(())
    })
    .await?;
    badge(State(st), Admin(a)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use AlertKind::*;

    #[test]
    fn upgrade_keeps_existing_notice_types_and_read_flags() {
        for (source, text, expected) in [
            ("Workspace", "Test requested approval.", ApprovalRequest),
            (
                "Workspace",
                "Test · KuruCho approved request x.",
                ApprovalHandled,
            ),
            (
                "Workspace",
                "Test · interrupted, no final reply · 1 of 4 checklist items open.",
                Interrupted,
            ),
            ("Workspace", "Test · failed check.", CheckProblem),
            ("Workspace", "Test · needs input.", NeedsInput),
            (
                "Workspace",
                "Test has had no recorded activity for 15 minutes.",
                Inactivity,
            ),
            (
                "Workspace",
                "Test · the latest request passed verification.",
                AgentReply,
            ),
            ("KuruCho", "I stopped the approval watch for Test.", Watch),
            ("KuruCho", "Test · Sent to the main agent", TaskSent),
            ("KuruCho", "Test · The target request changed.", TaskBlocked),
            ("Workspace", "An older record", Older),
        ] {
            let item: Alert = serde_json::from_value(
                json!({"source":source,"at":123,"target":"w","text":text,"read":true}),
            )
            .unwrap();
            assert_eq!(AlertKind::legacy(&item), expected);
            assert!(item.read);
        }
    }

    #[test]
    fn history_limit_preserves_the_read_state_of_open_requests() {
        let mut desk = Desk::default();
        let request = alert(&mut desk, ApprovalRequest, "w", "Approval".into());
        request.approval_id = Some("pending".into());
        request.read = true;
        for _ in 0..101 {
            alert(&mut desk, AgentReply, "w", "Done".into()).read = true;
        }
        desk.trim_read_history();
        assert_eq!(desk.alerts[0].approval_id.as_deref(), Some("pending"));
        assert!(desk.alerts[0].read);
        assert_eq!(desk.alerts.len(), 101);
    }

    #[test]
    fn status_changes_produce_the_correct_types_without_duplicate_replies() {
        let mut signal = Signal {
            id: "w".into(),
            name: "Work".into(),
            agent: false,
            state: "idle",
            check_method: None,
            request: 1,
            last: 1,
            open: 0,
            total: 0,
            approvals: 0,
            quiet: false,
            revision: 1,
        };
        for (state, kind) in [
            ("error", Error),
            ("unavailable", Error),
            ("needs input", NeedsInput),
            ("inconclusive", CheckProblem),
            ("failed check", CheckProblem),
            ("check unavailable", CheckProblem),
            ("interrupted", Interrupted),
            ("paused", PausedOrStopped),
            ("stopped", PausedOrStopped),
        ] {
            signal.state = state;
            assert_eq!(AlertKind::from_signal(&signal, true), Some(kind));
        }
        signal.state = "working";
        signal.quiet = true;
        assert_eq!(AlertKind::from_signal(&signal, true), Some(Inactivity));
        signal.quiet = false;
        signal.state = "verified";
        assert_eq!(AlertKind::from_signal(&signal, true), None);
        let mut desk = Desk::default();
        signal.state = "needs input";
        watch(&mut desk, std::slice::from_ref(&signal));
        Seen::Chat {
            completed_through: u64::MAX,
        }
        .apply(&mut desk, Some("w"));
        assert!(!desk.alerts[0].read);
        signal.request += 1;
        signal.state = "working";
        signal.quiet = true;
        watch(&mut desk, std::slice::from_ref(&signal));
        assert!(desk.alerts[0].read);
        assert!(!desk.alerts[1].read);
        signal.quiet = false;
        watch(&mut desk, std::slice::from_ref(&signal));
        assert!(desk.alerts[1].read);
        signal.state = "verified";
        signal.agent = true;
        assert_eq!(AlertKind::from_signal(&signal, true), Some(AgentReply));
        assert_eq!(AlertKind::from_signal(&signal, false), None);
    }
}
