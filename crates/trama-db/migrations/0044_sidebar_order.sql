ALTER TABLE thread_marks ADD COLUMN pinned_position INTEGER;

CREATE INDEX IF NOT EXISTS turns_thread_finished ON turns (thread_id, finished_at)
    WHERE finished_at IS NOT NULL;
