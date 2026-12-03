// Settings → Updates and the PC panel's update line (releases.md,
// "Updates"). Rust holds every rule; the window shows the state and passes
// the person's presses on.

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { UpdateRelease, UpdateStatus } from "../src/api";
import { resetUpdateState, updateLine, Updates } from "../src/components/Updates";
import { fakeApi, renderWith } from "./fake";

afterEach(() => {
  cleanup();
  resetUpdateState();
});

const release: UpdateRelease = { version: "0.2.0", notes: "Faster slicing.\nFixes the bed check.", pub_date: null };

function status(state: Partial<UpdateStatus> & Pick<UpdateStatus, "state">): UpdateStatus {
  return { version: "0.1.0", check_daily: true, last_checked_ms: null, ...state } as UpdateStatus;
}

describe("updates", () => {
  test("pc_panel_line", () => {
    expect(updateLine(null, "0.1.0")).toBe("v0.1.0");
    expect(updateLine(status({ state: "not_checked" }))).toBe("v0.1.0");
    expect(updateLine(status({ state: "not_set_up" }))).toBe("v0.1.0");
    expect(updateLine(status({ state: "up_to_date" }))).toBe("v0.1.0 · Up to date");
    expect(updateLine(status({ state: "available", release }))).toBe("Update available · 0.2.0");
    expect(updateLine(status({ state: "waiting_for_idle", release, reason: null }))).toBe("Installs when idle · 0.2.0");
    expect(updateLine(status({ state: "installing", release }))).toBe("Installing 0.2.0");
    expect(updateLine(status({ state: "could_not_check", message: "x" }))).toBe("Update could not be checked");
  });

  test("an_update_is_offered_with_install_and_install_when_idle", async () => {
    const refusal = {
      code: "printer_active",
      message: "Ender 3 is in use. The update installs only while no printer is in use: choose Install when idle.",
    };
    const api = fakeApi({
      updateStatus: () => Promise.resolve(status({ state: "available", release })),
      installUpdate: () => Promise.reject(refusal),
      installUpdateWhenIdle: () => Promise.resolve(status({ state: "waiting_for_idle", release, reason: "Ender 3 is in use." })),
    });
    renderWith(api, <Updates />);
    await screen.findByText("Update available · 0.2.0");
    expect(screen.getByText(/Faster slicing\./)).toBeTruthy();

    // Install while a printer is in use: Rust refuses, with the line.
    fireEvent.click(screen.getByRole("button", { name: "Install" }));
    await screen.findByText(refusal.message);
    expect(api.installUpdate).toHaveBeenCalledTimes(1);

    // Install when idle: it waits, saying for what.
    fireEvent.click(screen.getByRole("button", { name: "Install when idle" }));
    await screen.findByText("Installs when idle · 0.2.0");
    expect(screen.getByText("Waiting: Ender 3 is in use.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Don't wait" })).toBeTruthy();
  });

  test("nothing_is_offered_without_an_update", async () => {
    const api = fakeApi({
      updateStatus: () => Promise.resolve(status({ state: "could_not_check", message: "Version 0.2.0 was ignored: it was not signed with Refab's update key." })),
      setUpdateCheckDaily: (on) => Promise.resolve(status({ state: "up_to_date", check_daily: on })),
      checkForUpdates: () => Promise.resolve(status({ state: "up_to_date" })),
    });
    renderWith(api, <Updates />);
    await screen.findByText("Update could not be checked");
    expect(screen.getByText("Version 0.2.0 was ignored: it was not signed with Refab's update key.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Install" })).toBeNull();

    const daily = screen.getByLabelText("Check for updates daily") as HTMLInputElement;
    expect(daily.checked).toBe(true);
    fireEvent.click(daily);
    expect(api.setUpdateCheckDaily).toHaveBeenCalledWith(false);
    await screen.findByText("Refab is up to date.");

    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    expect(api.checkForUpdates).toHaveBeenCalledTimes(1);
  });

  test("not_set_up_checks_nothing", async () => {
    const api = fakeApi({ updateStatus: () => Promise.resolve(status({ state: "not_set_up" })) });
    renderWith(api, <Updates />);
    await screen.findByText("Updates are not set up in this build.");
    expect((screen.getByRole("button", { name: "Check now" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByLabelText("Check for updates daily") as HTMLInputElement).disabled).toBe(true);
  });
});
