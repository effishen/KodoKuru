//! Resolve the administrator's own words. Never interpret a model response,
//! a workspace record or a tool result as a grant of approval authority.
use super::*;

#[derive(Serialize, Deserialize)]
enum Intent {
    One,
    Pending,
    Everything,
    Watch(Option<i64>),
    // The administrator delegated approvals but left the end unclear.
    ConfirmWatch,
    // The action and limit already passed validation. Only the name is missing.
    SelectWorkspace(Scope),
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
    // A later "yes" may refer to an intervening question.
    #[serde(default)]
    reconfirm: bool,
}

impl Clarification {
    pub(super) fn context(&self) -> Option<Value> {
        self.check_age().ok()?;
        let (missing, scope) = match self.intent {
            Intent::SelectWorkspace(scope) => ("workspace", scope),
            Intent::ConfirmWatch => ("end", Scope::Unclear),
            Intent::Pending => ("all pending requests", Scope::Pending),
            _ => return None,
        };
        let choices: Vec<_> = self
            .choices
            .iter()
            .map(|c| json!({"name":c.name,"id":c.id}))
            .collect();
        Some(json!({"missing":missing,"scope":scope,"choices":choices,
            "expires":self.at+600,"needs_full_instruction":self.reconfirm}))
    }

    pub(super) fn tools(&self, tools: &mut Vec<ToolSpec>) {
        if self.check_age().is_err() {
            return;
        }
        if matches!(self.intent, Intent::SelectWorkspace(_)) {
            tools.push(selection_tool());
        }
        tools.push(ToolSpec {
            name: CANCEL_TOOL.into(),
            description: "Withdraw the pending approval request when the administrator cancels it. This leaves active watches alone.".into(),
            parameters: json!({"type":"object","properties":{},"additionalProperties":false}),
        });
    }

    fn check_age(&self) -> Result<()> {
        ensure!(
            self.instance == *INSTANCE && now() - self.at <= 600,
            "That request expired. Please tell me what you want again."
        );
        Ok(())
    }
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

// The model can request an operation. Only the server can select a task,
// approval cards and a permitted duration.
#[derive(Serialize, Deserialize, Copy, Clone, PartialEq)]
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
    Unclear,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApprovalCall {
    scope: Scope,
    target: String,
    evidence: String,
    #[serde(default)]
    limit: String,
    #[serde(default)]
    question: String,
}

// Save the failed check with the explanation in the private chat. Never
// store the model's arguments, which can include unrelated private text.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Rejection {
    Response,
    Instruction,
    Limit,
    Workspace,
    State,
}

pub(super) type ApprovalResult<T> = Result<T, (Rejection, String)>;

pub(super) const APPROVAL_TOOL: &str = "manage_approvals";

pub(super) const SELECT_TOOL: &str = "select_approval_workspace";
pub(super) const CANCEL_TOOL: &str = "cancel_approval_request";

pub(super) fn approval_operation(call: &ToolCall) -> bool {
    matches!(
        call.name.as_str(),
        APPROVAL_TOOL | SELECT_TOOL | CANCEL_TOOL
    )
}

pub(super) enum ApprovalDecision {
    Request(ApprovalCall),
    Select(String),
    Cancel,
}

pub(super) fn selection_tool() -> ToolSpec {
    ToolSpec {
        name: SELECT_TOOL.into(),
        description: "Answer the pending workspace question. Select only the name from the administrator's reply. This cannot change the action or its limit.".into(),
        parameters: json!({
            "type":"object", "additionalProperties":false,
            "properties":{"target":{"type":"string","description":"Copy the name, short name or ID exactly as written."}},
            "required":["target"]
        }),
    }
}

