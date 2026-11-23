-- Os ajustes do registro de uso da revisão do M5 (J24, J41, J21 e J43 do grill do M5).
--
-- `request_usage` é refeita sem a referência de `thread_id` a `threads`: o hook `prompt` do
-- primeiro prompt pede ao modelo antes de a thread nascer, e o registro guarda a thread dele
-- assim mesmo. Uma thread que não chega a nascer, recusada pelo `UserPromptSubmit`, fica só no
-- dia; a visão por thread mostra só as threads que existem, e apagar uma thread continua apagando
-- os registros dela.
--
-- A coluna `acp_agent`, no registro e na tabela diária, marca os tokens que um agente ACP informou:
-- a gravação de cache deles é presumida em 5 min, e o custo calculado sai como estimativa mesmo
-- depois que o agente sai das settings. Os registros anteriores ficam sem a marca.
--
-- `usage_state` guarda também o primeiro dia que a última poda manteve: uma retenção reduzida no
-- mesmo dia poda de novo na próxima gravação.
--
-- Os índices pelo dia local servem à poda e à leitura por período, e o da thread com o dia, à
-- visão de uma thread.

CREATE TABLE request_usage_new (
    id                    INTEGER PRIMARY KEY,
    thread_id             BLOB,
    turn_id               BLOB    REFERENCES turns (id),
    round                 INTEGER CHECK (round >= 0),
    attempt               INTEGER NOT NULL CHECK (attempt >= 0),
    purpose               TEXT    NOT NULL CHECK (purpose IN ('conversation', 'title',
                              'hook_prompt', 'compaction_summary', 'commit_message', 'jev')),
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
    explicit_cache_marker, currency)
SELECT id, thread_id, turn_id, round, attempt, purpose, access_provider, model_provider, model,
    input_tokens, output_tokens, cache_read_tokens, cache_write_5m_tokens, cache_write_1h_tokens,
    pricing_tier, requested_ttl, requested_at, local_day, cache_print, explicit_cache_marker,
    currency
FROM request_usage;

DROP TABLE request_usage;
ALTER TABLE request_usage_new RENAME TO request_usage;

CREATE INDEX request_usage_thread ON request_usage (thread_id, local_day);
CREATE INDEX request_usage_day ON request_usage (local_day);
CREATE INDEX agent_turn_costs_day ON agent_turn_costs (local_day);

ALTER TABLE usage_daily ADD COLUMN acp_agent INTEGER NOT NULL DEFAULT 0
    CHECK (acp_agent IN (0, 1));

ALTER TABLE usage_state ADD COLUMN last_prune_kept_from TEXT CHECK (last_prune_kept_from GLOB
    '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]');
