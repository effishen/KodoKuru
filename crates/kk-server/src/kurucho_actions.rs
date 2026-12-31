//! Resolve the administrator's own words. Never interpret a model response,
//! a workspace record or a tool result as a grant of approval authority.
use super::*;

#[derive(Serialize, Deserialize)]
enum Intent {
    One,
    Pending,
    Everything,
    Watch(Option<i64>),
    // Only a follow-up to a conflict between a one-time check and a watch.
    ConfirmWatch,
    Stop,
    Task(String),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Choice {
    pub(super) id: String,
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

// A model can select a bounded operation. It cannot supply card IDs, a task
// identifier, an arbitrary duration or instructions to send to the workspace.
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Scope {
    One,
    Pending,
    CurrentTask,
    #[serde(rename = "15m")]
    QuarterHour,
    #[serde(rename = "60m")]
    Hour,
    #[serde(rename = "240m")]
    FourHours,
    Stop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApprovalCall {
    scope: Scope,
    target: String,
    evidence: String,
}

pub(super) const UNCLEAR: &str =
    "I left approvals unchanged. I couldn't verify the approval instruction in your message.";

pub(super) fn approval_tool(name: &str) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: "Use only for an explicit instruction to approve requests or stop a watch in one workspace. Read the whole instruction, including its end condition. Never expand a narrower instruction.".into(),
        parameters: json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "scope":{"type":"string","enum":["one","pending","current_task","15m","60m","240m","stop"],
                    "description":"Use current_task to watch and approve through task completion. This includes outstanding requests, if any, and requests that arrive later. Use pending only for all requests waiting now, with no ongoing watch. Use one for a single request. Use 15m, 60m or 240m across tasks only for that explicit duration. Use stop to cancel a watch."},
                "target":{"type":"string","description":"Copy the workspace name or ID from the current request. Use an empty string if omitted. Never infer it from history."},
                "evidence":{"type":"string","description":"Copy one continuous phrase from the current request that directs you to approve or stop. Use the original language. Do not paraphrase."}
            },
            "required":["scope","target","evidence"]
        }),
    }
}

impl ApprovalCall {
    pub(super) fn parse(call: &ToolCall, question: &str) -> Result<Self> {
        let req: Self = serde_json::from_str(&call.arguments).context(UNCLEAR)?;
        // Match a continuous excerpt. A model can change the case or omit
        // a comma, but it cannot insert words or skip a condition.
        let normalize = |text: &str| {
            text.to_lowercase()
                .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '，'))
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let evidence = normalize(&req.evidence);
        let message = normalize(question);
        // Do not match "approve" inside "disapprove". Languages without
        // spaces between words can still supply a continuous excerpt.
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let copied = message.match_indices(&evidence).any(|(i, text)| {
            !(text.starts_with(word) && message[..i].ends_with(word)
                || text.ends_with(word) && message[i + text.len()..].starts_with(word))
        });
        ensure!(
            evidence.chars().any(char::is_alphabetic)
                && copied
                && !question.contains(['"', '“', '”', '‘', '`'])
                && !question.starts_with(['\'', '>'])
                && !question.ends_with('\''),
            UNCLEAR
        );
        Ok(req)
    }
}

// Local commands run without a chat model.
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

impl Choice {
    pub(super) fn check(&self, crew: &Crew, uid: &str, rt: &Runtime) -> Result<()> {
        let w = self.workspace(crew, uid, rt)?;
        ensure!(
            observe(w, 30)?.request == self.request,
            "The target request changed. Review the new request first."
        );
        Ok(())
    }

