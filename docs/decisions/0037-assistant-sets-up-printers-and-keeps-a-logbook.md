# The Assistant sets up printers with the person, and each printer keeps a logbook

## Status
Accepted (2026-12-03). The owner's product decision. Supersedes the rule in ADR-0033 that an agent never writes a printer's profile (`machine.*`): the profile's set-up facts become changeable by the Assistant, and its safety values do not. Extends ADR-0021, ADR-0029 and ADR-0035. CLAUDE.md rule 6 is unchanged and binding.

## Context and Problem Statement
The owner:
- Log what the person has to do by hand. Whenever they do something in person on a printer or to the set-up, Refab should try to record it.
- The person can tell the agent, or change it themselves in the app.
- The agent should be able to update any printer's details.
- It should know how to set printers up, be able to change anything in the system and its configuration, and help the person along the way.

Today a printer's profile can only be changed by the person, in a form (ADR-0033). Nothing records physical work: a nozzle swap, levelling, a new bed surface, a firmware flash. And the Assistant can read settings but change none of them. It can only point the person to the setting.

The limit is CLAUDE.md rule 6: agents, the Assistant included, cannot change safety settings or permissions, including the approval mode; only the person can, through human-only UI.

How can the Assistant do almost everything, without crossing that line?

## Decision Drivers
- The owner wants an influential, knowledgeable Assistant, and the least manual work for the person.
- Rule 6, and the three safety layers (ADR-0005), unchanged.
- **Honest data:** every value says where it came from, and the person can see and undo what the Assistant changed.
- Physical work is mostly invisible to software, so record what the person says, and infer what detection shows.

## Considered Options
1. **Split every setting into two classes. The Assistant changes set-up settings directly, logged and undoable by the person. It prepares safety settings as a filled-in card that only the person's tap applies. Each printer gets a logbook, fed by the person, by the Assistant and by detection** (chosen).
2. Let the Assistant change every setting. Breaks rule 6: a model could raise a temperature cap or turn on auto-approve.
3. Keep the Assistant read-only and give the person more forms. Against the owner's direction.

## Decision Outcome
Chosen: option 1.

**Two classes of setting.**
- **Set-up (the Assistant may change it):** what the printer *is* and what is on it.
  - name, location and notes;
  - nozzle diameter and material;
  - hotend and extruder type;
  - probe and levelling method, and whether a mesh is saved;
  - bed surface;
  - materials loaded, per slot;
  - maximum speeds and accelerations used for slicing;
  - calibration values: flow, e-steps as recorded, shrinkage, fit clearances, hole compensation;
  - maintenance reminders;
  - camera settings;
  - the materials library;
  - the slicer profile choices that are not limits.

  The Assistant changes these with `update_printer_setup`, for one printer or several at once. Every change:
  - is a settings version, with the Assistant as the actor and the person's words that led to it as the reason;
  - shows on the printer's page and in its logbook, with **Undo** for the person;
  - is never applied to a printer by itself: the change records how the printer is, and touches nothing on it.
- **Safety and permission (only the person changes it):**
  - the temperature caps and the build volume the policy checks;
  - the approval mode, auto-approve and its limits, and the "Allow auto-approve" tick;
  - allowed remote actions and raw G-code;
  - queue auto-start, schedules and quiet hours;
  - start and end G-code;
  - the slicer program's path, because it chooses a program Refab runs;
  - the Assistant's usage cap;
  - agent grants and their scopes, paired phones, and the kill switch;
  - every secret.

  The Assistant may **prepare** any of these. `request_settings_change` still changes nothing, but now places the human-only `SettingsCard` **filled in with the proposed values**, showing each value as now and as proposed, with the Assistant's reason. Only the person's tap saves it; `Not now` discards it. Tray-only fields (the tick, grants, phones) are prepared as a pointer to the Windows app. Secrets are never proposed: the Assistant places the `SecureInput` card, and the value never passes through it.
- **What the policy trusts (rule 5).** The policy checks the nozzle and the loaded material when deciding a start.
  - Under `always_ask`, a value the Assistant set is used, and the approval card shows its source ("told the Assistant").
  - Under `auto_approve` (M2), a value the policy relies on that was last set by an agent and not yet confirmed by a person makes the start `needs_human`.
  - A person confirms such a value with one tap on the printer's page, or by approving any start that shows it.

