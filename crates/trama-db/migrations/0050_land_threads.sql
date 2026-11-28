-- The threads of the Merge button (#153, L06, L23): a fork of kind `land` runs the land skill, and
-- each of its turns that ends with a `<land-result>` block leaves the result on the thread it came
-- from, which shows it. The checks of `thread_forks.kind` and `inbox_notifications.fork_kind`
-- take the new kind, so both tables are rebuilt as SQLite asks.

CREATE TABLE thread_forks_new (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    kind             TEXT    NOT NULL CHECK (kind IN ('plain', 'review', 'land')),
    created_at       INTEGER NOT NULL,
    pending          INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
    CHECK (thread_id <> parent_thread_id)
) STRICT;

INSERT INTO thread_forks_new (thread_id, parent_thread_id, kind, created_at, pending)
SELECT thread_id, parent_thread_id, kind, created_at, pending FROM thread_forks;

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
    fork_kind        TEXT    CHECK (fork_kind IN ('plain', 'review', 'land')),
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

DROP TABLE inbox_notifications;
ALTER TABLE inbox_notifications_new RENAME TO inbox_notifications;
CREATE INDEX inbox_notifications_thread ON inbox_notifications (thread_id);
CREATE INDEX inbox_notifications_unread ON inbox_notifications (id) WHERE read_at IS NULL;

-- The results of the land threads, on the thread they came from. The land thread and its turn are
-- kept by id only, so the result stays when that thread is deleted.
CREATE TABLE thread_land_results (
    turn_id        BLOB    PRIMARY KEY,
    thread_id      BLOB    NOT NULL REFERENCES threads (id),
    land_thread_id BLOB    NOT NULL,
    outcome        TEXT    NOT NULL CHECK (outcome IN ('landed', 'failed')),
    target         TEXT,
    commit_sha     TEXT,
    ci_status      TEXT,
    created_at     INTEGER NOT NULL
) STRICT;

CREATE INDEX thread_land_results_thread ON thread_land_results (thread_id, created_at);
