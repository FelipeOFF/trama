-- The global queue of the native subagents (#189, L113): a child waiting for a slot of the limits
-- (L104) waits in the database, not in the memory of the process that made it, so the app and
-- each `trama run` of the instance admit from the same queue, and a child whose process went down
-- is admitted by another process or when the instance comes back.
--
-- A row is a child waiting: with its first task (the prompt and the model), or, without one, to
-- run the prompts waiting in its own queue. The process that queued it keeps a claim on it while
-- it lives; a claim that lapsed leaves the child to any process. The slots rotate between the
-- parents as the reference's `admit_turns` does: a parent is served in `position` order, and the
-- ones served go to the back.

CREATE TABLE subagent_queue (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    seq              INTEGER NOT NULL,
    task             TEXT,
    provider_id      TEXT,
    model_id         TEXT,
    model_effort     TEXT,
    owner            BLOB,
    owner_expires_at INTEGER NOT NULL,
    queued_at        INTEGER NOT NULL,
    CHECK ((task IS NULL) = (provider_id IS NULL)),
    CHECK ((task IS NULL) = (model_id IS NULL))
) STRICT;

CREATE INDEX subagent_queue_parent ON subagent_queue (parent_thread_id, seq);

CREATE TABLE subagent_queue_parents (
    parent_thread_id BLOB    PRIMARY KEY REFERENCES threads (id),
    position         INTEGER NOT NULL
) STRICT;

-- A child that already ran and has prompts waiting without an open turn waited in the memory of
-- a process before this version; it waits here now, for any process.
INSERT INTO subagent_queue (thread_id, parent_thread_id, seq, owner_expires_at, queued_at)
SELECT c.thread_id, c.parent_thread_id,
       ROW_NUMBER() OVER (ORDER BY MIN(q.created_at), c.thread_id), 0, MIN(q.created_at)
FROM thread_children c
JOIN queued_messages q ON q.thread_id = c.thread_id
WHERE c.profile IS NOT NULL
  AND EXISTS (SELECT 1 FROM turns t WHERE t.thread_id = c.thread_id)
  AND NOT EXISTS (SELECT 1 FROM turns t WHERE t.thread_id = c.thread_id AND t.finished_at IS NULL)
GROUP BY c.thread_id, c.parent_thread_id;

INSERT INTO subagent_queue_parents (parent_thread_id, position)
SELECT parent_thread_id, ROW_NUMBER() OVER (ORDER BY MIN(queued_at), parent_thread_id)
FROM subagent_queue GROUP BY parent_thread_id;
