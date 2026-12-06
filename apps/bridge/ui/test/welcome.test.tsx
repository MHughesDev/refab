// W-09 (ADR-0058; desktop-app.md, "First run"): Welcome to Refab, one
// screen. The QR code is there without a click; the away-from-home tick
// makes a new code; the printers the PC added are listed with Rename; a
// network printer is added with its key through the window's own secret
// command; the Claude apps are listed; the API key is optional; Done ends
// the first run; Home's Set up opens it again.

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import type { ClaudeStatus, Phone, PhoneAccess, QrView, TrayStatus, WindowAnswer, WindowRequest } from "../src/api";
import { ApiContext, ServerContext } from "../src/context";
import { EMPTY_LIVE, LiveContext, type Live } from "../src/live";
import { windowApi } from "../src/server";
import { CLAUDE_EVERY_MS, PHONES_EVERY_MS, WELCOME_WORDS, Welcome } from "../src/components/Welcome";
import { Home } from "../src/pages/Home";
import { AUTO_ADD, AutoAdd } from "../src/pages/Other";
import { fakeApi, type FakeApi } from "./fake";

afterEach(cleanup);

const DEVICE = "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const PRN_1 = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2A";
const PRN_2 = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2B";

function printer(printer_id: string, name: string, connection: unknown) {
  return {
    printer_id,
    device_id: DEVICE,
    name,
    driver: "marlin_usb",
    connection,
    discovery_key: null,
    state: { kind: "idle" },
    local_settings: null,
    telemetry: null,
  };
}

const VORON = {
  device_id: DEVICE,
  discovery_key: "moonraker:voron",
  transport: "network",
  driver: "moonraker",
  name: "Voron 2.4",
  model: null,
  address: "192.168.1.40:7125",
  source: "mdns",
  needs_key: true,
  checked: true,
  added_printer_id: null,
};

function access(over: Partial<PhoneAccess> = {}): PhoneAccess {
  return { on: true, address: "192.168.1.20:47101", choices: ["192.168.1.20", "10.0.0.5"], ...over };
}

function status(phone: PhoneAccess): TrayStatus {
  return {
    server: { state: "running", loopback: "127.0.0.1:8484", lan: phone.address, waiting_for_prints: null, starts: 1 },
    bridge: { paired: true, link: "connected", message: null },
    phone_access: phone,
    printing: false,
    update_waiting: null,
    version: "0.1.0",
    first_run: true,
  } as TrayStatus;
}

const CLAUDE: ClaudeStatus = {
  on: true,
  agent_id: "agt_local",
  synced: true,
  apps: [
    { app: "claude_code", file: "C:\\Users\\ada\\.claude.json", outcome: "connected", reason: null },
    { app: "claude_desktop", file: null, outcome: "not_found", reason: null },
  ],
};

function qr(n: number): QrView {
  return { svg: `<svg data-n="${n}"></svg>`, expires_at: new Date(Date.now() + 300_000).toISOString(), address: "192.168.1.20" };
}

function json(status: number, body: unknown): WindowAnswer {
  return { status, body: JSON.stringify(body) };
}