**The printer logbook.** A per-printer timeline of what happened to the printer itself:
- **Kinds:** levelled, nozzle changed, hotend or part replaced, filament loaded or unloaded, bed surface changed, cleaned, calibrated, firmware updated, moved, problem, maintenance, note.
- **Each entry** has a time, a kind, a short text, the settings changes it caused, and its source:
  - **you in the app**;
  - **you, told to the Assistant**;
  - **detected**;
  - **suggested**: the Assistant's inference, not yet confirmed.
- **Where entries come from:**
  - **The person in the app or the Windows app:** `Log a change` on the printer's page, with one-tap kinds and an optional line.
  - **The person telling the Assistant** ("I swapped to a 0.6 hardened nozzle and relevelled"): the Assistant writes the entries (`log_printer_event`) and the matching set-up changes (`update_printer_setup`) together, and says what it changed in one line.
  - **Detection** (ADR-0033's read-only queries, on connect and when idle):
    - a new firmware version or build;
    - a changed bed mesh, probe offset, steps per mm or limits;
    - a printer seen on a new port;
    - a power cycle;
    - a filament runout;
    - a print the firmware stopped.

    Each is logged as **detected**. Where it suggests hand work ("the bed mesh changed"), the logbook shows `Did you relevel?` with Yes / No for the person. The Assistant asks the same in chat when it next talks about that printer.
- **What uses it:**
  - counters for maintenance reminders (prints since levelling, hours on this nozzle);
  - the Assistant, which reads the logbook (`get_printer_log`) when it plans, slices or troubleshoots;
  - the person, on the printer page and in the Windows app (with filters).
- **Records:** logbook entries are records, not settings. The person can edit or delete any entry; the Assistant can only add, and correct its own. Entries are kept with the install's data and its back-up.

**Knowing how to set up printers.**
- The Assistant gets a **set-up guide library**: short, plain guides we write and ship under MIT. They cover:
  - each supported firmware and family (Marlin, Klipper, Prusa, Bambu, and the M2 drivers);
  - first set-up;
  - levelling methods;
  - nozzle and hotend swaps;
  - e-steps and flow;
  - PID tuning, first layer and bed surfaces;
  - materials and their temperatures;
  - common faults, step by step.
- It reads them with `search_setup_guides` and `read_setup_guide`, alongside the printer's effective profile and logbook and its own knowledge.
- No third-party wiki text is copied in. Guides cite their sources by link.
- Steps that move or heat a printer (homing, heating, levelling probes, PID tuning) run only through the existing tools and policy, with their approvals. Guided calibration routines that need firmware commands outside the M1-18 controls are a later package: each will be a named, gate-allowlisted routine started by a person.

**The rest of the system.** The same two classes apply to every install setting:
- **The Assistant may change:** the materials library, maintenance reminders, project organisation, notification preferences, the scan tier pin, and display preferences.
- **Only the person may change:** everything safety, permission or secret listed above, and anything that picks a program to run.
- The Windows app and the phone show both kinds with the same source marks.

### Consequences
- **Good:** the person can say what they did and the Assistant keeps every printer's record right; detection fills gaps; the Assistant plans with real data.
- **Good:** rule 6 holds. The Assistant can prepare any change, but a safety change is always the person's tap.
- **Good:** every Assistant change is visible, attributed and undoable.
- **Bad:** more settings history and logbook storage, which is small.
- **Bad:** the Assistant can record a wrong set-up fact. The person sees it with its source and can undo it. Under auto-approve such a value needs the person's confirmation first.
- **Bad:** the guides are ours to write and keep current.

## More Information
Specs to change before code (package M1-25):
- `configuration.md`: each key's class, and the new `assistant` owner;
- `mcp-tools.md`: `update_printer_setup`, `log_printer_event`, `get_printer_log`, `search_setup_guides`, `read_setup_guide`, and `request_settings_change` placing a filled-in card;
- `safety-policy.md`: the classes, and the auto-approve confirmation rule;
- `app-socket.md`: the `SettingsCard` proposal;
- new `printer-logbook.md`;
- `app-ui.md` and `desktop-app.md`: the logbook, `Log a change`, Undo and the proposal card.
