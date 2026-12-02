-- M1-07 · API foundation: accounts, agent grants, fleet, settings, files,
-- activity log (ADR-0009: shared schema, account_id, row-level security).
--
-- Run by `refab-api migrate` as the schema owner (DATABASE_URL_DIRECT).
-- The API itself connects (DATABASE_URL) as a login role that is a member of
-- `refab_app`: not the owner, not a superuser, no BYPASSRLS. Create it once
-- per environment, for example:
--   CREATE ROLE refab_api LOGIN PASSWORD '…' IN ROLE refab_app;
--
-- Rules every table in `public` follows (checked by the tests
-- `every_table_has_account_id` and `rls_blocks_cross_account_*`):
--   * an `account_id text NOT NULL` column;
--   * ENABLE and FORCE ROW LEVEL SECURITY;
--   * a policy that admits a row only when its account_id equals the
--     transaction's `app.account_id` (set with SET LOCAL per request);
--   * references to other tenant tables are composite (account_id, id), so a
--     row can never point at another account's row.

-- Roles -----------------------------------------------------------------------
DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'refab_app') THEN
        CREATE ROLE refab_app NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
    END IF;
    -- Owns the one SECURITY DEFINER function that maps a sign-in to its
    -- account. refab_app is never a member of it.
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'refab_identity') THEN
        CREATE ROLE refab_identity NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE;
    END IF;
END
$$;

-- The migration runner must be able to hand the function to refab_identity.
-- (A superuser already can; a CREATEROLE owner holds ADMIN on the role it made.)
DO $$
BEGIN
    IF NOT pg_has_role(current_user, 'refab_identity', 'MEMBER') THEN
        EXECUTE format('GRANT refab_identity TO %I', current_user);
    END IF;
END
$$;

REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO refab_app, refab_identity;

-- The tenant of the current transaction ('' when unset: matches no row).
CREATE FUNCTION refab_account() RETURNS text
    LANGUAGE sql STABLE
    AS $$ SELECT coalesce(current_setting('app.account_id', true), '') $$;

