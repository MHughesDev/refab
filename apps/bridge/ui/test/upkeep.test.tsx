// W-11 (ADR-0060; desktop-app.md, "Automatic upkeep" and "Settings"): the
// upkeep that happens by itself shows as status, Settings holds exactly the
// listed groups, the pairing code is remote by default, each phone row has
// `Away from home`, the Assistant's key comes first with a calm no-key
// state and a check on save, and `Looks right` confirms a printer's limits.
// Nothing here approves, starts, heats or moves anything.

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import type { EngineStatus, KeySaved, Phone, QrView, UpdateStatus, Upkeep, WindowAnswer, WindowRequest } from "../src/api";
import { ApiContext, ServerContext } from "../src/context";
import { windowApi } from "../src/server";
import { AssistantSettings, NO_KEY_WORDS } from "../src/components/AssistantSettings";
import { PhoneList, Phones } from "../src/components/Phones";
import { REMOTE_WORDS } from "../src/components/RemoteLink";
import { ScanEngine } from "../src/components/ScanEngine";
import { resetUpdateState, Updates } from "../src/components/Updates";
import { Welcome } from "../src/components/Welcome";
import { LOOKS_RIGHT_LINE } from "../src/pages/AddPrinter";
import { Home } from "../src/pages/Home";
import { backupLine, SettingsPage } from "../src/pages/Other";
import { fakeApi, renderWith, type FakeApi } from "./fake";
import { answer, NO_SLICER, ORCA, PRINTER_ID, profile, setUp, world } from "./server";

afterEach(() => {
  cleanup();
  resetUpdateState();
  vi.useRealTimers();
});

const json = (status: number, body: unknown): WindowAnswer => ({ status, body: JSON.stringify(body) });

const UPKEEP: Upkeep = { auto_update: true, backups: { auto: true, kept: 7, last_at: null, folder: "C:\\Refab\\backups" } };

function update(over: Partial<UpdateStatus> & Pick<UpdateStatus, "state">): UpdateStatus {
  return { version: "0.2.0", check_daily: true, auto_update: true, last_checked_ms: null, ...over } as UpdateStatus;
}

const RELEASE = { version: "0.3.0", notes: "", pub_date: null };

