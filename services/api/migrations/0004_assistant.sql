-- The Refab Assistant (M1-14; docs/specs/app-socket.md, configuration.md
-- "Assistant"): its settings, the install's one conversation, summaries and
-- the monthly usage meter. Times are Unix seconds (UTC). No secret is ever
-- stored here: the model API key is in the secret store (`model-api-key`).

-- The Assistant's settings (owner: user). One row, written at migration
-- with the defaults; only a person changes it.
CREATE TABLE assistant_settings (
    singleton           INTEGER PRIMARY KEY CHECK (singleton = 1),
    model               TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 64),
    monthly_cap_tokens  INTEGER NOT NULL CHECK (monthly_cap_tokens BETWEEN 1 AND 1000000000000),
    retention_days      INTEGER NOT NULL CHECK (retention_days BETWEEN 1 AND 3650),
    updated_at          INTEGER NOT NULL
) STRICT;
INSERT INTO assistant_settings (singleton, model, monthly_cap_tokens, retention_days, updated_at)
VALUES (1, 'claude-sonnet-5-5', 5000000, 90, unixepoch());

-- The conversation, in order. `content` is the model API's content blocks
-- (a JSON array) as sent or received: `user` (a person's message, a card
-- action or a file), `assistant` (one model turn, thinking blocks
-- included), `tool_results` (the results of that turn's tool calls) and
-- `note` (a short note from a job or settings event). `text` is what people
-- see (`user` and `assistant` only); `author` is `tray`, `phone:<id>` or
-- `assistant`.
CREATE TABLE assistant_messages (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id  TEXT NOT NULL CHECK (length(message_id) BETWEEN 1 AND 64),
    role        TEXT NOT NULL CHECK (role IN ('user', 'assistant', 'tool_results', 'note')),
    author      TEXT,
    content     TEXT NOT NULL CHECK (json_valid(content) AND json_type(content) = 'array'),
    text        TEXT,
    created_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX assistant_messages_created ON assistant_messages (created_at);

-- Summaries of the older part of the conversation: each replaces every
-- message up to and including `covers_through` in later model requests.
CREATE TABLE assistant_summaries (
    summary_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    covers_through  INTEGER NOT NULL,
    text            TEXT NOT NULL,
    created_at      INTEGER NOT NULL
) STRICT;

-- Where the history the model sees last changed at its start (a summary or
-- a retention cut): thinking blocks of messages up to `strip_thinking_through`
-- are not sent again.
CREATE TABLE assistant_context (
    singleton               INTEGER PRIMARY KEY CHECK (singleton = 1),
    strip_thinking_through  INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO assistant_context (singleton, strip_thinking_through) VALUES (1, 0);

-- Tokens used per calendar month in UTC (owner: system).
CREATE TABLE assistant_usage (
    month       TEXT PRIMARY KEY CHECK (month GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]'),
    tokens      INTEGER NOT NULL DEFAULT 0 CHECK (tokens >= 0),
    requests    INTEGER NOT NULL DEFAULT 0 CHECK (requests >= 0),
    updated_at  INTEGER NOT NULL
) STRICT;
