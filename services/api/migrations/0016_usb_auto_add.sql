-- USB printers added as they are found (W-09; ADR-0058; docs/specs/
-- desktop-app.md "First run", docs/specs/configuration.md "First run").
--
-- `usb_auto_add`: the switch `printers.auto_add_usb`, one row, on by
-- default. Human-only and tray-only: written only by
-- `PUT /v1/printers/auto-add-usb` from the tray; never a settings layer key,
-- never sent to a bridge, never written by an agent.
CREATE TABLE usb_auto_add (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    enabled    INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    changed_at INTEGER
) STRICT;
INSERT INTO usb_auto_add (id) VALUES (1);

-- Each port the server added by itself, once: a port of a bridge listed here
-- is never added by itself again (a printer the person removed stays
-- removed). `first_name` is the name it was added with, until the model its
-- firmware reports names it (`named` 1); `noticed` 1 once the `Added …`
-- notice went out.
CREATE TABLE usb_auto_added (
    device_id     TEXT NOT NULL,
    discovery_key TEXT NOT NULL,
    printer_id    TEXT NOT NULL,
    first_name    TEXT NOT NULL,
    named         INTEGER NOT NULL DEFAULT 0 CHECK (named IN (0, 1)),
    noticed       INTEGER NOT NULL DEFAULT 0 CHECK (noticed IN (0, 1)),
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (device_id, discovery_key)
) STRICT;
