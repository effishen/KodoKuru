import { useEffect, useRef, useState } from "react";

/** A question for the user, answered in a proper modal (never the
 *  browser's confirm/alert/prompt). */
export type ConfirmOptions = {
  title: string;
  message?: React.ReactNode;
  /** The button that goes ahead (default "OK"). */
  ok?: string;
  cancel?: string;
  /** Destructive: red button, and Cancel has the focus. */
  danger?: boolean;
  /** Only an OK button (a notice, not a question). */
  notice?: boolean;
  /** The user must type this text before OK works (for deletes). */
  confirmText?: string;
};

type Pending = ConfirmOptions & { resolve: (ok: boolean) => void };

let show: ((p: Pending) => void) | null = null;

/** Ask, and resolve to true if the user went ahead. Needs <DialogHost />
 *  mounted once (App does this). */
export function confirmDialog(o: ConfirmOptions): Promise<boolean> {
  return new Promise((resolve) => {
    if (!show) return resolve(false);
    show({ ...o, resolve });
  });
}

/** Tell the user something, with a single OK button. */
export function noticeDialog(title: string, message?: React.ReactNode) {
  return confirmDialog({ title, message, notice: true }).then(() => {});
}

export function DialogHost() {
  const [queue, setQueue] = useState<Pending[]>([]);
  useEffect(() => {
    show = (p) => setQueue((q) => [...q, p]);
    return () => {
      show = null;
    };
  }, []);
  const cur = queue[0];
  const [typed, setTyped] = useState("");
  const okRef = useRef<HTMLButtonElement>(null);
  const typedRef = useRef<HTMLInputElement>(null);
  const blocked = !!cur?.confirmText && typed.trim() !== cur.confirmText;
  const cancelRef = useRef<HTMLButtonElement>(null);
  const answer = (ok: boolean) => {
    if (ok && blocked) return;
    cur?.resolve(ok);
    setTyped("");
    setQueue((q) => q.slice(1));
  };
  useEffect(() => {
    if (!cur) return;
    const prev = document.activeElement as HTMLElement | null;
    if (cur.confirmText) typedRef.current?.focus();
    else (cur.danger && !cur.notice ? cancelRef : okRef).current?.focus();
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        answer(!!cur.notice);
      }
    };
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("keydown", key, true);
      prev?.focus?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cur]);
  if (!cur) return null;
  return (
    <div className="modal-bg dialog-bg" onClick={() => answer(!!cur.notice)}>
      <div
        className="modal narrow dialog"
        role="alertdialog"
        aria-modal="true"
        aria-label={cur.title}
        onClick={(e) => e.stopPropagation()}
      >
        <h2>{cur.title}</h2>
        {cur.message && <div className="dialog-msg">{cur.message}</div>}
        {cur.confirmText && (
          <label className="form dialog-confirm">
            <span>
              Type <b>{cur.confirmText}</b> to confirm.
            </span>
            <input
              ref={typedRef}
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && answer(true)}
              autoComplete="off"
              spellCheck={false}
            />
          </label>
        )}
        <div className="row-btns">
          {!cur.notice && (
            <button
              ref={cancelRef}
              className="btn ghost"
              onClick={() => answer(false)}
            >
              {cur.cancel ?? "Cancel"}
            </button>
          )}
          <button
            ref={okRef}
            className={`btn ${cur.danger ? "danger" : "primary"}`}
            disabled={blocked}
            onClick={() => answer(true)}
          >
            {cur.ok ?? "OK"}
          </button>
        </div>
      </div>
    </div>
  );
}
