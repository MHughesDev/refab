// G-06 (projects.md, "Needs attention"; desktop-app.md, "As built (G-06)"):
// the Projects grid's `Needs attention` mark with what to do, the project
// page's words and `Try again`, the chat's ProjectCard, ComputeTierCard's
// firewall line, and This PC's firewall line from the server's compute
// status while the tray's own read has not answered. Nothing here writes.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, test } from "vitest";
import type { ComputeStatus, ProjectSummary } from "@refab/client";
import type { FirewallView, WindowAnswer, WindowRequest } from "../src/api";
import { ComputeTierCardView, ProjectCardView } from "../src/assistant/cards/projects";
import { ApiContext, ServerContext } from "../src/context";
import { Home, thisPcFirewallLine } from "../src/pages/Home";
import { ProjectPage } from "../src/projects/ProjectPage";
import { ProjectsPage } from "../src/projects/ProjectsPage";
import { windowApi } from "../src/server";
import { fakeApi, type FakeApi } from "./fake";
import { answer, setUp, world } from "./server";

afterEach(cleanup);

const P = "prj_01JEZ3Q6V8C0000000000000P1";
const Q = "prj_01JEZ3Q6V8C0000000000000P2";
const PROBLEM = "a file's SHA-256 differs from the manifest's";
const WORDS =
  "Refab could not read this project's folder on the PC: a file's SHA-256 differs from the manifest's. Put back what was changed in the folder (or restore it from a backup), then open the project again. Refab also checks it every time it starts.";

const ok = (body: unknown, status = 200): WindowAnswer => ({ status, body: JSON.stringify(body) });

function summary(id: string, name: string, needs: string | null): ProjectSummary {
  return {
    project_id: id,
    name,
    status: "active",
    designs: 1,
    files: 2,
    jobs: 0,
    notes: 1,
    bytes_total: 2048,
    thumbnail_file_id: null,
    updated_at: "2026-12-03T11:30:00Z",
    needs_attention: needs ? { problem: needs } : null,
  };
}

const REFUSAL = ok(
  {
    error: {
      code: "project_needs_attention",
      message: "the project's folder changed outside Refab and does not pass its checks",
      detail: { project_id: P, name: "Amplifier knob", needs_attention: { problem: PROBLEM } },
    },
  },
  409,
);

const PROJECT = {
  schema_version: 1,
  project_id: P,
  name: "Amplifier knob",
  status: "active",
  created_at: "2026-12-03T09:00:00Z",
  updated_at: "2026-12-03T11:30:00Z",
  imported_from: null,
  designs: [],
  files: [],
  jobs: [],
  notes: [],
  bytes_total: 2048,
};

const COMPUTE: ComputeStatus = {
  detecting: false,
  detected_tier: "cpu",
  pinned_tier: null,
  effective_tier: "cpu",
  scan_quality: "draft",
  gpu: null,
  engine_pack: { installed: true, name: "refab-scan", version: "3.3.0", build: "refab" },
  firewall: "missing",
};

/** A tray whose `api` serves the projects; `state.broken` makes the project's read refused as needing attention. */
function trayFor(state: { broken: boolean; compute?: ComputeStatus }): FakeApi & { calls: WindowRequest[] } {
  const calls: WindowRequest[] = [];
  const tray = fakeApi({
    api: (r: WindowRequest) => {
      calls.push(r);
      if (r.method === "GET" && r.path.startsWith("/v1/projects?"))
        return Promise.resolve(ok({ projects: [summary(P, "Amplifier knob", state.broken ? PROBLEM : null), summary(Q, "Shelf bracket", null)] }));
      if (r.method === "GET" && r.path === `/v1/projects/${P}`) return Promise.resolve(state.broken ? REFUSAL : ok({ project: PROJECT }));
      if (r.method === "GET" && r.path === "/v1/compute") return Promise.resolve(ok({ compute: state.compute ?? COMPUTE }));
      return Promise.resolve(ok({}));
    },
    projectFile: () => Promise.reject({ code: "not_found", message: "No such file." }),
  });
  return Object.assign(tray, { calls });
}

function show(tray: FakeApi, ui: ReactNode) {
  return render(
    <ApiContext.Provider value={tray}>
      <ServerContext.Provider value={windowApi(tray)}>{ui}</ServerContext.Provider>
    </ApiContext.Provider>,
  );
}

const writes = (calls: WindowRequest[]) => calls.filter((c) => c.method !== "GET");

