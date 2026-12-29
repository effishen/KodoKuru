//! Only an admin's direct instruction can produce a watch proposal.
//! A separate confirmation enables it for one workspace on this server.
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

pub(super) fn propose(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    question: &str,
) -> Option<String> {
    d.proposal = None;
    let words = question
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let words = format!(" {words} ");
    let asks = [
        " approve everything ",
        " approve all ",
        " approve any ",
        " approve every ",
        " approve anything ",
        " approve pending requests ",
        " approve outstanding requests ",
        " auto approve ",
    ]
    .iter()
    .any(|phrase| words.contains(phrase));
    if !asks {
        return None;
    }
    // Preserve the guard against arbitrary qualifications such as "only reads".
    let mut restricted = words.clone();
    let mut until_completion = false;
    for phrase in [
        "until completion",
        "until complete",
        "until completino",
        "until done",
        "until finished",
        "until it finishes",
        "until it completes",
        "until it s done",
        "until it s complete",
        "until it s finished",
        "until it is done",
        "until it is completed",
        "until the task ends",
        "until the task finishes",
        "until this task finishes",
        "until the current task finishes",
        "until the task is complete",
        "until the task is done",
        "until this task is done",
        "till completion",
        "this task only",
        "current task only",
        "only this task",
        "only the current task",
        "for this task",
        "for the current task",
        "this run only",
        "this job only",
    ] {
        let term = format!(" {phrase} ");
        if restricted.contains(&term) {
            until_completion = true;
            let suffix = format!(" {phrase} only ");
            if restricted.ends_with(&suffix) {
                restricted.truncate(restricted.len() - suffix.len() + 1);
            }
            restricted = restricted.replace(&term, " ");
        }
    }
    if [
        " don t ",
        " do not ",
        " never ",
        " stop ",
        " cancel ",
        " except ",
        " only ",
        " until ",
        " till ",
        " without ",
        " not ",
    ]
    .iter()
    .any(|phrase| restricted.contains(phrase))
    {
        return Some("I did not start a watch. Use Stop watch to end an active watch. A watch covers all approval requests in one workspace.".into());
    }
    let Ok(ids) = named_chats(list, question) else {
        return Some("Please specify one workspace by its chat ID. No watch started.".into());
    };
    let [target] = ids.as_slice() else {
        return Some("Name one workspace. For example, “Approve everything in Processing workspace”. No watch started.".into());
    };
    let w = crew.iter().find(|w| w.id() == target)?;
    if w.is_standing() || !w.armed_here() || w.is_eval() {
        return Some("Select a workspace for the approval watch.".into());
    }
    if d.watches
        .iter()
        .any(|a| a.target == *target && a.current(crew).is_some())
    {
        return Some(
            "That workspace already has an approval watch. Use Stop watch to end it.".into(),
        );
    }
    let task = w.current_task();
    if until_completion && task.is_none() {
        return Some(
            "There is no active task in that workspace. Ask again while a task is running.".into(),
        );
    }
    d.proposal = Some(Watch {
        id: hex::encode(rand::random::<[u8; 16]>()),
        target: target.clone(),
        name: w.name(),
        owner: w.owner(),
        created: w.created_at(),
        instance: *INSTANCE,
        until: Some(now() + 600),
        task,
        until_completion,
        approved: 0,
    });
    Some("Review the approval watch below. It starts only after you confirm.".into())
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
                    &rule.target,
                    format!("{} · Approved {tool} ({id}).", rule.name),
                );
            }
        }
        d.watches.push(rule);
    }
    changed
}
