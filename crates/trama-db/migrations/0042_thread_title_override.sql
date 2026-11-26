-- A manual rename takes precedence over title requests that have already started.
ALTER TABLE thread_metadata ADD COLUMN title_invalidated_through INTEGER NOT NULL DEFAULT 0
    CHECK (title_invalidated_through >= 0 AND title_invalidated_through <= requested);
