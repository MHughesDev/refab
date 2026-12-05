-- The remote link's settings (R-01; ADR-0055; docs/specs/remote-link.md,
-- docs/specs/configuration.md "Remote link"). One row. Human-only and
-- tray-only: written only by `POST /v1/remote-link` from the tray (and
-- turned off by the kill switch); never a settings layer key, never sent
-- to a bridge, never written by an agent. Nothing here is a secret: the
-- link keys and secrets are held with DPAPI in the secret store.
CREATE TABLE remote_link (
    id           INTEGER PRIMARY KEY CHECK (id = 1),
    enabled      INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    port         INTEGER NOT NULL DEFAULT 47102 CHECK (port BETWEEN 1 AND 65535),
    stun_servers TEXT    NOT NULL DEFAULT '["stun.cloudflare.com:3478","stun.l.google.com:19302"]',
    port_mapping INTEGER NOT NULL DEFAULT 1 CHECK (port_mapping IN (0, 1)),
    changed_at   INTEGER
);
INSERT INTO remote_link (id) VALUES (1);
