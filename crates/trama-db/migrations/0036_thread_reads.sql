-- When the person last opened each thread (#138, Thread não lida): the last turn that had ended
-- then. A turn that ends after it leaves the thread unread until the person opens it again. The
-- threads that already exist count as read up to their last ended turn.

CREATE TABLE thread_reads (
    thread_id BLOB    PRIMARY KEY REFERENCES threads (id),
    opened_at INTEGER NOT NULL,
    seen_turn INTEGER
) STRICT;

INSERT INTO thread_reads (thread_id, opened_at, seen_turn)
SELECT id, updated_at,
       (SELECT max(turn_index) FROM turns
        WHERE turns.thread_id = threads.id AND finished_at IS NOT NULL)
FROM threads;
