-- Os heads que o disco de cada montagem reflete. Depois de um merge que ainda não foi escrito, como
-- num checkout sem escrita, a linha do tempo fica à frente do disco; a importação parte destes
-- heads, e não dos da linha do tempo, para que o texto do disco não desfaça o que veio do merge.
ALTER TABLE mounts ADD COLUMN disk_heads BLOB
    CHECK (disk_heads IS NULL OR (length(disk_heads) > 0 AND length(disk_heads) % 32 = 0));

-- Até aqui o disco de cada montagem refletia a linha do tempo montada.
UPDATE mounts SET disk_heads = (
    SELECT heads FROM timelines WHERE timelines.id = mounts.timeline_id
);

-- Os arquivos cujo disco ficou atrás dos heads da montagem: a escrita os pulou porque tinham mudado
-- no disco, e o próximo sync importa a mudança a partir destes heads.
CREATE TABLE mount_file_heads (
    checkout_id BLOB NOT NULL,
    path        TEXT NOT NULL,
    heads       BLOB NOT NULL CHECK (length(heads) > 0 AND length(heads) % 32 = 0),
    PRIMARY KEY (checkout_id, path),
    FOREIGN KEY (checkout_id, path) REFERENCES mount_files (checkout_id, path) ON DELETE CASCADE
) STRICT;
