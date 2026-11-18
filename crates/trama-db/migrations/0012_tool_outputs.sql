-- Saídas longas de tool, guardadas com a thread em páginas (H12): o modelo recebe a primeira página
-- e o handle `out_…`, e lê as outras com `read_tool_output`. O handle é sorteado no banco e só vale
-- na thread que guardou a saída.

CREATE TABLE tool_outputs (
    handle      TEXT    PRIMARY KEY CHECK (length(handle) = 16 AND handle GLOB 'out_*'),
    thread_id   BLOB    NOT NULL REFERENCES threads (id),
    turn_id     BLOB    NOT NULL REFERENCES turns (id),
    tool_use_id TEXT    NOT NULL,
    pages       INTEGER NOT NULL CHECK (pages >= 1),
    created_at  INTEGER NOT NULL
) STRICT;

CREATE INDEX tool_outputs_thread ON tool_outputs (thread_id);

CREATE TABLE tool_output_pages (
    handle  TEXT    NOT NULL REFERENCES tool_outputs (handle),
    page    INTEGER NOT NULL CHECK (page >= 1),
    content TEXT    NOT NULL,
    PRIMARY KEY (handle, page)
) STRICT;
