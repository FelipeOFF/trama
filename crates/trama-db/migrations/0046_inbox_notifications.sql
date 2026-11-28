-- The local Inbox's notifications (#152, L30, L58, L59): what the runtime told the person about a
-- thread while she was not looking, and whether she read it, so the Inbox keeps them across
-- restarts. The open requests are not kept here: they live and close with the process. Deleting
-- a thread takes its notifications with it.

CREATE TABLE inbox_notifications (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id        BLOB    NOT NULL REFERENCES threads (id),
    kind             TEXT    NOT NULL CHECK (kind IN ('subagent_created', 'fork_created',
                                                     'turn_finished', 'turn_failed',
                                                     'usage_limit')),
    parent_thread_id BLOB,
    fork_kind        TEXT    CHECK (fork_kind IN ('plain', 'review')),
    turn_id          BLOB,
    message          TEXT,
    resume_at        INTEGER,
    will_resume      INTEGER NOT NULL DEFAULT 0 CHECK (will_resume IN (0, 1)),
    created_at       INTEGER NOT NULL,
    read_at          INTEGER
) STRICT;

CREATE INDEX inbox_notifications_thread ON inbox_notifications (thread_id);
CREATE INDEX inbox_notifications_unread ON inbox_notifications (id) WHERE read_at IS NULL;