describe("upkeep", () => {
  test("settings_shows_only_the_listed_groups", async () => {
    const w = world();
    const { show } = await setUp(w, {
      api: (r) => Promise.resolve(r.path === "/v1/upkeep" ? json(200, UPKEEP) : answer(w, r)),
      installInfo: () => Promise.resolve({ version: "0.2.0", data_dir: "C:\\Refab", install_dir: "C:\\Program Files\\Refab" } as never),
      updateStatus: () => Promise.resolve(update({ state: "up_to_date" })),
      scanEngine: () => Promise.resolve({ offered: true, file: null, size: null, installed: null, update_offered: false, working: null, last: null }),
    });
    show(<SettingsPage onGo={() => {}} />);
    const nav = screen.getByRole("navigation", { name: "Settings groups" });
    const groups = within(nav).getAllByRole("button").map((b) => b.textContent);
    expect(groups).toEqual(["Agent access", "Assistant", "Printers", "Phones", "Slicer", "Scanning", "Updates", "Data", "About"]);
    // Agent access links to Phones & agents, where W-10's switch is.
    expect(screen.getByRole("button", { name: "Open Phones & agents" })).toBeTruthy();
    const gone = [
      /Start Refab with Windows/,
      /Keep Refab running/,
      /Appearance/,
      /Like Windows/,
      /Check for updates daily/,
      /Back up now/,
      /Install when idle/,
      /Kill switch/,
      /Pair the bridge/,
      /Add the scan engine/,
    ];
    for (const g of groups) {
      fireEvent.click(within(nav).getByRole("button", { name: g! }));
      await waitFor(() => expect(screen.getAllByRole("heading", { level: 2, name: g! }).length).toBeGreaterThan(0));
      for (const words of gone) expect(document.body.textContent ?? "", `${g}: ${words}`).not.toMatch(words);
    }
  });

  test("updates_is_a_status_line", async () => {
    for (const [s, line] of [
      [update({ state: "up_to_date" }), "Refab 0.2.0 · Up to date"],
      [update({ state: "waiting_for_idle", release: RELEASE, reason: "Ender 3 is in use." }), "Updating to 0.3.0 when the printers are idle"],
      [update({ state: "installing", release: RELEASE }), "Installing 0.3.0…"],
      [update({ state: "available", release: RELEASE, auto_update: false }), "Refab 0.2.0 · Updates are off"],
      [update({ state: "not_set_up" }), "Updates are not set up in this build."],
    ] as const) {
      resetUpdateState();
      const api = fakeApi({ updateStatus: () => Promise.resolve(s), checkForUpdates: () => Promise.resolve(update({ state: "up_to_date" })) });
      renderWith(api, <Updates />);
      expect((await screen.findByTestId("update-status")).textContent).toBe(line);
      // One press only: Check now. No install buttons, no daily switch.
      const buttons = screen.getAllByRole("button").map((b) => b.textContent);
      expect(buttons).toEqual(["Check now"]);
      expect(screen.queryByRole("checkbox")).toBeNull();
      cleanup();
    }
    // The reason it waits is its own line.
    resetUpdateState();
    renderWith(fakeApi({ updateStatus: () => Promise.resolve(update({ state: "waiting_for_idle", release: RELEASE, reason: "A print is waiting for your OK." })) }), <Updates />);
    expect(await screen.findByText("A print is waiting for your OK.")).toBeTruthy();
  });

  test("data_shows_daily_backups", async () => {
    const now = new Date(2026, 11, 5, 9, 0);
    expect(backupLine(UPKEEP, now)).toBe("Backed up every day. Not backed up yet.");
    const today = { ...UPKEEP, backups: { ...UPKEEP.backups, last_at: new Date(2026, 11, 5, 3, 12).toISOString() } };
    expect(backupLine(today, now)).toMatch(/^Backed up every day\. Last: today 0?3[:.]12.*\. The last 7 are kept in the backups folder\.$/);
    const yesterday = { ...UPKEEP, backups: { ...UPKEEP.backups, last_at: new Date(2026, 11, 4, 3, 12).toISOString() } };
    expect(backupLine(yesterday, now)).toMatch(/Last: yesterday /);
    expect(backupLine({ ...UPKEEP, backups: { ...UPKEEP.backups, auto: false } }, now)).toBe("Daily back-ups are off.");

    const w = world();
    const reads: string[] = [];
    const { show, tray } = await setUp(w, {
      api: (r) => {
        reads.push(`${r.method} ${r.path}`);
        return Promise.resolve(r.path === "/v1/upkeep" ? json(200, { ...UPKEEP, backups: { ...UPKEEP.backups, last_at: new Date().toISOString() } }) : answer(w, r));
      },
      installInfo: () => Promise.resolve({ version: "0.2.0", data_dir: "C:\\Refab", install_dir: "C:\\Program Files\\Refab" } as never),
    });
    show(<SettingsPage start="data" />);
    expect((await screen.findByTestId("backup-line")).textContent).toMatch(/^Backed up every day\. Last: (today|yesterday) /);
    expect(screen.queryByRole("button", { name: "Back up now" })).toBeNull();
    expect(screen.getByRole("button", { name: "Restore…" })).toBeTruthy();
    // Only reads: the stored switch has no control here.
    expect(reads.filter((r) => !r.startsWith("GET "))).toEqual([]);
    expect((tray as FakeApi).restoreBackup).not.toHaveBeenCalled();
  });

  test("scanning_shows_status_and_remove", async () => {
    const base: EngineStatus = { offered: true, file: "engine.zip", size: 1_503_238_553, installed: null, update_offered: false, working: null, last: null };
    renderWith(fakeApi({ scanEngine: () => Promise.resolve(base) }), <ScanEngine />);
    expect(await screen.findByText("Downloads by itself the first time you scan (1.4 GB).")).toBeTruthy();
    expect(screen.queryAllByRole("button")).toEqual([]);
    cleanup();

    const api = fakeApi({ scanEngine: () => Promise.resolve({ ...base, installed: { version: "1.0.0", from_this_build: true } }) });
    renderWith(api, <ScanEngine />);
    expect(await screen.findByText("Scan engine 1.0.0")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove the scan engine" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Add the scan engine" })).toBeNull();
    expect(api.removeScanEngine).not.toHaveBeenCalled();
  });

  test("slicer_shows_found_or_where_to_get_it", async () => {
    const none = await setUp(world({ slicer: NO_SLICER }));
    none.show(<SettingsPage start="slicer" />);
    expect((await screen.findByLabelText("Slicer found")).textContent).toBe(
      "No slicer found. Install OrcaSlicer from orcaslicer.com, then Refab finds it by itself.",
    );
    // A text address only: Refab never downloads or bundles a slicer.
    expect(document.querySelector("a[href]")).toBeNull();
    cleanup();

    const found = await setUp(world({ slicer: ORCA }));
    found.show(<SettingsPage start="slicer" />);
    expect((await screen.findByLabelText("Slicer found")).textContent).toContain("OrcaSlicer");
    expect(screen.getByRole("button", { name: "Find again" })).toBeTruthy();
  });

  test("pairing_from_phones_and_agents_is_remote_by_default", async () => {
    let made = 0;
    const qr = (): QrView => ({ svg: `<svg data-n="${++made}"></svg>`, expires_at: new Date(Date.now() + 300_000).toISOString(), address: "192.168.1.20" });
    const api = fakeApi({ pairingQr: () => Promise.resolve(qr()), phones: () => Promise.resolve([]) });
    renderWith(api, <Phones access={{ on: true, address: "192.168.1.20:8484", choices: ["192.168.1.20"] }} onChanged={() => {}} />);
    const tick = (await screen.findByLabelText("Also let this phone reach Refab away from home")) as HTMLInputElement;
    expect(tick.checked).toBe(true);
    await waitFor(() => expect(api.pairingQr).toHaveBeenCalledWith(true));
    // `New code` keeps the tick as shown.
    fireEvent.click(screen.getByRole("button", { name: "New code" }));
    await waitFor(() => expect(api.pairingQr).toHaveBeenCalledTimes(2));
    expect(api.pairingQr).toHaveBeenLastCalledWith(true);
    // Unticking makes a new code without it.
    fireEvent.click(tick);
    await waitFor(() => expect(api.pairingQr).toHaveBeenCalledTimes(3));
    expect(api.pairingQr).toHaveBeenLastCalledWith();
  });

  test("away_from_home_in_each_phone_row", async () => {
    const phone = (over: Partial<Phone>): Phone =>
      ({ phone_id: "phn_1", name: "Pixel 8", paired_at: "2026-12-01T10:00:00Z", last_seen: null, link_key: true, remote: true, ...over }) as Phone;
    const list = [phone({}), phone({ phone_id: "phn_2", name: "Pixel 8 (2)", remote: false, remote_lapsed: true })];
    const api = fakeApi({ phones: () => Promise.resolve(list), setPhoneRemote: () => Promise.resolve() });
    renderWith(api, <PhoneList />);
    const first = (await screen.findByRole("switch", { name: "Away from home for Pixel 8" })) as HTMLInputElement;
    expect(first.checked).toBe(true);
    const second = screen.getByRole("switch", { name: "Away from home for Pixel 8 (2)" }) as HTMLInputElement;
    expect(second.checked).toBe(false);
    expect(screen.getByText("Not connected for 30 days: turn it on again to use it away from home.")).toBeTruthy();
    expect(REMOTE_WORDS.lapsed).toBe("Not connected for 30 days: turn it on again to use it away from home.");
    // A person's click, through the tray's own command only.
    fireEvent.click(second);
    await waitFor(() => expect(api.setPhoneRemote).toHaveBeenCalledWith("phn_2", true));
    expect(api.api).not.toHaveBeenCalled();
  });
});

