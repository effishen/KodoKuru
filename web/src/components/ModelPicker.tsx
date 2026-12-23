import { useEffect, useMemo, useState } from "react";
import { api } from "../api";
import { Field } from "./Field";
import type { EngineEntry } from "./Engines";

type Backend = "openai" | "claude_code" | "codex";
interface Model {
  id: string;
  context: number | null;
  is_default: boolean;
  efforts: string[] | null;
  default_effort: string | null;
}

interface Catalog {
  state: "idle" | "loading" | "ok" | "error";
  list: Model[];
  error?: string;
}

const manual = {
  claude_code: ["low", "medium", "high", "xhigh", "max"],
  codex: ["none", "minimal", "low", "medium", "high", "xhigh"],
  openai: ["none", "minimal", "low", "medium", "high", "xhigh"],
};

export function effortLevels(engine?: EngineEntry) {
  return engine?.supported_efforts ?? fallback(engine?.backend);
}

function fallback(backend?: string) {
  return backend === "claude_code" || backend === "codex"
    ? manual[backend]
    : manual.openai;
}

export function effortLabel(level: string) {
  return level === "xhigh"
    ? "Extra high"
    : level.charAt(0).toUpperCase() + level.slice(1);
}

/** Only query the active provider. Ignore a late response after a switch. */
export function useModelCatalog(
  backend: Backend,
  engine: string | undefined,
  url: string,
  key: string,
  ready: boolean,
  signedIn?: boolean,
) {
  // A refresh can keep showing the current choices. An account, provider
  // or credential change must hide them immediately, even before the effect runs.
  const source = useMemo(
    () => Symbol(),
    [backend, engine, url, key, ready, signedIn],
  );
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{
    source: symbol;
    attempt: number;
    catalog: Catalog;
  }>();
  useEffect(() => {
    if (!ready) return;
    let active = true;
    const finish = (catalog: Catalog) => {
      if (!active) return;
      setResult((previous) => ({
        source,
        attempt,
        catalog:
          catalog.state === "error" && previous?.source === source
            ? { ...catalog, list: previous.catalog.list }
            : catalog,
      }));
    };
    const timer = window.setTimeout(
      async () => {
        try {
          const result = await api.post<{ models: Model[] }>(
            "/engines/models",
            {
              backend,
              engine,
              base_url: url,
              key: key.trim() || null,
            },
          );
          finish({ state: "ok", list: result.models });
        } catch (error) {
          finish({ state: "error", list: [], error: (error as Error).message });
        }
      },
      key || backend === "openai" ? 550 : 100,
    );
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [backend, engine, url, key, ready, source, attempt]);
  const current = result?.source === source ? result : undefined;
  const catalog: Catalog =
    current?.attempt === attempt
      ? current.catalog
      : {
          state: ready ? "loading" : "idle",
          list: current?.catalog.list ?? [],
        };
  return { ...catalog, refresh: () => setAttempt((n) => n + 1) };
}

export function selectedModel(list: Model[], model: string) {
  return list.find((m) => (model ? m.id === model : m.is_default));
}

export function ModelPicker({
  catalog,
  backend,
  model,
  effort,
  onModel,
  onEffort,
  levels,
  waitForKey,
}: {
  catalog: ReturnType<typeof useModelCatalog>;
  backend: Backend;
  model: string;
  effort: string;
  onModel: (value: string) => void;
  onEffort: (value: string) => void;
  levels?: string[] | null;
  waitForKey: boolean;
}) {
  const [typing, setTyping] = useState(false);
  const { list, state, refresh } = catalog;
  const selected = selectedModel(list, model);
  const defaultModel = selectedModel(list, "");
  const source =
    backend === "codex"
      ? "Codex"
      : backend === "claude_code"
        ? "Claude"
        : "the server";
  const aliases =
    backend === "claude_code" &&
    !list.length &&
    !waitForKey &&
    state !== "loading";
  const options = aliases
    ? ["opus", "sonnet", "haiku"].map((id) => ({ id, context: null }))
    : list;
  const unlisted = model && !options.some((m) => m.id === model);
  const choices = levels ?? fallback(backend);
  const mismatch = effort && !choices.includes(effort);
  const unsupported = levels?.length === 0;
  return (
    <>
      <Field
        label="Model"
        hint="Select a model or enter its exact name. Default lets the engine choose."
      >
        {!typing && options.length ? (
          <select
            aria-label="Model"
            value={model}
            onChange={(e) => onModel(e.target.value)}
          >
            <option value="">
              Default
              {defaultModel && defaultModel.id !== "default"
                ? " · " + defaultModel.id
                : ""}
            </option>
            {unlisted && <option value={model}>{model} · unlisted</option>}
            {options.map((m) => (
              <option key={m.id} value={m.id}>
                {m.id}
                {m.context ? " · context " + m.context.toLocaleString() : ""}
              </option>
            ))}
          </select>
        ) : (
          <input
            aria-label="Model"
            value={model}
            placeholder="Default or exact model name"
            onChange={(e) => {
              setTyping(true);
              onModel(e.target.value);
            }}
          />
        )}
        <span className="models-hint small muted" aria-live="polite">
          <span>
            {state === "loading"
              ? "Getting models…"
              : state === "error"
                ? catalog.error
                : state === "idle"
                  ? waitForKey
                    ? "Enter the API key to get models."
                    : "Enter the server address to get models."
                  : list.length
                    ? `${list.length} model${list.length === 1 ? "" : "s"} from ${source}.`
                    : "No models listed. Enter a name or use Default."}
            {aliases && " Common Claude aliases are available."}
          </span>
          {(state === "ok" || state === "error") && (
            <button type="button" className="link small" onClick={refresh}>
              {state === "error" ? "Retry" : "Refresh"}
            </button>
          )}
          {options.length > 0 && (
            <button
              type="button"
              className="link small"
              onClick={() => setTyping(!typing)}
            >
              {typing ? "Choose from list" : "Type a name"}
            </button>
          )}
        </span>
      </Field>
      <Field
        label="Reasoning effort"
        hint="Default lets the engine choose. None requests no reasoning. You can change this choice for each workspace."
      >
        <select
          aria-label="Reasoning effort"
          value={effort}
          disabled={unsupported && !effort}
          onChange={(e) => onEffort(e.target.value)}
        >
          <option value="">
            Default
            {selected?.default_effort
              ? " · " + effortLabel(selected.default_effort)
              : ""}
          </option>
          {mismatch && (
            <option value={effort} disabled={levels != null}>
              {effortLabel(effort)} · saved
            </option>
          )}
          {choices.map((v) => (
            <option key={v} value={v}>
              {effortLabel(v)}
            </option>
          ))}
        </select>
        {mismatch && levels != null ? (
          <span className="error small">
            This model does not list the saved effort. Choose Default or a
            listed level.
          </span>
        ) : unsupported ? (
          <span className="muted small">
            This model has no reasoning effort control.
          </span>
        ) : levels == null && state !== "loading" && state !== "idle" ? (
          <span className="muted small">
            {!model && !selected && list.length
              ? "Select a model to check its levels."
              : "No levels reported. Use Default or choose a level manually."}
          </span>
        ) : null}
      </Field>
    </>
  );
}