-- Accounts --------------------------------------------------------------------
CREATE TABLE accounts (
    account_id  text PRIMARY KEY CHECK (account_id ~ '^acc_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE users (
    account_id  text NOT NULL REFERENCES accounts (account_id),
    user_id     text NOT NULL CHECK (user_id ~ '^usr_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    -- The identity provider's issuer and subject (OIDC `iss`, `sub`).
    issuer      text NOT NULL,
    subject     text NOT NULL,
    email       text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id),
    UNIQUE (account_id, user_id),
    UNIQUE (issuer, subject)
);

-- Agent grants (configuration spec, "Agent grants"). One per agent
-- connection; the Refab Assistant's is created at sign-up.
CREATE TABLE agent_grants (
    account_id          text NOT NULL REFERENCES accounts (account_id),
    agent_id            text NOT NULL CHECK (agent_id ~ '^agt_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    kind                text NOT NULL CHECK (kind IN ('assistant', 'mcp')),
    -- The OAuth client the agent's access tokens name (`client_id`).
    oauth_client_id     text NOT NULL,
    name                text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    scopes              jsonb NOT NULL,
    printers            jsonb,
    monthly_credit_cap  integer CHECK (monthly_credit_cap >= 0),
    revoked             boolean NOT NULL DEFAULT false,
    suspended           boolean NOT NULL DEFAULT false,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (agent_id),
    UNIQUE (account_id, agent_id),
    UNIQUE (account_id, oauth_client_id)
);
CREATE UNIQUE INDEX agent_grants_one_assistant ON agent_grants (account_id) WHERE kind = 'assistant';

-- Fleet -----------------------------------------------------------------------
-- Paired bridges ("devices"). Pairing itself is the Device Hub's (M1-08).
CREATE TABLE devices (
    account_id      text NOT NULL REFERENCES accounts (account_id),
    device_id       text NOT NULL CHECK (device_id ~ '^dev_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    name            text NOT NULL,
    -- The bridge's Ed25519 public key (64 hex), pinned at pairing.
    public_key      text,
    -- Bumped on every settings change that reaches this bridge (config.sync).
    config_version  bigint NOT NULL DEFAULT 0,
    online          boolean NOT NULL DEFAULT false,
    last_seen_at    timestamptz,
    revoked_at      timestamptz,
    created_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (device_id),
    UNIQUE (account_id, device_id)
);

-- Printers. The access code is never here: it is relayed once to the bridge
-- inside `printer.add` and stored only there (DPAPI).
CREATE TABLE printers (
    account_id      text NOT NULL REFERENCES accounts (account_id),
    printer_id      text NOT NULL CHECK (printer_id ~ '^prn_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    device_id       text NOT NULL,
    name            text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    driver          text NOT NULL CHECK (driver ~ '^[a-z0-9_]{1,32}$'),
    connection      jsonb NOT NULL,
    discovery_key   text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    removed_at      timestamptz,
    PRIMARY KEY (printer_id),
    UNIQUE (account_id, printer_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices (account_id, device_id)
);

-- The shadow copy of each printer's state, replaced from the bridge's
-- reports (ADR-0004). The cloud never decides it on its own.
CREATE TABLE printer_shadow (
    account_id      text NOT NULL,
    printer_id      text NOT NULL,
    state           jsonb NOT NULL,
    local_settings  jsonb NOT NULL,
    telemetry       jsonb,
    job_id          text,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (printer_id),
    FOREIGN KEY (account_id, printer_id) REFERENCES printers (account_id, printer_id)
);

-- Settings (ADR-0010) ---------------------------------------------------------
-- One row per layer: the keys it overrides. `scope_id` is the account,
-- device, printer, location or job the layer belongs to.
CREATE TABLE settings_layers (
    account_id  text NOT NULL REFERENCES accounts (account_id),
    scope       text NOT NULL CHECK (scope IN ('account', 'location', 'bridge', 'printer', 'job')),
    scope_id    text NOT NULL,
    settings    jsonb NOT NULL DEFAULT '{}'::jsonb,
    version     bigint NOT NULL DEFAULT 0,
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (scope, scope_id),
    UNIQUE (account_id, scope, scope_id)
);

-- Every accepted change, with its actor: history and revert. Append-only.
CREATE TABLE settings_versions (
    account_id       text NOT NULL REFERENCES accounts (account_id),
    scope            text NOT NULL,
    scope_id         text NOT NULL,
    version          bigint NOT NULL CHECK (version >= 1),
    settings         jsonb NOT NULL,
    writes           jsonb NOT NULL,
    actor_kind       text NOT NULL CHECK (actor_kind IN ('user', 'agent', 'detection', 'system')),
    actor_id         text,
    reverts_version  bigint,
    created_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (scope, scope_id, version),
    FOREIGN KEY (account_id, scope, scope_id) REFERENCES settings_layers (account_id, scope, scope_id)
);

-- Files -----------------------------------------------------------------------
-- Metadata only; bytes go straight to object storage through presigned URLs.
CREATE TABLE files (
    account_id       text NOT NULL REFERENCES accounts (account_id),
    file_id          text NOT NULL CHECK (file_id ~ '^fil_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    kind             text NOT NULL CHECK (kind IN ('photo', 'scan', 'mesh', 'cad', 'gcode', 'render', 'other')),
    name             text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 255),
    content_type     text,
    object_key       text NOT NULL UNIQUE,
    status           text NOT NULL CHECK (status IN ('pending', 'uploaded', 'deleted')),
    size_bytes       bigint,
    created_by_kind  text NOT NULL CHECK (created_by_kind IN ('user', 'agent', 'system')),
    created_by_id    text,
    created_at       timestamptz NOT NULL DEFAULT now(),
    uploaded_at      timestamptz,
    PRIMARY KEY (file_id),
    UNIQUE (account_id, file_id)
);

-- Activity log ----------------------------------------------------------------
-- Every agent action and policy decision: actor, action, printer, result.
-- Append-only for the API. Never holds a secret.
CREATE TABLE activity (
    account_id   text NOT NULL REFERENCES accounts (account_id),
    activity_id  text NOT NULL CHECK (activity_id ~ '^act_[0-7][0-9A-HJKMNP-TV-Z]{25}$'),
    at           timestamptz NOT NULL DEFAULT now(),
    actor_kind   text NOT NULL CHECK (actor_kind IN ('user', 'agent', 'bridge', 'system')),
    actor_id     text,
    action       text NOT NULL,
    printer_id   text,
    subject      text,
    result       text NOT NULL CHECK (result IN ('ok', 'refused', 'error')),
    detail       jsonb NOT NULL DEFAULT '{}'::jsonb,
    PRIMARY KEY (activity_id)
);
CREATE INDEX activity_by_account_time ON activity (account_id, at DESC);

-- Row-level security on every table ---------------------------------------------
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'accounts', 'users', 'agent_grants', 'devices', 'printers', 'printer_shadow',
        'settings_layers', 'settings_versions', 'files', 'activity'
    ] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant ON %I USING (account_id = refab_account()) '
            'WITH CHECK (account_id = refab_account())', t);
    END LOOP;
END
$$;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    accounts, users, agent_grants, devices, printers, printer_shadow, settings_layers, files
    TO refab_app;
-- History and the activity log are append-only for the API.
GRANT SELECT, INSERT ON settings_versions, activity TO refab_app;

-- Sign-in lookup ------------------------------------------------------------------
-- Maps an identity provider subject to its user and account before the
-- request knows its tenant. It sees exactly one row: the one for this issuer
-- and subject. It runs as refab_identity, which may read `users` and nothing
-- else, and which the API's role cannot become.
GRANT SELECT ON users TO refab_identity;
CREATE POLICY identify ON users FOR SELECT TO refab_identity USING (true);

CREATE FUNCTION refab_identify(p_issuer text, p_subject text)
    RETURNS TABLE (account_id text, user_id text)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, public
    AS $$
        SELECT u.account_id, u.user_id FROM public.users u
        WHERE u.issuer = p_issuer AND u.subject = p_subject
    $$;
ALTER FUNCTION refab_identify(text, text) OWNER TO refab_identity;
REVOKE ALL ON FUNCTION refab_identify(text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION refab_identify(text, text) TO refab_app;
