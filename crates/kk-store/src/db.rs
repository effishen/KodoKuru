//! SQLite event store for one workspace (`kodokuru.db`). Events are the
//! source of truth; small projection tables are kept in the same
//! transaction for fast queries.

use anyhow::{Context, Result};
use kk_core::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

/// Counts only. No messages, request bodies or model output.
#[derive(serde::Serialize)]
pub struct EngineUsage {
    agent_id: String,
    agent: String,
    engine: String,
    calls: u64,
    input: Option<u64>,
    output: Option<u64>,
    cached: Option<u64>,
    partial: u64,
}

/// Status of the latest request, without any conversation or tool text.
#[derive(Default)]
pub struct RequestProgress {
    pub revision: i64,
    pub changed: i64,
    pub request: i64,
    pub replied: bool,
    pub verification: Option<VerificationStatus>,
    pub check_method: Option<String>,
}

/// Chat can fetch large tool arguments and results by sequence when opened.
#[derive(serde::Serialize)]
pub struct HistoryEvent {
    #[serde(flatten)]
    pub event: Event,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

/// Keep short fields for the tool heading. Fetch the original event for the body.
fn argument_preview(raw: &str) -> String {
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_str(raw) else {
        return String::new();
    };
    for value in fields.values_mut() {
        if let serde_json::Value::String(s) = value {
            if let Some((end, _)) = s.char_indices().nth(160) {
                s.truncate(end);
                s.push('…');
            }
        }
    }
    let preview = serde_json::Value::Object(fields).to_string();
    if preview.len() <= 1024 {
        preview
    } else {
        String::new()
    }
}

fn defer_tool_details(kind: &mut EventKind) -> bool {
    match kind {
        EventKind::ToolResult { output, .. } if output.len() > 512 => {
            *output = String::new();
            true
        }
        EventKind::Assistant { tool_calls, .. } => {
            let mut deferred = false;
            for call in tool_calls.iter_mut().filter(|c| c.arguments.len() > 1024) {
                call.arguments = argument_preview(&call.arguments);
                deferred = true;
            }
            deferred
        }
        _ => false,
    }
}

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL,
    agent_id TEXT,
    visibility TEXT NOT NULL,
    type TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS events_agent ON events(agent_id, seq);
CREATE INDEX IF NOT EXISTS events_rewinds ON events(seq) WHERE type='rewind';
CREATE TABLE IF NOT EXISTS agents (id TEXT PRIMARY KEY, created_seq INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tasks (id TEXT PRIMARY KEY, num INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS checklists (agent_id TEXT PRIMARY KEY, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS world_state (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS run_states (agent_id TEXT PRIMARY KEY, data TEXT NOT NULL);
"#;

fn row_to_event(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(i64, String, Option<String>, String, String)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn decode(raw: (i64, String, Option<String>, String, String)) -> Result<Event> {
    let (seq, ts, agent_id, vis, data) = raw;
    let kind: EventKind =
        serde_json::from_str(&data).with_context(|| format!("decode event {seq}"))?;
    Ok(Event {
        seq,
        ts: chrono::DateTime::parse_from_rfc3339(&ts)?.with_timezone(&chrono::Utc),
        agent_id,
        visibility: if vis == "internal" {
            Visibility::Internal
        } else {
            Visibility::Public
        },
        kind,
    })
}

fn type_name(kind: &EventKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_default()
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        let version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key='schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match version.as_deref().map(str::parse::<u32>) {
            None => {
                conn.execute(
                    "INSERT INTO meta(key,value) VALUES('schema',?1)",
                    params![WORKSPACE_SCHEMA_VERSION.to_string()],
                )?;
            }
            Some(Ok(v)) if v > WORKSPACE_SCHEMA_VERSION => {
                anyhow::bail!("workspace database schema {v} is newer than this KodoKuru supports")
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => anyhow::bail!("bad schema version: {e}"),
        }
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Append an event and update projections atomically.
    pub fn append(&self, ev: NewEvent) -> Result<Event> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let event = Self::insert(&tx, ev)?;
        tx.commit()?;
        Ok(event)
    }

    /// Commit the delivery receipt together with its message. A restart
    /// between this commit and the scheduler update cannot duplicate it.
    pub fn deliver_once(&self, key: &str, revision: i64, ev: NewEvent) -> Result<Event> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let tip: i64 = tx.query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |r| r.get(0))?;
        anyhow::ensure!(
            tip == revision,
            "The workspace changed. Check its status again."
        );
        let event = Self::insert(&tx, ev)?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)",
            params![key, event.seq.to_string()],
        )?;
        tx.commit()?;
        Ok(event)
    }

    fn insert(tx: &Connection, ev: NewEvent) -> Result<Event> {
        let ts = now();
        let data = serde_json::to_string(&ev.kind)?;
        let vis = match ev.visibility {
            Visibility::Public => "public",
            Visibility::Internal => "internal",
        };
        tx.execute(
            "INSERT INTO events(ts, agent_id, visibility, type, data) VALUES (?1,?2,?3,?4,?5)",
            params![ts.to_rfc3339(), ev.agent_id, vis, type_name(&ev.kind), data],
        )?;
        let seq = tx.last_insert_rowid();
        match &ev.kind {
            EventKind::AgentCreated { agent } => {
                tx.execute(
                    "INSERT OR REPLACE INTO agents(id, created_seq, data) VALUES (?1,?2,?3)",
                    params![agent.id, seq, serde_json::to_string(agent)?],
                )?;
            }
            EventKind::TaskUpsert { task } => {
                let num: i64 = task.id.trim_start_matches("T-").parse().unwrap_or(0);
                tx.execute(
                    "INSERT OR REPLACE INTO tasks(id, num, data) VALUES (?1,?2,?3)",
                    params![task.id, num, serde_json::to_string(task)?],
                )?;
            }
            EventKind::Checklist { items } => {
                if let Some(a) = &ev.agent_id {
                    tx.execute(
                        "INSERT OR REPLACE INTO checklists(agent_id, data) VALUES (?1,?2)",
                        params![a, serde_json::to_string(items)?],
                    )?;
                }
            }
            EventKind::Rewind {
                conversation: true,
                to_seq,
                ..
            } => {
                tx.execute(
                    "DELETE FROM meta WHERE key='latest_reply' AND CAST(value AS INTEGER)>?1",
                    [to_seq],
                )?;
            }
            EventKind::StateSet { key, value } => {
                if value.is_null() {
                    tx.execute("DELETE FROM world_state WHERE key=?1", params![key])?;
                } else {
                    tx.execute(
                        "INSERT OR REPLACE INTO world_state(key, value, updated_at) VALUES (?1,?2,?3)",
                        params![key, serde_json::to_string(value)?, ts.to_rfc3339()],
                    )?;
                }
            }
            EventKind::RunState { state } => {
                if let Some(a) = &ev.agent_id {
                    tx.execute(
                        "INSERT OR REPLACE INTO run_states(agent_id, data) VALUES (?1,?2)",
                        params![a, serde_json::to_string(state)?],
                    )?;
                }
            }
            _ => {}
        }
        Ok(Event {
            seq,
            ts,
            agent_id: ev.agent_id,
            visibility: ev.visibility,
            kind: ev.kind,
        })
    }

    /// Call only when the main agent accepts a final reply. A CLI can
    /// append a separate empty event for usage after the visible message.
    pub fn record_reply(&self, agent: &str, after: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO meta(key, value)
             SELECT 'latest_reply', seq FROM events
             WHERE agent_id=?1 AND seq>?2 AND visibility='public' AND type='assistant'
               AND json_extract(data,'$.cut_off') IS NULL
               AND coalesce(json_array_length(data,'$.tool_calls'),0)=0
               AND length(trim(json_extract(data,'$.content'), char(9,10,13,32)))>0
             ORDER BY seq DESC LIMIT 1",
            params![agent, after],
        )?;
        Ok(())
    }

