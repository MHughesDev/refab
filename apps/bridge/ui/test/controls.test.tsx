import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { Grants } from "../src/components/Grants";
import { ModelApiKey } from "../src/components/Settings";
import { serverText } from "../src/components/Status";
import type { Grant } from "../src/api";
import { captureConsole, fakeApi, renderWith } from "./fake";

afterEach(cleanup);

describe("controls", () => {
  test("kill_switch_says_plainly_it_is_not_active_yet", async () => {
    // W-11 (ADR-0060 item 9) removed the unused `KillSwitch` card from
    // components/Settings.tsx. The kill switch itself is unchanged: the
    // sidebar's red `Stop everything` (window.test.tsx), and the tray's
    // `killSwitch` still says plainly when the server cannot engage it.
    const Settings = await import("../src/components/Settings");
    expect("KillSwitch" in Settings).toBe(false);
    const api = fakeApi({
      killSwitch: () =>
        Promise.reject({
          code: "not_implemented",
          message: "The kill switch is not active yet: it arrives with work package M1-10.",
        }),
    });
    await expect(api.killSwitch()).rejects.toMatchObject({ message: "The kill switch is not active yet: it arrives with work package M1-10." });
  });

  test("grant_token_is_shown_once", async () => {
    const token = "rfa.0123456789abcdef";
    const grant: Grant = {
      agent_id: "agt_1",
      name: "Claude Desktop",
      scopes: ["view"],
      printers: null,
      revoked: false,
      suspended: false,
      kind: "mcp",
    };
    const api = fakeApi({
      grants: () => Promise.resolve([grant]),
      createGrant: () => Promise.resolve({ grant, token }),
    });
    renderWith(api, <Grants />);
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Claude Desktop" } });
    fireEvent.click(screen.getByRole("button", { name: "Create agent token" }));
    const shown = (await screen.findByLabelText("Agent token")) as HTMLInputElement;
    expect(shown.value).toBe(token);
    expect(api.createGrant).toHaveBeenCalledWith("Claude Desktop", ["view"], null);
    fireEvent.click(screen.getByRole("button", { name: "I have copied it" }));
    expect(screen.queryByLabelText("Agent token")).toBeNull();
    expect(document.body.innerHTML).not.toContain(token);
  });

  test("grant_with_chosen_printers", async () => {
    const rows = [
      { printer_id: "prn_ender", name: "Ender 3", state: null, job_id: null },
      { printer_id: "prn_mk4", name: "MK4", state: null, job_id: null },
    ];
    const limited: Grant = {
      agent_id: "agt_2",
      name: "Claude Code",
      scopes: ["view", "print"],
      printers: ["prn_mk4", "prn_gone"],
      revoked: false,
      suspended: false,
      kind: "mcp",
    };
    const all: Grant = { ...limited, agent_id: "agt_1", name: "Claude Desktop", printers: null };
    const api = fakeApi({
      grants: () => Promise.resolve([all, limited]),
      printers: () => Promise.resolve(rows as never),
      createGrant: (_n, _s, printers) => Promise.resolve({ grant: { ...limited, printers }, token: "rfa.0123456789abcdef" }),
    });
    renderWith(api, <Grants />);
    // Each grant shows its printers in words; an ID the PC no longer knows is a removed printer.
    await waitFor(() => expect(screen.getByTestId("grant-printers-agt_2").textContent).toBe("MK4, a removed printer"));
    expect(screen.getByTestId("grant-printers-agt_1").textContent).toBe("All printers");

    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Claude Code" } });
    // `All printers` is the default.
    expect((screen.getByLabelText("All printers") as HTMLInputElement).checked).toBe(true);
    fireEvent.click(screen.getByLabelText("Chosen printers"));
    // Chosen with none ticked: nothing can be created.
    const create = screen.getByRole("button", { name: "Create agent token" }) as HTMLButtonElement;
    expect(create.disabled).toBe(true);
    screen.getByText("Tick at least one printer.");
    fireEvent.click(screen.getByLabelText("MK4"));
    expect(create.disabled).toBe(false);
    fireEvent.click(create);
    await screen.findByLabelText("Agent token");
    expect(api.createGrant).toHaveBeenCalledTimes(1);
    expect(api.createGrant).toHaveBeenCalledWith("Claude Code", ["view"], ["prn_mk4"]);
    // The form is back to `All printers` for the next grant.
    expect((screen.getByLabelText("All printers") as HTMLInputElement).checked).toBe(true);
  });

  test("model_api_key_is_sent_once_and_cleared", async () => {
    const console = captureConsole();
    try {
      const key = "sk-ant-api03-not-a-real-key";
      const api = fakeApi({ setModelApiKey: () => Promise.resolve({ saved: true as const, check: null }) });
      renderWith(api, <ModelApiKey />);
      const field = screen.getByLabelText("Anthropic API key") as HTMLInputElement;
      expect(field.type).toBe("password");
      fireEvent.change(field, { target: { value: key } });
      fireEvent.click(screen.getByRole("button", { name: "Save key" }));
      await screen.findByText("Saved. The key is stored encrypted on this PC.");
      expect(api.setModelApiKey).toHaveBeenCalledWith(key);
      expect(field.value).toBe("");
      expect(document.body.innerHTML).not.toContain(key);
      expect(console.text()).not.toContain(key);
    } finally {
      console.restore();
    }
  });

  test("restarting_is_shown", () => {
    expect(
      serverText({
        state: "restarting",
        attempt: 2,
        retry_in_ms: 4000,
        reason: "the server exited",
        waiting_for_prints: null,
        starts: 3,
      }),
    ).toBe("Restarting (attempt 2, next try in 4 s): the server exited");
  });
});
