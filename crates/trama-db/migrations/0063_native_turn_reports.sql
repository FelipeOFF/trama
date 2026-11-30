-- A report belongs to the turn that received delegated work, even when another turn is finishing.
ALTER TABLE turns ADD COLUMN native_report_pending INTEGER NOT NULL DEFAULT 0
    CHECK (native_report_pending IN (0, 1));
ALTER TABLE turns ADD COLUMN native_stop_by_agent INTEGER
    CHECK (native_stop_by_agent IN (0, 1));
ALTER TABLE queued_messages ADD COLUMN native_report_pending INTEGER NOT NULL DEFAULT 0
    CHECK (native_report_pending IN (0, 1));

UPDATE turns SET native_report_pending = 1
WHERE id IN (
    SELECT turn.id FROM thread_children AS child
    JOIN turns AS turn ON turn.thread_id = child.thread_id AND turn.turn_index = 0
    WHERE child.report_pending = 1
);

ALTER TABLE thread_children DROP COLUMN report_pending;
ALTER TABLE thread_children ADD COLUMN native_start_stop_by_agent INTEGER
    CHECK (native_start_stop_by_agent IN (0, 1));

CREATE INDEX thread_children_native_start_stops ON thread_children (thread_id)
    WHERE native_start_stop_by_agent IS NOT NULL;
