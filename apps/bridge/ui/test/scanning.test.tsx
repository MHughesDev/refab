// Settings › Scanning's scan engine (P1-26; desktop-app.md). Rust holds
// every rule (the built-in size and SHA-256, the server's hold, the move);
// the window shows what it reports and passes the person's presses on.

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen } from "@testing-library/react";
import type { EngineStatus } from "../src/api";
import { ScanEngine, sizeWords } from "../src/components/ScanEngine";
import { fakeApi, renderWith } from "./fake";

afterEach(cleanup);

const SIZE = 1_503_238_553; // 1.4 GB

function status(over: Partial<EngineStatus> = {}): EngineStatus {
  return {
    offered: true,
    file: "Refab_0.1.0_engine-pack.zip",
    size: SIZE,
    installed: null,
    update_offered: false,
    working: null,
    last: null,
    ...over,
  };
}

describe("scanning", () => {
  test("scanning_settings_say_it_downloads_by_itself", async () => {
    // W-11 (ADR-0060 item 3): no `Add` button; the engine downloads by
    // itself on the first need, and its progress shows here.
    let now = status();
    const api = fakeApi({ scanEngine: () => Promise.resolve(now) });
    renderWith(api, <ScanEngine />);
    await screen.findByText("Downloads by itself the first time you scan (1.4 GB).");
    expect(screen.getByText(/checked against the size and SHA-256 built into Refab/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add the scan engine" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove the scan engine" })).toBeNull();
    expect(api.updateScanEngine).not.toHaveBeenCalled();
    expect(api.removeScanEngine).not.toHaveBeenCalled();
    // A need started the add: its progress shows.
    now = status({ working: { action: "add", step: "downloading", done: 327_155_712, total: SIZE } });
    cleanup();
    renderWith(api, <ScanEngine />);
    await screen.findByText("Adding the scan engine… 312 MB of 1.4 GB");
  });

  test("installed_shows_version_update_and_remove_asks_first", async () => {
    const api = fakeApi({
      scanEngine: () => Promise.resolve(status({ installed: { version: "3.3.7", from_this_build: false }, update_offered: true })),
      removeScanEngine: () => Promise.resolve(status({ last: { ok: true, message: "The scan engine is removed." } })),
    });
    renderWith(api, <ScanEngine />);
    await screen.findByText("Scan engine 3.3.7");
    expect(screen.getByRole("button", { name: "Update the scan engine" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add the scan engine" })).toBeNull();
    // Remove asks first; `Keep it` sends nothing.
    fireEvent.click(screen.getByRole("button", { name: "Remove the scan engine" }));
    expect(screen.getByText("Remove the scan engine?")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Keep it" }));
    expect(api.removeScanEngine).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Remove the scan engine" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await screen.findByText("The scan engine is removed.");
    expect(api.removeScanEngine).toHaveBeenCalledTimes(1);
  });

  test("a_refusal_is_one_line", async () => {
    const api = fakeApi({
      scanEngine: () => Promise.resolve(status({ installed: { version: "3.3.7", from_this_build: true } })),
      removeScanEngine: () => Promise.reject({ code: "scan_running", message: "A scan is running. Try again once it is done." }),
    });
    renderWith(api, <ScanEngine />);
    await screen.findByText("Scan engine 3.3.7");
    expect(screen.queryByRole("button", { name: "Update the scan engine" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Remove the scan engine" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await screen.findByText("A scan is running. Try again once it is done.");
  });

  test("a_development_build_offers_no_download", async () => {
    const api = fakeApi({ scanEngine: () => Promise.resolve(status({ offered: false, file: null, size: null })) });
    renderWith(api, <ScanEngine />);
    await screen.findByText(/This build of Refab does not offer the scan engine/);
    expect(screen.queryByRole("button")).toBeNull();
  });

  test("sizes_in_words", () => {
    expect(sizeWords(SIZE)).toBe("1.4 GB");
    expect(sizeWords(312 * 1024 * 1024)).toBe("312 MB");
    expect(sizeWords(0)).toBe("0 MB");
    expect(sizeWords(10)).toBe("1 MB");
  });
});
