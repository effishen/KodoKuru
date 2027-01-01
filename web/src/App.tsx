import { Help } from "./components/Field";
import { useReplyNotifications, type ReplyOptions } from "./components/ReplyNotifications";
import { useFonts, type Fonts } from "./components/Appearance";
import type { ChatDisplay } from "./chatDisplay";
import { useSoftwareUpdate } from "./components/SoftwareUpdate";
import { KuruCho, KuruChoLink } from "./components/KuruCho";
import { NotificationButton, WorkspaceNotifications, useNotifications, useReadCompletions } from "./components/Notifications";
import { EngineUsage } from "./components/EngineUsage";
import {
  AgentList,
  AgentEditor,
  AgentBar,
  AgentPanel,
  useMonitoring,
} from "./components/Agents";
import { Inspector, Ledger } from "./components/Panels";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, ApiError, live } from "./api";
import { ChatDrafts } from "./drafts";
import { confirmDialog, noticeDialog } from "./components/Dialog";
import { ReferencesEditor, selection, previewRefs, type RefSelection } from "./components/References";
import { useGlobalLive, useWorkspace } from "./hooks";
import type {
  AppState,
  Template,
  WorkspaceStatus,
  WorkspaceSummary,
} from "./types";
import { HostLabel, Login, ServerIdentity, Setup } from "./components/Auth";
import { Chat, stateLabel } from "./components/Chat";
import { WorkspaceScreen, type ScreenTarget } from "./components/Screen";
import {
  Bell,
  Chevron,
  Close,
  Dots,
  Download,
  Gear,
  Logo,
  Panel,
  Plus,
  Menu,
  Pencil,
  Trash,
} from "./components/Icons";
import { applyOrder, Grip, useReorder } from "./components/Reorder";
import { ContextMenu, menuAt, type MenuAt } from "./components/Menu";
import {
  Board,
  ChecklistView,
  Envs,
  SkillsPanel,
} from "./components/SidePanel";
import {
  EngineSelect,
  Settings,
  WorkspaceSettingsPage,
  type WsTab,
} from "./components/Settings";
import { Explorer, ExplorerWindow } from "./components/Explorer";
import { useEngineCatalog, workspaceEngines } from "./components/Engines";

function NewWorkspace({
  home,
  onClose,
  onCreated,
  workspaces,
  me,
}: {
  home: string;
  onClose: () => void;
  onCreated: (id: string) => void;
  workspaces: WorkspaceSummary[];
  me?: { id: string; role: string } | null;
}) {
  const [refs, setRefs] = useState<RefSelection>(() => selection());
  const [templates, setTemplates] = useState<Template[]>([]);
  const [tpl, setTpl] = useState("general");
  const [name, setName] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  // Match kk_core::slugify. The server reserves the folder at creation.
  const suggested =
    name
      .replace(/[^a-zA-Z0-9]+/g, "-")
      .replace(/^-|-$/g, "")
      .toLowerCase()
      .slice(0, 48) || (name.trim() ? "untitled" : "");
  const selected = folder ?? suggested;
  const valid =
    folder === null ||
    (/^[\p{L}\p{N}._ -]+$/u.test(folder) &&
      !folder.startsWith(".") &&
      folder === folder.trim() &&
      new TextEncoder().encode(folder).length <= 128);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const { info: engines, error: catalogError } = useEngineCatalog();
  const [engine, setEngine] = useState("");
  const template = templates.find((t) => t.id === tpl);
  const choices = workspaceEngines(engines, template?.settings, me?.role === "member");
  const pick = choices.chat.some((e) => e.id === engine) ? engine : choices.only?.id ?? "";
  const needsChoice = !pick && !choices.current &&
    !!(template?.settings.allowed_engines.length || template?.settings.default_engine);
  const canCreate = !!name.trim() && valid && !!template && !needsChoice;
  useEffect(() => {
    api
      .get<{ templates: { template: Template }[] }>("/templates")
      .then((r) => setTemplates(r.templates.map((t) => t.template)));
  }, []);
  const create = async () => {
    if (busy || !canCreate) return;
    setErr(null);
    setBusy(true);
    try {
      const r = await api.post<{ id: string }>("/workspaces", {
        name,
        folder,
        template: tpl,
        engine: pick || null,
        ...refs,
        references: previewRefs(refs, workspaces),
      });
      onCreated(r.id);
    } catch (e: any) {
      setErr(e.message);
      setBusy(false);
    }
  };
  return (
    <div className="modal-bg" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>New workspace</h2>
          <button className="icon-btn" onClick={onClose}>
            <Close />
          </button>
        </div>
        <p className="muted small">
          Each workspace has its own folder for files, skills, VMs and history.
        </p>
        <label className="form">
          Name
          <input
            autoFocus
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              setErr(null);
            }}
            placeholder="For example: Router firmware analysis"
            onKeyDown={(e) => e.key === "Enter" && name && create()}
          />
        </label>
        <div className="form workspace-folder">
          <div className="folder-label">
            <label htmlFor="new-folder">Folder name</label>
            {folder !== null && (
              <button
                className="btn small"
                onClick={() => {
                  setFolder(null);
                  setErr(null);
                }}
              >
                Use suggested name
              </button>
            )}
          </div>
          <input
            id="new-folder"
            value={selected}
            placeholder="Use the workspace name"
            spellCheck={false}
            aria-invalid={!valid}
            aria-describedby="folder-preview"
            onChange={(e) => {
              setFolder(e.target.value);
              setErr(null);
            }}
            onKeyDown={(e) => e.key === "Enter" && create()}
          />
          <div id="folder-preview" className="small">
            {valid ? (
              <>
                <code>
                  {home}/workspaces/{selected || "<name>"}/
                </code>
                {folder === null && (
                  <div className="muted">
                    If the folder exists, KodoKuru adds a number.
                  </div>
                )}
              </>
            ) : (
              <span className="error">
                Use one name up to 128 bytes. Use letters, numbers, spaces,
                dots, dashes or underscores. Do not start with a dot or use
                spaces at either end.
              </span>
            )}
          </div>
        </div>
        <div className="templates">
          {templates.map((t) => (
            <button
              key={t.id}
              className={`template ${tpl === t.id ? "on" : ""}`}
              onClick={() => setTpl(t.id)}
            >
              <b>{t.name}</b>
              <span className="muted small">{t.description}</span>
              <span className="small">
                {t.skills.length} skills
                {t.preload.length
                  ? ` (always on: ${t.preload.join(", ")})`
                  : ""}{" "}
                ·{" "}
                {t.settings.verification === "reviewer"
                  ? "independent reviewer"
                  : t.settings.verification === "off"
                    ? "no check"
                    : "self-check"}
              </span>
            </button>
          ))}
        </div>
        <div className="form">
          <EngineSelect
            label="Engine of the agent"
            hint="The model that the agent of this workspace uses. You can change it later in the chat box or in the workspace settings."
            chat={choices.chat}
            value={pick}
            onChange={setEngine}
            emptyLabel={choices.only ? undefined : choices.current
              ? `Automatic (${choices.current.id})` : "Choose an allowed engine"}
          />
          {engines && needsChoice && !choices.chat.length && (
            <div className="error small" role="alert">
              This template has no chat engine available to you. Select another template or check engine sharing.
            </div>
          )}
        </div>
        {(me?.role === "admin" || workspaces.length > 0) && (
          <div className="refs-new">
            <b className="small">Read other workspaces (optional)</b>
            <p className="muted small">
              The agent reads their conversation and files, read-only and live,
              and can ask their agents questions. For example: a developer
              workspace that reads a research workspace.
            </p>
            <ReferencesEditor
              owner={me?.id}
              workspaces={workspaces}
              groups={me?.role === "admin"}
              selection={refs}
              onChange={setRefs}
            />
          </div>
        )}
        {catalogError && <div className="error">{catalogError}</div>}
        {err && <div className="error">{err}</div>}
        <div className="row-actions">
          <button
            className="btn primary"
            disabled={!canCreate || busy}
            onClick={create}
          >
            {busy ? "Creating…" : "Create workspace"}
          </button>
        </div>
      </div>
    </div>
  );
}

