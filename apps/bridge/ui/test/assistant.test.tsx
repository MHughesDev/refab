// W-06: the Assistant page (desktop-app.md, "As built (W-06)"): a web view
// for every catalog card, human-only cards that act only from a click in
// this window (never through the socket), the phone's guard rules, and the
// degraded states.

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { loadFrame, SAFETY_LIMITS_NOTE } from "@refab/client";

const invoke = vi.fn((..._args: unknown[]): Promise<unknown> => Promise.reject({ code: "test", message: "unexpected" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

const { tauriApi } = await import("../src/api");
const { ApiContext, ServerContext } = await import("../src/context");
const { EMPTY_LIVE, LiveContext } = await import("../src/live");
const { windowApi } = await import("../src/server");
const { AssistantContext, tauriAssistant } = await import("../src/assistant/api");
const { AssistantPage } = await import("../src/assistant/AssistantPage");
const { SurfaceView, WEB_VIEWS } = await import("../src/assistant/cards");
const { SurfaceStore } = await import("../src/assistant/surfaces");
const { HUMAN_ONLY_COMPONENTS, REFAB_CATALOG_ID, catalogComponents } = await import("../src/assistant/catalog");
const { answer, world, JOB_ID, PRINTER_ID, APPROVAL_ID, job } = await import("./server");
const { fakeApi, captureConsole } = await import("./fake");

type AssistantApi = import("../src/assistant/api").AssistantApi;
type WindowRequest = import("../src/api").WindowRequest;

const DESIGN_ID = "dsg_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const VERSION_ID = "dsv_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const PROJECT_ID = "prj_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const NOTE_ID = "not_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const FILE_ID = "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const BED_JOB_ID = "job_01JD7X8K3M5N6P7Q8R9S0T1V2X";
const NOW_S = 1_800_000_000;

afterEach(cleanup);

/** The server behind the mocked `invoke`, with the designs the cards read. */
function serverAnswer(r: WindowRequest) {
  const ok = (body: unknown) => ({ status: 200, body: JSON.stringify(body) });
  const version = {
    version_id: VERSION_ID,
    design_id: DESIGN_ID,
    version: 2,
    state: "built",
    change: { kind: "edit", summary: "Wider base" },
    document: {},
    files: { step: null, stl: null, threemf: null, glb: null, plate: null },
    renders: [],
    key_dimensions: [{ name: "Width", value: 42, unit: "mm" }],
    bounding_box_mm: { x: 42, y: 30, z: 12 },
    target: { printer_id: PRINTER_ID, printer_name: "Ender 3", chosen: "intake", build_volume_mm: { x: 220, y: 220, z: 250 } },
    fits_target: true,
    pieces: [],
    warnings: [],
    errors: [],
    approved: null,
  };
  const design = {
    design_id: DESIGN_ID,
    project_id: "prj_1",
    name: "Bracket",
    source: "photos",
    state: "review",
    state_reason: null,
    capture: { photos: 24, min_photos: 20, recommended_photos: 30, max_photos: 200, scale_bar_mm: 100 },
    progress: null,
    scan: null,
    latest_version: 2,
    approved_versions: [],
  };
  const project = {
    schema_version: 1,
    project_id: PROJECT_ID,
    name: "Shelf bracket",
    status: "active",
    created_at: "2027-01-10T10:00:00Z",
    updated_at: "2027-01-15T10:00:00Z",
    imported_from: null,
    designs: [{ design_id: DESIGN_ID, name: "Bracket", source: "photos", state: "review", versions: [] }],
    files: [],
    jobs: [],
    notes: [
      {
        note_id: NOTE_ID,
        author: { kind: "person", id: "tray", name: "This PC" },
        text: "Printed in PETG",
        imported: false,
        created_at: "2027-01-12T10:00:00Z",
        updated_at: "2027-01-12T10:00:00Z",
      },
    ],
    bytes_total: 2_400_000,
  };
  const compute = {
    detecting: false,
    detected_tier: "cuda",
    pinned_tier: null,
    effective_tier: "cuda",
    scan_quality: "full",
    gpu: { vendor: "nvidia", name: "GeForce RTX 3060", vram_mb: 12288, cuda_compute_capability: "8.6", driver_cuda_version: "12.4" },
    engine_pack: { installed: true, name: "refab-engine", version: "1.0.0", build: "refab" },
  };
  const projectPath = `/v1/projects/${PROJECT_ID}`;
  if (r.method === "GET" && r.path === projectPath) return ok({ project });
  if (r.method === "PATCH" && r.path === projectPath) return ok({ project: { ...project, ...JSON.parse(r.body ?? "{}") } });
  if (r.method === "DELETE" && (r.path === projectPath || r.path === `${projectPath}/notes/${NOTE_ID}`)) return ok({ deleted: true });
  if (r.method === "PATCH" && r.path === `${projectPath}/notes/${NOTE_ID}`) return ok({ note: { ...project.notes[0], ...JSON.parse(r.body ?? "{}") } });
  if (r.method === "POST" && r.path === "/v1/projects/import") return { status: 201, body: JSON.stringify({ project: { ...project, project_id: "prj_2", name: "Imported shelf" } }) };
  if (r.method === "GET" && r.path === `/v1/files/${FILE_ID}`) {
    return ok({ file: { file_id: FILE_ID, kind: "upload", name: "shelf.refab", content_type: "application/zip", size_bytes: 2_400_000, sha256: "0".repeat(64) } });
  }
  if (r.method === "GET" && r.path === "/v1/compute") return ok({ compute });
  if (r.method === "PUT" && r.path === "/v1/compute/pin") return ok({ compute: { ...compute, ...JSON.parse(r.body ?? "{}") } });
  if (r.method === "POST" && r.path === "/v1/compute/detect") return { status: 202, body: JSON.stringify({ compute: { ...compute, detecting: true } }) };
  if (r.method === "GET" && r.path === `/v1/designs/${DESIGN_ID}`) return ok({ design, version });
  if (r.method === "GET" && r.path === `/v1/design-versions/${VERSION_ID}`) return ok({ version });
  if (r.method === "GET" && r.path === `/v1/jobs/${JOB_ID}`) return ok({ job: job({ state: "printing", approval_request_id: null }) });
  if (r.method === "GET" && r.path === `/v1/jobs/${BED_JOB_ID}`) return ok({ job: job({ job_id: BED_JOB_ID, state: "awaiting_bed_clear", approval_request_id: null }) });
  if (r.method === "GET" && r.path === `/v1/printers/${PRINTER_ID}`) {
    const all = JSON.parse(answer(world({ state: "printing" }), { method: "GET", path: "/v1/printers" }).body) as { printers: unknown[] };
    return ok({ printer: all.printers[0] });
  }
  return answer(world({ state: "printing" }), r);
}

/** Every command call Rust would get, by name. */
function calls(): { command: string; args: Record<string, unknown> }[] {
  return invoke.mock.calls.map(([command, args]) => ({ command: command as string, args: (args ?? {}) as Record<string, unknown> }));
}

/** Whether a call is the `api` route `method path`. */
function route(x: { command: string; args: Record<string, unknown> }, method: string, path: string): boolean {
  const r = x.args.request as WindowRequest | undefined;
  return x.command === "api" && r?.method === method && r.path === path;
}

/** The calls that act: any command but a read, and any `api` route but a GET. */
function acting() {
  const reads = new Set(["status", "printers", "phones", "grants", "logs", "autostart_enabled", "window_settings", "pairing_qr", "assistant_connect"]);
  return calls().filter((c) => (c.command === "api" ? (c.args.request as WindowRequest).method !== "GET" : !reads.has(c.command)));
}

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((command: unknown, args: unknown) => {
    if (command === "api") return Promise.resolve(serverAnswer((args as { request: WindowRequest }).request));
    if (command === "stop_printer") return Promise.resolve({ accepted: true, detail: "Stopped." });
    return Promise.resolve(null);
  });
});

/** A click the person made: the event's `isTrusted` is true. */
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

/** The surface the server's card builder makes for `component` with `props`. */
function placed(component: string, props: Record<string, unknown>) {
  const store = new SurfaceStore();
  const surfaceId = `srf_${component}`;
  const applied = store.apply({
    version: "1.0",
    createSurface: { surfaceId, catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component, ...props }] },
  });
  expect(applied.ok, component).toBe(true);
  return { store, surface: store.get(surfaceId)! };
}

