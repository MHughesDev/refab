// G-09 in the window: the printer page's `Allowed macros` (desktop-app.md,
// "A printer"; configuration.md, `safety.allowed_macros`). Names are 1–64 of
// `A-Z 0-9 _`, shown upper case; adding and removing change only the screen;
// `Save macros` sends the whole list as one settings change, only from a person's
// own click (the window's press), never from a script's.

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invoke = vi.fn((..._args: unknown[]): Promise<unknown> => Promise.reject({ code: "test", message: "unexpected" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

const { tauriApi } = await import("../src/api");
const { ApiContext, ServerContext } = await import("../src/context");
const { windowApi } = await import("../src/server");
const { AllowedMacros, macroName, MACRO_NAME_WORDS } = await import("../src/components/AllowedMacros");
const { PRINTER_ID } = await import("./server");

type WindowRequest = import("../src/api").WindowRequest;

afterEach(cleanup);

/** What the server holds: the list and the layer's version. */
let stored: { macros: unknown; version: number };

beforeEach(() => {
  stored = { macros: ["purge_line"], version: 4 };
  invoke.mockReset();
  invoke.mockImplementation((command: unknown, args: unknown) => {
    if (command !== "api") return Promise.reject({ code: "test", message: `unexpected ${String(command)}` });
    const r = (args as { request: WindowRequest }).request;
    if (r.path !== `/v1/settings/printer/${PRINTER_ID}`) return Promise.resolve({ status: 404, body: "{}" });
    if (r.method === "PATCH") {
      const change = JSON.parse(r.body ?? "{}") as { set: Record<string, unknown> };
      stored = { macros: change.set["safety.allowed_macros"], version: stored.version + 1 };
      return Promise.resolve({ status: 200, body: JSON.stringify({ version: stored.version }) });
    }
    return Promise.resolve({
      status: 200,
      body: JSON.stringify({
        scope: "printer",
        id: PRINTER_ID,
        version: stored.version,
        layer: {},
        resolved: { approval_mode: "always_ask", safety: { max_nozzle_c: 260, max_bed_c: 110, require_bed_clear: true, allowed_macros: stored.macros }, auto_approve: { bed_clear_ack: null } },
        violations: [],
      }),
    });
  });
});

/** The settings changes sent, each with its press. */
function patches() {
  return invoke.mock.calls
    .filter(([command, args]) => command === "api" && (args as { request: WindowRequest }).request.method === "PATCH")
    .map(([, args]) => args as { request: WindowRequest; activation?: { trusted: boolean } });
}

function click(el: Element, trusted: boolean) {
  const event = new MouseEvent("click", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "isTrusted", { value: trusted });
  fireEvent(el, event);
}

function show() {
  return render(
    <ApiContext.Provider value={tauriApi}>
      <ServerContext.Provider value={windowApi(tauriApi)}>
        <AllowedMacros printerId={PRINTER_ID} />
      </ServerContext.Provider>
    </ApiContext.Provider>,
  );
}

describe("allowed macros", () => {
  test("macro_names_are_1_to_64_of_A_Z_0_9_underscore", () => {
    expect(macroName("clean_nozzle")).toBe("CLEAN_NOZZLE");
    expect(macroName(" G28_SAFE ")).toBe("G28_SAFE");
    expect(macroName("A".repeat(64))).toBe("A".repeat(64));
    for (const bad of ["", "  ", "A".repeat(65), "CLEAN NOZZLE", "PURGE-LINE", "M104;G28", "{% raw %}", "ÉTAPE"]) {
      expect(macroName(bad), bad).toBeNull();
    }
  });

  test("allowed_macros_editor_saves_only_from_a_persons_press", async () => {
    show();
    // The saved list, shown upper case.
    expect(await screen.findByText("PURGE_LINE")).toBeTruthy();
    const save = screen.getByRole("button", { name: "Save macros" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);

    // A name that is not one is refused on screen; nothing is sent.
    const field = screen.getByLabelText("Macro");
    fireEvent.change(field, { target: { value: "purge line; G28" } });
    fireEvent.submit(field.closest("form")!);
    expect(screen.getByText(MACRO_NAME_WORDS)).toBeTruthy();
    expect(screen.queryByText("PURGE LINE; G28")).toBeNull();

    // Adding and removing change only the screen.
    fireEvent.change(field, { target: { value: "clean_nozzle" } });
    fireEvent.submit(field.closest("form")!);
    expect(await screen.findByText("CLEAN_NOZZLE")).toBeTruthy();
    // The same name twice is kept once.
    fireEvent.change(field, { target: { value: "CLEAN_NOZZLE" } });
    fireEvent.submit(field.closest("form")!);
    expect(screen.getAllByText("CLEAN_NOZZLE")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Remove PURGE_LINE" }));
    expect(screen.queryByText("PURGE_LINE")).toBeNull();
    expect(patches()).toEqual([]);

    // A script's click is refused before anything is sent.
    expect(save.disabled).toBe(false);
    click(save, false);
    expect(await screen.findByText("This needs a click on its own button.")).toBeTruthy();
    expect(patches()).toEqual([]);

    // The person's click: the whole list, one change, against the version shown, with the press.
    click(screen.getByRole("button", { name: "Save macros" }), true);
    await waitFor(() => expect(patches()).toHaveLength(1));
    const sent = patches()[0]!;
    expect(JSON.parse(sent.request.body!)).toEqual({ set: { "safety.allowed_macros": ["CLEAN_NOZZLE"] }, base_version: 4 });
    expect(sent.activation).toMatchObject({ trusted: true });
    expect(await screen.findByText("Saved.")).toBeTruthy();
    expect(stored.macros).toEqual(["CLEAN_NOZZLE"]);
  });

  test("allowed_macros_with_none_saved", async () => {
    stored = { macros: undefined, version: 1 };
    show();
    expect(await screen.findByText("None. A Klipper macro runs only if you allow it here.")).toBeTruthy();
    expect(screen.getByText("Only you can change this list. An agent can never add a macro.")).toBeTruthy();
  });
});
