// The window's half of "human-only commands refuse without activation":
// a command that acts goes to Rust only with a fresh, trusted press of its
// own control, once. Rust checks it again (tests/window.rs).

import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

const invoke = vi.fn((..._args: unknown[]) => Promise.resolve({ status: 200, body: "{}" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

const { tauriApi, PRESS_COMMANDS } = await import("../src/api");
const { press, takePress, PRESS_LIFETIME_MS } = await import("../src/press");

const trusted = { isTrusted: true };

beforeEach(() => {
  invoke.mockClear();
  takePress();
});
afterEach(() => vi.useRealTimers());

/** Every TrayApi method that acts, with arguments. */
const acting: [string, () => Promise<unknown>][] = [
  ["stop_printer", () => tauriApi.stopPrinter("prn_1")],
  ["set_access_code", () => tauriApi.setAccessCode("prn_1", "code")],
  ["add_network_printer", () => tauriApi.addNetworkPrinter("{}", "key")],
  ["set_allow_auto_approve", () => tauriApi.setAllowAutoApprove("prn_1", true)],
  ["enable_phone_access", () => tauriApi.enablePhoneAccess("192.168.1.2")],
  ["remove_phone", () => tauriApi.removePhone("phn_1")],
  ["rename_phone", () => tauriApi.renamePhone("phn_1", "Pixel")],
  ["create_grant", () => tauriApi.createGrant("Claude", ["view"], null)],
  ["rotate_grant_token", () => tauriApi.rotateGrantToken("agt_1")],
  ["revoke_grant", () => tauriApi.revokeGrant("agt_1")],
  ["set_model_api_key", () => tauriApi.setModelApiKey("key")],
  ["pair_bridge", () => tauriApi.pairBridge()],
  ["set_autostart", () => tauriApi.setAutostart(true)],
  ["set_keep_running", () => tauriApi.setKeepRunning(false)],
  ["quit_app", () => tauriApi.quitApp()],
  ["export_project", () => tauriApi.exportProject("prj_1", "Knob")],
  ["import_project", () => tauriApi.importProject()],
  ["show_in_folder", () => tauriApi.showInFolder("prj_1", "fil_1")],
  ["check_for_updates", () => tauriApi.checkForUpdates()],
  ["set_update_check_daily", () => tauriApi.setUpdateCheckDaily(false)],
  ["install_update", () => tauriApi.installUpdate()],
  ["install_update_when_idle", () => tauriApi.installUpdateWhenIdle()],
  ["cancel_update_wait", () => tauriApi.cancelUpdateWait()],
  ["print_file", () => tauriApi.printFile("prn_1")],
  ["print_again", () => tauriApi.printAgain("job_1")],
  ["export_activity", () => tauriApi.exportActivity({})],
  ["back_up", () => tauriApi.backUp()],
  ["restore_backup", () => tauriApi.restoreBackup()],
  ["open_data_folder", () => tauriApi.openDataFolder()],
  ["restart_server", () => tauriApi.restartServer()],
  ["save_support_bundle", () => tauriApi.saveSupportBundle()],
  ["set_openai_compatible_api_key", () => tauriApi.setOpenAiCompatibleApiKey("key")],
  ["remove_model_api_key", () => tauriApi.removeModelApiKey("model-api-key")],
  ["copy_secret_text", () => tauriApi.copySecretText("text")],
  ["add_to_claude_desktop", () => tauriApi.addToClaudeDesktop("Claude Desktop", ["view"], null)],
  ["add_scan_engine", () => tauriApi.addScanEngine()],
  ["update_scan_engine", () => tauriApi.updateScanEngine()],
  ["remove_scan_engine", () => tauriApi.removeScanEngine()],
  ["fix_firewall", () => tauriApi.fixFirewall()],
  ["choose_slicer", () => tauriApi.chooseSlicer()],
  ["save_diagnostics", () => tauriApi.saveDiagnostics()],
  ["set_remote_link", () => tauriApi.setRemoteLink(true)],
  ["set_phone_remote", () => tauriApi.setPhoneRemote("phn_1", true)],
  ["disconnect_remote_phone", () => tauriApi.disconnectRemotePhone("phn_1")],
  ["set_claude_on_this_pc", () => tauriApi.setClaudeOnThisPc(true)],
  ["finish_first_run", () => tauriApi.finishFirstRun()],
];

describe("press", () => {
  test("every_acting_command_is_listed_and_covered", () => {
    expect(acting.map(([c]) => c).sort()).toEqual([...PRESS_COMMANDS].sort());
  });

  test("acting_commands_refuse_without_a_trusted_press", async () => {
    for (const [command, call] of acting) {
      // No press at all.
      await expect(call(), command).rejects.toMatchObject({ code: "not_user_activated" });
      // A press from a script, not a person.
      press({ isTrusted: false });
      await expect(call(), command).rejects.toMatchObject({ code: "not_user_activated" });
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  test("a_press_is_sent_once_and_goes_stale", async () => {
    press(trusted);
    await tauriApi.stopPrinter("prn_1");
    expect(invoke).toHaveBeenCalledTimes(1);
    const [command, args] = invoke.mock.calls[0]! as [string, { printerId: string; activation: { trusted: boolean; nonce: string } }];
    expect(command).toBe("stop_printer");
    expect(args.printerId).toBe("prn_1");
    expect(args.activation.trusted).toBe(true);
    expect(args.activation.nonce).toMatch(/^[0-9a-f]{32}$/);
    // Used up: the next call has none.
    await expect(tauriApi.stopPrinter("prn_1")).rejects.toMatchObject({ code: "not_user_activated" });

    vi.useFakeTimers();
    press(trusted);
    vi.advanceTimersByTime(PRESS_LIFETIME_MS + 1);
    await expect(tauriApi.stopPrinter("prn_1")).rejects.toMatchObject({ code: "not_user_activated" });
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  test("server_routes_that_act_need_a_press_reads_do_not", async () => {
    await tauriApi.api({ method: "GET", path: "/v1/printers" });
    expect(invoke).toHaveBeenLastCalledWith("api", { request: { method: "GET", path: "/v1/printers" } });
    await expect(tauriApi.api({ method: "POST", path: "/v1/kill-switch", body: "{}" })).rejects.toMatchObject({ code: "not_user_activated" });
    await expect(tauriApi.killSwitch()).rejects.toMatchObject({ code: "not_user_activated" });
    expect(invoke).toHaveBeenCalledTimes(1);
    press(trusted);
    await tauriApi.api({ method: "POST", path: "/v1/kill-switch", body: "{}" });
    expect(invoke).toHaveBeenCalledTimes(2);
    expect((invoke.mock.calls[1]![1] as { activation?: unknown }).activation).toBeTruthy();
  });

  test("reads_never_carry_a_press_or_a_credential", async () => {
    for (const call of [() => tauriApi.status(), () => tauriApi.printers(), () => tauriApi.phones(), () => tauriApi.grants()]) {
      await call();
    }
    for (const [, args] of invoke.mock.calls as [string, unknown][]) {
      expect(JSON.stringify(args ?? {})).not.toMatch(/activation|authorization|credential|token/i);
    }
  });
});