    fn workspace<'a>(&self, crew: &'a Crew, uid: &str, rt: &Runtime) -> Result<&'a Arc<Workspace>> {
        let w = member(crew, &self.id)?;
        ensure!(
            w.owner() == self.owner
                && w.name() == self.name
                && w.created_at() == self.created
                && w.armed_here()
                && rt.user(uid).is_some_and(|u| u.is_admin()),
            "The workspace or permissions changed. Please ask again."
        );
        Ok(w)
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
    let w = c.workspace(crew, uid, rt)?;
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
    let duration = match intent {
        Intent::ConfirmWatch => anyhow::bail!(UNCLEAR),
        Intent::Watch(minutes) => Some(minutes),
        Intent::Everything if proposal => Some(Some(15)),
        Intent::Everything if c.task.is_some() => Some(None),
        _ => None,
    };
    // A watch includes new requests. A one-time decision cannot approve a
    // replacement card that arrived while the model was working.
    ensure!(
        w.current_task() == c.task && (duration.is_some() || cards(w) == c.cards),
        "The task or pending requests changed. Please ask again."
    );
    if let Some(minutes) = duration {
        let answer = approvals::begin(d, crew, w, c.task, minutes, proposal)?;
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
            alert(
                d,
                AlertKind::ApprovalHandled,
                w.id(),
                format!("{} · KuruCho approved request {id}.", w.name()),
            );
        }
    }
    Ok(format!(
        "I approved {count} of {} pending requests in {}. No watch started.",
        c.cards.len(),
        w.name()
    ))
}

// Persist the same job and receipt used by the older manual endpoint.
pub(super) fn send_accepted(
    d: &mut Desk,
    crew: &Crew,
    uid: &str,
    rt: &Runtime,
    target: Choice,
    drafts: &mut Vec<Draft>,
) -> Result<String> {
    let [draft] = drafts.as_slice() else {
        return Ok("Which single task should I send?".into());
    };
    let turn = proposed_turn(d).context("The proposal is no longer available.")?;
    ensure!(now() - turn.at <= TASK_TTL, "The proposal expired.");
    ensure!(
        draft.plan.target == target.id && draft.plan.condition == Condition::Now,
        "The workspace or timing differs from the proposal. Which task should I send?"
    );
    target.check(crew, uid, rt)?;
    send(d, crew, uid, rt, drafts.remove(0))
}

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
    d.handoff = Some(Handoff::Recorded(id));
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

// A reply can accept a particular task. It cannot approve a card or start a watch.
pub(super) enum Action {
    Answer(String),
    Interpret,
    Prepare(Choice),
}

// Keep a reference to the last offer or delivery for one conversational follow-up.
#[derive(Serialize, Deserialize)]
pub(super) enum Handoff {
    Offered(Choice),
    Recorded(String),
}

const TASK_TTL: i64 = 600;
pub(super) const AMBIGUOUS: &str = "Do you want a review or an assignment? I did not send a task.";

pub(super) fn proposed_turn(d: &Desk) -> Option<&Turn> {
    let mut turns = d.chat.iter().rev();
    let last = turns.next()?;
    if last.answer == AMBIGUOUS && assent(strip_request(&words(&last.question))) {
        turns.next()
    } else {
        Some(last)
    }
}

fn assent(s: &str) -> bool {
    matches!(
        s,
        "yes"
            | "ok"
            | "okay"
            | "sure"
            | "please do"
            | "go"
            | "go ahead"
            | "proceed"
            | "confirm"
            | "confirmed"
            | "do this for me"
            | "do it"
            | "do that"
            | "go for it"
            | "do it for me"
            | "do that for me"
            | "sounds good"
            | "send"
            | "yes please"
            | "send it"
            | "send that"
            | "send the task"
            | "assign it"
            | "start it"
    )
}

// In a correction, resolve the instruction after “I mean” or “means”.
// Require the whole instruction to refer to starting the same task.
fn accepts_task(q: &str, target: Option<&Signal>) -> bool {
    if q.contains(['?', '"', '“', '”', '\u{0060}', '\'', '‘', '’']) {
        return false;
    }
    let text = words(q);
    let mut body = strip_request(&text);
    for prefix in ["yes ", "go ahead and ", "i mean "] {
        body = body.strip_prefix(prefix).unwrap_or(body);
    }
    if let Some((reply, action)) = body.split_once(" means ") {
        if !assent(reply) {
            return false;
        }
        body = action;
    }
    let body = strip_request(body);
    if assent(body) {
        return true;
    }
    for verb in ["tell ", "ask ", "instruct ", "get "] {
        if let Some((who, task)) = body.strip_prefix(verb).and_then(|s| s.split_once(" to ")) {
            let who = who
                .trim_start_matches("workspace ")
                .trim_end_matches(" workspace");
            return target.is_some_and(|t| who == words(&t.name) || who == words(&t.id))
                && matches!(task, "start" | "begin" | "proceed" | "go ahead" | "do it");
        }
    }
    false
}

