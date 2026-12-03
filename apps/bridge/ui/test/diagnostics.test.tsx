// M4-01: Settings › About's `Save diagnostics…` and the privacy policy's
// address (desktop-app.md, "Save diagnostics").

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { InstallInfo } from "../src/api";
import { PRIVACY_POLICY_URL, SettingsPage } from "../src/pages/Other";
import { setUp, world } from "./server";

afterEach(cleanup);

/** The window's own source, as text. */
const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const INFO: InstallInfo = { exe: "C:\\Program Files\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\ProgramData\\Refab", version: "0.1.0" };

async function about(saveDiagnostics: () => Promise<null | void>) {
  const spy = vi.fn(saveDiagnostics);
  const { show } = await setUp(world(), {
    installInfo: () => Promise.resolve(INFO),
    saveDiagnostics: spy,
    updateStatus: () => Promise.reject({ code: "x", message: "x" }),
  });
  show(<SettingsPage start="about" />);
  return spy;
}

describe("about", () => {
  test("about_save_diagnostics_needs_a_click", async () => {
    const save = await about(() => Promise.resolve());
    const button = await screen.findByRole("button", { name: "Save diagnostics…" });
    // Opening About sends nothing: only the person's click does.
    expect(save).not.toHaveBeenCalled();
    expect(screen.getByText(/Refab sends it nowhere/)).toBeTruthy();
    fireEvent.click(button);
    expect(await screen.findByText("Saved. Attach the file to your bug report.")).toBeTruthy();
    expect(save).toHaveBeenCalledTimes(1);
    // No argument: the window names no path and no content.
    expect(save.mock.calls[0]).toEqual([]);
  });

  test("about_save_diagnostics_cancelled_or_refused", async () => {
    let refuse = false;
    const save = await about(() =>
      refuse ? Promise.reject({ code: "server_down", message: "The Refab server on this PC did not answer." }) : Promise.resolve(null),
    );
    const button = await screen.findByRole("button", { name: "Save diagnostics…" });
    fireEvent.click(button);
    await vi.waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    // Cancelled in the save dialog: no line.
    expect(screen.queryByText(/Saved\./)).toBeNull();
    await vi.waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    refuse = true;
    fireEvent.click(button);
    expect(await screen.findByText("The Refab server on this PC did not answer.")).toBeTruthy();
  });

  test("about_shows_the_privacy_policy", async () => {
    await about(() => Promise.resolve());
    expect(await screen.findByText(PRIVACY_POLICY_URL)).toBeTruthy();
    expect(PRIVACY_POLICY_URL).toBe("https://github.com/MHughesDev/refab/blob/main/docs/privacy.md");
  });

  test("only_about_calls_save_diagnostics", () => {
    const callers = Object.entries(SOURCES)
      .filter(([, text]) => text.includes(".saveDiagnostics("))
      .map(([path]) => path)
      .sort();
    expect(callers).toEqual(["../src/pages/Other.tsx"]);
    const other = SOURCES["../src/pages/Other.tsx"]!;
    const fn = other.slice(other.indexOf("function SaveDiagnostics"), other.indexOf("export function SettingsPage"));
    // The one call is inside the button's own press handler.
    expect(fn).toMatch(/onClick=\{onPress\(\(\) => void run\(async \(\) => \(\(await tray\.saveDiagnostics\(\)\)/);
    expect(fn.match(/saveDiagnostics\(/g)).toHaveLength(1);
  });
});
