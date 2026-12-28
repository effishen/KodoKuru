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
    until: i64,
    approved: u32,
}

impl Watch {
    pub(super) fn current<'a>(&self, crew: &'a Crew) -> Option<&'a Arc<Workspace>> {
        if self.instance != *INSTANCE || self.until <= now() {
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
        })
    }

    pub(super) fn view(&self) -> Value {
        json!({"id":self.id,"name":self.name,"target":self.target,"until":self.until,"approved":self.approved})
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
    if [
        " don t ",
        " do not ",
        " never ",
        " stop ",
        " cancel ",
        " except ",
        " only ",
        " without ",
        " not ",
    ]
    .iter()
    .any(|phrase| words.contains(phrase))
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
    d.proposal = Some(Watch {
        id: hex::encode(rand::random::<[u8; 16]>()),
        target: target.clone(),
        name: w.name(),
        owner: w.owner(),
        created: w.created_at(),
        instance: *INSTANCE,
        until: now() + 600,
        approved: 0,
    });
    Some("Review the approval watch below. It starts only after you confirm.".into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Confirm {
    id: String,
    minutes: i64,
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
            req.id == rule.id
                && matches!(req.minutes, 15 | 60 | 240)
                && rule.current(crew).is_some()
                && d.pending.is_none(),
            "Review a new approval watch."
        );
        rule.until = now() + req.minutes * 60;
        alert(
            d,
            &rule.target,
            format!(
                "Started an approval watch for {} for {} minutes.",
                rule.name, req.minutes
            ),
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
            if now() >= rule.until || !rt.user(uid).is_some_and(|u| u.is_admin()) {
                break;
            }
            let Some(id) = card["approval_id"].as_str() else {
                continue;
            };
            let note = format!(
                "KuruCho approved this request for admin {uid} under watch {}.",
                rule.id
            );
            if w.resolve_approval(id, true, &note, None).is_ok() {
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
