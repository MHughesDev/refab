// W-07: `Add to Claude Desktop` on Phones & agents (desktop-app.md, "Add to
// Claude Desktop"). The window's half of `add_to_claude_desktop_is_tray_only`:
// only a person's submit of the panel sends the command, which carries no
// token; the token comes back once, in the token box. Rust checks the press
// again and builds the file (tests/extension.rs).

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { AddedToClaudeDesktop, Grant, InstallInfo } from "../src/api";
import { Grants } from "../src/components/Grants";
import { captureConsole, fakeApi, renderWith } from "./fake";

afterEach(() => {
  cleanup();
  vi.resetModules();
  vi.doUnmock("@tauri-apps/api/core");
  vi.doUnmock("@tauri-apps/api/event");
});

/** The window's own source, as text. */
const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const INFO: InstallInfo = { exe: "C:\\Program Files\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\ProgramData\\Refab", version: "0.1.0" };
const TOKEN = "rfa.agt_01JD7X8K3M5N6P7Q8R9S0T1V2W.fedcba9876543210fedcba9876543210";
const GRANT: Grant = { agent_id: "agt_01JD7X8K3M5N6P7Q8R9S0T1V2W", name: "Claude Desktop", scopes: ["view"], printers: null, revoked: false, suspended: false, kind: "mcp" };

/** A submit the person made: the event's `isTrusted` is true. */
function personSubmit(form: Element) {
  const event = new Event("submit", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "isTrusted", { value: true });
  fireEvent(form, event);
}

describe("add to claude desktop", () => {
  test("add_to_claude_desktop_is_tray_only", async () => {
    // Only the panel calls the command, and nothing in the window builds
    // the extension or holds a token for it.
    const callers = Object.entries(SOURCES)
      .filter(([, text]) => text.includes("addToClaudeDesktop("))
      .map(([path]) => path.replace("../src/", ""))
      .sort();
    expect(callers).toEqual(["api.ts", "components/AddToClaudeDesktop.tsx"]);
    expect(SOURCES["../src/api.ts"]).toContain('acting("add_to_claude_desktop", { name, scopes, printers })');
    expect(Object.values(SOURCES).join("\n")).not.toMatch(/manifest\.json|user_config|\.mcpb"/);

    // Through the real commands: a script's click sends nothing; a
    // person's submit sends the command once, with its press and no token.
    const invoke = vi.fn((command: string, _args?: unknown): Promise<unknown> => {
      if (command === "grants") return Promise.resolve([]);
      if (command === "install_info") return Promise.resolve(INFO);
      if (command === "add_to_claude_desktop") return Promise.resolve({ grant: GRANT, token: TOKEN, file: "Refab.mcpb" });
      return Promise.reject({ code: "test", message: `unexpected ${command}` });
    });
    vi.resetModules();
    vi.doMock("@tauri-apps/api/core", () => ({ invoke }));
    vi.doMock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
    const real = await import("../src/api");
    const RealGrants = (await import("../src/components/Grants")).Grants;
    const Ctx = (await import("../src/context")).ApiContext;
    render(
      <Ctx.Provider value={real.tauriApi}>
        <RealGrants />
      </Ctx.Provider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Add to Claude Desktop" }));
    fireEvent.click(screen.getByRole("button", { name: "Create and save extension…" }));
    await screen.findByText("This needs a click on its own button.");
    expect(invoke.mock.calls.map((c) => c[0])).not.toContain("add_to_claude_desktop");

    personSubmit(screen.getByRole("form", { name: "Add to Claude Desktop" }));
    await screen.findByText(/Saved Refab\.mcpb\. Open it to add Refab to Claude Desktop/);
    const sent = invoke.mock.calls.filter((c) => c[0] === "add_to_claude_desktop");
    expect(sent).toHaveLength(1);
    const args = sent[0]![1] as Record<string, unknown>;
    expect(Object.keys(args).sort()).toEqual(["activation", "name", "printers", "scopes"]);
    expect(args).toMatchObject({ name: "Claude Desktop", scopes: ["view"], printers: null, activation: { trusted: true } });
    expect(JSON.stringify(args)).not.toContain("rfa.");
  });

  test("add_to_claude_desktop_shows_token_once", async () => {
    const console = captureConsole();
    try {
      const addToClaudeDesktop = vi.fn((_name: string, _scopes: string[], _printers: string[] | null) =>
        Promise.resolve<AddedToClaudeDesktop | null>({ grant: GRANT, token: TOKEN, file: "Refab.mcpb" }),
      );
      const api = fakeApi({
        grants: () => Promise.resolve([GRANT]),
        installInfo: () => Promise.resolve(INFO),
        addToClaudeDesktop,
      });
      renderWith(api, <Grants />);
      fireEvent.click(await screen.findByRole("button", { name: "Add to Claude Desktop" }));
      expect(screen.getByLabelText("Name", { selector: "#desktop-grant-name" })).toHaveProperty("value", "Claude Desktop");
      fireEvent.click(screen.getByLabelText("prepare", { selector: "form[aria-label='Add to Claude Desktop'] input" }));
      // The person cancels the save dialog: nothing shows, the panel stays.
      addToClaudeDesktop.mockResolvedValueOnce(null);
      personSubmit(screen.getByRole("form", { name: "Add to Claude Desktop" }));
      await waitFor(() => expect(addToClaudeDesktop).toHaveBeenCalledTimes(1));
      expect(document.body.innerHTML).not.toContain(TOKEN);
      expect(screen.getByRole("form", { name: "Add to Claude Desktop" })).toBeTruthy();
      // Saved: the token box with its line, once.
      personSubmit(screen.getByRole("form", { name: "Add to Claude Desktop" }));
      await screen.findByText(/Saved Refab\.mcpb\./);
      expect(addToClaudeDesktop).toHaveBeenLastCalledWith("Claude Desktop", ["view", "prepare"], null);
      expect(screen.getByLabelText("Agent token")).toHaveProperty("value", TOKEN);
      expect(screen.queryByRole("form", { name: "Add to Claude Desktop" })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "I have copied it" }));
      expect(document.body.innerHTML).not.toContain(TOKEN);
      expect(screen.queryByText(/Saved Refab\.mcpb\./)).toBeNull();
      // A refusal shows in the server's words.
      addToClaudeDesktop.mockRejectedValueOnce({ code: "bad_scopes", message: "Choose at least one scope." });
      fireEvent.click(screen.getByRole("button", { name: "Add to Claude Desktop" }));
      personSubmit(screen.getByRole("form", { name: "Add to Claude Desktop" }));
      await screen.findByText("Choose at least one scope.");
      expect(console.text()).not.toContain(TOKEN);
    } finally {
      console.restore();
    }
  });
});