pub(super) fn task_offer(crew: &Crew, list: &[Signal], turn: &Turn) -> Option<Choice> {
    if let [draft] = turn.drafts.as_slice() {
        let id = &draft.plan.target;
        let target = list.iter().find(|s| s.id == *id)?;
        return Some(choice(member(crew, id).ok()?, target));
    }
    if !turn.drafts.is_empty() {
        return None;
    }
    // Some models offer an assignment in prose without calling draft_task.
    // Bind the offer to the administrator's project, never to a name from model output.
    let last = turn.answer.trim().lines().next_back()?.trim();
    if last.starts_with(['>', '"', '“', '\u{0060}']) {
        return None;
    }
    let invitation = words(
        last.rsplit(['.', '!', '?'])
            .find(|s| !s.trim().is_empty())?,
    );
    let has = |options: &[&str]| invitation.split_whitespace().any(|w| options.contains(&w));
    if !has(&["send", "assign", "delegate", "dispatch"])
        || !(invitation.starts_with("confirm ")
            || invitation.starts_with("please confirm ")
            || invitation.starts_with("say ")
            || (last.ends_with('?')
                && [
                    "shall i ",
                    "should i ",
                    "do you want me ",
                    "would you like me ",
                    "ready to ",
                ]
                .iter()
                .any(|prefix| invitation.starts_with(prefix))))
        || has(&[
            "never", "not", "unless", "approve", "watch", "or", "after", "when", "once", "if",
        ])
    {
        return None;
    }
    let mut ids = named_chats(list, &turn.question).ok()?;
    for source in &turn.sources {
        if !ids.contains(&source.id) {
            ids.push(source.id.clone());
        }
    }
    let [id] = ids.as_slice() else {
        return None;
    };
    let target = list.iter().find(|s| s.id == *id)?;
    if named_chats(list, &turn.answer)
        .ok()?
        .iter()
        .any(|other| other != id)
    {
        return None;
    }
    let w = member(crew, id).ok()?;
    Some(choice(w, target))
}

// Only a single, complete block immediately above the invitation is a
// verbatim message. Never select a quote from elsewhere in a report.
fn quoted_message(answer: &str) -> Result<Option<String>> {
    let Some((text, _)) = answer.trim().rsplit_once('\n') else {
        return Ok(None);
    };
    let mut lines = text.trim_end().lines().rev().peekable();
    let mut message = Vec::new();
    while let Some(line) = lines.peek().and_then(|s| s.trim_start().strip_prefix('>')) {
        message.push(line.strip_prefix(' ').unwrap_or(line));
        lines.next();
    }
    if message.is_empty() {
        return Ok(None);
    }
    ensure!(
        !lines.any(|line| line.trim_start().starts_with('>')),
        "Which message should I send?"
    );
    message.reverse();
    Ok(Some(message.join("\n")))
}

fn accept(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    handoff: Option<Handoff>,
    named: Option<&Signal>,
) -> Result<Option<Action>> {
    let matches_target = |id: &str| named.is_none_or(|s| s.id == id);
    if let Some(Handoff::Recorded(id)) = handoff.as_ref() {
        if let Some(job) = d.jobs.iter().find(|j| &j.draft.id == id) {
            let target = &job.draft.plan.target;
            if matches_target(target) && now() - job.at <= TASK_TTL {
                let name = member(crew, target)?.name();
                let answer = match job.status.as_str() {
                    "sent" => format!("I already sent the task to {name}."),
                    "waiting" => format!("The task for {name} is already queued. {}", job.detail),
                    _ => format!("I did not send another task to {name}. {}", job.detail),
                };
                d.handoff = handoff;
                return Ok(Some(Action::Answer(answer)));
            }
        }
    }
    let Some(prev) = proposed_turn(d) else {
        return Ok(None);
    };
    let offer = match handoff {
        Some(Handoff::Offered(target)) => Some(target),
        // Older versions lost the offer on a short reply. Recover it only
        // when the user names the unchanged workspace in a correction.
        None if d.chat.last().is_some_and(|last| last.answer == AMBIGUOUS)
            && named.is_some_and(|s| s.last <= prev.at) =>
        {
            task_offer(crew, list, prev)
        }
        _ => None,
    };
    if prev.drafts.is_empty() && offer.is_none() {
        return Ok(None);
    }
    ensure!(
        now() - prev.at <= TASK_TTL,
        "The proposal expired. Which task should I send?"
    );
    if let Some(target) = &offer {
        ensure!(
            matches_target(&target.id),
            "Which task should I send to that workspace?"
        );
        target.check(crew, uid, rt)?;
    }
    let action = if let [draft] = prev.drafts.as_slice() {
        let original = named_chats(list, &prev.question)?;
        ensure!(
            matches_target(&draft.plan.target)
                && (original.is_empty() || original.contains(&draft.plan.target)),
            "Which task should I send to that workspace?"
        );
        Action::Answer(send(d, crew, uid, rt, draft.clone())?)
    } else if let Some(target) = offer {
        if let Some(message) = quoted_message(&prev.answer)? {
            return apply(d, crew, list, uid, rt, Intent::Task(message), target, false)
                .map(|answer| Some(Action::Answer(answer)));
        }
        Action::Prepare(target)
    } else {
        Action::Answer("Which proposed task should I send?".into())
    };
    Ok(Some(action))
}

