-- The compaction modes of each thread (#180), as the reference keeps `auto_compaction_enabled` and
-- `soft_compaction_enabled` in the thread's data: the check of "Automatic Compaction" and of "Soft
-- Compaction" in the context menu. A NULL mode follows the settings (`compaction.automatic`,
-- `compaction.method`), which give the default of the threads that never changed it.

CREATE TABLE IF NOT EXISTS thread_compaction_modes (
    thread_id BLOB PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
    automatic INTEGER CHECK (automatic IN (0, 1)),
    soft      INTEGER CHECK (soft IN (0, 1))
) STRICT;
