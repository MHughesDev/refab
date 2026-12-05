import { vi, type Mock } from "vitest";
import { render } from "@testing-library/react";
import type { ReactNode } from "react";
import type { TrayApi } from "../src/api";
import { ApiContext } from "../src/context";

export type FakeApi = { [K in keyof TrayApi]: Mock<TrayApi[K]> };

/** Every command as a mock that fails loudly unless a test sets it up. */
export function fakeApi(overrides: Partial<{ [K in keyof TrayApi]: TrayApi[K] }> = {}): FakeApi {
  const names: (keyof TrayApi)[] = [
    "status",
    "printers",
    "setAccessCode",
    "addNetworkPrinter",
    "setAllowAutoApprove",
    "stopPrinter",
    "pairingQr",
    "finishFirstRun",
    "enablePhoneAccess",
    "phones",
    "removePhone",
    "renamePhone",
    "grants",
    "createGrant",
    "rotateGrantToken",
    "revokeGrant",
    "setModelApiKey",
    "killSwitch",
    "logs",
    "pairBridge",
    "autostartEnabled",
    "setAutostart",
    "windowSettings",
    "setKeepRunning",
    "quitApp",
    "updateStatus",
    "checkForUpdates",
    "setUpdateCheckDaily",
    "installUpdate",
    "installUpdateWhenIdle",
    "cancelUpdateWait",
    "api",
    "projectFile",
    "exportProject",
    "importProject",
    "showInFolder",
    "installInfo",
    "thirdPartyNotices",
    "printFile",
    "printAgain",
    "exportActivity",
    "backUp",
    "restoreBackup",
    "openDataFolder",
    "restartServer",
    "saveSupportBundle",
    "setOpenAiCompatibleApiKey",
    "removeModelApiKey",
    "copySecretText",
    "addToClaudeDesktop",
    "scanEngine",
    "addScanEngine",
    "updateScanEngine",
    "removeScanEngine",
    "fixFirewall",
    "chooseSlicer",
    "saveDiagnostics",
    "setRemoteLink",
    "setPhoneRemote",
    "disconnectRemotePhone",
    "claudeOnThisPc",
    "setClaudeOnThisPc",
    "onNotification",
    "onConfirmQuit",
  ];
  const api = {} as Record<string, Mock>;
  for (const name of names) {
    const impl = overrides[name] ?? (() => Promise.reject({ code: "test", message: `unexpected ${name}` }));
    api[name] = vi.fn(impl as (...args: unknown[]) => unknown);
  }
  return api as unknown as FakeApi;
}

export function renderWith(api: FakeApi, ui: ReactNode) {
  return render(<ApiContext.Provider value={api}>{ui}</ApiContext.Provider>);
}

/** Every console method, silenced and recorded. */
export function captureConsole() {
  const methods = ["log", "info", "warn", "error", "debug", "trace"] as const;
  const spies = methods.map((m) => vi.spyOn(console, m).mockImplementation(() => {}));
  return {
    text: () => JSON.stringify(spies.flatMap((s) => s.mock.calls), (_k, v) => (v instanceof Error ? String(v) : v)),
    restore: () => spies.forEach((s) => s.mockRestore()),
  };
}
