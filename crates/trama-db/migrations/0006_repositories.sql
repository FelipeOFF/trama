-- Repositórios: as pastas de um workspace com `.git` direto nelas. Cada checkout pode pertencer a
-- um repositório, e um checkout por workspace é a raiz dele, contra a qual os caminhos dos
-- repositórios ficam relativos.

CREATE TABLE repositories (
    id             BLOB    PRIMARY KEY CHECK (length(id) = 16),
    workspace_id   BLOB    NOT NULL REFERENCES workspaces (id),
    path           TEXT    NOT NULL,
    git_common_dir TEXT    NOT NULL,
    created_at     INTEGER NOT NULL,
    UNIQUE (workspace_id, path)
) STRICT;

CREATE INDEX repositories_git_common_dir ON repositories (git_common_dir);

ALTER TABLE checkouts ADD COLUMN repository_id BLOB REFERENCES repositories (id);
ALTER TABLE checkouts ADD COLUMN workspace_root INTEGER NOT NULL DEFAULT 0
    CHECK (workspace_root IN (0, 1));

CREATE INDEX checkouts_repository ON checkouts (repository_id);
CREATE UNIQUE INDEX checkouts_one_root_per_workspace ON checkouts (workspace_id)
    WHERE workspace_root = 1;

-- No M1, o checkout que criou o workspace é o primeiro dele: ele vira a raiz. Os repositórios
-- desses workspaces são registrados quando o checkout é aberto de novo.
UPDATE checkouts SET workspace_root = 1
WHERE rowid IN (
    SELECT (
        SELECT first.rowid FROM checkouts AS first
        WHERE first.workspace_id = workspaces.id
        ORDER BY first.created_at, first.rowid
        LIMIT 1
    )
    FROM workspaces
);