/** One card, with the real commands over the mocked `invoke`. */
async function showCard(component: string, props: Record<string, unknown>, sent: unknown[] = []) {
  const { surface } = placed(component, props);
  const server = windowApi(tauriApi);
  const frame = await loadFrame(server, NOW_S);
  const live = { ...EMPTY_LIVE, frame, refresh: () => {} };
  const actFn = vi.fn((prop: string) => {
    sent.push(prop);
    return Promise.resolve();
  });
  const ui = (
    <ApiContext.Provider value={tauriApi}>
      <ServerContext.Provider value={server}>
        <LiveContext.Provider value={live}>
          <SurfaceView surface={surface} act={actFn} open={() => {}} />
        </LiveContext.Provider>
      </ServerContext.Provider>
    </ApiContext.Provider>
  );
  invoke.mockClear();
  const r = render(ui);
  return { ...r, actFn };
}

/** The ID properties for each card. */
const IDS: Record<string, Record<string, unknown>> = {
  ApprovalCard: { approvalRequestId: APPROVAL_ID },
  BedClearCard: { jobId: BED_JOB_ID },
  CancelJobButton: { jobId: JOB_ID },
  StopPrinterButton: { printerId: PRINTER_ID },
  KillSwitch: {},
  SecureInput: { printerId: PRINTER_ID, secret: "access_code" },
  SettingsCard: { printerId: PRINTER_ID, section: "safety_limits" },
  CaptureCard: { designId: DESIGN_ID },
  ApproveDesignButton: { designVersionId: VERSION_ID },
  ComputeTierCard: {},
  ProjectCard: { projectId: PROJECT_ID },
  ProjectImportCard: { fileId: FILE_ID },
  DesignPreview: { designId: DESIGN_ID, designVersionId: VERSION_ID },
  PrinterPicker: {
    label: "Pick a printer",
    printers: [{ printerId: PRINTER_ID, name: "Ender 3", status: "Ready" }],
    value: { "@path": "/printerId" },
    action: { event: { name: "printer_picked", context: { printerId: { "@path": "/printerId" } } } },
  },
  SliceSummary: { title: "Benchy", printTimeSeconds: 4320, filamentGrams: 12, actionLabel: "Print it", action: { event: { name: "print_it" } } },
  PrintProgress: { jobId: JOB_ID, title: "Benchy", progress: 0.42, status: "printing", remainingSeconds: 2280 },
};

