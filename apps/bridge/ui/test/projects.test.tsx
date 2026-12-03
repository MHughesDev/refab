// The Projects page (P1-16; desktop-app.md "As built (P1-16): Projects"):
// files by role, `Approve for printing` only on the latest built version
// and only with a click, import refusals in the server's words, and the
// delete question naming what goes.

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Project, ProjectSummary } from "@refab/client";
import type { WindowAnswer, WindowRequest } from "../src/api";
import { ApiContext } from "../src/context";
import { canApprove, defaultViewable } from "../src/projects/model";
import { ProjectPage } from "../src/projects/ProjectPage";
import { ProjectsPage } from "../src/projects/ProjectsPage";
import { deleteQuestion, filesByRole } from "../src/projects/words";
import { fakeApi, type FakeApi } from "./fake";

const SOURCES = import.meta.glob("../src/projects/**/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const P = "prj_01JEZ3Q6V8C0000000000000P1";
const D = "dsn_01JEZ3Q6V8C0000000000000D1";
const V1 = "dsv_01JEZ3Q6V8C0000000000000V1";
const V2 = "dsv_01JEZ3Q6V8C0000000000000V2";
const J = "job_01JEZ3Q6V8C0000000000000J1";

const actor = { kind: "system" as const, id: null };

function file(n: number, role: Project["files"][number]["role"], path: string, from: Partial<Project["files"][number]["from"]> = {}) {
  return {
    file_id: `fil_01JEZ3Q6V8C00000000000${String(n).padStart(4, "0")}`,
    role,
    path,
    sha256: "0".repeat(64),
    bytes: 81_233,
    media_type: role === "photo" ? "image/jpeg" : "application/octet-stream",
    created_by: actor,
    created_at: "2026-12-03T10:12:00Z",
    from: { kind: "design_version" as const, design_id: D, version: 2, job_id: null, ...from },
  };
}

function project(overrides: Partial<Project> = {}, designState: Project["designs"][number]["state"] = "review"): Project {
  return {
    schema_version: 1,
    project_id: P,
    name: "Amplifier knob",
    status: "active",
    created_at: "2026-12-03T09:00:00Z",
    updated_at: "2026-12-03T11:30:00Z",
    imported_from: null,
    designs: [
      {
        design_id: D,
        name: "Control knob",
        source: "photos",
        state: designState,
        versions: [
          {
            version: 1,
            version_id: V1,
            state: "built",
            change_summary: "First version from the scan.",
            document: `cad/${D}/v1/design.json`,
            created_by: { kind: "agent", id: "agt_01JEZ3Q6V8C0000000000000A1" },
            created_at: "2026-12-03T10:10:00Z",
            approved: null,
          },
          {
            version: 2,
            version_id: V2,
            state: "built",
            change_summary: "The shaft hole 0.2 mm wider.",
            document: `cad/${D}/v2/design.json`,
            created_by: { kind: "agent", id: "agt_01JEZ3Q6V8C0000000000000A1" },
            created_at: "2026-12-03T11:10:00Z",
            approved: null,
          },
        ],
      },
    ],
    files: [
      file(1, "photo", `photos/${D}/0001.jpg`, { kind: "capture", version: null }),
      file(2, "photo", `photos/${D}/0002.jpg`, { kind: "capture", version: null }),
      file(3, "model", `models/${D}/v2/part.3mf`),
      file(4, "model", `models/${D}/v2/part.stl`),
      file(5, "cad", `cad/${D}/v2/part.step`),
      file(6, "gcode", `gcode/${J}.gcode`, { kind: "slice", job_id: J, version: 1 }),
      file(7, "file", "files/receipt.pdf", { kind: "upload", design_id: null, version: null }),
      file(8, "scan", `scans/${D}/clean.stl`, { kind: "scan", version: null }),
    ],
    jobs: [
      {
        job_id: J,
        name: "Control knob v1",
        printer_id: "prn_01JEZ3Q6V8C0000000000000R1",
        printer_name: "Ender 3",
        state: "completed",
        design_id: D,
        version: 1,
        piece: null,
        gcode_file_id: null,
        created_at: "2026-12-03T10:45:00Z",
        updated_at: "2026-12-03T11:30:00Z",
      },
    ],
    notes: [
      {
        note_id: "nte_01JEZ3Q6V8C0000000000000N1",
        author: { kind: "agent", id: "agt_01JEZ3Q6V8C0000000000000A1", name: "Refab Assistant" },
        text: "The shaft is a 6 mm D-shaft.",
        imported: false,
        created_at: "2026-12-03T09:50:00Z",
        updated_at: "2026-12-03T09:50:00Z",
      },
    ],
    bytes_total: 3_200_000,
    ...overrides,
  };
}

const ok = (body: unknown, status = 200): WindowAnswer => ({ status, body: JSON.stringify(body) });

/** A tray whose `api` serves one project; `routes` overrides answers by "METHOD path". */
function trayFor(p: Project, routes: Record<string, WindowAnswer> = {}): FakeApi {
  return fakeApi({
    api: (r: WindowRequest) => {
      const key = `${r.method} ${r.path}`;
      if (routes[key]) return Promise.resolve(routes[key]!);
      if (r.method === "GET" && r.path === `/v1/projects/${P}`) return Promise.resolve(ok({ project: p }));
      return Promise.resolve(ok({}));
    },
    projectFile: () => Promise.reject({ code: "not_found", message: "No such file." }),
    showInFolder: () => Promise.resolve(),
  });
}

function show(tray: FakeApi, ui: React.ReactNode) {
  return render(<ApiContext.Provider value={tray}>{ui}</ApiContext.Provider>);
}

afterEach(() => cleanup());

describe("projects", () => {
  test("project_page_lists_files_by_role", async () => {
    const p = project();
    // The groups, in the page's order, each file in plain words.
    const groups = filesByRole(p);
    expect(groups.map((g) => g.label)).toEqual(["Models", "Scans", "CAD", "G-code", "Photos", "Other files"]);
    expect(groups.find((g) => g.role === "model")!.files.map((f) => f.name)).toEqual(["Control knob v2 · 3MF", "Control knob v2 · STL"]);
    expect(groups.find((g) => g.role === "gcode")!.files.map((f) => f.name)).toEqual(["Control knob v1 · G-code"]);
    expect(groups.find((g) => g.role === "photo")!.files.map((f) => f.name)).toEqual(["Control knob · Photo 1", "Control knob · Photo 2"]);
    // The 3D view opens on the latest version's STL.
    expect(defaultViewable(p)?.path).toBe(`models/${D}/v2/part.stl`);

    const tray = trayFor(p);
    show(tray, <ProjectPage projectId={P} onBack={() => {}} onGone={() => {}} />);
    const files = await screen.findByRole("region", { name: "Files" });
    const sections = within(files).getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(sections).toEqual(["Models", "Scans", "CAD", "G-code", "Photos", "Other files"]);
    const models = within(files).getByRole("table", { name: "Models files" });
    expect(within(models).getAllByRole("rowheader").map((r) => r.textContent)).toEqual(["Control knob v2 · 3MF", "Control knob v2 · STL"]);
    expect(within(files).getByRole("table", { name: "Other files files" }).textContent).toContain("receipt.pdf");
    // No ID and no state name on the page.
    const text = document.body.textContent ?? "";
    expect(text).not.toMatch(/\b(prj|dsn|dsv|fil|job|nte|agt|prn)_[A-Za-z0-9]/);
    expect(text).not.toMatch(/\b(build_failed|design_version|in_review|completed)\b/);
    expect(screen.getByRole("table", { name: "Prints" }).textContent).toContain("Done");

    // Show in folder sends the two IDs, never a path.
    fireEvent.click(within(models).getByRole("button", { name: "Show Control knob v2 · STL in folder" }));
    await waitFor(() => expect(tray.showInFolder).toHaveBeenCalledTimes(1));
    expect(tray.showInFolder).toHaveBeenCalledWith(P, "fil_01JEZ3Q6V8C000000000000004");
  });

  test("approve_for_printing_needs_a_click_and_latest_built_version", async () => {
    // The rule: the latest version, built, the design in review.
    const p = project();
    const d = p.designs[0]!;
    const [v1, v2] = d.versions;
    expect(canApprove(d, v2!)).toBe(true);
    expect(canApprove(d, v1!)).toBe(false); // not the latest
    expect(canApprove({ ...d, state: "modeling" }, v2!)).toBe(false); // not in review
    expect(canApprove({ ...d, versions: [v1!, { ...v2!, state: "building" }] }, { ...v2!, state: "building" })).toBe(false);
    expect(canApprove({ ...d, versions: [v1!, { ...v2!, state: "build_failed" }] }, { ...v2!, state: "build_failed" })).toBe(false);
    expect(canApprove({ ...d, state: "approved", versions: [v1!, { ...v2!, state: "approved" }] }, { ...v2!, state: "approved" })).toBe(false);

    // On the page: one button, on v2's row, and nothing is sent before the click.
    const tray = trayFor(p);
    show(tray, <ProjectPage projectId={P} onBack={() => {}} onGone={() => {}} />);
    const versions = await screen.findByRole("table", { name: "Versions of Control knob" });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 10));
    });
    const buttons = within(versions).getAllByRole("button", { name: "Approve for printing" });
    expect(buttons).toHaveLength(1);
    expect(buttons[0]!.closest("tr")!.querySelector("th")!.textContent).toContain("v2");
    expect(tray.api.mock.calls.filter(([r]) => r.method !== "GET")).toHaveLength(0);
    fireEvent.click(buttons[0]!);
    await waitFor(() => expect(tray.api.mock.calls.filter(([r]) => r.method === "POST")).toHaveLength(1));
    expect(tray.api.mock.calls.find(([r]) => r.method === "POST")![0]).toEqual({ method: "POST", path: `/v1/design-versions/${V2}/approve`, body: "{}" });
    await screen.findByText(/Control knob v2 is approved for printing/);
    cleanup();

    // Not in review: no button at all.
    const busy = trayFor(project({}, "modeling"));
    show(busy, <ProjectPage projectId={P} onBack={() => {}} onGone={() => {}} />);
    await screen.findByRole("table", { name: "Versions of Control knob" });
    expect(screen.queryByRole("button", { name: "Approve for printing" })).toBeNull();
    cleanup();

    // The click must be a person's: through the real commands, a click a
    // script made (isTrusted false) sends nothing.
    vi.resetModules();
    const invoke = vi.fn((command: string, args?: unknown) => {
      if (command === "api" && (args as { request: WindowRequest }).request.method === "GET") return Promise.resolve(ok({ project: p }));
      return Promise.resolve(ok({}));
    });
    vi.doMock("@tauri-apps/api/core", () => ({ invoke }));
    vi.doMock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
    const real = await import("../src/api");
    const Page = (await import("../src/projects/ProjectPage")).ProjectPage;
    const Ctx = (await import("../src/context")).ApiContext;
    render(
      <Ctx.Provider value={real.tauriApi}>
        <Page projectId={P} onBack={() => {}} onGone={() => {}} />
      </Ctx.Provider>,
    );
    const button = await screen.findByRole("button", { name: "Approve for printing" });
    fireEvent.click(button);
    await screen.findByText("This needs a click on its own button.");
    // Only reads went out (the project, the model's bytes); nothing that acts.
    const sent = invoke.mock.calls.filter(([c, a]) => c !== "project_file" && (c !== "api" || (a as { request: WindowRequest }).request.method !== "GET"));
    expect(sent).toHaveLength(0);
    vi.doUnmock("@tauri-apps/api/core");
    vi.doUnmock("@tauri-apps/api/event");

    // In the source: the approve call is made only inside a press handler.
    const page = SOURCES["../src/projects/ProjectPage.tsx"]!;
    const at = page.indexOf("server.approveDesignVersion(");
    expect(at).toBeGreaterThan(0);
    expect(page.lastIndexOf("onClick={onPress(", at)).toBeGreaterThan(page.lastIndexOf("</button>", at));
    for (const [name, text] of Object.entries(SOURCES)) {
      if (name.endsWith("ProjectPage.tsx")) continue;
      expect(text, name).not.toMatch(/\.approveDesignVersion\(/);
    }
  });

  test("import_refuses_bad_files_via_server", async () => {
    const summary: ProjectSummary = {
      project_id: P,
      name: "Amplifier knob",
      status: "active",
      designs: 1,
      files: 8,
      jobs: 1,
      notes: 1,
      bytes_total: 3_200_000,
      thumbnail_file_id: null,
      updated_at: "2026-12-03T11:30:00Z",
    };
    const refusal: WindowAnswer = {
      status: 422,
      body: JSON.stringify({ error: { code: "bad_project", message: "The entry models/../x is outside the project." } }),
    };
    const answers: (WindowAnswer | null)[] = [refusal, { status: 413, body: JSON.stringify({ error: { code: "too_large", message: "Too large." } }) }, null];
    const tray = fakeApi({
      api: () => Promise.resolve(ok({ projects: [summary] })),
      importProject: () => Promise.resolve(answers.shift() ?? null),
      projectFile: () => Promise.reject({ code: "not_found", message: "x" }),
    });
    const opened = vi.fn();
    show(tray, <ProjectsPage onOpen={opened} />);
    await screen.findByRole("button", { name: /Amplifier knob/ });
    const importButton = screen.getByRole("button", { name: /Import…/ });

    // The server refuses the archive: its words, and nothing opens.
    fireEvent.click(importButton);
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", "This file cannot be imported: The entry models/../x is outside the project.");
    // Too large.
    fireEvent.click(screen.getByRole("button", { name: /Import…/ }));
    await screen.findByText("This file is too large to import (over 4 GiB).");
    // Cancelled: nothing happens.
    fireEvent.click(screen.getByRole("button", { name: /Import…/ }));
    await waitFor(() => expect(tray.importProject).toHaveBeenCalledTimes(3));
    expect(opened).not.toHaveBeenCalled();
    // The window itself never sends an import route: the command does.
    expect(tray.api.mock.calls.every(([r]) => r.method === "GET")).toBe(true);

    // Taken: the new project opens.
    cleanup();
    const good = fakeApi({
      api: () => Promise.resolve(ok({ projects: [] })),
      importProject: () => Promise.resolve(ok({ project: { project_id: "prj_01JEZ3Q6V8C0000000000000P9" } }, 201)),
    });
    show(good, <ProjectsPage onOpen={opened} />);
    await screen.findByText(/No projects yet/);
    fireEvent.click(screen.getByRole("button", { name: /Import…/ }));
    await waitFor(() => expect(opened).toHaveBeenCalledWith("prj_01JEZ3Q6V8C0000000000000P9"));
  });

  test("delete_asks_naming_what_goes", async () => {
    const p = project();
    expect(deleteQuestion(p)).toBe(
      "This deletes its 1 design, 8 files (3.2 MB) and 1 note, and its folder on this PC. Its print history stays in Activity. This cannot be undone.",
    );
    expect(deleteQuestion({ designs: [], files: [], notes: [], jobs: [], bytes_total: 0 })).toBe(
      "This deletes the project and its folder on this PC. This cannot be undone.",
    );

    const inUse: WindowAnswer = { status: 409, body: JSON.stringify({ error: { code: "project_in_use", message: "A print from this project is still running." } }) };
    let deleteAnswer = inUse;
    const tray = fakeApi({
      api: (r: WindowRequest) => {
        if (r.method === "DELETE") return Promise.resolve(deleteAnswer);
        return Promise.resolve(ok({ project: p }));
      },
      projectFile: () => Promise.reject({ code: "not_found", message: "x" }),
    });
    const gone = vi.fn();
    show(tray, <ProjectPage projectId={P} onBack={() => {}} onGone={gone} />);
    await screen.findByRole("heading", { level: 1, name: "Amplifier knob" });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    // It asks first, naming what goes; nothing is sent yet.
    const question = screen.getByRole("alertdialog", { name: "Delete Amplifier knob?" });
    expect(question.textContent).toContain("Delete Amplifier knob?");
    expect(question.textContent).toContain("1 design, 8 files (3.2 MB) and 1 note");
    expect(question.textContent).toContain("Its print history stays in Activity.");
    expect(tray.api.mock.calls.filter(([r]) => r.method === "DELETE")).toHaveLength(0);
    // Keep it: nothing sent.
    fireEvent.click(within(question).getByRole("button", { name: "Keep it" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    // Delete, refused while in use: the server's words.
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete project" }));
    await screen.findByText("A print from this project is still running.");
    expect(gone).not.toHaveBeenCalled();
    // Then taken: back to the grid.
    deleteAnswer = ok({ deleted: true });
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Delete project" }));
    await waitFor(() => expect(gone).toHaveBeenCalledTimes(1));
    const deletes = tray.api.mock.calls.filter(([r]) => r.method === "DELETE").map(([r]) => r.path);
    expect(deletes).toEqual([`/v1/projects/${P}`, `/v1/projects/${P}`]);
  });

  test("rename_archive_and_notes_are_the_persons_routes", async () => {
    const p = project();
    const tray = trayFor(p);
    show(tray, <ProjectPage projectId={P} onBack={() => {}} onGone={() => {}} />);
    await screen.findByRole("heading", { level: 1, name: "Amplifier knob" });
    fireEvent.click(screen.getByRole("button", { name: "Rename" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Knob" } });
    fireEvent.submit(screen.getByRole("form", { name: "Rename project" }));
    fireEvent.click(await screen.findByRole("button", { name: "Archive" }));
    fireEvent.change(screen.getByLabelText("A new note"), { target: { value: "Printed in PETG." } });
    fireEvent.submit(screen.getByRole("form", { name: "Add a note" }));
    await waitFor(() => expect(tray.api.mock.calls.filter(([r]) => r.method !== "GET")).toHaveLength(3));
    expect(tray.api.mock.calls.filter(([r]) => r.method !== "GET").map(([r]) => [r.method, r.path, r.body])).toEqual([
      ["PATCH", `/v1/projects/${P}`, JSON.stringify({ name: "Knob" })],
      ["PATCH", `/v1/projects/${P}`, JSON.stringify({ status: "archived" })],
      ["POST", `/v1/projects/${P}/notes`, JSON.stringify({ text: "Printed in PETG." })],
    ]);
    expect(document.body.textContent).toContain("Never put a password or an access code here.");
  });
});
