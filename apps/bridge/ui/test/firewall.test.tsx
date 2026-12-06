// G-03 (ADR-0048): Home › This PC's firewall line and `Fix`, and the
// pairing panel's note when Windows Firewall keeps phones out.

import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { FirewallView } from "../src/api";
import { firewallLine, needsFix } from "../src/components/Firewall";
import { Home } from "../src/pages/Home";
import { ConnectionsPage } from "../src/pages/Other";
import { setUp } from "./server";

afterEach(cleanup);

function view(over: Partial<FirewallView> = {}): FirewallView {
  return {
    checked: true,
    phones: "in_place",
    workers: "in_place",
    can_fix: true,
    fixing: false,
    message: null,
    rules: [],
    ...over,
  };
}

/** Home with this firewall view in the tray's status. */
async function home(firewall: FirewallView, overrides: Parameters<typeof setUp>[1] = {}) {
  const s = await setUp(undefined, overrides);
  s.live.status = { ...s.live.status!, firewall };
  s.show(<Home onOpenPrinter={() => {}} />);
  const pc = await screen.findByLabelText("This PC");
  return { ...s, pc, line: within(pc).getByTestId("this-pc-firewall") };
}

describe("firewall", () => {
  test("this_pc_shows_the_firewall_line_and_fix", async () => {
    // In place: the line, no Fix.
    let s = await home(view());
    expect(s.line.textContent).toContain("Rules in place");
    expect(within(s.pc).queryByRole("button", { name: "Fix" })).toBeNull();
    cleanup();

    // The phones' rule missing: why, and Fix; Fix sends only on a click,
    // with the press, and the status is read again.
    s = await home(view({ phones: "missing" }), {
      fixFirewall: () => Promise.resolve(view({ message: "Refab's firewall rules are in place." })),
    });
    expect(s.line.textContent).toContain("phones can't connect");
    const fix = within(s.pc).getByRole("button", { name: "Fix" });
    expect(s.tray.fixFirewall).not.toHaveBeenCalled();
    fireEvent.click(fix);
    await waitFor(() => expect(s.tray.fixFirewall).toHaveBeenCalledTimes(1));
    expect(await within(s.pc).findByText("Refab's firewall rules are in place.")).toBeTruthy();
    expect(s.live.refresh).toHaveBeenCalled();
    cleanup();

    // Declined: the tray's words are shown, and nothing else is sent.
    s = await home(view({ workers: "missing", phones: "missing" }), {
      fixFirewall: () =>
        Promise.resolve(view({ workers: "missing", phones: "missing", message: "The administrator prompt was declined, so nothing changed." })),
    });
    expect(s.line.textContent).toContain("phones can't connect, and designs and scans are off");
    fireEvent.click(within(s.pc).getByRole("button", { name: "Fix" }));
    expect(await within(s.pc).findByText(/was declined/)).toBeTruthy();
    expect(s.tray.fixFirewall).toHaveBeenCalledTimes(1);
    cleanup();

    // A refusal shows in the tray's words.
    s = await home(view({ workers: "wrong" }), {
      fixFirewall: () => Promise.reject({ code: "fix_running", message: "The administrator prompt is already open." }),
    });
    expect(s.line.textContent).toContain("designs and scans are off");
    fireEvent.click(within(s.pc).getByRole("button", { name: "Fix" }));
    expect(await within(s.pc).findByText("The administrator prompt is already open.")).toBeTruthy();
    cleanup();

    // While the prompt is up: the button waits.
    s = await home(view({ phones: "missing", fixing: true }));
    expect(s.line.textContent).toContain("administrator prompt");
    expect((within(s.pc).getByRole("button", { name: "Fix" }) as HTMLButtonElement).disabled).toBe(true);
  });

  test("firewall_words_for_each_state", () => {
    expect(firewallLine(undefined)).toBe("Checking…");
    expect(firewallLine(view({ checked: false }))).toBe("Checking…");
    expect(firewallLine(view())).toBe("Rules in place");
    expect(firewallLine(view({ phones: "wrong" }))).toBe("Rule for phones missing: phones can't connect");
    expect(firewallLine(view({ workers: "missing" }))).toBe("Workers' rules missing: designs and scans are off");
    expect(firewallLine(view({ phones: "unchecked", workers: "unchecked", can_fix: false }))).toBe("Not checked on this system");
    expect(firewallLine(view({ phones: "unchecked", workers: "unchecked" }))).toBe("Could not be checked");
    // No Fix where it cannot run, or where nothing is missing.
    expect(needsFix(view({ phones: "missing", can_fix: false }))).toBe(false);
    expect(needsFix(view({ phones: "unchecked" }))).toBe(false);
    expect(needsFix(view({ phones: "missing" }))).toBe(true);
  });

  test("pairing_panel_says_why_phones_cannot_connect", async () => {
    const s = await setUp();
    s.live.status = { ...s.live.status!, firewall: view({ phones: "missing" }) };
    s.show(<ConnectionsPage />);
    const note = await screen.findByRole("note", { name: "Phones can't connect" });
    expect(note.textContent).toContain("Windows Firewall");
    expect(note.textContent).toContain("Private");
    expect(within(note).getByRole("button", { name: "Fix" })).toBeTruthy();
    cleanup();

    // In place: no note.
    const ok = await setUp();
    ok.show(<ConnectionsPage />);
    await screen.findByLabelText("Phones");
    expect(screen.queryByRole("note", { name: "Phones can't connect" })).toBeNull();
  });

  test("a_public_network_says_phones_cant_connect", async () => {
    // Every rule in place, but Windows calls the network Public.
    const s = await home(view({ public_network: true }));
    expect(s.line.textContent).toContain("Network is Public: phones can't connect");
    expect(s.line.textContent).not.toContain("Rules in place");
    expect(s.line.textContent).toContain("choose Private");
    // Fix can't change it.
    expect(within(s.pc).queryByRole("button", { name: "Fix" })).toBeNull();
    cleanup();
    expect(firewallLine(view({ public_network: true, workers: "missing" }))).toBe(
      "Network is Public: phones can't connect, and designs and scans are off",
    );
    // An older tray without the field: as before.
    expect(firewallLine(view())).toBe("Rules in place");

    // The pairing panel says the same.
    const c = await setUp();
    c.live.status = { ...c.live.status!, firewall: view({ public_network: true }) };
    c.show(<ConnectionsPage />);
    const note = await screen.findByRole("note", { name: "Phones can't connect" });
    expect(note.textContent).toContain("Public");
    expect(note.textContent).toContain("choose Private");
    expect(within(note).queryByRole("button", { name: "Fix" })).toBeNull();
  });
});
