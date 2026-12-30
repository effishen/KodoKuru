import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { Help } from "./Field";
import { Download } from "./Icons";

const groups = [
  {
    label: "Progress",
    options: [
      ["checklist", "Current checklist"],
      ["tasks", "Task board and notes"],
      ["verification", "Latest verification"],
      ["deliveries", "Delivery names and captions"],
    ],
  },
  {
    label: "Project memory",
    help: "The ledger supplies the latest active entries and resolved issues. Test definitions include commands and expected results.",
    options: [
      ["requirements", "Requirements"],
      ["constraints", "Constraints"],
      ["decisions", "Decisions"],
      ["issues", "Open and resolved issues"],
      ["tests", "Regression test definitions"],
    ],
  },
  {
    label: "Additional context",
    options: [
      ["facts", "Saved facts", "The keys and values saved in the workspace state."],
      ["summary", "Latest context summary", "The last summary KodoKuru saved to shorten the chat. It can cover earlier messages outside the selected chat range."],
      ["chat", "Chat messages", "Your messages and the main agent’s text replies, in time order. This excludes tool calls, internal messages and rewound chat."],
    ],
  },
];

const defaults = ["checklist", "tasks", "verification", "requirements", "constraints", "decisions", "issues"];
const all = groups.flatMap(group => group.options.map(([id]) => id));

function download(name: string, markdown: string) {
  const title = name.replace(/[^\p{L}\p{N}_-]+/gu, "-").slice(0, 60) || "workspace";
  const url = URL.createObjectURL(new Blob([markdown], { type: "text/markdown;charset=utf-8" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = `${title}-update-${new Date().toISOString().slice(0, 10)}.md`;
  document.body.appendChild(link);
  link.click();
  link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 10000);
}

export function WorkspaceExport({ id, name }: { id: string; name: string }) {
  const [sections, setSections] = useState(defaults);
  const [messages, setMessages] = useState("10");
  const [preview, setPreview] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);

  const select = (parts: string[]) => {
    setError("");
    setSections(parts);
  };
  const generate = async (save: boolean) => {
    setError("");
    setBusy(true);
    try {
      const text = preview || await api.post<string>(`/workspaces/${id}/export/markdown`, {
        sections,
        messages: sections.includes("chat") && messages !== "all" ? Number(messages) : undefined,
      });
      if (!active.current) return;
      if (save) download(name, text);
      else setPreview(text);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="ws-section workspace-export">
      {preview ? (
        <div className="ws-fields" key="preview">
          <p>This is the exact text of the Markdown file. Check it for private information before sharing.</p>
          <pre tabIndex={0} aria-label="Markdown preview">{preview}</pre>
        </div>
      ) : (
        <div className="ws-fields" key="choices">
          <p>Download a project update for <bdi>{name}</bdi> to use with another assistant.
            {" "}KodoKuru does not send it anywhere.</p>
          <div className="export-choices">
            <strong>{sections.length} of {all.length} sections</strong>
            <button className="link" disabled={busy} onClick={() => select(defaults)}>Defaults</button>
            <button className="link" disabled={busy} onClick={() => select(all)}>Select all</button>
            <button className="link" disabled={busy} onClick={() => select([])}>Clear</button>
          </div>
          {groups.map(group => (
            <fieldset className="export-box" key={group.label} disabled={busy}>
              <legend>{group.label}{group.help && <Help label={group.label}>{group.help}</Help>}</legend>
              <div className="export-options">
                {group.options.map(([key, label, hint]) => (
                  <div className="export-option" key={key}>
                    <label className="check">
                      <input type="checkbox" checked={sections.includes(key)} onChange={e =>
                        select(e.target.checked ? [...sections, key] : sections.filter(part => part !== key))} />
                      {label}
                    </label>
                    {hint && <Help label={label}>{hint}</Help>}
                  </div>
                ))}
              </div>
              {group.options.some(([key]) => key === "chat") && sections.includes("chat") && (
                <label className="export-range">
                  Chat history
                  <select value={messages} onChange={e => setMessages(e.target.value)}>
                    <option value="2">Latest 2 messages</option>
                    <option value="10">Latest 10 messages</option>
                    <option value="50">Latest 50 messages</option>
                    <option value="all">All messages</option>
                  </select>
                </label>
              )}
            </fieldset>
          ))}
          <p className="small muted">Records can include private text or pasted code. Preview the file before sharing.
            {" "}KodoKuru leaves out file contents, tool logs and private reasoning.</p>
        </div>
      )}
      {error && <div role="alert" className="error small">{error}</div>}
      <div className="row-actions ws-save">
        <button className="btn" disabled={busy || !sections.length}
          onClick={() => preview ? setPreview("") : generate(false)}>{preview ? "Back" : "Preview"}</button>
        <button className="btn primary" disabled={busy || !sections.length} onClick={() => generate(true)}>
          <Download size={16} /> {busy ? "Preparing…" : "Download .md"}
        </button>
      </div>
    </div>
  );
}