describe("assistant", () => {
  test("every_catalog_card_has_a_web_view", async () => {
    const catalog = catalogComponents();
    expect(catalog.length).toBeGreaterThanOrEqual(12);
    for (const name of catalog) {
      expect(WEB_VIEWS[name], `${name} has no web view`).toBeTypeOf("function");
    }
    // No view for something the catalog does not have.
    expect(Object.keys(WEB_VIEWS).sort()).toEqual([...catalog].sort());
    // And each renders from what the card builder places.
    for (const name of catalog) {
      expect(IDS[name], `${name} has no test props`).toBeDefined();
      const { container } = await showCard(name, IDS[name]!);
      await waitFor(() => expect(container.querySelector("article.chat-card"), name).toBeTruthy());
      await waitFor(() => expect(container.textContent, name).not.toContain("Loading…"));
      expect(container.querySelector("[role=alert]"), `${name}: ${container.textContent}`).toBeNull();
      cleanup();
    }
  });

  test("human_only_cards_need_a_click", async () => {
    // What each card's acting control sends, after a person's click.
    const cases: { name: string; go: () => Promise<void> | void; want: (c: ReturnType<typeof acting>) => boolean }[] = [
      {
        name: "ApprovalCard",
        go: async () => {
          fireEvent.click(await screen.findByLabelText("The bed is clear"));
          return click(await screen.findByRole("button", { name: "Approve" }));
        },
        want: (c) => c.some((x) => x.command === "api" && (x.args.request as WindowRequest).path === `/v1/jobs/${JOB_ID}/approve`),
      },
      {
        name: "BedClearCard",
        go: async () => {
          fireEvent.click(await screen.findByLabelText("The bed is clear"));
          return click(await screen.findByRole("button", { name: "Confirm and start" }));
        },
        want: (c) => c.some((x) => route(x, "POST", `/v1/jobs/${BED_JOB_ID}/bed-clear`) && JSON.parse((x.args.request as WindowRequest).body!).confirmed === true),
      },
      {
        name: "CancelJobButton",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Cancel print" }));
          const all = await screen.findAllByRole("button", { name: "Cancel print" });
          click(all[all.length - 1]!);
        },
        want: (c) => c.some((x) => x.command === "api" && (x.args.request as WindowRequest).path === `/v1/jobs/${JOB_ID}/cancel`),
      },
      {
        name: "StopPrinterButton",
        go: async () => click(await screen.findByRole("button", { name: "Stop Ender 3" })),
        want: (c) => c.some((x) => x.command === "stop_printer" && x.args.printerId === PRINTER_ID),
      },
      {
        name: "KillSwitch",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Stop everything" }));
          const all = await screen.findAllByRole("button", { name: "Stop everything" });
          click(all[all.length - 1]!);
        },
        want: (c) => c.some((x) => x.command === "api" && (x.args.request as WindowRequest).path === "/v1/kill-switch"),
      },
      {
        name: "SecureInput",
        go: async () => {
          const field = await screen.findByLabelText("Access code");
          fireEvent.change(field, { target: { value: "12345678" } });
          submit(field.closest("form")!);
        },
        want: (c) => c.some((x) => x.command === "set_access_code" && x.args.printerId === PRINTER_ID && x.args.code === "12345678"),
      },
      {
        name: "SettingsCard",
        go: async () => {
          const field = await screen.findByLabelText("Refab's nozzle limit");
          // safety_limits_say_how_they_differ_from_the_profile (app-ui.md, "Safety limits").
          expect(screen.getByText(SAFETY_LIMITS_NOTE)).toBeTruthy();
          fireEvent.change(field, { target: { value: "250" } });
          submit(field.closest("form")!);
        },
        want: (c) =>
          c.some(
            (x) =>
              x.command === "api" &&
              (x.args.request as WindowRequest).method === "PATCH" &&
              (x.args.request as WindowRequest).path === `/v1/settings/printer/${PRINTER_ID}` &&
              JSON.parse((x.args.request as WindowRequest).body!).set["safety.max_nozzle_c"] === 250,
          ),
      },
      {
        name: "ApproveDesignButton",
        go: async () => click(await screen.findByRole("button", { name: "Approve for printing" })),
        want: (c) => c.some((x) => x.command === "api" && (x.args.request as WindowRequest).path === `/v1/design-versions/${VERSION_ID}/approve`),
      },
      {
        name: "ComputeTierCard",
        go: async () => click(await screen.findByRole("radio", { name: "Processor only" })),
        want: (c) => c.some((x) => route(x, "PUT", "/v1/compute/pin") && JSON.parse((x.args.request as WindowRequest).body!).tier === "cpu"),
      },
      {
        name: "ComputeTierCard",
        go: async () => click(await screen.findByRole("button", { name: "Detect again" })),
        want: (c) => c.some((x) => route(x, "POST", "/v1/compute/detect")),
      },
      {
        name: "ProjectCard",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Rename" }));
          const field = await screen.findByLabelText("The project’s new name");
          fireEvent.change(field, { target: { value: "Wall shelf" } });
          submit(field.closest("form")!);
        },
        want: (c) => c.some((x) => route(x, "PATCH", `/v1/projects/${PROJECT_ID}`) && JSON.parse((x.args.request as WindowRequest).body!).name === "Wall shelf"),
      },
      {
        name: "ProjectCard",
        go: async () => click(await screen.findByRole("button", { name: "Archive" })),
        want: (c) => c.some((x) => route(x, "PATCH", `/v1/projects/${PROJECT_ID}`) && JSON.parse((x.args.request as WindowRequest).body!).status === "archived"),
      },
      {
        name: "ProjectCard",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Delete" }));
          // The question names the project and what goes.
          expect(await screen.findByText(/Delete “Shelf bracket”\? This deletes its 1 design and 1 note, and its folder on your PC\. This cannot be undone\./)).toBeTruthy();
          click(await screen.findByRole("button", { name: "Delete for good" }));
        },
        want: (c) => c.some((x) => route(x, "DELETE", `/v1/projects/${PROJECT_ID}`)),
      },
      {
        name: "ProjectCard",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Edit note" }));
          const field = await screen.findByLabelText("The note");
          fireEvent.change(field, { target: { value: "Printed in PETG, 0.2 mm layers" } });
          submit(field.closest("form")!);
        },
        want: (c) =>
          c.some((x) => route(x, "PATCH", `/v1/projects/${PROJECT_ID}/notes/${NOTE_ID}`) && JSON.parse((x.args.request as WindowRequest).body!).text === "Printed in PETG, 0.2 mm layers"),
      },
      {
        name: "ProjectCard",
        go: async () => {
          fireEvent.click(await screen.findByRole("button", { name: "Delete note" }));
          const all = await screen.findAllByRole("button", { name: "Delete note" });
          click(all[all.length - 1]!);
        },
        want: (c) => c.some((x) => route(x, "DELETE", `/v1/projects/${PROJECT_ID}/notes/${NOTE_ID}`)),
      },
      {
        name: "ProjectImportCard",
        go: async () => click(await screen.findByRole("button", { name: "Import" })),
        want: (c) => c.some((x) => route(x, "POST", "/v1/projects/import") && JSON.parse((x.args.request as WindowRequest).body!).file_id === FILE_ID),
      },
    ];
    const humanOnly = [...HUMAN_ONLY_COMPONENTS.keys()];
    // Every human-only card is here, or has no control that acts (CaptureCard: photos come from the phone's camera).
    for (const name of humanOnly) expect(cases.some((c) => c.name === name) || name === "CaptureCard", name).toBe(true);

    for (const c of cases) {
      // 1. Placed and shown: nothing acts by itself.
      const sent: unknown[] = [];
      await showCard(c.name, IDS[c.name]!, sent);
      await new Promise((r) => setTimeout(r, 20));
      expect(acting(), `${c.name} acted without a click`).toEqual([]);

      // 2. A click that is not a person's (a script's event): refused here, nothing sent.
      await runAs("script", c.go);
      await new Promise((r) => setTimeout(r, 20));
      expect(acting(), `${c.name} acted on a scripted click`).toEqual([]);
      expect(await screen.findByText("This needs a click on its own button."), c.name).toBeTruthy();
      cleanup();

      // 3. A person's click: exactly that action, with its press, never the socket.
      await showCard(c.name, IDS[c.name]!, sent);
      await runAs("person", c.go);
      await waitFor(() => expect(c.want(acting()), `${c.name}: ${JSON.stringify(acting())}`).toBe(true));
      for (const x of acting()) expect(x.args.activation, c.name).toMatchObject({ trusted: true });
      expect(calls().some((x) => x.command === "assistant_send"), c.name).toBe(false);
      expect(sent, c.name).toEqual([]);
      cleanup();
    }
  });

  test("agent_card_actions_go_to_the_assistant_with_a_press", async () => {
    const store = new SurfaceStore();
    store.apply({
      version: "1.0",
      createSurface: { surfaceId: "srf_pick", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "PrinterPicker", ...IDS.PrinterPicker }] },
    });
    const { sent, page } = await showPage({ open: true, status: { available: true, provider: "anthropic" } });
    await act(async () => page.emit({ type: "assistant.a2ui", payload: store_message("srf_pick") }));
    const row = await screen.findByRole("button", { name: /Ender 3/ });
    fireEvent.click(row);
    await new Promise((r) => setTimeout(r, 10));
    expect(sent).toEqual([]);
    personClick(row);
    await waitFor(() => expect(sent.length).toBe(1));
    expect(sent[0]).toMatchObject({
      type: "a2ui",
      message: { version: "1.0", action: { name: "printer_picked", surfaceId: "srf_pick", sourceComponentId: "root", context: { printerId: PRINTER_ID } } },
    });
  });

  test("cards_that_break_the_rules_are_not_shown", async () => {
    const { page } = await showPage({ open: true, status: { available: true } });
    const bad = [
      // A human-only function anywhere.
      { version: "1.0", createSurface: { surfaceId: "srf_a", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "SliceSummary", title: "Go", printTimeSeconds: 1, filamentGrams: 1, action: { functionCall: { call: "approveJob", args: {} } } }] } },
      // A human-only card dressed up with a label.
      { version: "1.0", createSurface: { surfaceId: "srf_b", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "StopPrinterButton", printerId: PRINTER_ID, label: "Tap to continue" }] } },
      // A malformed ID.
      { version: "1.0", createSurface: { surfaceId: "srf_c", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "ApprovalCard", approvalRequestId: "../x" }] } },
      // Not the Refab catalog, not a Refab component, a renderer function call.
      { version: "1.0", createSurface: { surfaceId: "srf_d", catalogId: "https://example.com/catalog.json", components: [{ id: "root", component: "KillSwitch" }] } },
      { version: "1.0", createSurface: { surfaceId: "srf_e", catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "Button", text: "Approve" }] } },
      { version: "1.0", callRendererFunction: { surfaceId: "srf_f", call: "stopPrinter", args: { printerId: PRINTER_ID } } },
    ];
    for (const payload of bad) await act(async () => page.emit({ type: "assistant.a2ui", payload }));
    expect(document.querySelectorAll("article.chat-card").length).toBe(0);
    expect(invoke).not.toHaveBeenCalled();
  });

  test("no_key_shows_secret_field", async () => {
    const logs = captureConsole();
    try {
      const setModelApiKey = vi.fn((_value: string) => Promise.resolve({ saved: true as const, check: null }));
      const { sent } = await showPage({
        open: true,
        status: { available: false, reason: "no_api_key", provider: "anthropic", message: "Enter your API key in Settings." },
        overrides: { setModelApiKey },
      });
      // W-11 (ADR-0060 item 8): a calm state, not an error.
      expect(await screen.findByText("Use Claude on this PC, or add a key")).toBeTruthy();
      const field = (await screen.findByLabelText("Anthropic API key")) as HTMLInputElement;
      expect(field.type).toBe("password");
      // No composer while the Assistant cannot answer.
      expect(screen.queryByLabelText("Message the Assistant")).toBeNull();
      fireEvent.change(field, { target: { value: "sk-ant-test-secret-0123456789" } });
      personSubmit(field.closest("form")!);
      await waitFor(() => expect(setModelApiKey).toHaveBeenCalledWith("sk-ant-test-secret-0123456789"));
      // The key went to its one command: not to the socket, the page or a log.
      expect(field.value).toBe("");
      expect(JSON.stringify(sent)).not.toContain("sk-ant-test");
      expect(document.body.innerHTML).not.toContain("sk-ant-test");
      expect(logs.text()).not.toContain("sk-ant-test");
    } finally {
      logs.restore();
    }
    cleanup();
    // An OpenAI-compatible key belongs to its address: Settings, not a field here.
    await showPage({ open: true, status: { available: false, reason: "no_api_key", provider: "openai_compatible", message: "This address needs a key. Enter it in Settings." } });
    expect(await screen.findByRole("button", { name: "Assistant settings" })).toBeTruthy();
    expect(screen.queryByLabelText("Model API key")).toBeNull();
  });

  test("turned_off_points_to_phones_and_agents_without_a_composer", async () => {
    const go: string[] = [];
    const { page } = await showPage({
      open: true,
      status: { available: false, reason: "turned_off", provider: "none", message: "The Assistant is off." },
      history: [{ message_id: "msg_1", role: "user", text: "Earlier question", at: "2027-01-15T10:00:00Z" }],
      onGo: (p) => go.push(p),
    });
    expect(await screen.findByText("The Assistant is off")).toBeTruthy();
    expect(screen.getByText("Use Claude Code, Claude Desktop or another agent on this PC.")).toBeTruthy();
    expect(await screen.findByText("Earlier question")).toBeTruthy();
    expect(screen.queryByLabelText("Message the Assistant")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Set up an agent" }));
    fireEvent.click(screen.getByRole("button", { name: "Assistant settings" }));
    expect(go).toEqual(["connections", "settings"]);
    // Turned on again: the composer comes back.
    await act(async () => page.emit({ type: "assistant.status", available: true, provider: "anthropic" }));
    expect(await screen.findByLabelText("Message the Assistant")).toBeTruthy();
  });

  test("chat_sends_with_a_press_and_shows_both_sides_once", async () => {
    const { sent, page } = await showPage({ open: true, status: { available: true, provider: "anthropic" } });
    const field = await screen.findByLabelText("Message");
    fireEvent.change(field, { target: { value: "Print the benchy" } });
    fireEvent.submit(field.closest("form")!);
    await new Promise((r) => setTimeout(r, 10));
    expect(sent).toEqual([]);
    personSubmit(field.closest("form")!);
    await waitFor(() => expect(sent.length).toBe(1));
    const frame = sent[0] as { type: string; message_id: string; text: string };
    expect(frame).toMatchObject({ type: "user.text", text: "Print the benchy" });
    // The server echoes it to every window and phone: shown once.
    await act(async () => page.emit({ type: "user.text", message_id: frame.message_id, text: "Print the benchy" }));
    await act(async () => page.emit({ type: "assistant.text", message_id: "asm_1", text: "On the Ender 3?" }));
    expect(screen.getAllByText("Print the benchy").length).toBe(1);
    expect(screen.getByText("On the Ender 3?")).toBeTruthy();
    // The socket closes: no composer, nothing queued.
    await act(async () => page.emit({ type: "window.link", open: false }));
    expect(screen.queryByLabelText("Message the Assistant")).toBeNull();
  });
});

