-- Workspaces e checkouts: o que a pessoa abriu e os diretórios concretos de cada workspace.

CREATE TABLE workspaces (
    id             BLOB    PRIMARY KEY CHECK (length(id) = 16),
    name           TEXT    NOT NULL CHECK (length(trim(name)) > 0),
    created_at     INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL
) STRICT;

CREATE INDEX workspaces_last_opened ON workspaces (last_opened_at DESC);

CREATE TABLE checkouts (
    id             BLOB    PRIMARY KEY CHECK (length(id) = 16),
    workspace_id   BLOB    NOT NULL REFERENCES workspaces (id),
    root_path      TEXT    NOT NULL,
    vcs            TEXT    NOT NULL CHECK (vcs IN ('none', 'git')),
    git_common_dir TEXT,
    identity       TEXT    NOT NULL CHECK (identity IN ('marker', 'path')),
    created_at     INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL,
    CHECK ((vcs = 'git') = (git_common_dir IS NOT NULL))
) STRICT;

-- O caminho canônico só identifica o checkout sem marcador (diretório sem escrita). Um checkout
-- com marcador pode deixar no caminho registrado outro diretório, que ganha checkout próprio.
CREATE UNIQUE INDEX checkouts_path_identity ON checkouts (root_path) WHERE identity = 'path';
CREATE INDEX checkouts_workspace ON checkouts (workspace_id);
CREATE INDEX checkouts_git_common_dir ON checkouts (git_common_dir);
