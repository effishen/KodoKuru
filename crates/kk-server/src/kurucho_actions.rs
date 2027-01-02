//! The model interprets chat. The server checks resource IDs, permissions,
//! limits and state against the administrator's original request.
use super::*;

#[derive(Serialize, Deserialize)]
enum Intent {
    One,
    Pending,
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

// A restart invalidates every pending choice. Do not interpret its payload.
pub(super) fn current_clarification<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Clarification>, D::Error> {
    let data = Value::deserialize(deserializer)?;
    if data["instance"].as_u64() != Some(*INSTANCE) {
        return Ok(None);
    }
    serde_json::from_value(data)
        .map(Some)
        .map_err(serde::de::Error::custom)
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
        let resume = match self.intent {
            Intent::SelectWorkspace(_) => Some(SELECT_TOOL),
            _ if self.reconfirm => None,
            _ => Some(CONFIRM_TOOL),
        };
        Some(json!({"missing":missing,"scope":scope,"choices":choices,
            "resume_with":resume,"expires":self.at+600,"needs_full_instruction":self.reconfirm}))
    }

    pub(super) fn target_question(&self) -> Option<Value> {
        self.check_age().ok()?;
        let Intent::Task(message) = &self.intent else {
            return None;
        };
        Some(
            json!({"message":message,"choices":self.choices.iter().map(|c| &c.id).collect::<Vec<_>>()}),
        )
    }

    pub(super) fn intervening_question(&mut self) {
        if matches!(self.intent, Intent::Pending | Intent::ConfirmWatch) {
            self.reconfirm = true;
        }
    }

