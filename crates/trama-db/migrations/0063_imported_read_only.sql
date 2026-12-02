-- An imported thread that cannot be continued in the Trama (#194): a thread of a Delta ACP agent
-- with no equivalent agent here enters read-only, and the column keeps why, the reason the
-- runtime gives when it refuses a prompt to the thread. The other threads keep NULL.

ALTER TABLE imported_threads ADD COLUMN read_only TEXT
    CHECK (read_only IS NULL OR length(read_only) > 0);