pub(super) fn approval_tool() -> ToolSpec {
    ToolSpec {
        name: APPROVAL_TOOL.into(),
        description: "Request an explicit approval action for one workspace. Use only words from the current message. Read the whole instruction, including its end condition.".into(),
        parameters: json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "scope":{"type":"string","enum":["one","pending","current_task","15m","60m","240m","stop","unclear"],
                    "description":"one = a single request. pending = all waiting requests once. current_task = approve throughout this task, including later requests. 15m, 60m or 240m = an explicit duration across tasks. stop = cancel a watch. unclear = explicit approval delegation with an unclear end."},
                "target":{"type":"string","description":"Copy the workspace name, short name or ID exactly as written. Omit the label workspace. Use an empty string only for an unnamed workspace."},
                "evidence":{"type":"string","description":"Copy the exact action phrase that instructs you to approve or stop, in the original language."},
                "limit":{"type":"string","description":"Copy the exact phrase for the task end, explicit duration or group of pending requests. Use an empty string for one, stop or unclear."},
                "question":{"type":"string","description":"If the workspace is unclear, ask one short question about its name in the user's language. Otherwise leave this empty."}
            },
            "required":["scope","target","evidence","limit"]
        }),
    }
}

// Allow changes in case, spacing and commas in a continuous excerpt.
fn normalized(text: &str) -> String {
    text.to_lowercase()
        .split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '，'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn copied(message: &str, excerpt: &str) -> bool {
    // Keep "approve" out of "disapprove". Allow scripts without spaces.
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    !excerpt.is_empty()
        && message.match_indices(excerpt).any(|(i, text)| {
            !(text.starts_with(word) && message[..i].ends_with(word)
                || text.ends_with(word) && message[i + text.len()..].starts_with(word))
        })
}

const DURATIONS: &[(&str, i64)] = &[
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
];

fn restricted_instruction(body: &str) -> bool {
    body.split_whitespace().any(|s| {
        matches!(
            s,
            "not" | "never" | "dont" | "except" | "unless" | "explain" | "quote" | "hypothetical"
        )
    }) || body.contains("don t ")
}

impl ApprovalDecision {
    pub(super) fn interpret(
        text: &str,
        calls: &[ToolCall],
        pending: Option<&Clarification>,
    ) -> ApprovalResult<Self> {
        let invalid = |reason: &str| (Rejection::Response, reason.to_string());
        let [call] = calls else {
            return Err(invalid(
                "The model requested several operations in one approval decision.",
            ));
        };
        if !text.trim().is_empty() {
            return Err(invalid(
                "The model mixed an approval action with a written answer.",
            ));
        }
        if call.name == CANCEL_TOOL && pending.is_some() {
            return Ok(Self::Cancel);
        }
        if call.name == SELECT_TOOL
            && pending.is_some_and(|p| matches!(p.intent, Intent::SelectWorkspace(_)))
        {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Selection {
                target: String,
            }
            let selection: Selection = serde_json::from_str(&call.arguments)
                .map_err(|_| invalid("The workspace selection must contain only a name or ID."))?;
            return Ok(Self::Select(selection.target));
        }
        if call.name != APPROVAL_TOOL {
            return Err(invalid(
                "There is no matching approval question. Please give the full instruction.",
            ));
        }
        let request = serde_json::from_str(&call.arguments).map_err(|err| {
            if !err.is_data() {
                return invalid("The approval action contained invalid JSON.");
            }
            // Do not expose a serde diagnostic. It can include user or model text.
            let fields = serde_json::from_str::<Value>(&call.arguments).unwrap_or_default();
            if let Some(scope) = fields.get("scope") {
                if serde_json::from_value::<Scope>(scope.clone()).is_err() {
                    return invalid("The model requested an unsupported scope.");
                }
            }
            invalid("The approval action contains missing or invalid fields.")
        })?;
        Ok(Self::Request(request))
    }
}

impl ApprovalCall {
    fn validate_message(question: &str) -> ApprovalResult<()> {
        let deny = |reason: &str| (Rejection::Instruction, reason.to_string());
        if question.contains(['"', '“', '”', '‘', '\u{0060}'])
            || question.starts_with(['\'', '>'])
            || question.ends_with('\'')
        {
            return Err(deny("Quoted text cannot authorize approvals."));
        }
        // These checks can only veto a proposed grant. They never select an action.
        if restricted_instruction(&words(question)) {
            return Err(deny(
                "The message contains a refusal, example or restriction.",
            ));
        }
        Ok(())
    }

    fn validate(&self, question: &str) -> ApprovalResult<()> {
        Self::validate_message(question)?;
        let deny = |reason: &str| (Rejection::Instruction, reason.to_string());
        if assent(&words(question)) {
            return Err(deny(
                "A short confirmation cannot start a new approval request.",
            ));
        }
        if self.scope != Scope::Stop
            && matches!(
                words(&self.evidence).as_str(),
                "watch" | "watch over" | "monitor" | "observe" | "track"
            )
        {
            return Err(deny(
                "A request to monitor progress does not authorize approvals.",
            ));
        }
        let message = normalized(question);
        let evidence = normalized(&self.evidence);
        if !evidence.chars().any(char::is_alphabetic)
            || evidence == normalized(&self.target)
            || !copied(&message, &evidence)
        {
            return Err(deny(
                "I could not match the approval instruction to your message.",
            ));
        }
        self.validate_limit(&message, &evidence)
    }

    fn validate_limit(&self, message: &str, evidence: &str) -> ApprovalResult<()> {
        let limit_error = |reason: &str| (Rejection::Limit, reason.to_string());
        let limit = normalized(&self.limit);
        if matches!(self.scope, Scope::One | Scope::Stop | Scope::Unclear) {
            if !limit.is_empty() {
                return Err(limit_error(
                    "The model supplied a limit that conflicts with the action.",
                ));
            }
            return Ok(());
        }
        if !limit.chars().any(char::is_alphabetic) {
            return Err(limit_error(
                "The model did not supply a limit for this approval.",
            ));
        }
        if !copied(message, &limit) {
            let reason = match self.scope {
                Scope::Pending => {
                    "The model quoted a group of requests that I could not find in your message."
                }
                Scope::CurrentTask => {
                    "The model quoted a task end condition that I could not find in your message."
                }
                _ => "The model proposed a watch duration that I could not find in your message.",
            };
            return Err(limit_error(reason));
        }
        if limit == evidence || limit == normalized(&self.target) {
            return Err(limit_error(
                "The model repeated the action or workspace instead of giving a separate limit.",
            ));
        }
        // A copied limit cannot turn a single request into a group,
        // waiting cards into a watch, or a duration into another duration.
        let bound = words(&limit);
        let tokens: Vec<_> = bound.split_whitespace().collect();
        if tokens.windows(2).any(|p| {
            matches!(p[0], "one" | "1" | "single" | "this" | "that" | "the" | "a")
                && matches!(p[1], "request" | "approval" | "card")
        }) {
            return Err(limit_error(
                "The model proposed a group or watch for a single request.",
            ));
        }
        let duration = DURATIONS.iter().find_map(|(phrase, minutes)| {
            (bound.trim_start_matches("for ") == phrase.trim_start_matches("for "))
                .then_some(*minutes)
        });
        let expected = match self.scope {
            Scope::QuarterHour => Some(15),
            Scope::Hour => Some(60),
            Scope::FourHours => Some(240),
            _ => None,
        };
        if duration != expected {
            return Err(limit_error(
                "The requested watch length does not match the approval scope.",
            ));
        }
        if self.scope == Scope::CurrentTask
            && (matches!(tokens.last(), Some(&("minutes" | "hours")))
                || tokens.iter().all(|w| {
                    matches!(
                        *w,
                        "all"
                            | "any"
                            | "the"
                            | "pending"
                            | "outstanding"
                            | "waiting"
                            | "requests"
                            | "approvals"
                            | "now"
                    )
                }))
        {
            return Err(limit_error("The model gave no task end condition."));
        }
        Ok(())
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
    for &(suffix, minutes) in DURATIONS {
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
        Intent::SelectWorkspace(_) => anyhow::bail!("Choose a workspace first."),
        Intent::ConfirmWatch => anyhow::bail!("Confirm the end of the watch first."),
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
            reconfirm: false,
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
    let turn = d
        .chat
        .last()
        .context("The proposal is no longer available.")?;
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
    !restricted_instruction(body)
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
    let Some(prev) = d.chat.last() else {
        return Ok(None);
    };
    let offer = match handoff {
        Some(Handoff::Offered(target)) => Some(target),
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
        if let Intent::SelectWorkspace(scope) = pending.intent {
            pending.check_age()?;
            // A full name is a direct reply. The model can interpret a sentence.
            if !yes
                && !question.contains(['?', '？'])
                && ApprovalCall::validate_message(question).is_ok()
            {
                if let Some(id) = target_reply(question, list) {
                    return apply_request(d, crew, list, uid, rt, pending.choices, Some(id), scope)
                        .map(Action::Answer);
                }
            }
            d.clarification = Some(pending);
            return Ok(Action::Interpret);
        }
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
                d.clarification = Some(pending);
                return Ok(Action::Answer(
                    "I left approvals unchanged. Should the watch end with this task?".into(),
                ));
            }
            (explicit && pending.choices.len() == 1).then(|| pending.choices[0].id.clone())
        } else if pending.choices.len() == 1 && matches!(pending.intent, Intent::Pending) {
            if !yes && target_reply(question, list).is_some() {
                d.clarification = Some(pending);
                return Ok(Action::Answer(
                    "Should I approve all the pending requests there?".into(),
                ));
            }
            (yes && !question.contains(['?', '？'])
                && ApprovalCall::validate_message(question).is_ok())
            .then(|| pending.choices[0].id.clone())
        } else {
            target_reply(question, list)
        };
        if let Some(id) = chosen {
            pending.check_age()?;
            if pending.reconfirm {
                d.clarification = Some(pending);
                return Ok(Action::Interpret);
            }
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
        if !d.settings.engine.is_empty()
            && (confirm_watch || matches!(pending.intent, Intent::Pending))
            && pending.check_age().is_ok()
        {
            pending.reconfirm = true;
            d.clarification = Some(pending);
            return Ok(Action::Interpret);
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
        // A direct follow-up to a report uses the user's own goal and
        // references. Let the model handle new conversational requests.
        if !assent(strip_request(&words(q))) {
            return Ok(Action::Interpret);
        }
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
                Intent::ConfirmWatch | Intent::SelectWorkspace(_) => false,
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

// A selection only fills in the missing name. Reject changes of instruction
// even if the model mistakes one for a reply to the workspace question.
fn validate_selection(question: &str, label: &str) -> ApprovalResult<()> {
    ApprovalCall::validate_message(question)?;
    let rest = format!(" {} ", words(question)).replace(&format!(" {} ", words(label)), " ");
    const CHANGES: &[&str] = &[
        "no", "stop", "cancel", "wait", "hold", "deny", "skip", "approve", "watch", "until",
        "minutes", "hours", "if", "but",
    ];
    if question.contains(['?', '？'])
        || explicit_assignment(question)
        || rest.split_whitespace().any(|word| CHANGES.contains(&word))
    {
        return Err((
            Rejection::Instruction,
            "The reply did not clearly select just a workspace.".into(),
        ));
    }
    Ok(())
}

// An approval may use a short name. Do not broaden the lookup that
// determines which projects a model can read or which agent gets a job.
fn approval_targets(list: &[Signal], question: &str, target: &str) -> Result<Vec<String>> {
    let named = named_chats(list, question)?;
    ensure!(named.len() <= 1, "Which single workspace should I use?");
    if let [id] = named.as_slice() {
        if target.is_empty() || crew_id(list, target).is_ok_and(|key| key == *id) {
            return Ok(named);
        }
    }

    let mismatch = "The model's target does not match the workspace in your message.";
    let phrase = words(target);
    let key = phrase
        .trim_start_matches("workspace ")
        .trim_end_matches(" workspace");
    let message = format!(" {} ", words(question));
    ensure!(
        target.is_empty() || !key.is_empty() && message.contains(&format!(" {key} ")),
        mismatch
    );
    // Do not expand a pronoun, an operation or a fragment of a word.
    const GENERIC: &[&str] = &[
        "this",
        "that",
        "there",
        "its",
        "they",
        "them",
        "any",
        "all",
        "the",
        "workspace",
        "project",
        "chat",
        "agent",
        "watch",
        "approve",
        "approval",
        "approvals",
        "request",
        "requests",
        "pending",
        "task",
    ];
    let distinct = |s: &str| {
        !(s.is_ascii() && s.len() <= 2)
            && s.chars().any(char::is_alphabetic)
            && !GENERIC.contains(&s)
    };
    let mut ids = vec![];
    if key.split_whitespace().any(distinct) {
        let needle = format!(" {key} ");
        for s in list.iter().filter(|s| !s.agent) {
            if format!(" {} ", words(&s.name)).contains(&needle) {
                ids.push(s.id.clone());
            }
        }
    }
    if let [id] = named.as_slice() {
        ensure!(ids.contains(id), mismatch);
        return Ok(named);
    }
    // Another name word can block a guess, but never select a workspace.
    // This also prevents an omitted label from falling back to a different chat.
    if target.is_empty() || ids.len() == 1 {
        let rest = message.replace(&format!(" {key} "), " ");
        for s in list.iter().filter(|s| !s.agent) {
            if !ids.contains(&s.id)
                && words(&s.name)
                    .split_whitespace()
                    .any(|word| distinct(word) && rest.contains(&format!(" {word} ")))
            {
                ensure!(target.is_empty(), "Which single workspace should I use?");
                ids.push(s.id.clone());
            }
        }
    }
    ids.sort();
    Ok(ids)
}

pub(super) fn apply_approval(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    mut choices: Vec<Choice>,
    clarification: Option<Clarification>,
    decision: ApprovalDecision,
) -> ApprovalResult<String> {
    let state = |reason: &str| (Rejection::State, reason.to_string());
    let mismatch = |msg: &str| (Rejection::Workspace, msg.to_string());
    let pending = d
        .pending
        .as_ref()
        .filter(|p| !d.settings.plan_first && p.accepted.is_none())
        .ok_or_else(|| state("This turn cannot authorize approvals."))?;
    let question = &pending.question;
    let (scope, label, at, prompt) = match decision {
        ApprovalDecision::Cancel => return Ok("I cancelled that request.".into()),
        ApprovalDecision::Request(call) => {
            call.validate(question)?;
            (call.scope, call.target, now(), call.question)
        }
        ApprovalDecision::Select(label) => {
            let saved = clarification.ok_or_else(|| state("No workspace question is open."))?;
            saved.check_age().map_err(|e| state(&e.to_string()))?;
            let Intent::SelectWorkspace(scope) = saved.intent else {
                return Err(state("No workspace question is open."));
            };
            if label.trim().is_empty() {
                return Err(mismatch("The model did not supply a workspace name."));
            }
            validate_selection(question, &label)?;
            choices = saved.choices;
            (scope, label, saved.at, String::new())
        }
    };
    let label = label.trim();
    let prompt = prompt.trim();
    let resolve = |items: &[Signal]| {
        // A model can expand a short name to an ID from the crew list.
        // Reconstruct the candidates from the user's words before accepting it.
        if !label.is_empty() && !copied(&normalized(question), &normalized(label)) {
            if let Ok(id) = crew_id(items, label) {
                let ids =
                    approval_targets(items, question, "").map_err(|e| mismatch(&e.to_string()))?;
                if ids.contains(&id) {
                    return Ok(ids);
                }
            }
        }
        approval_targets(items, question, label).map_err(|e| mismatch(&e.to_string()))
    };
    let ids = resolve(list)?;
    // A new or renamed workspace can make a previously unique name ambiguous.
    let names_changed = list.len() != crew.len()
        || list
            .iter()
            .zip(crew)
            .any(|(s, w)| s.id != w.id() || s.name != w.name());
    if names_changed && ids != resolve(&signals(crew, d.settings.quiet_minutes))? {
        return Err(state("The matching workspaces changed. Please ask again."));
    }
    let target = match ids.as_slice() {
        [id] if !label.is_empty() && prompt.is_empty() => Some(id.clone()),
        [] if label.is_empty() && scope != Scope::Unclear && prompt.is_empty() => {
            // Only the administrator's own recent question can supply an omitted name.
            d.chat.last().filter(|t| now() - t.at <= 600).and_then(|t| {
                let ids = named_chats(list, &t.question).ok()?;
                (ids.len() == 1).then(|| ids[0].clone())
            })
        }
        _ => {
            if !ids.is_empty() {
                choices.retain(|c| ids.contains(&c.id));
            }
            if choices.is_empty() {
                return Err(mismatch(
                    "No matching workspace is available for this request.",
                ));
            }
            let reason = if label.is_empty() {
                format!("Which workspace did you mean? {}", choice_names(&choices))
            } else if ids.is_empty() {
                "I could not match that name. Which workspace did you mean? Give its name or ID."
                    .into()
            } else {
                format!(
                    "Several workspaces match. Which workspace did you mean? {}",
                    choice_names(&choices)
                )
            };
            d.clarification = Some(Clarification {
                intent: Intent::SelectWorkspace(scope),
                at,
                instance: *INSTANCE,
                reconfirm: false,
                choices,
            });
            if meaningful(prompt) && prompt.len() <= 1024 {
                return Ok(prompt.to_owned());
            }
            return Err((Rejection::Workspace, reason));
        }
    };
    apply_request(d, crew, list, uid, rt, choices, target, scope).map_err(|e| state(&e.to_string()))
}

fn apply_request(
    d: &mut Desk,
    crew: &Crew,
    list: &[Signal],
    uid: &str,
    rt: &Runtime,
    mut choices: Vec<Choice>,
    target: Option<String>,
    scope: Scope,
) -> Result<String> {
    let intent = match scope {
        Scope::One => Intent::One,
        Scope::Pending => Intent::Pending,
        Scope::CurrentTask => Intent::Watch(None),
        Scope::QuarterHour => Intent::Watch(Some(15)),
        Scope::Hour => Intent::Watch(Some(60)),
        Scope::FourHours => Intent::Watch(Some(240)),
        Scope::Stop => Intent::Stop,
        Scope::Unclear => Intent::ConfirmWatch,
    };
    let need_name = target.is_none() && matches!(intent, Intent::Watch(_));
    if let Some(id) = target {
        choices.retain(|c| c.id == id);
        let selected = choices.first().context(
            "That workspace was not available for the original request. Please ask again.",
        )?;
        selected.check(crew, uid, rt)?;
        if matches!(intent, Intent::ConfirmWatch) {
            ensure!(
                selected.task.is_some() && member(crew, &id)?.current_task() == selected.task,
                "The original task is no longer active."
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
                reconfirm: false,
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
    let question = if choices.is_empty() {
        intent
    } else {
        Intent::SelectWorkspace(scope)
    };
    Ok(clarify(d, choices, question, false))
}

fn choice_names(choices: &[Choice]) -> String {
    choices
        .iter()
        .map(|c| {
            if choices
                .iter()
                .any(|other| c.id != other.id && c.name.eq_ignore_ascii_case(&other.name))
            {
                format!("{} ({})", c.name, c.id)
            } else {
                c.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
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
    let names = choice_names(&choices);
    if !proposal {
        d.clarification = Some(Clarification {
            intent,
            choices,
            instance: *INSTANCE,
            reconfirm: false,
            at: now(),
        });
    }
    format!("Which workspace do you mean? {names}")
}
