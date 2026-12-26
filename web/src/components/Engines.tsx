import { useEffect, useRef, useState } from "react";
import { api, live } from "../api";
import { confirmDialog } from "./Dialog";
import { Check, Field } from "./Field";
import {
  effortLabel,
  ModelPicker,
  selectedModel,
  useModelCatalog,
} from "./ModelPicker";
import type { EngineHealth, WorkspaceSettings } from "../types";

/** An engine as stored in engines.toml (only the fields the UI uses). */
export interface EngineEntry {
  id: string;
  kind?: string;
  backend?: string;
  base_url?: string;
  model?: string;
  notes?: string;
  api_key?: string;
  cost?: string;
  max_concurrent?: number;
  context_window?: number;
  reasoning_effort?: string | null;
  supported_efforts?: string[] | null;
  /** Members (non-admin users) may use it. */
  shared?: boolean;
  [k: string]: unknown;
}

export interface EnginesInfo {
  raw: string;
  engines:
    | { default_chat: string; engine: EngineEntry[] }
    | { default_chat: string; engines: EngineEntry[] };
  health: EngineHealth[];
}

export function engineList(info: EnginesInfo | null): EngineEntry[] {
  if (!info) return [];
  const e: any = info.engines;
  return (e.engine ?? e.engines ?? []) as EngineEntry[];
}

export function defaultChat(info: EnginesInfo | null): string {
  return (info?.engines as any)?.default_chat ?? "";
}

/** Reload the caller's catalog when an admin changes engines or sharing. */
export function useEngineCatalog() {
  const [info, setInfo] = useState<EnginesInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let latest = 0;
    const reload = () => {
      const request = ++latest;
      setInfo(null);
      setError(null);
      api.get<EnginesInfo>("/engines").then(
        (result) => {
          if (latest === request) setInfo(result);
        },
        () => {
          if (latest === request) setError("Could not load engines. Reopen the workspace to try again.");
        },
      );
    };
    reload();
    const unsubscribe = live.subscribe((m) => {
      if (m.live === "engines_changed" || m.live === "connected" || m.live === "resync") reload();
    });
    return () => {
      latest++;
      unsubscribe();
    };
  }, []);
  return { info, error };
}

/** Match WorkspaceSettings::engine_allowed, including an admin viewing a member's workspace.
 * The permissions editor needs all visible kinds. Selectors only get permitted chat engines. */
export function workspaceEngines(
  info: EnginesInfo | null,
  settings: Pick<WorkspaceSettings, "allowed_engines" | "default_engine"> | undefined,
  confined = false,
) {
  const allowed = settings?.allowed_engines ?? [];
  const visible = engineList(info).filter((e) => !confined || e.shared);
  const chat = visible.filter(
    (e) => (e.kind ?? "chat") === "chat" && (!allowed.length || allowed.includes(e.id)),
  );
  const global = defaultChat(info);
  const inherited = chat.find((e) => e.id === global) ?? chat[0];
  const only = allowed.length && chat.length === 1 ? chat[0] : undefined;
  const id = settings?.default_engine;
  // Keep a permitted explicit choice. If it is stale, never pick between
  // multiple providers for the user.
  const current = id ? chat.find((e) => e.id === id) ?? only : inherited;
  return { visible, chat, inherited, only, current };
}

type EngineType =
  "local" | "claude_sub" | "claude_key" | "chatgpt_sub" | "provider";

const TYPES: { type: EngineType; title: string; blurb: string }[] = [
  {
    type: "local",
    title: "Your own model server",
    blurb:
      "oMLX, llama.cpp, vLLM, Ollama and others (OpenAI-compatible). All data stays on your hardware.",
  },
  {
    type: "claude_sub",
    title: "Claude: your Claude subscription",
    blurb:
      "Claude Code is the agent, in a sandbox for the workspace. It uses the limits of your plan.",
  },
  {
    type: "claude_key",
    title: "Claude: Anthropic API key",
    blurb: "The same, but you pay for each token with an Anthropic API key.",
  },
  {
    type: "chatgpt_sub",
    title: "ChatGPT: your ChatGPT plan",
    blurb:
      "Codex from OpenAI is the agent, in a sandbox for the workspace. It uses the limits of your plan.",
  },
  {
    type: "provider",
    title: "Another API provider",
    blurb:
      "OpenAI, OpenRouter or a different OpenAI-compatible service, with an API key.",
  },
];

const PROVIDERS: { name: string; url: string }[] = [
  { name: "OpenAI", url: "https://api.openai.com/v1" },
  { name: "OpenRouter", url: "https://openrouter.ai/api/v1" },
  { name: "Other", url: "" },
];

