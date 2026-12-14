// Drag to reorder a list, with a handle. Pointer events, so it works with a
// mouse, a pen and a finger. The arrow keys on a handle move the item too.
import { useRef, useState } from "react";

export function useReorder<T>(
  items: T[],
  keyOf: (t: T) => string,
  onReorder: (keys: string[]) => void,
) {
  const [drag, setDrag] = useState<{ id: string; order: string[] } | null>(
    null,
  );
  const container = useRef<HTMLDivElement>(null);
  const mids = useRef<{ id: string; mid: number }[]>([]);
  const keys = items.map(keyOf);

  const start = (id: string) => (e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    const els = Array.from(
      container.current?.querySelectorAll<HTMLElement>(
        ":scope > [data-drag-id]",
      ) ?? [],
    );
    mids.current = els.map((el) => {
      const r = el.getBoundingClientRect();
      return { id: el.dataset.dragId!, mid: r.top + r.height / 2 };
    });
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    setDrag({ id, order: keys });
  };
  const move = (e: React.PointerEvent) => {
    if (!drag) return;
    const others = mids.current.filter((m) => m.id !== drag.id);
    const at = others.filter((m) => m.mid < e.clientY).length;
    const order = others.map((m) => m.id);
    order.splice(at, 0, drag.id);
    if (order.join() !== drag.order.join()) setDrag({ ...drag, order });
  };
  const end = () => {
    if (!drag) return;
    if (drag.order.join() !== keys.join()) onReorder(drag.order);
    setDrag(null);
  };
  const key = (id: string) => (e: React.KeyboardEvent) => {
    const i = keys.indexOf(id);
    const to = e.key === "ArrowUp" ? i - 1 : e.key === "ArrowDown" ? i + 1 : -1;
    if (to < 0 || to >= keys.length) return;
    e.preventDefault();
    const order = keys.filter((k) => k !== id);
    order.splice(to, 0, id);
    onReorder(order);
    // Keep the focus on the handle that moved.
    requestAnimationFrame(() =>
      container.current
        ?.querySelector<HTMLElement>(
          `[data-drag-id="${CSS.escape(id)}"] .drag-handle`,
        )
        ?.focus(),
    );
  };
  const sorted = drag
    ? (drag.order
        .map((id) => items.find((t) => keyOf(t) === id))
        .filter(Boolean) as T[])
    : items;
  return {
    container,
    sorted,
    dragging: drag?.id ?? null,
    handle: (id: string) => ({
      onPointerDown: start(id),
      onPointerMove: move,
      onPointerUp: end,
      onPointerCancel: end,
      onKeyDown: key(id),
    }),
  };
}

/** Apply a saved order: known keys in that order; new keys first, in their
 *  own order (so a new workspace shows at the top). */
export function applyOrder<T>(
  items: T[],
  keyOf: (t: T) => string,
  saved: string[] | undefined,
): T[] {
  if (!saved?.length) return items;
  const pos = new Map(saved.map((k, i) => [k, i]));
  const fresh = items.filter((t) => !pos.has(keyOf(t)));
  const known = items
    .filter((t) => pos.has(keyOf(t)))
    .sort((a, b) => pos.get(keyOf(a))! - pos.get(keyOf(b))!);
  return [...fresh, ...known];
}

export const Grip = ({ size = 14 }: { size?: number }) => (
  <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
    {[6, 12, 18].map((y) =>
      [9, 15].map((x) => (
        <circle key={`${x}-${y}`} cx={x} cy={y} r="1.6" fill="currentColor" />
      )),
    )}
  </svg>
);