pub(super) fn handle(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    question: &str,
) -> Result<Action> {
    let handoff = d.handoff.take();
    d.proposal = None;
    let clarification = d.clarification.take();
    if d.settings.plan_first {
        return Ok(Action::Interpret);
    }
    if let Some(mut pending) = clarification {
        if matches!(
            words(question).as_str(),
            "cancel" | "never mind" | "no" | "stop" | "no thanks"
        ) {
            return Ok(Action::Answer("I cancelled that request.".into()));
        }
        let yes = matches!(
            words(question).as_str(),
            "yes" | "yes please" | "all of them" | "please do" | "yes all of them"
        );
        // A workspace name only selects a target. It cannot widen a request
        // to approve one card into permission to approve several cards.
        let confirm_watch = matches!(pending.intent, Intent::ConfirmWatch);
        let chosen = if confirm_watch {
            // Neither a workspace name nor "all of them" confirms a duration.
            let reply = question
                .trim_end_matches(['.', '!'])
                .trim_end()
                .to_ascii_lowercase();
            let explicit = matches!(
                reply.as_str(),
                "yes" | "yes please" | "yes, please" | "please do"
            );
            if !explicit && (yes || target_reply(question, list).is_some()) {
                return Ok(Action::Answer("I left approvals unchanged.".into()));
            }
            (explicit && pending.choices.len() == 1).then(|| pending.choices[0].id.clone())
        } else if pending.choices.len() == 1 && matches!(pending.intent, Intent::Pending) {
            if !yes && target_reply(question, list).is_some() {
                d.clarification = Some(pending);
                return Ok(Action::Answer(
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
            if confirm_watch {
                c.check(crew, uid, rt)?;
                pending.intent = Intent::Watch(None);
            }
            return apply(d, crew, list, uid, rt, pending.intent, c, false).map(Action::Answer);
        }
    }
    let (q, proposal) = match question.strip_prefix("Draft a watch: ") {
        Some(q) => (q, true),
        None => (question, false),
    };
    let ids = named_chats(list, q)?;
    let named = if let [id] = ids.as_slice() {
        list.iter().find(|s| s.id == *id)
    } else {
        None
    };
    if !proposal && ids.len() <= 1 && accepts_task(q, named) {
        if let Some(action) = accept(d, crew, list, uid, rt, handoff, named)? {
            return Ok(action);
        }
    }
    let local_approval = if d.settings.engine.is_empty() || proposal {
        approval(q, named)?
    } else {
        None
    };
    let intent = if let Some(i) = local_approval {
        i
    } else if proposal {
        return Ok(Action::Answer("Which workspace should I watch?".into()));
    } else if let Some(message) = assignment(d, q, named)? {
        Intent::Task(message)
    } else {
        return Ok(Action::Interpret);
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
                Intent::ConfirmWatch => false,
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
    if choices.len() == 1 {
        return apply(d, crew, list, uid, rt, intent, choices.remove(0), proposal)
            .map(Action::Answer);
    }
    Ok(Action::Answer(clarify(d, choices, intent, proposal)))
}

// Capture these before waiting for inference. Keep the snapshot local to this
// request. The model never receives card IDs or the authority to change them.
pub(super) fn approval_choices(crew: &Crew, list: &[Signal]) -> Vec<Choice> {
    list.iter()
        .filter(|s| !s.agent)
        .filter_map(|s| {
            let w = member(crew, &s.id).ok()?;
            (w.armed_here() && !w.is_eval()).then(|| choice(w, s))
        })
        .collect()
}

pub(super) fn apply_approval(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    mut choices: Vec<Choice>,
    [call, check]: [ApprovalCall; 2],
) -> Result<String> {
    let pending = d.pending.as_ref().context(UNCLEAR)?;
    ensure!(
        !d.settings.plan_first && pending.accepted.is_none(),
        UNCLEAR
    );
    let named = named_chats(list, &pending.question)?;
    // The first call sees workspace IDs. The isolated check sees only the
    // user's words. Resolve both against the same list from before the wait.
    let target = match named.as_slice() {
        [id] => {
            for target in [&call.target, &check.target] {
                ensure!(
                    crew_id(list, target.trim()).is_ok_and(|key| key == *id),
                    "I left approvals unchanged. I couldn't verify the workspace name."
                );
            }
            Some(id.clone())
        }
        [] if call.target.is_empty() && check.target.is_empty() => {
            // Only the administrator's own last question can supply a missing name.
            d.chat.last().filter(|t| now() - t.at <= 600).and_then(|t| {
                let ids = named_chats(list, &t.question).ok()?;
                (ids.len() == 1).then(|| ids[0].clone())
            })
        }
        _ => anyhow::bail!("Which single workspace should I use? I left approvals unchanged."),
    };
    let confirm_watch = matches!(
        (&call.scope, &check.scope),
        (Scope::Pending, Scope::CurrentTask) | (Scope::CurrentTask, Scope::Pending)
    ) && named.len() == 1;
    ensure!(
        call.scope == check.scope || confirm_watch,
        "I left approvals unchanged. I couldn't verify which requests to approve or when to stop."
    );
    let intent = match call.scope {
        Scope::One => Intent::One,
        Scope::Pending => Intent::Pending,
        Scope::CurrentTask => Intent::Watch(None),
        Scope::QuarterHour => Intent::Watch(Some(15)),
        Scope::Hour => Intent::Watch(Some(60)),
        Scope::FourHours => Intent::Watch(Some(240)),
        Scope::Stop => Intent::Stop,
    };
    let need_name = target.is_none() && matches!(intent, Intent::Watch(_));
    if let Some(id) = target {
        choices.retain(|c| c.id == id);
        let selected = choices
            .first()
            .context("Choose an active workspace for approvals.")?;
        selected.check(crew, uid, rt)?;
        if confirm_watch {
            ensure!(
                selected.task.is_some() && member(crew, &id)?.current_task() == selected.task,
                "I left approvals unchanged. The original task is no longer active."
            );
            let answer = format!(
                "I left approvals unchanged. Should I approve all current and new requests in {} until this task ends?",
                selected.name
            );
            d.clarification = Some(Clarification {
                intent: Intent::ConfirmWatch,
                choices,
                at: now(),
                instance: *INSTANCE,
            });
            return Ok(answer);
        }
    } else {
        choices.retain(|c| match intent {
            Intent::One | Intent::Pending => !c.cards.is_empty(),
            Intent::Stop => d
                .watches
                .iter()
                .any(|a| a.current(crew).is_some_and(|w| w.id() == c.id)),
            Intent::Watch(None) => c.task.is_some(),
            Intent::Watch(Some(_)) => true,
            _ => false,
        });
    }
    if choices.len() == 1 && !need_name {
        return apply(d, crew, list, uid, rt, intent, choices.remove(0), false);
    }
    Ok(clarify(d, choices, intent, false))
}

fn clarify(d: &mut Desk, choices: Vec<Choice>, intent: Intent, proposal: bool) -> String {
    if choices.is_empty() {
        return match intent {
            Intent::Task(_) => "Which workspace should receive the task?",
            Intent::Stop => "There is no active approval watch.",
            Intent::Watch(_) => "Which active workspace should I watch?",
            _ => "There are no pending requests.",
        }
        .into();
    }
    let names = choices
        .iter()
        .map(|c| c.name.as_str())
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
    format!("Which workspace do you mean? {names}")
}
