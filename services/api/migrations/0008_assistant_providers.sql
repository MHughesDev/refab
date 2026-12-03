-- The Assistant's model provider (M1-30; ADR-0038; configuration.md
-- "Assistant", app-socket.md "Model providers" and "Check connection").
-- Times are Unix seconds (UTC). No secret is ever stored here: both model
-- API keys are in the secret store (`model-api-key`,
-- `openai-compatible-api-key`, the second with the origin it is bound to).

-- The settings gain the provider, its address and a version each change
-- raises; `model` grows to the OpenAI-compatible length (128). SQLite
-- cannot change a CHECK, so the table is made again with the same rows.
CREATE TABLE assistant_settings_new (
    singleton           INTEGER PRIMARY KEY CHECK (singleton = 1),
    provider            TEXT NOT NULL DEFAULT 'anthropic'
                        CHECK (provider IN ('anthropic', 'openai_compatible', 'none')),
    base_url            TEXT CHECK (base_url IS NULL OR length(base_url) BETWEEN 1 AND 2048),
    model               TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 128),
    monthly_cap_tokens  INTEGER NOT NULL CHECK (monthly_cap_tokens BETWEEN 1 AND 1000000000000),
    retention_days      INTEGER NOT NULL CHECK (retention_days BETWEEN 1 AND 3650),
    version             INTEGER NOT NULL DEFAULT 1 CHECK (version >= 1),
    updated_at          INTEGER NOT NULL,
    CHECK (provider != 'openai_compatible' OR base_url IS NOT NULL)
) STRICT;
INSERT INTO assistant_settings_new
    (singleton, provider, base_url, model, monthly_cap_tokens, retention_days, version, updated_at)
SELECT singleton, 'anthropic', NULL, model, monthly_cap_tokens, retention_days, 1, updated_at
FROM assistant_settings;
DROP TABLE assistant_settings;
ALTER TABLE assistant_settings_new RENAME TO assistant_settings;

-- A month whose count holds an estimate (a provider that reported no
-- usage, or only part of it): marked until the month ends.
ALTER TABLE assistant_usage ADD COLUMN estimated INTEGER NOT NULL DEFAULT 0
    CHECK (estimated IN (0, 1));

-- The last Check connection, with the settings it checked (owner: system).
-- A change of provider, address or model deletes it.
CREATE TABLE assistant_check (
    singleton   INTEGER PRIMARY KEY CHECK (singleton = 1),
    provider    TEXT NOT NULL,
    base_url    TEXT,
    model       TEXT NOT NULL,
    outcome     TEXT NOT NULL CHECK (outcome IN ('works', 'no_tool_calls', 'key_refused', 'unreachable')),
    detail      TEXT,
    message     TEXT NOT NULL,
    checked_at  INTEGER NOT NULL
) STRICT;
