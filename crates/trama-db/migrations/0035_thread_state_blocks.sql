-- O último bloco de estado de cada tipo que a thread mandou ao agente (ADR 0007), pela etiqueta,
-- como o `<checkout-path>` da K40 do grill do M5b: o bloco vai de novo só quando muda em relação
-- a este, ou depois de uma compactação.

CREATE TABLE thread_state_blocks (
    thread_id BLOB NOT NULL REFERENCES threads (id),
    tag       TEXT NOT NULL,
    block     TEXT NOT NULL,
    PRIMARY KEY (thread_id, tag)
) STRICT;
