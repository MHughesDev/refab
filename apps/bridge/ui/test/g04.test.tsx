// G-04 in the window: the profile form and Add printer's `Looks right` save
// against the version of the profile they show; a `409 version_conflict`
// shows the values now and the next save sends their version
// (printers-api.md, "Printer profile", "Saving against the version shown").

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { PROFILE_CHANGED_WORDS, type PrinterProfile, type ScanResponse } from "@refab/client";
import { AddPrinter } from "../src/pages/AddPrinter";
import { ProfileForm } from "../src/pages/ProfileForm";
import { DEVICE_ID, PRINTER_ID, profile, setUp, world } from "./server";

afterEach(cleanup);

type Tray = Awaited<ReturnType<typeof setUp>>["tray"];

/** The settings changes sent, each as its parsed body. */
function changes(tray: Tray): Record<string, unknown>[] {
  return tray.api.mock.calls
    .map((c) => c[0])
    .filter((r) => r.method === "PATCH" && r.path === `/v1/settings/printer/${PRINTER_ID}`)
    .map((r) => JSON.parse(r.body ?? "{}") as Record<string, unknown>);
}

const CONFLICT = { status: 409, code: "version_conflict", message: "the layer is at version 7, not 3" };

/** The profile after the phone saved a 0.4 mm nozzle meanwhile: the layer is at 7. */
function movedOn(): PrinterProfile {
  const p = profile();
  return { ...p, version: 7, values: { ...p.values, nozzle_diameter_mm: { value: 0.4, source: "person" } } };
}

describe("profile form", () => {
  test("profile_form_sends_base_version_and_shows_the_values_now_on_a_conflict", async () => {
    const w = world();
    const { show, tray } = await setUp(w);
    let saved = 0;
    show(<ProfileForm printerId={PRINTER_ID} profile={profile()} onClose={() => {}} onSaved={() => saved++} />);
    const nozzle = () => screen.getByLabelText("Nozzle") as HTMLInputElement;
    expect(nozzle().value).toBe("0.6");

    // The phone saved first: this save, against version 3, is refused.
    w.settingsError = CONFLICT;
    w.profile = movedOn();
    fireEvent.change(nozzle(), { target: { value: "0.8" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText(PROFILE_CHANGED_WORDS)).toBeTruthy();
    expect(changes(tray)).toEqual([{ set: { "machine.nozzle_diameter_mm": 0.8 }, base_version: 3 }]);
    // The values now, in place of the person's edit; nothing saved.
    expect(nozzle().value).toBe("0.4");
    expect(saved).toBe(0);

    // The person decides again: the next Save sends the new version.
    w.settingsError = undefined;
    fireEvent.change(nozzle(), { target: { value: "0.8" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(saved).toBe(1));
    expect(changes(tray).at(-1)).toEqual({ set: { "machine.nozzle_diameter_mm": 0.8 }, base_version: 7 });
  });
});

describe("add printer", () => {
  test("looks_right_sends_base_version_and_shows_the_values_now_on_a_conflict", async () => {
    // A USB printer that reported an Ender-3 V2 and has no catalog profile yet.
    const p = profile();
    const fresh: PrinterProfile = {
      ...p,
      version: 2,
      catalog_profile: null,
      values: { ...p.values, machine_type: { value: "Ender-3 V2", source: "detected" } },
    };
    const w = world({ profile: fresh });
    const { show, tray } = await setUp(w);
    const scan: ScanResponse = {
      found: [
        {
          device_id: DEVICE_ID as never,
          discovery_key: "usb:COM4",
          transport: "usb",
          driver: "marlin_usb",
          name: "USB Serial",
          model: null,
          address: "COM4",
          added_printer_id: null,
        },
      ],
    };
    const done: string[] = [];
    show(<AddPrinter scan={Promise.resolve(scan)} onRescan={() => {}} onClose={() => {}} onDone={(id) => done.push(id)} />);
    fireEvent.click(await screen.findByRole("button", { name: /USB Serial/ }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Workshop" } });
    fireEvent.click(screen.getByRole("button", { name: "Add printer" }));
    await screen.findByRole("table", { name: "What Refab knows" });

    // Meanwhile the printer reported again (or the phone saved): the layer is at 5.
    w.settingsError = { ...CONFLICT, message: "the layer is at version 5, not 2" };
    w.profile = { ...fresh, version: 5, values: { ...fresh.values, leveling: { value: "abl", source: "detected" } } };
    fireEvent.click(screen.getByRole("button", { name: "Looks right" }));
    expect(await screen.findByText(PROFILE_CHANGED_WORDS)).toBeTruthy();
    expect(changes(tray)).toHaveLength(1);
    expect(changes(tray)[0]).toMatchObject({ base_version: 2 });
    expect((changes(tray)[0]!.set as Record<string, unknown>)["identity.model"]).toBe("Ender 3 V2");
    // The values now: the printer's probe; nothing moved on.
    expect(screen.getByRole("table", { name: "What Refab knows" }).textContent).toMatch(/Probe/);
    expect(done).toEqual([]);

    // The next Looks right saves against the version it now shows.
    w.settingsError = undefined;
    fireEvent.click(screen.getByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(done).toHaveLength(1));
    expect(changes(tray)).toHaveLength(2);
    expect(changes(tray)[1]).toMatchObject({ base_version: 5 });
  });
});