    pub fn unread_reply(&self, user: &str) -> Result<Option<i64>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key='latest_reply'
             AND value<>coalesce((SELECT value FROM meta WHERE key=?1),'')",
                [format!("reply_read:{user}")],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// A late read from another tab must never clear a newer reply.
    pub fn mark_reply_read(&self, user: &str, seq: i64) -> Result<bool> {
        Ok(self.conn().execute(
            "INSERT OR REPLACE INTO meta(key, value)
             SELECT ?1, value FROM meta WHERE key='latest_reply' AND value=?2",
            params![format!("reply_read:{user}"), seq.to_string()],
        )? == 1)
    }

    /// Walk backwards only to the current request. A rewind invalidates
    /// earlier evidence, even when the previous answer is visible again.
    pub fn request_progress(&self, agent: &str) -> Result<RequestProgress> {
        let conn = self.conn();
        let mut p = RequestProgress::default();
        if let Some((seq, ts)) = conn
            .query_row(
                "SELECT seq, ts FROM events ORDER BY seq DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            p.revision = seq;
            p.changed = chrono::DateTime::parse_from_rfc3339(&ts)?.timestamp();
        }
        let mut st = conn.prepare(
            "SELECT seq, type,
                 CASE type WHEN 'message' THEN json_extract(data,'$.from.kind')
                           WHEN 'verification' THEN json_extract(data,'$.status') END,
                 CASE WHEN type='assistant' THEN
                    json_extract(data,'$.cut_off') IS NULL AND
                    coalesce(json_array_length(data,'$.tool_calls'),0)=0 AND
                    length(trim(json_extract(data,'$.content')))>0 ELSE 0 END,
                 CASE WHEN type='verification' THEN json_extract(data,'$.method') END
             FROM events WHERE type='rewind' OR
                (agent_id=?1 AND type IN ('message','assistant','verification'))
             ORDER BY seq DESC",
        )?;
        let mut rows = st.query([agent])?;
        let mut answer = None;
        while let Some(row) = rows.next()? {
            match row.get::<_, String>(1)?.as_str() {
                "rewind" => break,
                "message" if row.get::<_, String>(2)? != "harness" => {
                    p.request = row.get(0)?;
                    p.replied = answer.unwrap_or(false);
                    break;
                }
                "verification" if answer.is_none() && p.verification.is_none() => {
                    p.verification = Some(serde_json::from_value(row.get::<_, String>(2)?.into())?);
                    p.check_method = row.get(4)?;
                }
                "assistant" if answer.is_none() => answer = Some(row.get::<_, bool>(3)?),
                _ => {}
            }
        }
        if !p.replied {
            p.verification = None;
            p.check_method = None;
        }
        Ok(p)
    }

