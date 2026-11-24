-- O checkout isolado por thread (#129, K09 a K19 e K38 do grill do M5b, ADR 0008). Uma thread
-- isolada trabalha numa cópia própria do checkout de origem, feita de peças: num repositório com
-- git, um git worktree numa branch própria; numa pasta sem git, uma linha do tempo montada; num
-- workspace, a raiz pela linha do tempo e um worktree por repositório interno; num workspace
-- virtual, uma peça por membro, pelo apelido.
--
-- `thread_isolations` guarda, por thread, o checkout de origem, a pasta da cópia, o bloco
-- `<isolated-checkout>` que o agente recebeu por último e os avisos de um merge pelo CLI que o
-- próximo turno leva ao agente. `isolated_checkouts` guarda as peças. O checkout de uma peça
-- some quando a cópia é recolhida, e a peça fica, com `removed_at`, enquanto a branch ou a linha
-- do tempo guardam o trabalho não mesclado.

CREATE TABLE thread_isolations (
    thread_id          BLOB    PRIMARY KEY REFERENCES threads (id),
    origin_checkout_id BLOB    NOT NULL REFERENCES checkouts (id),
    root_path          TEXT    NOT NULL,
    block              TEXT,
    pending            TEXT,
    created_at         INTEGER NOT NULL,
    removed_at         INTEGER
) STRICT;

CREATE INDEX thread_isolations_origin ON thread_isolations (origin_checkout_id);

CREATE TABLE isolated_checkouts (
    thread_id          BLOB    NOT NULL REFERENCES threads (id),
    origin_checkout_id BLOB    NOT NULL REFERENCES checkouts (id),
    checkout_id        BLOB,
    label              TEXT    NOT NULL,
    root_path          TEXT    NOT NULL,
    kind               TEXT    NOT NULL CHECK (kind IN ('git', 'timeline')),
    branch             TEXT,
    timeline_id        BLOB,
    fork_mark          BLOB,
    origin_mark        BLOB,
    created_at         INTEGER NOT NULL,
    removed_at         INTEGER,
    PRIMARY KEY (thread_id, label)
) STRICT;