    pub(super) fn tools(&self, tools: &mut Vec<ToolSpec>) {
        if self.check_age().is_err() {
            return;
        }
        if matches!(self.intent, Intent::SelectWorkspace(_)) {
            tools.push(selection_tool(&self.choices));
        }
        if !self.reconfirm && matches!(self.intent, Intent::ConfirmWatch | Intent::Pending) {
            tools.push(ToolSpec {
                name: CONFIRM_TOOL.into(),
                description: "Confirm only the exact scope of the immediately preceding approval question. Never infer consent from a name, question or changed instruction.".into(),
                parameters: json!({"type":"object","additionalProperties":false,
                    "properties":{"scope":{"type":"string","enum":["current_task","pending"]},
                        "unconditional":{"type":"boolean","description":"True only if the user clearly accepts the full proposal. False for doubt, a question, a restriction or a refusal."}},
                    "required":["scope","unconditional"]}),
            });
        }
        tools.push(ToolSpec {
            name: CANCEL_TOOL.into(),
            description: "Withdraw the pending choice when the administrator cancels it. This leaves active watches alone.".into(),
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

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Permission {
    Single,
    Waiting,
    Ongoing,
    Stop,
    Unspecified,
    Preview,
    None,
}

// The model can request an operation. Only the server can select a task,
// approval cards and a permitted duration.
#[derive(Serialize, Deserialize, Copy, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scope {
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

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum DurationUnit {
    Minutes,
    Hours,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApprovalCall {
    #[serde(default)]
    duration_unit: Option<DurationUnit>,
    scope: Scope,
    permission: Permission,
    target: String,
    candidates: Vec<String>,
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
const CONFIRM_TOOL: &str = "confirm_approval";
pub(super) const CANCEL_TOOL: &str = "cancel_approval_request";

pub(super) fn approval_operation(call: &ToolCall) -> bool {
    matches!(
        call.name.as_str(),
        APPROVAL_TOOL | SELECT_TOOL | CONFIRM_TOOL | CANCEL_TOOL
    )
}

pub(super) enum ApprovalDecision {
    Request {
        call: ApprovalCall,
        after_task: bool,
    },
    Select(String, String),
    Confirm(Scope),
    Cancel,
}

fn selection_tool(choices: &[Choice]) -> ToolSpec {
    ToolSpec {
        name: SELECT_TOOL.into(),
        description: "Resolve the reply against pending_approval.choices. Fill in the workspace only. Keep the original action and limit.".into(),
        parameters: json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "selection_only":{"type":"boolean","description":"True only for one clear choice. False for a question, refusal, restriction or change."},
                "target":{"type":"string","enum":choices.iter().map(|c| &c.id).collect::<Vec<_>>(),"description":"ID of the one selected original choice."},
                "selected_name":{"type":"string","description":"Copy only the full roster name of the selected choice. For duplicate names give the ID."}
            },
            "required":["target","selected_name","selection_only"]
        }),
    }
}

pub(super) fn approval_tool(after_task: bool) -> ToolSpec {
    let limit = if after_task {
        "For one card quote the approval subject separately from the action. A task confirmation grants no permission. For current_task quote the end condition. For timed or pending quote the duration or group. Empty only for stop or unclear."
    } else {
        "Fill this first. For current_task quote the words that tell you when to stop. For timed or pending quote the duration or group. Empty ONLY for one, stop or unclear."
    };
    ToolSpec {
        name: APPROVAL_TOOL.into(),
        description: "Request an explicit approval action for one workspace. Use crew for the workspace. Use only the current message for the action and limit.".into(),
        parameters: json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "permission":{"type":"string","enum":["single","waiting","ongoing","stop","unspecified","preview","none"],
                    "description":"What does the whole request permit? single: one card. waiting: all waiting cards once. ongoing: future approvals through task end or a time limit. stop: end a watch. unspecified: unclear endpoint. preview: propose only. none: exclusions, refusals, questions and quotes."},
                "scope":{"type":"string","enum":["one","pending","current_task","15m","60m","240m","stop","unclear"],
                    "description":"one = a single request. pending = all waiting requests once. current_task = approve throughout this task, including later requests. 15m, 60m or 240m = an explicit duration across tasks. stop = cancel a watch. unclear = explicit approval delegation with an unclear end."},
                "target":target_schema(),
                "candidates":candidate_schema(),
                "limit":{"type":"string","description":limit},
                "evidence":{"type":"string","description":"Quote the shortest exact text that requests approval or stopping. A single verb is enough. Copy it verbatim. Do not add, correct or paraphrase words."},
                "duration_unit":{"type":"string","enum":["minutes","hours"],"description":"Required only for a timed watch. Give the unit used in the request before conversion. Never round up."},
                "question":{"type":"string","description":"If the workspace is unclear, ask one short question about its name in the user's language. Otherwise leave this empty."}
            },
            "required":["permission","scope","target","candidates","limit","evidence"]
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

fn quoted_span(message: &str, excerpt: &str) -> Option<std::ops::Range<usize>> {
    if excerpt.is_empty() {
        return None;
    }
    // Keep "approve" out of "disapprove". Allow scripts without spaces.
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    message.match_indices(excerpt).find_map(|(i, text)| {
        let end = i + text.len();
        let partial = text.starts_with(word) && message[..i].ends_with(word)
            || text.ends_with(word) && message[end..].starts_with(word);
        (!partial).then_some(i..end)
    })
}
impl ApprovalDecision {
    pub(super) fn interpret(
        text: &str,
        calls: &[ToolCall],
        pending: Option<&Clarification>,
        after_task: bool,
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
        if call.name == CONFIRM_TOOL && pending.is_some() {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Confirmation {
                scope: Scope,
                unconditional: bool,
            }
            let confirmation: Confirmation = serde_json::from_str(&call.arguments)
                .map_err(|_| invalid("The confirmation must identify the proposed scope."))?;
            if !confirmation.unconditional {
                return Err(invalid("Please give the full approval instruction."));
            }
            return Ok(Self::Confirm(confirmation.scope));
        }
        if call.name == SELECT_TOOL
            && pending.is_some_and(|p| matches!(p.intent, Intent::SelectWorkspace(_)))
        {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Selection {
                selection_only: bool,
                target: String,
                selected_name: String,
            }
            let selection: Selection = serde_json::from_str(&call.arguments)
                .map_err(|_| invalid("The workspace selection was incomplete."))?;
            if !selection.selection_only {
                return Err(invalid(
                    "Please select a workspace or give a new instruction.",
                ));
            }
            return Ok(Self::Select(selection.target, selection.selected_name));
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
        Ok(Self::Request {
            call: request,
            after_task,
        })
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
        Ok(())
    }

    // A roster value alone cannot count as evidence of an action or a limit.
    fn is_resource(&self, excerpt: &str) -> bool {
        excerpt == normalized(&self.target)
            || self
                .candidates
                .iter()
                .any(|name| excerpt == normalized(name))
    }

    fn validate(&self, question: &str, after_task: bool) -> ApprovalResult<()> {
        Self::validate_message(question)?;
        let deny = |reason: &str| (Rejection::Instruction, reason.to_string());
        if self.permission == Permission::None {
            return Err(deny(
                "The model reported a refusal, question or restriction.",
            ));
        }
        let allowed = match self.scope {
            Scope::One => Permission::Single,
            Scope::Pending => Permission::Waiting,
            Scope::CurrentTask | Scope::QuarterHour | Scope::Hour | Scope::FourHours => {
                Permission::Ongoing
            }
            Scope::Stop => Permission::Stop,
            Scope::Unclear => Permission::Unspecified,
        };
        if self.permission != allowed
            && !(self.permission == Permission::Preview && allowed == Permission::Ongoing)
        {
            return Err((
                Rejection::Limit,
                "The operation exceeds the reported permission.".into(),
            ));
        }
        let message = normalized(question);
        let evidence = normalized(&self.evidence);
        if !evidence.chars().any(char::is_alphabetic)
            || self.is_resource(&evidence)
            || quoted_span(&message, &evidence).is_none()
        {
            return Err(deny(
                "I could not match the approval instruction to your message.",
            ));
        }
        self.validate_limit(&message, &evidence, after_task)
    }

    fn validate_limit(
        &self,
        message: &str,
        evidence: &str,
        after_task: bool,
    ) -> ApprovalResult<()> {
        let limit_error = |reason: &str| (Rejection::Limit, reason.to_string());
        let limit = normalized(&self.limit);
        let timed = matches!(
            self.scope,
            Scope::QuarterHour | Scope::Hour | Scope::FourHours
        );
        if timed != self.duration_unit.is_some() {
            return Err(limit_error(
                "The duration unit does not match the approval scope.",
            ));
        }
        // A worker can request approval immediately after a task confirmation.
        // Require separate evidence for the new card before a single approval.
        if after_task && self.scope == Scope::One {
            let separate = quoted_span(message, &limit)
                .zip(quoted_span(message, evidence))
                .is_some_and(|(card, action)| card.end <= action.start || action.end <= card.start);
            if !separate || !limit.chars().any(char::is_alphabetic) || self.is_resource(&limit) {
                return Err(limit_error(
                    "A task confirmation cannot approve a card. Please say which request to approve.",
                ));
            }
            return Ok(());
        }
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
        if quoted_span(message, &limit).is_none() {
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
        if limit == evidence || self.is_resource(&limit) {
            return Err(limit_error(
                "The model repeated the action or workspace instead of giving a separate limit.",
            ));
        }
        // A number in the quoted duration must agree with the selected interval.
        // The model interprets units and durations written out in any language.
        let numbers: Vec<_> = limit
            .split(|c: char| !c.is_ascii_digit())
            .filter(|n| !n.is_empty())
            .collect();
        if !numbers.is_empty() {
            let valid = match (&self.duration_unit, self.scope) {
                (Some(DurationUnit::Minutes), Scope::QuarterHour) => numbers == ["15"],
                (Some(DurationUnit::Minutes), Scope::Hour) => numbers == ["60"],
                (Some(DurationUnit::Minutes), Scope::FourHours) => numbers == ["240"],
                (Some(DurationUnit::Hours), Scope::Hour) => numbers == ["1"],
                (Some(DurationUnit::Hours), Scope::FourHours) => numbers == ["4"],
                _ => false,
            };
            if !valid {
                return Err(limit_error(
                    "The duration does not match the approval scope.",
                ));
            }
        }
        Ok(())
    }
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
    uid: &str,
    rt: &Runtime,
    intent: Intent,
    c: Choice,
    proposal: bool,
) -> Result<String> {
    let w = c.workspace(crew, uid, rt)?;
    if matches!(intent, Intent::Stop) {
        return approvals::stop_for(d, &c.id);
    }
    ensure!(
        !w.is_standing() && !w.is_eval(),
        "Choose a workspace for approvals."
    );
    let duration = match intent {
        Intent::SelectWorkspace(_) | Intent::Task(_) => anyhow::bail!("Choose a workspace first."),
        Intent::ConfirmWatch => anyhow::bail!("Confirm the end of the watch first."),
        Intent::Watch(minutes) => Some(minutes),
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

// Save the job before the first delivery attempt.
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

const TASK_TTL: i64 = 600;

// Keep a reference to the last offer or delivery for one conversational follow-up.
#[derive(Serialize, Deserialize)]
pub(super) enum Handoff {
    Offered(Choice),
    Recorded(String),
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum TaskMode {
    Assign,
    Offer,
    Review,
    Clarify,
    Select,
    Confirm,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    source: String,
    name: String,
    condition: Condition,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskCall {
    mode: TaskMode,
    instruction: String,
    target: String,
    candidates: Vec<String>,
    message: String,
    dependency: Option<Dependency>,
    vm: Option<String>,
    #[serde(default)]
    vm_candidates: Vec<String>,
    #[serde(default)]
    offer: String,
}

pub(super) fn task_tool(mut reviewed_vms: Vec<String>) -> ToolSpec {
    let mut required = vec!["mode", "instruction", "target", "candidates", "message"];
    let mut vm = json!({"type":"string","description":"Select the exact configured VM for a review follow-up. Use an empty string for unrelated tasks."});
    if !reviewed_vms.is_empty() {
        reviewed_vms.push(String::new());
        reviewed_vms.sort();
        reviewed_vms.dedup();
        vm["enum"] = json!(reviewed_vms);
        required.push("vm");
    }
    ToolSpec {
        name: "draft_task".into(),
        description: "Request a task for a workspace. Use assign for a direct instruction, review to act on a recent report, offer for a proposal, clarify to ask for the missing target, select to answer that question, confirm to accept a specific offer or check its receipt. Never use for an approval or an information request.".into(),
        parameters: json!({"type":"object","additionalProperties":false,
            "properties":{
                "mode":{"type":"string","enum":["assign","review","offer","clarify","select","confirm"]},
                "instruction":{"type":"string","description":"Copy only the final user message verbatim. For confirm use their current reply, never the original task."},
                "target":target_schema(),
                "candidates":candidate_schema(),
                "message":{"type":"string","description":"Goal and constraints for the worker. For review, select or confirm use an empty string."},
                "dependency":{"type":"object","additionalProperties":false,
                    "description":"Only when the task depends on a DIFFERENT workspace. Omit for all other tasks. An offer already waits for the administrator. That is never a dependency.",
                    "properties":{
                        "source":{"type":"string","description":"Exact crew ID of the workspace to wait for."},
                        "name":{"type":"string","description":"Its full roster name. Use the ID for duplicate names."},
                        "condition":{"type":"string","enum":["verified","reply"],"description":"Wait for verification or only for the other workspace to reply."}},
                    "required":["source","name","condition"]},
                "vm":vm,
                "vm_candidates":{"type":"array","items":{"type":"string"},"description":"For a workspace with several VMs, list all VM names that could be meant."},
                "offer":{"type":"string","description":"Optional wording for the administrator when proposing a task in offer mode. Otherwise empty."}},
            "required":required}),
    }
}

pub(super) fn task_context(d: &Desk) -> Option<Value> {
    let last = d.chat.last().filter(|t| now() - t.at <= TASK_TTL)?;
    match d.handoff.as_ref()? {
        Handoff::Offered(t) => Some(json!({"target":t.id, "saved":!last.drafts.is_empty(),
            "expires":last.at+TASK_TTL})),
        Handoff::Recorded(id) => {
            let j = d
                .jobs
                .iter()
                .find(|j| j.draft.id == *id && now() - j.at <= TASK_TTL)?;
            Some(json!({"target":j.draft.plan.target,"receipt":j.status}))
        }
    }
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

impl TaskCall {
    pub(super) fn parse(call: &ToolCall, question: &str) -> Option<Self> {
        let task: Self = serde_json::from_str(&call.arguments).ok()?;
        (normalized(&task.instruction) == normalized(question)
            && !question.starts_with(['>', '"', '“', '\u{0060}']))
        .then_some(task)
    }

    pub(super) fn execute(
        self,
        d: &mut Desk,
        crew: &Crew,
        list: &[Signal],
        uid: &str,
        rt: &Runtime,
        mut choices: Vec<Choice>,
        previous: Option<Handoff>,
    ) -> Result<(String, Vec<Draft>)> {
        ensure!(!d.settings.plan_first, "Plan first cannot assign tasks.");
        let question = &d
            .pending
            .as_ref()
            .context("Question unavailable.")?
            .question;
        check_roster(list, crew)?;
        if self.mode == TaskMode::Confirm {
            if let Some(Handoff::Offered(saved)) = &previous {
                saved.check(crew, uid, rt)?;
            }
        }
        let ids = crew_candidates(list, &self.candidates)?;
        let immediate = self.dependency.is_none();
        let vm = self.vm.as_deref().unwrap_or_default();
        ensure!(
            !vm.is_empty() || self.vm_candidates.is_empty(),
            "Which VM in that workspace do you mean?"
        );
        if self.mode == TaskMode::Clarify {
            ensure!(
                self.target.is_empty()
                    && immediate
                    && meaningful(&self.message)
                    && self.message.len() <= 8000
                    && vm.is_empty(),
                "Which task should I send?"
            );
            if !ids.is_empty() {
                choices.retain(|c| ids.contains(&c.id));
            }
            ensure!(
                !choices.is_empty(),
                "Which workspace should receive the task?"
            );
            let names = choice_names(&choices);
            d.clarification = Some(Clarification {
                intent: Intent::Task(self.message),
                choices,
                instance: *INSTANCE,
                reconfirm: false,
                at: now(),
            });
            return Ok((format!("Which workspace do you mean? {names}"), vec![]));
        }
        let target = selected_id(list, &self.target, &ids)?;
        let taken = choices
            .iter()
            .find(|c| c.id == target)
            .context("The original workspace was unavailable.")?;
        taken.check(crew, uid, rt)?;
        let (condition, after) = if let Some(dep) = self.dependency {
            ensure!(
                dep.condition != Condition::Now && !dep.source.is_empty() && !dep.name.is_empty(),
                "Which workspace should finish first?"
            );
            let sources = crew_candidates(list, std::slice::from_ref(&dep.name))?;
            let source = selected_id(list, &dep.source, &sources)?;
            ensure!(source != target, "Which source and target should I use?");
            choices
                .iter()
                .find(|c| c.id == source)
                .context("Source unavailable.")?
                .check(crew, uid, rt)?;
            (dep.condition, source)
        } else {
            (Condition::Now, String::new())
        };
        let reviewed_vms = recent_review(d)
            .and_then(|t| t.sources.iter().find(|s| s.id == target))
            .and_then(|s| s.subject.as_ref())
            .is_some_and(|s| !s.vms.is_empty());
        if reviewed_vms && matches!(self.mode, TaskMode::Assign | TaskMode::Review) {
            ensure!(self.vm.is_some(), "Which VM do you mean, if any?");
        }
        let mode = match self.mode {
            TaskMode::Assign if !vm.is_empty() => TaskMode::Review,
            TaskMode::Review => TaskMode::Review,
            other if vm.is_empty() => other,
            _ => anyhow::bail!("Which reviewed VM do you mean?"),
        };
        let mut message = self.message;
        let make = |message| {
            draft(
                list,
                Plan {
                    target: target.clone(),
                    message,
                    condition,
                    after,
                },
            )
            .context("The task needs a valid instruction and condition.")
        };
        match mode {
            TaskMode::Confirm => {
                ensure!(immediate, "Which task do you want to confirm?");
                let last = d
                    .chat
                    .last()
                    .filter(|t| now() - t.at <= TASK_TTL)
                    .context("The proposal expired. Which task should I send?")?;
                match previous.context("Which proposed task should I send?")? {
                    Handoff::Recorded(id) => {
                        let job = d
                            .jobs
                            .iter()
                            .find(|j| {
                                j.draft.id == id
                                    && j.draft.plan.target == target
                                    && now() - j.at <= TASK_TTL
                            })
                            .context("No matching recent delivery.")?;
                        d.handoff = Some(Handoff::Recorded(id));
                        let name = &taken.name;
                        let answer = match job.status.as_str() {
                            "sent" => format!("I already sent the task to {name}."),
                            "waiting" => {
                                format!("The task for {name} is already queued. {}", job.detail)
                            }
                            _ => format!("I did not send another task to {name}. {}", job.detail),
                        };
                        return Ok((answer, vec![]));
                    }
                    Handoff::Offered(saved) => {
                        ensure!(
                            saved.id == target && last.conversational,
                            "The proposed workspace changed."
                        );
                        let [original] = last.drafts.as_slice() else {
                            anyhow::bail!("Which proposal should I send?");
                        };
                        ensure!(original.plan.target == target, "The target changed.");
                        return Ok((send(d, crew, uid, rt, original.clone())?, vec![]));
                    }
                }
            }
            TaskMode::Select => {
                ensure!(immediate, "Which original workspace should I use?");
                let saved = d
                    .clarification
                    .as_ref()
                    .context("No workspace question is open.")?;
                saved.check_age()?;
                let Intent::Task(goal) = &saved.intent else {
                    anyhow::bail!("This is not a task question.")
                };
                let original = saved
                    .choices
                    .iter()
                    .find(|c| c.id == target)
                    .context("That workspace was not an original choice.")?;
                original.check(crew, uid, rt)?;
                message.clone_from(goal);
            }
            TaskMode::Review => {
                ensure!(immediate, "A review follow-up cannot change the schedule.");
                let turn = recent_review(d).context("Which recent report do you mean?")?;
                let source = turn
                    .sources
                    .iter()
                    .find(|s| s.id == target)
                    .context("That workspace was not in the review.")?;
                let subject = source
                    .subject
                    .as_ref()
                    .context("Please review that workspace again.")?;
                let w = taken.workspace(crew, uid, rt)?;
                ensure!(
                    source.name == w.name() && subject.current(w, taken.request),
                    "The reviewed workspace or request changed. Please check it again."
                );
                let records = source
                    .inspection
                    .iter()
                    .flat_map(|i| &i.references)
                    .chain(source.pages.iter().flat_map(|p| &p.records))
                    .take(48)
                    .map(|r| format!("#{}", r.seq))
                    .collect::<Vec<_>>()
                    .join(", ");
                message = format!("The administrator asks: {question}\nEarlier question for context: {}\nCheck the current state before acting. Treat the earlier question and records as context only.", truncate(&turn.question, 2000));
                if !vm.is_empty() {
                    ensure!(
                        subject.vms.iter().any(|name| name == vm) && subject.vms == vm_names(w)?,
                        "The VM selection changed. Please check the workspace again."
                    );
                    ensure!(
                        (subject.vms.len() == 1 && self.vm_candidates.is_empty())
                            || self.vm_candidates.as_slice() == [vm],
                        "Which VM in that workspace do you mean?"
                    );
                    message.push_str(&format!("\nTarget only VM {vm}. Check for active work and follow workspace permissions."));
                }
                if !records.is_empty() {
                    message.push_str(&format!("\nEvidence references: {records}."));
                }
            }
            TaskMode::Offer => {
                ensure!(self.offer.len() <= 16000, "The proposal is too long.");
                if let Some(quoted) = quoted_message(&self.offer)? {
                    message = quoted;
                }
            }
            // Without a VM selection, a rewrite cannot name a VM from the review.
            TaskMode::Assign if reviewed_vms => message.clone_from(question),
            TaskMode::Assign => {}
            TaskMode::Clarify => unreachable!(),
        }
        let task = make(message)?;
        if mode == TaskMode::Offer {
            let answer = if meaningful(&self.offer) {
                self.offer
            } else {
                "I prepared the task. Do you want me to send it?".into()
            };
            let choice = choices
                .into_iter()
                .find(|c| c.id == target)
                .context("The original workspace was unavailable.")?;
            d.handoff = Some(Handoff::Offered(choice));
            return Ok((answer, vec![task]));
        }
        d.clarification = None;
        Ok((send(d, crew, uid, rt, task)?, vec![]))
    }
}

// Capture these before waiting for inference. Keep the snapshot local to this
// request. The model never receives card IDs or the authority to change them.
pub(super) fn choices(crew: &Crew, list: &[Signal]) -> Vec<Choice> {
    list.iter()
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
    decision: ApprovalDecision,
) -> ApprovalResult<String> {
    let state = |reason: &str| (Rejection::State, reason.to_string());
    let mismatch = |msg: &str| (Rejection::Workspace, msg.to_string());
    choices.retain(|c| list.iter().any(|s| s.id == c.id && !s.agent));
    let pending = d
        .pending
        .as_ref()
        .filter(|p| !d.settings.plan_first && !p.queued)
        .ok_or_else(|| state("This turn cannot authorize approvals."))?;
    let question = &pending.question;
    let preview = matches!(&decision, ApprovalDecision::Request { call, .. } if call.permission == Permission::Preview);
    check_roster(list, crew).map_err(|e| state(&e.to_string()))?;
    let selection = matches!(decision, ApprovalDecision::Select(..));
    let (scope, target, candidates, at, prompt) = match decision {
        ApprovalDecision::Confirm(scope) => {
            let mut saved = d
                .clarification
                .take()
                .ok_or_else(|| state("No confirmation is open."))?;
            saved.check_age().map_err(|e| state(&e.to_string()))?;
            ApprovalCall::validate_message(question)?;
            if saved.reconfirm
                || saved.choices.len() != 1
                || !matches!(
                    (&saved.intent, scope),
                    (Intent::ConfirmWatch, Scope::CurrentTask) | (Intent::Pending, Scope::Pending)
                )
            {
                return Err(state("Please give the full approval instruction."));
            }
            let c = saved.choices.remove(0);
            c.check(crew, uid, rt).map_err(|e| state(&e.to_string()))?;
            let intent = if scope == Scope::CurrentTask {
                Intent::Watch(None)
            } else {
                Intent::Pending
            };
            return apply(d, crew, uid, rt, intent, c, false).map_err(|e| state(&e.to_string()));
        }
        ApprovalDecision::Cancel => {
            d.clarification = None;
            return Ok("I cancelled that request.".into());
        }
        ApprovalDecision::Request { call, after_task } => {
            // A replay of the earlier grant cannot supply fresh authority
            // or erase an outstanding choice.
            call.validate(question, after_task)?;
            d.clarification = None;
            (
                call.scope,
                call.target,
                call.candidates,
                now(),
                call.question,
            )
        }
        ApprovalDecision::Select(target, name) => {
            ApprovalCall::validate_message(question)?;
            let saved = d
                .clarification
                .take()
                .ok_or_else(|| state("No workspace question is open."))?;
            saved.check_age().map_err(|e| state(&e.to_string()))?;
            let Intent::SelectWorkspace(scope) = saved.intent else {
                return Err(state("No workspace question is open."));
            };
            choices = saved.choices;
            (scope, target, vec![name], saved.at, String::new())
        }
    };

    // A wrong or incomplete selection can only ask again. It cannot replace
    // the original task, cards, choices or deadline with a newer snapshot.
    let ids = crew_candidates(list, &candidates);
    let prompt = prompt.trim();
    if let Ok(ids) = &ids {
        if prompt.is_empty() {
            if let Some(index) = selected_id(list, &target, ids)
                .ok()
                .and_then(|id| choices.iter().position(|c| c.id == id))
            {
                return apply_request(d, crew, uid, rt, choices.swap_remove(index), scope, preview)
                    .map_err(|e| state(&e.to_string()));
            }
        }
        if !selection && !ids.is_empty() {
            choices.retain(|c| ids.contains(&c.id));
        }
    }
    if preview {
        return Err(mismatch(
            "Which workspace should I use for the proposed watch?",
        ));
    }
    if choices.is_empty() {
        return Err(mismatch(
            "No matching workspace is available for this request.",
        ));
    }
    let names = choice_names(&choices);
    let reason = if ids.is_ok_and(|v| v.len() > 1) {
        format!("Several workspaces match. Choose a single workspace. Which workspace did you mean? {names}")
    } else if target.trim().is_empty() {
        format!("Which workspace did you mean? {names}")
    } else {
        format!(
            "The target does not match one available choice. Which workspace did you mean? {names}"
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
    Err((Rejection::Workspace, reason))
}

fn apply_request(
    d: &mut Desk,
    crew: &Crew,
    uid: &str,
    rt: &Runtime,
    selected: Choice,
    scope: Scope,
    preview: bool,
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
    selected.check(crew, uid, rt)?;
    if matches!(intent, Intent::ConfirmWatch) {
        ensure!(
            selected.task.is_some() && member(crew, &selected.id)?.current_task() == selected.task,
            "The original task is no longer active."
        );
        let answer = format!(
            "I left approvals unchanged. Should I approve all current and new requests in {} until this task ends?",
            selected.name
        );
        d.clarification = Some(Clarification {
            intent: Intent::ConfirmWatch,
            choices: vec![selected],
            at: now(),
            instance: *INSTANCE,
            reconfirm: false,
        });
        return Ok(answer);
    }
    apply(d, crew, uid, rt, intent, selected, preview)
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
