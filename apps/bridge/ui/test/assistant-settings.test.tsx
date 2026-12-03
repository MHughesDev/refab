// M1-32: the Assistant's settings in the window's chat (app-socket.md
// "Settings", "Proposals", "Cards"; ADR-0038). The SettingsCard section
// `assistant` reads GET /v1/assistant and shows no key; Save and Check
// connection act only from a person's click, with its press; a proposal of
// `assistant.*` keys is saved with PATCH /v1/assistant/settings and its
// `proposal_id`, never with the install layer's route.

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const invoke = vi.fn((..._args: unknown[]): Promise<unknown> => Promise.reject({ code: "test", message: "unexpected" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

const { tauriApi } = await import("../src/api");
const { ApiContext, ServerContext } = await import("../src/context");
const { windowApi } = await import("../src/server");
const { SurfaceView } = await import("../src/assistant/cards");
const { SurfaceStore } = await import("../src/assistant/surfaces");
const { HUMAN_ONLY_FUNCTIONS, REFAB_CATALOG_ID } = await import("../src/assistant/catalog");

type WindowRequest = import("../src/api").WindowRequest;

afterEach(cleanup);

const PROPOSAL_ID = "spr_01JD7X8K3M5N6P7Q8R9S0T1V2W";

interface Server {
  settings: Record<string, unknown>;
  proposal: Record<string, unknown>;
  checkCode: string | null;
}

let srv: Server;

function fresh(): Server {
  return {
    settings: { provider: "anthropic", base_url: null, model: "claude-sonnet-5-5", monthly_cap_tokens: 5_000_000, retention_days: 365, version: 4 },
    proposal: {
      proposal_id: PROPOSAL_ID,
      scope: "install",
      id: "install",
      base_version: 4,
      items: [
        { key: "assistant.provider", now: "anthropic", proposed: "openai_compatible", class: "safety" },
        { key: "assistant.base_url", now: null, proposed: "http://127.0.0.1:11434/v1", class: "safety" },
        { key: "assistant.model", now: "claude-sonnet-5-5", proposed: "llama3.1:8b", class: "safety" },
      ],
      reason: "You asked to use the model on this PC.",
      by: { kind: "agent", id: "agt_01ASSISTANT", name: "Assistant" },
      state: "waiting",
      created_at: 1_900_000_000,
      closed_at: null,
    },
    checkCode: null,
  };
}

function doc() {
  return {
    settings: srv.settings,
    keys: { model_api_key: { set: true }, openai_compatible_api_key: { set: false, origin: null, matches: false } },
    usage: { month: "2026-12", used_tokens: 1_200_000, cap_tokens: 5_000_000, estimated: false },
    status: { available: true, provider: srv.settings.provider },
    check: null,
  };
}

function serverAnswer(r: WindowRequest) {
  const ok = (body: unknown) => ({ status: 200, body: JSON.stringify(body) });
  const p = `/v1/settings/proposals/${PROPOSAL_ID}`;
  if (r.method === "GET" && r.path === "/v1/assistant") return ok(doc());
  if (r.method === "PATCH" && r.path === "/v1/assistant/settings") {
    const { base_version, proposal_id, ...values } = JSON.parse(r.body ?? "{}") as Record<string, unknown>;
    if (base_version !== srv.settings.version) return { status: 409, body: JSON.stringify({ error: { code: "version_conflict", message: "The settings changed." } }) };
    if (proposal_id !== undefined) srv.proposal = { ...srv.proposal, state: "saved" };
    srv.settings = { ...srv.settings, ...values, version: (srv.settings.version as number) + 1 };
    return ok(doc());
  }
  if (r.method === "POST" && r.path === "/v1/assistant/check") {
    if (srv.checkCode) return { status: 409, body: JSON.stringify({ error: { code: srv.checkCode, message: "no" } }) };
    return ok({ outcome: "works", message: "Works. The model can use Refab's tools.", at: "2026-12-03T10:00:00Z", provider: srv.settings.provider, base_url: srv.settings.base_url, model: srv.settings.model });
  }
  if (r.method === "GET" && r.path === p) return ok({ proposal: srv.proposal });
  if (r.method === "POST" && r.path === `${p}/dismiss`) {
    srv.proposal = { ...srv.proposal, state: "dismissed" };
    return ok({ proposal: srv.proposal });
  }
  return { status: 404, body: JSON.stringify({ error: { code: "not_found", message: `${r.method} ${r.path}` } }) };
}

beforeEach(() => {
  srv = fresh();
  invoke.mockReset();
  invoke.mockImplementation((command: unknown, args: unknown) => {
    if (command === "api") return Promise.resolve(serverAnswer((args as { request: WindowRequest }).request));
    return Promise.resolve(null);
  });
});

function requests(): (WindowRequest & { activation?: unknown })[] {
  return invoke.mock.calls
    .filter(([command]) => command === "api")
    .map(([, args]) => ({ ...(args as { request: WindowRequest }).request, activation: (args as { activation?: unknown }).activation }));
}

/** Requests that act: anything but a GET. */
function acting() {
  return requests().filter((r) => r.method !== "GET");
}

function personClick(el: Element) {
  const event = new MouseEvent("click", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "isTrusted", { value: true });
  fireEvent(el, event);
}

function personSubmit(form: Element) {
  const event = new Event("submit", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "isTrusted", { value: true });
  fireEvent(form, event);
}

function show(props: Record<string, unknown>, opened: unknown[] = []) {
  const store = new SurfaceStore();
  const applied = store.apply({
    version: "1.0",
    createSurface: { surfaceId: "srf_1", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "SettingsCard", ...props }] },
  });
  expect(applied.ok).toBe(true);
  const server = windowApi(tauriApi);
  const sent: unknown[] = [];
  render(
    <ApiContext.Provider value={tauriApi}>
      <ServerContext.Provider value={server}>
        <SurfaceView surface={store.get("srf_1")!} act={(prop) => (sent.push(prop), Promise.resolve())} open={(place) => opened.push(place)} />
      </ServerContext.Provider>
    </ApiContext.Provider>,
  );
  return { sent };
}

describe("assistant settings card", () => {
  test("placed only with no ID", () => {
    for (const extra of [{ printerId: "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W" }, { proposalId: PROPOSAL_ID }]) {
      const store = new SurfaceStore();
      const applied = store.apply({
        version: "1.0",
        createSurface: { surfaceId: "srf_x", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "SettingsCard", section: "assistant", ...extra }] },
      });
      expect(applied.ok, JSON.stringify(extra)).toBe(false);
    }
  });

  test("check_connection_only_from_a_press", async () => {
    expect(HUMAN_ONLY_FUNCTIONS.has("checkAssistantConnection")).toBe(true);
    const { sent } = show({ section: "assistant" });
    const button = await screen.findByRole("button", { name: "Check connection" });
    // Shown: only the read.
    expect(requests().map((r) => `${r.method} ${r.path}`)).toEqual(["GET /v1/assistant"]);
    // A script's click: refused here, nothing sent.
    fireEvent.click(button);
    expect(await screen.findByText("This needs a click on its own button.")).toBeTruthy();
    expect(acting()).toEqual([]);
    // The person's click: one check, with its press.
    personClick(button);
    expect(await screen.findByText(/The model can use Refab's tools/)).toBeTruthy();
    expect(acting().map((r) => `${r.method} ${r.path}`)).toEqual(["POST /v1/assistant/check"]);
    expect(acting()[0]!.activation).toMatchObject({ trusted: true });
    // A check that does not run says why.
    srv.checkCode = "check_running";
    personClick(button);
    expect(await screen.findByText("A check is already running.")).toBeTruthy();
    expect(sent).toEqual([]);
    expect(invoke.mock.calls.some(([c]) => c === "assistant_send")).toBe(false);
  });

  test("the form shows no key, and Save sends only the changes from a click", async () => {
    const opened: unknown[] = [];
    show({ section: "assistant" }, opened);
    expect(await screen.findByText(/1\.2 M of 5 M tokens this month/)).toBeTruthy();
    expect(document.querySelector("input[type=password]")).toBeNull();
    const save = await screen.findByRole("button", { name: "Save" });
    expect((save as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "claude-opus-5-5" } });
    // A script's submit: refused.
    fireEvent.submit(save.closest("form")!);
    expect(await screen.findByText("This needs a click on its own button.")).toBeTruthy();
    expect(acting()).toEqual([]);
    personSubmit(save.closest("form")!);
    expect(await screen.findByText("Saved.")).toBeTruthy();
    expect(acting().map((r) => [r.method, r.path, JSON.parse(r.body ?? "{}")])).toEqual([
      ["PATCH", "/v1/assistant/settings", { base_version: 4, model: "claude-opus-5-5" }],
    ]);
    // The window takes one press per command: it asks for Check connection instead of running it.
    expect(screen.getByText(/check the connection/)).toBeTruthy();
    expect(opened).toEqual([]);
  });

  test("an Assistant proposal is saved with PATCH /v1/assistant/settings and its proposal_id", async () => {
    show({ section: "proposal", proposalId: PROPOSAL_ID });
    const model = (await screen.findByLabelText("Model, proposed")) as HTMLInputElement;
    expect(model.value).toBe("llama3.1:8b");
    fireEvent.change(model, { target: { value: "qwen2.5:7b" } });
    const save = screen.getByRole("button", { name: "Save" });
    fireEvent.click(save);
    expect(await screen.findByText("This needs a click on its own button.")).toBeTruthy();
    expect(acting()).toEqual([]);
    personClick(save);
    await waitFor(() => expect(screen.getByText("Saved")).toBeTruthy());
    expect(acting().map((r) => [r.method, r.path, JSON.parse(r.body ?? "{}")])).toEqual([
      [
        "PATCH",
        "/v1/assistant/settings",
        { base_version: 4, proposal_id: PROPOSAL_ID, provider: "openai_compatible", base_url: "http://127.0.0.1:11434/v1", model: "qwen2.5:7b" },
      ],
    ]);
    expect(acting().every((r) => r.path !== "/v1/settings/install")).toBe(true);
    // Saved: Check connection is offered for a next click.
    personClick(screen.getByRole("button", { name: "Check connection" }));
    await waitFor(() => expect(acting().map((r) => r.path)).toContain("/v1/assistant/check"));
  });

  test("a version conflict shows the values now; Not now dismisses", async () => {
    srv.settings = { ...srv.settings, version: 6, model: "claude-opus-5-5" };
    show({ section: "proposal", proposalId: PROPOSAL_ID });
    personClick(await screen.findByRole("button", { name: "Save" }));
    expect(await screen.findByText(/changed since/)).toBeTruthy();
    expect(screen.getByText("claude-opus-5-5")).toBeTruthy();
    personClick(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(acting().filter((r) => r.path === "/v1/assistant/settings")).toHaveLength(2));
    expect(JSON.parse(acting()[1]!.body ?? "{}")).toMatchObject({ base_version: 6, proposal_id: PROPOSAL_ID });
    cleanup();

    srv = fresh();
    invoke.mockClear();
    show({ section: "proposal", proposalId: PROPOSAL_ID });
    personClick(await screen.findByRole("button", { name: "Not now" }));
    await waitFor(() => expect(acting().map((r) => `${r.method} ${r.path}`)).toEqual([`POST /v1/settings/proposals/${PROPOSAL_ID}/dismiss`]));
  });
});
