import { useState } from "react";
import { api } from "../api";
import { Logo } from "./Icons";
import { VmCheck } from "./VmCheck";

function Shell({
  title,
  subtitle,
  children,
}: {
  title: string;
  subtitle?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="auth">
      <div className="auth-card">
        <div className="auth-brand">
          <Logo size={34} />
          <span>KodoKuru</span>
        </div>
        <h1>{title}</h1>
        {subtitle && <p className="muted">{subtitle}</p>}
        {children}
      </div>
    </div>
  );
}

/** The recovery key in readable groups, with a copy button. */
function RecoveryKey({ value }: { value: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      /* clipboard unavailable (plain HTTP): the key can still be selected */
    }
  };
  return (
    <div className="recovery-key">
      <div className="recovery-groups">
        {value.split("-").map((g, i) => (
          <span key={i}>{g}</span>
        ))}
      </div>
      <button className="btn small ghost recovery-copy" onClick={copy}>
        {copied ? "Copied ✓" : "Copy"}
      </button>
    </div>
  );
}

export function Setup({ onDone }: { onDone: () => void }) {
  const [code, setCode] = useState("");
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [recovery, setRecovery] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [vmStep, setVmStep] = useState(false);

  if (vmStep) {
    return (
      <Shell
        title="Check that VMs work here"
        subtitle="Each workspace runs its commands inside its own VMs. Check now that this machine can run them, so a problem shows up before an agent needs one. It takes a few minutes the first time."
      >
        <VmCheck
          compact
          extra={
            <button className="btn ghost" onClick={onDone}>
              Continue to KodoKuru
            </button>
          }
        />
        <p className="muted small auth-foot">
          You can run the check again any time in Settings → About.
        </p>
      </Shell>
    );
  }

  if (recovery) {
    return (
      <Shell
        title="Save your recovery key"
        subtitle="This is the only way back in if you forget your password. It is shown once."
      >
        <RecoveryKey value={recovery} />
        <label className="check recovery-ack">
          <input
            type="checkbox"
            checked={saved}
            onChange={(e) => setSaved(e.target.checked)}
          />{" "}
          I have stored this key somewhere safe
        </label>
        <button
          className="btn primary wide"
          disabled={!saved}
          onClick={() => setVmStep(true)}
        >
          Continue
        </button>
      </Shell>
    );
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErr(null);
    if (pw !== pw2) return setErr("Passwords don't match.");
    setBusy(true);
    try {
      const r = await api.post<{ recovery_key: string }>("/setup", {
        code,
        password: pw,
      });
      setRecovery(r.recovery_key);
    } catch (e: any) {
      setErr(e.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Shell
      title="Set up KodoKuru"
      subtitle="Choose the password that logs you in and decrypts your secrets. Enter the setup code shown in the terminal where you started KodoKuru."
    >
      <form onSubmit={submit} className="form">
        <label>
          Setup code
          <input
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder="0000-0000"
            autoFocus
          />
        </label>
        <label>
          Password
          <input
            type="password"
            value={pw}
            onChange={(e) => setPw(e.target.value)}
            minLength={8}
          />
        </label>
        <label>
          Repeat password
          <input
            type="password"
            value={pw2}
            onChange={(e) => setPw2(e.target.value)}
            minLength={8}
          />
        </label>
        {err && <div className="error">{err}</div>}
        <button
          className="btn primary wide"
          disabled={busy || !code || pw.length < 8}
        >
          {busy ? "Creating vault…" : "Create"}
        </button>
      </form>
    </Shell>
  );
}

export function Login({
  onDone,
  locked,
}: {
  onDone: () => void;
  locked: boolean;
}) {
  const [pw, setPw] = useState("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [recover, setRecover] = useState(false);
  const [key, setKey] = useState("");
  const [npw, setNpw] = useState("");

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    try {
      if (recover)
        await api.post("/recover", { recovery_key: key, new_password: npw });
      else await api.post("/login", { password: pw });
      onDone();
    } catch (e: any) {
      setErr(e.message);
    } finally {
      setBusy(false);
    }
  };

  if (recover) {
    return (
      <Shell
        title="Recover access"
        subtitle="Enter your recovery key and choose a new password."
      >
        <form onSubmit={submit} className="form">
          <label>
            Recovery key
            <input
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder="XXXX-XXXX-…"
              autoFocus
            />
          </label>
          <label>
            New password
            <input
              type="password"
              value={npw}
              onChange={(e) => setNpw(e.target.value)}
              minLength={8}
            />
          </label>
          {err && <div className="error">{err}</div>}
          <button
            className="btn primary wide"
            disabled={busy || !key || npw.length < 8}
          >
            {busy ? "Unlocking…" : "Recover"}
          </button>
          <button
            type="button"
            className="link"
            onClick={() => setRecover(false)}
          >
            Back to login
          </button>
        </form>
      </Shell>
    );
  }

  return (
    <Shell
      title={locked ? "Unlock KodoKuru" : "Log in"}
      subtitle={
        locked
          ? "Your password decrypts the vault. Queued agent work resumes once unlocked."
          : undefined
      }
    >
      <form onSubmit={submit} className="form">
        <label>
          Password
          <input
            type="password"
            value={pw}
            onChange={(e) => setPw(e.target.value)}
            autoFocus
          />
        </label>
        {err && <div className="error">{err}</div>}
        <button className="btn primary wide" disabled={busy || !pw}>
          {busy ? "Unlocking…" : locked ? "Unlock" : "Log in"}
        </button>
        <button type="button" className="link" onClick={() => setRecover(true)}>
          Forgot password? Use your recovery key
        </button>
      </form>
    </Shell>
  );
}