// --- The Assistant (ADR-0060 item 8) ---------------------------------------

function assistantDoc(keySet: boolean, provider = "anthropic") {
  return {
    settings: { provider, base_url: provider === "anthropic" ? null : "http://127.0.0.1:11434/v1", model: "claude-sonnet-5-5", monthly_cap_tokens: 5_000_000, retention_days: 365, version: 4 },
    keys: { model_api_key: { set: keySet }, openai_compatible_api_key: { set: false, origin: null, matches: false } },
    usage: { month: "2026-12", used_tokens: 0, cap_tokens: 5_000_000, estimated: false },
    status: keySet ? { available: true, provider } : { available: false, reason: "no_api_key", provider, message: "Enter your API key in Settings." },
    check: null,
  };
}

function showAssistant(doc: ReturnType<typeof assistantDoc>, overrides: Parameters<typeof fakeApi>[0] = {}) {
  const requests: WindowRequest[] = [];
  const tray = fakeApi({
    api: (r) => {
      requests.push(r);
      if (r.method === "GET" && r.path === "/v1/assistant") return Promise.resolve(json(200, doc));
      return Promise.resolve(json(404, { error: { code: "not_found", message: r.path } }));
    },
    ...overrides,
  });
  const server = windowApi(tray);
  const wrap = (ui: ReactNode) => (
    <ApiContext.Provider value={tray}>
      <ServerContext.Provider value={server}>{ui}</ServerContext.Provider>
    </ApiContext.Provider>
  );
  render(wrap(<AssistantSettings onSetUpAgent={() => {}} />));
  return { tray, requests };
}

