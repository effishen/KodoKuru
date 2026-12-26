import { useEffect, useState } from "react";
import { api } from "../api";
import type { KEvent, LedgerItem, LedgerKind, LlmCall } from "../types";

/** Open Settings → Export for this workspace. */
const exportFor = (ws: string) =>
  window.dispatchEvent(
    new CustomEvent("kk-open-settings", { detail: { tab: "export", ws } }),
  );

const KINDS: { kind: LedgerKind; label: string }[] = [
  { kind: "requirement", label: "Requirements" },
  { kind: "constraint", label: "Constraints" },
  { kind: "decision", label: "Decisions" },
  { kind: "failure", label: "Known failures" },
  { kind: "regression_test", label: "Regression tests" },
];

/** The engineering ledger: lasting requirements, decisions, failures, tests. */
export function Ledger({ wsId, version }: { wsId: string; version: number }) {
  const [entries, setEntries] = useState<LedgerItem[]>([]);
  const [showAll, setShowAll] = useState(false);
  const [edit, setEdit] = useState<Partial<LedgerItem> | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = () =>
    api
      .get<{ entries: LedgerItem[] }>(`/workspaces/${wsId}/ledger`)
      .then((r) => setEntries(r.entries));
  useEffect(() => {
    load();
  }, [wsId, version]);
  const save = async () => {
    if (!edit) return;
    setErr(null);
    try {
      await api.post(`/workspaces/${wsId}/ledger`, {
        ...edit,
        kind: edit.kind ?? "requirement",
      });
      setEdit(null);
      load();
    } catch (e: any) {
      setErr(e.message);
    }
  };
  const shown = entries.filter((e) => showAll || e.status === "active");
  return (
    <div className="ledger">
      <p className="muted small">
        Facts that stay, separate from the conversation. They stay when KodoKuru
        makes the conversation shorter, and in new conversations. The agent
        records and searches them. Reviewers check the work against them, and
        run the regression tests.
      </p>
      <div className="row-actions">
        <button
          className="btn ghost small"
          onClick={() =>
            setEdit({ kind: "requirement", title: "", detail: "" })
          }
        >
          Add entry
        </button>
        <label className="check small">
          <input
            type="checkbox"
            checked={showAll}
            onChange={(e) => setShowAll(e.target.checked)}
          />{" "}
          show resolved/superseded
        </label>
      </div>
      {edit && (
        <div className="ledger-edit">
          <select
            value={edit.kind}
            onChange={(e) =>
              setEdit({ ...edit, kind: e.target.value as LedgerKind })
            }
          >
            {KINDS.map((k) => (
              <option key={k.kind} value={k.kind}>
                {k.label.replace(/s$/, "")}
              </option>
            ))}
          </select>
          <input
            placeholder="Title (one line)"
            value={edit.title ?? ""}
            onChange={(e) => setEdit({ ...edit, title: e.target.value })}
          />
          <textarea
            placeholder="Detail"
            rows={3}
            value={edit.detail ?? ""}
            onChange={(e) => setEdit({ ...edit, detail: e.target.value })}
          />
          {edit.kind === "regression_test" && (
            <>
              <input
                placeholder="Command that runs the test"
                value={edit.command ?? ""}
                onChange={(e) => setEdit({ ...edit, command: e.target.value })}
              />
              <input
                placeholder="What passing looks like"
                value={edit.expect ?? ""}
                onChange={(e) => setEdit({ ...edit, expect: e.target.value })}
              />
            </>
          )}
          {edit.id && (
            <select
              value={edit.status ?? "active"}
              onChange={(e) => setEdit({ ...edit, status: e.target.value })}
            >
              {["active", "resolved", "retired"].map((s) => (
                <option key={s}>{s}</option>
              ))}
            </select>
          )}
          <div className="row-actions">
            <button className="btn primary small" onClick={save}>
              Save
            </button>
            <button className="btn ghost small" onClick={() => setEdit(null)}>
              Cancel
            </button>
          </div>
          {err && <div className="error small">{err}</div>}
        </div>
      )}
      {KINDS.map(({ kind, label }) => {
        const list = shown.filter((e) => e.kind === kind);
        if (!list.length) return null;
        return (
          <div key={kind}>
            <h4>{label}</h4>
            {list.map((e) => (
              <div
                key={e.id}
                className={`ledger-item ${e.status}`}
                onClick={() => setEdit(e)}
              >
                <div>
                  <b>{e.id}</b> {e.title}{" "}
                  {e.status !== "active" && (
                    <span className="pill info">{e.status}</span>
                  )}
                </div>
                {e.detail && <div className="muted small">{e.detail}</div>}
                {e.command && (
                  <div className="small">
                    <code>{e.command}</code>
                    {e.expect && <span className="muted"> → {e.expect}</span>}
                  </div>
                )}
                <div className="muted tiny">
                  by {e.by.kind === "user" ? "you" : "the agent"} ·{" "}
                  {new Date(e.updated).toLocaleString()}
                </div>
              </div>
            ))}
          </div>
        );
      })}
      {!shown.length && <p className="muted small">Nothing recorded yet.</p>}
    </div>
  );
}

