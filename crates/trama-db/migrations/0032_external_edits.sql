-- A base das edições externas (#128, K20 a K25 do grill do M5b): o que cada thread viu de cada
-- arquivo do checkout, por pasta varrida (a raiz do checkout ou cada membro do workspace virtual,
-- K38). Toda pasta varrida tem uma linha em `external_edit_roots`, com o HEAD do git que a thread
-- viu nela; sem a linha, a thread nunca varreu a pasta, e a primeira varredura grava a base sem
-- avisar nada.
--
-- Cada arquivo guarda o hash, o tamanho e o mtime da última vez que a thread o viu. O mtime só
-- poupa a releitura: `NULL` pede o hash de novo na varredura seguinte. `seen` marca os arquivos
-- que a thread leu ou gravou pelas tools, os únicos que ganham diff no bloco, e `content_hash`
-- aponta o conteúdo visto, guardado uma vez por hash em `external_edit_contents` e recolhido
-- quando nenhuma linha o usa. `written` marca o hash que a própria tool da thread gravou, de onde
-- sai a autoria que as outras threads veem.

CREATE TABLE external_edit_contents (
    hash    TEXT PRIMARY KEY,
    content BLOB NOT NULL
) STRICT;

CREATE TABLE external_edit_roots (
    thread_id   BLOB NOT NULL REFERENCES threads (id),
    root        TEXT NOT NULL,
    head_branch TEXT,
    head_commit TEXT,
    PRIMARY KEY (thread_id, root)
) STRICT;

CREATE TABLE external_edit_files (
    thread_id    BLOB    NOT NULL,
    root         TEXT    NOT NULL,
    path         TEXT    NOT NULL,
    hash         TEXT    NOT NULL,
    size         INTEGER NOT NULL,
    mtime_ns     INTEGER,
    seen         INTEGER NOT NULL,
    content_hash TEXT REFERENCES external_edit_contents (hash),
    written      INTEGER NOT NULL,
    written_at   INTEGER,
    PRIMARY KEY (thread_id, root, path),
    FOREIGN KEY (thread_id, root) REFERENCES external_edit_roots (thread_id, root)
) STRICT;

CREATE INDEX external_edit_files_written ON external_edit_files (hash) WHERE written = 1;

CREATE INDEX external_edit_files_content ON external_edit_files (content_hash)
    WHERE content_hash IS NOT NULL;
