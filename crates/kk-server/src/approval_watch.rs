//! Approval watches are scoped to one administrator and workspace.
//! A direct instruction or a confirmed legacy proposal can start one.
use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct Watch {
    id: String,
    target: String,
    name: String,
    owner: String,
    created: kk_core::Timestamp,
    instance: u64,
    until: Option<i64>,
    #[serde(default)]
    task: Option<u64>,
    #[serde(default)]
    until_completion: bool,
    approved: u32,
}

impl Watch {
    pub(super) fn current<'a>(&self, crew: &'a Crew) -> Option<&'a Arc<Workspace>> {
        if self.instance != *INSTANCE
            || self.until.is_some_and(|t| t <= now())
            || (self.until.is_none() && !self.until_completion)
            || (self.until_completion && self.task.is_none())
        {
            return None;
        }
        crew.iter().find(|w| {
            w.id() == self.target
                && w.name() == self.name
                && w.owner() == self.owner
                && w.created_at() == self.created
                && w.armed_here()
                && !w.is_standing()
                && !w.is_eval()
                && self.task.is_none_or(|id| w.current_task() == Some(id))
        })
    }

    pub(super) fn view(&self) -> Value {
        json!({"id":self.id,"name":self.name,"target":self.target,"until":self.until,
            "can_finish":self.task.is_some(),"until_completion":self.until_completion,"approved":self.approved})
    }
}

pub(super) fn begin(
    d: &mut Desk,
    crew: &Crew,
    w: &Arc<Workspace>,
    task: Option<u64>,
    minutes: Option<i64>,
    proposal: bool,
) -> Result<String> {
    ensure!(
        w.armed_here() && !w.is_standing() && !w.is_eval(),
        "Choose an active workspace for approvals."
    );
    ensure!(
        !d.watches
            .iter()
            .any(|a| a.target == w.id() && a.current(crew).is_some()),
        "This workspace already has an approval watch."
    );
    ensure!(
        w.current_task() == task,
        "The task changed. Please ask again."
    );
    let until_completion = minutes.is_none();
    ensure!(
        !until_completion || task.is_some(),
        "There is no active task in that workspace."
    );
    let rule = Watch {
        id: hex::encode(rand::random::<[u8; 16]>()),
        target: w.id().to_string(),
        name: w.name(),
        owner: w.owner(),
        created: w.created_at(),
        instance: *INSTANCE,
        until: if proposal {
            Some(now() + 600)
        } else {
            minutes.map(|m| now() + 60 * m)
        },
        task: if proposal || until_completion {
            task
        } else {
            None
        },
        until_completion,
        approved: 0,
    };
    if proposal {
        d.proposal = Some(rule);
        return Ok("I prepared a watch. No watch has started.".into());
    }
    let duration = minutes
        .map(|m| format!("for {m} minutes, including later tasks"))
        .unwrap_or_else(|| "until the current task ends".into());
    let answer = format!(
        "I will approve all requests in {} {duration}. Say “stop the watch” to end it early.",
        rule.name
    );
    alert(d, AlertKind::Watch, w.id(), answer.clone());
    d.watches.push(rule);
    Ok(answer)
}

pub(super) fn stop_for(d: &mut Desk, target: &str) -> Result<String> {
    let i = d
        .watches
        .iter()
        .position(|r| r.target == target)
        .context("No watch is active there.")?;
    let rule = d.watches.remove(i);
    let answer = format!("I stopped the approval watch for {}.", rule.name);
    alert(d, AlertKind::Watch, target, answer.clone());
    Ok(answer)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    id: String,
    minutes: Option<i64>,
    #[serde(default)]
    until_completion: bool,
}

pub(super) async fn start(
    State(st): State<AppState>,
    Admin(a): Admin,
    Json(req): Json<Confirm>,
) -> R {
    let uid = a.user.id;
    let _ = change(&st, uid.clone(), move |d, crew, _| {
        let mut rule = d.proposal.take().context("Ask for a new approval watch.")?;
        ensure!(
            req.id == rule.id && rule.current(crew).is_some() && d.pending.is_none(),
            "Review a new approval watch."
        );
        let duration = match (req.until_completion, req.minutes) {
            (true, None) => {
                ensure!(rule.task.is_some(), "Ask again while the task is running.");
                rule.until_completion = true;
                rule.until = None;
                "until the current task ends".to_string()
            }
            (false, Some(minutes @ (15 | 60 | 240))) if !rule.until_completion => {
                rule.task = None;
                rule.until = Some(now() + minutes * 60);
                format!("for {minutes} minutes")
            }
            _ => anyhow::bail!("Check the watch duration."),
        };
        alert(
            d,
            AlertKind::Watch,
            &rule.target,
            format!("Started an approval watch for {} {duration}.", rule.name),
        );
        d.watches.push(rule);
        Ok(())
    })
    .await?;
    // Persist the authorization before resolving any cards.
    change(&st, uid.clone(), move |d, crew, rt| {
        process(d, crew, &uid, rt);
        Ok(())
    })
    .await
}

pub(super) async fn stop(State(st): State<AppState>, Admin(a): Admin, Path(id): Path<String>) -> R {
    change(&st, a.user.id, move |d, _, _| {
        if d.proposal.as_ref().is_some_and(|p| p.id == id) {
            d.proposal = None;
        } else if let Some(i) = d.watches.iter().position(|r| r.id == id) {
            let r = d.watches.remove(i);
            alert(
                d,
                AlertKind::Watch,
                &r.target,
                format!("Stopped the approval watch for {}.", r.name),
            );
        }
        Ok(())
    })
    .await
}

pub(super) fn process(d: &mut Desk, crew: &Crew, uid: &str, rt: &Runtime) -> bool {
    let mut changed = false;
    if d.proposal
        .as_ref()
        .is_some_and(|p| p.current(crew).is_none())
    {
        d.proposal = None;
        changed = true;
    }
    for mut rule in std::mem::take(&mut d.watches) {
        let Some(w) = rule.current(crew) else {
            alert(
                d,
                AlertKind::Watch,
                &rule.target,
                format!("The approval watch for {} ended.", rule.name),
            );
            changed = true;
            continue;
        };
        for card in w.pending_approvals() {
            if rule.until.is_some_and(|t| now() >= t) || !rt.user(uid).is_some_and(|u| u.is_admin())
            {
                break;
            }
            let Some(id) = card["approval_id"].as_str() else {
                continue;
            };
            let note = format!(
                "KuruCho approved this request for admin {uid} under watch {}.",
                rule.id
            );
            let decision = match rule.task {
                Some(task) => w.approve_for_task(id, task, &note),
                None => w.resolve_approval(id, true, &note, None),
            };
            if decision.is_ok() {
                changed = true;
                rule.approved = rule.approved.saturating_add(1);
                let tool = card["tool"].as_str().unwrap_or("request");
                alert(
                    d,
                    AlertKind::ApprovalHandled,
                    &rule.target,
                    format!("{} · KuruCho approved {tool} ({id}).", rule.name),
                );
            }
        }
        d.watches.push(rule);
    }
    changed
}