type UiPrefs = {
  fonts?: Fonts;
  chat_display?: ChatDisplay;
  reply_notifications?: boolean;
  reply_options?: ReplyOptions;
  workspace?: string | null;
  kurucho?: boolean;
  panel?: boolean;
  panel_width?: number;
  overlay_width?: number;
  tab?: PanelTab;
  internal?: boolean;
  /** Workspace ids in the user's order, for each group. */
  ws_order?: Record<string, string[]>;
  group_order?: string[];
  /** Groups whose workspaces are hidden. */
  hidden?: string[];
  /** All other users' workspaces are hidden (admins). */
  users_hidden?: boolean;
};

function SidebarSection({
  item,
  empty,
  onAdd,
  children,
}: {
  item: "workspace" | "agent";
  empty: boolean;
  onAdd: () => void;
  children: React.ReactNode;
}) {
  const title = item === "workspace" ? "Workspaces" : "Agents";
  const action = `New ${item}`;
  return (
    <section className="side-section" aria-label={title}>
      <div className="side-label side-heading">
        <span>{title}</span>
        <button
          className="icon-btn small"
          title={action}
          aria-label={action}
          onClick={onAdd}
        >
          <Plus />
        </button>
      </div>
      {empty && (
        <button className="side-add" onClick={onAdd}>
          Create your first {item}
        </button>
      )}
      {children}
    </section>
  );
}

type WsGroupT = { key: string; label: string; items: WorkspaceSummary[] };

/** A group of workspaces in the sidebar: a header that moves the group and
 *  hides or shows its workspaces, and workspaces that move in the group. */
