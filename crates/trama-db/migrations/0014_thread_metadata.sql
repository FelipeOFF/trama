-- O resumo, as keywords e os intents da thread (H19), gerados junto com o título, que fica em
-- `threads.title`. Cada pedido de geração recebe o número seguinte de `requested`; `generated` é o
-- número do pedido que gravou o que está aqui, e um pedido mais antigo não grava por cima de um
-- mais novo.

CREATE TABLE thread_metadata (
    thread_id     BLOB    PRIMARY KEY REFERENCES threads (id),
    requested     INTEGER NOT NULL CHECK (requested >= 1),
    generated     INTEGER NOT NULL DEFAULT 0 CHECK (generated >= 0 AND generated <= requested),
    summary       TEXT,
    keywords_json TEXT,
    intents_json  TEXT,
    updated_at    INTEGER NOT NULL,
    CHECK ((generated = 0) = (summary IS NULL)),
    CHECK ((summary IS NULL) = (keywords_json IS NULL)),
    CHECK ((summary IS NULL) = (intents_json IS NULL))
) STRICT;