describe("assistant", () => {
  test("assistant_without_key_is_calm", async () => {
    showAssistant(assistantDoc(false));
    expect(await screen.findByText(NO_KEY_WORDS.title)).toBeTruthy();
    expect(screen.getByText(NO_KEY_WORDS.line)).toBeTruthy();
    // Not an error: nothing in the warning colour, no alert.
    expect(document.querySelector(".error, [role=alert]")).toBeNull();
    // The key's field is open, first; `Set up an agent` is there too.
    expect((screen.getByLabelText("Anthropic API key") as HTMLInputElement).type).toBe("password");
    expect(screen.getByRole("button", { name: "Set up an agent" })).toBeTruthy();
  });

  test("saving_a_key_checks_at_once", async () => {
    const key = "sk-ant-api03-not-a-real-key";
    const saved: KeySaved = { saved: true, check: { outcome: "works", message: "Claude answered and can use Refab's tools." } };
    const setModelApiKey = vi.fn((_value: string) => Promise.resolve(saved));
    const { requests } = showAssistant(assistantDoc(false), { setModelApiKey });
    const field = (await screen.findByLabelText("Anthropic API key")) as HTMLInputElement;
    fireEvent.change(field, { target: { value: key } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    // One press, one command: Rust saves, then checks, and answers both.
    expect(await screen.findByText("Saved. Works. Claude answered and can use Refab's tools.")).toBeTruthy();
    expect(setModelApiKey).toHaveBeenCalledTimes(1);
    expect(setModelApiKey).toHaveBeenCalledWith(key);
    // The window sent no check of its own, and the key went nowhere else.
    expect(requests.filter((r) => r.method !== "GET")).toEqual([]);
    expect(JSON.stringify(requests)).not.toContain(key);
    expect(document.body.innerHTML).not.toContain(key);

    // A check that fails says so, under the saved key.
    cleanup();
    const refused: KeySaved = { saved: true, check: { outcome: "key_refused", message: "Anthropic refused the key." } };
    showAssistant(assistantDoc(false), { setModelApiKey: () => Promise.resolve(refused) });
    fireEvent.change(await screen.findByLabelText("Anthropic API key"), { target: { value: key } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    expect(await screen.findByText("Saved. Key refused. Anthropic refused the key.")).toBeTruthy();
  });

  test("assistant_advanced_is_collapsed", async () => {
    showAssistant(assistantDoc(true));
    const summary = await screen.findByText("Advanced");
    const details = summary.closest("details")!;
    expect(details.open).toBe(false);
    // Everything but the key is inside `Advanced`.
    for (const label of ["Model", "Monthly limit", "Keep chat for"]) expect(details.contains(screen.getByLabelText(label))).toBe(true);
    expect(details.contains(screen.getByRole("button", { name: "Check connection" }))).toBe(true);
    expect(details.contains(screen.getByRole("button", { name: "Save" }))).toBe(true);
    expect(details.contains(screen.getByText("API key"))).toBe(false);
    cleanup();
    // Open when the provider is not Anthropic.
    showAssistant(assistantDoc(true, "openai_compatible"));
    expect((await screen.findByText("Advanced")).closest("details")!.open).toBe(true);
  });
});

// --- Looks right (ADR-0060 item 7) ------------------------------------------

describe("looks right", () => {
  test("looks_right_on_welcome_and_printer_card", async () => {
    // A network printer added by itself: its limits are unknown until a
    // person confirms what it reported.
    const reported = profile();
    reported.catalog_profile = null;
    reported.values.max_nozzle_c = { value: 300, source: "detected" };
    reported.values.max_bed_c = { value: 120, source: "detected" };
    reported.temperature_caps = { nozzle_c: null, bed_c: null };
    const w = world({ profile: reported });
    const sent: WindowRequest[] = [];
    const s = await setUp(w, {
      api: (r) => {
        if (r.method !== "GET") sent.push(r);
        return Promise.resolve(answer(w, r));
      },
      pairingQr: () => Promise.reject({ code: "lan_off", message: "Turn phone access on first." }),
      claudeOnThisPc: () => Promise.reject({ code: "x", message: "x" }),
    });

    // The printer card on Home.
    s.show(<Home onOpenPrinter={() => {}} />);
    const card = await screen.findByRole("article", { name: "Ender 3" });
    await within(card).findByText(new RegExp(LOOKS_RIGHT_LINE.replace(".", "\\.")));
    expect(within(card).getByText(/hottest nozzle of 300° and bed of 120°/)).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(sent.length).toBe(1));
    expect(sent[0]!.method).toBe("PATCH");
    expect(sent[0]!.path).toBe(`/v1/settings/printer/${PRINTER_ID}`);
    expect(JSON.parse(sent[0]!.body!)).toEqual({ set: { "machine.max_nozzle_c": 300, "machine.max_bed_c": 120 }, base_version: 3 });
    cleanup();

    // The welcome screen's printer row.
    s.show(<Welcome onDone={() => {}} />);
    const added = await screen.findByRole("list", { name: "Printers added" });
    expect(await within(added).findByRole("button", { name: "Looks right" })).toBeTruthy();
    cleanup();

    // Confirmed limits: no button.
    w.profile = profile();
    s.show(<Home onOpenPrinter={() => {}} />);
    await screen.findByRole("article", { name: "Ender 3" });
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByRole("button", { name: "Looks right" })).toBeNull();
    // Only the one settings change was ever sent: nothing moved, heated or started.
    expect(sent.map((r) => `${r.method} ${r.path}`)).toEqual([`PATCH /v1/settings/printer/${PRINTER_ID}`]);
  });

  /** A USB Marlin printer added by itself: its model, no maximums, no limits yet. */
  function marlin(machineType: string | null) {
    const p = profile();
    p.catalog_profile = null;
    p.values.build_volume_mm = { value: null, source: null };
    p.values.nozzle_diameter_mm = { value: null, source: null };
    p.values.leveling = { value: "abl", source: "detected" };
    p.values.machine_type = machineType ? { value: machineType, source: "detected" } : { value: null, source: null };
    p.values.firmware = { value: "Marlin V1.1.8C", source: "detected" };
    p.values.max_nozzle_c = { value: null, source: null };
    p.values.max_bed_c = { value: null, source: null };
    p.temperature_caps = { nozzle_c: null, bed_c: null };
    return p;
  }

  test("looks_right_for_a_marlin_printer_saves_the_catalog_match", async () => {
    const w = world({ profile: marlin("Ender-3 V2 Neo") });
    const sent: WindowRequest[] = [];
    const opened: unknown[] = [];
    const s = await setUp(w, {
      api: (r) => {
        if (r.method !== "GET") sent.push(r);
        return Promise.resolve(answer(w, r));
      },
      pairingQr: () => Promise.reject({ code: "lan_off", message: "Turn phone access on first." }),
      claudeOnThisPc: () => Promise.reject({ code: "x", message: "x" }),
    });

    // The welcome screen's row: the Ender 3 V2's limits, and a button that works.
    s.show(<Welcome onDone={() => {}} onOpenPrinter={(...a) => opened.push(a)} />);
    const added = await screen.findByRole("list", { name: "Printers added" });
    await within(added).findByText(/Usual for a Creality Ender 3 V2: hottest nozzle 255°, bed 100°\./);
    const button = within(added).getByRole("button", { name: "Looks right" }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(sent.length).toBe(1));
    expect(sent[0]!.method).toBe("PATCH");
    expect(sent[0]!.path).toBe(`/v1/settings/printer/${PRINTER_ID}`);
    const body = JSON.parse(sent[0]!.body!);
    // One settings change against the version shown, its caps included.
    expect(body.base_version).toBe(3);
    expect(body.set["machine.max_nozzle_c"]).toBe(255);
    expect(body.set["machine.max_bed_c"]).toBe(100);
    expect(JSON.stringify(body)).toContain("creality_ender_3_v2");
    expect(opened).toEqual([]);
    // Only that change: nothing moved, heated or started.
    expect(sent.map((r) => `${r.method} ${r.path}`)).toEqual([`PATCH /v1/settings/printer/${PRINTER_ID}`]);
  });

  test("looks_right_without_a_match_opens_the_printer", async () => {
    // No model reported; the printer's name ("Ender 3", a person's) never picks a profile.
    const w = world({ profile: marlin(null) });
    const sent: WindowRequest[] = [];
    const opened: unknown[] = [];
    const s = await setUp(w, {
      api: (r) => {
        if (r.method !== "GET") sent.push(r);
        return Promise.resolve(answer(w, r));
      },
      pairingQr: () => Promise.reject({ code: "lan_off", message: "Turn phone access on first." }),
      claudeOnThisPc: () => Promise.reject({ code: "x", message: "x" }),
    });
    s.show(<Welcome onDone={() => {}} onOpenPrinter={(...a) => opened.push(a)} />);
    const added = await screen.findByRole("list", { name: "Printers added" });
    const button = (await within(added).findByRole("button", { name: "Looks right" })) as HTMLButtonElement;
    expect(within(added).queryByText(/Usual for/)).toBeNull();
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(opened).toEqual([[PRINTER_ID, true]]));
    cleanup();

    // The printer card on Home: the same, with the form open (never the page alone).
    s.show(<Home onOpenPrinter={(...a) => opened.push(a)} />);
    const card = await screen.findByRole("article", { name: "Ender 3" });
    fireEvent.click(await within(card).findByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(opened).toEqual([[PRINTER_ID, true], [PRINTER_ID, true]]));
    expect(sent).toEqual([]);
  });
});
