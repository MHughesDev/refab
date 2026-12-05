// G-01 in the window: Rename on the printer page, Add printer's catalog tick
// by matching, and Settings › Slicer (desktop-app.md; printers-api.md,
// "Renaming a printer", "Matching a printer to the catalog"; jobs-api.md,
// "Slicer").

import { afterEach, describe, expect, test } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { PrinterProfile, ScanResponse } from "@refab/client";
import { AddPrinter } from "../src/pages/AddPrinter";
import { PrinterPage, nameSavable } from "../src/pages/Printer";
import { SettingsPage } from "../src/pages/Other";
import { DEVICE_ID, NO_SLICER, ORCA, PRINTER_ID, profile, setUp, world } from "./server";

afterEach(cleanup);

type Tray = Awaited<ReturnType<typeof setUp>>["tray"];

/** The requests that are not reads. */
function writes(tray: Tray) {
  return tray.api.mock.calls.map((c) => c[0]).filter((r) => r.method !== "GET");
}

describe("rename", () => {
  test("rename_opens_from_the_header_and_saves_one_patch", async () => {
    const { show, tray, live } = await setUp();
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    const field = screen.getByLabelText("Name") as HTMLInputElement;
    expect(field.value).toBe("Ender 3");
    const save = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;

    // Typing sends nothing; an empty name or one over 64 characters is not sendable.
    fireEvent.change(field, { target: { value: "   " } });
    expect(save().disabled).toBe(true);
    fireEvent.change(field, { target: { value: "x".repeat(65) } });
    expect(save().disabled).toBe(true);
    fireEvent.change(field, { target: { value: "  Workshop Ender  " } });
    expect(save().disabled).toBe(false);
    expect(writes(tray)).toEqual([]);

    fireEvent.click(save());
    await waitFor(() => expect(screen.queryByRole("form", { name: "Rename" })).toBeNull());
    expect(writes(tray)).toEqual([{ method: "PATCH", path: `/v1/printers/${PRINTER_ID}`, body: '{"name":"Workshop Ender"}' }]);
    expect(live.refresh).toHaveBeenCalled();

    expect(nameSavable("")).toBe(false);
    expect(nameSavable(" a ")).toBe(true);
    expect(nameSavable("x".repeat(64))).toBe(true);
    expect(nameSavable("x".repeat(65))).toBe(false);
  });

  test("rename_refusal_keeps_the_field_cancel_and_escape_send_nothing", async () => {
    const { show, tray } = await setUp(world({ renameError: { status: 400, code: "bad_request", message: "name must be 1 to 64 characters" } }));
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Left" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("name must be 1 to 64 characters")).toBeTruthy();
    expect(screen.getByRole("form", { name: "Rename" })).toBeTruthy();
    expect(writes(tray)).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("form", { name: "Rename" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    fireEvent.keyDown(screen.getByLabelText("Name"), { key: "Escape" });
    expect(screen.queryByRole("form", { name: "Rename" })).toBeNull();
    expect(writes(tray)).toHaveLength(1);
  });
});

describe("add printer", () => {
  /** A USB printer added as `name`, then `Is this right?` with a profile and no catalog profile picked. */
  async function added(name: string, machineType: string | null) {
    const p: PrinterProfile = profile();
    const fresh: PrinterProfile = {
      ...p,
      catalog_profile: null,
      values: { ...p.values, machine_type: { value: machineType, source: machineType ? "detected" : null } },
    };
    const env = await setUp(world({ profile: fresh }));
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
    env.show(<AddPrinter scan={Promise.resolve(scan)} onRescan={() => {}} onClose={() => {}} onDone={(id) => done.push(id)} />);
    fireEvent.click(await screen.findByRole("button", { name: /USB Serial/ }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: name } });
    fireEvent.click(screen.getByRole("button", { name: "Add printer" }));
    await screen.findByRole("dialog", { name: "Is this right?" });
    await screen.findByRole("table", { name: "What Refab knows" });
    return { ...env, done };
  }

  test("add_printer_ticks_the_catalog_profile_the_machine_type_matches", async () => {
    const { tray, done } = await added("Workshop", "Ender-3 V2");
    const tick = screen.getByLabelText("Creality Ender 3 V2 (stock firmware)") as HTMLInputElement;
    expect(tick.checked).toBe(true);
    expect(screen.getByText(/Bed 220 × 220 × 250 mm, a 0.4 mm nozzle, hottest nozzle 255°, hottest bed 100°\./)).toBeTruthy();
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(done).toHaveLength(1));
    const [patch] = writes(tray);
    expect(patch).toMatchObject({ method: "PATCH", path: `/v1/settings/printer/${PRINTER_ID}` });
    const set = (JSON.parse(patch!.body!) as { set: Record<string, unknown> }).set;
    expect(set["machine.catalog_profile"]).toMatchObject({ id: "creality_ender_3_v2", name: "Creality Ender 3 V2 (stock firmware)" });
    expect(set["identity.model"]).toBe("Ender 3 V2");
  });

  test("add_printer_offers_the_ender_3_unticked_when_nothing_matches", async () => {
    const { tray, done } = await added("Bench printer", null);
    const tick = screen.getByLabelText("Creality Ender 3 (stock firmware)") as HTMLInputElement;
    expect(tick.checked).toBe(false);
    expect(screen.getByText(/the printer will not heat or print until you set them/)).toBeTruthy();
    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(done).toHaveLength(1));
    expect(writes(tray)).toEqual([]);
  });
});

