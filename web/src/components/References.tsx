// Workspaces that a workspace reads: read-only and live (see refs.rs).
import { useState } from "react";
import { api } from "../api";
import { Trash } from "./Icons";
import type { WorkspaceSummary } from "../types";

export interface RefDraft {
  workspace: string;
  name: string;
  role: string;
}

/** A path-safe name from a workspace name ("RE research" → "re-research"),
 *  the same as the server makes, and not in `taken`. */
export function refName(title: string, taken: string[]): string {
  const base =
    title
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 36)
      .replace(/-+$/, "") || "ref";
  let n = base;
  for (let i = 2; taken.includes(n); i++) n = `${base}-${i}`;
  return n;
}

/** Edit a list of references. `self` is the workspace that reads (none
 *  while it is created). */
export function ReferencesEditor({
  self,
  workspaces,
  value,
  onChange,
}: {
  self?: string;
  workspaces: WorkspaceSummary[];
  value: RefDraft[];
  onChange: (v: RefDraft[]) => void;
}) {
  const title = (id: string) =>
    workspaces.find((w) => w.id === id)?.name ?? "(not available)";
  const candidates = workspaces.filter(
    (w) => w.id !== self && !value.some((r) => r.workspace === w.id),
  );
  return (
    <div className="refs-editor">
      {value.length > 0 && (
        <ul className="refs-list">
          {value.map((r, i) => (
            <li key={r.workspace}>
              <div className="ref-row">
                <b>{title(r.workspace)}</b>
                <code className="muted small">/refs/{r.name}</code>
                <span className="grow" />
                <button
                  className="icon-btn small danger"
                  title="Stop reading this workspace"
                  onClick={() => onChange(value.filter((_, j) => j !== i))}
                >
                  <Trash size={14} />
                </button>
              </div>
              <input
                value={r.role}
                placeholder="What is it for the agent? For example: the RE researcher"
                onChange={(e) =>
                  onChange(
                    value.map((x, j) =>
                      j === i ? { ...x, role: e.target.value } : x,
                    ),
                  )
                }
              />
            </li>
          ))}
        </ul>
      )}
      {candidates.length > 0 ? (
        <select
          value=""
          onChange={(e) => {
            const w = workspaces.find((x) => x.id === e.target.value);
            if (!w) return;
            onChange([
              ...value,
              {
                workspace: w.id,
                name: refName(
                  w.name,
                  value.map((r) => r.name),
                ),
                role: "",
              },
            ]);
          }}
        >
          <option value="">Add a workspace to read…</option>
          {candidates.map((w) => (
            <option key={w.id} value={w.id}>
              {w.name}
            </option>
          ))}
        </select>
      ) : (
        value.length === 0 && (
          <p className="muted small">There are no other workspaces to read.</p>
        )
      )}
    </div>
  );
}

/** The references section of the workspace settings, with its own Save. */
export function WorkspaceReferences({
  wsId,
  workspaces,
}: {
  wsId: string;
  workspaces: WorkspaceSummary[];
}) {
  const me = workspaces.find((w) => w.id === wsId);
  const initial: RefDraft[] = (me?.references ?? []).map((r) => ({
    workspace: r.workspace,
    name: r.name,
    role: r.role,
  }));
  const [list, setList] = useState<RefDraft[]>(initial);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const dirty = JSON.stringify(list) !== JSON.stringify(initial);
  const save = async () => {
    try {
      await api.put(`/workspaces/${wsId}/references`, { references: list });
      setMsg({
        ok: true,
        text: "Saved. The agent uses the change at its next run. A VM gets the new folders when it starts again.",
      });
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };
  return (
    <section className="refs-section">
      <h3>Workspaces that this workspace reads</h3>
      <p className="muted small">
        Read-only and live. The agent reads their conversation and files, and
        can ask their agents questions. Nothing is copied.
      </p>
      <ReferencesEditor
        self={wsId}
        workspaces={workspaces}
        value={list}
        onChange={(v) => (setList(v), setMsg(null))}
      />
      {(dirty || msg) && (
        <div className="row-actions">
          {dirty && (
            <button className="btn primary small" onClick={save}>
              Save references
            </button>
          )}
          {msg && (
            <span className={msg.ok ? "ok small" : "error small"}>
              {msg.text}
            </span>
          )}
        </div>
      )}
      {!!me?.read_by?.length && (
        <p className="notice info small">
          Read by {me.read_by.map((r) => `"${r.name}"`).join(", ")}. They can
          see the conversation and files of this workspace, and their agents can
          ask questions here. Vault secrets are never visible to agents.
        </p>
      )}
    </section>
  );
}
