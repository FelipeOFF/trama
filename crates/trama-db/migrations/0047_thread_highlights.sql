-- The Destaques of a thread (#149, L34): excerpts of the conversation the person marked, each
-- from one message, with where it starts in the text the transcript shows for that message and an
-- optional note. Removing the message, as an edit of an earlier prompt does, or deleting the
-- thread takes its highlights along.

CREATE TABLE thread_highlights (
    id         BLOB    PRIMARY KEY,
    thread_id  BLOB    NOT NULL REFERENCES threads (id),
    message_id BLOB    NOT NULL REFERENCES messages (id),
    excerpt    TEXT    NOT NULL CHECK (trim(excerpt) <> ''),
    start      INTEGER NOT NULL CHECK (start >= 0),
    note       TEXT,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX thread_highlights_thread ON thread_highlights (thread_id);
CREATE INDEX thread_highlights_message ON thread_highlights (message_id);
