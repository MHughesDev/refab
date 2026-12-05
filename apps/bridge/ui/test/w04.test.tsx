// W-04: Jobs, Activity, the agents' set-up text and Settings.

import { afterEach, describe, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { Grant, InstallInfo, WindowAnswer, WindowRequest } from "../src/api";
import { Grants } from "../src/components/Grants";
import { setupTexts, TOKEN_PLACEHOLDER } from "../src/components/AgentSetup";
import { usageLine, type AssistantDocument } from "@refab/client";
import { AssistantSettings, changeOf } from "../src/components/AssistantSettings";
import { ActivityPage, activityFilter } from "../src/pages/Activity";
import { JobsPage, filterJobs } from "../src/pages/Jobs";
import { SettingsPage } from "../src/pages/Other";

import { captureConsole, fakeApi, renderWith } from "./fake";
import { JOB_ID, PRINTER_ID, answer, job, setUp, world } from "./server";

afterEach(cleanup);

/** The window's own source, as text. */
const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const INFO: InstallInfo = { exe: "C:\\Program Files\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\ProgramData\\Refab", version: "0.1.0" };
const TOKEN = "rfa.agt_01JD7X8K3M5N6P7Q8R9S0T1V2W.0123456789abcdef0123456789abcdef";

/** What a person reads on the page: its text and its labels. */
function pageText(): string {
  const labels = Array.from(document.querySelectorAll("[aria-label],[title],[placeholder]")).flatMap((e) =>
    ["aria-label", "title", "placeholder"].map((a) => e.getAttribute(a) ?? ""),
  );
  return `${document.body.textContent ?? ""}\n${labels.join("\n")}`;
}

/** Every request the window sent through `api` that acts. */
function acts(calls: unknown[][]): string[] {
  return calls.map((c) => c[0] as WindowRequest).filter((r) => r.method !== "GET").map((r) => `${r.method} ${r.path}`);
}

describe("jobs", () => {
  test("print_a_file_creates_job_and_waits_for_approval", async () => {
    const printFile = vi.fn((_printerId: string) =>
      Promise.resolve({ job_id: JOB_ID, printer_id: PRINTER_ID, file_id: "fil_1", name: "Benchy", state: "awaiting_approval" }),
    );
    const { show, tray } = await setUp(world(), { printFile });
    show(<JobsPage />);
    const button = await screen.findByRole("button", { name: "Print a file" });
    // A script's call does nothing: the command needs the person's press.
    expect(printFile).not.toHaveBeenCalled();
    fireEvent.click(button);
    await screen.findByText("Benchy is waiting for your OK in Needs your OK.");
    expect(printFile).toHaveBeenCalledTimes(1);
    expect(printFile).toHaveBeenCalledWith(PRINTER_ID);
    // Nothing approved, denied, confirmed or changed through the gateway.
    expect(acts(tray.api.mock.calls)).toEqual([]);
    // The source has no path from Print a file to approve.
    const jobs = SOURCES["../src/pages/Jobs.tsx"];
    const printAFile = jobs.slice(jobs.indexOf("function PrintAFile"), jobs.indexOf("/** Why a job ended"));
    expect(printAFile).not.toMatch(/approve|bed_clear|bedClear/i);
  });

  test("print_again_uses_same_file_and_printer", async () => {
    const done = job({ state: "completed", approval_request_id: null, file_id: "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W", updated_at: "2027-01-15T11:00:00Z" });
    const printAgain = vi.fn((_jobId: string) =>
      Promise.resolve({ job_id: "job_2", printer_id: PRINTER_ID, file_id: "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W", name: "Benchy", state: "awaiting_approval" }),
    );
    const { show, tray } = await setUp(world({ jobs: [done] }), { printAgain });
    show(<JobsPage />);
    fireEvent.click(await screen.findByRole("button", { name: "Benchy" }));
    const again = await screen.findByRole("button", { name: "Print again" });
    fireEvent.click(again);
    await screen.findByText("Benchy is waiting for your OK in Needs your OK.");
    expect(printAgain).toHaveBeenCalledWith(JOB_ID);
    expect(acts(tray.api.mock.calls)).toEqual([]);
  });

  test("jobs_filter_search_and_show_no_ids", async () => {
    const jobs = [
      job(),
      job({ job_id: "job_b", name: "Bracket", state: "printing", approval_request_id: null }),
      job({ job_id: "job_c", name: "Clip", state: "queued", approval_request_id: null }),
      job({ job_id: "job_d", name: "Dial", state: "failed", approval_request_id: null }),
    ];
    expect(filterJobs(jobs as never, "waiting", "", "").map((j) => j.name)).toEqual(["Benchy"]);
    expect(filterJobs(jobs as never, "active", "", "").map((j) => j.name)).toEqual(["Bracket"]);
    expect(filterJobs(jobs as never, "queued", "", "").map((j) => j.name)).toEqual(["Clip"]);
    expect(filterJobs(jobs as never, "finished", "", "").map((j) => j.name)).toEqual(["Dial"]);
    expect(filterJobs(jobs as never, "all", "", "brack").map((j) => j.name)).toEqual(["Bracket"]);
    const { show } = await setUp(world({ jobs }));
    show(<JobsPage />);
    const table = await screen.findByRole("table", { name: "Jobs" });
    expect(within(table).getAllByRole("row")).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: /^Needs your OK/ }));
    expect(within(table).getAllByRole("row")).toHaveLength(2);
    const text = pageText();
    for (const banned of ["job_", "prn_", "apr_", "awaiting_approval", "printing ", "queued"]) expect(text).not.toContain(banned);
  });
});