/** A tray and a server in memory. */
function setUp(opts: { phone?: PhoneAccess; claude?: ClaudeStatus; overrides?: Parameters<typeof fakeApi>[0] } = {}) {
  const printers = [printer(PRN_1, "Ender-3 V2 Neo", { kind: "usb", port: "COM3", baud: 115200 })];
  const seen: WindowRequest[] = [];
  let made = 0;
  const api = (r: WindowRequest): WindowAnswer => {
    seen.push(r);
    const path = r.path.split("?")[0];
    if (r.method === "GET" && path === "/v1/printers") return json(200, { printers });
    if (r.method === "PATCH" && path?.startsWith("/v1/printers/")) {
      const p = printers.find((x) => path.endsWith(x.printer_id))!;
      p.name = (JSON.parse(r.body ?? "{}") as { name: string }).name;
      return json(200, { printer: p });
    }
    if (r.method === "POST" && path === "/v1/printers/scan") return json(200, { found: [VORON] });
    if (r.method === "POST" && path === "/v1/printers") {
      const req = JSON.parse(r.body ?? "{}") as { name: string; connection: unknown };
      const p = printer(PRN_2, req.name, req.connection);
      printers.push(p);
      return json(201, { printer: p });
    }
    return json(404, { error: { code: "not_found", message: "Not found." } });
  };
  const tray = fakeApi({
    api: (r) => Promise.resolve(api(r)),
    pairingQr: () => Promise.resolve(qr(++made)),
    enablePhoneAccess: () => Promise.resolve({ restarting_now: true, message: "Turning phone access on: the server restarts now." }),
    claudeOnThisPc: () => Promise.resolve(opts.claude ?? CLAUDE),
    setModelApiKey: () => Promise.resolve({ saved: true as const, check: { outcome: "works" as const, message: "Claude answered and can use Refab's tools." } }),
    finishFirstRun: () => Promise.resolve(),
    addNetworkPrinter: (request) => {
      const req = JSON.parse(request) as { name: string; connection: unknown };
      const p = printer(PRN_2, req.name, req.connection);
      printers.push(p);
      return Promise.resolve(json(201, { printer: p }));
    },
    ...opts.overrides,
  });
  const server = windowApi(tray);
  const live: Live = { ...EMPTY_LIVE, status: status(opts.phone ?? access()), refresh: vi.fn() };
  const show = (ui: ReactNode) =>
    render(
      <ApiContext.Provider value={tray}>
        <ServerContext.Provider value={server}>
          <LiveContext.Provider value={live}>{ui}</LiveContext.Provider>
        </ServerContext.Provider>
      </ApiContext.Provider>,
    );
  return { tray, server, live, show, seen, printers };
}

async function screenOf(tray: FakeApi) {
  const page = await screen.findByLabelText(WELCOME_WORDS.title);
  await waitFor(() => expect(tray.pairingQr).toHaveBeenCalled());
  return page;
}

