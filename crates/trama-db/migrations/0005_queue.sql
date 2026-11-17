-- A fila de mensagens de cada thread: prompts enviados com um turno aberto.

CREATE TABLE queued_messages (
    id              BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id       BLOB    NOT NULL REFERENCES threads (id),
    seq             INTEGER NOT NULL CHECK (seq >= 0),
    content_json    TEXT    NOT NULL,
    content_version INTEGER NOT NULL CHECK (content_version >= 1),
    created_at      INTEGER NOT NULL,
    UNIQUE (thread_id, seq)
) STRICT;
