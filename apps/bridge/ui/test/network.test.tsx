// M2-04: adding a network printer in the window. The API key goes only
// through `add_network_printer` (Rust puts it in the body), never through
// the `api` command; a typed address is checked by the bridge first.

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import type { FoundPrinter, ScanResponse } from "@refab/client";
import { AddPrinter, addable } from "../src/pages/AddPrinter";
import type { WindowAnswer, WindowRequest } from "../src/api";
import { DEVICE_ID, answer, profile, setUp, world } from "./server";

afterEach(cleanup);

const KEY = "moonraker-key-from-the-window";

function network(address: string, more: Partial<FoundPrinter> = {}): FoundPrinter {
  return {
    device_id: DEVICE_ID,
    transport: "network",
    address,
    discovery_key: `net:moonraker:${address}`,
    driver: "moonraker",
    name: "voron",
    model: null,
    added_printer_id: null,
    source: "mdns",
    needs_key: false,
    checked: true,
    ...more,
  } as FoundPrinter;
}

const ADDED: WindowAnswer = {
  status: 201,
  body: JSON.stringify({ printer: { printer_id: "prn_net", name: "voron", connection: { kind: "network", host: "192.168.1.50", port: 7125 } } }),
};

/** What the network printer reported: its hottest nozzle and bed, from the printer. */
const reported = (() => {
  const p = profile();
  return {
    ...p,
    printer_id: "prn_net",
    catalog_profile: null,
    values: { ...p.values, max_nozzle_c: { value: 280, source: "detected" }, max_bed_c: { value: 120, source: "detected" } },
    temperature_caps: { nozzle_c: null, bed_c: null },
  };
})();

async function open(found: FoundPrinter[], probe?: (r: WindowRequest) => WindowAnswer) {
  const sent: WindowRequest[] = [];
  const keyed: { request: string; key: string }[] = [];
  const env = await setUp(undefined, {
    api: (r) => {
      sent.push(r);
      if (r.path === "/v1/printers/probe" && probe) return Promise.resolve(probe(r));
      if (r.method === "POST" && r.path === "/v1/printers") return Promise.resolve(ADDED);
      if (r.path === "/v1/printers/prn_net/profile") return Promise.resolve({ status: 200, body: JSON.stringify({ profile: reported }) });
      if (r.path === "/v1/settings/printer/prn_net") return Promise.resolve({ status: 200, body: "{}" });
      return Promise.resolve(answer(world(), r));
    },
    addNetworkPrinter: (request, key) => {
      keyed.push({ request, key });
      return Promise.resolve(ADDED);
    },
  });
  const scan: Promise<ScanResponse> = Promise.resolve({ found });
  const done: [string, boolean][] = [];
  env.show(<AddPrinter scan={scan} onRescan={() => {}} onClose={() => {}} onDone={(id, edit) => done.push([id, edit])} />);
  return { sent, keyed, done };
}

describe("add a network printer", () => {
  test("network_key_goes_only_through_the_secret_command", async () => {
    const { sent, keyed } = await open([network("192.168.1.50:7125", { needs_key: true })]);
    fireEvent.click(await screen.findByRole("button", { name: /voron/ }));
    expect(screen.getByText("Needs its API key")).toBeTruthy();
    const add = screen.getByRole("button", { name: "Add printer" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    const field = screen.getByLabelText(/API key/) as HTMLInputElement;
    expect(field.type).toBe("password");
    fireEvent.change(field, { target: { value: KEY } });
    fireEvent.click(add);
    await waitFor(() => expect(keyed).toHaveLength(1));
    expect(keyed[0]!.key).toBe(KEY);
    const body = JSON.parse(keyed[0]!.request);
    expect(body).toEqual({
      device_id: DEVICE_ID,
      name: "voron",
      driver: "moonraker",
      connection: { kind: "network", host: "192.168.1.50", port: 7125 },
      discovery_key: "net:moonraker:192.168.1.50:7125",
    });
    // Nothing with the key went through the `api` command; the field is cleared.
    for (const r of sent) expect(JSON.stringify(r)).not.toContain(KEY);
    expect(await screen.findByRole("dialog", { name: "Is this right?" })).toBeTruthy();
    expect(document.body.textContent).not.toContain(KEY);

    // `Looks right` makes the reported hottest nozzle and bed the person's.
    await screen.findByText("280°");
    fireEvent.click(screen.getByRole("button", { name: "Looks right" }));
    await waitFor(() => expect(sent.some((r) => r.method === "PATCH")).toBe(true));
    const patch = sent.find((r) => r.method === "PATCH")!;
    expect(patch.path).toBe("/v1/settings/printer/prn_net");
    // Against the version of the profile shown (G-04).
    expect(JSON.parse(patch.body!)).toEqual({ set: { "machine.max_nozzle_c": 280, "machine.max_bed_c": 120 }, base_version: 3 });
  });

  test("typed_address_is_checked_then_added_without_a_key", async () => {
    const typed = network("192.168.1.60:7125", { discovery_key: "net:moonraker:typed", source: "typed", name: "ender-klipper" });
    const { sent, keyed } = await open([network("192.168.1.51:7125", { checked: false, name: "slow" })], () => ({
      status: 200,
      body: JSON.stringify({ found: typed }),
    }));
    // Unchecked: shown, not addable.
    const slow = (await screen.findByRole("button", { name: /slow/ })) as HTMLButtonElement;
    expect(slow.disabled).toBe(true);
    expect(slow.textContent).toContain("Type its address");

    fireEvent.click(screen.getByRole("button", { name: "Not listed?" }));
    const address = screen.getByLabelText(/Type the printer's address/);
    fireEvent.change(address, { target: { value: "http://192.168.1.60/" } });
    fireEvent.click(screen.getByRole("button", { name: "Check" }));
    expect(await screen.findByText(/Type the printer's address, like/, { selector: "p.error" })).toBeTruthy();
    expect(sent.filter((r) => r.path === "/v1/printers/probe")).toHaveLength(0);

    fireEvent.change(address, { target: { value: "192.168.1.60" } });
    fireEvent.click(screen.getByRole("button", { name: "Check" }));
    const row = await screen.findByRole("button", { name: /ender-klipper/ });
    const probe = sent.find((r) => r.path === "/v1/printers/probe")!;
    expect(JSON.parse(probe.body!)).toEqual({ device_id: DEVICE_ID, host: "192.168.1.60" });
    fireEvent.click(row);
    fireEvent.click(screen.getByRole("button", { name: "Add printer" }));
    await waitFor(() => expect(sent.some((r) => r.method === "POST" && r.path === "/v1/printers")).toBe(true));
    const added = JSON.parse(sent.find((r) => r.method === "POST" && r.path === "/v1/printers")!.body!);
    expect(added.connection).toEqual({ kind: "network", host: "192.168.1.60", port: 7125 });
    expect(added.access_code).toBeUndefined();
    expect(keyed).toHaveLength(0);
  });

  test("network entries need the PC's check", () => {
    expect(addable(network("192.168.1.50:7125"))).toBe(true);
    expect(addable(network("192.168.1.50:7125", { checked: false }))).toBe(false);
    expect(addable(network("192.168.1.50:7125", { added_printer_id: "prn_x" }))).toBe(false);
  });
});
