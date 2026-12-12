import { useEffect, useLayoutEffect, useRef, useState } from "react";

export type MenuItem = {
  label: string;
  icon?: React.ReactNode;
  danger?: boolean;
  /** The current choice (a check mark). */
  checked?: boolean;
  /** A second, muted line. */
  hint?: string;
  disabled?: boolean;
  onClick: () => void;
};

/** Where to open: `up` puts the menu above the point (for controls near the
 *  bottom of the window). */
export type MenuAt = { x: number; y: number; up?: boolean };

/** A small menu at a point (a right-click or a ⋯ button). Closes on a
 *  click elsewhere, Escape, scrolling or resizing; kept inside the window. */
export function ContextMenu({
  at,
  items,
  onClose,
}: {
  at: MenuAt;
  items: MenuItem[];
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState(at);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    const y = at.up ? at.y - r.height - 6 : at.y;
    setPos({
      x: Math.max(8, Math.min(at.x, window.innerWidth - r.width - 8)),
      y: Math.max(8, Math.min(y, window.innerHeight - r.height - 8)),
    });
    (
      el.querySelector<HTMLButtonElement>("button[aria-checked=true]") ??
      el.querySelector<HTMLButtonElement>("button:not(:disabled)")
    )?.focus();
  }, [at.x, at.y, at.up]);
  useEffect(() => {
    const down = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const b = [...(ref.current?.querySelectorAll("button") ?? [])];
        const i = b.indexOf(document.activeElement as HTMLButtonElement);
        const n = (i + (e.key === "ArrowDown" ? 1 : -1) + b.length) % b.length;
        b[n]?.focus();
      }
    };
    const away = () => onClose();
    window.addEventListener("pointerdown", down, true);
    window.addEventListener("keydown", key);
    window.addEventListener("resize", away);
    window.addEventListener("scroll", away, true);
    return () => {
      window.removeEventListener("pointerdown", down, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("resize", away);
      window.removeEventListener("scroll", away, true);
    };
  }, [onClose]);
  return (
    <div
      ref={ref}
      className="ctx-menu"
      role="menu"
      style={{ left: pos.x, top: pos.y }}
      onContextMenu={(e) => e.preventDefault()}
    >
      {items.map((it) => (
        <button
          key={it.label}
          role={it.checked === undefined ? "menuitem" : "menuitemradio"}
          aria-checked={it.checked}
          disabled={it.disabled}
          className={`${it.danger ? "danger" : ""} ${it.hint ? "two-line" : ""}`}
          onClick={() => {
            onClose();
            it.onClick();
          }}
        >
          {it.icon}
          <span className="ctx-text">
            <span>{it.label}</span>
            {it.hint && <span className="ctx-hint">{it.hint}</span>}
          </span>
          {it.checked && <span className="ctx-check">✓</span>}
        </button>
      ))}
    </div>
  );
}

/** Where to open a menu for a right-click or for the button that was
 *  clicked (under it, right-aligned). */
export function menuAt(e: React.MouseEvent, up = false): MenuAt {
  if (e.type === "contextmenu") return { x: e.clientX, y: e.clientY };
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
  return up
    ? { x: r.right - 160, y: r.top, up: true }
    : { x: r.right - 160, y: r.bottom + 4 };
}
