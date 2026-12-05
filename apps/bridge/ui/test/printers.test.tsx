import { afterEach, describe, expect, test } from "vitest";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { AccessCodeField, AutoApproveBox, StopButton } from "../src/components/Printers";
import type { PrinterRow } from "../src/api";
import { captureConsole, fakeApi, renderWith } from "./fake";

afterEach(cleanup);

const SECRET = "35711-acc3ss-c0de";

function row(overrides: Partial<PrinterRow> = {}): PrinterRow {
  return {
    printer_id: "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W",
    name: "Workshop X1",
    state: { kind: "idle" },
    job_id: null,
    allow_auto_approve: false,
    auto_approve_available: false,
    ...overrides,
  };
}

describe("printers", () => {
  test("access_code_field_never_echoed_to_logs", async () => {
    const console = captureConsole();
    try {
      // Saved, then refused: neither path shows or logs the code.
      const api = fakeApi({ setAccessCode: () => Promise.resolve() });
      const { container } = renderWith(api, <AccessCodeField printerId="prn_1" />);
      const field = screen.getByLabelText("Access code") as HTMLInputElement;
      expect(field.type).toBe("password");
      expect(field.autocomplete).toBe("off");

      fireEvent.change(field, { target: { value: SECRET } });
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await screen.findByText("Access code saved on this PC.");

      // It went to the one command, once, and nowhere else.
      expect(api.setAccessCode).toHaveBeenCalledTimes(1);
      expect(api.setAccessCode).toHaveBeenCalledWith("prn_1", SECRET);
      for (const [name, mock] of Object.entries(api)) {
        if (name !== "setAccessCode") expect(mock, name).not.toHaveBeenCalled();
      }
      // The field is empty again and the code is nowhere on the page.
      expect(field.value).toBe("");
      expect(container.innerHTML).not.toContain(SECRET);

      api.setAccessCode.mockImplementation(() =>
        Promise.reject({ code: "not_saved", message: "the access code could not be stored" }),
      );
      fireEvent.change(field, { target: { value: SECRET } });
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await screen.findByText("the access code could not be stored");
      expect(field.value).toBe("");
      expect(container.innerHTML).not.toContain(SECRET);

      // Nothing reached a log.
      expect(console.text()).not.toContain(SECRET);
    } finally {
      console.restore();
    }
  });

  test("allow_auto_approve_defaults_off_and_needs_a_click", async () => {
    // Until M2: off, greyed, with the reason.
    const api = fakeApi({ setAllowAutoApprove: (_id, on) => Promise.resolve(on) });
    renderWith(api, <AutoApproveBox printer={row()} />);
    const box = screen.getByLabelText("Allow auto-approve") as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(box.disabled).toBe(true);
    expect(screen.getByText("comes in M2")).toBeTruthy();
    fireEvent.click(box);
    expect(box.checked).toBe(false);
    expect(api.setAllowAutoApprove).not.toHaveBeenCalled();
    cleanup();

    // When it can be used: still off at first, and nothing changes until a
    // person clicks it.
    renderWith(api, <AutoApproveBox printer={row({ auto_approve_available: true })} />);
    const live = screen.getByLabelText("Allow auto-approve") as HTMLInputElement;
    expect(live.checked).toBe(false);
    expect(live.disabled).toBe(false);
    expect(screen.queryByText("comes in M2")).toBeNull();
    expect(api.setAllowAutoApprove).not.toHaveBeenCalled();
    fireEvent.click(live);
    await waitFor(() => expect(live.checked).toBe(true));
    expect(api.setAllowAutoApprove).toHaveBeenCalledTimes(1);
    expect(api.setAllowAutoApprove).toHaveBeenCalledWith("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W", true);
  });

  test("allow_auto_approve_tick_needs_a_click", async () => {
    // Live from M2-06: off at first; nothing but the person's own click on
    // the box sends the command, once per click, each way.
    const api = fakeApi({ setAllowAutoApprove: (_id, on) => Promise.resolve(on) });
    renderWith(api, <AutoApproveBox printer={row({ auto_approve_available: true })} />);
    const box = screen.getByLabelText("Allow auto-approve") as HTMLInputElement;
    expect(box.checked).toBe(false);
    expect(screen.getByText("Lets this printer start prints on its own when auto-approve is on.")).toBeTruthy();
    // A focus, or a key with no click, does nothing.
    fireEvent.focus(box);
    fireEvent.keyDown(box, { key: "a" });
    expect(api.setAllowAutoApprove).not.toHaveBeenCalled();
    fireEvent.click(box);
    await waitFor(() => expect(box.checked).toBe(true));
    expect(api.setAllowAutoApprove).toHaveBeenCalledTimes(1);
    expect(api.setAllowAutoApprove).toHaveBeenLastCalledWith("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W", true);
    // Unticking is a click too.
    fireEvent.click(box);
    await waitFor(() => expect(box.checked).toBe(false));
    expect(api.setAllowAutoApprove).toHaveBeenCalledTimes(2);
    expect(api.setAllowAutoApprove).toHaveBeenLastCalledWith("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W", false);
    // A refusal (Rust found no press) leaves it as it was, with the reason.
    api.setAllowAutoApprove.mockImplementation(() => Promise.reject({ code: "not_user_activated", message: "That needs a click." }));
    fireEvent.click(box);
    await screen.findByText("That needs a click.");
    expect(box.checked).toBe(false);
  });

  test("stop_printer_reports_the_gate_answer", async () => {
    const api = fakeApi({
      stopPrinter: () => Promise.resolve({ accepted: false, detail: "this bridge is not paired" }),
    });
    renderWith(api, <StopButton printerId="prn_1" />);
    fireEvent.click(screen.getByRole("button", { name: "Stop Printer" }));
    await screen.findByText("this bridge is not paired");
    expect(api.stopPrinter).toHaveBeenCalledWith("prn_1");
  });
});
