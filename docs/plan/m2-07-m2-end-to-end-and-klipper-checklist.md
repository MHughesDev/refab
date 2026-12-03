# M2-07 · M2 end to end, and the hardware checklist for a Klipper or OctoPrint printer

**Milestone:** M2 · **Status:** planned · **Depends on:** M2-04, M2-05, M2-06

## Goal
Prove M2's exit criteria in tests/e2e with fake printers (a fake Marlin over USB, a fake Moonraker and a fake OctoPrint at once): add both network printers from the phone with keys; an agent queues two jobs with `best` and each lands on the right printer; one runs under auto-approve with no person, the other asks; a Stop on one ends auto-approve for that printer only; the kill switch stops everything and holds the queue; after a simulated bridge restart nothing is replayed. Write `docs/plan/hardware-checklist-network-printers.md` for the owner (a real Klipper or OctoPrint printer on the home network: discovery, the key, a first print, auto-approve on and off, unplugging the network) in the style of the Ender 3 checklist. Fix small gaps found on the way; report large ones.

## Owns (may create and change)
- tests/e2e/**, docs/plan/hardware-checklist-network-printers.md, the test-support seams the e2e needs (small, behind `test-support`)

## Done when (proof)
- [ ] The e2e scenarios above, each a named test
- [ ] `just check` passes