export function typeOf(e: EngineEntry): EngineType {
  if (e.backend === "claude_code")
    return e.api_key ? "claude_key" : "claude_sub";
  if (e.backend === "codex") return "chatgpt_sub";
  if (e.api_key && (e.base_url ?? "").startsWith("https://")) return "provider";
  return "local";
}

export function typeLabel(e: EngineEntry): string {
  if ((e.kind ?? "chat") !== "chat") return e.kind ?? "";
  return {
    local: "own server",
    claude_sub: "Claude subscription",
    claude_key: "Claude API key",
    chatgpt_sub: "ChatGPT plan",
    provider: "API provider",
  }[typeOf(e)];
}

/** Settings → Engines. */
export function Engines({ health }: { health: EngineHealth[] }) {
  const [info, setInfo] = useState<EnginesInfo | null>(null);
  const [edit, setEdit] = useState<{ entry: EngineEntry | null } | null>(null);
  const [raw, setRaw] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [h, setH] = useState(health);
  useEffect(() => setH(health), [health]);
  const load = () =>
    api.get<EnginesInfo>("/engines").then((r) => {
      setInfo(r);
      setRaw(r.raw);
      setH(r.health);
    });
  useEffect(() => {
    load();
  }, []);
  const refreshHealth = async () => {
    const r = await api.post<{ health: EngineHealth[] }>("/engines/check");
    setH(r.health);
  };
  const engines = engineList(info);
  const def = defaultChat(info);
  const hasClaude = engines.some((e) => e.backend === "claude_code");
  const hasCodex = engines.some((e) => e.backend === "codex");
  const act = async (f: () => Promise<unknown>) => {
    setMsg(null);
    try {
      await f();
      await load();
      setTimeout(refreshHealth, 300);
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };
  const saveRaw = () =>
    act(async () => {
      await api.put("/engines", { raw });
      setMsg({ ok: true, text: "Saved." });
    });
  return (
    <div className="engines">
      <p className="muted">
        An engine is a model that workspaces use. You select the engine of a
        workspace when you make it, or later in its Workspace settings (Engines
        tab). A workspace can also use different engines for helpers and for
        reviews.
      </p>
      <div className="engine-list">
        {engines.map((e) => {
          const st = h.find((x) => x.id === e.id);
          return (
            <div key={e.id} className="engine-card">
              <div className="engine-head">
                <span className={`dot-s ${st?.status ?? ""}`} /> <b>{e.id}</b>
                <span className="pill info">{typeLabel(e)}</span>
                {e.shared && (
                  <span className="pill" title="Members can use this engine.">
                    shared with members
                  </span>
                )}
                {e.id === def && <span className="pill">default</span>}
                {st?.transport === "plain" && (
                  <span
                    className="pill warn"
                    title="Prompts, code and replies go across the network without encryption."
                  >
                    unencrypted
                  </span>
                )}
                <span className="grow" />
                <span className="muted small">{st?.status}</span>
              </div>
              <div className="muted small">
                {e.backend === "claude_code" ? (
                  <>
                    Claude Code{e.model ? ` · ${e.model}` : ""}
                    {e.reasoning_effort
                      ? ` · effort ${effortLabel(e.reasoning_effort)}`
                      : ""}
                    {st?.claude &&
                      ` · ${st.claude.signed_in ? (st.claude.method === "api_key" ? "API key" : `signed in${st.claude.plan ? ` (${st.claude.plan})` : ""}`) : "not signed in"}`}
                  </>
                ) : (
                  <>
                    {e.base_url} {e.model ? `· ${e.model}` : ""}
                    {st?.limits &&
                      ` · context ${st.limits.context_window.toLocaleString()}${st.limits.context_source === "configured" ? "" : st.limits.context_source === "backend" ? " (from the server)" : " (an estimate: set it in the engine)"}`}
                  </>
                )}
                {e.notes && <div>{e.notes}</div>}
                {st?.detail && <div className="warn-text">{st.detail}</div>}
              </div>
              <div className="row-actions">
                {(e.kind ?? "chat") === "chat" && (
                  <button
                    className="link small"
                    onClick={() => setEdit({ entry: e })}
                  >
                    Edit
                  </button>
                )}
                {e.id !== def && (e.kind ?? "chat") === "chat" && (
                  <button
                    className="link small"
                    onClick={() =>
                      act(() =>
                        api.post("/engines/entry", {
                          engine: { id: e.id },
                          make_default: true,
                        }),
                      )
                    }
                  >
                    Make default
                  </button>
                )}
                <button
                  className="link danger small"
                  onClick={async () =>
                    (await confirmDialog({
                      title: `Remove the engine “${e.id}”?`,
                      message:
                        "Workspaces that use it use the default engine after this.",
                      ok: "Remove",
                      danger: true,
                    })) && act(() => api.del(`/engines/entry/${e.id}`))
                  }
                >
                  Remove
                </button>
              </div>
            </div>
          );
        })}
        {!engines.length && (
          <p className="muted">There are no engines yet. Add one to start.</p>
        )}
      </div>
      {edit ? (
        <EngineForm
          key={edit.entry?.id ?? ""}
          entry={edit.entry}
          existing={engines.map((e) => e.id)}
          isDefault={!!edit.entry && edit.entry.id === def}
          onDone={() => {
            setEdit(null);
            load();
            setTimeout(refreshHealth, 300);
          }}
          onCancel={() => setEdit(null)}
        />
      ) : (
        <button
          className="btn primary"
          onClick={() => setEdit({ entry: null })}
        >
          Add engine
        </button>
      )}
      {msg && (
        <div className={msg.ok ? "ok small" : "error small"}>{msg.text}</div>
      )}
      {/* With the form open, the form shows it for Claude types only. */}
      {!edit && hasClaude && (
        <ClaudeCodePanel
          signIn={engines.some((e) => typeOf(e) === "claude_sub")}
        />
      )}
      {!edit && hasCodex && <CodexPanel />}
      <details className="advanced">
        <summary>
          Advanced: edit engines.toml (voice, image and other kinds of engines,
          and all options)
        </summary>
        <p className="muted small">
          <code>kind</code> is <code>chat</code>, <code>tts</code>,{" "}
          <code>image</code>, <code>stt</code> or <code>embeddings</code>.
          Reference stored keys as <code>api_key = "secret:name"</code>{" "}
          (Settings → Secrets). The documentation describes all options.
        </p>
        <textarea
          className="code"
          value={raw}
          onChange={(e) => setRaw(e.target.value)}
          spellCheck={false}
          rows={20}
        />
        <div className="row-actions">
          <button className="btn" onClick={saveRaw}>
            Save engines.toml
          </button>
        </div>
      </details>
    </div>
  );
}

function suggestId(t: EngineType, existing: string[]): string {
  const base = {
    local: "local",
    claude_sub: "claude",
    claude_key: "claude-api",
    chatgpt_sub: "chatgpt",
    provider: "api",
  }[t];
  let id = base;
  for (let i = 2; existing.includes(id); i++) id = `${base}-${i}`;
  return id;
}

function EngineForm({
  entry,
  existing,
  isDefault,
  onDone,
  onCancel,
}: {
  entry: EngineEntry | null;
  existing: string[];
  isDefault: boolean;
  onDone: () => void;
  onCancel: () => void;
}) {
  const isNew = !entry;
  const [type, setType] = useState<EngineType>(entry ? typeOf(entry) : "local");
  const [id, setId] = useState(entry?.id ?? suggestId("local", existing));
  const [url, setUrl] = useState(entry?.base_url ?? "");
  const [model, setModel] = useState(entry?.model ?? "");
  const [effort, setEffort] = useState(entry?.reasoning_effort ?? "");
  const [notes, setNotes] = useState(entry?.notes ?? "");
  const [key, setKey] = useState("");
  const [slots, setSlots] = useState(entry?.max_concurrent ?? 1);
  const [ctx, setCtx] = useState<string>(
    entry?.context_window ? String(entry.context_window) : "",
  );
  const [makeDefault, setMakeDefault] = useState(isDefault || !existing.length);
  const [shared, setShared] = useState(!!entry?.shared);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const claude = type === "claude_sub" || type === "claude_key";
  const codex = type === "chatgpt_sub";
  // An agent program (Claude Code, Codex): no server address or context.
  const agentProgram = claude || codex;
  // New Claude engines go step by step: install Claude Code, sign in (for a
  // subscription), then name and settings.
  const [status, setStatus] = useState<{
    type: EngineType;
    installed: boolean;
    signedIn: boolean;
  } | null>(null);
  const cc = status?.type === type ? status : null;
  const [signInLater, setSignInLater] = useState(false);
  const needSignIn = type === "claude_sub" || codex;
  const ccStep =
    !agentProgram || !isNew
      ? 0
      : !cc
        ? 1
        : !cc.installed
          ? 1
          : needSignIn && !cc.signedIn && !signInLater
            ? 2
            : 3;
  const showRest = ccStep === 0 || ccStep === 3;
  const backend = codex ? "codex" : claude ? "claude_code" : "openai";
  const address = (v: string) => v.trim().replace(/\/+$/, "");
  const sameAddress =
    agentProgram || address(url) === address(entry?.base_url ?? "");
  const hasKey = !!entry?.api_key && sameAddress;
  const needsKey =
    type === "claude_key" ||
    type === "provider" ||
    (!!entry?.api_key && !sameAddress);
  const waitForKey = needsKey && !key.trim() && !hasKey;
  const catalog = useModelCatalog(
    backend,
    entry?.id,
    agentProgram ? "" : address(url),
    key,
    showRest &&
      !waitForKey &&
      (agentProgram || /^https?:\/\/[^/]+/.test(url.trim())),
    needSignIn && !!cc?.signedIn,
  );
  const listed = selectedModel(catalog.list, model);
  // Reuse the last saved levels during an outage, only for this same model.
  const levels =
    listed?.efforts ??
    (catalog.state !== "ok" && sameAddress && !key && model === entry?.model
      ? entry?.supported_efforts
      : null);
  const chooseModel = (value: string) => {
    setModel(value);
    if (
      value !== model &&
      !selectedModel(catalog.list, value)?.efforts?.includes(effort)
    )
      setEffort("");
  };
  const changeServer = (value: string) => {
    if (address(value) !== address(url)) {
      setKey("");
      setModel("");
      setEffort("");
    }
    setUrl(value);
  };
  const pickType = (t: EngineType) => {
    if (!isNew || t === type) return;
    setType(t);
    setStatus(null);
    setSignInLater(false);
    setErr(null);
    setKey("");
    setModel("");
    setEffort("");
    setUrl(t === "provider" ? PROVIDERS[0].url : "");
    setId(suggestId(t, existing));
    setSlots(t === "provider" ? 4 : 1);
  };
  const programState = (x: CodexState | ClaudeState) =>
    setStatus({
      type,
      installed: !!x.installed,
      signedIn: !!x.auth?.signed_in,
    });
  const save = async () => {
    setErr(null);
    const nul = (v: string | number | null | undefined) =>
      v === "" || v == null ? null : v;
    let fields: Record<string, unknown>;
    if (codex) {
      fields = {
        id,
        kind: "chat",
        backend: "codex",
        model: model.trim() || null,
        notes: notes || null,
        cost: "subscription",
        shared: shared || null,
        ...(isNew ? { api_key: null } : {}),
      };
    } else if (claude) {
      fields = {
        id,
        kind: "chat",
        backend: "claude_code",
        model: model.trim() || null,
        notes: notes || null,
        cost: type === "claude_key" ? "paid" : "subscription",
        shared: shared || null,
      };
      if (type === "claude_sub") fields.api_key = null;
    } else {
      fields = {
        id,
        kind: "chat",
        backend: null,
        base_url: url.trim(),
        model: model.trim() || null,
        notes: notes || null,
        max_concurrent: slots,
        context_window: ctx ? Number(ctx) : null,
        cost: type === "provider" ? "paid" : "local",
        shared: shared || null,
      };
    }
    if (waitForKey) return setErr("Enter the API key for this server.");
    if (effort && levels && !levels.includes(effort))
      return setErr("Choose an effort for this model.");
    fields.reasoning_effort = nul(effort);
    fields.supported_efforts = levels ?? null;
    if (!agentProgram && !url.trim())
      return setErr("The server address is required.");
    setBusy(true);
    try {
      await api.post("/engines/entry", {
        engine: fields,
        key: key || null,
        make_default: makeDefault,
      });
      onDone();
    } catch (e: any) {
      setErr(e.message);
      setBusy(false);
    }
  };
  return (
    <div className="engine-form">
      <h3>{isNew ? "Add an engine" : `Edit ${entry!.id}`}</h3>
      {isNew && (
        <div className="type-choice">
          {TYPES.map((t) => (
            <button
              key={t.type}
              className={`template ${type === t.type ? "on" : ""}`}
              onClick={() => pickType(t.type)}
            >
              <b>{t.title}</b>
              <span className="muted small">{t.blurb}</span>
            </button>
          ))}
        </div>
      )}
      {agentProgram && isNew && (
        <div className="claude-steps">
          <p className="muted small">
            {codex
              ? "Codex is the agent of the workspace, in a sandbox that sees only that workspace. It has no shell of its own: it reads, changes and runs things with KodoKuru's tools. Thus approvals and checks apply. All that it reads goes to OpenAI."
              : "Claude Code is the agent of the workspace, in a sandbox that sees only that workspace. KodoKuru's tools, approvals and checks apply. All that it reads goes to Anthropic."}
          </p>
          <ol className="steps">
            {[
              codex ? "Install Codex" : "Install Claude Code",
              ...(needSignIn
                ? [
                    codex
                      ? "Sign in with your ChatGPT account"
                      : "Sign in with your Claude account",
                  ]
                : []),
              "Name and settings",
            ].map((label, i) => {
              const n = !needSignIn && i === 1 ? 3 : i + 1;
              const state =
                ccStep > n ? "done" : ccStep === n ? "current" : "todo";
              return (
                <li key={label} className={state}>
                  <span className="step-n">
                    {state === "done" ? "✓" : i + 1}
                  </span>
                  {label}
                  {n === 2 && signInLater && !cc?.signedIn && (
                    <span className="muted small"> · later</span>
                  )}
                </li>
              );
            })}
          </ol>
          {codex ? (
            <CodexPanel embedded onState={programState} />
          ) : (
            <ClaudeCodePanel
              key={type}
              signIn={needSignIn}
              embedded
              onState={programState}
            />
          )}
          {ccStep === 2 && (
            <button className="link small" onClick={() => setSignInLater(true)}>
              Sign in later, and set up the engine now
            </button>
          )}
        </div>
      )}
      {showRest && (
        <div className="form">
          <Field
            label="Name"
            hint="The name of the engine in KodoKuru (in settings and in the chat box). You cannot change it later."
          >
            <input
              value={id}
              disabled={!isNew}
              onChange={(e) =>
                setId(e.target.value.replace(/[^A-Za-z0-9._-]/g, "-"))
              }
            />
          </Field>
          {type === "provider" && (
            <Field label="Provider" hint="The service that runs the model.">
              <select
                value={PROVIDERS.find((p) => p.url === url)?.url ?? ""}
                onChange={(e) => changeServer(e.target.value)}
              >
                {PROVIDERS.map((p) => (
                  <option key={p.name} value={p.url}>
                    {p.name}
                  </option>
                ))}
              </select>
            </Field>
          )}
          {!agentProgram && (
            <Field
              label="Server address"
              hint="The address of an OpenAI-compatible server. It usually ends in /v1. An http:// address on your network is not encrypted: prompts and code go across the network as readable text."
            >
              <input
                value={url}
                aria-label="Server address"
                placeholder="http://10.0.0.20:8000/v1"
                onChange={(e) => changeServer(e.target.value)}
              />
            </Field>
          )}
          {(type === "claude_key" ||
            type === "provider" ||
            type === "local") && (
            <Field
              label="API key"
              hint={
                (type === "local" ? "Only if your server needs a key. " : "") +
                "KodoKuru keeps it encrypted in its vault (Settings → Secrets). Agents never see it."
              }
            >
              <input
                aria-label="API key"
                type="password"
                autoComplete="off"
                value={key}
                placeholder={
                  hasKey ? "In the vault. Leave empty to keep it." : ""
                }
                onChange={(e) => setKey(e.target.value)}
              />
            </Field>
          )}
          <ModelPicker
            key={type}
            catalog={catalog}
            backend={backend}
            model={model}
            effort={effort}
            onModel={chooseModel}
            onEffort={setEffort}
            levels={levels}
            waitForKey={waitForKey}
          />
          {!agentProgram && (
            <>
              <Field
                label="Requests at the same time"
                hint="How many requests KodoKuru sends to this server at the same time. Use 1 for one local machine: more requests at the same time make each one slower. Other requests wait in a queue, and the chat shows them as queued."
              >
                <input
                  type="number"
                  min={1}
                  max={64}
                  value={slots}
                  onChange={(e) => setSlots(Math.max(1, +e.target.value))}
                />
              </Field>
              <Field
                label="Context size (tokens)"
                hint="How much text the model can read at one time. Empty: the size that the server reports, or 32,768 if it reports nothing. KodoKuru makes old parts of a conversation shorter before it gets to this size."
              >
                <input
                  type="number"
                  min={2048}
                  placeholder="For example 1048576"
                  value={ctx}
                  onChange={(e) => setCtx(e.target.value)}
                />
              </Field>
            </>
          )}
          <Field
            label="Notes for agents"
            hint="What this engine is good at, in a few words. An agent reads this when it selects an engine for a helper."
          >
            <input value={notes} onChange={(e) => setNotes(e.target.value)} />
          </Field>
          <Check
            label="Default engine"
            hint="Workspaces that do not select an engine use the default engine."
            checked={makeDefault}
            onChange={setMakeDefault}
          />
          <Check
            label="Members can use this engine"
            hint="Admins can always use all engines. Members can use only the engines that you share with them."
            checked={shared}
            onChange={setShared}
          />
          {shared && (type === "claude_sub" || codex) && (
            <p className="warn-text small">
              {codex ? "A ChatGPT plan" : "A Claude subscription"} is for one
              person. If other people run agents on your plan, this probably
              breaks the terms of {codex ? "OpenAI" : "Anthropic"}. Give them an
              engine with an API key.
            </p>
          )}
        </div>
      )}
      {claude && !isNew && (
        <ClaudeCodePanel
          signIn={type === "claude_sub"}
          embedded
          onState={programState}
        />
      )}
      {codex && !isNew && <CodexPanel embedded onState={programState} />}
      {err && <div className="error small">{err}</div>}
      <div className="row-actions">
        {showRest && (
          <button
            className="btn primary"
            disabled={busy || !id || catalog.state === "loading"}
            onClick={save}
          >
            {busy ? "Saving…" : isNew ? "Add engine" : "Save"}
          </button>
        )}
        <button className="btn ghost" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </div>
  );
}

export interface ClaudeState {
  installed: { path: string; managed: boolean; version: string | null } | null;
  bubblewrap: boolean;
  job: {
    state: string;
    message: string;
    done_bytes: number;
    total_bytes: number;
    version?: string | null;
  };
  auth: {
    version?: string;
    signed_in?: boolean;
    method?: string;
    plan?: string | null;
    error?: string;
  } | null;
  login_pending: string | null;
}

/** Install, update and sign in Claude Code. */
export function ClaudeCodePanel({
  signIn = true,
  embedded,
  onState,
}: {
  signIn?: boolean;
  embedded?: boolean;
  /** Called with every refreshed state (for step-by-step forms). */
  onState?: (s: ClaudeState) => void;
}) {
  const [s, setS] = useState<ClaudeState | null>(null);
  const [latest, setLatest] = useState<string | null>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const timer = useRef<number | null>(null);
  const load = () =>
    api.get<ClaudeState>("/claude").then((r) => {
      setS(r);
      onState?.(r);
      if (r.login_pending) setUrl(r.login_pending);
      return r;
    });
  useEffect(() => {
    load().then((r) => {
      if (!r.installed)
        api.get<{ version: string }>("/claude/latest").then(
          (x) => setLatest(x.version),
          () => {},
        );
    });
    return () => {
      if (timer.current) window.clearInterval(timer.current);
    };
  }, []);
  useEffect(() => {
    if (s?.job.state === "running" && !timer.current) {
      timer.current = window.setInterval(() => {
        load().then((r) => {
          if (r.job.state !== "running" && timer.current) {
            window.clearInterval(timer.current);
            timer.current = null;
          }
        });
      }, 1000);
    }
  }, [s?.job.state]);
  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setMsg(null);
    try {
      await f();
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    } finally {
      setBusy(false);
      load();
    }
  };
  if (!s) return null;
  const installed = s.installed;
  const signedIn = !!s.auth?.signed_in;
  const pct = s.job.total_bytes
    ? Math.round((s.job.done_bytes / s.job.total_bytes) * 100)
    : 0;
  return (
    <div className={`claude-panel ${embedded ? "embedded" : ""}`}>
      {!embedded && <h3>Claude Code</h3>}
      {!s.bubblewrap && (
        <p className="warn-text small">
          The sandbox program (bubblewrap) is not on this machine. Thus Claude
          Code cannot run yet. Start KodoKuru again with{" "}
          <code>./kodokuru.sh</code> (it installs bubblewrap), or run{" "}
          <code>kodokuru doctor --fix</code>.
        </p>
      )}
      <div className="claude-row">
        <span className={`dot-s ${installed ? "online" : "offline"}`} />
        <div className="grow">
          <b>Program</b>
          <div className="muted small">
            {installed
              ? `Claude Code ${(installed.version ?? "").replace(" (Claude Code)", "")} ${installed.managed ? "· installed by KodoKuru (it moves with the KodoKuru folder)" : `· ${installed.path}`}`
              : `Not installed${latest ? ` · the latest version is ${latest}` : ""}. KodoKuru downloads the official program of Anthropic and checks its checksum.`}
          </div>
          {s.job.state === "running" && (
            <div className="small">
              {s.job.message}
              {s.job.total_bytes > 0 && ` · ${pct}%`}
              <div className="meter">
                <div style={{ width: `${pct}%` }} />
              </div>
            </div>
          )}
          {s.job.state === "error" && (
            <div className="error small">{s.job.message}</div>
          )}
          {s.job.state === "done" && (
            <div className="ok small">{s.job.message}</div>
          )}
        </div>
        <button
          className={`btn small ${installed ? "" : "primary"}`}
          disabled={busy || s.job.state === "running"}
          onClick={() =>
            run(() =>
              api.post("/claude/install", { channel: "latest" }).then(() => {}),
            )
          }
        >
          {installed
            ? installed.managed
              ? "Update"
              : "Install a managed copy"
            : "Install Claude Code"}
        </button>
      </div>
      {/* Signing in needs the program: the step appears once it is installed. */}
      {signIn && installed && (
        <>
          <div className="claude-row">
            <span className={`dot-s ${signedIn ? "online" : "offline"}`} />
            <div className="grow">
              <b>Sign-in (Claude subscription)</b>
              <div className="muted small">
                {signedIn
                  ? `Signed in${s.auth?.plan ? ` · ${s.auth.plan} plan` : ""}${s.auth?.method && s.auth.method !== "claude.ai" ? ` · ${s.auth.method}` : ""}`
                  : "Not signed in. Engines with an API key do not need this."}
              </div>
            </div>
            {installed && !signedIn && !url && (
              <button
                className="btn small primary"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    const r = await api.post<{ url: string }>("/claude/login", {
                      console: false,
                    });
                    setUrl(r.url);
                  })
                }
              >
                Sign in
              </button>
            )}
            {installed && signedIn && (
              <button
                className="btn small ghost"
                disabled={busy}
                onClick={async () =>
                  (await confirmDialog({
                    title: "Sign out of Claude Code?",
                    message:
                      "Claude engines on this machine stop until you sign in again.",
                    ok: "Sign out",
                    danger: true,
                  })) && run(() => api.post("/claude/logout").then(() => {}))
                }
              >
                Sign out
              </button>
            )}
          </div>
          {url && (
            <div className="claude-login">
              <ol className="small">
                <li>
                  Open{" "}
                  <a href={url} target="_blank" rel="noreferrer noopener">
                    Anthropic's sign-in page
                  </a>{" "}
                  and give access with your Claude account.
                </li>
                <li>Copy the code that it shows, and paste it here.</li>
              </ol>
              <div className="row-actions">
                <input
                  className="grow"
                  autoComplete="off"
                  placeholder="Paste the code"
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                />
                <button
                  className="btn small primary"
                  disabled={busy || !code.trim()}
                  onClick={() =>
                    run(async () => {
                      const r = await api.post<{ message: string }>(
                        "/claude/login/code",
                        { code: code.trim() },
                      );
                      setCode("");
                      setUrl(null);
                      setMsg({ ok: true, text: r.message || "Signed in." });
                    })
                  }
                >
                  Finish sign-in
                </button>
                <button
                  className="btn small ghost"
                  onClick={() =>
                    run(() =>
                      api.post("/claude/login/cancel").then(() => setUrl(null)),
                    )
                  }
                >
                  Cancel
                </button>
              </div>
              <p className="muted small">
                The code goes directly to the official Claude Code program,
                which keeps the sign-in. KodoKuru does not keep it.
              </p>
            </div>
          )}
        </>
      )}
      {msg && (
        <div className={msg.ok ? "ok small" : "error small"}>{msg.text}</div>
      )}
    </div>
  );
}

