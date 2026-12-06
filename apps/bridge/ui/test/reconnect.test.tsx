// Reconnect on the printer page (the tray's own command, like Stop) and
// Restart server's rule in Settings › About (desktop-app.md, the printer
// page's `Connection`; "Diagnostics").

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { PrinterPage } from "../src/pages/Printer";
import { SettingsPage } from "../src/pages/Other";
import { canReconnect, reconnectHint } from "../src/words";
import { PRINTER_ID, setUp, world } from "./server";

afterEach(cleanup);

const HALTED = { kind: "error", code: "firmware", message: "Printer halted. kill() called!" };

function reconnectCard() {
  return within(screen.getByTestId("reconnect"));
}

describe("reconnect", () => {
  test("a_halted_printer_says_how_to_reset_it_and_reconnects", async () => {
    const reconnectPrinter = vi.fn(() => Promise.resolve({ accepted: true, detail: "Reconnecting to the printer." }));
    const { show, tray, live } = await setUp(world(), { reconnectPrinter });
    live.rows = [{ ...live.rows[0], state: HALTED }];
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    tray.api.mockClear();

    const card = reconnectCard();
    expect(card.getByText(/Press its reset button, or switch it off and unplug its USB cable/)).toBeTruthy();
    expect(card.getByText("Printer halted. kill() called!")).toBeTruthy();
    fireEvent.click(card.getByRole("button", { name: "Reconnect" }));
    await waitFor(() => expect(reconnectPrinter).toHaveBeenCalledWith(PRINTER_ID));
    expect(await card.findByText("Reconnecting to the printer.")).toBeTruthy();
    // The tray's own command: nothing went through the server.
    expect(tray.api.mock.calls.filter((c) => c[0].method !== "GET")).toEqual([]);
  });

  test("reconnect_waits_while_printing", async () => {
    const { show, tray } = await setUp(world({ state: "printing" }));
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    const button = reconnectCard().getByRole("button", { name: "Reconnect" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(reconnectCard().queryByText(/Reconnect tries now|reset button/)).toBeNull();
    expect(tray.reconnectPrinter).not.toHaveBeenCalled();
  });

  test("a_refused_reconnect_shows_the_tray_words", async () => {
    const words = "Not while it is printing: stop the print or let it finish first.";
    const reconnectPrinter = vi.fn(() => Promise.reject({ code: "printer_active", message: words }));
    const { show, live } = await setUp(world(), { reconnectPrinter });
    live.rows = [{ ...live.rows[0], state: { kind: "offline" } }];
    show(<PrinterPage printerId={PRINTER_ID} onBack={() => {}} onRemoved={() => {}} />);
    expect(reconnectCard().getByText(/Refab tries again every few seconds; Reconnect tries now/)).toBeTruthy();
    fireEvent.click(reconnectCard().getByRole("button", { name: "Reconnect" }));
    expect(await reconnectCard().findByText(words)).toBeTruthy();
  });

  test("the_hint_follows_the_error_code", () => {
    expect(reconnectHint({ kind: "idle" })).toBeNull();
    expect(reconnectHint(null)).toBeNull();
    expect(reconnectHint({ kind: "error", code: "timeout" })).toMatch(/^The printer isn't answering\. If its screen says it halted/);
    expect(reconnectHint({ kind: "error", code: "emergency_stop" })).toBe("Stopped with Stop. Press Reconnect when you want to use it again.");
    expect(reconnectHint({ kind: "error", code: "disconnected" })).toMatch(/^Check that it is switched on/);
    expect(reconnectHint({ kind: "offline" })).toMatch(/^Check that it is switched on/);
    expect(canReconnect({ kind: "error", code: "firmware" })).toBe(true);
    expect(canReconnect({ kind: "idle" })).toBe(true);
    for (const kind of ["printing", "paused", "preparing", "finishing"]) expect(canReconnect({ kind })).toBe(false);
    expect(canReconnect(null)).toBe(false);
  });
});

describe("restart server", () => {
  const about = {
    installInfo: () => Promise.reject({ code: "x", message: "x" }),
    updateStatus: () => Promise.reject({ code: "x", message: "x" }),
  };

  test("a_printer_in_error_does_not_grey_out_restart_server", async () => {
    const restartServer = vi.fn(() => Promise.resolve());
    const { show, live } = await setUp(world(), { ...about, restartServer });
    live.rows = [{ ...live.rows[0], state: HALTED }];
    show(<SettingsPage start="about" />);
    const button = screen.getByRole("button", { name: "Restart server" }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(restartServer).toHaveBeenCalled());
  });

  test("restart_server_waits_for_an_active_printer", async () => {
    const { show } = await setUp(world({ state: "printing" }), about);
    show(<SettingsPage start="about" />);
    const button = screen.getByRole("button", { name: "Restart server" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.title).toBe("Not while a printer is printing or heating");
  });
});
