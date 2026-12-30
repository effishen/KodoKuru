import { useRef, useState } from "react";
import { api, ApiError } from "../api";
import type { Skill } from "../types";
import { confirmDialog } from "./Dialog";
import { Help } from "./Field";
import { Download, Upload } from "./Icons";

const activation = {
  always: "Always active",
  on_demand: "Load when relevant",
  disabled: "Disabled",
};
type Bundle = {
  format: string;
  version: number;
  skills: (Skill & { activation: keyof typeof activation })[];
};
type Mode = "merge" | "replace";
type Preview = {
  revision: string;
  added: string[];
  updated: string[];
  unchanged: string[];
  removed: string[];
  disabled_builtins: string[];
  applied: boolean;
};

function Changes({ plan, bundle }: { plan: Preview; bundle: Bundle }) {
  const added = new Set(plan.added);
  const updated = new Set(plan.updated);
  const always = bundle.skills.filter(s => s.activation === "always").map(s => s.name);
  return (
    <div className="transfer-preview">
      <strong>Import preview</strong>
      <p role="status">
        {added.size} new · {updated.size} to replace · {plan.unchanged.length} unchanged
      </p>
      {plan.removed.length > 0 && (
        <p className="error">Delete with library history ({plan.removed.length}) — {plan.removed.join(", ")}</p>
      )}
      {plan.disabled_builtins.length > 0 && (
        <p className="error">Reset and disable missing built-ins — {plan.disabled_builtins.join(", ")}</p>
      )}
      {always.length > 0 && (
        <p><strong>Active on every run</strong> — {always.join(", ")}</p>
      )}
      <details className="transfer-details">
        <summary>Review skills and tool groups ({bundle.skills.length})</summary>
        {bundle.skills.map(skill => (
          <details key={skill.name}>
            <summary>
              <b>{skill.name}</b> · {added.has(skill.name) ? "New" : updated.has(skill.name) ? "Replace" : "Unchanged"}
              {" · "}{activation[skill.activation]}
            </summary>
            <p>{skill.description}</p>
            <p>Tool groups — {skill.tools.join(", ") || "None"}</p>
            <pre>{skill.body}</pre>
          </details>
        ))}
      </details>
    </div>
  );
}

