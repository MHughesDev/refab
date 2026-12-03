// The W-03 window: pages, the quit question, and what never shows.

import { afterEach, describe, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Home } from "../src/pages/Home";
import { PrinterPage } from "../src/pages/Printer";
import { PrintersPage } from "../src/pages/Printers";
import { SettingsPage, ConnectionsPage } from "../src/pages/Other";
import { QuitDialog } from "../src/shell/QuitDialog";
import { Sidebar } from "../src/shell/Sidebar";
import { pageForKey } from "../src/App";
import { profileChange } from "../src/pages/ProfileForm";
import { scaleTop, seriesPath } from "../src/pages/TempChart";
import type { QuitQuestion } from "../src/api";
import { APPROVAL_ID, JOB_ID, PRINTER_ID, job, setUp, world } from "./server";

afterEach(cleanup);

/** The window's own source, as text (for the checks on what may act). */
const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

/** What a person reads on the page: its text and its labels. */
function pageText(): string {
  const labels = Array.from(document.querySelectorAll("[aria-label],[title],[placeholder]")).flatMap((e) =>
    ["aria-label", "title", "placeholder"].map((a) => e.getAttribute(a) ?? ""),
  );
  return `${document.body.textContent ?? ""}\n${labels.join("\n")}`;
}

describe("window", () => {
  test("printer_page_shows_profile_with_sources", async () => {
    const { show } = await setUp();
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    const table = await screen.findByRole("table", { name: "This printer" });
    const row = (label: string) => within(table).getByText(label).closest("tr")!.textContent;
    expect(row("Model")).toContain("Creality Ender 3");
    expect(row("Model")).toContain("Chosen by you");
    expect(row("Bed size")).toContain("220 × 220 × 250 mm");
    expect(row("Bed size")).toContain("Usual for this model");
    expect(row("Nozzle")).toContain("0.6 mm");
    expect(row("Nozzle")).toContain("Set by you");
    expect(row("Firmware")).toContain("Marlin 2.1.2");
    expect(row("Firmware")).toContain("From printer");
    expect(row("Probe offset")).toContain("Not known");
    expect(row("Bed levelling")).toContain("By hand");
    // Safety shows the limits in force.
    expect(screen.getByText("Hottest nozzle allowed").nextSibling?.textContent).toBe("260°");
    expect(screen.getByText("Always ask me")).toBeTruthy();
  });

  test("auto_approve_tick_off_needs_click_greyed_until_m2", async () => {
    // Until M2: off, greyed, with the reason, on the printer page.
    const before = await setUp();
    before.show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    const greyed = (await screen.findByLabelText("Allow auto-approve")) as HTMLInputElement;
    expect(greyed.checked).toBe(false);
    expect(greyed.disabled).toBe(true);
    expect(screen.getByText("comes in M2")).toBeTruthy();
    cleanup();

    // Once available: still off until the person's own click.
    const after = await setUp(world({ autoApproveAvailable: true }), { setAllowAutoApprove: (_id, on) => Promise.resolve(on) });
    after.show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    const tick = (await screen.findByLabelText("Allow auto-approve")) as HTMLInputElement;
    expect(tick.checked).toBe(false);
    expect(tick.disabled).toBe(false);
    expect(after.tray.setAllowAutoApprove).not.toHaveBeenCalled();
    fireEvent.click(tick);
    await waitFor(() => expect(tick.checked).toBe(true));
    expect(after.tray.setAllowAutoApprove).toHaveBeenCalledTimes(1);
    expect(after.tray.setAllowAutoApprove).toHaveBeenCalledWith(PRINTER_ID, true);
  });

  test("no_ids_or_state_names_in_page_text", async () => {
    const w = world({ state: "printing", jobs: [job(), job({ job_id: "job_2", name: "Bracket", state: "queued", approval_request_id: null })] });
    const { show } = await setUp(w);
    const ids = /\b(prn|job|apr|dev|phn|agt|act|evt|usr|fil)_[A-Za-z0-9]/;
    const stateNames = /\b(idle|awaiting_approval|awaiting_bed_clear|always_ask|auto_approve|not_delivered|needs_you|printer\.added|[a-z]+_[a-z_]+)\b/;
    const pages = [
      <Home onOpenPrinter={() => {}} />,
      <PrintersPage onOpenPrinter={() => {}} />,
      <PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />,
      <Sidebar current="home" onGo={() => {}} />,
      <SettingsPage />,
      <ConnectionsPage />,
    ];
    for (const page of pages) {
      show(page);
      // Let every read come back.
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      const text = pageText();
      expect(text.length).toBeGreaterThan(40);
      expect(text, text).not.toMatch(ids);
      expect(text, text).not.toMatch(stateNames);
      cleanup();
    }
  });

  test("needs_your_ok_approve_waits_for_the_bed_tick", async () => {
    const { show, tray } = await setUp(world({ jobs: [job()] }));
    show(<Home onOpenPrinter={() => {}} />);
    const band = await screen.findByLabelText("Benchy needs your OK");
    await within(band).findByText(/Asked by Refab Assistant/);
    const approve = within(band).getByRole("button", { name: "Approve" }) as HTMLButtonElement;
    expect(approve.disabled).toBe(true);
    fireEvent.click(within(band).getByLabelText("The bed is clear"));
    expect(approve.disabled).toBe(false);
    tray.api.mockClear();
    fireEvent.click(approve);
    await waitFor(() => expect(tray.api).toHaveBeenCalledTimes(1));
    expect(tray.api.mock.calls[0]![0]).toEqual({
      method: "POST",
      path: `/v1/jobs/${JOB_ID}/approve`,
      body: JSON.stringify({ approval_request_id: APPROVAL_ID, bed_clear_confirmed: true }),
    });
  });

  test("sidebar_shows_counts_and_stop_everything", async () => {
    const { show, tray } = await setUp(world({ jobs: [job()] }));
    const go = vi.fn();
    show(<Sidebar current="home" onGo={go} />);
    expect(screen.getByLabelText("1 waiting").textContent).toBe("1");
    expect(screen.getByText("Server · Running")).toBeTruthy();
    expect(screen.getByText("Bridge · Connected")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Printers/ }));
    expect(go).toHaveBeenCalledWith("printers");
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: /Stop everything/ }));
    await waitFor(() => expect(tray.api).toHaveBeenCalledTimes(1));
    expect(tray.api.mock.calls[0]![0]).toMatchObject({ method: "POST", path: "/v1/kill-switch" });
  });

  test("add_printer_scans_from_its_own_click", async () => {
    const { show, tray } = await setUp();
    show(<PrintersPage onOpenPrinter={() => {}} />);
    expect(screen.getByRole("table", { name: "Printers" }).textContent).toContain("USB · COM3");
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: /Add printer/ }));
    expect(tray.api).toHaveBeenCalledTimes(1);
    expect(tray.api.mock.calls[0]![0]).toMatchObject({ method: "POST", path: "/v1/printers/scan" });
    expect(await screen.findByRole("dialog", { name: "Find your printer" })).toBeTruthy();
  });

  test("remove_printer_asks_first_and_is_refused_while_active", async () => {
    const idle = await setUp();
    const removed = vi.fn();
    idle.show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={removed} />);
    fireEvent.click(screen.getByRole("button", { name: "Remove printer" }));
    expect(screen.getByText(/Remove Ender 3\?/)).toBeTruthy();
    idle.tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(removed).toHaveBeenCalled());
    expect(idle.tray.api.mock.calls[0]![0]).toMatchObject({ method: "DELETE", path: `/v1/printers/${PRINTER_ID}` });
    cleanup();

    const busy = await setUp(world({ state: "printing" }));
    busy.show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    expect((screen.getByRole("button", { name: "Remove printer" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Stop it first/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Stop Ender 3" })).toBeTruthy();
  });

  test("quit_dialog_keeps_running_or_quits_on_its_own_click", async () => {
    let ask: ((q: QuitQuestion) => void) | null = null;
    const { show, tray } = await setUp(world(), {
      onConfirmQuit: (h) => {
        ask = h;
        return Promise.resolve(() => {});
      },
      quitApp: () => Promise.resolve(),
    });
    show(<QuitDialog />);
    await waitFor(() => expect(ask).not.toBeNull());
    const question = { printers: ["Ender 3"], title: "Quit Refab?", body: "Ender 3 is active. The print goes on." };
    act(() => ask!(question));
    expect(screen.getByRole("dialog", { name: "Quit Refab?" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Keep running" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(tray.quitApp).not.toHaveBeenCalled();
    act(() => ask!(question));
    fireEvent.click(screen.getByRole("button", { name: "Quit anyway" }));
    expect(tray.quitApp).toHaveBeenCalledTimes(1);
  });

  test("shortcuts_go_to_pages_and_never_act", () => {
    expect(pageForKey({ ctrlKey: true, metaKey: false, altKey: false, key: "1" })).toBe("home");
    expect(pageForKey({ ctrlKey: true, metaKey: false, altKey: false, key: "8" })).toBe("settings");
    expect(pageForKey({ ctrlKey: true, metaKey: false, altKey: false, key: "9" })).toBeNull();
    expect(pageForKey({ ctrlKey: false, metaKey: false, altKey: false, key: "1" })).toBeNull();
    // The window's key handlers call no command and no server route.
    const app = SOURCES["../src/App.tsx"]!;
    const handler = app.slice(app.indexOf("const key = (e: KeyboardEvent)"), app.indexOf('window.addEventListener("keydown", key)'));
    expect(handler.length).toBeGreaterThan(0);
    expect(handler).not.toMatch(/\b(api|server|tray)\./);
  });

  test("only_a_control_handler_creates_a_press", () => {
    // press() is called only by onPress, which a control's own handler wraps.
    const files = Object.entries(SOURCES);
    expect(files.length).toBeGreaterThan(10);
    for (const [file, text] of files) {
      if (file.endsWith("/press.ts")) continue;
      expect(text, file).not.toMatch(/\bpress\(/);
      if (!file.endsWith("/api.ts")) expect(text, file).not.toMatch(/takePress\(/);
      // onPress appears only as a handler prop or a handler's own wrapper.
      for (const m of text.matchAll(/onPress\(/g)) {
        const before = text.slice(Math.max(0, m.index! - 40), m.index!);
        expect(before, `${file}: ${before}onPress(`).toMatch(/(on(Click|Submit|Change)=\{|const \w+ = |onRescan=\{|onPress\(|^)\s*$/);
      }
    }
  });

  test("profile_form_sends_only_what_changed", () => {
    const f = { x: "220", y: "220", z: "250", nozzle: "0.4", maxNozzle: "260", maxBed: "110", heatedBed: true, leveling: "manual" };
    expect(profileChange(f, { ...f, nozzle: "0.6" })).toEqual({ set: { "machine.nozzle_diameter_mm": 0.6 } });
    expect(profileChange(f, { ...f, x: "235", y: "235" })).toEqual({ set: { "machine.build_volume_mm": { x: 235, y: 235, z: 250 } } });
    expect(profileChange(f, { ...f, maxBed: "900" })).toMatch(/Hottest bed/);
    expect(profileChange(f, f)).toEqual({ set: {} });
  });

  test("temperature_chart_draws_gaps_and_scales", () => {
    const x = (t: number) => t;
    const y = (c: number) => c;
    expect(seriesPath([{ t: 1, nozzle: 10 }, { t: 2 }, { t: 3, nozzle: 30 }, { t: 4, nozzle: 40 }], "nozzle", x, y)).toBe("M1.0,10.0M3.0,30.0L4.0,40.0");
    expect(scaleTop([])).toBe(100);
    expect(scaleTop([{ t: 0, nozzle: 215 }])).toBe(250);
  });
});
