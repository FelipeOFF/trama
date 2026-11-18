-- O vínculo de cada thread com a sessão dela no agente externo (G07): o id que o agente deu à
-- sessão, o checkout em que ela trabalha e o último turno da thread que ela já viu, de onde parte
-- o handoff do que ela ainda não viu.

CREATE UNIQUE INDEX turns_id_thread ON turns (id, thread_id);

CREATE TABLE acp_sessions (
    thread_id  BLOB    PRIMARY KEY REFERENCES threads (id),
    session_id TEXT    NOT NULL CHECK (length(session_id) > 0),
    cwd        TEXT    NOT NULL,
    cursor     BLOB,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (cursor, thread_id) REFERENCES turns (id, thread_id)
) STRICT;