export function SkillTransfer({ busy, refresh }: { busy: boolean; refresh: () => Promise<void> }) {
  const picker = useRef<HTMLInputElement>(null);
  const [progress, setProgress] = useState("");
  const [error, setError] = useState("");
  const [result, setResult] = useState("");
  const [file, setFile] = useState<{ name: string; bundle: Bundle } | null>(null);
  const [mode, setMode] = useState<Mode>("merge");
  const [plan, setPlan] = useState<Preview | null>(null);
  const disabled = busy || !!progress;
  const replace = mode === "replace";

  async function download() {
    setProgress("Preparing download…");
    setError("");
    setResult("");
    try {
      const data = await api.get<Bundle>("/skill-library/export");
      const url = URL.createObjectURL(new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = `kodokuru-skills-${new Date().toISOString().slice(0, 10)}.json`;
      document.body.appendChild(link);
      link.click();
      link.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 10000);
      setResult(`Exported ${data.skills.length} skills.`);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setProgress("");
    }
  }

  async function preview(next: Mode, selected?: File) {
    setPlan(null);
    setError("");
    setResult("");
    setMode(next);
    setProgress("Checking skills…");
    if (selected) setFile(null);
    try {
      let source = file;
      if (selected) {
        if (selected.size > 16 * 1024 * 1024) throw new Error("Choose a file up to 16 MiB.");
        const text = new TextDecoder("utf-8", { fatal: true }).decode(await selected.arrayBuffer());
        const bundle: Bundle = JSON.parse(text);
        if (bundle?.format !== "kodokuru-skills" || !Array.isArray(bundle.skills)) {
          throw new Error("Choose the JSON file from Export all in Settings → Skills.");
        }
        source = { name: selected.name, bundle };
        // The combined active skills can exceed the limit for a merge even
        // when the uploaded library fits by itself. Keep both modes available.
        setFile(source);
      }
      if (!source) return;
      const response = await api.post<Preview>("/skill-library/import", { mode: next, bundle: source.bundle });
      setPlan(response);
    } catch (e: any) {
      if (e instanceof SyntaxError || (e instanceof ApiError && e.status === 422)) {
        setFile(null);
        setError("Choose a valid JSON file from Export all in Settings → Skills.");
      } else {
        setError(e.message);
      }
    } finally {
      setProgress("");
    }
  }

  async function apply() {
    if (!file || !plan || disabled) return;
    if (replace && !await confirmDialog({
      title: "Replace the skill library?",
      message: `Import ${file.bundle.skills.length} skills. Delete ${plan.removed.length} missing custom skills and their library history. Reset and disable ${plan.disabled_builtins.length} missing built-ins. Workspace copies stay in place.`,
      ok: "Replace library",
      danger: true,
    })) return;
    setProgress("Importing skills…");
    setError("");
    setResult("");
    try {
      const response = await api.post<Preview>("/skill-library/import", {
        mode, bundle: file.bundle, expected: plan.revision,
      });
      if (!response.applied) throw new Error("Preview the import again.");
      setPlan(null);
      setFile(null);
      setResult(`Import complete. ${response.added.length} added · ${response.updated.length} replaced · ${response.unchanged.length} unchanged · ${response.removed.length} deleted · ${response.disabled_builtins.length} built-ins disabled.`);
      await refresh();
    } catch (e: any) {
      setPlan(null);
      setError(e.message);
    } finally {
      setProgress("");
    }
  }

  return (
    <section className="global-instructions skill-transfer" aria-label="Transfer skills">
      <div className="transfer-title">
        <h3>Transfer skills</h3>
        <Help label="skill transfer">
          The JSON file includes all library skills, their tool groups and activation settings.
          It excludes global instructions, earlier versions, evals and private workspace copies.
          Use files from a trusted source. Check the instructions before you import them.
        </Help>
      </div>
      <p className="muted small">Move the library between installations. Workspace copies stay in place.</p>
      <div className="row-actions">
        <button className="btn" onClick={download} disabled={disabled}>
          <Download size={16} /> Export all
        </button>
        <button className="btn" onClick={() => picker.current?.click()} disabled={disabled}>
          <Upload size={16} /> {file ? "Choose another file" : "Import skills"}
        </button>
        <input type="file" hidden ref={picker} accept=".json,application/json"
          aria-label="Skills JSON file"
          onChange={e => {
            const selected = e.target.files?.[0];
            e.target.value = "";
            if (selected) void preview("merge", selected);
          }}
        />
      </div>
      {file && (
        <>
          <p className="transfer-file"><b>{file.name}</b> · {file.bundle.skills.length} skills</p>
          <div className="transfer-modes" role="radiogroup" aria-label="Import mode">
            {(["merge", "replace"] as const).map(option => (
              <label key={option} className={option === mode ? "selected" : ""}>
                <input type="radio" name="skill-mode" checked={mode === option}
                  disabled={disabled} onChange={() => void preview(option)} />
                <span>
                  <b>{option === "merge" ? "Merge" : "Replace all"}</b>
                  <span className="small muted">{option === "merge"
                    ? "Replace matching names. Keep other skills."
                    : "Delete missing custom skills and their history. Reset and disable missing built-ins."}</span>
                </span>
              </label>
            ))}
          </div>
          {plan && <Changes bundle={file.bundle} plan={plan} />}
        </>
      )}
      {progress && <p role="status" className="small muted">{progress}</p>}
      {error && <p role="alert" className="small error">{error}</p>}
      {result && <p role="status" className="small ok">{result}</p>}
      {file && (
        <div className="row-actions">
          {plan ? (
            <button className={`btn ${replace ? "danger" : "primary"}`} onClick={apply} disabled={disabled}>
              {replace ? "Import and replace all" : "Import and merge"}
            </button>
          ) : (
            <button className="btn" onClick={() => void preview(mode)} disabled={disabled}>Preview again</button>
          )}
          <button className="btn ghost" disabled={disabled}
            onClick={() => { setFile(null); setPlan(null); setError(""); setResult(""); }}>
            Cancel
          </button>
        </div>
      )}
    </section>
  );
}
