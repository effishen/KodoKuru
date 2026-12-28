// A setting with an explanation: an ⓘ next to its name.
import { useEffect, useId, useRef, useState } from "react";

export function Help({ label, children }: { label: string; children: React.ReactNode }) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const id = useId();
  useEffect(() => {
    if (!open) return;
    document.getElementById(id)?.scrollIntoView({ block: "nearest" });
    function outside(e: MouseEvent) {
      if (
        !button.current?.contains(e.target as Node) &&
        !document.getElementById(id)?.contains(e.target as Node)
      )
        setOpen(false);
    }
    function escape(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        button.current?.focus();
      }
    }
    document.addEventListener("click", outside);
    document.addEventListener("keydown", escape, true);
    return () => {
      document.removeEventListener("click", outside);
      document.removeEventListener("keydown", escape, true);
    };
  }, [open, id]);
  return (
    <>
      <button
        type="button"
        className="info-btn inline-help"
        ref={button}
        aria-label={"About " + label}
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen(!open)}
      >
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="9.5" />
          <path strokeLinecap="round" d="M12 11v5m0-9v.5" />
        </svg>
      </button>
      <span id={id} hidden={!open} className="small muted inline-help-text">
        {open && children}
      </span>
    </>
  );
}

/** An ⓘ next to a setting: hover or focus shows what the setting does at
 *  once; a click or a tap keeps the text open under the setting (phones
 *  have no hover). */
export function InfoTip({
  hint,
  open,
  onToggle,
}: {
  hint: React.ReactNode;
  open: boolean;
  onToggle: () => void;
}) {
  return (
    <span className="info-tip">
      <button
        type="button"
        className="info-btn"
        aria-label={open ? "Hide the explanation" : "What does this do?"}
        aria-expanded={open}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          onToggle();
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <circle
            cx="12"
            cy="12"
            r="9.5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
          />
          <circle cx="12" cy="7.6" r="1.3" fill="currentColor" />
          <path
            d="M12 11v6"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
          />
        </svg>
      </button>
      {!open && (
        <span className="info-bubble" role="tooltip">
          {hint}
        </span>
      )}
    </span>
  );
}

/** One setting: its name with an ⓘ, and the control. */
export function Field({
  label,
  hint,
  children,
}: {
  label: React.ReactNode;
  hint?: React.ReactNode;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <label>
      <span className="field-label">
        {label}
        {hint && (
          <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
        )}
      </span>
      {children}
      {open && <span className="muted small block">{hint}</span>}
    </label>
  );
}

/** A setting that is a group of controls (for example checkboxes). */
export function FieldGroup({
  label,
  hint,
  children,
}: {
  label: React.ReactNode;
  hint: React.ReactNode;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="field-group">
      <span className="field-label">
        {label}
        <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
      </span>
      {children}
      {open && <span className="muted small block">{hint}</span>}
    </div>
  );
}

export function Check({
  label,
  hint,
  checked,
  onChange,
}: {
  label: React.ReactNode;
  hint: React.ReactNode;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <label className="check top">
      <input
        type="checkbox"
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span>
        <span className="field-label">
          {label}
          <InfoTip hint={hint} open={open} onToggle={() => setOpen(!open)} />
        </span>
        {open && <span className="muted small block">{hint}</span>}
      </span>
    </label>
  );
}
