-- The native subagents (#184, L103, L105): the Trama agent's own `spawn_subthread` opens a child
-- thread that has no session of an external agent. A child has either the session of the
-- external agent's subagent (H11) or the profile of a native subagent, and a native one keeps
-- whether its parent still waits for the report of the work it asked for. The session can no
-- longer be required, so the table is rebuilt as SQLite asks.

CREATE TABLE thread_children_new (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    session_id       TEXT    CHECK (session_id IS NULL OR length(session_id) > 0),
    profile          TEXT    CHECK (profile IS NULL OR length(profile) > 0),
    report_pending   INTEGER NOT NULL DEFAULT 0 CHECK (report_pending IN (0, 1)),
    created_at       INTEGER NOT NULL,
    UNIQUE (parent_thread_id, session_id),
    CHECK (thread_id <> parent_thread_id),
    CHECK ((session_id IS NULL) <> (profile IS NULL))
) STRICT;

INSERT INTO thread_children_new (thread_id, parent_thread_id, session_id, created_at)
SELECT thread_id, parent_thread_id, session_id, created_at FROM thread_children;

DROP TABLE thread_children;
ALTER TABLE thread_children_new RENAME TO thread_children;
CREATE INDEX thread_children_parent ON thread_children (parent_thread_id);
