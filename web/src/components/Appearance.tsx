import { useLayoutEffect } from "react";
import { Help } from "./Field";
import "./Appearance.css";

export type Fonts = { ui: number; chat: number; terminal: number };
const defaults: Fonts = { ui: 14, chat: 16, terminal: 14 };
const controls = [
  ["ui", "Interface", 12, 19, "Scale the text in menus, labels and settings."],
  ["chat", "Chat", 12, 26, "Change the messages and input box in workspaces, agents and KuruCho."],
  ["terminal", "Terminal", 10, 24, "Use this size for terminal text when you open a session."],
] as const;

export function useFonts(saved?: Fonts): Fonts {
  const fonts = { ...defaults };
  for (const [key, , min, max] of controls) {
    const value = saved?.[key];
    if (typeof value === "number" && Number.isInteger(value) && value >= min && value <= max)
      fonts[key] = value;
  }
  const { ui, chat, terminal } = fonts;
  useLayoutEffect(() => {
    const root = document.documentElement.style;
    root.setProperty("--ui-unit", ui / defaults.ui + "px");
    root.setProperty("--chat-size", chat + "px");
    root.setProperty("--terminal-size", terminal + "px");
    return () => {
      for (const key of ["--ui-unit", "--chat-size", "--terminal-size"]) root.removeProperty(key);
    };
  }, [ui, chat, terminal]);
  return fonts;
}

export type AppearanceProps = { fonts: Fonts; onFonts: (value: Fonts) => void };

export function Appearance({ fonts, onFonts }: AppearanceProps) {
  return (
    <section className="appearance">
      <h2>Appearance</h2>
      <p className="muted">Changes apply immediately. KodoKuru saves them with your account.</p>
      <div className="type-controls">
        {controls.map(([key, name, min, max, help]) => (
          <div key={key}>
            <div className="type-name">
              <label htmlFor={"font-" + key}>{name}</label>
              <Help label={name + " font size"}>{help}</Help>
              <output htmlFor={"font-" + key}>{fonts[key]} px</output>
            </div>
            <input id={"font-" + key} type="range" min={min} max={max}
              value={fonts[key]} aria-valuetext={fonts[key] + " pixels"}
              onChange={e => onFonts({ ...fonts, [key]: e.target.valueAsNumber })} />
          </div>
        ))}
      </div>
      <div className="type-sample" aria-label="Live preview">
        <header><strong>Live preview</strong><span className="small muted">Workspace</span></header>
        <div className="row user"><div className="bubble">How did the tests go?</div></div>
        <div className="row assistant"><div className="md">All three tests passed.</div></div>
        <pre><span>$</span> cargo test{"\n"}test result: ok. 3 passed</pre>
      </div>
      <button type="button" className="btn" onClick={() => onFonts(defaults)}>Reset font sizes</button>
    </section>
  );
}
