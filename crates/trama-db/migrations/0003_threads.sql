-- Threads: cada uma pertence a um workspace e aponta para um checkout dele.

CREATE UNIQUE INDEX checkouts_id_workspace ON checkouts (id, workspace_id);

CREATE TABLE threads (
    id               BLOB    PRIMARY KEY CHECK (length(id) = 16),
    workspace_id     BLOB    NOT NULL REFERENCES workspaces (id),
    checkout_id      BLOB    NOT NULL,
    title            TEXT    CHECK (title IS NULL OR length(trim(title)) > 0),
    archived         INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    mutation_version INTEGER NOT NULL DEFAULT 0 CHECK (mutation_version >= 0),
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    last_prompted_at INTEGER,
    FOREIGN KEY (checkout_id, workspace_id) REFERENCES checkouts (id, workspace_id)
) STRICT;

CREATE INDEX threads_workspace_created ON threads (workspace_id, created_at DESC);
CREATE INDEX threads_checkout ON threads (checkout_id);
