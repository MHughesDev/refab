-- One agent-access switch, Limited or Full (W-10; ADR-0059;
-- docs/specs/configuration.md "Agent grants", safety-policy.md "Agent
-- access").
--
-- `agent_access`: the install's one level, `agents.access`, one row, `full`
-- by default. Human-only: written only by `PUT /v1/agents/access` from the
-- tray or a paired phone; never a settings layer key, never sent to a
-- bridge, never written by an agent or a tool.
CREATE TABLE agent_access (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    level      TEXT NOT NULL DEFAULT 'full' CHECK (level IN ('limited', 'full')),
    changed_at INTEGER
) STRICT;
INSERT INTO agent_access (id) VALUES (1);

-- Grants keep only identity: their scopes and printer lists are gone. Every
-- grant, the Refab Assistant's and Claude on this PC's included, follows
-- the level, and every agent reaches every printer.
ALTER TABLE agent_grants DROP COLUMN scopes;
ALTER TABLE agent_grants DROP COLUMN printers;

-- `last_used_at` on the grants list reads each agent's latest tool call.
CREATE INDEX activity_by_agent ON activity (actor_id, at) WHERE actor_kind = 'agent';
