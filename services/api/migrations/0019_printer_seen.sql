-- When the printer itself last answered (docs/specs/printers-api.md,
-- Printer `seen_at`): Unix seconds of the bridge's last telemetry for it,
-- or of its last state report that was neither `offline` nor `error`.
-- `NULL` until then. The device's `last_seen_at` is the PC's bridge; this
-- one stops when the printer is switched off or unplugged while the PC
-- stays online.
ALTER TABLE printer_shadow ADD COLUMN seen_at INTEGER;
