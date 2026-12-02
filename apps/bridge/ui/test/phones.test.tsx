import { afterEach, describe, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { PairingQr, PhoneList, remaining } from "../src/components/Phones";
import type { Phone, QrView } from "../src/api";
import { fakeApi, renderWith } from "./fake";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

/** Let pending promises and React updates run. */
async function settle(ms = 0) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function qrAt(n: number, expiresInMs: number): QrView {
  return {
    svg: `<svg xmlns="http://www.w3.org/2000/svg" data-n="${n}"></svg>`,
    expires_at: new Date(Date.now() + expiresInMs).toISOString(),
    address: "192.168.1.20:47101",
  };
}

describe("phones", () => {
  test("pairing_qr_shows_expiry_and_refreshes", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-02T10:00:00Z"));
    let made = 0;
    const api = fakeApi({ pairingQr: () => Promise.resolve(qrAt(++made, 60_000)) });
    renderWith(api, <PairingQr />);
    await settle();

    // Shown with its expiry, counting down.
    expect(api.pairingQr).toHaveBeenCalledTimes(1);
    const image = () => screen.getByRole("img") as HTMLImageElement;
    expect(decodeURIComponent(image().src)).toContain('data-n="1"');
    expect(screen.getByTestId("qr-expiry").textContent).toContain("Expires in 1:00");
    await settle(15_000);
    expect(screen.getByTestId("qr-expiry").textContent).toContain("Expires in 0:45");

    // At expiry a fresh code replaces it, with a fresh expiry.
    await settle(45_000);
    expect(api.pairingQr).toHaveBeenCalledTimes(2);
    expect(decodeURIComponent(image().src)).toContain('data-n="2"');
    expect(screen.getByTestId("qr-expiry").textContent).toContain("Expires in 1:00");

    // "New code" asks for one at once.
    fireEvent.click(screen.getByRole("button", { name: "New code" }));
    await settle();
    expect(api.pairingQr).toHaveBeenCalledTimes(3);
    expect(decodeURIComponent(image().src)).toContain('data-n="3"');
  });

  test("pairing_qr_says_why_when_phone_access_is_off", async () => {
    const api = fakeApi({
      pairingQr: () => Promise.reject({ code: "lan_off", message: "Turn phone access on first." }),
    });
    renderWith(api, <PairingQr />);
    await screen.findByText("Turn phone access on first.");
    expect(screen.queryByRole("img")).toBeNull();
  });

  test("remaining_counts_down_and_stops_at_zero", () => {
    expect(remaining(90_000, 0)).toBe("1:30");
    expect(remaining(1_000, 2_000)).toBe("0:00");
  });

  test("paired_phone_can_be_removed", async () => {
    const list: Phone[] = [
      { phone_id: "phn_1", name: "Ana's Pixel", paired_at: "2026-11-30T09:00:00Z", last_seen: null },
      { phone_id: "phn_2", name: "Workshop tablet", paired_at: "2026-12-01T09:00:00Z", last_seen: null },
    ];
    const api = fakeApi({
      phones: () => Promise.resolve(list),
      removePhone: () => Promise.resolve(),
    });
    renderWith(api, <PhoneList />);
    await screen.findByText("Ana's Pixel");

    // Remove needs a second, explicit click.
    fireEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]!);
    expect(api.removePhone).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Remove Ana's Pixel" }));
    await vi.waitFor(() => expect(screen.queryByText("Ana's Pixel")).toBeNull());
    expect(api.removePhone).toHaveBeenCalledTimes(1);
    expect(api.removePhone).toHaveBeenCalledWith("phn_1");
    expect(screen.getByText("Workshop tablet")).toBeTruthy();
  });
});
