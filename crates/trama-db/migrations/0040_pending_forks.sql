-- Keep an unfinished fork out of the thread lists until its checkout is isolated.
ALTER TABLE thread_forks ADD COLUMN pending INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1));