interface CodexState {
  installed: {
    path: string;
    managed: boolean;
    version: string | null;
    direct_tools: boolean;
  } | null;
  bubblewrap: boolean;
  job: {
    state: string;
    message: string;
    done_bytes: number;
    total_bytes: number;
    version?: string | null;
  };
  auth: { version?: string; signed_in?: boolean; method?: string } | null;
  login: {
    state: "idle" | "waiting" | "done" | "error";
    url?: string | null;
    code?: string | null;
    message: string;
  };
}

/** Install, update and sign in Codex (device code: a link and a code to
 *  enter on any device). */
export function CodexPanel({
  embedded,
  onState,
}: {
  embedded?: boolean;
  onState?: (s: CodexState) => void;
}) {
  const [s, setS] = useState<CodexState | null>(null);
  const [latest, setLatest] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [copied, setCopied] = useState(false);
  const load = () =>
    api.get<CodexState>("/codex").then((r) => {
      setS(r);
      onState?.(r);
      return r;
    });
  useEffect(() => {
    load().then((r) => {
      if (!r.installed)
        api.get<{ version: string }>("/codex/latest").then(
          (x) => setLatest(x.version),
          () => {},
        );
    });
  }, []);
  // Poll while installing or while a sign-in waits for the user.
  const polling = s?.job.state === "running" || s?.login.state === "waiting";
  useEffect(() => {
    if (!polling) return;
    const t = window.setInterval(load, 2000);
    return () => window.clearInterval(t);
  }, [polling]);
  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setMsg(null);
    try {
      await f();
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    } finally {
      setBusy(false);
      load();
    }
  };
  if (!s) return null;
  const installed = s.installed;
  const signedIn = !!s.auth?.signed_in;
  const pct = s.job.total_bytes
    ? Math.round((s.job.done_bytes / s.job.total_bytes) * 100)
    : 0;
  const login = s.login;
  return (
    <div className={`claude-panel ${embedded ? "embedded" : ""}`}>
      {!embedded && <h3>Codex (ChatGPT)</h3>}
      {!s.bubblewrap && (
        <p className="warn-text small">
          The sandbox program (bubblewrap) is not on this machine. Thus Codex
          cannot run yet. Start KodoKuru again with <code>./kodokuru.sh</code>{" "}
          (it installs bubblewrap), or run <code>kodokuru doctor --fix</code>.
        </p>
      )}
      <div className="claude-row">
        <span className={`dot-s ${installed ? "online" : "offline"}`} />
        <div className="grow">
          <b>Program</b>
          <div className="muted small">
            {installed
              ? `Codex ${installed.version ?? ""} ${installed.managed ? "· installed by KodoKuru (it moves with the KodoKuru folder)" : `· ${installed.path}`}`
              : `Not installed${latest ? ` · the latest version is ${latest}` : ""}. KodoKuru verifies the official OpenAI package and installs Codex with its Code Mode helper.`}
          </div>
          {installed?.managed && (
            <div className={installed.direct_tools ? "eval-hint small" : "muted small"}>
              {installed.direct_tools
                ? "Code Mode helper missing. Select Repair to restore it. Codex can use KodoKuru’s tools directly until then."
                : "Code Mode helper installed."}
            </div>
          )}
          {s.job.state === "running" && (
            <div className="small">
              {s.job.message}
              {s.job.total_bytes > 0 && ` · ${pct}%`}
              <div className="meter">
                <div style={{ width: `${pct}%` }} />
              </div>
            </div>
          )}
          {s.job.state === "error" && (
            <div className="error small">{s.job.message}</div>
          )}
          {s.job.state === "done" && (
            <div className="ok small">{s.job.message}</div>
          )}
        </div>
        <div className="codex-actions">
          {installed?.managed && (
            <button
              type="button"
              className={`btn small${installed.direct_tools ? " primary" : ""}`}
              disabled={busy || s.job.state === "running"}
              title="Reinstall this version of Codex and its matching Code Mode helper. Keep your sign-in."
              onClick={() => run(() => api.post("/codex/repair").then(() => {}))}
            >
              Repair
            </button>
          )}
          <button
            type="button"
            className={`btn small ${installed ? "" : "primary"}`}
            disabled={busy || s.job.state === "running"}
            onClick={() => run(() => api.post("/codex/install").then(() => {}))}
          >
            {installed
              ? installed.managed
                ? "Update"
                : "Install a managed copy"
              : "Install Codex"}
          </button>
        </div>
      </div>
      {/* Signing in needs the program: the step appears once it is installed. */}
      {installed && (
        <>
          <div className="claude-row">
            <span className={`dot-s ${signedIn ? "online" : "offline"}`} />
            <div className="grow">
              <b>Sign-in (ChatGPT)</b>
              <div className="muted small">
                {signedIn
                  ? `Signed in${s.auth?.method === "api_key" ? " with an API key" : " with ChatGPT"}`
                  : login.state === "waiting"
                    ? "KodoKuru waits for you to type the code…"
                    : "Not signed in."}
              </div>
            </div>
            {!signedIn && login.state !== "waiting" && (
              <button
                className="btn small primary"
                disabled={busy}
                onClick={() =>
                  run(() => api.post("/codex/login").then(() => {}))
                }
              >
                Sign in
              </button>
            )}
            {signedIn && (
              <button
                className="btn small ghost"
                disabled={busy}
                onClick={async () =>
                  (await confirmDialog({
                    title: "Sign Codex out?",
                    message:
                      "ChatGPT engines on this machine stop until you sign in again.",
                    ok: "Sign out",
                    danger: true,
                  })) && run(() => api.post("/codex/logout").then(() => {}))
                }
              >
                Sign out
              </button>
            )}
          </div>
          {login.state === "waiting" && login.url && login.code && (
            <div className="claude-login">
              <ol className="small">
                <li>
                  Open{" "}
                  <a href={login.url} target="_blank" rel="noreferrer noopener">
                    {login.url.replace("https://", "")}
                  </a>{" "}
                  on a device, and sign in to ChatGPT.
                </li>
                <li>Type this code (it stops working after 15 minutes):</li>
              </ol>
              <div className="device-code">
                <span>{login.code}</span>
                <button
                  className="btn small ghost"
                  onClick={() =>
                    navigator.clipboard?.writeText(login.code!).then(
                      () => (
                        setCopied(true),
                        setTimeout(() => setCopied(false), 2000)
                      ),
                      () => {},
                    )
                  }
                >
                  {copied ? "Copied ✓" : "Copy"}
                </button>
              </div>
              <div className="row-actions">
                <span className="spinner" />
                <span className="muted small grow">
                  This page changes by itself when you are signed in.
                </span>
                <button
                  className="btn small ghost"
                  onClick={() =>
                    run(() => api.post("/codex/login/cancel").then(() => {}))
                  }
                >
                  Cancel
                </button>
              </div>
              <p className="muted small">
                Do not give this code to other persons. The official Codex
                program keeps the sign-in, and KodoKuru does not see it. If
                ChatGPT says that device codes are off, turn on device code
                authorization in ChatGPT → Settings → Security.
              </p>
            </div>
          )}
          {login.state === "error" && (
            <div className="error small">{login.message}</div>
          )}
        </>
      )}
      {msg && (
        <div className={msg.ok ? "ok small" : "error small"}>{msg.text}</div>
      )}
    </div>
  );
}
