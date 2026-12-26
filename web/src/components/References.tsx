// Workspaces that a workspace reads: read-only and live (see refs.rs).
import { useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import { Trash } from "./Icons";
import type { ReferenceScope, WorkspaceSummary } from "../types";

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

export interface RefSelection {
  reference_scope: ReferenceScope;
  reference_exclusions: string[];
  references: RefDraft[];
}

export function selection(w?: WorkspaceSummary): RefSelection {
  return {
    reference_scope: w?.reference_scope ?? "selected",
    reference_exclusions: w?.reference_exclusions ?? [],
    references: (w?.references ?? []).map(({ workspace, name, role }) => ({ workspace, name, role })),
  };
}

function eligible(w: WorkspaceSummary, self: string | undefined, scope: ReferenceScope) {
  return !w.standing && w.id !== self && (scope !== "admins" || w.admin_owned === true);
}

function addReference(list: RefDraft[], w: WorkspaceSummary): RefDraft[] {
  return [...list, { workspace: w.id, name: refName(w.name, list.map((r) => r.name)), role: "" }];
}

// The server evaluates the rule again. This preview keeps names and roles when
// switching between a group and a hand-picked list.
export function previewRefs(
  draft: RefSelection, workspaces: WorkspaceSummary[], self?: string,
): RefDraft[] {
  const scope = draft.reference_scope;
  if (scope === "selected") return draft.references;
  const matches = workspaces.filter(
    (w) => eligible(w, self, scope) && !draft.reference_exclusions.includes(w.id),
  );
  let list = draft.references.filter((r) => matches.some((w) => w.id === r.workspace));
  for (const w of matches) {
    if (!list.some((r) => r.workspace === w.id)) list = addReference(list, w);
  }
  return list;
}

function withoutReference(draft: RefSelection, id: string): RefSelection {
  const excluded = draft.reference_scope === "selected"
    ? []
    : [...new Set([...draft.reference_exclusions, id])];
  return {
    ...draft,
    reference_exclusions: excluded,
    references: draft.references.filter((r) => r.workspace !== id),
  };
}

export function ReferencesEditor({
  self, owner, workspaces, selection: draft, onChange, groups,
}: {
  self?: string;
  owner?: string;
  workspaces: WorkspaceSummary[];
  selection: RefSelection;
  onChange: (v: RefSelection) => void;
  groups: boolean;
}) {
  const value = previewRefs(draft, workspaces, self);
  const scope = draft.reference_scope;
  const setRefs = (references: RefDraft[]) => onChange({ ...draft, references });
  const selfOwner = owner ?? workspaces.find((w) => w.id === self)?.owner ?? "";
  // The selected workspaces first, then the others in the sidebar order.
  const others = workspaces
    .filter((w) => eligible(w, self, scope))
    .map((w, i) => ({ w, i, on: value.some((r) => r.workspace === w.id) }))
    .sort((a, b) => Number(b.on) - Number(a.on) || a.i - b.i)
    .map((x) => x.w);
  // References to workspaces that this user cannot see stay in the list.
  const unknown = value.filter(
    (r) => !others.some((w) => w.id === r.workspace),
  );
  const toggle = (w: WorkspaceSummary, on: boolean) => {
    if (!on) {
      onChange(withoutReference({ ...draft, references: value }, w.id));
    } else {
      onChange({
        ...draft,
        reference_exclusions: draft.reference_exclusions.filter((id) => id !== w.id),
        references: addReference(value, w),
      });
    }
  };
  const choose = (next: ReferenceScope) => {
    const proposed = { reference_scope: next, reference_exclusions: [], references: value };
    onChange({ ...proposed, references: previewRefs(proposed, workspaces, self) });
  };
  return (
    <>
    {groups && (
      <div className="ref-scope">
        <label>
          Workspace access
          <select value={scope} onChange={(e) => choose(e.target.value as ReferenceScope)}>
            <option value="selected">Selected Workspaces</option>
            <option value="admins">All Admin Workspaces</option>
            <option value="all">All Workspaces</option>
          </select>
        </label>
        {scope !== "selected" && (
          <p className="muted small">
            {scope === "admins"
              ? "Includes current and future workspaces owned by admins."
              : "Includes current and future workspaces, including those owned by members."}
            {" "}Agents stay separate. Uncheck a workspace to exclude it.
          </p>
        )}
      </div>
    )}
    {!others.length && !unknown.length && (
      <p className="muted small">No other matching workspaces yet.</p>
    )}
    <ul className="refs-list">
      {others.map((w) => {
        const i = value.findIndex((r) => r.workspace === w.id);
        const r = value[i];
        return (
          <li key={w.id} className={r ? "on" : ""}>
            <label className="check ref-row">
              <input
                type="checkbox"
                checked={!!r}
                onChange={(e) => toggle(w, e.target.checked)}
              />
              <b>{w.name}</b>
              {w.owner !== selfOwner && (
                <span className="muted small">
                  {w.owner_name ? `${w.owner_name}'s` : "no owner"}
                </span>
              )}
              {r && <code className="muted small">/refs/{r.name}</code>}
            </label>
            {r && (
              <input
                value={r.role}
                placeholder="What is it for the agent? For example: the RE researcher"
                onChange={(e) =>
                  setRefs(
                    value.map((x, j) =>
                      j === i ? { ...x, role: e.target.value } : x,
                    ),
                  )
                }
              />
            )}
          </li>
        );
      })}
      {unknown.map((r) => (
        <li key={r.workspace} className="on">
          <div className="ref-row">
            <b className="muted">(not available)</b>
            <code className="muted small">/refs/{r.name}</code>
            <span className="grow" />
            <button
              className="icon-btn small danger"
              title="Remove"
              onClick={() =>
                onChange(withoutReference(draft, r.workspace))
              }
            >
              <Trash size={14} />
            </button>
          </div>
        </li>
      ))}
    </ul>
    </>
  );
}

/** The references section of the workspace settings, with its own Save. */
export function WorkspaceReferences({
  wsId,
  workspaces,
  onChanged,
}: {
  wsId: string;
  workspaces: WorkspaceSummary[];
  /** The list of workspaces must be loaded again. */
  onChanged?: () => void;
}) {
  const me = workspaces.find((w) => w.id === wsId);
  const initial = selection(me);
  const [draft, setDraft] = useState<RefSelection | null>(null);
  const list = draft ?? initial;
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const dirty = JSON.stringify(list) !== JSON.stringify(initial);
  /** Stop a reader: remove this workspace from the reader's references. */
  const removeReader = async (id: string, name: string) => {
    const reader = workspaces.find((w) => w.id === id);
    if (!reader) return;
    const ok = await confirmDialog({
      title: `Remove the access of "${name}"?`,
      message: `"${name}" stops reading this workspace. You can add it again in the settings of "${name}".`,
      ok: "Remove access",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.put(`/workspaces/${id}/references`, withoutReference(selection(reader), wsId));
      setMsg({ ok: true, text: `"${name}" no longer reads this workspace.` });
      onChanged?.();
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };
  const save = async () => {
    try {
      await api.put(`/workspaces/${wsId}/references`, {
        ...list, references: previewRefs(list, workspaces, wsId),
      });
      setDraft(null);
      setMsg({
        ok: true,
        text: "Saved. The agent uses the change at its next run. A VM gets the new folders when it starts again.",
      });
      onChanged?.();
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };
  return (
    <section className="refs-section">
      <h3 className="refs-h">Workspaces that this workspace reads</h3>
      <p className="muted small">
        Read-only and live. The agent reads their conversation and files, and
        can ask their agents questions. Nothing is copied.
      </p>
      <ReferencesEditor
        self={wsId}
        workspaces={workspaces}
        groups={me?.admin_owned === true}
        selection={list}
        onChange={(v) => (setDraft(v), setMsg(null))}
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
      <h3 className="refs-h">Workspaces that read this workspace</h3>
      {me?.read_by?.length ? (
        <>
          <p className="muted small">
            They can see the conversation and files of this workspace, and their
            agents can ask questions here. Vault secrets are never visible to
            agents.
          </p>
          <ul className="refs-list">
            {me.read_by.map((r) => (
              <li key={r.id}>
                <div className="ref-row">
                  <b>{r.name}</b>
                  <span className="grow" />
                  <button
                    className="btn small ghost danger"
                    onClick={() => removeReader(r.id, r.name)}
                  >
                    Remove access
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <p className="muted small">No workspace reads this workspace.</p>
      )}
    </section>
  );
}
