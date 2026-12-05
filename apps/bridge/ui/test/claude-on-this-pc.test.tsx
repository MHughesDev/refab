// W-08 (ADR-0057; desktop-app.md, "Claude on this PC"): the switch, the
// Claude apps found in words, and the local grant without a token to show.
// Human-only, tray-only: never reachable from the chat.

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { ClaudeStatus, Grant } from "../src/api";
import { CLAUDE_CHECK_EVERY_MS, CLAUDE_WORDS, ClaudeOnThisPc, claudeAppLine } from "../src/components/ClaudeOnThisPc";
import { Grants } from "../src/components/Grants";
import { fakeApi, renderWith } from "./fake";

const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

afterEach(cleanup);

const OFF: ClaudeStatus = {
  on: false,
  agent_id: null,
  synced: true,
  apps: [
    { app: "claude_code", file: "C:\\Users\\ada\\.claude.json", outcome: "off", reason: null },
    { app: "claude_desktop", file: null, outcome: "not_found", reason: null },
  ],
};
const ON: ClaudeStatus = {
  on: true,
  agent_id: "agt_local",
  synced: true,
  apps: [
    { app: "claude_code", file: "C:\\Users\\ada\\.claude.json", outcome: "connected", reason: null },
    { app: "claude_desktop", file: "C:\\Users\\ada\\AppData\\Roaming\\Claude\\claude_desktop_config.json", outcome: "connected", reason: null },
  ],
};

describe("claude on this pc", () => {
  test("switch_turns_claude_on_and_off_and_says_what_was_connected", async () => {
    let now = OFF;
    const api = fakeApi({
      claudeOnThisPc: () => Promise.resolve(now),
      setClaudeOnThisPc: (on) => {
        now = on ? ON : OFF;
        return Promise.resolve(now);
      },
    });
    renderWith(api, <ClaudeOnThisPc />);
    const card = await screen.findByLabelText(CLAUDE_WORDS.title, { selector: "section" });
    const toggle = () => within(card).getByRole("switch", { name: CLAUDE_WORDS.switch }) as HTMLInputElement;
    await waitFor(() => expect(toggle().disabled).toBe(false));
    expect(toggle().checked).toBe(false);
    expect(card.textContent).toContain("Claude Desktop: not found on this PC");

    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().checked).toBe(true));
    expect(api.setClaudeOnThisPc).toHaveBeenCalledWith(true);
    expect(card.textContent).toContain("Claude Code: connected");
    expect(card.textContent).toContain("Restart Claude Desktop to use Refab.");
    expect(card.textContent).toContain(CLAUDE_WORDS.scopes);

    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().checked).toBe(false));
    expect(api.setClaudeOnThisPc).toHaveBeenLastCalledWith(false);
    // Nothing on this card holds a token.
    expect(card.innerHTML).not.toMatch(/rfa\./);
  });

  // Seen on the first run: the window opened before Refab's start-up sync
  // connected Claude. Until the sync has run the card says it is checking,
  // holds the switch, and reads again; it never says "off" on a guess.
  test("switch_waits_for_the_first_sync", async () => {
    let now: ClaudeStatus = { on: false, agent_id: null, apps: [], synced: false };
    const api = fakeApi({ claudeOnThisPc: () => Promise.resolve(now) });
    renderWith(api, <ClaudeOnThisPc />);
    const card = await screen.findByLabelText(CLAUDE_WORDS.title, { selector: "section" });
    const toggle = () => within(card).getByRole("switch", { name: CLAUDE_WORDS.switch }) as HTMLInputElement;
    await waitFor(() => expect(card.textContent).toContain(CLAUDE_WORDS.checking));
    expect(toggle().disabled).toBe(true);
    expect(card.textContent).not.toContain(CLAUDE_WORDS.off);

    now = ON;
    await waitFor(() => expect(toggle().checked).toBe(true), { timeout: CLAUDE_CHECK_EVERY_MS * 3 });
    expect(toggle().disabled).toBe(false);
    expect(card.textContent).toContain(CLAUDE_WORDS.scopes);
    expect(card.textContent).toContain("Claude Code: connected");
    // Once synced it stops asking.
    const calls = api.claudeOnThisPc.mock.calls.length;
    await new Promise((r) => setTimeout(r, CLAUDE_CHECK_EVERY_MS * 1.5));
    expect(api.claudeOnThisPc.mock.calls.length).toBe(calls);
  }, 10_000);

  test("a_refusal_is_shown_and_the_switch_stays", async () => {
    const api = fakeApi({
      claudeOnThisPc: () => Promise.resolve(OFF),
      setClaudeOnThisPc: () => Promise.reject({ code: "server_down", message: "The Refab server is not running right now." }),
    });
    renderWith(api, <ClaudeOnThisPc />);
    const card = await screen.findByLabelText(CLAUDE_WORDS.title, { selector: "section" });
    const toggle = within(card).getByRole("switch", { name: CLAUDE_WORDS.switch }) as HTMLInputElement;
    await waitFor(() => expect(toggle.disabled).toBe(false));
    fireEvent.click(toggle);
    await waitFor(() => expect(card.textContent).toContain("not running"));
    expect(toggle.checked).toBe(false);
  });

  test("each_outcome_in_words", () => {
    const base = { file: "x", reason: null } as const;
    expect(claudeAppLine({ ...base, app: "claude_code", outcome: "unparsable" })).toContain("could not be read, so Refab changed nothing");
    expect(claudeAppLine({ ...base, app: "claude_desktop", outcome: "taken" })).toContain('another server named "refab"');
    expect(claudeAppLine({ app: "claude_code", file: "x", outcome: "failed", reason: "cannot write the file: PermissionDenied" })).toContain(
      "PermissionDenied",
    );
  });

  test("the_local_grant_has_no_set_up_or_new_token", async () => {
    const local: Grant = { agent_id: "agt_local", name: "Claude on this PC", scopes: ["view", "design", "prepare", "print"], printers: null, revoked: false, suspended: false, kind: "mcp" };
    const other: Grant = { ...local, agent_id: "agt_other", name: "My agent", scopes: ["view"] };
    const api = fakeApi({
      claudeOnThisPc: () => Promise.resolve(ON),
      grants: () => Promise.resolve([local, other]),
      printers: () => Promise.resolve([]),
      installInfo: () => Promise.resolve({ exe: "C:\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\Refab Data", version: "0.1.0" }),
    });
    renderWith(api, <Grants />);
    const mine = (await screen.findByText("Claude on this PC")).closest("li") as HTMLElement;
    const theirs = screen.getByText("My agent").closest("li") as HTMLElement;
    await waitFor(() => expect(within(theirs).queryByRole("button", { name: "Set up" })).toBeTruthy());
    await waitFor(() => expect(within(mine).queryByRole("button", { name: "New token" })).toBeNull());
    expect(within(mine).queryByRole("button", { name: "Set up" })).toBeNull();
    expect(within(mine).getByRole("button", { name: "Revoke" })).toBeTruthy();
    expect(within(theirs).getByRole("button", { name: "New token" })).toBeTruthy();
  });

  test("never_reachable_from_the_chat", () => {
    // Only the window's own component and the API call the switch; no card,
    // catalog entry or route names it.
    for (const [path, text] of Object.entries(SOURCES)) {
      if (path.endsWith("/api.ts") || path.endsWith("/ClaudeOnThisPc.tsx")) continue;
      expect(text, path).not.toContain("setClaudeOnThisPc");
      expect(text, path).not.toContain("set_claude_on_this_pc");
      expect(text, path).not.toContain("/v1/grants/local");
    }
  });
});