function WsGroup({
  group,
  many,
  hidden,
  dragging,
  handle,
  order,
  onToggle,
  onReorder,
  renderItem,
}: {
  group: WsGroupT;
  many: boolean;
  hidden: boolean;
  dragging: boolean;
  /** Absent: the group does not move. */
  handle?: React.HTMLAttributes<HTMLButtonElement>;
  order?: string[];
  onToggle: () => void;
  onReorder: (ids: string[]) => void;
  renderItem: (
    w: WorkspaceSummary,
    handle: React.HTMLAttributes<HTMLButtonElement>,
  ) => React.ReactNode;
}) {
  const items = applyOrder(group.items, (w) => w.id, order);
  const r = useReorder(items, (w) => w.id, onReorder);
  return (
    <div
      className={`ws-group ${dragging ? "dragging" : ""}`}
      data-drag-id={group.key}
    >
      {many ? (
        <div className="side-label group-head">
          <button
            className="group-toggle"
            aria-expanded={!hidden}
            title={hidden ? "Show these workspaces" : "Hide these workspaces"}
            onClick={onToggle}
          >
            <Chevron open={!hidden} size={12} />
            <span className="group-name">{group.label}</span>
            {hidden && (
              <span className="group-count">{group.items.length}</span>
            )}
          </button>
          {handle && (
            <button
              className="drag-handle"
              title="Drag to move this group (or use the arrow keys)"
              aria-label={`Move the group ${group.label}`}
              {...handle}
            >
              <Grip />
            </button>
          )}
        </div>
      ) : group.key !== "mine" ? (
        <div className="side-label">{group.label}</div>
      ) : null}
      {!hidden && (
        <div ref={r.container}>
          {r.sorted.map((w) => (
            <div
              key={w.id}
              data-drag-id={w.id}
              className={`drag-item ${r.dragging === w.id ? "dragging" : ""}`}
            >
              {renderItem(w, r.handle(w.id))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

type PanelTab =
  | "checklist"
  | "tasks"
  | "ledger"
  | "skills"
  | "envs"
  | "files"
  | "inference";
const PANEL_TABS: PanelTab[] = [
  "checklist",
  "tasks",
  "ledger",
  "skills",
  "envs",
  "files",
  "inference",
];

// A workspace's status, from the server (older servers: the running count).
const st = (w: WorkspaceSummary): WorkspaceStatus =>
  w.status ??
  (w.approvals
    ? { state: "approval" }
    : w.running
      ? { state: "working" }
      : { state: "idle" });

function statusText(s: WorkspaceStatus): string {
  switch (s.state) {
    case "working":
      return (s.agents ?? 1) > 1 ? `Working · ${s.agents} agents` : "Working";
    case "queued":
      return `Queued for ${s.engine}`;
    case "waiting":
      return `Waiting for ${s.engine}`;
    case "approval":
      return "Needs your approval";
    case "paused":
      return "Paused";
    case "error":
      return "Stopped: error";
    default:
      return "";
  }
}

const dotClass = (s: WorkspaceStatus) =>
  s.state === "working"
    ? "running"
    : s.state === "queued" || s.state === "waiting"
      ? "waiting"
      : s.state;

function WorkspaceReads({ workspace, open }: { workspace: WorkspaceSummary; open: () => void }) {
  const names = (workspace.references ?? [])
    .filter((r) => r.available)
    .map((r) => r.title ?? r.name);
  if (!names.length) return null;
  const all = names.join(", ");
  const more = names.length > 2 || (names.length === 2 && all.length > 16);
  return (
    <div className="ws-reads">
      <button type="button" className="ws-reads-link" onClick={open}
        aria-label={`${workspace.name} reads ${all}. Open Workspace access`}>
        <span aria-hidden="true">↗</span> Reads
        <bdi>{more ? names[0] : all}</bdi>
        {more && <span>+{names.length - 1}</span>}
      </button>
      <Help label={`what ${workspace.name} reads`}>
        <bdi>{workspace.name}</bdi> can read the files and conversations of <bdi>{all}</bdi>.
        {" "}Select Reads to open Workspace access.
      </Help>
    </div>
  );
}

function useUiPrefs(userId: string) {
  const path = `/me/ui?user_id=${encodeURIComponent(userId)}`;
  const [ui, saveUi] = useState<UiPrefs>({});
  const [loaded, setLoaded] = useState(false);
  const lastQueued = useRef<UiPrefs | null>(null);
  const writes = useRef(Promise.resolve());
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    let active = true;
    api
      .get<UiPrefs>(path)
      .then((prefs) => {
        if (!active) return;
        // Import older browser choices only if this account has no saved value.
        lastQueued.current = prefs;
        const initial = { ...prefs };
        try {
          for (const [key, field] of Object.entries({
            "kk.ws": "workspace",
            "kk.panel": "panel",
            "kk.tab": "tab",
            "kk.internal": "internal",
          })) {
            const value = localStorage.getItem(key);
            if (value !== null && !(field in prefs)) {
              const v = JSON.parse(value);
              const flag = field === "panel" || field === "internal";
              if (typeof v === (flag ? "boolean" : "string"))
                Object.assign(initial, { [field]: v });
            }
          }
        } catch {
          /* Browser storage may be disabled. */
        }
        // Preserve a chat or microphone selection made while preferences load.
        saveUi(current => ({ ...initial, ...current }));
      })
      .catch((e) => {
        // The API client refreshes the session if the account changed.
        if (active && !(e instanceof ApiError && e.status === 401))
          void noticeDialog(
            "Could not load your layout",
            "Changes to your layout will stay in this tab until you reload.",
          );
      })
      .finally(() => {
        if (active) setLoaded(true);
      });
    return () => {
      mounted.current = false;
      active = false;
    };
  }, [path]);
  useEffect(() => {
    if (
      !loaded ||
      !lastQueued.current ||
      JSON.stringify(ui) === JSON.stringify(lastQueued.current)
    )
      return;
    lastQueued.current = ui;
    // Do not let a slow request overwrite a newer selection.
    writes.current = writes.current
      .then(async () => {
        if (mounted.current) await api.put(path, ui);
      })
      .catch((e) => {
        if (mounted.current && !(e instanceof ApiError && e.status === 401))
          void noticeDialog("Could not save your layout");
      });
  }, [loaded, path, ui]);
  return { ui, saveUi, loaded };
}

function panelBounds(viewport: number, overlay: boolean) {
  // Preserve the original defaults. Keep space for the chat or, on phones,
  // a strip of the backdrop so the panel can still be dismissed.
  const compact = viewport <= 1100;
  const max = overlay
    ? Math.floor(viewport * 0.92)
    : Math.max(260, viewport - (compact ? 240 + 320 : 268 + 420));
  const min = Math.min(260, max);
  const initial = overlay ? 380 : compact ? 300 : 340;
  const clamp = (n: number) => Math.max(min, Math.min(max, Math.round(n)));
  return { min, max, initial, clamp };
}

function ResizablePanel({
  overlay,
  saved,
  onSave,
  children,
}: {
  overlay: boolean;
  saved?: number;
  onSave: (width?: number) => void;
  children: React.ReactNode;
}) {
  const [viewport, setViewport] = useState(() => window.innerWidth);
  const [draft, setDraft] = useState<number | null>(null);
  const drag = useRef<{ id: number; x: number; width: number } | null>(null);
  useEffect(() => {
    const resize = () => setViewport(window.innerWidth);
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, []);
  const { min, max, initial, clamp } = panelBounds(viewport, overlay);
  const width = clamp(draft ?? (typeof saved === "number" && Number.isFinite(saved) ? saved : initial));
  const cancel = () => {
    drag.current = null;
    setDraft(null);
  };
  return (
    <aside className="panel" id="workspace-panel" style={{ width }}>
      <div
        className={draft === null ? "panel-resize" : "panel-resize dragging"}
        role="separator"
        aria-label="Resize side panel"
        aria-controls="workspace-panel"
        aria-orientation="vertical"
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={width}
        aria-valuetext={`${width} pixels`}
        tabIndex={0}
        title="Drag or use the left and right arrow keys to resize. Double-click to reset."
        onPointerDown={(e) => {
          if (e.button !== 0 || !e.isPrimary || drag.current) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = { id: e.pointerId, x: e.clientX, width };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (d?.id === e.pointerId) setDraft(clamp(d.width + d.x - e.clientX));
        }}
        onPointerUp={(e) => {
          const d = drag.current;
          if (d?.id !== e.pointerId) return;
          const next = clamp(d.width + d.x - e.clientX);
          cancel();
          if (next !== d.width) onSave(next);
        }}
        onLostPointerCapture={cancel}
        onPointerCancel={cancel}
        onDoubleClick={() => onSave(undefined)}
        onKeyDown={(e) => {
          if (e.key === "Escape") cancel();
          else if (e.key === "ArrowLeft") onSave(clamp(width + 16));
          else if (e.key === "ArrowRight") onSave(clamp(width - 16));
          else if (e.key === "Home") onSave(min);
          else if (e.key === "End") onSave(max);
          else if (e.key === "Enter") onSave(undefined);
          else return;
          e.preventDefault();
        }}
      />
      {children}
    </aside>
  );
}

function Main({ app, onLocked }: { app: AppState; onLocked: () => void }) {
  const [workspaces, setWorkspaces] = useState<WorkspaceSummary[]>([]);
  const { ui, saveUi, loaded } = useUiPrefs(app.user!.id);
  const fonts = useFonts(ui.fonts);
  const chatDisplay = ui.chat_display === "detailed" ? "detailed" : "compact";
  const chief = app.user?.role === "admin" && ui.kurucho === true;
  const wsId = chief ? null : ui.workspace ?? null;
  const [talk, setTalk] = useState(false);
  const [drafts] = useState(() => new ChatDrafts(app.instance, app.user!.id));
  const [wsSettings, setWsSettings] = useState<{
    id: string; rename?: boolean; tab: WsTab;
  } | null>(null);
  const setWsId = useCallback(
    (workspace: string | null) => {
      setWsSettings(null);
      saveUi((prev) => ({ ...prev, workspace, kurucho: false }));
    },
    [],
  );
  const panel = ui.panel ?? true;
  const setPanel = (panel: boolean) => saveUi((prev) => ({ ...prev, panel }));
  const savedTab = ui.tab ?? "checklist";
  const setTab = (tab: PanelTab) => saveUi((prev) => ({ ...prev, tab }));
  // A tab saved by an older version may no longer exist.
  const tab = PANEL_TABS.includes(savedTab) ? savedTab : "checklist";
  // Narrow screens: the sidebar and the side panel open as overlays on demand.
  const narrow = useNarrow();
  const [nav, setNav] = useState(false);
  const [panelOverlay, setPanelOverlay] = useState(false);
  const panelOpen = narrow ? panelOverlay : panel;
  const widthKey = narrow ? "overlay_width" : "panel_width";
  const panelProps = {
    overlay: narrow,
    saved: ui[widthKey],
    onSave: (width?: number) => saveUi((prev) => ({ ...prev, [widthKey]: width })),
  };
  const showInternal = ui.internal ?? true;
  const setShowInternal = (internal: boolean) =>
    saveUi((prev) => ({ ...prev, internal }));
  const [editor, setEditor] = useState<WorkspaceSummary | "new" | null>(null);
  const [expanded, expand] = useState(false);
  const [screen, setScreen] = useState<ScreenTarget | null>(null);
  const [creating, setCreating] = useState(false);
  // The large file window; `initial` when opened from an attachment card.
  const [explorer, setExplorer] = useState<
    false | { initial?: { path: string; dir: boolean } }
  >(false);
  useEffect(() => {
    const h = (e: Event) => setExplorer({ initial: (e as CustomEvent).detail });
    window.addEventListener("kk-open-file", h);
    return () => window.removeEventListener("kk-open-file", h);
  }, []);
  const [settings, setSettings] = useState(false);
  const [settingsAt, setSettingsAt] = useState<
    { tab?: string; ws?: string; speech?: boolean } | undefined
  >(undefined);
  useEffect(() => {
    if (location.hash === "#software-update") {
      history.replaceState(null, "", location.pathname + location.search);
      if (app.user?.role === "admin") {
        setSettingsAt({ tab: "updates" });
        setSettings(true);
      }
    }
    // Other parts of the UI can open Settings on a tab (e.g. Export).
    const h = (e: Event) => {
      setSettingsAt((e as CustomEvent).detail);
      setSettings(true);
    };
    window.addEventListener("kk-open-settings", h);
    return () => window.removeEventListener("kk-open-settings", h);
  }, []);
  // The sidebar's per-workspace menu, and the settings it opens.
  const [wsMenu, setWsMenu] = useState<{ at: MenuAt; id: string } | null>(null);
  const openWorkspaceSettings = (id: string, page: WsTab | "rename" = "agent") => {
    setNav(false);
    setPanelOverlay(false);
    setSettings(false);
    setSettingsAt(undefined);
    setWsId(id);
    setWsSettings({ id, rename: page === "rename", tab: page === "rename" ? "agent" : page });
  };
  useEffect(() => {
    if (settings) setWsSettings(null);
    if (settings || screen?.workspace !== wsId) setScreen(null);
  }, [settings, screen, wsId]);

  // Ignore an older list response after a newer load or a read acknowledgement.
  const listVersion = useRef(0);
  const loadWs = useCallback(async () => {
    const version = ++listVersion.current;
    try {
      const r = await api.get<{ workspaces: WorkspaceSummary[] }>("/workspaces");
      if (version === listVersion.current) setWorkspaces(r.workspaces);
    } catch (e) {
      // Another tab can log out during a refresh. The API already requested sign-in.
      if (!(e instanceof ApiError && e.status === 401)) throw e;
    }
  }, []);
  const onReplyRead = useCallback((id: string, seq: number) => {
    setWorkspaces((items) => items.map((w) =>
      w.id === id && w.unread_reply === seq ? { ...w, unread_reply: null } : w
    ));
    void loadWs().catch(() => {}); // Also pick up a newer reply from a concurrent run.
  }, [loadWs]);
  useEffect(() => {
    loadWs();
  }, [loadWs]);
  const {
    health,
    connected,
    vmChecked: vmLive,
  } = useGlobalLive(onLocked, loadWs);
  const vmChecked = vmLive === undefined ? app.vm_checked : vmLive;
  const me = app.user ?? null;
  const isAdmin = me?.role === "admin";
  const notices = useNotifications(isAdmin);
  const [showChiefAlerts, setShowChiefAlerts] = useState(false);
  const [noticeId, setNoticeId] = useState<string | null>(null);
  const noticeFor = isAdmin && workspaces.find(w => w.id === noticeId);
  const noticeButton = (w: WorkspaceSummary) => {
    const count = notices.badge.workspaces?.[w.id];
    if (count == null || (!count && !w.standing)) return null;
    return <NotificationButton name={w.name} count={count} attention={notices.badge.attention?.includes(w.id)}
      open={() => setNoticeId(w.id)} />;
  };
  const updater = useSoftwareUpdate(app, connected);
  const updateReady = isAdmin && updater.status?.phase === "ready";
  const openChief = useCallback((voice: boolean) => {
    setWsSettings(null);
    setNav(false);
    setPanelOverlay(false);
    setSettings(false);
    setSettingsAt(undefined);
    setTalk(voice);
    saveUi((prev) => ({ ...prev, kurucho: true }));
  }, []);
  useEffect(() => {
    if (!chief || settings) setTalk(false);
  }, [chief, settings]);
  useReplyNotifications(me?.id ?? "", ui.reply_notifications === true, ui.reply_options, id => {
    if (!id) {
      if (isAdmin) openChief(false);
      return;
    }
    setNav(false);
    setPanelOverlay(false);
    setSettings(false);
    setSettingsAt(undefined);
    setWsId(id);
  });
  const feed = useMonitoring(isAdmin);
  const agents = workspaces.filter((w) => w.standing);
  const ordinary = useMemo(
    () => workspaces.filter((w) => !w.standing),
    [workspaces],
  );
  const openAgent = (w: WorkspaceSummary) => {
    setWsId(w.id);
    setSettings(false);
    setSettingsAt(undefined);
    setPanelOverlay(false);
    setNav(false);
    if (w.standing?.plan.duty === "monitoring") {
      if (narrow) setPanelOverlay(true);
      else setPanel(true);
    }
  };
  useEffect(() => {
    if (!expanded) return;
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") expand(false);
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [expanded]);
  // Admins see everyone's workspaces, grouped by owner (their own first).
  const groups = useMemo(() => {
    const mine = ordinary.filter((w) => w.owner === me?.id);
    const others = new Map<string, WorkspaceSummary[]>();
    for (const w of ordinary) {
      if (w.owner === me?.id) continue;
      // An owner this KodoKuru doesn't know counts as "no owner".
      const k = w.owner_name ? w.owner : "";
      others.set(k, [...(others.get(k) ?? []), w]);
    }
    if (!others.size)
      return [{ key: "mine", label: "Workspaces", items: ordinary }];
    const nameOf = (k: string) =>
      ordinary.find((w) => w.owner === k)?.owner_name ?? "";
    return [
      ...(mine.length
        ? [{ key: "mine", label: "Your workspaces", items: mine }]
        : []),
      ...[...others.entries()]
        .sort(([a], [b]) =>
          a === "" ? 1 : b === "" ? -1 : nameOf(a).localeCompare(nameOf(b)),
        )
        .map(([k, items]) => ({
          key: "u:" + k,
          label: k ? `${nameOf(k)}'s workspaces` : "No owner (admins only)",
          items,
        })),
    ];
  }, [ordinary, me?.id]);
  // The admin's own group stays first; other users' groups can move.
  const mineGroup = groups.find((g) => !g.key.startsWith("u:"));
  const orderedGroups = useMemo(
    () =>
      applyOrder(
        groups.filter((g) => g.key.startsWith("u:")),
        (g) => g.key,
        ui.group_order,
      ),
    [groups, ui.group_order],
  );
  const groupDrag = useReorder(
    orderedGroups,
    (g) => g.key,
    (keys) => saveUi({ ...ui, group_order: keys }),
  );
  const showUnread = (w: WorkspaceSummary) => !!w.unread_reply && ui.reply_options?.workspace_unread !== false;
  const groupEl = (
    g: WsGroupT,
    handle?: React.HTMLAttributes<HTMLButtonElement>,
  ) => (
    <WsGroup
      key={g.key}
      group={g}
      many={groups.length > 1}
      hidden={groups.length > 1 && !!ui.hidden?.includes(g.key)}
      dragging={!!handle && groupDrag.dragging === g.key}
      handle={handle}
      order={ui.ws_order?.[g.key]}
      onToggle={() =>
        saveUi({
          ...ui,
          hidden: ui.hidden?.includes(g.key)
            ? ui.hidden.filter((k) => k !== g.key)
            : [...(ui.hidden ?? []), g.key],
        })
      }
      onReorder={(ids) =>
        saveUi({ ...ui, ws_order: { ...ui.ws_order, [g.key]: ids } })
      }
      renderItem={(w, handle) => (
        <div
          key={w.id}
          className={`ws-row ${wsMenu?.id === w.id ? "menu-open" : ""}`}
          onContextMenu={(e) => {
            e.preventDefault();
            setWsMenu({ at: menuAt(e), id: w.id });
          }}
        >
          <button
            className="drag-handle"
            title="Drag to move (or use the arrow keys)"
            aria-label={`Move ${w.name}`}
            {...handle}
          >
            <Grip />
          </button>
          <button
            className={`ws-item ${w.id === wsId ? "on" : ""} ${showUnread(w) ? "unread" : ""}`}
            onClick={() => (setWsId(w.id), setSettings(false), setSettingsAt(undefined))}
          >
            <span className={`status-dot ${dotClass(st(w))}`} />
            <span className="ws-text">
              <span className="ws-name-line">
                <span className="ws-name">{w.name}</span>
                {showUnread(w) && <span className="ws-unread">Unread</span>}
              </span>
              {st(w).state !== "idle" && (
                <span
                  className={`ws-status ${st(w).state}`}
                  title={st(w).detail}
                >
                  {statusText(st(w))}
                </span>
              )}
            </span>
          </button>
          {noticeButton(w)}
          <WorkspaceReads workspace={w} open={() => openWorkspaceSettings(w.id, "refs")} />
          <button
            className="icon-btn small ws-more"
            title="Workspace menu"
            aria-label={`Menu for ${w.name}`}
            onClick={(e) => {
              e.stopPropagation();
              setWsMenu({ at: menuAt(e), id: w.id });
            }}
          >
            <Dots />
          </button>
        </div>
      )}
    />
  );
  useEffect(() => {
    if (
      loaded && !chief &&
      workspaces.length &&
      (!wsId || !workspaces.some((w) => w.id === wsId))
    )
      setWsId(workspaces[0].id);
  }, [loaded, workspaces, wsId, setWsId, chief]);

  const deleteWorkspace = async (id: string) => {
    const w = workspaces.find((x) => x.id === id);
    if (!w) return;
    const readers = w.read_by?.map((r) => `"${r.name}"`).join(", ");
    const ok = await confirmDialog({
      title: `Delete "${w.name}"?`,
      message: (
        <>
          <p>
            KodoKuru deletes this workspace for good: its conversation, files,
            attachments, checkpoints and VMs, with their disks. You cannot undo
            this.
          </p>
          {readers && (
            <p>
              {readers} read{w.read_by!.length === 1 ? "s" : ""} this workspace.
              They stop reading it.
            </p>
          )}
        </>
      ),
      ok: "Delete for good",
      danger: true,
      confirmText: w.name,
    });
    if (!ok) return;
    try {
      await api.del(
        `/workspaces/${id}?${new URLSearchParams({ confirm: w.name })}`,
      );
      drafts.delete(id);
      if (wsId === id) setWsId(null);
      await loadWs();
    } catch (e: any) {
      await noticeDialog("The workspace was not deleted", e.message);
    }
  };

  const { detail, events, history: chatHistory, streams, envLogs, phases, refresh, error: workspaceError } =
    useWorkspace(wsId);
  const current = detail?.agents.find((a) => a.agent.kind === "main");
  const summary = workspaces.find((w) => w.id === detail?.manifest.id);
  const monitor =
    isAdmin && summary?.standing?.plan.duty === "monitoring" ? summary : null;
  const monitorPanel = (wide: boolean) =>
    monitor && (
      <AgentPanel
        key={monitor.id}
        item={monitor}
        feed={feed}
        edit={() => {
          setPanelOverlay(false);
          expand(false);
          setEditor(monitor);
        }}
        wide={wide}
        expand={() => {
          expand(!wide);
          if (wide) setPanelOverlay(false);
        }}
        afterRun={() => {
          expand(false);
          setPanelOverlay(false);
        }}
      />
    );
  const refTabs = useMemo(
    () =>
      (summary?.references ?? [])
        .filter((r) => r.available)
        .map((r) => ({ name: r.name, title: r.title ?? r.name })),
    [summary],
  );
  const fileVersion = useMemo(
    () => events.filter((e) => e.type === "tool_result").length,
    [events],
  );
  const skillVersion = useMemo(
    () =>
      events.filter(
        (e) => e.type === "skill_loaded" || e.type === "skill_saved",
      ).length,
    [events],
  );
  const ledgerVersion = useMemo(
    () => events.filter((e) => e.type === "ledger_entry").length,
    [events],
  );
  useEffect(() => {
    // Statuses change with run states and approvals in any workspace.
    let t: number | undefined;
    const off = live.subscribe((m) => {
      if (
        m.live === "resync" || m.live === "connected" ||
        (m.live === "reply" && m.workspace_id) ||
        (m.live === "event" &&
          ["run_state", "approval_requested", "approval_resolved", "rewind"].includes(m.event?.type))
      ) {
        window.clearTimeout(t);
        t = window.setTimeout(loadWs, 300);
      }
    });
    return () => (off(), window.clearTimeout(t));
  }, [loadWs]);
  useEffect(() => {
    // And a slow poll as a fallback.
    const sync = () => { void loadWs().catch(() => {}); };
    const t = window.setInterval(sync, 15000);
    window.addEventListener("focus", sync);
    return () => {
      window.clearInterval(t);
      window.removeEventListener("focus", sync);
    };
  }, [loadWs]);

  const logout = async () => {
    await api.post("/logout");
    drafts.clear();
    location.reload();
  };
  // Agents can't think without their chat engine; other kinds show in the footer chips.
  const offline = health.filter(
    (h) => h.status === "offline" && h.kind === "chat",
  );
  const editing = wsSettings && ordinary.find(w => w.id === wsSettings.id);
  const hasPanel = panelOpen && (chief || !!detail) && !settings && !editing;
  const chatVisible = !settings && !editing && !noticeFor && !creating && !editor && !explorer &&
    !expanded && !screen && !(narrow && (nav || panelOpen));
  const visibleId = chatVisible && chatHistory.ready && detail?.manifest.id === wsId ? wsId : null;
  useReadCompletions(visibleId, visibleId ? notices.badge.completed?.[visibleId] : undefined, notices.refresh);

  return (
    <div
      data-update-ready={updateReady || undefined}
      className={`app ${hasPanel ? "with-panel" : ""} ${nav ? "nav-open" : ""}`}
    >
      <span className="update-announcement" role="status">
        {updateReady && "Update ready. Open Settings to review and restart."}
      </span>
      {narrow && (nav || hasPanel) && (
        <div
          className="overlay-backdrop"
          onClick={() => (setNav(false), setPanelOverlay(false))}
        />
      )}
      <aside
        className="sidebar"
        onClick={(e) =>
          // A choice closes the narrow sidebar; menus, hide/show and drag
          // handles do not.
          (e.target as HTMLElement).closest(
            "button:not(.ws-more):not(.group-toggle):not(.drag-handle):not(.inline-help):not(.notice-button)",
          ) && setNav(false)
        }
      >
        <div className="brand">
          <Logo /> <span>KodoKuru</span>
          <HostLabel />
        </div>
        {isAdmin && (
          <KuruChoLink
            active={chief && !settings}
            open={openChief}
            badge={notices.badge}
            showUnread={ui.reply_options?.kurucho_unread !== false}
            openAlerts={() => {
              openChief(false);
              setShowChiefAlerts(true);
            }}
          />
        )}
        <div className="side-scroll">
          <SidebarSection
            item="workspace"
            empty={!mineGroup?.items.length}
            onAdd={() => setCreating(true)}
          >
            {mineGroup && groupEl(mineGroup)}
            {orderedGroups.length > 0 && (
              <>
                <hr className="side-rule" />
                <label className="users-check">
                  <input
                    type="checkbox"
                    checked={!ui.users_hidden}
                    onChange={(e) =>
                      saveUi({ ...ui, users_hidden: !e.target.checked })
                    }
                  />
                  Show users' workspaces
                  {ui.users_hidden && (
                    <span className="group-count">
                      {orderedGroups.reduce((n, g) => n + g.items.length, 0)}
                    </span>
                  )}
                </label>
                {!ui.users_hidden && (
                  <div ref={groupDrag.container} className="user-groups">
                    {groupDrag.sorted.map((g) =>
                      groupEl(g, groupDrag.handle(g.key)),
                    )}
                  </div>
                )}
              </>
            )}
          </SidebarSection>
          {isAdmin && (
            <SidebarSection
              item="agent"
              empty={!agents.length}
              onAdd={() => {
                setNav(false);
                setEditor("new");
              }}
            >
              <AgentList
                items={agents}
                feed={feed}
                active={wsId}
                choose={openAgent}
                noticeButton={noticeButton}
                edit={(w) => {
                  setNav(false);
                  setEditor(w);
                }}
              />
            </SidebarSection>
          )}
        </div>
        <div className="side-foot">
          <EngineUsage admin={isAdmin} workspace={wsId} health={health} />
          {vmChecked !== true && isAdmin && (
            <button className="vm-hint" onClick={() => { setSettingsAt({ tab: "about" }); setSettings(true); }}>
              {vmChecked === false
                ? "The VM check on this machine failed"
                : "VMs not checked on this machine"}{" "}
              · Settings → About
            </button>
          )}
          <div className="foot-actions">
            <button
              className="icon-btn app-settings"
              title={updateReady ? "Settings · Update ready" : "Settings"}
              aria-label={updateReady ? "Settings · Update ready" : "Settings"}
              onClick={() => {
                setSettingsAt(updateReady ? { tab: "updates" } : undefined);
                setSettings(true);
              }}
            >
              <Gear />
            </button>
            <span
              className="me small"
              title={me ? `Logged in as ${me.name} (${me.role})` : ""}
            >
              {me?.name}
              {isAdmin && <span className="pill">admin</span>}
            </span>
            <button
              className="link small"
              title="Log out of this browser. The agents continue their work."
              onClick={logout}
            >
              Log out
            </button>
            {!connected && <span className="muted small">reconnecting…</span>}
          </div>
        </div>
      </aside>

      {noticeFor && (
        <WorkspaceNotifications
          key={noticeFor.id}
          workspace={noticeFor}
          close={() => setNoticeId(null)}
          refresh={notices.refresh}
          visit={() => {
            setNoticeId(null);
            openAgent(noticeFor);
          }}
        />
      )}
      {wsMenu && (
        <ContextMenu
          at={wsMenu.at}
          onClose={() => setWsMenu(null)}
          items={[
            {
              label: "Workspace settings",
              icon: <Gear />,
              onClick: () => openWorkspaceSettings(wsMenu.id),
            },
            ...(isAdmin ? [{
              label: "Notifications",
              icon: <Bell />,
              onClick: () => setNoticeId(wsMenu.id),
            }] : []),
            {
              label: "Export Markdown",
              icon: <Download />,
              onClick: () => openWorkspaceSettings(wsMenu.id, "markdown"),
            },
            {
              label: "Rename workspace",
              icon: <Pencil />,
              onClick: () => openWorkspaceSettings(wsMenu.id, "rename"),
            },
            {
              label: "Delete workspace…",
              icon: <Trash />,
              danger: true,
              onClick: () => deleteWorkspace(wsMenu.id),
            },
          ]}
        />
      )}
      {editing && wsSettings && (
        <main className="main">
          <WorkspaceSettingsPage
            key={editing.id}
            wsId={editing.id}
            name={editing.name}
            rename={wsSettings.rename}
            tab={wsSettings.tab}
            setTab={(tab) => setWsSettings({ ...wsSettings, tab })}
            openNav={() => setNav(true)}
            isAdmin={isAdmin}
            workspaces={ordinary}
            onChanged={() => {
              loadWs();
              refresh();
            }}
            onClose={() => setWsSettings(null)}
          />
        </main>
      )}
      {chief && !settings ? (
        <KuruCho
          refreshNotices={notices.refresh}
          completedThrough={chatVisible ? notices.badge.completed?.[""] : undefined}
          showAlerts={showChiefAlerts}
          onAlertsHandled={() => setShowChiefAlerts(false)}
          voice={talk}
          onVoiceHandled={() => setTalk(false)}
          draft={drafts.get()}
          visit={(id) => {
            const target = workspaces.find(w => w.id === id);
            if (target) openAgent(target);
          }}
          openNav={() => setNav(true)}
          settings={(speech) => {
            setPanelOverlay(false);
            setSettingsAt({ tab: "kurucho", speech });
            setSettings(true);
          }}
          narrow={narrow}
          panelOpen={panelOpen}
          setPanelOpen={narrow ? setPanelOverlay : setPanel}
          panel={(body) => <ResizablePanel key={widthKey} {...panelProps}>{body}</ResizablePanel>}
        />
      ) : (
      <main className="main" style={editing ? { display: "none" } : undefined}>
        {settings ? (
          <Settings
            notifications={{
              enabled: ui.reply_notifications === true,
              change: reply_notifications => saveUi(prev => ({ ...prev, reply_notifications })),
              options: ui.reply_options,
              setOption: (key, on) => saveUi(prev => ({
                ...prev, reply_options: { ...prev.reply_options, [key]: on },
              })),
              alerts: notices.controls,
            }}
            appearance={{
              fonts,
              onFonts: fonts => saveUi(prev => ({ ...prev, fonts })),
              chatDisplay,
              onChatDisplay: chat_display => saveUi(prev => ({ ...prev, chat_display })),
            }}
            key={JSON.stringify(settingsAt ?? {})}
            app={app}
            health={health}
            updater={updater}
            openNav={() => setNav(true)}
            initial={settingsAt}
            onClose={() => (setSettings(false), setSettingsAt(undefined))}
          />
        ) : !detail ? (
          <div className="empty-main">
            <button
              className="icon-btn menu-btn corner"
              title="Workspaces"
              onClick={() => setNav(true)}
            >
              <Menu />
            </button>
            <Logo size={48} />
            <h2>
              {wsId && workspaceError ? "Couldn’t open this workspace." :
                workspaces.length ? "Loading…" : "Create your first workspace"}
            </h2>
            {wsId && workspaceError && (
              <button className="btn" onClick={refresh}>Try again</button>
            )}
            {!workspaces.length && (
              <button className="btn primary" onClick={() => setCreating(true)}>
                New workspace
              </button>
            )}
          </div>
        ) : (
          <>
            <header className="topbar">
              <div className="topbar-title">
                <button
                  className="icon-btn menu-btn"
                  title="Workspaces"
                  onClick={() => setNav(true)}
                >
                  <Menu />
                </button>
                <div className="workspace-heading">
                  <b title={detail.manifest.name}>{detail.manifest.name}</b>
                  <HostLabel />
                </div>
                {detail.manifest.owner && detail.manifest.owner !== me?.id && (
                  <span
                    className="pill owner-pill"
                    title="You are an admin, and this is the workspace of a different user."
                  >
                    {workspaces.find((w) => w.id === detail.manifest.id)
                      ?.owner_name ?? "no owner"}
                    's
                  </span>
                )}
                <span className="muted"> · {current?.agent.name}</span>
                {summary?.references?.some((r) => r.available) && (
                  <button
                    className="pill ref-pill"
                    title={`This workspace reads: ${summary.references
                      .filter((r) => r.available)
                      .map((r) => r.title + (r.role ? ` (${r.role})` : ""))
                      .join(
                        ", ",
                      )}. Its agent sees their conversation and files, read-only.`}
                    onClick={() => openWorkspaceSettings(detail.manifest.id, "refs")}
                  >
                    Reads{" "}
                    {summary.references
                      .filter((r) => r.available)
                      .map((r) => r.title)
                      .join(", ")}
                  </button>
                )}
                {!!summary?.read_by?.length && (
                  <button
                    className="pill ref-pill"
                    title={`Read by: ${summary.read_by.map((r) => r.name).join(", ")}. They can see this workspace's conversation and files, and their agents can ask questions here. Vault secrets are never visible to agents.`}
                    onClick={() => openWorkspaceSettings(detail.manifest.id, "refs")}
                  >
                    Read by {summary.read_by.map((r) => r.name).join(", ")}
                  </button>
                )}
              </div>
              <div className="topbar-right">
                {current && (
                  <span className={`state-text ${current.run_state.state}`}>
                    {stateLabel(current.run_state)}
                  </span>
                )}
                <label
                  className="toggle small"
                  title="Show the messages of KodoKuru, the completion checks and the details of helper tasks"
                >
                  <input
                    type="checkbox"
                    checked={showInternal}
                    onChange={(e) => setShowInternal(e.target.checked)}
                  />{" "}
                  details
                </label>
                <button
                  className={`icon-btn ${panelOpen ? "on" : ""}`}
                  title="Side panel"
                  onClick={() =>
                    narrow ? setPanelOverlay(!panelOverlay) : setPanel(!panel)
                  }
                >
                  <Panel />
                </button>
              </div>
            </header>
            {offline.length > 0 && (
              <div className="banner warn">
                Engine{offline.length > 1 ? "s" : ""} offline:{" "}
                {offline.map((o) => o.id).join(", ")}. Agents wait and retry
                automatically.
              </div>
            )}
            {summary?.standing && (
              <AgentBar
                key={"bar-" + summary.id}
                item={summary}
                feed={feed}
                edit={() => setEditor(summary)}
              />
            )}
            {screen?.workspace === detail.manifest.id && (
              <WorkspaceScreen target={screen} close={() => setScreen(null)} />
            )}
            <Chat
              key={"chat-" + detail.manifest.id}
              ws={detail}
              draft={drafts.get(detail.manifest.id)}
              suspended={
                !!summary?.standing && !feed.data?.ready.includes(summary.id)
              }
              events={events}
              history={chatHistory}
              unreadReply={visibleId ? summary?.unread_reply : null}
              onReplyRead={onReplyRead}
              streams={streams}
              showInternal={showInternal}
              compact={chatDisplay === "compact"}
              phases={phases}
            />
          </>
        )}
      </main>
      )}

      {hasPanel && !chief && detail && monitor && (
        <ResizablePanel key={widthKey} {...panelProps}>{monitorPanel(false)}</ResizablePanel>
      )}
      {expanded && monitor && (
        <div className="modal-bg agent-modal">
          <div
            role="dialog"
            aria-label="Monitoring"
            aria-modal="true"
            className="ag-expanded"
          >
            {monitorPanel(true)}
          </div>
        </div>
      )}
      {hasPanel && !chief && detail && !monitor && (
        <ResizablePanel key={widthKey} {...panelProps}>
          <div className="tabs">
            {PANEL_TABS.map((t) => (
              <button
                key={t}
                className={tab === t ? "on" : ""}
                onClick={() => setTab(t)}
              >
                {t === "envs" ? "VMs" : t[0].toUpperCase() + t.slice(1)}
              </button>
            ))}
          </div>
          <div className="panel-body">
            {tab === "checklist" && (
              <ChecklistView items={current?.checklist ?? []} />
            )}
            {tab === "tasks" && <Board tasks={detail.tasks} />}
            {tab === "skills" && (
              <SkillsPanel
                wsId={detail.manifest.id}
                version={skillVersion}
                canPromote={isAdmin}
              />
            )}
            {tab === "envs" && (
              <Envs key={detail.manifest.id} ws={detail} logs={envLogs} events={events}
                openScreen={screen ? undefined : target => {
                  setPanelOverlay(false);
                  setScreen(target);
                }}
                terminal={!isAdmin ? undefined : !app.terminal ? "unavailable"
                  : detail.manifest.standing?.plan.paused ? "paused" : "ready"}
                refresh={refresh} />
            )}
            {tab === "files" && (
              <Explorer
                wsId={detail.manifest.id}
                version={fileVersion}
                mode="panel"
                onExpand={() => setExplorer({})}
                refs={refTabs}
              />
            )}
            {tab === "ledger" && (
              <Ledger wsId={detail.manifest.id} version={ledgerVersion} />
            )}
            {tab === "inference" && (
              <Inspector wsId={detail.manifest.id} events={events} />
            )}
          </div>
        </ResizablePanel>
      )}

      {explorer && detail && (
        <ExplorerWindow
          wsId={detail.manifest.id}
          version={fileVersion}
          onClose={() => setExplorer(false)}
          initial={explorer.initial}
          refs={refTabs}
        />
      )}
      {isAdmin && editor && (
        <AgentEditor
          item={editor === "new" ? undefined : editor}
          feed={feed}
          close={() => setEditor(null)}
          saved={async (id) => {
            setEditor(null);
            await loadWs();
            await feed.reload();
            setSettings(false);
            setWsId(id);
            if (id === wsId) refresh();
            if (!narrow) setPanel(true);
          }}
          remove={() => {
            if (editor !== "new") {
              setEditor(null);
              deleteWorkspace(editor.id);
            }
          }}
        />
      )}
      {creating && (
        <NewWorkspace
          home={app.home_label ?? app.home}
          workspaces={ordinary}
          me={me}
          onClose={() => setCreating(false)}
          onCreated={(id) => {
            setCreating(false);
            setSettings(false);
            setSettingsAt(undefined);
            loadWs().then(() => setWsId(id));
          }}
        />
      )}
    </div>
  );
}

export function App() {
  const [restarting, setRestarting] = useState<"wait" | "timeout" | null>(null);
  useEffect(() => {
    const restart = () => { live.stop(); setRestarting("wait"); };
    const timeout = () => setRestarting("timeout");
    window.addEventListener("kk-restarting", restart);
    window.addEventListener("kk-restart-timeout", timeout);
    return () => {
      window.removeEventListener("kk-restarting", restart);
      window.removeEventListener("kk-restart-timeout", timeout);
    };
  }, []);
  const [state, setState] = useState<AppState | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = useCallback(() => {
    api
      .get<AppState>("/state")
      .then((s) => {
        setState(s);
        setErr(null);
        if (s.authenticated) live.start();
      })
      .catch((e) => setErr(e.message));
  }, []);
  useEffect(() => {
    load();
    const h = () => {
      live.stop();
      load();
    };
    window.addEventListener("kk-unauthorized", h);
    return () => window.removeEventListener("kk-unauthorized", h);
  }, [load]);
  const onLocked = useCallback(() => {
    live.stop();
    load();
  }, [load]);

  if (err && !restarting)
    return <div className="empty-main">Cannot reach KodoKuru: {err}</div>;
  if (!state) return null;
  return (
    <ServerIdentity machine={state.machine}>
      {restarting ? (
        <RestartScreen restarting={restarting} />
      ) : state.setup_required ? (
        <Setup onDone={load} />
      ) : !state.authenticated ? (
        <Login locked={state.locked} onDone={load} />
      ) : (
        <Main key={state.user?.id} app={state} onLocked={onLocked} />
      )}
    </ServerIdentity>
  );
}

function RestartScreen({ restarting }: { restarting: "wait" | "timeout" }) {
  return (
    <main className="update-restart" role="status">
      <div>
        <Logo size={34} />
        <h2>{restarting === "wait" ? "Restarting KodoKuru" : "Could not reconnect"}<HostLabel /></h2>
        <p>{restarting === "wait"
          ? "This page will reconnect when the server is ready. Sign in again to resume work."
          : "Check the server with ./kodokuru.sh in a separate terminal."}</p>
        {restarting === "timeout" && <button className="btn" onClick={() => location.reload()}>Try again</button>}
      </div>
    </main>
  );
}

/** True on screens too narrow for the three-column layout (matches the CSS breakpoint). */
function useNarrow() {
  const q = "(max-width: 860px)";
  const [n, setN] = useState(() => window.matchMedia(q).matches);
  useEffect(() => {
    const m = window.matchMedia(q);
    const f = () => setN(m.matches);
    m.addEventListener("change", f);
    return () => m.removeEventListener("change", f);
  }, []);
  return n;
}