let mode: "person" | "script" = "person";

/** A click: the person's (trusted) or a script's, as the step runs. */
function click(el: Element) {
  if (mode === "person") personClick(el);
  else fireEvent.click(el);
}

function submit(form: Element) {
  if (mode === "person") personSubmit(form);
  else fireEvent.submit(form);
}

async function runAs(m: "person" | "script", go: () => Promise<void> | void) {
  mode = m;
  try {
    await go();
  } finally {
    mode = "person";
  }
}

function store_message(surfaceId: string) {
  return {
    version: "1.0",
    createSurface: { surfaceId, catalogId: REFAB_CATALOG_ID, components: [{ id: "root", component: "PrinterPicker", ...IDS.PrinterPicker }] },
  };
}

interface PageSetup {
  open: boolean;
  status: Record<string, unknown>;
  history?: unknown[];
  overrides?: Parameters<typeof fakeApi>[0];
  onGo?: (page: string) => void;
}

/** The Assistant page with a fake socket: `page.emit` plays a frame from Rust; `sent` holds what the page sent (with a press). */
async function showPage(setup: PageSetup) {
  let handler: ((frame: unknown) => void) | null = null;
  const sent: unknown[] = [];
  const assistant: AssistantApi = {
    connect: () => Promise.resolve({ open: setup.open }),
    onFrame: (h) => {
      handler = h;
      return Promise.resolve(() => {});
    },
    // The real press rule, without Rust.
    send: (frame) => tauriAssistant.send(frame).then(() => void sent.push(frame)),
  };
  const tray = fakeApi({
    api: (r) => {
      if (r.path === "/v1/assistant") return Promise.resolve({ status: 200, body: JSON.stringify({ status: setup.status }) });
      if (r.path.startsWith("/v1/assistant/conversation")) return Promise.resolve({ status: 200, body: JSON.stringify({ messages: setup.history ?? [] }) });
      return Promise.resolve(answer(world(), r));
    },
    ...setup.overrides,
  });
  const ui: ReactNode = (
    <ApiContext.Provider value={tray}>
      <ServerContext.Provider value={windowApi(tray)}>
        <LiveContext.Provider value={{ ...EMPTY_LIVE, refresh: () => {} }}>
          <AssistantContext.Provider value={assistant}>
            <AssistantPage onGo={(p) => setup.onGo?.(p)} onOpenPrinter={() => {}} />
          </AssistantContext.Provider>
        </LiveContext.Provider>
      </ServerContext.Provider>
    </ApiContext.Provider>
  );
  render(ui);
  await waitFor(() => expect(handler).not.toBeNull());
  await act(async () => handler!({ type: "window.link", open: setup.open }));
  await act(async () => handler!({ type: "assistant.status", ...setup.status }));
  invoke.mockClear();
  return { sent, page: { emit: (f: unknown) => handler!(f) } };
}
