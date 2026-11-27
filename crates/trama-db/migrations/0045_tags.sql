-- The tags of the instance (#145, L27): a name, unique without regard to case, and one of the
-- eight colors of the reference. A thread can have several; deleting a tag takes it off every
-- thread, and deleting a thread takes its tags off it.

CREATE TABLE tags (
    id         BLOB    PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    color      TEXT    NOT NULL CHECK (color IN ('orange', 'pink', 'lime', 'purple', 'amber',
                                                 'red', 'blue', 'gray')),
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE thread_tags (
    thread_id  BLOB    NOT NULL REFERENCES threads (id),
    tag_id     BLOB    NOT NULL REFERENCES tags (id),
    applied_at INTEGER NOT NULL,
    PRIMARY KEY (thread_id, tag_id)
) STRICT;

CREATE INDEX thread_tags_tag ON thread_tags (tag_id);
