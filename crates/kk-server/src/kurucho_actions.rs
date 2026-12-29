//! Resolve the administrator's own words. Never interpret a model response,
//! a workspace record or a tool result as a grant of approval authority.
use super::*;

#[derive(Serialize, Deserialize)]
enum Intent {
    One,
    Pending,
    Everything,
    Watch(Option<i64>),
    Stop,
    Task(String),
}

#[derive(Serialize, Deserialize)]
struct Choice {
    id: String,
    owner: String,
    created: kk_core::Timestamp,
    task: Option<u64>,
    name: String,
    request: i64,
    cards: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Clarification {
    intent: Intent,
    at: i64,
    instance: u64,
    choices: Vec<Choice>,
}

fn words(q: &str) -> String {
    q.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn subject(d: &Desk, list: &[Signal]) -> Option<String> {
    let turn = d.chat.last()?;
    if now() - turn.at > 600 {
        return None;
    }
    if let [s] = turn.sources.as_slice() {
        return Some(s.id.clone());
    }
    if let [draft] = turn.drafts.as_slice() {
        return Some(draft.plan.target.clone());
    }
    let ids = named_chats(list, &turn.question).ok()?;
    match ids.as_slice() {
        [id] => Some(id.clone()),
        _ => None,
    }
}

fn strip_request(q: &str) -> &str {
    let mut q = q;
    for prefix in [
        "ok ",
        "okay ",
        "kurucho ",
        "please ",
        "can you ",
        "can u ",
        "could you ",
        "would you ",
        "will you ",
        "i want you to ",
        "i need you to ",
        "just ",
        "please ",
        "pls ",
    ] {
        q = q.strip_prefix(prefix).unwrap_or(q);
    }
    q.trim_end_matches(" please").trim_end_matches(" thanks")
}

fn approval(q: &str, target: Option<&Signal>) -> Result<Option<Intent>> {
    let mut s = format!(" {} ", words(q));
    if ![" approve ", " approving ", " watch ", " approvals "]
        .iter()
        .any(|x| s.contains(x))
    {
        return Ok(None);
    }
    if let Some(t) = target {
        for label in [&t.name, &t.id] {
            s = s.replace(&format!(" {} ", words(label)), " @ ");
        }
    }
    for phrase in [
        " in the @ workspace ",
        " in @ workspace ",
        " in workspace @ ",
        " for workspace @ ",
        " for the @ workspace ",
        " for @ workspace ",
        " from @ ",
        " on @ ",
        " in @ ",
        " for @ ",
        " @ workspace ",
        " @ ",
    ] {
        s = s.replace(phrase, " ");
    }
    for phrase in [
        " if there s any outstanding request ",
        " if tehre s any outstanding request ",
        " if there are any outstanding requests ",
        " if there are any pending requests ",
    ] {
        s = s.replace(phrase, " ");
    }
    let q1 = words(&s);
    let mut body = strip_request(&q1);
    if matches!(
        body,
        "stop approving"
            | "stop approving everything"
            | "stop auto approving"
            | "stop the watch"
            | "stop watching"
            | "stop watch"
            | "stop the approval watch"
            | "stop approval watch"
            | "cancel the watch"
            | "stop approvals"
            | "stop the approvals"
    ) {
        return Ok(Some(Intent::Stop));
    }
    if ![
        "approve",
        "auto approve",
        "keep approving",
        "watch and approve",
        "start a watch",
        "start an approval watch",
    ]
    .iter()
    .any(|p| body.starts_with(p))
    {
        return Ok(None);
    }
    ensure!(
        !q.contains(['"', '“', '”', '‘', '\u{0060}'])
            && !q.trim().starts_with('\'')
            && !q.trim().ends_with('\''),
        "I left the requests unchanged. Which action do you want?"
    );
    let mut duration = None;
    body = body.trim_end_matches(" for me");
    for (suffix, minutes) in [
        ("for 15 minutes", 15),
        ("for fifteen minutes", 15),
        ("for 15 mins", 15),
        ("for 15m", 15),
        ("for 60 minutes", 60),
        ("for 1 hour", 60),
        ("for one hour", 60),
        ("for an hour", 60),
        ("for 1h", 60),
        ("for 4 hours", 240),
        ("for four hours", 240),
        ("for 240 minutes", 240),
        ("for 4h", 240),
    ] {
        if let Some(prefix) = body.strip_suffix(suffix) {
            duration = Some(Some(minutes));
            body = prefix.trim_end();
            break;
        }
    }
    if duration.is_none() {
        for suffix in [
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
            "for this task",
            "for the current task",
            "only this task",
            "only the current task",
            "this task",
            "current task",
            "this run",
            "this job",
        ] {
            if let Some(prefix) = body.trim_end_matches(" only").strip_suffix(suffix) {
                duration = Some(None);
                body = prefix.trim_end();
                break;
            }
        }
    }
    let body = body.trim_end_matches(" for me");
    let continuous = body.starts_with("auto approve")
        || body.starts_with("keep approving")
        || body.starts_with("watch and approve")
        || body.starts_with("start ");
    let what = body
        .strip_prefix("auto approve")
        .or_else(|| body.strip_prefix("keep approving"))
        .or_else(|| body.strip_prefix("watch and approve"))
        .or_else(|| body.strip_prefix("approve"))
        .unwrap_or(body)
        .trim();
    let intent = match what {
        "everything"|"all"|"anything"|"all requests"|"every request"|"any request"|"all approvals"|
        "all requests that come in"|"start a watch"|"start an approval watch" => {
            if continuous || duration.is_some() {Intent::Watch(duration.flatten())} else {Intent::Everything}
        }
        "all the pending requests"|"all pending requests"|"all pending"|"all outstanding requests"|"pending requests"|
        "outstanding requests"|"all outstanding"|"what s pending"|"all pending approvals" if duration.is_none() && !continuous => Intent::Pending,
        "" if continuous => Intent::Watch(duration.flatten()),
        ""|"it"|"this"|"that"|"the request"|"the pending request"|"that request"|"this request"|"the current request"|"the one waiting"|
        "the outstanding request" if duration.is_none() && !continuous => Intent::One,
        _ => anyhow::bail!("I left approvals unchanged. Do you mean a pending request, this task, or a timed watch?"),
    };
    Ok(Some(intent))
}

fn cards(w: &Workspace) -> Vec<String> {
    let mut ids: Vec<_> = w
        .pending_approvals()
        .into_iter()
        .filter_map(|c| c["approval_id"].as_str().map(String::from))
        .collect();
    ids.sort();
    ids
}

fn choice(w: &Workspace, s: &Signal) -> Choice {
    Choice {
        id: w.id().into(),
        name: w.name(),
        owner: w.owner(),
        created: w.created_at(),
        task: w.current_task(),
        request: s.request,
        cards: cards(w),
    }
}

fn apply(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    intent: Intent,
    c: Choice,
    proposal: bool,
) -> Result<String> {
    let w = member(crew, &c.id)?;
    ensure!(
        w.owner() == c.owner
            && w.name() == c.name
            && w.created_at() == c.created
            && w.armed_here()
            && rt.user(uid).is_some_and(|u| u.is_admin()),
        "The workspace or permissions changed. Please ask again."
    );
    if let Intent::Task(message) = intent {
        let task = draft(
            list,
            Plan {
                target: c.id.clone(),
                message,
                condition: Condition::Now,
                after: String::new(),
            },
        )
        .context("Which task should I send?")?;
        ensure!(
            task.target_request == c.request,
            "The target request changed. Please ask again."
        );
        return send(d, crew, uid, rt, task);
    }
    if matches!(intent, Intent::Stop) {
        return approvals::stop_for(d, &c.id);
    }
    ensure!(
        !w.is_standing() && !w.is_eval(),
        "Choose a workspace for approvals."
    );
    ensure!(
        w.current_task() == c.task && cards(w) == c.cards,
        "The task or pending requests changed. Please ask again."
    );
    let duration = match intent {
        Intent::Watch(minutes) => Some(minutes),
        Intent::Everything if proposal => Some(Some(15)),
        Intent::Everything if c.task.is_some() => Some(None),
        _ => None,
    };
    if let Some(minutes) = duration {
        let answer = approvals::begin(d, crew, w, minutes, proposal)?;
        if !proposal {
            save(&db(rt)?, uid, d)?;
            approvals::process(d, crew, uid, rt);
        }
        return Ok(answer);
    }
    ensure!(
        !proposal,
        "Ask for a watch that ends with this task or after a duration."
    );
    ensure!(
        !c.cards.is_empty(),
        "There are no pending requests in {}.",
        w.name()
    );
    if matches!(intent, Intent::One) && c.cards.len() > 1 {
        d.clarification = Some(Clarification {
            intent: Intent::Pending,
            choices: vec![c],
            at: now(),
            instance: *INSTANCE,
        });
        return Ok(format!(
            "There are several requests in {}. Should I approve all pending requests there?",
            w.name()
        ));
    }
    let mut count = 0;
    for id in &c.cards {
        if !rt.user(uid).is_some_and(|u| u.is_admin()) {
            break;
        }
        let note =
            format!("KuruCho approved this request at the direct instruction of admin {uid}.");
        if w.resolve_approval(id, true, &note, None).is_ok() {
            count += 1;
            alert(d, w.id(), format!("{} · Approved request {id}.", w.name()));
        }
    }
    Ok(format!(
        "I approved {count} of {} pending requests in {}. No watch started.",
        c.cards.len(),
        w.name()
    ))
}

// Persist the same job and receipt used by the older manual endpoint.
pub(super) fn send(
    d: &mut Desk,
    crew: &Crew,
    uid: &str,
    rt: &Runtime,
    task: Draft,
) -> Result<String> {
    let name = member(crew, &task.plan.target)?.name();
    let id = task.id.clone();
    schedule(d, crew, rt, task)?;
    save(&db(rt)?, uid, d)?;
    run_jobs(rt, crew, d);
    let job = d
        .jobs
        .iter()
        .find(|j| j.draft.id == id)
        .context("Check the task history.")?;
    Ok(match job.status.as_str() {
        "sent" => format!("I sent the task to {name}."),
        "waiting" => format!("I queued the task for {name}. {}", job.detail),
        _ => format!("I could not send the task to {name}. {}", job.detail),
    })
}

fn target_reply(text: &str, list: &[Signal]) -> Option<String> {
    let q = words(text);
    let q = strip_request(&q)
        .trim_end_matches(" workspace")
        .trim_start_matches("workspace ")
        .trim_start_matches("in ")
        .trim_end_matches(" please");
    let found: Vec<_> = list
        .iter()
        .filter(|s| q == words(&s.name) || q == words(&s.id))
        .collect();
    match found.as_slice() {
        [s] => Some(s.id.clone()),
        _ => None,
    }
}

fn refer_back(d: &Desk, target: Option<&Signal>) -> Result<Option<String>> {
    let Some(prev) = d.chat.last() else {
        return Ok(None);
    };
    if now() - prev.at > 600 || !prev.drafts.is_empty() {
        return Ok(None);
    }
    let [source] = prev.sources.as_slice() else {
        return Ok(None);
    };
    ensure!(
        target.is_none_or(|s| s.id == source.id),
        "Which task should I send to that workspace?"
    );
    // A report can quote untrusted commands or contain code. Pass the user's
    // goal and evidence references. The worker must assess the evidence itself.
    let records = source
        .inspection
        .iter()
        .flat_map(|i| &i.references)
        .chain(source.pages.iter().flat_map(|p| &p.records))
        .take(48)
        .map(|r| format!("#{}", r.seq))
        .collect::<Vec<_>>()
        .join(", ");
    let mut goal = format!("Review your own work against this request and address any issues you verify. The original question was “{}”.",
        truncate(&prev.question,4000));
    if !records.is_empty() {
        goal.push_str(&format!(" Check the evidence in {records}."));
    }
    Ok(Some(goal))
}

// Recognize simple handoffs locally, including when the inference slot is busy.
fn assignment(d: &Desk, q: &str, target: Option<&Signal>) -> Result<Option<String>> {
    let lower = q.to_ascii_lowercase();
    let mut rest = lower.as_str();
    for p in [
        "ok ",
        "please ",
        "could you ",
        "can you ",
        "can u ",
        "would you ",
        "please ",
        "just ",
    ] {
        rest = rest.strip_prefix(p).unwrap_or(rest);
    }
    for prefix in ["tell ", "ask ", "get ", "instruct "] {
        if let Some((who, task)) = rest.strip_prefix(prefix).and_then(|s| s.split_once(" to ")) {
            let who = words(who);
            if matches!(who.as_str(), "them" | "it" | "the agent" | "the workspace")
                || target.is_some_and(|s| {
                    who == words(&s.name)
                        || who == words(&s.id)
                        || who == format!("{} workspace", words(&s.name))
                })
            {
                let message = q[q.len() - task.len()..].trim();
                ensure!(!message.is_empty(), "What should I ask the agent to do?");
                return Ok(Some(message.into()));
            }
            return Ok(None);
        }
    }
    if let Some(task) = rest
        .strip_prefix("do this for me:")
        .or_else(|| rest.strip_prefix("do this for me,"))
    {
        let message = q[q.len() - task.len()..].trim();
        if !message.is_empty() {
            return Ok(Some(message.into()));
        }
    }
    let mut instruction = words(rest);
    if let Some(t) = target {
        for name in [words(&t.name), words(&t.id)] {
            instruction = instruction
                .replace(&format!(" in {name}"), "")
                .replace(&format!(" for {name}"), "");
        }
    }
    if matches!(
        instruction.as_str(),
        "do this for me"
            | "do that for me"
            | "do it for me"
            | "do it"
            | "go ahead"
            | "send it"
            | "send that"
            | "send the task"
            | "go ahead and send it"
            | "have them do that"
            | "take care of it"
    ) {
        if let Some(message) = refer_back(d, target)? {
            return Ok(Some(message));
        }
        ensure!(
            !d.settings.engine.is_empty() && !d.chat.is_empty(),
            "What should I ask the agent to do?"
        );
    }
    Ok(None)
}

pub(super) fn explicit_assignment(q: &str) -> bool {
    let words = words(q);
    let body = strip_request(&words);
    let verbs = [
        "tell ",
        "ask ",
        "assign ",
        "send ",
        "have ",
        "instruct ",
        "delegate ",
        "schedule ",
        "do this ",
        "do that ",
        "do it ",
        "take care of ",
        "fix ",
        "implement ",
        "build ",
        "update ",
        "run ",
        "create ",
        "add ",
        "make ",
        "change ",
        "start ",
        "arrange ",
        "pass on ",
        "let ",
    ];
    !body.split_whitespace().any(|s| {
        matches!(
            s,
            "not" | "never" | "dont" | "except" | "unless" | "explain" | "quote" | "hypothetical"
        )
    }) && !body.contains("don t ")
        && !q.contains(['"', '“', '”', '\u{0060}'])
        && ![
            "tell me ",
            "send me ",
            "show me ",
            "give me ",
            "ask me ",
            "have you ",
            "have they ",
        ]
        .iter()
        .any(|p| body.starts_with(p))
        && (verbs.iter().any(|p| body.starts_with(p))
            || (["after ", "when ", "once ", "in "]
                .iter()
                .any(|p| body.starts_with(p))
                && [" ask ", " tell ", " have ", " send ", " assign "]
                    .iter()
                    .any(|v| body.contains(v))))
}

pub(super) fn handle(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    question: &str,
) -> Result<Option<String>> {
    d.proposal = None;
    let clarification = d.clarification.take();
    if d.settings.plan_first {
        return Ok(None);
    }
    if let Some(mut pending) = clarification {
        if matches!(
            words(question).as_str(),
            "cancel" | "never mind" | "no" | "stop" | "no thanks"
        ) {
            return Ok(Some("I cancelled that request.".into()));
        }
        let yes = matches!(
            words(question).as_str(),
            "yes" | "yes please" | "all of them" | "please do" | "yes all of them"
        );
        // A workspace name only selects a target. It cannot widen a request
        // to approve one card into permission to approve several cards.
        let chosen = if pending.choices.len() == 1 && matches!(pending.intent, Intent::Pending) {
            if !yes && target_reply(question, list).is_some() {
                d.clarification = Some(pending);
                return Ok(Some(
                    "Should I approve all the pending requests there?".into(),
                ));
            }
            yes.then(|| pending.choices[0].id.clone())
        } else {
            target_reply(question, list)
        };
        if let Some(id) = chosen {
            ensure!(
                pending.instance == *INSTANCE && now() - pending.at <= 600,
                "That request expired. Please tell me what you want again."
            );
            let pos = pending
                .choices
                .iter()
                .position(|c| c.id == id)
                .context("That workspace was not part of your request.")?;
            let c = pending.choices.remove(pos);
            return apply(d, crew, list, uid, rt, pending.intent, c, false).map(Some);
        }
    }
    let (q, proposal) = match question.strip_prefix("Draft a watch: ") {
        Some(q) => (q, true),
        None => (question, false),
    };
    if matches!(
        strip_request(&words(q)),
        "yes send it"
            | "send it"
            | "send the task"
            | "go ahead"
            | "do this for me"
            | "do it"
            | "go ahead and send it"
    ) {
        if let Some(prev) = d.chat.last() {
            if let [draft] = prev.drafts.as_slice() {
                ensure!(
                    now() - prev.at <= 600,
                    "The draft expired. Please tell me the task again."
                );
                return send(d, crew, uid, rt, draft.clone()).map(Some);
            }
        }
    }
    let ids = named_chats(list, q)?;
    let named = if let [id] = ids.as_slice() {
        list.iter().find(|s| s.id == *id)
    } else {
        None
    };
    let intent = if let Some(i) = approval(q, named)? {
        i
    } else if proposal {
        return Ok(Some("Which workspace should I watch?".into()));
    } else if let Some(message) = assignment(d, q, named)? {
        Intent::Task(message)
    } else {
        return Ok(None);
    };
    ensure!(ids.len() <= 1, "Which single workspace should I use?");
    let selected = named.map(|s| s.id.clone()).or_else(|| subject(d, list));
    let mut choices = vec![];
    for s in list {
        if selected.as_ref().is_some_and(|id| *id != s.id) {
            continue;
        }
        let w = member(crew, &s.id)?;
        if selected.is_none()
            && !match intent {
                Intent::Task(_) => true,
                Intent::Stop => d
                    .watches
                    .iter()
                    .any(|a| a.current(crew).is_some_and(|v| v.id() == s.id)),
                Intent::One | Intent::Pending => s.approvals > 0,
                Intent::Everything => s.approvals > 0 || w.current_task().is_some(),
                Intent::Watch(None) => w.current_task().is_some(),
                Intent::Watch(Some(_)) => !s.agent,
            }
        {
            continue;
        }
        choices.push(choice(w, s));
    }
    if choices.is_empty() {
        return Ok(Some(
            match intent {
                Intent::Task(_) => "Which workspace should receive the task?",
                Intent::Stop => "There is no active approval watch.",
                Intent::Watch(_) => "Which active workspace should I watch?",
                _ => "There are no pending requests.",
            }
            .into(),
        ));
    }
    if choices.len() == 1 {
        return apply(d, crew, list, uid, rt, intent, choices.remove(0), proposal).map(Some);
    }
    let names = choices
        .iter()
        .filter_map(|c| member(crew, &c.id).ok().map(|w| w.name()))
        .collect::<Vec<_>>()
        .join(", ");
    if !proposal {
        d.clarification = Some(Clarification {
            intent,
            choices,
            instance: *INSTANCE,
            at: now(),
        });
    }
    Ok(Some(format!("Which workspace do you mean? {names}")))
}
