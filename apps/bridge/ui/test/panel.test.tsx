// A panel's `Esc` (desktop-app.md, "Esc closes a panel"): never while typing
// in a field, where Windows' autofill and pickers use it to close their
// popups, so what was typed is never thrown away.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { Panel } from "../src/ui";

afterEach(cleanup);

function Form({ onClose }: { onClose: () => void }) {
  const [value, setValue] = useState("");
  return (
    <Panel title="This printer" onClose={onClose}>
      <label htmlFor="nozzle">Nozzle</label>
      <input id="nozzle" inputMode="decimal" autoComplete="off" value={value} onChange={(e) => setValue(e.target.value)} />
      <input id="heated" type="checkbox" aria-label="Heated bed" />
      <button type="button">Save</button>
    </Panel>
  );
}

describe("panel", () => {
  it("escape_in_a_field_keeps_the_form", () => {
    const onClose = vi.fn();
    render(<Form onClose={onClose} />);
    const field = screen.getByLabelText("Nozzle") as HTMLInputElement;
    field.focus();
    fireEvent.change(field, { target: { value: "0.4" } });
    fireEvent.keyDown(field, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    expect(field.value).toBe("0.4");
    expect(field.getAttribute("autocomplete")).toBe("off");
  });

  it("escape_elsewhere_closes_the_panel", () => {
    const onClose = vi.fn();
    render(<Form onClose={onClose} />);
    // On the panel itself, a button or a tick box, Esc still closes it.
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(screen.getByRole("button", { name: "Save" }), { key: "Escape" });
    fireEvent.keyDown(screen.getByLabelText("Heated bed"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(3);
  });
});