describe("welcome", () => {
  test("welcome_shows_the_qr_without_a_click", async () => {
    const { tray, show } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    // Asked with the tick on, by default: no click.
    expect(tray.pairingQr).toHaveBeenCalledWith(true);
    expect(await screen.findByAltText(/QR code/)).toBeTruthy();
    expect(screen.getByText("Phones connect to 192.168.1.20.")).toBeTruthy();
    const tick = screen.getByLabelText(WELCOME_WORDS.away) as HTMLInputElement;
    expect(tick.checked).toBe(true);
    expect(screen.getByText(WELCOME_WORDS.awayNote)).toBeTruthy();
  });

  // Seen in the 0.1.0 test: the phone paired and the screen did not change.
  test("welcome_shows_the_phone_once_it_pairs", async () => {
    let phones: Phone[] = [];
    const { tray, live, show } = setUp({ overrides: { phones: () => Promise.resolve(phones) } });
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    await waitFor(() => expect(tray.phones).toHaveBeenCalled());
    expect(screen.queryByRole("status")).toBeNull();
    phones = [{ phone_id: "ph_1", name: "Pixel 8", paired_at: new Date().toISOString(), last_seen: null } as Phone];
    const done = await screen.findByText(WELCOME_WORDS.paired("Pixel 8"), {}, { timeout: PHONES_EVERY_MS * 2 });
    expect(done.getAttribute("role")).toBe("status");
    expect(screen.queryByAltText(/QR code/)).toBeNull();
    expect(live.refresh).toHaveBeenCalled();
    // Another phone: a new code.
    const codes = tray.pairingQr.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: WELCOME_WORDS.pairAnother }));
    expect(await screen.findByAltText(/QR code/)).toBeTruthy();
    await waitFor(() => expect(tray.pairingQr.mock.calls.length).toBeGreaterThan(codes));
  }, 10_000);

  test("no_private_network_says_why_and_shows_no_code", async () => {
    const { tray, show } = setUp({ phone: access({ on: false, address: null, choices: [] }) });
    show(<Welcome onDone={() => {}} />);
    expect(await screen.findByText(WELCOME_WORDS.noNetwork)).toBeTruthy();
    expect(tray.pairingQr).not.toHaveBeenCalled();
  });

  test("away_from_home_tick_makes_a_new_code", async () => {
    const { tray, show } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    const calls = tray.pairingQr.mock.calls.length;
    fireEvent.click(screen.getByLabelText(WELCOME_WORDS.away));
    await waitFor(() => expect(tray.pairingQr.mock.calls.length).toBe(calls + 1));
    expect(tray.pairingQr).toHaveBeenLastCalledWith();
    fireEvent.click(screen.getByLabelText(WELCOME_WORDS.away));
    await waitFor(() => expect(tray.pairingQr).toHaveBeenLastCalledWith(true));
  });

  test("wrong_network_changes_the_address_with_a_press", async () => {
    const { tray, live, show } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    expect(screen.queryByRole("button", { name: "Use 10.0.0.5" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: WELCOME_WORDS.wrongNetwork }));
    fireEvent.click(screen.getByRole("button", { name: "Use 10.0.0.5" }));
    await waitFor(() => expect(tray.enablePhoneAccess).toHaveBeenCalledWith("10.0.0.5"));
    expect(await screen.findByText(/server restarts now/)).toBeTruthy();
    expect(live.refresh).toHaveBeenCalled();
  });

  test("added_printers_listed_with_rename", async () => {
    const { tray, show, seen } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    const list = await screen.findByLabelText("Printers added");
    expect(within(list).getByText("Added Ender-3 V2 Neo.")).toBeTruthy();
    expect(screen.getByText(WELCOME_WORDS.plugIn)).toBeTruthy();
    fireEvent.click(within(list).getByRole("button", { name: "Rename" }));
    const field = within(list).getByLabelText("New name for Ender-3 V2 Neo") as HTMLInputElement;
    fireEvent.change(field, { target: { value: "Big Ender" } });
    fireEvent.submit(field.closest("form")!);
    await waitFor(() => expect(seen.some((r) => r.method === "PATCH")).toBe(true));
    const patch = seen.find((r) => r.method === "PATCH")!;
    expect(patch.path).toBe(`/v1/printers/${PRN_1}`);
    expect(JSON.parse(patch.body!)).toEqual({ name: "Big Ender" });
  });

  test("network_printer_add_asks_for_its_key", async () => {
    const { tray, show, seen } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    // Nothing is scanned or added by itself.
    expect(seen.some((r) => r.method !== "GET")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: WELCOME_WORDS.lookForNetwork }));
    const found = await screen.findByLabelText("Network printers found");
    fireEvent.click(within(found).getByRole("button", { name: "Add" }));
    const form = within(found).getByRole("form", { name: "Add Voron 2.4" });
    const add = within(form).getByRole("button", { name: "Add" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    fireEvent.change(within(form).getByLabelText("Its API key"), { target: { value: "moonraker-key-123" } });
    fireEvent.submit(form);
    await waitFor(() => expect(tray.addNetworkPrinter).toHaveBeenCalled());
    const [request, key] = tray.addNetworkPrinter.mock.calls[0]!;
    expect(key).toBe("moonraker-key-123");
    expect(request).not.toContain("moonraker-key-123");
    expect(JSON.parse(request)).toMatchObject({ name: "Voron 2.4", driver: "moonraker" });
    // The key never went through the `api` command.
    expect(JSON.stringify(seen)).not.toContain("moonraker-key-123");
    await waitFor(() => expect(screen.queryByLabelText("Network printers found")?.textContent ?? "").not.toContain("Voron"));
  });

  test("claude_apps_listed", async () => {
    const { tray, show } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    expect(await screen.findByText("Claude Code: connected")).toBeTruthy();
    expect(screen.getByText("Claude Desktop: not found on this PC")).toBeTruthy();
    cleanup();
    const off = setUp({ claude: { on: false, agent_id: null, apps: [], synced: true } });
    off.show(<Welcome onDone={() => {}} />);
    expect(await screen.findByText(WELCOME_WORDS.claudeOff)).toBeTruthy();
  });

  // Seen on the first run: this screen opened before Refab's start-up sync
  // connected Claude, read the status once and said "off" for good.
  test("claude_status_is_read_again_until_synced", async () => {
    let now: ClaudeStatus = { on: false, agent_id: null, apps: [], synced: false };
    const { tray, show } = setUp({ overrides: { claudeOnThisPc: () => Promise.resolve(now) } });
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    expect(await screen.findByText(WELCOME_WORDS.claudeChecking)).toBeTruthy();
    expect(screen.queryByText(WELCOME_WORDS.claudeOff)).toBeNull();
    now = CLAUDE;
    expect(await screen.findByText("Claude Code: connected", {}, { timeout: CLAUDE_EVERY_MS * 2 })).toBeTruthy();
    expect(screen.queryByText(WELCOME_WORDS.claudeChecking)).toBeNull();
  }, 10_000);

  test("api_key_is_optional", async () => {
    const { tray, show } = setUp();
    show(<Welcome onDone={() => {}} />);
    await screenOf(tray);
    const field = screen.getByLabelText(WELCOME_WORDS.keyLabel) as HTMLInputElement;
    expect(field.type).toBe("password");
    expect(screen.getByText(WELCOME_WORDS.keyNote)).toBeTruthy();
    fireEvent.change(field, { target: { value: "sk-ant-test" } });
    fireEvent.submit(field.closest("form")!);
    await waitFor(() => expect(tray.setModelApiKey).toHaveBeenCalledWith("sk-ant-test"));
    // W-11: the save checks the connection at once.
    expect(await screen.findByText("Saved. Works. Claude answered and can use Refab's tools.")).toBeTruthy();
    expect(field.value).toBe("");
    fireEvent.click(screen.getByRole("button", { name: "Skip" }));
    expect(screen.queryByLabelText(WELCOME_WORDS.keyLabel)).toBeNull();
    expect(screen.getByText(/add a key later in Settings/)).toBeTruthy();
  });

  test("done_finishes_the_first_run", async () => {
    const { tray, show } = setUp();
    const done = vi.fn();
    show(<Welcome onDone={done} />);
    await screenOf(tray);
    const buttons = screen.getAllByRole("button", { name: WELCOME_WORDS.done });
    expect(buttons.length).toBe(2);
    fireEvent.click(buttons[0]!);
    await waitFor(() => expect(done).toHaveBeenCalled());
    expect(tray.finishFirstRun).toHaveBeenCalledTimes(1);
    // Done needs nothing else: no key, no printer, no phone.
    expect(tray.setModelApiKey).not.toHaveBeenCalled();
  });

  test("set_up_on_home_opens_it_again", async () => {
    const { show } = setUp();
    const setUpAgain = vi.fn();
    show(<Home onOpenPrinter={() => {}} onSetUp={setUpAgain} />);
    fireEvent.click(await screen.findByRole("button", { name: "Set up" }));
    expect(setUpAgain).toHaveBeenCalled();
  });

  test("settings_switch_adds_printers_by_themselves_or_not", async () => {
    let enabled = true;
    const calls: WindowRequest[] = [];
    const tray = fakeApi({
      api: (r) => {
        calls.push(r);
        if (r.method === "PUT") enabled = (JSON.parse(r.body!) as { enabled: boolean }).enabled;
        return Promise.resolve(json(200, { enabled }));
      },
    });
    render(
      <ApiContext.Provider value={tray}>
        <AutoAdd />
      </ApiContext.Provider>,
    );
    const toggle = (await screen.findByRole("switch", { name: AUTO_ADD })) as HTMLInputElement;
    await waitFor(() => expect(toggle.checked).toBe(true));
    fireEvent.click(toggle);
    await waitFor(() => expect(toggle.checked).toBe(false));
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["GET /v1/printers/auto-add", "PUT /v1/printers/auto-add"]);
  });
});
