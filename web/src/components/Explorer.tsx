import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api";
import { confirmDialog } from "./Dialog";
import {
  dragHasFiles,
  filesFromDrop,
  fmtSize,
  uploadOne,
  type Root,
  type UploadItem,
  type UploadProgress,
} from "../upload";
import {
  Close,
  Download,
  Expand,
  FileIcon,
  FilePlus,
  Folder,
  FolderPlus,
  Pencil,
  Trash,
  Upload,
} from "./Icons";

interface Entry {
  name: string;
  dir: boolean;
  size: number;
  mtime: number;
}

interface OpenFile {
  path: string;
  size: number;
  mtime: number;
  binary: boolean;
  too_large: boolean;
  mime: string;
  content: string | null;
}

const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);
const parentOf = (p: string) => p.split("/").slice(0, -1).join("/");
export const rawUrl = (
  wsId: string,
  root: Root,
  path: string,
  attachment = false,
) =>
  `/api/workspaces/${wsId}/download?${new URLSearchParams({
    root,
    path,
    ...(attachment ? { attachment: "true" } : {}),
  })}`;
const fmtTime = (ms: number) =>
  ms
    ? new Date(ms).toLocaleString(undefined, {
        dateStyle: "short",
        timeStyle: "short",
      })
    : "";

/**
 * The workspace's files: browse, open, edit, upload (button or drag and
 * drop, folders included), download (folders as .zip), new file or folder,
 * rename/move and delete. `panel` is the side panel; `full` is the large
 * window it expands into.
 */
