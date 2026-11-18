-- Categorias de falha do M3 (F08): as 14 da referência, mais `network` e `internal`. A SQLite não
-- troca um CHECK com ALTER TABLE, então a tabela `turns` é refeita com o mesmo schema e a lista nova,
-- pelo procedimento da SQLite; o índice e o trigger dela voltam iguais. A categoria antiga `auth`
-- vira `authentication`, e as outras mantêm o nome.

CREATE TABLE turns_new (
    id                 BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id          BLOB    NOT NULL REFERENCES threads (id),
    turn_index         INTEGER NOT NULL CHECK (turn_index >= 0),
    runner_id          BLOB    NOT NULL REFERENCES runners (id),
    provider_id        TEXT    NOT NULL,
    model_id           TEXT    NOT NULL,
    state              TEXT    NOT NULL CHECK (state IN
                           ('pending', 'streaming', 'waiting', 'completed', 'cancelled', 'failed')),
    stop_reason        TEXT    CHECK (stop_reason IN
                           ('end_turn', 'max_tokens', 'tool_use', 'stop_sequence', 'refusal')),
    failure_category   TEXT    CHECK (failure_category IN ('prompt_too_long',
                           'invalid_encrypted_content', 'authentication', 'permission_denied',
                           'content_policy', 'not_found', 'billing_or_quota', 'rate_limited',
                           'overloaded', 'invalid_request', 'conflict', 'timeout', 'server_error',
                           'unknown', 'network', 'internal')),
    failure_message    TEXT,
    resume_at          INTEGER,
    input_tokens       INTEGER CHECK (input_tokens >= 0),
    output_tokens      INTEGER CHECK (output_tokens >= 0),
    cache_read_tokens  INTEGER CHECK (cache_read_tokens >= 0),
    cache_write_tokens INTEGER CHECK (cache_write_tokens >= 0),
    started_at         INTEGER NOT NULL,
    finished_at        INTEGER,
    UNIQUE (thread_id, turn_index),
    CHECK ((state = 'completed') = (stop_reason IS NOT NULL)),
    CHECK ((state = 'failed') = (failure_category IS NOT NULL AND failure_message IS NOT NULL)),
    CHECK ((state IN ('completed', 'cancelled', 'failed')) = (finished_at IS NOT NULL)),
    CHECK (state <> 'waiting' OR resume_at IS NOT NULL),
    CHECK ((input_tokens IS NULL) = (output_tokens IS NULL)
       AND (input_tokens IS NULL) = (cache_read_tokens IS NULL)
       AND (input_tokens IS NULL) = (cache_write_tokens IS NULL))
) STRICT;

INSERT INTO turns_new (id, thread_id, turn_index, runner_id, provider_id, model_id, state,
                       stop_reason, failure_category, failure_message, resume_at, input_tokens,
                       output_tokens, cache_read_tokens, cache_write_tokens, started_at,
                       finished_at)
SELECT id, thread_id, turn_index, runner_id, provider_id, model_id, state, stop_reason,
       CASE failure_category WHEN 'auth' THEN 'authentication' ELSE failure_category END,
       failure_message, resume_at, input_tokens, output_tokens,
       cache_read_tokens, cache_write_tokens, started_at, finished_at
FROM turns;

DROP TABLE turns;
ALTER TABLE turns_new RENAME TO turns;

-- No máximo um turno aberto (pending, streaming ou waiting) por thread.
CREATE UNIQUE INDEX turns_one_open_per_thread ON turns (thread_id)
    WHERE state IN ('pending', 'streaming', 'waiting');

-- Um turno em estado final não muda mais.
CREATE TRIGGER turns_final_is_final
BEFORE UPDATE OF state ON turns
WHEN OLD.state IN ('completed', 'cancelled', 'failed')
BEGIN
    SELECT RAISE(ABORT, 'turno em estado final não muda');
END;
