-- As threads filhas (H11): cada subagente do agente externo trabalha numa thread ligada à thread
-- mãe, pela sessão que o agente deu a ele. A mãe tem no máximo uma filha por sessão.

CREATE TABLE thread_children (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    session_id       TEXT    NOT NULL CHECK (length(session_id) > 0),
    created_at       INTEGER NOT NULL,
    UNIQUE (parent_thread_id, session_id),
    CHECK (thread_id <> parent_thread_id)
) STRICT;
