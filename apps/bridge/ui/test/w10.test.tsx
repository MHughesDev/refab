// W-10 (ADR-0059; desktop-app.md, "Agent access" and "Connecting another
// app"): one agent-access switch, Limited or Full, a person's press; the
// agents list without scopes, printers or set-up; `Connect another app`'s one
// block, shown once.

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";

const invoke = vi.fn((..._args: unknown[]) => Promise.resolve({ status: 200, body: "{}" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

const { tauriApi, PRESS_COMMANDS } = await import("../src/api");
const { takePress } = await import("../src/press");
const { ACCESS_WORDS, AgentAccess } = await import("../src/components/AgentAccess");
const { CONNECT_WORDS, connectBlock } = await import("../src/components/AgentSetup");
const { ClaudeOnThisPc } = await import("../src/components/ClaudeOnThisPc");
const { Grants } = await import("../src/components/Grants");
const { fakeApi, renderWith } = await import("./fake");
import type { ClaudeStatus, Grant, InstallInfo, WindowRequest } from "../src/api";

/** The window's own source, as text, with Windows line ends made plain. */
const SOURCES = Object.fromEntries(
  Object.entries(import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>).map(
    ([path, text]) => [path, text.replace(/\r\n/g, "\n")],
  ),
);

const INFO: InstallInfo = { exe: "C:\\Program Files\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\ProgramData\\Refab", version: "0.1.0" };
const TOKEN = "rfa.agt_01JD7X8K3M5N6P7Q8R9S0T1V2W.0123456789abcdef0123456789abcdef";
const ON: ClaudeStatus = { on: true, agent_id: "agt_local", synced: true, apps: [] };

beforeEach(() => {
  invoke.mockClear();
  takePress();
});
afterEach(cleanup);

/** A stand-in server for `GET`/`PUT /v1/agents/access`. */
function accessServer(start: "limited" | "full") {
  let level = start;
  const seen: WindowRequest[] = [];
  const api = (r: WindowRequest) => {
    seen.push(r);
    if (r.path === "/v1/agents/access" && r.method === "PUT") {
      level = (JSON.parse(r.body ?? "{}") as { access: "limited" | "full" }).access;
    }
    return Promise.resolve({ status: 200, body: JSON.stringify({ access: level }) });
  };
  return { api, seen };
}

describe("w10", () => {
  test("agent_access_switch_needs_a_press", async () => {
    const server = accessServer("full");
    const tray = fakeApi({ api: server.api });
    renderWith(tray, <AgentAccess />);
    const card = await screen.findByLabelText(ACCESS_WORDS.title, { selector: "section" });
    const full = within(card).getByRole("button", { name: "Full" });
    const limited = within(card).getByRole("button", { name: "Limited" });
    await waitFor(() => expect(full.getAttribute("aria-pressed")).toBe("true"));
    expect(card.textContent).toContain(ACCESS_WORDS.fullLine);
    expect(card.textContent).not.toContain(ACCESS_WORDS.limitedLine);
    // Opening the page only reads.
    expect(server.seen).toEqual([{ method: "GET", path: "/v1/agents/access" }]);

    // The chosen option sends nothing.
    fireEvent.click(full);
    expect(server.seen).toHaveLength(1);

    // The other option's press sends one PUT, and the line follows.
    fireEvent.click(limited);
    await waitFor(() => expect(limited.getAttribute("aria-pressed")).toBe("true"));
    expect(server.seen.slice(1)).toEqual([{ method: "PUT", path: "/v1/agents/access", body: JSON.stringify({ access: "limited" }) }]);
    expect(card.textContent).toContain(ACCESS_WORDS.limitedLine);
    expect(ACCESS_WORDS.limitedLine).toBe("Agents can look, design and prepare prints.");
    expect(ACCESS_WORDS.fullLine).toBe("Agents can also ask to print and control printers. You still approve every print.");

    // A refusal keeps the old value and says why.
    tray.api.mockImplementationOnce(() =>
      Promise.resolve({ status: 403, body: JSON.stringify({ error: { code: "human_only", message: "Only a person can do this." } }) }),
    );
    fireEvent.click(full);
    await screen.findByText("Only a person can do this.");
    expect(limited.getAttribute("aria-pressed")).toBe("true");

    // Through the real window API, the PUT needs a press; the GET does not.
    await expect(
      tauriApi.api({ method: "PUT", path: "/v1/agents/access", body: JSON.stringify({ access: "full" }) }),
    ).rejects.toMatchObject({ code: "not_user_activated" });
    await tauriApi.api({ method: "GET", path: "/v1/agents/access" });
    expect(invoke.mock.calls).toEqual([["api", { request: { method: "GET", path: "/v1/agents/access" } }]]);
    // Only the card sends the PUT, from its button's own press.
    const senders = Object.entries(SOURCES)
      .filter(([, text]) => text.includes('"/v1/agents/access"'))
      .map(([path]) => path.replace("../src/", ""));
    expect(senders).toEqual(["components/AgentAccess.tsx"]);
    expect(SOURCES["../src/components/AgentAccess.tsx"]).toContain("onPress(() => void choose(o.level))");
  });

  test("connect_another_app_shows_the_block_once", async () => {
    const grant: Grant = { agent_id: "agt_1", name: CONNECT_WORDS.name, last_used_at: null, revoked: false, suspended: false, kind: "mcp" };
    const copySecretText = vi.fn((_text: string) => Promise.resolve());
    const tray = fakeApi({
      grants: () => Promise.resolve([grant]),
      installInfo: () => Promise.resolve(INFO),
      createGrant: () => Promise.resolve({ grant, token: TOKEN }),
      copySecretText,
    });
    renderWith(tray, <Grants />);
    const connect = (await screen.findByRole("button", { name: "Connect another app" })) as HTMLButtonElement;
    await waitFor(() => expect(connect.disabled).toBe(false));
    fireEvent.click(connect);
    const block = await screen.findByLabelText("Paste this");
    expect(tray.createGrant).toHaveBeenCalledTimes(1);
    expect(tray.createGrant).toHaveBeenCalledWith("Another app");

    // Exactly the template, filled in.
    const text = block.textContent ?? "";
    expect(text).toBe(
      [
        "Claude Code: run this in a terminal.",
        `claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN=${TOKEN} refab -- "${INFO.exe}" mcp`,
        "",
        'Any other MCP client: add this under "mcpServers" in its settings.',
        "{",
        '  "mcpServers": {',
        '    "refab": {',
        '      "command": "C:\\\\Program Files\\\\Refab\\\\refab-api.exe",',
        '      "args": ["mcp"],',
        `      "env": {"REFAB_AGENT_TOKEN": "${TOKEN}"}`,
        "    }",
        "  }",
        "}",
      ].join("\n"),
    );
    expect(text).toBe(connectBlock({ exe: INFO.exe, port: INFO.port, token: TOKEN }));
    const json = JSON.parse(text.split("in its settings.\n")[1]!) as { mcpServers: { refab: unknown } };
    expect(json.mcpServers.refab).toEqual({ command: INFO.exe, args: ["mcp"], env: { REFAB_AGENT_TOKEN: TOKEN } });
    // Another port: both halves name it.
    const other = connectBlock({ exe: INFO.exe, port: 47200, token: TOKEN });
    expect(other).toContain(`--env REFAB_AGENT_TOKEN=${TOKEN} --env REFAB_LISTEN_ADDR=127.0.0.1:47200 refab -- `);
    expect(JSON.parse(other.split("in its settings.\n")[1]!).mcpServers.refab.env).toEqual({
      REFAB_AGENT_TOKEN: TOKEN,
      REFAB_LISTEN_ADDR: "127.0.0.1:47200",
    });

    screen.getByText(CONNECT_WORDS.once);
    screen.getByText(CONNECT_WORDS.footer);
    fireEvent.click(within(block.parentElement!).getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(copySecretText).toHaveBeenCalledWith(text));

    // Done drops the token: nothing on the page holds it again.
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByLabelText("Paste this")).toBeNull();
    expect(document.body.innerHTML).not.toContain(TOKEN);
    expect(screen.getByRole("button", { name: "Connect another app" })).toBeTruthy();
  });

  test("agents_list_has_no_scopes_or_set_up", async () => {
    const grants: Grant[] = [
      { agent_id: "agt_assistant", name: "Refab Assistant", last_used_at: null, revoked: false, suspended: false, kind: "assistant" },
      { agent_id: "agt_local", name: "Claude on this PC", last_used_at: new Date().toISOString(), revoked: false, suspended: false, kind: "mcp" },
    ];
    const server = accessServer("limited");
    const tray = fakeApi({
      api: server.api,
      grants: () => Promise.resolve(grants),
      installInfo: () => Promise.resolve(INFO),
      claudeOnThisPc: () => Promise.resolve(ON),
      printers: () => Promise.resolve([]),
    });
    renderWith(
      tray,
      <>
        <AgentAccess />
        <ClaudeOnThisPc />
        <Grants />
      </>,
    );
    await screen.findByText("Refab Assistant");
    await screen.findByText("Claude uses Refab with the agent access above.");
    const text = document.body.textContent ?? "";
    for (const gone of ["Scopes", "scopes", "All printers", "Chosen printers", "Set up", "New token", "Add to Claude Desktop", "Create agent token"]) {
      expect(text, gone).not.toContain(gone);
    }
    for (const name of ["Set up", "New token", "Add to Claude Desktop"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
    // No scope ticks or printer picks (Claude on this PC's switch is a `switch`).
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    expect(screen.queryAllByRole("radio")).toHaveLength(0);
    expect(tray.printers).not.toHaveBeenCalled();

    // No source calls the removed commands, and they are not press commands.
    for (const [path, src] of Object.entries(SOURCES)) {
      for (const gone of ["add_to_claude_desktop", "addToClaudeDesktop", "rotate_grant_token", "rotateGrantToken", "AddToClaudeDesktop"]) {
        expect(src, `${path}: ${gone}`).not.toContain(gone);
      }
    }
    expect(PRESS_COMMANDS).not.toContain("add_to_claude_desktop");
    expect(PRESS_COMMANDS).not.toContain("rotate_grant_token");
    // Phones & agents shows the access switch first, then Claude on this PC, then the agents.
    const page = SOURCES["../src/pages/Other.tsx"]!;
    const at = (s: string) => page.indexOf(s);
    expect(at("<AgentAccess />")).toBeGreaterThan(-1);
    expect(at("<AgentAccess />")).toBeLessThan(at("<ClaudeOnThisPc />"));
    expect(at("<ClaudeOnThisPc />")).toBeLessThan(at("<Grants />"));
  });
});