    /// Latest saved context for this agent, without tool output or a rewound summary.
    pub fn latest_summary(&self, agent: &str) -> Result<Option<Event>> {
        let hidden = self.rewound_ranges()?;
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events
             WHERE agent_id=?1 AND visibility='public' AND type='compaction' ORDER BY seq DESC",
        )?;
        for row in st.query_map([agent], row_to_event)? {
            let raw = row?;
            if !hidden.iter().any(|(a, b)| *a < raw.0 && raw.0 < *b) {
                return Ok(Some(decode(raw)?));
            }
        }
        Ok(None)
    }

    /// Recent public exchanges for an admin's explicit project lookup.
    /// Filter in SQLite so tool payloads and private reasoning are never loaded.
    pub fn recent_exchanges(&self, agent: &str) -> Result<Vec<(String, String)>> {
        let hidden = self.rewound_ranges()?;
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, type, CASE WHEN type='message' THEN json_extract(data,'$.text')
                                    ELSE json_extract(data,'$.content') END
             FROM events WHERE agent_id=?1 AND visibility='public' AND
              ((type='message' AND json_extract(data,'$.from.kind') IN ('user','workspace'))
                OR (type='assistant' AND json_extract(data,'$.cut_off') IS NULL
                    AND coalesce(json_array_length(data,'$.tool_calls'),0)=0
                    AND length(trim(json_extract(data,'$.content')))>0))
             ORDER BY seq DESC LIMIT 24",
        )?;
        let mut rows = st.query([agent])?;
        let mut exchanges = Vec::new();
        while let Some(row) = rows.next()? {
            let seq = row.get::<_, i64>(0)?;
            if !hidden.iter().any(|(a, b)| *a < seq && seq < *b) {
                exchanges.push((row.get(1)?, row.get(2)?));
                if exchanges.len() == 4 {
                    break;
                }
            }
        }
        exchanges.reverse();
        Ok(exchanges)
    }

    /// Scan public evidence from newest to oldest without retaining an entire
    /// conversation or projecting tool output, reasoning or helper messages.
    /// Release the store lock between pages so a live workspace can write.
    pub fn visit_project_history(
        &self,
        agent: &str,
        only: Option<i64>,
        mut visit: impl FnMut(Event),
    ) -> Result<()> {
        let mut through = only.unwrap_or(self.last_seq()?);
        let lower = only.unwrap_or(1).max(1);
        let hidden = self.rewound_ranges()?;
        let mut ledger = std::collections::HashSet::new();
        while through >= lower {
            let page = {
                let conn = self.conn();
                let mut st = conn.prepare_cached(
                    "SELECT seq, ts, agent_id, visibility,
                        CASE type WHEN 'assistant' THEN json_remove(data,'$.reasoning') ELSE data END
                     FROM events WHERE seq BETWEEN ?3 AND ?1 AND visibility='public' AND
                     ((agent_id IS NULL AND type='ledger_entry') OR
                      (agent_id=?2 AND (
                        type IN ('verification','attachment','checklist') OR
                        (type='message' AND json_extract(data,'$.from.kind') IN ('user','workspace')
                          AND coalesce(json_extract(data,'$.kind.kind'),'chat')='chat') OR
                        (type='assistant' AND json_extract(data,'$.cut_off') IS NULL
                          AND coalesce(json_array_length(data,'$.tool_calls'),0)=0
                          AND length(trim(json_extract(data,'$.content')))>0))))
                     ORDER BY seq DESC LIMIT 128",
                )?;
                let mut rows = st.query(params![through, agent, lower])?;
                let mut page = Vec::new();
                let mut bytes = 0;
                while let Some(row) = rows.next()? {
                    let raw = row_to_event(row)?;
                    bytes += raw.4.len();
                    page.push(raw);
                    if bytes >= 512 * 1024 {
                        break;
                    }
                }
                page
            };
            let Some(last) = page.last() else { break };
            through = last.0 - 1;
            for raw in page {
                if hidden.iter().any(|(a, b)| *a < raw.0 && raw.0 < *b) {
                    continue;
                }
                let event = decode(raw)?;
                if let EventKind::LedgerEntry { entry } = &event.kind {
                    if !ledger.insert(entry.id.clone()) {
                        continue;
                    }
                }
                visit(event);
            }
        }
        Ok(())
    }

    /// Return the next public records for a read-only project review.
    /// Keep the cursor stable while the workspace appends new events.
    pub fn review_page(&self, through: i64) -> Result<Vec<Event>> {
        let hidden = self.rewound_ranges()?;
        let mut through = through;
        let mut page = Vec::new();
        let mut size = 0;
        while through > 0 && page.is_empty() {
            let conn = self.conn();
            let mut st = conn.prepare_cached(
                "SELECT seq, ts, agent_id, visibility,
                      CASE type WHEN 'assistant' THEN json_remove(data,'$.reasoning') ELSE data END
                 FROM events WHERE seq <= ?1 AND visibility='public' AND (
                    type IN ('verification','attachment','checklist','ledger_entry','tool_result',
                             'approval_requested','approval_resolved','plan_approved','checkpoint',
                             'notice','skill_loaded','skill_saved','env_state','run_state','task_upsert')
                    OR (type='message' AND json_extract(data,'$.from.kind') IN ('user','workspace')
                        AND coalesce(json_extract(data,'$.kind.kind'),'chat')='chat')
                    OR (type='assistant' AND json_extract(data,'$.cut_off') IS NULL))
                 ORDER BY seq DESC LIMIT 32",
            )?;
            let mut rows = st.query([through])?;
            let mut any = false;
            while let Some(row) = rows.next()? {
                any = true;
                let raw = row_to_event(row)?;
                through = raw.0 - 1;
                if hidden.iter().any(|(a, b)| *a < raw.0 && raw.0 < *b) {
                    continue;
                }
                size += raw.4.len();
                page.push(decode(raw)?);
                if size >= 128 * 1024 {
                    break;
                }
            }
            if !any {
                break;
            }
        }
        Ok(page)
    }

    pub fn last_seq(&self) -> Result<i64> {
        Ok(self
            .conn()
            .query_row("SELECT COALESCE(MAX(seq),0) FROM events", [], |r| r.get(0))?)
    }

    /// Events after `seq`, oldest first, at most `limit`.
    pub fn events_after(&self, seq: i64, limit: u32) -> Result<Vec<Event>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = st.query_map(params![seq, limit], row_to_event)?;
        rows.map(|r| decode(r?)).collect()
    }

    /// Seek backwards from the cursor. For chat, stop at a request boundary
    /// and omit large tool details from the page. Bound both the read and
    /// the response. A single oversized event must still advance the cursor.
    pub fn history_before(
        &self,
        before: Option<i64>,
        limit: usize,
        chat_agent: Option<&str>,
    ) -> Result<(Vec<HistoryEvent>, Option<i64>, usize)> {
        const PAGE_BYTES: usize = 512 * 1024;
        const READ_BYTES: usize = 16 * 1024 * 1024;
        const CHAT_REQUESTS: usize = 8;
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events
             WHERE seq < ?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let mut rows = st.query(params![before.unwrap_or(i64::MAX), limit + 1])?;
        let mut bytes = 0;
        let mut read = 0;
        let mut requests = 0;
        let mut page = Vec::<HistoryEvent>::new();
        let mut next = None;
        while let Some(row) = rows.next()? {
            let mut len = row.get_ref(4)?.as_str()?.len();
            if let Some(last) = page.last() {
                if page.len() >= limit || requests >= CHAT_REQUESTS || read + len > READ_BYTES {
                    next = Some(last.event.seq);
                    break;
                }
            }
            read += len;
            let mut event = decode(row_to_event(row)?)?;
            let deferred = chat_agent.is_some() && defer_tool_details(&mut event.kind);
            if deferred {
                len = serde_json::to_vec(&event.kind)?.len();
            }
            if let Some(last) = page.last() {
                if bytes + len > PAGE_BYTES {
                    next = Some(last.event.seq);
                    break;
                }
            }
            if chat_agent.is_some()
                && event.agent_id.as_deref() == chat_agent
                && matches!(
                    event.kind,
                    EventKind::Message {
                        from: Sender::User | Sender::Workspace { answer: false, .. },
                        ..
                    }
                )
            {
                requests += 1;
            }
            bytes += len;
            page.push(HistoryEvent { event, deferred });
        }
        page.reverse();
        Ok((page, next, requests))
    }

    /// Include earlier downloads when the first request on a page spans two
    /// or more pages. Do not move the history cursor or load older tool output.
    pub fn attachments_before(&self, agent: &str, boundary: i64) -> Result<Vec<Event>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events
             WHERE agent_id=?1 AND visibility='public' AND type='attachment'
               AND seq < ?2 AND seq > coalesce((
                 SELECT seq FROM events WHERE seq <= ?2 AND (
                   (type='rewind' AND json_extract(data,'$.conversation')) OR
                   (agent_id=?1 AND type='message' AND (
                     json_extract(data,'$.from.kind')='user' OR
                     (json_extract(data,'$.from.kind')='workspace' AND
                      NOT coalesce(json_extract(data,'$.from.answer'),0))
                   ))
                 ) ORDER BY seq DESC LIMIT 1
               ),0)
             ORDER BY seq",
        )?;
        let rows = st.query_map(params![agent, boundary], row_to_event)?;
        rows.map(|row| decode(row?)).collect()
    }

    /// An outstanding approval may predate the latest page, especially
    /// when multiple helpers are working. Keep its full review card available.
    pub fn approval_request(&self, agent: &str, id: &str) -> Result<Option<Event>> {
        self.conn()
            .query_row(
                "SELECT seq, ts, agent_id, visibility, data FROM events
                 WHERE agent_id=?1 AND type='approval_requested'
                   AND json_extract(data,'$.approval_id')=?2 ORDER BY seq DESC LIMIT 1",
                params![agent, id],
                row_to_event,
            )
            .optional()?
            .map(decode)
            .transpose()
    }

    /// The engineering ledger: the latest version of every entry.
    pub fn ledger(&self) -> Result<Vec<LedgerItem>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events WHERE type = 'ledger_entry' ORDER BY seq",
        )?;
        let rows = st.query_map([], row_to_event)?;
        let mut by_id: std::collections::BTreeMap<String, LedgerItem> = Default::default();
        let mut order: Vec<String> = Vec::new();
        for r in rows {
            if let EventKind::LedgerEntry { entry } = decode(r?)?.kind {
                if !by_id.contains_key(&entry.id) {
                    order.push(entry.id.clone());
                }
                by_id.insert(entry.id.clone(), entry);
            }
        }
        Ok(order
            .into_iter()
            .filter_map(|id| by_id.remove(&id))
            .collect())
    }

    /// Ranges (exclusive) hidden from agents by conversation rewinds.
    pub fn rewound_ranges(&self) -> Result<Vec<(i64, i64)>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT seq, ts, agent_id, visibility, data FROM events WHERE type = 'rewind' ORDER BY seq")?;
        let rows = st.query_map([], row_to_event)?;
        let mut out = Vec::new();
        for r in rows {
            let e = decode(r?)?;
            if let EventKind::Rewind {
                to_seq,
                conversation: true,
                ..
            } = e.kind
            {
                out.push((to_seq, e.seq));
            }
        }
        Ok(out)
    }

    /// Filter conversation reads without losing events in the audit log.
    /// Both endpoints of a rewind range are outside the removed interval.
    pub fn visible_events(&self, mut events: Vec<Event>) -> Result<Vec<Event>> {
        let hidden = self.rewound_ranges()?;
        if !hidden.is_empty() {
            events.retain(|e| !hidden.iter().any(|(a, b)| *a < e.seq && e.seq < *b));
        }
        Ok(events)
    }

    pub fn visible_agent_events(&self, agent_id: &str, after: i64) -> Result<Vec<Event>> {
        self.visible_events(self.agent_events(agent_id, after)?)
    }

    /// Only the automatic checkpoint at the start of this run belongs to
    /// the message. Do not substitute a manual snapshot or a later run.
    pub fn message_checkpoint(&self, agent_id: &str, seq: i64) -> Result<Option<String>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events
             WHERE seq > ?1 AND (type IN ('checkpoint', 'rewind')
                OR (agent_id = ?2 AND type IN ('assistant', 'run_state')))
             ORDER BY seq",
        )?;
        for row in st.query_map(params![seq, agent_id], row_to_event)? {
            match decode(row?)?.kind {
                EventKind::Checkpoint { id, auto: true, .. } => return Ok(Some(id)),
                EventKind::Rewind { .. }
                | EventKind::Assistant { .. }
                | EventKind::RunState {
                    state:
                        RunState::Idle
                        | RunState::Stopped
                        | RunState::Paused { .. }
                        | RunState::Error { .. },
                } => break,
                _ => {}
            }
        }
        Ok(None)
    }

    /// One event by its sequence number.
    pub fn event(&self, seq: i64) -> Result<Option<Event>> {
        let conn = self.conn();
        let mut st =
            conn.prepare("SELECT seq, ts, agent_id, visibility, data FROM events WHERE seq = ?1")?;
        let mut rows = st.query_map(params![seq], row_to_event)?;
        rows.next().map(|r| decode(r?)).transpose()
    }

    /// Events of one agent's timeline after `seq`.
    pub fn agent_events(&self, agent_id: &str, after_seq: i64) -> Result<Vec<Event>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events WHERE agent_id = ?1 AND seq > ?2 ORDER BY seq",
        )?;
        let rows = st.query_map(params![agent_id, after_seq], row_to_event)?;
        rows.map(|r| decode(r?)).collect()
    }

    /// The most recent `limit` events of an agent, oldest first.
    pub fn agent_tail(&self, agent_id: &str, limit: u32) -> Result<Vec<Event>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT seq, ts, agent_id, visibility, data FROM events WHERE agent_id = ?1 ORDER BY seq DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![agent_id, limit], row_to_event)?;
        let mut v: Vec<Event> = rows.map(|r| decode(r?)).collect::<Result<_>>()?;
        v.reverse();
        Ok(v)
    }

    pub fn agents(&self) -> Result<Vec<AgentInfo>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT data FROM agents ORDER BY created_seq")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn agent(&self, id: &str) -> Result<Option<AgentInfo>> {
        let s: Option<String> = self
            .conn()
            .query_row("SELECT data FROM agents WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .optional()?;
        s.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let conn = self.conn();
        let mut st = conn.prepare("SELECT data FROM tasks ORDER BY num")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn task(&self, id: &str) -> Result<Option<Task>> {
        let s: Option<String> = self
            .conn()
            .query_row("SELECT data FROM tasks WHERE id=?1", params![id], |r| {
                r.get(0)
            })
            .optional()?;
        s.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
    }

    pub fn next_task_id(&self) -> Result<String> {
        let n: i64 =
            self.conn()
                .query_row("SELECT COALESCE(MAX(num),0)+1 FROM tasks", [], |r| r.get(0))?;
        Ok(format!("T-{n}"))
    }

    pub fn checklist(&self, agent_id: &str) -> Result<Vec<ChecklistItem>> {
        // A rewind keeps the original log and its latest projection. In
        // that case return the last checklist still in the conversation.
        let hidden = self.rewound_ranges()?;
        if !hidden.is_empty() {
            let conn = self.conn();
            let mut st = conn.prepare(
                "SELECT seq, ts, agent_id, visibility, data FROM events
                 WHERE agent_id=?1 AND type='checklist' ORDER BY seq DESC",
            )?;
            for row in st.query_map(params![agent_id], row_to_event)? {
                let event = decode(row?)?;
                if !hidden.iter().any(|(a, b)| *a < event.seq && event.seq < *b) {
                    if let EventKind::Checklist { items } = event.kind {
                        return Ok(items);
                    }
                }
            }
            return Ok(Vec::new());
        }
        let s: Option<String> = self
            .conn()
            .query_row(
                "SELECT data FROM checklists WHERE agent_id=?1",
                params![agent_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(s.map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default())
    }

    pub fn run_state(&self, agent_id: &str) -> Result<Option<RunState>> {
        let s: Option<String> = self
            .conn()
            .query_row(
                "SELECT data FROM run_states WHERE agent_id=?1",
                params![agent_id],
                |r| r.get(0),
            )
            .optional()?;
        s.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
    }

    /// World-state entries whose key starts with `prefix` (empty = all).
    pub fn state(&self, prefix: &str) -> Result<Vec<(String, serde_json::Value)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT key, value FROM world_state WHERE key LIKE ?1 ESCAPE '\\' ORDER BY key",
        )?;
        let pat = format!(
            "{}%",
            prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let rows = st.query_map(params![pat], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|r| {
            let (k, v) = r?;
            Ok((k, serde_json::from_str(&v)?))
        })
        .collect()
    }

    /// Count each billed attempt once, even when the conversation was
    /// rewound. The inspector's recent-call limit must not truncate totals.
    pub fn engine_usage(&self, since: i64) -> Result<Vec<EngineUsage>> {
        let conn = self.conn();
        // Old Codex calls used zero messages and zero context size. Their
        // totals may include previous turns. Keep the calls and mark gaps.
        let mut st = conn.prepare(
            "WITH calls AS (
                 SELECT agent_id, json_extract(data,'$.engine') AS engine,
                        json_extract(data,'$.prompt_tokens') AS input,
                        json_extract(data,'$.completion_tokens') AS output,
                        json_extract(data,'$.cached_input_tokens') AS cached,
                        COALESCE(json_extract(data,'$.usage_scope') IN ('request','turn'),
                                 json_extract(data,'$.messages') > 0 OR
                                 json_extract(data,'$.context_window') > 0, 0) AS scoped
                 FROM events WHERE type='llm_call' AND unixepoch(ts)>=?1
             )
             SELECT COALESCE(c.agent_id, ''), COALESCE(json_extract(a.data,'$.name'), 'Unknown'),
                    c.engine, COUNT(*),
                    SUM(CASE WHEN scoped THEN input END),
                    SUM(CASE WHEN scoped THEN output END),
                    SUM(NOT scoped OR input IS NULL OR output IS NULL),
                    CASE WHEN COUNT(*) = COUNT(CASE WHEN scoped THEN cached END)
                         THEN SUM(cached) END
             FROM calls c LEFT JOIN agents a ON a.id=c.agent_id
             GROUP BY c.agent_id,c.engine ORDER BY COUNT(*) DESC, 2, 3",
        )?;
        let rows = st.query_map([since], |r| {
            Ok(EngineUsage {
                agent_id: r.get(0)?,
                agent: r.get(1)?,
                engine: r.get(2)?,
                calls: r.get(3)?,
                input: r.get(4)?,
                output: r.get(5)?,
                partial: r.get(6)?,
                cached: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How often each skill was loaded, and when last: (skill, count, last).
    pub fn skill_usage(&self) -> Result<Vec<(String, u64, String)>> {
        let conn = self.conn();
        let mut st = conn.prepare(
            "SELECT json_extract(data, '$.skill') AS s, COUNT(*), MAX(ts) FROM events \
             WHERE type = 'skill_loaded' GROUP BY s",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM meta WHERE key=?1", params![key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES (?1,?2)",
            params![key, value],
        )?;
        Ok(())
    }

    /// Flush the WAL into the main database file (used before migration copies).
    pub fn checkpoint(&self) -> Result<()> {
        self.conn()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_and_project() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(&d.path().join("k.db")).unwrap();
        let agent = AgentInfo {
            id: "a-1".into(),
            name: "Lead".into(),
            kind: AgentKind::Main,
            parent: None,
            task: None,
            skill: None,
            engine: None,
            created_by: Sender::User,
            read_only: false,
        };
        s.append(NewEvent::new(
            Some("a-1"),
            EventKind::AgentCreated {
                agent: agent.clone(),
            },
        ))
        .unwrap();
        s.append(NewEvent::new(
            Some("a-1"),
            EventKind::Checklist {
                items: vec![ChecklistItem {
                    content: "x".into(),
                    status: ChecklistStatus::Pending,
                }],
            },
        ))
        .unwrap();
        s.append(NewEvent::new(
            None,
            EventKind::StateSet {
                key: "hero.hp".into(),
                value: serde_json::json!(10),
            },
        ))
        .unwrap();
        s.append(NewEvent::new(
            None,
            EventKind::StateSet {
                key: "hero_x".into(),
                value: serde_json::json!(1),
            },
        ))
        .unwrap();
        assert_eq!(s.agents().unwrap(), vec![agent]);
        assert_eq!(s.checklist("a-1").unwrap().len(), 1);
        // `_` in the prefix must not act as a wildcard.
        assert_eq!(s.state("hero.").unwrap().len(), 1);
        s.append(NewEvent::new(
            None,
            EventKind::StateSet {
                key: "hero.hp".into(),
                value: serde_json::Value::Null,
            },
        ))
        .unwrap();
        assert_eq!(s.state("hero.").unwrap().len(), 0);
        assert_eq!(s.events_after(0, 100).unwrap().len(), 5);
        assert_eq!(s.agent_events("a-1", 0).unwrap().len(), 2);
        assert_eq!(s.next_task_id().unwrap(), "T-1");
        s.append(NewEvent::new(
            Some("a-1"),
            EventKind::SkillLoaded {
                skill: "debugging".into(),
            },
        ))
        .unwrap();
        s.append(NewEvent::new(
            Some("a-1"),
            EventKind::SkillLoaded {
                skill: "debugging".into(),
            },
        ))
        .unwrap();
        let u = s.skill_usage().unwrap();
        assert_eq!((u[0].0.as_str(), u[0].1), ("debugging", 2));
    }
}