export function Explorer({
  wsId,
  version,
  mode,
  onExpand,
  onClose,
  initial,
  refs,
}: {
  wsId: string;
  version: number;
  mode: "panel" | "full";
  onExpand?: () => void;
  onClose?: () => void;
  /** Open at this file or folder (of the workspace files). */
  initial?: { path: string; dir: boolean };
  /** Workspaces that this one reads: their files are read-only tabs. */
  refs?: { name: string; title: string }[];
}) {
  const full = mode === "full";
  const [root, setRoot] = useState<Root>("files");
  const ro = root.startsWith("ref:");
  const refTitle =
    refs?.find((r) => `ref:${r.name}` === root)?.title ?? root.slice(4);
  useEffect(() => {
    // A reference that was removed: back to the workspace files.
    if (ro && !refs?.some((r) => `ref:${r.name}` === root)) setRoot("files");
  }, [refs, root, ro]);
  const [path, setPath] = useState("");
  const [entries, setEntries] = useState<Entry[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [file, setFile] = useState<OpenFile | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [creating, setCreating] = useState<"file" | "folder" | null>(null);
  const [uploads, setUploads] = useState<UploadProgress[]>([]);
  const [drag, setDrag] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const pick = useRef<HTMLInputElement>(null);
  const dragDepth = useRef(0);

  const load = useCallback(
    () =>
      api
        .get<{ entries: Entry[] }>(
          `/workspaces/${wsId}/files?${new URLSearchParams({ root, path })}`,
        )
        .then((r) => setEntries(r.entries))
        .catch((e) => {
          // The folder went away (deleted by the agent?): go up.
          if (path) setPath(parentOf(path));
          else setMsg({ ok: false, text: e.message });
        }),
    [wsId, root, path],
  );
  useEffect(() => {
    load();
  }, [load, version]);
  useEffect(() => {
    setSelected(new Set());
    setRenaming(null);
    setCreating(null);
  }, [root, path, wsId]);
  useEffect(() => {
    setPath("");
    setFile(null);
    setDraft(null);
  }, [wsId, root]);
  useEffect(() => {
    if (!initial) return;
    setRoot("files");
    if (initial.dir) setPath(initial.path);
    else {
      setPath(parentOf(initial.path));
      api
        .get<OpenFile>(
          `/workspaces/${wsId}/files?${new URLSearchParams({ root: "files", path: initial.path })}`,
        )
        .then(
          (r) => setFile({ ...r, path: initial.path }),
          (e) => setMsg({ ok: false, text: `${initial.path}: ${e.message}` }),
        );
    }
    // Only when asked to open something new.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initial?.path, initial?.dir]);

  const dirty = draft !== null && file !== null && draft !== file.content;
  const leaveFile = async () =>
    !dirty ||
    (await confirmDialog({
      title: "Discard your changes?",
      message: `Your changes to ${file?.path} are not saved.`,
      ok: "Discard",
      cancel: "Keep editing",
      danger: true,
    }));

  const openFile = async (p: string) => {
    if (!(await leaveFile())) return;
    const r = await api.get<OpenFile>(
      `/workspaces/${wsId}/files?${new URLSearchParams({ root, path: p })}`,
    );
    setFile({ ...r, path: p });
    setDraft(null);
  };
  const open = (e: Entry) => {
    if (renaming) return;
    const p = join(path, e.name);
    if (e.dir) {
      setPath(p);
      return;
    }
    openFile(p).catch((err) => setMsg({ ok: false, text: err.message }));
  };

  const op = async (body: object, ok: string) => {
    try {
      await api.post(`/workspaces/${wsId}/files/op`, { root, ...body });
      setMsg({ ok: true, text: ok });
      await load();
      return true;
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
      return false;
    }
  };

  const save = async () => {
    if (!file || draft === null) return;
    try {
      const r = await fetch(
        `/api/workspaces/${wsId}/files/content?${new URLSearchParams({
          root,
          path: file.path,
          overwrite: "true",
          expect_mtime: String(file.mtime),
        })}`,
        {
          method: "PUT",
          headers: { "X-KodoKuru": "1" },
          body: draft,
        },
      );
      const j = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(j.error ?? r.statusText);
      setFile({ ...file, content: draft, mtime: j.mtime, size: j.size });
      setDraft(null);
      setMsg({ ok: true, text: `Saved ${file.path}.` });
      load();
    } catch (e: any) {
      setMsg({ ok: false, text: e.message });
    }
  };

  const upload = async (items: UploadItem[]) => {
    if (!items.length) return;
    setMsg(null);
    const set = (p: UploadProgress) =>
      setUploads((u) => [...u.filter((x) => x.path !== p.path), p]);
    let done = 0;
    for (const it of items) {
      const item = { ...it, path: join(path, it.path) };
      let r = await uploadOne(wsId, root, item, false, set);
      if (
        r.state === "exists" &&
        (await confirmDialog({
          title: `Replace ${item.path}?`,
          message: "A file with this name is already in this folder.",
          ok: "Replace",
          cancel: "Skip",
          danger: true,
        }))
      )
        r = await uploadOne(wsId, root, item, true, set);
      if (r.state === "done") done++;
    }
    await load();
    setMsg({
      ok: true,
      text: `Uploaded ${done} of ${items.length} file${items.length === 1 ? "" : "s"}.`,
    });
    // Finished rows fade out; failures stay until the next upload.
    setTimeout(
      () => setUploads((u) => u.filter((x) => x.state !== "done")),
      2500,
    );
  };

  const create = async () => {
    const n = newName.trim();
    if (!n) return;
    if (creating === "folder") {
      if (await op({ op: "mkdir", path: join(path, n) }, `Created ${n}/.`))
        setCreating(null);
      return;
    }
    const p = join(path, n);
    const r = await uploadOne(
      wsId,
      root,
      { path: p, file: new File([""], n) },
      false,
      () => {},
    );
    if (r.state !== "done")
      return setMsg({
        ok: false,
        text: r.error ?? "KodoKuru could not make it",
      });
    setCreating(null);
    await load();
    await openFile(p);
    setDraft("");
  };

  const rename = async (e: Entry) => {
    const n = newName.trim();
    setRenaming(null);
    if (!n || n === e.name) return;
    const from = join(path, e.name);
    const to = n.includes("/") ? n.replace(/^\/+/, "") : join(path, n);
    if (await op({ op: "rename", path: from, to }, `Renamed to ${to}.`))
      if (file?.path === from) setFile({ ...file, path: to });
  };

  const remove = async (names: string[]) => {
    if (!names.length) return;
    const what = names.length === 1 ? names[0] : `${names.length} items`;
    if (
      !(await confirmDialog({
        title: `Delete ${what}?`,
        message: "You cannot undo this.",
        ok: "Delete",
        danger: true,
      }))
    )
      return;
    for (const n of names) {
      const p = join(path, n);
      await api
        .post(`/workspaces/${wsId}/files/op`, { root, op: "delete", path: p })
        .catch((e) => setMsg({ ok: false, text: e.message }));
      if (file && (file.path === p || file.path.startsWith(p + "/")))
        (setFile(null), setDraft(null));
    }
    setSelected(new Set());
    await load();
    setMsg({ ok: true, text: `Deleted ${what}.` });
  };

  const onDrop = async (e: React.DragEvent) => {
    e.preventDefault();
    dragDepth.current = 0;
    setDrag(false);
    upload(await filesFromDrop(e.dataTransfer));
  };
  const dropProps = {
    onDragEnter: (e: React.DragEvent) => {
      if (!dragHasFiles(e)) return;
      e.preventDefault();
      dragDepth.current++;
      setDrag(true);
    },
    onDragOver: (e: React.DragEvent) => {
      if (dragHasFiles(e)) e.preventDefault();
    },
    onDragLeave: () => {
      dragDepth.current = Math.max(0, dragDepth.current - 1);
      if (!dragDepth.current) setDrag(false);
    },
    onDrop,
  };

  const crumbs = path ? path.split("/") : [];
  const toggle = (n: string) =>
    setSelected((s) => {
      const t = new Set(s);
      if (t.has(n)) t.delete(n);
      else t.add(n);
      return t;
    });
  const isImage = file?.mime.startsWith("image/") && !file.mime.includes("svg");

  const list = (
    <div
      className={`explorer-list ${drag ? "drag" : ""}`}
      {...(ro ? {} : dropProps)}
    >
      <div className="explorer-crumbs">
        <button className="link" onClick={() => setPath("")}>
          {root === "files"
            ? "files"
            : root === "inputs"
              ? "attachments"
              : refTitle}
        </button>
        {crumbs.map((c, i) => (
          <span key={i}>
            <span className="muted"> / </span>
            <button
              className="link"
              onClick={() => setPath(crumbs.slice(0, i + 1).join("/"))}
            >
              {c}
            </button>
          </span>
        ))}
      </div>
      {full && !ro && selected.size > 0 && (
        <div className="explorer-bulk">
          <span className="small">{selected.size} selected</span>
          <button
            className="btn small ghost"
            onClick={() => remove([...selected])}
          >
            <Trash size={14} /> Delete
          </button>
          <button className="link small" onClick={() => setSelected(new Set())}>
            Clear
          </button>
        </div>
      )}
      {creating && (
        <div className="explorer-new">
          {creating === "folder" ? (
            <Folder size={14} />
          ) : (
            <FileIcon size={14} />
          )}
          <input
            autoFocus
            placeholder={
              creating === "folder"
                ? "Folder name"
                : "File name, for example notes.md"
            }
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") create();
              if (e.key === "Escape") setCreating(null);
            }}
          />
          <button
            className="btn small primary"
            disabled={!newName.trim()}
            onClick={create}
          >
            Create
          </button>
          <button className="btn small ghost" onClick={() => setCreating(null)}>
            Cancel
          </button>
        </div>
      )}
      <ul className="explorer-rows">
        {path && (
          <li
            className="explorer-row up"
            onClick={() => setPath(parentOf(path))}
          >
            <Folder size={14} /> <span className="name">..</span>
          </li>
        )}
        {entries.map((e) => {
          const p = join(path, e.name);
          return (
            <li
              key={e.name}
              className={`explorer-row ${file?.path === p ? "sel" : ""} ${selected.has(e.name) ? "checked" : ""}`}
              onClick={() => open(e)}
            >
              {full && (
                <input
                  type="checkbox"
                  checked={selected.has(e.name)}
                  onClick={(ev) => ev.stopPropagation()}
                  onChange={() => toggle(e.name)}
                  aria-label={`Select ${e.name}`}
                />
              )}
              {e.dir ? <Folder size={14} /> : <FileIcon size={14} />}
              {renaming === e.name ? (
                <input
                  className="rename"
                  autoFocus
                  value={newName}
                  onClick={(ev) => ev.stopPropagation()}
                  onChange={(ev) => setNewName(ev.target.value)}
                  onBlur={() => rename(e)}
                  onKeyDown={(ev) => {
                    if (ev.key === "Enter") rename(e);
                    if (ev.key === "Escape") setRenaming(null);
                  }}
                />
              ) : (
                <span className="name" title={e.name}>
                  {e.name}
                </span>
              )}
              {full && (
                <span className="muted small time">{fmtTime(e.mtime)}</span>
              )}
              <span className="muted small size">
                {e.dir ? "" : fmtSize(e.size)}
              </span>
              <span
                className="row-tools"
                onClick={(ev) => ev.stopPropagation()}
              >
                {!ro && (
                  <button
                    className="icon-btn small"
                    title="Rename or move (type a path to move it)"
                    onClick={() => (setRenaming(e.name), setNewName(e.name))}
                  >
                    <Pencil size={14} />
                  </button>
                )}
                <a
                  className="icon-btn small"
                  title={e.dir ? "Download as .zip" : "Download"}
                  href={rawUrl(wsId, root, p, true)}
                >
                  <Download size={14} />
                </a>
                {!ro && (
                  <button
                    className="icon-btn small danger"
                    title="Delete"
                    onClick={() => remove([e.name])}
                  >
                    <Trash size={14} />
                  </button>
                )}
              </span>
            </li>
          );
        })}
        {!entries.length && !creating && (
          <li className="explorer-empty muted small">
            {ro
              ? "Empty."
              : "Empty. Drop files or folders here, or use Upload."}
          </li>
        )}
      </ul>
      {drag && (
        <div className="drop-hint">
          <Upload size={22} />
          Drop to upload into {root}/{path}
        </div>
      )}
    </div>
  );

  const viewer = file && (
    <div className="explorer-view">
      <div className="explorer-view-head">
        <span className="path" title={file.path}>
          {file.path}
          {dirty && <span className="dirty"> · edited</span>}
        </span>
        <span className="muted small">{fmtSize(file.size)}</span>
        {draft === null && file.content !== null && !ro && (
          <button
            className="btn small ghost"
            onClick={() => setDraft(file.content)}
          >
            <Pencil size={13} /> Edit
          </button>
        )}
        {draft !== null && (
          <>
            <button
              className="btn small primary"
              disabled={!dirty}
              onClick={save}
            >
              Save
            </button>
            <button
              className="btn small ghost"
              onClick={async () => (await leaveFile()) && setDraft(null)}
            >
              Cancel
            </button>
          </>
        )}
        <a
          className="btn small ghost"
          href={rawUrl(wsId, root, file.path, true)}
        >
          <Download size={13} />
        </a>
        <button
          className="icon-btn small"
          title="Close"
          onClick={async () =>
            (await leaveFile()) && (setFile(null), setDraft(null))
          }
        >
          <Close size={14} />
        </button>
      </div>
      {draft !== null ? (
        <textarea
          className="explorer-editor"
          spellCheck={false}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === "s") {
              e.preventDefault();
              save();
            }
          }}
        />
      ) : isImage ? (
        <div className="explorer-image">
          <img src={rawUrl(wsId, root, file.path)} alt={file.path} />
        </div>
      ) : file.content !== null ? (
        <pre className="explorer-pre">{file.content}</pre>
      ) : (
        <p className="muted small pad">
          {file.too_large ? "Too large to open here." : "Binary file."}{" "}
          <a href={rawUrl(wsId, root, file.path, true)}>Download it</a>.
        </p>
      )}
    </div>
  );

  return (
    <div className={`explorer ${full ? "full" : "panel"}`}>
      <div className="explorer-bar">
        <div className="seg" role="tablist">
          {(["files", "inputs"] as Root[]).map((r) => (
            <button
              key={r}
              className={root === r ? "on" : ""}
              onClick={async () => (await leaveFile()) && setRoot(r)}
            >
              {r === "files" ? "Files" : "Attachments"}
            </button>
          ))}
          {refs?.map((r) => (
            <button
              key={r.name}
              className={root === `ref:${r.name}` ? "on" : ""}
              title={`Files of the workspace "${r.title}" (read-only)`}
              onClick={async () =>
                (await leaveFile()) && setRoot(`ref:${r.name}`)
              }
            >
              {r.title}
            </button>
          ))}
        </div>
        <span className="grow" />
        {!ro && (
          <>
            <button
              className="icon-btn"
              title="Upload files"
              onClick={() => pick.current?.click()}
            >
              <Upload />
            </button>
            <button
              className="icon-btn"
              title="New folder"
              onClick={() => (setCreating("folder"), setNewName(""))}
            >
              <FolderPlus />
            </button>
            <button
              className="icon-btn"
              title="New file"
              onClick={() => (setCreating("file"), setNewName(""))}
            >
              <FilePlus />
            </button>
          </>
        )}
        <a
          className="icon-btn"
          title={`Download ${path || root} as .zip`}
          href={rawUrl(wsId, root, path, true)}
        >
          <Download />
        </a>
        {onExpand && (
          <button
            className="icon-btn"
            title="Open the file explorer"
            onClick={onExpand}
          >
            <Expand />
          </button>
        )}
        {onClose && (
          <button
            className="icon-btn"
            title="Close"
            onClick={async () => (await leaveFile()) && onClose()}
          >
            <Close />
          </button>
        )}
        <input
          ref={pick}
          type="file"
          multiple
          hidden
          onChange={(e) => {
            const fs = Array.from(e.target.files ?? []);
            e.target.value = "";
            upload(fs.map((f) => ({ path: f.name, file: f })));
          }}
        />
      </div>
      <p className="explorer-about muted small">
        {root === "files"
          ? "The working folder of the agent: it reads, makes and changes files here (/workspace in its VM)."
          : root === "inputs"
            ? "Files that you give the agent to read, for example files that you attach in the chat. The agent cannot change them (/inputs in its VM)."
            : `The files of the workspace "${refTitle}", which this workspace reads. Read-only here; change them in that workspace (${root.replace("ref:", "/refs/")}/files for the agent).`}
      </p>
      {uploads.length > 0 && (
        <ul className="uploads">
          {uploads.map((u) => (
            <li key={u.path} className={u.state}>
              <span className="name" title={u.path}>
                {u.path}
              </span>
              {u.state === "uploading" && (
                <span className="meter">
                  <span
                    style={{
                      width: `${u.total ? (u.loaded / u.total) * 100 : 100}%`,
                    }}
                  />
                </span>
              )}
              <span className="small">
                {u.state === "done"
                  ? "✓"
                  : u.state === "uploading"
                    ? fmtSize(u.loaded)
                    : u.error}
              </span>
            </li>
          ))}
        </ul>
      )}
      {msg && (
        <div className={`${msg.ok ? "ok" : "error"} small explorer-msg`}>
          {msg.text}
        </div>
      )}
      <div className="explorer-body">
        {list}
        {viewer}
      </div>
    </div>
  );
}

/** The explorer in a large window over the app. */
export function ExplorerWindow({
  wsId,
  version,
  onClose,
  initial,
  refs,
}: {
  wsId: string;
  version: number;
  onClose: () => void;
  initial?: { path: string; dir: boolean };
  refs?: { name: string; title: string }[];
}) {
  useEffect(() => {
    // Escape closes, unless it's for an input (cancel a rename, leave the
    // editor). The target is checked, not the focus: React may already have
    // removed the input by the time this runs.
    const k = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (
        e.key === "Escape" &&
        !["INPUT", "TEXTAREA"].includes(t?.tagName ?? "")
      )
        onClose();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, [onClose]);
  return (
    <div className="modal-bg explorer-back" onClick={onClose}>
      <div className="explorer-window" onClick={(e) => e.stopPropagation()}>
        <Explorer
          wsId={wsId}
          version={version}
          mode="full"
          onClose={onClose}
          initial={initial}
          refs={refs}
        />
      </div>
    </div>
  );
}
