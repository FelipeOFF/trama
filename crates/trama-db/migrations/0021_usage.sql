-- O registro de uso (J19, J20, J41, J42 e J44 do grill do M5). Cada request ao modelo deixa uma
-- linha em `request_usage`, com a thread, o turno, a rodada e a tentativa quando é de um turno, e
-- soma na linha do dia em `usage_daily`, na mesma transação. O dia é a data local do momento do
-- request, que o runtime calcula no fuso da pessoa e grava já como `AAAA-MM-DD`. A gravação de
-- cache fica nas duas parcelas, a de 5 min e a de 1 h. A tabela diária não tem thread: apagar uma
-- thread apaga os registros dela, e o dia continua. As tabelas nascem vazias, sem os `turns`
-- antigos; `usage_state` guarda desde quando o Trama registra (`tracking_since`, gravado na
-- abertura que roda esta migration) e o dia da última poda. Os turnos ganham as duas parcelas,
-- vazias nos turnos gravados antes.

CREATE TABLE request_usage (
    id                    INTEGER PRIMARY KEY,
    thread_id             BLOB    REFERENCES threads (id),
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
    CHECK ((turn_id IS NULL) = (round IS NULL)),
    CHECK (turn_id IS NULL OR thread_id IS NOT NULL)
) STRICT;

CREATE INDEX request_usage_thread ON request_usage (thread_id);

CREATE TABLE usage_daily (
    local_day             TEXT    NOT NULL CHECK (local_day GLOB
                              '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    access_provider       TEXT    NOT NULL CHECK (length(access_provider) > 0),
    model_provider        TEXT    NOT NULL CHECK (length(model_provider) > 0),
    model                 TEXT    NOT NULL CHECK (length(model) > 0),
    purpose               TEXT    NOT NULL CHECK (purpose IN ('conversation', 'title',
                              'hook_prompt', 'compaction_summary', 'commit_message', 'jev')),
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
    PRIMARY KEY (local_day, access_provider, model_provider, model, purpose, pricing_tier,
                 currency)
) STRICT;

CREATE TABLE usage_state (
    singleton      INTEGER PRIMARY KEY CHECK (singleton = 1),
    tracking_since INTEGER NOT NULL,
    last_prune_day TEXT    CHECK (last_prune_day GLOB
                       '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]')
) STRICT;

ALTER TABLE turns ADD COLUMN cache_write_5m_tokens INTEGER CHECK (cache_write_5m_tokens >= 0);
ALTER TABLE turns ADD COLUMN cache_write_1h_tokens INTEGER CHECK (cache_write_1h_tokens >= 0
    AND (cache_write_5m_tokens IS NULL) = (cache_write_1h_tokens IS NULL));
