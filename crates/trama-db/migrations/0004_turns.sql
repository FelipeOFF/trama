-- Turnos e transcript: o runner local, os turnos de cada thread e as mensagens de cada turno.

CREATE TABLE runners (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    kind       TEXT    NOT NULL CHECK (kind IN ('local')),
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

-- Na fase 1 há um único runner local.
CREATE UNIQUE INDEX runners_single_local ON runners (kind) WHERE kind = 'local';

CREATE TABLE turns (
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
    failure_category   TEXT    CHECK (failure_category IN ('rate_limited', 'overloaded', 'auth',
                           'invalid_request', 'prompt_too_long', 'network', 'internal')),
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

CREATE TABLE messages (
    id              BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id       BLOB    NOT NULL REFERENCES threads (id),
    turn_id         BLOB    NOT NULL REFERENCES turns (id),
    seq             INTEGER NOT NULL CHECK (seq >= 0),
    role            TEXT    NOT NULL CHECK (role IN ('system', 'user', 'assistant')),
    content_json    TEXT    NOT NULL,
    content_version INTEGER NOT NULL CHECK (content_version >= 1),
    created_at      INTEGER NOT NULL,
    UNIQUE (turn_id, seq)
) STRICT;

CREATE INDEX messages_thread ON messages (thread_id);
