-- Separa o uso da API pública do uso por assinatura de uma mesma fonte.
-- Nos registros anteriores, o modo de cobrança continua vindo do provider.
ALTER TABLE request_usage ADD COLUMN metered_api INTEGER NOT NULL DEFAULT 0
    CHECK (metered_api IN (0, 1));

CREATE TABLE usage_daily_new (
    local_day             TEXT    NOT NULL CHECK (local_day GLOB
                              '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    access_provider       TEXT    NOT NULL CHECK (length(access_provider) > 0),
    model_provider        TEXT    NOT NULL CHECK (length(model_provider) > 0),
    model                 TEXT    NOT NULL CHECK (length(model) > 0),
    purpose               TEXT    NOT NULL CHECK (purpose IN ('conversation', 'title',
                              'hook_prompt', 'compaction_summary', 'commit_message', 'jev',
                              'auto_tag', 'turn_summary', 'palette_ask')),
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
    metered_api           INTEGER NOT NULL DEFAULT 0 CHECK (metered_api IN (0, 1)),
    PRIMARY KEY (local_day, access_provider, model_provider, model, purpose, pricing_tier,
                 currency, metered_api)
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