describe("activity", () => {
  test("activity_shows_who_and_what_in_words_and_exports_csv", async () => {
    const exportActivity = vi.fn(() => Promise.resolve(12));
    const { show, tray } = await setUp(world(), { exportActivity });
    show(<ActivityPage />);
    await screen.findByText("Added a printer · Ender 3");
    expect(within(screen.getByRole("table", { name: "Activity" })).getByText("You")).toBeTruthy();
    expect(pageText()).not.toMatch(/act_|prn_|printer\.added/);
    fireEvent.change(screen.getByLabelText("Who"), { target: { value: "tray" } });
    await waitFor(() => expect(tray.api.mock.calls.some((c) => (c[0] as WindowRequest).path.includes("actor=tray"))).toBe(true));
    fireEvent.click(screen.getByRole("button", { name: "Export CSV…" }));
    await screen.findByText("Saved 12 entries.");
    expect(exportActivity).toHaveBeenCalledWith({ actor: "tray", printer_id: undefined, since: undefined, until: undefined });
    expect(activityFilter("", "", "2026-12-01", "2026-12-01").since).toMatch(/^2026-1[12]-\d\dT\d\d:00:00Z$/);
  });
});

describe("agents", () => {
  test("agent_setup_text_matches_spec", () => {
    const t = setupTexts({ exe: INFO.exe, port: 47100, token: TOKEN });
    expect(t.claudeCode).toBe(`claude mcp add --scope user --transport stdio --env REFAB_AGENT_TOKEN=${TOKEN} refab -- "${INFO.exe}" mcp`);
    expect(t.claudeCodeHttp).toBe(`claude mcp add --scope user --transport http refab http://127.0.0.1:47100/v1/mcp --header "Authorization: Bearer ${TOKEN}"`);
    const desktop = JSON.parse(t.claudeDesktop) as { mcpServers: { refab: { command: string; args: string[]; env: Record<string, string> } } };
    expect(desktop.mcpServers.refab).toEqual({ command: INFO.exe, args: ["mcp"], env: { REFAB_AGENT_TOKEN: TOKEN } });
    expect(t.claudeDesktop).toContain('"command": "C:\\\\Program Files\\\\Refab\\\\refab-api.exe"');
    expect(t.otherStdio).toBe(`Command: ${INFO.exe}\nArguments: mcp\nEnvironment: REFAB_AGENT_TOKEN=${TOKEN}`);
    expect(t.otherHttp).toBe(`URL: http://127.0.0.1:47100/v1/mcp\nHeader: Authorization: Bearer ${TOKEN}`);
    // Another port: every stdio block also sets REFAB_LISTEN_ADDR.
    const other = setupTexts({ exe: INFO.exe, port: 47200, token: TOKEN });
    expect(other.claudeCode).toContain(`--env REFAB_AGENT_TOKEN=${TOKEN} --env REFAB_LISTEN_ADDR=127.0.0.1:47200 refab --`);
    expect(JSON.parse(other.claudeDesktop).mcpServers.refab.env).toEqual({ REFAB_AGENT_TOKEN: TOKEN, REFAB_LISTEN_ADDR: "127.0.0.1:47200" });
    expect(other.claudeCodeHttp).toContain("http://127.0.0.1:47200/v1/mcp");
    // Without the token: the placeholder.
    expect(setupTexts({ exe: INFO.exe, port: 47100, token: null }).claudeCode).toContain(`REFAB_AGENT_TOKEN=${TOKEN_PLACEHOLDER} `);
  });

  test("agent_setup_text_shows_token_only_once", async () => {
    const console = captureConsole();
    try {
      const grant: Grant = { agent_id: "agt_1", name: "Claude Code", scopes: ["view"], printers: null, revoked: false, suspended: false, kind: "mcp" };
      const copySecretText = vi.fn((_text: string) => Promise.resolve());
      const api = fakeApi({
        grants: () => Promise.resolve([grant]),
        installInfo: () => Promise.resolve(INFO),
        createGrant: () => Promise.resolve({ grant, token: TOKEN }),
        rotateGrantToken: () => Promise.resolve(TOKEN.replace("0123", "9999")),
        copySecretText,
      });
      renderWith(api, <Grants />);
      fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Claude Code" } });
      fireEvent.click(screen.getByRole("button", { name: "Create agent token" }));
      // After Create: the set-up text holds the token.
      const block = await screen.findByLabelText("Command (stdio)");
      expect(block.textContent).toContain(TOKEN);
      fireEvent.click(within(block.parentElement!).getByRole("button", { name: "Copy" }));
      await waitFor(() => expect(copySecretText).toHaveBeenCalledTimes(1));
      expect(copySecretText.mock.calls[0][0]).toContain(TOKEN);
      // Once the token was shown and closed: the placeholder, and New token.
      fireEvent.click(screen.getByRole("button", { name: "I have copied it" }));
      expect(document.body.innerHTML).not.toContain(TOKEN);
      expect(screen.getByLabelText("Command (stdio)").textContent).toContain(TOKEN_PLACEHOLDER);
      expect(screen.getByText(/The token was shown once\. Make a new token to fill it in\./)).toBeTruthy();
      // Closing and opening the set-up again never brings it back.
      fireEvent.click(screen.getByRole("button", { name: "Set up" }));
      fireEvent.click(screen.getByRole("button", { name: "Set up" }));
      fireEvent.click(screen.getByRole("tab", { name: "Claude Desktop" }));
      expect(document.body.innerHTML).not.toContain(TOKEN);
      // Never logged, never on the clipboard by the web view.
      expect(console.text()).not.toContain(TOKEN);
    } finally {
      console.restore();
    }
  });
});

