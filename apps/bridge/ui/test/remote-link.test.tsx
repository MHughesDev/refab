// R-03 (ADR-0055; remote-link.md, "The Windows app" and "Security
// requirements"): Phones & agents' Reach from anywhere, its status line,
// each phone's Away from home (W-11), Disconnect, and Stop everything turning the
// link off. Human-only, tray-only: never reachable from the chat.

import { afterEach, describe, expect, test, vi } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { Phone, RemoteSwitchAnswer } from "../src/api";
import { PhoneList } from "../src/components/Phones";
import { REMOTE_WORDS, ReachFromAnywhere } from "../src/components/RemoteLink";
import { answer, setUp, world } from "./server";

const SOURCES = import.meta.glob("../src/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

afterEach(cleanup);

const OFF = { enabled: false, port: 47102, addresses: [], nat: "unknown", phones_connected: 0 };
const ON = { enabled: true, port: 47102, addresses: [{ kind: "ipv4", addr: "203.0.113.5:47102" }], nat: "cone", phones_connected: 0 };

const DECLINED =
  "The administrator prompt was declined, so Reach from anywhere stays off. Windows Firewall needs a rule that lets your paired phones in from other networks: turn the switch on again and allow the prompt.";

function phone(over: Partial<Phone> = {}): Phone {
  return { phone_id: "phn_1", name: "Pixel 8", paired_at: "2026-12-01T09:00:00Z", last_seen: null, link_key: true, ...over };
}

/** Reach from anywhere over a world whose link status changes with the switch. */
async function reach(start: unknown, setRemoteLink?: (enabled: boolean) => Promise<RemoteSwitchAnswer>, phones: Phone[] = []) {
  const w = world({ remoteLink: start });
  const s = await setUp(w, {
    phones: () => Promise.resolve(phones),
    setRemoteLink:
      setRemoteLink ??
      ((enabled) => {
        w.remoteLink = enabled ? ON : OFF;
        return Promise.resolve({ status: 200, body: JSON.stringify(w.remoteLink), note: null });
      }),
  });
  s.show(<ReachFromAnywhere />);
  const card = await screen.findByLabelText("Reach from anywhere", { selector: "section" });
  await waitFor(() => expect(within(card).getByTestId("remote-link-status")).toBeTruthy());
  const toggle = () => within(card).getByRole("switch", { name: "Reach from anywhere" }) as HTMLInputElement;
  const line = () => within(card).getByTestId("remote-link-status").textContent;
  return { ...s, w, card, toggle, line };
}

describe("reach from anywhere", () => {
  test("reach_switch_turns_on_after_saying_what_it_does", async () => {
    const s = await reach(OFF);
    expect(s.toggle().checked).toBe(false);
    expect(s.line()).toContain("Off");

    // The switch first says what it does and that Windows will ask; nothing is sent yet.
    fireEvent.click(s.toggle());
    const ask = within(s.card).getByRole("group", { name: "Turn on Reach from anywhere?" });
    expect(ask.textContent).toContain("Your paired phones can reach this PC from any network. Nothing else can.");
    expect(ask.textContent).toContain("administrator permission");
    expect(ask.textContent).toContain("Away from home for each phone");
    expect(s.tray.setRemoteLink).not.toHaveBeenCalled();

    // Cancel sends nothing.
    fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
    expect(s.tray.setRemoteLink).not.toHaveBeenCalled();

    // Turn on: one call, through the tray's own command, never `api`.
    fireEvent.click(s.toggle());
    fireEvent.click(within(s.card).getByRole("button", { name: "Turn on" }));
    await waitFor(() => expect(s.toggle().checked).toBe(true));
    expect(s.tray.setRemoteLink).toHaveBeenCalledTimes(1);
    expect(s.tray.setRemoteLink).toHaveBeenCalledWith(true);
    expect(s.line()).toContain("Phones connect by hole punching");
    expect(s.tray.api.mock.calls.some(([r]) => r.method !== "GET" && r.path.includes("remote-link"))).toBe(false);
  });

  test("reach_switch_turns_off_at_once_and_says_what_happened_to_the_rule", async () => {
    const s = await reach(ON, (enabled) => {
      s.w.remoteLink = enabled ? ON : OFF;
      return Promise.resolve({ status: 200, body: JSON.stringify(s.w.remoteLink), note: "Its Windows Firewall rule was not removed." });
    });
    expect(s.toggle().checked).toBe(true);
    fireEvent.click(s.toggle());
    await waitFor(() => expect(s.toggle().checked).toBe(false));
    expect(s.tray.setRemoteLink).toHaveBeenCalledWith(false);
    expect(within(s.card).queryByRole("group", { name: "Turn on Reach from anywhere?" })).toBeNull();
    expect(within(s.card).getByText("Its Windows Firewall rule was not removed.")).toBeTruthy();
  });

  test("reach_switch_declined_prompt_stays_off_and_says_why", async () => {
    const s = await reach(OFF, () => Promise.reject({ code: "firewall_declined", message: DECLINED }));
    fireEvent.click(s.toggle());
    fireEvent.click(within(s.card).getByRole("button", { name: "Turn on" }));
    expect(await within(s.card).findByText(DECLINED)).toBeTruthy();
    expect(s.toggle().checked).toBe(false);
    expect(s.line()).toContain("Off");
  });

  test("reach_status_line_in_plain_words", async () => {
    const cases: [unknown, string][] = [
      [{ ...ON, addresses: [...ON.addresses, { kind: "ipv6", addr: "[2001:db8::5]:47102" }] }, "Reachable directly (IPv6)"],
      [{ ...ON, addresses: [...ON.addresses, { kind: "mapped", addr: "203.0.113.5:47102" }] }, "Reachable through your router"],
      [ON, "Phones connect by hole punching"],
      [{ ...ON, nat: "symmetric" }, "Your network may block phones on mobile data (strict NAT and no IPv6)"],
      [{ ...ON, phones_connected: 2 }, "2 phones connected remotely now"],
    ];
    for (const [status, words] of cases) {
      const s = await reach(status);
      expect(s.line()).toContain(words);
      cleanup();
    }
  });

  test("reach_says_when_the_server_cannot_yet", async () => {
    const w = world();
    const s = await setUp(w, {
      api: (r) =>
        Promise.resolve(
          r.path === "/v1/remote-link"
            ? { status: 404, body: JSON.stringify({ error: { code: "not_found", message: "Not found." } }) }
            : answer(w, r),
        ),
    });
    s.show(<ReachFromAnywhere />);
    expect(await screen.findByText(REMOTE_WORDS.notHere)).toBeTruthy();
    expect(screen.queryByRole("switch")).toBeNull();
  });

  test("connected_phones_listed_with_disconnect", async () => {
    const list = [phone({ remote: true, connected_remotely: true }), phone({ phone_id: "phn_2", name: "Tablet", remote: true })];
    const s = await reach({ ...ON, phones_connected: 1 }, undefined, list);
    s.tray.disconnectRemotePhone.mockImplementation(() => Promise.resolve());
    const now = await within(s.card).findByLabelText("Connected remotely now");
    expect(within(now).queryByText("Tablet")).toBeNull();
    fireEvent.click(within(now).getByRole("button", { name: "Disconnect Pixel 8" }));
    await waitFor(() => expect(s.tray.disconnectRemotePhone).toHaveBeenCalledWith("phn_1"));
    expect(s.tray.disconnectRemotePhone).toHaveBeenCalledTimes(1);
  });

  test("stop_everything_shows_the_link_off", async () => {
    const s = await reach(OFF);
    s.live.frame = { ...s.live.frame!, killSwitch: { engaged: true } as never };
    cleanup();
    s.show(<ReachFromAnywhere />);
    expect(await screen.findByText(REMOTE_WORDS.stopped)).toBeTruthy();
  });
});

describe("phone rows", () => {
  test("phone_rows_show_remote_access_and_connected", async () => {
    vi.useRealTimers();
    const list: Phone[] = [
      phone({ remote: false }),
      phone({ phone_id: "phn_2", name: "Tablet", remote: false, remote_lapsed: true }),
      phone({ phone_id: "phn_3", name: "Old phone", link_key: false }),
      phone({ phone_id: "phn_4", name: "Work phone", remote: true, connected_remotely: true }),
    ];
    const s = await setUp(world(), { phones: () => Promise.resolve(list), setPhoneRemote: () => Promise.resolve() });
    s.show(<PhoneList />);
    await screen.findByText("Pixel 8");

    // Off by default; a click turns it on, through the tray's own command.
    const pixel = screen.getByRole("switch", { name: "Away from home for Pixel 8" }) as HTMLInputElement;
    expect(pixel.checked).toBe(false);
    expect(s.tray.setPhoneRemote).not.toHaveBeenCalled();
    fireEvent.click(pixel);
    await waitFor(() => expect(s.tray.setPhoneRemote).toHaveBeenCalledWith("phn_1", true));

    // Not connected for 30 days (W-11).
    expect(screen.getByText(REMOTE_WORDS.lapsed)).toBeTruthy();
    // No link key: no switch, and why.
    expect(screen.queryByRole("switch", { name: "Away from home for Old phone" })).toBeNull();
    expect(screen.getByText(REMOTE_WORDS.noKey)).toBeTruthy();
    // On and connected now; turning it off is one click.
    const work = screen.getByRole("switch", { name: "Away from home for Work phone" }) as HTMLInputElement;
    expect(work.checked).toBe(true);
    expect(screen.getByText(REMOTE_WORDS.connected)).toBeTruthy();
    fireEvent.click(work);
    await waitFor(() => expect(s.tray.setPhoneRemote).toHaveBeenCalledWith("phn_4", false));
  });
});

describe("human only", () => {
  test("remote_link_is_never_reachable_from_the_chat", () => {
    // Only the switch's own component, the client over the tray's command and
    // the command list name the commands that change the link or a phone's access.
    for (const name of ["setRemoteLink(", "setPhoneRemote(", "disconnectRemotePhone(", "switchRemoteLink("]) {
      const callers = Object.entries(SOURCES)
        .filter(([, text]) => text.includes(name))
        .map(([path]) => path)
        .filter((p) => !p.endsWith("/api.ts"));
      for (const c of callers) expect(["../src/components/RemoteLink.tsx", "../src/server.ts"], `${name} in ${c}`).toContain(c);
    }
    // Nothing of the Assistant (its page, its cards, the catalog) knows the link.
    for (const [path, text] of Object.entries(SOURCES)) {
      if (!path.startsWith("../src/assistant/") && !path.endsWith("/catalog.ts")) continue;
      expect(/remote.?link|RemoteLink|ReachFromAnywhere|PhoneRemote|disconnect_remote|set_phone_remote/i.test(text), path).toBe(false);
    }
  });
});