describe("G-06", () => {
  test("projects_grid_marks_needs_attention", async () => {
    const tray = trayFor({ broken: true });
    show(tray, <ProjectsPage onOpen={() => {}} />);
    const grid = await screen.findByRole("list", { name: "Projects" });
    const cards = within(grid).getAllByRole("button");
    const knob = cards.find((c) => c.textContent?.includes("Amplifier knob"))!;
    const shelf = cards.find((c) => c.textContent?.includes("Shelf bracket"))!;
    expect(within(knob).getByText("Needs attention")).toBeTruthy();
    expect(within(knob).getByText(WORDS)).toBeTruthy();
    expect(within(shelf).queryByText("Needs attention")).toBeNull();
    expect(grid.textContent).not.toMatch(/prj_|409|project_needs_attention/);
    expect(writes(tray.calls)).toEqual([]);
  });

  test("project_page_says_what_to_do", async () => {
    const state = { broken: true };
    const tray = trayFor(state);
    show(tray, <ProjectPage projectId={P} onBack={() => {}} onGone={() => {}} />);
    expect(await screen.findByTestId("project-attention")).toHaveProperty("textContent", WORDS);
    // The name from the refusal, the plain mark, and none of the project's controls.
    expect(screen.getByRole("heading", { name: "Amplifier knob" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Needs attention" })).toBeTruthy();
    for (const name of ["Rename", "Archive", "Delete", "Export…"]) expect(screen.queryByRole("button", { name })).toBeNull();
    // Try again is a read; once the folder passes, the page shows the project.
    const reads = () => tray.calls.filter((c) => c.method === "GET" && c.path === `/v1/projects/${P}`).length;
    const before = reads();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(reads()).toBe(before + 1));
    expect(screen.getByTestId("project-attention")).toBeTruthy();
    state.broken = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Rename" })).toBeTruthy();
    expect(screen.queryByTestId("project-attention")).toBeNull();
    expect(writes(tray.calls)).toEqual([]);
  });

  test("project_card_marks_needs_attention", async () => {
    const state = { broken: true };
    const tray = trayFor(state);
    const node = { id: "p", component: "ProjectCard", projectId: P };
    show(tray, <ProjectCardView node={node as never} surface={{} as never} act={() => Promise.resolve()} open={() => {}} />);
    const card = await screen.findByRole("article", { name: "A project that needs attention" });
    expect(within(card).getByRole("heading", { name: "Amplifier knob" })).toBeTruthy();
    expect(within(card).getByText("Needs attention")).toBeTruthy();
    expect(within(card).getByText(WORDS)).toBeTruthy();
    expect(within(card).queryByRole("button", { name: "Rename" })).toBeNull();
    state.broken = false;
    fireEvent.click(within(card).getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: "Rename" })).toBeTruthy();
    expect(writes(tray.calls)).toEqual([]);
  });

  test("compute_tier_card_shows_the_firewall_line", async () => {
    for (const [firewall, words] of [
      ["missing", "Windows Firewall's rule for phones is missing, so phones may not connect. Fix it in the Refab app on the PC: Home › This PC."],
      ["ok", "Windows Firewall lets phones in on your private network."],
      ["unknown", null],
    ] as const) {
      const tray = trayFor({ broken: false, compute: { ...COMPUTE, firewall } });
      show(tray, <ComputeTierCardView node={{ id: "c", component: "ComputeTierCard" } as never} surface={{} as never} act={() => Promise.resolve()} open={() => {}} />);
      await screen.findByText("Processor only: coarser scans");
      if (words) expect(screen.getByTestId("compute-firewall").textContent).toBe(words);
      else expect(screen.queryByTestId("compute-firewall")).toBeNull();
      // Read-only: nothing here changes the firewall.
      expect(writes(tray.calls)).toEqual([]);
      cleanup();
    }
  });

  test("this_pc_falls_back_to_the_servers_firewall", async () => {
    const view = (over: Partial<FirewallView>): FirewallView => ({
      checked: true,
      phones: "in_place",
      workers: "in_place",
      can_fix: true,
      fixing: false,
      message: null,
      rules: [],
      ...over,
    });
    // The tray's read answers: it wins.
    expect(thisPcFirewallLine(view({}), "missing")).toBe("Rules in place");
    expect(thisPcFirewallLine(view({ phones: "missing" }), "ok")).toBe("Rule for phones missing: phones can't connect");
    // Not yet, or not for the phones' rule: the server's read.
    expect(thisPcFirewallLine(undefined, "missing")).toBe("Rule for phones missing: phones can't connect");
    expect(thisPcFirewallLine(view({ checked: false }), "ok")).toBe("Rule for phones in place");
    expect(thisPcFirewallLine(view({ phones: "unchecked", workers: "unchecked", can_fix: false }), "ok")).toBe("Rule for phones in place");
    // Neither knows: the tray's words.
    expect(thisPcFirewallLine(view({ phones: "unchecked", workers: "unchecked", can_fix: false }), "unknown")).toBe("Not checked on this system");
    expect(thisPcFirewallLine(undefined, undefined)).toBe("Checking…");

    // On Home: the server's compute status is read, and its line shows while the tray has not checked.
    const w = world();
    const s = await setUp(w, {
      api: (r) => Promise.resolve(r.path === "/v1/compute" ? ok({ compute: COMPUTE }) : answer(w, r)),
    });
    s.live.status = { ...s.live.status!, firewall: view({ checked: false, phones: "unchecked", workers: "unchecked" }) };
    s.show(<Home onOpenPrinter={() => {}} />);
    const pc = await screen.findByLabelText("This PC");
    await waitFor(() => expect(within(pc).getByTestId("this-pc-firewall").textContent).toContain("Rule for phones missing: phones can't connect"));
    expect(within(pc).queryByRole("button", { name: "Fix" })).toBeNull();
    expect(s.tray.api.mock.calls.some(([r]) => r.method === "GET" && r.path === "/v1/compute")).toBe(true);
    expect(s.tray.api.mock.calls.filter(([r]) => r.path === "/v1/compute" && r.method !== "GET")).toEqual([]);
  });
});