interface Inspection {
  agent: string;
  engine: any;
  limits: {
    context_window: number;
    context_source: string;
    max_output_tokens: number;
    headroom_tokens: number;
    prompt_budget: number;
    notes: string[];
  };
  compaction_budget: number;
  context_estimate: number;
  messages: number;
  restriction: string | null;
  prompt_profile: string;
  system_prompt: string;
  tools: { name: string; description: string; parameters: unknown }[];
  calls: (LlmCall & { seq: number; ts: string; agent: string })[];
  settings: any;
}

const ms = (n?: number | null) =>
  n == null ? "–" : n < 1000 ? `${n} ms` : `${(n / 1000).toFixed(1)} s`;

function inputTokens(c: LlmCall) {
  const n = c.prompt_tokens;
  if (c.usage_scope === "session") return "–";
  if (n == null) return c.est_prompt_tokens > 0 ? `~${c.est_prompt_tokens.toLocaleString()}` : "–";
  const cached = c.cached_input_tokens;
  return cached != null && cached > 0 && cached <= n
    ? `${n.toLocaleString()} (${cached.toLocaleString()} cached)`
    : n.toLocaleString();
}

/** What the agent's next request looks like, and what past requests did. */
export function Inspector({
  wsId,
  events,
}: {
  wsId: string;
  events: KEvent[];
}) {
  const [d, setD] = useState<Inspection | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const calls = events.filter((e) => e.type === "llm_call").length;
  useEffect(() => {
    api
      .get<Inspection>(`/workspaces/${wsId}/inspector`)
      .then(setD, (e) => setErr(e.message));
  }, [wsId, calls]);
  if (err) return <div className="error small">{err}</div>;
  if (!d) return <div className="muted small">Loading…</div>;
  if ((d as any).backend === "claude_code" || (d as any).backend === "codex")
    return <ClaudeInspector d={d as any} wsId={wsId} />;
  const e = d.engine;
  const pct = Math.min(
    100,
    Math.round((d.context_estimate / Math.max(1, d.compaction_budget)) * 100),
  );
  return (
    <div className="inspector">
      <h4>Next request</h4>
      <table className="kv">
        <tbody>
          <tr>
            <td>Engine</td>
            <td>
              <b>{e.id}</b> · model <code>{e.model || "(server default)"}</code>
            </td>
          </tr>
          <tr>
            <td>Sampling</td>
            <td>
              temperature {e.temperature ?? "server default"} · reasoning effort{" "}
              {e.reasoning_effort ?? "server default"}
              {e.extra && Object.keys(e.extra).length > 0 && (
                <> · extra: {Object.keys(e.extra).join(", ")}</>
              )}
            </td>
          </tr>
          <tr>
            <td>Limits</td>
            <td>
              context {d.limits.context_window.toLocaleString()} (
              {d.limits.context_source}) · output{" "}
              {d.limits.max_output_tokens.toLocaleString()} · headroom{" "}
              {d.limits.headroom_tokens.toLocaleString()} · prompt budget{" "}
              {d.limits.prompt_budget.toLocaleString()}
              {d.limits.notes.map((n) => (
                <div key={n} className="warn-text small">
                  {n}
                </div>
              ))}
            </td>
          </tr>
          <tr>
            <td>Context now</td>
            <td>
              ~{d.context_estimate.toLocaleString()} tokens ({d.messages}{" "}
              messages) · compacts at {d.compaction_budget.toLocaleString()}
              <div className="meter">
                <div style={{ width: `${pct}%` }} />
              </div>
            </td>
          </tr>
          <tr>
            <td>Timeouts</td>
            <td>
              connect {e.connect_timeout_secs}s · first token{" "}
              {e.first_token_timeout_secs}s · between tokens{" "}
              {e.idle_timeout_secs}s
            </td>
          </tr>
          <tr>
            <td>Reasoning</td>
            <td>
              history: {e.reasoning_history} (field{" "}
              <code>{e.reasoning_field}</code>) · tool calls: {e.tool_call_mode}
            </td>
          </tr>
          <tr>
            <td>Permissions</td>
            <td>
              {d.restriction ? (
                <span className="warn-text">
                  changes blocked {d.restriction}
                </span>
              ) : (
                "normal"
              )}
            </td>
          </tr>
        </tbody>
      </table>
      <details>
        <summary>
          System prompt ({d.prompt_profile} profile,{" "}
          {d.system_prompt.length.toLocaleString()} chars)
        </summary>
        <pre className="plain small">{d.system_prompt}</pre>
      </details>
      <details>
        <summary>Tools ({d.tools.length})</summary>
        {d.tools.map((t) => (
          <details key={t.name} className="tool-schema">
            <summary>
              <code>{t.name}</code>{" "}
              <span className="muted small">{t.description.slice(0, 90)}</span>
            </summary>
            <pre className="plain small">
              {JSON.stringify(t.parameters, null, 2)}
            </pre>
          </details>
        ))}
      </details>
      <h4>Model calls</h4>
      <p className="muted small">
        Input includes cached tokens. A dash means unknown. A tilde marks an estimate.{" "}
        {d.settings.capture_requests
          ? "KodoKuru saves the full requests in the debug/requests folder of the workspace."
          : "Saving full request bodies is off (workspace settings)."}{" "}
        <button className="link small" onClick={() => exportFor(wsId)}>
          Export diagnostics
        </button>{" "}
        (Settings → Export: you choose what goes in).
      </p>
      <div className="calls-wrap">
        <table className="calls">
          <thead>
            <tr>
              <th>When</th>
              <th>Purpose</th>
              <th>Ended</th>
              <th>Input</th>
              <th>Output</th>
              <th>First output</th>
              <th>Total</th>
            </tr>
          </thead>
          <tbody>
            {d.calls.map((c) => (
              <tr
                key={c.seq}
                className={c.outcome === "complete" ? "" : "warn"}
                title={c.error ?? c.request_file ?? ""}
              >
                <td>{new Date(c.ts).toLocaleTimeString()}</td>
                <td>
                  {c.purpose}
                  {c.agent !== d.agent && (
                    <span className="muted"> · {c.agent}</span>
                  )}
                </td>
                <td>
                  {c.outcome}
                  {c.finish_reason &&
                  c.outcome !== "complete" &&
                  c.finish_reason !== c.outcome
                    ? ` (${c.finish_reason})`
                    : ""}
                </td>
                <td>{inputTokens(c)}</td>
                <td>
                  {c.completion_tokens?.toLocaleString() ?? "–"} /{" "}
                  {c.max_tokens?.toLocaleString() ?? "–"}
                </td>
                <td>{ms(c.first_token_ms)}</td>
                <td>{ms(c.elapsed_ms)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {!d.calls.length && <p className="muted small">No model calls yet.</p>}
    </div>
  );
}

/** Inference panel for an agent running on Claude Code. */
function ClaudeInspector({ d, wsId }: { d: any; wsId: string }) {
  const e = d.engine;
  return (
    <div className="inspector">
      <h4>{d.backend === "codex" ? "Codex (ChatGPT)" : "Claude Code"}</h4>
      <table className="kv">
        <tbody>
          <tr>
            <td>Engine</td>
            <td>
              <b>{e.id}</b> · model{" "}
              <code>
                {e.model ||
                  (d.backend === "codex"
                    ? "(Codex default)"
                    : "(Claude Code default)")}
              </code>
              {e.reasoning_effort && <> · effort {e.reasoning_effort}</>}
            </td>
          </tr>
          <tr>
            <td>Sign-in</td>
            <td>{e.api_key}</td>
          </tr>
          <tr>
            <td>Program</td>
            <td>
              <code>{d.program}</code>
            </td>
          </tr>
          <tr>
            <td>Session</td>
            <td>
              {d.session ? (
                <code>{d.session}</code>
              ) : (
                "a new session starts with the next message"
              )}
            </td>
          </tr>
          <tr>
            <td>Helpers</td>
            <td>
              {d.helper_engine ? (
                <>
                  delegated work runs on <b>{d.helper_engine}</b>
                </>
              ) : (
                "same engine as the agent"
              )}
            </td>
          </tr>
          <tr>
            <td>Permissions</td>
            <td>
              {d.restriction ? (
                <span className="warn-text">
                  changes blocked {d.restriction}
                </span>
              ) : (
                "normal"
              )}
            </td>
          </tr>
          <tr>
            <td>Built-in tools</td>
            <td>
              {d.claude_tools
                ? `${d.claude_tools.join(", ")} (no shell)`
                : "none of its own: no shell, files read-only; everything goes through KodoKuru's tools"}
            </td>
          </tr>
        </tbody>
      </table>
      <details>
        <summary>Sandbox</summary>
        <ul className="small">
          {d.sandbox.map((s: string) => (
            <li key={s}>{s}</li>
          ))}
        </ul>
      </details>
      <details>
        <summary>KodoKuru's addition to the system prompt</summary>
        <pre className="plain small">{d.system_prompt}</pre>
      </details>
      <details>
        <summary>Context sent with each message</summary>
        <pre className="plain small">{d.context_block}</pre>
      </details>
      <details>
        <summary>KodoKuru tools over MCP ({d.tools.length})</summary>
        {d.tools.map((t: any) => (
          <details key={t.name} className="tool-schema">
            <summary>
              <code>{t.name}</code>{" "}
              <span className="muted small">{t.description.slice(0, 90)}</span>
            </summary>
            <pre className="plain small">
              {JSON.stringify(t.parameters, null, 2)}
            </pre>
          </details>
        ))}
      </details>
      <h4>Runs</h4>
      <p className="muted small">
        Each row shows one run. A run can include several model calls and
        tools. Input includes cached tokens. A dash means unknown.{" "}
        {d.backend === "codex" && "Session totals include earlier turns and are kept separate. "}
        <button className="link small" onClick={() => exportFor(wsId)}>
          Export diagnostics
        </button>
      </p>
      <div className="calls-wrap">
        <table className="calls">
          <thead>
            <tr>
              <th>When</th>
              <th>Purpose</th>
              <th>Ended</th>
              <th>Model calls</th>
              <th>Input</th>
              <th>Output</th>
              <th>Total</th>
            </tr>
          </thead>
          <tbody>
            {d.calls.map((c: any) => (
              <tr
                key={c.seq}
                className={c.outcome === "complete" ? "" : "warn"}
                title={c.error ?? ""}
              >
                <td>{new Date(c.ts).toLocaleTimeString()}</td>
                <td>
                  {c.purpose}
                  {c.agent !== d.agent && (
                    <span className="muted"> · {c.agent}</span>
                  )}
                </td>
                <td>{c.outcome.replace("_", " ")}</td>
                <td>{c.messages || "–"}</td>
                <td>
                  {inputTokens(c)}
                  {c.session_totals && (
                    <details className="muted small">
                      <summary>Session totals</summary>
                      {c.session_totals.input.toLocaleString()} in · {c.session_totals.output.toLocaleString()} out
                      {c.session_totals.cached != null && ` · ${c.session_totals.cached.toLocaleString()} cached`}
                    </details>
                  )}
                </td>
                <td>{c.completion_tokens?.toLocaleString() ?? "–"}</td>
                <td>{ms(c.elapsed_ms)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