function overview(over: Partial<AssistantDocument["settings"]> = {}): AssistantDocument {
  return {
    settings: { provider: "anthropic", base_url: null, model: "claude-sonnet-5-5", monthly_cap_tokens: 5_000_000, retention_days: 30, version: 4, ...over },
    keys: { model_api_key: { set: true }, openai_compatible_api_key: { set: false, origin: null, matches: false } },
    usage: { month: "2026-12", used_tokens: 1_200_000, cap_tokens: 5_000_000, estimated: true },
    status: { available: true, provider: "anthropic" },
    check: null,
  };
}

describe("settings", () => {
  test("assistant_provider_change_needs_a_click", async () => {
    const seen: WindowRequest[] = [];
    let saved = overview();
    const respond = (r: WindowRequest): WindowAnswer => {
      seen.push(r);
      if (r.path === "/v1/assistant" && r.method === "GET") return { status: 200, body: JSON.stringify(saved) };
      if (r.path === "/v1/assistant/settings") {
        saved = overview({ ...JSON.parse(r.body ?? "{}"), version: 5 });
        return { status: 200, body: JSON.stringify(saved) };
      }
      return answer(world(), r);
    };
    const { show } = await setUp(world(), { api: (r) => Promise.resolve(respond(r)) });
    show(<AssistantSettings />);
    expect(await screen.findByText("about 1.2 M of 5 M tokens this month")).toBeTruthy();
    // Choosing a provider and typing change only the form.
    fireEvent.click(screen.getByLabelText(/^OpenAI-compatible/));
    fireEvent.change(screen.getByLabelText("Address"), { target: { value: "http://127.0.0.1:11434/v1" } });
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "qwen3" } });
    await act(async () => {});
    expect(seen.filter((r) => r.method !== "GET")).toEqual([]);
    // Save is a click with its own press: one PATCH, with the version seen.
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved.");
    const writes = seen.filter((r) => r.method !== "GET");
    expect(writes.map((r) => `${r.method} ${r.path}`)).toEqual(["PATCH /v1/assistant/settings"]);
    expect(JSON.parse(writes[0].body ?? "{}")).toEqual({
      provider: "openai_compatible",
      base_url: "http://127.0.0.1:11434/v1",
      model: "qwen3",
      base_version: 4,
    });
    // Check connection is not run by itself after the save: it is its own click.
    expect(seen.some((r) => r.path === "/v1/assistant/check")).toBe(false);
    // In the source, Save and Check connection run only from a press.
    const source = SOURCES["../src/components/AssistantSettings.tsx"];
    expect(source).toContain("onClick={onPress(() => void save())}");
    expect(source).toContain("onClick={onPress(() => void runCheck())}");
    expect(source).not.toMatch(/useEffect\([^)]*save/);
    expect(changeOf(overview().settings, { ...overview().settings, provider: "openai_compatible", base_url: "http://127.0.0.1:11434/v1", model: "qwen3" })).toEqual({
      provider: "openai_compatible",
      base_url: "http://127.0.0.1:11434/v1",
      model: "qwen3",
    });
    expect(usageLine({ month: "2026-12", used_tokens: 350_000, cap_tokens: 5_000_000, estimated: false })).toBe("350 k of 5 M tokens this month");
  });

  test("assistant_off_is_the_provider_none_with_the_shared_types", async () => {
    const seen: WindowRequest[] = [];
    let saved = overview();
    const respond = (r: WindowRequest): WindowAnswer => {
      seen.push(r);
      if (r.path === "/v1/assistant" && r.method === "GET") return { status: 200, body: JSON.stringify(saved) };
      if (r.path === "/v1/assistant/settings") {
        saved = overview({ ...JSON.parse(r.body ?? "{}"), version: 5 });
        return { status: 200, body: JSON.stringify(saved) };
      }
      return answer(world(), r);
    };
    const { show } = await setUp(world(), { api: (r) => Promise.resolve(respond(r)) });
    show(<AssistantSettings />);
    // Off is the spec's `none` (ADR-0038), as on the phone.
    fireEvent.click(await screen.findByLabelText(/^Off/));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("Saved.");
    const writes = seen.filter((r) => r.method !== "GET");
    expect(JSON.parse(writes[0].body ?? "{}")).toEqual({ provider: "none", base_version: 4 });
    expect(saved.settings.provider).toBe("none");
    // No Check connection under Off; the agents on this PC are offered instead.
    expect(screen.queryByRole("button", { name: "Check connection" })).toBeNull();
    expect(screen.getByText(/Use Claude Code, Claude Desktop or another agent on this PC/)).toBeTruthy();
    // The window keeps no Assistant types of its own, and no `"off"` provider.
    expect(SOURCES["../src/server.ts"]).not.toMatch(/interface Assistant|assistantOverview|saveAssistantSettings/);
    for (const [path, source] of Object.entries(SOURCES)) {
      expect(source, path).not.toMatch(/provider[^\n]{0,60}["']off["']/);
      expect(source, path).not.toMatch(/value:\s*["']off["']/);
    }
  });

  test("assistant_save_sends_one_change_with_its_version", async () => {
    const sent: WindowRequest[] = [];
    const tray = fakeApi({
      api: (r) => {
        if (r.method !== "GET") sent.push(r);
        const body = r.path === "/v1/assistant/settings" ? overview({ provider: "none", version: 5 }) : overview();
        return Promise.resolve({ status: 200, body: JSON.stringify(body) });
      },
    });
    const { windowApi } = await import("../src/server");
    const server = windowApi(tray);
    // The gateway's own press check is Rust's; here the window sends one PATCH with base_version.
    await server.changeAssistantSettings({ provider: "none", base_version: 4 });
    expect(sent).toHaveLength(1);
    expect(sent[0].method).toBe("PATCH");
    expect(JSON.parse(sent[0].body ?? "{}")).toEqual({ provider: "none", base_version: 4 });
  });

  test("settings_groups_are_listed_and_data_asks_before_restore", async () => {
    const restoreBackup = vi.fn(() => Promise.resolve({ created_at: "2026-12-01T10:00:00Z", app_version: "0.1.0", files: 3, bytes: 10 }));
    const { show } = await setUp(world(), { installInfo: () => Promise.resolve(INFO), restoreBackup, updateStatus: () => Promise.reject({ code: "x", message: "x" }) });
    show(<SettingsPage />);
    const nav = screen.getByRole("navigation", { name: "Settings groups" });
    expect(within(nav).getAllByRole("button").map((b) => b.textContent)).toEqual([
      // W-11 (ADR-0060 item 9): exactly these.
      "Agent access",
      "Assistant",
      "Printers",
      "Phones",
      "Slicer",
      "Scanning",
      "Updates",
      "Data",
      "About",
    ]);
    fireEvent.click(within(nav).getByRole("button", { name: "Data" }));
    expect(await screen.findByText(INFO.data_dir)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Restore…" }));
    expect(restoreBackup).not.toHaveBeenCalled();
    expect(screen.getByText(/Restore a back-up\? Everything here is replaced by it/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Keep what is here" }));
    expect(restoreBackup).not.toHaveBeenCalled();
  });

  test("about_shows_the_notices", async () => {
    const NOTICES = "Refab 0.1.0: third-party notices\n\nRust crates\n  serde 1.0.228: MIT OR Apache-2.0\n";
    const thirdPartyNotices = vi.fn(() => Promise.resolve({ text: NOTICES }));
    const { show } = await setUp(world(), { installInfo: () => Promise.resolve(INFO), thirdPartyNotices, updateStatus: () => Promise.reject({ code: "x", message: "x" }) });
    show(<SettingsPage start="about" />);
    expect(screen.getByText(/THIRD-PARTY-NOTICES\.txt, in the folder Refab is installed in/)).toBeTruthy();
    expect(thirdPartyNotices).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    const box = await screen.findByLabelText("Open-source licences");
    expect(box.tagName).toBe("PRE");
    expect(box.textContent).toBe(NOTICES);
    expect(box.querySelector("input,textarea,[contenteditable]")).toBeNull();
    // Hide, then Show again: read once.
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    expect(screen.queryByLabelText("Open-source licences")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect((await screen.findByLabelText("Open-source licences")).textContent).toBe(NOTICES);
    expect(thirdPartyNotices).toHaveBeenCalledTimes(1);
    expect(thirdPartyNotices.mock.calls[0]).toEqual([]);
  });

  test("about_says_where_the_notices_are_without_the_file", async () => {
    const missing = "The licence list is not in this build. Each release has it as THIRD-PARTY-NOTICES.txt.";
    const { show } = await setUp(world(), {
      installInfo: () => Promise.resolve(INFO),
      thirdPartyNotices: () => Promise.reject({ code: "not_found", message: missing }),
      updateStatus: () => Promise.reject({ code: "x", message: "x" }),
    });
    show(<SettingsPage start="about" />);
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(await screen.findByText(missing)).toBeTruthy();
    expect(screen.queryByLabelText("Open-source licences")).toBeNull();
  });
});