describe("settings › slicer", () => {
  test("slicer_shows_what_was_found_and_find_again_posts", async () => {
    const { show, tray } = await setUp(world({ foundAgain: { ...ORCA, how: "path" } }));
    show(<SettingsPage start="slicer" />);
    const found = await screen.findByLabelText("Slicer found");
    expect(found.textContent).toContain("OrcaSlicer 2.1.1");
    expect(found.textContent).toContain("Found where it is installed");
    expect(found.textContent).toContain("C:\\Program Files\\OrcaSlicer\\orca-slicer.exe");
    expect(screen.getByText(/never downloads a slicer/)).toBeTruthy();

    tray.api.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Find again" }));
    expect(await screen.findByText("Refab will use OrcaSlicer 2.1.1.")).toBeTruthy();
    expect(writes(tray)).toEqual([{ method: "POST", path: "/v1/slicer/find", body: "{}" }]);
    expect(screen.getByLabelText("Slicer found").textContent).toContain("Found on the PATH");
    expect(tray.chooseSlicer).not.toHaveBeenCalled();
  });

  test("slicer_choose_goes_through_the_tray_and_shows_a_refusal_in_the_server_words", async () => {
    const refused = {
      status: 422,
      body: JSON.stringify({ error: { code: "not_a_slicer", message: "That program is not OrcaSlicer or PrusaSlicer." } }),
    };
    const chosen = {
      status: 200,
      body: JSON.stringify({
        slicer: { found: { kind: "prusaslicer", name: "PrusaSlicer", version: "2.8.1", path: "D:\\Prusa\\prusa-slicer-console.exe" }, how: "chosen", chosen: "D:\\Prusa\\prusa-slicer-console.exe", override: false },
      }),
    };
    const answers = [null, refused, chosen];
    const { show, tray } = await setUp(world({ slicer: NO_SLICER }), { chooseSlicer: () => Promise.resolve(answers.shift() ?? null) });
    show(<SettingsPage start="slicer" />);
    expect((await screen.findByLabelText("Slicer found")).textContent).toBe("No slicer found. Install OrcaSlicer from orcaslicer.com, then Refab finds it by itself.");
    tray.api.mockClear();

    // Cancelled: nothing changes, no line.
    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    await waitFor(() => expect(tray.chooseSlicer).toHaveBeenCalledTimes(1));
    await act(async () => {});
    expect(screen.queryByText(/Refab will use/)).toBeNull();

    // Refused: the server's words.
    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    expect(await screen.findByText("That program is not OrcaSlicer or PrusaSlicer.")).toBeTruthy();

    // Chosen.
    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    expect(await screen.findByText("Refab will use PrusaSlicer 2.8.1.")).toBeTruthy();
    expect(screen.getByLabelText("Slicer found").textContent).toContain("You chose it");
    // The window never sends a program path itself.
    expect(tray.api.mock.calls.some((c) => c[0].path.startsWith("/v1/slicer") && c[0].method === "PUT")).toBe(false);
    expect(tray.chooseSlicer.mock.calls.every((c) => c.length === 0)).toBe(true);
  });

  test("slicer_chosen_program_that_does_not_answer", async () => {
    const { show } = await setUp(world({ slicer: { ...NO_SLICER, chosen: "C:\\Tools\\old-orca.exe" } }));
    show(<SettingsPage start="slicer" />);
    const line = await screen.findByLabelText("Slicer found");
    expect(line.textContent).toContain("The program you chose does not answer.");
    expect(line.textContent).toContain("C:\\Tools\\old-orca.exe");
  });
});
