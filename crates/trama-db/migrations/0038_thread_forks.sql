-- The forks of a thread (L32, #142): a thread the person started from the transcript of another,
-- through one of its messages, in the same checkout. The fork shows below the thread it came from,
-- as the reference's subthreads, and goes with it when that thread is deleted. `kind` tells a
-- plain fork from one that reviews the changes (Start Review).

CREATE TABLE thread_forks (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    kind             TEXT    NOT NULL CHECK (kind IN ('plain', 'review')),
    created_at       INTEGER NOT NULL,
    CHECK (thread_id <> parent_thread_id)
) STRICT;

CREATE INDEX thread_forks_parent ON thread_forks (parent_thread_id);
