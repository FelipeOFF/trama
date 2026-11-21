-- A última versão aceita de cada arquivo de settings que a thread lê (I69 do grill do M4b): os do
-- Trama, inteiros, e a parte que o Trama lê de cada arquivo do Claude Code, em JSON. A fonte diz o
-- arquivo (`instance`, `workspace`, `claude_local`, `claude_project`, `claude_user`, `mcp_local`,
-- `mcp_project` ou `mcp_user`). No primeiro turno da thread num processo novo, a diferença para
-- essa versão dispara o `ConfigChange`. A versão que um hook barrou fica em `barred`: enquanto o
-- arquivo tem essa versão, a thread segue com a aceita, até um hook deixá-la passar.

CREATE TABLE thread_settings (
    thread_id   BLOB    NOT NULL REFERENCES threads (id),
    source      TEXT    NOT NULL CHECK (length(source) > 0),
    file        TEXT    NOT NULL,
    settings    TEXT    NOT NULL,
    barred      TEXT,
    accepted_at INTEGER NOT NULL,
    PRIMARY KEY (thread_id, source, file)
) STRICT;
