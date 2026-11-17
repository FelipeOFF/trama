-- Árvores do M2: os arquivos de cada checkout como um documento Automerge. A árvore guarda as
-- mudanças do documento e os blobs; uma linha do tempo é um conjunto de heads sobre as mudanças;
-- cada checkout monta uma linha do tempo e guarda o índice do que o disco tinha no último sync.

CREATE TABLE trees (
    id            BLOB    PRIMARY KEY CHECK (length(id) = 16),
    -- O checkout onde a árvore nasceu: o do disco importado no primeiro sync, o do repositório git
    -- de onde a revisão foi lida, ou o que recebeu o pacote de mudanças. Uma linha do tempo da
    -- árvore montada num diretório novo vira checkout do workspace dele.
    checkout_id   BLOB    NOT NULL REFERENCES checkouts (id),
    -- O corte atual da árvore; sobe a cada compactação.
    epoch         INTEGER NOT NULL DEFAULT 0 CHECK (epoch >= 0),
    -- A revisão git de onde a árvore nasceu, quando nasceu de uma.
    base_revision TEXT,
    -- Se a árvore já trocou pacote de mudanças com outra instância.
    shared        INTEGER NOT NULL DEFAULT 0 CHECK (shared IN (0, 1)),
    created_at    INTEGER NOT NULL
) STRICT;

CREATE INDEX trees_checkout ON trees (checkout_id);

-- As mudanças do epoch atual da árvore, nos bytes do Automerge.
CREATE TABLE tree_changes (
    tree_id BLOB NOT NULL REFERENCES trees (id),
    hash    BLOB NOT NULL CHECK (length(hash) = 32),
    bytes   BLOB NOT NULL,
    PRIMARY KEY (tree_id, hash)
) STRICT;

-- O conteúdo binário ou grande, pelo sha256; o documento guarda só o hash.
CREATE TABLE blobs (
    tree_id BLOB NOT NULL REFERENCES trees (id),
    hash    BLOB NOT NULL CHECK (length(hash) = 32),
    bytes   BLOB NOT NULL,
    PRIMARY KEY (tree_id, hash)
) STRICT;

CREATE TABLE timelines (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    tree_id    BLOB    NOT NULL REFERENCES trees (id),
    -- Os heads: hashes de 32 bytes concatenados, em ordem.
    heads      BLOB    NOT NULL CHECK (length(heads) > 0 AND length(heads) % 32 = 0),
    -- A linha do tempo de onde esta nasceu por fork; NULL na principal.
    origin_id  BLOB    REFERENCES timelines (id) ON DELETE SET NULL,
    archived   INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX timelines_tree ON timelines (tree_id);
CREATE INDEX timelines_origin ON timelines (origin_id);

-- A linha do tempo que cada checkout mostra no disco; um checkout monta uma por vez.
CREATE TABLE mounts (
    checkout_id BLOB    PRIMARY KEY REFERENCES checkouts (id),
    timeline_id BLOB    NOT NULL REFERENCES timelines (id),
    -- Os heads que o disco reflete. Depois de um merge que ainda não foi escrito, como num checkout
    -- sem escrita, a linha do tempo fica à frente do disco; a importação parte destes heads, e não
    -- dos da linha do tempo, para que o texto do disco não desfaça o que veio do merge.
    disk_heads  BLOB    NOT NULL CHECK (length(disk_heads) > 0 AND length(disk_heads) % 32 = 0),
    -- Se a escrita deixou de fora do disco um arquivo da linha do tempo que o índice não tem, como
    -- um arquivo novo num caminho ocupado; o próximo sync escreve de novo.
    unwritten   INTEGER NOT NULL DEFAULT 0 CHECK (unwritten IN (0, 1)),
    created_at  INTEGER NOT NULL
) STRICT;

CREATE INDEX mounts_timeline ON mounts (timeline_id);

-- O índice de cada montagem: o que o disco tinha no último sync, por caminho.
CREATE TABLE mount_files (
    checkout_id BLOB    NOT NULL REFERENCES mounts (checkout_id) ON DELETE CASCADE,
    path        TEXT    NOT NULL,
    file_id     BLOB    NOT NULL CHECK (length(file_id) = 16),
    kind        TEXT    NOT NULL CHECK (kind IN ('text', 'binary', 'link')),
    executable  INTEGER NOT NULL CHECK (executable IN (0, 1)),
    size        INTEGER NOT NULL CHECK (size >= 0),
    -- Em nanossegundos; NULL quando o arquivo mudou perto demais do sync e o mtime não prova que
    -- ele continua igual.
    mtime_ns    INTEGER,
    hash        BLOB    NOT NULL CHECK (length(hash) = 32),
    PRIMARY KEY (checkout_id, path)
) STRICT;

-- Os arquivos do índice cujo disco ficou atrás dos heads da montagem: a escrita os pulou porque
-- tinham mudado no disco, e o próximo sync importa a mudança a partir destes heads.
CREATE TABLE mount_files_behind (
    checkout_id BLOB NOT NULL,
    path        TEXT NOT NULL,
    heads       BLOB NOT NULL CHECK (length(heads) > 0 AND length(heads) % 32 = 0),
    PRIMARY KEY (checkout_id, path),
    FOREIGN KEY (checkout_id, path) REFERENCES mount_files (checkout_id, path) ON DELETE CASCADE
) STRICT;
