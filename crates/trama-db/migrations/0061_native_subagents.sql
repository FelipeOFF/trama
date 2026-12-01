-- The native subagents of the Trama agent (#170): the agent's own `spawn_subthread` opens a child
-- thread that has no session of an external agent. A child has either the session of the
-- external agent's subagent (H11) or the profile of a native subagent (L106), so the session can
-- no longer be required, and the table is rebuilt as SQLite asks. A native child keeps whether it
-- works in the parent's live checkout, as the built-in scout does (`shared`, L103), which the
-- profile fixes when the child is made, and the stop the person or a parent agent asked for
-- while its first task waited for a slot (#187).

CREATE TABLE thread_children_new (
    thread_id                  BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id           BLOB    NOT NULL REFERENCES threads (id),
    session_id                 TEXT    CHECK (session_id IS NULL OR length(session_id) > 0),
    profile                    TEXT    CHECK (profile IS NULL OR length(profile) > 0),
    shared_checkout            INTEGER NOT NULL DEFAULT 0 CHECK (shared_checkout IN (0, 1)),
    native_start_stop_by_agent INTEGER CHECK (native_start_stop_by_agent IN (0, 1)),
    created_at                 INTEGER NOT NULL,
    UNIQUE (parent_thread_id, session_id),
    CHECK (thread_id <> parent_thread_id),
    CHECK ((session_id IS NULL) <> (profile IS NULL))
) STRICT;

INSERT INTO thread_children_new (thread_id, parent_thread_id, session_id, created_at)
SELECT thread_id, parent_thread_id, session_id, created_at FROM thread_children;

DROP TABLE thread_children;
ALTER TABLE thread_children_new RENAME TO thread_children;
CREATE INDEX thread_children_parent ON thread_children (parent_thread_id);
CREATE INDEX thread_children_native_start_stops ON thread_children (thread_id)
    WHERE native_start_stop_by_agent IS NOT NULL;

-- A report belongs to the turn that received delegated work (L105), even when another turn is
-- finishing, and a prompt waiting in the child's queue keeps the report it owes. A turn keeps who
-- stopped it, the person or a parent agent, and whether it failed before it could start, so the
-- report says so even if the runtime falls before it delivers it.
ALTER TABLE turns ADD COLUMN native_report_pending INTEGER NOT NULL DEFAULT 0
    CHECK (native_report_pending IN (0, 1));
ALTER TABLE turns ADD COLUMN native_stop_by_agent INTEGER
    CHECK (native_stop_by_agent IN (0, 1));
ALTER TABLE turns ADD COLUMN native_start_failed INTEGER NOT NULL DEFAULT 0
    CHECK (native_start_failed IN (0, 1));
ALTER TABLE queued_messages ADD COLUMN native_report_pending INTEGER NOT NULL DEFAULT 0
    CHECK (native_report_pending IN (0, 1));

-- A "Send now" whose replacement turn in a native child waits for a slot keeps the message it
-- left queued (L119, L122), so whoever asked for it learns it is queued.
ALTER TABLE send_now_requests ADD COLUMN queued_id BLOB
    CHECK (queued_id IS NULL OR length(queued_id) = 16);
ALTER TABLE send_now_requests ADD COLUMN prompt_environments TEXT;
ALTER TABLE send_now_requests ADD COLUMN prompt_skill TEXT;
ALTER TABLE queued_messages ADD COLUMN skill_invocation TEXT;
ALTER TABLE queued_messages ADD COLUMN native_edit INTEGER NOT NULL DEFAULT 0
    CHECK (native_edit IN (0, 1));

-- A deferred Send now can have no turn to attach to, even after its prompt is delivered.
CREATE TABLE subagent_queued_sends (
    id        BLOB PRIMARY KEY CHECK (length(id) = 16),
    thread_id BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    queued_id BLOB NOT NULL CHECK (length(queued_id) = 16),
    queued_at INTEGER NOT NULL
) STRICT;

-- The global queue of the native subagents (#189, L113): a child waiting for a slot of the limits
-- (L104) waits in the database, not in the memory of the process that made it, so the app and
-- each `trama run` of the instance admit from the same queue, and a child whose process went down
-- is admitted by another process or when the instance comes back.
--
-- A row is a child waiting: with its first task (the prompt and the model), or, without one, to
-- run the prompts waiting in its own queue, with the model they asked for when they did (an edit
-- of a message, L122), or else the model of the child's last turn. A child whose isolated
-- checkout is still being made (`isolating`, L120) is not admitted yet. The process that queued
-- it keeps a claim on it while it lives; a claim that lapsed leaves the child to any process. The
-- slots rotate between the parents as the reference's `admit_turns` does: a parent is served in
-- `position` order, and the ones served go to the back.
CREATE TABLE subagent_queue (
    thread_id        BLOB    PRIMARY KEY REFERENCES threads (id),
    parent_thread_id BLOB    NOT NULL REFERENCES threads (id),
    seq              INTEGER NOT NULL,
    task             TEXT,
    provider_id      TEXT,
    model_id         TEXT,
    model_effort     TEXT,
    isolating        INTEGER NOT NULL DEFAULT 0 CHECK (isolating IN (0, 1)),
    owner            BLOB,
    owner_expires_at INTEGER NOT NULL,
    queued_at        INTEGER NOT NULL,
    CHECK ((provider_id IS NULL) = (model_id IS NULL)),
    CHECK (task IS NULL OR provider_id IS NOT NULL),
    CHECK (model_effort IS NULL OR provider_id IS NOT NULL),
    CHECK (isolating = 0 OR task IS NOT NULL)
) STRICT;

CREATE INDEX subagent_queue_parent ON subagent_queue (parent_thread_id, seq);

CREATE TABLE subagent_queue_parents (
    parent_thread_id BLOB    PRIMARY KEY REFERENCES threads (id),
    position         INTEGER NOT NULL
) STRICT;
