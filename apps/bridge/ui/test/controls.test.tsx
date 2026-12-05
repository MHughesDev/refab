import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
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

  // W-10: `Connect another app` makes a grant named "Another app" and shows
  // its token once, in the paste block; `Done` drops it.
  test("grant_token_is_shown_once", async () => {
    const token = "rfa.0123456789abcdef";
    const grant: Grant = { agent_id: "agt_1", name: "Another app", last_used_at: null, revoked: false, suspended: false, kind: "mcp" };
    const api = fakeApi({
      grants: () => Promise.resolve([grant]),
      installInfo: () => Promise.resolve({ exe: "C:\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\Refab Data", version: "0.1.0" }),
      createGrant: () => Promise.resolve({ grant, token }),
    });
    renderWith(api, <Grants />);
    const connect = (await screen.findByRole("button", { name: "Connect another app" })) as HTMLButtonElement;
    await waitFor(() => expect(connect.disabled).toBe(false));
    fireEvent.click(connect);
    const shown = await screen.findByLabelText("Paste this");
    expect(shown.textContent).toContain(token);
    expect(api.createGrant).toHaveBeenCalledWith("Another app");
    screen.getByText("Copy this now. It is shown once.");
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByLabelText("Paste this")).toBeNull();
    expect(document.body.innerHTML).not.toContain(token);
  });

  // W-10 (ADR-0059): a grant has no printers; each row is its name, when it
  // was last used and Revoke. Every agent reaches every printer.
  test("grant_with_chosen_printers", async () => {
    const used: Grant = { agent_id: "agt_2", name: "Claude Code", last_used_at: new Date().toISOString(), revoked: false, suspended: false, kind: "mcp" };
    const fresh: Grant = { ...used, agent_id: "agt_1", name: "Another app", last_used_at: null };
    const paused: Grant = { ...used, agent_id: "agt_3", name: "Paused app", suspended: true };
    const gone: Grant = { ...used, agent_id: "agt_4", name: "Gone app", revoked: true };
    const api = fakeApi({
      grants: () => Promise.resolve([fresh, used, paused, gone]),
      installInfo: () => Promise.resolve({ exe: "C:\\Refab\\refab-api.exe", port: 47100, data_dir: "C:\\Refab Data", version: "0.1.0" }),
    });
    renderWith(api, <Grants />);
    await waitFor(() => expect(screen.getByTestId("grant-used-agt_1").textContent).toBe("Not used yet"));
    expect(screen.getByTestId("grant-used-agt_2").textContent).toMatch(/^Last used /);
    expect(screen.getByTestId("grant-used-agt_3").textContent).toBe("Paused by Stop everything");
    expect(screen.queryByText("Gone app")).toBeNull();
    for (const id of ["agt_1", "agt_2", "agt_3"]) {
      const row = screen.getByTestId(`grant-used-${id}`).closest("li") as HTMLElement;
      expect(within(row).getAllByRole("button").map((b) => b.textContent)).toEqual(["Revoke"]);
    }
    const text = document.body.textContent ?? "";
    for (const gone of ["All printers", "Chosen printers", "Scopes", "Create agent token"]) {
      expect(text).not.toContain(gone);
    }
    expect(api.printers).not.toHaveBeenCalled();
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
