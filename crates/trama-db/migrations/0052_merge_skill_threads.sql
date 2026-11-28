-- The thread of "Create Merge Skill" (#153, L61) becomes a fork kind of its own, `merge_skill`, so
-- the Inbox tells of it as the reference's "Subthread created:" (L59) while the sidebar still lists
-- it with the plain forks. The checks of `thread_forks.kind` and `inbox_notifications.fork_kind`
-- take the new kind, so both tables are rebuilt as SQLite asks.

CREATE TABLE thread_forks_new (
    thread_id            BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id     BLOB    NOT NULL REFERENCES threads (id),
    kind                 TEXT    NOT NULL CHECK (kind IN ('plain', 'review', 'land',
                                                          'merge_skill')),
    created_at           INTEGER NOT NULL,
    pending              INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
    land_origin_version  INTEGER,
    CHECK (thread_id <> parent_thread_id)
) STRICT;

INSERT INTO thread_forks_new (thread_id, parent_thread_id, kind, created_at, pending,
                              land_origin_version)
SELECT thread_id, parent_thread_id, kind, created_at, pending, land_origin_version
FROM thread_forks;

DROP TABLE thread_forks;
ALTER TABLE thread_forks_new RENAME TO thread_forks;
CREATE INDEX thread_forks_parent ON thread_forks (parent_thread_id);

CREATE TABLE inbox_notifications_new (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id        BLOB    NOT NULL REFERENCES threads (id),
    kind             TEXT    NOT NULL CHECK (kind IN ('subagent_created', 'fork_created',
                                                     'turn_finished', 'turn_failed',
                                                     'usage_limit')),
    parent_thread_id BLOB,
    fork_kind        TEXT    CHECK (fork_kind IN ('plain', 'review', 'land', 'merge_skill')),
    turn_id          BLOB,
    message          TEXT,
    resume_at        INTEGER,
    will_resume      INTEGER NOT NULL DEFAULT 0 CHECK (will_resume IN (0, 1)),
    created_at       INTEGER NOT NULL,
    read_at          INTEGER
) STRICT;

INSERT INTO inbox_notifications_new (id, thread_id, kind, parent_thread_id, fork_kind, turn_id,
                                     message, resume_at, will_resume, created_at, read_at)
SELECT id, thread_id, kind, parent_thread_id, fork_kind, turn_id, message, resume_at, will_resume,
       created_at, read_at
FROM inbox_notifications;

-- Deleted notifications must not make previously issued cursor IDs reusable.
DELETE FROM sqlite_sequence WHERE name = 'inbox_notifications_new';
INSERT INTO sqlite_sequence (name, seq)
SELECT 'inbox_notifications_new', seq FROM sqlite_sequence WHERE name = 'inbox_notifications';

DROP TABLE inbox_notifications;
ALTER TABLE inbox_notifications_new RENAME TO inbox_notifications;
CREATE INDEX inbox_notifications_thread ON inbox_notifications (thread_id);
CREATE INDEX inbox_notifications_unread ON inbox_notifications (id) WHERE read_at IS NULL;
