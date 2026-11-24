-- A autoria das edições externas (#128, K24 do grill do M5b) sai da base de cada thread: cada
-- gravação de uma tool do Trama fica marcada aqui, pelo caminho absoluto do arquivo, mesmo numa
-- thread com `external_edits.enabled: false` ou que ainda não varreu a pasta, que não têm base.
-- A marca guarda o hash gravado e quando; uma gravação nova da mesma thread no mesmo arquivo a
-- troca, e o apagar do arquivo pela tool a tira. Desligar as edições externas apaga a base, mas
-- não as marcas, que servem às outras threads.

CREATE TABLE external_edit_writes (
    thread_id  BLOB    NOT NULL REFERENCES threads (id),
    path       TEXT    NOT NULL,
    hash       TEXT    NOT NULL,
    written_at INTEGER NOT NULL,
    PRIMARY KEY (thread_id, path)
) STRICT;

CREATE INDEX external_edit_writes_path ON external_edit_writes (path);

INSERT INTO external_edit_writes (thread_id, path, hash, written_at)
SELECT thread_id, root || '/' || path, hash, COALESCE(written_at, 0)
FROM external_edit_files
WHERE written = 1;

DROP INDEX external_edit_files_written;
ALTER TABLE external_edit_files DROP COLUMN written_at;
ALTER TABLE external_edit_files DROP COLUMN written;
