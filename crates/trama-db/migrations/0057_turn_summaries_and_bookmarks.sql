-- The summary of a finished turn and the bookmarks of the person's messages (#171), for the card
-- of the rail of messages, as the reference keeps a `TurnSummary` and the `user_message_bookmarks`
-- of each thread.
--
-- The request of the summary gets its own purpose in the usage tables, `turn_summary`. SQLite
-- cannot change a CHECK, so `request_usage` and `usage_daily` are rebuilt with the new name
-- allowed, keeping every row, its id and the indexes, as in 0054.
--
-- A turn keeps one summary, the last one generated. A bookmark marks one message. Removing the
-- turn or the message, as an edit of an earlier prompt or the deletion of the thread does, takes
-- them along.

CREATE TABLE IF NOT EXISTS turn_summaries (
    turn_id    BLOB    PRIMARY KEY REFERENCES turns (id) ON DELETE CASCADE,
    summary    TEXT    NOT NULL CHECK (trim(summary) <> ''),
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS message_bookmarks (
    message_id BLOB    PRIMARY KEY REFERENCES messages (id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE request_usage_new (
    id                    INTEGER PRIMARY KEY,
    thread_id             BLOB,
    turn_id               BLOB    REFERENCES turns (id),
    round                 INTEGER CHECK (round >= 0),
    attempt               INTEGER NOT NULL CHECK (attempt >= 0),
    purpose               TEXT    NOT NULL CHECK (purpose IN ('conversation', 'title',
                              'hook_prompt', 'compaction_summary', 'commit_message', 'jev',
                              'auto_tag', 'turn_summary')),
    access_provider       TEXT    NOT NULL CHECK (length(access_provider) > 0),
    model_provider        TEXT    NOT NULL CHECK (length(model_provider) > 0),
    model                 TEXT    NOT NULL CHECK (length(model) > 0),
    input_tokens          INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens         INTEGER NOT NULL CHECK (output_tokens >= 0),
    cache_read_tokens     INTEGER NOT NULL CHECK (cache_read_tokens >= 0),
    cache_write_5m_tokens INTEGER NOT NULL CHECK (cache_write_5m_tokens >= 0),
    cache_write_1h_tokens INTEGER NOT NULL CHECK (cache_write_1h_tokens >= 0),
    pricing_tier          TEXT    NOT NULL CHECK (pricing_tier IN
                              ('standard', 'long_context', 'fast')),
    requested_ttl         TEXT    CHECK (requested_ttl IN ('5m', '1h')),
    requested_at          INTEGER NOT NULL,
    local_day             TEXT    NOT NULL CHECK (local_day GLOB
                              '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    cache_print           TEXT,
    explicit_cache_marker INTEGER CHECK (explicit_cache_marker IN (0, 1)
                              AND (cache_print IS NULL) = (explicit_cache_marker IS NULL)),
    currency              TEXT    NOT NULL DEFAULT '',
    acp_agent             INTEGER NOT NULL DEFAULT 0 CHECK (acp_agent IN (0, 1)),
    CHECK ((turn_id IS NULL) = (round IS NULL)),
    CHECK (turn_id IS NULL OR thread_id IS NOT NULL)
) STRICT;

INSERT INTO request_usage_new (id, thread_id, turn_id, round, attempt, purpose, access_provider,
    model_provider, model, input_tokens, output_tokens, cache_read_tokens, cache_write_5m_tokens,
    cache_write_1h_tokens, pricing_tier, requested_ttl, requested_at, local_day, cache_print,
    explicit_cache_marker, currency, acp_agent)
SELECT id, thread_id, turn_id, round, attempt, purpose, access_provider, model_provider, model,
    input_tokens, output_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens,
    pricing_tier, requested_ttl, requested_at, local_day, cache_print, explicit_cache_marker,
    currency, acp_agent
FROM request_usage;

DROP TABLE request_usage;
ALTER TABLE request_usage_new RENAME TO request_usage;

CREATE INDEX request_usage_thread ON request_usage (thread_id, local_day);
CREATE INDEX request_usage_day ON request_usage (local_day);
CREATE INDEX request_usage_latest_conversation
    ON request_usage (thread_id, requested_at DESC, id DESC) WHERE purpose = 'conversation';

CREATE TABLE usage_daily_new (
    local_day             TEXT    NOT NULL CHECK (local_day GLOB
                              '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    access_provider       TEXT    NOT NULL CHECK (length(access_provider) > 0),
    model_provider        TEXT    NOT NULL CHECK (length(model_provider) > 0),
    model                 TEXT    NOT NULL CHECK (length(model) > 0),
    purpose               TEXT    NOT NULL CHECK (purpose IN ('conversation', 'title',
                              'hook_prompt', 'compaction_summary', 'commit_message', 'jev',
                              'auto_tag', 'turn_summary')),
    pricing_tier          TEXT    NOT NULL CHECK (pricing_tier IN
                              ('standard', 'long_context', 'fast')),
    currency              TEXT    NOT NULL,
    request_count         INTEGER NOT NULL CHECK (request_count >= 0),
    input_tokens          INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens         INTEGER NOT NULL CHECK (output_tokens >= 0),
    cache_read_tokens     INTEGER NOT NULL CHECK (cache_read_tokens >= 0),
    cache_write_5m_tokens INTEGER NOT NULL CHECK (cache_write_5m_tokens >= 0),
    cache_write_1h_tokens INTEGER NOT NULL CHECK (cache_write_1h_tokens >= 0),
    cache_write_requests  INTEGER NOT NULL CHECK (cache_write_requests >= 0),
    reported_cost         REAL    CHECK (reported_cost >= 0),
    acp_agent             INTEGER NOT NULL DEFAULT 0 CHECK (acp_agent IN (0, 1)),
    PRIMARY KEY (local_day, access_provider, model_provider, model, purpose, pricing_tier,
                 currency)
) STRICT;

INSERT INTO usage_daily_new (local_day, access_provider, model_provider, model, purpose,
    pricing_tier, currency, request_count, input_tokens, output_tokens, cache_read_tokens,
    cache_write_5m_tokens, cache_write_1h_tokens, cache_write_requests, reported_cost, acp_agent)
SELECT local_day, access_provider, model_provider, model, purpose, pricing_tier, currency,
    request_count, input_tokens, output_tokens, cache_read_tokens, cache_write_5m_tokens,
    cache_write_1h_tokens, cache_write_requests, reported_cost, acp_agent
FROM usage_daily;

DROP TABLE usage_daily;
ALTER TABLE usage_daily_new RENAME TO usage_daily;
