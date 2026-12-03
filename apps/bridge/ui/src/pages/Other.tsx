// The pages this package fills from the M1-06 window (Phones & agents,
// Settings), and the ones another package builds, each saying so in one
// line (desktop-app.md, "As built (W-03)").

import { useEffect, useState } from "react";
import { errorMessage } from "../api";
import { Grants } from "../components/Grants";
import { Phones } from "../components/Phones";
import { ModelApiKey, TraySettings } from "../components/Settings";
import { Status as TrayStatusCard } from "../components/Status";
import { Updates } from "../components/Updates";
import { useApi } from "../context";
import { useLive } from "../live";
import { onPress } from "../press";
import { applyTheme, readThemeChoice, saveThemeChoice, type ThemeChoice } from "../theme";
import { PageHeader } from "../ui";

export function Placeholder({ title, line }: { title: string; line: string }) {
  return (
    <>
      <PageHeader title={title} />
      <div className="card empty">
        <p>{line}</p>
      </div>
    </>
  );
}

export function ConnectionsPage() {
  const live = useLive();
  const up = live.status?.server.state === "running";
  return (
    <>
      <PageHeader title="Phones & agents" />
      {!up && <p className="muted">These show once the Refab server on this PC is running.</p>}
      {up && live.status && <Phones access={live.status.phone_access} onChanged={live.refresh} />}
      {up && <Grants />}
    </>
  );
}

/** Close the window: keep Refab running in the tray, or quit (asks while a printer is active). */
function KeepRunning() {
  const api = useApi();
  const [on, setOn] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.windowSettings().then(
      (s) => setOn(s.keep_running_when_closed),
      (e: unknown) => setError(errorMessage(e)),
    );
  }, [api]);
  const change = async (wanted: boolean) => {
    setError(null);
    try {
      setOn((await api.setKeepRunning(wanted)).keep_running_when_closed);
    } catch (e) {
      setError(errorMessage(e));
    }
  };
  return (
    <div className="row">
      <input
        id="keep-running"
        type="checkbox"
        checked={on ?? true}
        disabled={on === null}
        onChange={onPress((e) => void change(e.target.checked))}
      />
      <label htmlFor="keep-running">Keep Refab running when the window is closed</label>
      {error && <span className="error">{error}</span>}
    </div>
  );
}

function ThemePicker() {
  const [choice, setChoice] = useState<ThemeChoice>(readThemeChoice);
  const pick = (c: ThemeChoice) => {
    setChoice(c);
    saveThemeChoice(c);
    applyTheme(c);
  };
  return (
    <fieldset className="segmented">
      <legend>Appearance</legend>
      {(
        [
          ["system", "Like Windows"],
          ["light", "Light"],
          ["dark", "Dark"],
        ] as const
      ).map(([value, label]) => (
        <label key={value} className={choice === value ? "on" : undefined}>
          <input type="radio" name="theme" value={value} checked={choice === value} onChange={() => pick(value)} />
          {label}
        </label>
      ))}
    </fieldset>
  );
}

export function SettingsPage() {
  const live = useLive();
  const up = live.status?.server.state === "running";
  return (
    <>
      <PageHeader title="Settings" />
      <section className="card" aria-label="General">
        <h2>General</h2>
        <KeepRunning />
        <ThemePicker />
      </section>
      <TraySettings />
      {up && <ModelApiKey />}
      <Updates />
      <TrayStatusCard status={live.status} onChanged={live.refresh} />
    </>
  );
}
